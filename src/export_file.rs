use anyhow::{ensure, Result};
use std::{
    io::Write,
    path::Path,
    sync::{Mutex, OnceLock},
};
static NOTICES: OnceLock<Mutex<Vec<&'static str>>> = OnceLock::new();
pub fn take_notices() -> Vec<&'static str> {
    std::mem::take(&mut *NOTICES.get_or_init(Default::default).lock().unwrap())
}
pub fn validate(path: &Path) -> Result<()> {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        ensure!(
            meta.is_file() && !meta.file_type().is_symlink(),
            crate::i18n::text("msg.e4d6890c68281c3b")
        );
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(
                meta.file_attributes() & 0x400 == 0,
                crate::i18n::text("msg.a4e0dfeca1149558")
            );
        }
    }
    Ok(())
}
pub fn publish(file: tempfile::NamedTempFile, path: &Path) -> Result<()> {
    validate(path)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    success();
    Ok(())
}
pub fn success() {
    NOTICES
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .push("msg.e2a0147b57683e65");
}
fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}
pub fn write_silent(path: &Path, bytes: &[u8]) -> Result<()> {
    validate(path)?;
    let mut file = tempfile::NamedTempFile::new_in(parent_dir(path))?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}
pub fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    write_silent(path, bytes)?;
    success();
    Ok(())
}



