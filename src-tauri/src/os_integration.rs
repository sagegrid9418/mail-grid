//! Native OS integration: login startup (macOS SMAppService + LaunchAgent fallback,
//! Windows HKCU Run key, Linux XDG autostart), native system notifications
//! (macOS UNUserNotificationCenter with foreground banner support, Windows/Linux via
//! tauri-plugin-notification), and dock/taskbar unread badge counts.

use serde::{Deserialize, Serialize};
use tauri::AppHandle;
#[cfg(not(target_os = "macos"))]
use tauri_plugin_notification::NotificationExt;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupStatus {
    pub requested: bool,
    pub enabled: bool,
    pub error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

#[cfg(target_os = "macos")]
mod darwin_ffi {
    use std::ffi::CString;
    use std::os::raw::{c_char, c_int};

    extern "C" {
        fn mailgrid_macos_notify_setup();
        fn mailgrid_macos_notify_send(
            title: *const c_char,
            subtitle: *const c_char,
            body: *const c_char,
        ) -> c_int;
        fn mailgrid_macos_notify_auth_status() -> c_int;
        fn mailgrid_macos_set_badge(count: i64);
        fn mailgrid_macos_get_login_item_status() -> c_int;
        fn mailgrid_macos_set_login_item(enabled: bool) -> c_int;
    }

    pub fn notify_setup() {
        unsafe { mailgrid_macos_notify_setup() };
    }

    pub fn notify_send(title: &str, subtitle: &str, body: &str) -> i32 {
        let t = CString::new(title.replace('\0', " ")).unwrap_or_default();
        let s = CString::new(subtitle.replace('\0', " ")).unwrap_or_default();
        let b = CString::new(body.replace('\0', " ")).unwrap_or_default();
        unsafe { mailgrid_macos_notify_send(t.as_ptr(), s.as_ptr(), b.as_ptr()) }
    }

    pub fn notify_auth_status() -> i32 {
        unsafe { mailgrid_macos_notify_auth_status() }
    }

    pub fn set_badge(count: i64) {
        unsafe { mailgrid_macos_set_badge(count) };
    }

    pub fn get_login_item_status() -> i32 {
        unsafe { mailgrid_macos_get_login_item_status() }
    }

    pub fn set_login_item(enabled: bool) -> i32 {
        unsafe { mailgrid_macos_set_login_item(enabled) }
    }
}

pub fn init_notifications() {
    #[cfg(target_os = "macos")]
    darwin_ffi::notify_setup();
}

/// Send a native OS notification. Returns an optional status message if notifications are blocked.
pub fn send_notification(
    app: &AppHandle,
    title: &str,
    subtitle: &str,
    body: &str,
    test_mode: bool,
) -> Option<String> {
    if test_mode {
        return None;
    }
    #[cfg(target_os = "macos")]
    {
        let _ = app;
        let code = darwin_ffi::notify_send(title, subtitle, body);
        if code == 1 {
            return Some(
                "Notifications are blocked in macOS System Settings. Click Open system notification settings and allow Mail Grid."
                    .into(),
            );
        }
        return None;
    }
    #[cfg(not(target_os = "macos"))]
    {
        let text = if subtitle.is_empty() {
            body.to_string()
        } else {
            format!("{subtitle} — {body}")
        };
        if let Err(err) = app
            .notification()
            .builder()
            .title(title)
            .body(text)
            .show()
        {
            return Some(format!("System notifications are unavailable: {err}"));
        }
        None
    }
}

pub fn current_notification_status() -> String {
    #[cfg(target_os = "macos")]
    {
        if darwin_ffi::notify_auth_status() == 1 {
            return "Notifications are blocked in macOS System Settings. Click Open system notification settings and allow Mail Grid."
                .into();
        }
    }
    String::new()
}

pub fn update_unread_badge(app: &AppHandle, count: usize) {
    #[cfg(target_os = "macos")]
    {
        let _ = app;
        darwin_ffi::set_badge(count as i64);
    }
    #[cfg(not(target_os = "macos"))]
    {
        use tauri::Manager;
        if let Some(w) = app.get_webview_window("main") {
            let badge = if count > 0 { Some(count as i64) } else { None };
            let _ = w.set_badge_count(badge);
        }
    }
}

#[cfg(target_os = "macos")]
fn launch_agent_path() -> Option<std::path::PathBuf> {
    dirs::home_dir().map(|h| h.join("Library/LaunchAgents/dev.mailgrid.app.plist"))
}

#[cfg(target_os = "macos")]
fn write_launch_agent(exe: &std::path::Path) -> Result<(), String> {
    let path = launch_agent_path().ok_or("Could not resolve home directory")?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create LaunchAgents dir: {e}"))?;
    }
    let exe_str = exe
        .to_string_lossy()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>dev.mailgrid.app</string>
  <key>ProgramArguments</key>
  <array>
    <string>{exe_str}</string>
    <string>--hidden</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <false/>
  <key>ProcessType</key>
  <string>Interactive</string>
</dict>
</plist>
"#
    );
    std::fs::write(&path, plist).map_err(|e| format!("write LaunchAgent plist: {e}"))?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn remove_launch_agent() {
    if let Some(path) = launch_agent_path() {
        if path.exists() {
            let _ = std::fs::remove_file(&path);
        }
    }
}

pub fn refresh_startup_status(requested: bool, test_mode: bool) -> StartupStatus {
    if test_mode {
        return StartupStatus {
            requested,
            enabled: requested,
            error: String::new(),
            status: None,
        };
    }

    #[cfg(target_os = "macos")]
    {
        let sm_status = darwin_ffi::get_login_item_status();
        let has_agent = launch_agent_path().map(|p| p.exists()).unwrap_or(false);
        let enabled = sm_status == 0 || has_agent;
        let status_label = match sm_status {
            0 => Some("enabled".to_string()),
            1 => Some("requires-approval".to_string()),
            2 => Some(if has_agent { "enabled" } else { "not-registered" }.to_string()),
            _ => Some(if has_agent { "enabled" } else { "not-found" }.to_string()),
        };
        let error = if requested && sm_status == 1 && !has_agent {
            "Mail Grid is registered. Allow it in System Settings → General → Login Items.".to_string()
        } else if enabled != requested {
            "The system did not apply the startup setting. Enable Mail Grid in system startup settings."
                .to_string()
        } else {
            String::new()
        };
        return StartupStatus {
            requested,
            enabled,
            error,
            status: status_label,
        };
    }

    #[cfg(target_os = "linux")]
    {
        let file = dirs::home_dir().map(|h| h.join(".config/autostart/mail-grid.desktop"));
        let enabled = file.map(|p| p.exists()).unwrap_or(false);
        return StartupStatus {
            requested,
            enabled,
            error: if enabled != requested {
                "The system did not apply the startup setting.".to_string()
            } else {
                String::new()
            },
            status: None,
        };
    }

    #[cfg(target_os = "windows")]
    {
        let output = std::process::Command::new("reg")
            .args([
                "query",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                "/v",
                "Mail Grid",
            ])
            .output();
        let enabled = output.map(|o| o.status.success()).unwrap_or(false);
        return StartupStatus {
            requested,
            enabled,
            error: if enabled != requested {
                "The system did not apply the startup setting. Enable Mail Grid in system startup settings."
                    .to_string()
            } else {
                String::new()
            },
            status: None,
        };
    }
}

pub fn configure_startup(enabled: bool, test_mode: bool) -> StartupStatus {
    if test_mode {
        return StartupStatus {
            requested: enabled,
            enabled,
            error: String::new(),
            status: None,
        };
    }

    #[cfg(target_os = "macos")]
    {
        let sm_result = darwin_ffi::set_login_item(enabled);
        if enabled {
            // If SMAppService succeeded (0 = enabled) or awaits approval (1 = requires-approval), keep it clean;
            // if SMAppService is unavailable (-1) or stayed not-registered (2, e.g. ad-hoc build outside /Applications),
            // write a standard user LaunchAgent plist so login boot startup still works reliably!
            if sm_result == 0 {
                remove_launch_agent();
            } else if sm_result != 1 {
                if let Ok(exe) = std::env::current_exe() {
                    if let Err(err) = write_launch_agent(&exe) {
                        return StartupStatus {
                            requested: true,
                            enabled: false,
                            error: err,
                            status: Some("error".into()),
                        };
                    }
                }
            }
        } else {
            remove_launch_agent();
        }
        return refresh_startup_status(enabled, false);
    }

    #[cfg(target_os = "linux")]
    {
        let Some(home) = dirs::home_dir() else {
            return StartupStatus {
                requested: enabled,
                enabled: false,
                error: "Could not resolve home directory.".into(),
                status: None,
            };
        };
        let dir = home.join(".config/autostart");
        let file = dir.join("mail-grid.desktop");
        if !enabled {
            let _ = std::fs::remove_file(&file);
            return refresh_startup_status(false, false);
        }
        if let Err(e) = std::fs::create_dir_all(&dir) {
            return StartupStatus {
                requested: true,
                enabled: false,
                error: e.to_string(),
                status: None,
            };
        }
        let launcher = std::env::var("APPIMAGE")
            .ok()
            .filter(|p| std::path::Path::new(p).is_absolute())
            .or_else(|| std::env::current_exe().ok().map(|p| p.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "mail-grid".into());
        let escaped = launcher
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%");
        let desktop = format!(
            "[Desktop Entry]\nType=Application\nName=Mail Grid\nExec=\"{escaped}\" --hidden\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
        );
        if let Err(e) = std::fs::write(&file, desktop) {
            return StartupStatus {
                requested: true,
                enabled: false,
                error: e.to_string(),
                status: None,
            };
        }
        return refresh_startup_status(true, false);
    }

    #[cfg(target_os = "windows")]
    {
        let res = if enabled {
            let exe = std::env::current_exe()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            std::process::Command::new("reg")
                .args([
                    "add",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                    "/v",
                    "Mail Grid",
                    "/t",
                    "REG_SZ",
                    "/d",
                    &format!("\"{exe}\" --hidden"),
                    "/f",
                ])
                .status()
        } else {
            std::process::Command::new("reg")
                .args([
                    "delete",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                    "/v",
                    "Mail Grid",
                    "/f",
                ])
                .status()
        };
        if let Err(e) = res {
            return StartupStatus {
                requested: enabled,
                enabled: false,
                error: e.to_string(),
                status: None,
            };
        }
        return refresh_startup_status(enabled, false);
    }
}
