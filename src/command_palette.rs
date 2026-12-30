use crate::{
    connection_link::{QuickProtocol, QuickTarget},
    env_labels,
    i18n,
    navigation_menu::Setting,
    open_window,
    saved_connections,
    ui_dialogs,
    App,
};
use eframe::egui::{self, Color32, Context, Event, Id, Key, KeyboardShortcut, Modifiers, RichText};
use std::hash::{Hash, Hasher};

pub(crate) const TITLE: &str = "msg.0b189ba2c1aadc6f";
pub(crate) const SHORTCUT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::CTRL.plus(Modifiers::SHIFT), Key::P);
pub(crate) const SHORTCUT_ALT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::CTRL.plus(Modifiers::SHIFT), Key::K);
pub(crate) const SHORTCUT_QUICK: KeyboardShortcut = KeyboardShortcut::new(Modifiers::CTRL, Key::K);
pub(crate) const SHORTCUT_F1: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::F1);
const SEARCH: &str = "msg.13f3829670eb6f3e";
const NO_RESULTS: &str = "msg.124df94ceb1853d9";

const PHRASE_SECTION_OPEN_TABS: &str = "msg.dfe89c3f015ad1b1";
const PHRASE_SECTION_QUICK_CONNECT: &str = "msg.3ac8a5dbae8b01e6";
const PHRASE_SECTION_SAVED: &str = "msg.95d68aebc932df2b";
const PHRASE_SECTION_SNIPPETS: &str = "msg.1f438e719794e7a8";
const PHRASE_SECTION_COMMANDS: &str = "msg.188a2d95fee2723d";
const PHRASE_CONNECT_PROD: &str = "msg.ad839eb3f31f1739";
const PHRASE_FOCUS_TAB: &str = "msg.632d5fab19f832a7";
const PHRASE_OPEN_TAB_HINT: &str = "msg.7be9e0f3bf88b36e";
const PHRASE_PASSWORD_STRIPPED: &str = "msg.d1aa2da701f582ff";

const MAX_RENDERED_SAVED_HOSTS: usize = 100;
const MAX_PASTE_CHARS: usize = 512;





pub(crate) fn take_shortcut_in_viewport(ctx: &Context, terminal_captured: bool) -> bool {
    ctx.input_mut(|input| {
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
                let is_p = *key == SHORTCUT.logical_key
                    || *physical_key == Some(SHORTCUT.logical_key);
                let is_k_alt = *key == SHORTCUT_ALT.logical_key
                    || *physical_key == Some(SHORTCUT_ALT.logical_key);
                let is_k_quick = *key == SHORTCUT_QUICK.logical_key
                    || *physical_key == Some(SHORTCUT_QUICK.logical_key);
                let is_f1 = *key == SHORTCUT_F1.logical_key
                    || *physical_key == Some(SHORTCUT_F1.logical_key);
                let primary_mod = (modifiers.ctrl || modifiers.command) && !modifiers.alt;
                let ctrl_shift = primary_mod && modifiers.shift;
                let ctrl_no_shift = primary_mod && !modifiers.shift;
                let no_mods = !modifiers.ctrl
                    && !modifiers.alt
                    && !modifiers.shift
                    && !modifiers.mac_cmd
                    && !modifiers.command;
                if (ctrl_shift && (is_p || is_k_alt))
                    || (ctrl_no_shift && is_k_quick && !terminal_captured)
                    || (no_mods && is_f1 && !terminal_captured)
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

pub(crate) fn take_shortcut_with_capture(ctx: &Context, terminal_captured: bool) -> bool {
    take_shortcut_in_viewport(ctx, terminal_captured)
}

pub fn sanitize_paste(raw: &str) -> String {
    raw.chars()
        .filter(|&ch| {
            let code = ch as u32;
            let is_c0 = code <= 0x1F;
            let is_del_or_c1 = (0x7F..=0x9F).contains(&code);
            let is_line_sep = matches!(ch, '\u{2028}' | '\u{2029}');
            let is_zero_width = matches!(ch, '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}');
            let is_bidi = matches!(ch, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
            !is_c0 && !is_del_or_c1 && !is_line_sep && !is_zero_width && !is_bidi
        })
        .take(MAX_PASTE_CHARS)
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteHostKind {
    Ssh,
    Other(saved_connections::Kind),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum HostMatchKey {
    Ssh {
        host: String,
        port: u16,
        user: String,
        jump: String,
    },
    Rdp {
        host: String,
        port: u16,
        domain: String,
        user: String,
    },
    Vnc {
        host: String,
        port: u16,
        user: String,
    },
    Port {
        protocol: String,
        target: String,
        port: u16,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteHostRecord {
    pub kind: PaletteHostKind,
    pub index: usize,
    pub name: String,
    pub host: String,
    pub user: String,
    pub port: u16,
    pub jump: String,
    pub group: String,
    pub protocol: &'static str,
    pub environment: String,
    pub is_prod: bool,
    pub detail: String,
    pub match_key: Option<HostMatchKey>,
}

impl PaletteHostRecord {
    pub fn display_subtitle(&self) -> String {
        let mut out = String::new();
        if !self.group.is_empty() {
            out.push_str(&self.group);
            out.push_str(" · ");
        }
        out.push_str(self.protocol);
        if !self.host.is_empty() {
            out.push_str(" · ");
            if !self.user.is_empty() {
                out.push_str(&self.user);
                out.push('@');
            }
            out.push_str(&self.host);
            if self.port != 0 {
                out.push(':');
                out.push_str(&self.port.to_string());
            }
        } else if !self.detail.is_empty() {
            out.push_str(" · ");
            out.push_str(&self.detail);
        }
        out
    }

    pub fn open_tab_match_key(&self) -> Option<&HostMatchKey> {
        self.match_key.as_ref()
    }
}

struct IndexedHost {
    search_key: String,
    record: PaletteHostRecord,
}

#[derive(Default)]
pub struct PaletteHostIndex {
    initialized: bool,
    revision: u64,
    entries: Vec<IndexedHost>,
    cached_query: String,
    query_valid: bool,
    matched: Vec<usize>,
    lower_query_buf: String,
}

impl PaletteHostIndex {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    

    

    pub fn record(&self, index: usize) -> Option<&PaletteHostRecord> {
        self.entries.get(index).map(|entry| &entry.record)
    }

    pub fn sync<F>(&mut self, revision: u64, build: F) -> bool
    where
        F: FnOnce() -> Vec<PaletteHostRecord>,
    {
        if self.initialized && self.revision == revision {
            return false;
        }
        let records = build();
        self.entries.clear();
        self.entries.reserve(records.len());
        for record in records {
            let mut key = String::with_capacity(
                record.name.len()
                    + record.host.len()
                    + record.user.len()
                    + record.group.len()
                    + record.protocol.len()
                    + record.environment.len()
                    + 12,
            );
            push_lower(&mut key, &record.name);
            key.push(' ');
            push_lower(&mut key, &record.host);
            key.push(' ');
            push_lower(&mut key, &record.user);
            key.push(' ');
            push_lower(&mut key, &record.group);
            key.push(' ');
            push_lower(&mut key, record.protocol);
            key.push(' ');
            push_lower(&mut key, &record.environment);
            if record.is_prod {
                key.push_str(" prod");
            }
            self.entries.push(IndexedHost {
                search_key: key,
                record,
            });
        }
        self.revision = revision;
        self.initialized = true;
        self.query_valid = false;
        true
    }

    pub fn filter(&mut self, query: &str) -> &[usize] {
        if self.query_valid && self.cached_query == query {
            return &self.matched;
        }
        self.matched.clear();
        self.lower_query_buf.clear();
        push_lower(&mut self.lower_query_buf, query);
        let mut terms: [&str; 8] = [""; 8];
        let mut term_count = 0usize;
        for term in self.lower_query_buf.split_whitespace() {
            if term_count < terms.len() {
                terms[term_count] = term;
                term_count += 1;
            }
        }
        let active_terms = &terms[..term_count];
        if active_terms.is_empty() {
            for idx in 0..self.entries.len() {
                self.matched.push(idx);
            }
        } else if active_terms.len() == 1 {
            let needle = active_terms[0];
            for (idx, entry) in self.entries.iter().enumerate() {
                if entry.search_key.contains(needle) {
                    self.matched.push(idx);
                }
            }
        } else {
            let first = active_terms[0];
            let rest = &active_terms[1..];
            for (idx, entry) in self.entries.iter().enumerate() {
                if !entry.search_key.contains(first) {
                    continue;
                }
                let mut all = true;
                for &term in rest {
                    if !entry.search_key.contains(term) {
                        all = false;
                        break;
                    }
                }
                if all {
                    self.matched.push(idx);
                }
            }
        }
        self.cached_query.clear();
        self.cached_query.push_str(query);
        self.query_valid = true;
        &self.matched
    }
}

fn push_lower(dst: &mut String, src: &str) {
    if src.is_ascii() {
        for b in src.bytes() {
            dst.push(b.to_ascii_lowercase() as char);
        }
    } else {
        for ch in src.chars() {
            for lc in ch.to_lowercase() {
                dst.push(lc);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenTabTarget {
    Terminal(u64),
    Rdp(u64),
    Vnc(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenTabInfo {
    pub target: OpenTabTarget,
    pub title: String,
    pub subtitle: String,
    pub environment: String,
    pub is_prod: bool,
    pub match_key: Option<HostMatchKey>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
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
    Servers,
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
    RunOnHosts,
    ReopenClosedTab,
    CopyLastCommandOutput,
    Snippets,
    HostTools,
    PortForwards,
    StandaloneTunnels,
    StreamerMode,
    AsciicastPlayer,
    ExportDiagnosticZip,
    ToggleCopyMode,
    ZoomSplitPane,
    PasteWithPreview,
    LockVault,
    DecisionTopic(crate::remembered_decisions::DecisionTopic),
    Setting(Setting),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandSafety {
    SafeRead,
    OpenTool,
    MutateWorkspace,
    SecuritySensitive,
}

impl CommandSafety {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SafeRead => "safe_read",
            Self::OpenTool => "open_tool",
            Self::MutateWorkspace => "mutate_workspace",
            Self::SecuritySensitive => "security_sensitive",
        }
    }
}

impl Command {
    pub(crate) fn stable_id(self) -> &'static str {
        use crate::remembered_decisions::DecisionTopic as Topic;
        match self {
            Self::Terminal => "terminal",
            Self::Ssh => "ssh",
            Self::Ftp => "ftp",
            Self::Smb => "smb",
            Self::Nfs => "nfs",
            Self::S3 => "s3",
            Self::Rdp => "rdp",
            Self::Vnc => "vnc",
            Self::WinRm => "winrm",
            Self::Serial => "serial",
            Self::Servers => "servers",
            Self::Explorer => "explorer",
            Self::Files => "files",
            Self::Macros => "macros",
            Self::Scheduler => "scheduler",
            Self::Calculator => "calculator",
            Self::Editor => "editor",
            Self::Images => "images",
            Self::Wake => "wake",
            Self::Sockets => "sockets",
            Self::Scanner => "scanner",
            Self::Topology => "topology",
            Self::Ping => "ping",
            Self::Trace => "trace",
            Self::TraceMap => "trace_map",
            Self::Catalog => "catalog",
            Self::Shared => "shared",
            Self::Workspace => "workspace",
            Self::RunOnHosts => "run_on_hosts",
            Self::ReopenClosedTab => "reopen_closed_tab",
            Self::CopyLastCommandOutput => "copy_last_command_output",
            Self::Snippets => "snippets",
            Self::HostTools => "host_tools",
            Self::PortForwards => "port_forwards",
            Self::StandaloneTunnels => "standalone_tunnels",
            Self::StreamerMode => "streamer_mode",
            Self::AsciicastPlayer => "asciicast_player",
            Self::ExportDiagnosticZip => "export_diagnostic_zip",
            Self::ToggleCopyMode => "toggle_copy_mode",
            Self::ZoomSplitPane => "zoom_split_pane",
            Self::PasteWithPreview => "paste_with_preview",
            Self::LockVault => "lock_vault",
            Self::DecisionTopic(topic) => match topic {
                Topic::AppClose => "decision_app_close",
                Topic::TabClose => "decision_tab_close",
                Topic::PasteNewlines => "decision_paste_newlines",
                Topic::MouseAndMenus => "decision_mouse_and_menus",
                Topic::SshMonitoring => "decision_ssh_monitoring",
                Topic::TransferConflicts => "decision_transfer_conflicts",
                Topic::ExternalEditor => "decision_external_editor",
                Topic::AiPermissions => "decision_ai_permissions",
                Topic::TrustedCerts => "decision_trusted_certs",
                Topic::Updates => "decision_updates",
                Topic::VaultMasterPassword => "decision_vault_master_password",
                Topic::ZoomAndLayout => "decision_zoom_and_layout",
            },
            Self::Setting(setting) => match setting {
                Setting::Appearance => "setting_appearance",
                Setting::Language => "setting_language",
                Setting::Vault => "setting_vault",
                Setting::Keys => "setting_keys",
                Setting::KnownHosts => "setting_known_hosts",
                Setting::TrustedCerts => "setting_trusted_certs",
                Setting::Agent => "setting_agent",
                Setting::AgentControl => "setting_agent_control",
                Setting::Proxy => "setting_proxy",
                Setting::Tunnels => "setting_tunnels",
                Setting::PortForwards => "setting_port_forwards",
                Setting::Storage => "setting_storage",
                Setting::Links => "setting_links",
                Setting::X11 => "setting_x11",
                Setting::Ai => "setting_ai",
                Setting::AiAgentGuide => "setting_ai_agent_guide",
                Setting::Snippets => "setting_snippets",
                Setting::OutputTriggers => "setting_output_triggers",
                Setting::HostTools => "setting_host_tools",
                Setting::AsciicastPlayer => "setting_asciicast_player",
                Setting::SummonHotkey => "setting_summon_hotkey",
                Setting::StreamerMode => "setting_streamer_mode",
                Setting::Log => "setting_log",
                Setting::IncidentReport => "setting_incident_report",
                Setting::DiagnosticBundle => "setting_diagnostic_bundle",
                Setting::Notices => "setting_notices",
                Setting::CheckUpdates => "setting_check_updates",
                Setting::RememberedDecisions => "setting_remembered_decisions",
                Setting::ResetClosePrompt => "setting_reset_close_prompt",
            },
        }
    }

    pub(crate) fn from_stable_id(id: &str) -> Option<Self> {
        use crate::remembered_decisions::DecisionTopic as Topic;
        match id {
            "terminal" => Some(Self::Terminal),
            "ssh" => Some(Self::Ssh),
            "ftp" => Some(Self::Ftp),
            "smb" => Some(Self::Smb),
            "nfs" => Some(Self::Nfs),
            "s3" => Some(Self::S3),
            "rdp" => Some(Self::Rdp),
            "vnc" => Some(Self::Vnc),
            "winrm" => Some(Self::WinRm),
            "serial" => Some(Self::Serial),
            "servers" => Some(Self::Servers),
            "explorer" => Some(Self::Explorer),
            "files" => Some(Self::Files),
            "macros" => Some(Self::Macros),
            "scheduler" => Some(Self::Scheduler),
            "calculator" => Some(Self::Calculator),
            "editor" => Some(Self::Editor),
            "images" => Some(Self::Images),
            "wake" => Some(Self::Wake),
            "sockets" => Some(Self::Sockets),
            "scanner" => Some(Self::Scanner),
            "topology" => Some(Self::Topology),
            "ping" => Some(Self::Ping),
            "trace" => Some(Self::Trace),
            "trace_map" => Some(Self::TraceMap),
            "catalog" => Some(Self::Catalog),
            "shared" => Some(Self::Shared),
            "workspace" => Some(Self::Workspace),
            "run_on_hosts" => Some(Self::RunOnHosts),
            "reopen_closed_tab" => Some(Self::ReopenClosedTab),
            "copy_last_command_output" => Some(Self::CopyLastCommandOutput),
            "snippets" => Some(Self::Snippets),
            "host_tools" => Some(Self::HostTools),
            "port_forwards" => Some(Self::PortForwards),
            "standalone_tunnels" => Some(Self::StandaloneTunnels),
            "streamer_mode" => Some(Self::StreamerMode),
            "asciicast_player" => Some(Self::AsciicastPlayer),
            "export_diagnostic_zip" => Some(Self::ExportDiagnosticZip),
            "toggle_copy_mode" => Some(Self::ToggleCopyMode),
            "zoom_split_pane" => Some(Self::ZoomSplitPane),
            "paste_with_preview" => Some(Self::PasteWithPreview),
            "lock_vault" => Some(Self::LockVault),
            "decision_app_close" => Some(Self::DecisionTopic(Topic::AppClose)),
            "decision_tab_close" => Some(Self::DecisionTopic(Topic::TabClose)),
            "decision_paste_newlines" => Some(Self::DecisionTopic(Topic::PasteNewlines)),
            "decision_mouse_and_menus" => Some(Self::DecisionTopic(Topic::MouseAndMenus)),
            "decision_ssh_monitoring" => Some(Self::DecisionTopic(Topic::SshMonitoring)),
            "decision_transfer_conflicts" => Some(Self::DecisionTopic(Topic::TransferConflicts)),
            "decision_external_editor" => Some(Self::DecisionTopic(Topic::ExternalEditor)),
            "decision_ai_permissions" => Some(Self::DecisionTopic(Topic::AiPermissions)),
            "decision_trusted_certs" => Some(Self::DecisionTopic(Topic::TrustedCerts)),
            "decision_updates" => Some(Self::DecisionTopic(Topic::Updates)),
            "decision_vault_master_password" => {
                Some(Self::DecisionTopic(Topic::VaultMasterPassword))
            }
            "decision_zoom_and_layout" => Some(Self::DecisionTopic(Topic::ZoomAndLayout)),
            "setting_appearance" => Some(Self::Setting(Setting::Appearance)),
            "setting_language" => Some(Self::Setting(Setting::Language)),
            "setting_vault" => Some(Self::Setting(Setting::Vault)),
            "setting_keys" => Some(Self::Setting(Setting::Keys)),
            "setting_known_hosts" => Some(Self::Setting(Setting::KnownHosts)),
            "setting_trusted_certs" => Some(Self::Setting(Setting::TrustedCerts)),
            "setting_agent" => Some(Self::Setting(Setting::Agent)),
            "setting_agent_control" => Some(Self::Setting(Setting::AgentControl)),
            "setting_proxy" => Some(Self::Setting(Setting::Proxy)),
            "setting_tunnels" => Some(Self::Setting(Setting::Tunnels)),
            "setting_port_forwards" => Some(Self::Setting(Setting::PortForwards)),
            "setting_storage" => Some(Self::Setting(Setting::Storage)),
            "setting_links" => Some(Self::Setting(Setting::Links)),
            "setting_x11" => Some(Self::Setting(Setting::X11)),
            "setting_ai" => Some(Self::Setting(Setting::Ai)),
            "setting_ai_agent_guide" => Some(Self::Setting(Setting::AiAgentGuide)),
            "setting_snippets" => Some(Self::Setting(Setting::Snippets)),
            "setting_output_triggers" => Some(Self::Setting(Setting::OutputTriggers)),
            "setting_host_tools" => Some(Self::Setting(Setting::HostTools)),
            "setting_asciicast_player" => Some(Self::Setting(Setting::AsciicastPlayer)),
            "setting_summon_hotkey" => Some(Self::Setting(Setting::SummonHotkey)),
            "setting_streamer_mode" => Some(Self::Setting(Setting::StreamerMode)),
            "setting_log" => Some(Self::Setting(Setting::Log)),
            "setting_incident_report" => Some(Self::Setting(Setting::IncidentReport)),
            "setting_diagnostic_bundle" => Some(Self::Setting(Setting::DiagnosticBundle)),
            "setting_notices" => Some(Self::Setting(Setting::Notices)),
            "setting_check_updates" => Some(Self::Setting(Setting::CheckUpdates)),
            "setting_remembered_decisions" => Some(Self::Setting(Setting::RememberedDecisions)),
            "setting_reset_close_prompt" => Some(Self::Setting(Setting::ResetClosePrompt)),
            _ => None,
        }
    }

    pub(crate) fn safety(self) -> CommandSafety {
        match self {
            Self::LockVault
            | Self::ExportDiagnosticZip
            | Self::PasteWithPreview
            | Self::DecisionTopic(_)
            | Self::Setting(
                Setting::Vault
                | Setting::Keys
                | Setting::KnownHosts
                | Setting::TrustedCerts
                | Setting::Agent
                | Setting::AgentControl
                | Setting::RememberedDecisions
                | Setting::ResetClosePrompt
                | Setting::DiagnosticBundle
                | Setting::IncidentReport,
            ) => CommandSafety::SecuritySensitive,
            Self::CopyLastCommandOutput
            | Self::Setting(
                Setting::Log | Setting::Notices | Setting::CheckUpdates | Setting::AiAgentGuide,
            ) => CommandSafety::SafeRead,
            Self::Terminal
            | Self::Ssh
            | Self::RunOnHosts
            | Self::ReopenClosedTab
            | Self::StreamerMode
            | Self::ToggleCopyMode
            | Self::ZoomSplitPane => CommandSafety::MutateWorkspace,
            Self::Ftp
            | Self::Smb
            | Self::Nfs
            | Self::S3
            | Self::Rdp
            | Self::Vnc
            | Self::WinRm
            | Self::Serial
            | Self::Servers
            | Self::Explorer
            | Self::Files
            | Self::Macros
            | Self::Scheduler
            | Self::Calculator
            | Self::Editor
            | Self::Images
            | Self::Wake
            | Self::Sockets
            | Self::Scanner
            | Self::Topology
            | Self::Ping
            | Self::Trace
            | Self::TraceMap
            | Self::Catalog
            | Self::Shared
            | Self::Workspace
            | Self::Snippets
            | Self::HostTools
            | Self::PortForwards
            | Self::StandaloneTunnels
            | Self::AsciicastPlayer
            | Self::Setting(
                Setting::Appearance
                | Setting::Language
                | Setting::Proxy
                | Setting::Tunnels
                | Setting::PortForwards
                | Setting::Storage
                | Setting::Links
                | Setting::X11
                | Setting::Ai
                | Setting::Snippets
                | Setting::OutputTriggers
                | Setting::HostTools
                | Setting::AsciicastPlayer
                | Setting::SummonHotkey
                | Setting::StreamerMode,
            ) => CommandSafety::OpenTool,
        }
    }

    pub(crate) fn allowed_by_policy(self, policy: &crate::enterprise_policy::Policy) -> bool {
        match self {
            Self::Ssh
            | Self::RunOnHosts
            | Self::PortForwards
            | Self::StandaloneTunnels
            | Self::Setting(Setting::PortForwards | Setting::Tunnels) => policy.allow_ssh,
            Self::Ftp => policy.allow_ftp || policy.allow_sftp,
            Self::Smb => policy.allow_smb,
            Self::Nfs => policy.allow_nfs,
            Self::S3 => policy.allow_s3,
            Self::Rdp => policy.allow_rdp,
            Self::Vnc => policy.allow_vnc,
            Self::WinRm => policy.allow_winrm,
            Self::Serial => policy.allow_serial || policy.allow_telnet,
            Self::Servers => policy.allow_local_servers,
            Self::Wake => policy.allow_wol,
            Self::Scanner | Self::Topology => policy.allow_network_scanner,
            Self::Ping => policy.allow_ping,
            Self::Trace => policy.allow_traceroute,
            Self::TraceMap => policy.allow_traceroute && policy.allow_online_maps,
            Self::Setting(Setting::Ai) => policy.allow_ai_assistant,
            Self::Setting(Setting::CheckUpdates) => policy.allow_auto_update,
            _ => true,
        }
    }

    pub(crate) fn all_descriptors(
        policy: &crate::enterprise_policy::Policy,
    ) -> Vec<quasar_base::agent_protocol::CommandDescriptor> {
        COMMANDS
            .iter()
            .copied()
            .map(|cmd| {
                let hint = cmd.shortcut_hint();
                quasar_base::agent_protocol::CommandDescriptor {
                    id: cmd.stable_id().to_owned(),
                    label: cmd.label().to_owned(),
                    shortcut: (!hint.is_empty()).then(|| hint.to_owned()),
                    safety: cmd.safety().as_str().to_owned(),
                    enabled: cmd.allowed_by_policy(policy),
                }
            })
            .collect()
    }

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
            Self::Servers => "msg.28af2c489a8b3957",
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
            Self::RunOnHosts => "msg.d5c89404dda1b3cc",
            Self::ReopenClosedTab => "msg.4ea37f68f868f7df",
            Self::CopyLastCommandOutput => "msg.267e9439ef6109bb",
            Self::Snippets => "msg.1f438e719794e7a8",
            Self::HostTools => "msg.773a69332e58c610",
            Self::PortForwards => "msg.2ff7e733d3b7c878",
            Self::StandaloneTunnels => "msg.234f173aaf851294",
            Self::StreamerMode => "msg.940f64d84ef4c68b",
            Self::AsciicastPlayer => "msg.25a2993b836f16a4",
            Self::ExportDiagnosticZip => "msg.c605145f91a3c867",
            Self::ToggleCopyMode => "msg.e5e39e019ac0d257",
            Self::ZoomSplitPane => "msg.f66e719066e7152f",
            Self::PasteWithPreview => "msg.ee8c7e7be0d059a0",
            Self::LockVault => "msg.6ca68541c3a9208f",
            Self::DecisionTopic(topic) => topic.title_key(),
            Self::Setting(item) => item.key(),
        })
    }

    fn shortcut_hint(self) -> &'static str {
        match self {
            Self::Terminal => "Ctrl+T",
            Self::Macros => "Ctrl+Space",
            Self::ReopenClosedTab => "Ctrl+Shift+T",
            Self::ToggleCopyMode => "Ctrl+Shift+X",
            Self::LockVault => "Ctrl+Shift+L",
            _ => "",
        }
    }

    fn category_key(self) -> &'static str {
        match self {
            Self::Terminal
            | Self::Ssh
            | Self::Ftp
            | Self::Smb
            | Self::Nfs
            | Self::S3
            | Self::Rdp
            | Self::Vnc
            | Self::WinRm
            | Self::Serial
            | Self::Servers
            | Self::Catalog
            | Self::Shared
            | Self::Workspace
            | Self::PortForwards
            | Self::StandaloneTunnels
            | Self::ReopenClosedTab => "msg.fe230e6f5b7db130",
            Self::Explorer | Self::Files | Self::Editor | Self::Images => "msg.9088ca9c0de94ffd",
            Self::Wake
            | Self::Sockets
            | Self::Scanner
            | Self::Topology
            | Self::Ping
            | Self::Trace
            | Self::TraceMap
            | Self::HostTools => "msg.1744b96470b51bf3",
            Self::Macros
            | Self::Scheduler
            | Self::Calculator
            | Self::RunOnHosts
            | Self::Snippets
            | Self::AsciicastPlayer
            | Self::CopyLastCommandOutput
            | Self::StreamerMode
            | Self::ExportDiagnosticZip
            | Self::ToggleCopyMode
            | Self::ZoomSplitPane
            | Self::PasteWithPreview
            | Self::LockVault => "msg.ef3f5a55db58ad74",
            Self::Setting(_) | Self::DecisionTopic(_) => "msg.985b5e0f2ccf1ba0",
        }
    }

    fn is_immediate_action(self) -> bool {
        matches!(
            self,
            Self::Terminal
                | Self::ReopenClosedTab
                | Self::CopyLastCommandOutput
                | Self::StreamerMode
                | Self::ExportDiagnosticZip
                | Self::ToggleCopyMode
                | Self::ZoomSplitPane
                | Self::PasteWithPreview
                | Self::LockVault
                | Self::Setting(Setting::CheckUpdates | Setting::ResetClosePrompt)
        )
    }

    fn action_kind_key(self) -> &'static str {
        if self.is_immediate_action() {
            "msg.a7cf9b98dfcacaf8"
        } else {
            "msg.ed28c30f3a256bbc"
        }
    }

    fn synonyms(self) -> &'static str {
        match self {
            Self::Terminal => "shell bash powershell console локальный терминал",
            Self::Ssh => "ssh connect host сервер подключение связь",
            Self::Ftp => "ftp ftps sftp file transfer файлы",
            Self::Smb => "smb cifs samba share unc шара сетевая папка общий ресурс файлы",
            Self::Nfs => "nfs mount export сетевая папка общий ресурс монтирование файлы",
            Self::S3 => "aws s3 bucket object storage minio ceph облако корзина объектное хранилище файлы",
            Self::Rdp => "rdp remote desktop рабочий стол windows",
            Self::Vnc => "vnc rfb remote screen",
            Self::WinRm => "winrm powershell remote",
            Self::Serial => "serial com uart telnet console порт",
            Self::Servers => "local servers http ftp tftp telnet ssh nfs vnc серверы локальные",
            Self::Explorer => "sftp explorer проводник файлы",
            Self::Files => "file manager commander файлы панели",
            Self::Macros => "macro script запись макросы",
            Self::Scheduler => "cron schedule задачи планировщик",
            Self::Calculator => "calc subnet cidr ip калькулятор",
            Self::Editor => "text editor edit редактор",
            Self::Images => "image viewer png jpg изображения",
            Self::Wake => "wol wake on lan пробуждение",
            Self::Sockets => "netstat ports sockets сокеты порты",
            Self::Scanner => "ip сканнер портов сканер портов port scanner nmap scan network сканер сети",
            Self::Topology => "topology map карта сети",
            Self::Ping => "ping icmp reachability пинг связь проверка связи",
            Self::Trace => "traceroute tracert трассировка связь маршрут",
            Self::TraceMap => "traceroute map geo карта трассировки связь",
            Self::Catalog => "import export catalog импорт экспорт",
            Self::Shared => "shared sessions общие сессии",
            Self::Workspace => "tabs workspace вкладки наборы",
            Self::RunOnHosts => "run on hosts fleet batch canary выполнить на хостах",
            Self::ReopenClosedTab => "reopen closed tab undo открыть закрытую вкладку",
            Self::CopyLastCommandOutput => "osc133 copy output last command скопировать вывод",
            Self::Snippets => "snippets quick commands library templates быстрые команды сниппеты шаблоны",
            Self::HostTools => "host tools ports services containers docker systemd порты службы контейнеры",
            Self::PortForwards => "port forward ssh -L -R -D socks проброс портов туннель",
            Self::StandaloneTunnels => "tunnels standalone ssh tunnel manager туннели проброс",
            Self::StreamerMode => "streamer mode privacy mask hide ip host режим стримера скрыть",
            Self::AsciicastPlayer => "asciicast cast player recording replay запись воспроизведение плеер",
            Self::ExportDiagnosticZip => "diagnostic zip bundle support logs export диагностика экспорт архив",
            Self::ToggleCopyMode => "copy mode vi vim keyboard select yank режим копирования",
            Self::ZoomSplitPane => "zoom split pane maximize toggle увеличить развернуть панель",
            Self::PasteWithPreview => "paste preview multiline newline guard clipboard вставка предпросмотр перенос буфер einfügen vorschau pegar vista previa coller aperçu 粘贴 预览",
            Self::LockVault => "lock vault password сейф заблокировать хранилище пароли данные входа",
            Self::DecisionTopic(topic) => topic.synonyms(),
            Self::Setting(Setting::Appearance) => {
                "appearance theme font color dpi ui оформление тема шрифт масштаб"
            }
            Self::Setting(Setting::Vault) => "vault password master сейф пароли хранилище данные входа credentials",
            Self::Setting(Setting::Keys) => "ssh key keygen ed25519 rsa ключи генератор",
            Self::Setting(Setting::KnownHosts) => "known_hosts host key fingerprint ключи хостов",
            Self::Setting(Setting::TrustedCerts) => {
                "trusted certificates rdp vnc ftps tls revoke fingerprint доверенные сертификаты отзыв"
            }
            Self::Setting(Setting::Agent) => "ssh-agent агент ключей",
            Self::Setting(Setting::AgentControl) => {
                "agent mcp automation ui control агент автоматизация управление интерфейсом"
            }
            Self::Setting(Setting::Proxy) => "proxy socks http прокси сеть",
            Self::Setting(Setting::Storage) => "storage profile portable path хранилище профиль",
            Self::Setting(Setting::Links) => "protocol uri handler links ссылки протоколы",
            Self::Setting(Setting::X11) => "x11 display forwarding графика",
            Self::Setting(Setting::Ai) => "ai assistant llm api model local ии помощник модель",
            Self::Setting(Setting::AiAgentGuide) => {
                "ai guide instructions mcp cli automation agent инструкция ии агент управление anleitung ki guía ia aide guide 指南 代理"
            }
            Self::Setting(Setting::Log) => "лог сессий журнал сеансов session log log errors journal журнал ошибки логи",
            Self::Setting(Setting::Notices) => {
                "notices licenses third party open source лицензии компоненты уведомления"
            }
            Self::Setting(Setting::CheckUpdates) => "update upgrade version обновление версия",
            Self::Setting(Setting::RememberedDecisions) => {
                "спрашивать запомнить вставка закрытие сбросить подтверждения решения ask remember paste close reset confirm decisions fragen merken einfügen schließen zurücksetzen preguntar recordar pegar cerrar restablecer demander mémoriser coller fermer réinitialiser 询问 记住 粘贴 关闭 重置"
            }
            Self::Setting(Setting::ResetClosePrompt) => {
                "close prompt exit confirm dialog закрытие подтверждение спрашивать"
            }
            Self::Setting(_) => "",
        }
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
    Command::Servers,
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
    Command::RunOnHosts,
    Command::ReopenClosedTab,
    Command::CopyLastCommandOutput,
    Command::Snippets,
    Command::HostTools,
    Command::PortForwards,
    Command::StandaloneTunnels,
    Command::StreamerMode,
    Command::AsciicastPlayer,
    Command::ExportDiagnosticZip,
    Command::ToggleCopyMode,
    Command::ZoomSplitPane,
    Command::PasteWithPreview,
    Command::LockVault,
    Command::Setting(Setting::Appearance),
    Command::Setting(Setting::RememberedDecisions),
    Command::DecisionTopic(crate::remembered_decisions::DecisionTopic::AppClose),
    Command::DecisionTopic(crate::remembered_decisions::DecisionTopic::TabClose),
    Command::DecisionTopic(crate::remembered_decisions::DecisionTopic::PasteNewlines),
    Command::DecisionTopic(crate::remembered_decisions::DecisionTopic::MouseAndMenus),
    Command::DecisionTopic(crate::remembered_decisions::DecisionTopic::SshMonitoring),
    Command::DecisionTopic(crate::remembered_decisions::DecisionTopic::TransferConflicts),
    Command::DecisionTopic(crate::remembered_decisions::DecisionTopic::ExternalEditor),
    Command::DecisionTopic(crate::remembered_decisions::DecisionTopic::AiPermissions),
    Command::DecisionTopic(crate::remembered_decisions::DecisionTopic::TrustedCerts),
    Command::DecisionTopic(crate::remembered_decisions::DecisionTopic::Updates),
    Command::DecisionTopic(crate::remembered_decisions::DecisionTopic::VaultMasterPassword),
    Command::DecisionTopic(crate::remembered_decisions::DecisionTopic::ZoomAndLayout),
    Command::Setting(Setting::Vault),
    Command::Setting(Setting::Keys),
    Command::Setting(Setting::KnownHosts),
    Command::Setting(Setting::TrustedCerts),
    Command::Setting(Setting::Agent),
    Command::Setting(Setting::AgentControl),
    Command::Setting(Setting::Proxy),
    Command::Setting(Setting::Storage),
    Command::Setting(Setting::Links),
    Command::Setting(Setting::X11),
    Command::Setting(Setting::Ai),
    Command::Setting(Setting::AiAgentGuide),
    Command::Setting(Setting::OutputTriggers),
    Command::Setting(Setting::SummonHotkey),
    Command::Setting(Setting::Log),
    Command::Setting(Setting::IncidentReport),
    Command::Setting(Setting::Notices),
    Command::Setting(Setting::CheckUpdates),
    Command::Setting(Setting::ResetClosePrompt),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaletteAction {
    FocusTab(OpenTabTarget),
    QuickConnect(QuickTarget),
    ConnectSaved {
        kind: PaletteHostKind,
        index: usize,
        force_new_tab: bool,
    },
    InsertSnippet {
        id: String,
        template: String,
    },
    Command(Command),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SectionKind {
    OpenTabs,
    QuickConnect,
    SavedHosts,
    Snippets,
    Commands,
}

impl SectionKind {
    fn title(self) -> &'static str {
        i18n::text(match self {
            Self::OpenTabs => PHRASE_SECTION_OPEN_TABS,
            Self::QuickConnect => PHRASE_SECTION_QUICK_CONNECT,
            Self::SavedHosts => PHRASE_SECTION_SAVED,
            Self::Snippets => PHRASE_SECTION_SNIPPETS,
            Self::Commands => PHRASE_SECTION_COMMANDS,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PaletteRow {
    OpenTab(usize),
    QuickConnect(QuickTarget),
    SavedHost {
        host_idx: usize,
        open_tab: Option<OpenTabTarget>,
    },
    Snippet {
        id: String,
        title: String,
        subtitle: String,
        template: String,
    },
    Command(Command),
}

impl PaletteRow {
    fn section(&self) -> SectionKind {
        match self {
            Self::OpenTab(_) => SectionKind::OpenTabs,
            Self::QuickConnect(_) => SectionKind::QuickConnect,
            Self::SavedHost { .. } => SectionKind::SavedHosts,
            Self::Snippet { .. } => SectionKind::Snippets,
            Self::Command(_) => SectionKind::Commands,
        }
    }
}

#[derive(Default)]
pub(crate) struct Palette {
    open: bool,
    initial_focus: bool,
    previous_focus: Option<Id>,
    query: String,
    selected: usize,
    open_generation: u64,
    host_index: PaletteHostIndex,
    env_registry: env_labels::Registry,
    snippet_store: crate::saved_snippets::SnippetStore,
    snippets_loaded: bool,
    snippets_load_rx: Option<std::sync::mpsc::Receiver<crate::saved_snippets::SnippetStore>>,
    streamer_mode: crate::streamer_mode::StreamerModeConfig,
    cached_rows: Vec<PaletteRow>,
    cached_rows_query: String,
    cached_rows_valid: bool,
    cached_host_rev: u64,
    cached_tabs_sig: u64,
    cached_commands_len: usize,
    cached_saved_total: usize,
}

fn consume_key_exact(input: &mut egui::InputState, expected: Modifiers, key: Key) -> bool {
    let want_ctrl = expected.ctrl || expected.command;
    let want_alt = expected.alt;
    let want_shift = expected.shift;
    let want_mac = expected.mac_cmd;
    let mut consumed = false;
    input.events.retain(|event| {
        if !consumed {
            if let Event::Key {
                key: ev_key,
                pressed: true,
                modifiers,
                ..
            } = event
            {
                let has_ctrl = modifiers.ctrl || modifiers.command;
                if *ev_key == key
                    && has_ctrl == want_ctrl
                    && modifiers.alt == want_alt
                    && modifiers.shift == want_shift
                    && modifiers.mac_cmd == want_mac
                {
                    consumed = true;
                    return false;
                }
            }
        }
        true
    });
    consumed
}

impl Palette {
    

    

    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    pub(crate) fn open(&mut self, ctx: &Context) {
        if self.open {
            ui_dialogs::Window::new(TITLE).focus_existing(ctx);
        } else {
            self.open = true;
            self.initial_focus = true;
            self.previous_focus = ctx.memory(|memory| memory.focused());
            self.query.clear();
            self.selected = 0;
            self.open_generation = self.open_generation.wrapping_add(1).max(1);
            self.cached_rows_valid = false;
            if !self.snippets_loaded
                && self.snippet_store.entries.is_empty()
                && self.snippets_load_rx.is_none()
            {
                self.start_snippets_load_async(ctx);
            }
        }
    }

    pub fn set_snippets(&mut self, store: crate::saved_snippets::SnippetStore) {
        self.snippet_store = store;
        self.snippets_loaded = true;
        self.snippets_load_rx = None;
        self.cached_rows_valid = false;
    }

    pub fn set_env_registry(&mut self, registry: env_labels::Registry) {
        self.env_registry = registry;
    }

    pub fn set_streamer_mode(&mut self, config: crate::streamer_mode::StreamerModeConfig) {
        self.streamer_mode = config;
    }

    fn start_snippets_load_async(&mut self, ctx: &Context) {
        let path = crate::storage::path("snippets.json").ok();
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx_clone = ctx.clone();
        match std::thread::Builder::new()
            .name("quasar-palette-snippets".to_owned())
            .spawn(move || {
                let mut store: crate::saved_snippets::SnippetStore = path
                    .and_then(|p| {
                        std::fs::read(&p)
                            .ok()
                            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                    })
                    .unwrap_or_default();
                if store.entries.len() > crate::saved_snippets::MAX_SNIPPETS {
                    store.entries.truncate(crate::saved_snippets::MAX_SNIPPETS);
                }
                let _ = tx.send(store);
                ctx_clone.request_repaint();
                crate::ui_widgets::wake_ui();
            }) {
            Ok(_) => {
                self.snippets_load_rx = Some(rx);
            }
            Err(_) => {
                self.snippets_load_rx = None;
            }
        }
    }

    fn poll_snippets_load(&mut self) {
        let Some(rx) = self.snippets_load_rx.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Ok(store) => {
                if !self.snippets_loaded {
                    self.snippet_store = store;
                    self.snippets_loaded = true;
                    self.cached_rows_valid = false;
                }
                self.snippets_load_rx = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.snippets_load_rx = None;
            }
        }
    }

    fn mask_text(&self, text: &str, known_hosts: &[&str], known_users: &[&str]) -> String {
        if !self.streamer_mode.enabled || text.is_empty() {
            return text.to_owned();
        }
        crate::streamer_mode::mask_for_streamer_mode_with_known(
            text,
            self.streamer_mode.salt,
            known_hosts,
            known_users,
        )
    }

    fn reset(&mut self, ctx: &Context) {
        if let Some(id) = self.previous_focus.take() {
            ctx.memory_mut(|memory| memory.request_focus(id));
        }
        self.open = false;
        self.initial_focus = false;
        self.query.clear();
        self.selected = 0;
        self.cached_rows_valid = false;
    }

    pub fn sync_hosts<F>(&mut self, revision: u64, build: F) -> bool
    where
        F: FnOnce() -> Vec<PaletteHostRecord>,
    {
        let rebuilt = self.host_index.sync(revision, build);
        if rebuilt {
            self.cached_rows_valid = false;
        }
        rebuilt
    }

    fn ensure_rows(&mut self, open_tabs: &[OpenTabInfo], commands: &[Command]) {
        let tabs_sig = tabs_signature(open_tabs);
        if self.cached_rows_valid
            && self.cached_rows_query == self.query
            && self.cached_host_rev == self.host_index.revision()
            && self.cached_tabs_sig == tabs_sig
            && self.cached_commands_len == commands.len()
        {
            return;
        }
        self.cached_rows.clear();
        let query_lower = self.query.to_lowercase();
        let terms: Vec<&str> = query_lower.split_whitespace().collect();

        for (tab_idx, tab) in open_tabs.iter().enumerate() {
            if terms.is_empty() {
                if !self.query.is_empty() {
                    continue;
                }
                self.cached_rows.push(PaletteRow::OpenTab(tab_idx));
            } else {
                let title_l = tab.title.to_lowercase();
                let sub_l = tab.subtitle.to_lowercase();
                let env_l = tab.environment.to_lowercase();
                if terms.iter().all(|term| {
                    title_l.contains(*term) || sub_l.contains(*term) || env_l.contains(*term)
                }) {
                    self.cached_rows.push(PaletteRow::OpenTab(tab_idx));
                }
            }
        }

        if let Ok(target) = QuickTarget::parse(&self.query) {
            self.cached_rows.push(PaletteRow::QuickConnect(target));
        }

        let matched_hosts: Vec<usize> = self.host_index.filter(&self.query).to_vec();
        self.cached_saved_total = matched_hosts.len();
        for host_idx in matched_hosts.into_iter().take(MAX_RENDERED_SAVED_HOSTS) {
            let open_tab = self.host_index.record(host_idx).and_then(|rec| {
                let key = rec.open_tab_match_key()?;
                open_tabs
                    .iter()
                    .find(|tab| tab.match_key.as_ref() == Some(key))
                    .map(|tab| tab.target)
            });
            self.cached_rows.push(PaletteRow::SavedHost {
                host_idx,
                open_tab,
            });
        }

        for entry in self.snippet_store.search(&self.query).into_iter().take(25) {
            let subtitle = if entry.folder.is_empty() {
                entry.description.clone()
            } else if entry.description.is_empty() {
                entry.folder.clone()
            } else {
                format!("{} · {}", entry.folder, entry.description)
            };
            self.cached_rows.push(PaletteRow::Snippet {
                id: entry.id.clone(),
                title: entry.title.clone(),
                subtitle,
                template: entry.template.clone(),
            });
        }

        for &command in commands {
            if command_matches(command, &terms) {
                self.cached_rows.push(PaletteRow::Command(command));
            }
        }

        self.cached_rows_query.clear();
        self.cached_rows_query.push_str(&self.query);
        self.cached_host_rev = self.host_index.revision();
        self.cached_tabs_sig = tabs_sig;
        self.cached_commands_len = commands.len();
        self.cached_rows_valid = true;
    }

    pub(crate) fn show_unified(
        &mut self,
        ctx: &Context,
        open_tabs: &[OpenTabInfo],
        commands: &[Command],
    ) -> Option<PaletteAction> {
        self.poll_snippets_load();
        let mut open = self.open;
        let action = ui_dialogs::Window::new(TITLE)
            .default_size([540., 420.])
            .body_scroll(false)
            .open(&mut open)
            .show(ctx, |ui| self.contents(ui, open_tabs, commands))
            .and_then(|response| response.inner)
            .flatten();
        self.open &= open;
        if !self.open || action.is_some() {
            self.reset(ctx);
        }
        action
    }

    fn row_to_action(&self, row: &PaletteRow, shift_enter: bool) -> Option<PaletteAction> {
        match row {
            PaletteRow::OpenTab(_) => None,
            PaletteRow::QuickConnect(target) => Some(PaletteAction::QuickConnect(target.clone())),
            PaletteRow::SavedHost { host_idx, open_tab } => {
                if !shift_enter {
                    if let Some(tab_target) = *open_tab {
                        return Some(PaletteAction::FocusTab(tab_target));
                    }
                }
                self.host_index
                    .record(*host_idx)
                    .map(|rec| PaletteAction::ConnectSaved {
                        kind: rec.kind,
                        index: rec.index,
                        force_new_tab: shift_enter,
                    })
            }
            PaletteRow::Snippet { id, template, .. } => Some(PaletteAction::InsertSnippet {
                id: id.clone(),
                template: template.clone(),
            }),
            PaletteRow::Command(cmd) => Some(PaletteAction::Command(*cmd)),
        }
    }

    fn contents(
        &mut self,
        ui: &mut egui::Ui,
        open_tabs: &[OpenTabInfo],
        commands: &[Command],
    ) -> Option<PaletteAction> {
        let allow_list_home_end = self.query.is_empty();
        let (confirm_shift, confirm, prev, next, home, end, page_up, page_down, cancel) =
            ui.input_mut(|input| {
                let mut sanitized = Vec::with_capacity(input.events.len());
                for event in input.events.drain(..) {
                    match event {
                        Event::Paste(raw) => {
                            let clean = sanitize_paste(&raw);
                            if !clean.is_empty() {
                                sanitized.push(Event::Paste(clean));
                            }
                        }
                        other => sanitized.push(other),
                    }
                }
                input.events = sanitized;
                (
                    consume_key_exact(input, Modifiers::SHIFT, Key::Enter),
                    consume_key_exact(input, Modifiers::NONE, Key::Enter),
                    consume_key_exact(input, Modifiers::NONE, Key::ArrowUp),
                    consume_key_exact(input, Modifiers::NONE, Key::ArrowDown),
                    if allow_list_home_end {
                        consume_key_exact(input, Modifiers::NONE, Key::Home)
                    } else {
                        false
                    },
                    if allow_list_home_end {
                        consume_key_exact(input, Modifiers::NONE, Key::End)
                    } else {
                        false
                    },
                    consume_key_exact(input, Modifiers::NONE, Key::PageUp),
                    consume_key_exact(input, Modifiers::NONE, Key::PageDown),
                    consume_key_exact(input, Modifiers::NONE, Key::Escape),
                )
            });
        if cancel {
            self.open = false;
            return None;
        }
        let tip = i18n::text(SEARCH);
        let search_id = ui.make_persistent_id("command-palette-search");
        let search = crate::ui_widgets::pasteable_singleline_with_id(
            ui,
            search_id,
            egui::TextEdit::singleline(&mut self.query)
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
        if self.snippets_load_rx.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.small(
                    RichText::new(i18n::text("msg.db491ef5033fe069"))
                        .color(ui.visuals().weak_text_color()),
                );
            });
        }
        self.ensure_rows(open_tabs, commands);
        if self.cached_rows.is_empty() {
            ui.horizontal(|ui| {
                ui.label(i18n::text(NO_RESULTS));
                if !self.query.is_empty() && ui.button(i18n::text("msg.8965271d3c97c79d")).clicked()
                {
                    self.query.clear();
                    self.selected = 0;
                    search.request_focus();
                }
            });
            return None;
        }
        let last = self.cached_rows.len() - 1;
        self.selected = self.selected.min(last);
        let page_step = ((ui.available_height() / (ui.spacing().interact_size.y + 8.0)).floor()
            as usize)
            .clamp(1, 20);
        let mut moved = false;
        if prev {
            self.selected = self.selected.saturating_sub(1);
            moved = true;
        }
        if next {
            self.selected = (self.selected + 1).min(last);
            moved = true;
        }
        if home {
            self.selected = 0;
            moved = true;
        }
        if end {
            self.selected = last;
            moved = true;
        }
        if page_up {
            self.selected = self.selected.saturating_sub(page_step);
            moved = true;
        }
        if page_down {
            self.selected = (self.selected + page_step).min(last);
            moved = true;
        }
        let mut choice: Option<PaletteAction> = if confirm || confirm_shift {
            match &self.cached_rows[self.selected] {
                PaletteRow::OpenTab(tab_idx) => open_tabs
                    .get(*tab_idx)
                    .map(|tab| PaletteAction::FocusTab(tab.target)),
                PaletteRow::Command(cmd)
                    if !command_allowed_by_policy(*cmd, &crate::enterprise_policy::current()) =>
                {
                    None
                }
                other => self.row_to_action(other, confirm_shift),
            }
        } else {
            None
        };
        let shift_held = ui.input(|i| i.modifiers.shift);
        let mut last_section: Option<SectionKind> = None;
        let scroll_width = ui.available_width().max(1.);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .max_height(ui.available_height().max(1.))
            .show(ui, |ui| {
                ui.set_max_width(scroll_width);
                for index in 0..self.cached_rows.len() {
                    let row = &self.cached_rows[index];
                    let section = row.section();
                    if last_section != Some(section) {
                        if last_section == Some(SectionKind::SavedHosts)
                            && self.cached_saved_total > MAX_RENDERED_SAVED_HOSTS
                        {
                            ui.small(format!(
                                "… +{}",
                                self.cached_saved_total - MAX_RENDERED_SAVED_HOSTS
                            ));
                        }
                        if last_section.is_some() {
                            ui.add_space(4.0);
                        }
                        ui.label(
                            RichText::new(section.title())
                                .small()
                                .strong()
                                .color(ui.visuals().weak_text_color()),
                        );
                        last_section = Some(section);
                    }
                    let selected = index == self.selected;
                    let response = match row {
                        PaletteRow::OpenTab(tab_idx) => {
                            let Some(tab) = open_tabs.get(*tab_idx) else {
                                continue;
                            };
                            let (known_hosts, known_users): (Vec<&str>, Vec<&str>) =
                                match &tab.match_key {
                                    Some(HostMatchKey::Ssh {
                                        host, user, jump, ..
                                    }) => (vec![host.as_str(), jump.as_str()], vec![user.as_str()]),
                                    Some(HostMatchKey::Rdp { host, user, .. })
                                    | Some(HostMatchKey::Vnc { host, user, .. }) => {
                                        (vec![host.as_str()], vec![user.as_str()])
                                    }
                                    Some(HostMatchKey::Port { target, .. }) => {
                                        (vec![target.as_str()], Vec::new())
                                    }
                                    None => (Vec::new(), Vec::new()),
                                };
                            let title = self.mask_text(&tab.title, &known_hosts, &known_users);
                            let subtitle =
                                self.mask_text(&tab.subtitle, &known_hosts, &known_users);
                            draw_palette_row(
                                ui,
                                &title,
                                &subtitle,
                                i18n::text(PHRASE_FOCUS_TAB),
                                tab.is_prod,
                                &self.env_registry,
                                &tab.environment,
                                selected,
                            )
                        }
                        PaletteRow::QuickConnect(target) => {
                            let endpoint = self.mask_text(
                                &target.display_endpoint(),
                                &[target.host.as_str(), target.jump.as_str()],
                                &[target.user.as_str()],
                            );
                            let title = format!("{} · {}", target.protocol_label(), endpoint);
                            let right = if target.password_stripped {
                                i18n::text(PHRASE_PASSWORD_STRIPPED)
                            } else {
                                "Enter"
                            };
                            draw_palette_row(
                                ui,
                                &title,
                                "",
                                right,
                                false,
                                &self.env_registry,
                                "",
                                selected,
                            )
                        }
                        PaletteRow::SavedHost { host_idx, open_tab } => {
                            let Some(record) = self.host_index.record(*host_idx) else {
                                continue;
                            };
                            let known_hosts = [record.host.as_str(), record.jump.as_str()];
                            let known_users = [record.user.as_str()];
                            let name = self.mask_text(&record.name, &known_hosts, &known_users);
                            let subtitle = self.mask_text(
                                &record.display_subtitle(),
                                &known_hosts,
                                &known_users,
                            );
                            let right = if open_tab.is_some() && !shift_held {
                                i18n::text(PHRASE_FOCUS_TAB)
                            } else if record.is_prod {
                                i18n::text(PHRASE_CONNECT_PROD)
                            } else {
                                ""
                            };
                            let resp = draw_palette_row(
                                ui,
                                &name,
                                &subtitle,
                                right,
                                record.is_prod,
                                &self.env_registry,
                                &record.environment,
                                selected,
                            );
                            if open_tab.is_some() {
                                resp.on_hover_text(i18n::text(PHRASE_OPEN_TAB_HINT))
                            } else {
                                resp
                            }
                        }
                        PaletteRow::Snippet {
                            title,
                            subtitle,
                            ..
                        } => {
                            let masked_title = self.mask_text(title, &[], &[]);
                            let masked_subtitle = self.mask_text(subtitle, &[], &[]);
                            draw_palette_row(
                                ui,
                                &masked_title,
                                &masked_subtitle,
                                i18n::text("msg.4f83f48a431a43ff"),
                                false,
                                &self.env_registry,
                                "",
                                selected,
                            )
                        }
                        PaletteRow::Command(command) => {
                            let policy_allowed = command_allowed_by_policy(
                                *command,
                                &crate::enterprise_policy::current(),
                            );
                            let hint = if policy_allowed {
                                command.shortcut_hint()
                            } else {
                                i18n::text("msg.7f4038cdff214ba3")
                            };
                            let subtitle = format!(
                                "{} · {}",
                                i18n::text(command.category_key()),
                                i18n::text(command.action_kind_key()),
                            );
                            draw_palette_row_enabled(
                                ui,
                                command.label(),
                                &subtitle,
                                hint,
                                false,
                                &self.env_registry,
                                "",
                                selected,
                                policy_allowed,
                            )
                        }
                    };
                    if selected && (moved || search.changed()) {
                        response.scroll_to_me(Some(egui::Align::Center));
                    }
                    if response.clicked_by(egui::PointerButton::Primary) {
                        choice = match row {
                            PaletteRow::OpenTab(tab_idx) => open_tabs
                                .get(*tab_idx)
                                .map(|tab| PaletteAction::FocusTab(tab.target)),
                            PaletteRow::Command(cmd)
                                if !command_allowed_by_policy(
                                    *cmd,
                                    &crate::enterprise_policy::current(),
                                ) =>
                            {
                                None
                            }
                            other => self.row_to_action(other, shift_held),
                        };
                    }
                }
            });
        choice
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_palette_row(
    ui: &mut egui::Ui,
    title: &str,
    subtitle: &str,
    right_hint: &str,
    is_prod: bool,
    env_registry: &env_labels::Registry,
    env_raw: &str,
    selected: bool,
) -> egui::Response {
    draw_palette_row_enabled(
        ui,
        title,
        subtitle,
        right_hint,
        is_prod,
        env_registry,
        env_raw,
        selected,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_palette_row_enabled(
    ui: &mut egui::Ui,
    title: &str,
    subtitle: &str,
    right_hint: &str,
    is_prod: bool,
    env_registry: &env_labels::Registry,
    env_raw: &str,
    selected: bool,
    enabled: bool,
) -> egui::Response {
    let mut prepared = egui::Frame::NONE
        .corner_radius(egui::CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(8, 4))
        .begin(ui);
    {
        let ui = &mut prepared.content_ui;
        let inner_width = ui.available_width().max(1.0);
        let row_height = ui.spacing().interact_size.y;
        ui.allocate_ui_with_layout(
            egui::vec2(inner_width, row_height),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                if !right_hint.is_empty() {
                    let prod_connect_hint =
                        is_prod && right_hint == i18n::text(PHRASE_CONNECT_PROD);
                    let hint_color = if prod_connect_hint {
                        Color32::from_rgb(255, 138, 142)
                    } else if enabled {
                        ui.visuals().weak_text_color()
                    } else {
                        ui.visuals().weak_text_color().gamma_multiply(0.55)
                    };
                    let mut text = RichText::new(right_hint).small().color(hint_color);
                    if prod_connect_hint {
                        text = text.strong();
                    }
                    ui.label(text);
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if !env_raw.is_empty() || is_prod {
                        let resolved = if !env_raw.is_empty() {
                            env_registry.resolve(env_raw)
                        } else {
                            env_labels::ResolvedEnvironment::from_built_in(env_labels::BuiltIn::Prod)
                        };
                        let _ = env_labels::draw_badge(ui, &resolved);
                    }
                    let base_title_color = if selected {
                        ui.visuals().strong_text_color()
                    } else {
                        ui.visuals().text_color()
                    };
                    let title_color = if enabled {
                        base_title_color
                    } else {
                        base_title_color.gamma_multiply(0.45)
                    };
                    ui.add(
                        egui::Label::new(RichText::new(title).color(title_color))
                            .truncate()
                            .selectable(false),
                    );
                    if !subtitle.is_empty() {
                        let sub_color = if enabled {
                            ui.visuals().weak_text_color()
                        } else {
                            ui.visuals().weak_text_color().gamma_multiply(0.45)
                        };
                        ui.add(
                            egui::Label::new(RichText::new(subtitle).small().color(sub_color))
                                .truncate()
                                .selectable(false),
                        );
                    }
                });
            },
        );
    }
    let outer_rect = prepared.content_ui.min_rect() + prepared.frame.inner_margin;
    let pointer_hovered = enabled && ui.rect_contains_pointer(outer_rect);
    if selected {
        prepared.frame.fill = ui.visuals().selection.bg_fill;
        prepared.frame.stroke = ui.visuals().selection.stroke;
    } else if pointer_hovered {
        prepared.frame.fill = ui.visuals().widgets.hovered.weak_bg_fill;
        prepared.frame.stroke = ui.visuals().widgets.hovered.bg_stroke;
    } else {
        prepared.frame.fill = Color32::TRANSPARENT;
        prepared.frame.stroke = egui::Stroke::NONE;
    }
    let rendered_resp = prepared.end(ui);
    ui.interact(
        rendered_resp.rect,
        rendered_resp.id.with("palette-row-click"),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    )
}

fn tabs_signature(tabs: &[OpenTabInfo]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    tabs.len().hash(&mut hasher);
    for tab in tabs {
        match tab.target {
            OpenTabTarget::Terminal(id) => (0u8, id).hash(&mut hasher),
            OpenTabTarget::Rdp(id) => (1u8, id).hash(&mut hasher),
            OpenTabTarget::Vnc(id) => (2u8, id).hash(&mut hasher),
        }
        tab.title.hash(&mut hasher);
        tab.environment.hash(&mut hasher);
        tab.is_prod.hash(&mut hasher);
    }
    hasher.finish()
}

fn port_profile_identity(profile: &crate::ports::Profile) -> (String, String, u16) {
    let Ok(value) = serde_json::to_value(profile) else {
        return (String::new(), String::new(), 0);
    };
    let protocol = value["protocol"].as_str().unwrap_or("").to_owned();
    let (target, port) = match protocol.as_str() {
        "Telnet" | "Tcp" => (
            value["host"]
                .as_str()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase(),
            value["port"].as_u64().unwrap_or(0) as u16,
        ),
        _ => (
            value["device"]
                .as_str()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase(),
            0,
        ),
    };
    (protocol, target, port)
}

fn ports_protocol_allowed_by_policy(
    protocol: &str,
    policy: &crate::enterprise_policy::Policy,
) -> bool {
    match protocol {
        "Telnet" | "Tcp" => policy.allow_telnet,
        "Serial" | "NamedPipe" => policy.allow_serial,
        _ => false,
    }
}

fn ftp_profile_allowed_by_policy(
    profile: &crate::ftp_ui::Profile,
    policy: &crate::enterprise_policy::Policy,
) -> bool {
    match profile.protocol {
        crate::ftp_ui::Protocol::Sftp => policy.allow_sftp,
        crate::ftp_ui::Protocol::Ftp => policy.allow_ftp,
    }
}

fn command_allowed_by_policy(
    command: Command,
    policy: &crate::enterprise_policy::Policy,
) -> bool {
    command.allowed_by_policy(policy)
}

fn command_matches(command: Command, terms: &[&str]) -> bool {
    if terms.is_empty() {
        return true;
    }
    let label = command.label().to_lowercase();
    let synonyms = command.synonyms();
    terms
        .iter()
        .all(|term| label.contains(*term) || synonyms.contains(*term))
}



fn terminal_in_running_osc133c(tab: &crate::terminal::Terminal) -> bool {
    let marks = tab.parser.screen().all_prompt_marks();
    let Some((_, last_mark)) = marks.last() else {
        return false;
    };
    if !last_mark.is_output_start()
        || last_mark.is_prompt_after_output()
        || last_mark.exit_code.is_some()
    {
        return false;
    }
    let last_prompt_finished = marks
        .iter()
        .rev()
        .find(|(_, mark)| mark.is_prompt_start())
        .is_some_and(|(_, mark)| mark.exit_code.is_some());
    !last_prompt_finished
        && matches!(
            tab.activity(),
            crate::terminal_activity::TabActivity::Running
                | crate::terminal_activity::TabActivity::NeedsInput
        )
}

#[derive(Default)]
pub(crate) struct ActiveSnippetContextData {
    pub host: Option<String>,
    pub port: Option<u16>,
    pub cwd: Option<String>,
    pub selection: Option<String>,
    pub in_running_process_osc133c: bool,
    pub is_prod: bool,
    pub target_tab_index: Option<usize>,
}

impl ActiveSnippetContextData {
    pub(crate) fn as_snippet_context(&self) -> crate::saved_snippets::SnippetContext<'_> {
        crate::saved_snippets::SnippetContext {
            host: self.host.as_deref(),
            port: self.port,
            cwd: self.cwd.as_deref(),
            selection: self.selection.as_deref(),
            in_running_process_osc133c: self.in_running_process_osc133c,
            is_prod: self.is_prod,
        }
    }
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
        let revision = self.palette_hosts_revision();
        let env_registry = self.appearance.env_registry().clone();
        self.command_palette.set_env_registry(env_registry.clone());
        self.command_palette.set_streamer_mode(self.streamer_mode);
        if !self.command_palette.snippets_loaded
            || self.command_palette.snippet_store != *self.snippets_store_ref()
        {
            self.command_palette
                .set_snippets(self.snippets_store_ref().clone());
        }
        if self.command_palette.host_index.revision() != revision
            || !self.command_palette.host_index.initialized
        {
            let records = self.collect_palette_hosts(&env_registry);
            self.command_palette.sync_hosts(revision, || records);
        }
        let open_tabs = self.collect_open_tabs(&env_registry);
        let policy = crate::enterprise_policy::current();
        let commands: Vec<_> = COMMANDS
            .iter()
            .copied()
            .filter(|command| {
                if policy.hide_disabled_ui {
                    self.command_is_available(*command)
                } else {
                    self.command_runtime_available(*command)
                }
            })
            .collect();
        if let Some(action) = self
            .command_palette
            .show_unified(ctx, &open_tabs, &commands)
        {
            self.run_palette_action(ctx, action);
        }
    }

    fn palette_hosts_revision(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.command_palette.open_generation.hash(&mut hasher);
        self.sessions.len().hash(&mut hasher);
        self.rdp.profiles.len().hash(&mut hasher);
        self.vnc.profiles.len().hash(&mut hasher);
        self.ftp.profiles.len().hash(&mut hasher);
        self.ports.profiles.len().hash(&mut hasher);
        self.s3.transfer_profiles().len().hash(&mut hasher);
        self.network_shares.profiles.len().hash(&mut hasher);
        hasher.finish()
    }

    pub(super) fn other_saved_entry_allowed_by_policy(
        &self,
        kind: saved_connections::Kind,
        index: usize,
        policy: &crate::enterprise_policy::Policy,
    ) -> bool {
        match kind {
            saved_connections::Kind::Ftp => self
                .ftp
                .profiles
                .get(index)
                .is_some_and(|profile| ftp_profile_allowed_by_policy(profile, policy)),
            saved_connections::Kind::S3 => policy.allow_s3,
            saved_connections::Kind::Rdp => policy.allow_rdp,
            saved_connections::Kind::Vnc => policy.allow_vnc,
            saved_connections::Kind::Ports => self.ports.profiles.get(index).is_some_and(|profile| {
                let (protocol, _, _) = port_profile_identity(profile);
                ports_protocol_allowed_by_policy(&protocol, policy)
            }),
            saved_connections::Kind::Smb => policy.allow_smb,
            saved_connections::Kind::Nfs => policy.allow_nfs,
            saved_connections::Kind::Launcher | saved_connections::Kind::Tunnel => true,
        }
    }

    fn other_saved_match_key(
        &self,
        kind: saved_connections::Kind,
        index: usize,
    ) -> Option<HostMatchKey> {
        match kind {
            saved_connections::Kind::Rdp => self.rdp.profiles.get(index).map(|p| HostMatchKey::Rdp {
                host: p.host.trim().to_ascii_lowercase(),
                port: p.port,
                domain: p.domain.trim().to_ascii_lowercase(),
                user: p.username.trim().to_ascii_lowercase(),
            }),
            saved_connections::Kind::Vnc => self.vnc.profiles.get(index).map(|p| HostMatchKey::Vnc {
                host: p.host.trim().to_ascii_lowercase(),
                port: p.port,
                user: p.username.trim().to_ascii_lowercase(),
            }),
            saved_connections::Kind::Ports => self.ports.profiles.get(index).and_then(|p| {
                let (protocol, target, port) = port_profile_identity(p);
                (!protocol.is_empty() && !target.is_empty()).then_some(HostMatchKey::Port {
                    protocol,
                    target,
                    port,
                })
            }),
            _ => None,
        }
    }

    fn collect_palette_hosts(&self, env_registry: &env_labels::Registry) -> Vec<PaletteHostRecord> {
        let mut records = Vec::with_capacity(self.sessions.len() + 16);
        let policy = crate::enterprise_policy::current();
        if policy.allow_ssh {
            for (index, profile) in self.sessions.iter().enumerate() {
                let env_str = profile.environment.clone();
                let is_prod = env_registry.is_prod(&env_str);
                let match_key = Some(HostMatchKey::Ssh {
                    host: profile.host.trim().to_ascii_lowercase(),
                    port: profile.port,
                    user: profile.user.trim().to_owned(),
                    jump: profile.jump.trim().to_owned(),
                });
                records.push(PaletteHostRecord {
                    kind: PaletteHostKind::Ssh,
                    index,
                    name: profile.name.clone(),
                    host: profile.host.clone(),
                    user: profile.user.clone(),
                    port: profile.port,
                    jump: profile.jump.clone(),
                    group: profile.group.clone(),
                    protocol: "SSH",
                    environment: env_str,
                    is_prod,
                    detail: String::new(),
                    match_key,
                });
            }
        }
        for entry in self.other_saved_entries() {
            if !self.other_saved_entry_allowed_by_policy(entry.kind, entry.index, &policy) {
                continue;
            }
            let env_str = entry.environment.clone();
            let is_prod = env_registry.is_prod(&env_str);
            let match_key = self.other_saved_match_key(entry.kind, entry.index);
            let (host, user, port, protocol) = match entry.kind {
                saved_connections::Kind::Rdp => self
                    .rdp
                    .profiles
                    .get(entry.index)
                    .map(|p| (p.host.clone(), p.username.clone(), p.port, "RDP"))
                    .unwrap_or((entry.address, String::new(), 0, entry.kind.label())),
                saved_connections::Kind::Vnc => self
                    .vnc
                    .profiles
                    .get(entry.index)
                    .map(|p| (p.host.clone(), p.username.clone(), p.port, "VNC"))
                    .unwrap_or((entry.address, String::new(), 0, entry.kind.label())),
                saved_connections::Kind::Ftp => self
                    .ftp
                    .profiles
                    .get(entry.index)
                    .map(|p| (p.host.clone(), p.user.clone(), p.port, p.protocol_label()))
                    .unwrap_or((entry.address, String::new(), 0, entry.kind.label())),
                _ => (entry.address, String::new(), 0, entry.kind.label()),
            };
            records.push(PaletteHostRecord {
                kind: PaletteHostKind::Other(entry.kind),
                index: entry.index,
                name: entry.name,
                host,
                user,
                port,
                jump: String::new(),
                group: entry.group,
                protocol,
                environment: env_str,
                is_prod,
                detail: entry.detail,
                match_key,
            });
        }
        records
    }

    fn collect_open_tabs(&self, env_registry: &env_labels::Registry) -> Vec<OpenTabInfo> {
        let mut tabs = Vec::with_capacity(self.tabs.len() + 8);
        for tab in &self.tabs {
            let title = tab.tab_title().into_owned();
            let environment = tab.environment().to_owned();
            let is_prod = env_registry.is_prod(&environment);
            let (subtitle, match_key) = if let Some(profile) = tab.ssh_profile_for_navigation() {
                let sub = format!("{}@{}:{}", profile.user, profile.host, profile.port);
                let key = (!tab.ended).then(|| HostMatchKey::Ssh {
                    host: profile.host.trim().to_ascii_lowercase(),
                    port: profile.port,
                    user: profile.user.trim().to_owned(),
                    jump: profile.jump.trim().to_owned(),
                });
                (sub, key)
            } else if let Some(crate::workspace_tabs::Tab::Port(profile)) = tab.workspace_tab() {
                let sub = profile.preview();
                let (protocol, target, port) = port_profile_identity(&profile);
                let key = (!tab.ended && !protocol.is_empty() && !target.is_empty()).then_some(
                    HostMatchKey::Port {
                        protocol,
                        target,
                        port,
                    },
                );
                (sub, key)
            } else {
                (String::new(), None)
            };
            tabs.push(OpenTabInfo {
                target: OpenTabTarget::Terminal(tab.id),
                title,
                subtitle,
                environment,
                is_prod,
                match_key,
            });
        }
        for (rdp_id, title, disconnected, environment) in self.rdp.tab_entries() {
            let is_prod = env_registry.is_prod(&environment);
            let (subtitle, match_key) = match self.rdp.client_target(rdp_id) {
                Some((host, port, domain, user)) => {
                    let sub = if host.is_empty() {
                        "RDP".into()
                    } else {
                        format!("RDP · {host}:{port}")
                    };
                    let key = (!disconnected).then(|| HostMatchKey::Rdp {
                        host: host.trim().to_ascii_lowercase(),
                        port,
                        domain: domain.trim().to_ascii_lowercase(),
                        user: user.trim().to_ascii_lowercase(),
                    });
                    (sub, key)
                }
                None => ("RDP".into(), None),
            };
            tabs.push(OpenTabInfo {
                target: OpenTabTarget::Rdp(rdp_id),
                title,
                subtitle,
                environment,
                is_prod,
                match_key,
            });
        }
        for (vnc_id, title, disconnected, environment, host, port, user) in self.vnc.open_tab_entries()
        {
            let is_prod = env_registry.is_prod(&environment);
            let subtitle = if host.is_empty() {
                "VNC".into()
            } else {
                format!("VNC · {host}:{port}")
            };
            let match_key = (!disconnected).then(|| HostMatchKey::Vnc {
                host: host.trim().to_ascii_lowercase(),
                port,
                user: user.trim().to_ascii_lowercase(),
            });
            tabs.push(OpenTabInfo {
                target: OpenTabTarget::Vnc(vnc_id),
                title,
                subtitle,
                environment,
                is_prod,
                match_key,
            });
        }
        tabs
    }

    fn run_palette_action(&mut self, ctx: &Context, action: PaletteAction) {
        match action {
            PaletteAction::FocusTab(OpenTabTarget::Terminal(tab_id)) => {
                if let Some(idx) = self.tabs.iter().position(|tab| tab.id == tab_id) {
                    self.tabs[idx].mark_output_read();
                    self.tabs[idx].reconnected_attention = false;
                    if self.detached_tabs.contains(&tab_id) {
                        ui_dialogs::focus_existing_dialog(
                            ctx,
                            Id::unique(("detached-terminal-window", tab_id)),
                        );
                    } else {
                        if self.active_rdp_tab.is_some() {
                            self.rdp.release_all_input();
                        }
                        self.active_rdp_tab = None;
                        self.selected = idx;
                        let input_id = Self::terminal_input_id(&self.tabs[idx]);
                        ctx.memory_mut(|m| m.request_focus(input_id));
                    }
                }
            }
            PaletteAction::FocusTab(OpenTabTarget::Rdp(rdp_id)) => {
                let entries = self.rdp.tab_entries();
                if let Some(idx) = entries.iter().position(|(id, _, _, _)| *id == rdp_id) {
                    if self.detached_rdp_tabs.contains(&rdp_id) {
                        ui_dialogs::focus_existing_dialog(
                            ctx,
                            Id::unique(("detached-rdp-window", rdp_id)),
                        );
                    } else {
                        self.rdp.select_client(idx);
                        self.active_rdp_tab = Some(rdp_id);
                    }
                }
            }
            PaletteAction::FocusTab(OpenTabTarget::Vnc(vnc_id)) => {
                let _ = self.vnc.focus_client_by_id(ctx, vnc_id);
            }
            PaletteAction::QuickConnect(target) => {
                self.launch_quick_target(ctx, target);
            }
            PaletteAction::ConnectSaved {
                kind,
                index,
                force_new_tab,
            } => match kind {
                PaletteHostKind::Ssh => {
                    let policy = crate::enterprise_policy::current();
                    if !policy.allow_ssh {
                        self.error = crate::i18n::text("msg.596ebff47c93b467").into();
                        return;
                    }
                    let Some(profile) = self.sessions.get(index).cloned() else {
                        return;
                    };
                    if !force_new_tab {
                        let key = (
                            profile.host.trim().to_ascii_lowercase(),
                            profile.port,
                            profile.user.trim().to_owned(),
                            profile.jump.trim().to_owned(),
                        );
                        if let Some(tab_id) = self.tabs.iter().find_map(|tab| {
                            let p = tab.ssh_profile_for_navigation()?;
                            (!tab.ended
                                && p.host.trim().to_ascii_lowercase() == key.0
                                && p.port == key.1
                                && p.user.trim() == key.2
                                && p.jump.trim() == key.3)
                                .then_some(tab.id)
                        }) {
                            self.run_palette_action(
                                ctx,
                                PaletteAction::FocusTab(OpenTabTarget::Terminal(tab_id)),
                            );
                            return;
                        }
                    }
                    self.saved_ssh_queue.push_back(profile);
                }
                PaletteHostKind::Other(saved_kind) => {
                    let policy = crate::enterprise_policy::current();
                    if !self.other_saved_entry_allowed_by_policy(saved_kind, index, &policy) {
                        self.error = crate::i18n::text("msg.596ebff47c93b467").into();
                        return;
                    }
                    if !force_new_tab {
                        if let Some(wanted) = self.other_saved_match_key(saved_kind, index) {
                            let env_registry = self.appearance.env_registry().clone();
                            let open_tabs = self.collect_open_tabs(&env_registry);
                            if let Some(target) = open_tabs
                                .iter()
                                .find(|tab| tab.match_key.as_ref() == Some(&wanted))
                                .map(|tab| tab.target)
                            {
                                self.run_palette_action(ctx, PaletteAction::FocusTab(target));
                                return;
                            }
                        }
                    }
                    if saved_kind == saved_connections::Kind::S3
                        && self.s3.has_active_connection()
                    {
                        open_window(
                            ctx,
                            &mut self.s3.visible,
                            ui_dialogs::Window::new("msg.1b651a3d59685c51"),
                        );
                    }
                    if let Some(entry) = self
                        .other_saved_entries()
                        .into_iter()
                        .find(|e| e.kind == saved_kind && e.index == index)
                    {
                        self.saved_launch_queue.push_back((
                            entry,
                            false,
                            self.vault.cancellation_epoch(),
                        ));
                    }
                }
            },
            PaletteAction::InsertSnippet { id, template } => {
                let entry_opt = self
                    .snippets_store_ref()
                    .entries
                    .iter()
                    .chain(self.command_palette.snippet_store.entries.iter())
                    .find(|entry| entry.id == id)
                    .cloned();
                let params = crate::saved_snippets::parse_template_params(&template);
                let has_secret_params = entry_opt
                    .as_ref()
                    .is_some_and(crate::saved_snippets::SnippetEntry::has_secret_params)
                    || params.iter().any(|param| param.is_secret);
                if !params.is_empty() || has_secret_params {
                    self.open_snippet_in_library(ctx, id);
                    return;
                }
                let ctx_data = self.capture_active_snippet_context();
                let sctx = ctx_data.as_snippet_context();
                let empty_values = std::collections::BTreeMap::new();
                let rendered = match &entry_opt {
                    Some(entry) => {
                        crate::saved_snippets::render_snippet_entry(entry, &empty_values, &sctx)
                    }
                    None => {
                        crate::saved_snippets::render_snippet(&template, &empty_values, &sctx)
                    }
                };
                match rendered {
                    Ok(rendered) => {
                        let insertion = crate::saved_snippets::prepare_terminal_insertion(
                            &rendered,
                            false,
                            &sctx,
                        );
                        if insertion.requires_confirmation
                            || insertion.risk == crate::saved_snippets::SnippetRisk::High
                        {
                            self.open_snippet_in_library(ctx, id);
                            return;
                        }
                        if let Some(tab_idx) = ctx_data.target_tab_index {
                            self.request_terminal_paste_for(tab_idx, insertion.payload, false);
                        } else {
                            self.error = crate::i18n::text("msg.2c25291a9fd0d547").into();
                        }
                    }
                    Err(error) => {
                        self.error = error.to_string();
                    }
                }
            }
            PaletteAction::Command(command) => self.run_command(ctx, command),
        }
    }

    pub(crate) fn launch_quick_target(&mut self, ctx: &Context, target: QuickTarget) {
        let policy = crate::enterprise_policy::current();
        if !target.protocol.is_allowed_by_policy(&policy) {
            self.error = crate::i18n::text("msg.596ebff47c93b467").into();
            return;
        }
        match target.protocol {
            QuickProtocol::Ssh => {
                if let Some(session) = target.to_ssh_session() {
                    self.open(Some(session));
                }
            }
            QuickProtocol::Sftp => {
                if let Some(profile) = target.to_sftp_profile() {
                    if profile.user.trim().is_empty() {
                        self.ftp.open_quick_connect(ctx, profile);
                    } else {
                        let mut empty_password = zeroize::Zeroizing::new(String::new());
                        if let Err(error) = self.files.open_file_connection(
                            &profile,
                            &mut empty_password,
                            self.ssh_agent.socket(),
                        ) {
                            self.error = error.to_string();
                        }
                    }
                }
            }
            QuickProtocol::Telnet => {
                if let Some(profile) = target.to_telnet_profile() {
                    let idx = self.tabs.len();
                    match self.ports.restore(profile, idx) {
                        Ok(Some(opened)) => {
                            self.push_terminal(opened.terminal);
                        }
                        Ok(None) => {}
                        Err(error) => self.error = error.to_string(),
                    }
                }
            }
            QuickProtocol::Rdp => {
                let (target_domain, target_user) = match target.user.split_once('\\') {
                    Some((d, u)) => (d.trim(), u.trim()),
                    None => ("", target.user.trim()),
                };
                let matched_idx = self.rdp.profiles.iter().position(|p| {
                    p.host.trim().eq_ignore_ascii_case(target.host.trim())
                        && p.port == target.port
                        && (target.user.is_empty()
                            || (p.username.trim().eq_ignore_ascii_case(target_user)
                                && (target_domain.is_empty()
                                    || p.domain.trim().eq_ignore_ascii_case(target_domain))))
                });
                if let Some(entry) = matched_idx.and_then(|idx| {
                    self.rdp
                        .saved_entries()
                        .into_iter()
                        .find(|e| e.index == idx)
                }) {
                    self.saved_launch_queue
                        .push_back((entry, false, self.vault.cancellation_epoch()));
                } else if let Some(profile) = target.to_rdp_profile() {
                    self.rdp.open_quick_connect(ctx, profile);
                }
            }
            QuickProtocol::Vnc => {
                let matched_idx = self.vnc.profiles.iter().position(|p| {
                    p.host.trim().eq_ignore_ascii_case(target.host.trim())
                        && p.port == target.port
                        && (target.user.is_empty()
                            || p.username.trim().eq_ignore_ascii_case(target.user.trim()))
                });
                if let Some(entry) = matched_idx.and_then(|idx| {
                    self.vnc
                        .saved_entries()
                        .into_iter()
                        .find(|e| e.index == idx)
                }) {
                    self.saved_launch_queue
                        .push_back((entry, false, self.vault.cancellation_epoch()));
                } else if let Some(profile) = target.to_vnc_profile() {
                    self.vnc.open_quick_connect(ctx, profile);
                }
            }
        }
    }

    pub(crate) fn attached_selected_terminal(&self) -> Option<&crate::terminal::Terminal> {
        if self.rdp_tab_active() {
            return None;
        }
        self.tabs
            .get(self.selected)
            .filter(|tab| !self.detached_tabs.contains(&tab.id))
    }

    pub(crate) fn capture_active_snippet_context(&mut self) -> ActiveSnippetContextData {
        if self.rdp_tab_active() {
            return ActiveSnippetContextData::default();
        }
        let env_registry = self.appearance.env_registry().clone();
        let bidi_pref = self.appearance.terminal_bidi();
        let selected = self.selected;
        let Some(tab) = self.tabs.get_mut(selected) else {
            return ActiveSnippetContextData::default();
        };
        let is_prod = env_registry.is_prod(tab.environment());
        let (host, port) = tab
            .ssh_profile_for_navigation()
            .map(|prof| (Some(prof.host.clone()), Some(prof.port)))
            .unwrap_or((None, None));
        let cwd = tab
            .shell_directory()
            .and_then(|dir| dir.path().map(str::to_owned))
            .or_else(|| {
                crate::terminal_directory::parse_osc_title_cwd(
                    &tab.parser.callbacks().title,
                    host.as_deref(),
                )
            });
        let alt_screen = tab.parser.screen().alternate_screen();
        let selection = tab.selected_text(bidi_pref && !alt_screen);
        let in_running_process_osc133c = terminal_in_running_osc133c(tab);
        let target_tab_index = (!tab.ended).then_some(selected);
        ActiveSnippetContextData {
            host,
            port,
            cwd,
            selection,
            in_running_process_osc133c,
            is_prod,
            target_tab_index,
        }
    }

    fn open_snippet_in_library(&mut self, ctx: &Context, id: String) {
        self.open_snippets_for_active_target(ctx);
        self.snippets_ui.clear_param_values();
        self.snippets_ui.selected_id = Some(id);
        self.snippets_ui.editor_open = false;
        self.snippets_ui.confirm_delete_id = None;
        self.snippets_ui.confirm_high_risk = false;
        self.snippets_ui.error.clear();
    }

    fn command_runtime_available(&self, command: Command) -> bool {
        match command {
            Command::Explorer => self.ssh_explorer_available(),
            Command::ReopenClosedTab => !self.closed_tabs.is_empty(),
            Command::CopyLastCommandOutput => self
                .attached_selected_terminal()
                .and_then(|tab| tab.last_command_output())
                .is_some(),
            Command::ToggleCopyMode => self.attached_selected_terminal().is_some(),
            Command::PasteWithPreview => self
                .attached_selected_terminal()
                .is_some_and(|tab| !tab.ended),
            Command::PortForwards => self
                .attached_selected_terminal()
                .is_some_and(|tab| tab.ssh_authenticated()),
            Command::ZoomSplitPane => self.active_split_pane_index().is_some(),
            Command::Smb => self
                .network_shares
                .can_open(crate::network_shares::Protocol::Smb),
            Command::Nfs => self.network_shares.can_open_nfs(),
            Command::LockVault => self.vault.is_unlocked(),
            Command::Setting(Setting::IncidentReport) => !self.tabs.is_empty(),
            Command::Setting(Setting::PortForwards) => self
                .attached_selected_terminal()
                .is_some_and(|tab| tab.ssh_authenticated()),
            Command::Setting(Setting::Notices) => crate::find_third_party_notices().is_some(),
            Command::Setting(Setting::ResetClosePrompt) => self.close_preference.is_some(),
            _ => true,
        }
    }

    fn command_is_available(&self, command: Command) -> bool {
        let policy = crate::enterprise_policy::current();
        if !command_allowed_by_policy(command, &policy) {
            return false;
        }
        self.command_runtime_available(command)
    }

    pub(crate) fn run_command(&mut self, ctx: &Context, command: Command) {
        let _ = self.try_run_command(ctx, command);
    }

    pub(crate) fn try_run_command(
        &mut self,
        ctx: &Context,
        command: Command,
    ) -> Result<(), String> {
        let policy = crate::enterprise_policy::current();
        if !command_allowed_by_policy(command, &policy) {
            let err = crate::i18n::text(if command == Command::WinRm {
                "msg.be603e8802af4e2c"
            } else {
                "msg.596ebff47c93b467"
            })
            .to_owned();
            self.error = err.clone();
            return Err(err);
        }
        if !self.command_runtime_available(command) {
            let err = crate::i18n::text("msg.2c25291a9fd0d547").to_owned();
            self.error = err.clone();
            return Err(err);
        }
        self.execute_command(ctx, command);
        Ok(())
    }

    fn execute_command(&mut self, ctx: &Context, command: Command) {
        let policy = crate::enterprise_policy::current();
        use Command::*;
        let (visible, window) = match command {
            Terminal => return self.open(None),
            Ssh => return self.new_session(),
            Ftp => (
                &mut self.ftp.visible,
                ui_dialogs::Window::new("msg.a4303f9e40ad0869")
                    .id(Id::unique("file-connection-editor")),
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
            WinRm => {
                if !policy.allow_winrm {
                    self.error = crate::i18n::text("msg.be603e8802af4e2c").into();
                    return;
                }
                (
                    &mut self.winrm.open,
                    ui_dialogs::Window::new("msg.a84920d37bc8ffb1").id(Id::unique("winrm-connect")),
                )
            }
            Serial => (
                &mut self.ports.visible,
                ui_dialogs::Window::new("msg.6f0720f9f58bc9f2"),
            ),
            Servers => (
                &mut self.servers.visible,
                ui_dialogs::Window::new("msg.28af2c489a8b3957"),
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
            RunOnHosts => {
                self.open_run_on_hosts_for_sessions(self.sessions.clone());
                return;
            }
            ReopenClosedTab => {
                self.reopen_closed_tab();
                return;
            }
            CopyLastCommandOutput => {
                if let Some(output) = self
                    .attached_selected_terminal()
                    .and_then(|tab| tab.last_command_output())
                {
                    crate::ui_widgets::copy_text_with_toast(ctx, output);
                }
                return;
            }
            Snippets => {
                self.open_snippets_for_active_target(ctx);
                return;
            }
            HostTools => {
                self.open_host_tools_for_active_target(ctx);
                return;
            }
            PortForwards => {
                self.open_port_forwards_for_active_target(ctx);
                return;
            }
            StandaloneTunnels => (
                &mut self.tunnels.visible,
                ui_dialogs::Window::new("msg.234f173aaf851294"),
            ),
            StreamerMode => {
                self.streamer_mode.enabled = !self.streamer_mode.enabled;
                return;
            }
            AsciicastPlayer => (
                &mut self.asciicast_player_visible,
                ui_dialogs::Window::new("msg.25a2993b836f16a4")
                    .id(Id::unique("asciicast-player-window")),
            ),
            ExportDiagnosticZip => {
                self.export_diagnostic_bundle();
                return;
            }
            ToggleCopyMode => {
                if !self.rdp_tab_active() {
                    if let Some(tab) = self.tabs.get_mut(self.selected) {
                        if !self.detached_tabs.contains(&tab.id) {
                            tab.toggle_copy_mode();
                        }
                    }
                }
                return;
            }
            ZoomSplitPane => {
                if let Some(pane) = self.active_split_pane_index() {
                    self.toggle_active_pane_zoom(pane);
                }
                return;
            }
            PasteWithPreview => {
                if let Some(tab) = self.attached_selected_terminal() {
                    let tab_id = tab.id;
                    let broadcast = self.broadcast && self.multiple_live_terminals();
                    self.start_clipboard_intake_with_preview_for_tab(ctx, tab_id, broadcast);
                }
                return;
            }
            DecisionTopic(topic) => {
                self.open_remembered_decisions(ctx, Some(topic));
                return;
            }
            LockVault => {
                self.vault.lock();
                return;
            }
            Setting(setting) => {
                let window = ui_dialogs::Window::new(setting.key());
                match setting {
                    crate::navigation_menu::Setting::Appearance
                    | crate::navigation_menu::Setting::Language => {
                        self.appearance.open_setup();
                        if let Some(id) = self.appearance.setup_window_id() {
                            return window.id(egui::Id::unique(id)).focus_existing(ctx);
                        }
                        return window.focus_existing(ctx);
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
                    crate::navigation_menu::Setting::KnownHosts => {
                        self.known_hosts.open();
                        return ui_dialogs::Window::new("msg.45c0ac83a98580ef")
                            .id(Id::unique("known-hosts-manager"))
                            .focus_existing(ctx);
                    }
                    crate::navigation_menu::Setting::TrustedCerts => {
                        self.cert_trust_ui.open_modal_all();
                        return;
                    }
                    crate::navigation_menu::Setting::Agent => (&mut self.ssh_agent.visible, window),
                    crate::navigation_menu::Setting::AgentControl => {
                        self.agent_settings_window.open(&self.agent_config);
                        return ui_dialogs::Window::new(
                            crate::agent_settings_ui::I18N_AGENT_WINDOW_TITLE,
                        )
                        .id(Id::unique(
                            crate::agent_settings_ui::AGENT_SETTINGS_WINDOW_KEY,
                        ))
                        .focus_existing(ctx);
                    }
                    crate::navigation_menu::Setting::Proxy => {
                        (&mut self.network_proxy.open, window)
                    }
                    crate::navigation_menu::Setting::Tunnels => {
                        return self.execute_command(ctx, StandaloneTunnels);
                    }
                    crate::navigation_menu::Setting::PortForwards => {
                        return self.execute_command(ctx, PortForwards);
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
                        ui_dialogs::Window::new("msg.de885e7fab91760a").id(Id::unique("ai-settings")),
                    ),
                    crate::navigation_menu::Setting::AiAgentGuide => {
                        self.ai_agent_guide_window.open();
                        return ui_dialogs::Window::new(
                            crate::agent_settings_ui::I18N_AI_AGENT_GUIDE_TITLE,
                        )
                        .id(Id::unique(crate::agent_settings_ui::AI_AGENT_GUIDE_WINDOW_KEY))
                        .focus_existing(ctx);
                    }
                    crate::navigation_menu::Setting::Snippets => {
                        return self.execute_command(ctx, Snippets);
                    }
                    crate::navigation_menu::Setting::OutputTriggers => (
                        &mut self.output_triggers_visible,
                        window.id(Id::unique("output-triggers-window")),
                    ),
                    crate::navigation_menu::Setting::HostTools => {
                        return self.execute_command(ctx, HostTools);
                    }
                    crate::navigation_menu::Setting::AsciicastPlayer => {
                        return self.execute_command(ctx, AsciicastPlayer);
                    }
                    crate::navigation_menu::Setting::SummonHotkey => (
                        &mut self.summon_hotkey_visible,
                        window.id(Id::unique("summon-hotkey-window")),
                    ),
                    crate::navigation_menu::Setting::StreamerMode => {
                        return self.execute_command(ctx, StreamerMode);
                    }
                    crate::navigation_menu::Setting::Log => {
                        (&mut self.connection_error_log.visible, window)
                    }
                    crate::navigation_menu::Setting::IncidentReport => {
                        self.build_and_open_incident_report(ctx);
                        return;
                    }
                    crate::navigation_menu::Setting::DiagnosticBundle => {
                        return self.execute_command(ctx, ExportDiagnosticZip);
                    }
                    crate::navigation_menu::Setting::Notices => {
                        if let Some(path) = crate::find_third_party_notices() {
                            if let Err(error) = open::that_detached(path) {
                                self.error =
                                    crate::tr_format!("msg.8f85e72ad2abf9a6", error = error);
                            }
                        }
                        return;
                    }
                    crate::navigation_menu::Setting::CheckUpdates => {
                        #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
                        self.app_update.check_now(ctx);
                        return;
                    }
                    crate::navigation_menu::Setting::RememberedDecisions => {
                        self.open_remembered_decisions(ctx, None);
                        return;
                    }
                    crate::navigation_menu::Setting::ResetClosePrompt => {
                        match self.close_preference_snapshot.save(
                            "application-close.json",
                            &None::<crate::ClosePreference>,
                        ) {
                            Ok(()) => self.close_preference = None,
                            Err(error) => self.error = error.to_string(),
                        }
                        return;
                    }
                }
            }
        };
        open_window(ctx, visible, window);
    }
}




