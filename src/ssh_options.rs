use serde::{Deserialize, Serialize};



#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Client {
    #[default]
    Automatic,
    OpenSsh,
    InteractiveFirst,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Browser {
    #[default]
    Sftp,
    Scp,
    Disabled,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Highlight {
    #[default]
    Inherit,
    Plain,
    Standard,
    Custom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ConnectMethod {
    #[default]
    Auto,
    Direct,
    DirectIpv4,
    BypassVpn,
    SystemProxy,
    DirectCompat,
    OpenSsh,
    OpenSshBypassVpn,
}

impl ConnectMethod {
    pub const ALL: [Self; 8] = [
        Self::Auto,
        Self::Direct,
        Self::DirectIpv4,
        Self::BypassVpn,
        Self::SystemProxy,
        Self::DirectCompat,
        Self::OpenSsh,
        Self::OpenSshBypassVpn,
    ];

    pub fn is_auto(&self) -> bool {
        matches!(self, Self::Auto)
    }

    pub fn is_openssh(self) -> bool {
        matches!(self, Self::OpenSsh | Self::OpenSshBypassVpn)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => crate::i18n::text("msg.531d280ecbe738cb"),
            Self::Direct => crate::i18n::text("msg.a84cac774fc63e03"),
            Self::DirectIpv4 => crate::i18n::text("msg.2c75cdca96a72097"),
            Self::BypassVpn => crate::i18n::text("msg.49cd932bb3fafb9c"),
            Self::SystemProxy => crate::i18n::text("msg.d81bad253ecbe433"),
            Self::DirectCompat => crate::i18n::text("msg.d5283ce87ea66cea"),
            Self::OpenSsh => crate::i18n::text("msg.0301670a057d4063"),
            Self::OpenSshBypassVpn => crate::i18n::text("msg.49e568fbef62580a"),
        }
    }

    pub fn log_name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Direct => "Direct (default route)",
            Self::DirectIpv4 => "Direct (IPv4 only)",
            Self::BypassVpn => "Bypass VPN (physical NIC)",
            Self::SystemProxy => "System Proxy",
            Self::DirectCompat => "Compatibility mode (VPN/MTU)",
            Self::OpenSsh => "OpenSSH (system)",
            Self::OpenSshBypassVpn => "OpenSSH (bypass VPN)",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub client: Client,
    #[serde(default, skip_serializing_if = "ConnectMethod::is_auto")]
    pub connect_method: ConnectMethod,
    pub browser: Browser,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser_port: Option<u16>,
    pub follow_directory: bool,
    pub plain_shell: bool,
    pub term: String,
    pub backspace_ctrl_h: bool,
    pub windows_path: bool,
    pub paste_delay_ms: u16,
    pub log_path: String,
    pub font_size: Option<u8>,
    pub bundled_font: bool,
    pub foreground: Option<[u8; 3]>,
    pub background: Option<[u8; 3]>,
    pub highlight: Highlight,
    pub keywords: String,
    pub line_input: bool,
    pub local_echo: bool,
    pub cr_before_lf: bool,
    pub lf_after_cr: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub block_alternate: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_history_clear: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_legacy_algorithms: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shell_only: bool,
}

pub const LEGACY_LIBSSH2_KEX: &[&str] = &[
    "diffie-hellman-group14-sha1",
    "diffie-hellman-group1-sha1",
];

pub const LEGACY_LIBSSH2_HOSTKEY: &[&str] = &["ssh-rsa", "ssh-dss"];

pub fn legacy_openssh_args() -> &'static [&'static str] {
    &[
        "-o",
        "KexAlgorithms=+diffie-hellman-group14-sha1,diffie-hellman-group1-sha1",
        "-o",
        "HostKeyAlgorithms=+ssh-rsa,ssh-dss",
        "-o",
        "PubkeyAcceptedAlgorithms=+ssh-rsa,ssh-dss",
    ]
}

impl Default for Options {
    fn default() -> Self {
        Self {
            client: Client::Automatic,
            connect_method: ConnectMethod::Auto,
            browser: Browser::Sftp,
            browser_port: None,
            follow_directory: true,
            plain_shell: false,
            term: "xterm-256color".into(),
            backspace_ctrl_h: false,
            windows_path: true,
            paste_delay_ms: 0,
            log_path: String::new(),
            font_size: None,
            bundled_font: false,
            foreground: None,
            background: None,
            highlight: Highlight::Inherit,
            keywords: String::new(),
            line_input: false,
            local_echo: false,
            cr_before_lf: false,
            lf_after_cr: false,
            block_alternate: false,
            allow_history_clear: false,
            allow_legacy_algorithms: false,
            shell_only: false,
        }
    }
}

impl Client {
    fn label(self) -> &'static str {
        match self {
            Self::Automatic => crate::i18n::text("msg.fd0560ebbf83d2d5"),
            Self::OpenSsh => "OpenSSH",
            Self::InteractiveFirst => crate::i18n::text("msg.593a3e15fe3f931e"),
        }
    }
}

impl Browser {
    fn label(self) -> &'static str {
        match self {
            Self::Sftp => "SFTP",
            Self::Scp => "SCP",
            Self::Disabled => crate::i18n::text("msg.46bb01d8ec67b806"),
        }
    }
}

impl Highlight {
    fn label(self) -> &'static str {
        crate::i18n::text(match self {
            Self::Inherit => "msg.fd0560ebbf83d2d5",
            Self::Plain => "msg.c2dd52210154aaf4",
            Self::Standard => "msg.84178102e6be4976",
            Self::Custom => "msg.9534db231cb896b5",
        })
    }
}

pub fn ssh_fields(ui: &mut eframe::egui::Ui, profile: &mut crate::session::Session) {
    use crate::{i18n::text, ui_widgets::{checkbox_enabled, connection_field}};
    use eframe::egui;
    ui.group(|ui| {
        ui.set_width(ui.available_width());
        ui.heading(text("msg.e13dd8ee3221939b"));
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut profile.x11, text("msg.16dfa86fd22ba303"));
            ui.checkbox(&mut profile.compression, text("msg.fe614d23615fe460"));
            ui.checkbox(&mut profile.gssapi, text("msg.29e9ee2c3f0d738e"))
                .on_hover_text(text("msg.9d11cde8ffc2d989"));
        });
        let terminal_is_openssh = profile.uses_openssh();
        let options = &mut profile.options;
        connection_field(ui, text("msg.ef2ac53c6054617e"), false, |ui| {
            egui::ComboBox::from_id_salt("ssh-client")
                .width(ui.available_width())
                .truncate()
                .selected_text(options.client.label())
                .show_ui(ui, |ui| {
                    for client in [Client::Automatic, Client::OpenSsh, Client::InteractiveFirst] {
                        ui.selectable_value(&mut options.client, client, client.label());
                    }
                });
        });
        connection_field(ui, text("msg.bd0e8f49c7cbfdcc"), false, |ui| {
            egui::ComboBox::from_id_salt("ssh-connect-method")
                .width(ui.available_width())
                .truncate()
                .selected_text(options.connect_method.label())
                .show_ui(ui, |ui| {
                    for method in ConnectMethod::ALL {
                        ui.selectable_value(&mut options.connect_method, method, method.label());
                    }
                })
                .response
                .on_hover_text(text("msg.d83f9917feb5e403"));
        });
        let confirm_legacy_id = egui::Id::unique("ssh-confirm-legacy-algorithms");
        let mut legacy_checked = options.allow_legacy_algorithms;
        if ui
            .checkbox(&mut legacy_checked, text("msg.709abb2868437438"))
            .changed()
        {
            if legacy_checked {
                ui.ctx().data_mut(|d| d.insert_temp(confirm_legacy_id, true));
            } else {
                options.allow_legacy_algorithms = false;
                ui.ctx().data_mut(|d| d.insert_temp(confirm_legacy_id, false));
            }
        }
        let show_legacy_confirm = ui
            .ctx()
            .data(|d| d.get_temp::<bool>(confirm_legacy_id).unwrap_or(false));
        if show_legacy_confirm {
            let mut open = true;
            let mut confirmed = false;
            let mut cancelled = false;
            crate::ui_dialogs::Window::new("msg.d5854b332e073650")
                .id(confirm_legacy_id)
                .owner(ui.ctx().viewport_id())
                .owner_modal(true)
                .default_width(440.0)
                .open(&mut open)
                .show(ui.ctx(), |ui| {
                    ui.label(text("msg.9dea9a8841acec0e"));
                    ui.add_space(8.0);
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        cancelled = ui.button(text("msg.8fbe9b75cbdfbfa6")).clicked();
                        confirmed =
                            crate::ui_widgets::primary_action(ui, text("msg.19fefc7780d79c0c"))
                                .clicked();
                    });
                });
            if confirmed {
                options.allow_legacy_algorithms = true;
                ui.ctx().data_mut(|d| d.insert_temp(confirm_legacy_id, false));
            } else if cancelled || !open {
                ui.ctx().data_mut(|d| d.insert_temp(confirm_legacy_id, false));
            }
        }
        checkbox_enabled(ui,
            !terminal_is_openssh,
            &mut options.plain_shell,
            text("msg.9151de20eed5315f"),
        )
        .on_hover_text(text("msg.4d3b345983a637b4"));
        connection_field(ui, text("msg.6b8c42ea15a9d393"), false, |ui| {
            crate::ui_widgets::pasteable_multiline_with_id(
                ui,
                ui.next_auto_id(),
                egui::TextEdit::multiline(&mut profile.remote_command)
                    .desired_width(f32::INFINITY)
                    .desired_rows(2)
                    .char_limit(8192),
            );
        });
        let executes_command = !profile.remote_command.trim().is_empty();
        checkbox_enabled(ui,
            executes_command && !profile.keep_remote_shell,
            &mut profile.remote_command_pty,
            text("msg.bbf26ed201c09749"),
        );
        checkbox_enabled(ui,
            executes_command,
            &mut profile.keep_remote_shell,
            text("msg.dde4beaa38c37d76"),
        );
        connection_field(ui, text("msg.407a924e0c41d128"), false, |ui| {
            egui::ComboBox::from_id_salt("ssh-browser")
                .width(ui.available_width())
                .truncate()
                .selected_text(options.browser.label())
                .show_ui(ui, |ui| {
                    for browser in [Browser::Sftp, Browser::Scp, Browser::Disabled] {
                        ui.selectable_value(&mut options.browser, browser, browser.label());
                    }
                });
        });
        let browser_enabled = options.sftp_browser_enabled();
        let mut use_ssh_port = options.browser_port.is_none();
        if checkbox_enabled(ui,
            browser_enabled,
            &mut use_ssh_port,
            text("msg.5b830548bd406c1d"),
        ).changed() {
            options.browser_port = if use_ssh_port { None } else { Some(22) };
        }
        connection_field(ui, text("msg.a5b6dc4d53f1b108"), false, |ui| {
            let mut port = options.browser_port.unwrap_or(profile.port);
            if browser_enabled && !use_ssh_port {
                if ui.add(egui::DragValue::new(&mut port).range(1..=65535)).changed() {
                    options.browser_port = Some(port);
                }
            } else {
                ui.add_enabled(false, egui::Button::new(port.to_string()).sense(egui::Sense::hover()));
            }
        });
    });
}

pub fn browser_behavior(ui: &mut eframe::egui::Ui, profile: &mut crate::session::Session) {
    use crate::{i18n::text, ui_widgets::checkbox_enabled};
    let browser_enabled = profile.options.sftp_browser_enabled();
    checkbox_enabled(ui,
        browser_enabled,
        &mut profile.options.follow_directory,
        text("msg.6931cd0fe131c1c3"),
    )
    .on_hover_text(text("msg.78a7544abb0e1b82"));
    checkbox_enabled(ui,
        browser_enabled,
        &mut profile.open_file_manager,
        text("msg.02139abba863b6f8"),
    );
}

pub fn terminal_fields(ui: &mut eframe::egui::Ui, options: &mut Options) -> bool {
    use crate::{i18n::text, ui_widgets::connection_field};
    use eframe::egui;
    let mut pick_log = false;
    ui.group(|ui| {
        ui.set_width(ui.available_width());
        ui.heading(text("msg.44f92c34268b3f0d"));
        connection_field(ui, text("msg.28b214efcb72ed64"), false, |ui| {
            crate::ui_widgets::pasteable_singleline_with_id(
                ui,
                ui.next_auto_id(),
                egui::TextEdit::singleline(&mut options.term)
                    .desired_width(f32::INFINITY)
                    .char_limit(64),
            );
        });
        ui.checkbox(&mut options.backspace_ctrl_h, text("msg.7412bf7d85119884"));
        #[cfg(windows)]
        ui.checkbox(&mut options.windows_path, text("msg.b0347230a618501d"))
            .on_hover_text(text("msg.f519c9225b5f1c5b"));
        connection_field(ui, text("msg.453b83b13c21f95a"), false, |ui| {
            ui.add(egui::DragValue::new(&mut options.paste_delay_ms).range(0..=1000))
                .on_hover_text(text("msg.d1549d99eba0e9e0"));
        });
        connection_field(ui, text("msg.2c538d9a904e8816"), false, |ui| {
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let width = (ui.available_width()
                    - crate::ui_widgets::CONTROL
                    - ui.spacing().item_spacing.x
                    - 8.0)
                    .max(24.0);
                crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::singleline(&mut options.log_path)
                        .desired_width(width)
                        .char_limit(2048),
                )
                .on_hover_text(text("msg.910213c7f31f9145"));
                pick_log = crate::ui_widgets::icon_button(
                    ui,
                    crate::ui_widgets::Icon::Folder,
                    text("msg.db143e557c168541"),
                    false,
                    true,
                )
                .clicked();
            });
        });
        egui::CollapsingHeader::new(text("msg.9eade6e36d2b40c3"))
            .id_salt("ssh-profile-font")
            .show(ui, |ui| {
                ui.checkbox(&mut options.bundled_font, text("msg.d0070b0f1d809ab4"));
                connection_field(ui, text("msg.c252704645cd6771"), false, |ui| {
                    let mut custom = options.font_size.is_some();
                    if ui
                        .checkbox(&mut custom, text("msg.a84d3a06b86ae23c"))
                        .changed()
                    {
                        options.font_size = custom.then_some(15);
                    }
                    if let Some(size) = &mut options.font_size {
                        ui.add(egui::DragValue::new(size).range(12..=26));
                    }
                });
            });
        egui::CollapsingHeader::new(text("msg.0ad9c19be54677a3"))
            .id_salt("ssh-profile-colors")
            .show(ui, |ui| {
                let colors = crate::theme::active_colors(ui.ctx());
                for (key, selected, inherited) in [
                    (
                        "msg.7e0e6965e8be434b",
                        &mut options.foreground,
                        colors.foreground,
                    ),
                    (
                        "msg.87763f1ed60cbd01",
                        &mut options.background,
                        colors.background,
                    ),
                ] {
                    connection_field(ui, text(key), false, |ui| {
                        let mut custom = selected.is_some();
                        if ui
                            .checkbox(&mut custom, text("msg.a84d3a06b86ae23c"))
                            .changed()
                        {
                            *selected = custom.then_some(inherited);
                        }
                        if let Some(rgb) = selected {
                            ui.color_edit_button_srgb(rgb);
                        }
                    });
                }
            });
        connection_field(ui, text("msg.9a9c83c5b3b9e4c0"), false, |ui| {
            egui::ComboBox::from_id_salt("ssh-highlighting")
                .width(ui.available_width())
                .truncate()
                .selected_text(options.highlight.label())
                .show_ui(ui, |ui| {
                    for mode in [
                        Highlight::Inherit,
                        Highlight::Plain,
                        Highlight::Standard,
                        Highlight::Custom,
                    ] {
                        ui.selectable_value(&mut options.highlight, mode, mode.label());
                    }
                });
        });
        if options.highlight == Highlight::Custom {
            connection_field(ui, text("msg.2dec714730db13e3"), false, |ui| {
                crate::ui_widgets::pasteable_multiline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::multiline(&mut options.keywords)
                        .desired_width(f32::INFINITY)
                        .desired_rows(2)
                        .char_limit(4096),
                );
            });
        }
        egui::CollapsingHeader::new(text("msg.044b1c309f9d5f45"))
            .id_salt("ssh-terminal-expert")
            .show(ui, |ui| {
                ui.checkbox(&mut options.line_input, text("msg.5cfa9824ac9a37ff"));
                ui.checkbox(&mut options.local_echo, text("msg.e2b655e6578325ac"));
                ui.checkbox(&mut options.cr_before_lf, text("msg.94a0d2480c0998fd"));
                ui.checkbox(&mut options.lf_after_cr, text("msg.ea09f0e04520b4e5"));
                ui.checkbox(&mut options.block_alternate, text("msg.2b2c2adfd05d8061"));
                ui.checkbox(
                    &mut options.allow_history_clear,
                    text("msg.40ed4e8b4b92b2b9"),
                );
            });
        if let Err(error) = options.validate() {
            crate::ui_widgets::error_notification(ui, &error.to_string());
        }
    });
    pick_log
}

impl Options {
    pub fn sftp_browser_enabled(&self) -> bool {
        !self.shell_only && self.browser != Browser::Disabled
    }

    #[allow(dead_code)]
    pub fn disables_aux_channels(&self) -> bool {
        self.shell_only
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.browser_port != Some(0),
            crate::i18n::text("msg.2af34bb75ec9e63f")
        );
        anyhow::ensure!(
            (1..=64).contains(&self.term.len())
                && self
                    .term
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+._-".contains(&b)),
            crate::i18n::text("msg.cbd5f9c5f8d26efd"),
        );
        anyhow::ensure!(
            self.log_path.is_empty()
                || (std::path::Path::new(&self.log_path).is_absolute()
                    && !self.log_path.chars().any(char::is_control)),
            crate::i18n::text("msg.33af038ad30539fd"),
        );
        Ok(())
    }
}


