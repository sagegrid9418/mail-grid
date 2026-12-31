use mailgrid_mcp::McpPermission;
use mailgrid_updater::UpdatePreference;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnboardingState {
    pub completed: bool,
    pub version: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupChoices {
    #[serde(default = "default_lang")]
    pub language: String,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default)]
    pub preference: UpdatePreference,
    #[serde(default = "default_true")]
    pub automatic_checks: bool,
}

fn default_lang() -> String {
    "en".to_string()
}
fn default_theme() -> String {
    "system".to_string()
}
fn default_style() -> String {
    "modern".to_string()
}
fn default_accent() -> String {
    "indigo".to_string()
}
fn default_true() -> bool {
    true
}
fn default_mcp_port() -> u16 {
    1080
}

impl Default for SetupChoices {
    fn default() -> Self {
        Self {
            language: default_lang(),
            theme: default_theme(),
            preference: UpdatePreference::Manual,
            automatic_checks: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdatePrefs {
    #[serde(default)]
    pub preference: UpdatePreference,
    #[serde(default = "default_true")]
    pub automatic_checks: bool,
}

impl Default for UpdatePrefs {
    fn default() -> Self {
        Self {
            preference: UpdatePreference::Manual,
            automatic_checks: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpPrefs {
    #[serde(default)]
    pub http_enabled: bool,
    #[serde(default = "default_mcp_port")]
    pub port: u16,
    #[serde(default)]
    pub permission: McpPermission,
    #[serde(default = "generate_token")]
    pub token: String,
}

pub fn generate_token() -> String {
    let mut b = [0u8; 24];
    rand::rngs::OsRng.fill_bytes(&mut b);
    hex::encode(b)
}

impl Default for McpPrefs {
    fn default() -> Self {
        Self {
            http_enabled: false,
            port: default_mcp_port(),
            permission: McpPermission::ManageMail,
            token: generate_token(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPreferences {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default)]
    pub language_migration_notice: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub onboarding: Option<OnboardingState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub setup_draft: Option<SetupChoices>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(default = "default_style")]
    pub ui_style: String,
    #[serde(default = "default_accent")]
    pub accent: String,
    #[serde(default)]
    pub expanded_accounts: BTreeMap<String, bool>,
    #[serde(default)]
    pub notifications_requested: bool,
    #[serde(default)]
    pub updates: UpdatePrefs,
    #[serde(default)]
    pub mcp: McpPrefs,
}

pub fn read_preferences(dir: &Path) -> DesktopPreferences {
    let path = dir.join("desktop-preferences.json");
    fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn save_preferences(dir: &Path, prefs: &DesktopPreferences) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("create prefs dir: {e}"))?;
    let path = dir.join("desktop-preferences.json");
    let tmp = dir.join("desktop-preferences.json.tmp");
    let bytes = serde_json::to_vec_pretty(prefs).map_err(|e| format!("encode prefs: {e}"))?;
    fs::write(&tmp, bytes).map_err(|e| format!("write prefs: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, &path).map_err(|e| format!("commit prefs: {e}"))?;
    Ok(())
}

pub fn initialize_profile(dir: &Path) -> DesktopPreferences {
    let mut prefs = read_preferences(dir);
    let has_existing_profile = prefs.theme.is_some()
        || !prefs.expanded_accounts.is_empty()
        || prefs.notifications_requested
        || [
            "settings.json",
            "accounts.db",
            "mailgrid.db",
            "mailgrid.db-wal",
            "mail.db",
            "mailboxes.db",
        ]
        .iter()
        .any(|name| dir.join(name).exists());

    if prefs.onboarding.is_none() && prefs.setup_draft.is_none() && has_existing_profile {
        prefs.onboarding = Some(OnboardingState {
            completed: true,
            version: 1,
        });
        if prefs.language.is_none() {
            prefs.language = Some("en".to_string());
        }
        let _ = save_preferences(dir, &prefs);
    }
    prefs
}
