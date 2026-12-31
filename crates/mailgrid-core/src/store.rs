use crate::auth::{generate_password, hash_password, normalize_address, verify_password};
use crate::migrate::migrate_legacy_go_imap_sql;
use crate::mime::{
    build_compose_raw, find_cid_part, parse_detail, parse_metadata, prepend_recipients_header,
    validate_raw_headers,
};
use crate::types::{
    Account, Attachment, ComposeRequest, EngineEvent, MailboxStatus, MessageAction, MessageDetail,
    MessageSummary, SearchHit, StoredMessageRow, UnreadAccount, UnreadSnapshot, CATCH_ALL_ALIAS,
    CATCH_ALL_INTERNAL, MAX_MESSAGE_BYTES,
};
use rand::RngCore;
use rusqlite::{params, Connection};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

pub struct MailStore {
    data_dir: PathBuf,
    blobs_dir: PathBuf,
    accounts_db: Mutex<Connection>,
    mail_db: Mutex<Connection>,
    events_tx: broadcast::Sender<EngineEvent>,
    pop_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl MailStore {
    pub fn open(data_dir: impl AsRef<Path>) -> Result<Arc<Self>, String> {
        let data_dir = data_dir.as_ref().to_path_buf();
        let blobs_dir = data_dir.join("blobs");
        fs::create_dir_all(&blobs_dir).map_err(|e| format!("create data dir: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&data_dir, fs::Permissions::from_mode(0o700));
            let _ = fs::set_permissions(&blobs_dir, fs::Permissions::from_mode(0o700));
        }

        let accounts_conn = Connection::open(data_dir.join("accounts.db"))
            .map_err(|e| format!("open accounts.db: {e}"))?;
        accounts_conn
            .execute_batch(
                "PRAGMA journal_mode=WAL;
                 PRAGMA busy_timeout=5000;
                 CREATE TABLE IF NOT EXISTS accounts(
                     address TEXT PRIMARY KEY,
                     password_hash BLOB NOT NULL,
                     created INTEGER NOT NULL
                 );",
            )
            .map_err(|e| format!("init accounts.db: {e}"))?;

        let mut mail_conn = Connection::open(data_dir.join("mailgrid.db"))
            .map_err(|e| format!("open mailgrid.db: {e}"))?;
        mail_conn
            .execute_batch(
                "PRAGMA journal_mode=WAL;
                 PRAGMA busy_timeout=5000;
                 PRAGMA foreign_keys=ON;
                 CREATE TABLE IF NOT EXISTS meta(
                     key TEXT PRIMARY KEY,
                     value TEXT NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS mailboxes(
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     account TEXT NOT NULL,
                     name TEXT NOT NULL,
                     uid_validity INTEGER NOT NULL,
                     uid_next INTEGER NOT NULL DEFAULT 1,
                     UNIQUE(account, name)
                 );
                 CREATE TABLE IF NOT EXISTS messages(
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     mailbox_id INTEGER NOT NULL REFERENCES mailboxes(id) ON DELETE CASCADE,
                     uid INTEGER NOT NULL,
                     blob_key TEXT NOT NULL,
                     size INTEGER NOT NULL,
                     internal_date INTEGER NOT NULL,
                     flags TEXT NOT NULL DEFAULT '[]',
                     subject TEXT NOT NULL DEFAULT '',
                     from_addr TEXT NOT NULL DEFAULT '',
                     to_addr TEXT NOT NULL DEFAULT '',
                     delivered_to TEXT NOT NULL DEFAULT '',
                     text_body TEXT NOT NULL DEFAULT '',
                     UNIQUE(mailbox_id, uid)
                 );
                 CREATE INDEX IF NOT EXISTS idx_messages_mbox_uid ON messages(mailbox_id, uid DESC);
                 CREATE INDEX IF NOT EXISTS idx_messages_date ON messages(internal_date);
                 CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
                     subject, from_addr, to_addr, delivered_to, text_body,
                     content='messages', content_rowid='id'
                 );
                 CREATE TRIGGER IF NOT EXISTS messages_ai AFTER INSERT ON messages BEGIN
                     INSERT INTO messages_fts(rowid, subject, from_addr, to_addr, delivered_to, text_body)
                     VALUES (new.id, new.subject, new.from_addr, new.to_addr, new.delivered_to, new.text_body);
                 END;
                 CREATE TRIGGER IF NOT EXISTS messages_ad AFTER DELETE ON messages BEGIN
                     INSERT INTO messages_fts(messages_fts, rowid, subject, from_addr, to_addr, delivered_to, text_body)
                     VALUES('delete', old.id, old.subject, old.from_addr, old.to_addr, old.delivered_to, old.text_body);
                 END;",
            )
            .map_err(|e| format!("init mailgrid.db: {e}"))?;

        if let Err(err) = migrate_legacy_go_imap_sql(&data_dir, &mut mail_conn) {
            tracing::warn!("legacy mail.db migration skipped/failed: {err}");
        }

        let (events_tx, _) = broadcast::channel(512);
        let store = Arc::new(Self {
            data_dir,
            blobs_dir,
            accounts_db: Mutex::new(accounts_conn),
            mail_db: Mutex::new(mail_conn),
            events_tx,
            pop_locks: Mutex::new(HashMap::new()),
        });

        store.ensure_default_mailboxes(CATCH_ALL_INTERNAL)?;
        for acc in store.list_accounts()? {
            store.ensure_default_mailboxes(&acc.address)?;
        }

        Ok(store)
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.events_tx.subscribe()
    }

    pub fn emit(&self, event: EngineEvent) {
        let _ = self.events_tx.send(event);
    }

    pub fn pop3_lock_for(&self, account: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut map = self.pop_locks.lock().unwrap();
        map.entry(account.to_ascii_lowercase())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    fn resolve_account_key(&self, account: &str) -> Result<String, String> {
        let trimmed = account.trim().to_ascii_lowercase();
        if trimmed == CATCH_ALL_ALIAS || trimmed == CATCH_ALL_INTERNAL {
            return Ok(CATCH_ALL_INTERNAL.to_string());
        }
        if !self.account_exists(&trimmed) {
            return Err("account not found".to_string());
        }
        Ok(trimmed)
    }

    fn ensure_default_mailboxes(&self, account_key: &str) -> Result<(), String> {
        let conn = self.mail_db.lock().unwrap();
        let now = chrono::Utc::now().timestamp().max(1) as u32;
        for folder in ["INBOX", "Sent", "Trash"] {
            conn.execute(
                "INSERT OR IGNORE INTO mailboxes(account, name, uid_validity, uid_next) VALUES(?1, ?2, ?3, 1)",
                params![account_key, folder, now],
            )
            .map_err(|e| format!("ensure mailbox {folder}: {e}"))?;
        }
        Ok(())
    }

    fn ensure_mailbox_id(conn: &Connection, account_key: &str, folder: &str) -> Result<i64, String> {
        let folder = if folder.is_empty() || folder.eq_ignore_ascii_case("INBOX") {
            "INBOX"
        } else {
            folder
        };
        if let Ok(id) = conn.query_row(
            "SELECT id FROM mailboxes WHERE account = ?1 AND name = ?2",
            params![account_key, folder],
            |r| r.get::<_, i64>(0),
        ) {
            return Ok(id);
        }
        if matches!(folder, "INBOX" | "Sent" | "Trash") {
            let now = chrono::Utc::now().timestamp().max(1) as u32;
            conn.execute(
                "INSERT OR IGNORE INTO mailboxes(account, name, uid_validity, uid_next) VALUES(?1, ?2, ?3, 1)",
                params![account_key, folder, now],
            )
            .map_err(|e| format!("create default mailbox: {e}"))?;
            return conn
                .query_row(
                    "SELECT id FROM mailboxes WHERE account = ?1 AND name = ?2",
                    params![account_key, folder],
                    |r| r.get::<_, i64>(0),
                )
                .map_err(|e| format!("mailbox lookup failed: {e}"));
        }
        Err("mailbox not found".to_string())
    }

    fn write_blob(&self, raw: &[u8]) -> Result<String, String> {
        let mut id = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut id);
        let key = hex::encode(id);
        let path = self.blobs_dir.join(&key);
        let tmp = self.blobs_dir.join(format!("{key}.tmp"));
        fs::write(&tmp, raw).map_err(|e| format!("write blob: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        }
        fs::rename(&tmp, &path).map_err(|e| format!("commit blob: {e}"))?;
        Ok(key)
    }

    fn maybe_remove_orphan_blob(&self, conn: &Connection, blob_key: &str) {
        let refs: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE blob_key = ?1",
                params![blob_key],
                |r| r.get(0),
            )
            .unwrap_or(1);
        if refs == 0 {
            let _ = fs::remove_file(self.blobs_dir.join(blob_key));
        }
    }

    // ================= ACCOUNTS =================

    pub fn create_account(&self, address: &str, password: &str) -> Result<(String, String), String> {
        let normalized = normalize_address(address)?;
        if normalized == CATCH_ALL_INTERNAL {
            return Err("this address is reserved".to_string());
        }
        if self.account_exists(&normalized) {
            return Err("an account with this email address already exists".to_string());
        }
        let pw = if password.is_empty() {
            generate_password()
        } else {
            password.to_string()
        };
        let hash = hash_password(&pw)?;
        let now = chrono::Utc::now().timestamp();
        {
            let conn = self.accounts_db.lock().unwrap();
            conn.execute(
                "INSERT INTO accounts(address, password_hash, created) VALUES(?1, ?2, ?3)",
                params![normalized, hash, now],
            )
            .map_err(|e| format!("create account: {e}"))?;
        }
        if let Err(err) = self.ensure_default_mailboxes(&normalized) {
            let conn = self.accounts_db.lock().unwrap();
            let _ = conn.execute("DELETE FROM accounts WHERE address = ?1", params![normalized]);
            return Err(err);
        }
        self.emit(EngineEvent::AccountsChanged {});
        Ok((normalized, pw))
    }

    pub fn list_accounts(&self) -> Result<Vec<Account>, String> {
        let conn = self.accounts_db.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT address, created FROM accounts ORDER BY address ASC")
            .map_err(|e| format!("list accounts: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Account {
                    address: r.get(0)?,
                    created: r.get(1)?,
                })
            })
            .map_err(|e| format!("query accounts: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("read accounts: {e}"))
    }

    pub fn account_exists(&self, address: &str) -> bool {
        let conn = self.accounts_db.lock().unwrap();
        conn.query_row(
            "SELECT 1 FROM accounts WHERE address = ?1",
            params![address.trim().to_ascii_lowercase()],
            |r| r.get::<_, i64>(0),
        )
        .is_ok()
    }

    pub fn authenticate(&self, address: &str, password: &str) -> bool {
        let hash: Result<Vec<u8>, _> = {
            let conn = self.accounts_db.lock().unwrap();
            conn.query_row(
                "SELECT password_hash FROM accounts WHERE address = ?1",
                params![address.trim().to_ascii_lowercase()],
                |r| r.get(0),
            )
        };
        match hash {
            Ok(bytes) => verify_password(password, &bytes),
            Err(_) => false,
        }
    }

    pub fn update_password(&self, address: &str, password: &str) -> Result<String, String> {
        let pw = if password.is_empty() {
            generate_password()
        } else {
            password.to_string()
        };
        let hash = hash_password(&pw)?;
        let conn = self.accounts_db.lock().unwrap();
        let changed = conn
            .execute(
                "UPDATE accounts SET password_hash = ?1 WHERE address = ?2",
                params![hash, address.trim().to_ascii_lowercase()],
            )
            .map_err(|e| format!("update password: {e}"))?;
        if changed == 0 {
            return Err("account not found".to_string());
        }
        Ok(pw)
    }

    pub fn reset_password(&self, address: &str) -> Result<String, String> {
        self.update_password(address, "")
    }

    pub fn delete_account(&self, address: &str) -> Result<(), String> {
        let normalized = address.trim().to_ascii_lowercase();
        if !self.account_exists(&normalized) {
            return Err("account not found".to_string());
        }
        let orphan_keys: Vec<String> = {
            let conn = self.mail_db.lock().unwrap();
            let mut stmt = conn
                .prepare(
                    "SELECT m.blob_key FROM messages m
                     JOIN mailboxes mb ON mb.id = m.mailbox_id
                     WHERE mb.account = ?1",
                )
                .map_err(|e| format!("collect blobs: {e}"))?;
            let keys = stmt
                .query_map(params![normalized], |r| r.get::<_, String>(0))
                .map_err(|e| format!("query blobs: {e}"))?
                .flatten()
                .collect::<Vec<_>>();
            conn.execute(
                "DELETE FROM mailboxes WHERE account = ?1",
                params![normalized],
            )
            .map_err(|e| format!("delete mailboxes: {e}"))?;
            for k in &keys {
                self.maybe_remove_orphan_blob(&conn, k);
            }
            keys
        };
        let _ = orphan_keys;
        {
            let conn = self.accounts_db.lock().unwrap();
            conn.execute("DELETE FROM accounts WHERE address = ?1", params![normalized])
                .map_err(|e| format!("delete account: {e}"))?;
        }
        self.emit(EngineEvent::AccountsChanged {});
        Ok(())
    }

    // ================= MAILBOXES =================

    pub fn list_folders(&self, account: &str) -> Result<Vec<String>, String> {
        let account_key = self.resolve_account_key(account)?;
        let conn = self.mail_db.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT name FROM mailboxes WHERE account = ?1 ORDER BY name ASC")
            .map_err(|e| format!("list folders: {e}"))?;
        let names = stmt
            .query_map(params![account_key], |r| r.get::<_, String>(0))
            .map_err(|e| format!("query folders: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("read folders: {e}"))?;
        Ok(names)
    }

    pub fn create_mailbox(&self, account: &str, name: &str) -> Result<(), String> {
        let account_key = self.resolve_account_key(account)?;
        let clean = name.trim();
        if clean.is_empty() || clean.len() > 128 || clean.contains('\0') {
            return Err("invalid mailbox name".to_string());
        }
        let conn = self.mail_db.lock().unwrap();
        let now = chrono::Utc::now().timestamp().max(1) as u32;
        let inserted = conn
            .execute(
                "INSERT OR IGNORE INTO mailboxes(account, name, uid_validity, uid_next) VALUES(?1, ?2, ?3, 1)",
                params![account_key, clean, now],
            )
            .map_err(|e| format!("create mailbox: {e}"))?;
        if inserted == 0 {
            return Err("mailbox already exists".to_string());
        }
        self.emit(EngineEvent::MailboxChanged {
            account: Some(account.to_string()),
            folder: Some(clean.to_string()),
        });
        Ok(())
    }

    pub fn delete_mailbox(&self, account: &str, name: &str) -> Result<(), String> {
        let account_key = self.resolve_account_key(account)?;
        if name.eq_ignore_ascii_case("INBOX") {
            return Err("cannot delete INBOX".to_string());
        }
        let conn = self.mail_db.lock().unwrap();
        let keys: Vec<String> = {
            let mut stmt = conn
                .prepare(
                    "SELECT m.blob_key FROM messages m
                     JOIN mailboxes mb ON mb.id = m.mailbox_id
                     WHERE mb.account = ?1 AND mb.name = ?2",
                )
                .map_err(|e| format!("delete mailbox blobs: {e}"))?;
            let out = stmt
                .query_map(params![account_key, name], |r| r.get::<_, String>(0))
                .map_err(|e| format!("query blobs: {e}"))?
                .flatten()
                .collect();
            out
        };
        let changed = conn
            .execute(
                "DELETE FROM mailboxes WHERE account = ?1 AND name = ?2",
                params![account_key, name],
            )
            .map_err(|e| format!("delete mailbox: {e}"))?;
        if changed == 0 {
            return Err("mailbox not found".to_string());
        }
        for k in &keys {
            self.maybe_remove_orphan_blob(&conn, k);
        }
        self.emit(EngineEvent::MailboxChanged {
            account: Some(account.to_string()),
            folder: Some(name.to_string()),
        });
        Ok(())
    }

    pub fn rename_mailbox(&self, account: &str, old_name: &str, new_name: &str) -> Result<(), String> {
        let account_key = self.resolve_account_key(account)?;
        if old_name.eq_ignore_ascii_case("INBOX") {
            return Err("cannot rename INBOX".to_string());
        }
        let conn = self.mail_db.lock().unwrap();
        let changed = conn
            .execute(
                "UPDATE mailboxes SET name = ?1 WHERE account = ?2 AND name = ?3",
                params![new_name.trim(), account_key, old_name],
            )
            .map_err(|e| format!("rename mailbox: {e}"))?;
        if changed == 0 {
            return Err("mailbox not found".to_string());
        }
        self.emit(EngineEvent::MailboxChanged {
            account: Some(account.to_string()),
            folder: Some(new_name.to_string()),
        });
        Ok(())
    }

    pub fn mailbox_status(&self, account: &str, folder: &str) -> Result<MailboxStatus, String> {
        let account_key = self.resolve_account_key(account)?;
        let conn = self.mail_db.lock().unwrap();
        let mbox_id = Self::ensure_mailbox_id(&conn, &account_key, folder)?;
        let (name, uid_validity, uid_next): (String, u32, u32) = conn
            .query_row(
                "SELECT name, uid_validity, uid_next FROM mailboxes WHERE id = ?1",
                params![mbox_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|e| format!("mailbox meta: {e}"))?;

        let mut stmt = conn
            .prepare("SELECT flags FROM messages WHERE mailbox_id = ?1 ORDER BY uid ASC")
            .map_err(|e| format!("mailbox status msgs: {e}"))?;
        let flags_list = stmt
            .query_map(params![mbox_id], |r| r.get::<_, String>(0))
            .map_err(|e| format!("query flags: {e}"))?
            .flatten()
            .collect::<Vec<_>>();

        let mut unseen = 0usize;
        let mut first_unseen = None;
        for (idx, flags_json) in flags_list.iter().enumerate() {
            let flags: Vec<String> = serde_json::from_str(flags_json).unwrap_or_default();
            let is_seen = flags.iter().any(|f| f.eq_ignore_ascii_case("\\Seen"));
            if !is_seen {
                unseen += 1;
                if first_unseen.is_none() {
                    first_unseen = Some(idx + 1);
                }
            }
        }

        Ok(MailboxStatus {
            name,
            uid_validity,
            uid_next,
            exists: flags_list.len(),
            recent: 0,
            unseen,
            first_unseen,
        })
    }

    // ================= DELIVERY & APPEND =================

    fn insert_message_into_mailbox(
        &self,
        conn: &Connection,
        account_key: &str,
        folder: &str,
        raw: &[u8],
        flags: &[String],
        internal_date: i64,
    ) -> Result<u32, String> {
        let mbox_id = Self::ensure_mailbox_id(conn, account_key, folder)?;
        let blob_key = self.write_blob(raw)?;
        let meta = parse_metadata(raw);
        let flags_json = serde_json::to_string(flags).unwrap_or_else(|_| "[]".to_string());

        let uid: u32 = conn
            .query_row(
                "SELECT uid_next FROM mailboxes WHERE id = ?1",
                params![mbox_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("read uid_next: {e}"))?;

        conn.execute(
            "UPDATE mailboxes SET uid_next = ?1 WHERE id = ?2",
            params![uid + 1, mbox_id],
        )
        .map_err(|e| format!("increment uid_next: {e}"))?;

        conn.execute(
            "INSERT INTO messages
             (mailbox_id, uid, blob_key, size, internal_date, flags, subject, from_addr, to_addr, delivered_to, text_body)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                mbox_id,
                uid,
                blob_key,
                raw.len() as u32,
                internal_date,
                flags_json,
                meta.subject,
                meta.from,
                meta.to,
                meta.delivered_to,
                meta.text_preview
            ],
        )
        .map_err(|e| format!("insert message: {e}"))?;

        Ok(uid)
    }

    pub fn append_message(
        &self,
        account: &str,
        folder: &str,
        raw: &[u8],
        flags: Vec<String>,
        internal_date: Option<i64>,
    ) -> Result<u32, String> {
        if raw.len() > MAX_MESSAGE_BYTES {
            return Err("message exceeds 25 MB limit".to_string());
        }
        let account_key = self.resolve_account_key(account)?;
        let ts = internal_date.unwrap_or_else(|| chrono::Utc::now().timestamp());
        let uid = {
            let conn = self.mail_db.lock().unwrap();
            self.insert_message_into_mailbox(&conn, &account_key, folder, raw, &flags, ts)?
        };
        self.emit(EngineEvent::MailboxChanged {
            account: Some(account.to_string()),
            folder: Some(folder.to_string()),
        });
        Ok(uid)
    }

    pub fn deliver(
        &self,
        raw: &[u8],
        recipients: &[String],
        sent_by: Option<&str>,
    ) -> Result<(), String> {
        if raw.len() > MAX_MESSAGE_BYTES {
            return Err("message exceeds 25 MB limit".to_string());
        }
        if recipients.is_empty() {
            return Err("no recipients".to_string());
        }
        validate_raw_headers(raw)?;

        let mut targets: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for rcpt in recipients {
            let addr = normalize_address(rcpt)?;
            let target = if self.account_exists(&addr) {
                addr.clone()
            } else {
                CATCH_ALL_INTERNAL.to_string()
            };
            targets.entry(target).or_default().push(addr);
        }

        let now = chrono::Utc::now().timestamp();
        let mut primary_uid = 0u32;
        let mut primary_account = CATCH_ALL_ALIAS.to_string();

        {
            let conn = self.mail_db.lock().unwrap();
            for (target, originals) in &targets {
                let with_header = prepend_recipients_header(raw, originals);
                let uid = self.insert_message_into_mailbox(
                    &conn,
                    target,
                    "INBOX",
                    &with_header,
                    &[],
                    now,
                )?;
                if primary_uid == 0 || target != CATCH_ALL_INTERNAL {
                    primary_uid = uid;
                    primary_account = if target == CATCH_ALL_INTERNAL {
                        CATCH_ALL_ALIAS.to_string()
                    } else {
                        target.clone()
                    };
                }
            }

            if let Some(sender) = sent_by {
                let sender_norm = sender.trim().to_ascii_lowercase();
                if !sender_norm.is_empty() && self.account_exists(&sender_norm) {
                    let _ = self.insert_message_into_mailbox(
                        &conn,
                        &sender_norm,
                        "Sent",
                        raw,
                        &["\\Seen".to_string()],
                        now,
                    );
                }
            }
        }

        let meta = parse_metadata(raw);
        let subject = if meta.subject.is_empty() {
            "(no subject)".to_string()
        } else {
            meta.subject
        };
        let from = if meta.from.is_empty() {
            "Unknown sender".to_string()
        } else {
            meta.from
        };

        self.emit(EngineEvent::MessageReceived {
            recipients: recipients.to_vec(),
            account: primary_account,
            subject,
            from,
            uid: primary_uid,
            timestamp: now,
        });
        Ok(())
    }

    pub fn compose(&self, req: &ComposeRequest) -> Result<(), String> {
        let (from, to, raw) = build_compose_raw(req)?;
        if !self.account_exists(&from) {
            return Err("choose a created account as sender".to_string());
        }
        self.deliver(&raw, &to, Some(&from))
    }

    // ================= QUERY & RETRIEVAL =================

    pub fn list_messages(
        &self,
        account: &str,
        folder: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<MessageSummary>, String> {
        let account_key = self.resolve_account_key(account)?;
        let conn = self.mail_db.lock().unwrap();
        let mbox_id = Self::ensure_mailbox_id(&conn, &account_key, folder)?;

        let limit = if limit == 0 || limit > 500 { 200 } else { limit };
        let q = query.trim().to_ascii_lowercase();

        let mut stmt = conn
            .prepare(
                "SELECT uid, subject, from_addr, to_addr, internal_date, size, flags
                 FROM messages WHERE mailbox_id = ?1 ORDER BY uid DESC",
            )
            .map_err(|e| format!("list messages: {e}"))?;

        let rows = stmt
            .query_map(params![mbox_id], |r| {
                let flags_json: String = r.get(6)?;
                let flags: Vec<String> = serde_json::from_str(&flags_json).unwrap_or_default();
                let unread = !flags.iter().any(|f| f.eq_ignore_ascii_case("\\Seen"));
                Ok(MessageSummary {
                    uid: r.get(0)?,
                    subject: r.get(1)?,
                    from: r.get(2)?,
                    to: r.get(3)?,
                    date: r.get(4)?,
                    size: r.get(5)?,
                    unread,
                })
            })
            .map_err(|e| format!("query messages: {e}"))?;

        let mut result = Vec::new();
        for item in rows {
            let msg = item.map_err(|e| format!("read message row: {e}"))?;
            if !q.is_empty() {
                let haystack = format!("{} {} {}", msg.subject, msg.from, msg.to).to_lowercase();
                if !haystack.contains(&q) {
                    continue;
                }
            }
            result.push(msg);
            if result.len() >= limit {
                break;
            }
        }
        Ok(result)
    }

    pub fn list_mailbox_rows(
        &self,
        account: &str,
        folder: &str,
    ) -> Result<Vec<StoredMessageRow>, String> {
        let account_key = self.resolve_account_key(account)?;
        let conn = self.mail_db.lock().unwrap();
        let mbox_id = Self::ensure_mailbox_id(&conn, &account_key, folder)?;
        let mut stmt = conn
            .prepare(
                "SELECT uid, blob_key, size, internal_date, flags, subject, from_addr, to_addr, delivered_to
                 FROM messages WHERE mailbox_id = ?1 ORDER BY uid ASC",
            )
            .map_err(|e| format!("list mailbox rows: {e}"))?;
        let rows = stmt
            .query_map(params![mbox_id], |r| {
                let flags_json: String = r.get(4)?;
                let flags: Vec<String> = serde_json::from_str(&flags_json).unwrap_or_default();
                Ok(StoredMessageRow {
                    uid: r.get(0)?,
                    blob_key: r.get(1)?,
                    size: r.get(2)?,
                    internal_date: r.get(3)?,
                    flags,
                    subject: r.get(5)?,
                    from: r.get(6)?,
                    to: r.get(7)?,
                    delivered_to: r.get(8)?,
                })
            })
            .map_err(|e| format!("query mailbox rows: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("read mailbox rows: {e}"))
    }

    pub fn raw_message(&self, account: &str, folder: &str, uid: u32) -> Result<Vec<u8>, String> {
        let account_key = self.resolve_account_key(account)?;
        let blob_key: String = {
            let conn = self.mail_db.lock().unwrap();
            let mbox_id = Self::ensure_mailbox_id(&conn, &account_key, folder)?;
            conn.query_row(
                "SELECT blob_key FROM messages WHERE mailbox_id = ?1 AND uid = ?2",
                params![mbox_id, uid],
                |r| r.get(0),
            )
            .map_err(|_| "message not found".to_string())?
        };
        fs::read(self.blobs_dir.join(blob_key)).map_err(|e| format!("message body unavailable: {e}"))
    }

    pub fn message_detail(
        &self,
        account: &str,
        folder: &str,
        uid: u32,
    ) -> Result<MessageDetail, String> {
        let raw = self.raw_message(account, folder, uid)?;
        Ok(parse_detail(uid, &raw, false))
    }

    pub fn get_attachment(
        &self,
        account: &str,
        folder: &str,
        uid: u32,
        index: usize,
    ) -> Result<Attachment, String> {
        let raw = self.raw_message(account, folder, uid)?;
        let detail = parse_detail(uid, &raw, true);
        detail
            .attachments
            .into_iter()
            .nth(index)
            .ok_or_else(|| "attachment not found".to_string())
    }

    pub fn get_cid_asset(
        &self,
        account: &str,
        folder: &str,
        uid: u32,
        cid: &str,
    ) -> Result<(String, Vec<u8>), String> {
        let raw = self.raw_message(account, folder, uid)?;
        find_cid_part(&raw, cid).ok_or_else(|| "inline asset not found".to_string())
    }

    pub fn search_messages(
        &self,
        query: &str,
        account: Option<&str>,
        folder: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SearchHit>, String> {
        let q = query.trim().to_lowercase();
        let limit = if limit == 0 || limit > 200 { 50 } else { limit };
        let account_filter = match account {
            Some(a) if !a.trim().is_empty() => Some(self.resolve_account_key(a)?),
            _ => None,
        };
        let conn = self.mail_db.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT mb.account, mb.name, m.uid, m.subject, m.from_addr, m.to_addr, m.delivered_to, m.text_body, m.internal_date, m.size, m.flags
                 FROM messages m JOIN mailboxes mb ON mb.id = m.mailbox_id
                 ORDER BY m.internal_date DESC, m.uid DESC",
            )
            .map_err(|e| format!("search messages: {e}"))?;

        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, u32>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, i64>(8)?,
                    r.get::<_, u32>(9)?,
                    r.get::<_, String>(10)?,
                ))
            })
            .map_err(|e| format!("query search: {e}"))?;

        let mut hits = Vec::new();
        for row in rows.flatten() {
            let (acc_key, fname, uid, subject, from, to, delivered_to, body, date, size, flags_json) = row;
            if let Some(ref af) = account_filter {
                if &acc_key != af {
                    continue;
                }
            }
            if let Some(ff) = folder {
                if !ff.is_empty() && !fname.eq_ignore_ascii_case(ff) {
                    continue;
                }
            }
            if !q.is_empty() {
                let hay = format!("{subject} {from} {to} {delivered_to} {body}").to_lowercase();
                if !hay.contains(&q) {
                    continue;
                }
            }
            let flags: Vec<String> = serde_json::from_str(&flags_json).unwrap_or_default();
            let unread = !flags.iter().any(|f| f.eq_ignore_ascii_case("\\Seen"));
            let display_account = if acc_key == CATCH_ALL_INTERNAL {
                CATCH_ALL_ALIAS.to_string()
            } else {
                acc_key
            };
            hits.push(SearchHit {
                account: display_account,
                folder: fname,
                uid,
                subject,
                from,
                to,
                date,
                size,
                unread,
            });
            if hits.len() >= limit {
                break;
            }
        }
        Ok(hits)
    }

    // ================= ACTIONS & IMAP MUTATIONS =================

    pub fn update_flags(
        &self,
        account: &str,
        folder: &str,
        uids: &[u32],
        mode: &str, // "add" | "remove" | "set"
        delta: &[String],
    ) -> Result<Vec<(u32, Vec<String>)>, String> {
        let account_key = self.resolve_account_key(account)?;
        let mut updated = Vec::new();
        {
            let conn = self.mail_db.lock().unwrap();
            let mbox_id = Self::ensure_mailbox_id(&conn, &account_key, folder)?;
            for &uid in uids {
                let Ok(flags_json) = conn.query_row(
                    "SELECT flags FROM messages WHERE mailbox_id = ?1 AND uid = ?2",
                    params![mbox_id, uid],
                    |r| r.get::<_, String>(0),
                ) else {
                    continue;
                };
                let mut current: Vec<String> = serde_json::from_str(&flags_json).unwrap_or_default();
                match mode {
                    "set" => current = delta.to_vec(),
                    "add" => {
                        for f in delta {
                            if !current.iter().any(|c| c.eq_ignore_ascii_case(f)) {
                                current.push(f.clone());
                            }
                        }
                    }
                    "remove" => {
                        current.retain(|c| !delta.iter().any(|d| d.eq_ignore_ascii_case(c)));
                    }
                    _ => return Err("invalid flag update mode".to_string()),
                }
                let next_json = serde_json::to_string(&current).unwrap_or_else(|_| "[]".to_string());
                conn.execute(
                    "UPDATE messages SET flags = ?1 WHERE mailbox_id = ?2 AND uid = ?3",
                    params![next_json, mbox_id, uid],
                )
                .map_err(|e| format!("update flags: {e}"))?;
                updated.push((uid, current));
            }
        }
        if !updated.is_empty() {
            self.emit(EngineEvent::MailboxChanged {
                account: Some(account.to_string()),
                folder: Some(folder.to_string()),
            });
        }
        Ok(updated)
    }

    pub fn copy_messages(
        &self,
        account: &str,
        src_folder: &str,
        uids: &[u32],
        dest_folder: &str,
    ) -> Result<Vec<(u32, u32)>, String> {
        let account_key = self.resolve_account_key(account)?;
        let mut mapping = Vec::new();
        {
            let conn = self.mail_db.lock().unwrap();
            let src_id = Self::ensure_mailbox_id(&conn, &account_key, src_folder)?;
            let dest_id = Self::ensure_mailbox_id(&conn, &account_key, dest_folder)?;
            for &uid in uids {
                let Ok((blob_key, size, internal_date, flags, subject, from_addr, to_addr, delivered_to, text_body)) = conn.query_row(
                    "SELECT blob_key, size, internal_date, flags, subject, from_addr, to_addr, delivered_to, text_body
                     FROM messages WHERE mailbox_id = ?1 AND uid = ?2",
                    params![src_id, uid],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, u32>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, String>(4)?,
                            r.get::<_, String>(5)?,
                            r.get::<_, String>(6)?,
                            r.get::<_, String>(7)?,
                            r.get::<_, String>(8)?,
                        ))
                    },
                ) else {
                    continue;
                };
                let next_uid: u32 = conn
                    .query_row(
                        "SELECT uid_next FROM mailboxes WHERE id = ?1",
                        params![dest_id],
                        |r| r.get(0),
                    )
                    .map_err(|e| format!("dest uid_next: {e}"))?;
                conn.execute(
                    "UPDATE mailboxes SET uid_next = ?1 WHERE id = ?2",
                    params![next_uid + 1, dest_id],
                )
                .map_err(|e| format!("inc dest uid_next: {e}"))?;
                conn.execute(
                    "INSERT INTO messages
                     (mailbox_id, uid, blob_key, size, internal_date, flags, subject, from_addr, to_addr, delivered_to, text_body)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                    params![
                        dest_id, next_uid, blob_key, size, internal_date, flags, subject,
                        from_addr, to_addr, delivered_to, text_body
                    ],
                )
                .map_err(|e| format!("copy insert: {e}"))?;
                mapping.push((uid, next_uid));
            }
        }
        if !mapping.is_empty() {
            self.emit(EngineEvent::MailboxChanged {
                account: Some(account.to_string()),
                folder: Some(dest_folder.to_string()),
            });
        }
        Ok(mapping)
    }

    pub fn move_messages(
        &self,
        account: &str,
        src_folder: &str,
        uids: &[u32],
        dest_folder: &str,
    ) -> Result<Vec<(u32, u32)>, String> {
        let mapping = self.copy_messages(account, src_folder, uids, dest_folder)?;
        if !mapping.is_empty() {
            let moved_src: Vec<u32> = mapping.iter().map(|(s, _)| *s).collect();
            self.permanently_delete_uids(account, src_folder, &moved_src)?;
        }
        Ok(mapping)
    }

    pub fn permanently_delete_uids(
        &self,
        account: &str,
        folder: &str,
        uids: &[u32],
    ) -> Result<usize, String> {
        let account_key = self.resolve_account_key(account)?;
        let mut deleted = 0usize;
        {
            let conn = self.mail_db.lock().unwrap();
            let mbox_id = Self::ensure_mailbox_id(&conn, &account_key, folder)?;
            for &uid in uids {
                if let Ok(blob_key) = conn.query_row(
                    "SELECT blob_key FROM messages WHERE mailbox_id = ?1 AND uid = ?2",
                    params![mbox_id, uid],
                    |r| r.get::<_, String>(0),
                ) {
                    let n = conn
                        .execute(
                            "DELETE FROM messages WHERE mailbox_id = ?1 AND uid = ?2",
                            params![mbox_id, uid],
                        )
                        .map_err(|e| format!("delete msg: {e}"))?;
                    if n > 0 {
                        deleted += 1;
                        self.maybe_remove_orphan_blob(&conn, &blob_key);
                    }
                }
            }
        }
        if deleted > 0 {
            self.emit(EngineEvent::MailboxChanged {
                account: Some(account.to_string()),
                folder: Some(folder.to_string()),
            });
        }
        Ok(deleted)
    }

    pub fn expunge_deleted(&self, account: &str, folder: &str) -> Result<Vec<u32>, String> {
        let rows = self.list_mailbox_rows(account, folder)?;
        let to_expunge: Vec<u32> = rows
            .into_iter()
            .filter(|r| r.flags.iter().any(|f| f.eq_ignore_ascii_case("\\Deleted")))
            .map(|r| r.uid)
            .collect();
        if !to_expunge.is_empty() {
            self.permanently_delete_uids(account, folder, &to_expunge)?;
        }
        Ok(to_expunge)
    }

    pub fn mark_read(&self, account: &str, folder: &str, uid: u32) -> Result<(), String> {
        let folder = if folder.is_empty() { "INBOX" } else { folder };
        self.update_flags(account, folder, &[uid], "add", &["\\Seen".to_string()])?;
        Ok(())
    }

    pub fn delete_to_trash(&self, account: &str, folder: &str, uid: u32) -> Result<(), String> {
        self.update_messages(&MessageAction {
            account: account.to_string(),
            folder: if folder.is_empty() {
                "INBOX".to_string()
            } else {
                folder.to_string()
            },
            uids: vec![uid],
            all: false,
            query: String::new(),
            action: "trash".to_string(),
        })?;
        Ok(())
    }

    /// Bulk and single message actions.
    /// Supports `read`, `unread`, `trash`, `restore` (from Trash), and `delete` (permanent delete from ANY folder!).
    pub fn update_messages(&self, p: &MessageAction) -> Result<usize, String> {
        if !matches!(
            p.action.as_str(),
            "read" | "unread" | "trash" | "restore" | "delete"
        ) {
            return Err("unknown message action".to_string());
        }
        let folder = if p.folder.is_empty() { "INBOX" } else { &p.folder };
        if p.action == "restore" && folder != "Trash" {
            return Err("only messages in Trash can be restored".to_string());
        }
        if p.action == "trash" && folder == "Trash" {
            return Err("message is already in Trash".to_string());
        }
        if p.uids.contains(&0) {
            return Err("invalid message identifier".to_string());
        }

        let all_rows = self.list_mailbox_rows(&p.account, folder)?;
        let chosen: Vec<u32> = if p.all {
            let q = p.query.trim().to_lowercase();
            if q.is_empty() {
                all_rows.into_iter().map(|r| r.uid).collect()
            } else {
                all_rows
                    .into_iter()
                    .filter(|r| {
                        format!("{} {} {}", r.subject, r.from, r.to)
                            .to_lowercase()
                            .contains(&q)
                    })
                    .map(|r| r.uid)
                    .collect()
            }
        } else {
            if p.uids.is_empty() {
                return Err("select at least one message".to_string());
            }
            let req: HashSet<u32> = p.uids.iter().copied().collect();
            all_rows
                .into_iter()
                .filter(|r| req.contains(&r.uid))
                .map(|r| r.uid)
                .collect()
        };

        if chosen.is_empty() {
            return Ok(0);
        }

        match p.action.as_str() {
            "read" => {
                self.update_flags(&p.account, folder, &chosen, "add", &["\\Seen".to_string()])?;
            }
            "unread" => {
                self.update_flags(
                    &p.account,
                    folder,
                    &chosen,
                    "remove",
                    &["\\Seen".to_string()],
                )?;
            }
            "trash" => {
                self.update_flags(
                    &p.account,
                    folder,
                    &chosen,
                    "remove",
                    &["\\Deleted".to_string()],
                )?;
                self.move_messages(&p.account, folder, &chosen, "Trash")?;
            }
            "restore" => {
                self.update_flags(
                    &p.account,
                    folder,
                    &chosen,
                    "remove",
                    &["\\Deleted".to_string()],
                )?;
                self.move_messages(&p.account, folder, &chosen, "INBOX")?;
            }
            "delete" => {
                self.permanently_delete_uids(&p.account, folder, &chosen)?;
            }
            _ => unreachable!(),
        }

        Ok(chosen.len())
    }

    pub fn unread_counts(&self) -> Result<UnreadSnapshot, String> {
        let accounts = self.list_accounts()?;
        let mut addresses = vec![CATCH_ALL_ALIAS.to_string()];
        for acc in accounts {
            addresses.push(acc.address);
        }

        let mut snapshot = UnreadSnapshot::default();
        let conn = self.mail_db.lock().unwrap();

        for display_addr in addresses {
            let acc_key = if display_addr == CATCH_ALL_ALIAS {
                CATCH_ALL_INTERNAL
            } else {
                display_addr.as_str()
            };
            let mut mbox_stmt = conn
                .prepare("SELECT id, name FROM mailboxes WHERE account = ?1")
                .map_err(|e| format!("unread mailboxes: {e}"))?;
            let mboxes = mbox_stmt
                .query_map(params![acc_key], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                })
                .map_err(|e| format!("query unread mailboxes: {e}"))?
                .flatten()
                .collect::<Vec<_>>();

            let mut acc_counts = UnreadAccount::default();
            for (mbox_id, folder_name) in mboxes {
                if folder_name.eq_ignore_ascii_case("Sent")
                    || folder_name.eq_ignore_ascii_case("Trash")
                {
                    continue;
                }
                let mut msg_stmt = conn
                    .prepare("SELECT flags FROM messages WHERE mailbox_id = ?1")
                    .map_err(|e| format!("unread flags: {e}"))?;
                let mut count = 0usize;
                for flags_json in msg_stmt
                    .query_map(params![mbox_id], |r| r.get::<_, String>(0))
                    .map_err(|e| format!("query unread flags: {e}"))?
                    .flatten()
                {
                    let flags: Vec<String> = serde_json::from_str(&flags_json).unwrap_or_default();
                    let is_seen = flags.iter().any(|f| f.eq_ignore_ascii_case("\\Seen"));
                    let is_deleted = flags.iter().any(|f| f.eq_ignore_ascii_case("\\Deleted"));
                    if !is_seen && !is_deleted {
                        count += 1;
                    }
                }
                acc_counts.folders.insert(folder_name, count);
                acc_counts.total += count;
            }

            snapshot.total += acc_counts.total;
            snapshot.accounts.insert(display_addr, acc_counts);
        }

        Ok(snapshot)
    }

    pub fn prune(&self, retention_days: i32) {
        if retention_days <= 0 {
            return;
        }
        let cutoff = chrono::Utc::now().timestamp() - (retention_days as i64) * 86_400;
        let conn = self.mail_db.lock().unwrap();
        let keys: Vec<String> = {
            let Ok(mut stmt) = conn.prepare(
                "SELECT m.blob_key FROM messages m
                 JOIN mailboxes mb ON mb.id = m.mailbox_id
                 WHERE mb.name IN ('INBOX', 'Sent', 'Trash') AND m.internal_date < ?1",
            ) else {
                return;
            };
            stmt.query_map(params![cutoff], |r| r.get::<_, String>(0))
                .ok()
                .map(|rows| rows.flatten().collect())
                .unwrap_or_default()
        };
        if keys.is_empty() {
            return;
        }
        let _ = conn.execute(
            "DELETE FROM messages WHERE id IN (
                 SELECT m.id FROM messages m
                 JOIN mailboxes mb ON mb.id = m.mailbox_id
                 WHERE mb.name IN ('INBOX', 'Sent', 'Trash') AND m.internal_date < ?1
             )",
            params![cutoff],
        );
        for k in &keys {
            self.maybe_remove_orphan_blob(&conn, k);
        }
        self.emit(EngineEvent::MailboxChanged {
            account: None,
            folder: None,
        });
    }
}
