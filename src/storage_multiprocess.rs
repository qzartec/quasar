use crate::storage::*;
use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};
const ENV: &str = "QZARTEC_STORAGE_CHILD_ROOT";
const MARKER: &[u8] = b"Qzartec owned isolated storage update fixture v1";



fn synthetic_profile(source: &Path) {
    std::fs::create_dir_all(source.join("empty-folder")).unwrap();
    for name in [
        "macros.json",
        "sessions.json",
        "ftp-profiles.json",
        "rdp-profiles.json",
        "vnc-profiles.json",
        "appearance.json",
        "sftp-hostkeys.json",
        "rdp-certificates.json",
        "vnc-certificates.json",
    ] {
        std::fs::write(source.join(name), br#"{"synthetic":"fixture-only"}"#).unwrap();
    }
}


