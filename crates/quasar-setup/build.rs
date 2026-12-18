fn main() {
    println!("cargo:rerun-if-changed=../../assets/codebase.ico");
    println!("cargo:rerun-if-env-changed=BATAT_BUILD_NUMBER");
    let base = std::env::var("CARGO_PKG_VERSION").unwrap();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        println!("cargo:rustc-env=QUASAR_SETUP_VERSION={base}");
        return;
    }
    let root = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let rc = out.join("quasar-setup.rc");
    std::fs::copy(
        root.join("../../assets/codebase.ico"),
        out.join("qzartec-icon.ico"),
    )
    .unwrap();
    let build: u16 = std::env::var("BATAT_BUILD_NUMBER")
        .unwrap_or_else(|_| "0".into())
        .parse()
        .expect("BATAT_BUILD_NUMBER must be an unsigned 16-bit integer");
    let version = format!("{base}.{build}");
    println!("cargo:rustc-env=QUASAR_SETUP_VERSION={version}");
    let numbers = version.replace('.', ",");
    std::fs::write(
        &rc,
        format!(
            r#"1 ICON "qzartec-icon.ico"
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
   VALUE "CompanyName", "Qzartec"
   VALUE "FileDescription", "QUASAR Terminal Installer"
   VALUE "FileVersion", "{version}"
   VALUE "InternalName", "quasar-setup"
   VALUE "OriginalFilename", "QUASAR-{version}-win64-setup.exe"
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
        let object = out.join("quasar-setup.o");
        let status = std::process::Command::new("windres")
            .current_dir(&out)
            .arg("quasar-setup.rc")
            .arg("-O")
            .arg("coff")
            .arg("-o")
            .arg("quasar-setup.o")
            .status()
            .expect("windres is required to embed installer resources");
        assert!(status.success(), "installer resource compilation failed");
        println!(
            "cargo:rustc-link-arg-bin=quasar-setup={}",
            object.display()
        );
    }
}
