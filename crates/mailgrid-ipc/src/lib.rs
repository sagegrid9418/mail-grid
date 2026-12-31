use mailgrid_core::{
    mime::extract_links_and_codes, ComposeRequest, EngineEvent, MailStore, MessageAction, Ports,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::time::{timeout, Duration};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcRequest {
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcResponse {
    pub id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub fn socket_path(data_dir: &Path) -> PathBuf {
    data_dir.join("mailgrid.sock")
}

pub async fn dispatch_store_method(
    store: &Arc<MailStore>,
    ports: Ports,
    method: &str,
    p: Value,
) -> Result<Value, String> {
    match method {
        "status" => {
            let accounts = store.list_accounts()?;
            let unread = store.unread_counts()?;
            Ok(json!({
                "running": true,
                "ports": ports,
                "accountCount": accounts.len(),
                "unread": unread,
                "dataDir": store.data_dir().to_string_lossy(),
            }))
        }
        "accounts.list" => Ok(serde_json::to_value(store.list_accounts()?).unwrap()),
        "accounts.create" => {
            let address = p.get("address").and_then(|v| v.as_str()).unwrap_or("");
            let password = p.get("password").and_then(|v| v.as_str()).unwrap_or("");
            let (addr, pw) = store.create_account(address, password)?;
            Ok(json!({ "address": addr, "password": pw }))
        }
        "accounts.delete" => {
            let address = p.get("address").and_then(|v| v.as_str()).unwrap_or("");
            store.delete_account(address)?;
            Ok(json!({ "ok": true }))
        }
        "folders.list" => {
            let account = p.get("account").and_then(|v| v.as_str()).unwrap_or("catchall");
            Ok(serde_json::to_value(store.list_folders(account)?).unwrap())
        }
        "messages.list" => {
            let account = p.get("account").and_then(|v| v.as_str()).unwrap_or("catchall");
            let folder = p.get("folder").and_then(|v| v.as_str()).unwrap_or("INBOX");
            let query = p.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let unread_only = p.get("unread_only").and_then(|v| v.as_bool()).unwrap_or(false);
            let limit = p.get("limit").and_then(|v| v.as_u64()).unwrap_or(50) as usize;
            let offset = p.get("offset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let mut items = store.list_messages(account, folder, query, 500)?;
            if unread_only {
                items.retain(|m| m.unread);
            }
            let sliced: Vec<_> = items.into_iter().skip(offset).take(limit.min(500)).collect();
            Ok(serde_json::to_value(sliced).unwrap())
        }
        "messages.search" => {
            let query = p.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let account = p.get("account").and_then(|v| v.as_str());
            let folder = p.get("folder").and_then(|v| v.as_str());
            let limit = p.get("limit").and_then(|v| v.as_u64()).unwrap_or(50) as usize;
            Ok(serde_json::to_value(store.search_messages(query, account, folder, limit)?).unwrap())
        }
        "messages.get" => {
            let account = p.get("account").and_then(|v| v.as_str()).unwrap_or("catchall");
            let folder = p.get("folder").and_then(|v| v.as_str()).unwrap_or("INBOX");
            let uid = p.get("uid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let mark_read = p.get("mark_read").and_then(|v| v.as_bool()).unwrap_or(false);
            let max_chars = p.get("max_body_chars").and_then(|v| v.as_u64()).unwrap_or(32_000) as usize;
            let mut detail = store.message_detail(account, folder, uid)?;
            if mark_read {
                let _ = store.mark_read(account, folder, uid);
            }
            if detail.text.len() > max_chars {
                detail.text = detail.text.chars().take(max_chars).collect();
            }
            if detail.html.len() > max_chars {
                detail.html = detail.html.chars().take(max_chars).collect();
            }
            detail.raw.clear();
            Ok(serde_json::to_value(detail).unwrap())
        }
        "messages.raw" => {
            let account = p.get("account").and_then(|v| v.as_str()).unwrap_or("catchall");
            let folder = p.get("folder").and_then(|v| v.as_str()).unwrap_or("INBOX");
            let uid = p.get("uid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let max_chars = p.get("max_chars").and_then(|v| v.as_u64()).unwrap_or(65_536) as usize;
            let raw = store.raw_message(account, folder, uid)?;
            let text = String::from_utf8_lossy(&raw);
            let truncated = text.len() > max_chars;
            let body: String = text.chars().take(max_chars).collect();
            Ok(json!({ "uid": uid, "raw": body, "truncated": truncated, "totalBytes": raw.len() }))
        }
        "messages.attachment" => {
            let account = p.get("account").and_then(|v| v.as_str()).unwrap_or("catchall");
            let folder = p.get("folder").and_then(|v| v.as_str()).unwrap_or("INBOX");
            let uid = p.get("uid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let index = p.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let att = store.get_attachment(account, folder, uid, index)?;
            if att.size > 5 * 1024 * 1024 {
                return Err("attachment exceeds 5 MB MCP transfer limit".to_string());
            }
            Ok(serde_json::to_value(att).unwrap())
        }
        "messages.extract" => {
            let account = p.get("account").and_then(|v| v.as_str()).unwrap_or("catchall");
            let folder = p.get("folder").and_then(|v| v.as_str()).unwrap_or("INBOX");
            let uid = p.get("uid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let detail = store.message_detail(account, folder, uid)?;
            let extracted = extract_links_and_codes(&detail.text, &detail.html);
            Ok(serde_json::to_value(extracted).unwrap())
        }
        "messages.update" => {
            let action: MessageAction =
                serde_json::from_value(p).map_err(|e| format!("invalid action: {e}"))?;
            let count = store.update_messages(&action)?;
            Ok(json!({ "count": count }))
        }
        "messages.clear" => {
            let account = p.get("account").and_then(|v| v.as_str()).unwrap_or("catchall");
            let folder = p.get("folder").and_then(|v| v.as_str()).unwrap_or("INBOX");
            let permanent = p.get("permanent").and_then(|v| v.as_bool()).unwrap_or(false);
            let act = if permanent || folder == "Trash" { "delete" } else { "trash" };
            let count = store.update_messages(&MessageAction {
                account: account.to_string(),
                folder: folder.to_string(),
                uids: vec![],
                all: true,
                query: String::new(),
                action: act.to_string(),
            })?;
            Ok(json!({ "count": count, "action": act }))
        }
        "compose.send" => {
            let req: ComposeRequest =
                serde_json::from_value(p).map_err(|e| format!("invalid compose: {e}"))?;
            store.compose(&req)?;
            Ok(json!({ "ok": true }))
        }
        "messages.wait" => {
            let account = p.get("account").and_then(|v| v.as_str()).map(|s| s.to_ascii_lowercase());
            let to_filter = p.get("to").and_then(|v| v.as_str()).map(|s| s.to_ascii_lowercase());
            let from_filter = p.get("from").and_then(|v| v.as_str()).map(|s| s.to_ascii_lowercase());
            let subj_filter = p.get("subject_contains").and_then(|v| v.as_str()).map(|s| s.to_lowercase());
            let since = p.get("since_timestamp").and_then(|v| v.as_i64());
            let wait_secs = p.get("timeout_seconds").and_then(|v| v.as_u64()).unwrap_or(15).clamp(1, 60);

            // Subscribe BEFORE checking existing messages to avoid missing a race!
            let mut rx = store.subscribe();

            if let Some(since_ts) = since {
                let hits = store.search_messages(
                    subj_filter.as_deref().unwrap_or(""),
                    account.as_deref(),
                    Some("INBOX"),
                    50,
                )?;
                for h in hits {
                    if h.date < since_ts {
                        continue;
                    }
                    if let Some(ref f) = from_filter {
                        if !h.from.to_lowercase().contains(f) {
                            continue;
                        }
                    }
                    if let Some(ref t) = to_filter {
                        if !h.to.to_lowercase().contains(t) && !h.account.to_lowercase().contains(t) {
                            continue;
                        }
                    }
                    let detail = store.message_detail(&h.account, &h.folder, h.uid)?;
                    let extracted = extract_links_and_codes(&detail.text, &detail.html);
                    return Ok(json!({
                        "matched": true,
                        "account": h.account,
                        "folder": h.folder,
                        "uid": h.uid,
                        "subject": detail.subject,
                        "from": detail.from,
                        "to": detail.to,
                        "text": detail.text,
                        "extracted": extracted
                    }));
                }
            }

            let deadline = Duration::from_secs(wait_secs);
            let res = timeout(deadline, async {
                loop {
                    match rx.recv().await {
                        Ok(EngineEvent::MessageReceived {
                            recipients,
                            account: ev_acc,
                            subject,
                            from,
                            uid,
                            ..
                        }) => {
                            if let Some(ref a) = account {
                                if &ev_acc.to_ascii_lowercase() != a {
                                    continue;
                                }
                            }
                            if let Some(ref t) = to_filter {
                                let matches_rcpt = recipients
                                    .iter()
                                    .any(|r| r.to_ascii_lowercase().contains(t))
                                    || ev_acc.to_ascii_lowercase().contains(t);
                                if !matches_rcpt {
                                    continue;
                                }
                            }
                            if let Some(ref f) = from_filter {
                                if !from.to_lowercase().contains(f) {
                                    continue;
                                }
                            }
                            if let Some(ref s) = subj_filter {
                                if !subject.to_lowercase().contains(s) {
                                    continue;
                                }
                            }
                            if let Ok(detail) = store.message_detail(&ev_acc, "INBOX", uid) {
                                let extracted = extract_links_and_codes(&detail.text, &detail.html);
                                return Some(json!({
                                    "matched": true,
                                    "account": ev_acc,
                                    "folder": "INBOX",
                                    "uid": uid,
                                    "subject": detail.subject,
                                    "from": detail.from,
                                    "to": detail.to,
                                    "text": detail.text,
                                    "extracted": extracted
                                }));
                            }
                        }
                        Ok(_) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => return None,
                    }
                }
            })
            .await;

            match res {
                Ok(Some(v)) => Ok(v),
                _ => Ok(json!({ "matched": false, "timeoutSeconds": wait_secs })),
            }
        }
        _ => Err(format!("unknown IPC method: {method}")),
    }
}

#[cfg(unix)]
pub struct IpcServerHandle {
    path: PathBuf,
    task: tokio::task::JoinHandle<()>,
}

#[cfg(unix)]
impl IpcServerHandle {
    pub fn shutdown(self) {
        self.task.abort();
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(unix)]
pub async fn start_ipc_server(
    data_dir: &Path,
    store: Arc<MailStore>,
    ports: Ports,
) -> Result<IpcServerHandle, String> {
    use std::os::unix::fs::PermissionsExt;
    use tokio::net::UnixListener;

    let path = socket_path(data_dir);
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).map_err(|e| format!("bind ipc socket: {e}"))?;
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));

    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let s = store.clone();
            tokio::spawn(async move {
                let (r, mut w) = stream.into_split();
                let mut lines = BufReader::new(r).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let Ok(req) = serde_json::from_str::<IpcRequest>(&line) else {
                        continue;
                    };
                    let resp = match dispatch_store_method(&s, ports, &req.method, req.params).await {
                        Ok(result) => IpcResponse {
                            id: req.id,
                            result: Some(result),
                            error: None,
                        },
                        Err(e) => IpcResponse {
                            id: req.id,
                            result: None,
                            error: Some(e),
                        },
                    };
                    if let Ok(mut encoded) = serde_json::to_string(&resp) {
                        encoded.push('\n');
                        if w.write_all(encoded.as_bytes()).await.is_err() {
                            break;
                        }
                        let _ = w.flush().await;
                    }
                }
            });
        }
    });

    Ok(IpcServerHandle { path, task })
}

#[cfg(unix)]
pub async fn try_ipc_call(
    data_dir: &Path,
    method: &str,
    params: Value,
) -> Option<Result<Value, String>> {
    use tokio::net::UnixStream;
    let path = socket_path(data_dir);
    if !path.exists() {
        return None;
    }
    let mut stream = UnixStream::connect(&path).await.ok()?;
    let req = IpcRequest {
        id: 1,
        method: method.to_string(),
        params,
    };
    let mut encoded = serde_json::to_string(&req).ok()?;
    encoded.push('\n');
    stream.write_all(encoded.as_bytes()).await.ok()?;
    stream.flush().await.ok()?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let n = reader.read_line(&mut line).await.ok()?;
    if n == 0 {
        return None;
    }
    let resp: IpcResponse = serde_json::from_str(&line).ok()?;
    if let Some(err) = resp.error {
        Some(Err(err))
    } else {
        Some(Ok(resp.result.unwrap_or(Value::Null)))
    }
}

#[cfg(not(unix))]
pub struct IpcServerHandle {
    task: tokio::task::JoinHandle<()>,
}

#[cfg(not(unix))]
impl IpcServerHandle {
    pub fn shutdown(self) {
        self.task.abort();
    }
}

#[cfg(not(unix))]
pub async fn start_ipc_server(
    _data_dir: &Path,
    _store: Arc<MailStore>,
    _ports: Ports,
) -> Result<IpcServerHandle, String> {
    let task = tokio::spawn(async {});
    Ok(IpcServerHandle { task })
}

#[cfg(not(unix))]
pub async fn try_ipc_call(
    _data_dir: &Path,
    _method: &str,
    _params: Value,
) -> Option<Result<Value, String>> {
    None
}
