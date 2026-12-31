use mailgrid_core::{load_settings, MailStore};
use mailgrid_mcp::{handle_mcp_request, McpBackend, McpPermission};
use mailgrid_protocols::ProtocolListeners;
use serde_json::Value;
use std::path::PathBuf;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

struct CliArgs {
    data_dir: PathBuf,
    permission: McpPermission,
    listen: bool,
}

fn parse_args() -> CliArgs {
    let mut data_dir = dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("MailGrid");
    let mut permission = McpPermission::ManageMail;
    let mut listen = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--data-dir" => {
                if let Some(d) = args.next() {
                    data_dir = PathBuf::from(d);
                }
            }
            "--permission" => {
                if let Some(p) = args.next() {
                    permission = match p.as_str() {
                        "read_only" | "readonly" => McpPermission::ReadOnly,
                        "full" => McpPermission::Full,
                        _ => McpPermission::ManageMail,
                    };
                }
            }
            "--listen" => listen = true,
            _ => {
                if let Some(d) = arg.strip_prefix("--data-dir=") {
                    data_dir = PathBuf::from(d);
                }
            }
        }
    }
    if let Ok(env_dir) = std::env::var("MAILGRID_DATA_DIR") {
        if !env_dir.is_empty() {
            data_dir = PathBuf::from(env_dir);
        }
    }
    CliArgs {
        data_dir,
        permission,
        listen,
    }
}

#[tokio::main]
async fn main() {
    let cli = parse_args();
    let settings = load_settings(&cli.data_dir).unwrap_or_default();
    let store = match MailStore::open(&cli.data_dir) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("mailgrid-mcp storage error: {e}");
            std::process::exit(1);
        }
    };

    let _listeners = if cli.listen {
        match ProtocolListeners::start(store.clone(), settings.ports).await {
            Ok(l) => Some(l),
            Err(e) => {
                eprintln!("mailgrid-mcp listeners warning: {e}");
                None
            }
        }
    } else {
        None
    };

    let backend = McpBackend::BridgeOrLocal {
        data_dir: cli.data_dir,
        store,
        ports: settings.ports,
    };

    let mut stdin = BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();

    while let Ok(Some(line)) = stdin.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if let Some(resp) = handle_mcp_request(&backend, cli.permission, msg).await {
            if let Ok(mut out) = serde_json::to_string(&resp) {
                out.push('\n');
                if stdout.write_all(out.as_bytes()).await.is_err() {
                    break;
                }
                let _ = stdout.flush().await;
            }
        }
    }
}
