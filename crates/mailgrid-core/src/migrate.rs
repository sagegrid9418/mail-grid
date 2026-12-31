use crate::mime::parse_metadata;
use rusqlite::{params, Connection, OpenFlags};
use std::fs;
use std::path::Path;

/// Non-destructively imports legacy `go-imap-sql` (`mail.db` + `blobs/`) into `mailgrid.db`
/// on first run against an existing v0.3.x profile, then renames `mail.db` -> `mail.db.v03-backup`.
pub fn migrate_legacy_go_imap_sql(data_dir: &Path, dest: &mut Connection) -> Result<usize, String> {
    let legacy_path = data_dir.join("mail.db");
    if !legacy_path.exists() {
        return Ok(0);
    }

    let already_done: i64 = dest
        .query_row(
            "SELECT COUNT(*) FROM meta WHERE key = 'legacy_go_imap_sql_migrated'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if already_done > 0 {
        return Ok(0);
    }

    let legacy = Connection::open_with_flags(&legacy_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("open legacy mail.db: {e}"))?;

    // Check if standard go-imap-sql tables exist (`users`, `mboxes`, `msgs`, `flags`)
    let has_tables: i64 = legacy
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('users','mboxes','msgs')",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if has_tables < 3 {
        return Ok(0);
    }

    let blobs_dir = data_dir.join("blobs");
    let tx = dest
        .transaction()
        .map_err(|e| format!("begin migration tx: {e}"))?;

    let mut imported_count = 0usize;

    let mut mbox_stmt = legacy
        .prepare(
            "SELECT u.username, m.mboxId, m.name, m.uidvalidity, m.uidnext
             FROM mboxes m JOIN users u ON u.id = m.uid",
        )
        .map_err(|e| format!("prepare legacy mboxes: {e}"))?;

    let mboxes = mbox_stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3).unwrap_or(1) as u32,
                r.get::<_, i64>(4).unwrap_or(1) as u32,
            ))
        })
        .map_err(|e| format!("query legacy mboxes: {e}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("read legacy mboxes: {e}"))?;

    let mut msg_stmt = legacy
        .prepare(
            "SELECT msgId, date, bodyLen, extBodyKey
             FROM msgs WHERE mboxId = ?1 ORDER BY msgId ASC",
        )
        .map_err(|e| format!("prepare legacy msgs: {e}"))?;

    let mut flag_stmt = legacy
        .prepare("SELECT flag FROM flags WHERE mboxId = ?1 AND msgId = ?2")
        .ok();

    for (username, legacy_mbox_id, folder_name, uid_validity, uid_next) in mboxes {
        let account = username.to_ascii_lowercase();
        tx.execute(
            "INSERT OR IGNORE INTO mailboxes(account, name, uid_validity, uid_next) VALUES(?1, ?2, ?3, ?4)",
            params![account, folder_name, uid_validity.max(1), uid_next.max(1)],
        )
        .map_err(|e| format!("insert migrated mailbox: {e}"))?;

        let new_mbox_id: i64 = tx
            .query_row(
                "SELECT id FROM mailboxes WHERE account = ?1 AND name = ?2",
                params![account, folder_name],
                |r| r.get(0),
            )
            .map_err(|e| format!("lookup migrated mailbox: {e}"))?;

        let rows = msg_stmt
            .query_map(params![legacy_mbox_id], |r| {
                Ok((
                    r.get::<_, i64>(0)? as u32,
                    r.get::<_, i64>(1).unwrap_or(0),
                    r.get::<_, i64>(2).unwrap_or(0) as u32,
                    r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                ))
            })
            .map_err(|e| format!("query legacy msgs: {e}"))?;

        let mut max_uid = 0u32;
        for row in rows {
            let Ok((uid, internal_date, size, ext_key)) = row else {
                continue;
            };
            if ext_key.is_empty() {
                continue;
            }
            let blob_path = blobs_dir.join(&ext_key);
            let Ok(raw) = fs::read(&blob_path) else {
                continue;
            };

            let mut flags = Vec::new();
            if let Some(ref mut fs_stmt) = flag_stmt {
                if let Ok(flag_rows) = fs_stmt.query_map(params![legacy_mbox_id, uid as i64], |r| {
                    r.get::<_, String>(0)
                }) {
                    for f in flag_rows.flatten() {
                        flags.push(f);
                    }
                }
            }

            let meta = parse_metadata(&raw);
            let flags_json = serde_json::to_string(&flags).unwrap_or_else(|_| "[]".to_string());
            let actual_size = if size == 0 { raw.len() as u32 } else { size };

            tx.execute(
                "INSERT OR IGNORE INTO messages
                 (mailbox_id, uid, blob_key, size, internal_date, flags, subject, from_addr, to_addr, delivered_to, text_body)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    new_mbox_id,
                    uid,
                    ext_key,
                    actual_size,
                    internal_date,
                    flags_json,
                    meta.subject,
                    meta.from,
                    meta.to,
                    meta.delivered_to,
                    meta.text_preview
                ],
            )
            .map_err(|e| format!("insert migrated message: {e}"))?;

            max_uid = max_uid.max(uid);
            imported_count += 1;
        }

        if max_uid >= uid_next {
            let _ = tx.execute(
                "UPDATE mailboxes SET uid_next = ?1 WHERE id = ?2",
                params![max_uid + 1, new_mbox_id],
            );
        }
    }

    tx.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES('legacy_go_imap_sql_migrated', ?1)",
        params![chrono::Utc::now().to_rfc3339()],
    )
    .map_err(|e| format!("mark migration meta: {e}"))?;

    tx.commit()
        .map_err(|e| format!("commit migration tx: {e}"))?;
    drop(flag_stmt);
    drop(msg_stmt);
    drop(mbox_stmt);
    drop(legacy);

    let backup_path = data_dir.join("mail.db.v03-backup");
    if !backup_path.exists() {
        let _ = fs::rename(&legacy_path, &backup_path);
    }

    Ok(imported_count)
}
