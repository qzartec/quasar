use crate::trailer::{
    extract_zip_entry_to_writer, list_zip_entries, sha256_file, sha256_hex, Trailer, ZipEntry,
};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct InstallConfig {
    pub install_dir: PathBuf,
    pub target_exe: Option<PathBuf>,
    pub parent_pid: Option<u32>,
    pub portable: bool,
    pub is_update: bool,
    pub create_start_menu: bool,
    pub create_desktop: bool,
    pub launch_after: bool,
    pub protocol_log: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct ProgressEvent {
    pub step: usize,
    pub percent: u8,
    pub detail: String,
    pub rollback: bool,
}

#[derive(Clone, Debug)]
struct ManifestFile {
    path: String,
    bytes: u64,
    sha256: String,
}

#[derive(Clone, Debug)]
struct ReleaseManifest {
    version: String,
    source_exe_sha256: String,
    files: Vec<ManifestFile>,
}

struct AppliedChange {
    target: PathBuf,
    backup: PathBuf,
    existed: bool,
}

fn log_protocol(path: Option<&Path>, message: &str) {
    let Some(path) = path else { return };
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "[SETUP] {message}");
    }
}

pub fn default_install_dir() -> PathBuf {
    default_install_dir_from(
        read_registered_install_dir(),
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
    )
}

fn default_install_dir_from(
    registered: Option<PathBuf>,
    local_appdata: Option<PathBuf>,
) -> PathBuf {
    if let Some(existing) = registered {
        return existing;
    }
    if let Some(local) = local_appdata {
        return local.join("Programs").join("QUASAR");
    }
    PathBuf::from(r"C:\QUASAR")
}

pub fn installed_version_in(dir: &Path) -> Option<String> {
    let manifest_path = dir.join("manifest.json");
    let raw = fs::read_to_string(&manifest_path).ok()?;
    let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
    if val.get("application")?.as_str()? != "QUASAR" {
        return None;
    }
    val.get("version")?.as_str().map(str::to_owned)
}

pub fn validate_release_path(path: &str) -> Result<(), String> {
    if path.is_empty()
        || path.contains('\\')
        || path.contains(':')
        || path.starts_with('/')
        || path.ends_with('/')
    {
        return Err(format!("Invalid package path: {path}"));
    }
    if !path.bytes().all(|b| {
        b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'@' | b' ' | b'-' | b'/')
    }) {
        return Err(format!("Invalid characters in package path: {path}"));
    }
    let forbidden = [
        "codebase",
        "codebase-data",
        "quasar-data",
        "credentials.vault.json",
        "sessions.json",
        "macros.json",
        "known_hosts",
        "ctl.token",
        "policy.json",
        "storage-location.json",
        "appearance.json",
        "language.json",
    ];
    for comp in path.split('/') {
        if comp.is_empty()
            || comp == "."
            || comp == ".."
            || comp.ends_with('.')
            || comp.ends_with(' ')
        {
            return Err(format!("Invalid path component: {comp}"));
        }
        let lower = comp.to_ascii_lowercase();
        let stem = lower.split('.').next().unwrap_or("");
        if matches!(
            stem,
            "con" | "prn" | "aux" | "nul"
                | "com0" | "com1" | "com2" | "com3" | "com4" | "com5" | "com6" | "com7" | "com8" | "com9"
                | "lpt0" | "lpt1" | "lpt2" | "lpt3" | "lpt4" | "lpt5" | "lpt6" | "lpt7" | "lpt8" | "lpt9"
        ) {
            return Err(format!("Reserved Windows device name: {comp}"));
        }
        if forbidden.contains(&lower.as_str()) {
            return Err(format!("Package path targets protected profile data: {path}"));
        }
    }
    let lower = path.to_ascii_lowercase();
    if path == "QUASAR.exe"
        || matches!(
            lower.as_str(),
            "manifest.json"
                | "readme.txt"
                | "license.txt"
                | "notice"
                | "release-notes.md"
                | "ai-agent-guide.md"
                | "llms.txt"
                | "third-party-notices.txt"
                | "sbom.cdx.json"
                | "codebase.ico"
        )
        || (!path.contains('/') && lower.ends_with(".dll"))
    {
        return Ok(());
    }
    if path.starts_with("licenses/") || path.starts_with("sources/") {
        let blocked_exts = [
            ".exe", ".dll", ".ps1", ".psm1", ".psd1", ".bat", ".cmd", ".vbs", ".vbe", ".js",
            ".jse", ".wsf", ".wsh", ".msi", ".msp", ".com", ".scr", ".hta", ".lnk", ".reg", ".pif",
            ".sh",
        ];
        for ext in blocked_exts {
            if lower.ends_with(ext) {
                return Err(format!("Disallowed extension in package path: {path}"));
            }
        }
        return Ok(());
    }
    Err(format!("Unexpected package path: {path}"))
}

fn parse_manifest(bytes: &[u8], expected_version: &str) -> Result<ReleaseManifest, String> {
    let val: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid manifest.json: {e}"))?;
    let schema = val.get("schema_version").and_then(|v| v.as_u64()).unwrap_or(0);
    let app = val.get("application").and_then(|v| v.as_str()).unwrap_or("");
    let version = val.get("version").and_then(|v| v.as_str()).unwrap_or("");
    let source_exe_sha256 = val
        .get("source_exe_sha256")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if schema != 2 || app != "QUASAR" || (!expected_version.is_empty() && version != expected_version)
    {
        return Err("Release manifest does not match installer metadata.".into());
    }
    let arr = val
        .get("files")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "Release manifest is missing files list.".to_owned())?;
    let mut files = Vec::with_capacity(arr.len());
    for item in arr {
        let path = item
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Manifest entry missing path.".to_owned())?
            .to_owned();
        validate_release_path(&path)?;
        let bytes = item
            .get("bytes")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| format!("Manifest entry missing size: {path}"))?;
        let sha256 = item
            .get("sha256")
            .and_then(|v| v.as_str())
            .ok_or_else(|| format!("Manifest entry missing sha256: {path}"))?
            .to_ascii_lowercase();
        files.push(ManifestFile {
            path,
            bytes,
            sha256,
        });
    }
    Ok(ReleaseManifest {
        version: version.to_owned(),
        source_exe_sha256,
        files,
    })
}

fn read_installed_manifest_paths(install_dir: &Path) -> HashSet<String> {
    let mut set = HashSet::new();
    let path = install_dir.join("manifest.json");
    let Ok(raw) = fs::read(&path) else {
        return set;
    };
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(&raw) else {
        return set;
    };
    if val.get("application").and_then(|v| v.as_str()) != Some("QUASAR") {
        return set;
    }
    if let Some(files) = val.get("files").and_then(|v| v.as_array()) {
        for item in files {
            if let Some(p) = item.get("path").and_then(|v| v.as_str()) {
                if validate_release_path(p).is_ok() {
                    set.insert(p.to_owned());
                }
            }
        }
    }
    set.insert("manifest.json".to_owned());
    set
}

fn verify_pe_x64(path: &Path) -> Result<(), String> {
    let mut f = File::open(path).map_err(|e| format!("Failed to open {}: {e}", path.display()))?;
    let mut mz = [0u8; 2];
    f.read_exact(&mut mz).map_err(|_| "Truncated executable header.".to_owned())?;
    if &mz != b"MZ" {
        return Err("Missing MZ executable signature.".into());
    }
    f.seek(SeekFrom::Start(0x3c)).map_err(|_| "Truncated PE offset.".to_owned())?;
    let mut off_buf = [0u8; 4];
    f.read_exact(&mut off_buf).map_err(|_| "Failed to read PE offset.".to_owned())?;
    let pe_off = u64::from(u32::from_le_bytes(off_buf));
    f.seek(SeekFrom::Start(pe_off)).map_err(|_| "Invalid PE header offset.".to_owned())?;
    let mut sig = [0u8; 6];
    f.read_exact(&mut sig).map_err(|_| "Truncated PE signature.".to_owned())?;
    if &sig[0..4] != b"PE\0\0" || u16::from_le_bytes([sig[4], sig[5]]) != 0x8664 {
        return Err("Expected a Windows x64 executable.".into());
    }
    Ok(())
}

fn move_with_retry(src: &Path, dst: &Path) -> Result<(), String> {
    for attempt in 0..16 {
        match fs::rename(src, dst) {
            Ok(()) => return Ok(()),
            Err(err) => {
                if attempt + 1 >= 16 {
                    return Err(format!(
                        "Failed to move {} -> {}: {err}",
                        src.display(),
                        dst.display()
                    ));
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
    Ok(())
}

fn delete_with_retry(target: &Path) -> Result<(), String> {
    for attempt in 0..16 {
        if !target.exists() {
            return Ok(());
        }
        match fs::remove_file(target) {
            Ok(()) => return Ok(()),
            Err(err) => {
                if attempt + 1 >= 16 {
                    return Err(format!("Failed to delete {}: {err}", target.display()));
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
    Ok(())
}

fn replace_file_transactional(
    src: &Path,
    dst: &Path,
    backup: &Path,
    changes: &mut Vec<AppliedChange>,
) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create directory {}: {e}", parent.display()))?;
    }
    if dst.exists() {
        if backup.exists() {
            let _ = fs::remove_file(backup);
        }
        move_with_retry(dst, backup)?;
        if let Err(err) = move_with_retry(src, dst) {
            let _ = move_with_retry(backup, dst);
            return Err(err);
        }
        changes.push(AppliedChange {
            target: dst.to_path_buf(),
            backup: backup.to_path_buf(),
            existed: true,
        });
    } else {
        move_with_retry(src, dst)?;
        changes.push(AppliedChange {
            target: dst.to_path_buf(),
            backup: backup.to_path_buf(),
            existed: false,
        });
    }
    Ok(())
}

struct UpdateLockGuard {
    _file: File,
    #[cfg(not(windows))]
    path: PathBuf,
}

#[cfg(not(windows))]
impl Drop for UpdateLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn acquire_update_lock(install_dir: &Path) -> Result<UpdateLockGuard, String> {
    let lock_path = install_dir.join(".batat-update.lock");
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
            .open(&lock_path)
            .map_err(|e| {
                format!(
                    "Another QUASAR update or installation is already in progress ({}): {e}",
                    lock_path.display()
                )
            })?;
        Ok(UpdateLockGuard { _file: file })
    }
    #[cfg(not(windows))]
    {
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&lock_path)
            .map_err(|e| {
                format!(
                    "Another QUASAR update or installation is already in progress ({}): {e}",
                    lock_path.display()
                )
            })?;
        Ok(UpdateLockGuard {
            _file: file,
            path: lock_path,
        })
    }
}

fn rollback_changes(changes: &[AppliedChange]) -> Result<(), String> {
    let mut errors = Vec::new();
    for change in changes.iter().rev() {
        if change.existed {
            if change.target.exists() {
                if let Err(err) = delete_with_retry(&change.target) {
                    errors.push(format!("delete {}: {err}", change.target.display()));
                    continue;
                }
            }
            if change.backup.exists() {
                if let Err(err) = move_with_retry(&change.backup, &change.target) {
                    errors.push(format!(
                        "restore {} from {}: {err}",
                        change.target.display(),
                        change.backup.display()
                    ));
                }
            } else {
                errors.push(format!(
                    "missing backup {} for {}",
                    change.backup.display(),
                    change.target.display()
                ));
            }
        } else if change.target.exists() {
            if let Err(err) = delete_with_retry(&change.target) {
                errors.push(format!("remove {}: {err}", change.target.display()));
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

pub fn run_install(
    config: &InstallConfig,
    on_progress: impl FnMut(ProgressEvent),
) -> Result<String, String> {
    let self_exe =
        std::env::current_exe().map_err(|e| format!("Failed to resolve installer path: {e}"))?;
    run_install_from_binary(config, &self_exe, true, on_progress)
}

fn run_install_from_binary(
    config: &InstallConfig,
    self_exe: &Path,
    system_integration: bool,
    mut on_progress: impl FnMut(ProgressEvent),
) -> Result<String, String> {
    let log = config.protocol_log.as_deref();
    log_protocol(
        log,
        &format!(
            "Install started: dir={} is_update={} portable={}",
            config.install_dir.display(),
            config.is_update,
            config.portable
        ),
    );

    let target_exe = config
        .target_exe
        .clone()
        .unwrap_or_else(|| config.install_dir.join("QUASAR.exe"));

    on_progress(ProgressEvent {
        step: 0,
        percent: 3,
        detail: String::new(),
        rollback: false,
    });
    if system_integration {
        close_and_wait_quasar(&target_exe, config.parent_pid, log)?;
    }

    on_progress(ProgressEvent {
        step: 1,
        percent: 10,
        detail: "SHA-256".into(),
        rollback: false,
    });
    assert_no_reparse_ancestors(&config.install_dir)?;
    fs::create_dir_all(&config.install_dir).map_err(|e| {
        format!(
            "Failed to create installation directory {}: {e}",
            config.install_dir.display()
        )
    })?;
    let _update_lock = acquire_update_lock(&config.install_dir)?;

    let mut self_file =
        File::open(&self_exe).map_err(|e| format!("Failed to open installer binary: {e}"))?;
    let trailer = Trailer::read_from_file(&mut self_file)?;
    trailer.verify_payload_sha256(&mut self_file)?;
    log_protocol(
        log,
        &format!(
            "Verified embedded payload: version={} bytes={} sha256={}",
            trailer.version,
            trailer.payload_len,
            sha256_hex(&trailer.payload_sha256)
        ),
    );

    let entries = list_zip_entries(&mut self_file, trailer.payload_offset, trailer.payload_len)?;
    let mut entry_map: HashMap<String, ZipEntry> = HashMap::with_capacity(entries.len());
    for entry in entries {
        validate_release_path(&entry.name)?;
        if entry_map.insert(entry.name.clone(), entry).is_some() {
            return Err("Duplicate entry in embedded ZIP payload.".into());
        }
    }
    let manifest_entry = entry_map
        .get("manifest.json")
        .cloned()
        .ok_or_else(|| "Embedded package is missing manifest.json.".to_owned())?;
    let mut manifest_bytes = Vec::new();
    extract_zip_entry_to_writer(
        &mut self_file,
        trailer.payload_offset,
        trailer.payload_len,
        &manifest_entry,
        &mut manifest_bytes,
    )?;
    let manifest = parse_manifest(&manifest_bytes, &trailer.version)?;

    on_progress(ProgressEvent {
        step: 2,
        percent: 20,
        detail: String::new(),
        rollback: false,
    });
    let tx_dir = config
        .install_dir
        .join(format!(".quasar-setup-tx-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tx_dir);
    fs::create_dir_all(&tx_dir)
        .map_err(|e| format!("Failed to create transaction staging directory: {e}"))?;
    let staging_dir = tx_dir.join("staging");
    let backup_dir = tx_dir.join("backup");
    fs::create_dir_all(&staging_dir)
        .map_err(|e| format!("Failed to create staging directory: {e}"))?;
    fs::create_dir_all(&backup_dir)
        .map_err(|e| format!("Failed to create backup directory: {e}"))?;

    let mut changes: Vec<AppliedChange> = Vec::new();
    let result: Result<(), String> = (|| {
        let total = manifest.files.len().max(1);
        for (idx, mf) in manifest.files.iter().enumerate() {
            let entry = entry_map
                .get(&mf.path)
                .ok_or_else(|| format!("Missing file in embedded package: {}", mf.path))?;
            let staged = staging_dir.join(mf.path.replace('/', "\\"));
            if let Some(parent) = staged.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create staging folder: {e}"))?;
            }
            let mut out = File::create(&staged)
                .map_err(|e| format!("Failed to create staged file {}: {e}", mf.path))?;
            let actual_digest = extract_zip_entry_to_writer(
                &mut self_file,
                trailer.payload_offset,
                trailer.payload_len,
                entry,
                &mut out,
            )?;
            drop(out);
            let actual_len = fs::metadata(&staged)
                .map_err(|e| format!("Failed to stat staged file {}: {e}", mf.path))?
                .len();
            let actual_hex = sha256_hex(&actual_digest);
            if actual_len != mf.bytes || actual_hex != mf.sha256 {
                return Err(format!("Integrity check failed for {}", mf.path));
            }
            if mf.path == "QUASAR.exe" {
                if actual_hex != manifest.source_exe_sha256 {
                    return Err("Executable SHA-256 differs from manifest.".into());
                }
                verify_pe_x64(&staged)?;
            }
            if idx % 12 == 0 || idx + 1 == total {
                let pct = 20 + ((idx + 1) * 35 / total) as u8;
                on_progress(ProgressEvent {
                    step: 2,
                    percent: pct.min(55),
                    detail: format!("{} / {}", idx + 1, total),
                    rollback: false,
                });
            }
        }
        let staged_manifest = staging_dir.join("manifest.json");
        fs::write(&staged_manifest, &manifest_bytes)
            .map_err(|e| format!("Failed to write staged manifest.json: {e}"))?;

        let installed_paths = read_installed_manifest_paths(&config.install_dir);
        let new_paths: HashSet<String> = manifest
            .files
            .iter()
            .map(|f| f.path.to_ascii_lowercase())
            .chain(std::iter::once("manifest.json".to_owned()))
            .collect();
        for old_rel in &installed_paths {
            if !new_paths.contains(&old_rel.to_ascii_lowercase()) {
                let old_dst = config.install_dir.join(old_rel.replace('/', "\\"));
                if old_dst.exists() {
                    let bkp = backup_dir.join(format!("old-{}", changes.len()));
                    move_with_retry(&old_dst, &bkp)?;
                    changes.push(AppliedChange {
                        target: old_dst,
                        backup: bkp,
                        existed: true,
                    });
                }
            }
        }

        on_progress(ProgressEvent {
            step: 3,
            percent: 56,
            detail: String::new(),
            rollback: false,
        });

        let mut install_order: Vec<&str> = manifest
            .files
            .iter()
            .map(|f| f.path.as_str())
            .filter(|&p| p != "QUASAR.exe")
            .collect();
        install_order.push("manifest.json");
        install_order.push("QUASAR.exe");

        let install_total = install_order.len().max(1);
        for (idx, rel) in install_order.iter().enumerate() {
            let staged = staging_dir.join(rel.replace('/', "\\"));
            let dst = if *rel == "QUASAR.exe" {
                target_exe.clone()
            } else {
                config.install_dir.join(rel.replace('/', "\\"))
            };
            let bkp = backup_dir.join(format!("bkp-{}", changes.len()));
            replace_file_transactional(&staged, &dst, &bkp, &mut changes)?;
            if idx % 10 == 0 || idx + 1 == install_total {
                let pct = 56 + ((idx + 1) * 36 / install_total) as u8;
                on_progress(ProgressEvent {
                    step: 3,
                    percent: pct.min(92),
                    detail: format!("{} / {}  ({rel})", idx + 1, install_total),
                    rollback: false,
                });
            }
        }

        if !config.portable {
            let uninstaller_path = config.install_dir.join("uninstall.exe");
            let staged_uninstaller = staging_dir.join("uninstall.exe");
            write_stub_copy(&mut self_file, trailer.payload_offset, &staged_uninstaller)?;
            let bkp = backup_dir.join(format!("bkp-{}", changes.len()));
            replace_file_transactional(&staged_uninstaller, &uninstaller_path, &bkp, &mut changes)?;

            if system_integration {
                let total_kb: u32 = (manifest.files.iter().map(|f| f.bytes).sum::<u64>() / 1024)
                    .min(u64::from(u32::MAX)) as u32;
                let _ = register_uninstall_entry(
                    &config.install_dir,
                    &target_exe,
                    &uninstaller_path,
                    &manifest.version,
                    total_kb,
                );
                if config.create_start_menu {
                    if let Some(link) = start_menu_shortcut_path() {
                        let _ = create_windows_shortcut(&target_exe, &config.install_dir, &link);
                    }
                }
                if config.create_desktop {
                    if let Some(link) = desktop_shortcut_path() {
                        let _ = create_windows_shortcut(&target_exe, &config.install_dir, &link);
                    }
                }
            }
        }

        Ok(())
    })();

    if let Err(err) = result {
        log_protocol(log, &format!("Install FAILED: {err}; rolling back..."));
        on_progress(ProgressEvent {
            step: 3,
            percent: 100,
            detail: err.clone(),
            rollback: true,
        });
        match rollback_changes(&changes) {
            Ok(()) => {
                let _ = fs::remove_dir_all(&tx_dir);
                log_protocol(log, "=== END OF UPDATE PROTOCOL (STATUS=FAILED) ===");
                if system_integration && config.is_update && target_exe.exists() {
                    let _ = launch_quasar(&target_exe, &config.install_dir, config.portable);
                }
                if system_integration && config.is_update {
                    schedule_update_stage_cleanup();
                }
                return Err(err);
            }
            Err(rb_err) => {
                log_protocol(
                    log,
                    &format!(
                        "Rollback FAILED ({rb_err}); preserving backup directory {}",
                        tx_dir.display()
                    ),
                );
                log_protocol(log, "=== END OF UPDATE PROTOCOL (STATUS=ROLLBACK_FAILED) ===");
                return Err(format!(
                    "{err}\nRollback failed ({rb_err}). Backups were preserved in: {}",
                    tx_dir.display()
                ));
            }
        }
    }

    let _ = fs::remove_dir_all(&tx_dir);
    on_progress(ProgressEvent {
        step: 4,
        percent: 96,
        detail: format!("QUASAR v{}", manifest.version),
        rollback: false,
    });
    log_protocol(
        log,
        &format!(
            "Installed {} files cleanly (version={})",
            changes.len(),
            manifest.version
        ),
    );
    log_protocol(log, "=== END OF UPDATE PROTOCOL (STATUS=SUCCESS_LAUNCHING) ===");
    if system_integration && (config.launch_after || config.is_update) {
        launch_quasar(&target_exe, &config.install_dir, config.portable)?;
    }
    if system_integration && config.is_update {
        schedule_update_stage_cleanup();
    }
    on_progress(ProgressEvent {
        step: 5,
        percent: 100,
        detail: format!("QUASAR v{}", manifest.version),
        rollback: false,
    });
    Ok(manifest.version)
}

fn write_stub_copy(src: &mut File, stub_len: u64, dst: &Path) -> Result<(), String> {
    src.seek(SeekFrom::Start(0))
        .map_err(|e| format!("Failed to seek installer stub: {e}"))?;
    let mut out =
        File::create(dst).map_err(|e| format!("Failed to create {}: {e}", dst.display()))?;
    let mut remaining = stub_len;
    let mut buf = [0u8; 64 * 1024];
    while remaining > 0 {
        let chunk = (remaining as usize).min(buf.len());
        src.read_exact(&mut buf[..chunk])
            .map_err(|e| format!("Failed reading installer stub: {e}"))?;
        out.write_all(&buf[..chunk])
            .map_err(|e| format!("Failed writing uninstaller stub: {e}"))?;
        remaining -= chunk as u64;
    }
    Ok(())
}

pub fn run_uninstall(install_dir: &Path) -> Result<(), String> {
    run_uninstall_in(install_dir, true)
}

fn run_uninstall_in(install_dir: &Path, system_integration: bool) -> Result<(), String> {
    assert_no_reparse_ancestors(install_dir)?;
    let target_exe = install_dir.join("QUASAR.exe");
    if system_integration {
        close_and_wait_quasar(&target_exe, None, None)?;
    }

    let installed = read_installed_manifest_paths(install_dir);
    let mut remaining_files = Vec::new();
    for rel in &installed {
        let path = install_dir.join(rel.replace('/', "\\"));
        if path.exists() {
            if let Err(err) = delete_with_retry(&path) {
                remaining_files.push(format!("{}: {err}", path.display()));
            } else if path.exists() {
                remaining_files.push(path.display().to_string());
            }
        }
    }
    if !remaining_files.is_empty() {
        return Err(format!(
            "Failed to remove installed files (Uninstall registry entry preserved): {}",
            remaining_files.join("; ")
        ));
    }
    for sub in ["licenses", "sources"] {
        let sub_dir = install_dir.join(sub);
        if sub_dir.exists() {
            let _ = remove_empty_dirs_recursive(&sub_dir);
        }
    }
    if system_integration {
        if let Some(link) = start_menu_shortcut_path() {
            let _ = fs::remove_file(link);
        }
        if let Some(link) = desktop_shortcut_path() {
            let _ = fs::remove_file(link);
        }
        unregister_uninstall_entry();
        schedule_self_delete(install_dir);
    }
    Ok(())
}

fn remove_empty_dirs_recursive(dir: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            let _ = remove_empty_dirs_recursive(&path);
        }
    }
    let _ = fs::remove_dir(dir);
    Ok(())
}

fn start_menu_shortcut_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|p| {
        PathBuf::from(p)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("QUASAR Terminal.lnk")
    })
}

fn desktop_shortcut_path() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .map(|p| PathBuf::from(p).join("Desktop").join("QUASAR Terminal.lnk"))
}

#[cfg(windows)]
fn assert_no_reparse_ancestors(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileAttributesW, FILE_ATTRIBUTE_REPARSE_POINT, INVALID_FILE_ATTRIBUTES,
    };
    let mut cur = Some(path);
    while let Some(p) = cur {
        let wide: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: wide is null-terminated UTF-16 path.
        let attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
        if attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(format!("Refusing reparse point: {}", p.display()));
        }
        cur = p.parent();
    }
    Ok(())
}

#[cfg(not(windows))]
fn assert_no_reparse_ancestors(_path: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(windows)]
fn close_and_wait_quasar(
    target_exe: &Path,
    parent_pid: Option<u32>,
    log: Option<&Path>,
) -> Result<(), String> {
    use windows_sys::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
    };

    let deadline = Instant::now() + Duration::from_secs(60);
    if let Some(pid) = parent_pid {
        log_protocol(log, &format!("Waiting for parent PID {pid} to exit..."));
        // SAFETY: OpenProcess with PROCESS_SYNCHRONIZE is safe for waiting on a PID.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        if !handle.is_null() {
            let rem = deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(60_000) as u32;
            // SAFETY: handle is valid from OpenProcess.
            let waited = unsafe { WaitForSingleObject(handle, rem) };
            // SAFETY: handle is valid.
            unsafe { CloseHandle(handle) };
            if waited != 0 {
                return Err(format!("QUASAR (PID {pid}) did not exit in time."));
            }
        }
    }

    let target_norm = fs::canonicalize(target_exe)
        .unwrap_or_else(|_| target_exe.to_path_buf())
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_ascii_lowercase();
    let self_pid = std::process::id();

    let mut matching_pids = Vec::new();
    // SAFETY: Toolhelp snapshot of process list.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap != -1isize as _ && !snap.is_null() {
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        // SAFETY: entry.dwSize is initialized.
        if unsafe { Process32FirstW(snap, &mut entry) } != 0 {
            loop {
                let pid = entry.th32ProcessID;
                if pid != 0 && pid != self_pid {
                    // SAFETY: Querying process image path with limited information rights.
                    let h = unsafe {
                        OpenProcess(
                            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                            0,
                            pid,
                        )
                    };
                    if !h.is_null() {
                        let mut buf = [0u16; 1024];
                        let mut len = buf.len() as u32;
                        // SAFETY: buf and len are valid.
                        let ok = unsafe { QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) };
                        if ok != 0 {
                            let img = String::from_utf16_lossy(&buf[..len as usize])
                                .to_ascii_lowercase();
                            if img == target_norm {
                                matching_pids.push((pid, h));
                            } else {
                                // SAFETY: h is valid.
                                unsafe { CloseHandle(h) };
                            }
                        } else {
                            // SAFETY: h is valid.
                            unsafe { CloseHandle(h) };
                        }
                    }
                }
                // SAFETY: Continuing snapshot iteration.
                if unsafe { Process32NextW(snap, &mut entry) } == 0 {
                    break;
                }
            }
        }
        // SAFETY: Closing valid snapshot handle.
        unsafe { CloseHandle(snap) };
    }

    if !matching_pids.is_empty() {
        unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let target_pid = lparam as u32;
            let mut win_pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut win_pid);
            if win_pid == target_pid {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
            1
        }
        for &(pid, _) in &matching_pids {
            log_protocol(log, &format!("Requesting close of running QUASAR PID {pid}"));
            // SAFETY: enum_cb only reads lparam as PID and posts WM_CLOSE.
            unsafe { EnumWindows(Some(enum_cb), pid as LPARAM) };
        }
        for (pid, handle) in matching_pids {
            let rem = deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(60_000) as u32;
            // SAFETY: handle is valid.
            let waited = unsafe { WaitForSingleObject(handle, rem) };
            // SAFETY: handle is valid.
            unsafe { CloseHandle(handle) };
            if waited != 0 {
                return Err(format!("Running QUASAR instance (PID {pid}) did not exit."));
            }
        }
    }
    let _ = sha256_file;
    Ok(())
}

#[cfg(not(windows))]
fn close_and_wait_quasar(
    _target_exe: &Path,
    _parent_pid: Option<u32>,
    _log: Option<&Path>,
) -> Result<(), String> {
    let _ = sha256_file;
    Ok(())
}

#[cfg(windows)]
fn launch_quasar(exe: &Path, work_dir: &Path, portable: bool) -> Result<(), String> {
    let mut cmd = std::process::Command::new(exe);
    cmd.current_dir(work_dir);
    if portable {
        cmd.arg("--portable");
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to launch {}: {e}", exe.display()))?;
    let deadline = Instant::now() + Duration::from_millis(1800);
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return Err(format!(
                        "QUASAR exited immediately with status {:?}",
                        status.code()
                    ));
                }
                break;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => break,
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn launch_quasar(_exe: &Path, _work_dir: &Path, _portable: bool) -> Result<(), String> {
    Ok(())
}

#[cfg(windows)]
fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

#[cfg(windows)]
const UNINSTALL_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\QUASAR";

#[cfg(windows)]
fn read_registered_install_dir() -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY_CURRENT_USER, KEY_READ, REG_SZ,
    };
    let subkey = to_wide(UNINSTALL_SUBKEY);
    let mut hkey = std::ptr::null_mut();
    // SAFETY: Opening HKCU uninstall key with read-only access.
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) } != 0 {
        return None;
    }
    let val_name = to_wide("InstallLocation");
    let mut buf = [0u16; 1024];
    let mut bytes = (buf.len() * 2) as u32;
    let mut kind = 0u32;
    // SAFETY: Querying InstallLocation string value from open key.
    let rc = unsafe {
        RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            std::ptr::null_mut(),
            &mut kind,
            buf.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    // SAFETY: Closing valid registry key handle.
    unsafe { RegCloseKey(hkey) };
    if rc == 0 && kind == REG_SZ && bytes >= 2 {
        let len = (bytes as usize / 2).saturating_sub(1);
        let text = String::from_utf16_lossy(&buf[..len]);
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    None
}

#[cfg(not(windows))]
fn read_registered_install_dir() -> Option<PathBuf> {
    None
}

#[cfg(windows)]
fn register_uninstall_entry(
    install_dir: &Path,
    exe_path: &Path,
    uninstaller_path: &Path,
    version: &str,
    estimated_kb: u32,
) -> Result<(), String> {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyW, RegSetValueExW, HKEY_CURRENT_USER, REG_DWORD, REG_SZ,
    };
    let subkey = to_wide(UNINSTALL_SUBKEY);
    let mut hkey = std::ptr::null_mut();
    // SAFETY: Creating/opening HKCU uninstall key for current user.
    let rc = unsafe { RegCreateKeyW(HKEY_CURRENT_USER, subkey.as_ptr(), &mut hkey) };
    if rc != 0 {
        return Err(format!("Failed to write Uninstall registry key (rc={rc})."));
    }
    let set_sz = |name: &str, val: &str| {
        let wname = to_wide(name);
        let wval = to_wide(val);
        // SAFETY: Writing null-terminated UTF-16 REG_SZ value.
        unsafe {
            RegSetValueExW(
                hkey,
                wname.as_ptr(),
                0,
                REG_SZ,
                wval.as_ptr().cast(),
                (wval.len() * 2) as u32,
            )
        };
    };
    let set_dw = |name: &str, val: u32| {
        let wname = to_wide(name);
        // SAFETY: Writing 4-byte REG_DWORD value.
        unsafe {
            RegSetValueExW(
                hkey,
                wname.as_ptr(),
                0,
                REG_DWORD,
                (&val as *const u32).cast(),
                4,
            )
        };
    };
    let install_str = install_dir.to_string_lossy();
    let exe_str = exe_path.to_string_lossy();
    let uninst_str = format!(
        "\"{}\" --uninstall --dir \"{}\"",
        uninstaller_path.to_string_lossy(),
        install_str
    );
    set_sz("DisplayName", "QUASAR Terminal");
    set_sz("DisplayVersion", version);
    set_sz("Publisher", "Qzartec");
    set_sz("DisplayIcon", &format!("{exe_str},0"));
    set_sz("InstallLocation", &install_str);
    set_sz("UninstallString", &uninst_str);
    set_sz("QuietUninstallString", &format!("{uninst_str} --silent"));
    set_sz("URLInfoAbout", "https://github.com/qzartec/quasar");
    set_dw("EstimatedSize", estimated_kb);
    set_dw("NoModify", 1);
    set_dw("NoRepair", 1);
    // SAFETY: Closing valid registry handle.
    unsafe { RegCloseKey(hkey) };
    Ok(())
}

#[cfg(not(windows))]
fn register_uninstall_entry(
    _install_dir: &Path,
    _exe_path: &Path,
    _uninstaller_path: &Path,
    _version: &str,
    _estimated_kb: u32,
) -> Result<(), String> {
    Ok(())
}

#[cfg(windows)]
fn unregister_uninstall_entry() {
    use windows_sys::Win32::System::Registry::{RegDeleteKeyW, HKEY_CURRENT_USER};
    let subkey = to_wide(UNINSTALL_SUBKEY);
    // SAFETY: Deleting HKCU uninstall key for QUASAR.
    unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, subkey.as_ptr()) };
}

#[cfg(not(windows))]
fn unregister_uninstall_entry() {}

#[cfg(windows)]
fn create_windows_shortcut(target: &Path, work_dir: &Path, link_path: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    if let Some(parent) = link_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let ps_esc = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$ws=New-Object -ComObject WScript.Shell;\
         $sc=$ws.CreateShortcut('{}');\
         $sc.TargetPath='{}';\
         $sc.WorkingDirectory='{}';\
         $sc.IconLocation='{},0';\
         $sc.Description='QUASAR Terminal';\
         $sc.Save()",
        ps_esc(link_path),
        ps_esc(target),
        ps_esc(work_dir),
        ps_esc(target),
    );
    let _ = std::process::Command::new("powershell.exe")
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .creation_flags(0x08000000)
        .status();
    Ok(())
}

#[cfg(not(windows))]
fn create_windows_shortcut(
    _target: &Path,
    _work_dir: &Path,
    _link_path: &Path,
) -> Result<(), String> {
    Ok(())
}

#[cfg(windows)]
fn schedule_self_delete(install_dir: &Path) {
    use std::os::windows::process::CommandExt;
    if let Ok(self_exe) = std::env::current_exe() {
        let _ = std::process::Command::new("cmd.exe")
            .args([
                "/D",
                "/C",
                "ping 127.0.0.1 -n 3 > nul & del /f /q \"%QUASAR_CLEAN_EXE%\" & rmdir \"%QUASAR_CLEAN_DIR%\"",
            ])
            .env("QUASAR_CLEAN_EXE", &self_exe)
            .env("QUASAR_CLEAN_DIR", install_dir)
            .creation_flags(0x08000000)
            .spawn();
    }
}

#[cfg(not(windows))]
fn schedule_self_delete(_install_dir: &Path) {}

#[cfg(windows)]
fn schedule_update_stage_cleanup() {
    use std::os::windows::process::CommandExt;
    let Ok(self_exe) = std::env::current_exe() else {
        return;
    };
    let Some(stage_dir) = self_exe.parent() else {
        return;
    };
    let Some(stage_name) = stage_dir.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    if !stage_name.starts_with("QUASAR-update-") {
        return;
    }
    let temp_root = fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
    let stage_canon = fs::canonicalize(stage_dir).unwrap_or_else(|_| stage_dir.to_path_buf());
    if stage_canon.parent() != Some(temp_root.as_path()) {
        return;
    }
    let _ = std::process::Command::new("cmd.exe")
        .args([
            "/D",
            "/C",
            "ping 127.0.0.1 -n 4 > nul & del /f /q \"%QUASAR_CLEAN_EXE%\" & rmdir \"%QUASAR_CLEAN_DIR%\"",
        ])
        .env("QUASAR_CLEAN_EXE", &self_exe)
        .env("QUASAR_CLEAN_DIR", stage_dir)
        .creation_flags(0x08000000)
        .spawn();
}

#[cfg(not(windows))]
fn schedule_update_stage_cleanup() {}


