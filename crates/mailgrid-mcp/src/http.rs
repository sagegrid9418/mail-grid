use crate::protocol::{handle_mcp_request, McpBackend, McpPermission};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::sync::{Arc, RwLock};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

#[derive(Clone)]
pub struct HttpMcpState {
    pub backend: McpBackend,
    pub permission: Arc<RwLock<McpPermission>>,
    pub bearer_token: Arc<RwLock<Option<String>>>,
}

fn is_loopback_host(host: &str) -> bool {
    let bare = host.split(':').next().unwrap_or("").trim().to_ascii_lowercase();
    matches!(bare.as_str(), "127.0.0.1" | "localhost" | "[::1]" | "::1")
}

fn validate_security(headers: &HeaderMap, expected_token: Option<&str>) -> Result<(), StatusCode> {
    // DNS rebinding defense: Host must be strictly loopback
    if let Some(host) = headers.get("host").and_then(|v| v.to_str().ok()) {
        if !is_loopback_host(host) {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    // Browser CSRF defense: reject non-loopback Origin headers
    if let Some(origin) = headers.get("origin").and_then(|v| v.to_str().ok()) {
        let ok = url::Url::parse(origin)
            .ok()
            .and_then(|u| u.host_str().map(|h| is_loopback_host(h)))
            .unwrap_or(false);
        if !ok {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    // Bearer token enforcement when configured
    if let Some(token) = expected_token {
        if !token.is_empty() {
            let auth = headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let expected = format!("Bearer {token}");
            if auth != expected {
                return Err(StatusCode::UNAUTHORIZED);
            }
        }
    }
    Ok(())
}

async fn handle_post_mcp(
    State(state): State<HttpMcpState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    let token = state.bearer_token.read().unwrap().clone();
    validate_security(&headers, token.as_deref())?;
    let perm = *state.permission.read().unwrap();
    match handle_mcp_request(&state.backend, perm, body).await {
        Some(resp) => Ok(Json(resp)),
        None => Ok(Json(json!({ "ok": true }))),
    }
}

async fn handle_health(State(state): State<HttpMcpState>, headers: HeaderMap) -> Result<Json<Value>, StatusCode> {
    let token = state.bearer_token.read().unwrap().clone();
    validate_security(&headers, token.as_deref())?;
    Ok(Json(json!({ "ok": true, "server": "mailgrid-mcp", "version": env!("CARGO_PKG_VERSION") })))
}

pub struct McpHttpHandle {
    pub port: u16,
    task: JoinHandle<()>,
}

impl McpHttpHandle {
    pub fn shutdown(self) {
        self.task.abort();
    }
}

pub async fn start_http_server(
    port: u16,
    backend: McpBackend,
    permission: Arc<RwLock<McpPermission>>,
    bearer_token: Arc<RwLock<Option<String>>>,
) -> Result<McpHttpHandle, String> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|e| format!("MCP HTTP port {port}: {e}"))?;
    let actual_port = listener.local_addr().map(|a| a.port()).unwrap_or(port);

    let state = HttpMcpState {
        backend,
        permission,
        bearer_token,
    };

    let app = Router::new()
        .route("/mcp", post(handle_post_mcp))
        .route("/mcp/health", get(handle_health))
        .with_state(state);

    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    Ok(McpHttpHandle {
        port: actual_port,
        task,
    })
}
