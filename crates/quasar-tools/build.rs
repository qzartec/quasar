fn main() {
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
    let build: u16 = std::env::var("BATAT_BUILD_NUMBER")
        .unwrap_or_else(|_| "0".into())
        .parse()
        .expect("BATAT_BUILD_NUMBER must be an unsigned 16-bit integer");
    let version = format!("{base}.{build}");
    println!("cargo:rustc-env=BATAT_VERSION={version}");
    println!("cargo:rustc-env=QUASAR_RELEASE_VERSION={version}");
}
