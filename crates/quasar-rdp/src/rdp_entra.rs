
use std::{
    fmt, io,
    net::{IpAddr, Ipv4Addr},
    sync::Arc,
    time::Duration,
};

use subtle::ConstantTimeEq;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpSocket, TcpStream},
    sync::oneshot,
    time::{sleep, sleep_until, timeout, Instant},
};
use url::Url;
use zeroize::Zeroizing;

const AUTHORIZATION_ENDPOINT: &str =
    "https://login.microsoftonline.com/common/oauth2/v2.0/authorize";
const CALLBACK_PATH: &str = "/batat/rdp-entra";
const MAX_CALLBACK_BODY: usize = 16 * 1024;
const MAX_CALLBACK_HEADERS: usize = 8 * 1024;
const CALLBACK_IO_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EntraInputError {
    ClientRegistration,
    Endpoint,
    AuthorizationUrl,
    Callback,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EntraCallbackError {
    Cancelled,
    Expired,
    Listener,
    InvalidState,
    Rejected,
}

pub(crate) struct EntraCallbackListener {
    listener: TcpListener,
    port: u16,
}

impl EntraCallbackListener {
    pub(crate) async fn bind(port: u16) -> io::Result<Self> {
        let socket = TcpSocket::new_v4()?;
        #[cfg(windows)]
        set_exclusive_address_use(&socket)?;
        socket.bind((Ipv4Addr::LOCALHOST, port).into())?;
        let listener = socket.listen(16)?;
        let port = listener.local_addr()?.port();
        Ok(Self { listener, port })
    }

    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    pub(crate) async fn wait(
        self,
        fresh_state: &str,
        deadline: Instant,
        mut cancelled: oneshot::Receiver<()>,
    ) -> Result<Zeroizing<String>, EntraCallbackError> {
        if !is_pkce_value(fresh_state) {
            return Err(EntraCallbackError::InvalidState);
        }
        let host = if self.port == 80 {
            "127.0.0.1".to_owned()
        } else {
            format!("127.0.0.1:{}", self.port)
        };
        tokio::select! {
            biased;
            _ = &mut cancelled => Err(EntraCallbackError::Cancelled),
            _ = sleep_until(deadline) => Err(EntraCallbackError::Expired),
            result = self.receive(&host, fresh_state) => result,
        }
    }

    async fn receive(
        &self,
        expected_host: &str,
        fresh_state: &str,
    ) -> Result<Zeroizing<String>, EntraCallbackError> {
        const MAX_CONCURRENT_CALLBACKS: usize = 8;
        let fresh_state = Arc::new(Zeroizing::new(fresh_state.to_owned()));
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                biased;
                Some(joined) = tasks.join_next(), if !tasks.is_empty() => {
                    if let Ok(Some(result)) = joined {
                        return match result {
                            AuthorizationResponse::Code(code) => Ok(code),
                            AuthorizationResponse::Rejected => Err(EntraCallbackError::Rejected),
                        };
                    }
                }
                accepted = self.listener.accept(), if tasks.len() < MAX_CONCURRENT_CALLBACKS => {
                    let (mut stream, peer) = match accepted {
                        Ok(connection) => connection,
                        Err(error) if matches!(
                            error.kind(),
                            io::ErrorKind::Interrupted
                                | io::ErrorKind::ConnectionReset
                                | io::ErrorKind::ConnectionAborted
                        ) => {
                            sleep(Duration::from_millis(10)).await;
                            continue;
                        }
                        Err(_) => return Err(EntraCallbackError::Listener),
                    };
                    if peer.ip() != IpAddr::V4(Ipv4Addr::LOCALHOST) {
                        continue;
                    }
                    let expected_host = expected_host.to_owned();
                    let fresh_state = Arc::clone(&fresh_state);
                    tasks.spawn(async move {
                        let result = timeout(
                            CALLBACK_IO_TIMEOUT,
                            read_callback(&mut stream, &expected_host, &fresh_state),
                        )
                        .await
                        .ok()
                        .flatten();
                        let response = if result.is_some() {
                            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
                                .as_slice()
                        } else {
                            b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
                                .as_slice()
                        };
                        let _ = timeout(CALLBACK_IO_TIMEOUT, stream.write_all(response)).await;
                        result
                    });
                }
            }
        }
    }
}

#[cfg(windows)]
fn set_exclusive_address_use(socket: &TcpSocket) -> io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        setsockopt, WSAGetLastError, SOCKET_ERROR, SOL_SOCKET, SO_EXCLUSIVEADDRUSE,
    };

    let enabled = 1i32.to_ne_bytes();
    let status = unsafe {
        setsockopt(
            socket.as_raw_socket() as _,
            SOL_SOCKET,
            SO_EXCLUSIVEADDRUSE,
            enabled.as_ptr(),
            enabled.len() as i32,
        )
    };
    if status == SOCKET_ERROR {
        return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
    }
    Ok(())
}

async fn read_callback(
    stream: &mut TcpStream,
    expected_host: &str,
    fresh_state: &str,
) -> Option<AuthorizationResponse> {
    let mut request = Zeroizing::new(Vec::with_capacity(MAX_CALLBACK_HEADERS + MAX_CALLBACK_BODY));
    let mut chunk = Zeroizing::new([0u8; 1024]);
    let (header_len, content_len) = loop {
        let read = stream.read(chunk.as_mut()).await.ok()?;
        if read == 0 {
            return None;
        }
        request.extend_from_slice(&chunk[..read]);
        match callback_header(&request, expected_host)? {
            httparse::Status::Complete(lengths) => break lengths,
            httparse::Status::Partial if request.len() < MAX_CALLBACK_HEADERS => {}
            httparse::Status::Partial => return None,
        }
    };
    let total_len = header_len + content_len;
    if request.len() > total_len {
        return None;
    }
    while request.len() < total_len {
        let chunk_len = chunk.len().min(total_len - request.len());
        let read = stream.read(&mut chunk[..chunk_len]).await.ok()?;
        if read == 0 {
            return None;
        }
        request.extend_from_slice(&chunk[..read]);
    }
    parse_authorization_response(&request[header_len..], fresh_state).ok()
}

fn callback_header(bytes: &[u8], expected_host: &str) -> Option<httparse::Status<(usize, usize)>> {
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut request = httparse::Request::new(&mut headers);
    let httparse::Status::Complete(header_len) = request.parse(bytes).ok()? else {
        return Some(httparse::Status::Partial);
    };
    if header_len > MAX_CALLBACK_HEADERS
        || request.method != Some("POST")
        || request.path != Some(CALLBACK_PATH)
        || request.version != Some(1)
    {
        return None;
    }
    let mut host = false;
    let mut form = false;
    let mut length = None;
    for header in request.headers {
        match header.name.to_ascii_lowercase().as_str() {
            "host" if !host && header.value == expected_host.as_bytes() => host = true,
            "content-type"
                if !form
                    && header
                        .value
                        .split(|&byte| byte == b';')
                        .next()
                        .is_some_and(|media_type| {
                            media_type
                                .trim_ascii()
                                .eq_ignore_ascii_case(b"application/x-www-form-urlencoded")
                        }) =>
            {
                form = true
            }
            "content-length"
                if length.is_none() && header.value.iter().all(|byte| byte.is_ascii_digit()) =>
            {
                length = std::str::from_utf8(header.value)
                    .ok()?
                    .parse::<usize>()
                    .ok();
                if length.is_none() {
                    return None;
                }
            }
            "host" | "content-type" | "content-length" | "transfer-encoding" | "expect" => {
                return None
            }
            _ => {}
        }
    }
    let length = length?;
    (host && form && (1..=MAX_CALLBACK_BODY).contains(&length))
        .then_some(httparse::Status::Complete((header_len, length)))
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct EntraDirectConfig {
    client_id: String,
    host: String,
    port: u16,
    redirect_uri: Url,
}

impl EntraDirectConfig {
    pub(crate) fn new(
        client_id: &str,
        host: &str,
        port: u16,
        callback_port: u16,
    ) -> Result<Self, EntraInputError> {
        let client_id = client_id.trim().to_ascii_lowercase();
        if !is_client_id(&client_id) {
            return Err(EntraInputError::ClientRegistration);
        }
        let host = host.trim().to_ascii_lowercase();
        if !is_dns_endpoint(&host) || port == 0 || callback_port == 0 {
            return Err(EntraInputError::Endpoint);
        }
        let redirect_uri = Url::parse(&format!("http://127.0.0.1:{callback_port}{CALLBACK_PATH}"))
            .map_err(|_| EntraInputError::Endpoint)?;
        Ok(Self {
            client_id,
            host,
            port,
            redirect_uri,
        })
    }

    pub(crate) fn client_id(&self) -> &str {
        &self.client_id
    }

    pub(crate) fn endpoint(&self) -> (&str, u16) {
        (&self.host, self.port)
    }

    pub(crate) fn redirect_uri(&self) -> &Url {
        &self.redirect_uri
    }

    fn resource_scope(&self) -> String {
        format!(
            "ms-device-service://termsrv.wvd.microsoft.com/name/{}/user_impersonation",
            self.host
        )
    }

    pub(crate) fn validate_authorization_url(
        &self,
        url: &Url,
        fresh_state: &str,
    ) -> Result<(), EntraInputError> {
        let Some((endpoint, _)) = url.as_str().split_once('?') else {
            return Err(EntraInputError::AuthorizationUrl);
        };
        if endpoint != AUTHORIZATION_ENDPOINT
            || url.fragment().is_some()
            || !is_pkce_value(fresh_state)
        {
            return Err(EntraInputError::AuthorizationUrl);
        }
        let scope = self.resource_scope();
        let mut remaining = [
            ("client_id", Some(self.client_id())),
            ("response_type", Some("code")),
            ("response_mode", Some("form_post")),
            ("scope", Some(scope.as_str())),
            ("redirect_uri", Some(self.redirect_uri().as_str())),
            ("state", Some(fresh_state)),
            ("code_challenge", None),
            ("code_challenge_method", Some("S256")),
        ];
        for (key, value) in url.query_pairs() {
            let Some(position) = remaining.iter().position(|(name, _)| *name == key) else {
                return Err(EntraInputError::AuthorizationUrl);
            };
            let (name, expected) = std::mem::replace(&mut remaining[position], ("", None));
            let valid = match (name, expected) {
                ("code_challenge", None) => is_pkce_value(&value),
                (_, Some(expected)) => value == expected,
                _ => false,
            };
            if !valid {
                return Err(EntraInputError::AuthorizationUrl);
            }
        }
        if remaining.iter().any(|(name, _)| !name.is_empty()) {
            return Err(EntraInputError::AuthorizationUrl);
        }
        Ok(())
    }
}

fn is_guid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

fn is_client_id(value: &str) -> bool {
    is_guid(value)
        && !matches!(
            value,
            "00000000-0000-0000-0000-000000000000"
                | "a85cf173-4192-42f8-81fa-777a763e6e2c"
                | "a4a365df-50f1-4397-bc59-1a1564b8bb9c"
        )
}

fn is_dns_endpoint(host: &str) -> bool {
    let Some((_, suffix)) = host.rsplit_once('.') else {
        return false;
    };
    host.len() <= 253
        && host.parse::<IpAddr>().is_err()
        && suffix != "localhost"
        && suffix.bytes().any(|byte| byte.is_ascii_alphabetic())
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

fn is_pkce_value(value: &str) -> bool {
    value.len() == 43
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

enum AuthorizationResponse {
    Code(Zeroizing<String>),
    Rejected,
}

fn valid_callback_issuer(value: &str) -> bool {
    value
        .strip_prefix("https://login.microsoftonline.com/")
        .and_then(|path| path.strip_suffix("/v2.0"))
        .is_some_and(|tenant| tenant == "common" || is_guid(tenant))
}

fn parse_authorization_response(
    body: &[u8],
    fresh_state: &str,
) -> Result<AuthorizationResponse, EntraInputError> {
    if body.len() > MAX_CALLBACK_BODY || !is_pkce_value(fresh_state) {
        return Err(EntraInputError::Callback);
    }
    let mut code = None;
    let mut received_state = false;
    let mut session_state = false;
    let mut issuer = false;
    let mut rejected = false;
    let mut error_description = false;
    let mut error_uri = false;
    let mut error_subcode = false;
    let mut cloud_instance_name = false;
    let mut client_info = false;
    let mut correlation_id = false;
    for (name, value) in url::form_urlencoded::parse(body) {
        match name.as_ref() {
            "code"
                if code.is_none()
                    && !value.is_empty()
                    && value.bytes().all(|b| b.is_ascii_graphic()) =>
            {
                code = Some(Zeroizing::new(value.into_owned()));
            }
            "state"
                if !received_state
                    && bool::from(value.as_bytes().ct_eq(fresh_state.as_bytes())) =>
            {
                received_state = true;
            }
            "session_state" if !session_state => session_state = true,
            "iss" if !issuer && valid_callback_issuer(&value) => issuer = true,
            "error" if !rejected && !value.is_empty()
                && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') =>
            {
                rejected = true;
            }
            "error_description" if !error_description => error_description = true,
            "error_uri" if !error_uri => error_uri = true,
            "error_subcode" if !error_subcode => error_subcode = true,
            "cloud_instance_name" if !cloud_instance_name => cloud_instance_name = true,
            "client_info" if !client_info => client_info = true,
            "correlation_id" if !correlation_id => correlation_id = true,
            _ => return Err(EntraInputError::Callback),
        }
    }
    match (received_state, code, rejected) {
        (true, Some(code), false) if !error_description && !error_uri && !error_subcode => {
            Ok(AuthorizationResponse::Code(code))
        }
        (true, None, true) => Ok(AuthorizationResponse::Rejected),
        _ => Err(EntraInputError::Callback),
    }
}



impl fmt::Display for EntraInputError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::ClientRegistration => "invalid Entra client registration ID",
            Self::Endpoint => "invalid direct Entra RDP endpoint or loopback port",
            Self::AuthorizationUrl => "invalid Entra authorization URL",
            Self::Callback => "invalid Entra authorization callback",
        })
    }
}


