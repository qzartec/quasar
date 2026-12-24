fn check_troy_vendor_freshness(manifest_dir: &std::path::Path) {
    let troy_root = std::path::Path::new(r"J:\TroyDiskAuditor");
    if !troy_root.is_dir() {
        return;
    }
    let meta_path = manifest_dir.join("vendor").join("troy").join("troy-source-version.json");
    println!("cargo:rerun-if-changed={}", meta_path.display());
    let Ok(meta_text) = std::fs::read_to_string(&meta_path) else {
        println!(
            "cargo:warning=Troy vendor snapshot is missing or incomplete; run packaging/sync-troy.ps1"
        );
        return;
    };
    let Some(recorded_mtime) = parse_json_u64_field(&meta_text, "source_max_mtime_unix_secs") else {
        return;
    };
    let latest_mtime = max_troy_source_mtime_unix_secs(troy_root);
    if latest_mtime > recorded_mtime {
        println!(
            "cargo:warning=Troy vendor snapshot is older than J:\\TroyDiskAuditor; run packaging/sync-troy.ps1"
        );
    }
}

fn parse_json_u64_field(json: &str, key: &str) -> Option<u64> {
    let needle = format!("\"{key}\"");
    let idx = json.find(&needle)?;
    let rest = &json[idx + needle.len()..];
    let colon = rest.find(':')?;
    let after = rest[colon + 1..].trim_start();
    let digits_len = after
        .bytes()
        .take_while(|b| b.is_ascii_digit())
        .count();
    if digits_len == 0 {
        return None;
    }
    after[..digits_len].parse::<u64>().ok()
}

fn max_troy_source_mtime_unix_secs(troy_root: &std::path::Path) -> u64 {
    let mut max_secs = 0u64;
    let mut record = |path: &std::path::Path| {
        if let Ok(meta) = std::fs::metadata(path) {
            if let Ok(modified) = meta.modified() {
                if let Ok(dur) = modified.duration_since(std::time::UNIX_EPOCH) {
                    max_secs = max_secs.max(dur.as_secs());
                }
            }
        }
    };

    for root_file in ["Cargo.toml", "LICENSE", "LICENSE.txt", "NOTICE"] {
        record(&troy_root.join(root_file));
    }

    let crates_dir = troy_root.join("crates");
    for crate_name in [
        "troy-model",
        "troy-scanner",
        "troy-sunburst",
        "troy-state",
        "troy-platform",
        "troy-ui",
    ] {
        let mut stack = vec![crates_dir.join(crate_name)];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name();
                if name == "target" || name == ".git" {
                    continue;
                }
                if let Ok(ft) = entry.file_type() {
                    if ft.is_dir() {
                        stack.push(path);
                    } else if ft.is_file() {
                        record(&path);
                    }
                }
            }
        }
    }
    max_secs
}

fn main() {
    println!("cargo:rerun-if-changed=assets/codebase.ico");
    println!("cargo:rerun-if-env-changed=BATAT_BUILD_NUMBER");
    println!("cargo:rerun-if-env-changed=QUASAR_RPM_RELEASE");
    let root = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    check_troy_vendor_freshness(&root);
    let base = std::env::var("CARGO_PKG_VERSION").unwrap();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        let version = match std::env::var("QUASAR_RPM_RELEASE") {
            Ok(release) => format!("{base}-{release}"),
            Err(_) => base,
        };
        println!("cargo:rustc-env=QUASAR_RELEASE_VERSION={version}");
        return;
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let rc = out.join("codebase-icon.rc");
    std::fs::copy(
        root.join("assets/codebase.ico"),
        out.join("qzartec-icon.ico"),
    )
    .unwrap();
    let ico = "qzartec-icon.ico";
    let build: u16 = std::env::var("BATAT_BUILD_NUMBER")
        .unwrap_or_else(|_| "0".into())
        .parse()
        .expect("BATAT_BUILD_NUMBER must be an unsigned 16-bit integer");
    let version = format!("{base}.{build}");
    println!("cargo:rustc-env=BATAT_VERSION={version}");
    println!("cargo:rustc-env=QUASAR_RELEASE_VERSION={version}");
    let numbers = version.replace('.', ",");
    std::fs::write(
        &rc,
        format!(
            r#"1 ICON "{ico}"
1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040904b0"
  BEGIN
   VALUE "CompanyName", "QUASAR"
   VALUE "FileDescription", "QUASAR"
   VALUE "FileVersion", "{version}"
   VALUE "InternalName", "QUASAR"
   VALUE "OriginalFilename", "QUASAR.exe"
   VALUE "ProductName", "QUASAR"
   VALUE "ProductVersion", "{version}"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x409, 1200
 END
END
"#
        ),
    )
    .unwrap();
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        let object = out.join("codebase-icon.o");
        let status = std::process::Command::new("windres")
            .current_dir(&out)
            .arg("codebase-icon.rc")
            .arg("-O")
            .arg("coff")
            .arg("-o")
            .arg("codebase-icon.o")
            .status()
            .expect("windres is required to embed the application icon");
        assert!(status.success(), "icon resource compilation failed");
        println!(
            "cargo:rustc-link-arg-bin=quasar-terminal={}",
            object.display()
        );
    }
}
