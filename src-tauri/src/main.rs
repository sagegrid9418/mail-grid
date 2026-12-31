#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod credentials;
mod local_assets;
mod os_integration;
mod preferences;

use credentials::CredentialVault;
use mailgrid_core::{
    load_settings, save_settings, ComposeRequest, EngineEvent, MailStore, MessageAction, Ports,
    Settings,
};
use mailgrid_ipc::{start_ipc_server, IpcServerHandle};
use mailgrid_mcp::{start_http_server, McpBackend, McpHttpHandle, McpPermission};
use mailgrid_protocols::ProtocolListeners;
use mailgrid_updater::{
    ReleaseSourceConfig, UpdateManager, UpdatePreference, DEFAULT_GITHUB_REPO,
};
use preferences::{
    generate_token, initialize_profile, read_preferences, save_preferences, SetupChoices,
};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WindowEvent};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_opener::OpenerExt;

struct AppState {
    data_dir: PathBuf,
    test_mode: bool,
    store: Mutex<Option<Arc<MailStore>>>,
    listeners: Mutex<Option<ProtocolListeners>>,
    ipc: Mutex<Option<IpcServerHandle>>,
    mcp_http: Mutex<Option<McpHttpHandle>>,
    mcp_perm: Arc<RwLock<McpPermission>>,
    mcp_token: Arc<RwLock<Option<String>>>,
    active_ports: Mutex<Option<Ports>>,
    service_error: Mutex<String>,
    credentials: CredentialVault,
    updater: Arc<UpdateManager>,
}

impl AppState {
    fn require_store(&self) -> Result<Arc<MailStore>, String> {
        self.store
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| self.service_error.lock().unwrap().clone())
    }
}

fn resolve_data_dir(app: &AppHandle) -> PathBuf {
    if let Ok(env_dir) = std::env::var("MAILGRID_DATA_DIR") {
        if !env_dir.trim().is_empty() {
            return PathBuf::from(env_dir);
        }
    }
    let tauri_dir = app
        .path()
        .app_data_dir()
        .unwrap_or_else(|_| dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("MailGrid"));
    // Preserve existing Electron v0.3.x Mail Grid data directory automatically on upgrade
    if let Some(base) = dirs::data_dir().or_else(dirs::config_dir) {
        let legacy = base.join("Mail Grid");
        if legacy.exists() && !tauri_dir.join("mailgrid.db").exists() {
            return legacy;
        }
    }
    tauri_dir
}

fn load_public_keys(app: &AppHandle) -> Vec<String> {
    let candidates = [
        std::env::var("MAILGRID_UPDATE_TEST_TRUST").ok().map(PathBuf::from),
        app.path().resource_dir().ok().map(|d| d.join("assets/update-trust.json")),
        Some(PathBuf::from("assets/update-trust.json")),
    ];
    for path in candidates.into_iter().flatten() {
        if let Ok(bytes) = std::fs::read(&path) {
            if let Ok(val) = serde_json::from_slice::<Value>(&bytes) {
                if let Some(arr) = val.get("publicKeys").and_then(|v| v.as_array()) {
                    let keys: Vec<String> = arr
                        .iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect();
                    if !keys.is_empty() {
                        return keys;
                    }
                }
            }
        }
    }
    Vec::new()
}

async fn start_services(app: &AppHandle, state: &AppState) -> Result<(), String> {
    if state.store.lock().unwrap().is_some() {
        return Ok(());
    }
    let settings = load_settings(&state.data_dir)?;
    // Apply OS login-startup preference once onboarding is complete (never before)
    let startup_status = os_integration::configure_startup(settings.start_at_login, state.test_mode);
    let _ = app.emit(
        "mailgrid:event",
        json!({ "event": "startup_status", "data": startup_status }),
    );
    let store = MailStore::open(&state.data_dir)?;
    let listeners = match ProtocolListeners::start(store.clone(), settings.ports).await {
        Ok(l) => l,
        Err(e) => {
            *state.service_error.lock().unwrap() = e.clone();
            let _ = app.emit("mailgrid:event", json!({ "event": "service_error", "data": { "message": e } }));
            return Err(e);
        }
    };

    let ipc = start_ipc_server(&state.data_dir, store.clone(), settings.ports)
        .await
        .ok();

    let prefs = read_preferences(&state.data_dir);
    *state.mcp_perm.write().unwrap() = prefs.mcp.permission;
    *state.mcp_token.write().unwrap() = Some(prefs.mcp.token.clone());

    let mcp_http = if prefs.mcp.http_enabled {
        let backend = McpBackend::Embedded {
            store: store.clone(),
            ports: settings.ports,
        };
        start_http_server(
            prefs.mcp.port,
            backend,
            state.mcp_perm.clone(),
            state.mcp_token.clone(),
        )
        .await
        .ok()
    } else {
        None
    };

    // Relay store events to frontend UI + OS notifications + unread badge
    let mut rx = store.subscribe();
    let app_handle = app.clone();
    let data_dir = state.data_dir.clone();
    let test_mode = state.test_mode;
    let store_ev = store.clone();
    tokio::spawn(async move {
        while let Ok(ev) = rx.recv().await {
            if let EngineEvent::MessageReceived {
                ref subject,
                ref from,
                ..
            } = ev
            {
                if !test_mode && load_settings(&data_dir).map(|s| s.notifications_enabled).unwrap_or(true) {
                    if let Some(note_status) = os_integration::send_notification(
                        &app_handle,
                        "New email in Mail Grid",
                        from,
                        subject,
                        test_mode,
                    ) {
                        let _ = app_handle.emit(
                            "mailgrid:event",
                            json!({ "event": "notification_status", "data": { "message": note_status } }),
                        );
                    }
                }
            }
            if let Ok(val) = serde_json::to_value(&ev) {
                let _ = app_handle.emit("mailgrid:event", val);
            }
            if let Ok(counts) = store_ev.unread_counts() {
                os_integration::update_unread_badge(&app_handle, counts.total);
                if let Some(tray) = app_handle.tray_by_id("mailgrid-tray") {
                    let tip = if counts.total == 0 {
                        "Mail Grid".to_string()
                    } else if counts.total == 1 {
                        "Mail Grid — 1 unread email".to_string()
                    } else {
                        format!("Mail Grid — {} unread emails", counts.total)
                    };
                    let _ = tray.set_tooltip(Some(tip));
                }
                let _ = app_handle.emit(
                    "mailgrid:event",
                    json!({ "event": "unread_counts", "data": counts }),
                );
            }
        }
    });

    // Hourly retention pruning
    let prune_store = store.clone();
    let prune_dir = state.data_dir.clone();
    tokio::spawn(async move {
        loop {
            if let Ok(s) = load_settings(&prune_dir) {
                prune_store.prune(s.retention_days);
            }
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        }
    });

    *state.store.lock().unwrap() = Some(store.clone());
    *state.listeners.lock().unwrap() = Some(listeners);
    *state.ipc.lock().unwrap() = ipc;
    *state.mcp_http.lock().unwrap() = mcp_http;
    *state.active_ports.lock().unwrap() = Some(settings.ports);
    *state.service_error.lock().unwrap() = String::new();

    let _ = app.emit(
        "mailgrid:event",
        json!({ "event": "ready", "data": { "ports": settings.ports } }),
    );
    if let Ok(counts) = store.unread_counts() {
        os_integration::update_unread_badge(app, counts.total);
        let _ = app.emit(
            "mailgrid:event",
            json!({ "event": "unread_counts", "data": counts }),
        );
    }

    // First-time native notification registration on macOS (only after onboarding completes)
    if !state.test_mode && settings.notifications_enabled {
        let mut p = read_preferences(&state.data_dir);
        if !p.notifications_requested {
            p.notifications_requested = true;
            let _ = save_preferences(&state.data_dir, &p);
            let _ = os_integration::send_notification(
                app,
                "Mail Grid notifications",
                "Mail Grid",
                "Allow alerts, sounds, and unread badges for your local mail.",
                state.test_mode,
            );
        }
    }

    // Restore any saved resumable download and schedule background checks if user enabled automaticChecks
    let updater = state.updater.clone();
    let app_upd = app.clone();
    tokio::spawn(async move {
        let restored = updater.restore_saved();
        let _ = app_upd.emit("mailgrid:event", json!({ "event": "update_status", "data": restored }));
        if !test_mode && updater.supported {
            tokio::time::sleep(std::time::Duration::from_secs(35)).await;
            if updater.snapshot().automatic_checks {
                let snap = updater.check(false).await;
                let _ = app_upd.emit("mailgrid:event", json!({ "event": "update_status", "data": snap }));
                if snap.phase == "available" && snap.effective_mode == UpdatePreference::Automatic {
                    let app_emit = app_upd.clone();
                    updater
                        .download(move |progress| {
                            let _ = app_emit.emit(
                                "mailgrid:event",
                                json!({ "event": "update_status", "data": progress }),
                            );
                        })
                        .await;
                }
            }
        }
    });

    Ok(())
}

fn stop_services(state: &AppState) {
    if let Some(l) = state.listeners.lock().unwrap().take() {
        l.shutdown();
    }
    if let Some(i) = state.ipc.lock().unwrap().take() {
        i.shutdown();
    }
    if let Some(m) = state.mcp_http.lock().unwrap().take() {
        m.shutdown();
    }
    *state.store.lock().unwrap() = None;
}

#[tauri::command]
async fn mailgrid_request(
    app: AppHandle,
    state: State<'_, AppState>,
    method: String,
    params: Value,
) -> Result<Value, String> {
    let p = if params.is_null() { json!({}) } else { params };
    match method.as_str() {
        "updates.confirmStartup" => {
            acknowledge_mac_update(&state.data_dir);
            Ok(json!({ "ok": true }))
        }
        "onboarding.get" => {
            let prefs = read_preferences(&state.data_dir);
            let completed = prefs.onboarding.as_ref().map(|o| o.completed).unwrap_or(false);
            let choices = if completed {
                SetupChoices {
                    language: prefs.language.unwrap_or_else(|| "en".into()),
                    theme: prefs.theme.unwrap_or_else(|| "system".into()),
                    preference: prefs.updates.preference,
                    automatic_checks: prefs.updates.automatic_checks,
                }
            } else {
                prefs.setup_draft.unwrap_or_default()
            };
            Ok(json!({
                "completed": completed,
                "migrationNotice": prefs.language_migration_notice,
                "choices": choices
            }))
        }
        "onboarding.draft" => {
            let mut prefs = read_preferences(&state.data_dir);
            if prefs.onboarding.as_ref().map(|o| o.completed).unwrap_or(false) {
                return Err("Setup is already complete.".into());
            }
            let draft: SetupChoices = serde_json::from_value(p).map_err(|e| e.to_string())?;
            prefs.setup_draft = Some(draft);
            save_preferences(&state.data_dir, &prefs)?;
            Ok(json!({ "ok": true }))
        }
        "onboarding.complete" => {
            let mut prefs = read_preferences(&state.data_dir);
            if prefs.onboarding.as_ref().map(|o| o.completed).unwrap_or(false) {
                return Ok(json!({ "ok": true }));
            }
            let value: SetupChoices = serde_json::from_value(p).map_err(|e| e.to_string())?;
            prefs.language = Some(value.language);
            prefs.language_migration_notice = false;
            prefs.theme = Some(value.theme);
            prefs.updates.preference = value.preference;
            prefs.updates.automatic_checks = value.automatic_checks;
            prefs.onboarding = Some(preferences::OnboardingState {
                completed: true,
                version: 1,
            });
            prefs.setup_draft = None;
            save_preferences(&state.data_dir, &prefs)?;
            state
                .updater
                .set_preferences(value.preference, value.automatic_checks);
            let _ = start_services(&app, &state).await;
            Ok(json!({ "ok": true }))
        }
        "language.get" => {
            let prefs = read_preferences(&state.data_dir);
            Ok(json!({
                "language": prefs.language.unwrap_or_else(|| "en".into()),
                "migrationNotice": prefs.language_migration_notice
            }))
        }
        "language.set" => {
            let lang = p
                .get("language")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "Choose a valid interface language.".to_string())?;
            let mut prefs = read_preferences(&state.data_dir);
            prefs.language = Some(lang.to_string());
            prefs.language_migration_notice = false;
            save_preferences(&state.data_dir, &prefs)?;
            Ok(json!({ "language": lang }))
        }
        "appearance.get" => {
            let prefs = read_preferences(&state.data_dir);
            Ok(json!({
                "theme": prefs.theme.unwrap_or_else(|| "system".into()),
                "style": prefs.ui_style,
                "accent": prefs.accent
            }))
        }
        "appearance.set" => {
            let mut prefs = read_preferences(&state.data_dir);
            if let Some(theme) = p.get("theme").and_then(|v| v.as_str()) {
                if matches!(theme, "system" | "light" | "dark") {
                    prefs.theme = Some(theme.to_string());
                }
            }
            if let Some(style) = p.get("style").and_then(|v| v.as_str()) {
                if matches!(style, "modern" | "glass") {
                    prefs.ui_style = style.to_string();
                }
            }
            if let Some(accent) = p.get("accent").and_then(|v| v.as_str()) {
                if matches!(accent, "indigo" | "cyan" | "emerald" | "violet" | "amber" | "rose") {
                    prefs.accent = accent.to_string();
                }
            }
            save_preferences(&state.data_dir, &prefs)?;
            Ok(json!({
                "theme": prefs.theme.unwrap_or_else(|| "system".into()),
                "style": prefs.ui_style,
                "accent": prefs.accent
            }))
        }
        "mcp.get" => {
            let prefs = read_preferences(&state.data_dir);
            let http_running = state.mcp_http.lock().unwrap().is_some();
            Ok(json!({
                "httpEnabled": prefs.mcp.http_enabled,
                "httpRunning": http_running,
                "port": prefs.mcp.port,
                "permission": prefs.mcp.permission,
                "token": prefs.mcp.token,
                "stdioCommand": "mailgrid-mcp",
                "dataDir": state.data_dir.to_string_lossy()
            }))
        }
        "mcp.update" => {
            let mut prefs = read_preferences(&state.data_dir);
            if let Some(enabled) = p.get("httpEnabled").and_then(|v| v.as_bool()) {
                prefs.mcp.http_enabled = enabled;
            }
            if let Some(port) = p.get("port").and_then(|v| v.as_u64()) {
                if (1024..=65535).contains(&port) {
                    prefs.mcp.port = port as u16;
                }
            }
            if let Some(perm) = p.get("permission") {
                if let Ok(parsed) = serde_json::from_value::<McpPermission>(perm.clone()) {
                    prefs.mcp.permission = parsed;
                }
            }
            if p.get("rotateToken").and_then(|v| v.as_bool()).unwrap_or(false) {
                prefs.mcp.token = generate_token();
            }
            save_preferences(&state.data_dir, &prefs)?;
            *state.mcp_perm.write().unwrap() = prefs.mcp.permission;
            *state.mcp_token.write().unwrap() = Some(prefs.mcp.token.clone());

            if let Some(prev) = state.mcp_http.lock().unwrap().take() {
                prev.shutdown();
            }
            if prefs.mcp.http_enabled {
                if let Ok(store) = state.require_store() {
                    let ports = state.active_ports.lock().unwrap().unwrap_or_default();
                    let backend = McpBackend::Embedded { store, ports };
                    let handle = start_http_server(
                        prefs.mcp.port,
                        backend,
                        state.mcp_perm.clone(),
                        state.mcp_token.clone(),
                    )
                    .await?;
                    *state.mcp_http.lock().unwrap() = Some(handle);
                }
            }
            Ok(json!({
                "httpEnabled": prefs.mcp.http_enabled,
                "httpRunning": state.mcp_http.lock().unwrap().is_some(),
                "port": prefs.mcp.port,
                "permission": prefs.mcp.permission,
                "token": prefs.mcp.token
            }))
        }
        "sidebar.get" => {
            let prefs = read_preferences(&state.data_dir);
            Ok(json!({ "expandedAccounts": prefs.expanded_accounts }))
        }
        "sidebar.update" => {
            let addr = p.get("address").and_then(|v| v.as_str()).ok_or("Invalid account")?;
            let exp = p.get("expanded").and_then(|v| v.as_bool()).ok_or("Invalid expanded flag")?;
            let mut prefs = read_preferences(&state.data_dir);
            prefs.expanded_accounts.insert(addr.to_string(), exp);
            save_preferences(&state.data_dir, &prefs)?;
            Ok(json!({ "ok": true }))
        }
        "updates.get" => Ok(serde_json::to_value(state.updater.snapshot()).unwrap()),
        "updates.check" => {
            let snap = state.updater.check(true).await;
            let _ = app.emit("mailgrid:event", json!({ "event": "update_status", "data": snap }));
            Ok(serde_json::to_value(snap).unwrap())
        }
        "updates.download" | "updates.resume" => {
            let updater = state.updater.clone();
            let app_clone = app.clone();
            tokio::spawn(async move {
                let app_emit = app_clone.clone();
                updater
                    .download(move |progress| {
                        let _ = app_emit.emit(
                            "mailgrid:event",
                            json!({ "event": "update_status", "data": progress }),
                        );
                    })
                    .await;
            });
            Ok(serde_json::to_value(state.updater.snapshot()).unwrap())
        }
        "updates.pause" => {
            let snap = state.updater.pause();
            let _ = app.emit("mailgrid:event", json!({ "event": "update_status", "data": snap }));
            Ok(serde_json::to_value(snap).unwrap())
        }
        "updates.cancel" => {
            let snap = state.updater.cancel();
            let _ = app.emit("mailgrid:event", json!({ "event": "update_status", "data": snap }));
            Ok(serde_json::to_value(snap).unwrap())
        }
        "updates.preferences" => {
            let pref: UpdatePreference = serde_json::from_value(
                p.get("preference").cloned().unwrap_or_else(|| json!("manual")),
            )
            .map_err(|_| "Invalid update preference.".to_string())?;
            let auto_checks = p
                .get("automaticChecks")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let mut prefs = read_preferences(&state.data_dir);
            prefs.updates.preference = pref;
            prefs.updates.automatic_checks = auto_checks;
            save_preferences(&state.data_dir, &prefs)?;
            let snap = state.updater.set_preferences(pref, auto_checks);
            let _ = app.emit("mailgrid:event", json!({ "event": "update_status", "data": snap }));
            Ok(serde_json::to_value(snap).unwrap())
        }
        "updates.install" => {
            let Some((artifact, _env, _file)) = state.updater.verified_artifact_and_envelope() else {
                return Err("Download and verify an update first.".into());
            };
            // Explicit user-approved installation: stop mail services cleanly, then launch installer.
            stop_services(&state);
            let _ = app.opener().open_path(artifact.to_string_lossy(), None::<&str>);
            Ok(serde_json::to_value(state.updater.snapshot()).unwrap())
        }
        "status" => {
            let stored = load_settings(&state.data_dir).unwrap_or_default();
            let configured = stored.ports;
            let active = *state.active_ports.lock().unwrap();
            let running = state.store.lock().unwrap().is_some();
            let err = state.service_error.lock().unwrap().clone();
            let startup = os_integration::refresh_startup_status(stored.start_at_login, state.test_mode);
            let notification_status = os_integration::current_notification_status();
            Ok(json!({
                "running": running,
                "ports": active.unwrap_or(configured),
                "configuredPorts": configured,
                "restartPending": active.map(|a| a != configured).unwrap_or(false),
                "updateReady": state.updater.snapshot().phase == "ready",
                "dataDir": state.data_dir.to_string_lossy(),
                "error": err,
                "startup": startup,
                "notificationStatus": notification_status
            }))
        }
        "settings.get" => {
            let s = load_settings(&state.data_dir).unwrap_or_default();
            let prefs = read_preferences(&state.data_dir);
            Ok(json!({
                "ports": s.ports,
                "retentionDays": s.retention_days,
                "startAtLogin": s.start_at_login,
                "notificationsEnabled": s.notifications_enabled,
                "theme": prefs.theme.unwrap_or_else(|| "system".into())
            }))
        }
        "settings.update" => {
            let next: Settings = serde_json::from_value(p.clone()).map_err(|e| e.to_string())?;
            save_settings(&state.data_dir, &next)?;
            if let Some(theme) = p.get("theme").and_then(|v| v.as_str()) {
                let mut prefs = read_preferences(&state.data_dir);
                prefs.theme = Some(theme.to_string());
                save_preferences(&state.data_dir, &prefs)?;
            }
            if let Ok(store) = state.require_store() {
                store.prune(next.retention_days);
            }
            let startup = os_integration::configure_startup(next.start_at_login, state.test_mode);
            let _ = app.emit(
                "mailgrid:event",
                json!({ "event": "startup_status", "data": startup }),
            );
            let active = *state.active_ports.lock().unwrap();
            let restart = active.map(|a| a != next.ports).unwrap_or(true);
            Ok(json!({
                "settings": next,
                "restartRequired": restart,
                "startup": startup
            }))
        }
        "accounts.credentials" => {
            let address = p
                .get("address")
                .and_then(|v| v.as_str())
                .ok_or("Choose an account.")?;
            Ok(serde_json::to_value(state.credentials.get(address)).unwrap())
        }
        "accounts.list" => {
            let store = state.require_store()?;
            Ok(serde_json::to_value(store.list_accounts()?).unwrap())
        }
        "accounts.create" => {
            let store = state.require_store()?;
            let address = p.get("address").and_then(|v| v.as_str()).unwrap_or("");
            let password = p.get("password").and_then(|v| v.as_str()).unwrap_or("");
            let (addr, pw) = store.create_account(address, password)?;
            state.credentials.remember(&addr, &pw);
            Ok(json!({ "address": addr, "password": pw }))
        }
        "accounts.updatePassword" => {
            let store = state.require_store()?;
            let address = p.get("address").and_then(|v| v.as_str()).unwrap_or("");
            let password = p.get("password").and_then(|v| v.as_str()).unwrap_or("");
            let pw = store.update_password(address, password)?;
            state.credentials.remember(address, &pw);
            Ok(json!({ "address": address.to_ascii_lowercase(), "password": pw }))
        }
        "accounts.resetPassword" => {
            let store = state.require_store()?;
            let address = p.get("address").and_then(|v| v.as_str()).unwrap_or("");
            let pw = store.reset_password(address)?;
            state.credentials.remember(address, &pw);
            Ok(json!({ "password": pw }))
        }
        "accounts.verifyPassword" => {
            let store = state.require_store()?;
            let address = p.get("address").and_then(|v| v.as_str()).unwrap_or("");
            let password = p.get("password").and_then(|v| v.as_str()).unwrap_or("");
            if !store.authenticate(address, password) {
                return Err("password does not match this account".into());
            }
            state.credentials.remember(address, password);
            Ok(json!({ "ok": true }))
        }
        "accounts.delete" => {
            let store = state.require_store()?;
            let address = p.get("address").and_then(|v| v.as_str()).unwrap_or("");
            store.delete_account(address)?;
            state.credentials.forget(address);
            let mut prefs = read_preferences(&state.data_dir);
            prefs.expanded_accounts.remove(address);
            let _ = save_preferences(&state.data_dir, &prefs);
            Ok(json!({ "ok": true }))
        }
        "folders.list" => {
            let store = state.require_store()?;
            let account = p.get("account").and_then(|v| v.as_str()).unwrap_or("catchall");
            Ok(serde_json::to_value(store.list_folders(account)?).unwrap())
        }
        "messages.unreadCounts" => {
            let store = state.require_store()?;
            let counts = store.unread_counts()?;
            let _ = app.emit("mailgrid:event", json!({ "event": "unread_counts", "data": counts }));
            Ok(serde_json::to_value(counts).unwrap())
        }
        "messages.list" => {
            let store = state.require_store()?;
            let account = p.get("account").and_then(|v| v.as_str()).unwrap_or("catchall");
            let folder = p.get("folder").and_then(|v| v.as_str()).unwrap_or("INBOX");
            let query = p.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let limit = p.get("limit").and_then(|v| v.as_u64()).unwrap_or(500) as usize;
            Ok(serde_json::to_value(store.list_messages(account, folder, query, limit)?).unwrap())
        }
        "messages.get" => {
            let store = state.require_store()?;
            let account = p.get("account").and_then(|v| v.as_str()).unwrap_or("catchall");
            let folder = p.get("folder").and_then(|v| v.as_str()).unwrap_or("INBOX");
            let uid = p.get("uid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            Ok(serde_json::to_value(store.message_detail(account, folder, uid)?).unwrap())
        }
        "messages.update" => {
            let store = state.require_store()?;
            let action: MessageAction = serde_json::from_value(p).map_err(|e| e.to_string())?;
            let count = store.update_messages(&action)?;
            Ok(json!({ "count": count }))
        }
        "messages.delete" => {
            let store = state.require_store()?;
            let account = p.get("account").and_then(|v| v.as_str()).unwrap_or("catchall");
            let folder = p.get("folder").and_then(|v| v.as_str()).unwrap_or("INBOX");
            let uid = p.get("uid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            store.delete_to_trash(account, folder, uid)?;
            Ok(json!({ "ok": true }))
        }
        "messages.markRead" => {
            let store = state.require_store()?;
            let account = p.get("account").and_then(|v| v.as_str()).unwrap_or("catchall");
            let folder = p.get("folder").and_then(|v| v.as_str()).unwrap_or("INBOX");
            let uid = p.get("uid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            store.mark_read(account, folder, uid)?;
            Ok(json!({ "ok": true }))
        }
        "messages.attachment" => {
            let store = state.require_store()?;
            let account = p.get("account").and_then(|v| v.as_str()).unwrap_or("catchall");
            let folder = p.get("folder").and_then(|v| v.as_str()).unwrap_or("INBOX");
            let uid = p.get("uid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let index = p.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            Ok(serde_json::to_value(store.get_attachment(account, folder, uid, index)?).unwrap())
        }
        "compose.send" => {
            let store = state.require_store()?;
            let req: ComposeRequest = serde_json::from_value(p).map_err(|e| e.to_string())?;
            store.compose(&req)?;
            Ok(json!({ "ok": true }))
        }
        _ => Err(format!("Unsupported request: {method}")),
    }
}

#[tauri::command]
async fn mailgrid_restart(app: AppHandle, state: State<'_, AppState>) -> Result<Value, String> {
    stop_services(&state);
    start_services(&app, &state).await?;
    Ok(json!({ "running": true }))
}

#[tauri::command]
async fn mailgrid_relaunch(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    stop_services(&state);
    app.restart();
}

#[tauri::command]
async fn mailgrid_open_external(app: AppHandle, url: String) -> Result<(), String> {
    let parsed = url::Url::parse(&url).map_err(|_| "Invalid URL.")?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("Only HTTP and HTTPS links can open in the browser.".into());
    }
    app.opener()
        .open_url(parsed.as_str(), None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn mailgrid_system_settings(app: AppHandle, kind: String) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let target = match kind.as_str() {
        "notifications" => "x-apple.systempreferences:com.apple.preference.notifications",
        "startup" => "x-apple.systempreferences:com.apple.LoginItems-Settings.extension",
        "privacy" => "x-apple.systempreferences:com.apple.preference.security?Privacy",
        _ => return Err("Unknown system setting.".into()),
    };
    #[cfg(target_os = "windows")]
    let target = match kind.as_str() {
        "notifications" => "ms-settings:notifications",
        "startup" => "ms-settings:startupapps",
        "privacy" => "ms-settings:privacy",
        _ => return Err("Unknown system setting.".into()),
    };
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        app.opener()
            .open_url(target, None::<&str>)
            .map_err(|e| e.to_string())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (app, kind);
        Err("Open your desktop system settings and enable Mail Grid.".into())
    }
}

#[tauri::command]
async fn mailgrid_test_notification(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let settings = load_settings(&state.data_dir).unwrap_or_default();
    if !settings.notifications_enabled {
        return Err("Enable and save notifications first.".into());
    }
    let mut p = read_preferences(&state.data_dir);
    if !p.notifications_requested {
        p.notifications_requested = true;
        let _ = save_preferences(&state.data_dir, &p);
    }
    let blocked = os_integration::send_notification(
        &app,
        "Mail Grid",
        "Test notification",
        "Notifications are working",
        state.test_mode,
    );
    if let Some(msg) = blocked {
        let _ = app.emit(
            "mailgrid:event",
            json!({ "event": "notification_status", "data": { "message": msg } }),
        );
    } else {
        let _ = app.emit(
            "mailgrid:event",
            json!({ "event": "notification_status", "data": { "message": "" } }),
        );
    }
    let _ = app.emit(
        "mailgrid:event",
        json!({
            "event": "notification_test",
            "data": { "account": "catchall", "from": "Mail Grid", "subject": "Notifications are working" }
        }),
    );
    Ok(())
}

#[tauri::command]
async fn mailgrid_copy(app: AppHandle, value: String, label: Option<String>) -> Result<bool, String> {
    let safe_val: String = value.chars().take(1_048_576).collect();
    app.clipboard()
        .write_text(safe_val)
        .map_err(|e| e.to_string())?;
    let clean_label = label
        .unwrap_or_else(|| "Content".into())
        .trim()
        .chars()
        .take(80)
        .collect::<String>();
    let _ = app.emit(
        "mailgrid:event",
        json!({ "event": "clipboard_copied", "data": { "label": clean_label } }),
    );
    Ok(true)
}

fn acknowledge_mac_update(data_dir: &PathBuf) {
    let args: Vec<String> = std::env::args().collect();
    let token_idx = args.iter().position(|a| a == "--mailgrid-update-token");
    let work_idx = args.iter().position(|a| a == "--mailgrid-update-work");
    if let (Some(ti), Some(wi)) = (token_idx, work_idx) {
        if let (Some(token), Some(work)) = (args.get(ti + 1), args.get(wi + 1)) {
            let root = data_dir.join("updates");
            let work_path = PathBuf::from(work);
            if work_path.starts_with(&root) {
                let health = json!({
                    "token": token,
                    "version": env!("CARGO_PKG_VERSION"),
                    "pid": std::process::id()
                });
                let _ = std::fs::write(work_path.join("health.json"), health.to_string());
            }
        }
    }
}

fn main() {
    let test_mode = std::env::args().any(|a| a == "--test-mode");

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .register_uri_scheme_protocol("mailgrid-asset", |ctx, request| {
            let app = ctx.app_handle();
            let state = app.state::<AppState>();
            let uri = request.uri().to_string();
            let store_opt = state.store.lock().unwrap().clone();
            match store_opt {
                Some(store) => match local_assets::resolve_asset_request(&store, &uri) {
                    Ok((mime, bytes)) => tauri::http::Response::builder()
                        .status(200)
                        .header("Content-Type", mime)
                        .header("Cache-Control", "no-store")
                        .body(bytes)
                        .unwrap(),
                    Err((status, msg)) => tauri::http::Response::builder()
                        .status(status)
                        .header("Content-Type", "text/plain")
                        .body(msg.into_bytes())
                        .unwrap(),
                },
                None => tauri::http::Response::builder()
                    .status(503)
                    .body(b"Mail store not ready".to_vec())
                    .unwrap(),
            }
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            let data_dir = resolve_data_dir(&handle);
            let _ = std::fs::create_dir_all(&data_dir);
            let prefs = initialize_profile(&data_dir);

            let public_keys = load_public_keys(&handle);
            let test_origin = std::env::var("MAILGRID_UPDATE_TEST_ORIGIN").ok();
            let platform = if cfg!(target_os = "macos") {
                "darwin"
            } else if cfg!(target_os = "windows") {
                "win32"
            } else {
                "linux"
            };
            let arch = if cfg!(target_arch = "aarch64") {
                "arm64"
            } else {
                "x64"
            };
            let pkg_type = if cfg!(target_os = "macos") {
                "mac"
            } else if cfg!(target_os = "windows") {
                "nsis"
            } else {
                "deb"
            };
            let release_cfg = ReleaseSourceConfig {
                github_repo: std::env::var("MAILGRID_GITHUB_REPO")
                    .unwrap_or_else(|_| DEFAULT_GITHUB_REPO.to_string()),
                test_origin: test_origin.clone(),
                public_keys: public_keys.clone(),
                platform: platform.into(),
                arch: arch.into(),
                package_type: pkg_type.into(),
                system_version: "13.0.0".into(),
            };
            let supported = !public_keys.is_empty();
            let updater = Arc::new(UpdateManager::new(
                env!("CARGO_PKG_VERSION").to_string(),
                release_cfg,
                data_dir.join("updates/downloads"),
                supported,
                if supported {
                    None
                } else {
                    Some("Update service is not configured for this installation.".into())
                },
                prefs.updates.preference,
                prefs.updates.automatic_checks,
            ));

            let app_state = AppState {
                data_dir: data_dir.clone(),
                test_mode,
                store: Mutex::new(None),
                listeners: Mutex::new(None),
                ipc: Mutex::new(None),
                mcp_http: Mutex::new(None),
                mcp_perm: Arc::new(RwLock::new(prefs.mcp.permission)),
                mcp_token: Arc::new(RwLock::new(Some(prefs.mcp.token.clone()))),
                active_ports: Mutex::new(None),
                service_error: Mutex::new("The local mail engine is starting.".into()),
                credentials: CredentialVault::new(test_mode),
                updater,
            };

            app.manage(app_state);

            // Initialize native OS notification delegate (so macOS displays foreground banners)
            os_integration::init_notifications();

            // Show main window unless launched silently at login (`--hidden`)
            let start_hidden = std::env::args().any(|a| a == "--hidden");
            if !start_hidden {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.set_focus();
                }
            }

            // System tray setup with embedded icon (close to tray; Quit stops capture cleanly without installing updates)
            if !test_mode {
                let open_item = MenuItem::with_id(app, "open", "Open Mail Grid", true, None::<&str>)?;
                let sep = PredefinedMenuItem::separator(app)?;
                let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
                let menu = Menu::with_items(app, &[&open_item, &sep, &quit_item])?;

                let mut tray_builder = TrayIconBuilder::with_id("mailgrid-tray")
                    .menu(&menu)
                    .tooltip("Mail Grid")
                    .show_menu_on_left_click(false)
                    .on_tray_icon_event(|tray, event| {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = event
                        {
                            let app = tray.app_handle();
                            if let Some(w) = app.get_webview_window("main") {
                                let _ = w.show();
                                let _ = w.unminimize();
                                let _ = w.set_focus();
                            }
                        }
                    })
                    .on_menu_event(|app, event| match event.id.as_ref() {
                        "open" => {
                            if let Some(w) = app.get_webview_window("main") {
                                let _ = w.show();
                                let _ = w.unminimize();
                                let _ = w.set_focus();
                            }
                        }
                        "quit" => {
                            stop_services(&app.state::<AppState>());
                            app.exit(0);
                        }
                        _ => {}
                    });

                if let Ok(tray_img) = tauri::image::Image::from_bytes(include_bytes!("../../assets/tray.png")) {
                    tray_builder = tray_builder.icon(tray_img);
                    #[cfg(target_os = "macos")]
                    {
                        tray_builder = tray_builder.icon_as_template(true);
                    }
                }

                let _tray = tray_builder.build(app)?;
            }

            if prefs.onboarding.as_ref().map(|o| o.completed).unwrap_or(false) {
                let h = handle.clone();
                tauri::async_runtime::spawn(async move {
                    let st = h.state::<AppState>();
                    let _ = start_services(&h, &st).await;
                });
            }

            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                let app = window.app_handle();
                let st = app.state::<AppState>();
                let completed = read_preferences(&st.data_dir)
                    .onboarding
                    .as_ref()
                    .map(|o| o.completed)
                    .unwrap_or(false);
                if completed {
                    api.prevent_close();
                    let _ = window.hide();
                } else {
                    stop_services(&st);
                }
            }
            WindowEvent::Focused(true) => {
                let app = window.app_handle();
                let st = app.state::<AppState>();
                let stored = load_settings(&st.data_dir).unwrap_or_default();
                let startup = os_integration::refresh_startup_status(stored.start_at_login, st.test_mode);
                let _ = app.emit(
                    "mailgrid:event",
                    json!({ "event": "startup_status", "data": startup }),
                );
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            mailgrid_request,
            mailgrid_restart,
            mailgrid_relaunch,
            mailgrid_open_external,
            mailgrid_system_settings,
            mailgrid_test_notification,
            mailgrid_copy,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Mail Grid")
        .run(|app, event| {
            #[cfg(target_os = "macos")]
            if let RunEvent::Reopen { has_visible_windows: false, .. } = event {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.unminimize();
                    let _ = w.set_focus();
                }
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (app, event);
        });
}
