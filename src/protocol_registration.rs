use anyhow::{bail, Context, Result};
use eframe::egui;
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[derive(Default)]
pub struct Settings {
    pub visible: bool,
    pending: Option<Receiver<Result<&'static str>>>,
    result: Option<Result<&'static str>>,
}

impl Settings {
    fn register(&mut self, make_default: bool) {
        if self.pending.is_some() {
            return;
        }
        self.result = None;
        let (sender, receiver) = mpsc::channel();
        match std::thread::Builder::new()
            .name("codebase-protocol-registration".into())
            .spawn(move || {
                let _ = sender.send(register(make_default));
            }) {
            Ok(_) => self.pending = Some(receiver),
            Err(error) => self.result = Some(Err(error.into())),
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        if let Some(receiver) = &self.pending {
            let result = match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(anyhow::anyhow!(crate::i18n::text(
                    "msg.952cc0ca2d512342"
                )))),
            };
            if result.is_some() {
                self.result = result;
                self.pending = None;
            }
        }
        if !self.visible {
            return;
        }
        let mut open = true;
        crate::ui_dialogs::Window::new("msg.d991069b647d1402")
            .open(&mut open)
            .default_width(720.0)
            .show(ctx, |ui| {
                ui.heading(crate::i18n::text("msg.5b23772f77c57c30"));
                ui.label(crate::i18n::text("msg.3b67c3ff58ed1fe2"));
                ui.add_enabled_ui(self.pending.is_none(), |ui| {
                    crate::ui_widgets::right_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8b756eb10b5e662c"))
                            .clicked()
                        {
                            self.register(false);
                        }
                        #[cfg(target_os = "linux")]
                        if ui
                            .button(crate::i18n::text("msg.e53a225cdbba97f8"))
                            .clicked()
                        {
                            self.register(true);
                        }
                        #[cfg(windows)]
                        {
                            if ui
                                .button(crate::i18n::text("msg.174224fc78eb93e9"))
                                .clicked()
                            {
                                if let Err(error) = open::that("ms-settings:defaultapps") {
                                    self.result = Some(Err(error.into()));
                                }
                            }
                        }
                    });
                });
                if self.pending.is_some() {
                    ui.spinner();
                }
                match &self.result {
                    Some(Ok(message)) => {
                        ui.label(*message);
                    }
                    Some(Err(error)) => {
                        crate::ui_widgets::error_notification(ui, format!("{error:#}"));
                    }
                    None => {}
                }
            });
        self.visible = open;
    }
}

#[cfg(target_os = "linux")]
fn register(make_default: bool) -> Result<&'static str> {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };

    const DESKTOP_ID: &str = "ru.CodeBase.CodeBase.desktop";
    const MIME: &str = "x-scheme-handler/ssh";
    let data = directories::BaseDirs::new().context(crate::i18n::text("msg.45a279a38222e34d"))?;
    let applications = data.data_dir().join("applications");
    std::fs::create_dir_all(&applications)?;
    let exec = crate::session_shortcut::desktop_exec(&std::env::current_exe()?)?;
    let portable = if crate::storage::is_portable() {
        " --portable"
    } else {
        ""
    };
    let mut entry = tempfile::NamedTempFile::new_in(&applications)?;
    writeln!(entry, "[Desktop Entry]\nType=Application\nName=QUASAR\nExec={exec}{portable} --protocol-handler %u\nTerminal=false\nIcon=utilities-terminal\nCategories=System;TerminalEmulator;\nMimeType={MIME};")?;
    use std::os::unix::fs::PermissionsExt;
    entry
        .as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o644))?;
    entry
        .persist(applications.join(DESKTOP_ID))
        .map_err(|error| error.error)?;
    let mut update_cmd = Command::new("update-desktop-database");
    update_cmd
        .arg(&applications)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let update = run_linux_with_timeout(update_cmd, std::time::Duration::from_secs(30));
    if make_default {
        let mut set_cmd = Command::new("xdg-mime");
        set_cmd
            .args(["default", DESKTOP_ID, MIME])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let output = run_linux_with_timeout(set_cmd, std::time::Duration::from_secs(30))
            .context(crate::i18n::text("msg.7244e6e6f00b0b97"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            let code = output
                .status
                .code()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "signal".into());
            if stderr.is_empty() {
                bail!("{} (exit code {code})", crate::i18n::text("msg.1e32ef3c819b64a2"));
            } else {
                bail!(
                    "{} (exit code {code}): {stderr}",
                    crate::i18n::text("msg.1e32ef3c819b64a2")
                );
            }
        }
        let mut query_cmd = Command::new("xdg-mime");
        query_cmd
            .args(["query", "default", MIME])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let current = run_linux_with_timeout(query_cmd, std::time::Duration::from_secs(30))
            .context(crate::i18n::text("msg.546b171f748b5a74"))?;
        if !current.status.success()
            || String::from_utf8_lossy(&current.stdout).trim() != DESKTOP_ID
        {
            bail!(crate::i18n::text("msg.c8908d45b1854c34"));
        }
        return Ok(crate::i18n::text("msg.a5f92b58e6f25830"));
    }
    if update.is_ok_and(|out| out.status.success()) {
        Ok(crate::i18n::text("msg.305c7771a9106a1c"))
    } else {
        Ok(crate::i18n::text("msg.7f9fc7941ba4115a"))
    }
}

#[cfg(target_os = "linux")]
fn drain_pipe_bounded<R: std::io::Read + Send + 'static>(
    reader: Option<R>,
    limit: u64,
) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        use std::io::Read as _;
        let mut buf = Vec::new();
        if let Some(r) = reader {
            let _ = r.take(limit).read_to_end(&mut buf);
        }
        buf
    })
}

#[cfg(target_os = "linux")]
fn run_linux_with_timeout(
    mut command: std::process::Command,
    timeout: std::time::Duration,
) -> Result<std::process::Output> {
    let mut child = command.spawn()?;
    let stdout_handle = drain_pipe_bounded(child.stdout.take(), 64 * 1024);
    let stderr_handle = drain_pipe_bounded(child.stderr.take(), 8 * 1024);
    let started = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            let stdout = stdout_handle.join().unwrap_or_default();
            let stderr = stderr_handle.join().unwrap_or_default();
            return Ok(std::process::Output {
                status,
                stdout,
                stderr,
            });
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stdout_handle.join();
            let _ = stderr_handle.join();
            bail!(crate::i18n::text("msg.f53cfd47f7d7909f"));
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

#[cfg(windows)]
fn system_powershell() -> Result<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buffer = [0u16; 32768];
    let size = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if size == 0 || size >= buffer.len() {
        bail!(crate::i18n::text("msg.004731b3536ac249"));
    }
    Ok(
        std::path::PathBuf::from(std::ffi::OsString::from_wide(&buffer[..size]))
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe"),
    )
}

#[cfg(windows)]
pub(crate) struct CommandOutput {
    pub(crate) status: std::process::ExitStatus,
    pub(crate) stderr: String,
}

#[cfg(windows)]
pub(crate) fn format_command_failure(base_key: &str, output: &CommandOutput) -> String {
    let base = crate::i18n::text(base_key);
    let code = output
        .status
        .code()
        .map(|c| c.to_string())
        .unwrap_or_else(|| "unknown".into());
    let stderr = output.stderr.trim();
    if stderr.is_empty() {
        format!("{base} (exit code {code})")
    } else {
        format!("{base} (exit code {code}): {stderr}")
    }
}

#[cfg(windows)]
pub(crate) fn run_with_timeout_output(
    command: &mut std::process::Command,
    timeout: std::time::Duration,
    timeout_key: &'static str,
) -> Result<CommandOutput> {
    use std::io::Read as _;
    use std::process::Stdio;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context(crate::i18n::text("msg.004731b3536ac249"))?;
    let stderr_pipe = child.stderr.take();
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = stderr_pipe {
            let _ = pipe.take(8 * 1024).read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });
    let tree = match crate::process_tree::ProcessTree::attach_pid(child.id()) {
        Ok(tree) => tree,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stderr_handle.join();
            return Err(error);
        }
    };
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            drop(tree);
            let stderr = stderr_handle.join().unwrap_or_default();
            return Ok(CommandOutput { status, stderr });
        }
        if std::time::Instant::now() >= deadline {
            drop(tree);
            let _ = child.kill();
            let _ = child.wait();
            let _ = stderr_handle.join();
            bail!(crate::i18n::text(timeout_key));
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

#[cfg_attr(not(test), allow(dead_code))]
#[cfg(windows)]
pub(crate) fn run_with_timeout(
    command: &mut std::process::Command,
    timeout: std::time::Duration,
) -> Result<std::process::ExitStatus> {
    Ok(run_with_timeout_output(command, timeout, "msg.f53cfd47f7d7909f")?.status)
}

#[cfg(windows)]
fn register(_: bool) -> Result<&'static str> {
    use std::{os::windows::process::CommandExt, process::Command};

    let program = std::env::current_exe()?;
    let portable = if crate::storage::is_portable() {
        " --portable"
    } else {
        ""
    };
    let script = r#"
$ErrorActionPreference = 'Stop'
$root = [Microsoft.Win32.Registry]::CurrentUser
function Set-RegistryString($path, $name, $value) {
    $key = $root.CreateSubKey($path)
    try { $key.SetValue($name, $value, [Microsoft.Win32.RegistryValueKind]::String) }
    finally { $key.Dispose() }
}
$class = 'Software\Classes\CodeBase.SshUrl'
$capabilities = 'Software\CodeBase\Capabilities'
$command = '"' + $env:CODEBASE_HANDLER_EXE + '"' + $env:CODEBASE_HANDLER_PORTABLE + ' --protocol-handler "%1"'
Set-RegistryString $class '' 'QUASAR SSH URL'
Set-RegistryString $class 'URL Protocol' ''
Set-RegistryString "$class\shell\open\command" '' $command
Set-RegistryString $capabilities 'ApplicationName' 'QUASAR'
Set-RegistryString $capabilities 'ApplicationDescription' $env:CODEBASE_HANDLER_DESCRIPTION
Set-RegistryString "$capabilities\URLAssociations" 'ssh' 'CodeBase.SshUrl'
Set-RegistryString 'Software\RegisteredApplications' 'CodeBase' $capabilities
"#;
    let powershell = system_powershell()?;
    let mut command = Command::new(powershell);
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("CODEBASE_HANDLER_EXE", program)
        .env("CODEBASE_HANDLER_PORTABLE", portable)
        .env(
            "CODEBASE_HANDLER_DESCRIPTION",
            crate::i18n::text("msg.35ea093c420525ce"),
        )
        .creation_flags(0x0800_0000);
    let output = run_with_timeout_output(
        &mut command,
        std::time::Duration::from_secs(30),
        "msg.f53cfd47f7d7909f",
    )?;
    if !output.status.success() {
        bail!("{}", format_command_failure("msg.1f6c7f71ecb3b6f7", &output));
    }
    Ok(crate::i18n::text("msg.93c9fe941d448c88"))
}

#[cfg(not(any(target_os = "linux", windows)))]
fn register(_: bool) -> Result<&'static str> {
    bail!(crate::i18n::text("msg.35de3ed642e319d9"))
}


