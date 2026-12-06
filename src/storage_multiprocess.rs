use super::*;
const ENV: &str = "QZARTEC_STORAGE_CHILD_ROOT";
const MARKER: &[u8] = b"Qzartec owned isolated storage update fixture v1";
pub(super) fn child_root() -> Result<Option<PathBuf>> {
    let Some(value) = std::env::var_os(ENV) else {
        return Ok(None);
    };
    let root = PathBuf::from(value).canonicalize()?;
    anyhow::ensure!(
        root.starts_with(std::env::temp_dir().canonicalize()?),
        "Fixture outside temporary directory"
    );
    anyhow::ensure!(
        root.file_name()
            .is_some_and(|v| v.to_string_lossy().starts_with("qzartec-storage-process-")),
        "Invalid fixture root"
    );
    anyhow::ensure!(
        std::fs::read(root.join("owned-marker"))? == MARKER,
        "Missing owned fixture marker"
    );
    let exe = std::env::current_exe()?.canonicalize()?;
    let parent = exe.parent().context("Missing child installation")?;
    anyhow::ensure!(
        parent == root.join("install-a") || parent == root.join("install-b"),
        "Not an isolated child installation"
    );
    anyhow::ensure!(
        std::env::args().any(|a| a == "storage::multiprocess::external_selection_child"),
        "Not the exact child helper"
    );
    Ok(Some(root))
}


