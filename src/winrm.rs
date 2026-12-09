use eframe::egui;
use portable_pty::CommandBuilder;

pub struct Dialog {
    pub open: bool,
    host: String,
    user: String,
    https: bool,
}

impl Default for Dialog {
    fn default() -> Self {
        Self {
            open: false,
            host: String::new(),
            user: String::new(),
            https: true,
        }
    }
}

fn endpoint(host: &str, https: bool) -> Option<String> {
    let host = host.trim();
    let default_port = if https { 5986 } else { 5985 };
    let scheme = if https { "https" } else { "http" };
    if let Ok(ip) = host.parse::<std::net::Ipv6Addr>() {
        return Some(format!("{scheme}://[{ip}]:{default_port}"));
    }
    let (host, port) = if host.ends_with(']') {
        (host, default_port)
    } else if let Some((host, port)) = host.rsplit_once(':') {
        if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        (host, port.parse::<u16>().ok().filter(|port| *port > 0)?)
    } else {
        (host, default_port)
    };
    let normalized = if let Some(literal) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
    {
        let ip = literal.parse::<std::net::Ipv6Addr>().ok()?;
        format!("[{ip}]")
    } else {
        if host.is_empty()
            || host.len() > 253
            || !host.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && label
                        .as_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_alphanumeric)
                    && label
                        .as_bytes()
                        .last()
                        .is_some_and(u8::is_ascii_alphanumeric)
                    && label
                        .bytes()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-')
            })
        {
            return None;
        }
        host.to_owned()
    };
    Some(format!("{scheme}://{normalized}:{port}"))
}

fn valid_user(user: &str) -> bool {
    user.len() <= 256
        && !user.starts_with('/')
        && !user
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || ch == '"' || ch == '\'')
}

fn host_for_proxy(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.parse::<std::net::Ipv6Addr>().is_ok() {
        return trimmed;
    }
    let without_port = if let Some(rest) = trimmed.strip_prefix('[') {
        rest.split(']').next().unwrap_or(trimmed)
    } else if let Some((host, port)) = trimmed.rsplit_once(':') {
        if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) {
            host
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    without_port
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(without_port)
}

impl Dialog {
    pub fn show(
        &mut self,
        ctx: &egui::Context,
    ) -> Option<anyhow::Result<crate::terminal::Terminal>> {
        if !self.open {
            return None;
        }
        let mut open = true;
        let mut launch = None;
        crate::ui_dialogs::Window::new_display("WinRM")
            .id(egui::Id::new("winrm-connect"))
            .open(&mut open)
            .default_width(430.)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.33edf4aa196a838e"));
                    ui.add(egui::TextEdit::singleline(&mut self.host).desired_width(f32::INFINITY));
                });
                ui.horizontal(|ui| {
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.68aa11f9a8330f1b"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.user)
                            .hint_text(crate::i18n::text("msg.68aa11f9a8330f1b"))
                            .desired_width(f32::INFINITY),
                    );
                });
                ui.checkbox(&mut self.https, "HTTPS");
                let endpoint = endpoint(&self.host, self.https);
                let user = self.user.trim();
                let valid = valid_user(user);
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    if crate::ui_widgets::primary_enabled(
                        ui,
                        crate::i18n::text("msg.36b4c0b07f08c596"),
                        endpoint.is_some() && valid,
                    )
                    .clicked()
                    {
                        launch = endpoint.map(|endpoint| spawn(endpoint, self.host.trim(), user));
                    }
                });
            });
        self.open = open && launch.is_none();
        launch
    }
}

fn spawn(endpoint: String, host: &str, user: &str) -> anyhow::Result<crate::terminal::Terminal> {
    anyhow::ensure!(
        valid_user(user),
        crate::i18n::text("msg.c6ac35c4c88a2fd6")
    );
    crate::network_proxy::require_direct_transport(host_for_proxy(host), "WinRM")?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
        let mut buffer = [0u16; 32768];
        let length =
            unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
        if length == 0 || length >= buffer.len() {
            return Err(std::io::Error::last_os_error().into());
        }
        let directory =
            std::path::PathBuf::from(std::ffi::OsString::from_wide(&buffer[..length]));
        let mut command = CommandBuilder::new(directory.join("winrs.exe"));
        command.arg(format!("/r:{endpoint}"));
        if !user.is_empty() {
            command.arg(format!("/u:{user}"));
        }
        command.arg("cmd.exe");
        crate::terminal::Terminal::spawn(format!("WinRM · {host}"), command)
    }
    #[cfg(not(windows))]
    {
        let command = build_unix_winrm_command(&endpoint, host, user)?;
        crate::terminal::Terminal::spawn(format!("WinRM · {host}"), command)
    }
}

#[cfg(not(windows))]
fn find_in_path(binary: &str) -> Option<std::path::PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

#[cfg(not(windows))]
fn build_unix_winrm_command(
    endpoint: &str,
    host: &str,
    user: &str,
) -> anyhow::Result<CommandBuilder> {
    if let Some(pwsh) = find_in_path("pwsh") {
        let mut command = CommandBuilder::new(pwsh);
        command.arg("-NoLogo");
        command.arg("-NoExit");
        command.arg("-Command");
        let ps_endpoint = endpoint.replace('\'', "''");
        let script = if user.is_empty() {
            format!("Enter-PSSession -ConnectionUri '{ps_endpoint}'")
        } else {
            let ps_user = user.replace('\'', "''");
            format!("Enter-PSSession -ConnectionUri '{ps_endpoint}' -Credential '{ps_user}'")
        };
        command.arg(script);
        return Ok(command);
    }
    if let Some(evil_winrm) = find_in_path("evil-winrm") {
        let https = endpoint.starts_with("https://");
        let port = endpoint
            .rsplit_once(':')
            .and_then(|(_, p)| p.parse::<u16>().ok())
            .unwrap_or(if https { 5986 } else { 5985 });
        let mut command = CommandBuilder::new(evil_winrm);
        command.arg("-i");
        command.arg(host_for_proxy(host));
        command.arg("-P");
        command.arg(port.to_string());
        if https {
            command.arg("-S");
        }
        if !user.is_empty() {
            command.arg("-u");
            command.arg(user);
        }
        return Ok(command);
    }
    if let Some(winrs) = find_in_path("winrs") {
        let mut command = CommandBuilder::new(winrs);
        command.arg(format!("/r:{endpoint}"));
        if !user.is_empty() {
            command.arg(format!("/u:{user}"));
        }
        command.arg("cmd.exe");
        return Ok(command);
    }
    anyhow::bail!("WinRM client not found in PATH (install pwsh or evil-winrm)")
}


