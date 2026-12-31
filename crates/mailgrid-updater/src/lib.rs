pub mod download;
pub mod releases;

pub use download::{ResumableDownloader, TransferJournal, TransferProgress, TransferStatus};
pub use releases::{
    fetch_latest_release, is_allowed_update_url, verify_release, Release, ReleaseEnvelope,
    ReleaseFile, ReleaseResult, ReleaseSourceConfig, ReleaseTarget, UpdatePreference,
    DEFAULT_GITHUB_REPO,
};

use semver::Version;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateReleaseSummary {
    pub version: String,
    pub title: String,
    pub notes: String,
    pub published_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSnapshot {
    pub phase: String,
    pub current_version: String,
    pub preference: UpdatePreference,
    pub automatic_checks: bool,
    pub effective_mode: UpdatePreference,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release: Option<UpdateReleaseSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resumable: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub struct UpdateManager {
    pub cfg: ReleaseSourceConfig,
    pub current_version: String,
    pub downloads_dir: PathBuf,
    pub supported: bool,
    state: Mutex<UpdateSnapshot>,
    latest: Mutex<Option<(Release, ReleaseTarget, ReleaseEnvelope)>>,
    cancel_flag: Mutex<Arc<AtomicBool>>,
}

impl UpdateManager {
    pub fn new(
        current_version: String,
        cfg: ReleaseSourceConfig,
        downloads_dir: PathBuf,
        supported: bool,
        unsupported_reason: Option<String>,
        preference: UpdatePreference,
        automatic_checks: bool,
    ) -> Self {
        let initial = UpdateSnapshot {
            phase: if supported { "idle" } else { "unsupported" }.to_string(),
            current_version: current_version.clone(),
            preference,
            automatic_checks,
            effective_mode: preference,
            release: None,
            size: None,
            progress: None,
            saved_bytes: None,
            total_bytes: None,
            resumable: None,
            notice: None,
            checked_at: None,
            error: if supported { None } else { unsupported_reason },
        };
        Self {
            cfg,
            current_version,
            downloads_dir,
            supported,
            state: Mutex::new(initial),
            latest: Mutex::new(None),
            cancel_flag: Mutex::new(Arc::new(AtomicBool::new(false))),
        }
    }

    pub fn snapshot(&self) -> UpdateSnapshot {
        self.state.lock().unwrap().clone()
    }

    pub fn set_preferences(&self, preference: UpdatePreference, automatic_checks: bool) -> UpdateSnapshot {
        let mut st = self.state.lock().unwrap();
        st.preference = preference;
        st.effective_mode = preference;
        st.automatic_checks = automatic_checks;
        st.clone()
    }

    pub fn restore_saved(&self) -> UpdateSnapshot {
        if !self.supported {
            return self.snapshot();
        }
        let dl = ResumableDownloader::new(self.downloads_dir.clone(), self.cfg.clone());
        let Some(saved) = dl.read_saved() else {
            return self.snapshot();
        };
        let cur = Version::parse(&self.current_version).unwrap_or_else(|_| Version::new(0, 0, 0));
        let next = Version::parse(&saved.identity.version).unwrap_or_else(|_| Version::new(0, 0, 0));
        if next <= cur {
            let _ = dl.cancel();
            return self.snapshot();
        }
        if matches!(saved.status, TransferStatus::Cancelled | TransferStatus::Blocked) {
            return self.snapshot();
        }
        if let Some(target) = saved
            .release
            .targets
            .iter()
            .find(|t| t.id() == saved.identity.target)
            .cloned()
        {
            *self.latest.lock().unwrap() = Some((saved.release.clone(), target, saved.envelope));
        }
        let mut st = self.state.lock().unwrap();
        st.phase = match saved.status {
            TransferStatus::Ready => "ready",
            TransferStatus::Paused => "paused",
            _ => "available",
        }
        .to_string();
        st.release = Some(UpdateReleaseSummary {
            version: saved.release.version,
            title: saved.release.title,
            notes: saved.release.notes,
            published_at: saved.release.published_at,
        });
        st.size = Some(saved.identity.file.size);
        st.total_bytes = Some(saved.identity.file.size);
        st.saved_bytes = Some(saved.saved);
        st.progress = Some((saved.saved as f64 / saved.identity.file.size.max(1) as f64) * 100.0);
        st.resumable = Some(saved.range_support);
        st.clone()
    }

    pub async fn check(&self, interactive: bool) -> UpdateSnapshot {
        if !self.supported {
            return self.snapshot();
        }
        let prev = {
            let mut st = self.state.lock().unwrap();
            if matches!(
                st.phase.as_str(),
                "downloading" | "paused" | "verifying" | "installing" | "ready"
            ) {
                return st.clone();
            }
            let p = st.clone();
            st.phase = "checking".to_string();
            st.error = None;
            p
        };

        match fetch_latest_release(&self.cfg).await {
            Ok(res) => {
                let cur = Version::parse(&self.current_version).unwrap_or_else(|_| Version::new(0, 0, 0));
                let mut st = self.state.lock().unwrap();
                st.checked_at = Some(chrono::Utc::now().to_rfc3339());
                if let (Some(rel), Some(target), Some(env)) = (res.release, res.target, res.envelope) {
                    let next = Version::parse(&rel.version).unwrap_or_else(|_| Version::new(0, 0, 0));
                    if next > cur {
                        let size = target
                            .files
                            .iter()
                            .find(|f| f.has_role("update"))
                            .map(|f| f.size);
                        st.phase = "available".to_string();
                        st.release = Some(UpdateReleaseSummary {
                            version: rel.version.clone(),
                            title: rel.title.clone(),
                            notes: rel.notes.clone(),
                            published_at: rel.published_at.clone(),
                        });
                        st.size = size;
                        st.total_bytes = size;
                        *self.latest.lock().unwrap() = Some((rel, target, env));
                        return st.clone();
                    }
                }
                st.phase = "idle".to_string();
                st.release = None;
                st.size = None;
                st.progress = None;
                st.clone()
            }
            Err(err) => {
                let mut st = self.state.lock().unwrap();
                if interactive {
                    st.phase = "error".to_string();
                    st.error = Some(err);
                } else {
                    *st = prev;
                }
                st.clone()
            }
        }
    }

    pub async fn download<F>(&self, mut emit: F) -> UpdateSnapshot
    where
        F: FnMut(UpdateSnapshot),
    {
        let Some((release, target, envelope)) = self.latest.lock().unwrap().clone() else {
            return self.snapshot();
        };
        let Some(file) = target.files.iter().find(|f| f.has_role("update")).cloned() else {
            return self.snapshot();
        };
        let flag = Arc::new(AtomicBool::new(false));
        *self.cancel_flag.lock().unwrap() = flag.clone();

        {
            let mut st = self.state.lock().unwrap();
            st.phase = "downloading".to_string();
            st.error = None;
            st.notice = None;
            emit(st.clone());
        }

        let dl = ResumableDownloader::new(self.downloads_dir.clone(), self.cfg.clone());
        let res = dl
            .download(release, target.id(), file.clone(), envelope, flag, |prog| {
                let mut st = self.state.lock().unwrap();
                st.phase = prog.phase;
                st.saved_bytes = Some(prog.saved_bytes);
                st.total_bytes = Some(prog.total_bytes);
                st.resumable = Some(prog.resumable);
                st.notice = prog.notice;
                st.progress = Some((prog.saved_bytes as f64 / prog.total_bytes.max(1) as f64) * 100.0);
                emit(st.clone());
            })
            .await;

        let mut st = self.state.lock().unwrap();
        match res {
            Ok(_) => {
                st.phase = "ready".to_string();
                st.progress = Some(100.0);
                st.saved_bytes = Some(file.size);
                st.total_bytes = Some(file.size);
                st.error = None;
            }
            Err(err) => {
                if st.phase != "paused" && st.phase != "available" {
                    st.phase = "error".to_string();
                    st.error = Some(err);
                }
            }
        }
        let snap = st.clone();
        emit(snap.clone());
        snap
    }

    pub fn pause(&self) -> UpdateSnapshot {
        self.cancel_flag.lock().unwrap().store(true, Ordering::SeqCst);
        let dl = ResumableDownloader::new(self.downloads_dir.clone(), self.cfg.clone());
        let _ = dl.pause();
        let mut st = self.state.lock().unwrap();
        st.phase = "paused".to_string();
        st.clone()
    }

    pub fn cancel(&self) -> UpdateSnapshot {
        self.cancel_flag.lock().unwrap().store(true, Ordering::SeqCst);
        let dl = ResumableDownloader::new(self.downloads_dir.clone(), self.cfg.clone());
        let _ = dl.cancel();
        let mut st = self.state.lock().unwrap();
        st.phase = "available".to_string();
        st.progress = None;
        st.saved_bytes = Some(0);
        st.error = None;
        st.clone()
    }

    pub fn verified_artifact_and_envelope(&self) -> Option<(PathBuf, ReleaseEnvelope, ReleaseFile)> {
        let dl = ResumableDownloader::new(self.downloads_dir.clone(), self.cfg.clone());
        let saved = dl.read_saved()?;
        let path = dl.verified_path();
        if !path.exists() {
            return None;
        }
        Some((path, saved.envelope, saved.identity.file))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use ed25519_dalek::{pkcs8::EncodePublicKey, Signer, SigningKey};

    #[test]
    fn test_ed25519_manifest_verification_and_redirect_allowlist() {
        use sha2::{Digest, Sha256};
        let signing_key = SigningKey::from_bytes(&[42u8; 32]);
        let pub_pem = signing_key
            .verifying_key()
            .to_public_key_pem(ed25519_dalek::pkcs8::spki::der::pem::LineEnding::LF)
            .unwrap();
        let pub_der = signing_key.verifying_key().to_public_key_der().unwrap();
        let key_id = hex::encode(Sha256::digest(pub_der.as_bytes()));

        let payload = serde_json::json!({
            "schema": 2,
            "version": "0.4.1",
            "title": "Mail Grid 0.4.1",
            "notes": "Bug fixes",
            "publishedAt": "2026-12-30T00:00:00Z",
            "targets": [
                {
                    "platform": "darwin",
                    "arch": "universal",
                    "packageType": "mac",
                    "minimumSystemVersion": "13.0.0",
                    "files": [
                        {
                            "name": "Mail-Grid-0.4.1-macOS-Universal.dmg",
                            "roles": ["installer", "update"],
                            "url": "https://github.com/example/mail-grid/releases/download/v0.4.1/Mail-Grid-0.4.1-macOS-Universal.dmg",
                            "size": 1024,
                            "sha256": "a".repeat(64),
                            "sha512": "b".repeat(128)
                        }
                    ]
                }
            ]
        })
        .to_string();

        let sig = signing_key.sign(payload.as_bytes());
        let env = ReleaseEnvelope {
            payload: base64::engine::general_purpose::STANDARD.encode(payload.as_bytes()),
            signature: base64::engine::general_purpose::STANDARD.encode(sig.to_bytes()),
            key_id: key_id.clone(),
        };

        let verified = verify_release(&env, &[pub_pem.clone()], None).unwrap();
        assert_eq!(verified.version, "0.4.1");

        // Tampered payload must be rejected
        let tampered_json = payload.replace("0.4.1", "0.9.9");
        let tampered = ReleaseEnvelope {
            payload: base64::engine::general_purpose::STANDARD.encode(tampered_json.as_bytes()),
            signature: env.signature.clone(),
            key_id,
        };
        assert!(verify_release(&tampered, &[pub_pem], None).is_err());

        // Redirect allowlist strictly permits GitHub Release origins and blocks arbitrary external origins
        assert!(is_allowed_update_url(
            "https://github.com/example/mail-grid/releases/latest/download/release-manifest.json",
            None
        ));
        assert!(is_allowed_update_url(
            "https://objects.githubusercontent.com/github-production-release-asset-2e65be/test.dmg",
            None
        ));
        assert!(!is_allowed_update_url("https://evil.example.com/payload.dmg", None));
        assert!(!is_allowed_update_url("http://github.com/downgrade", None));

        // User-controlled default preference must always be Manual
        assert_eq!(UpdatePreference::default(), UpdatePreference::Manual);
    }
}
