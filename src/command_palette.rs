use crate::{i18n, navigation_menu::Setting, open_window, ui_dialogs, App};
use eframe::egui::{self, Context, Event, Id, Key, KeyboardShortcut, Modifiers};

pub(crate) const TITLE: &str = "msg.0b189ba2c1aadc6f";
pub(crate) const SHORTCUT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::CTRL.plus(Modifiers::SHIFT), Key::P);
const SEARCH: &str = "msg.13f3829670eb6f3e";
const NO_RESULTS: &str = "msg.124df94ceb1853d9";

pub(crate) fn take_shortcut(ctx: &Context) -> bool {
    ctx.viewport_id() == egui::ViewportId::ROOT
        && ctx.input_mut(|input| {
            if !input.raw.focused {
                return false;
            }
            let mut open = false;
            input.events.retain(|event| {
                if let Event::Key {
                    key,
                    physical_key,
                    modifiers,
                    pressed,
                    repeat,
                } = event
                {
                    if (*key == SHORTCUT.logical_key || *physical_key == Some(SHORTCUT.logical_key))
                        && modifiers.ctrl
                        && modifiers.shift
                        && !modifiers.alt
                        && !modifiers.mac_cmd
                    {
                        open |= *pressed && !*repeat;
                        return false;
                    }
                }
                true
            });
            open
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Terminal,
    Ssh,
    Ftp,
    Smb,
    Nfs,
    S3,
    Rdp,
    Vnc,
    WinRm,
    Serial,
    Explorer,
    Files,
    Macros,
    Scheduler,
    Calculator,
    Editor,
    Images,
    Wake,
    Sockets,
    Scanner,
    Topology,
    Ping,
    Trace,
    TraceMap,
    Catalog,
    Shared,
    Workspace,
    Setting(Setting),
}

impl Command {
    fn label(self) -> &'static str {
        i18n::text(match self {
            Self::Terminal => "msg.8927965126ebb27d",
            Self::Ssh => "msg.01c4d3c21642b217",
            Self::Ftp => "msg.723f1c9ddeaf4943",
            Self::Smb => "msg.f54ab2de595965ca",
            Self::Nfs => "msg.faac003e19c039cd",
            Self::S3 => "msg.84d31b11511895f8",
            Self::Rdp => "msg.381e4b6890ae5f48",
            Self::Vnc => "msg.e41a2b6503b00fb4",
            Self::WinRm => "msg.a84920d37bc8ffb1",
            Self::Serial => "msg.30354bcbc9c870bc",
            Self::Explorer => "msg.f5490274fdd0011d",
            Self::Files => "msg.39f4cacf5bc9a21c",
            Self::Macros => "msg.29ae685bab4346fe",
            Self::Scheduler => "msg.6e327a2e148c0053",
            Self::Calculator => "msg.4dd4c346d55b7200",
            Self::Editor => "msg.7ae4f502fdcd7830",
            Self::Images => "msg.0a6258a5f30f27c8",
            Self::Wake => "msg.7b7b66bbe4d80741",
            Self::Sockets => "msg.74160c38485f6064",
            Self::Scanner => "msg.e50df7e7e82f7aed",
            Self::Topology => "msg.ad8b443d19becb9a",
            Self::Ping => "msg.9d004da911864132",
            Self::Trace => "msg.5e472e4e9f363779",
            Self::TraceMap => "msg.c46aa4cf35cbe90f",
            Self::Catalog => "msg.c368a97ef7bc28be",
            Self::Shared => "msg.622133ff481762cf",
            Self::Workspace => "msg.4bcb2b9785b87cd1",
            Self::Setting(item) => item.key(),
        })
    }
}

const COMMANDS: &[Command] = &[
    Command::Terminal,
    Command::Ssh,
    Command::Ftp,
    Command::Smb,
    Command::Nfs,
    Command::S3,
    Command::Rdp,
    Command::Vnc,
    Command::WinRm,
    Command::Serial,
    Command::Explorer,
    Command::Files,
    Command::Macros,
    Command::Scheduler,
    Command::Calculator,
    Command::Editor,
    Command::Images,
    Command::Wake,
    Command::Sockets,
    Command::Scanner,
    Command::Topology,
    Command::Ping,
    Command::Trace,
    Command::TraceMap,
    Command::Catalog,
    Command::Shared,
    Command::Workspace,
    Command::Setting(Setting::Appearance),
    Command::Setting(Setting::Vault),
    Command::Setting(Setting::Keys),
    Command::Setting(Setting::Agent),
    Command::Setting(Setting::Proxy),
    Command::Setting(Setting::Storage),
    Command::Setting(Setting::Links),
    Command::Setting(Setting::X11),
    Command::Setting(Setting::Ai),
    Command::Setting(Setting::Log),
    Command::Setting(Setting::CheckUpdates),
];

#[derive(Default)]
pub(crate) struct Palette {
    open: bool,
    initial_focus: bool,
    previous_focus: Option<Id>,
    query: String,
    selected: usize,
}

impl Palette {
    

    

    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    pub(crate) fn open(&mut self, ctx: &Context) {
        if self.open {
            ui_dialogs::Window::new(TITLE).focus_existing(ctx);
        } else {
            *self = Self {
                open: true,
                initial_focus: true,
                previous_focus: ctx.memory(|memory| memory.focused()),
                ..Self::default()
            };
        }
    }

    fn reset(&mut self, ctx: &Context) {
        if let Some(id) = self.previous_focus {
            ctx.memory_mut(|memory| memory.request_focus(id));
        }
        *self = Self::default();
    }

    fn show(&mut self, ctx: &Context, commands: &[Command]) -> Option<Command> {
        let mut open = self.open;
        let command = ui_dialogs::Window::new(TITLE)
            .default_size([490., 370.])
            .body_scroll(false)
            .open(&mut open)
            .show(ctx, |ui| self.contents(ui, commands))
            .and_then(|response| response.inner)
            .flatten();
        self.open &= open;
        if !self.open || command.is_some() {
            self.reset(ctx);
        }
        command
    }

    fn contents(&mut self, ui: &mut egui::Ui, commands: &[Command]) -> Option<Command> {
        let (confirm, prev, next, cancel) = ui.input_mut(|input| {
            input
                .events
                .retain(|event| !matches!(event, Event::Paste(_)));
            (
                input.consume_key(Modifiers::NONE, Key::Enter),
                input.consume_key(Modifiers::NONE, Key::ArrowUp),
                input.consume_key(Modifiers::NONE, Key::ArrowDown),
                input.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if cancel {
            self.open = false;
            return None;
        }
        let tip = i18n::text(SEARCH);
        let search = ui
            .add(
                egui::TextEdit::singleline(&mut self.query)
                    .id_salt("command-palette-search")
                    .hint_text(tip)
                    .desired_width(f32::INFINITY),
            )
            .on_hover_text(tip);
        if std::mem::take(&mut self.initial_focus) {
            search.request_focus();
        }
        if search.changed() {
            self.selected = 0;
        }
        let matches = matching(commands, &self.query);
        if matches.is_empty() {
            ui.label(i18n::text(NO_RESULTS));
            return None;
        }
        let last = matches.len() - 1;
        self.selected = self.selected.min(last);
        if prev {
            self.selected = self.selected.saturating_sub(1);
        }
        if next {
            self.selected = (self.selected + 1).min(last);
        }
        let mut choice = confirm.then_some(matches[self.selected]);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .max_height(ui.available_height().max(1.))
            .show(ui, |ui| {
                for (index, command) in matches.into_iter().enumerate() {
                    let selected = index == self.selected;
                    let row = crate::ui_widgets::tree_menu_item_selected(
                        ui,
                        command.label(),
                        true,
                        selected,
                    );
                    if selected && (prev || next || search.changed()) {
                        row.scroll_to_me(Some(egui::Align::Center));
                    }
                    if row.clicked() {
                        choice = Some(command);
                    }
                }
            });
        choice
    }
}



fn matching(commands: &[Command], query: &str) -> Vec<Command> {
    let filter = query.to_lowercase();
    commands
        .iter()
        .copied()
        .filter(|command| {
            let label = command.label().to_lowercase();
            filter.split_whitespace().all(|term| label.contains(term))
        })
        .collect()
}

impl App {
    pub(super) fn show_command_palette(&mut self, ctx: &Context) {
        if !self.command_palette.is_open() {
            return;
        }
        if self.confirm_application_exit || ui_dialogs::modal_is_open(ctx) {
            self.command_palette.reset(ctx);
            return;
        }
        let commands: Vec<_> = COMMANDS
            .iter()
            .copied()
            .filter(|command| self.command_is_available(*command))
            .collect();
        if let Some(command) = self.command_palette.show(ctx, &commands) {
            self.run_command(ctx, command);
        }
    }

    fn command_is_available(&self, command: Command) -> bool {
        match command {
            Command::Explorer => self.ssh_explorer_available(),
            Command::Smb => self
                .network_shares
                .can_open(crate::network_shares::Protocol::Smb),
            Command::Nfs => self.network_shares.can_open_nfs(),
            _ => true,
        }
    }

    fn run_command(&mut self, ctx: &Context, command: Command) {
        use Command::*;
        let (visible, window) = match command {
            Terminal => return self.open(None),
            Ssh => return self.new_session(),
            Ftp => (
                &mut self.ftp.visible,
                ui_dialogs::Window::new("msg.a4303f9e40ad0869")
                    .id(Id::new("file-connection-editor")),
            ),
            Smb | Nfs => {
                use crate::network_shares::Protocol;
                self.network_shares.open(if command == Smb {
                    Protocol::Smb
                } else {
                    Protocol::Nfs
                });
                return crate::network_shares::Manager::focus_form(ctx);
            }
            S3 => (
                &mut self.s3.visible,
                ui_dialogs::Window::new("msg.1b651a3d59685c51"),
            ),
            Rdp => return self.rdp.open_connection_form(ctx),
            Vnc => {
                self.vnc.show_connection_form();
                return crate::vnc::Manager::focus_window(ctx);
            }
            WinRm => (
                &mut self.winrm.open,
                ui_dialogs::Window::new("msg.a84920d37bc8ffb1").id(Id::new("winrm-connect")),
            ),
            Serial => (
                &mut self.ports.visible,
                ui_dialogs::Window::new("msg.6f0720f9f58bc9f2"),
            ),
            Explorer => {
                self.set_ssh_explorer_visible(true);
                return;
            }
            Files => return self.open_file_manager(ctx),
            Macros => return self.macros.open_editor(ctx),
            Scheduler => (
                &mut self.scheduler.visible,
                ui_dialogs::Window::new("msg.0fa1b7cf60e1047d"),
            ),
            Calculator => (
                &mut self.calculator.visible,
                ui_dialogs::Window::new("msg.4dd4c346d55b7200"),
            ),
            Editor => {
                let id = self.editor.window_id();
                (
                    &mut self.editor.visible,
                    ui_dialogs::Window::new("msg.7ae4f502fdcd7830").id(id),
                )
            }
            Images => {
                if self.images.visible {
                    ui_dialogs::Window::new("msg.0a6258a5f30f27c8").focus_existing(ctx);
                } else {
                    self.images
                        .choose_file(ctx, self.file_picker_broker.as_mut());
                }
                return;
            }
            Wake => (
                &mut self.wake.visible,
                ui_dialogs::Window::new("msg.08527d733696b982"),
            ),
            Sockets => (
                &mut self.sockets.visible,
                ui_dialogs::Window::new("msg.74160c38485f6064"),
            ),
            Scanner => (
                &mut self.scanner.visible,
                ui_dialogs::Window::new("msg.e50df7e7e82f7aed"),
            ),
            Topology => (
                &mut self.diagnostics.visible,
                ui_dialogs::Window::new("msg.ad8b443d19becb9a"),
            ),
            Ping => {
                if !self.diagnostics.ping_visible {
                    self.diagnostics.open_ping("");
                }
                ui_dialogs::Window::new("msg.906055e56391a936").focus_existing(ctx);
                return;
            }
            Trace | TraceMap => {
                self.diagnostics.open_trace(command == TraceMap);
                return crate::network_diagnostics::Manager::focus_trace(ctx);
            }
            Catalog => (
                &mut self.catalog.visible,
                ui_dialogs::Window::new("msg.c62537face52defe"),
            ),
            Shared => (
                &mut self.shared.visible,
                ui_dialogs::Window::new("msg.dd15c906b1a757ac"),
            ),
            Workspace => (
                &mut self.workspace_tabs.visible,
                ui_dialogs::Window::new("msg.4bcb2b9785b87cd1"),
            ),
            Setting(setting) => {
                let window = ui_dialogs::Window::new(setting.key());
                match setting {
                    crate::navigation_menu::Setting::Appearance => {
                        self.appearance.open_setup();
                        return;
                    }
                    crate::navigation_menu::Setting::Vault => {
                        let id = self.vault.window_id();
                        self.vault.open_settings();
                        return window.id(id).focus_existing(ctx);
                    }
                    crate::navigation_menu::Setting::Keys => (
                        &mut self.key_generator.visible,
                        ui_dialogs::Window::new("msg.73517405b2d07909"),
                    ),
                    crate::navigation_menu::Setting::Agent => (&mut self.ssh_agent.visible, window),
                    crate::navigation_menu::Setting::Proxy => {
                        (&mut self.network_proxy.open, window)
                    }
                    crate::navigation_menu::Setting::Storage => {
                        (&mut self.storage_settings.visible, window)
                    }
                    crate::navigation_menu::Setting::Links => {
                        (&mut self.protocol_settings.visible, window)
                    }
                    crate::navigation_menu::Setting::X11 => {
                        (&mut self.x11_settings.visible, window)
                    }
                    crate::navigation_menu::Setting::Ai => (
                        &mut self.ai.settings_visible,
                        ui_dialogs::Window::new("msg.de885e7fab91760a").id(Id::new("ai-settings")),
                    ),
                    crate::navigation_menu::Setting::Log => {
                        (&mut self.connection_error_log.visible, window)
                    }
                    crate::navigation_menu::Setting::CheckUpdates => {
                        #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
                        self.app_update.check_now(ctx);
                        return;
                    }
                    _ => return,
                }
            }
        };
        open_window(ctx, visible, window);
    }
}


