use crate::releases::{
    build_http_client, verify_release, Release, ReleaseEnvelope, ReleaseFile, ReleaseSourceConfig,
};
use base64::Engine;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferIdentity {
    pub version: String,
    pub target: String,
    pub file: ReleaseFile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TransferStatus {
    Active,
    Paused,
    Cancelled,
    Ready,
    Blocked,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferJournal {
    pub schema: u32,
    pub identity: TransferIdentity,
    pub release: Release,
    pub envelope: ReleaseEnvelope,
    pub status: TransferStatus,
    pub saved: u64,
    #[serde(default = "default_true")]
    pub range_support: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferProgress {
    pub phase: String,
    pub saved_bytes: u64,
    pub total_bytes: u64,
    pub resumable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
}

pub struct ResumableDownloader {
    dir: PathBuf,
    cfg: ReleaseSourceConfig,
}

impl ResumableDownloader {
    pub fn new(dir: PathBuf, cfg: ReleaseSourceConfig) -> Self {
        Self { dir, cfg }
    }

    fn journal_path(&self) -> PathBuf {
        self.dir.join("transfer.json")
    }
    fn partial_path(&self) -> PathBuf {
        self.dir.join("artifact.partial")
    }
    pub fn verified_path(&self) -> PathBuf {
        self.dir.join("artifact.verified")
    }
    fn reserve_path(&self) -> PathBuf {
        self.dir.join("journal-reserve")
    }

    pub fn write_journal(&self, journal: &TransferJournal) -> Result<(), String> {
        fs::create_dir_all(&self.dir).map_err(|e| format!("create transfer dir: {e}"))?;
        let tmp = self.dir.join("transfer.json.new");
        let bytes = serde_json::to_vec(journal).map_err(|e| format!("encode journal: {e}"))?;
        if let Err(e) = fs::write(&tmp, &bytes) {
            // Free 1 MB reserve on disk-full so Pause/Cancel can still be persisted.
            let _ = fs::remove_file(self.reserve_path());
            fs::write(&tmp, &bytes).map_err(|_| format!("write journal failed: {e}"))?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        }
        fs::rename(&tmp, self.journal_path()).map_err(|e| format!("commit journal: {e}"))?;
        if !self.reserve_path().exists() {
            let _ = fs::write(self.reserve_path(), vec![0u8; 1024 * 1024]);
        }
        Ok(())
    }

    pub fn read_saved(&self) -> Option<TransferJournal> {
        let bytes = fs::read(self.journal_path()).ok()?;
        let mut j: TransferJournal = serde_json::from_slice(&bytes).ok()?;
        if j.schema != 1 || j.saved > j.identity.file.size {
            return None;
        }
        let verified = verify_release(
            &j.envelope,
            &self.cfg.public_keys,
            self.cfg.test_origin.as_deref(),
        )
        .ok()?;
        if verified.version != j.identity.version {
            return None;
        }
        j.release = verified;
        Some(j)
    }

    pub fn pause(&self) -> Result<Option<TransferJournal>, String> {
        let Some(mut j) = self.read_saved() else {
            return Ok(None);
        };
        j.status = TransferStatus::Paused;
        self.write_journal(&j)?;
        Ok(Some(j))
    }

    pub fn cancel(&self) -> Result<(), String> {
        if let Some(mut j) = self.read_saved() {
            j.status = TransferStatus::Cancelled;
            j.saved = 0;
            self.write_journal(&j)?;
        }
        let _ = fs::remove_file(self.partial_path());
        let _ = fs::remove_file(self.verified_path());
        Ok(())
    }

    pub fn verify_file_hashes(path: &Path, expected: &ReleaseFile) -> Result<bool, String> {
        let mut f = fs::File::open(path).map_err(|e| format!("open artifact: {e}"))?;
        let mut h256 = Sha256::new();
        let mut h512 = Sha512::new();
        let mut total = 0u64;
        let mut buf = [0u8; 65536];
        loop {
            let n = f.read(&mut buf).map_err(|e| format!("read artifact: {e}"))?;
            if n == 0 {
                break;
            }
            total += n as u64;
            h256.update(&buf[..n]);
            h512.update(&buf[..n]);
        }
        let actual_256 = hex::encode(h256.finalize());
        let actual_512 = base64::engine::general_purpose::STANDARD.encode(h512.finalize());
        Ok(total == expected.size && actual_256 == expected.sha256 && actual_512 == expected.sha512)
    }

    pub async fn download<F>(
        &self,
        release: Release,
        target_id: String,
        file: ReleaseFile,
        envelope: ReleaseEnvelope,
        cancel_flag: Arc<AtomicBool>,
        mut on_progress: F,
    ) -> Result<PathBuf, String>
    where
        F: FnMut(TransferProgress),
    {
        let identity = TransferIdentity {
            version: release.version.clone(),
            target: target_id,
            file: file.clone(),
        };

        let mut journal = match self.read_saved() {
            Some(mut prev) if prev.identity == identity => {
                prev.status = TransferStatus::Active;
                prev
            }
            _ => {
                let _ = fs::remove_file(self.partial_path());
                let _ = fs::remove_file(self.verified_path());
                TransferJournal {
                    schema: 1,
                    identity: identity.clone(),
                    release,
                    envelope,
                    status: TransferStatus::Active,
                    saved: 0,
                    range_support: true,
                }
            }
        };
        self.write_journal(&journal)?;

        if self.verified_path().exists() {
            on_progress(TransferProgress {
                phase: "verifying".into(),
                saved_bytes: file.size,
                total_bytes: file.size,
                resumable: true,
                notice: None,
            });
            if Self::verify_file_hashes(&self.verified_path(), &file)? {
                journal.saved = file.size;
                journal.status = TransferStatus::Ready;
                self.write_journal(&journal)?;
                return Ok(self.verified_path());
            }
            let _ = fs::remove_file(self.verified_path());
            journal.saved = 0;
            self.write_journal(&journal)?;
        }

        let existing_len = fs::metadata(self.partial_path())
            .map(|m| m.len())
            .unwrap_or(0);
        journal.saved = journal.saved.min(existing_len);

        let mut out_file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(self.partial_path())
            .map_err(|e| format!("open partial file: {e}"))?;
        out_file
            .set_len(journal.saved)
            .map_err(|e| format!("truncate partial file: {e}"))?;
        out_file
            .seek(SeekFrom::Start(journal.saved))
            .map_err(|e| format!("seek partial file: {e}"))?;

        if journal.saved < file.size {
            let client = build_http_client(self.cfg.test_origin.clone())?;
            let download_url = self.cfg.resolve_asset_url(&file.url);
            let mut req = client.get(&download_url).header("Accept-Encoding", "identity");
            let offset = journal.saved;
            if offset > 0 {
                req = req
                    .header("Range", format!("bytes={offset}-"))
                    .header("If-Range", format!("\"{}\"", file.sha256));
            }
            let resp = req
                .send()
                .await
                .map_err(|_| "Could not reach the update service. Your progress is saved.".to_string())?;
            let status = resp.status().as_u16();
            if status == 404 || status == 410 {
                return Err("This release has changed or was withdrawn. Check for updates again.".to_string());
            }
            if status == 206 {
                journal.range_support = true;
                let expected_range = format!("bytes {}-{}/{}", offset, file.size - 1, file.size);
                let actual = resp
                    .headers()
                    .get("content-range")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if actual != expected_range {
                    return Err("The server returned an invalid byte range. Nothing was installed.".to_string());
                }
            } else if status == 200 {
                if offset > 0 {
                    journal.range_support = false;
                    journal.saved = 0;
                    out_file.set_len(0).map_err(|e| e.to_string())?;
                    out_file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
                    self.write_journal(&journal)?;
                    on_progress(TransferProgress {
                        phase: "downloading".into(),
                        saved_bytes: 0,
                        total_bytes: file.size,
                        resumable: false,
                        notice: Some("Resuming was not supported. Download restarted safely.".into()),
                    });
                }
            } else {
                return Err(format!("Download failed with status {status}."));
            }

            let mut stream = resp.bytes_stream();
            let mut last_sync = std::time::Instant::now();
            while let Some(chunk_res) = stream.next().await {
                if cancel_flag.load(Ordering::SeqCst) {
                    let _ = out_file.sync_all();
                    let _ = self.write_journal(&journal);
                    return Err("Download stopped.".to_string());
                }
                let chunk = chunk_res.map_err(|_| "Download interrupted. Your progress is saved.".to_string())?;
                if journal.saved + chunk.len() as u64 > file.size {
                    return Err("The update size did not match verified metadata.".to_string());
                }
                out_file
                    .write_all(&chunk)
                    .map_err(|e| format!("Write failed (check free disk space): {e}"))?;
                journal.saved += chunk.len() as u64;
                if last_sync.elapsed().as_secs() >= 1 {
                    let _ = out_file.sync_data();
                    let _ = self.write_journal(&journal);
                    last_sync = std::time::Instant::now();
                }
                on_progress(TransferProgress {
                    phase: "downloading".into(),
                    saved_bytes: journal.saved,
                    total_bytes: file.size,
                    resumable: journal.range_support,
                    notice: None,
                });
            }
            let _ = out_file.sync_all();
            self.write_journal(&journal)?;
        }

        if cancel_flag.load(Ordering::SeqCst) {
            return Err("Download stopped.".to_string());
        }

        on_progress(TransferProgress {
            phase: "verifying".into(),
            saved_bytes: file.size,
            total_bytes: file.size,
            resumable: journal.range_support,
            notice: None,
        });

        if !Self::verify_file_hashes(&self.partial_path(), &file)? {
            let _ = fs::remove_file(self.partial_path());
            journal.saved = 0;
            journal.status = TransferStatus::Blocked;
            let _ = self.write_journal(&journal);
            return Err("The update checksum did not match. Nothing was installed.".to_string());
        }

        fs::rename(self.partial_path(), self.verified_path())
            .map_err(|e| format!("finalize artifact: {e}"))?;
        journal.status = TransferStatus::Ready;
        self.write_journal(&journal)?;
        Ok(self.verified_path())
    }
}
