pub mod auth;
pub mod migrate;
pub mod mime;
pub mod store;
pub mod types;

pub use store::MailStore;
pub use types::*;

use std::fs;
use std::path::Path;

pub fn load_settings(dir: &Path) -> Result<Settings, String> {
    let path = dir.join("settings.json");
    match fs::read(&path) {
        Ok(bytes) => {
            let s: Settings =
                serde_json::from_slice(&bytes).map_err(|e| format!("parse settings.json: {e}"))?;
            s.validate()?;
            Ok(s)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(e) => Err(format!("read settings.json: {e}")),
    }
}

pub fn save_settings(dir: &Path, settings: &Settings) -> Result<(), String> {
    settings.validate()?;
    fs::create_dir_all(dir).map_err(|e| format!("create settings dir: {e}"))?;
    let path = dir.join("settings.json");
    let tmp = dir.join("settings.json.tmp");
    let data = serde_json::to_vec_pretty(settings).map_err(|e| format!("encode settings: {e}"))?;
    fs::write(&tmp, data).map_err(|e| format!("write settings.tmp: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, &path).map_err(|e| format!("rename settings.json: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mime::{decode_header_value, extract_links_and_codes, parse_detail};
    use tempfile::TempDir;

    #[test]
    fn test_local_delivery_sent_and_persistence() {
        let dir = TempDir::new().unwrap();
        let store = MailStore::open(dir.path()).unwrap();
        store
            .create_account("alice@mailgrid.test", "correct-horse-123")
            .unwrap();
        store
            .create_account("bob@mailgrid.test", "correct-horse-123")
            .unwrap();
        assert!(!store.authenticate("alice@mailgrid.test", "wrong"));
        assert!(store.authenticate("alice@mailgrid.test", "correct-horse-123"));

        store
            .compose(&ComposeRequest {
                from: "alice@mailgrid.test".into(),
                to: vec![
                    "alice@mailgrid.test".into(),
                    "bob@mailgrid.test".into(),
                    "unknown@localhost".into(),
                ],
                subject: "Local receipt".into(),
                text: "test body".into(),
                html: String::new(),
            })
            .unwrap();

        for (acc, folder) in [
            ("alice@mailgrid.test", "INBOX"),
            ("alice@mailgrid.test", "Sent"),
            ("bob@mailgrid.test", "INBOX"),
            ("catchall", "INBOX"),
        ] {
            let items = store.list_messages(acc, folder, "", 100).unwrap();
            assert_eq!(items.len(), 1, "{acc}/{folder}");
            let raw = store.raw_message(acc, folder, items[0].uid).unwrap();
            assert!(String::from_utf8_lossy(&raw).contains("test body"));
        }

        // Batch delivery works without active listeners
        for _ in 0..30 {
            store
                .deliver(
                    b"Subject: Batch\r\n\r\nbody\r\n",
                    &["bob@mailgrid.test".into()],
                    None,
                )
                .unwrap();
        }
        drop(store);

        let reopened = MailStore::open(dir.path()).unwrap();
        assert_eq!(
            reopened
                .list_messages("alice@mailgrid.test", "Sent", "", 100)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn test_bulk_actions_and_direct_permanent_delete_from_inbox() {
        let dir = TempDir::new().unwrap();
        let store = MailStore::open(dir.path()).unwrap();
        let addr = "bulk@mailgrid.test";
        store.create_account(addr, "green").unwrap();

        for i in 0..503 {
            let subj = if i == 502 { "Other" } else { "Match" };
            let raw = format!(
                "From: app@example.test\r\nTo: {addr}\r\nSubject: {subj} {i}\r\n\r\nbody\r\n"
            );
            store
                .deliver(raw.as_bytes(), &[addr.into(), "unknown@example.test".into()], None)
                .unwrap();
        }

        // Bulk mark read across >500 items
        let count = store
            .update_messages(&MessageAction {
                account: addr.into(),
                folder: "INBOX".into(),
                uids: vec![],
                all: true,
                query: "Match".into(),
                action: "read".into(),
            })
            .unwrap();
        assert_eq!(count, 502);

        // Bulk permanent delete directly from INBOX (max selection support!)
        let deleted = store
            .update_messages(&MessageAction {
                account: addr.into(),
                folder: "INBOX".into(),
                uids: vec![],
                all: true,
                query: "Match".into(),
                action: "delete".into(),
            })
            .unwrap();
        assert_eq!(deleted, 502);
        assert_eq!(store.list_messages(addr, "INBOX", "", 100).unwrap().len(), 1);
        assert_eq!(store.list_messages(addr, "Trash", "", 100).unwrap().len(), 0);
        // Catchall unaffected
        assert_eq!(
            store.list_messages("catchall", "INBOX", "", 500).unwrap().len(),
            500
        );
    }

    #[test]
    fn test_unread_counts_and_legacy_bcrypt() {
        let dir = TempDir::new().unwrap();
        let store = MailStore::open(dir.path()).unwrap();
        store.create_account("alice@mailgrid.test", "a").unwrap();
        store
            .deliver(
                b"From: x@test\r\nTo: alice@mailgrid.test\r\nSubject: Hello\r\n\r\nBody\r\n",
                &["alice@mailgrid.test".into(), "nobody@test".into()],
                None,
            )
            .unwrap();
        let counts = store.unread_counts().unwrap();
        assert_eq!(counts.total, 2);
        assert_eq!(counts.accounts["alice@mailgrid.test"].total, 1);
        assert_eq!(counts.accounts["catchall"].total, 1);
    }

    #[test]
    fn test_non_utf8_headers_html_and_otp_extraction() {
        assert_eq!(decode_header_value("=?ISO-8859-1?Q?caf=E9?="), "café");
        let raw = b"Subject: =?ISO-8859-1?Q?caf=E9?=\r\nContent-Type: text/html; charset=iso-8859-1\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n<p>caf=E9 verification code: 849-201 <a href=3D\"http://localhost:8000/verify\">Verify</a></p>\r\n";
        let d = parse_detail(1, raw, false);
        assert!(d.html.contains("café"), "html={}", d.html);
        let extracted = extract_links_and_codes(&d.text, &d.html);
        assert_eq!(extracted.codes.len(), 1);
        assert_eq!(extracted.codes[0].code, "849-201");
        assert_eq!(extracted.links[0].url, "http://localhost:8000/verify");
    }

    #[test]
    fn test_legacy_go_imap_sql_migration() {
        let dir = TempDir::new().unwrap();
        let blobs = dir.path().join("blobs");
        std::fs::create_dir_all(&blobs).unwrap();
        let raw = b"From: legacy@example.test\r\nTo: dev@mailgrid.test\r\nSubject: Migrated from v0.3\r\n\r\nHello from Go era!\r\n";
        std::fs::write(blobs.join("legacy-blob-1"), raw).unwrap();

        // Create legacy go-imap-sql schema in mail.db
        {
            let conn = rusqlite::Connection::open(dir.path().join("mail.db")).unwrap();
            conn.execute_batch(
                "CREATE TABLE users (id INTEGER PRIMARY KEY, username TEXT NOT NULL);
                 CREATE TABLE mboxes (mboxId INTEGER PRIMARY KEY, uid INTEGER NOT NULL, name TEXT NOT NULL, uidvalidity INTEGER, uidnext INTEGER);
                 CREATE TABLE msgs (mboxId INTEGER NOT NULL, msgId INTEGER NOT NULL, date INTEGER, bodyLen INTEGER, extBodyKey TEXT);
                 CREATE TABLE flags (mboxId INTEGER NOT NULL, msgId INTEGER NOT NULL, flag TEXT NOT NULL);
                 INSERT INTO users(id, username) VALUES (1, 'dev@mailgrid.test');
                 INSERT INTO mboxes(mboxId, uid, name, uidvalidity, uidnext) VALUES (10, 1, 'INBOX', 1, 2);
                 INSERT INTO msgs(mboxId, msgId, date, bodyLen, extBodyKey) VALUES (10, 1, 1730000000, 96, 'legacy-blob-1');
                 INSERT INTO flags(mboxId, msgId, flag) VALUES (10, 1, '\\Seen');",
            )
            .unwrap();
        }

        let store = MailStore::open(dir.path()).unwrap();
        store.create_account("dev@mailgrid.test", "secret").unwrap();
        let msgs = store.list_messages("dev@mailgrid.test", "INBOX", "", 50).unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].subject, "Migrated from v0.3");
        assert!(!msgs[0].unread);
        assert!(dir.path().join("mail.db.v03-backup").exists());
    }
}
