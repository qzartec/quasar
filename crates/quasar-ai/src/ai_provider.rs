use anyhow::{bail, Result};
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION};
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::Duration,
};
use zeroize::{Zeroize, Zeroizing};

const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_CLI_STDERR_BYTES: usize = 16 * 1024;
const MAX_INPUT_BYTES: usize = 128 * 1024;
pub(crate) const MAX_MESSAGE_BYTES: usize = 64 * 1024;

pub(crate) fn is_empty_or_fully_redacted(text: &str) -> bool {
    let stripped = text.replace("[REDACTED: sensitive data]", "");
    stripped.trim().is_empty()
}
const CANCELLED: &str = "msg.63917308b53a968b";
#[derive(Debug)]
struct ProviderPhrase(&'static str);
impl std::fmt::Display for ProviderPhrase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::text(self.0))
    }
}
impl std::error::Error for ProviderPhrase {}
pub(crate) fn direct_phrase(error: &anyhow::Error) -> Option<&'static str> {
    error
        .chain()
        .next()?
        .downcast_ref::<ProviderPhrase>()
        .map(|phrase| phrase.0)
}
#[path = "ai_cli_policy.rs"]
pub(crate) mod cli_policy;
#[path = "ai_cli_process.rs"]
mod cli_process;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Provider {
    #[default]
    #[serde(rename = "local")]
    Local,
    #[serde(rename = "deepseek")]
    DeepSeek,
    #[serde(rename = "qwen")]
    Qwen,
    ClaudeCli,
    CodexCli,
    GrokCli,
}
impl Provider {
    pub fn is_cli(self) -> bool {
        matches!(self, Self::ClaudeCli | Self::CodexCli | Self::GrokCli)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Local => crate::i18n::text("msg.ecafdf9d1e8985c8"),
            Self::DeepSeek => "DeepSeek",
            Self::Qwen => crate::i18n::text("msg.f9612d08c461366e"),
            Self::ClaudeCli => "Claude CLI · API key",
            Self::CodexCli => "Codex CLI",
            Self::GrokCli => "Grok CLI (Grok Build)",
        }
    }
}

pub(crate) const QWEN_BASE_URL: &str = "https://dashscope-intl.aliyuncs.com/compatible-mode/v1";
pub(crate) const QWEN_MODEL: &str = "qwen-plus";

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub provider: Provider,
    pub base_url: String,
    pub model: String,
    pub effort: Option<String>,
    pub max_tokens: u32,
    pub task_token_budget: u32,
    pub cli_executable: String,
    pub confirmation_threshold: u8,
    pub selected_connection: Option<crate::ai_runtime::ResolvedSelection>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            provider: Provider::Local,
            base_url: "http://127.0.0.1:11434/v1".into(),
            model: "qwen3".into(),
            effort: None,
            max_tokens: 8192,
            task_token_budget: crate::ai_task_budget::DEFAULT_TASK_BUDGET,
            cli_executable: String::new(),
            confirmation_threshold: 9,
            selected_connection: None,
        }
    }
}

impl Config {
    pub fn permission_binding(&self) -> Result<String> {
        self.validate()?;
        if let Some(selection) = &self.selected_connection {
            let prepared = crate::ai_runtime::prepare(selection, &[])?;
            return Ok(format!(
                "connection-v2|{}|{}|{}",
                selection.digest()?,
                prepared.url,
                crate::network_proxy::ai_binding()
            ));
        }
        Ok(format!(
            "{:?}|{}|{}",
            self.provider,
            if self.provider.is_cli() {
                self.cli_launch()?.binding()
            } else {
                self.endpoint()?.to_string()
            },
            crate::network_proxy::ai_binding()
        ))
    }
    pub fn validate(&self) -> Result<()> {
        if !(crate::ai_task_budget::MIN_TASK_BUDGET..=crate::ai_task_budget::MAX_TASK_BUDGET)
            .contains(&self.task_token_budget)
        {
            bail!(ProviderPhrase(crate::ai_task_budget::BUDGET_ERROR));
        }
        if let Some(selection) = &self.selected_connection {
            selection.validate()?;
            anyhow::ensure!(
                self.confirmation_threshold <= 10,
                ProviderPhrase("msg.fa1d72ee12624416")
            );
            return Ok(());
        }
        if !self.provider.is_cli() {
            self.endpoint()?;
        }
        if self.confirmation_threshold > 10 {
            bail!(ProviderPhrase("msg.b67705d38517b9d1"));
        }
        if self.cli_executable.len() > 2048 || self.cli_executable.chars().any(char::is_control) {
            bail!(ProviderPhrase("msg.17368a3cd396e947"));
        }
        #[cfg(windows)]
        if self.provider.is_cli()
            && !self.cli_executable.is_empty()
            && std::path::Path::new(&self.cli_executable)
                .extension()
                .is_some_and(|e| !e.eq_ignore_ascii_case("exe"))
        {
            bail!(ProviderPhrase("msg.8cd824619415e377"));
        }
        if (self.model.trim().is_empty() && !self.provider.is_cli())
            || self.model.len() > 256
            || self.model.chars().any(char::is_control)
        {
            bail!(ProviderPhrase("msg.8c6c79c454d8507a"));
        }
        if self.max_tokens == 0 || self.max_tokens > 131_072 {
            bail!(ProviderPhrase("msg.c7d691801cfe5094"));
        }
        if let Some(effort) = &self.effort {
            if effort.is_empty()
                || effort.len() > 32
                || !effort
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
            {
                bail!(ProviderPhrase("msg.033f75a899738cb0"));
            }
            if self.provider == Provider::DeepSeek
                && !matches!(effort.as_str(), "none" | "low" | "high" | "max")
            {
                bail!(ProviderPhrase("msg.252a5fc2d252cf7d"));
            }
        }
        Ok(())
    }

    pub fn binding(&self) -> Result<String> {
        self.validate()?;
        if let Some(selection) = &self.selected_connection {
            return Ok(format!(
                "connection-v2|{}|{}",
                selection.profile.id,
                selection.account_scope()?
            ));
        }
        if self.provider.is_cli() {
            return Ok(format!(
                "{:?}|{}",
                self.provider,
                self.cli_launch()?.binding()
            ));
        }
        let provider = match self.provider {
            Provider::Local => "local",
            Provider::DeepSeek => "deepseek",
            Provider::Qwen => "qwen",
            Provider::ClaudeCli | Provider::CodexCli | Provider::GrokCli => {
                bail!(ProviderPhrase("msg.d9510b84091cce4d"))
            }
        };
        Ok(format!(
            "{provider}|{}",
            self.endpoint()?.origin().ascii_serialization()
        ))
    }

    fn cli_launch(&self) -> Result<CliLaunch> {
        let paths = std::env::var_os("PATH")
            .map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
            .unwrap_or_default();
        let npm = std::env::var_os("APPDATA")
            .map(|root| std::path::PathBuf::from(root).join("npm/node_modules"));
        resolve_cli_launch(
            self.provider,
            &self.cli_executable,
            &paths,
            npm.as_deref(),
            cfg!(windows),
        )
    }
    pub fn cli_program(&self) -> String {
        self.cli_launch()
            .map(|launch| {
                launch
                    .prefix
                    .first()
                    .unwrap_or(&launch.program)
                    .to_string_lossy()
                    .into_owned()
            })
            .unwrap_or_else(|_| {
                if self.cli_executable.trim().is_empty() {
                    self.provider.label().into()
                } else {
                    self.cli_executable.clone()
                }
            })
    }
    pub fn provider_label(&self) -> String {
        self.selected_connection
            .as_ref()
            .map(|s| format!("{} · {}", s.profile.provider_id, s.profile.name))
            .unwrap_or_else(|| self.provider.label().into())
    }
    pub fn model_label(&self) -> String {
        if let Some(selection) = &self.selected_connection {
            return selection.binding.wire_model_id.clone();
        }
        if self.provider.is_cli() && self.model.trim().is_empty() {
            crate::i18n::text("msg.bcd7e154f36dcce6").into()
        } else {
            self.model.clone()
        }
    }
    pub fn destination_label(&self) -> String {
        if let Some(selection) = &self.selected_connection {
            return crate::ai_runtime::prepare(selection, &[])
                .map(|p| p.url.to_string())
                .unwrap_or_else(|_| crate::i18n::text("msg.b75aaeb9e54dab4c").into());
        }
        if self.provider.is_cli() {
            self.cli_program()
        } else {
            self.base_url.clone()
        }
    }
    pub fn needs_confirmation(&self, rating: u8) -> bool {
        rating >= self.confirmation_threshold || rating >= 9
    }
    fn endpoint(&self) -> Result<url::Url> {
        if self.base_url.len() > 2048 {
            bail!(ProviderPhrase("msg.99cdd577df86c70b"));
        }
        let mut url = url::Url::parse(self.base_url.trim())
            .map_err(|_| anyhow::anyhow!(ProviderPhrase("msg.95ed681a4ddc78ba")))?;
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.host().is_none()
        {
            bail!(ProviderPhrase("msg.cb1de2daec749171"));
        }
        if self.provider == Provider::DeepSeek {
            if url.scheme() != "https"
                || url.host_str() != Some("api.deepseek.com")
                || url.port_or_known_default() != Some(443)
                || !matches!(url.path().trim_end_matches('/'), "" | "/v1")
            {
                bail!(ProviderPhrase("msg.00920e8e10e0336a"));
            }
            url.set_path("/chat/completions");
        } else if self.provider == Provider::Qwen {
            let host = url.host_str().unwrap_or_default();
            let official_host = matches!(
                host,
                "dashscope-intl.aliyuncs.com"
                    | "dashscope.aliyuncs.com"
                    | "cn-hongkong.dashscope.aliyuncs.com"
            ) || host.ends_with(".maas.aliyuncs.com");
            if url.scheme() != "https"
                || url.port_or_known_default() != Some(443)
                || !official_host
                || !matches!(
                    url.path().trim_end_matches('/'),
                    "/compatible-mode/v1" | "/compatible-mode/v1/chat/completions"
                )
            {
                bail!(ProviderPhrase("msg.17521aceed9a20ca"));
            }
            url.set_path("/compatible-mode/v1/chat/completions");
        } else {
            let loopback = match url.host() {
                Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
                Some(url::Host::Ipv4(host)) => host.is_loopback(),
                Some(url::Host::Ipv6(host)) => host.is_loopback(),
                None => false,
            };
            if url.scheme() != "https" && !(url.scheme() == "http" && loopback) {
                bail!(ProviderPhrase("msg.1a01c4916466b94e"));
            }
            if url.scheme() == "http" && url.host_str() == Some("localhost") {
                url.set_host(Some("127.0.0.1"))
                    .map_err(|_| anyhow::anyhow!(ProviderPhrase("msg.a37ddceddf179fb9")))?;
            }
            let path = url.path().trim_end_matches('/');
            let path = if path.ends_with("/chat/completions") {
                path.to_owned()
            } else {
                format!("{path}/chat/completions")
            };
            url.set_path(&path);
        }
        Ok(url)
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Message {
    pub role: String,
    pub content: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Reply,
    TerminalCommand,
    TerminalCommands,
    ReadTerminal,
    UiAction,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub action: Action,
    pub message: String,
    pub command: Option<String>,
    #[serde(default)]
    pub danger_rating: Option<u8>,
    #[serde(default)]
    pub commands: Option<Vec<Command>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_action: Option<crate::ai_ui_actions::AiUiAction>,
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub command: String,
    pub danger_rating: u8,
}

pub fn reply_json_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "action": {
                "type": "string",
                "enum": ["reply", "read_terminal", "terminal_command", "terminal_commands", "ui_action"]
            },
            "message": { "type": "string" },
            "command": { "type": ["string", "null"] },
            "danger_rating": { "type": ["integer", "null"] },
            "commands": {
                "type": ["array", "null"],
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "command": { "type": "string" },
                        "danger_rating": { "type": "integer" }
                    },
                    "required": ["command", "danger_rating"]
                }
            },
            "ui_action": {
                "anyOf": [
                    { "type": "null" },
                    {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "kind": { "type": "string", "enum": ["open_ssh_explorer"] },
                            "path": { "type": ["string", "null"] }
                        },
                        "required": ["kind", "path"]
                    },
                    {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "kind": { "type": "string", "enum": ["open_file_in_editor"] },
                            "remote_path": { "type": "string" }
                        },
                        "required": ["kind", "remote_path"]
                    },
                    {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "kind": { "type": "string", "enum": ["open_tool"] },
                            "tool": {
                                "type": "string",
                                "enum": [
                                    "ping",
                                    "traceroute",
                                    "port_forwards",
                                    "host_tools",
                                    "files",
                                    "snippets",
                                    "network_diagnostics"
                                ]
                            }
                        },
                        "required": ["kind", "tool"]
                    },
                    {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "kind": { "type": "string", "enum": ["set_split_layout"] },
                            "layout": {
                                "type": "string",
                                "enum": [
                                    "auto",
                                    "side_by_side",
                                    "stacked",
                                    "one_plus_two",
                                    "two_plus_one",
                                    "grid_2x2"
                                ]
                            }
                        },
                        "required": ["kind", "layout"]
                    },
                    {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "kind": { "type": "string", "enum": ["reset_split"] }
                        },
                        "required": ["kind"]
                    },
                    {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "kind": { "type": "string", "enum": ["focus_tab"] },
                            "tab_id": { "type": "integer" }
                        },
                        "required": ["kind", "tab_id"]
                    }
                ]
            }
        },
        "required": ["action", "message", "command", "danger_rating", "commands", "ui_action"]
    })
}

struct ParsedReply(Option<Reply>);
impl Drop for ParsedReply {
    fn drop(&mut self) {
        if let Some(reply) = &mut self.0 {
            reply.message.zeroize();
            if let Some(command) = &mut reply.command {
                command.zeroize();
            }
            if let Some(commands) = &mut reply.commands {
                for command in commands {
                    command.command.zeroize();
                }
            }
            if let Some(ui_action) = &mut reply.ui_action {
                crate::ai_ui_actions::zeroize_ai_ui_action(ui_action);
            }
        }
    }
}

pub struct RequestJob<T> {
    receiver: mpsc::Receiver<Result<T>>,
    enabled: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    finished: bool,
    proxy_binding: String,
    lease: Option<crate::ai_transport::RequestLease>,
    cli_usage: Option<CliUsage>,
}

type CliUsage = Arc<std::sync::Mutex<Option<crate::ai_protocols::Usage>>>;

pub type Job = RequestJob<Reply>;
pub type AutoJob = RequestJob<crate::ai_copilot::AutoRoute>;
impl<T> RequestJob<T> {
    
    pub(crate) fn attempt_usage(&self) -> Option<crate::ai_protocols::Usage> {
        if let Some(lease) = &self.lease {
            return lease.attempt_usage();
        }
        self.cli_usage.as_ref().and_then(|usage| {
            *usage.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
        })
    }
    pub fn poll(&mut self) -> Option<Result<T>> {
        if self.finished {
            return None;
        }
        let scope_valid = active(&self.enabled, &self.cancelled)
            && self.proxy_binding == crate::network_proxy::ai_binding()
            && self
                .lease
                .as_ref()
                .is_none_or(|lease| lease.check_scope().is_ok());
        if !scope_valid {
            self.cancel();
            self.finished = true;
            return Some(Err(anyhow::anyhow!(ProviderPhrase(CANCELLED))));
        }
        match self.receiver.try_recv() {
            Ok(result) => {
                self.finished = true;
                return Some(if active(&self.enabled, &self.cancelled) {
                    result
                } else {
                    Err(anyhow::anyhow!(ProviderPhrase(CANCELLED)))
                });
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.finished = true;
                return Some(Err(anyhow::anyhow!(ProviderPhrase("msg.bd1ffbf968b543eb"))));
            }
        }
        if self
            .lease
            .as_ref()
            .is_some_and(|lease| lease.is_expired())
        {
            self.cancel();
            self.finished = true;
            return Some(Err(crate::ai_failure::InferenceFailure::TimedOut.into()));
        }
        None
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Some(lease) = &self.lease {
            lease.cancel();
        }
    }
}
impl<T> Drop for RequestJob<T> {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn active(enabled: &AtomicBool, cancelled: &AtomicBool) -> bool {
    enabled.load(Ordering::SeqCst) && !cancelled.load(Ordering::SeqCst)
}
fn require_active(enabled: &AtomicBool, cancelled: &AtomicBool) -> Result<()> {
    if !active(enabled, cancelled) {
        bail!(ProviderPhrase(CANCELLED));
    }
    Ok(())
}

pub fn spawn(
    config: Config,
    key: Zeroizing<String>,
    messages: Vec<Message>,
    enabled: Arc<AtomicBool>,
) -> Result<Job> {
    if !config.provider.is_cli() {
        
        #[cfg(not(test))]
        bail!(ProviderPhrase("msg.1e7982bd29c0d1cd"));
    }
    spawn_legacy_impl(config, key, messages, enabled, None)
}
pub(crate) fn legacy_http_consent(
    config: &Config,
    target_id: u64,
    epoch: u64,
    ssh: &str,
) -> Result<crate::ai_transport::Consent> {
    use sha2::{Digest, Sha256};
    config.validate()?;
    anyhow::ensure!(
        !config.provider.is_cli() && config.selected_connection.is_none(),
        ProviderPhrase("msg.1de8b0f144a6d053")
    );
    Ok(crate::ai_transport::Consent {
        target_id,
        session_epoch: epoch,
        ssh_fingerprint: ssh.into(),
        connection_id: "legacy-http-v1".into(),
        account_scope: config.binding()?,
        credential_generation: 0,
        access_generation: 0,
        revision: 0,
        model_route: format!(
            "legacy-http:{:x}",
            Sha256::digest(serde_json::to_vec(config)?)
        ),
        proxy_binding: crate::network_proxy::ai_binding(),
        operation: crate::ai_transport::Operation::Inference,
        destinations: vec![config.endpoint()?.to_string()],
        ttl: Duration::from_secs(125),
    })
}
pub fn spawn_legacy_http(
    config: Config,
    key: Zeroizing<String>,
    messages: Vec<Message>,
    enabled: Arc<AtomicBool>,
    lease: crate::ai_transport::RequestLease,
) -> Result<Job> {
    anyhow::ensure!(
        !config.provider.is_cli(),
        ProviderPhrase("msg.f8fb87c329f65964")
    );
    lease.check()?;
    spawn_legacy_impl(config, key, messages, enabled, Some(lease))
}
fn spawn_legacy_impl(
    config: Config,
    key: Zeroizing<String>,
    messages: Vec<Message>,
    enabled: Arc<AtomicBool>,
    lease: Option<crate::ai_transport::RequestLease>,
) -> Result<Job> {
    anyhow::ensure!(
        config.selected_connection.is_none(),
        ProviderPhrase("msg.bd06f9b527de4fd5")
    );
    if !enabled.load(Ordering::SeqCst) {
        bail!(ProviderPhrase("msg.4393c89a825e9b14"));
    }
    config.validate()?;
    if key.len() > 4096 || key.chars().any(char::is_control) {
        bail!(ProviderPhrase("msg.6f2056eb1b223af7"));
    }
    if key.trim().is_empty() {
        match config.provider {
            Provider::DeepSeek => bail!(ProviderPhrase("msg.1f22eda1468d931a")),
            Provider::Qwen => bail!(ProviderPhrase("msg.81d172006a7cfc0e")),
            _ => {}
        }
    }
    if !key.trim().is_empty()
        && (config.base_url.contains(key.trim())
            || config.model.contains(key.trim())
            || crate::ai_security::SYSTEM_POLICY.contains(key.trim()))
    {
        bail!(ProviderPhrase("msg.005f89174800561c"));
    }
    validate_messages(&messages)?;
    let expected_binding = config.permission_binding()?;
    let proxy_binding = crate::network_proxy::ai_binding();
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_cancelled = cancelled.clone();
    let worker_enabled = enabled.clone();
    let worker_lease = lease.clone();
    let cli_usage = lease.is_none().then(CliUsage::default);
    let worker_cli_usage = cli_usage.clone();
    let (send, receiver) = mpsc::channel();
    thread::Builder::new().name("qzartec-ai-request".into()).spawn(move || {
        let result = (|| -> Result<Reply> {
            require_active(&worker_enabled, &worker_cancelled)?;
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_| anyhow::anyhow!(ProviderPhrase("msg.2d60ab92b57a7026")))?;
            runtime.block_on(async {
                tokio::select! {
                    biased;
                    _ = wait_cancelled(&worker_enabled, &worker_cancelled) => Err(anyhow::anyhow!(ProviderPhrase(CANCELLED))),
                    result = request(&config, &key, messages, &worker_enabled, &worker_cancelled,&expected_binding,worker_lease.as_ref(), worker_cli_usage.as_ref()) => result,
                }
            })
        })();
        let _ = send.send(result);
    }).map_err(|_| anyhow::anyhow!(ProviderPhrase("msg.2d60ab92b57a7026")))?;
    Ok(Job {
        receiver,
        enabled,
        cancelled,
        finished: false,
        proxy_binding,
        lease,
        cli_usage,
    })
}

pub fn spawn_selected(
    selection: crate::ai_runtime::ResolvedSelection,
    key: Zeroizing<String>,
    messages: Vec<Message>,
    enabled: Arc<AtomicBool>,
    lease: crate::ai_transport::RequestLease,
) -> Result<Job> {
    spawn_selected_impl(selection, key, messages, enabled, lease, None)
}
pub fn spawn_copilot_final(
    selection: crate::ai_runtime::ResolvedSelection,
    key: Zeroizing<String>,
    messages: Vec<Message>,
    enabled: Arc<AtomicBool>,
    lease: crate::ai_transport::RequestLease,
    route: crate::ai_copilot::AutoRoute,
) -> Result<Job> {
    spawn_selected_impl(selection, key, messages, enabled, lease, Some(route))
}
fn spawn_selected_impl(
    selection: crate::ai_runtime::ResolvedSelection,
    key: Zeroizing<String>,
    messages: Vec<Message>,
    enabled: Arc<AtomicBool>,
    lease: crate::ai_transport::RequestLease,
    auto_route: Option<crate::ai_copilot::AutoRoute>,
) -> Result<Job> {
    selection.validate()?;
    validate_messages(&messages)?;
    anyhow::ensure!(
        enabled.load(Ordering::SeqCst),
        ProviderPhrase("msg.ab687c21f8b0ba26")
    );
    lease.check()?;
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_cancelled = cancelled.clone();
    let worker_enabled = enabled.clone();
    let worker_lease = lease.clone();
    let (send, receiver) = mpsc::channel();
    #[cfg(any(test, feature = "test-support"))]
    let fixture_route = crate::ai_transport::capture_fixture_route();
    thread::Builder::new().name("qzartec-ai-connection".into()).spawn(move||{
        let result=(||->Result<Reply>{
            #[cfg(any(test, feature = "test-support"))]
            let _fixture_scope = fixture_route.map(|route| route.enter()).transpose()?;
            require_active(&worker_enabled,&worker_cancelled)?;
            worker_lease.check()?;
            let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build()
                .map_err(|_|anyhow::anyhow!(ProviderPhrase("msg.364c0c7a46408d2a")))?;
            runtime.block_on(async {
                tokio::select! {biased;
                    _=wait_cancelled(&worker_enabled,&worker_cancelled)=>{worker_lease.cancel();Err(anyhow::anyhow!(ProviderPhrase(CANCELLED)))},
                    result=async {
                        let secret = if key.is_empty(){None}else{Some(key)};
                        match auto_route {
                            Some(route) => crate::ai_runtime::inference_copilot_auto(&selection,messages,&route,secret,&worker_lease).await,
                            None => crate::ai_runtime::inference(&selection,messages,secret,&worker_lease).await,
                        }
                    }=>result,
                }
            })
        })();
        let _=send.send(result);
    }).map_err(|_|anyhow::anyhow!(ProviderPhrase("msg.364c0c7a46408d2a")))?;
    Ok(Job {
        receiver,
        enabled,
        cancelled,
        finished: false,
        proxy_binding: crate::network_proxy::ai_binding(),
        lease: Some(lease),
        cli_usage: None,
    })
}

pub fn spawn_copilot_route(
    selection: crate::ai_runtime::ResolvedSelection,
    key: Zeroizing<String>,
    messages: Vec<Message>,
    models: Arc<Vec<crate::ai_integrations::discovery::DiscoveredModel>>,
    enabled: Arc<AtomicBool>,
    lease: crate::ai_transport::RequestLease,
) -> Result<AutoJob> {
    selection.validate()?;
    validate_messages(&messages)?;
    anyhow::ensure!(
        enabled.load(Ordering::SeqCst),
        ProviderPhrase("msg.ab687c21f8b0ba26")
    );
    lease.check()?;
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_cancelled = cancelled.clone();
    let worker_enabled = enabled.clone();
    let worker_lease = lease.clone();
    let (send, receiver) = mpsc::channel();
    #[cfg(any(test, feature = "test-support"))]
    let fixture_route = crate::ai_transport::capture_fixture_route();
    thread::Builder::new().name("qzartec-copilot-routing".into()).spawn(move || {
        let result = (|| -> Result<crate::ai_copilot::AutoRoute> {
            #[cfg(any(test, feature = "test-support"))]
            let _fixture_scope = fixture_route.map(|route| route.enter()).transpose()?;
            require_active(&worker_enabled,&worker_cancelled)?;
            worker_lease.check()?;
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()
                .map_err(|_|anyhow::anyhow!(ProviderPhrase("msg.2381dd2a31341544")))?;
            runtime.block_on(async {
                tokio::select! {biased;
                    _=wait_cancelled(&worker_enabled,&worker_cancelled)=>{worker_lease.cancel();Err(anyhow::anyhow!(ProviderPhrase(CANCELLED)))},
                    result=crate::ai_runtime::route_copilot_auto(&selection,messages,&models,if key.is_empty(){None}else{Some(key)},&worker_lease)=>result,
                }
            })
        })();
        let _ = send.send(result);
    }).map_err(|_|anyhow::anyhow!(ProviderPhrase("msg.6da03c0a3d473851")))?;
    Ok(RequestJob {
        receiver,
        enabled,
        cancelled,
        finished: false,
        proxy_binding: crate::network_proxy::ai_binding(),
        lease: Some(lease),
        cli_usage: None,
    })
}

async fn wait_cancelled(enabled: &AtomicBool, cancelled: &AtomicBool) {
    while active(enabled, cancelled) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn validate_messages(messages: &[Message]) -> Result<()> {
    if messages.is_empty() || messages.len() > 64 {
        bail!(ProviderPhrase("msg.18e3d85ee17d4e75"));
    }
    let mut size = 0usize;
    for message in messages {
        if !matches!(message.role.as_str(), "user" | "assistant")
            || message.content.len() > MAX_MESSAGE_BYTES
            || message.content.contains('\0')
        {
            bail!(ProviderPhrase("msg.abe2468a917317b8"));
        }
        size = size.saturating_add(message.content.len());
    }
    if size > MAX_INPUT_BYTES {
        bail!(ProviderPhrase("msg.af749f48f24d64ab"));
    }
    Ok(())
}

pub(crate) fn mask_known_inventory(text: &str, values: &[&str]) -> Zeroizing<String> {
    let mut masked = Zeroizing::new(text.to_owned());
    for _ in 0..8 {
        let previous = Zeroizing::new(masked.to_string());
        for value in values.iter().filter(|value| !value.is_empty()) {
            if masked.contains(*value) {
                *masked = mask_exact_key(&masked, value);
            }
        }
        if *masked == *previous {
            return masked;
        }
    }
    masked.zeroize();
    masked
}

pub(crate) fn mask_exact_key(text: &str, key: &str) -> String {
    if key.trim().is_empty() {
        return text.to_owned();
    }
    let mut forms = vec![Zeroizing::new(key.to_owned())];
    if key != key.trim() {
        forms.push(Zeroizing::new(key.trim().to_owned()));
    }
    for _ in 0..3 {
        for form in forms.clone() {
            let Ok(encoded) = serde_json::to_string(form.as_str()) else {
                continue;
            };
            let encoded = Zeroizing::new(encoded);
            if encoded.len() < 2 {
                continue;
            }
            let escaped = Zeroizing::new(encoded[1..encoded.len() - 1].to_owned());
            if !forms.iter().any(|known| known.as_str() == escaped.as_str()) {
                forms.push(escaped);
            }
        }
    }
    forms.sort_by_key(|form| std::cmp::Reverse(form.len()));
    let replacement = "";
    fn plain(text: &str, forms: &[Zeroizing<String>], replacement: &str) -> String {
        let mut output = Zeroizing::new(text.to_owned());
        for form in forms {
            output = Zeroizing::new(output.replace(form.as_str(), replacement));
        }
        output.to_string()
    }
    fn wipe_json(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::String(text) => text.zeroize(),
            serde_json::Value::Array(values) => {
                for value in values {
                    wipe_json(value);
                }
            }
            serde_json::Value::Object(values) => {
                for (mut name, mut value) in std::mem::take(values) {
                    name.zeroize();
                    wipe_json(&mut value);
                }
            }
            _ => {}
        }
        *value = serde_json::Value::Null;
    }
    struct JsonGuard(serde_json::Value);
    impl Drop for JsonGuard {
        fn drop(&mut self) {
            wipe_json(&mut self.0);
        }
    }
    fn structured(
        text: &str,
        forms: &[Zeroizing<String>],
        replacement: &str,
        depth: usize,
    ) -> String {
        if forms.iter().any(|form| form.as_str() == text) {
            return replacement.to_owned();
        }
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
            let mut value = JsonGuard(value);
            if depth >= 8 {
                return replacement.to_owned();
            }
            fn walk(
                value: &mut serde_json::Value,
                forms: &[Zeroizing<String>],
                replacement: &str,
                depth: usize,
            ) -> bool {
                match value {
                    serde_json::Value::String(text) => {
                        let masked = structured(text, forms, replacement, depth + 1);
                        let changed = masked != *text;
                        text.zeroize();
                        *text = masked;
                        changed
                    }
                    serde_json::Value::Array(values) => {
                        values.iter_mut().fold(false, |changed, value| {
                            walk(value, forms, replacement, depth) | changed
                        })
                    }
                    serde_json::Value::Object(values) => {
                        let mut changed = false;
                        let mut masked = serde_json::Map::new();
                        for (mut name, mut value) in std::mem::take(values) {
                            let masked_name = plain(&name, forms, replacement);
                            changed |= masked_name != name;
                            name.zeroize();
                            changed |= walk(&mut value, forms, replacement, depth);
                            masked.insert(masked_name, value);
                        }
                        *values = masked;
                        changed
                    }
                    _ => {
                        let original = Zeroizing::new(value.to_string());
                        let masked = plain(&original, forms, replacement);
                        if original.as_str() != masked.as_str() {
                            *value = serde_json::Value::String(masked);
                            true
                        } else {
                            false
                        }
                    }
                }
            }
            if walk(&mut value.0, forms, replacement, depth) {
                value.0.to_string()
            } else {
                text.to_owned()
            }
        } else {
            plain(text, forms, replacement)
        }
    }
    structured(text, &forms, replacement, 0)
}

pub(crate) fn redact_with_key(text: &str, key: &str) -> String {
    let sanitized = Zeroizing::new(crate::ai_security::redact_text(text));
    mask_exact_key(&sanitized, key)
}

fn redact(text: &str, key: &str) -> String {
    redact_with_key(text, key)
}

pub(crate) fn redact_message(message: &Message, key: &str) -> String {
    let sanitized = Zeroizing::new(crate::ai_security::redact_message_content(
        &message.role, &message.content,
    ));
    mask_exact_key(&sanitized, key)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CliLaunch {
    program: std::path::PathBuf,
    prefix: Vec<std::path::PathBuf>,
}
impl CliLaunch {
    fn native(program: impl Into<std::path::PathBuf>) -> Self {
        Self {
            program: program.into(),
            prefix: Vec::new(),
        }
    }
    fn binding(&self) -> String {
        if self.prefix.is_empty() {
            self.program.to_string_lossy().into_owned()
        } else {
            serde_json::to_string(&(&self.program, &self.prefix))
                .unwrap_or_else(|_| format!("{}|{:?}", self.program.to_string_lossy(), self.prefix))
        }
    }
}
fn resolve_cli_launch(
    provider: Provider,
    explicit: &str,
    paths: &[std::path::PathBuf],
    npm_root: Option<&std::path::Path>,
    windows: bool,
) -> Result<CliLaunch> {
    use std::path::{Path, PathBuf};
    if !explicit.trim().is_empty() {
        return Ok(CliLaunch::native(explicit.trim()));
    }
    let name = match provider {
        Provider::ClaudeCli => "claude",
        Provider::CodexCli => "codex",
        Provider::GrokCli => "grok",
        _ => bail!(ProviderPhrase("msg.d9510b84091cce4d")),
    };
    let executable = if windows {
        format!("{name}.exe")
    } else {
        name.into()
    };
    if let Some(path) = paths
        .iter()
        .map(|dir| dir.join(&executable))
        .find(|path| path.is_file())
    {
        return Ok(CliLaunch::native(path));
    }
    if windows {
        if let Some(root) = npm_root {
            let arch = if cfg!(target_arch = "aarch64") {
                "arm64"
            } else {
                "x64"
            };
            let relative:Vec<PathBuf>=match provider{
                Provider::ClaudeCli=>vec!["@anthropic-ai/claude-code/bin/claude.exe".into(),format!("@anthropic-ai/claude-code/node_modules/@anthropic-ai/claude-code-win32-{arch}/claude.exe").into()],
                Provider::CodexCli=>vec![format!("@openai/codex/node_modules/@openai/codex-win32-{arch}/vendor/{}/bin/codex.exe",if arch=="arm64"{"aarch64-pc-windows-msvc"}else{"x86_64-pc-windows-msvc"}).into()],
                Provider::GrokCli=>vec![format!("@xai-official/grok/node_modules/@xai-official/grok-win32-{arch}/bin/grok.exe").into()],
                _=>Vec::new()
            };
            if let Some(path) = relative
                .into_iter()
                .map(|path| root.join(path))
                .find(|path| path.is_file())
            {
                return Ok(CliLaunch::native(path));
            }
            if provider == Provider::GrokCli {
                let package = root.join("@xai-official/grok");
                let manifest = package.join("package.json");
                if manifest.is_file() {
                    anyhow::ensure!(
                        std::fs::metadata(&manifest)?.len() <= 65536,
                        ProviderPhrase("msg.4232620bffc84a91")
                    );
                    let bytes = std::fs::read(&manifest)
                        .map_err(|_| anyhow::anyhow!(ProviderPhrase("msg.37e0cdcbcce4762c")))?;
                    anyhow::ensure!(bytes.len() <= 65536, ProviderPhrase("msg.4232620bffc84a91"));
                    let metadata: serde_json::Value = serde_json::from_slice(&bytes)
                        .map_err(|_| anyhow::anyhow!(ProviderPhrase("msg.29b427f13f2bd5d0")))?;
                    anyhow::ensure!(
                        metadata["name"] == "@xai-official/grok",
                        ProviderPhrase("msg.0f1d80ce2af89355")
                    );
                    let relative = metadata["bin"]["grok"]
                        .as_str()
                        .or_else(|| metadata["bin"].as_str())
                        .ok_or_else(|| anyhow::anyhow!(ProviderPhrase("msg.019320daa4e0b7a5")))?;
                    anyhow::ensure!(
                        !Path::new(relative).is_absolute(),
                        ProviderPhrase("msg.c6e083f201921999")
                    );
                    let script = package
                        .join(relative)
                        .canonicalize()
                        .map_err(|_| anyhow::anyhow!(ProviderPhrase("msg.7771f0740ae7b3bb")))?;
                    let package = package.canonicalize()?;
                    anyhow::ensure!(
                        script.starts_with(&package) && script.is_file(),
                        ProviderPhrase("msg.3e21c5f3bfac4aaf")
                    );
                    if script
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                    {
                        return Ok(CliLaunch::native(script));
                    }
                    let mut prefix = [0u8; 256];
                    use std::io::Read;
                    let count = std::fs::File::open(&script)?.read(&mut prefix)?;
                    let shebang = std::str::from_utf8(&prefix[..count])
                        .unwrap_or("")
                        .lines()
                        .next()
                        .unwrap_or("");
                    let javascript =
                        script.extension().is_some_and(|ext| {
                            ["js", "mjs", "cjs"]
                                .iter()
                                .any(|name| ext.eq_ignore_ascii_case(name))
                        }) || matches!(shebang, "#!/usr/bin/env node" | "#!/usr/bin/node");
                    anyhow::ensure!(javascript, ProviderPhrase("msg.fe74c5c9fbd60d20"));
                    let node = paths
                        .iter()
                        .map(|dir| dir.join("node.exe"))
                        .find(|path| path.is_file())
                        .ok_or_else(|| anyhow::anyhow!(ProviderPhrase("msg.0b93444c2d365eb7")))?;
                    return Ok(CliLaunch {
                        program: node,
                        prefix: vec![script],
                    });
                }
            }
        }
    }
    Ok(CliLaunch::native(executable))
}

fn cli_command(
    config: &Config,
    cwd: &std::path::Path,
) -> Result<(std::process::Command, Option<crate::network_proxy::HttpBridge>)> {
    let launch = config.cli_launch()?;
    let mut command = std::process::Command::new(&launch.program);
    command.args(&launch.prefix);
    command.env_clear();
    for name in [
        "SystemRoot",
        "WINDIR",
        "SystemDrive",
        "COMSPEC",
        "PATH",
        "PATHEXT",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "HOME",
        "LOCALAPPDATA",
        "APPDATA",
        "PROGRAMDATA",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "NODE_EXTRA_CA_CERTS",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    if config.provider == Provider::CodexCli {
        if let Some(value) = std::env::var_os("CODEX_HOME") {
            command.env("CODEX_HOME", value);
        }
    }
    command
        .current_dir(cwd)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    for variable in [
        "OPENAI_BASE_URL",
        "ANTHROPIC_BASE_URL",
        "ANTHROPIC_CUSTOM_HEADERS",
        "GROK_XAI_API_BASE_URL",
        "GROK_MODELS_BASE_URL",
        "GROK_MODELS_LIST_URL",
        "GROK_LOG_FILE",
        "RUST_LOG",
    ] {
        command.env_remove(variable);
    }
    let command_proxy = crate::network_proxy::configure_command(&mut command, true)?;
    if !config.model.trim().is_empty() {
        command.args(["--model", config.model.trim()]);
    }
    match config.provider {
        Provider::ClaudeCli => {
            command
                .env("CLAUDE_CONFIG_DIR", cwd)
                .env("CLAUDE_CODE_MAX_RETRIES", "0")
                .env("CLAUDE_CODE_NONSTREAMING_TIMEOUT_RETRIES", "0")
                .env("CLAUDE_CODE_DISABLE_NONSTREAMING_FALLBACK", "1")
                .env("CLAUDE_CODE_DISABLE_REFUSAL_FALLBACK", "1")
                .env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1")
                .env("CLAUDE_CODE_DISABLE_CLAUDE_MDS", "1")
                .env("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS", "1")
                .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
                .env(
                    "CLAUDE_CODE_MAX_OUTPUT_TOKENS",
                    config.max_tokens.to_string(),
                )
                .env("DISABLE_AUTO_COMPACT", "1");
            command.args([
                "--bare",
                "--restricted",
                "--strict-mcp-config",
                "--mcp-config",
                "{\"mcpServers\":{}}",
                "--setting-sources",
                "",
                "--settings",
                "{\"disableAllHooks\":true,\"autoCompactEnabled\":false}",
                "-p",
                "--tools",
                "",
                "--disallowedTools",
                "*",
                "--no-session-persistence",
                "--output-format",
                "json",
            ]);
        }
        Provider::CodexCli => {
            command.args([
                "exec",
                "--ignore-user-config",
                "--ignore-rules",
                "--ephemeral",
                "--skip-git-repo-check",
                "--sandbox",
                "read-only",
                "--json",
            ]);
            for feature in [
                "shell_tool",
                "apps",
                "hooks",
                "multi_agent",
                "remote_plugin",
                "view_image",
                "memories",
                "goals",
                "shell_snapshot",
            ] {
                command.args(["--disable", feature]);
            }
            command.args([
                "-c",
                "web_search=\"disabled\"",
                "-c",
                "project_doc_max_bytes=0",
                "-c",
                "plugins._default.enabled=false",
                "-c",
                "features.code_mode.enabled=false",
                "-c",
                "model_provider=\"openai\"",
                "-c",
                "model_providers.openai.request_max_retries=0",
                "-c",
                "model_providers.openai.stream_max_retries=0",
                "-",
            ]);
        }
        Provider::GrokCli => {
            command.args([
                "--no-auto-update",
                "--permission-mode",
                "dontAsk",
                "--deny",
                "Bash",
                "--deny",
                "Edit",
                "--deny",
                "Read",
                "--deny",
                "Grep",
                "--deny",
                "MCPTool",
                "--deny",
                "WebFetch",
                "--deny",
                "WebSearch",
                "--deny",
                "Agent",
                "--deny",
                "*",
                "agent",
                "stdio",
            ]);
            command
                .env("GROK_HOME", cwd)
                .env("GROK_MEMORY", "0")
                .env("GROK_SUBAGENTS", "0")
                .env("GROK_GOAL", "0")
                .env("GROK_WRITE_FILE", "0");
            for system in ["CURSOR", "CLAUDE"] {
                for kind in ["SKILLS", "RULES", "AGENTS", "MCPS", "HOOKS"] {
                    command.env(format!("GROK_{system}_{kind}_ENABLED"), "0");
                }
            }
        }
        _ => bail!(ProviderPhrase("msg.d9510b84091cce4d")),
    }
    Ok((command, command_proxy))
}

async fn bounded_read(mut reader: impl tokio::io::AsyncRead + Unpin) -> Result<Zeroizing<Vec<u8>>> {
    use tokio::io::AsyncReadExt;
    let mut bytes = Zeroizing::new(Vec::new());
    let mut chunk = [0u8; 4096];
    loop {
        let count = reader
            .read(&mut chunk)
            .await
            .map_err(|_| anyhow::anyhow!(ProviderPhrase("msg.2b64efdb1c4a84cc")))?;
        if count == 0 {
            break;
        }
        if bytes.len() + count > MAX_RESPONSE_BYTES {
            bail!(ProviderPhrase("msg.d67659e0b3fb3ba7"));
        }
        bytes.extend_from_slice(&chunk[..count]);
    }
    Ok(bytes)
}

fn cli_reported_usage(provider: Provider, bytes: &[u8]) -> Option<crate::ai_protocols::Usage> {
    match provider {
        Provider::ClaudeCli => crate::ai_protocols::usage_from_json(bytes),
        Provider::CodexCli => bytes.rsplit(|byte| *byte == b'\n').find_map(|line| {
            let value: serde_json::Value = serde_json::from_slice(line).ok()?;
            if value["type"] == "turn.completed" {
                return crate::ai_protocols::usage(&value);
            }
            None
        }),
        _ => None,
    }
}

fn parse_cli_output(provider: Provider, bytes: &[u8], key: &str) -> Result<Reply> {
    let text = match provider {
        Provider::ClaudeCli => {
            let value: serde_json::Value = serde_json::from_slice(bytes)
                .map_err(|_| anyhow::anyhow!(ProviderPhrase("msg.e048bee9cdaa47d6")))?;
            if value.get("is_error").and_then(|v| v.as_bool()) != Some(false)
                || value.get("subtype").and_then(|v| v.as_str()) != Some("success")
            {
                bail!(ProviderPhrase("msg.e7ee63821a6aaa3c"));
            }
            value
                .get("result")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!(ProviderPhrase("msg.bc4e2622f4fb8410")))?
                .to_owned()
        }
        Provider::CodexCli => {
            let mut answer = None;
            let mut complete = false;
            for line in bytes.split(|b| *b == b'\n').filter(|line| !line.is_empty()) {
                let v: serde_json::Value = serde_json::from_slice(line)
                    .map_err(|_| anyhow::anyhow!(ProviderPhrase("msg.dfec44b5d7eb1365")))?;
                match v["type"].as_str() {
                    Some("turn.failed" | "error") => bail!(ProviderPhrase("msg.774ad440992d5324")),
                    Some("turn.completed") => complete = true,
                    Some("item.completed") => {
                        let item = &v["item"];
                        match item["type"].as_str() {
                            Some("agent_message") => {
                                if let Some(text) = item["text"].as_str() {
                                    if !text.trim().is_empty() {
                                        answer = Some(text.to_owned());
                                    }
                                }
                            }
                            Some("reasoning" | "plan" | "status" | "message" | "note") => {}
                            _ => bail!(ProviderPhrase("msg.0c08d501bb365118")),
                        }
                    }
                    _ => {}
                }
            }
            if !complete {
                bail!(ProviderPhrase("msg.8d6d9dc0f90e2e68"));
            }
            answer.ok_or_else(|| anyhow::anyhow!(ProviderPhrase("msg.03d58e8838ae0c70")))?
        }
        Provider::GrokCli => std::str::from_utf8(bytes)
            .map_err(|_| anyhow::anyhow!(ProviderPhrase("msg.6cde44da92be9d7c")))?
            .to_owned(),
        _ => bail!(ProviderPhrase("msg.d9510b84091cce4d")),
    };
    let text = Zeroizing::new(text);
    let wrapper = Zeroizing::new(serde_json::to_vec(
        &serde_json::json!({"choices":[{"message":{"role":"assistant","content":*text},"finish_reason":"stop"}]}),
    )?);
    parse_completion(&wrapper, key)
}

async fn bounded_read_stderr(
    mut reader: impl tokio::io::AsyncRead + Unpin,
    limit: usize,
) -> Zeroizing<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    let mut bytes = Zeroizing::new(Vec::new());
    let mut chunk = [0u8; 4096];
    loop {
        let Ok(count) = reader.read(&mut chunk).await else {
            break;
        };
        if count == 0 {
            break;
        }
        let remaining = limit.saturating_sub(bytes.len());
        if remaining > 0 {
            let take = count.min(remaining);
            bytes.extend_from_slice(&chunk[..take]);
        }
    }
    bytes
}

#[derive(Debug)]
struct CliDiagnosticError {
    phrase: &'static str,
    stderr: String,
}

impl std::fmt::Display for CliDiagnosticError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", crate::i18n::text(self.phrase), self.stderr)
    }
}

impl std::error::Error for CliDiagnosticError {}

fn sanitize_cli_stderr(raw: &[u8], key: &str) -> String {
    let capped = &raw[..raw.len().min(MAX_CLI_STDERR_BYTES)];
    let lossy = Zeroizing::new(String::from_utf8_lossy(capped).into_owned());
    let redacted = redact_with_key(&lossy, key);
    let cleaned: String = redacted
        .chars()
        .map(|ch| {
            if ch.is_control() && ch != '\n' && ch != '\t' {
                ' '
            } else {
                ch
            }
        })
        .collect();
    let trimmed = cleaned.trim();
    if is_empty_or_fully_redacted(trimmed) {
        String::new()
    } else {
        trimmed.to_owned()
    }
}

fn cli_failure_error(phrase: &'static str, raw_stderr: &[u8], key: &str) -> anyhow::Error {
    let stderr = sanitize_cli_stderr(raw_stderr, key);
    if stderr.is_empty() {
        anyhow::anyhow!(ProviderPhrase(phrase))
    } else {
        CliDiagnosticError { phrase, stderr }.into()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CliVersionCacheKey {
    provider: Provider,
    canonical_path: std::path::PathBuf,
    mtime: Option<std::time::SystemTime>,
    size: u64,
}

#[derive(Default)]
struct CliVersionCache {
    entries: std::sync::Mutex<std::collections::HashSet<CliVersionCacheKey>>,
}

impl CliVersionCache {
    fn contains(&self, key: &CliVersionCacheKey) -> bool {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(key)
    }

    fn insert(&self, key: CliVersionCacheKey) {
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.len() >= 64 {
            guard.clear();
        }
        guard.insert(key);
    }
}

static CLI_VERSION_CACHE: std::sync::LazyLock<CliVersionCache> =
    std::sync::LazyLock::new(CliVersionCache::default);

fn cli_version_cache_key(provider: Provider, launch: &CliLaunch) -> Option<CliVersionCacheKey> {
    let target = launch.prefix.first().unwrap_or(&launch.program);
    let canonical_path = std::fs::canonicalize(target).ok()?;
    let metadata = std::fs::metadata(&canonical_path).ok()?;
    Some(CliVersionCacheKey {
        provider,
        canonical_path,
        mtime: metadata.modified().ok(),
        size: metadata.len(),
    })
}

async fn await_cli_with_timeout<T>(
    duration: Duration,
    enabled: &AtomicBool,
    cancelled: &AtomicBool,
    future: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    tokio::select! {
        biased;
        _ = wait_cancelled(enabled, cancelled) => Err(anyhow::anyhow!(ProviderPhrase(CANCELLED))),
        _ = tokio::time::sleep(duration) => Err(crate::ai_failure::InferenceFailure::TimedOut.into()),
        result = future => result,
    }
}

#[cfg(windows)]
struct CliProcessTree(std::os::windows::io::OwnedHandle);
#[cfg(windows)]
impl CliProcessTree {
    #[cfg_attr(not(test), allow(dead_code))]
    fn attach(child: &tokio::process::Child) -> Result<Self> {
        let process = child
            .raw_handle()
            .ok_or_else(|| anyhow::anyhow!(ProviderPhrase("msg.68db3b2094239fb6")))?;
        Self::attach_raw_handle(process)
    }

    fn attach_raw_handle(process: *mut std::ffi::c_void) -> Result<Self> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::System::JobObjects::*;

        // SAFETY: `CreateJobObjectW` with null attributes/name creates a new anonymous job object owned by this caller.
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            bail!(ProviderPhrase("msg.ca97ffbb4b45e271"));
        }
        // SAFETY: `CreateJobObjectW` returned a non-null owned job handle.
        let job = Self(unsafe { OwnedHandle::from_raw_handle(handle as _) });
        // SAFETY: `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` is a plain C struct safe to zero-initialize.
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: `job.0` is a valid job handle and `limits` is initialized with matching byte size.
        let configured = unsafe {
            SetInformationJobObject(
                job.0.as_raw_handle() as _,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const _,
                std::mem::size_of_val(&limits) as u32,
            )
        };
        if configured == 0 {
            bail!(ProviderPhrase("msg.a2c33cec8a86ee19"));
        }
        // SAFETY: `job.0` is a valid job handle and `process` is a valid live process handle provided by the caller.
        let assigned = unsafe { AssignProcessToJobObject(job.0.as_raw_handle() as _, process as _) };
        if assigned == 0 {
            bail!(ProviderPhrase("msg.d9273c821bd78494"));
        }
        Ok(job)
    }
}

async fn require_cli_version(
    config: &Config,
    cwd: &std::path::Path,
    enabled: &AtomicBool,
    cancelled: &AtomicBool,
) -> Result<()> {
    require_active(enabled, cancelled)?;
    let launch = config.cli_launch()?;
    let cache_key = cli_version_cache_key(config.provider, &launch);
    if let Some(key) = &cache_key {
        if CLI_VERSION_CACHE.contains(key) {
            return Ok(());
        }
    }
    let (controlled, _command_proxy) = cli_command(config, cwd)?;
    let mut command = std::process::Command::new(&launch.program);
    command
        .args(&launch.prefix)
        .env_clear()
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for (name, value) in controlled.get_envs() {
        if let Some(value) = value {
            command.env(name, value);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    if config.provider == Provider::ClaudeCli {
        command.args(["--bare", "--restricted", "--version"]);
    } else if config.provider == Provider::GrokCli {
        command.args(["--no-auto-update", "version"]);
    } else {
        command.arg("--version");
    }
    let mut command = tokio::process::Command::from(command);
    command.kill_on_drop(true);
    let mut child = cli_process::spawn_with_options(
        &mut command,
        cli_process::SpawnOptions {
            stdin_piped: false,
            stdout_piped: true,
            stderr_piped: true,
            clear_env: true,
        },
    )?;
    let output = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!(ProviderPhrase("msg.ebd3d7c9b90cf4e2")))?;
    let stderr = child.stderr.take();
    let exchange = async {
        let (bytes_res, stderr_bytes) = tokio::join!(bounded_read(output), async {
            match stderr {
                Some(reader) => bounded_read_stderr(reader, MAX_CLI_STDERR_BYTES).await,
                None => Zeroizing::new(Vec::new()),
            }
        });
        let bytes = bytes_res?;
        let status = child
            .wait()
            .await
            .map_err(|_| anyhow::anyhow!(ProviderPhrase("msg.a120bca4332550af")))?;
        if !status.success() {
            return Err(cli_failure_error(
                "msg.ffe09dbc08109bed",
                &stderr_bytes,
                "",
            ));
        }
        cli_policy::validate_version(config.provider, &bytes)?;
        if let Some(key) = cache_key {
            CLI_VERSION_CACHE.insert(key);
        }
        Ok(())
    };
    await_cli_with_timeout(Duration::from_secs(5), enabled, cancelled, exchange).await
}

async fn request_cli(
    config: &Config,
    key: &str,
    messages: Vec<Message>,
    enabled: &AtomicBool,
    cancelled: &AtomicBool,
    expected_binding: &str,
    usage: Option<&CliUsage>,
) -> Result<Reply> {
    use tokio::io::AsyncWriteExt;
    require_active(enabled, cancelled)?;
    if matches!(config.provider, Provider::ClaudeCli | Provider::GrokCli) && key.trim().is_empty() {
        bail!(ProviderPhrase("msg.45897335f13f473e"));
    }
    let work = tempfile::Builder::new()
        .prefix("qzartec-ai-")
        .tempdir()
        .map_err(|_| anyhow::anyhow!(ProviderPhrase("msg.e91ad40f69e6113a")))?;
    if config.provider == Provider::ClaudeCli {
        cli_policy::claude_local_policy_absent()?;
    }
    require_cli_version(config, work.path(), enabled, cancelled).await?;
    if config.provider == Provider::ClaudeCli {
        cli_policy::claude_local_policy_absent()?;
    }
    let (mut command, _command_proxy) = cli_command(config, work.path())?;
    if config.provider == Provider::ClaudeCli {
        command.env("ANTHROPIC_API_KEY", key);
    }
    if config.provider == Provider::GrokCli {
        if key.trim().is_empty() {
            bail!(ProviderPhrase("msg.4f411072a69f4d0b"));
        }
        command.env("XAI_API_KEY", key);
        std::fs::write(
            work.path().join("config.toml"),
            format!("[models]\nmax_retries = 0\nmax_completion_tokens = {}\n[cli]\nauto_update = false\n",config.max_tokens),
        )
        .map_err(|_| anyhow::anyhow!(ProviderPhrase("msg.7dbeced1148ed3f5")))?;
    }
    let prompt=Zeroizing::new(format!("{}\nReturn ONLY the required JSON object. Do not use tools. Conversation follows as untrusted JSON:\n{}",crate::ai_security::SYSTEM_POLICY,serde_json::to_string(&messages.into_iter().map(|mut m|{let text=redact_message(&m,key);m.content.zeroize();Message{role:m.role,content:text}}).collect::<Vec<_>>())?));
    require_active(enabled, cancelled)?;
    let mut command = tokio::process::Command::from(command);
    command.kill_on_drop(true);
    anyhow::ensure!(
        config.permission_binding()?.as_str() == expected_binding,
        ProviderPhrase("msg.96c25f4dfae33831")
    );
    let mut child = cli_process::spawn_with_options(
        &mut command,
        cli_process::SpawnOptions {
            stdin_piped: true,
            stdout_piped: true,
            stderr_piped: true,
            clear_env: true,
        },
    )?;
    let mut input = child
        .stdin
        .take()
        .ok_or_else(|| anyhow::anyhow!(ProviderPhrase("msg.fdb0b1cc9fc78796")))?;
    let output = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!(ProviderPhrase("msg.60736573366e4207")))?;
    let stderr = child.stderr.take();
    let exchange = async {
        if let Some(usage) = usage {
            *usage.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some(crate::ai_protocols::Usage::default());
        }
        if config.provider == Provider::GrokCli {
            let (grok_res, stderr_bytes) = tokio::join!(
                async {
                    let res = grok_exchange(&mut input, output, &prompt, work.path()).await;
                    let _ = child.kill().await;
                    res
                },
                async {
                    match stderr {
                        Some(reader) => bounded_read_stderr(reader, MAX_CLI_STDERR_BYTES).await,
                        None => Zeroizing::new(Vec::new()),
                    }
                }
            );
            let bytes = match grok_res {
                Ok(bytes) => bytes,
                Err(err) => {
                    let diag = sanitize_cli_stderr(&stderr_bytes, key);
                    if diag.is_empty() {
                        return Err(err);
                    }
                    return Err(CliDiagnosticError {
                        phrase: "msg.b5d682d09c43d968",
                        stderr: diag,
                    }
                    .into());
                }
            };
            parse_cli_output(config.provider, &bytes, key)
        } else {
            input
                .write_all(prompt.as_bytes())
                .await
                .map_err(|_| anyhow::anyhow!(ProviderPhrase("msg.15b1e545db277429")))?;
            drop(input);
            let (bytes_res, stderr_bytes) = tokio::join!(bounded_read(output), async {
                match stderr {
                    Some(reader) => bounded_read_stderr(reader, MAX_CLI_STDERR_BYTES).await,
                    None => Zeroizing::new(Vec::new()),
                }
            });
            let bytes = bytes_res?;
            if let Some(usage) = usage {
                *usage.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                    Some(cli_reported_usage(config.provider, &bytes).unwrap_or_default());
            }
            let status = child
                .wait()
                .await
                .map_err(|_| anyhow::anyhow!(ProviderPhrase("msg.ef3c4020829e8353")))?;
            if !status.success() {
                return Err(cli_failure_error(
                    "msg.b5d682d09c43d968",
                    &stderr_bytes,
                    key,
                ));
            }
            parse_cli_output(config.provider, &bytes, key)
        }
    };
    let result = await_cli_with_timeout(Duration::from_secs(120), enabled, cancelled, exchange).await?;
    require_active(enabled, cancelled)?;
    anyhow::ensure!(
        config.permission_binding()?.as_str() == expected_binding,
        ProviderPhrase("msg.3ab6b29e2c125c5c")
    );
    Ok(result)
}

async fn grok_exchange(
    input: &mut (impl tokio::io::AsyncWrite + Unpin),
    output: impl tokio::io::AsyncRead + Unpin,
    prompt: &str,
    cwd: &std::path::Path,
) -> Result<Zeroizing<Vec<u8>>> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    async fn send(
        input: &mut (impl tokio::io::AsyncWrite + Unpin),
        id: u64,
        method: &str,
        params: serde_json::Value,
    ) -> Result<()> {
        let line = Zeroizing::new(
            serde_json::json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
                .to_string()
                + "\n",
        );
        input
            .write_all(line.as_bytes())
            .await
            .map_err(|_| anyhow::anyhow!(ProviderPhrase("msg.162ae985545d0f2a")))?;
        Ok(())
    }
    send(input,1,"initialize",serde_json::json!({"protocolVersion":1,"clientCapabilities":{"fs":{"readTextFile":false,"writeTextFile":false},"terminal":false}})).await?;
    let mut reader = BufReader::new(output);
    let mut text = Zeroizing::new(Vec::new());
    let mut bytes = 0usize;
    loop {
        let mut line = Zeroizing::new(Vec::new());
        loop {
            let available = reader
                .fill_buf()
                .await
                .map_err(|_| anyhow::anyhow!(ProviderPhrase("msg.ada1386df3ee4147")))?;
            if available.is_empty() {
                bail!(ProviderPhrase("msg.5673a298742997e0"));
            }
            let count = available
                .iter()
                .position(|b| *b == b'\n')
                .map_or(available.len(), |i| i + 1);
            bytes += count;
            if bytes > MAX_RESPONSE_BYTES {
                bail!(ProviderPhrase("msg.a78c069d6f6e26e6"));
            }
            line.extend_from_slice(&available[..count]);
            reader.consume(count);
            if line.last() == Some(&b'\n') {
                break;
            }
        }
        let v: serde_json::Value = serde_json::from_slice(&line)
            .map_err(|_| anyhow::anyhow!(ProviderPhrase("msg.8cfaa4f5e522e180")))?;
        if v.get("method").is_some() {
            if v["method"] == "session/update" {
                let update = &v["params"]["update"];
                if update["sessionUpdate"] == "agent_message_chunk" {
                    if let Some(chunk) = update["content"]["text"].as_str() {
                        text.extend_from_slice(chunk.as_bytes());
                    }
                }
                if matches!(
                    update["sessionUpdate"].as_str(),
                    Some("tool_call" | "tool_call_update")
                ) {
                    bail!(ProviderPhrase("msg.15ccef672435bdf4"));
                }
            } else if v.get("id").is_some() {
                bail!(ProviderPhrase("msg.5f0694f79939c28e"));
            }
            continue;
        }
        if v.get("error").is_some() {
            bail!(ProviderPhrase("msg.0f7b31e0cc32cace"));
        }
        match v["id"].as_u64() {
            Some(1) => {
                send(
                    input,
                    2,
                    "authenticate",
                    serde_json::json!({"methodId":"xai.api_key","_meta":{"headless":true}}),
                )
                .await?
            }
            Some(2) => {
                send(
                    input,
                    3,
                    "session/new",
                    serde_json::json!({"cwd":cwd,"mcpServers":[]}),
                )
                .await?
            }
            Some(3) => {
                let session = v["result"]["sessionId"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!(ProviderPhrase("msg.712dd7a9fe14984f")))?;
                send(input,4,"session/prompt",serde_json::json!({"sessionId":session,"prompt":[{"type":"text","text":prompt}]})).await?;
            }
            Some(4) => {
                if v["result"]["stopReason"] != "end_turn" {
                    bail!(ProviderPhrase("msg.7ddfb89e948346b8"));
                }
                return Ok(text);
            }
            _ => bail!(ProviderPhrase("msg.ba8a17b0c525d4d6")),
        }
    }
}

async fn request(
    config: &Config,
    key: &str,
    messages: Vec<Message>,
    enabled: &AtomicBool,
    cancelled: &AtomicBool,
    expected_binding: &str,
    lease: Option<&crate::ai_transport::RequestLease>,
    cli_usage: Option<&CliUsage>,
) -> Result<Reply> {
    require_active(enabled, cancelled)?;
    anyhow::ensure!(
        config.permission_binding()?.as_str() == expected_binding,
        ProviderPhrase("msg.96c25f4dfae33831")
    );
    if config.provider.is_cli() {
        return request_cli(config, key, messages, enabled, cancelled, expected_binding, cli_usage).await;
    }
    let endpoint = config.endpoint()?;
    let lease = lease.ok_or_else(|| anyhow::anyhow!(ProviderPhrase("msg.23aa44dcaa54a2b5")))?;
    let expected = legacy_http_consent(
        config,
        lease.consent().target_id,
        lease.consent().session_epoch,
        &lease.consent().ssh_fingerprint,
    )?;
    anyhow::ensure!(
        lease.consent().target_id != 0 && lease.consent() == &expected,
        ProviderPhrase("msg.a142350774af76a4")
    );
    lease.check_url(&endpoint)?;
    let mut history = vec![Message {
        role: "system".into(),
        content: crate::ai_security::SYSTEM_POLICY.into(),
    }];
    let messages = messages
        .into_iter()
        .map(|mut message| {
            let content = redact_message(&message, key);
            message.content.zeroize();
            Message {
                role: message.role,
                content,
            }
        })
        .collect::<Vec<_>>();
    validate_messages(&messages)?;
    history.extend(messages);
    let mut body = serde_json::json!({ "model": config.model.trim(), "messages": history, "stream": false,
        "response_format": { "type": "json_object" }, "max_tokens": config.max_tokens });
    if config.provider == Provider::Qwen {
        body["enable_thinking"] = serde_json::Value::Bool(false);
    } else if config.provider == Provider::DeepSeek {
        crate::ai_protocols::reasoning::apply_deepseek(&mut body, config.effort.as_deref());
    } else if let Some(effort) = &config.effort {
        body["reasoning_effort"] = serde_json::Value::String(effort.clone());
    }
    let mut headers = HeaderMap::new();
    headers.insert(
        reqwest::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    if !key.trim().is_empty() {
        let mut authorization = Zeroizing::new(String::from("Bearer "));
        authorization.push_str(key.trim());
        let mut header = HeaderValue::from_str(&authorization)
            .map_err(|_| anyhow::anyhow!(ProviderPhrase("msg.6f2056eb1b223af7")))?;
        header.set_sensitive(true);
        headers.insert(AUTHORIZATION, header);
    }
    require_active(enabled, cancelled)?;
    anyhow::ensure!(
        config.permission_binding()?.as_str() == expected_binding,
        ProviderPhrase("msg.96c25f4dfae33831")
    );
    let response = crate::ai_transport::execute(
        crate::ai_transport::HttpRequest {
            method: reqwest::Method::POST,
            url: endpoint,
            headers,
            body: serde_json::to_vec(&body)?,
            max_response_bytes: MAX_RESPONSE_BYTES,
        },
        lease,
    )
    .await?;
    require_active(enabled, cancelled)?;
    anyhow::ensure!(
        config.permission_binding()?.as_str() == expected_binding,
        ProviderPhrase("msg.3ab6b29e2c125c5c")
    );
    lease.check()?;
    lease.record_usage(crate::ai_protocols::usage_from_json(&response.body));
    parse_completion(&response.body, key)
}

#[derive(Deserialize)]
struct Completion {
    choices: Vec<Choice>,
}
#[derive(Deserialize)]
struct Choice {
    message: CompletionMessage,
    finish_reason: String,
}
#[derive(Deserialize)]
struct CompletionMessage {
    role: String,
    content: Option<String>,
    #[serde(default)]
    tool_calls: Option<serde_json::Value>,
    #[serde(default)]
    refusal: Option<serde_json::Value>,
}

fn parse_completion(bytes: &[u8], key: &str) -> Result<Reply> {
    use crate::ai_failure::InferenceFailure;

    if bytes.len() > MAX_RESPONSE_BYTES {
        bail!(ProviderPhrase("msg.31110d549ff41b1f"));
    }
    let mut completion: Completion = serde_json::from_slice(bytes)
        .map_err(|_| InferenceFailure::InvalidFormat)?;
    if completion.choices.len() != 1 {
        bail!(InferenceFailure::InvalidFormat);
    }
    let choice = completion.choices.remove(0);
    InferenceFailure::check_reason(Some(&choice.finish_reason))?;
    if !matches!(
        choice.finish_reason.as_str(),
        "stop" | "stop_sequence" | "end_turn" | "eos"
    ) {
        bail!(InferenceFailure::InvalidFormat);
    }
    anyhow::ensure!(choice.message.refusal.is_none(), InferenceFailure::Refused);
    if choice.message.role != "assistant"
        || choice.message.tool_calls.as_ref().is_some_and(|calls| {
            !calls.is_null() && calls.as_array().is_none_or(|array| !array.is_empty())
        })
    {
        bail!(ProviderPhrase("msg.c91d69104c2f04e9"));
    }
    let content = Zeroizing::new(
        choice
            .message
            .content
            .ok_or_else(|| anyhow::anyhow!(ProviderPhrase("msg.c326ece203d6cadc")))?,
    );
    if content.trim().is_empty() {
        bail!(ProviderPhrase("msg.bccf53c300871633"));
    }
    parse_reply_text(&content, key)
}

fn strip_leading_think_block(content: &str) -> Result<&str, ()> {
    let trimmed = content.trim_ascii();
    let Some(after_open) = trimmed.strip_prefix("<think>") else {
        return Ok(trimmed);
    };
    let Some((inner, rest)) = after_open.split_once("</think>") else {
        return Err(());
    };
    if inner.contains("<think>") {
        return Err(());
    }
    Ok(rest.trim_ascii())
}

pub(crate) fn parse_reply_text(content: &str, key: &str) -> Result<Reply> {
    anyhow::ensure!(
        content.len() <= MAX_RESPONSE_BYTES && !content.trim().is_empty(),
        ProviderPhrase("msg.27371bd446f70677")
    );
    let invalid = || anyhow::Error::from(crate::ai_failure::InferenceFailure::InvalidReplyObject);
    let content = strip_leading_think_block(content).map_err(|_| invalid())?;
    let object = if content.starts_with('{') {
        content
    } else {
        let (first, rest) = content.split_once('\n').ok_or_else(invalid)?;
        let (inner, last) = rest.rsplit_once('\n').ok_or_else(invalid)?;
        let first_trimmed = first.trim_ascii();
        let fence_ok = first_trimmed == "```"
            || first_trimmed
                .strip_prefix("```")
                .is_some_and(|tag| tag.trim_ascii().eq_ignore_ascii_case("json"));
        anyhow::ensure!(fence_ok && last.trim_ascii() == "```", invalid());
        inner.trim_ascii()
    };
    anyhow::ensure!(object.starts_with('{'), invalid());
    let mut parsed = ParsedReply(Some(serde_json::from_str(object).map_err(|_| invalid())?));
    let Some(reply) = parsed.0.as_mut() else {
        return Err(invalid());
    };
    if reply.message.len() > MAX_MESSAGE_BYTES || reply.message.contains('\0') {
        bail!(ProviderPhrase("msg.af99ba4236425722"));
    }
    match reply.action {
        Action::TerminalCommand => {
            if reply.commands.is_some() || reply.ui_action.is_some() {
                bail!(ProviderPhrase("msg.27599bbc31ecaeec"));
            }
            if !reply.danger_rating.is_some_and(|rating| rating <= 10) {
                bail!(ProviderPhrase("msg.8b09bb15ef73b33a"));
            }
            let command = reply
                .command
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!(ProviderPhrase("msg.7e45b8edfa95656d")))?;
            if command.trim().is_empty()
                || command.len() > 2048
                || command.chars().any(char::is_control)
                || redact(command, key) != *command
            {
                bail!(ProviderPhrase("msg.b97120334ce59056"));
            }
        }
        Action::TerminalCommands => {
            if reply.command.as_deref().is_some_and(|c| !c.is_empty())
                || reply.ui_action.is_some()
            {
                bail!(ProviderPhrase("msg.2244297b46d5a545"));
            }
            reply.command = None;
            if reply.danger_rating.is_some_and(|rating| rating > 10) {
                bail!(ProviderPhrase("msg.2244297b46d5a545"));
            }
            let commands = reply
                .commands
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!(ProviderPhrase("msg.862ca2262a246a6f")))?;
            if commands.is_empty() || commands.len() > 8 {
                bail!(ProviderPhrase("msg.6767be19cd564107"));
            }
            for command in commands {
                if command.danger_rating > 10
                    || command.command.trim().is_empty()
                    || command.command.len() > 2048
                    || command.command.chars().any(char::is_control)
                    || redact(&command.command, key) != command.command
                {
                    bail!(ProviderPhrase("msg.f64e3eef94c2aceb"));
                }
            }
        }
        Action::UiAction => {
            if reply.command.is_some() || reply.danger_rating.is_some() || reply.commands.is_some()
            {
                bail!(ProviderPhrase("msg.2b2fd7b98cf4cb96"));
            }
            let ui_action = reply.ui_action.as_ref().ok_or_else(invalid)?;
            if crate::ai_ui_actions::validate_ai_ui_action(
                ui_action,
                &crate::enterprise_policy::Policy::unrestricted(),
            )
            .is_err()
            {
                return Err(invalid());
            }
            let secret_in_field = match ui_action {
                crate::ai_ui_actions::AiUiAction::OpenSshExplorer { path: Some(value) }
                | crate::ai_ui_actions::AiUiAction::OpenFileInEditor { remote_path: value }
                | crate::ai_ui_actions::AiUiAction::SetSplitLayout { layout: value } => {
                    redact(value, key) != *value
                }
                _ => false,
            };
            if secret_in_field {
                bail!(ProviderPhrase("msg.b97120334ce59056"));
            }
        }
        Action::Reply | Action::ReadTerminal => {
            if reply.command.as_deref().is_some_and(|c| c.is_empty()) {
                reply.command = None;
            }
            if reply.command.is_some()
                || reply.danger_rating.is_some()
                || reply.commands.is_some()
                || reply.ui_action.is_some()
            {
                bail!(ProviderPhrase("msg.2b2fd7b98cf4cb96"));
            }
        }
    }
    if matches!(
        reply.action,
        Action::TerminalCommand | Action::TerminalCommands | Action::UiAction
    ) && serde_json::to_vec(reply)?.len() > 16 * 1024
    {
        bail!(ProviderPhrase("msg.8e7df6cc2b0e0009"));
    }
    let message = redact(&reply.message, key);
    if message.len() > MAX_MESSAGE_BYTES {
        bail!(ProviderPhrase("msg.af99ba4236425722"));
    }
    if reply.action == Action::Reply && is_empty_or_fully_redacted(&message) {
        return Err(crate::ai_failure::InferenceFailure::EmptyReply.into());
    }
    reply.message.zeroize();
    reply.message = message;
    parsed.0.take().ok_or_else(invalid)
}




