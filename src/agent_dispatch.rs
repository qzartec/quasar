use crate::command_palette::{Command, CommandSafety};
use quasar_base::agent_protocol::{
    AgentErrorCode, AgentRequest, AgentResponse, CommandBlockSnapshot, CommandDescriptor,
    ConnectionSummary, FilesPanelSnapshot, ScreenshotResponse, SplitSnapshot, TabSnapshot,
    TerminalScreenSnapshot, UiTreeSnapshot, WaitIdleResult, WindowSnapshot, WorkspaceSnapshot,
    AGENT_PROTOCOL_VERSION,
};
use quasar_base::agent_security::{
    authorize_agent_call, AgentActionClass, AgentAuditLog, AgentControlConfig, AgentDenial,
    TokenBucketRateLimiter,
};
use quasar_base::enterprise_policy::Policy;
use quasar_base::paste_guard::{self, PasteAnalysis};
use quasar_base::ui_automation::{UiNodeSecurityClass, WindowSecurityClass};

pub type DispatchResult<T> = std::result::Result<T, (AgentErrorCode, String)>;

pub trait AgentHost {
    fn policy(&self) -> &Policy;
    fn agent_config(&self) -> &AgentControlConfig;
    fn audit_log_mut(&mut self) -> &mut AgentAuditLog;
    fn rate_limiter_mut(&mut self) -> &mut TokenBucketRateLimiter;

    fn workspace_snapshot(&self) -> WorkspaceSnapshot;
    fn command_list(&self) -> Vec<CommandDescriptor>;
    fn run_command(&mut self, command_id: &str) -> DispatchResult<()>;

    fn tab_open(
        &mut self,
        cwd: Option<&str>,
        ssh_profile: Option<&str>,
    ) -> DispatchResult<TabSnapshot>;
    fn tab_focus(&mut self, tab_id: u64) -> DispatchResult<()>;
    fn tab_close(&mut self, tab_id: u64) -> DispatchResult<()>;
    fn tab_set_split(
        &mut self,
        layout: &str,
        slot_tab_ids: &[Option<u64>],
    ) -> DispatchResult<SplitSnapshot>;
    fn tab_reset_split(&mut self) -> DispatchResult<SplitSnapshot>;

    fn terminal_read_screen(
        &mut self,
        tab_id: u64,
        max_chars: Option<usize>,
    ) -> DispatchResult<TerminalScreenSnapshot>;
    fn terminal_list_blocks(
        &mut self,
        tab_id: u64,
        limit: Option<usize>,
    ) -> DispatchResult<Vec<CommandBlockSnapshot>>;
    fn terminal_read_block(
        &mut self,
        tab_id: u64,
        block_index: usize,
        max_chars: Option<usize>,
    ) -> DispatchResult<CommandBlockSnapshot>;
    fn terminal_is_prod(&self, tab_id: u64) -> Option<bool>;
    fn queue_terminal_paste_confirmation(
        &mut self,
        tab_id: u64,
        command: &str,
        submit: bool,
        analysis: &PasteAnalysis,
        is_prod: bool,
    ) -> DispatchResult<()>;
    fn terminal_write_direct(
        &mut self,
        tab_id: u64,
        command: &str,
        submit: bool,
    ) -> DispatchResult<()>;
    fn terminal_wait_prompt(
        &mut self,
        request_id: &str,
        tab_id: u64,
        since_prompt_rev: u64,
        timeout_ms: u64,
    ) -> DispatchResult<serde_json::Value>;

    fn connections_list(
        &self,
        query: Option<&str>,
        limit: Option<usize>,
    ) -> Vec<ConnectionSummary>;
    fn files_list(&self, side: &str, limit: Option<usize>) -> DispatchResult<FilesPanelSnapshot>;

    fn window_list(&self) -> Vec<WindowSnapshot>;
    fn window_security_for_key(&self, window_key: &str) -> Option<WindowSecurityClass>;
    fn window_focus(&mut self, window_key: &str) -> DispatchResult<()>;
    fn window_close(&mut self, window_key: &str) -> DispatchResult<()>;

    fn ui_tree(&self, window_key: Option<&str>) -> DispatchResult<UiTreeSnapshot>;
    fn ui_node_security(
        &self,
        automation_id: &str,
    ) -> Option<(WindowSecurityClass, UiNodeSecurityClass)>;
    fn ui_enqueue_invoke(&mut self, request_id: &str, automation_id: &str) -> DispatchResult<()>;
    fn ui_enqueue_set_value(
        &mut self,
        request_id: &str,
        automation_id: &str,
        value: &str,
    ) -> DispatchResult<()>;
    fn ui_screenshot(
        &mut self,
        request_id: &str,
        window_key: Option<&str>,
        annotate: bool,
    ) -> DispatchResult<ScreenshotResponse>;
    fn ui_wait_idle(&mut self, timeout_ms: u64) -> DispatchResult<WaitIdleResult>;
}

pub fn action_class_for_request(req: &AgentRequest) -> AgentActionClass {
    match req {
        AgentRequest::Ping
        | AgentRequest::WorkspaceSnapshot
        | AgentRequest::CommandList
        | AgentRequest::ConnectionsList { .. }
        | AgentRequest::FilesList { .. }
        | AgentRequest::WindowList
        | AgentRequest::UiTree { .. }
        | AgentRequest::UiWaitIdle { .. } => AgentActionClass::ReadOnly,
        AgentRequest::TerminalReadScreen { .. }
        | AgentRequest::TerminalListBlocks { .. }
        | AgentRequest::TerminalReadBlock { .. }
        | AgentRequest::TerminalWaitPrompt { .. } => AgentActionClass::TerminalRead,
        AgentRequest::TabFocus { .. }
        | AgentRequest::TabSetSplit { .. }
        | AgentRequest::TabResetSplit
        | AgentRequest::WindowFocus { .. } => AgentActionClass::NavigateUi,
        AgentRequest::CommandRun { .. }
        | AgentRequest::TabOpen { .. }
        | AgentRequest::TabClose { .. }
        | AgentRequest::WindowClose { .. }
        | AgentRequest::UiInvoke { .. }
        | AgentRequest::UiSetValue { .. } => AgentActionClass::MutateUi,
        AgentRequest::TerminalSendCommand { .. } => AgentActionClass::TerminalInput,
        AgentRequest::UiScreenshot { .. } => AgentActionClass::Screenshot,
    }
}

fn denial_to_error_code(denial: AgentDenial) -> AgentErrorCode {
    match denial {
        AgentDenial::DisabledByPolicy => AgentErrorCode::DisabledByPolicy,
        AgentDenial::DisabledByUser => AgentErrorCode::DisabledByUser,
        AgentDenial::ReadOnlyMode => AgentErrorCode::ReadOnlyMode,
        AgentDenial::TerminalReadDisabled
        | AgentDenial::TerminalInputDisabled
        | AgentDenial::UiInvokeDisabled
        | AgentDenial::ScreenshotsDisabled => AgentErrorCode::DisabledByUser,
        AgentDenial::SecretWindowBlocked => AgentErrorCode::SecretWindowBlocked,
        AgentDenial::SecretControlBlocked => AgentErrorCode::SecretControlBlocked,
        AgentDenial::ProtectedModalBlocked => AgentErrorCode::ProtectedModalBlocked,
        AgentDenial::RateLimited => AgentErrorCode::RateLimited,
    }
}

fn target_security_for_request(
    host: &impl AgentHost,
    req: &AgentRequest,
) -> (WindowSecurityClass, Option<UiNodeSecurityClass>) {
    match req {
        AgentRequest::WindowFocus { window_key } | AgentRequest::WindowClose { window_key } => {
            let win_sec = host
                .window_security_for_key(window_key)
                .unwrap_or(WindowSecurityClass::Normal);
            (win_sec, None)
        }
        AgentRequest::UiTree { window_key } | AgentRequest::UiScreenshot { window_key, .. } => {
            let win_sec = window_key
                .as_deref()
                .and_then(|key| host.window_security_for_key(key))
                .unwrap_or(WindowSecurityClass::Normal);
            (win_sec, None)
        }
        AgentRequest::UiInvoke { automation_id }
        | AgentRequest::UiSetValue { automation_id, .. } => match host.ui_node_security(automation_id)
        {
            Some((win_sec, node_sec)) => (win_sec, Some(node_sec)),
            None => (WindowSecurityClass::Normal, None),
        },
        _ => (WindowSecurityClass::Normal, None),
    }
}

fn terminal_confirmation_reason(
    is_prod: bool,
    submit: bool,
    analysis: &PasteAnalysis,
) -> Option<&'static str> {
    if is_prod {
        Some("prod_target")
    } else if analysis.hidden > 0 {
        Some("hidden_characters")
    } else if analysis.has_heredoc {
        Some("heredoc")
    } else if analysis.has_unclosed_quote {
        Some("unclosed_quote")
    } else if analysis.is_large_paste {
        Some("large_payload")
    } else if analysis.is_dangerous() {
        Some("dangerous_command")
    } else if analysis.breaks > 0 {
        Some("multiline_command")
    } else if submit {
        Some("submit_requires_confirmation")
    } else {
        None
    }
}

fn check_mutable_ui_node(
    win_sec: WindowSecurityClass,
    node_sec: UiNodeSecurityClass,
) -> DispatchResult<()> {
    if matches!(
        win_sec,
        WindowSecurityClass::SecretVault | WindowSecurityClass::AuthChallenge
    ) {
        return Err((
            AgentErrorCode::SecretWindowBlocked,
            AgentDenial::SecretWindowBlocked.code().to_string(),
        ));
    }
    if win_sec == WindowSecurityClass::ProtectedConfirm {
        return Err((
            AgentErrorCode::ProtectedModalBlocked,
            AgentDenial::ProtectedModalBlocked.code().to_string(),
        ));
    }
    match node_sec {
        UiNodeSecurityClass::MaskedSecret | UiNodeSecurityClass::ForbiddenVault => Err((
            AgentErrorCode::SecretControlBlocked,
            AgentDenial::SecretControlBlocked.code().to_string(),
        )),
        UiNodeSecurityClass::ProtectedModal => Err((
            AgentErrorCode::ProtectedModalBlocked,
            AgentDenial::ProtectedModalBlocked.code().to_string(),
        )),
        UiNodeSecurityClass::Public => Ok(()),
    }
}

fn to_json_response(
    request_id: &str,
    value: &impl serde::Serialize,
) -> DispatchResult<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| {
        (
            AgentErrorCode::Internal,
            format!("failed to serialize response for {request_id}"),
        )
    })
}

fn execute_request(
    host: &mut impl AgentHost,
    req: AgentRequest,
    request_id: &str,
) -> DispatchResult<serde_json::Value> {
    match req {
        AgentRequest::Ping => Ok(serde_json::json!({
            "pong": true,
            "protocol_version": AGENT_PROTOCOL_VERSION,
        })),
        AgentRequest::WorkspaceSnapshot => {
            let snapshot = host.workspace_snapshot();
            to_json_response(request_id, &snapshot)
        }
        AgentRequest::CommandList => {
            let list = host.command_list();
            to_json_response(request_id, &list)
        }
        AgentRequest::CommandRun { command_id } => {
            let Some(command) = Command::from_stable_id(&command_id) else {
                return Err((AgentErrorCode::NotFound, "command not found".to_string()));
            };
            if command.safety() == CommandSafety::SecuritySensitive {
                return Err((
                    AgentErrorCode::SecretControlBlocked,
                    "security_sensitive_command".to_string(),
                ));
            }
            if !command.allowed_by_policy(host.policy()) {
                return Err((
                    AgentErrorCode::DisabledByPolicy,
                    "command_disabled_by_policy".to_string(),
                ));
            }
            host.run_command(&command_id)?;
            Ok(serde_json::json!({
                "command_id": command_id,
                "executed": true,
            }))
        }
        AgentRequest::TabOpen { cwd, ssh_profile } => {
            let tab = host.tab_open(cwd.as_deref(), ssh_profile.as_deref())?;
            to_json_response(request_id, &tab)
        }
        AgentRequest::TabFocus { tab_id } => {
            host.tab_focus(tab_id)?;
            Ok(serde_json::json!({ "tab_id": tab_id }))
        }
        AgentRequest::TabClose { tab_id } => {
            host.tab_close(tab_id)?;
            Ok(serde_json::json!({ "tab_id": tab_id }))
        }
        AgentRequest::TabSetSplit {
            layout,
            slot_tab_ids,
        } => {
            let split = host.tab_set_split(&layout, &slot_tab_ids)?;
            to_json_response(request_id, &split)
        }
        AgentRequest::TabResetSplit => {
            let split = host.tab_reset_split()?;
            to_json_response(request_id, &split)
        }
        AgentRequest::TerminalReadScreen { tab_id, max_chars } => {
            let screen = host.terminal_read_screen(tab_id, max_chars)?;
            to_json_response(request_id, &screen)
        }
        AgentRequest::TerminalListBlocks { tab_id, limit } => {
            let blocks = host.terminal_list_blocks(tab_id, limit)?;
            to_json_response(request_id, &blocks)
        }
        AgentRequest::TerminalReadBlock {
            tab_id,
            block_index,
            max_chars,
        } => {
            let block = host.terminal_read_block(tab_id, block_index, max_chars)?;
            to_json_response(request_id, &block)
        }
        AgentRequest::TerminalSendCommand {
            tab_id,
            command,
            submit,
        } => {
            let Some(is_prod) = host.terminal_is_prod(tab_id) else {
                return Err((AgentErrorCode::NotFound, "terminal_not_found".to_string()));
            };
            let analysis = paste_guard::analyze(&command);
            if let Some(reason) = terminal_confirmation_reason(is_prod, submit, &analysis) {
                host.queue_terminal_paste_confirmation(
                    tab_id, &command, submit, &analysis, is_prod,
                )?;
                return Err((AgentErrorCode::AwaitingUserConfirmation, reason.to_string()));
            }
            let sanitized = paste_guard::strip_newlines_and_hidden(&command);
            if sanitized.is_empty() {
                return Err((AgentErrorCode::InvalidRequest, "empty_command".to_string()));
            }
            let sanitized_analysis = paste_guard::analyze(&sanitized);
            if let Some(reason) =
                terminal_confirmation_reason(is_prod, false, &sanitized_analysis)
            {
                host.queue_terminal_paste_confirmation(
                    tab_id,
                    &sanitized,
                    false,
                    &sanitized_analysis,
                    is_prod,
                )?;
                return Err((AgentErrorCode::AwaitingUserConfirmation, reason.to_string()));
            }
            host.terminal_write_direct(tab_id, &sanitized, false)?;
            Ok(serde_json::json!({
                "tab_id": tab_id,
                "submitted": false,
                "bytes": sanitized.len(),
            }))
        }
        AgentRequest::TerminalWaitPrompt {
            tab_id,
            since_prompt_rev,
            timeout_ms,
        } => host.terminal_wait_prompt(request_id, tab_id, since_prompt_rev, timeout_ms),
        AgentRequest::ConnectionsList { query, limit } => {
            let list = host.connections_list(query.as_deref(), limit);
            to_json_response(request_id, &list)
        }
        AgentRequest::FilesList { side, limit } => {
            let panel = host.files_list(&side, limit)?;
            to_json_response(request_id, &panel)
        }
        AgentRequest::WindowList => {
            let windows = host.window_list();
            to_json_response(request_id, &windows)
        }
        AgentRequest::WindowFocus { window_key } => {
            if host.window_security_for_key(&window_key).is_none() {
                return Err((AgentErrorCode::NotFound, "window_not_found".to_string()));
            }
            host.window_focus(&window_key)?;
            Ok(serde_json::json!({ "window_key": window_key }))
        }
        AgentRequest::WindowClose { window_key } => {
            let Some(window_info) = host
                .window_list()
                .into_iter()
                .find(|w| w.window_key == window_key)
            else {
                return Err((AgentErrorCode::NotFound, "window_not_found".to_string()));
            };
            match window_info.security_class {
                WindowSecurityClass::SecretVault | WindowSecurityClass::AuthChallenge => {
                    return Err((
                        AgentErrorCode::SecretWindowBlocked,
                        AgentDenial::SecretWindowBlocked.code().to_string(),
                    ));
                }
                WindowSecurityClass::ProtectedConfirm => {
                    return Err((
                        AgentErrorCode::ProtectedModalBlocked,
                        AgentDenial::ProtectedModalBlocked.code().to_string(),
                    ));
                }
                WindowSecurityClass::Normal => {}
            }
            if window_info.modal || !window_info.closable {
                return Err((
                    AgentErrorCode::ProtectedModalBlocked,
                    AgentDenial::ProtectedModalBlocked.code().to_string(),
                ));
            }
            host.window_close(&window_key)?;
            Ok(serde_json::json!({ "window_key": window_key }))
        }
        AgentRequest::UiTree { window_key } => {
            if let Some(key) = window_key.as_deref() {
                if host.window_security_for_key(key).is_none() {
                    return Err((AgentErrorCode::NotFound, "window_not_found".to_string()));
                }
            }
            let snapshot = host.ui_tree(window_key.as_deref())?;
            let bounded = if snapshot.nodes.len() > quasar_base::agent_protocol::MAX_UI_TREE_NODES {
                UiTreeSnapshot::from_nodes(snapshot.window_key, snapshot.nodes)
            } else {
                snapshot
            };
            to_json_response(request_id, &bounded)
        }
        AgentRequest::UiInvoke { automation_id } => {
            let Some((win_sec, node_sec)) = host.ui_node_security(&automation_id) else {
                return Err((AgentErrorCode::NotFound, "ui_node_not_found".to_string()));
            };
            check_mutable_ui_node(win_sec, node_sec)?;
            host.ui_enqueue_invoke(request_id, &automation_id)?;
            Ok(serde_json::json!({
                "request_id": request_id,
                "automation_id": automation_id,
                "queued": true,
            }))
        }
        AgentRequest::UiSetValue {
            automation_id,
            value,
        } => {
            let Some((win_sec, node_sec)) = host.ui_node_security(&automation_id) else {
                return Err((AgentErrorCode::NotFound, "ui_node_not_found".to_string()));
            };
            check_mutable_ui_node(win_sec, node_sec)?;
            host.ui_enqueue_set_value(request_id, &automation_id, &value)?;
            Ok(serde_json::json!({
                "request_id": request_id,
                "automation_id": automation_id,
                "queued": true,
            }))
        }
        AgentRequest::UiScreenshot {
            window_key,
            annotate,
        } => {
            if let Some(key) = window_key.as_deref() {
                if host.window_security_for_key(key).is_none() {
                    return Err((AgentErrorCode::NotFound, "window_not_found".to_string()));
                }
            }
            let shot = host.ui_screenshot(request_id, window_key.as_deref(), annotate)?;
            to_json_response(request_id, &shot)
        }
        AgentRequest::UiWaitIdle { timeout_ms } => {
            let idle = host.ui_wait_idle(timeout_ms)?;
            to_json_response(request_id, &idle)
        }
    }
}

pub fn dispatch_agent_request(
    host: &mut impl AgentHost,
    req: AgentRequest,
    request_id: &str,
) -> AgentResponse {
    let action_class = action_class_for_request(&req);
    let method = req.method_name();
    let (target_win_sec, target_node_sec) = target_security_for_request(host, &req);

    if let Err(denial) = authorize_agent_call(
        host.policy(),
        host.agent_config(),
        action_class,
        target_win_sec,
        target_node_sec,
    ) {
        let code = denial.code();
        host.audit_log_mut()
            .record(request_id, method, action_class, false, code);
        return AgentResponse::err(request_id, denial_to_error_code(denial), code);
    }

    let rate = host.agent_config().effective_max_requests_per_sec();
    let allowed_rate = {
        let limiter = host.rate_limiter_mut();
        limiter.set_rate(rate);
        limiter.try_acquire()
    };
    if !allowed_rate {
        let code = AgentDenial::RateLimited.code();
        host.audit_log_mut()
            .record(request_id, method, action_class, false, code);
        return AgentResponse::err(request_id, AgentErrorCode::RateLimited, code);
    }

    if let Err(err) = req.validate() {
        let message = err.to_string();
        host.audit_log_mut()
            .record(request_id, method, action_class, false, "invalid_request");
        return AgentResponse::err(request_id, AgentErrorCode::InvalidRequest, message);
    }

    match execute_request(host, req, request_id) {
        Ok(data) => {
            host.audit_log_mut()
                .record(request_id, method, action_class, true, "ok");
            AgentResponse::ok(request_id, Some(data))
        }
        Err((error_code, message)) => {
            let reason = if error_code == AgentErrorCode::AwaitingUserConfirmation {
                format!("awaiting_user_confirmation:{message}")
            } else {
                error_code.as_str().to_string()
            };
            host.audit_log_mut()
                .record(request_id, method, action_class, false, &reason);
            AgentResponse::err(request_id, error_code, message)
        }
    }
}


