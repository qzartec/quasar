
use std::{future::Future, sync::Arc};

use ironrdp_client::{
    config::{ClipboardType, Config, ConfigBuilder, Destination, TransportKind},
    entra::{EntraAuthSession, EntraAuthorization, RdpResource},
};
use ironrdp_pdu::rdp::capability_sets::MajorPlatformType;
use ironrdp_tls::CertificateValidation;
use tokio::{
    sync::oneshot,
    time::{sleep_until, Instant},
};
use url::Url;
use zeroize::Zeroizing;

use crate::rdp_entra::{
    EntraCallbackError, EntraCallbackListener, EntraDirectConfig, EntraInputError,
};

pub(crate) struct EntraDirectRequest {
    pub(crate) generation: u64,
    pub(crate) client_id: String,
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) callback_port: u16,
}

pub(crate) struct BrowserAuthorization {
    generation: u64,
    url: Url,
    opened: oneshot::Sender<bool>,
}

impl BrowserAuthorization {
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn url(&self) -> &Url {
        &self.url
    }

    pub(crate) fn is_active(&self) -> bool {
        !self.opened.is_closed()
    }

    pub(crate) fn acknowledge(self, opened: bool) {
        let _ = self.opened.send(opened);
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum EntraWorkerError {
    Input(EntraInputError),
    Listener,
    Authorization,
    Browser,
    ProxyBlocked(&'static str),
    TokenExchange,
    TokenExchangeDetail(String),
    ConnectionConfig,
    Cancelled,
    Expired,
    Stale,
}

pub(crate) struct ReadyEntraSession {
    generation: u64,
    target: EntraDirectConfig,
    session: EntraAuthSession,
}

impl ReadyEntraSession {
    

    pub(crate) fn is_expired(&self) -> bool {
        self.session.is_expired()
    }

    pub(crate) fn into_connection_config(
        self,
        active_generation: u64,
    ) -> Result<Config, EntraWorkerError> {
        if self.generation != active_generation {
            return Err(EntraWorkerError::Stale);
        }
        if self.is_expired() {
            return Err(EntraWorkerError::Expired);
        }
        let (host, port) = self.target.endpoint();
        let platform = if cfg!(windows) {
            MajorPlatformType::WINDOWS
        } else {
            MajorPlatformType::UNIX
        };
        ConfigBuilder::new()
            .with_destination(Destination::from_parts(host, port))
            .with_client_build(crate::rdp_transport::CLIENT_BUILD)
            .with_client_dir("QUASAR")
            .with_client_name("QUASAR")
            .with_platform(platform)
            .with_transport(TransportKind::Direct)
            .with_tcp_connector(crate::rdp_transport::routed_tcp_connector())
            .with_tcp_connect_attempt_timeout(crate::rdp_transport::CONNECT_TIMEOUT)
            .with_tls(true)
            .with_credssp(false)
            .with_autologon(false)
            .with_certificate_validation(CertificateValidation::Strict)
            .with_server_redirection_disabled(true)
            .with_interactive_entra_auth(false)
            .with_clipboard(ClipboardType::Disable)
            .with_rdpdr(false)
            .with_sound(false)
            .with_h264_decoder(None)
            .with_entra_auth(Arc::new(self.session))
            .build()
            .map_err(|_| EntraWorkerError::ConnectionConfig)
    }
}

pub(crate) async fn sign_in_direct(
    request: EntraDirectRequest,
    browser: oneshot::Sender<BrowserAuthorization>,
    deadline: Instant,
    cancel: oneshot::Receiver<()>,
) -> Result<ReadyEntraSession, EntraWorkerError> {
    let generation = request.generation;
    let (target, session) = run_with_exchange(
        request,
        browser,
        deadline,
        cancel,
        |auth, code| async move {
            let state = Zeroizing::new(auth.state().to_owned());
            auth.complete(&code, &state).await.map_err(|err| {
                let msg = err.to_string();
                let safe: String = msg
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(160)
                    .collect();
                if safe.is_empty() {
                    EntraWorkerError::TokenExchange
                } else {
                    EntraWorkerError::TokenExchangeDetail(safe)
                }
            })
        },
    )
    .await?;
    Ok(ReadyEntraSession {
        generation,
        target,
        session,
    })
}

async fn run_with_exchange<Session, Exchange>(
    request: EntraDirectRequest,
    browser: oneshot::Sender<BrowserAuthorization>,
    deadline: Instant,
    mut cancel: oneshot::Receiver<()>,
    exchange: impl FnOnce(EntraAuthorization, Zeroizing<String>) -> Exchange,
) -> Result<(EntraDirectConfig, Session), EntraWorkerError>
where
    Exchange: Future<Output = Result<Session, EntraWorkerError>>,
{
    let workflow = async move {
        ironrdp_client::rdp::check_auth_network_policy()
            .map_err(EntraWorkerError::ProxyBlocked)?;
        let target = EntraDirectConfig::new(
            &request.client_id,
            &request.host,
            request.port,
            request.callback_port.max(1),
        )
        .map_err(EntraWorkerError::Input)?;
        let listener = EntraCallbackListener::bind(request.callback_port)
            .await
            .map_err(|_| EntraWorkerError::Listener)?;
        let target = if request.callback_port == 0 {
            EntraDirectConfig::new(
                target.client_id(),
                target.endpoint().0,
                target.endpoint().1,
                listener.port(),
            )
            .map_err(EntraWorkerError::Input)?
        } else {
            target
        };
        let auth = EntraAuthorization::begin(
            target.client_id(),
            target.redirect_uri().clone(),
            RdpResource::HostName(target.endpoint().0.to_owned()),
        )
        .await
        .map_err(|_| EntraWorkerError::Authorization)?;
        target
            .validate_authorization_url(auth.authorization_url(), auth.state())
            .map_err(EntraWorkerError::Input)?;

        let (opened, acknowledged) = oneshot::channel();
        browser
            .send(BrowserAuthorization {
                generation: request.generation,
                url: auth.authorization_url().clone(),
                opened,
            })
            .map_err(|_| EntraWorkerError::Browser)?;
        if !acknowledged.await.unwrap_or(false) {
            return Err(EntraWorkerError::Browser);
        }

        let (_keep_listener, listener_cancel) = oneshot::channel();
        let code = listener
            .wait(auth.state(), deadline, listener_cancel)
            .await
            .map_err(|error| match error {
                EntraCallbackError::Cancelled => EntraWorkerError::Cancelled,
                EntraCallbackError::Expired => EntraWorkerError::Expired,
                EntraCallbackError::InvalidState | EntraCallbackError::Rejected => {
                    EntraWorkerError::Authorization
                }
                EntraCallbackError::Listener => EntraWorkerError::Listener,
            })?;
        let session = exchange(auth, code).await?;
        Ok((target, session))
    };
    tokio::select! {
        biased;
        _ = &mut cancel => Err(EntraWorkerError::Cancelled),
        _ = sleep_until(deadline) => Err(EntraWorkerError::Expired),
        result = workflow => result,
    }
}


