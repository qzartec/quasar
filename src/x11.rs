use anyhow::{ensure, Context, Result};
use eframe::egui;
use portable_pty::CommandBuilder;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const FILE: &str = "x11.json";

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccessMode {
    #[default]
    OnDemand,
    Full,
    Disabled,
}

impl AccessMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::OnDemand => crate::i18n::text("msg.6bf2805908906eed"),
            Self::Full => crate::i18n::text("msg.55a110b030c7fa74"),
            Self::Disabled => crate::i18n::text("msg.fdf97c0d0fb9dbea"),
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Options {
    manual: bool,
    display: String,
    authority: PathBuf,
    autostart: bool,
    offset: u16,
    dpi: Option<u16>,
    access: AccessMode,
}

impl Options {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.offset <= 999,
            crate::i18n::text("msg.0218ffb4efe734e4")
        );
        ensure!(
            self.dpi.is_none_or(|dpi| (50..=600).contains(&dpi)),
            crate::i18n::text("msg.e58007cff32b1f17")
        );
        if !self.manual {
            return Ok(());
        }
        let (host, number) = self
            .display
            .rsplit_once(':')
            .context(crate::i18n::text("msg.cb8ef1653203289d"))?;
        let (display, screen) = number.split_once('.').unwrap_or((number, "0"));
        let numeric = |value: &str| {
            !value.is_empty()
                && value.bytes().all(|byte| byte.is_ascii_digit())
                && value.parse::<u16>().is_ok()
        };
        ensure!(
            host.bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".-_:/[]".contains(&byte))
                && numeric(display)
                && numeric(screen),
            crate::i18n::text("msg.8a6b05a55a7eb707")
        );
        ensure!(
            self.authority.as_os_str().is_empty() || self.authority.is_absolute(),
            crate::i18n::text("msg.03d343a83c1b04e4")
        );
        Ok(())
    }
}

fn apply_display_options(command: &mut CommandBuilder) -> Result<()> {
    let options: Options = crate::storage::load(FILE)?;
    options.validate()?;
    if options.manual {
        command.env("DISPLAY", &options.display);
        if !options.authority.as_os_str().is_empty() {
            ensure!(
                options.authority.is_file(),
                crate::tr_format!("msg.da0fff0286bdf532", options.authority.display())
            );
            command.env("XAUTHORITY", &options.authority);
        }
    } else {
        ensure!(
            std::env::var_os("DISPLAY").is_some_and(|display| !display.is_empty()),
            crate::i18n::text("msg.a2df193a8b567c1f")
        );
    }
    Ok(())
}

#[derive(Default)]
pub struct Settings {
    pub visible: bool,
    saved: Option<Options>,
    draft: Options,
    message: String,
    error: String,
    #[cfg(any(target_os = "linux", windows))]
    nested: crate::x11_nested::Manager,
    #[cfg(any(target_os = "linux", windows))]
    xdmcp: crate::x11_nested::Manager,
    #[cfg(any(target_os = "linux", windows))]
    xdmcp_host: String,
    #[cfg(any(target_os = "linux", windows))]
    xdmcp_port: u16,
}

impl Settings {
    pub fn new() -> Self {
        let mut settings = Self::default();
        #[cfg(any(target_os = "linux", windows))]
        {
            settings.xdmcp_port = 177;
            if let Ok(options) = crate::storage::load::<Options>(FILE) {
                if options.autostart && options.validate().is_ok() {
                    settings
                        .nested
                        .start(options.offset, options.dpi, options.access);
                }
            }
        }
        settings
    }

    pub fn poll(&mut self) {
        #[cfg(any(target_os = "linux", windows))]
        {
            self.nested.poll();
            self.xdmcp.poll();
        }
    }

    pub fn starting(&self) -> bool {
        #[cfg(any(target_os = "linux", windows))]
        {
            self.nested.starting()
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            false
        }
    }

    pub fn apply(&self, command: &mut CommandBuilder) -> Result<()> {
        #[cfg(any(target_os = "linux", windows))]
        if let Some((display, authority)) = self.nested.endpoint()? {
            command.env("DISPLAY", display);
            command.env("XAUTHORITY", authority);
            return Ok(());
        }
        apply_display_options(command)
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.visible {
            self.saved = None;
            return;
        }
        if self.saved.is_none() {
            self.error.clear();
            self.message.clear();
            self.draft = crate::storage::load(FILE).unwrap_or_else(|error| {
                self.error = format!("{error:#}");
                Options::default()
            });
            self.saved = Some(self.draft.clone());
        }
        let mut open = true;
        crate::ui_dialogs::Window::new("msg.48a0421893e031cb")
            .open(&mut open)
            .default_width(480.0)
            .show(ctx, |ui| {
                ui.label(crate::i18n::text("msg.0713c5a59e774b37"));
                ui.radio_value(
                    &mut self.draft.manual,
                    false,
                    crate::i18n::text("msg.9da27262d08adbba"),
                );
                ui.radio_value(
                    &mut self.draft.manual,
                    true,
                    crate::i18n::text("msg.2da5dca1798f5863"),
                );
                if self.draft.manual {
                    crate::ui_widgets::pasteable_singleline_with_id(
                        ui,
                        ui.next_auto_id(),
                        egui::TextEdit::singleline(&mut self.draft.display)
                            .hint_text(crate::i18n::text("msg.c3853de3c4c25406")),
                    );
                    let mut path = self.draft.authority.to_string_lossy().into_owned();
                    if crate::ui_widgets::pasteable_singleline_with_id(
                        ui,
                        ui.next_auto_id(),
                        egui::TextEdit::singleline(&mut path)
                            .hint_text(crate::i18n::text("msg.c6469888ed63734d"))
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                    {
                        self.draft.authority = path.into();
                    }
                } else if let Some(display) =
                    std::env::var_os("DISPLAY").filter(|display| !display.is_empty())
                {
                    ui.monospace(display.to_string_lossy().into_owned());
                } else {
                    ui.small(crate::i18n::text("msg.538effe6ee91cd56"));
                }
                ui.small(crate::i18n::text("msg.7d3f04a92dc52257"));
                #[cfg(any(target_os = "linux", windows))]
                {
                    ui.separator();
                    let name = crate::x11_nested::SERVER_NAME;
                    ui.label(crate::tr_format!("msg.d1e85bf1a0842cdf", name = name));
                    ui.checkbox(
                        &mut self.draft.autostart,
                        crate::i18n::text("msg.fcfa0a582d1d8cd9"),
                    );
                    ui.horizontal_wrapped(|ui| {
                        let mut fixed = self.draft.dpi.is_some();
                        if ui
                            .checkbox(&mut fixed, crate::i18n::text("msg.c6b2185ca1faa864"))
                            .changed()
                        {
                            self.draft.dpi = fixed.then_some(96);
                        }
                        if let Some(dpi) = &mut self.draft.dpi {
                            ui.add(egui::DragValue::new(dpi).range(50..=600).suffix(" DPI"));
                        }
                    });
                    ui.label(crate::i18n::text("msg.5009ec9cb21ec10d"));
                    ui.horizontal_wrapped(|ui| {
                        for mode in [AccessMode::OnDemand, AccessMode::Full, AccessMode::Disabled] {
                            ui.radio_value(&mut self.draft.access, mode, mode.label());
                        }
                    });
                    match self.draft.access {
                        AccessMode::OnDemand => ui.small(crate::i18n::text("msg.683e5b8c38d0bfc8")),
                        AccessMode::Full => ui.small(crate::i18n::text("msg.9d4063a278b1fc39")),
                        AccessMode::Disabled => ui.small(crate::i18n::text("msg.642842b2b88e616d")),
                    };
                    ui.horizontal_wrapped(|ui| {
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.fff7ba7364b75687"),
                        );
                        ui.add(egui::DragValue::new(&mut self.draft.offset).range(0..=999));
                        if ui
                            .add_enabled(
                                !self.nested.busy() && !self.xdmcp.starting(),
                                egui::Button::new(crate::i18n::text("msg.c9d2fdd1623cb855")),
                            )
                            .clicked()
                        {
                            self.nested.start(
                                self.draft.offset.min(999),
                                self.draft.dpi.map(|dpi| dpi.clamp(50, 600)),
                                self.draft.access,
                            );
                        }
                        let stop = if self.nested.starting() {
                            crate::i18n::text("msg.b37fe0616b6413ee")
                        } else {
                            crate::i18n::text("msg.3396400da0c46e24")
                        };
                        if ui
                            .add_enabled(self.nested.can_stop(), egui::Button::new(stop))
                            .clicked()
                        {
                            self.nested.stop();
                        }
                    });
                    ui.small(crate::tr_format!("msg.f66e77cd44ca9549", name = name));
                    #[cfg(windows)]
                    ui.small(crate::i18n::text("msg.9741f8f1f9471e01"));
                    if !self.nested.message.is_empty() {
                        ui.label(&self.nested.message);
                    }
                    crate::ui_widgets::error_notification(ui, &self.nested.error);
                    ui.collapsing(crate::i18n::text("msg.981afff704d6ef16"), |ui| {
                        ui.add_enabled_ui(!self.xdmcp.busy() && !self.nested.starting(), |ui| {
                            ui.horizontal_wrapped(|ui| {
                                crate::ui_widgets::pasteable_singleline_with_id(
                                    ui,
                                    ui.next_auto_id(),
                                    egui::TextEdit::singleline(&mut self.xdmcp_host)
                                        .hint_text(crate::i18n::text("msg.66ac00f843844469"))
                                        .char_limit(253),
                                );
                                crate::ui_widgets::field_label(
                                    ui,
                                    crate::i18n::text("msg.c79af2046d5e8202"),
                                );
                                ui.add(egui::DragValue::new(&mut self.xdmcp_port).range(1..=65535));
                            });
                            let host = self.xdmcp_host.trim();
                            if ui
                                .add_enabled(
                                    !host.is_empty(),
                                    egui::Button::new(crate::i18n::text("msg.c0355e9d8f0b65a6")),
                                )
                                .clicked()
                            {
                                if host.parse::<std::net::Ipv6Addr>().is_ok()
                                    || (!host.starts_with('-')
                                        && host.bytes().all(|byte| {
                                            byte.is_ascii_alphanumeric() || b".-_".contains(&byte)
                                        }))
                                {
                                    if let Err(error) =
                                        crate::network_proxy::require_direct_transport(
                                            host, "XDMCP",
                                        )
                                    {
                                        self.xdmcp.error = error.to_string();
                                    } else {
                                        self.xdmcp.start_xdmcp(
                                            self.draft.offset.min(999),
                                            self.draft.dpi.map(|dpi| dpi.clamp(50, 600)),
                                            crate::x11_nested::Query {
                                                host: host.to_owned(),
                                                port: self.xdmcp_port,
                                            },
                                        );
                                    }
                                } else {
                                    self.xdmcp.error =
                                        crate::i18n::text("msg.876c7f7402099ccf").into();
                                }
                            }
                        });
                        let stop = if self.xdmcp.starting() {
                            crate::i18n::text("msg.61e518763424a89e")
                        } else {
                            crate::i18n::text("msg.98d8df674ec929a4")
                        };
                        if ui
                            .add_enabled(self.xdmcp.can_stop(), egui::Button::new(stop))
                            .clicked()
                        {
                            self.xdmcp.stop();
                        }
                        ui.small(crate::i18n::text("msg.d168646225401752"));
                        if !self.xdmcp.message.is_empty() {
                            ui.label(&self.xdmcp.message);
                        }
                        crate::ui_widgets::error_notification(ui, &self.xdmcp.error);
                    });
                }
                let dirty = self.saved.as_ref() != Some(&self.draft);
                if crate::ui_widgets::save_button(
                    ui,
                    crate::i18n::text("msg.b4d30cae52894cf0"),
                    dirty || !self.error.is_empty(),
                ) {
                    self.message.clear();
                    self.error.clear();
                    match self
                        .draft
                        .validate()
                        .and_then(|()| crate::storage::save(FILE, &self.draft))
                    {
                        Ok(()) => {
                            self.saved = Some(self.draft.clone());
                            self.message = crate::i18n::text("msg.30a85c36cf53ef37").into();
                        }
                        Err(error) => self.error = format!("{error:#}"),
                    }
                }
                if !self.message.is_empty() {
                    ui.label(&self.message);
                }
                crate::ui_widgets::error_notification(ui, &self.error);
            });
        self.visible = open;
    }
}


