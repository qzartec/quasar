use anyhow::{ensure, Context, Result};
use eframe::egui;
pub use quasar_base::network_proxy::*;
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    net::TcpStream,
    sync::mpsc,
    time::Duration,
};
use zeroize::Zeroizing;

pub fn connection_vault_load_pending(vault: &crate::vault::Manager) -> bool {
    connection_vault_load_pending_with(vault.is_unlocked(), |key| vault.has_key(key))
}

#[derive(Default)]
pub struct Manager {
    pub open: bool,
    draft: Settings,
    passwords: [Zeroizing<String>; 2],
    loaded: bool,
    result: [ProxyResult; 2],
    pending: [Option<mpsc::Receiver<ProxyResult>>; 2],
    startup: bool,
    load_queue: std::collections::VecDeque<String>,
    requested_load: [Option<(u64, u64)>; 2],
    last_vault_revision: u64,
    unlock_requested: bool,
    vault_was_unlocked: bool,
    save_queue: std::collections::VecDeque<(String, String, crate::vault::Credentials, u64)>,
}
impl Manager {
    pub(crate) fn flush_save_queue(&mut self, vault: &mut crate::vault::Manager) {
        if !vault.is_unlocked() {
            return;
        }
        while let Some((key, label, credentials, _)) = self.save_queue.pop_front() {
            if !credentials.is_empty() {
                let _ = vault.store(key, label, credentials);
            }
        }
    }

    pub fn ui(&mut self, ctx: &egui::Context, vault: &mut crate::vault::Manager) {
        if self.vault_was_unlocked && !vault.is_unlocked() {
            self.vault_locked();
        }
        self.vault_was_unlocked = vault.is_unlocked();
        let vault_rev = vault.vault_revision();
        if vault_rev != self.last_vault_revision {
            self.last_vault_revision = vault_rev;
            self.requested_load = Default::default();
            let mut s = write_state();
            s.empty_vault_keys = Default::default();
        }
        if vault.is_unlocked() {
            let s = read_state();
            let revision = s.revision;
            for (i, r) in [&s.settings.connection, &s.settings.ai]
                .into_iter()
                .enumerate()
            {
                if r.enabled && !r.user.is_empty() && s.passwords[i].is_empty() {
                    let key = vault_key(r, i);
                    let stamp = (revision, vault_rev);
                    if vault.has_key(&key)
                        && self.requested_load[i] != Some(stamp)
                        && !self.load_queue.contains(&key)
                        && !self.save_queue.iter().any(|(k, _, _, _)| k == &key)
                    {
                        self.load_queue.push_back(key);
                        self.requested_load[i] = Some(stamp);
                    }
                }
            }
        }
        self.startup_unlock(vault);
        let current_epoch = vault.cancellation_epoch();
        while self.save_queue.front().is_some_and(|(_, _, creds, epoch)| {
            creds.is_empty() || (current_epoch != *epoch && current_epoch != 0)
        }) {
            if let Some((key, _, creds, epoch)) = self.save_queue.pop_front() {
                if !creds.is_empty() && current_epoch != epoch && current_epoch != 0 {
                    for i in 0..2 {
                        let draft = if i == 0 {
                            &self.draft.connection
                        } else {
                            &self.draft.ai
                        };
                        if key == vault_key(draft, i) {
                            self.result[i] = ProxyResult::Phrase("msg.a5b4b9686b8c7202");
                        }
                    }
                }
            }
        }
        if let Some((key, label, credentials, _)) = self.save_queue.front() {
            if vault.available() {
                if vault.store(key.clone(), label.clone(), credentials.clone()) {
                    if let Some((key, _, credentials, _)) = self.save_queue.pop_front() {
                        let mut runtime = write_state();
                        for i in 0..2 {
                            let route = if i == 0 {
                                &runtime.settings.connection
                            } else {
                                &runtime.settings.ai
                            };
                            if key == vault_key(route, i) {
                                let changed =
                                    runtime.passwords[i].as_str() != credentials.password.as_str();
                                runtime.passwords[i] = Zeroizing::new(credentials.password.clone());
                                runtime.revision = runtime.revision.wrapping_add(1);
                                if i == 0 && changed {
                                    runtime.connection_revision =
                                        runtime.connection_revision.wrapping_add(1);
                                }
                            }
                            let draft = if i == 0 {
                                &self.draft.connection
                            } else {
                                &self.draft.ai
                            };
                            if key == vault_key(draft, i) {
                                self.passwords[i] = Zeroizing::new(credentials.password.clone());
                                self.result[i] = ProxyResult::Phrase("msg.7d4a75a46561c1f4");
                            }
                        }
                    }
                } else if let Some((key, _, _, _)) = self.save_queue.pop_front() {
                    for i in 0..2 {
                        let draft = if i == 0 {
                            &self.draft.connection
                        } else {
                            &self.draft.ai
                        };
                        if key == vault_key(draft, i) {
                            self.result[i] = ProxyResult::Phrase("msg.a5b4b9686b8c7202");
                        }
                    }
                }
            } else if !vault.is_unlocked() {
                vault.visible = true;
            }
        }
        if !self.open {
            return;
        }
        if !self.loaded {
            let s = read_state();
            self.draft = s.settings.clone();
            self.passwords = s.passwords.clone();
            if let Some(error) = &s.load_error {
                self.result[0] = ProxyResult::External(error.clone());
            }
            self.loaded = true;
        }
        for i in 0..2 {
            if let Some(rx) = &self.pending[i] {
                if let Ok(result) = rx.try_recv() {
                    self.result[i] = result;
                    self.pending[i] = None;
                }
            }
        }
        let mut open = self.open;
        let mut close = false;
        crate::ui_dialogs::Window::new("msg.a68ee4167406a050")
            .open(&mut open)
            .default_size([960.0, 540.0])
            .body_scroll(false)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let column_count = if ui.available_width() >= 780.0 { 2 } else { 1 };
                    crate::ui_widgets::resizable_columns(
                        ui,
                        "network-proxy",
                        column_count,
                        |columns| {
                            for i in 0..2 {
                                let ui = &mut columns[i % column_count];
                                ui.heading(if i == 0 {
                                    crate::i18n::text("msg.9b57441f9a0b24c0")
                                } else {
                                    crate::i18n::text("msg.e90e13b7d70803a7")
                                });
                                let r = if i == 0 {
                                    &mut self.draft.connection
                                } else {
                                    &mut self.draft.ai
                                };
                                ui.checkbox(
                                    &mut r.enabled,
                                    crate::i18n::text("msg.6d44e73dcf3947e4"),
                                );
                                ui.add_enabled_ui(r.enabled, |ui| {
                                    egui::ComboBox::from_id_salt(("proxy-kind", i))
                                        .width(ui.available_width())
                                        .selected_text(match r.kind {
                                            Kind::Http => "HTTP CONNECT",
                                            Kind::Socks4 => "SOCKS4",
                                            Kind::Socks5 => "SOCKS5",
                                        })
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut r.kind,
                                                Kind::Http,
                                                "HTTP CONNECT",
                                            );
                                            ui.selectable_value(
                                                &mut r.kind,
                                                Kind::Socks4,
                                                "SOCKS4",
                                            );
                                            ui.selectable_value(
                                                &mut r.kind,
                                                Kind::Socks5,
                                                "SOCKS5",
                                            );
                                        });
                                    ui.horizontal(|ui| {
                                        crate::ui_widgets::field_label(
                                            ui,
                                            crate::i18n::text("msg.da82e80563d75a61"),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.add(
                                                    egui::DragValue::new(&mut r.port)
                                                        .range(1..=65535),
                                                );
                                                crate::ui_widgets::field_label(
                                                    ui,
                                                    crate::i18n::text("msg.90947197f86bfdea"),
                                                );
                                                crate::ui_widgets::pasteable_singleline(
                                                    ui,
                                                    egui::TextEdit::singleline(&mut r.host),
                                                );
                                            },
                                        );
                                    });
                                    ui.horizontal(|ui| {
                                        let spacing = ui.spacing().item_spacing.x;
                                        let half = ((ui.available_width() - spacing) * 0.5)
                                            .max(crate::ui_widgets::CONTROL);
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(half, crate::ui_widgets::CONTROL),
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                ui.set_min_width(half);
                                                crate::ui_widgets::field_label(
                                                    ui,
                                                    crate::i18n::text("msg.cc93ce7d6dd9b05f"),
                                                );
                                                crate::ui_widgets::pasteable_singleline(
                                                    ui,
                                                    egui::TextEdit::singleline(&mut r.user),
                                                );
                                            },
                                        );
                                        let rest = ui.available_width();
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(rest, crate::ui_widgets::CONTROL),
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                ui.set_min_width(rest);
                                                crate::ui_widgets::field_label(
                                                    ui,
                                                    crate::i18n::text("msg.e0da7568a07f1483"),
                                                );
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        if crate::ui_widgets::icon_button(
                                                            ui,
                                                            crate::ui_widgets::Icon::Vault,
                                                            crate::i18n::text(
                                                                "msg.21ad6639e17daf9c",
                                                            ),
                                                            false,
                                                            true,
                                                        )
                                                        .clicked()
                                                        {
                                                            vault.request_key(vault_key(r, i));
                                                        }
                                                        crate::ui_widgets::secret_text_edit_enabled(
                                                            ui,
                                                            r.enabled,
                                                            egui::Id::unique((
                                                                "network-proxy-password",
                                                                i,
                                                            )),
                                                            None,
                                                            &mut *self.passwords[i],
                                                        );
                                                    },
                                                );
                                            },
                                        );
                                    });
                                    let can_save_proxy_password = !self.passwords[i].is_empty()
                                        && !r.host.trim().is_empty()
                                        && !r.user.trim().is_empty();
                                    if crate::ui_widgets::save_button(
                                        ui,
                                        crate::i18n::text("msg.b3c1c7e12a3d5c6c"),
                                        can_save_proxy_password,
                                    ) {
                                        let mut credentials = crate::vault::Credentials::default();
                                        credentials.password = self.passwords[i].to_string();
                                        self.save_queue.push_back((
                                            vault_key(r, i),
                                            format!("Proxy · {}:{} · {}", r.host, r.port, r.user),
                                            credentials,
                                            vault.cancellation_epoch(),
                                        ));
                                        if !vault.is_unlocked() {
                                            vault.visible = true;
                                        }
                                        self.result[i] =
                                            ProxyResult::Phrase("msg.8a1e6557b53a3584");
                                    }
                                    ui.checkbox(
                                        &mut r.remote_dns,
                                        crate::i18n::text("msg.6464d9794cee2bb7"),
                                    );
                                    ui.label(crate::i18n::text("msg.b8213a86c6ba5587"));
                                    crate::ui_widgets::pasteable_singleline(
                                        ui,
                                        egui::TextEdit::singleline(&mut r.bypass),
                                    );
                                });
                                if ui
                                    .add_enabled(
                                        self.pending[i].is_none(),
                                        egui::Button::new(crate::i18n::text(
                                            "msg.93275ac8c51758a6",
                                        )),
                                    )
                                    .clicked()
                                {
                                    let route = r.clone();
                                    let password = self.passwords[i].clone();
                                    let (tx, rx) = mpsc::channel();
                                    self.pending[i] = Some(rx);
                                    self.result[i] = ProxyResult::Phrase("msg.50ff0b2d84fc9063");
                                    std::thread::spawn(move || {
                                        let result = connect_route(
                                            &route,
                                            &password,
                                            "example.com",
                                            443,
                                            Duration::from_secs(10),
                                        );
                                        let _ = tx.send(match result {
                                            Ok(_) => ProxyResult::Phrase("msg.19366747842c8a4e"),
                                            Err(e) => ProxyResult::Failure(e),
                                        });
                                    });
                                }
                                ui.label(self.result[i].display());
                                ui.separator();
                            }
                        },
                    );
                    ui.small(crate::i18n::text("msg.e469f231b061ed05"));
                    crate::ui_widgets::bottom_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.a7a4033657e89fc9"))
                            .clicked()
                        {
                            close = true;
                        }
                        if crate::ui_widgets::save_button(
                            ui,
                            crate::i18n::text("msg.b4d30cae52894cf0"),
                            true,
                        ) {
                            let valid = self
                                .draft
                                .connection
                                .validate()
                                .and_then(|_| self.draft.ai.validate());
                            match valid
                                .and_then(|_| crate::storage::save("proxy.json", &self.draft))
                            {
                                Ok(()) => {
                                    let old_settings = {
                                        let mut s = write_state();
                                        let previous = s.settings.clone();
                                        let connection_changed = s.settings.connection
                                            != self.draft.connection
                                            || s.passwords[0].as_str()
                                                != self.passwords[0].as_str()
                                            || s.load_error.is_some();
                                        s.settings = self.draft.clone();
                                        s.load_error = None;
                                        s.passwords = self.passwords.clone();
                                        s.empty_vault_keys = Default::default();
                                        s.revision = s.revision.wrapping_add(1);
                                        if connection_changed {
                                            s.connection_revision =
                                                s.connection_revision.wrapping_add(1);
                                        }
                                        previous
                                    };
                                    self.requested_load = Default::default();
                                    self.result[0] = ProxyResult::Phrase("msg.8211d27fa9c82c9d");
                                    for (i, (old_route, route)) in [
                                        (&old_settings.connection, &self.draft.connection),
                                        (&old_settings.ai, &self.draft.ai),
                                    ]
                                    .into_iter()
                                    .enumerate()
                                    {
                                        if route.enabled
                                            && !route.user.is_empty()
                                            && !self.passwords[i].is_empty()
                                        {
                                            let mut credentials =
                                                crate::vault::Credentials::default();
                                            credentials.password = self.passwords[i].to_string();
                                            self.save_queue.push_back((
                                                vault_key(route, i),
                                                format!(
                                                    "Proxy · {}:{} · {}",
                                                    route.host, route.port, route.user
                                                ),
                                                credentials,
                                                vault.cancellation_epoch(),
                                            ));
                                        } else if old_route.enabled
                                            && !old_route.user.is_empty()
                                            && route.enabled
                                            && !route.user.is_empty()
                                        {
                                            let old_key = vault_key(old_route, i);
                                            let new_key = vault_key(route, i);
                                            if old_key != new_key {
                                                vault.offer_key_migration(
                                                    old_key,
                                                    new_key,
                                                    format!(
                                                        "Proxy · {}:{} · {}",
                                                        route.host, route.port, route.user
                                                    ),
                                                    false,
                                                );
                                            }
                                        }
                                    }
                                }
                                Err(e) => self.result[0] = ProxyResult::Failure(e),
                            }
                        }
                    });
                });
            });
        if close {
            open = false;
        }
        if !open {
            for i in 0..2 {
                crate::ui_widgets::clear_secret_text_edit_state(
                    ctx,
                    egui::Id::unique(("network-proxy-password", i)),
                );
            }
            self.passwords = Default::default();
            self.draft = Settings::default();
            self.loaded = false;
        }
        self.open = open;
        if self.pending.iter().any(Option::is_some) {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}


impl Manager {
    pub fn vault_locked(&mut self) {
        self.passwords = Default::default();
        self.loaded = false;
        self.save_queue.clear();
        self.load_queue.clear();
        self.requested_load = Default::default();
        self.unlock_requested = false;
        clear_passwords();
    }
    fn startup_unlock(&mut self, vault: &mut crate::vault::Manager) {
        if !self.startup {
            self.startup = true;
            let s = read_state();
            for (i, r) in [&s.settings.connection, &s.settings.ai]
                .into_iter()
                .enumerate()
            {
                if r.enabled && !r.user.is_empty() {
                    self.load_queue.push_back(vault_key(r, i));
                }
            }
        }
        if !self.load_queue.is_empty() && (vault.available() || !self.unlock_requested) {
            if let Some(key) = self.load_queue.pop_front() {
                self.unlock_requested = true;
                vault.request_key(key);
            }
        }
    }
    pub fn accept_retrieved(&mut self, retrieved: &crate::vault::Retrieved) -> bool {
        if !retrieved.key.starts_with("proxy:") {
            return false;
        }
        let mut s = write_state();
        for i in 0..2 {
            let r = if i == 0 {
                &s.settings.connection
            } else {
                &s.settings.ai
            };
            if retrieved.key == vault_key(r, i) {
                if retrieved.credentials.password.is_empty() {
                    s.empty_vault_keys[i] = Some(retrieved.key.clone());
                } else {
                    let changed = s.passwords[i].as_str() != retrieved.credentials.password.as_str();
                    s.passwords[i] = Zeroizing::new(retrieved.credentials.password.clone());
                    s.empty_vault_keys[i] = None;
                    s.revision = s.revision.wrapping_add(1);
                    if i == 0 && changed {
                        s.connection_revision = s.connection_revision.wrapping_add(1);
                    }
                }
            }
            let draft = if i == 0 {
                &self.draft.connection
            } else {
                &self.draft.ai
            };
            if retrieved.key == vault_key(draft, i) {
                self.passwords[i] = Zeroizing::new(retrieved.credentials.password.clone());
                self.result[i] = ProxyResult::Phrase("msg.05f8ae268a8764f6");
            }
        }
        true
    }
}
pub fn ssh_option(
    command: &mut portable_pty::CommandBuilder,
    host: &str,
    port: u16,
    jump: &str,
) -> Result<Option<String>> {
    let s = read_state();
    ssh_option_for(&s, command, host, port, jump)
}

#[allow(dead_code)]
pub fn ssh_option_for_session(
    command: &mut portable_pty::CommandBuilder,
    target: &crate::session::Session,
) -> Result<Option<String>> {
    let s = read_state();
    ssh_option_for_target(&s, command, target)
}
#[derive(Serialize, Deserialize)]
struct StdioProxyPayload {
    route: Route,
    password: String,
    hops: Vec<(String, u16, String)>,
    target: (String, u16),
}

pub(crate) fn restrict_file_to_current_user(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
    }
    #[cfg(windows)]
    {
        use std::{
            ffi::c_void,
            os::windows::{
                ffi::OsStrExt,
                io::{AsRawHandle, FromRawHandle, OwnedHandle},
            },
        };
        use windows_sys::Win32::{
            Foundation::LocalFree,
            Security::{
                Authorization::{
                    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                },
                GetTokenInformation, SetFileSecurityW, TokenUser, DACL_SECURITY_INFORMATION,
                OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, TOKEN_QUERY,
                TOKEN_USER,
            },
            System::Threading::{GetCurrentProcess, OpenProcessToken},
        };
        struct LocalMemory(*mut c_void);
        impl Drop for LocalMemory {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe {
                        LocalFree(self.0);
                    }
                }
            }
        }
        unsafe {
            let mut token = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let token = OwnedHandle::from_raw_handle(token as _);
            let mut required = 0u32;
            GetTokenInformation(
                token.as_raw_handle() as _,
                TokenUser,
                std::ptr::null_mut(),
                0,
                &mut required,
            );
            if required == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let mut storage =
                vec![0usize; (required as usize).div_ceil(std::mem::size_of::<usize>())];
            if GetTokenInformation(
                token.as_raw_handle() as _,
                TokenUser,
                storage.as_mut_ptr() as _,
                required,
                &mut required,
            ) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            let user = &*(storage.as_ptr() as *const TOKEN_USER);
            let mut text = std::ptr::null_mut();
            if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let text_mem = LocalMemory(text as _);
            let mut len = 0usize;
            while *text.add(len) != 0 {
                len += 1;
            }
            let sid = String::from_utf16(std::slice::from_raw_parts(text, len)).map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid user SID")
            })?;
            drop(text_mem);
            let sddl: Vec<u16> = format!("O:{sid}D:P(A;;FA;;;{sid})")
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let wide: Vec<u16> = path
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let mut descriptor = std::ptr::null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                std::ptr::null_mut(),
            ) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            let descriptor = LocalMemory(descriptor);
            if SetFileSecurityW(
                wide.as_ptr(),
                DACL_SECURITY_INFORMATION
                    | PROTECTED_DACL_SECURITY_INFORMATION
                    | OWNER_SECURITY_INFORMATION,
                descriptor.0,
            ) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Ok(())
    }
}

pub(crate) fn write_one_time_secret_file(prefix: &str, payload: &[u8]) -> Result<std::path::PathBuf> {
    let token = random_hex_token(16);
    let path = std::env::temp_dir().join(format!("{prefix}-{}.tmp", token.as_str()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path)?;
    if let Err(error) = restrict_file_to_current_user(&path)
        .and_then(|()| file.write_all(payload))
        .and_then(|()| file.flush())
    {
        drop(file);
        let _ = std::fs::remove_file(&path);
        return Err(error.into());
    }
    Ok(path)
}

pub(crate) fn read_and_delete_one_time_secret_file(
    path: &std::path::Path,
    max_bytes: usize,
) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(
        !path.as_os_str().is_empty(),
        crate::i18n::text("msg.da6d3f6b3ea6e32c")
    );
    let meta = std::fs::symlink_metadata(path)?;
    ensure!(
        meta.file_type().is_file(),
        crate::i18n::text("msg.57967f0106033496")
    );
    let read_result = (|| -> Result<Zeroizing<Vec<u8>>> {
        let mut file = std::fs::File::open(path)?;
        let mut buf = Zeroizing::new(Vec::new());
        std::io::Read::by_ref(&mut file)
            .take((max_bytes + 1) as u64)
            .read_to_end(&mut buf)?;
        ensure!(
            buf.len() <= max_bytes,
            crate::i18n::text("msg.57967f0106033496")
        );
        Ok(buf)
    })();
    let _ = std::fs::remove_file(path);
    read_result
}

#[cfg_attr(not(test), allow(dead_code))]
fn quote_proxy_command_arg_unix(value: &str) -> Result<String> {
    ensure!(
        !value.chars().any(char::is_control),
        crate::i18n::text("msg.57967f0106033496")
    );
    let escaped = value.replace('%', "%%").replace('\'', "'\\''");
    Ok(format!("'{escaped}'"))
}

fn quote_proxy_command_arg_windows(value: &str) -> Result<String> {
    ensure!(
        !value.contains(['"', '\r', '\n', '\0']),
        crate::i18n::text("msg.57967f0106033496")
    );
    Ok(format!("\"{}\"", value.replace('%', "%%")))
}

pub(crate) fn quote_proxy_command_arg(value: &str) -> Result<String> {
    #[cfg(windows)]
    {
        quote_proxy_command_arg_windows(value)
    }
    #[cfg(not(windows))]
    {
        quote_proxy_command_arg_unix(value)
    }
}

fn format_ssh_destination(host: &str, port: u16) -> String {
    let bare = host.trim().trim_matches(['[', ']']);
    if bare.contains(':') {
        format!("[{bare}]:{port}")
    } else {
        format!("{bare}:{port}")
    }
}

struct SecretFileGuard(Option<std::path::PathBuf>);
impl SecretFileGuard {
    fn new(path: std::path::PathBuf) -> Self {
        Self(Some(path))
    }
    fn path(&self) -> &std::path::Path {
        self.0
            .as_deref()
            .unwrap_or_else(|| std::path::Path::new(""))
    }
    fn disarm(mut self) -> std::path::PathBuf {
        self.0.take().unwrap_or_default()
    }
}
impl Drop for SecretFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub(crate) fn ssh_option_for_route(
    route: &Route,
    password: &str,
    host: &str,
    port: u16,
) -> Result<(String, std::path::PathBuf)> {
    route.validate()?;
    let exe = std::env::current_exe()?;
    let exe = exe
        .to_str()
        .context(crate::i18n::text("msg.d6d940cd497eaa49"))?;
    let payload = StdioProxyPayload {
        route: route.clone(),
        password: password.to_owned(),
        hops: Vec::new(),
        target: (host.trim().trim_matches(['[', ']']).to_owned(), port),
    };
    let encoded = Zeroizing::new(serde_json::to_vec(&payload)?);
    let payload_guard =
        SecretFileGuard::new(write_one_time_secret_file("qzartec-net-proxy", &encoded)?);
    let payload_path_str = payload_guard
        .path()
        .to_str()
        .context(crate::i18n::text("msg.d6d940cd497eaa49"))?;
    let option = format_network_proxy_command(exe, payload_path_str)?;
    Ok((option, payload_guard.disarm()))
}

pub(crate) fn cleanup_proxy_option_file(option: &str) {
    for flag in ["--network-proxy-stdio ", "--ssh-proxy-stdio "] {
        if let Some((_, rest)) = option.split_once(flag) {
            let trimmed = rest.trim();
            let unquoted = trimmed
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .or_else(|| trimmed.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                .unwrap_or(trimmed)
                .replace("%%", "%")
                .replace("'\\''", "'");
            if !unquoted.is_empty() {
                let path = std::path::Path::new(&unquoted);
                if path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| {
                        n.starts_with("qzartec-net-proxy-") || n.starts_with("qzartec-ssh-proxy-")
                    })
                {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
    }
}

fn format_network_proxy_command(exe: &str, payload_path: &str) -> Result<String> {
    Ok(format!(
        "ProxyCommand={} --network-proxy-stdio {}",
        quote_proxy_command_arg(exe)?,
        quote_proxy_command_arg(payload_path)?
    ))
}

#[allow(dead_code)]
pub fn validate_ssh_option(host: &str, port: u16, jump: &str) -> Result<()> {
    validate_ssh_option_for(&read_state(), host, port, jump)
}

pub fn validate_ssh_option_for_session(target: &crate::session::Session) -> Result<()> {
    validate_ssh_option_for_target(&read_state(), target)
}

#[allow(dead_code)]
fn validate_ssh_option_for(s: &Runtime, host: &str, port: u16, jump: &str) -> Result<()> {
    let target = crate::session::Session {
        host: host.into(),
        port,
        jump: jump.into(),
        ..Default::default()
    };
    validate_ssh_option_for_target(s, &target)
}

fn validate_ssh_option_for_target(s: &Runtime, target: &crate::session::Session) -> Result<()> {
    ensure!(
        s.load_error.is_none(),
        crate::i18n::text("msg.73cf178176201931")
    );
    if !s.settings.connection.enabled {
        return Ok(());
    }
    let hops = crate::sftp::jump::parse_for_target(&target.jump, target)?;
    let target_host = target.host.trim().trim_matches(['[', ']']);
    let effective_host = hops
        .first()
        .map(|h| h.host.as_str())
        .unwrap_or(target_host);
    if s.settings.connection.bypasses(effective_host) {
        return Ok(());
    }
    s.settings.connection.validate()?;
    let exe = std::env::current_exe()?;
    let exe = exe
        .to_str()
        .context(crate::i18n::text("msg.d6d940cd497eaa49"))?;
    let _ = format_network_proxy_command(exe, "validate")?;
    Ok(())
}

fn ssh_option_for(
    s: &Runtime,
    command: &mut portable_pty::CommandBuilder,
    host: &str,
    port: u16,
    jump: &str,
) -> Result<Option<String>> {
    let target = crate::session::Session {
        host: host.into(),
        port,
        jump: jump.into(),
        ..Default::default()
    };
    ssh_option_for_target(s, command, &target)
}

fn ssh_option_for_target(
    s: &Runtime,
    command: &mut portable_pty::CommandBuilder,
    target: &crate::session::Session,
) -> Result<Option<String>> {
    ensure!(
        s.load_error.is_none(),
        crate::i18n::text("msg.73cf178176201931")
    );
    if !s.settings.connection.enabled {
        command.env(
            "QZARTEC_PROXY_ROUTE",
            serde_json::to_string(&Route::default())?,
        );
        command.env("QZARTEC_PROXY_PASSWORD", "");
        return Ok(None);
    }
    let hops: Vec<_> = crate::sftp::jump::parse_for_target(&target.jump, target)?
        .into_iter()
        .map(|s| (s.host, s.port, s.user))
        .collect();
    let target_host = target.host.trim().trim_matches(['[', ']']);
    let port = target.port;
    let effective_host = hops
        .first()
        .map(|(h, _, _)| h.as_str())
        .unwrap_or(target_host);
    if s.settings.connection.bypasses(effective_host) {
        return Ok(None);
    }
    s.settings.connection.validate()?;
    let exe = std::env::current_exe()?;
    let exe = exe
        .to_str()
        .context(crate::i18n::text("msg.d6d940cd497eaa49"))?;
    command.env_remove("QZARTEC_PROXY_PASSWORD");
    command.env_remove("QZARTEC_PROXY_ROUTE");
    command.env_remove("QZARTEC_PROXY_HOPS");
    command.env_remove("QZARTEC_PROXY_TARGET");
    let payload = StdioProxyPayload {
        route: s.settings.connection.clone(),
        password: s.passwords[0].as_str().to_owned(),
        hops,
        target: (target_host.to_owned(), port),
    };
    let encoded = Zeroizing::new(serde_json::to_vec(&payload)?);
    let payload_guard =
        SecretFileGuard::new(write_one_time_secret_file("qzartec-net-proxy", &encoded)?);
    let payload_path_str = payload_guard
        .path()
        .to_str()
        .context(crate::i18n::text("msg.d6d940cd497eaa49"))?;
    let option = format_network_proxy_command(exe, payload_path_str)?;
    let _ = payload_guard.disarm();
    Ok(Some(option))
}
pub fn run_from_args() -> Result<()> {
    own_stdio_process_tree()?;
    let (host, port, route, mut hops, password) = if let Some(payload_arg) =
        std::env::args_os().nth(2)
    {
        let raw = read_and_delete_one_time_secret_file(
            std::path::Path::new(&payload_arg),
            64 * 1024,
        )?;
        let payload: StdioProxyPayload = serde_json::from_slice(&raw)?;
        (
            payload.target.0,
            payload.target.1,
            payload.route,
            payload.hops,
            Zeroizing::new(payload.password),
        )
    } else {
        let (host, port): (String, u16) = serde_json::from_str(
            &std::env::var("QZARTEC_PROXY_TARGET")
                .context(crate::i18n::text("msg.da6d3f6b3ea6e32c"))?,
        )?;
        let route: Route = serde_json::from_str(
            &std::env::var("QZARTEC_PROXY_ROUTE")
                .context(crate::i18n::text("msg.a81e0cdef1f72f64"))?,
        )?;
        let hops: Vec<(String, u16, String)> = serde_json::from_str(
            &std::env::var("QZARTEC_PROXY_HOPS").unwrap_or_else(|_| "[]".into()),
        )?;
        let password = Zeroizing::new(std::env::var("QZARTEC_PROXY_PASSWORD").unwrap_or_default());
        std::env::remove_var("QZARTEC_PROXY_PASSWORD");
        std::env::remove_var("QZARTEC_PROXY_ROUTE");
        (host, port, route, hops, password)
    };
    let host = host.trim().trim_matches(['[', ']']).to_owned();
    ensure!(hops.len() <= 8, crate::i18n::text("msg.55b941e230c22682"));
    if let Some((gateway, gateway_port, user)) = hops.pop() {
        let destination = format_ssh_destination(&host, port);
        let executable = std::env::current_exe()?;
        let executable = executable
            .to_str()
            .context(crate::i18n::text("msg.d6d940cd497eaa49"))?;
        let next_payload = StdioProxyPayload {
            route,
            password: password.as_str().to_owned(),
            hops,
            target: (gateway.trim().trim_matches(['[', ']']).to_owned(), gateway_port),
        };
        let encoded = Zeroizing::new(serde_json::to_vec(&next_payload)?);
        let next_guard =
            SecretFileGuard::new(write_one_time_secret_file("qzartec-net-proxy", &encoded)?);
        let next_file_str = next_guard
            .path()
            .to_str()
            .context(crate::i18n::text("msg.d6d940cd497eaa49"))?;
        let mut command = std::process::Command::new("ssh");
        command
            .args([
                "-W",
                &destination,
                "-p",
                &gateway_port.to_string(),
                "-l",
                &user,
                "-o",
                "ProxyUseFdpass=no",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
                "-o",
                "TCPKeepAlive=yes",
                "-o",
            ])
            .arg(format_network_proxy_command(executable, next_file_str)?)
            .arg("-o")
            .arg(format!("HostName={gateway}"))
            .arg("--")
            .arg(&gateway)
            .env_remove("QZARTEC_PROXY_PASSWORD")
            .env_remove("QZARTEC_PROXY_ROUTE")
            .env_remove("QZARTEC_PROXY_HOPS")
            .env_remove("QZARTEC_PROXY_TARGET");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        let status = crate::process_tree::run_stdio_child(command);
        drop(next_guard);
        return status;
    }
    relay_stdio(connect_route(
        &route,
        &password,
        &host,
        port,
        Duration::from_secs(10),
    )?)
}
pub(crate) fn relay_stdio(mut socket: TcpStream) -> Result<()> {
    let _ = crate::sftp::enable_tcp_keepalive(&socket, crate::session::DEFAULT_KEEPALIVE_SECONDS);
    socket.set_read_timeout(Some(Duration::from_millis(200)))?;
    let mut upstream = socket.try_clone()?;
    let stdin_eof = std::sync::Arc::new(std::sync::Mutex::new(None::<std::time::Instant>));
    let stdin_eof_bg = std::sync::Arc::clone(&stdin_eof);
    let stdin_worker = std::thread::Builder::new()
        .name("proxy-stdin".into())
        .spawn(move || {
            let _ = std::io::copy(&mut std::io::stdin().lock(), &mut upstream);
            let _ = upstream.shutdown(std::net::Shutdown::Write);
            if let Ok(mut slot) = stdin_eof_bg.lock() {
                *slot = Some(std::time::Instant::now());
            }
        })?;
    let mut out = std::io::stdout().lock();
    let mut bytes = [0; 32768];
    let result = loop {
        match socket.read(&mut bytes) {
            Ok(0) => break Ok(()),
            Ok(n) => {
                out.write_all(&bytes[..n])?;
                out.flush()?;
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                let eof_expired = stdin_eof
                    .lock()
                    .ok()
                    .and_then(|slot| *slot)
                    .is_some_and(|at| at.elapsed() >= Duration::from_millis(1500));
                if eof_expired {
                    break Ok(());
                }
                continue;
            }
            Err(e) => break Err(e.into()),
        }
    };
    let _ = socket.shutdown(std::net::Shutdown::Both);
    drop(stdin_worker);
    result
}

pub fn own_stdio_process_tree() -> Result<()> {
    #[cfg(all(windows, not(test)))]
    {
        let tree = crate::process_tree::ProcessTree::attach_pid(std::process::id())?;
        std::mem::forget(tree);
    }
    Ok(())
}




