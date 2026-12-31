use mailgrid_core::MailStore;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{timeout, Duration};

struct PopEntry {
    uid: u32,
    size: usize,
    deleted: bool,
}

pub async fn serve_pop3(listener: TcpListener, store: Arc<MailStore>) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let s = store.clone();
                tokio::spawn(async move {
                    let _ = handle_pop3(stream, s).await;
                });
            }
            Err(_) => break,
        }
    }
}

async fn write_line(writer: &mut tokio::net::tcp::OwnedWriteHalf, line: &str) -> std::io::Result<()> {
    writer.write_all(line.as_bytes()).await?;
    writer.write_all(b"\r\n").await?;
    writer.flush().await
}

async fn write_dot_stuffed(
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    raw: &[u8],
) -> std::io::Result<()> {
    let text = String::from_utf8_lossy(raw).replace("\r\n", "\n");
    let trimmed = text.strip_suffix('\n').unwrap_or(&text);
    for line in trimmed.split('\n') {
        if line.starts_with('.') {
            writer.write_all(b".").await?;
        }
        writer.write_all(line.as_bytes()).await?;
        writer.write_all(b"\r\n").await?;
    }
    writer.write_all(b".\r\n").await?;
    writer.flush().await
}

fn top_lines(raw: &[u8], n: usize) -> Vec<u8> {
    let norm = String::from_utf8_lossy(raw).replace("\r\n", "\n");
    let Some((headers, body)) = norm.split_once("\n\n") else {
        return raw.to_vec();
    };
    let lines: Vec<&str> = body.split('\n').take(n).collect();
    format!("{}\n\n{}", headers, lines.join("\n")).into_bytes()
}

fn pop_uid(user: &str, uid: u32) -> String {
    format!("{}-{}", hex::encode(user.as_bytes()), uid)
}

fn pop_lookup(entries: &[PopEntry], arg: &str) -> Option<(usize, u32, usize)> {
    let i: usize = arg.parse().ok()?;
    if i < 1 || i > entries.len() || entries[i - 1].deleted {
        return None;
    }
    Some((i, entries[i - 1].uid, entries[i - 1].size))
}

async fn handle_pop3(stream: TcpStream, store: Arc<MailStore>) -> std::io::Result<()> {
    let (read_half, mut writer) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    write_line(&mut writer, "+OK Mail Grid local POP3 ready").await?;

    let mut user = String::new();
    let mut authed = false;
    let mut entries: Vec<PopEntry> = Vec::new();
    let mut _mailbox_lock: Option<tokio::sync::OwnedMutexGuard<()>> = None;

    loop {
        let mut buf = Vec::new();
        let n = match timeout(Duration::from_secs(600), reader.read_until(b'\n', &mut buf)).await {
            Ok(Ok(n)) => n,
            _ => return Ok(()),
        };
        if n == 0 {
            return Ok(());
        }
        if buf.len() > 4096 {
            write_line(&mut writer, "-ERR command too long").await?;
            return Ok(());
        }
        let raw_line = String::from_utf8_lossy(&buf)
            .trim_end_matches('\n')
            .trim_end_matches('\r')
            .to_string();
        let fields: Vec<&str> = raw_line.split_whitespace().collect();
        if fields.is_empty() {
            write_line(&mut writer, "-ERR empty command").await?;
            continue;
        }
        let cmd = fields[0].to_ascii_uppercase();
        let arg = fields.get(1).copied().unwrap_or("");

        match cmd.as_str() {
            "CAPA" => {
                write_line(&mut writer, "+OK Capabilities follow").await?;
                write_line(&mut writer, "USER").await?;
                write_line(&mut writer, "UIDL").await?;
                write_line(&mut writer, "TOP").await?;
                write_line(&mut writer, "RESP-CODES").await?;
                write_line(&mut writer, "IMPLEMENTATION MailGrid").await?;
                write_line(&mut writer, ".").await?;
            }
            "USER" => {
                if authed {
                    write_line(&mut writer, "-ERR already authenticated").await?;
                    continue;
                }
                let candidate = arg.to_ascii_lowercase();
                if !store.account_exists(&candidate) {
                    user.clear();
                    write_line(&mut writer, "-ERR unknown account").await?;
                } else {
                    user = candidate;
                    write_line(&mut writer, "+OK password required").await?;
                }
            }
            "PASS" => {
                if authed {
                    write_line(&mut writer, "-ERR already authenticated").await?;
                    continue;
                }
                // Preserve leading/trailing spaces in password!
                let Some((_, password)) = raw_line.split_once(' ') else {
                    write_line(&mut writer, "-ERR send USER first").await?;
                    continue;
                };
                if user.is_empty() {
                    write_line(&mut writer, "-ERR send USER first").await?;
                    continue;
                }
                if !store.authenticate(&user, password) {
                    write_line(&mut writer, "-ERR invalid password").await?;
                    continue;
                }
                let lock = store.pop3_lock_for(&user);
                let Ok(guard) = lock.try_lock_owned() else {
                    write_line(&mut writer, "-ERR mailbox is already in use").await?;
                    continue;
                };
                let Ok(rows) = store.list_mailbox_rows(&user, "INBOX") else {
                    write_line(&mut writer, "-ERR mailbox unavailable").await?;
                    continue;
                };
                entries = rows
                    .into_iter()
                    .map(|r| PopEntry {
                        uid: r.uid,
                        size: r.size as usize,
                        deleted: false,
                    })
                    .collect();
                authed = true;
                _mailbox_lock = Some(guard);
                write_line(&mut writer, &format!("+OK {} messages", entries.len())).await?;
            }
            "QUIT" => {
                if authed {
                    for item in &entries {
                        if item.deleted {
                            let _ = store.delete_to_trash(&user, "INBOX", item.uid);
                        }
                    }
                }
                write_line(&mut writer, "+OK goodbye").await?;
                return Ok(());
            }
            _ => {
                if !authed {
                    write_line(&mut writer, "-ERR authenticate first").await?;
                    continue;
                }
                match cmd.as_str() {
                    "NOOP" => write_line(&mut writer, "+OK").await?,
                    "RSET" => {
                        for e in &mut entries {
                            e.deleted = false;
                        }
                        write_line(&mut writer, "+OK").await?;
                    }
                    "STAT" => {
                        let (count, size) = entries.iter().filter(|e| !e.deleted).fold(
                            (0usize, 0usize),
                            |(c, s), e| (c + 1, s + e.size),
                        );
                        write_line(&mut writer, &format!("+OK {} {}", count, size)).await?;
                    }
                    "LIST" | "UIDL" => {
                        if !arg.is_empty() {
                            let Some((i, uid, size)) = pop_lookup(&entries, arg) else {
                                write_line(&mut writer, "-ERR no such message").await?;
                                continue;
                            };
                            if cmd == "LIST" {
                                write_line(&mut writer, &format!("+OK {} {}", i, size)).await?;
                            } else {
                                write_line(&mut writer, &format!("+OK {} {}", i, pop_uid(&user, uid)))
                                    .await?;
                            }
                            continue;
                        }
                        write_line(&mut writer, "+OK message list follows").await?;
                        for (idx, e) in entries.iter().enumerate() {
                            if e.deleted {
                                continue;
                            }
                            if cmd == "LIST" {
                                write_line(&mut writer, &format!("{} {}", idx + 1, e.size)).await?;
                            } else {
                                write_line(
                                    &mut writer,
                                    &format!("{} {}", idx + 1, pop_uid(&user, e.uid)),
                                )
                                .await?;
                            }
                        }
                        write_line(&mut writer, ".").await?;
                    }
                    "DELE" => {
                        let Some((i, _, _)) = pop_lookup(&entries, arg) else {
                            write_line(&mut writer, "-ERR no such message").await?;
                            continue;
                        };
                        entries[i - 1].deleted = true;
                        write_line(&mut writer, "+OK marked for deletion").await?;
                    }
                    "RETR" | "TOP" => {
                        let Some((_, uid, _)) = pop_lookup(&entries, arg) else {
                            write_line(&mut writer, "-ERR no such message").await?;
                            continue;
                        };
                        let Ok(mut raw) = store.raw_message(&user, "INBOX", uid) else {
                            write_line(&mut writer, "-ERR message unavailable").await?;
                            continue;
                        };
                        if cmd == "TOP" {
                            let Some(lines_str) = fields.get(2) else {
                                write_line(&mut writer, "-ERR missing line count").await?;
                                continue;
                            };
                            let Ok(n) = lines_str.parse::<usize>() else {
                                write_line(&mut writer, "-ERR invalid line count").await?;
                                continue;
                            };
                            raw = top_lines(&raw, n);
                        }
                        write_line(&mut writer, &format!("+OK {} octets", raw.len())).await?;
                        write_dot_stuffed(&mut writer, &raw).await?;
                    }
                    _ => write_line(&mut writer, "-ERR unsupported command").await?,
                }
            }
        }
    }
}
