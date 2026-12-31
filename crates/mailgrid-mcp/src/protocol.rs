use mailgrid_core::{MailStore, Ports};
use mailgrid_ipc::{dispatch_store_method, try_ipc_call};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpPermission {
    ReadOnly,
    ManageMail,
    Full,
}

impl Default for McpPermission {
    fn default() -> Self {
        Self::ManageMail
    }
}

impl McpPermission {
    pub fn allows_manage(&self) -> bool {
        matches!(self, Self::ManageMail | Self::Full)
    }
    pub fn allows_full(&self) -> bool {
        matches!(self, Self::Full)
    }
}

#[derive(Clone)]
pub enum McpBackend {
    Embedded {
        store: Arc<MailStore>,
        ports: Ports,
    },
    BridgeOrLocal {
        data_dir: PathBuf,
        store: Arc<MailStore>,
        ports: Ports,
    },
}

impl McpBackend {
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        match self {
            McpBackend::Embedded { store, ports } => {
                dispatch_store_method(store, *ports, method, params).await
            }
            McpBackend::BridgeOrLocal {
                data_dir,
                store,
                ports,
            } => {
                if let Some(res) = try_ipc_call(data_dir, method, params.clone()).await {
                    return res;
                }
                dispatch_store_method(store, *ports, method, params).await
            }
        }
    }

    pub fn ports(&self) -> Ports {
        match self {
            McpBackend::Embedded { ports, .. } | McpBackend::BridgeOrLocal { ports, .. } => *ports,
        }
    }
}

pub fn tools_list() -> Value {
    json!({
        "tools": [
            {
                "name": "mailgrid_status",
                "description": "Get Mail Grid running status, loopback SMTP/IMAP/POP3 ports, account count, and unread totals.",
                "inputSchema": { "type": "object", "properties": {} }
            },
            {
                "name": "mailgrid_connection_info",
                "description": "Get local SMTP/IMAP/POP3 connection details and ready-to-paste snippets (laravel, nodemailer, django, rails, symfony, go, rust, spring, smtp_url). Passwords are redacted.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "framework": { "type": "string", "enum": ["laravel","nodemailer","django","rails","symfony","go","rust","spring","smtp_url"] },
                        "account": { "type": "string" }
                    }
                }
            },
            {
                "name": "list_accounts",
                "description": "List all local email test accounts in Mail Grid.",
                "inputSchema": { "type": "object", "properties": {} }
            },
            {
                "name": "create_account",
                "description": "Create a local email account (requires Full MCP permission).",
                "inputSchema": {
                    "type": "object",
                    "required": ["address"],
                    "properties": {
                        "address": { "type": "string" },
                        "password": { "type": "string" }
                    }
                }
            },
            {
                "name": "delete_account",
                "description": "Delete a local email account and its mail (requires Full MCP permission).",
                "inputSchema": {
                    "type": "object",
                    "required": ["address"],
                    "properties": { "address": { "type": "string" } }
                }
            },
            {
                "name": "list_messages",
                "description": "List emails in a mailbox (`catchall` or an account email) and folder (default `INBOX`).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "account": { "type": "string", "default": "catchall" },
                        "folder": { "type": "string", "default": "INBOX" },
                        "query": { "type": "string" },
                        "unread_only": { "type": "boolean" },
                        "limit": { "type": "integer", "default": 50 },
                        "offset": { "type": "integer", "default": 0 }
                    }
                }
            },
            {
                "name": "search_messages",
                "description": "Search captured emails across all accounts or a specific account/folder by subject, sender, recipient, or body text.",
                "inputSchema": {
                    "type": "object",
                    "required": ["query"],
                    "properties": {
                        "query": { "type": "string" },
                        "account": { "type": "string" },
                        "folder": { "type": "string" },
                        "limit": { "type": "integer", "default": 50 }
                    }
                }
            },
            {
                "name": "get_message",
                "description": "Fetch full parsed message content (text, HTML, headers, attachment metadata) by account, folder, and UID.",
                "inputSchema": {
                    "type": "object",
                    "required": ["account", "uid"],
                    "properties": {
                        "account": { "type": "string" },
                        "folder": { "type": "string", "default": "INBOX" },
                        "uid": { "type": "integer" },
                        "mark_read": { "type": "boolean", "default": false },
                        "max_body_chars": { "type": "integer", "default": 32000 }
                    }
                }
            },
            {
                "name": "get_message_raw",
                "description": "Get raw RFC 5322 MIME source for a message.",
                "inputSchema": {
                    "type": "object",
                    "required": ["account", "uid"],
                    "properties": {
                        "account": { "type": "string" },
                        "folder": { "type": "string", "default": "INBOX" },
                        "uid": { "type": "integer" },
                        "max_chars": { "type": "integer", "default": 65536 }
                    }
                }
            },
            {
                "name": "get_attachment",
                "description": "Download an email attachment by index (base64, max 5 MB).",
                "inputSchema": {
                    "type": "object",
                    "required": ["account", "uid", "index"],
                    "properties": {
                        "account": { "type": "string" },
                        "folder": { "type": "string", "default": "INBOX" },
                        "uid": { "type": "integer" },
                        "index": { "type": "integer" }
                    }
                }
            },
            {
                "name": "wait_for_message",
                "description": "Wait up to timeout_seconds (max 60s) for a matching incoming email (ideal for E2E verification flows without polling).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "account": { "type": "string" },
                        "to": { "type": "string" },
                        "from": { "type": "string" },
                        "subject_contains": { "type": "string" },
                        "since_timestamp": { "type": "integer" },
                        "timeout_seconds": { "type": "integer", "default": 15 }
                    }
                }
            },
            {
                "name": "extract_links_and_codes",
                "description": "Extract all HTTP/HTTPS links and verification codes / OTPs from a specific email.",
                "inputSchema": {
                    "type": "object",
                    "required": ["account", "uid"],
                    "properties": {
                        "account": { "type": "string" },
                        "folder": { "type": "string", "default": "INBOX" },
                        "uid": { "type": "integer" }
                    }
                }
            },
            {
                "name": "update_messages",
                "description": "Mark messages read/unread, move to Trash, restore from Trash, or permanently delete from any folder (requires ManageMail+).",
                "inputSchema": {
                    "type": "object",
                    "required": ["account", "action"],
                    "properties": {
                        "account": { "type": "string" },
                        "folder": { "type": "string", "default": "INBOX" },
                        "uids": { "type": "array", "items": { "type": "integer" } },
                        "all": { "type": "boolean" },
                        "query": { "type": "string" },
                        "action": { "type": "string", "enum": ["read","unread","trash","restore","delete"] }
                    }
                }
            },
            {
                "name": "clear_mailbox",
                "description": "Clear all messages in a mailbox (move to Trash or permanently delete; requires ManageMail+).",
                "inputSchema": {
                    "type": "object",
                    "required": ["account"],
                    "properties": {
                        "account": { "type": "string" },
                        "folder": { "type": "string", "default": "INBOX" },
                        "permanent": { "type": "boolean", "default": false }
                    }
                }
            },
            {
                "name": "send_local_email",
                "description": "Compose and deliver a local test email inside Mail Grid (never leaves 127.0.0.1; requires ManageMail+).",
                "inputSchema": {
                    "type": "object",
                    "required": ["from", "to", "subject"],
                    "properties": {
                        "from": { "type": "string" },
                        "to": { "type": "array", "items": { "type": "string" } },
                        "subject": { "type": "string" },
                        "text": { "type": "string" },
                        "html": { "type": "string" }
                    }
                }
            }
        ]
    })
}

fn format_framework_snippet(fw: &str, user: &str, ports: Ports) -> String {
    match fw {
        "nodemailer" => format!(
            "nodemailer.createTransport({{ host: \"127.0.0.1\", port: {}, secure: false, auth: {{ user: \"{}\", pass: \"<account-password>\" }} }})",
            ports.smtp, user
        ),
        "django" => format!(
            "EMAIL_HOST = \"127.0.0.1\"\nEMAIL_PORT = {}\nEMAIL_HOST_USER = \"{}\"\nEMAIL_HOST_PASSWORD = \"<account-password>\"\nEMAIL_USE_TLS = False",
            ports.smtp, user
        ),
        "rails" => format!(
            "config.action_mailer.smtp_settings = {{ address: \"127.0.0.1\", port: {}, user_name: \"{}\", password: \"<account-password>\", authentication: :plain, enable_starttls_auto: false }}",
            ports.smtp, user
        ),
        "symfony" | "smtp_url" => format!(
            "MAILER_DSN=smtp://{}:<account-password>@127.0.0.1:{}",
            user, ports.smtp
        ),
        "go" => format!(
            "smtp.PlainAuth(\"\", \"{}\", \"<account-password>\", \"127.0.0.1\") // dial 127.0.0.1:{}",
            user, ports.smtp
        ),
        "rust" => format!(
            "SmtpTransport::builder_dangerous(\"127.0.0.1\").port({}).credentials(Credentials::new(\"{}\".into(), \"<account-password>\".into())).build()",
            ports.smtp, user
        ),
        "spring" => format!(
            "spring.mail.host=127.0.0.1\nspring.mail.port={}\nspring.mail.username={}\nspring.mail.password=<account-password>",
            ports.smtp, user
        ),
        _ => format!(
            "MAIL_MAILER=smtp\nMAIL_SCHEME=smtp\nMAIL_HOST=127.0.0.1\nMAIL_PORT={}\nMAIL_USERNAME={}\nMAIL_PASSWORD=<account-password>\nMAIL_FROM_ADDRESS={}",
            ports.smtp, user, user
        ),
    }
}

pub async fn handle_mcp_request(
    backend: &McpBackend,
    permission: McpPermission,
    msg: Value,
) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

    // Notifications without id do not return a response
    if id.is_none() && method.starts_with("notifications/") {
        return None;
    }

    let result: Result<Value, (i64, String)> = match method {
        "initialize" => Ok(json!({
            "protocolVersion": "2025-03-26",
            "capabilities": {
                "tools": { "listChanged": false },
                "resources": { "subscribe": false, "listChanged": false },
                "prompts": { "listChanged": false }
            },
            "serverInfo": {
                "name": "mailgrid-mcp",
                "version": env!("CARGO_PKG_VERSION")
            }
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(tools_list()),
        "tools/call" => {
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match call_tool(backend, permission, name, args).await {
                Ok(data) => Ok(json!({
                    "content": [{ "type": "text", "text": serde_json::to_string_pretty(&data).unwrap_or_default() }],
                    "structuredContent": data,
                    "isError": false
                })),
                Err(err) => Ok(json!({
                    "content": [{ "type": "text", "text": err }],
                    "isError": true
                })),
            }
        }
        "resources/list" => Ok(json!({
            "resources": [
                { "uri": "mailgrid://status", "name": "Mail Grid Status", "mimeType": "application/json" },
                { "uri": "mailgrid://accounts", "name": "Local Email Accounts", "mimeType": "application/json" },
                { "uri": "mailgrid://mailbox/catchall/INBOX", "name": "Catch-all Inbox", "mimeType": "application/json" }
            ]
        })),
        "resources/templates/list" => Ok(json!({
            "resourceTemplates": [
                { "uriTemplate": "mailgrid://mailbox/{account}/{folder}", "name": "Mailbox Messages", "mimeType": "application/json" },
                { "uriTemplate": "mailgrid://message/{account}/{folder}/{uid}", "name": "Parsed Message", "mimeType": "application/json" },
                { "uriTemplate": "mailgrid://message/{account}/{folder}/{uid}/raw", "name": "Raw RFC 5322 Message", "mimeType": "message/rfc822" }
            ]
        })),
        "resources/read" => {
            let uri = params.get("uri").and_then(|v| v.as_str()).unwrap_or("");
            match read_resource(backend, uri).await {
                Ok((mime, text)) => Ok(json!({
                    "contents": [{ "uri": uri, "mimeType": mime, "text": text }]
                })),
                Err(e) => Err((-32002, e)),
            }
        }
        "prompts/list" => Ok(json!({
            "prompts": [
                { "name": "inspect_latest_email", "description": "Fetch the latest email, summarize it, and extract verification links/OTPs." },
                { "name": "debug_email_mime", "description": "Audit MIME headers, multipart HTML/text parity, and attachments for an email.", "arguments": [{ "name": "account", "required": true }, { "name": "uid", "required": true }] },
                { "name": "setup_app_smtp", "description": "Configure an application framework to send local mail to Mail Grid.", "arguments": [{ "name": "framework", "required": false }] }
            ]
        })),
        "prompts/get" => {
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let text = match name {
                "inspect_latest_email" => "Call list_messages on catchall (or the target account), then get_message and extract_links_and_codes on the newest UID. Summarize the email and return any OTP codes or verification URLs.".to_string(),
                "debug_email_mime" => format!("Call get_message and get_message_raw for account={} uid={}. Audit headers, multipart text/HTML parity, encoding, and local vs external assets.", args["account"], args["uid"]),
                "setup_app_smtp" => format!("Call mailgrid_connection_info with framework={} and present the local 127.0.0.1 SMTP configuration steps.", args["framework"]),
                _ => return Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32602, "message": "Unknown prompt" } })),
            };
            Ok(json!({
                "messages": [{ "role": "user", "content": { "type": "text", "text": text } }]
            }))
        }
        _ => Err((-32601, format!("Method not found: {method}"))),
    };

    Some(match result {
        Ok(res) => json!({ "jsonrpc": "2.0", "id": id, "result": res }),
        Err((code, message)) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
    })
}

async fn call_tool(
    backend: &McpBackend,
    permission: McpPermission,
    name: &str,
    args: Value,
) -> Result<Value, String> {
    match name {
        "mailgrid_status" => backend.call("status", json!({})).await,
        "mailgrid_connection_info" => {
            let ports = backend.ports();
            let fw = args.get("framework").and_then(|v| v.as_str()).unwrap_or("laravel");
            let user = args
                .get("account")
                .and_then(|v| v.as_str())
                .unwrap_or("dev@mailgrid.test");
            Ok(json!({
                "host": "127.0.0.1",
                "ports": ports,
                "encryption": "none (loopback only)",
                "framework": fw,
                "snippet": format_framework_snippet(fw, user, ports),
                "note": "Passwords are never exposed through MCP. Copy the real password from Mail Grid Connection settings."
            }))
        }
        "list_accounts" => backend.call("accounts.list", json!({})).await,
        "create_account" => {
            if !permission.allows_full() {
                return Err("Permission denied: create_account requires Full MCP permission.".into());
            }
            let res = backend.call("accounts.create", args).await?;
            // Redact password unless user creates explicitly — return address and confirmation
            Ok(json!({ "created": true, "address": res["address"] }))
        }
        "delete_account" => {
            if !permission.allows_full() {
                return Err("Permission denied: delete_account requires Full MCP permission.".into());
            }
            backend.call("accounts.delete", args).await
        }
        "list_messages" => backend.call("messages.list", args).await,
        "search_messages" => backend.call("messages.search", args).await,
        "get_message" => backend.call("messages.get", args).await,
        "get_message_raw" => backend.call("messages.raw", args).await,
        "get_attachment" => backend.call("messages.attachment", args).await,
        "wait_for_message" => backend.call("messages.wait", args).await,
        "extract_links_and_codes" => backend.call("messages.extract", args).await,
        "update_messages" => {
            if !permission.allows_manage() {
                return Err("Permission denied: update_messages requires ManageMail or Full MCP permission.".into());
            }
            backend.call("messages.update", args).await
        }
        "clear_mailbox" => {
            if !permission.allows_manage() {
                return Err("Permission denied: clear_mailbox requires ManageMail or Full MCP permission.".into());
            }
            backend.call("messages.clear", args).await
        }
        "send_local_email" => {
            if !permission.allows_manage() {
                return Err("Permission denied: send_local_email requires ManageMail or Full MCP permission.".into());
            }
            backend.call("compose.send", args).await
        }
        _ => Err(format!("Unknown tool: {name}")),
    }
}

async fn read_resource(backend: &McpBackend, uri: &str) -> Result<(&'static str, String), String> {
    if uri == "mailgrid://status" {
        let v = backend.call("status", json!({})).await?;
        return Ok(("application/json", serde_json::to_string_pretty(&v).unwrap()));
    }
    if uri == "mailgrid://accounts" {
        let v = backend.call("accounts.list", json!({})).await?;
        return Ok(("application/json", serde_json::to_string_pretty(&v).unwrap()));
    }
    if let Some(rest) = uri.strip_prefix("mailgrid://mailbox/") {
        let parts: Vec<&str> = rest.splitn(2, '/').collect();
        if parts.len() == 2 {
            let v = backend
                .call("messages.list", json!({ "account": parts[0], "folder": parts[1], "limit": 100 }))
                .await?;
            return Ok(("application/json", serde_json::to_string_pretty(&v).unwrap()));
        }
    }
    if let Some(rest) = uri.strip_prefix("mailgrid://message/") {
        let parts: Vec<&str> = rest.split('/').collect();
        if parts.len() == 3 {
            let uid: u32 = parts[2].parse().map_err(|_| "invalid uid")?;
            let v = backend
                .call("messages.get", json!({ "account": parts[0], "folder": parts[1], "uid": uid }))
                .await?;
            return Ok(("application/json", serde_json::to_string_pretty(&v).unwrap()));
        }
        if parts.len() == 4 && parts[3] == "raw" {
            let uid: u32 = parts[2].parse().map_err(|_| "invalid uid")?;
            let v = backend
                .call("messages.raw", json!({ "account": parts[0], "folder": parts[1], "uid": uid }))
                .await?;
            return Ok(("message/rfc822", v["raw"].as_str().unwrap_or("").to_string()));
        }
    }
    Err(format!("Resource not found: {uri}"))
}
