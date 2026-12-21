use crate::ui_automation::{UiNode, UiRect, UiRole, WindowSecurityClass};
use anyhow::{bail, ensure, Context, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::Read;

pub const AGENT_PROTOCOL_VERSION: u32 = 1;
pub const MAX_AGENT_REQ_BYTES: usize = 64 * 1024;
pub const MAX_AGENT_JSON_RESP_BYTES: usize = 512 * 1024;
pub const MAX_AGENT_BIN_RESP_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_UI_TREE_NODES: usize = 2048;
pub const MAX_AGENT_ID_LEN: usize = 128;
pub const MAX_AGENT_TOKEN_LEN: usize = 256;
pub const MAX_AGENT_STRING_LEN: usize = 16 * 1024;
pub const MAX_AGENT_COMMAND_LEN: usize = 8 * 1024;
pub const MAX_AGENT_SPLIT_SLOTS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentErrorCode {
    DisabledByPolicy,
    DisabledByUser,
    ReadOnlyMode,
    Unauthorized,
    ClockSkew,
    RateLimited,
    SecretWindowBlocked,
    SecretControlBlocked,
    ProtectedModalBlocked,
    AwaitingUserConfirmation,
    InvalidRequest,
    NotFound,
    Timeout,
    Internal,
}

impl AgentErrorCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DisabledByPolicy => "disabled_by_policy",
            Self::DisabledByUser => "disabled_by_user",
            Self::ReadOnlyMode => "read_only_mode",
            Self::Unauthorized => "unauthorized",
            Self::ClockSkew => "clock_skew",
            Self::RateLimited => "rate_limited",
            Self::SecretWindowBlocked => "secret_window_blocked",
            Self::SecretControlBlocked => "secret_control_blocked",
            Self::ProtectedModalBlocked => "protected_modal_blocked",
            Self::AwaitingUserConfirmation => "awaiting_user_confirmation",
            Self::InvalidRequest => "invalid_request",
            Self::NotFound => "not_found",
            Self::Timeout => "timeout",
            Self::Internal => "internal",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentRequest {
    Ping,
    WorkspaceSnapshot,
    CommandList,
    CommandRun {
        command_id: String,
    },
    TabOpen {
        cwd: Option<String>,
        ssh_profile: Option<String>,
    },
    TabFocus {
        tab_id: u64,
    },
    TabClose {
        tab_id: u64,
    },
    TabSetSplit {
        layout: String,
        slot_tab_ids: Vec<Option<u64>>,
    },
    TabResetSplit,
    TerminalReadScreen {
        tab_id: u64,
        max_chars: Option<usize>,
    },
    TerminalListBlocks {
        tab_id: u64,
        limit: Option<usize>,
    },
    TerminalReadBlock {
        tab_id: u64,
        block_index: usize,
        max_chars: Option<usize>,
    },
    TerminalSendCommand {
        tab_id: u64,
        command: String,
        submit: bool,
    },
    TerminalWaitPrompt {
        tab_id: u64,
        since_prompt_rev: u64,
        timeout_ms: u64,
    },
    ConnectionsList {
        query: Option<String>,
        limit: Option<usize>,
    },
    FilesList {
        side: String,
        limit: Option<usize>,
    },
    WindowList,
    WindowFocus {
        window_key: String,
    },
    WindowClose {
        window_key: String,
    },
    UiTree {
        window_key: Option<String>,
    },
    UiInvoke {
        automation_id: String,
    },
    UiSetValue {
        automation_id: String,
        value: String,
    },
    UiScreenshot {
        window_key: Option<String>,
        annotate: bool,
    },
    UiWaitIdle {
        timeout_ms: u64,
    },
}

impl AgentRequest {
    pub const fn method_name(&self) -> &'static str {
        match self {
            Self::Ping => "ping",
            Self::WorkspaceSnapshot => "workspace_snapshot",
            Self::CommandList => "command_list",
            Self::CommandRun { .. } => "command_run",
            Self::TabOpen { .. } => "tab_open",
            Self::TabFocus { .. } => "tab_focus",
            Self::TabClose { .. } => "tab_close",
            Self::TabSetSplit { .. } => "tab_set_split",
            Self::TabResetSplit => "tab_reset_split",
            Self::TerminalReadScreen { .. } => "terminal_read_screen",
            Self::TerminalListBlocks { .. } => "terminal_list_blocks",
            Self::TerminalReadBlock { .. } => "terminal_read_block",
            Self::TerminalSendCommand { .. } => "terminal_send_command",
            Self::TerminalWaitPrompt { .. } => "terminal_wait_prompt",
            Self::ConnectionsList { .. } => "connections_list",
            Self::FilesList { .. } => "files_list",
            Self::WindowList => "window_list",
            Self::WindowFocus { .. } => "window_focus",
            Self::WindowClose { .. } => "window_close",
            Self::UiTree { .. } => "ui_tree",
            Self::UiInvoke { .. } => "ui_invoke",
            Self::UiSetValue { .. } => "ui_set_value",
            Self::UiScreenshot { .. } => "ui_screenshot",
            Self::UiWaitIdle { .. } => "ui_wait_idle",
        }
    }

    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Ping
            | Self::WorkspaceSnapshot
            | Self::CommandList
            | Self::TabFocus { .. }
            | Self::TabClose { .. }
            | Self::TabResetSplit
            | Self::TerminalReadScreen { .. }
            | Self::TerminalListBlocks { .. }
            | Self::TerminalReadBlock { .. }
            | Self::TerminalWaitPrompt { .. }
            | Self::WindowList
            | Self::UiWaitIdle { .. } => Ok(()),
            Self::CommandRun { command_id } => {
                validate_agent_identifier(command_id, MAX_AGENT_ID_LEN, "command_id")
            }
            Self::TabOpen { cwd, ssh_profile } => {
                if let Some(cwd) = cwd {
                    validate_agent_string(cwd, MAX_AGENT_STRING_LEN, "cwd")?;
                }
                if let Some(ssh_profile) = ssh_profile {
                    validate_agent_identifier(ssh_profile, MAX_AGENT_ID_LEN, "ssh_profile")?;
                }
                Ok(())
            }
            Self::TabSetSplit {
                layout,
                slot_tab_ids,
            } => {
                validate_agent_identifier(layout, MAX_AGENT_ID_LEN, "layout")?;
                ensure!(
                    slot_tab_ids.len() <= MAX_AGENT_SPLIT_SLOTS,
                    "slot_tab_ids exceeds maximum of {MAX_AGENT_SPLIT_SLOTS}"
                );
                Ok(())
            }
            Self::TerminalSendCommand { command, .. } => {
                validate_agent_string(command, MAX_AGENT_COMMAND_LEN, "command")
            }
            Self::ConnectionsList { query, .. } => {
                if let Some(query) = query {
                    validate_agent_string(query, MAX_AGENT_ID_LEN, "query")?;
                }
                Ok(())
            }
            Self::FilesList { side, .. } => {
                validate_agent_identifier(side, MAX_AGENT_ID_LEN, "side")
            }
            Self::WindowFocus { window_key } | Self::WindowClose { window_key } => {
                validate_agent_identifier(window_key, MAX_AGENT_ID_LEN, "window_key")
            }
            Self::UiTree { window_key } | Self::UiScreenshot { window_key, .. } => {
                if let Some(window_key) = window_key {
                    validate_agent_identifier(window_key, MAX_AGENT_ID_LEN, "window_key")?;
                }
                Ok(())
            }
            Self::UiInvoke { automation_id } => {
                validate_agent_identifier(automation_id, MAX_AGENT_ID_LEN, "automation_id")
            }
            Self::UiSetValue {
                automation_id,
                value,
            } => {
                validate_agent_identifier(automation_id, MAX_AGENT_ID_LEN, "automation_id")?;
                validate_agent_string(value, MAX_AGENT_STRING_LEN, "value")
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentEnvelope {
    pub id: String,
    pub token: String,
    pub mono_ms: u64,
    pub wall_unix_secs: u64,
    pub request: AgentRequest,
}

impl AgentEnvelope {
    pub fn validate(&self) -> Result<()> {
        validate_agent_identifier(&self.id, MAX_AGENT_ID_LEN, "id")?;
        validate_agent_identifier(&self.token, MAX_AGENT_TOKEN_LEN, "token")?;
        self.request.validate()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentResponse {
    pub id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<AgentErrorCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

impl AgentResponse {
    pub fn ok(id: impl Into<String>, data: Option<serde_json::Value>) -> Self {
        Self {
            id: id.into(),
            ok: true,
            error_code: None,
            message: None,
            data,
        }
    }

    pub fn ok_json<T: Serialize>(id: impl Into<String>, value: &T) -> Result<Self> {
        let data = serde_json::to_value(value).context("serialize agent response payload")?;
        Ok(Self::ok(id, Some(data)))
    }

    pub fn err(
        id: impl Into<String>,
        error_code: AgentErrorCode,
        message: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            ok: false,
            error_code: Some(error_code),
            message: Some(message.into()),
            data: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", content = "payload", rename_all = "snake_case")]
pub enum AgentEvent {
    WorkspaceChanged { revision: u64 },
    PromptReady { tab_id: u64, prompt_revision: u64 },
    TabClosed { tab_id: u64 },
    WindowChanged { window_key: String, open: bool },
    PrivacyHoldChanged { tab_id: u64, privacy_held: bool },
    TokenRotated,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSnapshot {
    pub protocol_version: u32,
    pub app_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_tab_id: Option<u64>,
    #[serde(default)]
    pub tabs: Vec<TabSnapshot>,
    #[serde(default)]
    pub split: SplitSnapshot,
    #[serde(default)]
    pub windows: Vec<WindowSnapshot>,
    #[serde(default)]
    pub read_only_mode: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabSnapshot {
    pub tab_id: u64,
    pub title: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub ended: bool,
    #[serde(default)]
    pub prompt_revision: u64,
    #[serde(default)]
    pub screen_revision: u64,
    #[serde(default)]
    pub privacy_held: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SplitSnapshot {
    pub active: bool,
    pub layout: String,
    #[serde(default)]
    pub slot_tab_ids: Vec<Option<u64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focused_slot: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowSnapshot {
    pub window_key: String,
    pub title: String,
    pub modal: bool,
    pub closable: bool,
    pub security_class: WindowSecurityClass,
    pub focused: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalScreenSnapshot {
    pub tab_id: u64,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    pub prompt_revision: u64,
    pub screen_revision: u64,
    pub cursor_row: u16,
    pub cursor_col: u16,
    pub ended: bool,
    pub privacy_held: bool,
    pub redactions: usize,
    pub truncated: bool,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandBlockSnapshot {
    pub index: usize,
    pub start_row: usize,
    pub end_row: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<u8>,
    pub folded: bool,
    pub privacy_held: bool,
    pub redactions: usize,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntrySnapshot {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    #[serde(default)]
    pub selected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_unix_secs: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesPanelSnapshot {
    pub side: String,
    pub path: String,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub has_active_transfer: bool,
    #[serde(default)]
    pub total_entries: usize,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub entries: Vec<FileEntrySnapshot>,
    #[serde(default)]
    pub selected_paths: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionSummary {
    pub id: String,
    pub name: String,
    pub host: String,
    pub protocol: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UiTreeSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_key: Option<String>,
    pub nodes: Vec<UiNode>,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub total_nodes: usize,
}

impl UiTreeSnapshot {
    pub fn from_nodes(window_key: Option<String>, mut nodes: Vec<UiNode>) -> Self {
        let total_nodes = nodes.len();
        let truncated = total_nodes > MAX_UI_TREE_NODES;
        if truncated {
            nodes.truncate(MAX_UI_TREE_NODES);
        }
        Self {
            window_key,
            nodes,
            truncated,
            total_nodes,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SomMarker {
    pub mark: u32,
    pub automation_id: String,
    pub role: UiRole,
    pub label: String,
    pub rect: UiRect,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScreenshotResponse {
    pub width: u32,
    pub height: u32,
    pub mime: String,
    pub png_base64: String,
    #[serde(default)]
    pub redacted_secret_rects: usize,
    #[serde(default)]
    pub markers: Vec<SomMarker>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitIdleResult {
    pub settled: bool,
    pub frames_observed: u32,
    pub elapsed_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandDescriptor {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<String>,
    pub safety: String,
    pub enabled: bool,
}

pub fn validate_agent_string(value: &str, max_len: usize, field: &str) -> Result<()> {
    ensure!(
        value.len() <= max_len,
        "{field} exceeds maximum byte length of {max_len}"
    );
    ensure!(!value.contains('\0'), "{field} must not contain NUL bytes");
    Ok(())
}

pub fn validate_agent_identifier(value: &str, max_len: usize, field: &str) -> Result<()> {
    ensure!(!value.is_empty(), "{field} must not be empty");
    validate_agent_string(value, max_len, field)?;
    ensure!(
        !value.chars().any(char::is_control),
        "{field} must not contain control characters"
    );
    Ok(())
}

pub fn encode_frame(bytes: &[u8], max_bytes: usize) -> Result<Vec<u8>> {
    ensure!(
        bytes.len() <= max_bytes,
        "agent frame length {} exceeds limit {max_bytes}",
        bytes.len()
    );
    let len = u32::try_from(bytes.len()).context("agent frame length exceeds u32::MAX")?;
    let mut out = Vec::with_capacity(4 + bytes.len());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(bytes);
    Ok(out)
}

pub fn read_frame(reader: &mut impl Read, max_bytes: usize) -> Result<Vec<u8>> {
    let mut header = [0u8; 4];
    reader
        .read_exact(&mut header)
        .context("read agent frame length header")?;
    let len = u32::from_le_bytes(header) as usize;
    if len > max_bytes {
        bail!("agent frame length {len} exceeds limit {max_bytes}");
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        reader
            .read_exact(&mut payload)
            .context("read agent frame payload")?;
    }
    Ok(payload)
}

pub fn encode_json_frame<T: Serialize>(value: &T, max_bytes: usize) -> Result<Vec<u8>> {
    let payload = serde_json::to_vec(value).context("serialize agent json frame")?;
    encode_frame(&payload, max_bytes)
}

pub fn read_json_frame<T: DeserializeOwned>(reader: &mut impl Read, max_bytes: usize) -> Result<T> {
    let payload = read_frame(reader, max_bytes)?;
    serde_json::from_slice(&payload).context("deserialize agent json frame")
}


