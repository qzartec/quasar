
#![cfg_attr(not(test), allow(dead_code))]

use anyhow::{ensure, Context, Result};
use std::path::PathBuf;

const MARKER: &str = "vault-auto.marker";

fn marker_path() -> Option<PathBuf> {
    crate::storage::path(MARKER).ok()
}

pub fn available() -> bool {
    imp::available() && marker_path().is_some()
}

pub fn exists() -> bool {
    marker_path().is_some_and(|path| path.try_exists().unwrap_or(false))
}

fn write_marker() -> Result<()> {
    let path = marker_path().context(
        crate::i18n::text("msg.dbddcd5c5535484b"),
    )?;
    let directory = path.parent().context(
        crate::i18n::text("msg.757ed3dd4852a8fe"),
    )?;
    std::fs::create_dir_all(directory)?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    use std::io::Write;
    temporary.write_all(b"1\n")?;
    temporary.as_file().sync_all()?;
    temporary.persist(&path).map_err(|error| error.error)?;
    Ok(())
}

fn remove_marker() {
    if let Some(path) = marker_path() {
        let _ = std::fs::remove_file(path);
    }
}

pub fn store(payload: &[u8]) -> Result<()> {
    ensure!(
        crate::enterprise_policy::current().allow_password_saving,
        "{}",
        crate::i18n::text("msg.fd9341dd73ff831d")
    );
    imp::store(payload)?;
    if let Err(error) = write_marker() {
        let _ = imp::forget();
        return Err(error);
    }
    Ok(())
}

pub fn load() -> Result<Option<Vec<u8>>> {
    if crate::storage::is_temporary() || !exists() {
        return Ok(None);
    }
    imp::load()
}

fn forget_with(is_temporary: bool, backend_forget: impl FnOnce() -> Result<()>) {
    if is_temporary || !exists() {
        return;
    }
    if backend_forget().is_ok() {
        remove_marker();
    }
}

pub fn forget() {
    forget_with(crate::storage::is_temporary(), imp::forget);
}

#[cfg(windows)]
mod imp {
    use anyhow::{bail, Context, Result};
    use std::{fs::File, io::Read, path::PathBuf};

    const FILE: &str = "vault-key.bin";
    const MAX_TOKEN: u64 = 64 * 1024;

    fn path() -> Result<PathBuf> {
        crate::storage::path(FILE)
    }

    pub fn available() -> bool {
        true
    }

    pub fn store(payload: &[u8]) -> Result<()> {
        let protected = crate::dpapi::protect(payload)?;
        let destination = path()?;
        let directory = destination
            .parent()
            .context(crate::i18n::text("msg.74334ee333116f99"))?;
        std::fs::create_dir_all(directory)?;
        let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
        use std::io::Write;
        temporary.write_all(&protected)?;
        temporary.as_file().sync_all()?;
        temporary
            .persist(&destination)
            .map_err(|error| error.error)?;
        Ok(())
    }

    pub fn load() -> Result<Option<Vec<u8>>> {
        let mut bytes = Vec::new();
        match File::open(path()?) {
            Ok(file) => {
                file.take(MAX_TOKEN + 1).read_to_end(&mut bytes)?;
                if bytes.len() as u64 > MAX_TOKEN {
                    bail!(
                        crate::i18n::text("msg.0489dee39b3e0413")
                    );
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        }
        let mut decrypted = crate::dpapi::unprotect(&bytes)?;
        Ok(Some(std::mem::take(&mut *decrypted)))
    }

    pub fn forget() -> Result<()> {
        if let Ok(path) = path() {
            match std::fs::symlink_metadata(&path) {
                Ok(meta) if meta.file_type().is_dir() => return Ok(()),
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(error) => return Err(error.into()),
            }
            match std::fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
mod secret_service {
    use anyhow::{bail, Context, Result};
    use base64::{engine::general_purpose::STANDARD, Engine};
    use std::{
        io::{Read, Write},
        process::{Child, Command, Stdio},
        sync::OnceLock,
        thread,
        time::{Duration, Instant},
    };
    use zeroize::Zeroizing;

    pub(super) const TIMEOUT: Duration = Duration::from_secs(20);
    pub(super) const MAX_TOKEN: usize = 64 * 1024;
    const ATTRIBUTES: [&str; 4] = ["application", "codebase", "purpose", "auto-unlock"];

    pub(super) struct SecretTool<'a> {
        program: Option<&'a str>,
        timeout: Duration,
        present: OnceLock<bool>,
    }

    impl<'a> SecretTool<'a> {
        pub(super) const fn new(program: &'a str, timeout: Duration) -> Self {
            Self {
                program: Some(program),
                timeout,
                present: OnceLock::new(),
            }
        }

        fn secret_tool_present(&self) -> bool {
            *self.present.get_or_init(|| {
                let Some(program) = self.program else {
                    return false;
                };
                let Ok(child) = Command::new(program)
                    .arg("--version")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                else {
                    return false;
                };
                finish(child, Duration::from_secs(3))
                    .map(|status| status.success())
                    .unwrap_or(false)
            })
        }

        fn profile_scope() -> Option<String> {
            use sha2::{Digest, Sha256};
            let marker = crate::storage::path("profile-scope").ok()?;
            let dir = marker.parent().unwrap_or(marker.as_path());
            let digest = Sha256::digest(dir.to_string_lossy().as_bytes());
            let mut hex = String::with_capacity(16);
            for byte in &digest[..8] {
                use std::fmt::Write;
                let _ = write!(&mut hex, "{byte:02x}");
            }
            Some(hex)
        }

        fn command_with_scope(&self, action: &str, scoped: bool) -> Command {
            let mut command = Command::new(self.program.expect("available secret-tool program"));
            command.arg(action);
            if action == "store" {
                command.args([
                    "--label",
                    crate::i18n::text("msg.cea5daa3c8ca347f"),
                ]);
            }
            command.args(ATTRIBUTES);
            if scoped {
                if let Some(scope) = Self::profile_scope() {
                    command.args(["profile", &scope]);
                }
            }
            command
        }

        fn command(&self, action: &str) -> Command {
            self.command_with_scope(action, true)
        }

        pub(super) fn available(&self) -> bool {
            self.secret_tool_present()
        }

        pub(super) fn store(&self, payload: &[u8]) -> Result<()> {
            if !self.available() {
                bail!(
                    crate::i18n::text("msg.02daa6b273e8c143")
                );
            }
            let encoded = Zeroizing::new(STANDARD.encode(payload));
            let mut child = self.command("store")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .context(
                    crate::i18n::text("msg.7f3922fcf2ed86e5"),
                )?;
            {
                let mut stdin = child.stdin.take().context(
                    crate::i18n::text("msg.56e985052c5f503a"),
                )?;
                stdin.write_all(encoded.as_bytes())?;
            }
            let status = finish(child, self.timeout)?;
            if !status.success() {
                bail!(
                    crate::i18n::text("msg.fa5bf270122d8f18")
                );
            }
            Ok(())
        }

        pub(super) fn load(&self) -> Result<Option<Vec<u8>>> {
            if !self.available() {
                return Ok(None);
            }
            let mut child = self.command("lookup")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .context(
                    crate::i18n::text("msg.7f3922fcf2ed86e5"),
                )?;
            let stdout = child.stdout.take().context(
                crate::i18n::text("msg.28f8489fdd4ebb24"),
            )?;
            let reader = thread::spawn(move || -> std::io::Result<Zeroizing<String>> {
                let mut encoded = Zeroizing::new(String::new());
                stdout
                    .take(MAX_TOKEN as u64 + 1)
                    .read_to_string(&mut *encoded)?;
                Ok(encoded)
            });
            let status = finish(child, self.timeout)?;
            let encoded = reader
                .join()
                .map_err(|_| {
                    anyhow::anyhow!(
                        crate::i18n::text("msg.28f8489fdd4ebb24")
                    )
                })??;
            if !status.success() {
                return Ok(None);
            }
            if encoded.len() > MAX_TOKEN {
                bail!(
                    crate::i18n::text("msg.0489dee39b3e0413")
                );
            }
            let decoded = STANDARD.decode(encoded.trim()).context(
                crate::i18n::text("msg.b3a643c2c97eb511"),
            )?;
            Ok(Some(decoded))
        }

        pub(super) fn forget(&self) -> Result<()> {
            if !self.available() {
                return Ok(());
            }
            let child = self
                .command_with_scope("clear", true)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .context(crate::i18n::text("msg.7f3922fcf2ed86e5"))?;
            let status = finish(child, self.timeout)?;
            if !status.success() {
                bail!(crate::i18n::text("msg.fa5bf270122d8f18"));
            }
            Ok(())
        }
    }

    fn finish(mut child: Child, timeout: Duration) -> Result<std::process::ExitStatus> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(status);
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                bail!(
                    crate::i18n::text("msg.31eddcaac5a41aec")
                );
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    #[cfg(not(test))]
    static PLATFORM: SecretTool<'static> = SecretTool::new("secret-tool", TIMEOUT);

    

    pub(super) fn available() -> bool {
        PLATFORM.available()
    }

    pub(super) fn store(payload: &[u8]) -> Result<()> {
        PLATFORM.store(payload)
    }

    pub(super) fn load() -> Result<Option<Vec<u8>>> {
        PLATFORM.load()
    }

    pub(super) fn forget() -> Result<()> {
        PLATFORM.forget()
    }

}

#[cfg(unix)]
use secret_service as imp;

#[cfg(not(any(windows, unix)))]
mod imp {
    use anyhow::{bail, Result};

    pub fn available() -> bool {
        false
    }
    pub fn store(_: &[u8]) -> Result<()> {
        bail!(
            crate::i18n::text("msg.5d62527465a2899a")
        )
    }
    pub fn load() -> Result<Option<Vec<u8>>> {
        Ok(None)
    }
    pub fn forget() -> Result<()> {
        Ok(())
    }
}






