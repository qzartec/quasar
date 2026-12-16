use crate::{
    ai_cloud_routes::AwsSigningScope,
    ai_transport::{self, HttpRequest, Operation, RequestLease},
};
use anyhow::{bail, ensure, Context, Result};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use reqwest::{
    header::{HeaderMap, HeaderName, HeaderValue},
    Method,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use url::Url;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

#[derive(Clone, PartialEq, Eq)]
pub struct CloudIdentity {
    pub connection_id: String,
    pub account_scope: String,
    pub credential_generation: u64,
    pub revision: u64,
}
impl CloudIdentity {
    fn check(&self, lease: &RequestLease, operation: Operation) -> Result<()> {
        lease.check()?;
        let consent = lease.consent();
        ensure!(
            consent.operation == operation
                && consent.connection_id == self.connection_id
                && consent.account_scope == self.account_scope
                && consent.credential_generation == self.credential_generation
                && consent.revision == self.revision,
            crate::i18n::text("msg.6de8f78039dedfa0")
        );
        Ok(())
    }
}
#[derive(Clone)]
pub struct CloudToken {
    pub access_token: Zeroizing<String>,
    pub expires_at: u64,
    pub rotated_refresh_token: Option<Zeroizing<String>>,
}
impl CloudToken {
    pub fn usable_at(&self, now: u64) -> bool {
        self.expires_at > now.saturating_add(60)
    }
}
#[derive(Deserialize, Zeroize, ZeroizeOnDrop)]
struct TokenPayload {
    access_token: String,
    token_type: Option<String>,
    expires_in: u64,
    refresh_token: Option<String>,
}
fn now() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context(crate::i18n::text("msg.c50b7ae593f83ee9"))?
        .as_secs())
}
fn secret(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty() && value.len() <= 65536 && !value.chars().any(char::is_control),
        crate::i18n::text("msg.694a26156a25304b")
    );
    Ok(())
}
fn header(value: &str) -> Result<HeaderValue> {
    secret(value)?;
    let mut h = HeaderValue::from_str(value)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.0d5c80d595351566")))?;
    h.set_sensitive(true);
    Ok(h)
}
pub fn bearer(headers: &mut HeaderMap, token: &str) -> Result<()> {
    headers.insert("authorization", header(&format!("Bearer {token}"))?);
    Ok(())
}
fn cloud_url(value: &str) -> Result<Url> {
    let url = ai_transport::canonical_destination(
        &Url::parse(value)
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.1041f868cfc122ef")))?,
    )?;
    ensure!(
        url.scheme() == "https" && url.query().is_none(),
        crate::i18n::text("msg.fa9585e092bda323")
    );
    Ok(url)
}
fn post_form(url: Url, pairs: &[(&str, &str)]) -> HttpRequest {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs.iter().copied())
        .finish()
        .into_bytes();
    let mut headers = HeaderMap::new();
    headers.insert(
        "content-type",
        HeaderValue::from_static("application/x-www-form-urlencoded"),
    );
    HttpRequest {
        method: Method::POST,
        url,
        headers,
        body,
        max_response_bytes: 64 * 1024,
    }
}
fn post_json(url: Url, body: Value) -> Result<HttpRequest> {
    let mut headers = HeaderMap::new();
    headers.insert("content-type", HeaderValue::from_static("application/json"));
    Ok(HttpRequest {
        method: Method::POST,
        url,
        headers,
        body: serde_json::to_vec(&body)?,
        max_response_bytes: 64 * 1024,
    })
}

#[cfg_attr(not(test), allow(dead_code))]
pub struct CloudAuthRequest {
    request: HttpRequest,
    identity: CloudIdentity,
    #[cfg_attr(not(test), allow(dead_code))]
    audience: String,
    format: TokenFormat,
}
enum TokenFormat {
    OAuth,
    GoogleImpersonation,
}
#[cfg_attr(not(test), allow(dead_code))]
impl CloudAuthRequest {
    pub fn destination(&self) -> &Url {
        &self.request.url
    }
    #[cfg_attr(not(test), allow(dead_code))]
    fn cache_key(&self) -> String {
        use sha2::{Digest, Sha256};
        format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{}\n{}\n{}\n{}\n{}\n{}",
                    self.identity.connection_id,
                    self.identity.account_scope,
                    self.identity.credential_generation,
                    self.identity.revision,
                    self.request.url,
                    self.audience
                )
                .as_bytes()
            )
        )
    }
    pub async fn exchange(self, lease: &RequestLease) -> Result<CloudToken> {
        self.identity.check(lease, Operation::Authentication)?;
        let format = self.format;
        let mut response = ai_transport::execute(self.request, lease).await?;
        self.identity.check(lease, Operation::Authentication)?;
        let bytes = Zeroizing::new(std::mem::take(&mut response.body));
        parse_token(&bytes, now()?, format)
    }
}
fn parse_token(bytes: &[u8], now: u64, format: TokenFormat) -> Result<CloudToken> {
    ensure!(
        bytes.len() <= 64 * 1024,
        crate::i18n::text("msg.6dcb1ca04957fae2")
    );
    match format {
        TokenFormat::OAuth => {
            let p: TokenPayload = serde_json::from_slice(bytes)
                .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.1daf2d1cc9919a3f")))?;
            secret(&p.access_token)?;
            ensure!(
                p.token_type
                    .as_ref()
                    .is_none_or(|t| t.eq_ignore_ascii_case("bearer")),
                crate::i18n::text("msg.172cebae87c04753")
            );
            ensure!(
                p.expires_in >= 30 && p.expires_in <= 604800,
                crate::i18n::text("msg.f0416fa27d31373f")
            );
            if let Some(r) = &p.refresh_token {
                secret(r)?;
            }
            Ok(CloudToken {
                access_token: Zeroizing::new(p.access_token.clone()),
                expires_at: now
                    .checked_add(p.expires_in)
                    .context(crate::i18n::text("msg.73c95edf8367d400"))?,
                rotated_refresh_token: p.refresh_token.as_ref().map(|r| Zeroizing::new(r.clone())),
            })
        }
        TokenFormat::GoogleImpersonation => {
            #[derive(Deserialize, Zeroize, ZeroizeOnDrop)]
            #[serde(rename_all = "camelCase")]
            struct P {
                access_token: String,
                expire_time: String,
            }
            let p: P = serde_json::from_slice(bytes)
                .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.3b5209bd40357c58")))?;
            secret(&p.access_token)?;
            let expiry = chrono::DateTime::parse_from_rfc3339(&p.expire_time)
                .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.2aacc4249e0420e6")))?
                .timestamp();
            ensure!(
                expiry > 0 && (expiry as u64) > now + 30 && (expiry as u64) <= now + 86400,
                crate::i18n::text("msg.9564bf83dbe5b99f")
            );
            Ok(CloudToken {
                access_token: Zeroizing::new(p.access_token.clone()),
                expires_at: expiry as u64,
                rotated_refresh_token: None,
            })
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Default)]
pub struct TokenCache {
    entries: Mutex<BTreeMap<String, Arc<tokio::sync::Mutex<Option<CloudToken>>>>>,
}
#[cfg_attr(not(test), allow(dead_code))]
impl TokenCache {
    #[cfg_attr(not(test), allow(dead_code))]
    pub async fn exchange(
        &self,
        request: CloudAuthRequest,
        lease: &RequestLease,
    ) -> Result<CloudToken> {
        request.identity.check(lease, Operation::Authentication)?;
        let key = request.cache_key();
        let slot = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(key)
            .or_default()
            .clone();
        let mut slot = loop {
            lease.check()?;
            if let Ok(guard) = slot.try_lock() {
                break guard;
            }
            ai_transport::wait_for_poll(lease, std::time::Duration::from_millis(10)).await?;
        };
        lease.check()?;
        if let Some(token) = slot
            .as_ref()
            .filter(|token| token.usable_at(now().unwrap_or(u64::MAX)))
        {
            return Ok(token.clone());
        }
        let token = request.exchange(lease).await?;
        ensure!(
            token.rotated_refresh_token.is_none(),
            crate::i18n::text("msg.419ec7cc326922d3")
        );
        *slot = Some(token.clone());
        Ok(token)
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn clear(&self) {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }
}

pub fn ibm_iam(api_key: &str, identity: CloudIdentity) -> Result<CloudAuthRequest> {
    secret(api_key)?;
    Ok(CloudAuthRequest {
        request: post_form(
            cloud_url("https://iam.cloud.ibm.com/identity/token")?,
            &[
                ("grant_type", "urn:ibm:params:oauth:grant-type:apikey"),
                ("apikey", api_key),
            ],
        ),
        identity,
        audience: "watsonx.ai".into(),
        format: TokenFormat::OAuth,
    })
}

#[derive(Clone, Copy)]
pub enum AzureAudience {
    Foundry,
    Cognitive,
    Management,
}
impl AzureAudience {
    pub fn scope(self) -> &'static str {
        match self {
            Self::Foundry => "https://ai.azure.com/.default",
            Self::Cognitive => "https://cognitiveservices.azure.com/.default",
            Self::Management => "https://management.azure.com/.default",
        }
    }
}
pub fn entra_client_credentials(
    tenant: &str,
    client_id: &str,
    client_secret: &str,
    audience: AzureAudience,
    identity: CloudIdentity,
) -> Result<CloudAuthRequest> {
    ensure!(
        !tenant.is_empty()
            && tenant.len() <= 256
            && tenant
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c)),
        crate::i18n::text("msg.1d22cc6a81d2548a")
    );
    secret(client_id)?;
    secret(client_secret)?;
    Ok(CloudAuthRequest {
        request: post_form(
            cloud_url(&format!(
                "https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token"
            ))?,
            &[
                ("grant_type", "client_credentials"),
                ("client_id", client_id),
                ("client_secret", client_secret),
                ("scope", audience.scope()),
            ],
        ),
        identity,
        audience: audience.scope().into(),
        format: TokenFormat::OAuth,
    })
}

#[derive(Deserialize, Zeroize, ZeroizeOnDrop)]
struct SapKey {
    clientid: String,
    clientsecret: String,
    url: String,
    #[zeroize(skip)]
    serviceurls: BTreeMap<String, String>,
}
pub struct SapEndpoints {
    pub issuer: Url,
    pub service: Url,
}
fn sap_key(bytes: &str) -> Result<SapKey> {
    ensure!(
        bytes.len() <= 1024 * 1024,
        crate::i18n::text("msg.10941998b06ec0d7")
    );
    let key: SapKey = serde_json::from_str(bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.68a3181e5a73e363")))?;
    secret(&key.clientid)?;
    secret(&key.clientsecret)?;
    Ok(key)
}
pub fn inspect_sap_service_key(bytes: &str) -> Result<SapEndpoints> {
    let key = sap_key(bytes)?;
    let mut issuer = cloud_url(&key.url)?;
    ensure!(
        issuer.path().trim_matches('/').is_empty(),
        crate::i18n::text("msg.f9628c52cb4b9b77")
    );
    issuer.set_path("/oauth/token");
    let service = cloud_url(
        key.serviceurls
            .get("AI_API_URL")
            .context(crate::i18n::text("msg.2e9e3221359d7ddc"))?,
    )?;
    Ok(SapEndpoints { issuer, service })
}
pub fn sap_connection_endpoints(
    bytes: &str,
    profile_endpoint: &str,
    expected_issuer: Option<&str>,
) -> Result<SapEndpoints> {
    let endpoints = inspect_sap_service_key(bytes)?;
    let selected = cloud_url(profile_endpoint)?;
    let prefix = endpoints.service.path().trim_end_matches('/');
    ensure!(
        selected.origin() == endpoints.service.origin()
            && (selected.path() == prefix
                || selected
                    .path()
                    .strip_prefix(prefix)
                    .is_some_and(|tail| tail.starts_with('/'))),
        crate::i18n::text("msg.5b8bc400a52f215a")
    );
    if let Some(issuer) = expected_issuer.filter(|v| !v.is_empty()) {
        let mut issuer = cloud_url(issuer)?;
        if issuer.path().trim_matches('/').is_empty() {
            issuer.set_path("/oauth/token");
        }
        ensure!(
            issuer == endpoints.issuer,
            crate::i18n::text("msg.348e62a418db0644")
        );
    }
    Ok(endpoints)
}
pub fn sap_client_credentials(
    bytes: &str,
    expected: &SapEndpoints,
    identity: CloudIdentity,
) -> Result<CloudAuthRequest> {
    let endpoints = inspect_sap_service_key(bytes)?;
    ensure!(
        endpoints.issuer == expected.issuer && endpoints.service == expected.service,
        crate::i18n::text("msg.2e2c9180c07f3fc7")
    );
    let key = sap_key(bytes)?;
    let mut request = post_form(endpoints.issuer, &[("grant_type", "client_credentials")]);
    let basic = Zeroizing::new(STANDARD.encode(format!("{}:{}", key.clientid, key.clientsecret)));
    request.headers.insert(
        "authorization",
        header(&format!("Basic {}", basic.as_str()))?,
    );
    Ok(CloudAuthRequest {
        request,
        identity,
        audience: expected.service.to_string(),
        format: TokenFormat::OAuth,
    })
}

pub const GOOGLE_SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";
#[derive(Deserialize, Zeroize, ZeroizeOnDrop)]
struct GoogleKey {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    project_id: String,
    #[serde(default)]
    client_email: String,
    #[serde(default)]
    private_key: String,
    #[serde(default)]
    private_key_id: String,
    #[serde(default)]
    token_uri: String,
    #[serde(default)]
    client_id: String,
    #[serde(default)]
    client_secret: String,
    #[serde(default)]
    refresh_token: String,
    #[serde(default)]
    audience: String,
    #[serde(default)]
    subject_token_type: String,
    #[serde(default)]
    token_url: String,
    #[serde(default)]
    service_account_impersonation_url: String,
    #[serde(default)]
    #[zeroize(skip)]
    credential_source: Value,
}
fn google_key(bytes: &str) -> Result<GoogleKey> {
    ensure!(
        bytes.len() <= 1024 * 1024,
        crate::i18n::text("msg.6c095ff15bdd4b40")
    );
    serde_json::from_str(bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.ebd1d28f3a56705c")))
}
pub struct AdcEndpoints {
    pub token_url: Url,
    pub impersonation_url: Option<Url>,
    pub subject_file: Option<PathBuf>,
}
pub fn inspect_google_adc(bytes: &str, project: &str) -> Result<AdcEndpoints> {
    let key = google_key(bytes)?;
    let (token_url, subject_file) = match key.kind.as_str() {
        "service_account" => {
            ensure!(
                key.project_id == project,
                crate::i18n::text("msg.90b570d54ac4b80c")
            );
            ensure!(
                key.token_uri == "https://oauth2.googleapis.com/token",
                crate::i18n::text("msg.534e58e6c2ee2aa0")
            );
            (cloud_url(&key.token_uri)?, None)
        }
        "authorized_user" => {
            ensure!(
                key.token_uri.is_empty() || key.token_uri == "https://oauth2.googleapis.com/token",
                crate::i18n::text("msg.534e58e6c2ee2aa0")
            );
            (cloud_url("https://oauth2.googleapis.com/token")?, None)
        }
        "external_account" => {
            ensure!(
                key.token_url == "https://sts.googleapis.com/v1/token",
                crate::i18n::text("msg.d71d220c8857369f")
            );
            ensure!(
                key.audience.starts_with("//iam.googleapis.com/")
                    && !key.audience.chars().any(char::is_control),
                crate::i18n::text("msg.f790d550f36f89c8")
            );
            ensure!(
                key.credential_source.get("url").is_none()
                    && key.credential_source.get("executable").is_none()
                    && key.credential_source.get("environment_id").is_none(),
                crate::i18n::text("msg.f83478ae69642cc3")
            );
            let file = key
                .credential_source
                .get("file")
                .and_then(Value::as_str)
                .context(crate::i18n::text("msg.97b69e373b0e1d63"))?;
            let path = PathBuf::from(file);
            ensure!(
                path.is_absolute(),
                crate::i18n::text("msg.09252154170b6b04")
            );
            (cloud_url(&key.token_url)?, Some(path))
        }
        _ => bail!(crate::i18n::text("msg.f6eedc92b626356e")),
    };
    let impersonation_url = if key.service_account_impersonation_url.is_empty() {
        None
    } else {
        let url = cloud_url(&key.service_account_impersonation_url)?;
        ensure!(
            url.host_str() == Some("iamcredentials.googleapis.com")
                && url.path().starts_with("/v1/projects/-/serviceAccounts/")
                && url.path().ends_with(":generateAccessToken"),
            crate::i18n::text("msg.a478b32a1be9a7af")
        );
        Some(url)
    };
    Ok(AdcEndpoints {
        token_url,
        impersonation_url,
        subject_file,
    })
}
fn service_account_assertion(key: &GoogleKey, now: u64) -> Result<Zeroizing<String>> {
    use rustls::pki_types::pem::PemObject;
    ensure!(
        key.client_email.ends_with(".iam.gserviceaccount.com"),
        crate::i18n::text("msg.04c10dd6f6a73a53")
    );
    let der = rustls::pki_types::PrivateKeyDer::from_pem_slice(key.private_key.as_bytes())
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.ecb3034cc94370b3")))?;
    let signing = rustls::crypto::ring::sign::any_supported_type(&der)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.a9743042fbc6e298")))?;
    let signer = signing
        .choose_scheme(&[rustls::SignatureScheme::RSA_PKCS1_SHA256])
        .context(crate::i18n::text("msg.0bdde4cd688026ec"))?;
    let mut head = json!({"alg":"RS256","typ":"JWT"});
    if !key.private_key_id.is_empty() {
        head["kid"] = json!(key.private_key_id);
    }
    let claims = json!({"iss":key.client_email,"scope":GOOGLE_SCOPE,"aud":"https://oauth2.googleapis.com/token","iat":now,"exp":now.checked_add(3600).context(crate::i18n::text("msg.f505cdeb67a1f6b6"))?});
    let unsigned = Zeroizing::new(format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&head)?),
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims)?)
    ));
    let signature = signer
        .sign(unsigned.as_bytes())
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.ea3f46fd30c268be")))?;
    Ok(Zeroizing::new(format!(
        "{}.{}",
        unsigned.as_str(),
        URL_SAFE_NO_PAD.encode(signature)
    )))
}
pub fn google_adc(
    bytes: &str,
    project: &str,
    subject_token: Option<&str>,
    identity: CloudIdentity,
    time: u64,
) -> Result<CloudAuthRequest> {
    let endpoints = inspect_google_adc(bytes, project)?;
    let key = google_key(bytes)?;
    let request = match key.kind.as_str() {
        "service_account" => {
            let assertion = service_account_assertion(&key, time)?;
            post_form(
                endpoints.token_url,
                &[
                    ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
                    ("assertion", assertion.as_str()),
                ],
            )
        }
        "authorized_user" => {
            secret(&key.client_id)?;
            secret(&key.client_secret)?;
            secret(&key.refresh_token)?;
            post_form(
                endpoints.token_url,
                &[
                    ("grant_type", "refresh_token"),
                    ("client_id", &key.client_id),
                    ("client_secret", &key.client_secret),
                    ("refresh_token", &key.refresh_token),
                ],
            )
        }
        "external_account" => {
            let subject = subject_token.context(crate::i18n::text("msg.49bb5fae68a30d82"))?;
            secret(subject)?;
            ensure!(
                matches!(
                    key.subject_token_type.as_str(),
                    "urn:ietf:params:oauth:token-type:jwt"
                        | "urn:ietf:params:oauth:token-type:id_token"
                        | "urn:ietf:params:oauth:token-type:saml2"
                ),
                crate::i18n::text("msg.0057e85334c6f5e9")
            );
            post_form(
                endpoints.token_url,
                &[
                    (
                        "grant_type",
                        "urn:ietf:params:oauth:grant-type:token-exchange",
                    ),
                    ("audience", &key.audience),
                    (
                        "requested_token_type",
                        "urn:ietf:params:oauth:token-type:access_token",
                    ),
                    ("subject_token_type", &key.subject_token_type),
                    ("subject_token", subject),
                    ("scope", GOOGLE_SCOPE),
                ],
            )
        }
        _ => unreachable!(),
    };
    Ok(CloudAuthRequest {
        request,
        identity,
        audience: format!("{project}:{GOOGLE_SCOPE}:{}", key.audience),
        format: TokenFormat::OAuth,
    })
}
pub fn read_workload_subject(
    bytes: &str,
    project: &str,
    explicit_path: &Path,
    lease: &RequestLease,
) -> Result<Zeroizing<String>> {
    lease.check()?;
    ensure!(
        lease.consent().operation == Operation::Authentication,
        crate::i18n::text("msg.e0a6ebb0e37843ca")
    );
    let endpoints = inspect_google_adc(bytes, project)?;
    let selected = endpoints
        .subject_file
        .context(crate::i18n::text("msg.e523fec0e7df638a"))?;
    ensure!(
        selected == explicit_path,
        crate::i18n::text("msg.12d84f744526d159")
    );
    let mut content = Zeroizing::new(Vec::new());
    std::fs::File::open(explicit_path)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.d3a9b13fa8c2246d")))?
        .take(65537)
        .read_to_end(&mut content)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.63aaed000a089f90")))?;
    ensure!(
        content.len() <= 65536,
        crate::i18n::text("msg.0970f8a6451116c3")
    );
    let key = google_key(bytes)?;
    let token = match key
        .credential_source
        .get("format")
        .and_then(|f| f.get("type"))
        .and_then(Value::as_str)
    {
        None | Some("text") => std::str::from_utf8(&content)
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.40c7aaf3cacd7234")))?
            .trim()
            .to_owned(),
        Some("json") => {
            let field = key.credential_source["format"]["subject_token_field_name"]
                .as_str()
                .context(crate::i18n::text("msg.ec2803598e4b7361"))?;
            let mut json: Value = serde_json::from_slice(&content)
                .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.e6d6bdfea171b28a")))?;
            let result = json
                .get(field)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .context(crate::i18n::text("msg.60caf8d7b554fd7b"));
            fn wipe(v: &mut Value) {
                match v {
                    Value::String(s) => s.zeroize(),
                    Value::Array(a) => {
                        for v in a {
                            wipe(v)
                        }
                    }
                    Value::Object(o) => {
                        for v in o.values_mut() {
                            wipe(v)
                        }
                    }
                    _ => {}
                }
            }
            wipe(&mut json);
            result?
        }
        _ => bail!(crate::i18n::text("msg.fe15f4e5ec5afca3")),
    };
    secret(&token)?;
    lease.check()?;
    Ok(Zeroizing::new(token))
}
pub fn google_impersonation(
    url: Url,
    token: &CloudToken,
    identity: CloudIdentity,
) -> Result<CloudAuthRequest> {
    ensure!(
        url.host_str() == Some("iamcredentials.googleapis.com")
            && url.path().starts_with("/v1/projects/-/serviceAccounts/")
            && url.path().ends_with(":generateAccessToken"),
        crate::i18n::text("msg.0a5c670bbaf9214b")
    );
    let mut request = post_json(
        cloud_url(url.as_str())?,
        json!({"scope":[GOOGLE_SCOPE],"lifetime":"3600s"}),
    )?;
    bearer(&mut request.headers, &token.access_token)?;
    Ok(CloudAuthRequest {
        request,
        identity,
        audience: GOOGLE_SCOPE.into(),
        format: TokenFormat::GoogleImpersonation,
    })
}

#[derive(Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct AwsSession {
    access_key_id: String,
    secret_access_key: String,
    #[serde(default)]
    session_token: Option<String>,
    #[serde(default)]
    expiry: Option<u64>,
}
impl AwsSession {
    pub fn credential_payload(&self) -> Result<Zeroizing<String>> {
        Ok(Zeroizing::new(serde_json::to_string(
            &json!({"access_key_id":self.access_key_id,"secret_access_key":self.secret_access_key,"session_token":self.session_token,"expiry":self.expiry}),
        )?))
    }
    pub fn from_json(bytes: &str) -> Result<Self> {
        ensure!(
            bytes.len() <= 128 * 1024,
            crate::i18n::text("msg.0cfcde1859f645c6")
        );
        let value: Self = serde_json::from_str(bytes)
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.ce393f627f9cd9b0")))?;
        value.validate(now()?)?;
        Ok(value)
    }
    fn validate(&self, time: u64) -> Result<()> {
        secret(&self.access_key_id)?;
        secret(&self.secret_access_key)?;
        if let Some(token) = &self.session_token {
            secret(token)?;
        }
        ensure!(
            self.expiry.is_none_or(|expiry| expiry > time + 30),
            crate::i18n::text("msg.9006b36745a3bb46")
        );
        Ok(())
    }
}
pub fn sign_aws(
    request: &mut HttpRequest,
    credentials: &AwsSession,
    scope: &AwsSigningScope,
    time: SystemTime,
) -> Result<()> {
    use aws_sigv4::{
        http_request::{sign, SignableBody, SignableRequest, SigningSettings},
        sign::v4,
    };
    ensure!(
        matches!(scope.service.as_str(), "bedrock" | "bedrock-mantle" | "sts"),
        crate::i18n::text("msg.15d67d1fa78faa15")
    );
    ensure!(
        !scope.region.is_empty()
            && scope
                .region
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-'),
        crate::i18n::text("msg.00db4f33fe003c07")
    );
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .context(crate::i18n::text("msg.e71fb65f1ba58e3b"))?
        .as_secs();
    credentials.validate(seconds)?;
    let identity = aws_sdk_s3::config::Credentials::new(
        credentials.access_key_id.clone(),
        credentials.secret_access_key.clone(),
        credentials.session_token.clone(),
        credentials
            .expiry
            .map(|n| UNIX_EPOCH + std::time::Duration::from_secs(n)),
        "qzartec-explicit-source",
    )
    .into();
    let params = v4::SigningParams::builder()
        .identity(&identity)
        .region(&scope.region)
        .name(&scope.service)
        .time(time)
        .settings(SigningSettings::default())
        .build()
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.c92e17b4807b9339")))?
        .into();
    let headers = request
        .headers
        .iter()
        .map(|(name, value)| {
            Ok((
                name.as_str(),
                value
                    .to_str()
                    .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.e0411e5b3a366113")))?,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    let signable = SignableRequest::new(
        request.method.as_str(),
        request.url.as_str(),
        headers.into_iter(),
        SignableBody::Bytes(&request.body),
    )
    .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.6170ae07b2055696")))?;
    let (instructions, _) = sign(signable, &params)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.4d78306fb3525b3d")))?
        .into_parts();
    ensure!(
        instructions.params().is_empty(),
        crate::i18n::text("msg.8c3e8ff75daa7e49")
    );
    for (name, value) in instructions.headers() {
        let mut value = HeaderValue::from_str(value)
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.5b613bbb9460ffc6")))?;
        if matches!(name, "authorization" | "x-amz-security-token") {
            value.set_sensitive(true);
        }
        request.headers.insert(
            HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.d1e610c05625fa4f")))?,
            value,
        );
    }
    Ok(())
}

pub fn aws_profile_names(bytes: &str) -> Result<Vec<String>> {
    Ok(parse_ini(bytes)?
        .keys()
        .filter(|name| !name.starts_with("sso-session "))
        .cloned()
        .collect())
}
struct SecretIni(BTreeMap<String, BTreeMap<String, String>>);
impl std::ops::Deref for SecretIni {
    type Target = BTreeMap<String, BTreeMap<String, String>>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl std::ops::DerefMut for SecretIni {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl Drop for SecretIni {
    fn drop(&mut self) {
        for fields in self.0.values_mut() {
            for value in fields.values_mut() {
                value.zeroize();
            }
        }
    }
}
fn parse_ini(bytes: &str) -> Result<SecretIni> {
    ensure!(
        bytes.len() <= 1024 * 1024,
        crate::i18n::text("msg.542cec886e7ecd9d")
    );
    let mut profiles = SecretIni(BTreeMap::new());
    let mut section = None;
    for line in bytes.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let name = line[1..line.len() - 1]
                .trim()
                .strip_prefix("profile ")
                .unwrap_or(&line[1..line.len() - 1])
                .trim();
            ensure!(
                !name.is_empty()
                    && name.len() <= 256
                    && !name.chars().any(char::is_control)
                    && !profiles.contains_key(name),
                crate::i18n::text("msg.c7238d50b4661bca")
            );
            profiles.insert(name.into(), BTreeMap::new());
            section = Some(name.to_owned());
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .context(crate::i18n::text("msg.fc84ff6127e8685f"))?;
        let profile = profiles
            .get_mut(
                section
                    .as_ref()
                    .context(crate::i18n::text("msg.5e7864033edc9cb1"))?,
            )
            .context(crate::i18n::text("msg.6f94125c3d87da88"))?;
        ensure!(
            profile
                .insert(key.trim().into(), value.trim().into())
                .is_none(),
            crate::i18n::text("msg.a6e67e92a607fc6e")
        );
    }
    Ok(profiles)
}
pub fn aws_profile_region(bytes: &str, profile: &str) -> Result<Option<String>> {
    let profiles = parse_ini(bytes)?;
    let selected = profiles
        .get(profile)
        .context(crate::i18n::text("msg.5ef6f7ddff64f97d"))?;
    let region = selected.get("region").cloned();
    if let Some(region) = &region {
        aws_region(region)?;
    }
    Ok(region)
}
#[cfg_attr(not(test), allow(dead_code))]
pub struct AwsSelectedProfile {
    pub credentials: AwsSession,
    pub role_arn: Option<String>,
    pub session_name: Option<String>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub region: Option<String>,
}
pub fn aws_selected_profile(bytes: &str, profile: &str) -> Result<AwsSelectedProfile> {
    let profiles = parse_ini(bytes)?;
    let selected = profiles
        .get(profile)
        .context(crate::i18n::text("msg.5ef6f7ddff64f97d"))?;
    let region = aws_profile_region(bytes, profile)?;
    if let Some(role) = selected.get("role_arn") {
        ensure!(
            !selected.keys().any(|key| matches!(
                key.as_str(),
                "credential_process"
                    | "credential_source"
                    | "sso_session"
                    | "sso_start_url"
                    | "web_identity_token_file"
                    | "mfa_serial"
                    | "external_id"
            )),
            crate::i18n::text("msg.d9cf65f6a3a07e39")
        );
        let source = selected
            .get("source_profile")
            .context(crate::i18n::text("msg.34eb536296d66716"))?;
        ensure!(source != profile, crate::i18n::text("msg.3235968e18b48b74"));
        let source_fields = profiles
            .get(source)
            .context(crate::i18n::text("msg.f6684c4a18b3af40"))?;
        ensure!(
            !source_fields.contains_key("source_profile")
                && !source_fields.contains_key("role_arn"),
            crate::i18n::text("msg.fa1781df00379751")
        );
        ensure!(
            (role.starts_with("arn:aws:")
                || role.starts_with("arn:aws-cn:")
                || role.starts_with("arn:aws-us-gov:"))
                && role.contains(":role/")
                && role.len() <= 2048
                && !role.chars().any(char::is_control),
            crate::i18n::text("msg.6e41bdce81d3927b")
        );
        Ok(AwsSelectedProfile {
            credentials: aws_static_profile(bytes, source)?,
            role_arn: Some(role.clone()),
            session_name: selected.get("role_session_name").cloned(),
            region,
        })
    } else {
        Ok(AwsSelectedProfile {
            credentials: aws_static_profile(bytes, profile)?,
            role_arn: None,
            session_name: None,
            region,
        })
    }
}
pub fn aws_static_profile(bytes: &str, profile: &str) -> Result<AwsSession> {
    let mut profiles = parse_ini(bytes)?;
    let selected = profiles
        .get_mut(profile)
        .context(crate::i18n::text("msg.8ca58d3c0001d431"))?;
    ensure!(
        !selected.keys().any(|k| matches!(
            k.as_str(),
            "credential_process"
                | "sso_session"
                | "sso_start_url"
                | "role_arn"
                | "credential_source"
                | "web_identity_token_file"
        )),
        crate::i18n::text("msg.0ad7acf9be104c38")
    );
    let result = AwsSession {
        access_key_id: selected
            .remove("aws_access_key_id")
            .context(crate::i18n::text("msg.d399f8d4368ec52b"))?,
        secret_access_key: selected
            .remove("aws_secret_access_key")
            .context(crate::i18n::text("msg.4f73b7e182b5bb24"))?,
        session_token: selected.remove("aws_session_token"),
        expiry: None,
    };
    result.validate(now()?)?;
    Ok(result)
}

pub struct AwsSsoProfile {
    pub region: String,
    pub start_url: Url,
    pub account_id: String,
    pub role_name: String,
}
pub fn aws_sso_profile(bytes: &str, profile: &str) -> Result<AwsSsoProfile> {
    let profiles = parse_ini(bytes)?;
    let selected = profiles
        .get(profile)
        .context(crate::i18n::text("msg.5ef6f7ddff64f97d"))?;
    let session = if let Some(name) = selected.get("sso_session") {
        profiles
            .get(&format!("sso-session {name}"))
            .context(crate::i18n::text("msg.24e6301ac3f3603b"))?
    } else {
        selected
    };
    let field = |map: &BTreeMap<String, String>, name: &str| {
        map.get(name)
            .cloned()
            .context(crate::i18n::text("msg.7fa138afc0abf447"))
    };
    let region = field(session, "sso_region")?;
    aws_region(&region)?;
    let start_url = cloud_url(&field(session, "sso_start_url")?)?;
    let account_id = field(selected, "sso_account_id")?;
    let role_name = field(selected, "sso_role_name")?;
    aws_role_selection(&account_id, &role_name)?;
    ensure!(
        !selected.contains_key("credential_process") && !selected.contains_key("credential_source"),
        crate::i18n::text("msg.dc49ccb38a88a0b7")
    );
    Ok(AwsSsoProfile {
        region,
        start_url,
        account_id,
        role_name,
    })
}
fn aws_region(region: &str) -> Result<()> {
    ensure!(
        !region.is_empty()
            && region.len() <= 64
            && region
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-'),
        crate::i18n::text("msg.087c7064f8d2b923")
    );
    Ok(())
}
fn aws_role_selection(account: &str, role: &str) -> Result<()> {
    ensure!(
        account.len() == 12 && account.bytes().all(|c| c.is_ascii_digit()),
        crate::i18n::text("msg.ae38a426f31a54a9")
    );
    ensure!(
        !role.is_empty()
            && role.len() <= 64
            && role
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_+=,.@-".contains(&c)),
        crate::i18n::text("msg.38bd60cc797297c9")
    );
    Ok(())
}
fn aws_sso_url(region: &str, path: &str) -> Result<Url> {
    aws_region(region)?;
    cloud_url(&format!("https://oidc.{region}.amazonaws.com/{path}"))
}

#[derive(Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
pub struct AwsSsoRegistration {
    pub client_id: String,
    client_secret: String,
    pub client_secret_expires_at: u64,
}
#[derive(Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
pub struct AwsSsoDevice {
    device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: Option<String>,
    pub expires_in: u64,
    pub interval: u64,
}
pub fn aws_sso_register_request(region: &str) -> Result<HttpRequest> {
    post_json(
        aws_sso_url(region, "client/register")?,
        json!({"clientName":"QUASAR","clientType":"public","scopes":["sso:account:access"]}),
    )
}
pub fn aws_sso_device_request(
    region: &str,
    registration: &AwsSsoRegistration,
    start: &Url,
) -> Result<HttpRequest> {
    ensure!(
        registration.client_secret_expires_at > now()? + 30,
        crate::i18n::text("msg.9aa08f2b487eeb75")
    );
    cloud_url(start.as_str())?;
    post_json(
        aws_sso_url(region, "device_authorization")?,
        json!({"clientId":registration.client_id,"clientSecret":registration.client_secret,"startUrl":start.as_str()}),
    )
}
pub fn aws_sso_poll_request(
    region: &str,
    registration: &AwsSsoRegistration,
    device: &AwsSsoDevice,
) -> Result<HttpRequest> {
    post_json(
        aws_sso_url(region, "token")?,
        json!({"clientId":registration.client_id,"clientSecret":registration.client_secret,"deviceCode":device.device_code,"grantType":"urn:ietf:params:oauth:grant-type:device_code"}),
    )
}
pub async fn execute_aws_sso(
    request: HttpRequest,
    identity: &CloudIdentity,
    lease: &RequestLease,
) -> Result<ai_transport::OAuthResponse> {
    identity.check(lease, Operation::Authentication)?;
    let response = ai_transport::execute_oauth(request, lease).await?;
    identity.check(lease, Operation::Authentication)?;
    Ok(response)
}
pub fn parse_aws_sso_registration(bytes: &[u8]) -> Result<AwsSsoRegistration> {
    ensure!(
        bytes.len() <= 65536,
        crate::i18n::text("msg.46d6afd8b2aef543")
    );
    let value: AwsSsoRegistration = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.2ba58f99ca386cc8")))?;
    secret(&value.client_id)?;
    secret(&value.client_secret)?;
    ensure!(
        value.client_secret_expires_at > now()? + 30,
        crate::i18n::text("msg.3257e47c23b2485f")
    );
    Ok(value)
}
pub fn parse_aws_sso_device(bytes: &[u8]) -> Result<AwsSsoDevice> {
    ensure!(
        bytes.len() <= 65536,
        crate::i18n::text("msg.46d6afd8b2aef543")
    );
    let value: AwsSsoDevice = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.04a5e626b7c2e48e")))?;
    secret(&value.device_code)?;
    secret(&value.user_code)?;
    cloud_url(&value.verification_uri)?;
    if let Some(complete) = &value.verification_uri_complete {
        let url = Url::parse(complete)
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.ef0eca4652ab4576")))?;
        ensure!(
            url.scheme() == "https"
                && url.origin() == cloud_url(&value.verification_uri)?.origin()
                && url.username().is_empty()
                && url.password().is_none(),
            crate::i18n::text("msg.d8e7001480d8261d")
        );
    }
    ensure!(
        value.expires_in > 0
            && value.expires_in <= 1800
            && value.interval > 0
            && value.interval <= 60,
        crate::i18n::text("msg.b8a3edc3038ddac8")
    );
    Ok(value)
}
pub fn parse_aws_sso_token(bytes: &[u8], time: u64) -> Result<CloudToken> {
    #[derive(Deserialize, Zeroize, ZeroizeOnDrop)]
    #[serde(rename_all = "camelCase")]
    struct T {
        access_token: String,
        expires_in: u64,
        refresh_token: Option<String>,
    }
    ensure!(
        bytes.len() <= 65536,
        crate::i18n::text("msg.e66a23f0d3139fb4")
    );
    let token: T = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.721db93a4f83aae2")))?;
    secret(&token.access_token)?;
    ensure!(
        token.expires_in >= 30 && token.expires_in <= 86400,
        crate::i18n::text("msg.6c894da4b69d9288")
    );
    Ok(CloudToken {
        access_token: Zeroizing::new(token.access_token.clone()),
        expires_at: time
            .checked_add(token.expires_in)
            .context(crate::i18n::text("msg.7767455b1cc714e6"))?,
        rotated_refresh_token: token
            .refresh_token
            .as_ref()
            .map(|r| Zeroizing::new(r.clone())),
    })
}
pub fn aws_sso_role_request(
    region: &str,
    account: &str,
    role: &str,
    token: &CloudToken,
) -> Result<HttpRequest> {
    aws_region(region)?;
    aws_role_selection(account, role)?;
    ensure!(
        token.usable_at(now()?),
        crate::i18n::text("msg.2e5c3e1e4a679c4a")
    );
    let mut url = Url::parse(&format!(
        "https://portal.sso.{region}.amazonaws.com/federation/credentials"
    ))
    .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.f12800c4debce095")))?;
    url.query_pairs_mut()
        .append_pair("account_id", account)
        .append_pair("role_name", role);
    let url = ai_transport::canonical_destination(&url)?;
    let mut headers = HeaderMap::new();
    headers.insert("x-amz-sso_bearer_token", header(&token.access_token)?);
    Ok(HttpRequest {
        method: Method::GET,
        url,
        headers,
        body: Vec::new(),
        max_response_bytes: 65536,
    })
}
pub fn parse_aws_sso_role(bytes: &[u8], time: u64) -> Result<AwsSession> {
    #[derive(Deserialize, Zeroize, ZeroizeOnDrop)]
    #[serde(rename_all = "camelCase")]
    struct R {
        access_key_id: String,
        secret_access_key: String,
        session_token: String,
        expiration: u64,
    }
    #[derive(Deserialize, Zeroize, ZeroizeOnDrop)]
    #[serde(rename_all = "camelCase")]
    struct P {
        role_credentials: R,
    }
    ensure!(
        bytes.len() <= 65536,
        crate::i18n::text("msg.6d0c28450bcad1ef")
    );
    let parsed: P = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.df0daf6253afd663")))?;
    let p = &parsed.role_credentials;
    let session = AwsSession {
        access_key_id: p.access_key_id.clone(),
        secret_access_key: p.secret_access_key.clone(),
        session_token: Some(p.session_token.clone()),
        expiry: Some(p.expiration / 1000),
    };
    session.validate(time)?;
    Ok(session)
}

pub fn aws_assume_role_destination(region: &str) -> Result<Url> {
    aws_region(region)?;
    let suffix = if region.starts_with("cn-") {
        "amazonaws.com.cn"
    } else {
        "amazonaws.com"
    };
    cloud_url(&format!("https://sts.{region}.{suffix}"))
}
pub fn aws_assume_role_request(
    region: &str,
    role_arn: &str,
    session_name: &str,
    source: &AwsSession,
    time: SystemTime,
) -> Result<HttpRequest> {
    aws_region(region)?;
    ensure!(
        role_arn.starts_with("arn:aws:")
            || role_arn.starts_with("arn:aws-us-gov:")
            || role_arn.starts_with("arn:aws-cn:"),
        crate::i18n::text("msg.f93976c2d811a37e")
    );
    ensure!(
        role_arn.contains(":role/")
            && role_arn.len() <= 2048
            && !role_arn.chars().any(char::is_control),
        crate::i18n::text("msg.f93976c2d811a37e")
    );
    ensure!(
        !session_name.is_empty()
            && session_name.len() <= 64
            && session_name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_+=,.@-".contains(&c)),
        crate::i18n::text("msg.2b58d5ff9be1ae6e")
    );
    let suffix = if region.starts_with("cn-") {
        "amazonaws.com.cn"
    } else {
        "amazonaws.com"
    };
    let mut request = post_form(
        cloud_url(&format!("https://sts.{region}.{suffix}"))?,
        &[
            ("Action", "AssumeRole"),
            ("Version", "2011-06-15"),
            ("RoleArn", role_arn),
            ("RoleSessionName", session_name),
            ("DurationSeconds", "3600"),
        ],
    );
    sign_aws(
        &mut request,
        source,
        &AwsSigningScope {
            region: region.into(),
            service: "sts".into(),
        },
        time,
    )?;
    Ok(request)
}
pub fn parse_aws_assume_role(bytes: &[u8], time: u64) -> Result<AwsSession> {
    use quick_xml::{events::Event, Reader};
    ensure!(
        bytes.len() <= 65536,
        crate::i18n::text("msg.b99d19c7dc78e27a")
    );
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(true);
    let mut field = String::new();
    let mut values = Zeroizing::new(Vec::<String>::new());
    values.resize(4, String::new());
    let mut credentials_depth = None;
    let mut depth = 0usize;
    loop {
        match reader
            .read_event()
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.4b6a53afb6f44c5e")))?
        {
            Event::Start(tag) => {
                depth += 1;
                ensure!(depth <= 32, crate::i18n::text("msg.4668e9244520ab83"));
                let local = tag.local_name();
                let name = std::str::from_utf8(local.as_ref())
                    .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.054fe2b74111681a")))?;
                if name == "Credentials" {
                    ensure!(
                        credentials_depth.is_none(),
                        crate::i18n::text("msg.99a3662432b86e36")
                    );
                    credentials_depth = Some(depth);
                }
                field = name.into();
            }
            Event::Text(text) if credentials_depth.is_some() => {
                let index = match field.as_str() {
                    "AccessKeyId" => Some(0),
                    "SecretAccessKey" => Some(1),
                    "SessionToken" => Some(2),
                    "Expiration" => Some(3),
                    _ => None,
                };
                if let Some(index) = index {
                    ensure!(
                        values[index].is_empty(),
                        crate::i18n::text("msg.3ea697ab124b0ab2")
                    );
                    values[index] = text
                        .xml_content(quick_xml::XmlVersion::Implicit1_0)
                        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.550b00a182fd2ab5")))?
                        .into_owned();
                }
            }
            Event::End(_) => {
                if credentials_depth == Some(depth) {
                    credentials_depth = None;
                }
                depth = depth
                    .checked_sub(1)
                    .context(crate::i18n::text("msg.9ac7f278eeb46873"))?;
                field.clear();
            }
            Event::DocType(_) => bail!(crate::i18n::text("msg.191380770abe4eae")),
            Event::Eof => break,
            _ => {}
        }
    }
    let expiry = chrono::DateTime::parse_from_rfc3339(&values[3])
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.d6bbedefed1576bf")))?
        .timestamp();
    ensure!(expiry > 0, crate::i18n::text("msg.d6bbedefed1576bf"));
    let result = AwsSession {
        access_key_id: values[0].clone(),
        secret_access_key: values[1].clone(),
        session_token: Some(values[2].clone()),
        expiry: Some(expiry as u64),
    };
    result.validate(time)?;
    Ok(result)
}


