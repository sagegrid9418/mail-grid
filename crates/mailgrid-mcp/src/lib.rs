pub mod http;
pub mod protocol;

pub use http::{start_http_server, McpHttpHandle};
pub use protocol::{handle_mcp_request, McpBackend, McpPermission};

#[cfg(test)]
mod tests {
    use super::*;
    use mailgrid_core::{MailStore, Ports};
    use serde_json::json;
    use tempfile::TempDir;

    #[tokio::test]
    async fn test_mcp_tools_wait_and_extract() {
        let dir = TempDir::new().unwrap();
        let store = MailStore::open(dir.path()).unwrap();
        store.create_account("alice@mailgrid.test", "secret").unwrap();
        let backend = McpBackend::Embedded {
            store: store.clone(),
            ports: Ports::default(),
        };

        // 1. Initialize
        let init = handle_mcp_request(
            &backend,
            McpPermission::ManageMail,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
        )
        .await
        .unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "mailgrid-mcp");

        // 2. Permission enforcement: create_account blocked under ManageMail
        let denied = handle_mcp_request(
            &backend,
            McpPermission::ManageMail,
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "create_account", "arguments": { "address": "bob@mailgrid.test" } }
            }),
        )
        .await
        .unwrap();
        assert_eq!(denied["result"]["isError"], true);

        // 3. Live wait_for_message triggered asynchronously
        let bg_store = store.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            bg_store
                .deliver(
                    b"From: auth@laravel.test\r\nTo: alice@mailgrid.test\r\nSubject: Verify login\r\n\r\nYour verification code is 849-201. Link: http://localhost:8000/verify\r\n",
                    &["alice@mailgrid.test".into()],
                    None,
                )
                .unwrap();
        });

        let waited = handle_mcp_request(
            &backend,
            McpPermission::ReadOnly,
            json!({
                "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {
                    "name": "wait_for_message",
                    "arguments": { "to": "alice@mailgrid.test", "subject_contains": "Verify", "timeout_seconds": 5 }
                }
            }),
        )
        .await
        .unwrap();
        let sc = &waited["result"]["structuredContent"];
        assert_eq!(sc["matched"], true);
        assert_eq!(sc["extracted"]["codes"][0]["code"], "849-201");
        assert_eq!(sc["extracted"]["links"][0]["url"], "http://localhost:8000/verify");
    }
}
