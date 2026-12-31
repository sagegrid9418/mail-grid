use base64::Engine;
use ed25519_dalek::{pkcs8::DecodePublicKey, pkcs8::EncodePublicKey, Signature, Verifier, VerifyingKey};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

pub const DEFAULT_GITHUB_REPO: &str = match option_env!("MAILGRID_GITHUB_REPO") {
    Some(v) => v,
    None => "sagegrid9418/mail-grid",
};

pub const ALLOWED_TARGETS: &[&str] = &[
    "darwin/x64/mac",
    "darwin/arm64/mac",
    "darwin/universal/mac",
    "win32/x64/nsis",
    "linux/x64/appimage",
    "linux/x64/deb",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdatePreference {
    Manual,
    Automatic,
}

impl Default for UpdatePreference {
    fn default() -> Self {
        Self::Manual
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseFile {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
    pub sha512: String,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub roles: Vec<String>,
}

impl ReleaseFile {
    pub fn has_role(&self, role: &str) -> bool {
        self.role.as_deref() == Some(role) || self.roles.iter().any(|r| r == role)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseTarget {
    pub platform: String,
    pub arch: String,
    pub package_type: String,
    pub minimum_system_version: String,
    pub files: Vec<ReleaseFile>,
}

impl ReleaseTarget {
    pub fn id(&self) -> String {
        format!("{}/{}/{}", self.platform, self.arch, self.package_type)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub schema: u32,
    pub version: String,
    pub title: String,
    pub notes: String,
    pub published_at: String,
    pub targets: Vec<ReleaseTarget>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseEnvelope {
    pub key_id: String,
    pub payload: String,
    pub signature: String,
}

#[derive(Debug, Clone)]
pub struct ReleaseResult {
    pub release: Option<Release>,
    pub target: Option<ReleaseTarget>,
    pub envelope: Option<ReleaseEnvelope>,
}

pub fn is_allowed_update_url(raw_url: &str, test_origin: Option<&str>) -> bool {
    let Ok(parsed) = Url::parse(raw_url) else {
        return false;
    };
    if let Some(local) = test_origin {
        if let Ok(local_url) = Url::parse(local) {
            if parsed.origin() == local_url.origin() {
                return true;
            }
        }
    }
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    host == "github.com"
        || host == "objects.githubusercontent.com"
        || host == "release-assets.githubusercontent.com"
        || host.ends_with(".githubusercontent.com")
}

pub fn verify_release(
    envelope: &ReleaseEnvelope,
    public_keys_pem: &[String],
    test_origin: Option<&str>,
) -> Result<Release, String> {
    if envelope.payload.is_empty() || envelope.payload.len() > 700_000 {
        return Err("Invalid release envelope.".to_string());
    }
    let payload_bytes = base64::engine::general_purpose::STANDARD
        .decode(&envelope.payload)
        .map_err(|_| "Invalid release payload encoding.".to_string())?;
    let sig_bytes = base64::engine::general_purpose::STANDARD
        .decode(&envelope.signature)
        .map_err(|_| "Invalid release signature encoding.".to_string())?;
    let signature = Signature::from_slice(&sig_bytes)
        .map_err(|_| "Invalid release signature length.".to_string())?;

    let mut trusted = false;
    for pem in public_keys_pem {
        let Ok(key) = VerifyingKey::from_public_key_pem(pem) else {
            continue;
        };
        let Ok(der) = key.to_public_key_der() else {
            continue;
        };
        let key_id = hex::encode(Sha256::digest(der.as_bytes()));
        if key_id == envelope.key_id && key.verify(&payload_bytes, &signature).is_ok() {
            trusted = true;
            break;
        }
    }
    if !trusted {
        return Err("The release signature could not be verified. Nothing was downloaded.".to_string());
    }

    let release: Release = serde_json::from_slice(&payload_bytes)
        .map_err(|_| "Invalid release metadata.".to_string())?;

    if !matches!(release.schema, 1 | 2) {
        return Err("Unsupported release schema.".to_string());
    }
    let ver = Version::parse(&release.version).map_err(|_| "Invalid release version.".to_string())?;
    if !ver.pre.is_empty() {
        return Err("Prerelease versions are not eligible for stable updates.".to_string());
    }
    if release.title.len() > 200 || release.notes.len() > 32_000 || release.targets.is_empty() || release.targets.len() > 8 {
        return Err("Invalid release information.".to_string());
    }

    for target in &release.targets {
        let id = target.id();
        if !ALLOWED_TARGETS.contains(&id.as_str()) {
            return Err("Invalid release target.".to_string());
        }
        Version::parse(&target.minimum_system_version)
            .map_err(|_| "Invalid minimum system version.".to_string())?;
        for file in &target.files {
            if file.name.is_empty()
                || file.name.len() > 200
                || file.name.contains('/')
                || file.name.contains('\\')
                || file.name.contains("..")
                || file.size == 0
                || file.size > 2_147_483_648
                || file.sha256.len() != 64
            {
                return Err("Invalid release artifact.".to_string());
            }
            if !is_allowed_update_url(&file.url, test_origin) && !file.url.starts_with('/') {
                return Err("Untrusted release download URL.".to_string());
            }
        }
    }

    Ok(release)
}

#[derive(Debug, Clone)]
pub struct ReleaseSourceConfig {
    pub github_repo: String,
    pub test_origin: Option<String>,
    pub public_keys: Vec<String>,
    pub platform: String,
    pub arch: String,
    pub package_type: String,
    pub system_version: String,
}

impl ReleaseSourceConfig {
    pub fn manifest_url(&self) -> String {
        if let Some(ref local) = self.test_origin {
            return format!("{}/release-manifest.json", local.trim_end_matches('/'));
        }
        format!(
            "https://github.com/{}/releases/latest/download/release-manifest.json",
            self.github_repo
        )
    }

    pub fn resolve_asset_url(&self, file_url: &str) -> String {
        if file_url.starts_with("http://") || file_url.starts_with("https://") {
            return file_url.to_string();
        }
        if let Some(ref local) = self.test_origin {
            return format!("{}{}", local.trim_end_matches('/'), file_url);
        }
        format!(
            "https://github.com/{}/releases/latest/download/{}",
            self.github_repo,
            file_url.rsplit('/').next().unwrap_or(file_url)
        )
    }
}

pub fn build_http_client(test_origin: Option<String>) -> Result<reqwest::Client, String> {
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.error("Too many redirects.");
        }
        if is_allowed_update_url(attempt.url().as_str(), test_origin.as_deref()) {
            attempt.follow()
        } else {
            attempt.error("Blocked redirect to untrusted origin.")
        }
    });
    reqwest::Client::builder()
        .redirect(policy)
        .timeout(std::time::Duration::from_secs(20))
        .user_agent(format!("MailGrid/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("http client: {e}"))
}

pub async fn fetch_latest_release(cfg: &ReleaseSourceConfig) -> Result<ReleaseResult, String> {
    if cfg.public_keys.is_empty() {
        return Err(
            "Update service is not configured for this installation. Install the latest Mail Grid installer."
                .to_string(),
        );
    }
    let client = build_http_client(cfg.test_origin.clone())?;
    let resp = client
        .get(cfg.manifest_url())
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|_| "Could not check for updates. Check your connection and try again.".to_string())?;

    if resp.status().as_u16() == 404 {
        return Ok(ReleaseResult {
            release: None,
            target: None,
            envelope: None,
        });
    }
    if !resp.status().is_success() {
        return Err(format!(
            "The update service returned {}. Try again later.",
            resp.status().as_u16()
        ));
    }

    let bytes = resp
        .bytes()
        .await
        .map_err(|_| "Could not read update information.".to_string())?;
    if bytes.len() > 1_048_576 {
        return Err("Update metadata is too large.".to_string());
    }

    let body: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| "Invalid update response.".to_string())?;

    let envelope_val = if body.get("release").is_some() {
        if body["release"].is_null() {
            return Ok(ReleaseResult {
                release: None,
                target: None,
                envelope: None,
            });
        }
        body["release"].clone()
    } else {
        body
    };

    let envelope: ReleaseEnvelope = serde_json::from_value(envelope_val)
        .map_err(|_| "Invalid release envelope.".to_string())?;
    let release = verify_release(&envelope, &cfg.public_keys, cfg.test_origin.as_deref())?;

    let target = release
        .targets
        .iter()
        .filter(|t| {
            t.platform == cfg.platform
                && t.package_type == cfg.package_type
                && (t.arch == cfg.arch || (t.platform == "darwin" && t.arch == "universal"))
        })
        .min_by_key(|t| if t.arch == "universal" { 0 } else { 1 })
        .cloned();

    if let Some(ref t) = target {
        let min_sys = Version::parse(&t.minimum_system_version).unwrap_or_else(|_| Version::new(0, 0, 0));
        let cur_sys = coerce_semver(&cfg.system_version);
        if cur_sys < min_sys {
            return Err(
                "This update requires a newer operating system. Your current version will keep working."
                    .to_string(),
            );
        }
    }

    Ok(ReleaseResult {
        release: Some(release),
        target,
        envelope: Some(envelope),
    })
}

fn coerce_semver(input: &str) -> Version {
    let nums: Vec<u64> = input
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .take(3)
        .filter_map(|s| s.parse().ok())
        .collect();
    Version::new(
        *nums.first().unwrap_or(&0),
        *nums.get(1).unwrap_or(&0),
        *nums.get(2).unwrap_or(&0),
    )
}
