use base64::Engine;
use mailgrid_core::{
    auth::normalize_address, MailStore, MAX_MESSAGE_BYTES, MAX_SMTP_RECIPIENTS,
};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{timeout, Duration};

pub async fn serve_smtp(listener: TcpListener, store: Arc<MailStore>) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let s = store.clone();
                tokio::spawn(async move {
                    let _ = handle_smtp(stream, s).await;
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

async fn read_line_limited(
    reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
    max_len: usize,
) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    match timeout(Duration::from_secs(60), reader.read_until(b'\n', &mut buf)).await {
        Ok(Ok(0)) => Ok(None),
        Ok(Ok(_)) => {
            if buf.len() > max_len {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "line too long",
                ));
            }
            let s = String::from_utf8_lossy(&buf)
                .trim_end_matches('\n')
                .trim_end_matches('\r')
                .to_string();
            Ok(Some(s))
        }
        Ok(Err(e)) => Err(e),
        Err(_) => Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout")),
    }
}

fn extract_bracket_addr(input: &str) -> &str {
    let s = input.trim();
    if let (Some(start), Some(end)) = (s.find('<'), s.rfind('>')) {
        if end > start {
            return &s[start + 1..end];
        }
    }
    s.split_whitespace().next().unwrap_or("")
}

async fn handle_smtp(stream: TcpStream, store: Arc<MailStore>) -> std::io::Result<()> {
    let (read_half, mut writer) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    write_line(&mut writer, "220 mailgrid.test ESMTP Mail Grid ready").await?;

    let mut mail_from: Option<String> = None;
    let mut rcpts: Vec<String> = Vec::new();
    let mut authed_user: Option<String> = None;

    while let Some(line) = read_line_limited(&mut reader, 4096).await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            write_line(&mut writer, "500 Empty command").await?;
            continue;
        }
        let mut split = trimmed.splitn(2, ' ');
        let cmd = split.next().unwrap_or("").to_ascii_uppercase();
        let rest = split.next().unwrap_or("").trim();

        match cmd.as_str() {
            "EHLO" => {
                write_line(&mut writer, "250-mailgrid.test").await?;
                write_line(&mut writer, &format!("250-SIZE {}", MAX_MESSAGE_BYTES)).await?;
                write_line(&mut writer, "250-8BITMIME").await?;
                write_line(&mut writer, "250-SMTPUTF8").await?;
                write_line(&mut writer, "250 AUTH PLAIN LOGIN").await?;
            }
            "HELO" => {
                write_line(&mut writer, "250 mailgrid.test").await?;
            }
            "NOOP" => {
                write_line(&mut writer, "250 OK").await?;
            }
            "RSET" => {
                mail_from = None;
                rcpts.clear();
                write_line(&mut writer, "250 OK").await?;
            }
            "QUIT" => {
                write_line(&mut writer, "221 Bye").await?;
                return Ok(());
            }
            "AUTH" => {
                let mut parts = rest.splitn(2, ' ');
                let mech = parts.next().unwrap_or("").to_ascii_uppercase();
                let initial = parts.next().map(|s| s.trim()).filter(|s| !s.is_empty());

                if mech == "PLAIN" {
                    let b64 = match initial {
                        Some(v) => v.to_string(),
                        None => {
                            write_line(&mut writer, "334 ").await?;
                            match read_line_limited(&mut reader, 4096).await? {
                                Some(v) => v.trim().to_string(),
                                None => return Ok(()),
                            }
                        }
                    };
                    let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(&b64) else {
                        write_line(&mut writer, "535 Authentication failed").await?;
                        continue;
                    };
                    let fields: Vec<&[u8]> = decoded.split(|&b| b == 0).collect();
                    if fields.len() != 3 {
                        write_line(&mut writer, "535 Authentication failed").await?;
                        continue;
                    }
                    let identity = String::from_utf8_lossy(fields[0]).to_ascii_lowercase();
                    let username = String::from_utf8_lossy(fields[1]).to_ascii_lowercase();
                    let password = String::from_utf8_lossy(fields[2]).into_owned();
                    if (!identity.is_empty() && identity != username)
                        || !store.authenticate(&username, &password)
                    {
                        write_line(&mut writer, "535 Authentication failed").await?;
                        continue;
                    }
                    authed_user = Some(username);
                    write_line(&mut writer, "235 Authentication successful").await?;
                } else if mech == "LOGIN" {
                    let user_b64 = match initial {
                        Some(v) => v.to_string(),
                        None => {
                            write_line(&mut writer, "334 VXNlcm5hbWU6").await?;
                            match read_line_limited(&mut reader, 4096).await? {
                                Some(v) => v.trim().to_string(),
                                None => return Ok(()),
                            }
                        }
                    };
                    write_line(&mut writer, "334 UGFzc3dvcmQ6").await?;
                    let Some(pass_b64) = read_line_limited(&mut reader, 4096).await? else {
                        return Ok(());
                    };
                    let u = base64::engine::general_purpose::STANDARD
                        .decode(user_b64.trim())
                        .ok()
                        .map(|b| String::from_utf8_lossy(&b).to_ascii_lowercase());
                    let p = base64::engine::general_purpose::STANDARD
                        .decode(pass_b64.trim())
                        .ok()
                        .map(|b| String::from_utf8_lossy(&b).into_owned());
                    if let (Some(username), Some(password)) = (u, p) {
                        if store.authenticate(&username, &password) {
                            authed_user = Some(username);
                            write_line(&mut writer, "235 Authentication successful").await?;
                            continue;
                        }
                    }
                    write_line(&mut writer, "535 Authentication failed").await?;
                } else {
                    write_line(&mut writer, "504 Unrecognized authentication type").await?;
                }
            }
            "MAIL" => {
                let upper = rest.to_ascii_uppercase();
                if !upper.starts_with("FROM:") {
                    write_line(&mut writer, "501 Syntax: MAIL FROM:<address>").await?;
                    continue;
                }
                let after_from = &rest[5..];
                // Check SIZE= parameter
                let mut size_exceeded = false;
                for token in after_from.split_whitespace() {
                    if let Some(sz) = token
                        .strip_prefix("SIZE=")
                        .or_else(|| token.strip_prefix("size="))
                    {
                        if let Ok(val) = sz.parse::<usize>() {
                            if val > MAX_MESSAGE_BYTES {
                                size_exceeded = true;
                            }
                        }
                    }
                }
                if size_exceeded {
                    write_line(&mut writer, "552 Message exceeds 25 MB limit").await?;
                    continue;
                }
                let addr = extract_bracket_addr(after_from).to_string();
                mail_from = Some(addr);
                rcpts.clear();
                write_line(&mut writer, "250 OK").await?;
            }
            "RCPT" => {
                if mail_from.is_none() {
                    write_line(&mut writer, "503 Send MAIL FROM first").await?;
                    continue;
                }
                let upper = rest.to_ascii_uppercase();
                if !upper.starts_with("TO:") {
                    write_line(&mut writer, "501 Syntax: RCPT TO:<address>").await?;
                    continue;
                }
                if rcpts.len() >= MAX_SMTP_RECIPIENTS {
                    write_line(&mut writer, "452 Too many recipients").await?;
                    continue;
                }
                let addr = extract_bracket_addr(&rest[3..]);
                if normalize_address(addr).is_err() {
                    write_line(&mut writer, "553 Invalid recipient").await?;
                    continue;
                }
                rcpts.push(addr.to_string());
                write_line(&mut writer, "250 OK").await?;
            }
            "DATA" => {
                if mail_from.is_none() || rcpts.is_empty() {
                    write_line(&mut writer, "503 Need MAIL and RCPT before DATA").await?;
                    continue;
                }
                write_line(&mut writer, "354 End data with <CR><LF>.<CR><LF>").await?;
                let mut raw = Vec::new();
                let mut too_large = false;
                loop {
                    let mut line_buf = Vec::new();
                    let n = match timeout(Duration::from_secs(60), reader.read_until(b'\n', &mut line_buf)).await {
                        Ok(Ok(n)) => n,
                        _ => return Ok(()),
                    };
                    if n == 0 {
                        return Ok(());
                    }
                    let stripped = line_buf
                        .strip_suffix(b"\r\n")
                        .or_else(|| line_buf.strip_suffix(b"\n"))
                        .unwrap_or(&line_buf);
                    if stripped == b"." {
                        break;
                    }
                    if !too_large {
                        let content = if stripped.starts_with(b"..") {
                            &stripped[1..]
                        } else {
                            stripped
                        };
                        if raw.len() + content.len() + 2 > MAX_MESSAGE_BYTES {
                            too_large = true;
                        } else {
                            raw.extend_from_slice(content);
                            raw.extend_from_slice(b"\r\n");
                        }
                    }
                }
                if too_large {
                    write_line(&mut writer, "552 Message exceeds 25 MB limit").await?;
                    mail_from = None;
                    rcpts.clear();
                    continue;
                }
                match store.deliver(&raw, &rcpts, authed_user.as_deref()) {
                    Ok(()) => {
                        write_line(&mut writer, "250 OK").await?;
                    }
                    Err(e) if e.contains("header") || e.contains("MIME") => {
                        write_line(&mut writer, &format!("554 Malformed message: {e}")).await?;
                    }
                    Err(e) => {
                        write_line(&mut writer, &format!("451 Local storage failed: {e}")).await?;
                    }
                }
                mail_from = None;
                rcpts.clear();
            }
            _ => {
                write_line(&mut writer, "502 Command not implemented").await?;
            }
        }
    }
    Ok(())
}
