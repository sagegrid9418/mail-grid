use base64::Engine;
use chrono::{DateTime, Utc};
use mailgrid_core::{mime::extract_headers_raw, MailStore, StoredMessageRow, MAX_MESSAGE_BYTES};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{timeout, Duration};

pub async fn serve_imap(listener: TcpListener, store: Arc<MailStore>) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let s = store.clone();
                tokio::spawn(async move {
                    let _ = handle_imap(stream, s).await;
                });
            }
            Err(_) => break,
        }
    }
}

async fn send_line(w: &mut tokio::net::tcp::OwnedWriteHalf, line: &str) -> std::io::Result<()> {
    w.write_all(line.as_bytes()).await?;
    w.write_all(b"\r\n").await?;
    w.flush().await
}

/// Reads an IMAP command including any `{N}\r\n<N bytes>` synchronizing literals.
async fn read_imap_command(
    reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
) -> std::io::Result<Option<(String, Vec<Vec<u8>>)>> {
    let mut full_line = String::new();
    let mut literals: Vec<Vec<u8>> = Vec::new();
    loop {
        let mut buf = Vec::new();
        let n = match timeout(Duration::from_secs(1800), reader.read_until(b'\n', &mut buf)).await {
            Ok(Ok(n)) => n,
            _ => return Ok(None),
        };
        if n == 0 {
            return Ok(None);
        }
        let line = String::from_utf8_lossy(&buf)
            .trim_end_matches('\n')
            .trim_end_matches('\r')
            .to_string();
        full_line.push_str(&line);

        // Check if line ends with `{digits}` or `{digits+}`
        if let Some(open) = line.rfind('{') {
            if line.ends_with('}') && open < line.len() - 2 {
                let inside = &line[open + 1..line.len() - 1];
                let non_sync = inside.ends_with('+');
                let num_str = inside.trim_end_matches('+');
                if let Ok(len) = num_str.parse::<usize>() {
                    if len > MAX_MESSAGE_BYTES {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "literal too large",
                        ));
                    }
                    if !non_sync {
                        send_line(writer, "+ Ready for literal data").await?;
                    }
                    let mut lit = vec![0u8; len];
                    reader.read_exact(&mut lit).await?;
                    let idx = literals.len();
                    literals.push(lit);
                    full_line.truncate(full_line.len() - (line.len() - open));
                    full_line.push_str(&format!("\x01LIT:{idx}\x01"));
                    continue;
                }
            }
        }
        break;
    }
    Ok(Some((full_line, literals)))
}

fn tokenize_imap(line: &str, literals: &[Vec<u8>]) -> Vec<String> {
    let mut out = Vec::new();
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && chars[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        if chars[i] == '"' {
            i += 1;
            let mut s = String::new();
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    i += 1;
                }
                s.push(chars[i]);
                i += 1;
            }
            if i < chars.len() {
                i += 1;
            }
            out.push(s);
        } else if chars[i] == '(' {
            let mut depth = 1usize;
            let start = i;
            i += 1;
            while i < chars.len() && depth > 0 {
                if chars[i] == '(' {
                    depth += 1;
                } else if chars[i] == ')' {
                    depth -= 1;
                }
                i += 1;
            }
            out.push(chars[start..i].iter().collect());
        } else if chars[i] == '\x01' {
            let start = i + 1;
            i += 1;
            while i < chars.len() && chars[i] != '\x01' {
                i += 1;
            }
            let marker: String = chars[start..i].iter().collect();
            if i < chars.len() {
                i += 1;
            }
            if let Some(num) = marker.strip_prefix("LIT:") {
                if let Ok(idx) = num.parse::<usize>() {
                    if let Some(bytes) = literals.get(idx) {
                        out.push(String::from_utf8_lossy(bytes).into_owned());
                        continue;
                    }
                }
            }
            out.push(marker);
        } else {
            let start = i;
            while i < chars.len() && !chars[i].is_ascii_whitespace() {
                if chars[i] == '[' {
                    while i < chars.len() && chars[i] != ']' {
                        i += 1;
                    }
                }
                if i < chars.len() {
                    i += 1;
                }
            }
            out.push(chars[start..i].iter().collect());
        }
    }
    out
}

fn quote_imap(s: &str) -> String {
    format!(
        "\"{}\"",
        s.replace('\\', "\\\\").replace('"', "\\\"")
    )
}

fn nil_or_quoted(s: &str) -> String {
    if s.is_empty() {
        "NIL".to_string()
    } else {
        quote_imap(s)
    }
}

fn format_imap_address(addr: &str) -> String {
    let trimmed = addr.trim();
    if trimmed.is_empty() {
        return "NIL".to_string();
    }
    let email = if let (Some(a), Some(b)) = (trimmed.find('<'), trimmed.rfind('>')) {
        &trimmed[a + 1..b]
    } else {
        trimmed
    };
    let mut parts = email.splitn(2, '@');
    let local = parts.next().unwrap_or("");
    let domain = parts.next().unwrap_or("");
    format!("((NIL NIL {} {}))", quote_imap(local), quote_imap(domain))
}

fn format_internal_date(ts: i64) -> String {
    let dt = DateTime::<Utc>::from_timestamp(ts, 0).unwrap_or_else(Utc::now);
    dt.format("\"%d-%b-%Y %H:%M:%S +0000\"").to_string()
}

fn parse_seq_set(spec: &str, rows: &[StoredMessageRow], is_uid: bool) -> Vec<(usize, StoredMessageRow)> {
    let max_val: u32 = if is_uid {
        rows.last().map(|r| r.uid).unwrap_or(0)
    } else {
        rows.len() as u32
    };
    if max_val == 0 {
        return Vec::new();
    }
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((a, b)) = part.split_once(':') {
            let start = if a == "*" { max_val } else { a.parse::<u32>().unwrap_or(1) };
            let end = if b == "*" { max_val } else { b.parse::<u32>().unwrap_or(max_val) };
            ranges.push((start.min(end), start.max(end)));
        } else {
            let val = if part == "*" { max_val } else { part.parse::<u32>().unwrap_or(0) };
            if val > 0 {
                ranges.push((val, val));
            }
        }
    }
    rows.iter()
        .enumerate()
        .filter_map(|(idx, row)| {
            let seq = (idx + 1) as u32;
            let key = if is_uid { row.uid } else { seq };
            if ranges.iter().any(|&(lo, hi)| key >= lo && key <= hi) {
                Some((idx + 1, row.clone()))
            } else {
                None
            }
        })
        .collect()
}

fn matches_mailbox_pattern(name: &str, pattern: &str) -> bool {
    if pattern == "*" || pattern == "%" || pattern.is_empty() {
        return true;
    }
    if let Some(prefix) = pattern.strip_suffix('*').or_else(|| pattern.strip_suffix('%')) {
        return name.to_ascii_lowercase().starts_with(&prefix.to_ascii_lowercase());
    }
    name.eq_ignore_ascii_case(pattern)
}

fn format_envelope(row: &StoredMessageRow) -> String {
    let date = format_internal_date(row.internal_date);
    let subj = nil_or_quoted(&row.subject);
    let from = format_imap_address(&row.from);
    let to = format_imap_address(&row.to);
    format!("({date} {subj} {from} {from} {from} {to} NIL NIL NIL NIL)")
}

async fn handle_imap(stream: TcpStream, store: Arc<MailStore>) -> std::io::Result<()> {
    let (read_half, mut writer) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    send_line(
        &mut writer,
        "* OK [CAPABILITY IMAP4rev1 AUTH=PLAIN MOVE IDLE UIDPLUS] Mail Grid local IMAP ready",
    )
    .await?;

    let mut authed_user: Option<String> = None;
    let mut selected_folder: Option<String> = None;
    let mut read_only = false;

    while let Some((raw_line, literals)) = read_imap_command(&mut reader, &mut writer).await? {
        let tokens = tokenize_imap(&raw_line, &literals);
        if tokens.len() < 2 {
            continue;
        }
        let tag = tokens[0].clone();
        let mut cmd_idx = 1usize;
        let is_uid = tokens[cmd_idx].eq_ignore_ascii_case("UID");
        if is_uid {
            cmd_idx += 1;
            if cmd_idx >= tokens.len() {
                send_line(&mut writer, &format!("{tag} BAD Missing UID subcommand")).await?;
                continue;
            }
        }
        let cmd = tokens[cmd_idx].to_ascii_uppercase();
        let args = &tokens[cmd_idx + 1..];

        match cmd.as_str() {
            "CAPABILITY" => {
                send_line(
                    &mut writer,
                    "* CAPABILITY IMAP4rev1 AUTH=PLAIN MOVE IDLE UIDPLUS",
                )
                .await?;
                send_line(&mut writer, &format!("{tag} OK CAPABILITY completed")).await?;
            }
            "NOOP" | "CHECK" => {
                if let (Some(ref user), Some(ref folder)) = (&authed_user, &selected_folder) {
                    if let Ok(st) = store.mailbox_status(user, folder) {
                        send_line(&mut writer, &format!("* {} EXISTS", st.exists)).await?;
                    }
                }
                send_line(&mut writer, &format!("{tag} OK {cmd} completed")).await?;
            }
            "ID" => {
                send_line(&mut writer, "* ID (\"name\" \"Mail Grid\" \"version\" \"0.4.0\")").await?;
                send_line(&mut writer, &format!("{tag} OK ID completed")).await?;
            }
            "LOGOUT" => {
                send_line(&mut writer, "* BYE Mail Grid IMAP signing off").await?;
                send_line(&mut writer, &format!("{tag} OK LOGOUT completed")).await?;
                return Ok(());
            }
            "LOGIN" => {
                if args.len() < 2 {
                    send_line(&mut writer, &format!("{tag} BAD LOGIN requires username and password")).await?;
                    continue;
                }
                let username = args[0].trim().to_ascii_lowercase();
                let password = &args[1];
                if store.authenticate(&username, password) {
                    authed_user = Some(username);
                    send_line(&mut writer, &format!("{tag} OK LOGIN completed")).await?;
                } else {
                    send_line(&mut writer, &format!("{tag} NO Invalid credentials")).await?;
                }
            }
            "AUTHENTICATE" => {
                let mech = args.first().map(|s| s.to_ascii_uppercase()).unwrap_or_default();
                if mech != "PLAIN" {
                    send_line(&mut writer, &format!("{tag} NO Unsupported mechanism")).await?;
                    continue;
                }
                let b64 = if let Some(init) = args.get(1) {
                    init.clone()
                } else {
                    send_line(&mut writer, "+ ").await?;
                    let mut buf = Vec::new();
                    if reader.read_until(b'\n', &mut buf).await? == 0 {
                        return Ok(());
                    }
                    String::from_utf8_lossy(&buf).trim().to_string()
                };
                if let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(&b64) {
                    let parts: Vec<&[u8]> = decoded.split(|&b| b == 0).collect();
                    if parts.len() == 3 {
                        let user = String::from_utf8_lossy(parts[1]).to_ascii_lowercase();
                        let pass = String::from_utf8_lossy(parts[2]).into_owned();
                        if store.authenticate(&user, &pass) {
                            authed_user = Some(user);
                            send_line(&mut writer, &format!("{tag} OK AUTHENTICATE completed")).await?;
                            continue;
                        }
                    }
                }
                send_line(&mut writer, &format!("{tag} NO Authentication failed")).await?;
            }
            _ => {
                let Some(ref user) = authed_user else {
                    send_line(&mut writer, &format!("{tag} NO Authenticate first")).await?;
                    continue;
                };
                match cmd.as_str() {
                    "LIST" | "LSUB" => {
                        let pattern = args.get(1).map(|s| s.as_str()).unwrap_or("*");
                        if pattern.is_empty() {
                            send_line(&mut writer, &format!("* {cmd} (\\Noselect) \"/\" \"\"")).await?;
                        } else if let Ok(folders) = store.list_folders(user) {
                            for name in folders {
                                if !matches_mailbox_pattern(&name, pattern) {
                                    continue;
                                }
                                let special = if name.eq_ignore_ascii_case("Sent") {
                                    "\\HasNoChildren \\Sent"
                                } else if name.eq_ignore_ascii_case("Trash") {
                                    "\\HasNoChildren \\Trash"
                                } else {
                                    "\\HasNoChildren"
                                };
                                send_line(
                                    &mut writer,
                                    &format!("* {cmd} ({special}) \"/\" {}", quote_imap(&name)),
                                )
                                .await?;
                            }
                        }
                        send_line(&mut writer, &format!("{tag} OK {cmd} completed")).await?;
                    }
                    "SUBSCRIBE" | "UNSUBSCRIBE" => {
                        send_line(&mut writer, &format!("{tag} OK {cmd} completed")).await?;
                    }
                    "CREATE" => {
                        let Some(name) = args.first() else {
                            send_line(&mut writer, &format!("{tag} BAD Missing mailbox name")).await?;
                            continue;
                        };
                        match store.create_mailbox(user, name) {
                            Ok(()) => send_line(&mut writer, &format!("{tag} OK CREATE completed")).await?,
                            Err(e) => send_line(&mut writer, &format!("{tag} NO {e}")).await?,
                        }
                    }
                    "DELETE" => {
                        let Some(name) = args.first() else {
                            send_line(&mut writer, &format!("{tag} BAD Missing mailbox name")).await?;
                            continue;
                        };
                        match store.delete_mailbox(user, name) {
                            Ok(()) => send_line(&mut writer, &format!("{tag} OK DELETE completed")).await?,
                            Err(e) => send_line(&mut writer, &format!("{tag} NO {e}")).await?,
                        }
                    }
                    "RENAME" => {
                        if args.len() < 2 {
                            send_line(&mut writer, &format!("{tag} BAD RENAME needs old and new")).await?;
                            continue;
                        }
                        match store.rename_mailbox(user, &args[0], &args[1]) {
                            Ok(()) => send_line(&mut writer, &format!("{tag} OK RENAME completed")).await?,
                            Err(e) => send_line(&mut writer, &format!("{tag} NO {e}")).await?,
                        }
                    }
                    "STATUS" => {
                        if args.len() < 2 {
                            send_line(&mut writer, &format!("{tag} BAD STATUS args missing")).await?;
                            continue;
                        }
                        match store.mailbox_status(user, &args[0]) {
                            Ok(st) => {
                                let req = args[1].to_ascii_uppercase();
                                let mut parts = Vec::new();
                                if req.contains("MESSAGES") {
                                    parts.push(format!("MESSAGES {}", st.exists));
                                }
                                if req.contains("RECENT") {
                                    parts.push(format!("RECENT {}", st.recent));
                                }
                                if req.contains("UIDNEXT") {
                                    parts.push(format!("UIDNEXT {}", st.uid_next));
                                }
                                if req.contains("UIDVALIDITY") {
                                    parts.push(format!("UIDVALIDITY {}", st.uid_validity));
                                }
                                if req.contains("UNSEEN") {
                                    parts.push(format!("UNSEEN {}", st.unseen));
                                }
                                send_line(
                                    &mut writer,
                                    &format!("* STATUS {} ({})", quote_imap(&st.name), parts.join(" ")),
                                )
                                .await?;
                                send_line(&mut writer, &format!("{tag} OK STATUS completed")).await?;
                            }
                            Err(e) => send_line(&mut writer, &format!("{tag} NO {e}")).await?,
                        }
                    }
                    "SELECT" | "EXAMINE" => {
                        let Some(folder) = args.first() else {
                            send_line(&mut writer, &format!("{tag} BAD Missing mailbox")).await?;
                            continue;
                        };
                        match store.mailbox_status(user, folder) {
                            Ok(st) => {
                                selected_folder = Some(st.name.clone());
                                read_only = cmd == "EXAMINE";
                                send_line(&mut writer, &format!("* {} EXISTS", st.exists)).await?;
                                send_line(&mut writer, "* 0 RECENT").await?;
                                send_line(&mut writer, "* FLAGS (\\Answered \\Flagged \\Deleted \\Seen \\Draft)").await?;
                                send_line(&mut writer, "* OK [PERMANENTFLAGS (\\Answered \\Flagged \\Deleted \\Seen \\Draft \\*)]").await?;
                                send_line(&mut writer, &format!("* OK [UIDVALIDITY {}]", st.uid_validity)).await?;
                                send_line(&mut writer, &format!("* OK [UIDNEXT {}]", st.uid_next)).await?;
                                if let Some(first) = st.first_unseen {
                                    send_line(&mut writer, &format!("* OK [UNSEEN {}]", first)).await?;
                                }
                                let mode = if read_only { "READ-ONLY" } else { "READ-WRITE" };
                                send_line(&mut writer, &format!("{tag} OK [{mode}] {cmd} completed")).await?;
                            }
                            Err(e) => send_line(&mut writer, &format!("{tag} NO {e}")).await?,
                        }
                    }
                    "APPEND" => {
                        if args.len() < 2 {
                            send_line(&mut writer, &format!("{tag} BAD APPEND syntax")).await?;
                            continue;
                        }
                        let folder = &args[0];
                        let mut flags = Vec::new();
                        for a in &args[1..args.len() - 1] {
                            if a.starts_with('(') && a.ends_with(')') {
                                flags = a[1..a.len() - 1]
                                    .split_whitespace()
                                    .map(|s| s.to_string())
                                    .collect();
                            }
                        }
                        let raw_bytes = literals
                            .last()
                            .cloned()
                            .unwrap_or_else(|| args.last().unwrap().as_bytes().to_vec());
                        match store.append_message(user, folder, &raw_bytes, flags, None) {
                            Ok(_) => send_line(&mut writer, &format!("{tag} OK APPEND completed")).await?,
                            Err(e) => send_line(&mut writer, &format!("{tag} NO {e}")).await?,
                        }
                    }
                    "IDLE" => {
                        send_line(&mut writer, "+ idling").await?;
                        let mut rx = store.subscribe();
                        let mut done_buf = Vec::new();
                        loop {
                            tokio::select! {
                                res = reader.read_until(b'\n', &mut done_buf) => {
                                    match res {
                                        Ok(0) | Err(_) => return Ok(()),
                                        Ok(_) => {
                                            let s = String::from_utf8_lossy(&done_buf).trim().to_ascii_uppercase();
                                            done_buf.clear();
                                            if s == "DONE" {
                                                break;
                                            }
                                        }
                                    }
                                }
                                Ok(_) = rx.recv() => {
                                    if let Some(ref folder) = selected_folder {
                                        if let Ok(st) = store.mailbox_status(user, folder) {
                                            let _ = send_line(&mut writer, &format!("* {} EXISTS", st.exists)).await;
                                        }
                                    }
                                }
                            }
                        }
                        send_line(&mut writer, &format!("{tag} OK IDLE terminated")).await?;
                    }
                    "SEARCH" => {
                        let Some(ref folder) = selected_folder else {
                            send_line(&mut writer, &format!("{tag} NO Select a mailbox first")).await?;
                            continue;
                        };
                        let rows = store.list_mailbox_rows(user, folder).unwrap_or_default();
                        let criteria: Vec<String> = args.iter().map(|s| s.to_ascii_uppercase()).collect();
                        let mut matched = Vec::new();
                        for (idx, row) in rows.iter().enumerate() {
                            let mut ok = true;
                            let mut ci = 0;
                            while ci < criteria.len() {
                                match criteria[ci].as_str() {
                                    "ALL" => {}
                                    "SEEN" => ok &= row.flags.iter().any(|f| f.eq_ignore_ascii_case("\\Seen")),
                                    "UNSEEN" => ok &= !row.flags.iter().any(|f| f.eq_ignore_ascii_case("\\Seen")),
                                    "DELETED" => ok &= row.flags.iter().any(|f| f.eq_ignore_ascii_case("\\Deleted")),
                                    "UNDELETED" => ok &= !row.flags.iter().any(|f| f.eq_ignore_ascii_case("\\Deleted")),
                                    "FLAGGED" => ok &= row.flags.iter().any(|f| f.eq_ignore_ascii_case("\\Flagged")),
                                    "ANSWERED" => ok &= row.flags.iter().any(|f| f.eq_ignore_ascii_case("\\Answered")),
                                    "SUBJECT" if ci + 1 < args.len() => {
                                        ci += 1;
                                        ok &= row.subject.to_lowercase().contains(&args[ci].to_lowercase());
                                    }
                                    "FROM" if ci + 1 < args.len() => {
                                        ci += 1;
                                        ok &= row.from.to_lowercase().contains(&args[ci].to_lowercase());
                                    }
                                    "TO" if ci + 1 < args.len() => {
                                        ci += 1;
                                        ok &= row.to.to_lowercase().contains(&args[ci].to_lowercase());
                                    }
                                    "TEXT" | "BODY" if ci + 1 < args.len() => {
                                        ci += 1;
                                        let q = args[ci].to_lowercase();
                                        let raw_match = store
                                            .raw_message(user, folder, row.uid)
                                            .map(|b| String::from_utf8_lossy(&b).to_lowercase().contains(&q))
                                            .unwrap_or(false);
                                        ok &= raw_match;
                                    }
                                    "CHARSET" if ci + 1 < args.len() => {
                                        ci += 1;
                                    }
                                    _ => {}
                                }
                                ci += 1;
                            }
                            if ok {
                                matched.push(if is_uid { row.uid } else { (idx + 1) as u32 });
                            }
                        }
                        let nums = matched
                            .iter()
                            .map(|n| n.to_string())
                            .collect::<Vec<_>>()
                            .join(" ");
                        if nums.is_empty() {
                            send_line(&mut writer, "* SEARCH").await?;
                        } else {
                            send_line(&mut writer, &format!("* SEARCH {nums}")).await?;
                        }
                        send_line(&mut writer, &format!("{tag} OK SEARCH completed")).await?;
                    }
                    "FETCH" => {
                        let Some(ref folder) = selected_folder else {
                            send_line(&mut writer, &format!("{tag} NO Select a mailbox first")).await?;
                            continue;
                        };
                        if args.len() < 2 {
                            send_line(&mut writer, &format!("{tag} BAD FETCH syntax")).await?;
                            continue;
                        }
                        let rows = store.list_mailbox_rows(user, folder).unwrap_or_default();
                        let targets = parse_seq_set(&args[0], &rows, is_uid);
                        let raw_spec = args[1..].join(" ");
                        let clean_spec = raw_spec
                            .trim()
                            .trim_start_matches('(')
                            .trim_end_matches(')')
                            .to_ascii_uppercase();
                        let items: Vec<&str> = clean_spec.split_whitespace().collect();

                        for (seq, mut row) in targets {
                            let mut response_parts: Vec<Vec<u8>> = Vec::new();
                            let mut want_uid = is_uid;
                            let mut mark_seen = false;

                            let expanded: Vec<String> = items
                                .iter()
                                .flat_map(|&it| match it {
                                    "ALL" => vec!["FLAGS".into(), "INTERNALDATE".into(), "RFC822.SIZE".into(), "ENVELOPE".into()],
                                    "FAST" => vec!["FLAGS".into(), "INTERNALDATE".into(), "RFC822.SIZE".into()],
                                    "FULL" => vec!["FLAGS".into(), "INTERNALDATE".into(), "RFC822.SIZE".into(), "ENVELOPE".into(), "BODY".into()],
                                    other => vec![other.to_string()],
                                })
                                .collect();

                            for item in &expanded {
                                match item.as_str() {
                                    "UID" => {
                                        want_uid = false;
                                        response_parts.push(format!("UID {}", row.uid).into_bytes());
                                    }
                                    "FLAGS" => {
                                        response_parts.push(format!("FLAGS ({})", row.flags.join(" ")).into_bytes());
                                    }
                                    "INTERNALDATE" => {
                                        response_parts.push(format!("INTERNALDATE {}", format_internal_date(row.internal_date)).into_bytes());
                                    }
                                    "RFC822.SIZE" => {
                                        response_parts.push(format!("RFC822.SIZE {}", row.size).into_bytes());
                                    }
                                    "ENVELOPE" => {
                                        response_parts.push(format!("ENVELOPE {}", format_envelope(&row)).into_bytes());
                                    }
                                    "BODYSTRUCTURE" | "BODY" => {
                                        response_parts.push(
                                            format!("{item} (\"TEXT\" \"PLAIN\" (\"CHARSET\" \"UTF-8\") NIL NIL \"8BIT\" {} 1)", row.size).into_bytes(),
                                        );
                                    }
                                    "RFC822" => {
                                        mark_seen = true;
                                        let raw = store.raw_message(user, folder, row.uid).unwrap_or_default();
                                        let mut p = format!("RFC822 {{{}}}\r\n", raw.len()).into_bytes();
                                        p.extend_from_slice(&raw);
                                        response_parts.push(p);
                                    }
                                    "RFC822.HEADER" => {
                                        let raw = store.raw_message(user, folder, row.uid).unwrap_or_default();
                                        let hdr = format!("{}\r\n\r\n", extract_headers_raw(&raw));
                                        let mut p = format!("RFC822.HEADER {{{}}}\r\n", hdr.len()).into_bytes();
                                        p.extend_from_slice(hdr.as_bytes());
                                        response_parts.push(p);
                                    }
                                    s if s.starts_with("BODY.PEEK[") || s.starts_with("BODY[") => {
                                        let is_peek = s.starts_with("BODY.PEEK[");
                                        if !is_peek {
                                            mark_seen = true;
                                        }
                                        let raw = store.raw_message(user, folder, row.uid).unwrap_or_default();
                                        let section_start = s.find('[').unwrap();
                                        let section_end = s.find(']').unwrap_or(s.len());
                                        let section = &s[section_start + 1..section_end];
                                        let payload: Vec<u8> = if section.starts_with("HEADER") {
                                            format!("{}\r\n\r\n", extract_headers_raw(&raw)).into_bytes()
                                        } else if section == "TEXT" {
                                            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                                                raw[pos + 4..].to_vec()
                                            } else {
                                                raw
                                            }
                                        } else {
                                            raw
                                        };
                                        let label = format!("BODY[{section}]");
                                        let mut p = format!("{label} {{{}}}\r\n", payload.len()).into_bytes();
                                        p.extend_from_slice(&payload);
                                        response_parts.push(p);
                                    }
                                    _ => {}
                                }
                            }

                            if mark_seen && !read_only && !row.flags.iter().any(|f| f.eq_ignore_ascii_case("\\Seen")) {
                                let _ = store.update_flags(user, folder, &[row.uid], "add", &["\\Seen".to_string()]);
                                row.flags.push("\\Seen".to_string());
                            }
                            if want_uid {
                                response_parts.insert(0, format!("UID {}", row.uid).into_bytes());
                            }

                            writer.write_all(format!("* {seq} FETCH (").as_bytes()).await?;
                            for (pi, part) in response_parts.iter().enumerate() {
                                if pi > 0 {
                                    writer.write_all(b" ").await?;
                                }
                                writer.write_all(part).await?;
                            }
                            writer.write_all(b")\r\n").await?;
                            writer.flush().await?;
                        }
                        send_line(&mut writer, &format!("{tag} OK FETCH completed")).await?;
                    }
                    "STORE" => {
                        let Some(ref folder) = selected_folder else {
                            send_line(&mut writer, &format!("{tag} NO Select a mailbox first")).await?;
                            continue;
                        };
                        if read_only {
                            send_line(&mut writer, &format!("{tag} NO Mailbox is read-only")).await?;
                            continue;
                        }
                        if args.len() < 3 {
                            send_line(&mut writer, &format!("{tag} BAD STORE syntax")).await?;
                            continue;
                        }
                        let rows = store.list_mailbox_rows(user, folder).unwrap_or_default();
                        let targets = parse_seq_set(&args[0], &rows, is_uid);
                        let action_raw = args[1].to_ascii_uppercase();
                        let silent = action_raw.contains(".SILENT");
                        let mode = if action_raw.starts_with('+') {
                            "add"
                        } else if action_raw.starts_with('-') {
                            "remove"
                        } else {
                            "set"
                        };
                        let flags_raw = args[2..].join(" ");
                        let flags: Vec<String> = flags_raw
                            .trim()
                            .trim_start_matches('(')
                            .trim_end_matches(')')
                            .split_whitespace()
                            .map(|s| s.to_string())
                            .collect();
                        let uids: Vec<u32> = targets.iter().map(|(_, r)| r.uid).collect();
                        match store.update_flags(user, folder, &uids, mode, &flags) {
                            Ok(updated) => {
                                if !silent {
                                    for (seq, row) in &targets {
                                        if let Some((_, new_flags)) = updated.iter().find(|(u, _)| *u == row.uid) {
                                            send_line(
                                                &mut writer,
                                                &format!("* {seq} FETCH (UID {} FLAGS ({}))", row.uid, new_flags.join(" ")),
                                            )
                                            .await?;
                                        }
                                    }
                                }
                                send_line(&mut writer, &format!("{tag} OK STORE completed")).await?;
                            }
                            Err(e) => send_line(&mut writer, &format!("{tag} NO {e}")).await?,
                        }
                    }
                    "COPY" | "MOVE" => {
                        let Some(ref folder) = selected_folder else {
                            send_line(&mut writer, &format!("{tag} NO Select a mailbox first")).await?;
                            continue;
                        };
                        if args.len() < 2 {
                            send_line(&mut writer, &format!("{tag} BAD {cmd} syntax")).await?;
                            continue;
                        }
                        let rows = store.list_mailbox_rows(user, folder).unwrap_or_default();
                        let targets = parse_seq_set(&args[0], &rows, is_uid);
                        let uids: Vec<u32> = targets.iter().map(|(_, r)| r.uid).collect();
                        let dest = &args[1];
                        let res = if cmd == "MOVE" {
                            store.move_messages(user, folder, &uids, dest)
                        } else {
                            store.copy_messages(user, folder, &uids, dest)
                        };
                        match res {
                            Ok(_) => send_line(&mut writer, &format!("{tag} OK {cmd} completed")).await?,
                            Err(e) => send_line(&mut writer, &format!("{tag} NO {e}")).await?,
                        }
                    }
                    "EXPUNGE" => {
                        let Some(ref folder) = selected_folder else {
                            send_line(&mut writer, &format!("{tag} NO Select a mailbox first")).await?;
                            continue;
                        };
                        if read_only {
                            send_line(&mut writer, &format!("{tag} NO Mailbox is read-only")).await?;
                            continue;
                        }
                        let rows = store.list_mailbox_rows(user, folder).unwrap_or_default();
                        let mut expunged_seqs: Vec<usize> = rows
                            .iter()
                            .enumerate()
                            .filter(|(_, r)| r.flags.iter().any(|f| f.eq_ignore_ascii_case("\\Deleted")))
                            .map(|(i, _)| i + 1)
                            .collect();
                        if store.expunge_deleted(user, folder).is_ok() {
                            expunged_seqs.reverse();
                            for seq in expunged_seqs {
                                send_line(&mut writer, &format!("* {seq} EXPUNGE")).await?;
                            }
                        }
                        send_line(&mut writer, &format!("{tag} OK EXPUNGE completed")).await?;
                    }
                    "CLOSE" => {
                        if let Some(ref folder) = selected_folder {
                            if !read_only {
                                let _ = store.expunge_deleted(user, folder);
                            }
                        }
                        selected_folder = None;
                        send_line(&mut writer, &format!("{tag} OK CLOSE completed")).await?;
                    }
                    _ => {
                        send_line(&mut writer, &format!("{tag} BAD Unsupported command {cmd}")).await?;
                    }
                }
            }
        }
    }
    Ok(())
}
