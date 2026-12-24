use anyhow::{bail, Context, Result};
use rand_core::{OsRng, RngCore};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

enum ShortcutEvent {
    Confirm(PathBuf, mpsc::Sender<bool>),
    Finished(Result<Option<PathBuf>>),
}

#[derive(Default)]
pub struct Manager {
    pending: Option<Receiver<ShortcutEvent>>,
    confirm: Option<(PathBuf, mpsc::Sender<bool>)>,
    created_path: Option<PathBuf>,
    error: Option<String>,
    request: Option<(String, String)>,
    picker: Option<(
        crate::file_picker_broker::Ticket,
        crate::ui_dialogs::OwnerIdentity,
        String,
        String,
    )>,
}

impl Manager {
    pub fn busy(&self) -> bool {
        self.pending.is_some() || self.request.is_some() || self.picker.is_some()
    }

    pub fn start(&mut self, title: String, id: String) -> Result<()> {
        if self.busy() {
            bail!(crate::i18n::text("msg.4774abd01f1dc2bf"));
        }
        if !valid_id(&id) {
            bail!(crate::i18n::text("msg.8a31ba2f86b27d50"));
        }
        self.request = Some((title, id));
        self.created_path = None;
        Ok(())
    }

    pub fn poll(&mut self) -> Result<()> {
        let Some(receive) = &self.pending else {
            return Ok(());
        };
        let result = match receive.try_recv() {
            Ok(ShortcutEvent::Confirm(path, answer)) => {
                self.confirm = Some((path, answer));
                return Ok(());
            }
            Ok(ShortcutEvent::Finished(result)) => result,
            Err(TryRecvError::Empty) => return Ok(()),
            Err(TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!(crate::i18n::text("msg.61b06fd603b6a89f")))
            }
        };
        self.pending = None;
        if let Some(path) = result? {
            self.created_path = Some(path);
        }
        Ok(())
    }

    pub fn message(&self) -> Option<String> {
        self.created_path
            .as_ref()
            .map(|path| crate::tr_format!("msg.64dab27b12455d79", path.display()))
    }

    pub fn show(
        &mut self,
        ctx: &eframe::egui::Context,
        broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        if let Some((title, id)) = self.request.take() {
            let viewport = eframe::egui::ViewportId::ROOT;
            if let (Some(owner), Some(broker)) =
                (crate::ui_dialogs::owner_identity(ctx, viewport), broker)
            {
                broker.activate_owner(owner);
                let extension = if cfg!(windows) { "lnk" } else { "desktop" };
                let safe_name: String = title
                    .chars()
                    .filter(|ch| !ch.is_control() && !"/\\:*?\"<>|".contains(*ch))
                    .take(72)
                    .collect();
                let filename = format!(
                    "QUASAR - {}.{extension}",
                    safe_name.trim_matches([' ', '.'])
                );
                let directory = directories::UserDirs::new()
                    .and_then(|dirs| dirs.desktop_dir().map(Path::to_path_buf))
                    .or_else(|| {
                        directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf())
                    })
                    .unwrap_or_default();
                let request = crate::file_picker::Request {
                    id: eframe::egui::Id::unique("shortcut-file-picker"),
                    owner: viewport,
                    title: Some("msg.e962be13882893f6"),
                    mode: crate::file_picker::Mode::SaveFile,
                    directory,
                    suggested_name: filename.into(),
                    filters: vec![crate::file_picker::Filter {
                        label: "msg.13ce08c4847fdf35",
                        extensions: vec![extension.into()],
                    }],
                };
                match broker.client().submit(request, owner) {
                    Ok(ticket) => self.picker = Some((ticket, owner, title, id)),
                    Err(_) => self.message_error(crate::i18n::text("msg.cc993a7d4be5ccd4")),
                }
            } else {
                self.message_error(crate::i18n::text("msg.cc993a7d4be5ccd4"));
            }
        }
        if let Some((ticket, _, _, _)) = &self.picker {
            if let Some(result) = ticket.try_take() {
                if let Some((_, owner, title, id)) = self.picker.take() {
                    if crate::ui_dialogs::owner_identity_live(ctx, owner) {
                        match result {
                            crate::file_picker_broker::Reply::Selected(selection) => {
                                if let Some(path) = selection.paths.into_iter().next() {
                                    let (send, receive) = mpsc::channel();
                                    match thread::Builder::new()
                                        .name("codebase-shortcut".into())
                                        .spawn(move || {
                                            let result = create(
                                                &title,
                                                &id,
                                                path,
                                                selection.overwrite_confirmed,
                                                &send,
                                            );
                                            let _ = send.send(ShortcutEvent::Finished(result));
                                        }) {
                                        Ok(_) => self.pending = Some(receive),
                                        Err(error) => self.message_error(&error.to_string()),
                                    }
                                }
                            }
                            crate::file_picker_broker::Reply::Cancelled => {}
                            crate::file_picker_broker::Reply::Failed(error) => {
                                self.message_error(&error.to_string())
                            }
                        }
                    }
                }
            }
        }
        if self.pending.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if let Some((path, _)) = self.confirm.as_ref() {
            let path = path.clone();
            let mut open = true;
            let mut decision = None;
            crate::ui_dialogs::Window::new("msg.10e7b7e29071d1b3")
                .id(eframe::egui::Id::unique("shortcut-overwrite-confirmation"))
                .open(&mut open)
                .modal(true)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label(crate::tr_format!("msg.28dd680d21a064ed", path.display()));
                    crate::ui_widgets::right_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
                            decision = Some(false);
                        }
                        if crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.c20163fda1931290"),
                        )
                        .clicked()
                        {
                            decision = Some(true);
                        }
                    });
                });
            if !open {
                decision = Some(false);
            }
            if let Some(decision) = decision {
                if let Some((_, answer)) = self.confirm.take() {
                    let _ = answer.send(decision);
                }
            }
        }
    }

    fn message_error(&mut self, error: &str) {
        self.error = Some(error.to_owned());
    }
    pub fn take_error(&mut self) -> Option<String> {
        self.error.take()
    }
}

pub fn new_id() -> Result<String> {
    let mut bytes = [0u8; 16];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.a2df143029316b1b")))?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn create(
    title: &str,
    id: &str,
    mut path: PathBuf,
    mut overwrite: bool,
    events: &mpsc::Sender<ShortcutEvent>,
) -> Result<Option<PathBuf>> {
    let extension = if cfg!(windows) { "lnk" } else { "desktop" };
    let selected_path = path.clone();
    if path
        .extension()
        .and_then(|value| value.to_str())
        .is_none_or(|value| !value.eq_ignore_ascii_case(extension))
    {
        let mut name = path
            .file_name()
            .context(crate::i18n::text("msg.f7f38449f7b2b6d7"))?
            .to_owned();
        name.push(format!(".{extension}"));
        path.set_file_name(name);
        overwrite = false;
    }
    if path != selected_path && path.exists() {
        let (answer, wait) = mpsc::channel();
        if events
            .send(ShortcutEvent::Confirm(path.clone(), answer))
            .is_err()
        {
            return Ok(None);
        }
        if !wait.recv().unwrap_or(false) {
            return Ok(None);
        }
        overwrite = true;
    }
    let path = crate::transfer_stage::local_destination(&path)?;
    crate::export_file::validate(&path)?;
    let program = std::env::current_exe()?;
    let mode = if crate::storage::is_portable() {
        "--portable "
    } else {
        ""
    };
    let arguments = format!("{mode}--ssh-profile {id}");
    write_shortcut(&path, &program, title, &arguments, overwrite)?;
    Ok(Some(path))
}

#[cfg(windows)]
fn write_shortcut(
    path: &Path,
    program: &Path,
    title: &str,
    arguments: &str,
    overwrite: bool,
) -> Result<()> {
    use std::{os::windows::process::CommandExt, process::Command};
    let parent = path
        .parent()
        .context(crate::i18n::text("msg.23c5bb3251187348"))?;
    let work = tempfile::tempdir_in(parent)?;
    let link = work.path().join("profile.lnk");
    let script = r#"
$ErrorActionPreference = 'Stop'
$shell = New-Object -ComObject WScript.Shell
$shortcut = $shell.CreateShortcut($env:CODEBASE_LINK_PATH)
$shortcut.TargetPath = $env:CODEBASE_LINK_PROGRAM
$shortcut.Arguments = $env:CODEBASE_LINK_ARGS
$shortcut.Description = $env:CODEBASE_LINK_TITLE
$shortcut.Save()
"#;
    let mut command = Command::new(crate::network_diagnostics::windows_powershell_path());
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("CODEBASE_LINK_PATH", &link)
        .env("CODEBASE_LINK_PROGRAM", program)
        .env("CODEBASE_LINK_ARGS", arguments)
        .env("CODEBASE_LINK_TITLE", title)
        .creation_flags(0x0800_0000);
    let output = crate::protocol_registration::run_with_timeout_output(
        &mut command,
        std::time::Duration::from_secs(30),
        "msg.bed452f4251db5ce",
    )?;
    if !output.status.success() {
        bail!(
            "{}",
            crate::protocol_registration::format_command_failure("msg.bed452f4251db5ce", &output)
        );
    }
    let bytes = std::fs::read(link)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    publish_selected(file, path, overwrite)?;
    Ok(())
}

#[cfg(unix)]
pub fn desktop_exec(program: &Path) -> Result<String> {
    let program = program
        .to_str()
        .context(crate::i18n::text("msg.a7c8e7611f2f9253"))?;
    if program.chars().any(char::is_control) {
        bail!(crate::i18n::text("msg.aeda8b81314173c1"));
    }
    let mut exec = String::from("\"");
    for ch in program.chars() {
        match ch {
            '%' => exec.push_str("%%"),
            '"' | '\\' | '$' | '`' => {
                exec.push('\\');
                exec.push(ch);
            }
            _ => exec.push(ch),
        }
    }
    exec.push('"');
    Ok(exec.replace('\\', "\\\\"))
}

#[cfg(unix)]
fn write_shortcut(
    path: &Path,
    program: &Path,
    title: &str,
    arguments: &str,
    overwrite: bool,
) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let exec = desktop_exec(program)?;
    let title: String = title.chars().filter(|ch| !ch.is_control()).collect();
    let title = title.replace('\\', "\\\\");
    let mut file = tempfile::NamedTempFile::new_in(
        path.parent()
            .context(crate::i18n::text("msg.23c5bb3251187348"))?,
    )?;
    writeln!(file, "[Desktop Entry]\nType=Application\nName=QUASAR - {title}\nExec={exec} {arguments}\nTerminal=false\nIcon=utilities-terminal")?;
    file.as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o755))?;
    file.as_file().sync_all()?;
    publish_selected(file, path, overwrite)?;
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn write_shortcut(_: &Path, _: &Path, _: &str, _: &str, _: bool) -> Result<()> {
    bail!(crate::i18n::text("msg.56a34eec63d9879f"))
}

#[cfg(any(unix, windows))]
fn publish_selected(file: tempfile::NamedTempFile, path: &Path, overwrite: bool) -> Result<()> {
    if overwrite {
        crate::export_file::publish(file, path)
    } else {
        crate::export_file::validate(path)?;
        file.as_file().sync_all()?;
        file.persist_noclobber(path).map_err(|error| error.error)?;
        crate::export_file::success();
        Ok(())
    }
}


