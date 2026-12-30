#[path = "ai_connection_exchange_ui.rs"]
mod exchange_ui;
use crate::{
    ai_connections::{ConnectionProfile, ConnectionStore, ModelBinding},
    ai_registry::{AuthMethod, Catalog, ModelRef, Protocol},
};
use eframe::egui;
use std::sync::{mpsc, Arc};

pub(crate) fn provider_processing_notice(provider: &str) -> Option<&'static str> {
    (provider == "amazon-bedrock").then_some(crate::i18n::text("msg.3f1f3fb2766cbc4a"))
}

fn auth_label(method: &AuthMethod) -> &'static str {
    match method {
        AuthMethod::None => crate::i18n::text("msg.ea53e92259b138a6"),
        AuthMethod::ApiKey => crate::i18n::text("msg.5ced5bd906cd3d45"),
        AuthMethod::SensitiveHeaders => crate::i18n::text("msg.2fbbed8dbc514fb1"),
        AuthMethod::EnvReference => crate::i18n::text("msg.1d6ebdcd1ba0eb40"),
        AuthMethod::OAuthPkce => crate::i18n::text("msg.3b3bf0dc8a723e8d"),
        AuthMethod::OAuthDevice => crate::i18n::text("msg.d3a273cdbc4bc6d3"),
        AuthMethod::ExternalProfile => crate::i18n::text("msg.ce9cfaa94438a1aa"),
        AuthMethod::ExternalCli => crate::i18n::text("msg.58f5e5fb259fdcb1"),
        AuthMethod::AwsProfile => crate::i18n::text("msg.7ec9a7abf14b9346"),
        AuthMethod::AwsSso => "AWS · IAM Identity Center",
        AuthMethod::AzureCli => crate::i18n::text("msg.51c765945c43a506"),
        AuthMethod::GoogleAdc => crate::i18n::text("msg.6a72f47ba3964621"),
        AuthMethod::ServiceAccount => crate::i18n::text("msg.ac45f41540b51eb9"),
        AuthMethod::ClientCredentials => crate::i18n::text("msg.d66085497ddac05b"),
        AuthMethod::BedrockBearer => crate::i18n::text("msg.4c530782ece9fb0d"),
        AuthMethod::ChatGpt => crate::i18n::text("msg.12085548231c5122"),
        AuthMethod::LegacyCodex => crate::i18n::text("msg.4fdcf93caf377df9"),
        AuthMethod::CopilotDevice => crate::i18n::text("msg.a2739089981abf9e"),
        AuthMethod::GitLabPat => crate::i18n::text("msg.2bdf9776aac38e66"),
        AuthMethod::SnowflakePat => crate::i18n::text("msg.e933141154397e23"),
        AuthMethod::PoeOAuth => crate::i18n::text("msg.feb3e3de49112203"),
        AuthMethod::DigitalOceanOAuth => crate::i18n::text("msg.433dee9d5ffafb90"),
        AuthMethod::ConsoleDevice => crate::i18n::text("msg.34e61c86962de429"),
    }
}

fn reasoning_settings(
    ui: &mut egui::Ui,
    draft: &mut ConnectionProfile,
    model: &crate::ai_registry::ModelDefinition,
    route: &crate::ai_registry::Route,
) {
    let Ok(capabilities) = crate::ai_integrations::capabilities_from(model, route) else {
        return;
    };
    let protocol =
        crate::ai_integrations::effective_protocol(&draft.provider_id, route, &model.wire_model_id);
    let supported = matches!(
        capabilities.reasoning.supported,
        crate::ai_protocols::Support::Yes
    );
    ui.collapsing(crate::i18n::text("msg.e48e5d9de4931cd0"), |ui| {
        ui.small(crate::i18n::text("msg.6638e2881cdae6f3"));
        ui.add_enabled_ui(supported, |ui| {
            let options = crate::ai_integrations::available_efforts(&protocol, &capabilities);
            ui.horizontal_wrapped(|ui| {
                ui.label(crate::i18n::text("msg.9397f57b74f22620"));
                let mut effort = draft
                    .public_settings
                    .get("effort")
                    .cloned()
                    .unwrap_or_default();
                let previous = effort.clone();
                egui::ComboBox::from_id_salt("ai-native-effort")
                    .selected_text(if effort.is_empty() {
                        crate::i18n::text("msg.fd0560ebbf83d2d5")
                    } else {
                        effort_label(&effort)
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut effort,
                            String::new(),
                            crate::i18n::text("msg.fd0560ebbf83d2d5"),
                        );
                        for value in options {
                            ui.selectable_value(&mut effort, value.clone(), effort_label(&value));
                        }
                    });
                if effort != previous {
                    draft.public_settings.remove("reasoning_effort");
                    if effort.is_empty() {
                        draft.public_settings.remove("effort");
                    } else {
                        draft.public_settings.insert("effort".into(), effort);
                    }
                }
            });
            if matches!(
                capabilities.reasoning.budget,
                crate::ai_protocols::Support::Yes
            ) {
                let mut enabled = draft.public_settings.contains_key("thinking_budget");
                let mut budget = draft
                    .public_settings
                    .get("thinking_budget")
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(1024);
                ui.horizontal_wrapped(|ui| {
                    let toggled = ui
                        .checkbox(&mut enabled, crate::i18n::text("msg.c28ba63a6246e79c"))
                        .changed();
                    let edited = ui
                        .add_enabled(enabled, egui::DragValue::new(&mut budget).range(1..=131071))
                        .changed();
                    if toggled || edited {
                        if enabled {
                            draft.public_settings.remove("thinking_mode");
                            draft
                                .public_settings
                                .insert("thinking_budget".into(), budget.to_string());
                        } else {
                            draft.public_settings.remove("thinking_budget");
                        }
                    }
                });
            }
            if matches!(protocol, Protocol::Messages) {
                let mut mode = draft
                    .public_settings
                    .get("thinking_mode")
                    .cloned()
                    .unwrap_or_default();
                let previous = mode.clone();
                egui::ComboBox::from_id_salt("ai-thinking-mode")
                    .selected_text(match mode.as_str() {
                        "disabled" => crate::i18n::text("msg.0d8c50cca8982658"),
                        "adaptive" => crate::i18n::text("msg.abf368be0968c45d"),
                        _ => crate::i18n::text("msg.fb1d8b309880f842"),
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut mode,
                            String::new(),
                            crate::i18n::text("msg.fb1d8b309880f842"),
                        );
                        if matches!(
                            capabilities.reasoning.toggle,
                            crate::ai_protocols::Support::Yes
                        ) {
                            ui.selectable_value(
                                &mut mode,
                                "disabled".into(),
                                crate::i18n::text("msg.20494f41aba31c1b"),
                            );
                        }
                        if matches!(
                            capabilities.reasoning.adaptive,
                            crate::ai_protocols::Support::Yes
                        ) {
                            ui.selectable_value(
                                &mut mode,
                                "adaptive".into(),
                                crate::i18n::text("msg.2574b8a2f88e82ea"),
                            );
                        }
                    });
                if mode != previous {
                    if mode.is_empty() {
                        draft.public_settings.remove("thinking_mode");
                    } else {
                        draft.public_settings.remove("thinking_budget");
                        draft.public_settings.insert("thinking_mode".into(), mode);
                    }
                }
            }
        });
        if !supported {
            ui.weak(crate::i18n::text("msg.aefb8f0c53aa288b"));
        }
        crate::ui_widgets::right_actions(ui, |ui| {
            if ui
                .button(crate::i18n::text("msg.a192358f5481cf73"))
                .clicked()
            {
                for name in [
                    "effort",
                    "reasoning_effort",
                    "thinking_budget",
                    "thinking_mode",
                ] {
                    draft.public_settings.remove(name);
                }
            }
        });
    });
}
fn effort_label(value: &str) -> &str {
    let id = match value {
        "none" => "msg.43e5ab70f691a6a6",
        "minimal" => "msg.4912f45a27e1251f",
        "low" => "msg.200f7ac849872bbb",
        "medium" => "msg.84ab7f7de9c01285",
        "high" => "msg.e24b10ae3b505022",
        "xhigh" => "msg.1e3a17f0706fe274",
        "max" => "msg.ddd2c35274b63bab",
        _ => return value,
    };
    crate::i18n::text(id)
}

fn model_details(ui: &mut egui::Ui, model: &crate::ai_registry::ModelDefinition) {
    if let Some(name) = model
        .metadata
        .get("name")
        .and_then(serde_json::Value::as_str)
    {
        ui.label(name);
    }
    ui.horizontal_wrapped(|ui| {
        for (field, label) in [
            ("context", crate::i18n::text("msg.ec399d99497b0f9e")),
            ("output", crate::i18n::text("msg.c1996f03cc94848d")),
        ] {
            if let Some(limit) = model
                .metadata
                .get("limit")
                .and_then(|value| value.get(field))
                .and_then(serde_json::Value::as_u64)
                .filter(|limit| *limit > 0)
            {
                ui.small(crate::tr_format!(
                    "msg.6f38eb9ae52bcefb",
                    label = label,
                    limit = limit
                ));
            }
        }
        if let Some(status) = model
            .metadata
            .get("status")
            .and_then(serde_json::Value::as_str)
        {
            ui.small(crate::tr_format!("msg.c8c94fd860514851", status = status));
        }
    });
    if let Some(cost) = model
        .metadata
        .get("cost")
        .and_then(|value| value.get("text"))
    {
        let input = cost
            .get("input")
            .and_then(|value| value.get("price"))
            .and_then(serde_json::Value::as_f64);
        let output = cost
            .get("output")
            .and_then(|value| value.get("price"))
            .and_then(serde_json::Value::as_f64);
        if input.is_some() || output.is_some() {
            ui.collapsing(crate::i18n::text("msg.3117d808a4225b83"), |ui| {
                if let Some(value) = input {
                    ui.label(crate::tr_format!("msg.e0ab5c2ba5538617", value = value));
                }
                if let Some(value) = output {
                    ui.label(crate::tr_format!("msg.7a96a0447ecf8a57", value = value));
                }
                ui.small(crate::i18n::text("msg.2f6efe8da84cf920"));
            });
        }
    }
    ui.small(crate::i18n::text("msg.d71766ee3735dad8"));
}

struct Loaded {
    catalog: Arc<Catalog>,
    store: ConnectionStore,
}
#[derive(Default)]
enum ConnectionError {
    #[default]
    None,
    Localized(&'static str),
    External(String),
}
impl ConnectionError {
    fn clear(&mut self) {
        *self = Self::None;
    }
    fn is_empty(&self) -> bool {
        matches!(self, Self::None)
    }
    fn display(&self) -> &str {
        match self {
            Self::None => "",
            Self::Localized(key) => crate::i18n::text(key),
            Self::External(message) => message,
        }
    }
}

pub struct Manager {
    exchange: exchange_ui::Manager,
    pub visible: bool,
    loaded: Option<Loaded>,
    loading: Option<mpsc::Receiver<Result<Loaded, String>>>,
    saving: Option<mpsc::Receiver<Result<ConnectionStore, String>>>,
    provider_filter: String,
    model_filter: String,
    selected_provider: String,
    selected_connection: Option<String>,
    draft: Option<ConnectionProfile>,
    model_key: String,
    manual_operation: crate::ai_runtime::SelectionOperation,
    custom_model_draft: String,
    custom_model_owner: Option<String>,
    route_index: usize,
    public_key: String,
    public_value: String,
    error: ConnectionError,
    message: &'static str,
    pending_delete: Option<String>,
    delete_credentials: bool,
    discovered: std::collections::BTreeMap<
        String,
        (
            u64,
            String,
            u64,
            u64,
            Arc<Vec<crate::ai_integrations::discovery::DiscoveredModel>>,
        ),
    >,
}
impl Default for Manager {
    fn default() -> Self {
        Self {
            exchange: Default::default(),
            visible: false,
            loaded: None,
            loading: None,
            saving: None,
            provider_filter: String::new(),
            model_filter: String::new(),
            selected_provider: "openai".into(),
            selected_connection: None,
            draft: None,
            model_key: String::new(),
            manual_operation: crate::ai_runtime::SelectionOperation::Chat,
            custom_model_draft: String::new(),
            custom_model_owner: None,
            route_index: 0,
            public_key: "region".into(),
            public_value: String::new(),
            error: ConnectionError::default(),
            message: "",
            pending_delete: None,
            delete_credentials: false,
            discovered: Default::default(),
        }
    }
}
pub enum Action {
    Select(crate::ai_runtime::ResolvedSelection),
    Operate(crate::ai_runtime::ResolvedSelection),
    ConfigureCli(ConnectionProfile),
    ConnectionsChanged,
    CredentialSettings(ConnectionProfile),
    Authenticate(ConnectionProfile),
    Discover(ConnectionProfile),
}
#[cfg_attr(not(test), allow(dead_code))]
impl Manager {
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn qa_close_tools(&mut self) {
        self.visible = false;
        self.exchange.reset();
    }
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn qa_import_preview(&mut self) {
        self.visible = true;
        self.exchange.qa_preview();
    }
    pub(crate) fn discovered_for(
        &self,
        selection: &crate::ai_runtime::ResolvedSelection,
    ) -> Option<Arc<Vec<crate::ai_integrations::discovery::DiscoveredModel>>> {
        self.discovered
            .get(&selection.profile.id)
            .filter(|(revision, scope, source, access, _)| {
                *revision == selection.profile.revision
                    && selection.account_scope().is_ok_and(|value| value == *scope)
                    && *source == selection.credential_generation
                    && *access == selection.access_credential_generation
            })
            .map(|(_, _, _, _, models)| Arc::clone(models))
    }
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn qa_scene(&mut self) {
        self.visible = true;
        if self.loaded.is_some() {
            return;
        }
        let catalog = Arc::new(Catalog::bundled().expect("offline QA catalog"));
        let profile = ConnectionProfile::new(
            "openai".into(),
            "QA · отдельный аккаунт".into(),
            "https://api.openai.com/v1".into(),
            Protocol::Responses,
            AuthMethod::ApiKey,
        )
        .unwrap();
        self.selected_provider = profile.provider_id.clone();
        self.selected_connection = Some(profile.id.clone());
        self.model_key = catalog
            .models
            .iter()
            .find(|model| model.provider_id == "openai" && model.text_candidate)
            .map(|model| model.catalog_key.clone())
            .unwrap_or_default();
        self.draft = Some(profile.clone());
        let mut store = ConnectionStore::default();
        store.profiles.push(profile);
        self.loaded = Some(Loaded { catalog, store });
        self.loading = None;
        self.error.clear();
    }
    pub fn models_discovered(
        &mut self,
        profile_id: String,
        revision: u64,
        account_scope: String,
        credential_generation: u64,
        access_generation: u64,
        models: Vec<crate::ai_integrations::discovery::DiscoveredModel>,
    ) {
        self.discovered.insert(
            profile_id,
            (
                revision,
                account_scope,
                credential_generation,
                access_generation,
                Arc::new(models),
            ),
        );
        self.message = "msg.4dcb3588fe31c4a6";
    }
    pub fn refresh(&mut self) {
        self.error.clear();
        self.draft = None;
        self.selected_connection = None;
        self.load();
    }
    fn load(&mut self) {
        if self.loading.is_some() {
            return;
        }
        let (send, receive) = mpsc::sync_channel(1);
        self.loading = Some(receive);
        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<Loaded> {
                Ok(Loaded {
                    catalog: crate::ai_registry::catalog_store::load_active()?,
                    store: ConnectionStore::load()?,
                })
            })();
            let _ = send.send(result.map_err(|e| format!("{e:#}")));
        });
    }
    fn save(&mut self, mut store: ConnectionStore) {
        let (send, receive) = mpsc::sync_channel(1);
        self.saving = Some(receive);
        std::thread::spawn(move || {
            let result = store.save().map(|()| store).map_err(|e| format!("{e:#}"));
            let _ = send.send(result);
        });
    }
    #[allow(dead_code)]
    pub fn catalog(&self) -> Option<&Catalog> {
        self.loaded.as_ref().map(|l| l.catalog.as_ref())
    }
    pub fn show(&mut self, ctx: &egui::Context, max_tokens: u32) -> Option<Action> {
        self.show_content(ctx, max_tokens, None, None)
    }
    #[allow(dead_code)]
    pub fn show_inline(
        &mut self,
        ui: &mut egui::Ui,
        max_tokens: u32,
        settings: &mut dyn FnMut(&mut egui::Ui),
    ) -> Option<Action> {
        self.visible = true;
        let ctx = ui.ctx().clone();
        self.show_content(&ctx, max_tokens, Some(ui), Some(settings))
    }
    fn show_content(
        &mut self,
        ctx: &egui::Context,
        max_tokens: u32,
        inline: Option<&mut egui::Ui>,
        mut settings: Option<&mut dyn FnMut(&mut egui::Ui)>,
    ) -> Option<Action> {
        let mut action = None;
        if let Some(receiver) = &self.loading {
            match receiver.try_recv() {
                Ok(result) => {
                    self.loading = None;
                    match result {
                        Ok(loaded) => self.loaded = Some(loaded),
                        Err(e) => self.error = ConnectionError::External(e),
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.loading = None;
                    self.error = ConnectionError::Localized("msg.3cb639f2622bcd2e")
                }
                _ => {}
            }
        }
        if let Some(receiver) = &self.saving {
            match receiver.try_recv() {
                Ok(result) => {
                    self.saving = None;
                    match result {
                        Ok(store) => {
                            if let Some(draft) = &self.draft {
                                if let Some(saved) =
                                    store.profiles.iter().find(|p| p.id == draft.id)
                                {
                                    self.selected_connection = Some(saved.id.clone());
                                    self.draft = Some(saved.clone());
                                }
                            }
                            if let Some(loaded) = &mut self.loaded {
                                loaded.store = store;
                            }
                            self.message = "msg.0aea2a7b37a5731c";
                            action = Some(Action::ConnectionsChanged)
                        }
                        Err(e) => self.error = ConnectionError::External(e),
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.saving = None;
                    self.error = ConnectionError::Localized("msg.49bc26db54722524")
                }
                _ => {}
            }
        }
        if !self.visible {
            return action;
        }
        if self.loaded.is_none() && self.loading.is_none() && self.error.is_empty() {
            self.load();
        }
        let mut open = true;
        let mut save_store = None;
        let mut owner = ctx.viewport_id();
        let embedded = inline.is_some();
        let mut content = |ui: &mut egui::Ui| {
            owner = ui.ctx().viewport_id();
            if self.loading.is_some() || self.saving.is_some() {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(60));
            }
            if self.loading.is_some() {
                ui.spinner();
                ui.label(crate::i18n::text("msg.3c2bc06e7f39824a"));
            }
            crate::ui_widgets::error_notification(ui, self.error.display());
            if !self.message.is_empty() {
                ui.label(crate::i18n::text(self.message));
            }
            if self.loaded.is_none() && self.loading.is_none() && !self.error.is_empty() {
                if ui
                    .button(crate::i18n::text("msg.5189135a6110bd31"))
                    .clicked()
                {
                    self.refresh();
                }
                return;
            }
            let Some(loaded) = &mut self.loaded else {
                return;
            };
            let busy = self.saving.is_some() || self.exchange.busy();
            ui.separator();
            let column_count = if embedded || ui.available_width() >= 860. {
                2
            } else {
                1
            };
            crate::ui_widgets::resizable_columns(ui, "ai-connections", column_count, |panes| {
                if let Some(settings) = settings.as_deref_mut() {
                    settings(&mut panes[1]);
                }

                let ui = &mut panes[0];
                ui.heading(crate::i18n::text("msg.a9574c14d9fa169c"));
                ui.horizontal(|ui| {
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.ab71afb97f2e9ea6"));
                    egui::ComboBox::from_id_salt("ai-connection-id")
                        .width(ui.available_width())
                        .selected_text(
                            self.draft
                                .as_ref()
                                .map(|p| p.name.as_str())
                                .unwrap_or(crate::i18n::text("msg.1770ea4ae6d1db09")),
                        )
                        .show_ui(ui, |ui| {
                            for profile in &loaded.store.profiles {
                                if ui
                                    .selectable_label(
                                        self.selected_connection.as_deref()
                                            == Some(profile.id.as_str()),
                                        format!("{} · {}", profile.name, profile.provider_id),
                                    )
                                    .clicked()
                                {
                                    self.selected_connection = Some(profile.id.clone());
                                    self.selected_provider = profile.provider_id.clone();
                                    self.draft = Some(profile.clone());
                                    if let Some(binding) = loaded
                                        .store
                                        .active
                                        .as_ref()
                                        .filter(|b| b.connection_id == profile.id)
                                    {
                                        self.model_key = binding.model.catalog_key.clone();
                                        self.route_index = binding.route_index;
                                    }
                                }
                            }
                        });
                });
                crate::ui_widgets::right_actions(ui, |ui| {
                    if ui
                        .add_enabled(
                            !busy,
                            egui::Button::new(crate::i18n::text("msg.7200631f8dc1d3c1")),
                        )
                        .clicked()
                    {
                        self.selected_connection = None;
                        self.draft = None;
                        self.model_key.clear();
                        self.message = "";
                    }
                    if ui
                        .add_enabled(
                            !busy && self.selected_connection.is_some(),
                            egui::Button::new(crate::i18n::text("msg.94a38117f5e59648")),
                        )
                        .clicked()
                    {
                        self.pending_delete = self.selected_connection.clone();
                        self.delete_credentials = false;
                    }
                });
                ui.horizontal(|ui| {
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.5592a52ad7586739"));
                    crate::ui_widgets::pasteable_singleline_with_id(
                        ui,
                        ui.next_auto_id(),
                        egui::TextEdit::singleline(&mut self.provider_filter)
                            .hint_text(crate::i18n::text("msg.b4a2d832d1d36ce8"))
                            .desired_width((ui.available_width() * 0.45).max(80.)),
                    );
                    egui::ComboBox::from_id_salt("ai-provider-catalog")
                        .width(ui.available_width())
                        .selected_text(&self.selected_provider)
                        .show_ui(ui, |ui| {
                            let needle = self.provider_filter.to_lowercase();
                            for provider in &loaded.catalog.providers {
                                if !format!("{} {}", provider.id, provider.name)
                                    .to_lowercase()
                                    .contains(&needle)
                                {
                                    continue;
                                }
                                if ui
                                    .selectable_value(
                                        &mut self.selected_provider,
                                        provider.id.clone(),
                                        format!("{} · {}", provider.name, provider.id),
                                    )
                                    .changed()
                                {
                                    self.draft = None;
                                    self.selected_connection = None;
                                    self.model_key.clear();
                                    self.route_index = 0;
                                }
                            }
                            let mut dynamic = std::collections::BTreeSet::new();
                            for provider in &loaded.catalog.dynamic_providers {
                                let Some(id) =
                                    provider.get("id").and_then(serde_json::Value::as_str)
                                else {
                                    continue;
                                };
                                if !dynamic.insert(id.to_owned()) {
                                    continue;
                                }
                                let name = provider
                                    .get("name")
                                    .and_then(serde_json::Value::as_str)
                                    .unwrap_or(id);
                                if !format!("{id} {name}").to_lowercase().contains(&needle) {
                                    continue;
                                }
                                if ui
                                    .selectable_value(
                                        &mut self.selected_provider,
                                        id.into(),
                                        crate::tr_format!("msg.11ddb6f74bd6b85c", name = name),
                                    )
                                    .changed()
                                {
                                    self.draft = None;
                                    self.selected_connection = None;
                                    self.model_key.clear();
                                    self.route_index = 0;
                                }
                            }
                            for id in [
                                "ollama",
                                "lmstudio",
                                "vllm",
                                "custom",
                                "codex-cli",
                                "grok-cli",
                            ] {
                                let label = match id {
                                    "grok-cli" => "Grok CLI (Grok Build)",
                                    "codex-cli" => "Codex CLI",
                                    _ => id,
                                };
                                if !dynamic.contains(id)
                                    && format!("{id} {label}").to_lowercase().contains(&needle)
                                    && ui
                                        .selectable_value(
                                            &mut self.selected_provider,
                                            id.into(),
                                            label,
                                        )
                                        .changed()
                                {
                                    self.draft = None;
                                    self.selected_connection = None;
                                    self.model_key.clear();
                                    self.route_index = 0;
                                }
                            }
                        });
                });
                if self.draft.is_none() {
                    let dynamic = loaded.catalog.dynamic_providers.iter().find(|provider| {
                        provider.get("id").and_then(serde_json::Value::as_str)
                            == Some(self.selected_provider.as_str())
                    });
                    let external = matches!(
                        self.selected_provider.as_str(),
                        "claude-agent" | "codex-cli" | "grok-cli"
                    );
                    let endpoint = loaded
                        .catalog
                        .provider(&self.selected_provider)
                        .and_then(|p| p.routes.first())
                        .and_then(|r| r["base_url"].as_str())
                        .filter(|url| !url.contains("${"))
                        .unwrap_or(match self.selected_provider.as_str() {
                            "ollama" => "http://127.0.0.1:11434/v1",
                            "lmstudio" => "http://127.0.0.1:1234/v1",
                            "vllm" => "http://127.0.0.1:8000/v1",
                            _ => "https://api.example.org/v1",
                        });
                    let endpoint = if external {
                        ""
                    } else {
                        dynamic
                            .and_then(|provider| provider.get("endpoint"))
                            .and_then(serde_json::Value::as_str)
                            .filter(|value| {
                                value.starts_with("https://") || value.starts_with("http://")
                            })
                            .unwrap_or(endpoint)
                    };
                    let protocol = loaded
                        .catalog
                        .provider(&self.selected_provider)
                        .and_then(|p| p.routes.first())
                        .and_then(|r| r["protocol"].as_str())
                        .map(Protocol::parse)
                        .unwrap_or(Protocol::ChatCompletions);
                    let auth = if external {
                        AuthMethod::ExternalCli
                    } else {
                        crate::ai_connections::default_auth_method(&self.selected_provider)
                    };
                    match ConnectionProfile::new(
                        self.selected_provider.clone(),
                        self.selected_provider.clone(),
                        endpoint.into(),
                        protocol,
                        auth,
                    ) {
                        Ok(p) => self.draft = Some(p),
                        Err(e) => self.error = ConnectionError::External(e.to_string()),
                    }
                }
                let Some(draft) = &mut self.draft else {
                    return;
                };
                if let Some(notice) = provider_processing_notice(&draft.provider_id) {
                    ui.label(notice);
                }
                if self.custom_model_owner.as_deref() != Some(draft.id.as_str()) {
                    self.custom_model_draft = loaded
                        .store
                        .custom_models
                        .get(&draft.id)
                        .map(|models| models.join("\n"))
                        .unwrap_or_default();
                    self.custom_model_owner = Some(draft.id.clone());
                    self.manual_operation = match draft.protocol {
                        Protocol::Images => crate::ai_runtime::SelectionOperation::Image,
                        Protocol::Decisions | Protocol::GeminiDecisions => {
                            crate::ai_runtime::SelectionOperation::Decision
                        }
                        _ => crate::ai_runtime::SelectionOperation::Chat,
                    };
                }
                ui.add_enabled_ui(!busy, |ui| {
                    ui.horizontal(|ui| {
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.0918b4ba92684eaa"),
                        );
                        crate::ui_widgets::pasteable_singleline(
                            ui,
                            egui::TextEdit::singleline(&mut draft.name),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label(if draft.auth == AuthMethod::ExternalCli {
                            crate::i18n::text("msg.1ae20e42eb874d28")
                        } else {
                            crate::i18n::text("msg.ed650c75c5c81f86")
                        });
                        if crate::ui_widgets::pasteable_singleline(
                            ui,
                            egui::TextEdit::singleline(&mut draft.endpoint),
                        )
                        .changed()
                            && draft.auth != AuthMethod::ExternalCli
                        {
                            draft
                                .public_settings
                                .insert("endpoint_override".into(), "true".into());
                        }
                    });
                    if draft.auth != AuthMethod::ExternalCli {
                        let mut custom_endpoint = draft
                            .public_settings
                            .get("endpoint_override")
                            .is_some_and(|value| value == "true");
                        if ui
                            .checkbox(
                                &mut custom_endpoint,
                                crate::i18n::text("msg.2bf90ee5aa12116f"),
                            )
                            .changed()
                        {
                            if custom_endpoint {
                                draft
                                    .public_settings
                                    .insert("endpoint_override".into(), "true".into());
                            } else {
                                draft.public_settings.remove("endpoint_override");
                            }
                        }
                    }
                    ui.horizontal(|ui| {
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.59664d4bbf354bad"),
                        );
                        egui::ComboBox::from_id_salt("ai-auth-method")
                            .width(ui.available_width())
                            .selected_text(auth_label(&draft.auth))
                            .show_ui(ui, |ui| {
                                for auth in
                                    crate::ai_connections::provider_auth_methods(&draft.provider_id)
                                {
                                    let label = auth_label(&auth);
                                    ui.selectable_value(&mut draft.auth, auth, label);
                                }
                            });
                    });
                    crate::ui_widgets::right_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.844191562565aadf"))
                            .clicked()
                        {
                            action = Some(Action::CredentialSettings(draft.clone()));
                        }
                        if ui
                            .button(crate::i18n::text("msg.fa3ca18d920b1188"))
                            .clicked()
                        {
                            action = Some(Action::Authenticate(draft.clone()));
                        }
                        if ui
                            .button(crate::i18n::text("msg.0108a6d812600903"))
                            .clicked()
                        {
                            action = Some(Action::Discover(draft.clone()));
                        }
                    });
                    ui.horizontal(|ui| {
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.6a49e05f172cc704"),
                        );
                        egui::ComboBox::from_id_salt("ai-public-setting")
                            .width(ui.available_width())
                            .selected_text(crate::ai_auth_ui::public_setting_label(
                                &self.public_key,
                            ))
                            .show_ui(ui, |ui| {
                                for &key in crate::ai_connections::public_setting_names() {
                                    ui.selectable_value(
                                        &mut self.public_key,
                                        key.into(),
                                        crate::ai_auth_ui::public_setting_label(key),
                                    );
                                }
                            });
                    });
                    ui.horizontal(|ui| {
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.f869293c6253b884"),
                        );
                        crate::ui_widgets::pasteable_singleline_with_id(
                            ui,
                            ui.next_auto_id(),
                            egui::TextEdit::singleline(&mut self.public_value)
                                .desired_width((ui.available_width() - 80.).max(40.)),
                        );
                        if ui
                            .button(crate::i18n::text("msg.4f4523064b74f525"))
                            .clicked()
                        {
                            if self.public_value.is_empty() {
                                draft.public_settings.remove(&self.public_key);
                            } else {
                                draft
                                    .public_settings
                                    .insert(self.public_key.clone(), self.public_value.clone());
                            }
                        }
                    });
                    for (key, value) in &draft.public_settings {
                        ui.horizontal_wrapped(|ui| {
                            let label = crate::ai_auth_ui::public_setting_label(key);
                            if label == key {
                                ui.weak(key);
                            } else {
                                ui.weak(format!("{label} ({key})"));
                            }
                            ui.label(value);
                        });
                    }
                    if draft.auth != AuthMethod::ExternalCli {
                        ui.collapsing(crate::i18n::text("msg.ba8eda5ab2053e84"), |ui| {
                            ui.small(crate::i18n::text("msg.98b105e2d446e126"));
                            crate::ui_widgets::pasteable_multiline(
                                ui,
                                egui::TextEdit::multiline(&mut self.custom_model_draft)
                                    .desired_rows(3)
                                    .char_limit(1024 * 1024),
                            );
                        });
                    }
                    crate::ui_widgets::right_actions(ui, |ui| {
                        if crate::ui_widgets::save_button(
                            ui,
                            crate::i18n::text("msg.45c18dd6b9035529"),
                            true,
                        ) {
                            let mut candidate = loaded.store.clone();
                            let expected =
                                self.selected_connection.as_ref().map(|_| draft.revision);
                            let models = self
                                .custom_model_draft
                                .lines()
                                .map(str::trim)
                                .filter(|id| !id.is_empty())
                                .map(str::to_owned)
                                .collect::<Vec<_>>();
                            let result = if models.is_empty() {
                                Ok(())
                            } else {
                                crate::ai_connections::exchange::validate_model_ids(&models)
                            }
                            .and_then(|()| candidate.upsert(draft.clone(), expected));
                            match result {
                                Ok(()) => {
                                    if models.is_empty() {
                                        candidate.custom_models.remove(&draft.id);
                                    } else {
                                        candidate.custom_models.insert(draft.id.clone(), models);
                                    }
                                    save_store = Some(candidate);
                                }
                                Err(error) => {
                                    self.error = ConnectionError::External(error.to_string())
                                }
                            }
                        }
                    });
                });
                let ui = &mut panes[if embedded { 1 } else { column_count - 1 }];
                if column_count == 1 {
                    ui.separator();
                }
                ui.heading(crate::i18n::text("msg.b8c977612ad05117"));
                if draft.auth == AuthMethod::ExternalCli {
                    ui.label(crate::i18n::text("msg.3ad96b8a9ee2ee43"));
                    crate::ui_widgets::right_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.6c7e06de7a6658b6"))
                            .clicked()
                        {
                            action = Some(Action::ConfigureCli(draft.clone()));
                        }
                    });
                    return;
                }
                ui.horizontal(|ui| {
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.f3bdf7cce35565df"));
                    crate::ui_widgets::pasteable_singleline(
                        ui,
                        egui::TextEdit::singleline(&mut self.model_filter)
                            .hint_text(crate::i18n::text("msg.070d3fa2ac29908b")),
                    );
                });
                let models = loaded
                    .catalog
                    .search(Some(&draft.provider_id), &self.model_filter);
                ui.small(crate::tr_format!("msg.9f2dbf6e91a5e26c", models.len()));
                ui.group(|ui| {
                        if let Some(models) = loaded.store.custom_models.get(&draft.id) {
                            ui.strong(crate::i18n::text("msg.5e850cdfa4892547"));
                            let needle = self.model_filter.to_lowercase();
                            for id in models
                                .iter()
                                .filter(|id| id.to_lowercase().contains(&needle))
                            {
                                if ui
                                    .selectable_value(&mut self.model_key, id.clone(), id)
                                    .changed()
                                {
                                    self.route_index = 0;
                                }
                            }
                            ui.separator();
                        }
                        if let Some((_, _, _, _, models)) = self
                            .discovered
                            .get(&draft.id)
                            .filter(|(revision, ..)| *revision == draft.revision)
                        {
                            ui.strong(crate::i18n::text("msg.f7bb7581cb3efe5f"));
                            for model in models
                                .iter()
                                .filter(|m| {
                                    m.id.to_lowercase()
                                        .contains(&self.model_filter.to_lowercase())
                                })
                                .take(500)
                            {
                                let label = format!("{} · {}", model.id, model.model_type);
                                if ui
                                    .selectable_value(&mut self.model_key, model.id.clone(), label)
                                    .changed()
                                {
                                    self.route_index = 0;
                                    if model.model_type == "image" {
                                        self.manual_operation =
                                            crate::ai_runtime::SelectionOperation::Image;
                                        draft.protocol = Protocol::Images;
                                    } else if model.model_type == "decision" {
                                        self.manual_operation =
                                            crate::ai_runtime::SelectionOperation::Decision;
                                        draft.protocol = Protocol::Decisions;
                                    }
                                }
                            }
                            ui.separator();
                            ui.small(crate::i18n::text("msg.00edd9b5ce467f6a"));
                        }
                        for model in models.iter().take(500) {
                            let label = if model.text_candidate {
                                format!("{} · {}", model.catalog_key, model.model_type)
                            } else {
                                crate::i18n::phrase(
                                    "msg.14f7fb2e8318eb9e",
                                    &[
                                        ("key", model.catalog_key.clone()),
                                        ("type", model.model_type.clone()),
                                    ],
                                )
                            };
                            if ui
                                .selectable_value(
                                    &mut self.model_key,
                                    model.catalog_key.clone(),
                                    label,
                                )
                                .changed()
                            {
                                self.route_index = 0;
                            }
                        }
                        if models.len() > 500 {
                            ui.small(crate::i18n::text("msg.8b49de0cc567ea84"));
                        }
                    });
                ui.horizontal(|ui| {
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.90107eb4957cc2f7"));
                    crate::ui_widgets::pasteable_singleline(
                        ui,
                        egui::TextEdit::singleline(&mut self.model_key),
                    );
                });
                if loaded
                    .catalog
                    .model(&ModelRef {
                        provider_id: draft.provider_id.clone(),
                        catalog_key: self.model_key.clone(),
                    })
                    .is_none()
                    && !self.model_key.is_empty()
                {
                    ui.small(crate::i18n::text("msg.29df86dd0cf3f34b"));
                    let previous_operation = self.manual_operation;
                    ui.horizontal_wrapped(|ui| {
                        ui.label(crate::i18n::text("msg.822d93cab5c7ae5d"));
                        ui.selectable_value(
                            &mut self.manual_operation,
                            crate::ai_runtime::SelectionOperation::Chat,
                            "SSH-chat",
                        );
                        ui.selectable_value(
                            &mut self.manual_operation,
                            crate::ai_runtime::SelectionOperation::Decision,
                            crate::i18n::text("msg.c55a0b68399b1b8a"),
                        );
                        ui.selectable_value(
                            &mut self.manual_operation,
                            crate::ai_runtime::SelectionOperation::Image,
                            crate::i18n::text("msg.e5f534734c3678af"),
                        );
                    });
                    if previous_operation != self.manual_operation {
                        draft.protocol = match self.manual_operation {
                            crate::ai_runtime::SelectionOperation::Chat => {
                                Protocol::ChatCompletions
                            }
                            crate::ai_runtime::SelectionOperation::Decision => Protocol::Decisions,
                            crate::ai_runtime::SelectionOperation::Image => Protocol::Images,
                        };
                    }
                    ui.horizontal_wrapped(|ui| {
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.b3680d4b20719aa3"),
                        );
                        egui::ComboBox::from_id_salt("ai-manual-protocol")
                            .selected_text(draft.protocol.as_str())
                            .show_ui(ui, |ui| {
                                let protocols = match self.manual_operation {
                                    crate::ai_runtime::SelectionOperation::Chat => vec![
                                        Protocol::ChatCompletions,
                                        Protocol::Responses,
                                        Protocol::Messages,
                                        Protocol::GenerateContent,
                                        Protocol::Interactions,
                                        Protocol::CohereChat,
                                        Protocol::Converse,
                                    ],
                                    crate::ai_runtime::SelectionOperation::Decision => {
                                        vec![Protocol::Decisions, Protocol::GeminiDecisions]
                                    }
                                    crate::ai_runtime::SelectionOperation::Image => {
                                        vec![Protocol::Images]
                                    }
                                };
                                for protocol in protocols {
                                    let label = protocol.as_str().to_owned();
                                    ui.selectable_value(&mut draft.protocol, protocol, label);
                                }
                            });
                        let label = if self.manual_operation
                            == crate::ai_runtime::SelectionOperation::Chat
                        {
                            crate::i18n::text("msg.8ca6ce31b2de39f2")
                        } else {
                            crate::i18n::text("msg.e4ef71ed0840f7c5")
                        };
                        if ui
                            .add_enabled(
                                !busy && loaded.store.profiles.iter().any(|p| p == draft),
                                egui::Button::new(label),
                            )
                            .clicked()
                        {
                            match crate::ai_runtime::resolve_manual_operation(
                                draft,
                                &self.model_key,
                                max_tokens,
                                self.manual_operation,
                            ) {
                                Ok(selection) => {
                                    action = Some(
                                        if self.manual_operation
                                            == crate::ai_runtime::SelectionOperation::Chat
                                        {
                                            Action::Select(selection)
                                        } else {
                                            Action::Operate(selection)
                                        },
                                    )
                                }
                                Err(e) => self.error = ConnectionError::External(e.to_string()),
                            }
                        }
                    });
                    if self.manual_operation == crate::ai_runtime::SelectionOperation::Image {
                        ui.small(crate::i18n::text("msg.e24ca5bcdc7a12ed"));
                    }
                }
                let model = loaded.catalog.model(&ModelRef {
                    provider_id: draft.provider_id.clone(),
                    catalog_key: self.model_key.clone(),
                });
                if let Some(model) = model {
                    crate::ui_widgets::copyable_monospace(ui, &model.wire_model_id);
                    model_details(ui, model);
                    ui.horizontal_wrapped(|ui| {
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.aba30b77fdd07a39"),
                        );
                        egui::ComboBox::from_id_salt("ai-model-route")
                            .selected_text(
                                model
                                    .api_routes
                                    .get(self.route_index)
                                    .map(|r| r.protocol.as_str())
                                    .unwrap_or(crate::i18n::text("msg.c27e41030e6a3c35")),
                            )
                            .show_ui(ui, |ui| {
                                for (index, route) in model.api_routes.iter().enumerate() {
                                    ui.selectable_value(
                                        &mut self.route_index,
                                        index,
                                        format!("{} · {}", route.protocol.as_str(), route.base_url),
                                    );
                                }
                            });
                    });
                    if let Some(route) = model.api_routes.get(self.route_index) {
                        reasoning_settings(ui, draft, model, route);
                    }
                    let binding = ModelBinding {
                        connection_id: draft.id.clone(),
                        model: ModelRef {
                            provider_id: model.provider_id.clone(),
                            catalog_key: model.catalog_key.clone(),
                        },
                        route_index: self.route_index,
                        wire_model_id: model.wire_model_id.clone(),
                    };
                    let saved = loaded
                        .store
                        .profiles
                        .iter()
                        .any(|p| p.id == draft.id && p == draft);
                    crate::ui_widgets::right_actions(ui, |ui| {
                        if crate::ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text("msg.8ca6ce31b2de39f2"),
                            saved && model.text_candidate && !busy,
                        )
                        .clicked()
                        {
                            match crate::ai_runtime::resolve(
                                &loaded.catalog,
                                &loaded.store,
                                &binding,
                                max_tokens,
                            ) {
                                Ok(selection) => action = Some(Action::Select(selection)),
                                Err(e) => self.error = ConnectionError::External(e.to_string()),
                            }
                        }
                    });
                    if let Some(route) = model.api_routes.get(self.route_index) {
                        let operation = if matches!(
                            route.protocol,
                            Protocol::Decisions | Protocol::GeminiDecisions | Protocol::Systemone
                        ) || (model.model_type == "decision"
                            && route.protocol == Protocol::WorkersAiRun)
                        {
                            Some(crate::ai_protocols::Operation::Decision {
                                questions: Vec::new(),
                            })
                        } else if model.model_type == "image"
                            || model
                                .metadata
                                .get("modalities")
                                .and_then(|v| v.get("output"))
                                .and_then(serde_json::Value::as_array)
                                .is_some_and(|values| {
                                    values
                                        .iter()
                                        .filter_map(serde_json::Value::as_str)
                                        .any(|v| v.starts_with("image"))
                                })
                        {
                            crate::ai_integrations::image_family(&draft.provider_id, route)
                                .ok()
                                .map(|family| {
                                    crate::ai_protocols::Operation::Image(
                                        crate::ai_protocols::ImageRequest {
                                            prompt: String::new(),
                                            count: 1,
                                            size: None,
                                            family,
                                            attachments: Vec::new(),
                                            native_example: None,
                                        },
                                    )
                                })
                        } else {
                            None
                        };
                        if let Some(operation) = operation {
                            crate::ui_widgets::right_actions(ui, |ui| {
                                if ui
                                    .add_enabled(
                                        saved && !busy,
                                        egui::Button::new(crate::i18n::text(
                                            "msg.e4ef71ed0840f7c5",
                                        )),
                                    )
                                    .clicked()
                                {
                                    match crate::ai_runtime::resolve_operation(
                                        &loaded.catalog,
                                        &loaded.store,
                                        &binding,
                                        operation,
                                        max_tokens,
                                    ) {
                                        Ok(selection) => action = Some(Action::Operate(selection)),
                                        Err(error) => {
                                            self.error =
                                                ConnectionError::External(error.to_string())
                                        }
                                    }
                                }
                            });
                        }
                    }
                    if !model.text_candidate {
                        ui.small(crate::i18n::text("msg.6511d39f6f644eb1"));
                    }
                }
            });
        };
        if let Some(ui) = inline {
            content(ui);
        } else {
            crate::ui_dialogs::Window::new("msg.d0ac51cd6d01731d")
                .id(egui::Id::unique("ai-connections-manager"))
                .open(&mut open)
                .default_size([1040., 585.])
                .show(ctx, &mut content);
        }
        drop(content);
        self.visible = open;
        if let Some(candidate) = save_store {
            self.error.clear();
            self.save(candidate);
        }
        if let Some(id) = self.pending_delete.clone() {
            let mut open = true;
            crate::ui_dialogs::Window::new("msg.8d4d4b878c655b77")
                .id(egui::Id::unique(("ai-delete-connection", &id)))
                .owner(owner)
                .open(&mut open)
                .modal(true)
                .show(ctx, |ui| {
                    ui.label(crate::i18n::text("msg.58a2bd7a1bce8ffa"));
                    ui.small(crate::i18n::text("msg.d9bd7dc7cce701d4"));
                    ui.checkbox(
                        &mut self.delete_credentials,
                        crate::i18n::text("msg.38fdbd53c80ee3ef"),
                    );
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
                            self.pending_delete = None;
                            self.delete_credentials = false;
                        }
                        if crate::ui_widgets::destructive_enabled(
                            ui,
                            true,
                            crate::i18n::text("msg.038edde9e7beb6d5"),
                        )
                        .clicked()
                        {
                            let delete_creds = self.delete_credentials;
                            if let Some(loaded) = &self.loaded {
                                let removed_profile = loaded
                                    .store
                                    .profiles
                                    .iter()
                                    .find(|p| p.id == id)
                                    .cloned();
                                let mut candidate = loaded.store.clone();
                                candidate.remove(&id);
                                self.save(candidate);
                                if delete_creds {
                                    if let Some(profile) = removed_profile {
                                        let _ = remove_profile_credentials(&profile);
                                    }
                                }
                            }
                            self.pending_delete = None;
                            self.delete_credentials = false;
                            self.selected_connection = None;
                            self.draft = None;
                        }
                    });
                });
            if !open {
                self.pending_delete = None;
                self.delete_credentials = false;
            }
        }
        action
    }
}

fn remove_profile_credentials(profile: &ConnectionProfile) -> anyhow::Result<()> {
    let ids: Vec<&str> = profile
        .credential_id
        .as_deref()
        .into_iter()
        .chain(profile.access_credential_id.as_deref())
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    let mut store = crate::ai_credentials::Store::load()?;
    for id in ids {
        if store.is_persisted(id) {
            store.remove(id)?;
        }
    }
    Ok(())
}


