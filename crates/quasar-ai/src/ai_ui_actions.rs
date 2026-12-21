use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

const MAX_REMOTE_PATH_BYTES: usize = 1024;
const MAX_LAYOUT_BYTES: usize = 32;

pub const I18N_AI_UI_ACTION_OPEN_EXPLORER: &str = "msg.a0b9b0276e58fc2f";
pub const I18N_AI_UI_ACTION_OPEN_EXPLORER_PATH: &str = "msg.bd50fd763f9f1202";
pub const I18N_AI_UI_ACTION_OPEN_FILE: &str = "msg.a7772716201661b3";
pub const I18N_AI_UI_ACTION_OPEN_TOOL: &str = "msg.a00a3e8466437b85";
pub const I18N_AI_UI_ACTION_SET_SPLIT: &str = "msg.63d32366ed367750";
pub const I18N_AI_UI_ACTION_RESET_SPLIT: &str = "msg.4277c175001dbffe";
pub const I18N_AI_UI_ACTION_FOCUS_TAB: &str = "msg.dfb8a876c416a2c6";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SafeAiTool {
    Ping,
    Traceroute,
    PortForwards,
    HostTools,
    Files,
    Snippets,
    NetworkDiagnostics,
}

impl SafeAiTool {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ping => "ping",
            Self::Traceroute => "traceroute",
            Self::PortForwards => "port_forwards",
            Self::HostTools => "host_tools",
            Self::Files => "files",
            Self::Snippets => "snippets",
            Self::NetworkDiagnostics => "network_diagnostics",
        }
    }

    pub fn technical_name(self) -> &'static str {
        match self {
            Self::Ping => "ICMP Ping",
            Self::Traceroute => "Traceroute",
            Self::PortForwards => "SSH Port Forwards",
            Self::HostTools => "SSH Host Tools",
            Self::Files => "File Manager",
            Self::Snippets => "Snippets",
            Self::NetworkDiagnostics => "Network Diagnostics",
        }
    }

    pub fn allowed_by_policy(self, policy: &quasar_base::enterprise_policy::Policy) -> bool {
        match self {
            Self::Ping => policy.allow_ping,
            Self::Traceroute => policy.allow_traceroute,
            Self::PortForwards => policy.allow_ssh,
            Self::HostTools => policy.allow_ssh,
            Self::Files => policy.allow_sftp,
            Self::Snippets => policy.allow_ssh,
            Self::NetworkDiagnostics => {
                policy.allow_ping || policy.allow_traceroute || policy.allow_network_scanner
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AiUiAction {
    OpenSshExplorer {
        #[serde(default)]
        path: Option<String>,
    },
    OpenFileInEditor {
        remote_path: String,
    },
    OpenTool {
        tool: SafeAiTool,
    },
    SetSplitLayout {
        layout: String,
    },
    ResetSplit,
    FocusTab {
        tab_id: u64,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum AiUiActionWire {
    OpenSshExplorer {
        #[serde(default)]
        path: Option<String>,
    },
    OpenFileInEditor {
        remote_path: String,
    },
    OpenTool {
        tool: SafeAiTool,
    },
    SetSplitLayout {
        layout: String,
    },
    ResetSplit {},
    FocusTab {
        tab_id: u64,
    },
}

impl<'de> Deserialize<'de> for AiUiAction {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        match AiUiActionWire::deserialize(deserializer)? {
            AiUiActionWire::OpenSshExplorer { path } => Ok(Self::OpenSshExplorer { path }),
            AiUiActionWire::OpenFileInEditor { remote_path } => {
                Ok(Self::OpenFileInEditor { remote_path })
            }
            AiUiActionWire::OpenTool { tool } => Ok(Self::OpenTool { tool }),
            AiUiActionWire::SetSplitLayout { layout } => Ok(Self::SetSplitLayout { layout }),
            AiUiActionWire::ResetSplit {} => Ok(Self::ResetSplit),
            AiUiActionWire::FocusTab { tab_id } => Ok(Self::FocusTab { tab_id }),
        }
    }
}

pub fn canonical_split_layout(layout: &str) -> Option<&'static str> {
    match layout {
        "auto" => Some("auto"),
        "side_by_side" | "horizontal" => Some("side_by_side"),
        "stacked" | "vertical" => Some("stacked"),
        "one_plus_two" | "1+2" => Some("one_plus_two"),
        "two_plus_one" | "2+1" => Some("two_plus_one"),
        "grid_2x2" | "grid" | "2x2" => Some("grid_2x2"),
        _ => None,
    }
}

fn is_forbidden_char(ch: char) -> bool {
    ch == '\0'
        || ch.is_control()
        || matches!(
            ch,
            '\u{00ad}'
                | '\u{061c}'
                | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'
                | '\u{2066}'..='\u{2069}'
                | '\u{feff}'
        )
}

fn sanitize_summary_text(text: &str) -> String {
    text.chars().filter(|ch| !is_forbidden_char(*ch)).collect()
}

fn validate_safe_remote_path(path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Err("remote path must not be empty".into());
    }
    if path.len() > MAX_REMOTE_PATH_BYTES {
        return Err("remote path exceeds length limit".into());
    }
    if path.trim() != path {
        return Err("remote path must not have leading or trailing whitespace".into());
    }
    if path.chars().any(is_forbidden_char) {
        return Err("remote path contains forbidden control or invisible characters".into());
    }
    if path
        .split(['/', '\\'])
        .any(|segment| segment.trim() == "..")
    {
        return Err("remote path traversal is forbidden".into());
    }
    Ok(())
}

pub fn validate_ai_ui_action(
    action: &AiUiAction,
    policy: &quasar_base::enterprise_policy::Policy,
) -> Result<(), String> {
    if !policy.allow_ai_assistant || policy.is_airgapped() {
        return Err("AI assistant UI actions are disabled by policy".into());
    }
    match action {
        AiUiAction::OpenSshExplorer { path } => {
            if !policy.allow_ssh || !policy.allow_sftp {
                return Err("SSH file explorer is disabled by policy".into());
            }
            if let Some(path) = path {
                validate_safe_remote_path(path)?;
            }
            Ok(())
        }
        AiUiAction::OpenFileInEditor { remote_path } => {
            if !policy.allow_ssh || !policy.allow_sftp {
                return Err("remote file editor is disabled by policy".into());
            }
            validate_safe_remote_path(remote_path)
        }
        AiUiAction::OpenTool { tool } => {
            if !tool.allowed_by_policy(policy) {
                return Err(format!("tool '{}' is disabled by policy", tool.as_str()));
            }
            Ok(())
        }
        AiUiAction::SetSplitLayout { layout } => {
            if layout.is_empty() || layout.len() > MAX_LAYOUT_BYTES {
                return Err("invalid split layout".into());
            }
            if layout.chars().any(is_forbidden_char) {
                return Err("split layout contains forbidden characters".into());
            }
            if canonical_split_layout(layout).is_none() {
                return Err("unsupported split layout".into());
            }
            Ok(())
        }
        AiUiAction::ResetSplit => Ok(()),
        AiUiAction::FocusTab { tab_id } => {
            if *tab_id == 0 {
                return Err("tab_id must be greater than zero".into());
            }
            Ok(())
        }
    }
}

pub fn describe_ai_ui_action(action: &AiUiAction) -> String {
    match action {
        AiUiAction::OpenSshExplorer { path: Some(path) } => {
            format!(
                "{}: {}",
                crate::i18n::text(I18N_AI_UI_ACTION_OPEN_EXPLORER_PATH),
                sanitize_summary_text(path)
            )
        }
        AiUiAction::OpenSshExplorer { path: None } => {
            crate::i18n::text(I18N_AI_UI_ACTION_OPEN_EXPLORER).to_owned()
        }
        AiUiAction::OpenFileInEditor { remote_path } => {
            format!(
                "{}: {}",
                crate::i18n::text(I18N_AI_UI_ACTION_OPEN_FILE),
                sanitize_summary_text(remote_path)
            )
        }
        AiUiAction::OpenTool { tool } => {
            format!(
                "{}: {}",
                crate::i18n::text(I18N_AI_UI_ACTION_OPEN_TOOL),
                tool.technical_name()
            )
        }
        AiUiAction::SetSplitLayout { layout } => {
            let label = canonical_split_layout(layout).map_or_else(
                || sanitize_summary_text(layout),
                str::to_owned,
            );
            format!(
                "{}: {label}",
                crate::i18n::text(I18N_AI_UI_ACTION_SET_SPLIT)
            )
        }
        AiUiAction::ResetSplit => crate::i18n::text(I18N_AI_UI_ACTION_RESET_SPLIT).to_owned(),
        AiUiAction::FocusTab { tab_id } => {
            format!(
                "{}: #{tab_id}",
                crate::i18n::text(I18N_AI_UI_ACTION_FOCUS_TAB)
            )
        }
    }
}

pub(crate) fn zeroize_ai_ui_action(action: &mut AiUiAction) {
    match action {
        AiUiAction::OpenSshExplorer { path: Some(path) } => path.zeroize(),
        AiUiAction::OpenFileInEditor { remote_path } => remote_path.zeroize(),
        AiUiAction::SetSplitLayout { layout } => layout.zeroize(),
        AiUiAction::OpenSshExplorer { path: None }
        | AiUiAction::OpenTool { .. }
        | AiUiAction::ResetSplit
        | AiUiAction::FocusTab { .. } => {}
    }
}


