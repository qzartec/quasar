fn main() {
    println!("cargo:rerun-if-changed=assets/codebase.ico");
    println!("cargo:rerun-if-env-changed=BATAT_BUILD_NUMBER");
    println!("cargo:rerun-if-env-changed=QUASAR_RPM_RELEASE");
    let base = std::env::var("CARGO_PKG_VERSION").unwrap();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        let version = match std::env::var("QUASAR_RPM_RELEASE") {
            Ok(release) => format!("{base}-{release}"),
            Err(_) => base,
        };
        println!("cargo:rustc-env=QUASAR_RELEASE_VERSION={version}");
        return;
    }
    let root = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let rc = out.join("codebase-icon.rc");
    // GNU windres forwards its filenames through a narrow popen command. Keep
    // those arguments ASCII while CreateProcessW selects the Unicode OUT_DIR.
    // This supports non-ASCII project directories and paths with spaces.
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
