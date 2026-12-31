use mailgrid_core::{
    load_settings, save_settings, ComposeRequest, MailStore, MessageAction, Settings,
};
use mailgrid_protocols::ProtocolListeners;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Mutex;

#[derive(Deserialize)]
struct RpcRequest {
    id: i64,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Serialize)]
struct RpcResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    event: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
}

async fn write_json(stdout: &Arc<Mutex<tokio::io::Stdout>>, resp: &RpcResponse) {
    if let Ok(mut line) = serde_json::to_string(resp) {
        line.push('\n');
        let mut out = stdout.lock().await;
        let _ = out.write_all(line.as_bytes()).await;
        let _ = out.flush().await;
    }
}

fn parse_data_dir() -> PathBuf {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--data-dir" {
            if let Some(dir) = args.next() {
                return PathBuf::from(dir);
            }
        } else if let Some(val) = arg.strip_prefix("--data-dir=") {
            return PathBuf::from(val);
        }
    }
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("MailGrid")
}

async fn handle_request(
    store: &Arc<MailStore>,
    config: &Arc<RwLock<Settings>>,
    data_dir: &PathBuf,
    req: RpcRequest,
) -> Result<Value, String> {
    let p = req.params;
    match req.method.as_str() {
        "status" => {
            let ports = config.read().unwrap().ports;
            Ok(json!({
                "running": true,
                "ports": ports,
                "dataDir": data_dir.to_string_lossy()
            }))
        }
        "accounts.list" => Ok(serde_json::to_value(store.list_accounts()?).unwrap()),
        "messages.unreadCounts" => Ok(serde_json::to_value(store.unread_counts()?).unwrap()),
        "folders.list" => {
            let account = p.get("account").and_then(|v| v.as_str()).unwrap_or("");
            Ok(serde_json::to_value(store.list_folders(account)?).unwrap())
        }
        "accounts.create" => {
            let address = p.get("address").and_then(|v| v.as_str()).unwrap_or("");
            let password = p.get("password").and_then(|v| v.as_str()).unwrap_or("");
            let (addr, pw) = store.create_account(address, password)?;
            Ok(json!({ "address": addr, "password": pw }))
        }
        "accounts.updatePassword" => {
            let address = p.get("address").and_then(|v| v.as_str()).unwrap_or("");
            let password = p.get("password").and_then(|v| v.as_str()).unwrap_or("");
            let pw = store.update_password(address, password)?;
            Ok(json!({ "address": address.to_ascii_lowercase(), "password": pw }))
        }
        "accounts.verifyPassword" => {
            let address = p.get("address").and_then(|v| v.as_str()).unwrap_or("");
            let password = p.get("password").and_then(|v| v.as_str()).unwrap_or("");
            if !store.authenticate(address, password) {
                return Err("password does not match this account".to_string());
            }
            Ok(json!({ "ok": true }))
        }
        "accounts.delete" => {
            let address = p.get("address").and_then(|v| v.as_str()).unwrap_or("");
            store.delete_account(address)?;
            Ok(json!({ "ok": true }))
        }
        "accounts.resetPassword" => {
            let address = p.get("address").and_then(|v| v.as_str()).unwrap_or("");
            let pw = store.reset_password(address)?;
            Ok(json!({ "password": pw }))
        }
        "messages.list" => {
            let account = p.get("account").and_then(|v| v.as_str()).unwrap_or("");
            let folder = p.get("folder").and_then(|v| v.as_str()).unwrap_or("INBOX");
            let query = p.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let limit = p.get("limit").and_then(|v| v.as_u64()).unwrap_or(200) as usize;
            Ok(serde_json::to_value(store.list_messages(account, folder, query, limit)?).unwrap())
        }
        "messages.get" => {
            let account = p.get("account").and_then(|v| v.as_str()).unwrap_or("");
            let folder = p.get("folder").and_then(|v| v.as_str()).unwrap_or("INBOX");
            let uid = p.get("uid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            Ok(serde_json::to_value(store.message_detail(account, folder, uid)?).unwrap())
        }
        "messages.update" => {
            let action: MessageAction =
                serde_json::from_value(p).map_err(|e| format!("invalid action: {e}"))?;
            let count = store.update_messages(&action)?;
            Ok(json!({ "count": count }))
        }
        "messages.delete" => {
            let account = p.get("account").and_then(|v| v.as_str()).unwrap_or("");
            let folder = p.get("folder").and_then(|v| v.as_str()).unwrap_or("INBOX");
            let uid = p.get("uid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            store.delete_to_trash(account, folder, uid)?;
            Ok(json!({ "ok": true }))
        }
        "messages.markRead" => {
            let account = p.get("account").and_then(|v| v.as_str()).unwrap_or("");
            let folder = p.get("folder").and_then(|v| v.as_str()).unwrap_or("INBOX");
            let uid = p.get("uid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            store.mark_read(account, folder, uid)?;
            Ok(json!({ "ok": true }))
        }
        "messages.attachment" => {
            let account = p.get("account").and_then(|v| v.as_str()).unwrap_or("");
            let folder = p.get("folder").and_then(|v| v.as_str()).unwrap_or("INBOX");
            let uid = p.get("uid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let index = p.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            Ok(serde_json::to_value(store.get_attachment(account, folder, uid, index)?).unwrap())
        }
        "compose.send" => {
            let req: ComposeRequest =
                serde_json::from_value(p).map_err(|e| format!("invalid compose: {e}"))?;
            store.compose(&req)?;
            Ok(json!({ "ok": true }))
        }
        "settings.get" => Ok(serde_json::to_value(config.read().unwrap().clone()).unwrap()),
        "settings.update" => {
            let next: Settings =
                serde_json::from_value(p).map_err(|e| format!("invalid settings: {e}"))?;
            save_settings(data_dir, &next)?;
            let restart = {
                let mut guard = config.write().unwrap();
                let changed = guard.ports != next.ports;
                *guard = next.clone();
                changed
            };
            let s = store.clone();
            let days = next.retention_days;
            tokio::spawn(async move {
                s.prune(days);
            });
            Ok(json!({ "settings": next, "restartRequired": restart }))
        }
        _ => Err("unknown method".to_string()),
    }
}

#[tokio::main]
async fn main() {
    let data_dir = parse_data_dir();
    if let Err(e) = std::fs::create_dir_all(&data_dir) {
        eprintln!("data-dir: {e}");
        std::process::exit(1);
    }
    let settings = match load_settings(&data_dir) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("settings: {e}");
            std::process::exit(1);
        }
    };
    let stdout = Arc::new(Mutex::new(tokio::io::stdout()));
    let store = match MailStore::open(&data_dir) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("storage: {e}");
            std::process::exit(1);
        }
    };
    let listeners = match ProtocolListeners::start(store.clone(), settings.ports).await {
        Ok(l) => l,
        Err(e) => {
            write_json(
                &stdout,
                &RpcResponse {
                    id: None,
                    result: None,
                    error: None,
                    event: Some("service_error".into()),
                    data: Some(json!({ "message": e })),
                },
            )
            .await;
            eprintln!("{e}");
            std::process::exit(1);
        }
    };

    // Relay store events to NDJSON stdout
    let mut rx = store.subscribe();
    let out_ev = stdout.clone();
    tokio::spawn(async move {
        while let Ok(ev) = rx.recv().await {
            if let Ok(val) = serde_json::to_value(&ev) {
                let event = val.get("event").and_then(|v| v.as_str()).map(|s| s.to_string());
                let data = val.get("data").cloned();
                write_json(
                    &out_ev,
                    &RpcResponse {
                        id: None,
                        result: None,
                        error: None,
                        event,
                        data,
                    },
                )
                .await;
            }
        }
    });

    write_json(
        &stdout,
        &RpcResponse {
            id: None,
            result: None,
            error: None,
            event: Some("ready".into()),
            data: Some(json!({ "ports": settings.ports })),
        },
    )
    .await;

    let config = Arc::new(RwLock::new(settings));
    let prune_store = store.clone();
    let prune_cfg = config.clone();
    tokio::spawn(async move {
        loop {
            let days = prune_cfg.read().unwrap().retention_days;
            prune_store.prune(days);
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        }
    });

    let mut stdin = BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = stdin.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: RpcRequest = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(_) => {
                write_json(
                    &stdout,
                    &RpcResponse {
                        id: None,
                        result: None,
                        error: Some("invalid request".into()),
                        event: None,
                        data: None,
                    },
                )
                .await;
                continue;
            }
        };
        if req.method == "shutdown" {
            write_json(
                &stdout,
                &RpcResponse {
                    id: Some(req.id),
                    result: Some(json!({ "ok": true })),
                    error: None,
                    event: None,
                    data: None,
                },
            )
            .await;
            listeners.shutdown();
            return;
        }
        let id = req.id;
        match handle_request(&store, &config, &data_dir, req).await {
            Ok(result) => {
                write_json(
                    &stdout,
                    &RpcResponse {
                        id: Some(id),
                        result: Some(result),
                        error: None,
                        event: None,
                        data: None,
                    },
                )
                .await;
            }
            Err(err) => {
                write_json(
                    &stdout,
                    &RpcResponse {
                        id: Some(id),
                        result: None,
                        error: Some(err),
                        event: None,
                        data: None,
                    },
                )
                .await;
            }
        }
    }
    listeners.shutdown();
}
