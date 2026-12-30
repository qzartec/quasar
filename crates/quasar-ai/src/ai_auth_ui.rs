use crate::{
    ai_auth::{self, OAuthClient},
    ai_cloud_auth::{self, CloudIdentity},
    ai_connections::{ConnectionProfile, ConnectionStore},
    ai_credentials::{self, CredentialBinding, CredentialKind, Persistence},
    ai_integrations::discovery::{self, DiscoveredModel, DiscoveryKind},
    ai_registry::AuthMethod,
    ai_transport::{self, Consent, HttpRequest, LeaseAuthority, Operation, RequestLease},
};
#[cfg(any(test, feature = "test-support"))]
use crate::ai_registry::Protocol;
use anyhow::{bail, ensure, Context, Result};
use eframe::egui;
use reqwest::header::{HeaderMap, HeaderValue};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use url::Url;
use zeroize::{Zeroize, Zeroizing};

pub enum Event {
    CredentialsReady {
        profile: ConnectionProfile,
        secrets: Vec<MemorySecret>,
    },
    CredentialsChanged {
        profile: ConnectionProfile,
        removed: Vec<String>,
    },
    #[cfg_attr(not(test), allow(dead_code))]
    SecretReady {
        profile: ConnectionProfile,
        binding: CredentialBinding,
        credential_id: String,
        kind: CredentialKind,
        generation: u64,
        secret: Zeroizing<String>,
        #[cfg_attr(not(test), allow(dead_code))]
        access: bool,
    },
    ModelsDiscovered {
        profile_id: String,
        revision: u64,
        account_scope: String,
        credential_generation: u64,
        access_generation: u64,
        models: Vec<DiscoveredModel>,
    },
}
#[cfg_attr(not(test), allow(dead_code))]
pub struct MemorySecret {
    pub credential_id: String,
    pub binding: CredentialBinding,
    pub kind: CredentialKind,
    pub generation: u64,
    pub secret: Zeroizing<String>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub access: bool,
}
#[derive(Clone)]
struct MemoryCredential {
    binding: CredentialBinding,
    kind: CredentialKind,
    generation: u64,
    secret: Zeroizing<String>,
}
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Credentials,
    Authenticate,
    Discover,
}
#[derive(Clone)]
struct OAuthDraft {
    client: String,
    issuer: String,
    authorize: String,
    token: String,
    device: String,
    scope: String,
    approved: bool,
}
impl OAuthDraft {
    fn from_profile(profile: &ConnectionProfile) -> Self {
        let get = |key: &str| {
            profile
                .public_settings
                .get(key)
                .cloned()
                .unwrap_or_default()
        };
        let origin = Url::parse(&profile.endpoint)
            .map(|u| u.origin().ascii_serialization())
            .unwrap_or_default();
        let (issuer, authorize, token, device, scope) = match profile.provider_id.as_str() {
            "digitalocean" => (
                "https://cloud.digitalocean.com".into(),
                "https://cloud.digitalocean.com/v1/oauth/authorize".into(),
                "https://cloud.digitalocean.com/v1/oauth/token".into(),
                String::new(),
                "genai:read inference:query".into(),
            ),
            "poe" => (
                "https://poe.com".into(),
                "https://poe.com/oauth/authorize".into(),
                "https://api.poe.com/token".into(),
                String::new(),
                "apikey:create".into(),
            ),
            "github-copilot" => {
                let host = profile
                    .public_settings
                    .get("instance")
                    .cloned()
                    .unwrap_or_else(|| "https://github.com".into());
                (
                    host.clone(),
                    format!("{}/login/oauth/authorize", host.trim_end_matches('/')),
                    format!("{}/login/oauth/access_token", host.trim_end_matches('/')),
                    format!("{}/login/device/code", host.trim_end_matches('/')),
                    "read:user".into(),
                )
            }
            "gitlab" => {
                let issuer = profile
                    .public_settings
                    .get("instance")
                    .cloned()
                    .unwrap_or_else(|| "https://gitlab.com".into());
                (
                    issuer.clone(),
                    format!("{}/oauth/authorize", issuer.trim_end_matches('/')),
                    format!("{}/oauth/token", issuer.trim_end_matches('/')),
                    String::new(),
                    "api".into(),
                )
            }
            "snowflake-cortex" => (
                origin.clone(),
                format!("{origin}/oauth/authorize"),
                format!("{origin}/oauth/token-request"),
                String::new(),
                profile
                    .public_settings
                    .get("role")
                    .map(|role| format!("session:role:{role} refresh_token"))
                    .unwrap_or_else(|| "refresh_token".into()),
            ),
            _ => (
                get("issuer"),
                get("oauth_authorize_url"),
                get("oauth_token_url"),
                get("oauth_device_url"),
                get("oauth_scope"),
            ),
        };
        Self {
            client: if get("client_id").is_empty() && profile.provider_id == "snowflake-cortex" {
                "LOCAL_APPLICATION".into()
            } else {
                get("client_id")
            },
            issuer: if get("issuer").is_empty() {
                issuer
            } else {
                get("issuer")
            },
            authorize: if get("oauth_authorize_url").is_empty() {
                authorize
            } else {
                get("oauth_authorize_url")
            },
            token: if get("oauth_token_url").is_empty() {
                token
            } else {
                get("oauth_token_url")
            },
            device: if get("oauth_device_url").is_empty() {
                device
            } else {
                get("oauth_device_url")
            },
            scope: if get("oauth_scope").is_empty() {
                scope
            } else {
                get("oauth_scope")
            },
            approved: get("auth_client_approved") == "true",
        }
    }
    fn apply(&self, profile: &mut ConnectionProfile) -> Result<OAuthClient> {
        ensure!(self.approved, crate::i18n::text("msg.0444b07bf3f9fd56"));
        let parse = |s: &str| {
            Url::parse(s).map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.f78159b203c809a8")))
        };
        let client = OAuthClient {
            client_id: self.client.clone(),
            issuer: parse(&self.issuer)?,
            authorize: parse(&self.authorize)?,
            token: parse(&self.token)?,
            scope: self.scope.clone(),
        };
        client.validate()?;
        if profile.provider_id == "digitalocean" {
            validate_do_draft(self)?;
        }
        if profile.provider_id == "gitlab" {
            let expected = Url::parse(
                profile
                    .public_settings
                    .get("instance")
                    .context(crate::i18n::text("msg.0afb34e4ece59410"))?,
            )?;
            ensure!(
                client.issuer.origin() == expected.origin()
                    && client.authorize.path() == "/oauth/authorize"
                    && client.token.path() == "/oauth/token",
                crate::i18n::text("msg.7cff33fcf9bec4d6")
            );
        }
        if profile.provider_id == "snowflake-cortex" {
            ensure!(
                client
                    .issuer
                    .host_str()
                    .is_some_and(|host| host.ends_with(".snowflakecomputing.com"))
                    && client.authorize.path() == "/oauth/authorize"
                    && client.token.path() == "/oauth/token-request",
                crate::i18n::text("msg.afaf41129765e25c")
            );
        }
        for (key, value) in [
            ("client_id", &self.client),
            ("issuer", &self.issuer),
            ("oauth_authorize_url", &self.authorize),
            ("oauth_token_url", &self.token),
            ("oauth_device_url", &self.device),
            ("oauth_scope", &self.scope),
        ] {
            if !value.is_empty() {
                profile.public_settings.insert(key.into(), value.clone());
            }
        }
        profile
            .public_settings
            .insert("auth_client_approved".into(), "true".into());
        profile.validate()?;
        Ok(client)
    }
}
struct Approval {
    operation: Operation,
    destinations: Vec<String>,
}
struct Prepared {
    profile: ConnectionProfile,
    expected_revision: u64,
    source_generation: u64,
    access_generation: u64,
    account_scope: String,
    task: Task,
    approvals: Vec<Approval>,
    persist: bool,
    memory_ids: std::collections::BTreeSet<String>,
}
enum Task {
    CopilotIdentity {
        request: HttpRequest,
        payload: Zeroizing<String>,
        expires_at: u64,
    },
    AwsAssumeRole {
        region: String,
        role: String,
        session_name: String,
        source: ai_cloud_auth::AwsSession,
    },
    GitLabDirect {
        request: HttpRequest,
        source: MemoryCredential,
        gateway: String,
        root: String,
    },
    DigitalOceanRegister {
        scope: String,
    },
    Adc {
        source: Zeroizing<String>,
        project: String,
        token_url: Url,
        impersonation: Option<Url>,
        subject_file: Option<PathBuf>,
    },
    Refresh {
        client: OAuthClient,
        refresh: Zeroizing<String>,
        credential_id: String,
        expected_generation: u64,
        copilot_meta: Option<CopilotRefreshMetadata>,
    },
    OAuth {
        client: OAuthClient,
        device: Option<Url>,
        poe: bool,
        entitlement: Option<Url>,
        identity_url: Option<Url>,
        registration_source: Option<MemoryCredential>,
        registration_persisted: bool,
    },
    Cloud {
        request: ai_cloud_auth::CloudAuthRequest,
        impersonation: Option<Url>,
    },
    AwsSso {
        profile: ai_cloud_auth::AwsSsoProfile,
    },
    Discovery {
        request: HttpRequest,
        decoder: Decoder,
        credential: Option<MemoryCredential>,
    },
}
enum Decoder {
    GitLab,
    Generic(DiscoveryKind),
    Cloud(CloudDecode),
}
enum CloudDecode {
    BedrockModels,
    BedrockProfiles,
    Azure,
    Vertex,
    Databricks,
    Sap,
    Watsonx,
}
struct Saved {
    profile: ConnectionProfile,
    binding: CredentialBinding,
    id: String,
    kind: CredentialKind,
    generation: u64,
    secret: Option<Zeroizing<String>>,
    access: bool,
}
enum Completed {
    NeedsIdentity(Prepared),
    AwsProfiles(Vec<String>),
    ConnectionUpdated(ConnectionProfile),
    SelectedFile(Option<PathBuf>),
    AccountReview(AccountReview),
    Bundle {
        profile: ConnectionProfile,
        secrets: Vec<MemorySecret>,
    },
    Saved(Saved),
    RefreshNeedsSave(PendingRefreshSave),
    AdcNeedsSave(PendingAdcSave),
    AdcSourceSaved {
        profile: ConnectionProfile,
        secrets: Vec<MemorySecret>,
    },
    Deleted(ConnectionProfile, Vec<String>),
    Models {
        profile: ConnectionProfile,
        models: Vec<DiscoveredModel>,
        next_page: Option<Url>,
        page_url: Url,
        page_bytes: usize,
        account_scope: String,
        credential_generation: u64,
        access_generation: u64,
    },
    Imported(Zeroizing<String>),
}
struct AccountReview {
    expected_generations: Option<(u64, u64)>,
    memory_ids: std::collections::BTreeSet<String>,
    profile: ConnectionProfile,
    account: ai_auth::AuthAccount,
    payload: Zeroizing<String>,
    source: Option<MemoryCredential>,
    source_persisted: bool,
    persist: bool,
    expires_at: u64,
}
#[cfg_attr(not(test), allow(dead_code))]
enum Message {
    Prepared(Result<Prepared, String>),
    #[cfg_attr(not(test), allow(dead_code))]
    Progress(String),
    Browser(Url),
    Device { url: Url, code: String },
    Finished(Result<Completed, String>),
}
struct Job {
    receiver: mpsc::Receiver<Message>,
    cancel: Arc<AtomicBool>,
    leases: Vec<RequestLease>,
}

#[derive(Default)]
enum AuthFeedback {
    #[default]
    None,
    Localized(&'static str),
    External(String),
}
impl AuthFeedback {
    fn clear(&mut self) {
        *self = Self::None;
    }
    fn is_empty(&self) -> bool {
        self.display().is_empty()
    }
    fn display(&self) -> &str {
        match self {
            Self::None => "",
            Self::Localized(key) => crate::i18n::text(key),
            Self::External(message) => message,
        }
    }
}
impl From<String> for AuthFeedback {
    fn from(value: String) -> Self {
        Self::External(value)
    }
}
impl From<&str> for AuthFeedback {
    fn from(value: &str) -> Self {
        Self::External(value.to_owned())
    }
}

pub struct Manager {
    visible: bool,
    mode: Mode,
    profile: Option<ConnectionProfile>,
    secret: Zeroizing<String>,
    file: String,
    env_reference: String,
    aws_profiles: Vec<String>,
    aws_profile: String,
    persist: bool,
    oauth: Option<OAuthDraft>,
    job: Option<Job>,
    pending: Option<Prepared>,
    account_review: Option<AccountReview>,
    refresh_recovery: Option<PendingLocalSave>,
    delete_confirm: bool,
    error: AuthFeedback,
    message: AuthFeedback,
    browser: Option<Url>,
    device_code: String,
    learned: Vec<DiscoveredModel>,
    next_page: Option<Url>,
    learned_scope: Option<(String, u64, u64, u64)>,
    learned_bytes: usize,
    seen_pages: std::collections::BTreeSet<String>,
    events: VecDeque<Event>,
    memory: BTreeMap<String, MemoryCredential>,
    authority: LeaseAuthority,
    owner: egui::ViewportId,
    file_picker: Option<(
        crate::file_picker_broker::Ticket,
        crate::ui_dialogs::OwnerIdentity,
        String,
        u64,
        String,
    )>,
    file_picker_request: Option<egui::ViewportId>,
}
impl Default for Manager {
    fn default() -> Self {
        Self {
            visible: false,
            mode: Mode::Credentials,
            profile: None,
            secret: Zeroizing::new(String::new()),
            file: String::new(),
            env_reference: String::new(),
            aws_profiles: Vec::new(),
            aws_profile: String::new(),
            persist: false,
            oauth: None,
            job: None,
            pending: None,
            account_review: None,
            refresh_recovery: None,
            delete_confirm: false,
            error: AuthFeedback::default(),
            message: AuthFeedback::default(),
            browser: None,
            device_code: String::new(),
            learned: Vec::new(),
            next_page: None,
            learned_scope: None,
            learned_bytes: 0,
            seen_pages: Default::default(),
            events: VecDeque::new(),
            memory: BTreeMap::new(),
            authority: LeaseAuthority::default(),
            owner: egui::ViewportId::ROOT,
            file_picker: None,
            file_picker_request: None,
        }
    }
}
impl Drop for Manager {
    fn drop(&mut self) {
        self.reset();
    }
}
impl Manager {
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn qa_scene(&mut self, kind: u8) {
        let mut profile = ConnectionProfile {
            id: "qa-auth-connection".into(),
            provider_id: "digitalocean".into(),
            name: "Тестовое подключение · Local QA".into(),
            endpoint: "https://inference.do-ai.run/v1".into(),
            protocol: crate::ai_registry::Protocol::ChatCompletions,
            auth: AuthMethod::DigitalOceanOAuth,
            credential_id: None,
            access_credential_id: None,
            public_settings: BTreeMap::new(),
            revision: 1,
        };
        if kind == 5 {
            profile.provider_id = "amazon-bedrock".into();
            profile.name = "AWS · синтетический выбранный профиль".into();
            profile.endpoint = "https://bedrock-runtime.us-east-1.amazonaws.com".into();
            profile.protocol = Protocol::Converse;
            profile.auth = AuthMethod::AwsProfile;
            profile
                .public_settings
                .insert("region".into(), "us-east-1".into());
            profile.public_settings.insert(
                "role_arn".into(),
                "arn:aws:iam::123456789012:role/QAReadOnly".into(),
            );
        }
        self.open(
            profile.clone(),
            match kind {
                0 | 5 => Mode::Credentials,
                2 => Mode::Discover,
                _ => Mode::Authenticate,
            },
        );
        if kind == 5 {
            self.file = "C:/Synthetic QA/aws-credentials.ini".into();
            self.aws_profiles = vec!["qa-static".into(), "qa-role-source".into()];
            self.aws_profile = "qa-static".into();
        }
        if kind == 2 {
            self.learned = vec![DiscoveredModel {
                id: "qa-model-v1".into(),
                name: "Модель тестового аккаунта".into(),
                model_type: "model".into(),
                context: Some(128000),
                output: Some(8192),
                metadata: serde_json::json!({}),
            }];
        }
        if kind == 3 {
            self.account_review = Some(AccountReview {
                expected_generations: None,
                memory_ids: Default::default(),
                profile: profile.clone(),
                account: ai_auth::AuthAccount {
                    subject: "01234567-89ab-cdef-0123-456789abcdef".into(),
                    workspace: Some("abcdef01-2345-6789-abcd-ef0123456789".into()),
                    label: Some("Синтетический QA аккаунт".into()),
                },
                payload: Zeroizing::new("{}".into()),
                source: None,
                source_persisted: false,
                persist: false,
                expires_at: u64::MAX,
            });
        }
        if kind == 4 {
            self.pending = Some(Prepared {
                profile,
                expected_revision: 1,
                source_generation: 0,
                access_generation: 0,
                account_scope: "qa-account".into(),
                task: Task::DigitalOceanRegister {
                    scope: "genai:read inference:query".into(),
                },
                approvals: vec![Approval {
                    operation: Operation::Authentication,
                    destinations: vec!["https://cloud.digitalocean.com/v1/oauth/register".into()],
                }],
                persist: false,
                memory_ids: Default::default(),
            });
        }
        self.message = "Синтетическая сцена: запросы и запись данных не запускались.".into();
    }
    fn open(&mut self, profile: ConnectionProfile, mode: Mode) {
        self.file_picker = None;
        self.file_picker_request = None;
        self.cancel_job();
        self.owner = egui::ViewportId::ROOT;
        self.secret.zeroize();
        self.error.clear();
        self.message.clear();
        self.browser = None;
        self.device_code.clear();
        self.pending = None;
        self.account_review = None;
        self.refresh_recovery = None;
        self.learned.clear();
        self.learned_scope = None;
        self.learned_bytes = 0;
        self.next_page = None;
        self.seen_pages.clear();
        self.aws_profiles.clear();
        self.aws_profile = profile
            .public_settings
            .get("external_profile")
            .cloned()
            .unwrap_or_default();
        self.env_reference = profile
            .public_settings
            .get("env_reference")
            .cloned()
            .unwrap_or_default();
        self.file = profile
            .public_settings
            .get("external_source_path")
            .cloned()
            .unwrap_or_default();
        self.oauth = Some(OAuthDraft::from_profile(&profile));
        self.profile = Some(profile);
        self.mode = mode;
        self.visible = true;
    }
    pub fn open_credentials(&mut self, profile: ConnectionProfile) {
        self.open(profile, Mode::Credentials)
    }
    pub fn open_auth(&mut self, profile: ConnectionProfile) {
        self.open(profile, Mode::Authenticate)
    }
    pub fn open_discovery(&mut self, profile: ConnectionProfile) {
        self.open(profile, Mode::Discover)
    }
    pub fn provide_memory(
        &mut self,
        id: String,
        binding: CredentialBinding,
        kind: CredentialKind,
        generation: u64,
        secret: Zeroizing<String>,
    ) {
        self.memory.insert(
            id,
            MemoryCredential {
                binding,
                kind,
                generation,
                secret,
            },
        );
    }
    fn cancel_job(&mut self) {
        if let Some(job) = self.job.take() {
            job.cancel.store(true, Ordering::SeqCst);
            for lease in job.leases {
                lease.cancel();
            }
        }
        self.authority.revoke();
    }
    pub fn reset(&mut self) {
        self.file_picker = None;
        self.file_picker_request = None;
        self.visible = false;
        self.profile = None;
        self.oauth = None;
        self.learned.clear();
        self.learned_scope = None;
        self.learned_bytes = 0;
        self.next_page = None;
        self.seen_pages.clear();
        self.file.clear();
        self.aws_profiles.clear();
        self.aws_profile.clear();
        self.env_reference.clear();
        self.error.clear();
        self.message.clear();
        self.cancel_job();
        self.authority.set_enabled(false);
        self.pending = None;
        self.account_review = None;
        self.refresh_recovery = None;
        self.events.clear();
        self.memory.clear();
        self.secret.zeroize();
        self.browser = None;
        self.device_code.zeroize();
        self.delete_confirm = false;
    }
    fn spawn(
        &mut self,
        leases: Vec<RequestLease>,
        work: impl FnOnce(mpsc::SyncSender<Message>, Arc<AtomicBool>) + Send + 'static,
    ) {
        if self.job.is_some() {
            self.cancel_job();
        }
        let (send, receiver) = mpsc::sync_channel(16);
        let cancel = Arc::new(AtomicBool::new(false));
        self.job = Some(Job {
            receiver,
            cancel: cancel.clone(),
            leases,
        });
        std::thread::spawn(move || work(send, cancel));
    }
    fn memories(&self, profile: &ConnectionProfile) -> BTreeMap<String, MemoryCredential> {
        [
            profile.credential_id.as_ref(),
            profile.access_credential_id.as_ref(),
        ]
        .into_iter()
        .flatten()
        .filter_map(|id| {
            self.memory
                .get(id)
                .cloned()
                .map(|value| (id.clone(), value))
        })
        .collect()
    }
    fn finish(&mut self, completed: Completed) {
        match completed {
            Completed::NeedsIdentity(prepared) => {
                self.pending = Some(prepared);
                self.message = AuthFeedback::Localized("msg.7ff5c7f8bce0d5b0");
            }
            Completed::AwsProfiles(profiles) => {
                self.aws_profiles = profiles;
                if self.aws_profile.is_empty() {
                    self.aws_profile = self.aws_profiles.first().cloned().unwrap_or_default();
                }
                self.message = AuthFeedback::Localized("msg.7f00d073c9fb4ba5");
            }
            Completed::ConnectionUpdated(profile) => {
                self.memory
                    .retain(|_, value| value.binding.connection_id != profile.id);
                self.oauth = Some(OAuthDraft::from_profile(&profile));
                self.learned.clear();
                self.learned_scope = None;
                self.learned_bytes = 0;
                self.next_page = None;
                self.seen_pages.clear();
                self.profile = Some(profile.clone());
                self.events.push_back(Event::CredentialsChanged {
                    profile,
                    removed: Vec::new(),
                });
                self.message = AuthFeedback::Localized("msg.e2b4d3b75c064213");
            }
            Completed::SelectedFile(path) => {
                if let Some(path) = path {
                    self.file = path.display().to_string();
                    self.message = AuthFeedback::Localized("msg.6c636a81c94cd9a7");
                } else {
                    self.message = AuthFeedback::Localized("msg.1616141d5176dcae");
                }
            }
            Completed::AccountReview(review) => {
                self.browser = None;
                self.device_code.zeroize();
                self.account_review = Some(review);
                self.message = AuthFeedback::Localized("msg.ee12ba5355106d0b");
            }
            Completed::Bundle { profile, secrets } => {
                self.refresh_recovery = None;
                self.memory.retain(|id, value| {
                    value.binding.connection_id != profile.id
                        || profile.credential_id.as_ref() == Some(id)
                        || profile.access_credential_id.as_ref() == Some(id)
                });
                for item in &secrets {
                    self.memory.insert(
                        item.credential_id.clone(),
                        MemoryCredential {
                            binding: item.binding.clone(),
                            kind: item.kind.clone(),
                            generation: item.generation,
                            secret: item.secret.clone(),
                        },
                    );
                }
                self.profile = Some(profile.clone());
                self.oauth = Some(OAuthDraft::from_profile(&profile));
                self.events
                    .push_back(Event::CredentialsReady { profile, secrets });
                self.message = AuthFeedback::Localized("msg.03828da437e256cb");
            }
            Completed::AdcSourceSaved { profile, secrets } => {
                self.finish(Completed::Bundle { profile, secrets });
                self.message = AuthFeedback::Localized("msg.176e12da20a71a94");
            }
            Completed::Imported(secret) => {
                self.secret = secret;
                self.message = AuthFeedback::Localized("msg.f88154dc63e5fada");
            }
            Completed::RefreshNeedsSave(pending) => {
                self.refresh_recovery = Some(PendingLocalSave::OAuth(pending));
                self.browser = None;
                self.device_code.zeroize();
                self.error = AuthFeedback::Localized("msg.b0f8f84d8a106cef");
            }
            Completed::AdcNeedsSave(pending) => {
                self.refresh_recovery = Some(PendingLocalSave::Adc(pending));
                self.browser = None;
                self.device_code.zeroize();
                self.error = AuthFeedback::Localized("msg.491e69e23e30b6e9");
            }
            Completed::Saved(saved) => {
                self.refresh_recovery = None;
                self.memory.retain(|id, value| {
                    value.binding.connection_id != saved.profile.id
                        || saved.profile.credential_id.as_ref() == Some(id)
                        || saved.profile.access_credential_id.as_ref() == Some(id)
                });
                self.profile = Some(saved.profile.clone());
                self.oauth = Some(OAuthDraft::from_profile(&saved.profile));
                self.secret.zeroize();
                self.message = AuthFeedback::Localized("msg.8051fca1c8dac59b");
                if saved.profile.provider_id == "digitalocean"
                    && saved.kind == CredentialKind::ClientSecret
                {
                    self.message = AuthFeedback::Localized("msg.5cccdaf70bf99eb1");
                }
                if let Some(secret) = saved.secret {
                    self.memory.insert(
                        saved.id.clone(),
                        MemoryCredential {
                            binding: saved.binding.clone(),
                            kind: saved.kind.clone(),
                            generation: saved.generation,
                            secret: secret.clone(),
                        },
                    );
                    self.events.push_back(Event::SecretReady {
                        profile: saved.profile,
                        binding: saved.binding,
                        credential_id: saved.id,
                        kind: saved.kind,
                        generation: saved.generation,
                        secret,
                        access: saved.access,
                    });
                } else {
                    self.events.push_back(Event::CredentialsChanged {
                        profile: saved.profile,
                        removed: Vec::new(),
                    });
                }
            }
            Completed::Deleted(profile, removed) => {
                for id in &removed {
                    self.memory.remove(id);
                }
                self.profile = Some(profile.clone());
                self.events
                    .push_back(Event::CredentialsChanged { profile, removed });
                self.message = AuthFeedback::Localized("msg.2aa8ecb6d8911936");
            }
            Completed::Models {
                profile,
                models,
                next_page,
                page_url,
                page_bytes,
                account_scope,
                credential_generation,
                access_generation,
            } => {
                let provenance = (
                    account_scope.clone(),
                    profile.revision,
                    credential_generation,
                    access_generation,
                );
                if self
                    .profile
                    .as_ref()
                    .is_none_or(|p| p.id != profile.id || p.revision != profile.revision)
                    || self
                        .learned_scope
                        .as_ref()
                        .is_some_and(|old| old != &provenance)
                {
                    self.error = AuthFeedback::Localized("msg.691164a307d5ab53");
                    self.next_page = None;
                    return;
                }
                self.learned_scope = Some(provenance);
                self.seen_pages.insert(page_url.to_string());
                let bytes = self.learned_bytes.saturating_add(page_bytes);
                if self.learned.len() + models.len() > 20000
                    || self.seen_pages.len() > 100
                    || bytes > 16 * 1024 * 1024
                {
                    self.error = AuthFeedback::Localized("msg.be75c7b83dd15d50");
                    self.next_page = None;
                    return;
                }
                self.learned_bytes = bytes;
                self.next_page = next_page.filter(|url| !self.seen_pages.contains(url.as_str()));
                for model in &models {
                    if let Some(old) = self.learned.iter().find(|old| old.id == model.id) {
                        if old.name != model.name
                            || old.model_type != model.model_type
                            || old.context != model.context
                            || old.output != model.output
                            || old.metadata != model.metadata
                        {
                            self.error = AuthFeedback::Localized("msg.bebec781f4ed8155");
                            self.next_page = None;
                            self.learned.clear();
                            self.learned_scope = None;
                            self.learned_bytes = 0;
                            return;
                        }
                    } else {
                        self.learned.push(model.clone());
                    }
                }
                self.events.push_back(Event::ModelsDiscovered {
                    profile_id: profile.id,
                    revision: profile.revision,
                    account_scope,
                    credential_generation,
                    access_generation,
                    models: self.learned.clone(),
                });
                self.message = AuthFeedback::Localized("msg.2c497a8685934750");
            }
        }
    }
    fn poll(&mut self) {
        let mut incoming = Vec::new();
        let mut done = false;
        if let Some(job) = &self.job {
            loop {
                match job.receiver.try_recv() {
                    Ok(message) => {
                        if matches!(message, Message::Prepared(_) | Message::Finished(_)) {
                            done = true;
                        }
                        incoming.push(message);
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        done = true;
                        break;
                    }
                }
            }
        }
        if done {
            self.job = None;
        }
        for message in incoming {
            match message {
                Message::Prepared(result) => match result {
                    Ok(prepared) => self.pending = Some(prepared),
                    Err(error) => self.error = AuthFeedback::External(error),
                },
                Message::Progress(message) => self.message = AuthFeedback::External(message),
                Message::Browser(url) => self.browser = Some(url),
                Message::Device { url, code } => {
                    self.browser = Some(url);
                    self.device_code = code;
                }
                Message::Finished(result) => match result {
                    Ok(completed) => self.finish(completed),
                    Err(error) => self.error = AuthFeedback::External(error),
                },
            }
        }
    }
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        broker: Option<&mut crate::file_picker_broker::Broker>,
    ) -> Option<Event> {
        self.poll();
        if !self.visible {
            self.file_picker = None;
            self.file_picker_request = None;
            return self.events.pop_front();
        }
        let Some(profile) = self.profile.clone() else {
            return self.events.pop_front();
        };
        if let Some((ticket, owner, profile_id, revision, original_file)) = &self.file_picker {
            if let Some(result) = ticket.try_take() {
                let valid = crate::ui_dialogs::owner_identity_live(ctx, *owner)
                    && self.profile.as_ref().is_some_and(|profile| {
                        &profile.id == profile_id && profile.revision == *revision
                    })
                    && self.file == *original_file;
                if valid {
                    match result {
                        crate::file_picker_broker::Reply::Selected(selection) => {
                            self.finish(Completed::SelectedFile(selection.paths.into_iter().next()))
                        }
                        crate::file_picker_broker::Reply::Cancelled => {
                            self.finish(Completed::SelectedFile(None))
                        }
                        crate::file_picker_broker::Reply::Failed(error) => {
                            self.error = AuthFeedback::External(crate::i18n::phrase(
                                "msg.c6b9df78c0d73c03",
                                &[("error", error.to_string())],
                            ))
                        }
                    }
                }
                self.file_picker = None;
            }
        }
        let mut open = true;
        let busy = self.job.is_some() || self.file_picker.is_some();
        crate::ui_dialogs::Window::new("msg.fe1743df26db87ef")
            .id(egui::Id::unique(("ai-auth-manager", &profile.id)))
            .open(&mut open)
            .default_size([900.0, 506.0])
            .body_scroll(false)
            .show(ctx, |ui| {
                self.owner = ui.ctx().viewport_id();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.heading(&profile.name);
                    ui.label(format!("{} · {}", profile.provider_id, profile.endpoint));
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(
                            &mut self.mode,
                            Mode::Credentials,
                            crate::i18n::text("msg.52085bc7e250f4e5"),
                        );
                        ui.selectable_value(
                            &mut self.mode,
                            Mode::Authenticate,
                            crate::i18n::text("msg.63f5c2c2f95afc7b"),
                        );
                        ui.selectable_value(
                            &mut self.mode,
                            Mode::Discover,
                            crate::i18n::text("msg.db58ab46259836b3"),
                        );
                    });
                    ui.separator();
                    match self.mode {
                        Mode::Credentials => self.credential_ui(ui, &profile, busy),
                        Mode::Authenticate => self.auth_ui(ui, &profile, busy),
                        Mode::Discover => self.discovery_ui(ui, &profile, busy),
                    }
                    if let Some(url) = self.browser.clone() {
                        ui.separator();
                        if !self.device_code.is_empty() {
                            let code = self.device_code.clone();
                            let copy_label = crate::i18n::text("msg.fbec5a421d3ee307");
                            ui.horizontal_wrapped(|ui| {
                                let label = ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(crate::tr_format!(
                                            "msg.5b66b0a574432ab0",
                                            self.device_code
                                        ))
                                        .monospace(),
                                    )
                                    .selectable(true),
                                );
                                label.context_menu(|ui| {
                                    crate::ui_widgets::configure_singleline_menu(ui);
                                    if ui.button(copy_label).clicked() {
                                        crate::ui_widgets::copy_text_with_toast(
                                            ui.ctx(),
                                            code.clone(),
                                        );
                                        ui.close();
                                    }
                                });
                                if ui.button(copy_label).clicked() {
                                    crate::ui_widgets::copy_text_with_toast(
                                        ui.ctx(),
                                        code.clone(),
                                    );
                                }
                            });
                        }
                        ui.label(crate::tr_format!(
                            "msg.05fd54cbbd3ae8ba",
                            url.origin().ascii_serialization()
                        ));
                        if ui
                            .button(crate::i18n::text("msg.c77af2b235bf5bd0"))
                            .clicked()
                        {
                            if open::that_detached(url.as_str()).is_err() {
                                self.error = AuthFeedback::Localized("msg.5028c121662749be");
                            }
                        }
                    }
                    if self
                        .refresh_recovery
                        .as_ref()
                        .is_some_and(|pending| Instant::now() >= pending.deadline())
                    {
                        self.refresh_recovery = None;
                        self.error = AuthFeedback::Localized("msg.51d160435fef9573");
                    }
                    if self.refresh_recovery.is_some() {
                        ui.label(crate::i18n::text("msg.2fb4bfba3496f770"));
                        if ui
                            .add_enabled(
                                !busy,
                                egui::Button::new(crate::i18n::text("msg.a5dbdd39b4a17ebe")),
                            )
                            .clicked()
                        {
                            if let Some(pending) = self.refresh_recovery.take() {
                                self.spawn(Vec::new(), move |send, cancel| {
                                    let result = pending.recover(&cancel);
                                    let _ = send.send(Message::Finished(safe(result)));
                                });
                            }
                        }
                        if ui
                            .add_enabled(
                                !busy,
                                egui::Button::new(crate::i18n::text("msg.87d352f05ae7edf9")),
                            )
                            .clicked()
                        {
                            self.refresh_recovery = None;
                            self.message = AuthFeedback::Localized("msg.9620507a3cc92160");
                        }
                    }
                    if busy {
                        ui.spinner();
                        if ui
                            .button(crate::i18n::text("msg.0c56fbd9536be674"))
                            .clicked()
                        {
                            self.file_picker = None;
                            self.file_picker_request = None;
                            self.cancel_job();
                            self.message = AuthFeedback::Localized("msg.5216df30b7d0cbe1");
                        }
                    }
                    if !self.message.is_empty() {
                        ui.label(self.message.display());
                    }
                    crate::ui_widgets::error_notification(ui, self.error.display());
                });
            });
        if !open {
            self.visible = false;
            self.file_picker = None;
            self.file_picker_request = None;
            self.cancel_job();
            self.pending = None;
            self.account_review = None;
            self.refresh_recovery = None;
            self.secret.zeroize();
            self.browser = None;
            self.device_code.zeroize();
        }
        if let Some(viewport) = self.file_picker_request.take().filter(|_| self.visible) {
            if let (Some(owner), Some(broker)) =
                (crate::ui_dialogs::owner_identity(ctx, viewport), broker)
            {
                broker.activate_owner(owner);
                let request = crate::file_picker::Request {
                    id: egui::Id::unique("ai-auth-credential-picker"),
                    owner: viewport,
                    title: Some("msg.b47314f4829a0e43"),
                    mode: crate::file_picker::Mode::OpenFile,
                    directory: directories::BaseDirs::new()
                        .map(|dirs| dirs.home_dir().to_path_buf())
                        .unwrap_or_default(),
                    suggested_name: Default::default(),
                    filters: Vec::new(),
                };
                match broker.client().submit(request, owner) {
                    Ok(ticket) => {
                        self.file_picker = Some((
                            ticket,
                            owner,
                            profile.id.clone(),
                            profile.revision,
                            self.file.clone(),
                        ))
                    }
                    Err(_) => self.error = AuthFeedback::Localized("msg.cc993a7d4be5ccd4"),
                }
            } else {
                self.error = AuthFeedback::Localized("msg.cc993a7d4be5ccd4");
            }
        }
        if self.pending.is_some() {
            self.approval_ui(ctx);
        }
        if self.account_review.is_some() {
            self.account_review_ui(ctx);
        }
        if self.delete_confirm {
            self.delete_ui(ctx, &profile);
        }
        if self.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        self.events.pop_front()
    }
    fn credential_ui(&mut self, ui: &mut egui::Ui, profile: &ConnectionProfile, busy: bool) {
        if form_columns(ui.available_width()) >= 2 {
            crate::ui_widgets::resizable_columns(ui, "ai-credential", 2, |columns| {
                columns[0].group(|ui| {
                    ui.set_min_width(0.0);
                    ui.heading(crate::i18n::text("msg.3ce076dd720fda52"));
                    self.credential_value_ui(ui, profile, busy);
                });
                columns[1].group(|ui| {
                    ui.set_min_width(0.0);
                    ui.heading(crate::i18n::text("msg.7ccc0fe3d9c62d45"));
                    self.credential_sources_ui(ui, profile, busy);
                });
            });
        } else {
            ui.group(|ui| {
                ui.heading(crate::i18n::text("msg.3ce076dd720fda52"));
                self.credential_value_ui(ui, profile, busy);
            });
            ui.group(|ui| {
                ui.heading(crate::i18n::text("msg.7ccc0fe3d9c62d45"));
                self.credential_sources_ui(ui, profile, busy);
            });
        }
    }
    fn credential_value_ui(&mut self, ui: &mut egui::Ui, profile: &ConnectionProfile, busy: bool) {
        let kind = crate::ai_runtime::credential_kind(profile);
        if profile.auth == AuthMethod::AzureCli {
            ui.small(crate::i18n::text(
                crate::ai_cloud_cli::ACQUISITION_LIMITATION,
            ));
        }
        ui.label(kind_label(&kind));
        ui.small(crate::i18n::text("msg.4f7cbfb820a60ae4"));
        let desired_rows = if matches!(kind, CredentialKind::ApiKey | CredentialKind::ClientSecret)
        {
            2
        } else {
            6
        };
        crate::ui_widgets::secret_multiline_edit_enabled(
            ui,
            !busy,
            egui::Id::unique(("ai-auth-secret", &profile.id)),
            desired_rows,
            &mut *self.secret,
        );
        let policy = crate::enterprise_policy::current();
        if !policy.allow_password_saving {
            self.persist = false;
        }
        if policy.allow_password_saving || !policy.hide_disabled_ui {
            ui.add_enabled_ui(!busy && policy.allow_password_saving, |ui| {
                ui.checkbox(&mut self.persist, crate::i18n::text("msg.196b51002d6e9801"));
            });
        }
        ui.with_layout(
            egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true),
            |ui| {
                if ui
                    .add_enabled(
                        !busy && !self.secret.is_empty(),
                        egui::Button::new(crate::i18n::text("msg.23f1ad6c92bea21a")),
                    )
                    .clicked()
                {
                    let secret = std::mem::replace(&mut self.secret, Zeroizing::new(String::new()));
                    let profile = profile.clone();
                    let persist = self.persist;
                    self.spawn(Vec::new(), move |send, cancel| {
                        let result = (|| -> Result<Completed> {
                            if profile.auth == AuthMethod::AzureCli {
                                let tenant = profile
                                    .public_settings
                                    .get("tenant")
                                    .context(crate::i18n::text("msg.a7861d2601e6a970"))?;
                                let subscription = profile
                                    .public_settings
                                    .get("subscription")
                                    .context(crate::i18n::text("msg.de8f43ac73852b3b"))?;
                                let resource = crate::ai_cloud_cli::AzureResource::parse(
                                    profile
                                        .public_settings
                                        .get("azure_audience")
                                        .map(String::as_str)
                                        .unwrap_or("foundry"),
                                )?;
                                let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
                                let payload = crate::ai_cloud_cli::import_export(
                                    secret.as_bytes(),
                                    tenant,
                                    subscription,
                                    resource,
                                    now,
                                )?;
                                persist_credential(
                                    profile,
                                    CredentialKind::OAuthTokens,
                                    payload,
                                    true,
                                    persist,
                                    &cancel,
                                )
                                .map(Completed::Saved)
                            } else {
                                persist_credential(profile, kind, secret, false, persist, &cancel)
                                    .map(Completed::Saved)
                            }
                        })();
                        let _ = send.send(Message::Finished(safe(result)));
                    });
                }
                if ui
                    .add_enabled(
                        !busy
                            && (profile.credential_id.is_some()
                                || profile.access_credential_id.is_some()),
                        egui::Button::new(crate::i18n::text("msg.fc12437f588c611e")),
                    )
                    .clicked()
                {
                    self.delete_confirm = true;
                }
            },
        );
    }
    fn credential_sources_ui(
        &mut self,
        ui: &mut egui::Ui,
        profile: &ConnectionProfile,
        busy: bool,
    ) {
        ui.label(crate::i18n::text("msg.de1e37100fbaa83e"));
        if right_button(ui, !busy, crate::i18n::text("msg.b47314f4829a0e43")) {
            self.file_picker_request = Some(ui.ctx().viewport_id());
        }

        crate::ui_widgets::pasteable_singleline(
            ui,
            egui::TextEdit::singleline(&mut self.file).desired_width(f32::INFINITY),
        );
        if ui
            .add_enabled(
                !busy && !self.file.is_empty(),
                egui::Button::new(crate::i18n::text("msg.73c0040d79192db1")),
            )
            .clicked()
        {
            let path = PathBuf::from(&self.file);
            self.spawn(Vec::new(), move |send, cancel| {
                let result = (|| -> Result<Completed> {
                    ensure!(
                        !cancel.load(Ordering::SeqCst),
                        crate::i18n::text("msg.23a2a9bfcf74c4a1")
                    );
                    ensure!(
                        path.is_absolute(),
                        crate::i18n::text("msg.9e4580842a472795")
                    );
                    use std::io::Read;
                    let mut bytes = Zeroizing::new(Vec::new());
                    std::fs::File::open(&path)
                        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.7a16dcf4f3e83ce1")))?
                        .take(256 * 1024 + 1)
                        .read_to_end(&mut bytes)
                        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.5ea5ebb6c64c45b7")))?;
                    ensure!(
                        bytes.len() <= 256 * 1024,
                        crate::i18n::text("msg.5d900dad88d2b1fc")
                    );
                    let text = std::str::from_utf8(&bytes)
                        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.5a420133a0962f69")))?;
                    ensure!(
                        !cancel.load(Ordering::SeqCst),
                        crate::i18n::text("msg.23a2a9bfcf74c4a1")
                    );
                    Ok(Completed::Imported(Zeroizing::new(text.into())))
                })();
                let _ = send.send(Message::Finished(safe(result)));
            });
        }
        if profile.provider_id == "amazon-bedrock" {
            ui.separator();
            ui.label(crate::i18n::text("msg.b0ff14c6275e5a99"));
            if right_button(
                ui,
                !busy && !self.file.is_empty(),
                crate::i18n::text("msg.f3dab5e0eabf6f84"),
            ) {
                let path = PathBuf::from(&self.file);
                self.spawn(Vec::new(), move |send, cancel| {
                    let result = (|| -> Result<Completed> {
                        let bytes = selected_local_text(&path, 1024 * 1024, &cancel)?;
                        Ok(Completed::AwsProfiles(ai_cloud_auth::aws_profile_names(
                            &bytes,
                        )?))
                    })();
                    let _ = send.send(Message::Finished(safe(result)));
                });
            }
            egui::ComboBox::from_id_salt("ai-selected-aws-profile")
                .selected_text(if self.aws_profile.is_empty() {
                    crate::i18n::text("msg.62674b412fc1d82e")
                } else {
                    &self.aws_profile
                })
                .show_ui(ui, |ui| {
                    for name in &self.aws_profiles {
                        ui.selectable_value(&mut self.aws_profile, name.clone(), name);
                    }
                });
            crate::ui_widgets::text_edit_enabled(
                ui,
                !busy,
                egui::TextEdit::singleline(&mut self.aws_profile)
                    .hint_text(crate::i18n::text("msg.e13052321f1f2d7c")),
            );
            if right_button(
                ui,
                !busy && !self.file.is_empty() && !self.aws_profile.is_empty(),
                crate::i18n::text("msg.0cbc9b1840f78310"),
            ) {
                let path = PathBuf::from(&self.file);
                let name = self.aws_profile.clone();
                let mut profile = profile.clone();
                let persist = self.persist;
                self.spawn(Vec::new(), move |send, cancel| {
                    let result = (|| -> Result<Completed> {
                        let bytes = selected_local_text(&path, 1024 * 1024, &cancel)?;
                        profile
                            .public_settings
                            .insert("external_profile".into(), name.clone());
                        if let Some(region) = ai_cloud_auth::aws_profile_region(&bytes, &name)? {
                            profile.public_settings.insert("region".into(), region);
                        }
                        if profile.auth == AuthMethod::AwsSso {
                            let sso = ai_cloud_auth::aws_sso_profile(&bytes, &name)?;
                            for (key, value) in [
                                ("sso_region", sso.region),
                                ("sso_start_url", sso.start_url.to_string()),
                                ("account", sso.account_id),
                                ("role", sso.role_name),
                            ] {
                                profile.public_settings.insert(key.into(), value);
                            }
                            if let Some(region) = ai_cloud_auth::aws_profile_region(&bytes, &name)?
                            {
                                profile.public_settings.insert("region".into(), region);
                            }
                            profile.credential_id = None;
                            profile.access_credential_id = None;
                            let mut connections = ConnectionStore::load()?;
                            let expected = profile.revision;
                            connections.upsert(profile.clone(), Some(expected))?;
                            check_cancel(&cancel)?;
                            connections.save()?;
                            let profile = connections
                                .profiles
                                .into_iter()
                                .find(|p| p.id == profile.id)
                                .context(crate::i18n::text("msg.758b2d72e79252e1"))?;
                            Ok(Completed::ConnectionUpdated(profile))
                        } else {
                            ensure!(
                                profile.auth == AuthMethod::AwsProfile,
                                crate::i18n::text("msg.e011e9b37e1fa431")
                            );
                            let selected = ai_cloud_auth::aws_selected_profile(&bytes, &name)?;
                            if let Some(role) = selected.role_arn {
                                profile.public_settings.insert("role_arn".into(), role);
                            }
                            if let Some(session) = selected.session_name {
                                profile
                                    .public_settings
                                    .insert("role_session_name".into(), session);
                            }
                            persist_credential(
                                profile,
                                CredentialKind::AwsSession,
                                selected.credentials.credential_payload()?,
                                false,
                                persist,
                                &cancel,
                            )
                            .map(Completed::Saved)
                        }
                    })();
                    let _ = send.send(Message::Finished(safe(result)));
                });
            }
        }
        crate::ui_widgets::field_label(ui, crate::i18n::text("msg.5d8d6dba072de8fc"));
        crate::ui_widgets::pasteable_singleline(
            ui,
            egui::TextEdit::singleline(&mut self.env_reference).desired_width(f32::INFINITY),
        );
        if ui
            .add_enabled(
                !busy && !self.env_reference.is_empty(),
                egui::Button::new(crate::i18n::text("msg.ee6755f8f1013e72")),
            )
            .clicked()
        {
            let reference = self.env_reference.clone();
            let kind = crate::ai_runtime::credential_kind(profile);
            self.spawn(Vec::new(), move |send, cancel| {
                let result = (|| -> Result<Completed> {
                    ensure!(
                        !cancel.load(Ordering::SeqCst),
                        crate::i18n::text("msg.23a2a9bfcf74c4a1")
                    );
                    Ok(Completed::Imported(ai_credentials::read_selected_env(
                        &reference, &kind,
                    )?))
                })();
                let _ = send.send(Message::Finished(safe(result)));
            });
        }
    }
    fn auth_ui(&mut self, ui: &mut egui::Ui, profile: &ConnectionProfile, busy: bool) {
        if profile.auth == AuthMethod::AzureCli {
            ui.label(crate::i18n::text(
                crate::ai_cloud_cli::ACQUISITION_LIMITATION,
            ));
            ui.small(crate::i18n::text("msg.93455e368032a94d"));
            return;
        }
        if let Some(reason) = restricted(profile) {
            ui.colored_label(ui.visuals().warn_fg_color, reason);
            return;
        }
        let cloud = matches!(
            profile.provider_id.as_str(),
            "watsonx" | "sap-ai-core" | "google-vertex" | "azure" | "amazon-bedrock"
        ) || (profile.provider_id == "gitlab" && profile.auth == AuthMethod::GitLabPat);
        if profile.provider_id == "gitlab" {
            ui.small(crate::i18n::text("msg.d929c7f14313d8f4"));
        }
        if !cloud {
            if let Some(draft) = &mut self.oauth {
                oauth_form(ui, draft, busy);
            }
        } else {
            cloud_summary(ui, profile);
        }
        if profile.provider_id == "digitalocean" {
            ui.small(crate::i18n::text("msg.3e47cb54f48a1cef"));
        }
        if profile.provider_id == "snowflake-cortex" {
            ui.small(crate::i18n::text("msg.45082ca1c4fbfc8c"));
        }
        let policy = crate::enterprise_policy::current();
        if !policy.allow_password_saving {
            self.persist = false;
        }
        if policy.allow_password_saving || !policy.hide_disabled_ui {
            ui.add_enabled(
                !busy && policy.allow_password_saving,
                egui::Checkbox::new(&mut self.persist, crate::i18n::text("msg.82d82bbfa8b00b65")),
            );
        }
        ui.small(crate::i18n::text("msg.0a513006f39d8fb1"));
        if right_button(
            ui,
            !busy && self.pending.is_none(),
            crate::i18n::text("msg.3dd47faa948d080d"),
        ) {
            let profile = profile.clone();
            let memories = self.memories(&profile);
            let draft = self.oauth.clone();
            let persist = self.persist;
            self.spawn(Vec::new(), move |send, cancel| {
                let result = prepare_auth(profile, draft, memories, persist, &cancel);
                let _ = send.send(Message::Prepared(safe(result)));
            });
        }
        if ui
            .add_enabled(
                oauth_refresh_enabled(profile, busy, self.pending.is_some()),
                egui::Button::new(crate::i18n::text("msg.7ef114e1cda0b954")),
            )
            .clicked()
        {
            let profile = profile.clone();
            let memories = self.memories(&profile);
            let draft = self.oauth.clone();
            let persist = self.persist;
            self.spawn(Vec::new(), move |send, cancel| {
                let result = prepare_refresh(profile, draft, memories, persist, &cancel);
                let _ = send.send(Message::Prepared(safe(result)));
            });
        }
    }
    fn discovery_ui(&mut self, ui: &mut egui::Ui, profile: &ConnectionProfile, busy: bool) {
        ui.small(crate::i18n::text("msg.5d42e4a95758c5c8"));
        if right_button(
            ui,
            !busy && self.pending.is_none(),
            crate::i18n::text("msg.75e2859fa3d26f51"),
        ) {
            self.learned.clear();
            self.learned_scope = None;
            self.learned_bytes = 0;
            self.next_page = None;
            self.seen_pages.clear();
            let profile = profile.clone();
            let memories = self.memories(&profile);
            self.spawn(Vec::new(), move |send, cancel| {
                let result = prepare_discovery(profile, memories, &cancel);
                let _ = send.send(Message::Prepared(safe(result)));
            });
        }
        if let Some(next) = self.next_page.clone() {
            ui.small(crate::i18n::text("msg.d36607284ff338eb"));
            if right_button(
                ui,
                !busy && self.pending.is_none(),
                crate::i18n::text("msg.e0e73b7cb93d5c27"),
            ) {
                let profile = profile.clone();
                let memories = self.memories(&profile);
                let expected_scope = self.learned_scope.clone();
                self.spawn(Vec::new(), move |send, cancel| {
                    let result = (|| -> Result<Prepared> {
                        let mut prepared = prepare_discovery(profile, memories, &cancel)?;
                        ensure!(
                            expected_scope
                                == Some((
                                    prepared.account_scope.clone(),
                                    prepared.profile.revision,
                                    prepared.source_generation,
                                    prepared.access_generation
                                )),
                            crate::i18n::text("msg.3566620f8fcfa3ff")
                        );
                        if let Task::Discovery { request, .. } = &mut prepared.task {
                            ensure!(
                                request.url.origin() == next.origin()
                                    && request.url.path() == next.path(),
                                crate::i18n::text("msg.7ae2e47b042c5943")
                            );
                            request.url = ai_transport::canonical_destination(&next)?;
                            prepared.approvals[0].destinations = vec![request.url.to_string()];
                        }
                        Ok(prepared)
                    })();
                    let _ = send.send(Message::Prepared(safe(result)));
                });
            }
        }
        for model in &self.learned {
            ui.horizontal_wrapped(|ui| {
                crate::ui_widgets::copyable_monospace(ui, &model.id);
                ui.label(&model.name);
                ui.small(&model.model_type);
            });
        }
    }
    fn approval_ui(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let mut allow = false;
        let mut deny = false;
        crate::ui_dialogs::Window::new("msg.86ad453220b08451")
            .id(egui::Id::unique("ai-operation-consent"))
            .modal(true)
            .owner(self.owner)
            .open(&mut open)
            .default_width(600.0)
            .show(ctx, |ui| {
                let Some(prepared) = self.pending.as_ref() else {
                    return;
                };
                ui.label(crate::tr_format!(
                    "msg.1e6d617eedad8146",
                    prepared.profile.name,
                    prepared.profile.provider_id
                ));
                ui.label(crate::i18n::text("msg.959bfedfd2d3049e"));
                for key in [
                    "account",
                    "tenant",
                    "project",
                    "region",
                    "sso_region",
                    "role",
                    "role_arn",
                    "role_session_name",
                    "resource_group",
                    "issuer",
                    "audience",
                ] {
                    if let Some(value) = prepared.profile.public_settings.get(key) {
                        let label = public_setting_label(key);
                        ui.label(format!("{label}: {value}"));
                    }
                }
                if let Task::GitLabDirect { gateway, root, .. } = &prepared.task {
                    ui.label(crate::tr_format!(
                        "msg.e45e88b3a28b048e",
                        gateway = gateway,
                        root = root
                    ));
                }
                if let Task::Adc {
                    subject_file: Some(path),
                    ..
                } = &prepared.task
                {
                    ui.label(crate::i18n::text("msg.fc973ee37e394f00"));
                    let path_text = path.display().to_string();
                    crate::ui_widgets::copyable_monospace(ui, &path_text);
                }
                if let Task::OAuth { client, .. } = &prepared.task {
                    ui.label(crate::tr_format!(
                        "msg.24e1197bddac10e9",
                        client.client_id,
                        client.scope
                    ));
                }
                for approval in &prepared.approvals {
                    ui.label(match approval.operation {
                        Operation::Authentication => crate::i18n::text("msg.bd08ecae95651bc1"),
                        Operation::Discovery => crate::i18n::text("msg.ebe8f85573fb94a4"),
                        _ => crate::i18n::text("msg.822d93cab5c7ae5d"),
                    });
                    for destination in &approval.destinations {
                        crate::ui_widgets::copyable_monospace(ui, destination);
                    }
                }
                ui.label(crate::tr_format!(
                    "msg.14c4c6523c4d458f",
                    crate::network_proxy::ai_route_label()
                ));
                ui.small(crate::i18n::text("msg.6b19654347c387fc"));
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    if ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked()
                    {
                        deny = true;
                    }
                    if crate::ui_widgets::primary_action(
                        ui,
                        crate::i18n::text("msg.03779273113efd59"),
                    )
                    .clicked()
                    {
                        allow = true;
                    }
                });
            });
        if deny || !open {
            self.pending = None;
        } else if allow {
            let Some(prepared) = self.pending.take() else {
                return;
            };
            let leases = (|| -> Result<Vec<RequestLease>> {
                let mut leases = Vec::new();
                for approval in &prepared.approvals {
                    self.authority.enable_operation(approval.operation.clone());
                }
                for approval in &prepared.approvals {
                    leases.push(self.authority.issue(Consent {
                        target_id: 0,
                        session_epoch: 0,
                        ssh_fingerprint: String::new(),
                        connection_id: prepared.profile.id.clone(),
                        account_scope: prepared.account_scope.clone(),
                        credential_generation: prepared.source_generation,
                        access_generation: prepared.access_generation,
                        revision: prepared.profile.revision,
                        model_route: format!(
                            "connection-operation:{}",
                            prepared.profile.provider_id
                        ),
                        proxy_binding: crate::network_proxy::ai_binding(),
                        operation: approval.operation.clone(),
                        destinations: approval.destinations.clone(),
                        ttl: Duration::from_secs(600),
                    })?);
                }
                Ok(leases)
            })();
            match leases {
                Ok(leases) => {
                    let captured = leases.clone();
                    self.spawn(leases, move |send, cancel| {
                        let result = run_prepared(prepared, &captured, &send, &cancel);
                        let _ = send.send(Message::Finished(safe(result)));
                    });
                }
                Err(error) => self.error = AuthFeedback::External(format!("{error:#}")),
            }
        }
    }
    fn delete_ui(&mut self, ctx: &egui::Context, profile: &ConnectionProfile) {
        let mut open = true;
        let mut confirmed = false;
        crate::ui_dialogs::Window::new("msg.2a7aa0e7f4e0ee81")
            .id(egui::Id::unique("ai-delete-credential"))
            .modal(true)
            .owner(self.owner)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(crate::tr_format!(
                    "msg.d3b9b88f785e65e8",
                    name = profile.name
                ));
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    if ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked()
                    {
                        self.delete_confirm = false;
                    }
                    if crate::ui_widgets::destructive_enabled(
                        ui,
                        true,
                        crate::i18n::text("msg.85d86dc7551b094d"),
                    )
                    .clicked()
                    {
                        confirmed = true;
                    }
                });
            });
        if !open {
            self.delete_confirm = false;
        }
        if confirmed {
            self.delete_confirm = false;
            let profile = profile.clone();
            let memories = self.memories(&profile);
            self.spawn(Vec::new(), move |send, cancel| {
                let result = delete_credentials(profile, &memories, &cancel)
                    .map(|(profile, ids)| Completed::Deleted(profile, ids));
                let _ = send.send(Message::Finished(safe(result)));
            });
        }
    }
    fn account_review_ui(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let mut accept = false;
        let mut reject = false;
        crate::ui_dialogs::Window::new("msg.a23662d4ccd50412")
            .id(egui::Id::unique("ai-auth-account-review"))
            .modal(true)
            .owner(self.owner)
            .open(&mut open)
            .default_width(560.0)
            .show(ctx, |ui| {
                let Some(review) = self.account_review.as_ref() else {
                    return;
                };
                ui.label(crate::tr_format!(
                    "msg.42c14b092f6c682a",
                    review.profile.name
                ));
                ui.label(if review.profile.provider_id == "github-copilot" {
                    crate::i18n::text("msg.0af5cd7bf197f8f2")
                } else {
                    crate::i18n::text("msg.73f6c115910e58d7")
                });
                if let Some(label) = &review.account.label {
                    ui.label(crate::tr_format!("msg.5f869c57b5f2c933", label = label));
                }
                let subject_line = crate::tr_format!(
                    "msg.702139aa27dc117e",
                    review.account.subject
                );
                ui.horizontal_wrapped(|ui| {
                    ui.add(egui::Label::new(egui::RichText::new(subject_line).monospace()).selectable(true));
                    crate::ui_widgets::copyable_monospace(ui, &review.account.subject);
                });
                if review.profile.provider_id != "github-copilot" {
                    let workspace_val = review
                        .account
                        .workspace
                        .as_deref()
                        .unwrap_or(crate::i18n::text("msg.54b6f185e2a1d707"));
                    let workspace_line = crate::tr_format!("msg.4fe6922208163e4f", workspace_val);
                    ui.add(
                        egui::Label::new(egui::RichText::new(workspace_line).monospace())
                            .selectable(true),
                    );
                }
                if let Some(previous) = review.profile.public_settings.get("account") {
                    if previous != &review.account.subject {
                        ui.colored_label(
                            ui.visuals().warn_fg_color,
                            crate::tr_format!("msg.e8110232e8bcc652", previous = previous),
                        );
                    }
                }
                ui.small(crate::i18n::text("msg.06938bd077b20c43"));
                let alive = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .is_ok_and(|now| review.expires_at > now.as_secs() + 30);
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    if ui
                        .button(crate::i18n::text("msg.7c47f7292ba4f2ae"))
                        .clicked()
                    {
                        reject = true;
                    }
                    if crate::ui_widgets::save_button(
                        ui,
                        crate::i18n::text("msg.85fa34de8a7e9df5"),
                        alive,
                    ) {
                        accept = true;
                    }
                });
            });
        if reject || !open {
            self.account_review = None;
            self.refresh_recovery = None;
        } else if accept {
            if let Some(review) = self.account_review.take() {
                self.spawn(Vec::new(), move |send, cancel| {
                    let result = persist_reviewed_account(review, &cancel);
                    let _ = send.send(Message::Finished(safe(result)));
                });
            }
        }
    }
}

fn form_columns(width: f32) -> usize {
    if width >= 1100.0 {
        3
    } else if width >= 760.0 {
        2
    } else {
        1
    }
}
fn form_field(ui: &mut egui::Ui, label: &str, value: &mut String) {
    crate::ui_widgets::field_label(ui, label);
    crate::ui_widgets::pasteable_singleline(
        ui,
        egui::TextEdit::singleline(value).desired_width(f32::INFINITY),
    );
}
fn oauth_identity(ui: &mut egui::Ui, draft: &mut OAuthDraft) {
    ui.heading(crate::i18n::text("msg.7c8dc407e4de790d"));
    form_field(
        ui,
        crate::i18n::text("msg.9a55909bf7c6f961"),
        &mut draft.client,
    );
    form_field(
        ui,
        crate::i18n::text("msg.39e02c46a08382b7"),
        &mut draft.issuer,
    );
}
fn oauth_endpoints(ui: &mut egui::Ui, draft: &mut OAuthDraft) {
    ui.heading(crate::i18n::text("msg.c94e7dd21999221d"));
    form_field(
        ui,
        crate::i18n::text("msg.c70b5f2b670e3f25"),
        &mut draft.authorize,
    );
    form_field(
        ui,
        crate::i18n::text("msg.431e0036cba3da27"),
        &mut draft.token,
    );
    form_field(
        ui,
        crate::i18n::text("msg.ba5cef6c5d229468"),
        &mut draft.device,
    );
}
fn oauth_permissions(ui: &mut egui::Ui, draft: &mut OAuthDraft) {
    ui.heading(crate::i18n::text("msg.fb3794590855dd1c"));
    form_field(
        ui,
        crate::i18n::text("msg.b073f6c68ef87211"),
        &mut draft.scope,
    );
    ui.checkbox(
        &mut draft.approved,
        crate::i18n::text("msg.3e6826954a652c98"),
    );
}
fn oauth_form(ui: &mut egui::Ui, draft: &mut OAuthDraft, busy: bool) {
    ui.add_enabled_ui(!busy, |ui| match form_columns(ui.available_width()) {
        3 => {
            crate::ui_widgets::resizable_columns(ui, "oauth-three", 3, |columns| {
                columns[0].group(|ui| oauth_identity(ui, draft));
                columns[1].group(|ui| oauth_endpoints(ui, draft));
                columns[2].group(|ui| oauth_permissions(ui, draft));
            });
        }
        2 => {
            crate::ui_widgets::resizable_columns(ui, "oauth-two", 2, |columns| {
                columns[0].group(|ui| {
                    oauth_identity(ui, draft);
                    ui.separator();
                    oauth_permissions(ui, draft);
                });
                columns[1].group(|ui| oauth_endpoints(ui, draft));
            });
        }
        _ => {
            ui.group(|ui| oauth_identity(ui, draft));
            ui.group(|ui| oauth_endpoints(ui, draft));
            ui.group(|ui| oauth_permissions(ui, draft));
        }
    });
}
pub(crate) fn public_setting_label(key: &str) -> &str {
    let id = match key {
        "account" => "msg.5d110dea52b2f05c",
        "tenant" => "msg.1fad2598b8f3d98c",
        "project" => "msg.f45edf0068510853",
        "region" => "msg.d7506709ce222a8e",
        "sso_region" => "msg.0761f0d3471a11f0",
        "role" => "msg.ebd4563f5ac7349d",
        "role_arn" => "msg.d94b771bd356d05e",
        "role_session_name" => "msg.d1171c18920ffab2",
        "resource_group" => "msg.467855eab75e31b3",
        "issuer" | "publisher" => "msg.39e02c46a08382b7",
        "audience" => "msg.dbd0d8acc77b8fde",
        "sso_start_url" => "msg.9afd6adf7285fb1a",
        "resource" => "msg.7ad4b7be8f9b03c5",
        "deployment" => "msg.f085fe98a7a98f38",
        "client_id" => "msg.72ab0c04fa26bdaa",
        "azure_audience" => "msg.5f28db7adf8dbc7a",
        "subscription" => "msg.83130eb296a19a19",
        "location" => "msg.a70a9ff4fc1e6542",
        "service_endpoint" => "msg.e0ccc9ce9e07c792",
        "version" => "msg.c399489233408db5",
        "gitlab_gateway" => "msg.388b0419d4980f69",
        "discovery_kind" => "msg.f7dec6c3a894e54e",
        "gateway" => "msg.e5afa6f213b51b09",
        "upstream_provider" => "msg.b7349536e861e339",
        "billing_mode" => "msg.932d9bd02a2eadec",
        "api_version" => "msg.6feb88eca683e5e1",
        "organization" => "msg.3ca614ad8576845f",
        "root_namespace" => "msg.d3689f4c5659afd2",
        "root_namespace_id" => "msg.260300296c636553",
        "namespace_id" => "msg.3536b00b4bcb0e4b",
        "project_id" => "msg.5087486356329d9e",
        "instance" => "msg.52a5bdad799c7951",
        "scope" => "msg.b073f6c68ef87211",
        "env_reference" => "msg.2e1aae1d381468db",
        "external_profile" => "msg.fa8acbd6cd38bdf3",
        "cli_executable" => "msg.1ae20e42eb874d28",
        "effort" => "msg.6e0396a60c580179",
        "max_tokens" => "msg.9b8d185aabe0dbbd",
        "confirmation_threshold" => "msg.040a4ce8d923d747",
        "routing_policy" => "msg.796164e6233af81d",
        "legacy_provider" => "msg.f6dc5e114db315a9",
        "legacy_binding" => "msg.f12e4a118a517592",
        "manual_model" => "msg.10330c7ee10370c2",
        "discovery_mode" => "msg.144277567c50f881",
        "oauth_authorize_url" => "msg.72a3faca0cb9858a",
        "oauth_token_url" => "msg.4a2ace925ca93d2e",
        "oauth_device_url" => "msg.61a6feb2b2750bb1",
        "oauth_scope" => "msg.ad312f95c69c9752",
        "auth_client_approved" => "msg.c006856add5ffa7f",
        "external_source_path" => "msg.49500224efb21052",
        "endpoint_override" => "msg.e9544094c05ce89d",
        "product" => "msg.b6703482a3545918",
        "endpoint_host" => "msg.b0d5aa7820bd3f4c",
        "databricks_host" => "msg.22f23e438e027c49",
        "DATABRICKS_HOST" => "msg.22f23e438e027c49",
        "account_id" => "msg.4dd94416de51dc30",
        "accountId" => "msg.4dd94416de51dc30",
        "CLOUDFLARE_ACCOUNT_ID" => "msg.4dd94416de51dc30",
        "role_name" => "msg.b26dde1819c9fd22",
        "base_url" => "msg.b2ab03201ab82c87",
        "auth_style" => "msg.964f4b1869006dd9",
        "gateway_mode" => "msg.b60b86aa3bad1bb9",
        "app_code" => "msg.f12ce5f767ce9b88",
        "reasoning" => "msg.e48e5d9de4931cd0",
        "reasoning_effort" => "msg.6e0396a60c580179",
        "thinking_mode" => "msg.fc8c4e837384a743",
        "thinking_budget" => "msg.422e31770affb80c",
        "tags" => "msg.332521edfc3ee9da",
        "allow_fallbacks" => "msg.350c344eac59829c",
        "gatewayId" => "msg.9dc0cf1267b2a272",
        "gateway_id" => "msg.9dc0cf1267b2a272",
        "CLOUDFLARE_GATEWAY_ID" => "msg.9dc0cf1267b2a272",
        "AZURE_RESOURCE_NAME" => "msg.8b7c68bd4f925ec0",
        _ => return key,
    };
    crate::i18n::text(id)
}
fn cloud_summary(ui: &mut egui::Ui, profile: &ConnectionProfile) {
    let keys = match profile.provider_id.as_str() {
        "amazon-bedrock" => &["region", "account", "role", "sso_start_url"][..],
        "azure" => &[
            "resource",
            "deployment",
            "tenant",
            "client_id",
            "azure_audience",
            "subscription",
        ][..],
        "google-vertex" => &["project", "location", "publisher"][..],
        "sap-ai-core" => &["resource_group", "deployment", "service_endpoint"][..],
        _ => &["region", "project", "version"][..],
    };
    ui.group(|ui| {
        ui.heading(crate::i18n::text("msg.2ee3e6125252f015"));
        let columns = if form_columns(ui.available_width()) >= 2 {
            2
        } else {
            1
        };
        if columns == 2 {
            crate::ui_widgets::resizable_columns(ui, "ai-account-details", 2, |cells| {
                for (index, key) in keys.iter().enumerate() {
                    cells[index % 2].label(public_setting_label(key));
                    cells[index % 2].add(
                        egui::Label::new(
                            profile
                                .public_settings
                                .get(*key)
                                .map(String::as_str)
                                .unwrap_or("—"),
                        )
                        .wrap(),
                    );
                }
            });
        } else {
            for key in keys {
                ui.label(public_setting_label(key));
                ui.add(
                    egui::Label::new(
                        profile
                            .public_settings
                            .get(*key)
                            .map(String::as_str)
                            .unwrap_or("—"),
                    )
                    .wrap(),
                );
            }
        }
    });
}
fn right_button(ui: &mut egui::Ui, enabled: bool, label: &str) -> bool {
    ui.with_layout(
        egui::Layout::right_to_left(egui::Align::Min).with_main_wrap(true),
        |ui| {
            ui.add_enabled(enabled, egui::Button::new(label).wrap())
                .clicked()
        },
    )
    .inner
}
fn safe<T>(result: Result<T>) -> Result<T, String> {
    result.map_err(|error| format!("{error:#}"))
}
fn validate_do_draft(draft: &OAuthDraft) -> Result<()> {
    ensure!(
        draft.issuer.trim_end_matches('/') == "https://cloud.digitalocean.com"
            && draft.authorize == "https://cloud.digitalocean.com/v1/oauth/authorize"
            && draft.token == "https://cloud.digitalocean.com/v1/oauth/token"
            && draft.device.is_empty(),
        crate::i18n::text("msg.99c022418d4ae0fa")
    );
    ensure!(
        !draft.scope.is_empty()
            && draft.scope.len() <= 2048
            && !draft.scope.chars().any(char::is_control),
        crate::i18n::text("msg.9c8166374d7c005c")
    );
    Ok(())
}
fn digitalocean_registration_request(redirect: &Url) -> Result<HttpRequest> {
    ensure!(
        redirect.scheme() == "http"
            && redirect.host_str() == Some("127.0.0.1")
            && redirect.port().is_some()
            && redirect.path() == "/callback"
            && redirect.query().is_none()
            && redirect.fragment().is_none()
            && redirect.username().is_empty()
            && redirect.password().is_none(),
        crate::i18n::text("msg.2533ee5e002bf9a5")
    );
    let body = json!({"client_name":"QUASAR","redirect_uris":[redirect.as_str()],"token_endpoint_auth_method":"none","grant_types":["authorization_code","refresh_token"],"response_types":["code"]});
    let mut headers = HeaderMap::new();
    headers.insert("content-type", HeaderValue::from_static("application/json"));
    headers.insert("accept", HeaderValue::from_static("application/json"));
    Ok(HttpRequest {
        method: reqwest::Method::POST,
        url: Url::parse("https://cloud.digitalocean.com/v1/oauth/register")?,
        headers,
        body: serde_json::to_vec(&body)?,
        max_response_bytes: 64 * 1024,
    })
}
struct DoRegistration {
    client_id: String,
    access_token: Zeroizing<String>,
    management_uri: Url,
}
fn parse_digitalocean_registration(bytes: &[u8], redirect: &Url) -> Result<DoRegistration> {
    ensure!(
        bytes.len() <= 64 * 1024,
        crate::i18n::text("msg.c7b9752abb3c95bc")
    );
    let mut value: Value = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.9622ca497777b1f6")))?;
    let result = (|| -> Result<DoRegistration> {
        ensure!(
            value.get("error").is_none() && value.get("client_secret").is_none(),
            crate::i18n::text("msg.958ecf499c3d028b")
        );
        let id = value["client_id"]
            .as_str()
            .context(crate::i18n::text("msg.59e1e01fc6d8d468"))?;
        ensure!(
            !id.is_empty()
                && id.len() <= 512
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c)),
            crate::i18n::text("msg.a54bebc900501022")
        );
        ensure!(
            value["token_endpoint_auth_method"] == "none",
            crate::i18n::text("msg.91f289fe657475e4")
        );
        let redirects = value["redirect_uris"]
            .as_array()
            .context(crate::i18n::text("msg.e31536a91e7a2b5f"))?;
        ensure!(
            redirects.len() == 1 && redirects[0].as_str() == Some(redirect.as_str()),
            crate::i18n::text("msg.05cb22f76aa372f8")
        );
        let grants = value["grant_types"]
            .as_array()
            .context(crate::i18n::text("msg.5fa2901aaca0dc5f"))?;
        ensure!(
            grants.iter().any(|g| g == "authorization_code")
                && grants
                    .iter()
                    .all(|g| g == "authorization_code" || g == "refresh_token"),
            crate::i18n::text("msg.7a4b6e4e12463be9")
        );
        if let Some(types) = value.get("response_types") {
            ensure!(
                types == &json!(["code"]),
                crate::i18n::text("msg.1b86ae58b3e9da0e")
            );
        }
        let token = value["registration_access_token"]
            .as_str()
            .context(crate::i18n::text("msg.57dfd60b272b27ac"))?;
        ensure!(
            !token.is_empty() && token.len() <= 8192 && token.bytes().all(|c| c.is_ascii_graphic()),
            crate::i18n::text("msg.bebc764d29c4d8fb")
        );
        let uri = Url::parse(
            value["registration_client_uri"]
                .as_str()
                .context(crate::i18n::text("msg.d8b4106cc9d317ae"))?,
        )
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.0957c7063b4d6d28")))?;
        let expected = format!("https://cloud.digitalocean.com/v1/oauth/register/{id}");
        ensure!(
            uri.as_str() == expected,
            crate::i18n::text("msg.2e032b22e357f138")
        );
        Ok(DoRegistration {
            client_id: id.into(),
            access_token: Zeroizing::new(token.into()),
            management_uri: uri,
        })
    })();
    wipe_json(&mut value);
    result
}
fn form_request(endpoint: &Url, form: &str) -> HttpRequest {
    let mut headers = HeaderMap::new();
    headers.insert(
        "content-type",
        HeaderValue::from_static("application/x-www-form-urlencoded"),
    );
    HttpRequest {
        method: reqwest::Method::POST,
        url: endpoint.clone(),
        headers,
        body: form.as_bytes().to_vec(),
        max_response_bytes: 256 * 1024,
    }
}
fn kind_label(kind: &CredentialKind) -> &'static str {
    match kind {
        CredentialKind::ApiKey => crate::i18n::text("msg.1a976f5a5a68cb86"),
        CredentialKind::ClientSecret => crate::i18n::text("msg.2182cb34b54f0629"),
        CredentialKind::OAuthTokens => crate::i18n::text("msg.bb12c35eae384dfc"),
        CredentialKind::ServiceAccountJson => crate::i18n::text("msg.eeab0d5f55fd188f"),
        CredentialKind::SapServiceKey => crate::i18n::text("msg.d82a4f30796d299e"),
        CredentialKind::AwsSession => crate::i18n::text("msg.20ce63aa0d16f766"),
        CredentialKind::GatewayKeys => crate::i18n::text("msg.42c96cdf6c0ca3ec"),
        CredentialKind::SensitiveHeaders => crate::i18n::text("msg.c3170d9b61d5c432"),
    }
}
fn scope(profile: &ConnectionProfile) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&crate::ai_runtime::credential_binding(
            profile
        )?)?)
    ))
}
fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    ensure!(
        !cancel.load(Ordering::SeqCst),
        crate::i18n::text("msg.00cbde2e74dd1cfc")
    );
    Ok(())
}
fn random_id() -> Result<String> {
    let mut random = [0; 16];
    rand_core::RngCore::try_fill_bytes(&mut rand_core::OsRng, &mut random)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.f6f0e5c732c895f2")))?;
    Ok(format!(
        "ai-{}",
        random
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    ))
}
fn persist_credential(
    mut profile: ConnectionProfile,
    kind: CredentialKind,
    secret: Zeroizing<String>,
    access: bool,
    persist: bool,
    cancel: &AtomicBool,
) -> Result<Saved> {
    check_cancel(cancel)?;
    let mut connections = ConnectionStore::load()?;
    let current = connections
        .profiles
        .iter()
        .find(|p| p.id == profile.id)
        .context(crate::i18n::text("msg.bf3fe8330bd79ee4"))?;
    ensure!(
        current.revision == profile.revision,
        crate::i18n::text("msg.dda33b39e10ea280")
    );
    let binding = crate::ai_runtime::credential_binding(&profile)?;
    if access && crate::ai_runtime::credential_binding(current)? != binding {
        profile.credential_id = None;
    }
    let id = random_id()?;
    let memory = (!persist).then(|| secret.clone());
    let mut store = ai_credentials::Store::load()?;
    let generation = store.put(
        &id,
        &binding,
        kind.clone(),
        secret,
        if persist {
            Persistence::DpapiApproved
        } else {
            Persistence::MemoryOnly
        },
    )?;
    check_cancel(cancel)?;
    if access {
        profile.access_credential_id = Some(id.clone());
    } else {
        profile.credential_id = Some(id.clone());
        profile.access_credential_id = None;
    }
    let expected = profile.revision;
    connections.upsert(profile.clone(), Some(expected))?;
    connections.save()?;
    profile = connections
        .profiles
        .into_iter()
        .find(|p| p.id == profile.id)
        .context(crate::i18n::text("msg.ca22698537dc211f"))?;
    Ok(Saved {
        profile,
        binding,
        id,
        kind,
        generation,
        secret: memory,
        access,
    })
}
fn delete_credentials(
    mut profile: ConnectionProfile,
    memories: &BTreeMap<String, MemoryCredential>,
    cancel: &AtomicBool,
) -> Result<(ConnectionProfile, Vec<String>)> {
    check_cancel(cancel)?;
    let mut connections = ConnectionStore::load()?;
    let current = connections
        .profiles
        .iter()
        .find(|p| p.id == profile.id)
        .context(crate::i18n::text("msg.bf3fe8330bd79ee4"))?;
    ensure!(
        current.revision == profile.revision,
        crate::i18n::text("msg.410640183a1084e8")
    );
    let ids = [
        profile.credential_id.take(),
        profile.access_credential_id.take(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    let mut store = ai_credentials::Store::load()?;
    let binding = crate::ai_runtime::credential_binding(&profile)?;
    let mut owned = Vec::new();
    for id in &ids {
        let persisted = store.get(id, &binding)?.is_some();
        if let Some(memory) = memories.get(id) {
            ensure!(
                memory.binding == binding,
                crate::i18n::text("msg.c0a53a2c05d9322d")
            );
            owned.push(id.clone());
        } else if persisted {
            owned.push(id.clone());
        }
    }
    let expected = profile.revision;
    connections.upsert(profile.clone(), Some(expected))?;
    connections.save()?;
    for id in &owned {
        store.remove(id)?;
    }
    profile = connections
        .profiles
        .into_iter()
        .find(|p| p.id == profile.id)
        .context(crate::i18n::text("msg.bf3fe8330bd79ee4"))?;
    Ok((profile, owned))
}
fn load_secret(
    profile: &ConnectionProfile,
    access: bool,
    memories: &BTreeMap<String, MemoryCredential>,
    store: &ai_credentials::Store,
) -> Result<Option<MemoryCredential>> {
    let id = if access {
        profile
            .access_credential_id
            .as_ref()
            .or(profile.credential_id.as_ref())
    } else {
        profile.credential_id.as_ref()
    };
    let binding = crate::ai_runtime::credential_binding(profile)?;
    let Some(id) = id else {
        if profile.auth == AuthMethod::EnvReference {
            let kind = crate::ai_runtime::credential_kind(profile);
            let reference = profile
                .public_settings
                .get("env_reference")
                .context(crate::i18n::text("msg.16839100cd47d7db"))?;
            return Ok(Some(MemoryCredential {
                binding,
                secret: ai_credentials::read_selected_env(reference, &kind)?,
                generation: 0,
                kind,
            }));
        }
        return Ok(None);
    };
    if let Some(secret) = memories.get(id) {
        ensure!(
            secret.binding == binding,
            crate::i18n::text("msg.c0a53a2c05d9322d")
        );
        return Ok(Some(secret.clone()));
    }
    Ok(store.get(id, &binding)?.map(|s| MemoryCredential {
        binding,
        secret: s.secret,
        generation: s.generation,
        kind: s.kind,
    }))
}
fn generations(
    profile: &ConnectionProfile,
    memories: &BTreeMap<String, MemoryCredential>,
    store: &ai_credentials::Store,
) -> (u64, u64) {
    let generation = |id: Option<&String>| {
        id.map(|id| {
            memories
                .get(id)
                .map(|s| s.generation)
                .unwrap_or_else(|| store.generation(id))
        })
        .unwrap_or(0)
    };
    (
        generation(profile.credential_id.as_ref()),
        generation(profile.access_credential_id.as_ref()),
    )
}
fn restricted(profile: &ConnectionProfile) -> Option<&'static str> {
    match profile.auth {
        AuthMethod::ChatGpt | AuthMethod::LegacyCodex => {
            Some(crate::i18n::text("msg.12ed38bd6a8103f2"))
        }
        AuthMethod::ConsoleDevice => Some(crate::i18n::text("msg.642c99dd5147be16")),
        AuthMethod::AzureCli => Some(crate::i18n::text("msg.517adf584241aeb3")),
        AuthMethod::ExternalCli => Some(crate::i18n::text("msg.bcfad7ce3dbfa800")),
        _ => None,
    }
}

fn prepare_auth(
    mut profile: ConnectionProfile,
    draft: Option<OAuthDraft>,
    memories: BTreeMap<String, MemoryCredential>,
    persist: bool,
    cancel: &AtomicBool,
) -> Result<Prepared> {
    check_cancel(cancel)?;
    let store = ai_credentials::Store::load()?;
    let expected_revision = profile.revision;
    let (source_generation, access_generation) = generations(&profile, &memories, &store);
    let source = if matches!(
        profile.provider_id.as_str(),
        "watsonx" | "sap-ai-core" | "google-vertex" | "azure" | "gitlab" | "amazon-bedrock"
    ) {
        load_secret(&profile, false, &memories, &store)?
    } else {
        None
    };
    let identity = CloudIdentity {
        connection_id: profile.id.clone(),
        account_scope: scope(&profile)?,
        credential_generation: source_generation,
        revision: profile.revision,
    };
    let get = |key: &str| {
        profile
            .public_settings
            .get(key)
            .cloned()
            .context(crate::i18n::text("msg.2bb4533a552ff6da"))
    };
    let task = match profile.provider_id.as_str() {
        "gitlab" if profile.auth == AuthMethod::GitLabPat || source.is_some() => {
            let source = source.context(crate::i18n::text("msg.506dab81c220df46"))?;
            let instance = get("instance")?;
            let gateway = get("gitlab_gateway")?;
            crate::ai_gitlab::gateway_base(&gateway)?;
            let root = get("root_namespace_id")?;
            Task::GitLabDirect {
                request: crate::ai_gitlab::direct_access_request(&instance)?,
                source,
                gateway,
                root,
            }
        }
        "digitalocean"
            if draft
                .as_ref()
                .is_some_and(|draft| draft.client.trim().is_empty()) =>
        {
            let draft = draft.context(crate::i18n::text("msg.40b0094bfbb4a786"))?;
            validate_do_draft(&draft)?;
            ensure!(draft.approved, crate::i18n::text("msg.7369b55b9332fa9e"));
            Task::DigitalOceanRegister { scope: draft.scope }
        }
        "watsonx" => Task::Cloud {
            request: ai_cloud_auth::ibm_iam(
                &source
                    .context(crate::i18n::text("msg.08695cdce41e35c9"))?
                    .secret,
                identity,
            )?,
            impersonation: None,
        },
        "sap-ai-core" => {
            let source = source.context(crate::i18n::text("msg.d2f4058da193b509"))?;
            let expected = ai_cloud_auth::sap_connection_endpoints(
                &source.secret,
                &profile.endpoint,
                profile.public_settings.get("issuer").map(String::as_str),
            )?;
            Task::Cloud {
                request: ai_cloud_auth::sap_client_credentials(
                    &source.secret,
                    &expected,
                    identity,
                )?,
                impersonation: None,
            }
        }
        "google-vertex" => {
            if let Some(id) = &profile.access_credential_id {
                ensure!(
                    store.is_persisted(id) == persist,
                    crate::i18n::text("msg.86bb8867d557101f")
                );
            }
            let mut source = source.context(crate::i18n::text("msg.7b73edeb071bc6fc"))?;
            if let Some(access) = load_secret(&profile, true, &memories, &store)?
                .filter(|s| s.kind == CredentialKind::OAuthTokens)
            {
                let mut adc: Value = serde_json::from_str(&source.secret)
                    .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.ffdc824992ae1305")))?;
                let mut tokens: Value = serde_json::from_str(&access.secret)
                    .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.c75d0ef46d89d392")))?;
                if adc["type"] == "authorized_user" && adc["qzartec_managed_refresh"] != true {
                    if let Some(refresh) = tokens["refresh_token"].as_str() {
                        adc["refresh_token"] = json!(refresh);
                        source.secret = Zeroizing::new(serde_json::to_string(&adc)?);
                    }
                }
                wipe_json(&mut adc);
                wipe_json(&mut tokens);
            }
            let project = get("project")?;
            let endpoints = ai_cloud_auth::inspect_google_adc(&source.secret, &project)?;
            Task::Adc {
                source: source.secret,
                project,
                token_url: endpoints.token_url,
                subject_file: endpoints.subject_file,
                impersonation: endpoints.impersonation_url,
            }
        }
        "azure" => {
            ensure!(
                profile.auth == AuthMethod::ClientCredentials,
                crate::i18n::text("msg.fc6f57cf14cd31df")
            );
            let audience = match get("azure_audience")
                .unwrap_or_else(|_| "foundry".into())
                .as_str()
            {
                "foundry" => ai_cloud_auth::AzureAudience::Foundry,
                "cognitive" => ai_cloud_auth::AzureAudience::Cognitive,
                "management" => ai_cloud_auth::AzureAudience::Management,
                _ => bail!(crate::i18n::text("msg.69f3fda4dc3015df")),
            };
            Task::Cloud {
                request: ai_cloud_auth::entra_client_credentials(
                    &get("tenant")?,
                    &get("client_id")?,
                    &source
                        .context(crate::i18n::text("msg.8620766a0e3a7f50"))?
                        .secret,
                    audience,
                    identity,
                )?,
                impersonation: None,
            }
        }
        "amazon-bedrock" if profile.auth == AuthMethod::AwsProfile => {
            let source = source.context(crate::i18n::text("msg.e71b5e1c90bafc4e"))?;
            ensure!(
                source.kind == CredentialKind::AwsSession,
                crate::i18n::text("msg.fd00b8a1dceaa6a3")
            );
            let source = ai_cloud_auth::AwsSession::from_json(&source.secret)?;
            let region = get("region")?;
            ai_cloud_auth::aws_assume_role_destination(&region)?;
            Task::AwsAssumeRole {
                region,
                role: get("role_arn")?,
                session_name: profile
                    .public_settings
                    .get("role_session_name")
                    .cloned()
                    .unwrap_or_else(|| "qzartec-terminal".into()),
                source,
            }
        }
        "amazon-bedrock" => {
            ensure!(
                profile.auth == AuthMethod::AwsSso,
                crate::i18n::text("msg.a1c3c6212815f002")
            );
            let region = get("sso_region").or_else(|_| get("region"))?;
            let start_url = Url::parse(&get("sso_start_url")?)
                .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.3525fad537171ac8")))?;
            Task::AwsSso {
                profile: ai_cloud_auth::AwsSsoProfile {
                    region,
                    start_url,
                    account_id: get("account")?,
                    role_name: get("role")?,
                },
            }
        }
        _ => {
            let mut registration_source = if profile.provider_id == "digitalocean" {
                load_secret(&profile, false, &memories, &store)
                    .ok()
                    .flatten()
                    .filter(|source| source.kind == CredentialKind::ClientSecret)
            } else {
                None
            };
            let registration_persisted = profile
                .credential_id
                .as_ref()
                .is_some_and(|id| store.is_persisted(id));
            let client = draft
                .context(crate::i18n::text("msg.50705830472f8caf"))?
                .apply(&mut profile)?;
            if let Some(source) = &registration_source {
                let mut value: Value = serde_json::from_str(&source.secret)
                    .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.9255fdb81e070179")))?;
                let matches = value["client_id"].as_str() == Some(&client.client_id);
                wipe_json(&mut value);
                if !matches {
                    registration_source = None;
                }
            }
            let device = profile
                .public_settings
                .get("oauth_device_url")
                .filter(|s| !s.is_empty())
                .map(|s| {
                    Url::parse(s)
                        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.cf4f5bc0699ac3e0")))
                })
                .transpose()?;
            if let Some(device) = &device {
                ai_transport::canonical_destination(device)?;
                ensure!(
                    device.origin() == client.issuer.origin(),
                    crate::i18n::text("msg.9602869e02987092")
                );
            }
            let entitlement = if profile.provider_id == "github-copilot" {
                let issuer = client
                    .issuer
                    .host_str()
                    .context(crate::i18n::text("msg.bcf4b9e978ba39e2"))?;
                let host = if issuer == "github.com" {
                    "api.github.com".into()
                } else {
                    format!("api.{issuer}")
                };
                Some(Url::parse(&format!(
                    "https://{host}/copilot_internal/user"
                ))?)
            } else {
                None
            };
            let identity_url = entitlement.as_ref().map(|url| {
                let mut user = url.clone();
                user.set_path("/user");
                user
            });
            Task::OAuth {
                client,
                device,
                poe: profile.provider_id == "poe",
                entitlement,
                identity_url,
                registration_source,
                registration_persisted,
            }
        }
    };
    let destinations = match &task {
        Task::AwsAssumeRole { region, .. } => {
            vec![ai_cloud_auth::aws_assume_role_destination(region)?.to_string()]
        }
        Task::GitLabDirect { request, .. } => vec![request.url.to_string()],
        Task::DigitalOceanRegister { .. } => {
            vec!["https://cloud.digitalocean.com/v1/oauth/register".into()]
        }
        Task::Adc {
            token_url,
            impersonation,
            ..
        } => {
            let mut urls = vec![token_url.to_string()];
            if let Some(url) = impersonation {
                urls.push(url.to_string());
            }
            urls
        }
        Task::Cloud {
            request,
            impersonation,
        } => {
            let mut v = vec![request.destination().to_string()];
            if let Some(url) = impersonation {
                v.push(url.to_string());
            }
            v
        }
        Task::AwsSso { profile } => {
            let mut v = vec![ai_cloud_auth::aws_sso_register_request(&profile.region)?
                .url
                .to_string()];
            for path in ["device_authorization", "token"] {
                v.push(format!(
                    "https://oidc.{}.amazonaws.com/{path}",
                    profile.region
                ));
            }
            let mut role = Url::parse(&format!(
                "https://portal.sso.{}.amazonaws.com/federation/credentials",
                profile.region
            ))?;
            role.query_pairs_mut()
                .append_pair("account_id", &profile.account_id)
                .append_pair("role_name", &profile.role_name);
            ai_transport::canonical_destination(&role)?;
            v.push(role.to_string());
            v
        }
        Task::OAuth {
            client,
            device,
            entitlement,
            ..
        } => {
            let mut v = vec![client.token.to_string()];
            if let Some(url) = device {
                v.push(url.to_string());
            }
            if let Some(url) = entitlement {
                v.push(url.to_string());
            }
            v
        }
        Task::CopilotIdentity { request, .. } | Task::Discovery { request, .. } => {
            vec![request.url.to_string()]
        }
        Task::Refresh { client, .. } => vec![client.token.to_string()],
    };
    Ok(Prepared {
        account_scope: scope(&profile)?,
        profile,
        expected_revision,
        source_generation,
        access_generation,
        task,
        approvals: vec![Approval {
            operation: Operation::Authentication,
            destinations,
        }],
        persist,
        memory_ids: memories.keys().cloned().collect(),
    })
}

fn prepare_refresh(
    mut profile: ConnectionProfile,
    draft: Option<OAuthDraft>,
    memories: BTreeMap<String, MemoryCredential>,
    persist: bool,
    cancel: &AtomicBool,
) -> Result<Prepared> {
    check_cancel(cancel)?;
    if profile.provider_id == "digitalocean" {
        ensure!(
            profile.public_settings.contains_key("account"),
            crate::i18n::text("msg.33dd8f2ff58a2ffa")
        );
    }
    ensure!(
        profile.provider_id != "poe"
            && !matches!(
                profile.provider_id.as_str(),
                "watsonx" | "sap-ai-core" | "google-vertex" | "azure" | "amazon-bedrock"
            ),
        crate::i18n::text("msg.4a8064cb8d162f46")
    );
    let store = ai_credentials::Store::load()?;
    let access = profile.provider_id != "gitlab";
    let id = (if access {
        profile.access_credential_id.clone()
    } else {
        profile.credential_id.clone()
    })
    .context(crate::i18n::text("msg.9de4b051216cb933"))?;
    ensure!(
        store.is_persisted(&id) == persist,
        crate::i18n::text("msg.07e51bf272148d59")
    );
    let secret = load_secret(&profile, access, &memories, &store)?
        .context(crate::i18n::text("msg.1945383297d67f50"))?;
    ensure!(
        secret.kind == CredentialKind::OAuthTokens,
        crate::i18n::text("msg.86d660a656887366")
    );
    let mut value: Value = serde_json::from_str(&secret.secret)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.ceca7ba97d0ae78d")))?;
    let result = (|| -> Result<(OAuthClient, Zeroizing<String>, Option<CopilotRefreshMetadata>)> {
        let client = draft
            .context(crate::i18n::text("msg.50705830472f8caf"))?
            .apply(&mut profile)?;
        ensure!(
            crate::ai_runtime::credential_binding(&profile)? == secret.binding,
            crate::i18n::text("msg.7277f42a297c1474")
        );
        ensure!(
            value["client_id"].as_str() == Some(&client.client_id)
                && value["issuer"].as_str() == Some(client.issuer.as_str()),
            crate::i18n::text("msg.29b2c8271e4c8ce6")
        );
        let copilot_meta = if profile.provider_id == "github-copilot" {
            Some(extract_copilot_refresh_metadata(&value, &profile)?)
        } else {
            None
        };
        let refresh = value["refresh_token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context(crate::i18n::text("msg.30ebc8c25efd07ab"))?;
        Ok((client, Zeroizing::new(refresh.to_owned()), copilot_meta))
    })();
    wipe_json(&mut value);
    let (client, refresh, copilot_meta) = result?;
    let (source_generation, access_generation) = generations(&profile, &memories, &store);
    let destination = client.token.to_string();
    let expected_revision = profile.revision;
    Ok(Prepared {
        account_scope: scope(&profile)?,
        profile,
        expected_revision,
        source_generation,
        access_generation,
        task: Task::Refresh {
            client,
            refresh,
            credential_id: id,
            expected_generation: secret.generation,
            copilot_meta,
        },
        approvals: vec![Approval {
            operation: Operation::Authentication,
            destinations: vec![destination],
        }],
        persist,
        memory_ids: memories.keys().cloned().collect(),
    })
}
fn refresh_lock(id: &str, lease: &RequestLease, cancel: &AtomicBool) -> Result<std::fs::File> {
    refresh_file_lock(id, || {
        check_cancel(cancel)?;
        lease.check()
    })
}
fn refresh_file_lock(id: &str, mut check: impl FnMut() -> Result<()>) -> Result<std::fs::File> {
    let hash = format!("{:x}", Sha256::digest(id.as_bytes()));
    let path = crate::storage::path(&format!("ai-refresh-{hash}.lock"))?;
    std::fs::create_dir_all(
        path.parent()
            .context(crate::i18n::text("msg.e7905590da1034aa"))?,
    )?;
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        check()?;
        match fs2::FileExt::try_lock_exclusive(&lock) {
            Ok(()) => return Ok(lock),
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    || error.raw_os_error() == fs2::lock_contended_error().raw_os_error() =>
            {
                ensure!(
                    Instant::now() < deadline,
                    crate::i18n::text("msg.abed96780bf1ed0b")
                );
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => return Err(error.into()),
        }
    }
}
#[derive(Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct RefreshAttemptRecord {
    version: u8,
    connection_digest: String,
    credential_digest: String,
    binding_digest: String,
    expected_generation: u64,
    attempt_id: String,
    committed_generation: Option<u64>,
}
#[derive(Clone)]
struct RefreshAttempt {
    path: PathBuf,
    record: RefreshAttemptRecord,
    snapshot: Vec<u8>,
}
fn refresh_digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn read_refresh_attempt(path: &std::path::Path) -> Result<Option<Vec<u8>>> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        metadata.is_file() && !metadata.file_type().is_symlink() && metadata.len() <= 4096,
        crate::i18n::text("msg.be906f7edf6cf7e9")
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            metadata.file_attributes() & 0x400 == 0,
            crate::i18n::text("msg.f8b32545e4a1ac8f")
        );
    }
    let mut bytes = Vec::new();
    use std::io::Read;
    std::fs::File::open(path)?
        .take(4097)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 4096,
        crate::i18n::text("msg.9f539620b3eeab85")
    );
    Ok(Some(bytes))
}
fn decode_refresh_attempt(bytes: &[u8]) -> Result<RefreshAttemptRecord> {
    let record: RefreshAttemptRecord = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.10e6e2ac3ed79994")))?;
    let digest = |v: &str| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit());
    ensure!(
        record.version == 1
            && digest(&record.connection_digest)
            && digest(&record.credential_digest)
            && digest(&record.binding_digest)
            && record.expected_generation > 0
            && record.expected_generation < u64::MAX
            && record.attempt_id.len() <= 128
            && record.attempt_id.len() >= 16
            && record
                .attempt_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        crate::ai_runtime::RuntimePhrase("msg.298d97875bbb7072")
    );
    ensure!(
        record
            .committed_generation
            .is_none_or(|generation| generation == record.expected_generation + 1),
        crate::i18n::text("msg.cd7bca88344da9fd")
    );
    Ok(record)
}
impl RefreshAttempt {
    fn begin(profile: &ConnectionProfile, id: &str, expected: u64, persist: bool) -> Result<Self> {
        ensure!(
            expected > 0 && expected < u64::MAX,
            crate::i18n::text("msg.519dfc7d1a7ca366")
        );
        let binding = crate::ai_runtime::credential_binding(profile)?;
        let connection_digest = refresh_digest(profile.id.as_bytes());
        let credential_digest = refresh_digest(id.as_bytes());
        let binding_digest = refresh_digest(&serde_json::to_vec(&binding)?);
        let root = crate::storage::path("")?.canonicalize()?;
        let path = root.join(format!("ai-refresh-{credential_digest}.attempt-v1.json"));
        ensure!(
            path.parent() == Some(root.as_path()),
            crate::i18n::text("msg.a52adf5a053b5070")
        );
        let previous = read_refresh_attempt(&path)?;
        if let Some(bytes) = &previous {
            let old = decode_refresh_attempt(bytes)?;
            ensure!(
                old.connection_digest == connection_digest
                    && old.credential_digest == credential_digest
                    && old.binding_digest == binding_digest,
                crate::i18n::text("msg.46bb37bf48b2093f")
            );
            ensure!(
                old.expected_generation < expected,
                crate::i18n::text("msg.0cf890428fddbdd4")
            );
            let store = ai_credentials::Store::load()?;
            let durable = store.generation(id) == expected && store.get(id, &binding)?.is_some();
            ensure!(
                durable || (!persist && old.committed_generation == Some(expected)),
                crate::i18n::text("msg.b635f393db5f28f7")
            );
        }
        let record = RefreshAttemptRecord {
            version: 1,
            connection_digest,
            credential_digest,
            binding_digest,
            expected_generation: expected,
            attempt_id: random_id()?,
            committed_generation: None,
        };
        let new = previous.is_none();
        let mut attempt = Self {
            path,
            record,
            snapshot: previous.unwrap_or_default(),
        };
        attempt.write(new)?;
        Ok(attempt)
    }
    fn write(&mut self, new: bool) -> Result<()> {
        use std::io::Write;
        let current = read_refresh_attempt(&self.path)?;
        ensure!(
            if new {
                current.is_none()
            } else {
                current.as_deref() == Some(self.snapshot.as_slice())
            },
            crate::i18n::text("msg.e82eacfbefebaa5c")
        );
        let bytes = serde_json::to_vec(&self.record)?;
        ensure!(
            bytes.len() <= 4096,
            crate::i18n::text("msg.a255263319152431")
        );
        let mut file = tempfile::NamedTempFile::new_in(
            self.path
                .parent()
                .context(crate::i18n::text("msg.d9ee6f9ef970023d"))?,
        )?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        if new {
            file.persist_noclobber(&self.path).map_err(|e| e.error)?;
        } else {
            file.persist(&self.path).map_err(|e| e.error)?;
        }
        ensure!(
            read_refresh_attempt(&self.path)?.as_deref() == Some(bytes.as_slice()),
            crate::i18n::text("msg.0da63f363982bf8d")
        );
        self.snapshot = bytes;
        Ok(())
    }
    fn check_current(&self) -> Result<()> {
        let bytes =
            read_refresh_attempt(&self.path)?.context(crate::i18n::text("msg.6e1abc2a42003fd2"))?;
        let current = decode_refresh_attempt(&bytes)?;
        let mut expected = self.record.clone();
        expected.committed_generation = current.committed_generation;
        ensure!(
            current == expected,
            crate::i18n::text("msg.0349f80fba531948")
        );
        Ok(())
    }
    fn commit(&mut self, generation: u64) -> Result<()> {
        let bytes =
            read_refresh_attempt(&self.path)?.context(crate::i18n::text("msg.ce810d00c1d4ee9e"))?;
        let current = decode_refresh_attempt(&bytes)?;
        let mut expected = self.record.clone();
        expected.committed_generation = current.committed_generation;
        ensure!(
            current == expected,
            crate::i18n::text("msg.f3e34e1e410655f5")
        );
        ensure!(
            generation == self.record.expected_generation + 1,
            crate::i18n::text("msg.ddec3190568d2632")
        );
        self.record = current;
        self.snapshot = bytes;
        if self.record.committed_generation == Some(generation) {
            return Ok(());
        }
        self.record.committed_generation = Some(generation);
        self.write(false)
    }
}
#[derive(Clone)]
struct PendingRefreshSave {
    profile: ConnectionProfile,
    id: String,
    expected: u64,
    payload: Zeroizing<String>,
    persist: bool,
    attempt: RefreshAttempt,
    deadline: Instant,
}
enum PendingLocalSave {
    OAuth(PendingRefreshSave),
    Adc(PendingAdcSave),
}
impl PendingLocalSave {
    fn deadline(&self) -> Instant {
        match self {
            Self::OAuth(p) => p.deadline,
            Self::Adc(p) => p.deadline,
        }
    }
    fn recover(self, cancel: &AtomicBool) -> Result<Completed> {
        match self {
            Self::OAuth(p) => recover_refreshed(p, cancel),
            Self::Adc(p) => recover_adc(p, cancel),
        }
    }
}
#[derive(Clone)]
struct PendingAdcSave {
    profile: ConnectionProfile,
    source_id: String,
    source_generation: u64,
    source_payload: Zeroizing<String>,
    source_persisted: bool,
    access_id: String,
    access_generation: u64,
    access_payload: Option<Zeroizing<String>>,
    access_persisted: bool,
    attempt: RefreshAttempt,
    deadline: Instant,
}
impl PendingAdcSave {
    fn new(
        profile: ConnectionProfile,
        source: Zeroizing<String>,
        source_generation: u64,
        source_persisted: bool,
        access_generation: u64,
        payload: Zeroizing<String>,
        access_persisted: bool,
        reserved_access_id: Option<String>,
        attempt: RefreshAttempt,
    ) -> Result<Self> {
        let source_id = profile
            .credential_id
            .clone()
            .context(crate::i18n::text("msg.bffc0cc85898d4db"))?;
        let access_id = reserved_access_id
            .or_else(|| profile.access_credential_id.clone())
            .map(Ok)
            .unwrap_or_else(random_id)?;
        let mut source_value: Value = serde_json::from_str(&source)
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.9f323185fb3526bd")))?;
        let mut access_value: Value = serde_json::from_str(&payload)
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.2b988def2a9db767")))?;
        let result = (|| -> Result<Zeroizing<String>> {
            ensure!(
                source_value["type"] == "authorized_user",
                crate::i18n::text("msg.8202327f188c7897")
            );
            if let Some(rotated) = access_value["refresh_token"].as_str() {
                source_value["refresh_token"] = json!(rotated);
            }
            source_value["qzartec_managed_refresh"] = json!(true);
            Ok(Zeroizing::new(serde_json::to_string(&source_value)?))
        })();
        wipe_json(&mut source_value);
        wipe_json(&mut access_value);
        Ok(Self {
            profile,
            source_id,
            source_generation,
            source_payload: result?,
            source_persisted,
            access_id,
            access_generation,
            access_payload: Some(payload),
            access_persisted,
            attempt,
            deadline: Instant::now() + Duration::from_secs(600),
        })
    }
}
fn save_adc_slot(
    store: &mut ai_credentials::Store,
    id: &str,
    binding: &CredentialBinding,
    kind: CredentialKind,
    expected: u64,
    payload: &Zeroizing<String>,
    persist: bool,
    cancel: &AtomicBool,
) -> Result<u64> {
    check_cancel(cancel)?;
    let result_generation = expected
        .checked_add(1)
        .context(crate::i18n::text("msg.b89cf143de0c93cb"))?;
    let actual = store.generation(id);
    if !persist {
        ensure!(
            !store.is_persisted(id) && (actual == 0 || actual == expected),
            crate::i18n::text("msg.c31f5a039a6c7134")
        );
        return Ok(result_generation);
    }
    if actual == result_generation {
        let value = store
            .get(id, binding)?
            .context(crate::i18n::text("msg.290d5b07383aafa3"))?;
        use subtle::ConstantTimeEq;
        ensure!(
            store.is_persisted(id)
                && value.kind == kind
                && bool::from(value.secret.as_bytes().ct_eq(payload.as_bytes())),
            crate::i18n::text("msg.d157a7dd4c43c9b0")
        );
        return Ok(result_generation);
    }
    ensure!(
        actual == expected && (expected == 0 || store.is_persisted(id)),
        crate::i18n::text("msg.3e202fb4ce25af6f")
    );
    if expected > 0 {
        let old = store
            .get(id, binding)?
            .context(crate::i18n::text("msg.8cf43acc58b3fe7a"))?;
        ensure!(old.kind == kind, crate::i18n::text("msg.8a5f5ce5f809ee84"));
    }
    ensure!(
        store.put(
            id,
            binding,
            kind,
            payload.clone(),
            Persistence::DpapiApproved
        )? == result_generation,
        crate::i18n::text("msg.5f7994ee58ae474c")
    );
    Ok(result_generation)
}


fn save_adc_pending(pending: &mut PendingAdcSave, cancel: &AtomicBool) -> Result<Completed> {
    check_cancel(cancel)?;
    ensure!(
        Instant::now() < pending.deadline,
        crate::i18n::text("msg.0e418d2b0afd1a92")
    );
    pending.attempt.check_current()?;
    let mut connections = ConnectionStore::load()?;
    let current = connections
        .profiles
        .iter()
        .find(|p| p.id == pending.profile.id)
        .context(crate::i18n::text("msg.a7c6017cfce71d24"))?
        .clone();
    let binding = crate::ai_runtime::credential_binding(&pending.profile)?;
    let mut intended = pending.profile.clone();
    if pending.access_payload.is_some() {
        intended.access_credential_id = Some(pending.access_id.clone());
    }
    intended.revision = intended
        .revision
        .checked_add(1)
        .context(crate::i18n::text("msg.d66bba453379db74"))?;
    ensure!(
        current == pending.profile || current == intended,
        crate::i18n::text("msg.9099da33082a8ff9")
    );
    let mut store = ai_credentials::Store::load()?;
    let source_generation = save_adc_slot(
        &mut store,
        &pending.source_id,
        &binding,
        CredentialKind::ServiceAccountJson,
        pending.source_generation,
        &pending.source_payload,
        pending.source_persisted,
        cancel,
    )?;
    
    let access_generation = if let Some(payload) = &pending.access_payload {
        Some(save_adc_slot(
            &mut store,
            &pending.access_id,
            &binding,
            CredentialKind::OAuthTokens,
            pending.access_generation,
            payload,
            pending.access_persisted,
            cancel,
        )?)
    } else {
        None
    };
    
    if current != intended {
        let mut updated = current.clone();
        updated.access_credential_id = intended.access_credential_id.clone();
        connections.upsert(updated, Some(current.revision))?;
        connections.save()?;
    }
    
    pending.attempt.commit(source_generation)?;
    let mut secrets = Vec::new();
    if !pending.source_persisted {
        secrets.push(MemorySecret {
            credential_id: pending.source_id.clone(),
            binding: binding.clone(),
            kind: CredentialKind::ServiceAccountJson,
            generation: source_generation,
            secret: pending.source_payload.clone(),
            access: false,
        });
    }
    if let Some((payload, generation)) = pending
        .access_payload
        .as_ref()
        .zip(access_generation)
        .filter(|_| !pending.access_persisted)
    {
        secrets.push(MemorySecret {
            credential_id: pending.access_id.clone(),
            binding,
            kind: CredentialKind::OAuthTokens,
            generation,
            secret: payload.clone(),
            access: true,
        });
    }
    Ok(if pending.access_payload.is_some() {
        Completed::Bundle {
            profile: intended,
            secrets,
        }
    } else {
        Completed::AdcSourceSaved {
            profile: intended,
            secrets,
        }
    })
}
fn finish_rotating_adc(
    mut pending: PendingAdcSave,
    downstream: impl FnOnce() -> Result<Zeroizing<String>>,
    cancel: &AtomicBool,
) -> Result<Completed> {
    pending.access_payload = None;
    match downstream() {
        Ok(payload) => pending.access_payload = Some(payload),
        Err(_) => {
            check_cancel(cancel)?;
            return Ok(Completed::AdcNeedsSave(pending));
        }
    }
    match save_adc_pending(&mut pending, cancel) {
        Ok(completed) => Ok(completed),
        Err(_) => {
            check_cancel(cancel)?;
            Ok(Completed::AdcNeedsSave(pending))
        }
    }
}
fn recover_adc(mut pending: PendingAdcSave, cancel: &AtomicBool) -> Result<Completed> {
    check_cancel(cancel)?;
    ensure!(
        Instant::now() < pending.deadline,
        crate::i18n::text("msg.0e418d2b0afd1a92")
    );
    let _lock = match refresh_file_lock(&pending.source_id, || check_cancel(cancel)) {
        Ok(lock) => lock,
        Err(_) => {
            check_cancel(cancel)?;
            return Ok(Completed::AdcNeedsSave(pending));
        }
    };
    let bytes = match read_refresh_attempt(&pending.attempt.path) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => bail!(crate::i18n::text("msg.7d07b60254cf5899")),
        Err(_) => return Ok(Completed::AdcNeedsSave(pending)),
    };
    let record = decode_refresh_attempt(&bytes)?;
    let mut expected = pending.attempt.record.clone();
    expected.committed_generation = record.committed_generation;
    ensure!(
        record == expected,
        crate::i18n::text("msg.a0a08ef007f19021")
    );
    match save_adc_pending(&mut pending, cancel) {
        Ok(completed) => Ok(completed),
        Err(_) => {
            check_cancel(cancel)?;
            Ok(Completed::AdcNeedsSave(pending))
        }
    }
}
fn recover_refreshed(mut pending: PendingRefreshSave, cancel: &AtomicBool) -> Result<Completed> {
    ensure!(
        Instant::now() < pending.deadline,
        crate::i18n::text("msg.89e62f893791c299")
    );
    check_cancel(cancel)?;
    let _lock = match refresh_file_lock(&pending.id, || check_cancel(cancel)) {
        Ok(lock) => lock,
        Err(error) => {
            check_cancel(cancel)?;
            let _ = error;
            return Ok(Completed::RefreshNeedsSave(pending));
        }
    };
    let bytes = match read_refresh_attempt(&pending.attempt.path) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => bail!(crate::i18n::text("msg.6e1abc2a42003fd2")),
        Err(_) => return Ok(Completed::RefreshNeedsSave(pending)),
    };
    let record = decode_refresh_attempt(&bytes)?;
    let mut expected = pending.attempt.record.clone();
    expected.committed_generation = record.committed_generation;
    ensure!(
        record == expected,
        crate::i18n::text("msg.36dc90f3ff39de39")
    );
    let recovered = (|| -> Result<Saved> {
        let mut connections = ConnectionStore::load()?;
        let current = connections
            .profiles
            .iter()
            .find(|p| p.id == pending.profile.id)
            .context(crate::i18n::text("msg.4811b958f584bbd3"))?
            .clone();
        let binding = crate::ai_runtime::credential_binding(&pending.profile)?;
        ensure!(
            crate::ai_runtime::credential_binding(&current)? == binding
                && (if current.provider_id == "gitlab" {
                    current.credential_id.as_ref()
                } else {
                    current.access_credential_id.as_ref()
                }) == Some(&pending.id),
            crate::i18n::text("msg.87099c015ed91f50")
        );
        let generation = pending
            .expected
            .checked_add(1)
            .context(crate::i18n::text("msg.519dfc7d1a7ca366"))?;
        let store = ai_credentials::Store::load()?;
        let saved = if pending.persist && store.generation(&pending.id) == generation {
            let value = store
                .get(&pending.id, &binding)?
                .context(crate::i18n::text("msg.d9c26ccb16c06cee"))?;
            use subtle::ConstantTimeEq;
            ensure!(
                value.kind == CredentialKind::OAuthTokens
                    && bool::from(value.secret.as_bytes().ct_eq(pending.payload.as_bytes())),
                crate::i18n::text("msg.d5cbf56b75e30542")
            );
            check_cancel(cancel)?;
            connections.upsert(current.clone(), Some(current.revision))?;
            connections.save()?;
            let profile = connections
                .profiles
                .into_iter()
                .find(|p| p.id == current.id)
                .context(crate::i18n::text("msg.1a5ee499319a247c"))?;
            Saved {
                profile,
                binding,
                id: pending.id.clone(),
                kind: CredentialKind::OAuthTokens,
                generation,
                secret: None,
                access: current.provider_id != "gitlab",
            }
        } else {
            match persist_refreshed(
                current,
                &pending.id,
                pending.expected,
                pending.payload.clone(),
                pending.persist,
                cancel,
            ) {
                Ok(saved) => saved,
                Err(error) => return Err(error),
            }
        };
        Ok(saved)
    })();
    let saved = match recovered {
        Ok(saved) => saved,
        Err(_) => {
            check_cancel(cancel)?;
            return Ok(Completed::RefreshNeedsSave(pending));
        }
    };
    if pending.attempt.commit(saved.generation).is_err() {
        check_cancel(cancel)?;
        return Ok(Completed::RefreshNeedsSave(pending));
    }
    Ok(Completed::Saved(saved))
}



fn persist_refreshed(
    mut profile: ConnectionProfile,
    id: &str,
    expected: u64,
    payload: Zeroizing<String>,
    persist: bool,
    cancel: &AtomicBool,
) -> Result<Saved> {
    check_cancel(cancel)?;
    let binding = crate::ai_runtime::credential_binding(&profile)?;
    let mut store = ai_credentials::Store::load()?;
    let actual = store.generation(id);
    ensure!(
        actual == expected || (!persist && actual == 0),
        crate::i18n::text("msg.adcdc915be19a6da")
    );
    let memory = (!persist).then(|| payload.clone());
    let written = store.put(
        id,
        &binding,
        CredentialKind::OAuthTokens,
        payload,
        if persist {
            Persistence::DpapiApproved
        } else {
            Persistence::MemoryOnly
        },
    )?;
    let generation = if persist {
        written
    } else {
        expected
            .checked_add(1)
            .context(crate::i18n::text("msg.4d57cc010568aa57"))?
    };
    let mut connections = ConnectionStore::load()?;
    let current = connections
        .profiles
        .iter()
        .find(|p| p.id == profile.id)
        .context(crate::i18n::text("msg.bf3fe8330bd79ee4"))?;
    ensure!(
        current.revision == profile.revision,
        crate::i18n::text("msg.281b7cf5e3203a68")
    );
    let access = profile.provider_id != "gitlab";
    if !access {
        profile.access_credential_id = None;
    }
    let revision = profile.revision;
    connections.upsert(profile.clone(), Some(revision))?;
    connections.save()?;
    profile = connections
        .profiles
        .into_iter()
        .find(|p| p.id == profile.id)
        .context(crate::i18n::text("msg.bf3fe8330bd79ee4"))?;
    Ok(Saved {
        profile,
        binding,
        id: id.into(),
        kind: CredentialKind::OAuthTokens,
        generation,
        secret: memory,
        access,
    })
}

fn persist_adc_tokens(
    profile: ConnectionProfile,
    source: Zeroizing<String>,
    source_id: String,
    source_generation: u64,
    access_generation: u64,
    payload: Zeroizing<String>,
    persist: bool,
    cancel: &AtomicBool,
) -> Result<Completed> {
    check_cancel(cancel)?;
    let mut source_value: Value = serde_json::from_str(&source)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.9f323185fb3526bd")))?;
    if source_value["type"] != "authorized_user" {
        wipe_json(&mut source_value);
        return if let Some(id) = profile.access_credential_id.clone() {
            persist_refreshed(profile, &id, access_generation, payload, persist, cancel)
                .map(Completed::Saved)
        } else {
            persist_credential(
                profile,
                CredentialKind::OAuthTokens,
                payload,
                true,
                persist,
                cancel,
            )
            .map(Completed::Saved)
        };
    }
    wipe_json(&mut source_value);
    let source_persisted = ai_credentials::Store::load()?.is_persisted(&source_id);
    let attempt = RefreshAttempt::begin(&profile, &source_id, source_generation, source_persisted)?;
    let mut pending = PendingAdcSave::new(
        profile,
        source,
        source_generation,
        source_persisted,
        access_generation,
        payload,
        persist,
        None,
        attempt,
    )?;
    match save_adc_pending(&mut pending, cancel) {
        Ok(completed) => Ok(completed),
        Err(_) => {
            check_cancel(cancel)?;
            Ok(Completed::AdcNeedsSave(pending))
        }
    }
}
fn persist_reviewed_account(mut review: AccountReview, cancel: &AtomicBool) -> Result<Completed> {
    check_cancel(cancel)?;
    let mut connections = ConnectionStore::load()?;
    let current = connections
        .profiles
        .iter()
        .find(|p| p.id == review.profile.id)
        .context(crate::i18n::text("msg.73283bfdfcdad51a"))?;
    ensure!(
        current.revision == review.profile.revision,
        crate::i18n::text("msg.39472429c9c6743b")
    );
    ensure!(
        review.expires_at > SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() + 30,
        crate::i18n::text("msg.b4071a8f433e73ba")
    );
    let mut store = ai_credentials::Store::load()?;
    ensure!(
        current.credential_id == review.profile.credential_id
            && current.access_credential_id == review.profile.access_credential_id,
        crate::i18n::text("msg.c37aaa819e03c8ec")
    );
    if let Some((source_generation, access_generation)) = review.expected_generations {
        for (id, expected) in [
            (current.credential_id.as_ref(), source_generation),
            (current.access_credential_id.as_ref(), access_generation),
        ] {
            if let Some(id) = id {
                let actual = store.generation(id);
                ensure!(
                    actual == expected || (actual == 0 && review.memory_ids.contains(id)),
                    crate::i18n::text("msg.3c3ed40ba9492932")
                );
            }
        }
    }
    if let Some(source) = &review.source {
        let id = review
            .profile
            .credential_id
            .as_ref()
            .context(crate::i18n::text("msg.21ddbf898763711b"))?;
        let actual = store.generation(id);
        ensure!(
            actual == source.generation || (!review.source_persisted && actual == 0),
            crate::i18n::text("msg.44878979212f5a22")
        );
    }
    review
        .profile
        .public_settings
        .insert("account".into(), review.account.subject.clone());
    if let Some(workspace) = &review.account.workspace {
        review
            .profile
            .public_settings
            .insert("organization".into(), workspace.clone());
    } else {
        review.profile.public_settings.remove("organization");
    }
    let binding = crate::ai_runtime::credential_binding(&review.profile)?;
    let mut secrets = Vec::new();
    if let Some(source) = review.source {
        let id = random_id()?;
        let memory = (!review.source_persisted).then(|| source.secret.clone());
        let generation = store.put(
            &id,
            &binding,
            source.kind.clone(),
            source.secret,
            if review.source_persisted {
                Persistence::DpapiApproved
            } else {
                Persistence::MemoryOnly
            },
        )?;
        review.profile.credential_id = Some(id.clone());
        if let Some(secret) = memory {
            secrets.push(MemorySecret {
                credential_id: id,
                binding: binding.clone(),
                kind: source.kind,
                generation,
                secret,
                access: false,
            });
        }
    } else {
        review.profile.credential_id = None;
    }
    let mut payload: Value = serde_json::from_str(&review.payload)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.5645b469c23f0ad3")))?;
    payload["account_info"] = json!({"subject":review.account.subject,"workspace":review.account.workspace,"label":review.account.label});
    let protected = Zeroizing::new(serde_json::to_string(&payload)?);
    wipe_json(&mut payload);
    let access_id = random_id()?;
    let memory = (!review.persist).then(|| protected.clone());
    let generation = store.put(
        &access_id,
        &binding,
        CredentialKind::OAuthTokens,
        protected,
        if review.persist {
            Persistence::DpapiApproved
        } else {
            Persistence::MemoryOnly
        },
    )?;
    review.profile.access_credential_id = Some(access_id.clone());
    if let Some(secret) = memory {
        secrets.push(MemorySecret {
            credential_id: access_id,
            binding,
            kind: CredentialKind::OAuthTokens,
            generation,
            secret,
            access: true,
        });
    }
    check_cancel(cancel)?;
    let expected = review.profile.revision;
    connections.upsert(review.profile.clone(), Some(expected))?;
    connections.save()?;
    let profile = connections
        .profiles
        .into_iter()
        .find(|p| p.id == review.profile.id)
        .context(crate::i18n::text("msg.bf3fe8330bd79ee4"))?;
    Ok(Completed::Bundle { profile, secrets })
}

fn prepare_discovery(
    profile: ConnectionProfile,
    memories: BTreeMap<String, MemoryCredential>,
    cancel: &AtomicBool,
) -> Result<Prepared> {
    check_cancel(cancel)?;
    let store = ai_credentials::Store::load()?;
    let (source_generation, access_generation) = generations(&profile, &memories, &store);
    let credential = load_secret(&profile, profile.provider_id != "gitlab", &memories, &store)?;
    let settings = &profile.public_settings;
    let get = |key: &str| {
        settings
            .get(key)
            .cloned()
            .context(crate::i18n::text("msg.a3bf322c3f232f4e"))
    };
    let (request, decoder) = match profile.provider_id.as_str() {
        "opencode" | "opencode-go" => {
            ensure!(
                profile.auth == AuthMethod::ApiKey,
                crate::i18n::text("msg.46a5031bccf91abf")
            );
            (
                HttpRequest {
                    method: reqwest::Method::GET,
                    url: Url::parse("https://opencode.ai/inference/v1/models")?,
                    headers: HeaderMap::new(),
                    body: Vec::new(),
                    max_response_bytes: 4 * 1024 * 1024,
                },
                Decoder::Generic(DiscoveryKind::OpenAiModels),
            )
        }

        "gitlab" => (
            crate::ai_gitlab::discovery_request(
                &get("instance")?,
                &get("root_namespace_id")?,
                settings.get("namespace_id").map(String::as_str),
                settings.get("project_id").map(String::as_str),
            )?,
            Decoder::GitLab,
        ),
        "amazon-bedrock" => {
            match settings
                .get("discovery_kind")
                .map(String::as_str)
                .unwrap_or("foundation-models")
            {
                "foundation-models" => (
                    crate::ai_cloud_routes::discovery_request(
                        &crate::ai_cloud_routes::CloudDiscovery::BedrockModels {
                            region: get("region")?,
                        },
                    )?,
                    Decoder::Cloud(CloudDecode::BedrockModels),
                ),
                "inference-profiles" => (
                    crate::ai_cloud_routes::discovery_request(
                        &crate::ai_cloud_routes::CloudDiscovery::BedrockInferenceProfiles {
                            region: get("region")?,
                        },
                    )?,
                    Decoder::Cloud(CloudDecode::BedrockProfiles),
                ),
                "mantle" => (
                    crate::ai_cloud_routes::discovery_request(
                        &crate::ai_cloud_routes::CloudDiscovery::MantleModels {
                            base: profile.endpoint.clone(),
                        },
                    )?,
                    Decoder::Generic(DiscoveryKind::OpenAiModels),
                ),
                _ => bail!(crate::i18n::text("msg.b17f98a06f06ce55")),
            }
        }
        "azure" => {
            ensure!(
                settings
                    .get("azure_audience")
                    .is_some_and(|v| v == "management"),
                crate::i18n::text("msg.5d52d332faeb72fb")
            );
            let kind = crate::ai_cloud_routes::CloudDiscovery::AzureDeployments {
                subscription: get("subscription")?,
                resource_group: get("resource_group")?,
                resource: get("resource")?,
            };
            (
                crate::ai_cloud_routes::discovery_request(&kind)?,
                Decoder::Cloud(CloudDecode::Azure),
            )
        }
        "google-vertex" => {
            let kind = crate::ai_cloud_routes::CloudDiscovery::VertexModels {
                project: get("project")?,
                location: get("location")?,
                publisher: settings
                    .get("publisher")
                    .cloned()
                    .unwrap_or_else(|| "google".into()),
            };
            (
                crate::ai_cloud_routes::discovery_request(&kind)?,
                Decoder::Cloud(CloudDecode::Vertex),
            )
        }
        "databricks" => {
            let kind = crate::ai_cloud_routes::CloudDiscovery::DatabricksEndpoints {
                host: profile.endpoint.clone(),
            };
            (
                crate::ai_cloud_routes::discovery_request(&kind)?,
                Decoder::Cloud(CloudDecode::Databricks),
            )
        }
        "sap-ai-core" => {
            let source = load_secret(&profile, false, &memories, &store)?
                .context(crate::i18n::text("msg.539f9c8185724eff"))?;
            let endpoints = ai_cloud_auth::sap_connection_endpoints(
                &source.secret,
                &profile.endpoint,
                settings.get("issuer").map(String::as_str),
            )?;
            if let Some(explicit) = settings.get("service_endpoint") {
                ensure!(
                    ai_transport::canonical_destination(&Url::parse(explicit)?)?
                        == endpoints.service,
                    crate::i18n::text("msg.5ce8915b04c6ac49")
                );
            }
            let kind = crate::ai_cloud_routes::CloudDiscovery::SapDeployments {
                service_url: endpoints.service.to_string(),
                resource_group: get("resource_group")?,
            };
            (
                crate::ai_cloud_routes::discovery_request(&kind)?,
                Decoder::Cloud(CloudDecode::Sap),
            )
        }
        "watsonx" => {
            let mut url = Url::parse(&profile.endpoint)?;
            url.set_path("/ml/v1/foundation_model_specs");
            url.query_pairs_mut()
                .append_pair("version", &get("version")?);
            let url = ai_transport::canonical_destination(&url)?;
            (
                HttpRequest {
                    method: reqwest::Method::GET,
                    url,
                    headers: HeaderMap::new(),
                    body: Vec::new(),
                    max_response_bytes: 4 * 1024 * 1024,
                },
                Decoder::Cloud(CloudDecode::Watsonx),
            )
        }
        _ => {
            let kind = match profile.provider_id.as_str() {
                "ollama" => DiscoveryKind::OllamaTags,
                "lmstudio" => DiscoveryKind::LmStudio,
                "modal" => DiscoveryKind::Modal,
                "digitalocean" => DiscoveryKind::DigitalOceanRouters,
                "github-copilot" => DiscoveryKind::CopilotModels,
                "openai" | "deepseek" | "vllm" | "neon" | "custom" => DiscoveryKind::OpenAiModels,
                _ => bail!(crate::i18n::text("msg.7b8acc8425a6c2d7")),
            };
            let base = if profile.provider_id == "digitalocean" {
                "https://api.digitalocean.com"
            } else {
                &profile.endpoint
            };
            let plan = discovery::prepare(base, &kind)?;
            (
                HttpRequest {
                    method: plan.method,
                    url: plan.url,
                    headers: HeaderMap::new(),
                    body: plan
                        .body
                        .map(|b| serde_json::to_vec(&b))
                        .transpose()?
                        .unwrap_or_default(),
                    max_response_bytes: 4 * 1024 * 1024,
                },
                Decoder::Generic(kind),
            )
        }
    };
    let destination = request.url.to_string();
    let expected_revision = profile.revision;
    Ok(Prepared {
        account_scope: scope(&profile)?,
        profile,
        expected_revision,
        source_generation,
        access_generation,
        task: Task::Discovery {
            request,
            decoder,
            credential,
        },
        approvals: vec![Approval {
            operation: Operation::Discovery,
            destinations: vec![destination],
        }],
        persist: false,
        memory_ids: memories.keys().cloned().collect(),
    })
}

fn run_prepared(
    prepared: Prepared,
    leases: &[RequestLease],
    send: &mpsc::SyncSender<Message>,
    cancel: &AtomicBool,
) -> Result<Completed> {
    check_cancel(cancel)?;
    let current = ConnectionStore::load()?
        .profiles
        .into_iter()
        .find(|p| p.id == prepared.profile.id)
        .context(crate::i18n::text("msg.bf3fe8330bd79ee4"))?;
    ensure!(
        current.revision == prepared.expected_revision,
        crate::i18n::text("msg.5e83699090382a74")
    );
    let store = ai_credentials::Store::load()?;
    for (id, generation) in [
        (current.credential_id.as_ref(), prepared.source_generation),
        (
            current.access_credential_id.as_ref(),
            prepared.access_generation,
        ),
    ] {
        if let Some(id) = id {
            let actual = store.generation(id);
            ensure!(
                actual == generation || (actual == 0 && prepared.memory_ids.contains(id)),
                crate::i18n::text("msg.e1db966f11ff140e")
            );
        }
    }
    let lease = leases
        .first()
        .context(crate::i18n::text("msg.fbe137b6833356d0"))?;
    lease.check()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let identity = CloudIdentity {
        connection_id: prepared.profile.id.clone(),
        account_scope: prepared.account_scope.clone(),
        credential_generation: prepared.source_generation,
        revision: prepared.profile.revision,
    };
    match prepared.task {
        Task::CopilotIdentity {
            mut request,
            payload,
            expires_at,
        } => {
            ensure!(
                expires_at
                    > SystemTime::now()
                        .duration_since(UNIX_EPOCH)?
                        .as_secs()
                        .saturating_add(30),
                crate::i18n::text("msg.0419e65873cac979")
            );
            ensure!(
                prepared.profile.provider_id == "github-copilot" && request.url.path() == "/user",
                crate::i18n::text("msg.bbdb9289361795d8")
            );
            let mut value: Value = serde_json::from_str(&payload)
                .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.2f0f9d9d6549d7a0")))?;
            let token = value["access_token"]
                .as_str()
                .map(|token| Zeroizing::new(token.to_owned()))
                .context(crate::i18n::text("msg.af6d332a431042ba"));
            wipe_json(&mut value);
            let token = token?;
            ai_cloud_auth::bearer(&mut request.headers, &token)?;
            request.headers.insert(
                "x-github-api-version",
                HeaderValue::from_static("2025-04-01"),
            );
            let response = runtime.block_on(ai_transport::execute(request, lease))?;
            let account = crate::ai_copilot::parse_account(&response.body)?;
            let mut protected: Value = serde_json::from_str(&payload)
                .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.d2e477e75752de16")))?;
            protected["copilot_identity_verified"] = json!(true);
            protected["copilot_account_id"] = json!(account.subject);
            let payload = Zeroizing::new(serde_json::to_string(&protected)?);
            wipe_json(&mut protected);
            lease.check()?;
            let current = ConnectionStore::load()?
                .profiles
                .into_iter()
                .find(|p| p.id == prepared.profile.id)
                .context(crate::i18n::text("msg.2d8d296642a6f8ba"))?;
            ensure!(
                current.revision == prepared.expected_revision
                    && current.credential_id == prepared.profile.credential_id
                    && current.access_credential_id == prepared.profile.access_credential_id,
                crate::i18n::text("msg.c34186f8b71a36db")
            );
            let store = ai_credentials::Store::load()?;
            for (id, generation) in [
                (current.credential_id.as_ref(), prepared.source_generation),
                (
                    current.access_credential_id.as_ref(),
                    prepared.access_generation,
                ),
            ] {
                if let Some(id) = id {
                    let actual = store.generation(id);
                    ensure!(
                        actual == generation || (actual == 0 && prepared.memory_ids.contains(id)),
                        crate::i18n::text("msg.75d97ba7dea5b761")
                    );
                }
            }
            Ok(Completed::AccountReview(AccountReview {
                expected_generations: Some((
                    prepared.source_generation,
                    prepared.access_generation,
                )),
                memory_ids: prepared.memory_ids,
                profile: prepared.profile,
                account,
                payload,
                source: None,
                source_persisted: false,
                persist: prepared.persist,
                expires_at,
            }))
        }
        Task::AwsAssumeRole {
            region,
            role,
            session_name,
            source,
        } => {
            let request = ai_cloud_auth::aws_assume_role_request(
                &region,
                &role,
                &session_name,
                &source,
                SystemTime::now(),
            )?;
            let response = runtime.block_on(ai_transport::execute(request, lease))?;
            let session = ai_cloud_auth::parse_aws_assume_role(
                &response.body,
                SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
            )?;
            lease.check()?;
            persist_credential(
                prepared.profile,
                CredentialKind::AwsSession,
                session.credential_payload()?,
                true,
                prepared.persist,
                cancel,
            )
            .map(Completed::Saved)
        }
        Task::GitLabDirect {
            mut request,
            source,
            gateway,
            root,
        } => {
            apply_discovery_credential(&mut request, &prepared.profile, &source)?;
            let response = runtime.block_on(ai_transport::execute(request, lease))?;
            let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
            let payload =
                crate::ai_gitlab::direct_access_payload(&response.body, &gateway, &root, now)?;
            lease.check()?;
            persist_credential(
                prepared.profile,
                CredentialKind::OAuthTokens,
                payload,
                true,
                prepared.persist,
                cancel,
            )
            .map(Completed::Saved)
        }
        Task::DigitalOceanRegister {
            scope: requested_scope,
        } => {
            let callback = ai_auth::LoopbackCallback::bind()?;
            let request = digitalocean_registration_request(&callback.redirect)?;
            let response = runtime.block_on(ai_transport::execute_oauth(request, lease))?;
            let registration = match response {
                ai_transport::OAuthResponse::Success(response) => {
                    parse_digitalocean_registration(&response.body, &callback.redirect)?
                }
                _ => bail!(crate::i18n::text("msg.20727ab21321697a")),
            };
            lease.check()?;
            let mut profile = prepared.profile;
            profile.auth = AuthMethod::DigitalOceanOAuth;
            for (key, value) in [
                ("client_id", registration.client_id.as_str()),
                ("issuer", "https://cloud.digitalocean.com"),
                (
                    "oauth_authorize_url",
                    "https://cloud.digitalocean.com/v1/oauth/authorize",
                ),
                (
                    "oauth_token_url",
                    "https://cloud.digitalocean.com/v1/oauth/token",
                ),
                ("oauth_scope", requested_scope.as_str()),
                ("auth_client_approved", "true"),
            ] {
                profile.public_settings.insert(key.into(), value.into());
            }
            profile.public_settings.remove("oauth_device_url");
            let mut value = json!({"registration_access_token":registration.access_token.as_str(),"registration_client_uri":registration.management_uri.as_str(),"client_id":registration.client_id});
            let payload = Zeroizing::new(serde_json::to_string(&value)?);
            wipe_json(&mut value);
            persist_credential(
                profile,
                CredentialKind::ClientSecret,
                payload,
                false,
                prepared.persist,
                cancel,
            )
            .map(Completed::Saved)
        }
        Task::Adc {
            source,
            project,
            impersonation,
            subject_file,
            ..
        } => {
            let source_id = prepared
                .profile
                .credential_id
                .as_ref()
                .context(crate::i18n::text("msg.3a997f08645e1edb"))?
                .clone();
            let _source_lock = refresh_lock(&source_id, lease, cancel)?;
            check_discovery_snapshot(
                &prepared.profile,
                prepared.source_generation,
                prepared.access_generation,
                &prepared.memory_ids,
            )?;
            let mut source_shape: Value = serde_json::from_str(&source)
                .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.9f323185fb3526bd")))?;
            let rotating_source = source_shape["type"] == "authorized_user";
            wipe_json(&mut source_shape);
            let source_persisted = ai_credentials::Store::load()?.is_persisted(&source_id);
            let reserved_access_id = if rotating_source {
                Some(
                    prepared
                        .profile
                        .access_credential_id
                        .clone()
                        .map(Ok)
                        .unwrap_or_else(random_id)?,
                )
            } else {
                None
            };
            let refresh_attempt = if rotating_source {
                Some(RefreshAttempt::begin(
                    &prepared.profile,
                    &source_id,
                    prepared.source_generation,
                    source_persisted,
                )?)
            } else {
                None
            };
            let subject = subject_file
                .as_ref()
                .map(|path| ai_cloud_auth::read_workload_subject(&source, &project, path, lease))
                .transpose()?;
            let request = ai_cloud_auth::google_adc(
                &source,
                &project,
                subject.as_deref().map(|s| s.as_str()),
                identity.clone(),
                SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
            )?;
            let mut token = runtime.block_on(request.exchange(lease))?;
            let rotated = token.rotated_refresh_token.clone();
            if let Some(attempt) = refresh_attempt {
                let first_payload = token_payload(
                    &token.access_token,
                    rotated.as_deref().map(|s| s.as_str()),
                    token.expires_at,
                    None,
                )?;
                let pending = PendingAdcSave::new(
                    prepared.profile.clone(),
                    source,
                    prepared.source_generation,
                    source_persisted,
                    prepared.access_generation,
                    first_payload,
                    prepared.persist,
                    reserved_access_id,
                    attempt,
                )?;
                return finish_rotating_adc(
                    pending,
                    || {
                        if let Some(url) = impersonation {
                            token = runtime.block_on(
                                ai_cloud_auth::google_impersonation(url, &token, identity)?
                                    .exchange(lease),
                            )?;
                        }
                        lease.check()?;
                        let payload = token_payload(
                            &token.access_token,
                            rotated.as_deref().map(|s| s.as_str()),
                            token.expires_at,
                            None,
                        )?;
                        check_discovery_snapshot(
                            &prepared.profile,
                            prepared.source_generation,
                            prepared.access_generation,
                            &prepared.memory_ids,
                        )?;
                        Ok(payload)
                    },
                    cancel,
                );
            }
            if let Some(url) = impersonation {
                token = runtime.block_on(
                    ai_cloud_auth::google_impersonation(url, &token, identity)?.exchange(lease),
                )?;
            }
            lease.check()?;
            let payload = token_payload(
                &token.access_token,
                rotated.as_deref().map(|s| s.as_str()),
                token.expires_at,
                None,
            )?;
            check_discovery_snapshot(
                &prepared.profile,
                prepared.source_generation,
                prepared.access_generation,
                &prepared.memory_ids,
            )?;
            let result = persist_adc_tokens(
                prepared.profile,
                source,
                source_id.clone(),
                prepared.source_generation,
                prepared.access_generation,
                payload,
                prepared.persist,
                cancel,
            );
            result
        }
        Task::Refresh {
            client,
            refresh,
            credential_id,
            expected_generation,
            copilot_meta,
        } => {
            let lock = refresh_lock(&credential_id, lease, cancel)?;
            let reloaded = ConnectionStore::load()?
                .profiles
                .into_iter()
                .find(|p| p.id == prepared.profile.id)
                .context(crate::i18n::text("msg.bf3fe8330bd79ee4"))?;
            ensure!(
                reloaded.revision == prepared.expected_revision
                    && (if prepared.profile.provider_id == "gitlab" {
                        reloaded.credential_id.as_ref()
                    } else {
                        reloaded.access_credential_id.as_ref()
                    }) == Some(&credential_id),
                crate::i18n::text("msg.9fb26f312a074241")
            );
            let store = ai_credentials::Store::load()?;
            let actual = store.generation(&credential_id);
            ensure!(
                actual == expected_generation
                    || (actual == 0 && prepared.memory_ids.contains(&credential_id)),
                crate::i18n::text("msg.7a895f4d6f35e16a")
            );
            let attempt = RefreshAttempt::begin(
                &prepared.profile,
                &credential_id,
                expected_generation,
                prepared.persist,
            )?;
            let tokens = if prepared.profile.provider_id == "digitalocean" {
                runtime.block_on(ai_auth::refresh_digitalocean_tokens(
                    &client, &refresh, lease,
                ))?
            } else {
                runtime.block_on(ai_auth::refresh_tokens(&client, &refresh, lease))?
            };
            if let Some(account) = &tokens.account {
                ensure!(
                    prepared.profile.public_settings.get("account") == Some(&account.subject)
                        && prepared
                            .profile
                            .public_settings
                            .get("organization")
                            .map(String::as_str)
                            == account.workspace.as_deref(),
                    crate::i18n::text("msg.292bcf45dd4586ee")
                );
            }
            lease.check()?;
            let expiry = SystemTime::now()
                .duration_since(UNIX_EPOCH)?
                .as_secs()
                .checked_add(tokens.expires_in.as_secs())
                .context(crate::i18n::text("msg.5cb5fd06f42753be"))?;
            let payload = token_payload(
                &tokens.access,
                tokens.refresh.as_deref().map(|s| s.as_str()),
                expiry,
                Some(&client),
            )?;
            let payload =
                apply_copilot_refresh_metadata(payload, &reloaded, copilot_meta.as_ref())?;
            let mut pending = PendingRefreshSave {
                profile: prepared.profile.clone(),
                id: credential_id.clone(),
                expected: expected_generation,
                payload: payload.clone(),
                persist: prepared.persist,
                attempt,
                deadline: Instant::now() + Duration::from_secs(600),
            };
            let result = persist_refreshed(
                prepared.profile,
                &credential_id,
                expected_generation,
                payload,
                prepared.persist,
                cancel,
            );
            let completed = match result {
                Ok(saved) => {
                    if pending.attempt.commit(saved.generation).is_ok() {
                        Completed::Saved(saved)
                    } else {
                        Completed::RefreshNeedsSave(pending)
                    }
                }
                Err(_) => Completed::RefreshNeedsSave(pending),
            };
            drop(lock);
            Ok(completed)
        }
        Task::Cloud {
            request,
            impersonation,
        } => {
            let mut token = runtime.block_on(request.exchange(lease))?;
            if let Some(url) = impersonation {
                token = runtime.block_on(
                    ai_cloud_auth::google_impersonation(url, &token, identity)?.exchange(lease),
                )?;
            }
            lease.check()?;
            let payload = token_payload(
                &token.access_token,
                token.rotated_refresh_token.as_deref().map(|s| s.as_str()),
                token.expires_at,
                None,
            )?;
            persist_credential(
                prepared.profile,
                CredentialKind::OAuthTokens,
                payload,
                true,
                prepared.persist,
                cancel,
            )
            .map(Completed::Saved)
        }
        Task::OAuth {
            client,
            device,
            poe,
            entitlement,
            identity_url,
            registration_source,
            registration_persisted,
        } => {
            let tokens = if let Some(device) = device {
                let mut request = form_request(
                    &device,
                    &url::form_urlencoded::Serializer::new(String::new())
                        .append_pair("client_id", &client.client_id)
                        .append_pair("scope", &client.scope)
                        .finish(),
                );
                request
                    .headers
                    .insert("accept", HeaderValue::from_static("application/json"));
                let response = runtime.block_on(ai_transport::execute_oauth(request, lease))?;
                let mut flow = match response {
                    ai_transport::OAuthResponse::Success(response) => {
                        ai_auth::DeviceFlow::parse(&response.body, Instant::now())?
                    }
                    _ => bail!(crate::i18n::text("msg.c4958b090ad917b2")),
                };
                let _ = send.send(Message::Device {
                    url: flow
                        .verification_complete
                        .clone()
                        .unwrap_or_else(|| flow.verification_uri.clone()),
                    code: flow.user_code.clone(),
                });
                runtime.block_on(ai_auth::complete_device_flow(&mut flow, &client, lease))?
            } else {
                let callback = ai_auth::LoopbackCallback::bind()?;
                let mut flow = ai_auth::PkceFlow::new(client.clone(), callback.redirect.clone())?;
                let _ = send.send(Message::Browser(flow.authorization_url()?));
                let form = callback.wait(&mut flow, lease)?;
                if prepared.profile.provider_id == "digitalocean" {
                    runtime.block_on(ai_auth::exchange_digitalocean_code(&flow, form, lease))?
                } else {
                    runtime.block_on(ai_auth::exchange_code(&flow, form, lease, poe))?
                }
            };
            let mut entitlement_verified = false;
            if let Some(url) = entitlement {
                let mut request = HttpRequest {
                    method: reqwest::Method::GET,
                    url,
                    headers: HeaderMap::new(),
                    body: Vec::new(),
                    max_response_bytes: 64 * 1024,
                };
                ai_cloud_auth::bearer(&mut request.headers, &tokens.access)?;
                request.headers.insert(
                    "x-github-api-version",
                    HeaderValue::from_static("2025-04-01"),
                );
                let response = runtime.block_on(ai_transport::execute(request, lease))?;
                validate_copilot_entitlement(&response.body, &prepared.profile)?;
                entitlement_verified = true;
            }
            let expiry = SystemTime::now()
                .duration_since(UNIX_EPOCH)?
                .as_secs()
                .checked_add(tokens.expires_in.as_secs())
                .context(crate::i18n::text("msg.5cb5fd06f42753be"))?;
            let payload = token_payload(
                &tokens.access,
                tokens.refresh.as_deref().map(|s| s.as_str()),
                expiry,
                Some(&client),
            )?;
            let payload = if prepared.profile.provider_id == "github-copilot" {
                ensure!(
                    entitlement_verified,
                    crate::i18n::text("msg.409417bfc48c3bc0")
                );
                let mut value: Value = serde_json::from_str(&payload)
                    .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.7bd9c660910da49d")))?;
                value["provider"] = json!("github-copilot");
                value["copilot_entitlement_verified"] = json!(true);
                value["copilot_api_origin"] = json!(Url::parse(&prepared.profile.endpoint)?
                    .origin()
                    .ascii_serialization());
                let result = Zeroizing::new(serde_json::to_string(&value)?);
                wipe_json(&mut value);
                result
            } else {
                payload
            };
            lease.check()?;
            if prepared.profile.provider_id == "github-copilot" {
                let url = identity_url.context(crate::i18n::text("msg.227fa3ec1ff3e95c"))?;
                let destination = url.to_string();
                return Ok(Completed::NeedsIdentity(Prepared {
                    profile: prepared.profile,
                    expected_revision: prepared.expected_revision,
                    source_generation: prepared.source_generation,
                    access_generation: prepared.access_generation,
                    account_scope: prepared.account_scope,
                    task: Task::CopilotIdentity {
                        request: HttpRequest {
                            method: reqwest::Method::GET,
                            url,
                            headers: HeaderMap::new(),
                            body: Vec::new(),
                            max_response_bytes: 64 * 1024,
                        },
                        payload,
                        expires_at: expiry,
                    },
                    approvals: vec![Approval {
                        operation: Operation::Authentication,
                        destinations: vec![destination],
                    }],
                    persist: prepared.persist,
                    memory_ids: prepared.memory_ids,
                }));
            }
            if let Some(account) = tokens.account {
                return Ok(Completed::AccountReview(AccountReview {
                    expected_generations: Some((
                        prepared.source_generation,
                        prepared.access_generation,
                    )),
                    memory_ids: prepared.memory_ids,
                    profile: prepared.profile,
                    account,
                    payload,
                    source: registration_source,
                    source_persisted: registration_persisted,
                    persist: prepared.persist,
                    expires_at: expiry,
                }));
            }
            let access = prepared.profile.provider_id != "gitlab";
            persist_credential(
                prepared.profile,
                CredentialKind::OAuthTokens,
                payload,
                access,
                prepared.persist,
                cancel,
            )
            .map(Completed::Saved)
        }
        Task::AwsSso { profile } => {
            let register = runtime.block_on(ai_cloud_auth::execute_aws_sso(
                ai_cloud_auth::aws_sso_register_request(&profile.region)?,
                &identity,
                lease,
            ))?;
            let registration = match register {
                ai_transport::OAuthResponse::Success(response) => {
                    ai_cloud_auth::parse_aws_sso_registration(&response.body)?
                }
                _ => bail!(crate::i18n::text("msg.ceb9f32cd16ab515")),
            };
            let device = runtime.block_on(ai_cloud_auth::execute_aws_sso(
                ai_cloud_auth::aws_sso_device_request(
                    &profile.region,
                    &registration,
                    &profile.start_url,
                )?,
                &identity,
                lease,
            ))?;
            let device = match device {
                ai_transport::OAuthResponse::Success(response) => {
                    ai_cloud_auth::parse_aws_sso_device(&response.body)?
                }
                _ => bail!(crate::i18n::text("msg.daf9cb722e4fb113")),
            };
            let _ = send.send(Message::Device {
                url: Url::parse(
                    device
                        .verification_uri_complete
                        .as_deref()
                        .unwrap_or(&device.verification_uri),
                )?,
                code: device.user_code.clone(),
            });
            let deadline = Instant::now() + Duration::from_secs(device.expires_in);
            let mut interval = Duration::from_secs(device.interval);
            let token = loop {
                ensure!(
                    Instant::now() < deadline,
                    crate::i18n::text("msg.e596198c26f2a5d6")
                );
                runtime.block_on(ai_transport::wait_for_poll(lease, interval))?;
                match runtime.block_on(ai_cloud_auth::execute_aws_sso(
                    ai_cloud_auth::aws_sso_poll_request(&profile.region, &registration, &device)?,
                    &identity,
                    lease,
                ))? {
                    ai_transport::OAuthResponse::Success(response) => {
                        break ai_cloud_auth::parse_aws_sso_token(
                            &response.body,
                            SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
                        )?
                    }
                    ai_transport::OAuthResponse::AuthorizationPending => {}
                    ai_transport::OAuthResponse::SlowDown => {
                        interval = interval.saturating_add(Duration::from_secs(5))
                    }
                    _ => bail!(crate::i18n::text("msg.cdda22befbe95ed1")),
                }
            };
            let response = runtime.block_on(ai_cloud_auth::execute_aws_sso(
                ai_cloud_auth::aws_sso_role_request(
                    &profile.region,
                    &profile.account_id,
                    &profile.role_name,
                    &token,
                )?,
                &identity,
                lease,
            ))?;
            let session = match response {
                ai_transport::OAuthResponse::Success(response) => {
                    ai_cloud_auth::parse_aws_sso_role(
                        &response.body,
                        SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
                    )?
                }
                _ => bail!(crate::i18n::text("msg.fbdaf63b7f8e2b91")),
            };
            lease.check()?;
            persist_credential(
                prepared.profile,
                CredentialKind::AwsSession,
                session.credential_payload()?,
                false,
                prepared.persist,
                cancel,
            )
            .map(Completed::Saved)
        }
        Task::Discovery {
            mut request,
            decoder,
            credential,
        } => {
            if let Some(credential) = credential {
                apply_discovery_credential(&mut request, &prepared.profile, &credential)?;
            }
            let page_url = request.url.clone();
            let response = runtime.block_on(ai_transport::execute(request, lease))?;
            let (models, next_page) = match decoder {
                Decoder::Generic(kind) => (discovery::decode(&kind, &response.body)?, None),
                Decoder::GitLab => (crate::ai_gitlab::decode_models(&response.body)?, None),
                Decoder::Cloud(kind) => (
                    decode_cloud(&kind, &response.body)?,
                    cloud_next_page(&kind, &page_url, &response.body)?,
                ),
            };
            lease.check()?;
            check_discovery_snapshot(
                &prepared.profile,
                prepared.source_generation,
                prepared.access_generation,
                &prepared.memory_ids,
            )?;
            Ok(Completed::Models {
                account_scope: prepared.account_scope,
                credential_generation: prepared.source_generation,
                access_generation: prepared.access_generation,
                profile: prepared.profile,
                page_bytes: models.iter().fold(0usize, |total, model| {
                    total
                        .saturating_add(model.id.len())
                        .saturating_add(model.name.len())
                        .saturating_add(model.metadata.to_string().len())
                }),
                models,
                next_page,
                page_url,
            })
        }
    }
}
fn check_discovery_snapshot(
    profile: &ConnectionProfile,
    source_generation: u64,
    access_generation: u64,
    memory_ids: &std::collections::BTreeSet<String>,
) -> Result<()> {
    let current = ConnectionStore::load()?
        .profiles
        .into_iter()
        .find(|p| p.id == profile.id)
        .context(crate::i18n::text("msg.efb6ba403bb4dbc3"))?;
    ensure!(
        current.revision == profile.revision
            && current.credential_id == profile.credential_id
            && current.access_credential_id == profile.access_credential_id
            && scope(&current)? == scope(profile)?,
        crate::i18n::text("msg.c6e90ffd8c559c73")
    );
    let store = ai_credentials::Store::load()?;
    for (id, generation) in [
        (current.credential_id.as_ref(), source_generation),
        (current.access_credential_id.as_ref(), access_generation),
    ] {
        if let Some(id) = id {
            let actual = store.generation(id);
            ensure!(
                actual == generation || (actual == 0 && memory_ids.contains(id)),
                crate::i18n::text("msg.289b9d4adf4e0e7f")
            );
        }
    }
    Ok(())
}
fn selected_local_text(
    path: &std::path::Path,
    limit: usize,
    cancel: &AtomicBool,
) -> Result<Zeroizing<String>> {
    check_cancel(cancel)?;
    ensure!(
        path.is_absolute(),
        crate::i18n::text("msg.f3573541b40f45f4")
    );
    use std::io::Read;
    let mut bytes = Zeroizing::new(Vec::new());
    std::fs::File::open(path)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.114389ec56d0714b")))?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.ab3d0a86f1e45f07")))?;
    ensure!(
        bytes.len() <= limit,
        crate::i18n::text("msg.84d487aa70c6da06")
    );
    check_cancel(cancel)?;
    Ok(Zeroizing::new(
        std::str::from_utf8(&bytes)
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.89d4b044ae1a561a")))?
            .into(),
    ))
}
fn oauth_refresh_enabled(profile: &ConnectionProfile, busy: bool, has_pending: bool) -> bool {
    let cloud = matches!(
        profile.provider_id.as_str(),
        "watsonx" | "sap-ai-core" | "google-vertex" | "azure" | "amazon-bedrock"
    ) || (profile.provider_id == "gitlab" && profile.auth == AuthMethod::GitLabPat);
    !busy
        && !has_pending
        && !cloud
        && (if profile.provider_id == "gitlab" {
            profile.credential_id.is_some() && profile.auth != AuthMethod::GitLabPat
        } else {
            profile.access_credential_id.is_some()
        })
        && profile.provider_id != "poe"
}

#[derive(Clone)]
struct CopilotRefreshMetadata {
    account_id: String,
    api_origin: String,
}

fn extract_copilot_refresh_metadata(
    value: &Value,
    profile: &ConnectionProfile,
) -> Result<CopilotRefreshMetadata> {
    let expected_origin = Url::parse(&profile.endpoint)?
        .origin()
        .ascii_serialization();
    let account_id = value["copilot_account_id"]
        .as_str()
        .context(crate::i18n::text("msg.409417bfc48c3bc0"))?;
    let api_origin = value["copilot_api_origin"]
        .as_str()
        .context(crate::i18n::text("msg.409417bfc48c3bc0"))?;
    ensure!(
        value["provider"].as_str() == Some("github-copilot")
            && value["copilot_identity_verified"].as_bool() == Some(true)
            && value["copilot_entitlement_verified"].as_bool() == Some(true)
            && account_id.starts_with("github:")
            && account_id[7..].parse::<u64>().is_ok_and(|id| id > 0)
            && profile
                .public_settings
                .get("account")
                .is_some_and(|expected| expected == account_id)
            && api_origin == expected_origin,
        crate::i18n::text("msg.409417bfc48c3bc0")
    );
    Ok(CopilotRefreshMetadata {
        account_id: account_id.to_owned(),
        api_origin: api_origin.to_owned(),
    })
}

fn apply_copilot_refresh_metadata(
    payload: Zeroizing<String>,
    profile: &ConnectionProfile,
    meta: Option<&CopilotRefreshMetadata>,
) -> Result<Zeroizing<String>> {
    if profile.provider_id != "github-copilot" {
        return Ok(payload);
    }
    let meta = meta.context(crate::i18n::text("msg.409417bfc48c3bc0"))?;
    let expected_origin = Url::parse(&profile.endpoint)?
        .origin()
        .ascii_serialization();
    ensure!(
        meta.account_id.starts_with("github:")
            && meta.account_id[7..].parse::<u64>().is_ok_and(|id| id > 0)
            && profile
                .public_settings
                .get("account")
                .is_some_and(|expected| expected == &meta.account_id)
            && meta.api_origin == expected_origin,
        crate::i18n::text("msg.409417bfc48c3bc0")
    );
    let mut value: Value = serde_json::from_str(&payload)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.7bd9c660910da49d")))?;
    value["provider"] = json!("github-copilot");
    value["copilot_identity_verified"] = json!(true);
    value["copilot_account_id"] = json!(meta.account_id);
    value["copilot_entitlement_verified"] = json!(true);
    value["copilot_api_origin"] = json!(meta.api_origin);
    let result = Zeroizing::new(serde_json::to_string(&value)?);
    wipe_json(&mut value);
    Ok(result)
}

fn token_payload(
    access: &str,
    refresh: Option<&str>,
    expires_at: u64,
    client: Option<&OAuthClient>,
) -> Result<Zeroizing<String>> {
    let mut value = json!({"access_token":access,"token_type":"Bearer","expires_at":expires_at});
    if let Some(refresh) = refresh {
        value["refresh_token"] = json!(refresh);
    }
    if let Some(client) = client {
        value["client_id"] = json!(client.client_id);
        value["issuer"] = json!(client.issuer.as_str());
        value["scope"] = json!(client.scope);
    }
    let result = Zeroizing::new(serde_json::to_string(&value)?);
    wipe_json(&mut value);
    Ok(result)
}
fn wipe_json(value: &mut Value) {
    match value {
        Value::String(s) => s.zeroize(),
        Value::Array(v) => v.iter_mut().for_each(wipe_json),
        Value::Object(v) => v.values_mut().for_each(wipe_json),
        _ => {}
    }
}
fn apply_discovery_credential(
    request: &mut HttpRequest,
    profile: &ConnectionProfile,
    credential: &MemoryCredential,
) -> Result<()> {
    if profile.provider_id == "amazon-bedrock" && credential.kind == CredentialKind::AwsSession {
        let credentials = ai_cloud_auth::AwsSession::from_json(&credential.secret)?;
        let region = profile
            .public_settings
            .get("region")
            .context(crate::i18n::text("msg.0b989f172a117732"))?;
        return ai_cloud_auth::sign_aws(
            request,
            &credentials,
            &crate::ai_cloud_routes::AwsSigningScope {
                region: region.clone(),
                service: if profile
                    .public_settings
                    .get("discovery_kind")
                    .is_some_and(|v| v == "mantle")
                {
                    "bedrock-mantle".into()
                } else {
                    "bedrock".into()
                },
            },
            SystemTime::now(),
        );
    }
    match credential.kind {
        CredentialKind::OAuthTokens => {
            let mut value: Value = serde_json::from_str(&credential.secret)
                .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.85f2c0be718cfa72")))?;
            let result = (|| -> Result<()> {
                let token = value["access_token"]
                    .as_str()
                    .context(crate::i18n::text("msg.98f7818029e7ed16"))?;
                let expiry = value["expires_at"]
                    .as_u64()
                    .context(crate::i18n::text("msg.5a1f94398a6b6a4a"))?;
                ensure!(
                    expiry > SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() + 30,
                    crate::i18n::text("msg.7f4d3d305c9d2c08")
                );
                ai_cloud_auth::bearer(&mut request.headers, token)
            })();
            wipe_json(&mut value);
            result
        }
        CredentialKind::ApiKey => {
            ensure!(
                !matches!(
                    profile.provider_id.as_str(),
                    "watsonx" | "sap-ai-core" | "google-vertex" | "azure"
                ),
                crate::i18n::text("msg.f0f0521d24ff5548")
            );
            ai_cloud_auth::bearer(&mut request.headers, &credential.secret)
        }
        _ => bail!(crate::i18n::text("msg.664a383e2f9dae0f")),
    }
}
fn validate_copilot_entitlement(bytes: &[u8], profile: &ConnectionProfile) -> Result<()> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.c939a815f5e524c9")))?;
    ensure!(
        value["chat_enabled"].as_bool() == Some(true),
        crate::i18n::text("msg.77cc2f94c4ed50eb")
    );
    {
        let endpoint = value["endpoints"]["api"]
            .as_str()
            .context(crate::i18n::text("msg.65999e6649ab899d"))?;
        let actual = ai_transport::canonical_destination(
            &Url::parse(endpoint)
                .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.42e5a34a8aaca38f")))?,
        )?;
        let expected = Url::parse(&profile.endpoint)?;
        ensure!(
            actual.origin() == expected.origin(),
            crate::i18n::text("msg.ffa2e2da456ba202")
        );
    }
    Ok(())
}
fn cloud_next_page(kind: &CloudDecode, current: &Url, bytes: &[u8]) -> Result<Option<Url>> {
    ensure!(
        bytes.len() <= 4 * 1024 * 1024,
        "Discovery response too large"
    );
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.5c3c90be3a5bc662")))?;
    let (field, query) = match kind {
        CloudDecode::Azure => ("nextLink", None),
        CloudDecode::Vertex => ("nextPageToken", Some("pageToken")),
        CloudDecode::BedrockModels | CloudDecode::BedrockProfiles => {
            ("nextToken", Some("nextToken"))
        }
        CloudDecode::Databricks => ("next_page_token", Some("page_token")),
        CloudDecode::Sap => ("nextLink", None),
        CloudDecode::Watsonx => ("nextLink", None),
    };
    let Some(raw) = value.get(field).filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let token = raw
        .as_str()
        .context(crate::i18n::text("msg.5ba141a3453996b5"))?;
    if token.is_empty() {
        return Ok(None);
    }
    ensure!(
        token.len() <= 8192 && !token.chars().any(char::is_control),
        crate::i18n::text("msg.5ba141a3453996b5")
    );
    let mut next = if let Some(query) = query {
        let mut next = current.clone();
        let pairs: Vec<_> = current
            .query_pairs()
            .filter(|(key, _)| key != query)
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        next.set_query(None);
        {
            let mut target = next.query_pairs_mut();
            for (k, v) in pairs {
                target.append_pair(&k, &v);
            }
            target.append_pair(query, token);
        }
        next
    } else {
        current
            .join(token)
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.8bc00fa290915602")))?
    };
    ensure!(
        next.origin() == current.origin() && next.path() == current.path(),
        crate::i18n::text("msg.b8dc009d428ae9cb")
    );
    ensure!(
        next.username().is_empty() && next.password().is_none() && next.fragment().is_none(),
        crate::i18n::text("msg.8bc00fa290915602")
    );
    next = ai_transport::canonical_destination(&next)?;
    ensure!(next != *current, crate::i18n::text("msg.c649a7bb66325794"));
    Ok(Some(next))
}
fn decode_cloud(kind: &CloudDecode, bytes: &[u8]) -> Result<Vec<DiscoveredModel>> {
    ensure!(
        bytes.len() <= 4 * 1024 * 1024,
        crate::i18n::text("msg.25bd08313ba921c7")
    );
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.6febbe21e5589234")))?;
    ensure!(
        value.get("error").is_none(),
        crate::i18n::text("msg.cc0ed25e2d147556")
    );

    let (list, id_key, name_key, model_type) = match kind {
        CloudDecode::BedrockModels => ("modelSummaries", "modelId", "modelName", "chat"),
        CloudDecode::BedrockProfiles => (
            "inferenceProfileSummaries",
            "inferenceProfileId",
            "inferenceProfileName",
            "chat",
        ),
        CloudDecode::Azure => ("value", "name", "name", "deployment"),
        CloudDecode::Vertex => ("publisherModels", "name", "name", "chat"),
        CloudDecode::Databricks => ("endpoints", "name", "name", "deployment"),
        CloudDecode::Sap => ("resources", "id", "id", "deployment"),
        CloudDecode::Watsonx => ("resources", "model_id", "label", "chat"),
    };
    let items = value[list]
        .as_array()
        .context(crate::i18n::text("msg.c4f852ecce1e1749"))?;
    ensure!(
        items.len() <= 20000,
        crate::i18n::text("msg.4f30409b86ceb747")
    );
    let mut ids = std::collections::BTreeSet::new();
    items
        .iter()
        .map(|item| {
            let id = item[id_key]
                .as_str()
                .context(crate::i18n::text("msg.f4e2f6f6b9f0932c"))?;
            ensure!(
                !id.is_empty()
                    && id.len() <= 2048
                    && !id.chars().any(char::is_control)
                    && ids.insert(id),
                crate::i18n::text("msg.1e5553d6f37d5ffc")
            );
            let name = item[name_key].as_str().unwrap_or(id);
            ensure!(
                name.len() <= 4096 && !name.chars().any(char::is_control),
                crate::i18n::text("msg.35903d8129171746")
            );
            Ok(DiscoveredModel {
                id: id.into(),
                name: name.into(),
                model_type: model_type.into(),
                context: None,
                output: None,
                metadata: json!({"discovery_source":"cloud-account","live_inference_tested":false}),
            })
        })
        .collect()
}




