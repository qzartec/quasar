use crate::ui_dialogs;
use crate::ui_widgets;
use eframe::egui::{self, Color32, RichText, Stroke};
use quasar_base::agent_security::{
    self, AgentActionClass, AgentAuditEntry, AgentAuditLog, AgentControlConfig,
    MAX_ALLOWED_REQUESTS_PER_SEC, MIN_ALLOWED_REQUESTS_PER_SEC,
};
use quasar_base::enterprise_policy::Policy;
use std::path::Path;

pub const AGENT_SETTINGS_WINDOW_KEY: &str = "settings.agent_control";
pub const AI_AGENT_GUIDE_WINDOW_KEY: &str = "settings.ai_agent_guide";
pub const AI_AGENT_GUIDE_CONTENT_ID: &str = "settings.ai_agent_guide.content";
pub const AUDIT_VIEWER_MAX_ROWS: usize = 64;

const DEFAULT_WINDOW_WIDTH: f32 = 680.0;
const DEFAULT_WINDOW_HEIGHT: f32 = 640.0;
const MIN_LABEL_WIDTH: f32 = 110.0;
const MAX_LABEL_WIDTH: f32 = 240.0;
const AUDIT_SCROLL_HEIGHT: f32 = 172.0;

const CARD_FILL: Color32 = Color32::from_rgb(18, 22, 20);
const CARD_BORDER: Color32 = Color32::from_rgb(44, 62, 48);
const ROW_ALT_FILL: Color32 = Color32::from_rgb(22, 27, 24);
const MUTED_TEXT: Color32 = Color32::from_rgb(148, 160, 152);
const ACTIVE_GREEN: Color32 = Color32::from_rgb(80, 225, 115);
const ACTIVE_GREEN_BG: Color32 = Color32::from_rgb(22, 54, 30);
const WARN_AMBER: Color32 = Color32::from_rgb(245, 178, 72);
const WARN_AMBER_BG: Color32 = Color32::from_rgb(66, 42, 16);
const DENY_RED: Color32 = Color32::from_rgb(235, 108, 108);
const DENY_RED_BG: Color32 = Color32::from_rgb(64, 24, 24);
const BADGE_FILL: Color32 = Color32::from_rgb(92, 46, 16);
const BADGE_FILL_HOVER: Color32 = Color32::from_rgb(122, 60, 20);
const BADGE_BORDER: Color32 = Color32::from_rgb(235, 168, 62);
const BADGE_TEXT: Color32 = Color32::from_rgb(255, 236, 198);

pub const I18N_AGENT_WINDOW_TITLE: &str = "msg.e045da84e416c7bb";
pub const I18N_AGENT_SECTION_ACCESS: &str = "msg.db3eff8f47d58475";
pub const I18N_AGENT_SECTION_MCP: &str = "msg.1f55bf873a66f801";
pub const I18N_AGENT_SECTION_AUDIT: &str = "msg.4b648c3d43a8c9d6";
pub const I18N_AGENT_STATUS_LABEL: &str = "msg.ca285db3dd751eb1";
pub const I18N_AGENT_STATUS_OFF: &str = "msg.20494f41aba31c1b";
pub const I18N_AGENT_STATUS_ACTIVE_IDLE: &str = "msg.ef158deb8dadfb0d";
#[allow(dead_code)]
pub const I18N_AGENT_STATUS_ACTIVE_CLIENTS: &str = "msg.f423397f2151bd12";
pub const I18N_AGENT_POLICY_AIRGAPPED: &str = "msg.eab486e1effe6588";
pub const I18N_AGENT_POLICY_CLI_DISABLED: &str = "msg.c71cc8be2eb1aecf";
pub const I18N_AGENT_POLICY_BLOCKED: &str = "msg.66b9245816545807";
pub const I18N_AGENT_ENABLE_LABEL: &str = "msg.20e35cd0cf990a75";
pub const I18N_AGENT_ENABLE_DESC: &str = "msg.422c102f521a192d";
pub const I18N_AGENT_READ_ONLY_LABEL: &str = "msg.d19aa3013eb3aff9";
pub const I18N_AGENT_READ_ONLY_DESC: &str = "msg.ebd71bdd597ffda3";
pub const I18N_AGENT_TERM_READ_LABEL: &str = "msg.cdfe667fcb8bc1d8";
pub const I18N_AGENT_TERM_READ_DESC: &str = "msg.697f329fafbeb9d7";
pub const I18N_AGENT_UI_INVOKE_LABEL: &str = "msg.d7a5bbdd1750cc84";
pub const I18N_AGENT_UI_INVOKE_DESC: &str = "msg.04c7179dd13e3925";
pub const I18N_AGENT_TERM_INPUT_LABEL: &str = "msg.8001034508daebce";
pub const I18N_AGENT_TERM_INPUT_DESC: &str = "msg.69133cae5159d94d";
pub const I18N_AGENT_SCREENSHOTS_LABEL: &str = "msg.58fbed70cc1b3027";
pub const I18N_AGENT_SCREENSHOTS_DESC: &str = "msg.8dab7f13022c3011";
pub const I18N_AGENT_RATE_LIMIT_LABEL: &str = "msg.668b63e09062e6b0";
pub const I18N_AGENT_RATE_LIMIT_UNIT: &str = "msg.a358df27f3313d15";
pub const I18N_AGENT_MCP_PREVIEW_LABEL: &str = "msg.b54fc9709025f9ce";
pub const I18N_AGENT_MCP_SHOW_PREVIEW: &str = "msg.1e5bec3aab1c032c";
pub const I18N_AGENT_MCP_HIDE_PREVIEW: &str = "msg.0a2a4b8377619b34";
pub const I18N_AGENT_BTN_COPY_MCP: &str = "msg.0a309f7c729c996b";
pub const I18N_AGENT_BTN_REVOKE_TOKEN: &str = "msg.d59e5486f0872242";
pub const I18N_AGENT_BTN_CLEAR_AUDIT: &str = "msg.fafd0c22168cae11";
pub const I18N_AGENT_BTN_CLOSE: &str = "msg.a7a4033657e89fc9";
pub const I18N_AGENT_AUDIT_EMPTY: &str = "msg.ef07a4f4c3253d47";
pub const I18N_AGENT_AUDIT_ALLOWED: &str = "msg.c1b1862ad18500b1";
pub const I18N_AGENT_AUDIT_DENIED: &str = "msg.5562c9c5d5209198";
pub const I18N_AGENT_AUDIT_COL_TIME: &str = "msg.6711f073ab8b7dfc";
pub const I18N_AGENT_AUDIT_COL_RESULT: &str = "msg.4706e4a4a3ae49ca";
pub const I18N_AGENT_AUDIT_COL_METHOD: &str = "msg.822d93cab5c7ae5d";
pub const I18N_AGENT_AUDIT_COL_CLASS: &str = "msg.1711aecef486f8d3";
pub const I18N_AGENT_AUDIT_COL_REASON: &str = "msg.442e7ad5479655fc";
#[allow(dead_code)]
pub const I18N_AGENT_AUDIT_COUNT: &str = "msg.495a5a6a70cf186d";
pub const I18N_AGENT_CLASS_READ_ONLY: &str = "msg.1919a311997d1242";
pub const I18N_AGENT_CLASS_TERM_READ: &str = "msg.cdfe667fcb8bc1d8";
pub const I18N_AGENT_CLASS_NAV_UI: &str = "msg.e638fc3afbee1219";
pub const I18N_AGENT_CLASS_MUTATE_UI: &str = "msg.09e3da7bffeb0150";
pub const I18N_AGENT_CLASS_TERM_INPUT: &str = "msg.fb3f4a0f2b9743f6";
pub const I18N_AGENT_CLASS_SCREENSHOT: &str = "msg.e878257234467a19";
pub const I18N_AGENT_CLASS_FORBIDDEN: &str = "msg.02f26403d6ac1aab";
#[allow(dead_code)]
pub const I18N_AGENT_BADGE_ACTIVE: &str = "msg.e394eafb534d5070";
pub const I18N_AGENT_BADGE_TOOLTIP: &str = "msg.a2bfc3d19005803b";
pub const I18N_AGENT_MCP_COPIED: &str = "msg.050b7f4ade2d3e5f";
pub const I18N_AGENT_SECTION_AI_GUIDE: &str = "msg.6e154294450f870a";
pub const I18N_AGENT_AI_GUIDE_DESC: &str = "msg.4b961a4256c2f8ea";
pub const I18N_AGENT_BTN_COPY_AI_GUIDE: &str = "msg.0659b575565a08fd";
pub const I18N_AGENT_AI_GUIDE_COPIED: &str = "msg.54aa13243ac79d45";
pub const I18N_AI_AGENT_GUIDE_TITLE: &str = "msg.e7abf3667a1a6782";
pub const I18N_AI_AGENT_GUIDE_BTN_OPEN_SETTINGS: &str = "msg.41790300952f9344";
pub const I18N_AI_AGENT_GUIDE_BTN_COPY: &str = "msg.07497a6bd2632be1";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AiAgentGuideAction {
    pub open_agent_settings: bool,
    #[allow(dead_code)]
    pub copy_guide: bool,
}

#[derive(Clone, Debug, Default)]
pub struct AiAgentGuideWindow {
    pub visible: bool,
}

impl AiAgentGuideWindow {
    pub fn new() -> Self {
        Self { visible: false }
    }

    pub fn open(&mut self) {
        self.visible = true;
    }

    pub fn show(&mut self, ctx: &egui::Context, exe_path: &Path) -> AiAgentGuideAction {
        if !self.visible {
            return AiAgentGuideAction::default();
        }
        let mut open = self.visible;
        let mut action = AiAgentGuideAction::default();
        ui_dialogs::Window::new_display(crate::i18n::text(I18N_AI_AGENT_GUIDE_TITLE))
            .id(egui::Id::unique(AI_AGENT_GUIDE_WINDOW_KEY))
            .automation_key(AI_AGENT_GUIDE_WINDOW_KEY)
            .security_class(crate::ui_automation::WindowSecurityClass::Normal)
            .open(&mut open)
            .default_size(egui::vec2(DEFAULT_WINDOW_WIDTH, 560.0))
            .resizable(true)
            .body_scroll(false)
            .show(ctx, |ui| {
                action = self.render_contents(ui, exe_path);
            });
        if !open {
            self.visible = false;
        }
        action
    }

    pub fn render_contents(&mut self, ui: &mut egui::Ui, exe_path: &Path) -> AiAgentGuideAction {
        let mut action = AiAgentGuideAction::default();
        let guide_text = crate::agent_mcp::generate_ai_quickstart_guide(Some(exe_path));
        let mut guide_buf = guide_text.clone();

        

        let desc_resp = ui.add(
            egui::Label::new(
                RichText::new(crate::i18n::text(I18N_AGENT_AI_GUIDE_DESC)).color(MUTED_TEXT),
            )
            .wrap_mode(egui::TextWrapMode::Wrap),
        );
        ui.add_space(ui_widgets::GAP);

        let footer_reserve = ui.spacing().interact_size.y + ui_widgets::GAP * 4.0 + 8.0;
        let scroll_height = (ui.available_height() - footer_reserve).max(120.0);
        let editor_resp = egui::Frame::NONE
            .fill(CARD_FILL)
            .stroke(Stroke::new(1.0_f32, CARD_BORDER))
            .corner_radius(6.0)
            .inner_margin(egui::Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width().max(1.0));
                egui::ScrollArea::vertical()
                    .id_salt("ai-agent-guide-window-scroll")
                    .auto_shrink([false, false])
                    .max_height(scroll_height)
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut guide_buf)
                                .interactive(false)
                                .font(egui::TextStyle::Monospace)
                                .desired_width(f32::INFINITY),
                        )
                    })
                    .inner
            })
            .inner;

        let _ = crate::ui_automation::register_node(
            ui.ctx(),
            Some(AI_AGENT_GUIDE_CONTENT_ID),
            Some(I18N_AI_AGENT_GUIDE_TITLE),
            crate::ui_automation::UiRole::Label,
            crate::i18n::text(I18N_AI_AGENT_GUIDE_TITLE),
            &editor_resp,
            false,
            Some(guide_text.as_str()),
            crate::ui_automation::UiNodeSecurityClass::Public,
        );

        ui.add_space(ui_widgets::GAP);

        let footer = ui_widgets::bottom_actions(ui, |ui| {
            let close_resp =
                ui_widgets::primary_enabled(ui, crate::i18n::text(I18N_AGENT_BTN_CLOSE), true);
            let copy_resp = ui_widgets::button_enabled(
                ui,
                true,
                crate::i18n::text(I18N_AI_AGENT_GUIDE_BTN_COPY),
            );
            let settings_resp = ui_widgets::button_enabled(
                ui,
                true,
                crate::i18n::text(I18N_AI_AGENT_GUIDE_BTN_OPEN_SETTINGS),
            );
            (close_resp, copy_resp, settings_resp)
        });
        let (close_resp, copy_resp, settings_resp) = footer.inner;

        
        #[cfg(not(test))]
        let _ = desc_resp;

        if copy_resp.clicked() {
            ui.ctx().copy_text(guide_text);
            ui_widgets::success_message(
                ui.ctx(),
                crate::i18n::text(I18N_AGENT_AI_GUIDE_COPIED).to_owned(),
            );
            action.copy_guide = true;
        }
        if settings_resp.clicked() {
            action.open_agent_settings = true;
        }
        if close_resp.clicked() {
            self.visible = false;
        }

        action
    }
}



#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentSettingsAction {
    pub config_changed: Option<AgentControlConfig>,
    pub rotate_token: bool,
    #[allow(dead_code)]
    pub copy_mcp_config: bool,
    #[allow(dead_code)]
    pub copy_ai_guide: bool,
    pub clear_audit_log: bool,
}

#[derive(Clone, Debug)]
pub struct AgentSettingsWindow {
    pub visible: bool,
    draft: AgentControlConfig,
    synced: bool,
    mcp_preview_expanded: bool,
    guide_preview_expanded: bool,
}

impl Default for AgentSettingsWindow {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentSettingsWindow {
    pub fn new() -> Self {
        Self {
            visible: false,
            draft: AgentControlConfig::default(),
            synced: false,
            mcp_preview_expanded: false,
            guide_preview_expanded: false,
        }
    }

    pub fn open(&mut self, current_config: &AgentControlConfig) {
        self.visible = true;
        self.sync_from(current_config);
    }

    pub fn sync_from(&mut self, current_config: &AgentControlConfig) {
        self.draft = current_config.normalized();
        self.synced = true;
    }

    #[allow(dead_code)]
    pub fn draft(&self) -> &AgentControlConfig {
        &self.draft
    }

    #[allow(dead_code)]
    pub fn set_mcp_preview_expanded(&mut self, expanded: bool) {
        self.mcp_preview_expanded = expanded;
    }

    #[allow(dead_code)]
    pub fn set_guide_preview_expanded(&mut self, expanded: bool) {
        self.guide_preview_expanded = expanded;
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        policy: &Policy,
        current_config: &AgentControlConfig,
        audit_log: &AgentAuditLog,
        active_clients: usize,
        exe_path: &Path,
    ) -> AgentSettingsAction {
        if !self.visible {
            self.synced = false;
            return AgentSettingsAction::default();
        }
        let mut open = self.visible;
        let mut action = AgentSettingsAction::default();
        ui_dialogs::Window::new_display(crate::i18n::text(I18N_AGENT_WINDOW_TITLE))
            .id(egui::Id::unique(AGENT_SETTINGS_WINDOW_KEY))
            .automation_key(AGENT_SETTINGS_WINDOW_KEY)
            .open(&mut open)
            .default_size(egui::vec2(DEFAULT_WINDOW_WIDTH, DEFAULT_WINDOW_HEIGHT))
            .resizable(true)
            .body_scroll(true)
            .show(ctx, |ui| {
                action = self.render_contents(
                    ui,
                    policy,
                    current_config,
                    audit_log,
                    active_clients,
                    exe_path,
                );
            });
        if !open {
            self.visible = false;
            self.synced = false;
        }
        action
    }

    pub fn render_contents(
        &mut self,
        ui: &mut egui::Ui,
        policy: &Policy,
        current_config: &AgentControlConfig,
        audit_log: &AgentAuditLog,
        active_clients: usize,
        exe_path: &Path,
    ) -> AgentSettingsAction {
        if !self.synced {
            self.sync_from(current_config);
        }

        let mut action = AgentSettingsAction::default();
        let mut config_dirty = false;
        let policy_reason = policy_block_reason(policy);
        let policy_blocked = policy_reason.is_some();
        let effective_active = agent_security::effective_agent_control_allowed(policy, &self.draft);
        let session_enabled = !policy_blocked && self.draft.enabled;
        let mut_enabled = session_enabled && !self.draft.read_only_mode;
        let can_copy_mcp = !policy_blocked;
        let can_revoke = active_clients > 0 || session_enabled;

        

        let caption_labels = [
            crate::i18n::text(I18N_AGENT_STATUS_LABEL),
            crate::i18n::text(I18N_AGENT_ENABLE_LABEL),
            crate::i18n::text(I18N_AGENT_READ_ONLY_LABEL),
            crate::i18n::text(I18N_AGENT_TERM_READ_LABEL),
            crate::i18n::text(I18N_AGENT_UI_INVOKE_LABEL),
            crate::i18n::text(I18N_AGENT_TERM_INPUT_LABEL),
            crate::i18n::text(I18N_AGENT_SCREENSHOTS_LABEL),
            crate::i18n::text(I18N_AGENT_RATE_LIMIT_LABEL),
            crate::i18n::text(I18N_AGENT_MCP_PREVIEW_LABEL),
        ];
        let measured = ui_widgets::measure_caption_width(ui, &caption_labels);

        section_card(ui, crate::i18n::text(I18N_AGENT_SECTION_ACCESS), |ui| {
            let label_w = responsive_label_width(ui.available_width(), measured);

            let (status_l, status_r) =
                two_column_row(ui, label_w, crate::i18n::text(I18N_AGENT_STATUS_LABEL), |ui| {
                    let (text, fg, bg, border) = if let Some(reason) = policy_reason {
                        (reason, DENY_RED, DENY_RED_BG, DENY_RED.gamma_multiply(0.6))
                    } else if effective_active && active_clients > 0 {
                        (
                            "",
                            WARN_AMBER,
                            WARN_AMBER_BG,
                            WARN_AMBER.gamma_multiply(0.65),
                        )
                    } else if effective_active {
                        (
                            crate::i18n::text(I18N_AGENT_STATUS_ACTIVE_IDLE),
                            ACTIVE_GREEN,
                            ACTIVE_GREEN_BG,
                            CARD_BORDER,
                        )
                    } else {
                        (
                            crate::i18n::text(I18N_AGENT_STATUS_OFF),
                            MUTED_TEXT,
                            ROW_ALT_FILL,
                            CARD_BORDER,
                        )
                    };
                    let display = if text.is_empty() {
                        crate::tr_format!("msg.f423397f2151bd12", count = active_clients)
                    } else {
                        text.to_owned()
                    };
                    egui::Frame::NONE
                        .fill(bg)
                        .stroke(Stroke::new(1.0_f32, border))
                        .corner_radius(4.0)
                        .inner_margin(egui::Margin::symmetric(8, 3))
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(display).color(fg).strong())
                                    .wrap_mode(egui::TextWrapMode::Wrap),
                            )
                        })
                        .inner
                });
            
            #[cfg(not(test))]
            let _ = (status_l, status_r);

            ui.add_space(ui_widgets::GAP);

            let prev = self.draft.enabled;
            let (l, r) =
                two_column_row(ui, label_w, crate::i18n::text(I18N_AGENT_ENABLE_LABEL), |ui| {
                    ui_widgets::checkbox_enabled(
                        ui,
                        !policy_blocked,
                        &mut self.draft.enabled,
                        crate::i18n::text(I18N_AGENT_ENABLE_DESC),
                    )
                });
            if !policy_blocked && (r.changed() || self.draft.enabled != prev) {
                config_dirty = true;
            }
            
            #[cfg(not(test))]
            let _ = l;

            ui.add_space(ui_widgets::GAP);

            let prev = self.draft.read_only_mode;
            let (l, r) = two_column_row(
                ui,
                label_w,
                crate::i18n::text(I18N_AGENT_READ_ONLY_LABEL),
                |ui| {
                    ui_widgets::checkbox_enabled(
                        ui,
                        session_enabled,
                        &mut self.draft.read_only_mode,
                        crate::i18n::text(I18N_AGENT_READ_ONLY_DESC),
                    )
                },
            );
            if session_enabled && (r.changed() || self.draft.read_only_mode != prev) {
                config_dirty = true;
            }
            
            #[cfg(not(test))]
            let _ = l;

            ui.add_space(ui_widgets::GAP);

            let prev = self.draft.allow_terminal_read;
            let (l, r) = two_column_row(
                ui,
                label_w,
                crate::i18n::text(I18N_AGENT_TERM_READ_LABEL),
                |ui| {
                    ui_widgets::checkbox_enabled(
                        ui,
                        session_enabled,
                        &mut self.draft.allow_terminal_read,
                        crate::i18n::text(I18N_AGENT_TERM_READ_DESC),
                    )
                },
            );
            if session_enabled && (r.changed() || self.draft.allow_terminal_read != prev) {
                config_dirty = true;
            }
            
            #[cfg(not(test))]
            let _ = l;

            ui.add_space(ui_widgets::GAP);

            let prev = self.draft.allow_ui_invoke;
            let (l, r) = two_column_row(
                ui,
                label_w,
                crate::i18n::text(I18N_AGENT_UI_INVOKE_LABEL),
                |ui| {
                    ui_widgets::checkbox_enabled(
                        ui,
                        mut_enabled,
                        &mut self.draft.allow_ui_invoke,
                        crate::i18n::text(I18N_AGENT_UI_INVOKE_DESC),
                    )
                },
            );
            if mut_enabled && (r.changed() || self.draft.allow_ui_invoke != prev) {
                config_dirty = true;
            }
            
            #[cfg(not(test))]
            let _ = l;

            ui.add_space(ui_widgets::GAP);

            let prev = self.draft.allow_terminal_input;
            let (l, r) = two_column_row(
                ui,
                label_w,
                crate::i18n::text(I18N_AGENT_TERM_INPUT_LABEL),
                |ui| {
                    ui_widgets::checkbox_enabled(
                        ui,
                        mut_enabled,
                        &mut self.draft.allow_terminal_input,
                        crate::i18n::text(I18N_AGENT_TERM_INPUT_DESC),
                    )
                },
            );
            if mut_enabled && (r.changed() || self.draft.allow_terminal_input != prev) {
                config_dirty = true;
            }
            
            #[cfg(not(test))]
            let _ = l;

            ui.add_space(ui_widgets::GAP);

            let prev = self.draft.allow_screenshots;
            let (l, r) = two_column_row(
                ui,
                label_w,
                crate::i18n::text(I18N_AGENT_SCREENSHOTS_LABEL),
                |ui| {
                    ui_widgets::checkbox_enabled(
                        ui,
                        session_enabled,
                        &mut self.draft.allow_screenshots,
                        crate::i18n::text(I18N_AGENT_SCREENSHOTS_DESC),
                    )
                },
            );
            if session_enabled && (r.changed() || self.draft.allow_screenshots != prev) {
                config_dirty = true;
            }
            
            #[cfg(not(test))]
            let _ = l;

            ui.add_space(ui_widgets::GAP);

            let mut rate = self.draft.effective_max_requests_per_sec();
            let prev_rate = rate;
            let (l, r) = two_column_row(
                ui,
                label_w,
                crate::i18n::text(I18N_AGENT_RATE_LIMIT_LABEL),
                |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let resp = ui_widgets::drag_value_enabled(
                            ui,
                            session_enabled,
                            &mut rate,
                            MIN_ALLOWED_REQUESTS_PER_SEC..=MAX_ALLOWED_REQUESTS_PER_SEC,
                            Some(96.0),
                        );
                        let unit_color = if session_enabled {
                            ui.visuals().text_color()
                        } else {
                            MUTED_TEXT
                        };
                        ui.label(
                            RichText::new(crate::i18n::text(I18N_AGENT_RATE_LIMIT_UNIT))
                                .color(unit_color),
                        );
                        resp
                    })
                    .inner
                },
            );
            if session_enabled && rate != prev_rate {
                self.draft.max_requests_per_sec =
                    rate.clamp(MIN_ALLOWED_REQUESTS_PER_SEC, MAX_ALLOWED_REQUESTS_PER_SEC);
                config_dirty = true;
            }
            
            #[cfg(not(test))]
            let _ = (l, r);
        });

        ui.add_space(ui_widgets::GAP * 1.5);

        section_card(ui, crate::i18n::text(I18N_AGENT_SECTION_MCP), |ui| {
            let label_w = responsive_label_width(ui.available_width(), measured);
            let (l, toggle_resp) = two_column_row(
                ui,
                label_w,
                crate::i18n::text(I18N_AGENT_MCP_PREVIEW_LABEL),
                |ui| {
                    let label = if self.mcp_preview_expanded {
                        crate::i18n::text(I18N_AGENT_MCP_HIDE_PREVIEW)
                    } else {
                        crate::i18n::text(I18N_AGENT_MCP_SHOW_PREVIEW)
                    };
                    ui.horizontal_wrapped(|ui| {
                        let toggle = ui_widgets::button_enabled(ui, can_copy_mcp, label);
                        if can_copy_mcp && toggle.clicked() {
                            self.mcp_preview_expanded = !self.mcp_preview_expanded;
                        }
                        toggle
                    })
                    .inner
                },
            );
            
            #[cfg(not(test))]
            let _ = (l, toggle_resp);

            if self.mcp_preview_expanded && can_copy_mcp {
                ui.add_space(ui_widgets::GAP);
                let mut snippet = crate::agent_mcp::generate_mcp_client_config_json(exe_path);
                let width = ui.available_width().max(1.0);
                ui.add_sized(
                    [width, 96.0],
                    egui::TextEdit::multiline(&mut snippet)
                        .interactive(false)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY),
                );
            }
        });

        ui.add_space(ui_widgets::GAP * 1.5);

        section_card(ui, crate::i18n::text(I18N_AGENT_SECTION_AI_GUIDE), |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(crate::i18n::text(I18N_AGENT_AI_GUIDE_DESC)).color(MUTED_TEXT),
                )
                .wrap_mode(egui::TextWrapMode::Wrap),
            );
            ui.add_space(ui_widgets::GAP);
            let (toggle_resp, copy_resp) = ui
                .horizontal_wrapped(|ui| {
                    let toggle_label = if self.guide_preview_expanded {
                        crate::i18n::text(I18N_AGENT_MCP_HIDE_PREVIEW)
                    } else {
                        crate::i18n::text(I18N_AGENT_MCP_SHOW_PREVIEW)
                    };
                    let toggle = ui_widgets::button_enabled(ui, true, toggle_label);
                    if toggle.clicked() {
                        self.guide_preview_expanded = !self.guide_preview_expanded;
                    }
                    let copy = ui_widgets::button_enabled(
                        ui,
                        true,
                        crate::i18n::text(I18N_AGENT_BTN_COPY_AI_GUIDE),
                    );
                    if copy.clicked() {
                        let guide = crate::agent_mcp::generate_ai_quickstart_guide(Some(exe_path));
                        ui.ctx().copy_text(guide);
                        ui_widgets::success_message(
                            ui.ctx(),
                            crate::i18n::text(I18N_AGENT_AI_GUIDE_COPIED).to_owned(),
                        );
                        action.copy_ai_guide = true;
                    }
                    (toggle, copy)
                })
                .inner;
            
            #[cfg(not(test))]
            let _ = (toggle_resp, copy_resp);

            if self.guide_preview_expanded {
                ui.add_space(ui_widgets::GAP);
                let mut guide = crate::agent_mcp::generate_ai_quickstart_guide(Some(exe_path));
                egui::ScrollArea::vertical()
                    .id_salt("agent-ai-guide-scroll")
                    .auto_shrink([false, true])
                    .max_height(148.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut guide)
                                .interactive(false)
                                .font(egui::TextStyle::Monospace)
                                .desired_width(f32::INFINITY),
                        );
                    });
            }
        });

        ui.add_space(ui_widgets::GAP * 1.5);

        let clear_clicked = render_audit_section(ui, audit_log);
        if clear_clicked {
            action.clear_audit_log = true;
        }

        ui.add_space(ui_widgets::GAP * 1.5);

        let footer = ui_widgets::bottom_actions(ui, |ui| {
            let close_resp =
                ui_widgets::primary_enabled(ui, crate::i18n::text(I18N_AGENT_BTN_CLOSE), true);
            let copy_resp = ui_widgets::button_enabled(
                ui,
                can_copy_mcp,
                crate::i18n::text(I18N_AGENT_BTN_COPY_MCP),
            );
            let revoke_resp = ui_widgets::button_enabled(
                ui,
                can_revoke,
                crate::i18n::text(I18N_AGENT_BTN_REVOKE_TOKEN),
            );
            (close_resp, copy_resp, revoke_resp)
        });
        let (close_resp, copy_resp, revoke_resp) = footer.inner;
        
        if can_copy_mcp && copy_resp.clicked() {
            let json = crate::agent_mcp::generate_mcp_client_config_json(exe_path);
            ui.ctx().copy_text(json);
            ui_widgets::success_message(ui.ctx(), crate::i18n::text(I18N_AGENT_MCP_COPIED).to_owned());
            action.copy_mcp_config = true;
        }
        if can_revoke && revoke_resp.clicked() {
            action.rotate_token = true;
        }
        if close_resp.clicked() {
            self.visible = false;
            self.synced = false;
        }

        if config_dirty {
            let normalized = self.draft.normalized();
            self.draft = normalized.clone();
            action.config_changed = Some(normalized);
        }

        

        action
    }
}

pub fn policy_block_reason(policy: &Policy) -> Option<&'static str> {
    if policy.is_airgapped() {
        Some(crate::i18n::text(I18N_AGENT_POLICY_AIRGAPPED))
    } else if !policy.local_cli_ctl {
        Some(crate::i18n::text(I18N_AGENT_POLICY_CLI_DISABLED))
    } else if !policy.allow_agent_control {
        Some(crate::i18n::text(I18N_AGENT_POLICY_BLOCKED))
    } else {
        None
    }
}

pub fn format_active_agent_badge_text(active_clients: usize) -> String {
    crate::tr_format!("msg.e394eafb534d5070", count = active_clients)
}

pub fn render_active_agent_badge_response(
    ui: &mut egui::Ui,
    active_clients: usize,
) -> Option<egui::Response> {
    if active_clients == 0 {
        return None;
    }
    let text = format_active_agent_badge_text(active_clients);
    let padding = egui::vec2(7.0, 2.0);
    let galley = egui::WidgetText::from(RichText::new(&text).small().strong().color(BADGE_TEXT))
        .into_galley(ui, None, f32::INFINITY, egui::TextStyle::Small);
    let size = galley.size() + padding * 2.0;
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let response = ui.interact(
        rect,
        egui::Id::unique("quasar-active-agent-badge"),
        egui::Sense::click(),
    );
    let fill = if response.hovered() {
        BADGE_FILL_HOVER
    } else {
        BADGE_FILL
    };
    ui.painter()
        .rect(rect, 4.0, fill, Stroke::new(1.0_f32, BADGE_BORDER), egui::StrokeKind::Inside);
    let text_pos = egui::pos2(
        rect.left() + padding.x,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(text_pos, galley, BADGE_TEXT);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &text));
    Some(response.on_hover_text(crate::i18n::text(I18N_AGENT_BADGE_TOOLTIP)))
}

#[allow(dead_code)]
pub fn render_active_agent_badge(ui: &mut egui::Ui, active_clients: usize) -> bool {
    render_active_agent_badge_response(ui, active_clients).is_some_and(|r| r.clicked())
}

pub fn action_class_label(action_class: AgentActionClass) -> &'static str {
    match action_class {
        AgentActionClass::ReadOnly => crate::i18n::text(I18N_AGENT_CLASS_READ_ONLY),
        AgentActionClass::TerminalRead => crate::i18n::text(I18N_AGENT_CLASS_TERM_READ),
        AgentActionClass::NavigateUi => crate::i18n::text(I18N_AGENT_CLASS_NAV_UI),
        AgentActionClass::MutateUi => crate::i18n::text(I18N_AGENT_CLASS_MUTATE_UI),
        AgentActionClass::TerminalInput => crate::i18n::text(I18N_AGENT_CLASS_TERM_INPUT),
        AgentActionClass::Screenshot => crate::i18n::text(I18N_AGENT_CLASS_SCREENSHOT),
        AgentActionClass::ForbiddenSecret => crate::i18n::text(I18N_AGENT_CLASS_FORBIDDEN),
    }
}

pub fn format_audit_time(unix_ms: u64) -> String {
    let day_secs = (unix_ms / 1000) % 86_400;
    let hours = day_secs / 3600;
    let minutes = (day_secs % 3600) / 60;
    let seconds = day_secs % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

fn responsive_label_width(available_width: f32, measured: f32) -> f32 {
    let ceiling = (available_width * 0.44).clamp(MIN_LABEL_WIDTH, MAX_LABEL_WIDTH);
    measured.clamp(MIN_LABEL_WIDTH, ceiling)
}

fn section_card<R>(ui: &mut egui::Ui, title: &str, contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::NONE
        .fill(CARD_FILL)
        .stroke(Stroke::new(1.0_f32, CARD_BORDER))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width().max(1.0));
            ui.label(RichText::new(title).strong().color(Color32::WHITE));
            ui.add_space(ui_widgets::GAP);
            contents(ui)
        })
        .inner
}

fn two_column_row<R>(
    ui: &mut egui::Ui,
    label_width: f32,
    label: &str,
    control: impl FnOnce(&mut egui::Ui) -> R,
) -> (egui::Rect, R) {
    let total_width = ui.available_width().max(1.0);
    let gap = ui_widgets::GAP * 2.0;
    let item_gap = ui.spacing().item_spacing.x;
    let left_w = label_width.min((total_width * 0.46).max(60.0));
    let right_w = (total_width - left_w - gap - item_gap * 2.0).max(60.0);
    let min_h = ui.spacing().interact_size.y;
    ui.horizontal(|ui| {
        let label_resp = ui
            .allocate_ui_with_layout(
                egui::vec2(left_w, min_h),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_width(left_w);
                    ui.add(
                        egui::Label::new(label)
                            .wrap_mode(egui::TextWrapMode::Wrap)
                            .sense(egui::Sense::hover())
                            .selectable(false),
                    )
                },
            )
            .inner;
        ui.add_space(gap);
        let control_out = ui
            .allocate_ui_with_layout(
                egui::vec2(right_w, min_h),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    ui.set_width(right_w);
                    ui.set_max_width(right_w);
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                    control(ui)
                },
            )
            .inner;
        (label_resp.rect, control_out)
    })
    .inner
}

fn render_audit_section(ui: &mut egui::Ui, audit_log: &AgentAuditLog) -> bool {
    let mut clear_clicked = false;
    section_card(ui, crate::i18n::text(I18N_AGENT_SECTION_AUDIT), |ui| {
        ui.horizontal(|ui| {
            let count_text = crate::tr_format!("msg.495a5a6a70cf186d", count = audit_log.len());
            ui.label(RichText::new(count_text).small().color(MUTED_TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let clear_btn = ui_widgets::button_enabled(
                    ui,
                    !audit_log.is_empty(),
                    crate::i18n::text(I18N_AGENT_BTN_CLEAR_AUDIT),
                );
                if !audit_log.is_empty() && clear_btn.clicked() {
                    clear_clicked = true;
                }
            });
        });

        ui.add_space(ui_widgets::GAP);

        let entries = audit_log.recent(AUDIT_VIEWER_MAX_ROWS);
        if entries.is_empty() {
            ui.label(RichText::new(crate::i18n::text(I18N_AGENT_AUDIT_EMPTY)).color(MUTED_TEXT));
            return;
        }

        let scroll_width = ui.available_width().max(1.0);
        egui::ScrollArea::vertical()
            .id_salt("agent-audit-scroll")
            .auto_shrink([false, true])
            .max_height(AUDIT_SCROLL_HEIGHT)
            .show(ui, |ui| {
                ui.set_min_width(scroll_width);
                egui::Grid::new("agent-audit-grid")
                    .num_columns(5)
                    .spacing([10.0, 4.0])
                    .striped(true)
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(crate::i18n::text(I18N_AGENT_AUDIT_COL_TIME))
                                .small()
                                .strong()
                                .color(MUTED_TEXT),
                        );
                        ui.label(
                            RichText::new(crate::i18n::text(I18N_AGENT_AUDIT_COL_RESULT))
                                .small()
                                .strong()
                                .color(MUTED_TEXT),
                        );
                        ui.label(
                            RichText::new(crate::i18n::text(I18N_AGENT_AUDIT_COL_METHOD))
                                .small()
                                .strong()
                                .color(MUTED_TEXT),
                        );
                        ui.label(
                            RichText::new(crate::i18n::text(I18N_AGENT_AUDIT_COL_CLASS))
                                .small()
                                .strong()
                                .color(MUTED_TEXT),
                        );
                        ui.label(
                            RichText::new(crate::i18n::text(I18N_AGENT_AUDIT_COL_REASON))
                                .small()
                                .strong()
                                .color(MUTED_TEXT),
                        );
                        ui.end_row();

                        for entry in &entries {
                            render_audit_row(ui, entry);
                        }
                    });
            });
    });
    clear_clicked
}

fn render_audit_row(ui: &mut egui::Ui, entry: &AgentAuditEntry) {
    let time_text = format_audit_time(entry.unix_ms);
    let (status_text, status_color) = if entry.allowed {
        (crate::i18n::text(I18N_AGENT_AUDIT_ALLOWED), ACTIVE_GREEN)
    } else {
        (crate::i18n::text(I18N_AGENT_AUDIT_DENIED), DENY_RED)
    };
    let safe_method = agent_security::sanitize_audit_field(&entry.method, 64);
    let safe_reason = agent_security::sanitize_audit_field(&entry.reason, 96);
    ui.label(RichText::new(time_text).small().monospace().color(MUTED_TEXT));
    ui.label(RichText::new(status_text).small().strong().color(status_color));
    ui.label(RichText::new(safe_method).small().monospace());
    ui.label(RichText::new(action_class_label(entry.action_class)).small());
    ui.add(
        egui::Label::new(RichText::new(safe_reason).small().color(MUTED_TEXT))
            .wrap_mode(egui::TextWrapMode::Wrap),
    );
    ui.end_row();
}


