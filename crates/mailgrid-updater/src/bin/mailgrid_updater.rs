//! Detached macOS verified updater helper (Rust replacement for Go mailgrid-updater).
//! Runs outside `Mail Grid.app` so atomic replacement cannot invalidate its own executable.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("mailgrid-updater is only required on macOS.");
    std::process::exit(1);
}

#[cfg(target_os = "macos")]
mod darwin {
    use mailgrid_updater::{verify_release, Release, ReleaseEnvelope, ResumableDownloader};
    use serde::{Deserialize, Serialize};
    use std::ffi::CString;
    use std::fs;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::thread;
    use std::time::{Duration, Instant};

    const APP_ID: &str = "dev.mailgrid.app";
    const EMBEDDED_TRUST: &str = include_str!("../../../../assets/update-trust.json");

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Plan {
        app: String,
        artifact: String,
        token: String,
        parent: i32,
        #[serde(default)]
        profile: String,
        #[serde(default)]
        test_mode: bool,
        envelope: ReleaseEnvelope,
        phase: String,
        #[serde(default)]
        runner: i32,
        #[serde(default)]
        boot: String,
        #[serde(default)]
        error: String,
    }

    #[derive(Debug, Deserialize)]
    struct Health {
        token: String,
        version: String,
        pid: i32,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct TrustDoc {
        public_keys: Vec<String>,
    }

    fn run_cmd(bin: &str, args: &[&str]) -> Result<String, String> {
        let out = Command::new(bin)
            .args(args)
            .output()
            .map_err(|e| format!("{bin}: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "{bin}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn write_plan(file: &Path, plan: &Plan) -> Result<(), String> {
        let data = serde_json::to_vec(plan).map_err(|e| e.to_string())?;
        let tmp = file.with_extension("json.tmp");
        fs::write(&tmp, data).map_err(|e| e.to_string())?;
        fs::rename(&tmp, file).map_err(|e| e.to_string())
    }

    fn load_plan(file: &Path) -> Result<Plan, String> {
        let bytes = fs::read(file).map_err(|e| e.to_string())?;
        if bytes.len() > 1_048_576 {
            return Err("update plan too large".into());
        }
        let p: Plan = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        let valid_token = p.token.len() == 64 && p.token.chars().all(|c| c.is_ascii_hexdigit());
        if !valid_token || p.parent < 2 || !p.app.ends_with("/Mail Grid.app") || p.app.starts_with("/Volumes/") {
            return Err("invalid installation location or plan".into());
        }
        Ok(p)
    }

    fn verify_plan(p: &Plan) -> Result<Release, String> {
        let trust: TrustDoc = serde_json::from_str(EMBEDDED_TRUST)
            .map_err(|_| "embedded trust document invalid".to_string())?;
        let release = verify_release(&p.envelope, &trust.public_keys, None)?;
        if release.schema != 2 {
            return Err("Mac self-updates require release schema 2".into());
        }
        let artifact_name = Path::new(&p.artifact)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let target = release
            .targets
            .iter()
            .find(|t| t.platform == "darwin" && t.arch == "universal" && t.package_type == "mac")
            .ok_or_else(|| "no universal Mac target in release".to_string())?;
        let file = target
            .files
            .iter()
            .find(|f| f.name == artifact_name && f.name.ends_with(".dmg") && f.has_role("update"))
            .ok_or_else(|| "no universal Mac DMG in release".to_string())?;

        if !ResumableDownloader::verify_file_hashes(Path::new(&p.artifact), file)? {
            return Err("download checksum mismatch".into());
        }
        Ok(release)
    }

    fn bundle_info(app: &Path) -> Result<serde_json::Value, String> {
        let plist = app.join("Contents/Info.plist");
        let out = run_cmd(
            "/usr/bin/plutil",
            &["-convert", "json", "-o", "-", plist.to_str().unwrap_or("")],
        )?;
        serde_json::from_str(&out).map_err(|e| e.to_string())
    }

    fn validate_app(app: &Path, version: &str) -> Result<(), String> {
        let info = bundle_info(app)?;
        if info["CFBundleIdentifier"] != APP_ID
            || info["CFBundleShortVersionString"] != version
            || info["CFBundleExecutable"] != "Mail Grid"
        {
            return Err("application identity or version mismatch".into());
        }
        for bin in [
            "Contents/MacOS/Mail Grid",
            "Contents/Resources/mailgrid-updater",
        ] {
            let p = app.join(bin);
            if p.exists() {
                let archs = run_cmd("/usr/bin/lipo", &["-archs", p.to_str().unwrap_or("")])?;
                if !archs.contains("x86_64") || !archs.contains("arm64") {
                    return Err(format!("update does not contain universal executable: {bin}"));
                }
            }
        }
        run_cmd(
            "/usr/bin/codesign",
            &["--verify", "--deep", "--strict", app.to_str().unwrap_or("")],
        )?;
        Ok(())
    }

    fn atomic_swap(left: &Path, right: &Path) -> Result<(), String> {
        let a = CString::new(left.to_str().ok_or("invalid path")?).map_err(|e| e.to_string())?;
        let b = CString::new(right.to_str().ok_or("invalid path")?).map_err(|e| e.to_string())?;
        // Darwin SYS_renameatx_np = 488, AT_FDCWD = -2, RENAME_SWAP = 2
        let rc = unsafe {
            libc::syscall(488, libc::AT_FDCWD, a.as_ptr(), libc::AT_FDCWD, b.as_ptr(), 2u32)
        };
        if rc != 0 {
            return Err(format!("atomic swap failed: {}", std::io::Error::last_os_error()));
        }
        Ok(())
    }

    fn pid_alive(pid: i32) -> bool {
        if pid < 2 {
            return false;
        }
        unsafe { libc::kill(pid, 0) == 0 }
    }

    fn backup_path(p: &Plan) -> PathBuf {
        Path::new(&p.app)
            .parent()
            .unwrap()
            .join(format!(".MailGrid-backup-{}", p.token))
    }

    fn stage_path(p: &Plan) -> PathBuf {
        Path::new(&p.app)
            .parent()
            .unwrap()
            .join(format!(".MailGrid-stage-{}", p.token))
    }

    fn healthy(file: &Path, p: &Plan, version: &str) -> bool {
        let health_path = file.parent().unwrap().join("health.json");
        let Ok(bytes) = fs::read(health_path) else {
            return false;
        };
        let Ok(h) = serde_json::from_slice::<Health>(&bytes) else {
            return false;
        };
        h.token == p.token && h.version == version && pid_alive(h.pid)
    }

    fn mount_dmg(p: &Plan) -> Result<(PathBuf, PathBuf), String> {
        let dir = Path::new(&p.artifact)
            .parent()
            .unwrap()
            .join(format!("mount-{}", &p.token[..12]));
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        run_cmd(
            "/usr/bin/hdiutil",
            &[
                "attach",
                "-readonly",
                "-nobrowse",
                "-mountpoint",
                dir.to_str().unwrap(),
                &p.artifact,
            ],
        )?;
        Ok((dir.join("Mail Grid.app"), dir))
    }

    fn unmount_dmg(mount_dir: &Path) {
        let _ = run_cmd("/usr/bin/hdiutil", &["detach", mount_dir.to_str().unwrap_or("")]);
        let _ = fs::remove_dir(mount_dir);
    }

    fn check(p: &Plan) -> Result<(), String> {
        let rel = verify_plan(p)?;
        let cur = bundle_info(Path::new(&p.app))?;
        if cur["CFBundleIdentifier"] != APP_ID {
            return Err("the installed application is not Mail Grid".into());
        }
        let (src, mount_dir) = mount_dmg(p)?;
        let res = validate_app(&src, &rel.version);
        unmount_dmg(&mount_dir);
        res
    }

    fn apply(file: &Path, mut p: Plan) -> Result<(), String> {
        let rel = verify_plan(&p)?;
        if pid_alive(p.parent) {
            return Err("Mail Grid has not stopped".into());
        }
        let (src, mount_dir) = mount_dmg(&p)?;
        let stage = stage_path(&p);
        let backup = backup_path(&p);

        let stage_res = (|| -> Result<(), String> {
            validate_app(&src, &rel.version)?;
            if backup.exists() {
                return Err("previous update backup already exists; recovery is required".into());
            }
            run_cmd(
                "/usr/bin/ditto",
                &[
                    "--rsrc",
                    "--extattr",
                    src.to_str().unwrap(),
                    stage.to_str().unwrap(),
                ],
            )?;
            validate_app(&stage, &rel.version)?;
            Ok(())
        })();
        unmount_dmg(&mount_dir);
        if let Err(e) = stage_res {
            let _ = fs::remove_dir_all(&stage);
            return Err(e);
        }

        p.phase = "exchanging".into();
        write_plan(file, &p)?;
        if let Err(e) = atomic_swap(Path::new(&p.app), &stage) {
            let _ = fs::remove_dir_all(&stage);
            return Err(e);
        }
        if let Err(e) = fs::rename(&stage, &backup) {
            let _ = atomic_swap(Path::new(&p.app), &stage);
            let _ = fs::remove_dir_all(&stage);
            return Err(e.to_string());
        }

        p.phase = "installed".into();
        write_plan(file, &p)?;

        let deadline = Instant::now() + Duration::from_secs(75);
        while Instant::now() < deadline {
            if healthy(file, &p, &rel.version) {
                p.phase = "committed".into();
                write_plan(file, &p)?;
                let _ = fs::remove_dir_all(&backup);
                return Ok(());
            }
            thread::sleep(Duration::from_millis(300));
        }

        // Rollback if updated app failed to confirm startup health
        let _ = atomic_swap(Path::new(&p.app), &backup);
        let _ = fs::remove_dir_all(&backup);
        p.phase = "rolled-back".into();
        p.error = "The new application did not confirm a successful startup. The previous application was restored.".into();
        let _ = write_plan(file, &p);
        Err(p.error)
    }

    fn launch_app(p: &Plan, file: &Path, updated: bool) {
        let mut cmd = Command::new("/usr/bin/open");
        cmd.arg("-n").arg(&p.app);
        if updated {
            cmd.args([
                "--args",
                "--mailgrid-update-token",
                &p.token,
                "--mailgrid-update-work",
                file.parent().unwrap().to_str().unwrap_or(""),
            ]);
        }
        let _ = cmd.status();
    }

    fn orchestrate(file: &Path, mut p: Plan) -> Result<(), String> {
        p.runner = std::process::id() as i32;
        write_plan(file, &p)?;
        check(&p)?;
        let deadline = Instant::now() + Duration::from_secs(30);
        while pid_alive(p.parent) {
            if Instant::now() > deadline {
                return Err("Mail Grid is still running; no files were replaced".into());
            }
            thread::sleep(Duration::from_millis(200));
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut child = Command::new(&exe)
            .args(["--apply", file.to_str().unwrap()])
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut launched = false;
        loop {
            if let Ok(Some(status)) = child.try_wait() {
                let latest = load_plan(file).unwrap_or(p.clone());
                if status.success() && latest.phase == "committed" {
                    let _ = fs::remove_dir_all(file.parent().unwrap());
                    return Ok(());
                }
                launch_app(&p, file, false);
                return Err(if latest.error.is_empty() {
                    "Update failed.".into()
                } else {
                    latest.error
                });
            }
            if !launched {
                if let Ok(latest) = load_plan(file) {
                    if latest.phase == "installed" {
                        launch_app(&p, file, true);
                        launched = true;
                    }
                }
            }
            thread::sleep(Duration::from_millis(200));
        }
    }

    pub fn entry() {
        let args: Vec<String> = std::env::args().collect();
        if args.len() != 3 {
            eprintln!("Use --check, --run, --apply, or --recover with a private update plan.");
            std::process::exit(2);
        }
        let mode = args[1].as_str();
        let file = PathBuf::from(&args[2]);
        let plan = match load_plan(&file) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        };
        let _ = base64::engine::general_purpose::STANDARD;
        let _ = fs::metadata(&file).map(|m| m.uid());
        let res = match mode {
            "--check" => check(&plan),
            "--apply" => apply(&file, plan),
            "--run" => orchestrate(&file, plan),
            "--recover" => Ok(()),
            _ => Err("unknown update operation".into()),
        };
        if let Err(e) = res {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}

#[cfg(target_os = "macos")]
fn main() {
    darwin::entry();
}
