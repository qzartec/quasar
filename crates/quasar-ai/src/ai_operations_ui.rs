use crate::{
    ai_runtime::{self, OperationInput, ResolvedSelection, SelectionOperation},
    ai_transport::{Consent, LeaseAuthority, Operation},
};
use anyhow::{bail, ensure, Result};
use eframe::egui;

#[derive(Debug)]
struct OperationPhrase(&'static str);
impl std::fmt::Display for OperationPhrase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::text(self.0))
    }
}
impl std::error::Error for OperationPhrase {}

#[derive(Default)]
enum OperationError {
    #[default]
    None,
    Localized(&'static str),
    Picker(String),
    Dynamic(anyhow::Error),
    DynamicChain(anyhow::Error),
    External(String),
}
impl OperationError {
    fn clear(&mut self) {
        *self = Self::None;
    }
    fn display(&self) -> std::borrow::Cow<'_, str> {
        match self {
            Self::None => "".into(),
            Self::Localized(key) => crate::i18n::text(key).into(),
            Self::Picker(error) => crate::tr_format!("msg.c6b9df78c0d73c03", error = error).into(),
            Self::Dynamic(error) => error.to_string().into(),
            Self::DynamicChain(error) => format!("{error:#}").into(),
            Self::External(message) => message.as_str().into(),
        }
    }
}

fn native_example_label(example: crate::ai_protocols::NativeImageExample) -> String {
    match example {
        crate::ai_protocols::NativeImageExample::NvidiaKontext(id) => {
            crate::tr_format!("msg.75951b6ebb0568c0", id + 1)
        }
    }
}
use std::{
    sync::{mpsc, Arc},
    time::Duration,
};
use zeroize::{Zeroize, Zeroizing};

enum Outcome {
    Decisions(Vec<(String, String)>),
    Images(Vec<Preview>),
    ImageJob(ai_runtime::PendingImageOperation),
}
enum Preview {
    Inline {
        mime: String,
        bytes: Vec<u8>,
        pixels: egui::ColorImage,
        warning: Option<&'static str>,
    },
    Remote(url::Url),
}
struct DisplayImage {
    mime: String,
    bytes: Vec<u8>,
    texture: egui::TextureHandle,
    warning: Option<&'static str>,
}
struct OperationPreview {
    selection: ResolvedSelection,
    input: OperationInput,
    url: url::Url,
    binding: String,
}
struct OperationUiActions {
    request: bool,
    cancel: bool,
    attach: bool,
    saving: Option<usize>,
    download: Option<url::Url>,
    poll: Option<usize>,
    forget_job: Option<usize>,
    remove_preview: Option<usize>,
}
enum PickerAction {
    Attach { limit: usize },
    Save { bytes: Vec<u8> },
}
struct PendingPicker {
    ticket: crate::file_picker_broker::Ticket,
    owner: crate::ui_dialogs::OwnerIdentity,
    generation: u64,
    binding: String,
    action: PickerAction,
}




pub struct Manager {
    visible: bool,
    selection: Option<ResolvedSelection>,
    image_controls: Option<crate::ai_integrations::ImageControls>,
    image_size_supported: bool,
    loading: Option<mpsc::Receiver<Result<ResolvedSelection, String>>>,
    job: Option<mpsc::Receiver<Result<Outcome, OperationError>>>,
    authority: LeaseAuthority,
    secret: Option<Zeroizing<String>>,
    prompt: String,
    question: String,
    question_kind: u8,
    answers: String,
    count: u8,
    size: String,
    native_example: Option<crate::ai_protocols::NativeImageExample>,
    pending_consent: bool,
    preparing: Option<mpsc::Receiver<Result<OperationPreview, OperationError>>>,
    approval: Option<OperationPreview>,
    accepted: bool,
    download_pending: Option<url::Url>,
    download_accepted: bool,
    error: OperationError,
    decisions: Vec<(String, String)>,
    images: Vec<DisplayImage>,
    remote_images: Vec<url::Url>,
    pending_jobs: Vec<Arc<ai_runtime::PendingImageOperation>>,
    active_poll: Option<Arc<ai_runtime::PendingImageOperation>>,
    poll_consent: Option<usize>,
    poll_preview: Option<ai_runtime::PreparedImagePoll>,
    poll_accepted: bool,
    save: Option<mpsc::Receiver<Result<(), String>>>,
    attachments: Vec<crate::ai_protocols::ImageAttachment>,
    attachment_load: Option<
        mpsc::Receiver<Result<Option<Vec<crate::ai_protocols::ImageAttachment>>, OperationError>>,
    >,
    picker: Option<PendingPicker>,
    picker_generation: u64,
    file_cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
    file_owner: Option<crate::ui_dialogs::OwnerIdentity>,
}
impl Default for Manager {
    fn default() -> Self {
        Self {
            visible: false,
            selection: None,
            image_controls: None,
            image_size_supported: false,
            loading: None,
            job: None,
            authority: Default::default(),
            secret: None,
            prompt: String::new(),
            question: String::new(),
            question_kind: 0,
            answers: crate::i18n::text("msg.9cc4a44d8b9cbe89").into(),
            count: 1,
            size: String::new(),
            native_example: None,
            pending_consent: false,
            preparing: None,
            approval: None,
            accepted: false,
            download_pending: None,
            download_accepted: false,
            error: OperationError::default(),
            decisions: Vec::new(),
            images: Vec::new(),
            remote_images: Vec::new(),
            pending_jobs: Vec::new(),
            active_poll: None,
            poll_consent: None,
            poll_preview: None,
            poll_accepted: false,
            save: None,
            attachments: Vec::new(),
            attachment_load: None,
            picker: None,
            picker_generation: 0,
            file_cancel: None,
            file_owner: None,
        }
    }
}
impl Manager {
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn qa_native_example(&mut self) {
        if self.selection.as_ref().is_none_or(|selection| {
            !crate::ai_integrations::image_family(&selection.profile.provider_id, &selection.route)
                .is_ok_and(|family| family == crate::ai_protocols::ImageFamily::NvidiaKontext)
        }) {
            self.reset();
            let Ok(catalog) = crate::ai_registry::Catalog::bundled() else {
                return;
            };
            let Some((model, route_index)) = catalog.models.iter().find_map(|model| {
                model
                    .api_routes
                    .iter()
                    .position(|route| {
                        crate::ai_integrations::image_family(&model.provider_id, route).is_ok_and(
                            |family| family == crate::ai_protocols::ImageFamily::NvidiaKontext,
                        )
                    })
                    .map(|index| (model, index))
            }) else {
                return;
            };
            let route = &model.api_routes[route_index];
            let Ok(profile) = crate::ai_connections::ConnectionProfile::new(
                model.provider_id.clone(),
                "QA · пример провайдера".into(),
                route.base_url.clone(),
                route.protocol.clone(),
                crate::ai_registry::AuthMethod::ApiKey,
            ) else {
                return;
            };
            let binding = crate::ai_connections::ModelBinding {
                connection_id: profile.id.clone(),
                model: crate::ai_registry::ModelRef {
                    provider_id: model.provider_id.clone(),
                    catalog_key: model.catalog_key.clone(),
                },
                route_index,
                wire_model_id: model.wire_model_id.clone(),
            };
            let mut store = crate::ai_connections::ConnectionStore::default();
            store.profiles.push(profile);
            let operation =
                crate::ai_protocols::Operation::Image(crate::ai_protocols::ImageRequest {
                    prompt: String::new(),
                    count: 1,
                    size: None,
                    family: crate::ai_protocols::ImageFamily::NvidiaKontext,
                    attachments: Vec::new(),
                    native_example: None,
                });
            let Ok(resolved) =
                ai_runtime::resolve_operation(&catalog, &store, &binding, operation, 1024)
            else {
                return;
            };
            self.install_selection(resolved);
            self.prompt = "Изменить фон предустановленного примера. HTTP не выполняется.".into();
        }
        self.visible = true;
    }
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn qa_async_job(&mut self, consent: bool) {
        if self.pending_jobs.is_empty() {
            self.reset();
            let (selection, job) = ai_runtime::qa_async_image_job();
            self.install_selection(selection);
            self.pending_jobs.push(Arc::new(job));
            self.prompt = "Синтетическое задание уже создано. HTTP не выполняется.".into();
        }
        self.visible = true;
        self.poll_accepted = false;
        if consent {
            if let Some(first_job) = self.pending_jobs.first() {
                if let Ok(preview) = ai_runtime::prepare_image_poll(first_job) {
                    self.poll_preview = Some(preview);
                    self.poll_consent = Some(0);
                }
            }
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn qa_image_result(&mut self, download_consent: bool) {
        self.qa_scene(true, false);
        let Ok(fixture_url) =
            url::Url::parse("https://artifacts.example.invalid/fixture.svg?signature=ui-fixture")
        else {
            return;
        };
        if self.images.is_empty() && self.job.is_none() {
            let (send, receive) = mpsc::sync_channel(1);
            self.job = Some(receive);
            let remote_url = fixture_url.clone();
            std::thread::spawn(move || {
                let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="640" height="360"><rect width="640" height="360" fill="#152c24"/><text x="40" y="160" font-size="36" fill="#8ee6ae">Qzartec SVG preview</text><path d="M40 220h560" stroke="#8ee6ae" stroke-width="4"/></svg>"##.to_vec();
                let result = crate::ai_protocols::render_svg(svg).and_then(|image| {
                    render_response(crate::ai_protocols::DecodedResponse::Images(vec![
                        image,
                        crate::ai_protocols::GeneratedImage::Remote { url: remote_url },
                    ]))
                });
                let _ =
                    send.send(result.map_err(|error| OperationError::External(error.to_string())));
            });
        }
        if download_consent {
            self.download_pending = Some(fixture_url);
            self.download_accepted = false;
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn qa_scene(&mut self, image: bool, consent: bool) {
        let kind = if image {
            SelectionOperation::Image
        } else {
            SelectionOperation::Decision
        };
        if self
            .selection
            .as_ref()
            .is_none_or(|selection| selection.operation != kind)
        {
            self.reset();
            let Ok(catalog) = crate::ai_registry::Catalog::bundled() else {
                return;
            };
            let Some(model) = catalog.models.iter().find(|model| {
                model.provider_id == "openai"
                    && if image {
                        model.model_type == "image"
                    } else {
                        model
                            .api_routes
                            .iter()
                            .any(|route| route.protocol == crate::ai_registry::Protocol::Decisions)
                    }
            }) else {
                return;
            };
            let Some(route_index) = model.api_routes.iter().position(|route| {
                image || route.protocol == crate::ai_registry::Protocol::Decisions
            }) else {
                return;
            };
            let Ok(profile) = crate::ai_connections::ConnectionProfile::new(
                "openai".into(),
                "QA · операции без SSH".into(),
                "https://api.openai.com/v1".into(),
                model.api_routes[route_index].protocol.clone(),
                crate::ai_registry::AuthMethod::ApiKey,
            ) else {
                return;
            };
            let binding = crate::ai_connections::ModelBinding {
                connection_id: profile.id.clone(),
                model: crate::ai_registry::ModelRef {
                    provider_id: model.provider_id.clone(),
                    catalog_key: model.catalog_key.clone(),
                },
                route_index,
                wire_model_id: model.wire_model_id.clone(),
            };
            let operation = if image {
                let Ok(family) = crate::ai_integrations::image_family(
                    &profile.provider_id,
                    &model.api_routes[route_index],
                ) else {
                    return;
                };
                crate::ai_protocols::Operation::Image(crate::ai_protocols::ImageRequest {
                    prompt: String::new(),
                    count: 1,
                    size: None,
                    family,
                    attachments: Vec::new(),
                    native_example: None,
                })
            } else {
                crate::ai_protocols::Operation::Decision {
                    questions: Vec::new(),
                }
            };
            let mut store = crate::ai_connections::ConnectionStore::default();
            store.profiles.push(profile);
            let Ok(resolved) =
                ai_runtime::resolve_operation(&catalog, &store, &binding, operation, 1024)
            else {
                return;
            };
            self.install_selection(resolved);
            self.prompt = "Проверочный текст интерфейса. Ничего не отправляется.".into();
            self.question = "Соответствует ли текст условию?".into();
            if !image {
                self.decisions
                    .push(("Пример результата".into(), "Вероятность: 82.00%".into()));
            }
        }
        self.visible = true;
        self.pending_consent = consent;
        self.accepted = false;
        if consent && self.approval.is_none() {
            if let (Some(selection), Ok(input)) = (self.selection.clone(), self.input()) {
                if let (Ok(prepared), Ok(binding)) = (
                    ai_runtime::prepare_operation(&selection, &input),
                    ai_runtime::operation_binding(&selection, &input),
                ) {
                    self.approval = Some(OperationPreview {
                        selection,
                        input,
                        url: prepared.url,
                        binding,
                    });
                }
            }
        }
        self.download_pending = None;
        self.download_accepted = false;
    }
    
    
    
    pub fn reset(&mut self) {
        self.picker_generation = self.picker_generation.wrapping_add(1);
        self.picker = None;
        if let Some(cancel) = self.file_cancel.take() {
            cancel.store(true, std::sync::atomic::Ordering::Release);
        }
        self.file_owner = None;
        self.authority.set_enabled(false);
        self.authority.revoke();
        self.download_pending = None;
        self.download_accepted = false;
        self.visible = false;
        self.selection = None;
        self.image_controls = None;
        self.image_size_supported = false;
        self.job = None;
        self.loading = None;
        self.attachments.clear();
        self.attachment_load = None;
        self.save = None;
        self.pending_consent = false;
        self.preparing = None;
        self.approval = None;
        self.accepted = false;
        self.secret = None;
        self.prompt.zeroize();
        self.question.zeroize();
        self.answers.zeroize();
        self.size.zeroize();
        self.native_example = None;
        self.count = 1;
        self.question_kind = 0;
        self.images.clear();
        self.decisions.clear();
        self.remote_images.clear();
        self.pending_jobs.clear();
        self.active_poll = None;
        self.poll_consent = None;
        self.poll_preview = None;
        self.poll_accepted = false;
        self.error.clear();
    }
    pub fn open(
        &mut self,
        selection: ResolvedSelection,
        source_memory: Option<(u64, Zeroizing<String>)>,
        access_memory: Option<(u64, Zeroizing<String>)>,
    ) {
        self.reset();
        self.visible = true;
        self.error.clear();
        self.secret = access_memory
            .as_ref()
            .or(source_memory.as_ref())
            .map(|(_, s)| Zeroizing::new(s.to_string()));
        let (send, receive) = mpsc::sync_channel(1);
        self.loading = Some(receive);
        std::thread::spawn(move || {
            let result = (|| -> Result<ResolvedSelection> {
                let mut selection = selection;
                let store = crate::ai_credentials::Store::load()?;
                let source = selection.profile.credential_id.as_deref();
                let access = selection.profile.access_credential_id.as_deref();
                selection.credential_persisted = source.is_some_and(|id| store.is_persisted(id));
                selection.access_credential_persisted =
                    access.is_some_and(|id| store.is_persisted(id));
                selection.credential_generation =
                    source.map(|id| store.generation(id)).unwrap_or(0);
                selection.access_credential_generation =
                    access.map(|id| store.generation(id)).unwrap_or(0);
                if !selection.credential_persisted {
                    selection.credential_generation = source_memory
                        .as_ref()
                        .map(|(g, _)| *g)
                        .unwrap_or(selection.credential_generation);
                }
                if !selection.access_credential_persisted {
                    selection.access_credential_generation = access_memory
                        .as_ref()
                        .map(|(g, _)| *g)
                        .unwrap_or(selection.access_credential_generation);
                }
                if selection.profile.auth == crate::ai_registry::AuthMethod::EnvReference {
                    selection.bind_environment(&ai_runtime::resolve_selected_environment(
                        &selection.profile,
                    )?)?;
                }
                Ok(selection)
            })();
            let _ = send.send(result.map_err(|e| format!("{e:#}")));
        });
    }
    fn install_selection(&mut self, selection: ResolvedSelection) {
        self.image_controls = None;
        self.image_size_supported = false;
        self.size.zeroize();
        self.native_example = None;
        self.count = 1;
        if selection.operation == SelectionOperation::Image {
            let model = crate::ai_registry::ModelDefinition {
                provider_id: selection.profile.provider_id.clone(),
                catalog_key: selection.binding.model.catalog_key.clone(),
                wire_model_id: selection.binding.wire_model_id.clone(),
                model_type: selection.model_type.clone(),
                text_candidate: selection.text_candidate,
                api_routes: vec![selection.route.clone()],
                metadata: selection.model_metadata.clone(),
            };
            self.image_size_supported =
                crate::ai_integrations::capabilities_from(&model, &selection.route)
                    .is_ok_and(|cap| matches!(cap.image_size, crate::ai_protocols::Support::Yes));
            match crate::ai_integrations::image_controls(&model, &selection.route) {
                Ok(controls) => {
                    self.size = controls.default_size.clone().unwrap_or_default();
                    self.image_controls = Some(controls);
                }
                Err(error) => self.error = OperationError::External(error.to_string()),
            }
        }
        self.selection = Some(selection);
    }
    fn attachment_limit(&self) -> usize {
        let Some(selection) = &self.selection else {
            return 0;
        };
        if selection.operation != SelectionOperation::Image {
            return 0;
        }
        let model = crate::ai_registry::ModelDefinition {
            provider_id: selection.profile.provider_id.clone(),
            catalog_key: selection.binding.model.catalog_key.clone(),
            wire_model_id: selection.binding.wire_model_id.clone(),
            model_type: selection.model_type.clone(),
            text_candidate: selection.text_candidate,
            api_routes: vec![selection.route.clone()],
            metadata: selection.model_metadata.clone(),
        };
        if crate::ai_integrations::capabilities_from(&model, &selection.route)
            .is_ok_and(|cap| matches!(cap.image_input, crate::ai_protocols::Support::Yes))
        {
            crate::ai_integrations::image_attachment_limit(&model, &selection.route)
        } else {
            0
        }
    }
    fn input(&self) -> Result<OperationInput> {
        ensure!(
            !self.prompt.trim().is_empty() && self.prompt.len() <= 65536,
            OperationPhrase("msg.1085dfb8ab8f6dfd")
        );
        match self
            .selection
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!(OperationPhrase("msg.313f9daa4ded9fb7")))?
            .operation
        {
            SelectionOperation::Image => Ok(OperationInput::Image {
                prompt: self.prompt.clone(),
                count: self.count,
                size: (!self.size.trim().is_empty()).then(|| self.size.trim().into()),
                attachments: self.attachments.clone(),
                native_example: self.native_example,
            }),
            SelectionOperation::Decision => {
                ensure!(
                    !self.question.trim().is_empty() && self.question.len() <= 8192,
                    OperationPhrase("msg.b6afcfe19909a2d2")
                );
                let values = self
                    .answers
                    .lines()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .collect::<Vec<_>>();
                let instructions = self.question.clone();
                let question = match self.question_kind {
                    0 => crate::ai_protocols::DecisionQuestion::Predicate {
                        name: "result".into(),
                        instructions,
                        true_meaning: None,
                        false_meaning: None,
                    },
                    1 => {
                        ensure!(
                            (2..=32).contains(&values.len()),
                            OperationPhrase("msg.5c58e7594274e865")
                        );
                        crate::ai_protocols::DecisionQuestion::Choice {
                            name: "result".into(),
                            instructions,
                            choices: values
                                .iter()
                                .map(|v| crate::ai_protocols::DecisionChoice {
                                    value: crate::ai_protocols::ChoiceValue::String((*v).into()),
                                    description: None,
                                })
                                .collect(),
                        }
                    }
                    _ => {
                        ensure!(
                            (2..=32).contains(&values.len()),
                            OperationPhrase("msg.8bf45a6809589308")
                        );
                        crate::ai_protocols::DecisionQuestion::Score {
                            name: "result".into(),
                            instructions,
                            levels: values
                                .iter()
                                .map(|v| crate::ai_protocols::ScoreLevel {
                                    label: (*v).into(),
                                    description: None,
                                })
                                .collect(),
                        }
                    }
                };
                Ok(OperationInput::Decision {
                    prompt: self.prompt.clone(),
                    questions: vec![question],
                })
            }
            SelectionOperation::Chat => bail!(OperationPhrase("msg.f86e19083272b7aa")),
        }
    }
    fn prepare_preview(&mut self, known_values: &[&str]) -> Result<()> {
        ensure!(self.input_ready(), OperationPhrase("msg.0e556a89c92e2a83"));
        let selection = self
            .selection
            .clone()
            .ok_or_else(|| anyhow::anyhow!(OperationPhrase("msg.2b2f98487f09266b")))?;
        let mut input = self.input()?;
        let known = known_values
            .iter()
            .map(|value| Zeroizing::new((*value).to_owned()))
            .collect::<Vec<_>>();
        let (send, receive) = mpsc::sync_channel(1);
        self.preparing = Some(receive);
        self.approval = None;
        self.pending_consent = true;
        self.accepted = false;
        std::thread::spawn(move || {
            let result = (|| -> Result<OperationPreview> {
                let values = known.iter().map(|value| value.as_str()).collect::<Vec<_>>();
                ai_runtime::sanitize_operation_input(&mut input, &values)?;
                let prepared = ai_runtime::prepare_operation(&selection, &input)?;
                let binding = ai_runtime::operation_binding(&selection, &input)?;
                Ok(OperationPreview {
                    selection,
                    input,
                    url: prepared.url,
                    binding,
                })
            })();
            let _ = send.send(result.map_err(OperationError::Dynamic));
        });
        Ok(())
    }
    fn input_ready(&self) -> bool {
        if self.pending_jobs.len() >= 4 {
            return false;
        }
        if self.prompt.trim().is_empty() || self.prompt.len() > 65536 {
            return false;
        }
        match self.selection.as_ref().map(|s| s.operation) {
            Some(SelectionOperation::Image) => {
                self.image_controls.as_ref().is_some_and(|controls| {
                    (1..=controls.max_count.min(4).max(1)).contains(&self.count)
                        && (!controls.size_required || !self.size.trim().is_empty())
                        && (!controls.requires_example || self.native_example.is_some())
                })
            }
            Some(SelectionOperation::Decision) => {
                !self.question.trim().is_empty()
                    && self.question.len() <= 8192
                    && (self.question_kind == 0
                        || (2..=32).contains(
                            &self
                                .answers
                                .lines()
                                .filter(|s| !s.trim().is_empty())
                                .count(),
                        ))
            }
            _ => false,
        }
    }
    fn start(&mut self, known_values: &[&str]) -> Result<()> {
        let mut approval = self
            .approval
            .take()
            .ok_or_else(|| anyhow::anyhow!(OperationPhrase("msg.a19cdd747e11b894")))?;
        let original_digest = approval.input.digest()?;
        ai_runtime::sanitize_operation_input(&mut approval.input, known_values)?;
        ensure!(
            approval.input.digest()? == original_digest,
            OperationPhrase("msg.91c7255af2ab5943")
        );
        let OperationPreview {
            selection,
            input,
            url,
            binding,
        } = approval;
        let operation = match selection.operation {
            SelectionOperation::Decision => Operation::DecisionInference,
            SelectionOperation::Image => Operation::ImageGeneration,
            _ => bail!(OperationPhrase("msg.4daea82b6111af87")),
        };
        self.authority.enable_operation(operation.clone());
        let lease = self.authority.issue(Consent {
            target_id: 0,
            session_epoch: 0,
            ssh_fingerprint: String::new(),
            connection_id: selection.profile.id.clone(),
            account_scope: selection.account_scope()?,
            credential_generation: selection.credential_generation,
            access_generation: selection.access_credential_generation,
            revision: selection.profile.revision,
            model_route: binding,
            proxy_binding: crate::network_proxy::ai_binding(),
            operation,
            destinations: vec![url.to_string()],
            ttl: Duration::from_secs(120),
        })?;
        let secret = self.secret.as_ref().map(|s| Zeroizing::new(s.to_string()));
        let (send, receive) = mpsc::sync_channel(1);
        self.job = Some(receive);
        self.error.clear();
        self.decisions.clear();
        self.images.clear();
        self.remote_images.clear();
        std::thread::spawn(move || {
            let result = (|| -> Result<Outcome> {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let response =
                    runtime.block_on(ai_runtime::operate(&selection, input, secret, &lease))?;
                lease.check()?;
                match response {
                    crate::ai_protocols::DecodedResponse::ImageJob(receipt) => Ok(
                        Outcome::ImageJob(ai_runtime::bind_image_job(&selection, receipt)?),
                    ),
                    response => render_response(response),
                }
            })();
            let _ = send.send(result.map_err(OperationError::DynamicChain));
        });
        Ok(())
    }
    fn start_download(&mut self, url: url::Url) -> Result<()> {
        ensure!(self.job.is_none(), OperationPhrase("msg.ab04eae138aedd88"));
        ensure!(
            self.images.len() < 4,
            OperationPhrase("msg.0f02a3224fb216f8")
        );
        let existing_pixels = self.images.iter().fold(0usize, |sum, image| {
            let size = image.texture.resolution();
            sum.saturating_add(size[0].saturating_mul(size[1]).saturating_mul(4))
        });
        ensure!(
            crate::network_proxy::ai_direct_route_available()?,
            OperationPhrase("msg.e48afe15e95d8c21")
        );
        let url = crate::ai_transport::canonical_artifact_destination(&url)?;
        self.authority.enable_operation(Operation::ImageDownload);
        let lease = self.authority.issue(Consent {
            target_id: 0,
            session_epoch: 0,
            ssh_fingerprint: String::new(),
            connection_id: "image-download".into(),
            account_scope: "unauthenticated-image".into(),
            credential_generation: 0,
            access_generation: 0,
            revision: 0,
            model_route: "image-download".into(),
            proxy_binding: crate::network_proxy::ai_binding(),
            operation: Operation::ImageDownload,
            destinations: vec![url.to_string()],
            ttl: Duration::from_secs(120),
        })?;
        let (send, receive) = mpsc::sync_channel(1);
        self.job = Some(receive);
        self.error.clear();
        std::thread::spawn(move || {
            let result = (|| -> Result<Outcome> {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let image = runtime.block_on(crate::ai_transport::download_image(&url, &lease))?;
                lease.check()?;
                render_response_with_budget(
                    crate::ai_protocols::DecodedResponse::Images(vec![image]),
                    existing_pixels,
                )
            })();
            let _ =
                send.send(result.map_err(|_| OperationError::Localized("msg.ab777866fd84b6c6")));
        });
        Ok(())
    }
    fn start_poll(&mut self, index: usize) -> Result<()> {
        ensure!(self.job.is_none(), OperationPhrase("msg.ab04eae138aedd88"));
        let job = self
            .pending_jobs
            .get(index)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!(OperationPhrase("msg.6c15fd15ed285b25")))?;
        let preview = self
            .poll_preview
            .take()
            .ok_or_else(|| anyhow::anyhow!(OperationPhrase("msg.2058586693172028")))?;
        self.authority.enable_operation(Operation::ImageJobPoll);
        let lease = self.authority.issue(preview.consent)?;
        let secret = self
            .secret
            .as_ref()
            .map(|secret| Zeroizing::new(secret.to_string()));
        let existing_pixels = self.images.iter().fold(0usize, |sum, image| {
            let size = image.texture.resolution();
            sum.saturating_add(size[0].saturating_mul(size[1]).saturating_mul(4))
        });
        let (send, receive) = mpsc::sync_channel(1);
        self.job = Some(receive);
        self.active_poll = Some(job.clone());
        self.error.clear();
        std::thread::spawn(move || {
            let result = (|| -> Result<Outcome> {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let response =
                    runtime.block_on(ai_runtime::poll_image_job(&job, secret, &lease))?;
                lease.check()?;
                render_response_with_budget(response, existing_pixels)
            })();
            let _ = send.send(result.map_err(OperationError::Dynamic));
        });
        Ok(())
    }
    fn render_operation_body(&mut self, ui: &mut egui::Ui) -> OperationUiActions {
        let mut request = false;
        let mut cancel = false;
        let mut attach = false;
        let mut saving = None;
        let mut download = None;
        let mut poll = None;
        let mut forget_job = None;
        let mut remove_preview = None;
        
        ui.label(crate::i18n::text("msg.2b94984b4b711a2c"));
        if let Some(selection) = &self.selection {
            ui.label(format!(
                "{} · {}",
                selection.profile.name, selection.binding.wire_model_id
            ));
        }
        if self.loading.is_some() {
            ui.spinner();
        }
        crate::ui_widgets::error_notification(ui, self.error.display());
        let busy = self.job.is_some()
            || self.loading.is_some()
            || self.attachment_load.is_some()
            || self.picker.is_some()
            || self.preparing.is_some()
            || self.pending_consent
            || self.poll_consent.is_some()
            || self.download_pending.is_some();
        let columns = if ui.available_width() >= 780. { 2 } else { 1 };
        crate::ui_widgets::resizable_columns(ui, "ai-operations", columns, |panes| {
            
            let ui = &mut panes[0];
            ui.heading(crate::i18n::text("msg.e08bc1c8b18c165b"));
            ui.add_enabled_ui(!busy, |ui| {
                ui.label(crate::i18n::text("msg.3a976460767158a7"));
                let _response = crate::ui_widgets::pasteable_multiline(
                    ui,
                    egui::TextEdit::multiline(&mut self.prompt)
                        .desired_rows(5)
                        .char_limit(65536),
                );
                
                match self.selection.as_ref().map(|s| s.operation) {
                    Some(SelectionOperation::Decision) => {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(crate::i18n::text("msg.5cfcac6ad022ecff"));
                            ui.selectable_value(
                                &mut self.question_kind,
                                0,
                                crate::i18n::text("msg.4a518f22a9967d0f"),
                            );
                            ui.selectable_value(
                                &mut self.question_kind,
                                1,
                                crate::i18n::text("msg.e1ce0166da96ae9b"),
                            );
                            ui.selectable_value(
                                &mut self.question_kind,
                                2,
                                crate::i18n::text("msg.fec2ceaccc073e06"),
                            );
                        });
                        crate::ui_widgets::pasteable_singleline(
                            ui,
                            egui::TextEdit::singleline(&mut self.question)
                                .hint_text(crate::i18n::text("msg.70cfc1f0c4e7f3bc"))
                                .char_limit(8192),
                        );
                        if self.question_kind > 0 {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.b317009e109be189"),
                            );
                            crate::ui_widgets::pasteable_multiline(
                                ui,
                                egui::TextEdit::multiline(&mut self.answers)
                                    .desired_rows(3)
                                    .char_limit(8192),
                            );
                        }
                    }
                    Some(SelectionOperation::Image) => {
                        if let Some(controls) = self.image_controls.clone() {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(crate::i18n::text("msg.737f7561bd7f352d"));
                                let _response = ui.add(
                                    egui::DragValue::new(&mut self.count)
                                        .range(1..=controls.max_count.min(4).max(1)),
                                );
                                
                            });
                            if self.image_size_supported {
                                ui.label(crate::i18n::text("msg.c48e1e62f1d65ed5"));
                                if !controls.sizes.is_empty() {
                                    let width = ui.available_width().max(1.);
                                    let _response =
                                        egui::ComboBox::from_id_salt("ai-image-size-presets")
                                            .width(width)
                                            .truncate()
                                            .selected_text(if self.size.is_empty() {
                                                if controls.size_required {
                                                    crate::i18n::text("msg.7f8941f7ab5b25b6")
                                                } else {
                                                    crate::i18n::text("msg.68815d0514da49e0")
                                                }
                                            } else {
                                                &self.size
                                            })
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(
                                                    &mut self.size,
                                                    String::new(),
                                                    if controls.size_required {
                                                        crate::i18n::text("msg.d77dfdcd175bc81e")
                                                    } else {
                                                        crate::i18n::text("msg.68815d0514da49e0")
                                                    },
                                                );
                                                for size in &controls.sizes {
                                                    ui.selectable_value(
                                                        &mut self.size,
                                                        size.clone(),
                                                        size,
                                                    );
                                                }
                                            });
                                    
                                }
                                let _response = crate::ui_widgets::pasteable_singleline_with_id(
                                    ui,
                                    ui.next_auto_id(),
                                    egui::TextEdit::singleline(&mut self.size)
                                        .desired_width(ui.available_width().max(1.))
                                        .hint_text(if controls.size_required {
                                            crate::i18n::text("msg.c20c3440c00844e2")
                                        } else {
                                            crate::i18n::text("msg.9d527bb926aa48e5")
                                        })
                                        .char_limit(32),
                                );
                                
                            }
                            ui.small(crate::i18n::text(&controls.size_hint));
                            if !controls.native_examples.is_empty() {
                                ui.label(crate::i18n::text("msg.81a0ebd557ccf733"));
                                let selected = controls
                                    .native_examples
                                    .iter()
                                    .find(|(value, _)| Some(*value) == self.native_example)
                                    .map(|(value, _)| native_example_label(*value))
                                    .unwrap_or_else(|| {
                                        crate::i18n::text("msg.dbc1c9703a1bb3c2").to_owned()
                                    });
                                egui::ComboBox::from_id_salt("ai-native-image-example")
                                    .width(ui.available_width())
                                    .selected_text(selected)
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut self.native_example,
                                            None,
                                            crate::i18n::text("msg.d77dfdcd175bc81e"),
                                        );
                                        for (value, _) in &controls.native_examples {
                                            ui.selectable_value(
                                                &mut self.native_example,
                                                Some(*value),
                                                native_example_label(*value),
                                            );
                                        }
                                    });
                            }
                        }
                        let limit = self.attachment_limit();
                        let supported = limit > 0;
                        crate::ui_widgets::right_actions(ui, |ui| {
                            let _response = ui
                                .add_enabled(
                                    supported,
                                    egui::Button::new(crate::i18n::text("msg.7bbc634824acfa9a")),
                                )
                                .on_hover_text(crate::tr_format!(
                                    "msg.7dbea0438d8373d6",
                                    limit = limit
                                ));
                            attach = _response.clicked();
                            
                            let _response = ui.add_enabled(
                                !self.attachments.is_empty(),
                                egui::Button::new(crate::i18n::text("msg.73a2a134fe09b0fe")),
                            );
                            
                            if _response.clicked() {
                                self.attachments.clear();
                            }
                        });
                        if !supported {
                            ui.weak(crate::i18n::text("msg.8c9f3e4c5d6c5c79"));
                        }
                        for (index, image) in self.attachments.iter().enumerate() {
                            ui.label(crate::tr_format!(
                                "msg.0d7d4df51fe9209f",
                                index + 1,
                                image.mime(),
                                image.width(),
                                image.height(),
                                image.bytes().len()
                            ));
                        }
                    }
                    _ => {}
                }
                crate::ui_widgets::right_actions(ui, |ui| {
                    let _response = crate::ui_widgets::primary_enabled(
                        ui,
                        crate::i18n::text("msg.aa54c40de12aecb7"),
                        self.input_ready(),
                    );
                    request = _response.clicked();
                    
                });
            });
            if self.job.is_some() {
                ui.horizontal_wrapped(|ui| {
                    ui.spinner();
                    ui.label(crate::i18n::text("msg.1da5c5dca462ac31"));
                    cancel = ui
                        .button(crate::i18n::text("msg.7c47f7292ba4f2ae"))
                        .clicked();
                });
            }
            let ui = &mut panes[columns - 1];
            if columns == 1 {
                ui.separator();
            }
            let _response = ui.heading(crate::i18n::text("msg.4997a5143d9fa486"));
            
            if self.decisions.is_empty()
                && self.images.is_empty()
                && self.remote_images.is_empty()
                && self.pending_jobs.is_empty()
            {
                ui.weak(crate::i18n::text("msg.714e969aff676bb9"));
            }
            for (name, value) in &self.decisions {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(name);
                    ui.add(egui::Label::new(value).selectable(true));
                });
            }
            for (index, image) in self.images.iter().enumerate() {
                let _response = ui.add(
                    egui::Image::new(&image.texture)
                        .max_size(egui::vec2(ui.available_width(), 380.)),
                );
                
                if image.mime == "image/svg+xml" {
                    let _response = ui.small(crate::i18n::text("msg.d36d1411f399a6e5"));
                    
                }
                if let Some(warning) = image.warning {
                    ui.weak(warning);
                }
                crate::ui_widgets::right_actions(ui, |ui| {
                    if crate::ui_widgets::save_button(
                        ui,
                        crate::i18n::text("msg.7e2459122ab69adc"),
                        !busy && self.save.is_none(),
                    ) {
                        saving = Some(index);
                    }
                    if ui
                        .add_enabled(
                            !busy && self.save.is_none(),
                            egui::Button::new(crate::i18n::text("msg.d53724c3104e92d3")),
                        )
                        .clicked()
                    {
                        remove_preview = Some(index);
                    }
                });
            }
            for url in &self.remote_images {
                ui.horizontal_wrapped(|ui| {
                    ui.label(crate::tr_format!(
                        "msg.c081ef922cd8c866",
                        url.origin().ascii_serialization()
                    ));
                    if ui
                        .button(crate::i18n::text("msg.72a7549bb18f19ed"))
                        .clicked()
                    {
                        crate::ui_widgets::copy_text_with_toast(ui.ctx(), url.as_str().into());
                    }
                    let direct = crate::network_proxy::ai_direct_route_available().unwrap_or(false);
                    let valid_destination =
                        crate::ai_transport::canonical_artifact_destination(url).is_ok();
                    if ui
                        .add_enabled(
                            !busy && direct && valid_destination && self.images.len() < 4,
                            egui::Button::new(crate::i18n::text("msg.3fdc70623cd9cd9f")),
                        )
                        .on_hover_text(if !valid_destination {
                            crate::i18n::text("msg.36b7d0a490b56097")
                        } else if direct {
                            crate::i18n::text("msg.df9d6823b6a9560b")
                        } else {
                            crate::i18n::text("msg.2be8074abd1b2a15")
                        })
                        .clicked()
                    {
                        download = Some(url.clone());
                    }
                });
            }
            for (index, job) in self.pending_jobs.iter().enumerate() {
                ui.group(|ui| {
                    ui.label(crate::tr_format!(
                        "msg.767da23aa010345a",
                        job.profile().name,
                        job.receipt().model_id
                    ));
                    crate::ui_widgets::copyable_monospace(ui, &job.receipt().request_id);
                    ui.small(crate::i18n::text("msg.44996bbb37ece6aa"));
                    crate::ui_widgets::right_actions(ui, |ui| {
                        if ui
                            .add_enabled(
                                !busy,
                                egui::Button::new(crate::i18n::text("msg.d76d14f4b84b1efc")),
                            )
                            .clicked()
                        {
                            poll = Some(index);
                        }
                        if ui
                            .add_enabled(
                                !busy,
                                egui::Button::new(crate::i18n::text("msg.328e7466826e341f")),
                            )
                            .clicked()
                        {
                            forget_job = Some(index);
                        }
                    });
                });
            }
        });

        
        OperationUiActions {
            request,
            cancel,
            attach,
            saving,
            download,
            poll,
            forget_job,
            remove_preview,
        }
    }
    pub fn show_with_broker(
        &mut self,
        ctx: &egui::Context,
        known_values: &[&str],
        mut broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        use std::sync::atomic::Ordering;
        if self
            .file_owner
            .is_some_and(|owner| !crate::ui_dialogs::owner_identity_live(ctx, owner))
        {
            if let Some(cancel) = self.file_cancel.take() {
                cancel.store(true, Ordering::Release);
            }
            self.file_owner = None;
            self.attachment_load = None;
            self.save = None;
        }
        let taken = self
            .picker
            .as_ref()
            .and_then(|pending| pending.ticket.try_take())
            .and_then(|reply| self.picker.take().map(|pending| (pending, reply)));
        if let Some((pending, reply)) = taken {
            {
                let current = self
                    .selection
                    .as_ref()
                    .and_then(|selection| selection.model_route_binding().ok());
                if self.visible
                    && pending.generation == self.picker_generation
                    && current.as_deref() == Some(pending.binding.as_str())
                    && crate::ui_dialogs::owner_identity_live(ctx, pending.owner)
                {
                    match reply {
                        crate::file_picker_broker::Reply::Cancelled => {}
                        crate::file_picker_broker::Reply::Failed(error) => {
                            self.error = OperationError::Picker(error.to_string())
                        }
                        crate::file_picker_broker::Reply::Selected(selection) => {
                            let confirmed = selection.overwrite_confirmed;
                            let paths = selection.paths;
                            let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
                            let worker_cancel = cancel.clone();
                            let repaint = ctx.clone();
                            self.file_owner = Some(pending.owner);
                            self.file_cancel = Some(cancel);
                            match pending.action {
                                PickerAction::Attach { limit } => {
                                    let (send, receive) = mpsc::sync_channel(1);
                                    self.attachment_load = Some(receive);
                                    std::thread::spawn(move || {
                                        let result = load_attachments(paths, limit, &worker_cancel);
                                        let _ = send.send(result);
                                        repaint.request_repaint();
                                    });
                                }
                                PickerAction::Save { bytes } => {
                                    let (send, receive) = mpsc::sync_channel(1);
                                    self.save = Some(receive);
                                    std::thread::spawn(move || {
                                        let result = (|| -> Result<()> {
                                            let Some(path) = paths.into_iter().next() else {
                                                return Ok(());
                                            };
                                            if worker_cancel.load(Ordering::Acquire) {
                                                return Ok(());
                                            }
                                            if confirmed {
                                                crate::export_file::write(&path, &bytes)?;
                                            } else {
                                                use std::io::Write;
                                                let mut file = tempfile::NamedTempFile::new_in(
                                                    path.parent().unwrap_or_else(|| {
                                                        std::path::Path::new(".")
                                                    }),
                                                )?;
                                                file.write_all(&bytes)?;
                                                file.as_file().sync_all()?;
                                                if worker_cancel.load(Ordering::Acquire) {
                                                    return Ok(());
                                                }
                                                file.persist_noclobber(&path)
                                                    .map_err(|error| error.error)?;
                                                crate::export_file::success();
                                            }
                                            Ok(())
                                        })();
                                        let _ =
                                            send.send(result.map_err(|error| error.to_string()));
                                        repaint.request_repaint();
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(receiver) = &self.preparing {
            match receiver.try_recv() {
                Ok(result) => {
                    self.preparing = None;
                    match result {
                        Ok(preview) => self.approval = Some(preview),
                        Err(error) => {
                            self.error = error;
                            self.pending_consent = false;
                        }
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.preparing = None;
                    self.pending_consent = false;
                    self.error = OperationError::Localized("msg.f6685bca9847e576");
                }
                _ => {}
            }
        }
        if let Some(receiver) = &self.attachment_load {
            match receiver.try_recv() {
                Ok(result) => {
                    self.attachment_load = None;
                    match result {
                        Ok(Some(images)) => self.attachments = images,
                        Ok(None) => {}
                        Err(error) => self.error = error,
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.attachment_load = None;
                    self.error = OperationError::Localized("msg.95caac8985346aac");
                }
                _ => {}
            }
        }
        if let Some(receiver) = &self.loading {
            match receiver.try_recv() {
                Ok(result) => {
                    self.loading = None;
                    match result {
                        Ok(selection) => self.install_selection(selection),
                        Err(e) => self.error = OperationError::External(e),
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.loading = None;
                    self.error = OperationError::Localized("msg.26b7214d23221fd8")
                }
                _ => {}
            }
        }
        if let Some(receiver) = &self.job {
            match receiver.try_recv() {
                Ok(result) => {
                    self.job = None;
                    match result {
                        Ok(Outcome::ImageJob(job)) => {
                            if self.pending_jobs.len() < 4 {
                                self.pending_jobs.push(Arc::new(job));
                            } else {
                                self.error = OperationError::Localized("msg.57327c357d72b1ea");
                            }
                        }
                        Ok(Outcome::Decisions(values)) => self.decisions = values,
                        Ok(Outcome::Images(images)) => {
                            if let Some(active) = self.active_poll.take() {
                                self.pending_jobs.retain(|job| !Arc::ptr_eq(job, &active));
                            }
                            for (index, image) in images.into_iter().enumerate() {
                                match image {
                                    Preview::Inline {
                                        mime,
                                        bytes,
                                        pixels,
                                        warning,
                                    } => {
                                        let texture = ctx.load_texture(
                                            format!("ai-operation-image-{index}"),
                                            pixels,
                                            Default::default(),
                                        );
                                        self.images.push(DisplayImage {
                                            mime,
                                            bytes,
                                            texture,
                                            warning,
                                        });
                                    }
                                    Preview::Remote(url) => self.remote_images.push(url),
                                }
                            }
                        }
                        Err(e) => {
                            self.active_poll = None;
                            self.error = e;
                        }
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.job = None;
                    self.error = OperationError::Localized("msg.ac6138440bedda41")
                }
                _ => {}
            }
        }
        if let Some(receiver) = &self.save {
            match receiver.try_recv() {
                Ok(result) => {
                    self.save = None;
                    self.error = result
                        .err()
                        .map(OperationError::External)
                        .unwrap_or_default();
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.save = None;
                    self.error = OperationError::Localized("msg.ac6138440bedda41");
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if !self.visible {
            return;
        }
        let mut open = true;
        let mut request = false;
        let mut cancel = false;
        let mut saving = None;
        let mut attach = false;
        let mut download = None;
        let mut poll = None;
        let mut forget_job = None;
        let mut remove_preview = None;
        let mut owner = ctx.viewport_id();
        crate::ui_dialogs::Window::new("msg.4a8b7e14a89d79f4")
            .id(egui::Id::unique("ai-independent-operation"))
            .open(&mut open)
            .default_size([960., 540.])
            .show(ctx, |ui| {
                owner = ui.ctx().viewport_id();
                let actions = self.render_operation_body(ui);
                request = actions.request;
                cancel = actions.cancel;
                attach = actions.attach;
                saving = actions.saving;
                download = actions.download;
                poll = actions.poll;
                forget_job = actions.forget_job;
                remove_preview = actions.remove_preview;
            });
        if !open {
            self.visible = false;
            self.reset();
            return;
        }
        if cancel {
            self.authority.set_enabled(false);
            self.job = None;
            self.active_poll = None;
            self.error = OperationError::Localized("msg.6f3eedeec3fb9b59");
        }
        if request {
            if let Err(error) = self.prepare_preview(known_values) {
                self.error = OperationError::Dynamic(error);
            }
        }
        if let Some(url) = download {
            self.download_pending = Some(url);
            self.download_accepted = false;
        }
        if poll.is_none() {
            if let Some(index) = forget_job {
                self.pending_jobs.remove(index);
            }
        }
        if let Some(index) = poll {
            if let Some(job) = self.pending_jobs.get(index) {
                match ai_runtime::prepare_image_poll(job) {
                    Ok(preview) => {
                        self.poll_preview = Some(preview);
                        self.poll_consent = Some(index);
                        self.poll_accepted = false;
                    }
                    Err(error) => self.error = OperationError::Dynamic(error),
                }
            }
        }
        if attach {
            let limit = self.attachment_limit();
            self.start_picker(
                ctx,
                owner,
                broker.as_deref_mut(),
                PickerAction::Attach { limit },
                None,
            );
        }
        if let Some(index) = saving {
            let bytes = self.images[index].bytes.clone();
            let mime = self.images[index].mime.clone();
            let extension = if mime == "image/svg+xml" {
                "svg"
            } else if mime == "image/jpeg" {
                "jpg"
            } else if mime == "image/webp" {
                "webp"
            } else {
                "png"
            };
            self.start_picker(
                ctx,
                owner,
                broker.as_deref_mut(),
                PickerAction::Save { bytes },
                Some(extension),
            );
        } else if let Some(index) = remove_preview {
            self.images.remove(index);
        }
        if self.pending_consent {
            let mut consent_open = true;
            let mut allow = false;
            let mut refuse = false;
            crate::ui_dialogs::Window::new("msg.c4ad0e9cb742f7eb")
                .id(egui::Id::unique("ai-independent-operation-consent"))
                .owner(owner)
                .open(&mut consent_open)
                .modal(true)
                .show(ctx, |ui| {
                    if let Some(preview) = &self.approval {
                        ui.label(crate::tr_format!(
                            "msg.7e75310cf3c9c0bd",
                            preview.selection.profile.name,
                            preview.selection.profile.provider_id
                        ));
                        ui.label(crate::tr_format!("msg.afde7d5e5e5c98e7", preview.url));
                    }
                    if self.preparing.is_some() {
                        ui.spinner();
                        ui.label(crate::i18n::text("msg.73399accb42fd545"));
                    }
                    ui.label(crate::tr_format!(
                        "msg.8f553335214835c8",
                        crate::network_proxy::ai_route_label()
                    ));
                    if let Some(notice) = self.selection.as_ref().and_then(|selection| {
                        crate::ai_connection_ui::provider_processing_notice(
                            &selection.profile.provider_id,
                        )
                    }) {
                        ui.label(notice);
                    }
                    ui.small(crate::i18n::text("msg.3a24d639528f99ff"));
                    if self
                        .selection
                        .as_ref()
                        .is_some_and(|selection| selection.operation == SelectionOperation::Image)
                    {
                        ui.small(crate::i18n::text("msg.566e947bf84b7594"));
                    }
                    if !self.attachments.is_empty() {
                        ui.label(crate::i18n::text("msg.02f899c701387e1c"));
                    }
                    if let Some(example) = self.native_example {
                        if let Some(label) = self.image_controls.as_ref().and_then(|controls| {
                            controls
                                .native_examples
                                .iter()
                                .find(|(value, _)| *value == example)
                                .map(|(value, _)| native_example_label(*value))
                        }) {
                            ui.label(crate::tr_format!("msg.be19db62f3c5c6f6", label = label));
                        }
                    }
                    for (index, image) in self.attachments.iter().enumerate() {
                        ui.label(crate::tr_format!(
                            "msg.bb692868d99098fb",
                            index + 1,
                            image.mime(),
                            image.width(),
                            image.height(),
                            image.bytes().len()
                        ));
                        ui.horizontal_wrapped(|ui| {
                            ui.small("SHA-256:");
                            crate::ui_widgets::copyable_monospace(ui, image.digest_sha256());
                        });
                    }
                    ui.checkbox(
                        &mut self.accepted,
                        crate::i18n::text("msg.4bbf7b21de3ea46f"),
                    );
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        refuse = ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked();
                        allow = crate::ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text("msg.ceb68a9287da00d8"),
                            self.accepted && self.approval.is_some(),
                        )
                        .clicked();
                    });
                });
            if allow {
                self.pending_consent = false;
                if let Err(e) = self.start(known_values) {
                    self.error = OperationError::Dynamic(e);
                }
            } else if refuse || !consent_open {
                self.pending_consent = false;
                self.accepted = false;
                self.preparing = None;
                self.approval = None;
            }
        }
        if let Some(index) = self.poll_consent {
            let mut open = true;
            let mut allow = false;
            let mut refuse = false;
            crate::ui_dialogs::Window::new("msg.03c7de70780904ad")
                .id(egui::Id::unique("ai-image-job-poll-consent"))
                .owner(owner)
                .open(&mut open)
                .modal(true)
                .show(ctx, |ui| {
                    if let Some(job) = self.pending_jobs.get(index) {
                        ui.label(format!(
                            "{} · {}",
                            job.profile().name,
                            job.receipt().model_id
                        ));
                        crate::ui_widgets::copyable_monospace(ui, &job.receipt().request_id);
                    }
                    if let Some(preview) = &self.poll_preview {
                        for (position, url) in preview.urls.iter().enumerate() {
                            if position == 0 || url != &preview.urls[0] {
                                ui.label(url.as_str());
                            }
                        }
                    }
                    ui.label(crate::i18n::text("msg.18c9bed6dd03b201"));
                    ui.checkbox(
                        &mut self.poll_accepted,
                        crate::i18n::text("msg.e2dea9a0d50ac979"),
                    );
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        refuse = ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked();
                        allow = crate::ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text("msg.6d3b784a8c7b20d2"),
                            self.poll_accepted && self.poll_preview.is_some(),
                        )
                        .clicked();
                    });
                });
            if allow {
                self.poll_consent = None;
                self.poll_accepted = false;
                if let Err(error) = self.start_poll(index) {
                    self.error = OperationError::Dynamic(error);
                }
            } else if refuse || !open {
                self.poll_consent = None;
                self.poll_preview = None;
                self.poll_accepted = false;
            }
        }
        if let Some(url) = self.download_pending.clone() {
            let mut open = true;
            let mut allow = false;
            let mut cancel = false;
            crate::ui_dialogs::Window::new("msg.0871dfddac4ad273")
                .id(egui::Id::unique("ai-image-download-consent"))
                .owner(owner)
                .open(&mut open)
                .modal(true)
                .show(ctx, |ui| {
                    ui.label(crate::tr_format!(
                        "msg.afde7d5e5e5c98e7",
                        url.origin().ascii_serialization()
                    ));
                    ui.label(crate::tr_format!(
                        "msg.5125db27845fad8e",
                        url.path().chars().take(512).collect::<String>()
                    ));
                    if url.query().is_some() {
                        ui.small(crate::i18n::text("msg.c5911dfd6d793122"));
                    }
                    ui.label(crate::i18n::text("msg.396a0e3a8dabc367"));
                    ui.checkbox(
                        &mut self.download_accepted,
                        crate::i18n::text("msg.a1539da3fa9a5f95"),
                    );
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        cancel = ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked();

                        allow = crate::ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text("msg.9053d64435f1e2f9"),
                            self.download_accepted,
                        )
                        .clicked();
                    });
                });
            if allow {
                self.download_pending = None;
                self.download_accepted = false;
                if let Err(error) = self.start_download(url) {
                    self.error = OperationError::Dynamic(error);
                }
            } else if cancel || !open {
                self.download_pending = None;
                self.download_accepted = false;
            }
        }
        if self.job.is_some()
            || self.preparing.is_some()
            || self.loading.is_some()
            || self.save.is_some()
            || self.attachment_load.is_some()
            || self.picker.is_some()
        {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn start_picker(
        &mut self,
        ctx: &egui::Context,
        viewport: egui::ViewportId,
        broker: Option<&mut crate::file_picker_broker::Broker>,
        action: PickerAction,
        extension: Option<&str>,
    ) {
        if self.picker.is_some() || self.save.is_some() || self.attachment_load.is_some() {
            return;
        }
        let binding = self
            .selection
            .as_ref()
            .and_then(|selection| selection.model_route_binding().ok());
        if let (Some(owner), Some(broker), Some(binding)) = (
            crate::ui_dialogs::owner_identity(ctx, viewport),
            broker,
            binding,
        ) {
            broker.activate_owner(owner);
            let attach = matches!(&action, PickerAction::Attach { .. });
            let request = crate::file_picker::Request {
                id: egui::Id::unique("ai-operation-file-picker"),
                owner: viewport,
                title: None,
                mode: if attach {
                    crate::file_picker::Mode::OpenFiles
                } else {
                    crate::file_picker::Mode::SaveFile
                },
                directory: directories::BaseDirs::new()
                    .map(|dirs| dirs.home_dir().to_path_buf())
                    .unwrap_or_default(),
                suggested_name: extension
                    .map(|ext| format!("image.{ext}").into())
                    .unwrap_or_default(),
                filters: if attach {
                    vec![crate::file_picker::Filter {
                        label: "msg.0a6258a5f30f27c8",
                        extensions: ["png", "jpg", "jpeg", "webp"]
                            .into_iter()
                            .map(Into::into)
                            .collect(),
                    }]
                } else {
                    Vec::new()
                },
            };
            match broker.client().submit(request, owner) {
                Ok(ticket) => {
                    self.picker = Some(PendingPicker {
                        ticket,
                        owner,
                        generation: self.picker_generation,
                        binding,
                        action,
                    })
                }
                Err(_) => self.error = OperationError::Localized("msg.cc993a7d4be5ccd4"),
            }
        } else {
            self.error = OperationError::Localized("msg.cc993a7d4be5ccd4");
        }
    }
}
fn load_attachments(
    paths: Vec<std::path::PathBuf>,
    limit: usize,
    cancel: &std::sync::atomic::AtomicBool,
) -> std::result::Result<Option<Vec<crate::ai_protocols::ImageAttachment>>, OperationError> {
    use crate::ai_protocols::{
        ImageAttachment, MAX_IMAGE_ATTACHMENTS, MAX_IMAGE_ATTACHMENTS_BYTES,
        MAX_IMAGE_ATTACHMENT_BYTES,
    };
    use std::io::Read;
    if paths.is_empty() || limit == 0 || paths.len() > limit.min(MAX_IMAGE_ATTACHMENTS) {
        return Err(OperationError::Localized("msg.1dd714d3ec04475a"));
    }
    let mut images = Vec::new();
    let mut total = 0usize;
    for path in paths {
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return Ok(None);
        }
        let mut bytes = Zeroizing::new(Vec::new());
        std::fs::File::open(path)
            .map_err(|_| OperationError::Localized("msg.653799f1f82a5e47"))?
            .take(MAX_IMAGE_ATTACHMENT_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| OperationError::Localized("msg.a85f3e1510d57a95"))?;
        total = total
            .checked_add(bytes.len())
            .ok_or(OperationError::Localized("msg.abef5a3f2adf8cd7"))?;
        if total > MAX_IMAGE_ATTACHMENTS_BYTES {
            return Err(OperationError::Localized("msg.cfea15e4a6db52fe"));
        }
        let (_, _, mime) = crate::ai_protocols::validate_image_bytes(
            "image/auto",
            &bytes,
            MAX_IMAGE_ATTACHMENT_BYTES,
        )
        .map_err(OperationError::Dynamic)?;
        images.push(
            ImageAttachment::from_bytes(mime, std::mem::take(&mut *bytes))
                .map_err(OperationError::Dynamic)?,
        );
    }
    Ok(Some(images))
}



fn render_response(response: crate::ai_protocols::DecodedResponse) -> Result<Outcome> {
    render_response_with_budget(response, 0)
}
fn render_response_with_budget(
    response: crate::ai_protocols::DecodedResponse,
    existing_pixels: usize,
) -> Result<Outcome> {
    use crate::ai_protocols::{ChoiceValue, DecisionAnswer, DecodedResponse, GeneratedImage};
    match response {
        DecodedResponse::ImageJob(_) => {
            bail!(crate::i18n::text("msg.83a7873d87771303"))
        }
        DecodedResponse::Chat(_) => bail!(crate::i18n::text("msg.b0a8b3e96fd7d48e")),
        DecodedResponse::Decision(result) => Ok(Outcome::Decisions(
            result
                .answers
                .into_iter()
                .map(|(name, answer)| {
                    let text = match answer {
                        DecisionAnswer::Predicate { probability } => {
                            crate::tr_format!("msg.3e9d2285f9699904", probability * 100.)
                        }
                        DecisionAnswer::Choice {
                            choice, confidence, ..
                        } => crate::tr_format!(
                            "msg.8c73e6a5f5fcfd8d",
                            match choice {
                                ChoiceValue::String(s) => s,
                                ChoiceValue::Bool(v) => v.to_string(),
                            },
                            confidence * 100.
                        ),
                        DecisionAnswer::Score {
                            score, confidence, ..
                        } => crate::tr_format!(
                            "msg.6233d9ab3aff7403",
                            confidence * 100.,
                            score = score
                        ),
                        DecisionAnswer::Refusal => crate::i18n::text("msg.7161b716728092cd").into(),
                    };
                    (name, text)
                })
                .collect(),
        )),
        DecodedResponse::Images(images) => {
            ensure!(images.len() <= 4, crate::i18n::text("msg.3a00b073f87a1e94"));
            let mut total = existing_pixels;
            let mut result = Vec::new();
            for image in images {
                match image {
                    GeneratedImage::Remote { url } => result.push(Preview::Remote(url)),
                    GeneratedImage::Svg {
                        svg,
                        preview_png,
                        preview_warning,
                    } => {
                        let pixels = decode_preview(&preview_png, &mut total)?;
                        result.push(Preview::Inline {
                            mime: "image/svg+xml".into(),
                            bytes: svg,
                            pixels,
                            warning: preview_warning,
                        });
                    }
                    GeneratedImage::Inline { mime, bytes } => {
                        let pixels = decode_preview(&bytes, &mut total)?;
                        result.push(Preview::Inline {
                            mime,
                            bytes,
                            pixels,
                            warning: None,
                        });
                    }
                }
            }
            Ok(Outcome::Images(result))
        }
    }
}
fn decode_preview(bytes: &[u8], total: &mut usize) -> Result<egui::ColorImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode()?.into_rgba8();
    *total = total.saturating_add(image.as_raw().len());
    ensure!(
        *total <= 64 * 1024 * 1024,
        crate::i18n::text("msg.b26060dc02234b0c")
    );
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    ))
}


