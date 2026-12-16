use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
use url::Url;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

struct SensitiveJson(serde_json::Value);
impl std::ops::Deref for SensitiveJson {
    type Target = serde_json::Value;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl Drop for SensitiveJson {
    fn drop(&mut self) {
        fn clear(value: &mut serde_json::Value) {
            match value {
                serde_json::Value::String(text) => text.zeroize(),
                serde_json::Value::Array(values) => values.iter_mut().for_each(clear),
                serde_json::Value::Object(values) => values.values_mut().for_each(clear),
                _ => {}
            }
        }
        clear(&mut self.0);
    }
}

#[derive(Clone)]
pub struct OAuthClient {
    pub client_id: String,
    pub issuer: Url,
    pub authorize: Url,
    pub token: Url,
    pub scope: String,
}
impl OAuthClient {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.client_id.trim().is_empty() && self.client_id.len() <= 512,
            crate::i18n::text("msg.97f61bc58c6f27f3")
        );
        ensure!(
            self.scope.len() <= 2048 && !self.scope.chars().any(char::is_control),
            crate::i18n::text("msg.de72defaae4f1761")
        );
        for url in [&self.issuer, &self.authorize, &self.token] {
            crate::ai_transport::canonical_destination(url)?;
            ensure!(
                url.scheme() == "https" && url.query().is_none(),
                crate::i18n::text("msg.425e87e68f254808")
            );
        }
        let poe = self.issuer.as_str() == "https://poe.com/"
            && self.authorize.as_str() == "https://poe.com/oauth/authorize"
            && self.token.as_str() == "https://api.poe.com/token"
            && self.scope == "apikey:create";
        ensure!(
            poe || (self.authorize.origin() == self.issuer.origin()
                && self.token.origin() == self.issuer.origin()),
            crate::i18n::text("msg.44ec6e5093e92e44")
        );
        Ok(())
    }
}
fn random_url_token() -> Result<Zeroizing<String>> {
    let mut bytes = [0u8; 32];
    rand_core::RngCore::try_fill_bytes(&mut rand_core::OsRng, &mut bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.c6c225e0e562cef0")))?;
    let encoded = Zeroizing::new(URL_SAFE_NO_PAD.encode(bytes));
    bytes.zeroize();
    Ok(encoded)
}

pub struct PkceFlow {
    client: OAuthClient,
    redirect: Url,
    verifier: Zeroizing<String>,
    state: Zeroizing<String>,
    deadline: Instant,
    consumed: bool,
}
#[cfg_attr(not(test), allow(dead_code))]
impl PkceFlow {
    pub fn new(client: OAuthClient, redirect: Url) -> Result<Self> {
        client.validate()?;
        ensure!(
            redirect.scheme() == "http"
                && redirect.host_str() == Some("127.0.0.1")
                && redirect.port().is_some()
                && redirect.path() == "/callback"
                && redirect.query().is_none()
                && redirect.fragment().is_none()
                && redirect.username().is_empty()
                && redirect.password().is_none(),
            crate::i18n::text("msg.af7a2b9e13643ad0")
        );
        Ok(Self {
            client,
            redirect,
            verifier: random_url_token()?,
            state: random_url_token()?,
            deadline: Instant::now() + Duration::from_secs(600),
            consumed: false,
        })
    }
    pub fn authorization_url(&self) -> Result<Url> {
        ensure!(
            !self.consumed && Instant::now() < self.deadline,
            crate::i18n::text("msg.f4851ba8a4293354")
        );
        let mut url = self.client.authorize.clone();
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(self.verifier.as_bytes()));
        url.query_pairs_mut().extend_pairs([
            ("response_type", "code"),
            ("client_id", self.client.client_id.as_str()),
            ("redirect_uri", self.redirect.as_str()),
            ("scope", self.client.scope.as_str()),
            ("state", self.state.as_str()),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
        ]);
        Ok(url)
    }
    pub fn accept_callback(&mut self, callback: &Url) -> Result<Zeroizing<String>> {
        ensure!(
            !self.consumed && Instant::now() < self.deadline,
            crate::i18n::text("msg.eea1840bce0d7e4d")
        );
        ensure!(
            callback.origin() == self.redirect.origin()
                && callback.path() == self.redirect.path()
                && callback.fragment().is_none(),
            crate::i18n::text("msg.85da0f0da27f752e")
        );
        let mut values = std::collections::BTreeMap::new();
        for (key, value) in callback.query_pairs() {
            ensure!(
                matches!(
                    key.as_ref(),
                    "code" | "state" | "iss" | "error" | "error_description" | "error_uri"
                ) && values
                    .insert(key.to_string(), Zeroizing::new(value.to_string()))
                    .is_none(),
                crate::i18n::text("msg.dcb485cf3cbc453f")
            );
        }
        let state = values
            .get("state")
            .context(crate::i18n::text("msg.1f87bd38a13c8b3c"))?;
        use subtle::ConstantTimeEq;
        ensure!(
            bool::from(state.as_bytes().ct_eq(self.state.as_bytes())),
            crate::i18n::text("msg.905e46f4ca0b8ec3")
        );
        if let Some(issuer) = values.get("iss") {
            ensure!(
                issuer.trim_end_matches('/') == self.client.issuer.as_str().trim_end_matches('/'),
                crate::i18n::text("msg.5b7d964064d28656")
            );
        }
        self.consumed = true;
        if values.contains_key("error") {
            bail!(crate::i18n::text("msg.cbf2d83a833a67cf"));
        }
        let code = values
            .remove("code")
            .context(crate::i18n::text("msg.c19bc36aa5b397ed"))?;
        ensure!(
            !code.is_empty() && code.len() <= 8192 && !code.chars().any(char::is_control),
            crate::i18n::text("msg.d52e458a1afd9b53")
        );
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        form.extend_pairs([
            ("grant_type", "authorization_code"),
            ("client_id", self.client.client_id.as_str()),
            ("code", code.as_str()),
            ("redirect_uri", self.redirect.as_str()),
            ("code_verifier", self.verifier.as_str()),
        ]);
        Ok(Zeroizing::new(form.finish()))
    }
    #[allow(dead_code)]
    pub fn cancel(&mut self) {
        self.consumed = true;
        self.verifier.zeroize();
        self.state.zeroize();
    }
    pub fn token_endpoint(&self) -> &Url {
        &self.client.token
    }
}

#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct AuthAccount {
    pub subject: String,
    pub workspace: Option<String>,
    pub label: Option<String>,
}
#[cfg_attr(not(test), allow(dead_code))]
pub struct Tokens {
    pub access: Zeroizing<String>,
    pub refresh: Option<Zeroizing<String>>,
    pub expires_in: Duration,
    #[allow(dead_code)]
    pub scope: Option<String>,
    pub account: Option<AuthAccount>,
}
impl Tokens {
    pub fn parse(bytes: &[u8], previous_refresh: Option<&str>, poe_api_key: bool) -> Result<Self> {
        ensure!(
            bytes.len() <= 256 * 1024,
            crate::i18n::text("msg.114e684e6ea54ae6")
        );
        let value: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.a66f6ff202903b5d")))?;
        let value = SensitiveJson(value);
        ensure!(
            value.is_object() && value.get("error").is_none(),
            crate::i18n::text("msg.da2aab0b59810f59")
        );
        let access = value[if poe_api_key {
            "api_key"
        } else {
            "access_token"
        }]
        .as_str()
        .context(crate::i18n::text("msg.dc00135f5e015412"))?;
        ensure!(
            !access.is_empty() && access.len() <= 65536 && !access.chars().any(char::is_control),
            crate::i18n::text("msg.0aa9dbfcbda27685")
        );
        if !poe_api_key {
            ensure!(
                value["token_type"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case("bearer")),
                crate::i18n::text("msg.17dbb1138ecc661b")
            );
        }
        let expiry = value[if poe_api_key {
            "api_key_expires_in"
        } else {
            "expires_in"
        }]
        .as_u64()
        .unwrap_or(3600);
        ensure!(
            expiry > 0 && expiry <= 365 * 24 * 3600,
            crate::i18n::text("msg.68ed02572ecc96e3")
        );
        let refresh = if poe_api_key {
            None
        } else {
            value["refresh_token"]
                .as_str()
                .or(previous_refresh)
                .map(|s| Zeroizing::new(s.to_owned()))
        };
        if let Some(refresh) = &refresh {
            ensure!(
                !refresh.is_empty()
                    && refresh.len() <= 65536
                    && !refresh.chars().any(char::is_control),
                crate::i18n::text("msg.217ae4eb144b0138")
            );
        }
        Ok(Self {
            access: Zeroizing::new(access.to_owned()),
            refresh,
            expires_in: Duration::from_secs(expiry),
            scope: value["scope"].as_str().map(str::to_owned),
            account: None,
        })
    }
    fn parse_digitalocean(bytes: &[u8], previous_refresh: Option<&str>) -> Result<Self> {
        let mut tokens = Self::parse(bytes, previous_refresh, false)?;
        let value = SensitiveJson(
            serde_json::from_slice::<serde_json::Value>(bytes)
                .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.f21f43be5584ee03")))?,
        );
        let info = value
            .get("info")
            .and_then(serde_json::Value::as_object)
            .context(crate::i18n::text("msg.5b973f3798639840"))?;
        let uuid = |name: &str| -> Result<String> {
            let value = info
                .get(name)
                .and_then(serde_json::Value::as_str)
                .context(crate::i18n::text("msg.3f43f6844b3b1e79"))?;
            ensure!(
                value.len() == 36
                    && value
                        .bytes()
                        .enumerate()
                        .all(|(i, c)| if [8, 13, 18, 23].contains(&i) {
                            c == b'-'
                        } else {
                            c.is_ascii_hexdigit()
                        }),
                crate::i18n::text("msg.929c6e395bc26294")
            );
            Ok(value.into())
        };
        let subject = uuid("uuid")?;
        let workspace = if info.get("team_uuid").is_some_and(|v| !v.is_null()) {
            Some(uuid("team_uuid")?)
        } else {
            None
        };
        let label = info
            .get(if workspace.is_some() {
                "team_name"
            } else {
                "name"
            })
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        if let Some(label) = &label {
            ensure!(
                !label.is_empty() && label.len() <= 256 && !label.chars().any(char::is_control),
                crate::i18n::text("msg.9d9cc2cbca0e4348")
            );
        }
        tokens.account = Some(AuthAccount {
            subject,
            workspace,
            label,
        });
        Ok(tokens)
    }
}

pub struct DeviceFlow {
    pub user_code: String,
    pub verification_uri: Url,
    pub verification_complete: Option<Url>,
    device_code: Zeroizing<String>,
    deadline: Instant,
    interval: Duration,
    next_poll: Instant,
    ended: bool,
}
impl DeviceFlow {
    pub fn parse(bytes: &[u8], now: Instant) -> Result<Self> {
        ensure!(
            bytes.len() <= 64 * 1024,
            crate::i18n::text("msg.f698b14656feead6")
        );
        let value: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.afa1119623d23d64")))?;
        let value = SensitiveJson(value);
        let text = |key: &str| -> Result<String> {
            let s = value[key]
                .as_str()
                .context(crate::i18n::text("msg.f053bce200b89539"))?;
            ensure!(
                !s.is_empty() && s.len() <= 8192 && !s.chars().any(char::is_control),
                crate::i18n::text("msg.0923a78ef3001e74")
            );
            Ok(s.into())
        };
        let verification_uri = Url::parse(&text("verification_uri")?)?;
        crate::ai_transport::canonical_destination(&verification_uri)?;
        ensure!(
            verification_uri.scheme() == "https" && verification_uri.query().is_none(),
            crate::i18n::text("msg.c49cb14269e14ee7")
        );
        let verification_complete = value["verification_uri_complete"]
            .as_str()
            .map(Url::parse)
            .transpose()?;
        if let Some(url) = &verification_complete {
            ensure!(
                url.origin() == verification_uri.origin()
                    && url.scheme() == "https"
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.fragment().is_none(),
                crate::i18n::text("msg.7e985a7d1c4bb02b")
            );
        }
        let expires = value["expires_in"]
            .as_u64()
            .context(crate::i18n::text("msg.b21e0825165404a6"))?;
        ensure!(
            expires > 0 && expires <= 1800,
            crate::i18n::text("msg.92c26ba240de1260")
        );
        let interval = Duration::from_secs(value["interval"].as_u64().unwrap_or(5).clamp(1, 60));
        Ok(Self {
            user_code: text("user_code")?,
            verification_uri,
            verification_complete,
            device_code: Zeroizing::new(text("device_code")?),
            deadline: now + Duration::from_secs(expires),
            interval,
            next_poll: now + interval,
            ended: false,
        })
    }
    pub fn poll_form(
        &mut self,
        client_id: &str,
        now: Instant,
    ) -> Result<Option<Zeroizing<String>>> {
        ensure!(
            !self.ended && now < self.deadline,
            crate::i18n::text("msg.9641c8ebe0859f92")
        );
        if now < self.next_poll {
            return Ok(None);
        }
        self.next_poll = now + self.interval;
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        form.extend_pairs([
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("device_code", self.device_code.as_str()),
            ("client_id", client_id),
        ]);
        Ok(Some(Zeroizing::new(form.finish())))
    }
    pub fn pending(&mut self, slow_down: bool, now: Instant) {
        if slow_down {
            self.interval = (self.interval + Duration::from_secs(5)).min(Duration::from_secs(120));
        }
        self.next_poll = now + self.interval;
    }
    pub fn cancel(&mut self) {
        self.ended = true;
        self.device_code.zeroize();
    }
}

fn form_request(endpoint: &Url, form: &str) -> crate::ai_transport::HttpRequest {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::CONTENT_TYPE,
        reqwest::header::HeaderValue::from_static("application/x-www-form-urlencoded"),
    );
    headers.insert(
        reqwest::header::ACCEPT,
        reqwest::header::HeaderValue::from_static("application/json"),
    );
    crate::ai_transport::HttpRequest {
        method: reqwest::Method::POST,
        url: endpoint.clone(),
        headers,
        body: form.as_bytes().to_vec(),
        max_response_bytes: 256 * 1024,
    }
}
pub async fn exchange_code(
    flow: &PkceFlow,
    form: Zeroizing<String>,
    lease: &crate::ai_transport::RequestLease,
    poe: bool,
) -> Result<Tokens> {
    match crate::ai_transport::execute_oauth(form_request(flow.token_endpoint(), &form), lease)
        .await?
    {
        crate::ai_transport::OAuthResponse::Success(mut response) => {
            let result = Tokens::parse(&response.body, None, poe);
            response.body.zeroize();
            result
        }
        _ => bail!(crate::i18n::text("msg.ac5495b4993f5344")),
    }
}
pub async fn exchange_digitalocean_code(
    flow: &PkceFlow,
    form: Zeroizing<String>,
    lease: &crate::ai_transport::RequestLease,
) -> Result<Tokens> {
    ensure!(
        flow.token_endpoint().as_str() == "https://cloud.digitalocean.com/v1/oauth/token",
        crate::i18n::text("msg.0f8749f07f286d5a")
    );
    match crate::ai_transport::execute_oauth(form_request(flow.token_endpoint(), &form), lease)
        .await?
    {
        crate::ai_transport::OAuthResponse::Success(mut response) => {
            let result = Tokens::parse_digitalocean(&response.body, None);
            response.body.zeroize();
            result
        }
        _ => bail!(crate::i18n::text("msg.64ec0221eccf0407")),
    }
}
pub async fn refresh_tokens(
    client: &OAuthClient,
    refresh: &str,
    lease: &crate::ai_transport::RequestLease,
) -> Result<Tokens> {
    client.validate()?;
    ensure!(
        !refresh.is_empty() && refresh.len() <= 65536,
        crate::i18n::text("msg.44bfa831e48f7a46")
    );
    let mut form = url::form_urlencoded::Serializer::new(String::new());
    form.extend_pairs([
        ("grant_type", "refresh_token"),
        ("client_id", client.client_id.as_str()),
        ("refresh_token", refresh),
    ]);
    let form = Zeroizing::new(form.finish());
    match crate::ai_transport::execute_oauth(form_request(&client.token, &form), lease).await? {
        crate::ai_transport::OAuthResponse::Success(mut response) => {
            let result = Tokens::parse(&response.body, Some(refresh), false);
            response.body.zeroize();
            result
        }
        _ => bail!(crate::i18n::text("msg.5dcfb97b430cab87")),
    }
}
pub async fn refresh_digitalocean_tokens(
    client: &OAuthClient,
    refresh: &str,
    lease: &crate::ai_transport::RequestLease,
) -> Result<Tokens> {
    client.validate()?;
    ensure!(
        client.token.as_str() == "https://cloud.digitalocean.com/v1/oauth/token"
            && client.issuer.origin().ascii_serialization() == "https://cloud.digitalocean.com",
        crate::i18n::text("msg.43517d6fef6fc0d2")
    );
    ensure!(
        !refresh.is_empty() && refresh.len() <= 65536,
        crate::i18n::text("msg.a61b96b6c6209096")
    );
    let mut form = url::form_urlencoded::Serializer::new(String::new());
    form.extend_pairs([
        ("grant_type", "refresh_token"),
        ("client_id", client.client_id.as_str()),
        ("refresh_token", refresh),
    ]);
    let form = Zeroizing::new(form.finish());
    match crate::ai_transport::execute_oauth(form_request(&client.token, &form), lease).await? {
        crate::ai_transport::OAuthResponse::Success(mut response) => {
            let result = Tokens::parse_digitalocean(&response.body, Some(refresh));
            response.body.zeroize();
            result
        }
        _ => bail!(crate::i18n::text("msg.67e040671b058c16")),
    }
}
pub async fn complete_device_flow(
    flow: &mut DeviceFlow,
    client: &OAuthClient,
    lease: &crate::ai_transport::RequestLease,
) -> Result<Tokens> {
    use crate::ai_transport::{execute_oauth, wait_for_poll, OAuthResponse};
    client.validate()?;
    loop {
        lease.check()?;
        let now = Instant::now();
        let form = match flow.poll_form(&client.client_id, now)? {
            Some(form) => form,
            None => {
                wait_for_poll(lease, flow.next_poll.saturating_duration_since(now)).await?;
                continue;
            }
        };
        match execute_oauth(form_request(&client.token, &form), lease).await? {
            OAuthResponse::Success(mut response) => {
                let result = Tokens::parse(&response.body, None, false);
                response.body.zeroize();
                flow.cancel();
                return result;
            }
            OAuthResponse::AuthorizationPending => flow.pending(false, Instant::now()),
            OAuthResponse::SlowDown => flow.pending(true, Instant::now()),
            OAuthResponse::AccessDenied | OAuthResponse::ExpiredToken => {
                flow.cancel();
                bail!(crate::i18n::text("msg.964b475d50fea916"));
            }
        }
    }
}

pub struct LoopbackCallback {
    listener: std::net::TcpListener,
    pub redirect: Url,
    
    
}
impl LoopbackCallback {
    pub fn bind() -> Result<Self> {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let redirect = Url::parse(&format!(
            "http://127.0.0.1:{}/callback",
            listener.local_addr()?.port()
        ))?;
        Ok(Self {
            listener,
            redirect,
            
            
        })
    }
    pub fn wait(
        &self,
        flow: &mut PkceFlow,
        lease: &crate::ai_transport::RequestLease,
    ) -> Result<Zeroizing<String>> {
        use std::io::{Read, Write};
        let mut attempts = 0;
        loop {
            lease.check()?;
            ensure!(
                Instant::now() < flow.deadline,
                crate::i18n::text("msg.18fe069c96b102cf")
            );
            match self.listener.accept() {
                Ok((mut socket, peer)) => {
                    
                    ensure!(
                        peer.ip().is_loopback(),
                        crate::i18n::text("msg.0ca083da0b355383")
                    );
                    attempts += 1;
                    ensure!(attempts <= 32, crate::i18n::text("msg.19ade9812fb88929"));
                    socket.set_read_timeout(Some(Duration::from_millis(100)))?;
                    socket.set_write_timeout(Some(Duration::from_millis(100)))?;
                    let deadline = Instant::now() + Duration::from_secs(2);
                    let mut bytes = Zeroizing::new(Vec::new());
                    while bytes.len() < 16384
                        && !bytes.ends_with(b"\r\n\r\n")
                        && Instant::now() < deadline
                    {
                        lease.check()?;
                        ensure!(
                            Instant::now() < flow.deadline,
                            crate::i18n::text("msg.18fe069c96b102cf")
                        );
                        let mut byte = [0];
                        
                        match socket.read(&mut byte) {
                            Ok(0) => break,
                            Ok(_) => bytes.push(byte[0]),
                            Err(error)
                                if matches!(
                                    error.kind(),
                                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                                ) =>
                            {
                                continue
                            }
                            Err(error) => return Err(error.into()),
                        }
                    }
                    let was_consumed = flow.consumed;
                    let parsed = (|| -> Result<Zeroizing<String>> {
                        lease.check()?;
                        ensure!(
                            bytes.ends_with(b"\r\n\r\n"),
                            crate::i18n::text("msg.0c94350c92de75ed")
                        );
                        let text = std::str::from_utf8(&bytes).map_err(|_| {
                            anyhow::anyhow!(crate::i18n::text("msg.a2f0618dbb07d84d"))
                        })?;
                        let mut lines = text.split("\r\n");
                        let request = lines
                            .next()
                            .context(crate::i18n::text("msg.9400e5241a552022"))?;
                        let parts: Vec<_> = request.split(' ').collect();
                        ensure!(
                            parts.len() == 3
                                && parts[0] == "GET"
                                && parts[2] == "HTTP/1.1"
                                && parts[1].starts_with("/callback?"),
                            crate::i18n::text("msg.354e31f12e4e5a51")
                        );
                        let host = lines
                            .filter_map(|l| l.split_once(':'))
                            .filter(|(key, _)| key.eq_ignore_ascii_case("host"))
                            .map(|(_, value)| value.trim())
                            .collect::<Vec<_>>();
                        let expected = format!("127.0.0.1:{}", self.redirect.port().unwrap());
                        ensure!(
                            host == vec![expected.as_str()],
                            crate::i18n::text("msg.86239c7448678dc4")
                        );
                        let callback = self.redirect.join(parts[1])?;
                        flow.accept_callback(&callback)
                    })();
                    let response = if parsed.is_ok() {
                        "HTTP/1.1 200 OK\r\nContent-Length: 16\r\nConnection: close\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\n\r\nReturn to QUASAR"
                    } else {
                        "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n"
                    };
                    let _ = socket.write_all(response.as_bytes());
                    if parsed.is_ok() {
                        lease.check()?;
                        return parsed;
                    }
                    if !was_consumed && flow.consumed {
                        return parsed;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
}


