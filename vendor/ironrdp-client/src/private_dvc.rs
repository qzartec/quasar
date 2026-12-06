use std::sync::{Arc, Mutex};

use ironrdp_dvc::DrdynvcClient;
use ironrdp_dvc_pipe_proxy::{DirectDvcGrant, DirectDvcScope, DvcCarrier, LeasedDvcWrite, PrivateDvcControl};

use super::{RdpClient, RdpInputEvent, RdpInputSender, Transport};
use crate::config::{Config, Destination};

struct Shared {
    scope: DirectDvcScope,
    target: Destination,
    state: Mutex<State>,
}

struct State {
    pending: Option<DirectDvcGrant>,
    control: Option<PrivateDvcControl>,
    revoked: bool,
}

/// Application-visible capability for one explicitly approved direct RDP connection.
#[derive(Clone)]
pub struct PrivateDvcAccess(Arc<Shared>);

impl std::fmt::Debug for PrivateDvcAccess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrivateDvcAccess").finish_non_exhaustive()
    }
}

impl PrivateDvcAccess {
    pub fn local_pipe_path(&self) -> Option<String> {
        let state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        state.control.as_ref()?.local_path().map(str::to_owned)
    }

    pub fn revoke(&self) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        state.revoked = true;
        drop(state.pending.take());
        if let Some(control) = &state.control {
            control.revoke();
        }
    }

    pub(super) fn scope(&self) -> DirectDvcScope {
        self.0.scope
    }

    pub(super) fn owns_channel(&self, id: u32) -> bool {
        let state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        state.control.as_ref().is_some_and(|control| control.owns_channel(id))
    }

    pub(super) fn dispatch<T>(
        &self,
        write: LeasedDvcWrite,
        encode: impl FnOnce(u32, Vec<ironrdp_svc::SvcMessage>) -> T,
    ) -> Option<T> {
        let id = write.channel_id();
        if !self.owns_channel(id) {
            return None;
        }
        write.deliver(self.scope(), id, |messages| encode(id, messages))
    }

    pub(super) fn attach(
        &self,
        dvc: &mut DrdynvcClient,
        config: &Config,
        sender: &RdpInputSender,
    ) -> ironrdp_connector::ConnectorResult<()> {
        if config.destination != self.0.target || !allowed_config(config) {
            self.revoke();
            return Err(ironrdp_connector::general_err!("private DVC target or carrier changed"));
        }
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.revoked {
            return Ok(());
        }
        let grant = state
            .pending
            .take()
            .ok_or_else(|| ironrdp_connector::general_err!("private DVC grant already consumed"))?;
        let queue = sender.input_sender.clone();
        let control = grant
            .attach(dvc, self.scope(), DvcCarrier::Direct, move |write| {
                let queue = queue.clone();
                async move {
                    queue
                        .send(RdpInputEvent::PrivateDvcWrite(write))
                        .await
                        .map_err(|_| ironrdp_pdu::pdu_other_err!("private DVC session ended"))
                }
            })
            .map_err(|error| ironrdp_connector::custom_err!("attach private DVC", error))?;
        state.control = Some(control);
        Ok(())
    }
}

pub(super) struct PrivateDvcOwner(pub(super) PrivateDvcAccess);

impl Drop for PrivateDvcOwner {
    fn drop(&mut self) {
        self.0.revoke();
    }
}

fn allowed_config(config: &Config) -> bool {
    #[cfg(feature = "vmconnect")]
    if config.vm_id.is_some() {
        return false;
    }
    #[cfg(all(windows, feature = "dvc-com-plugin"))]
    if !config.dvc_plugins.is_empty() {
        return false;
    }
    #[cfg(feature = "dvc-pipe-proxy")]
    if !config.dvc_pipe_proxies.is_empty() {
        return false;
    }
    matches!(config.transport, Transport::Direct)
        && config.tcp_connector.is_none()
        && config.certificate_validation == ironrdp_tls::CertificateValidation::Strict
        && config.certificate_validation_callback.is_none()
        && config.connector.enable_credssp
        && !config.connector.enable_standard_rdp_security
        && config.redirection.is_none()
        && config.load_balance_info.is_none()
}

impl RdpClient {
    /// Call after explicit one-use consent for this profile and actual connection attempt.
    /// Reconnect and server redirection require new consent.
    pub fn with_private_dvc(
        mut self,
        scope: DirectDvcScope,
        channel: &str,
    ) -> anyhow::Result<(Self, PrivateDvcAccess)> {
        anyhow::ensure!(self.private_dvc.is_none(), "only one private DVC grant per connection");
        anyhow::ensure!(
            self.private_dvc_config_supported(),
            "private DVC requires a strict original direct connection without automatic reconnect"
        );
        let grant = DirectDvcGrant::issue(scope, DvcCarrier::Direct, channel)
            .map_err(|error| anyhow::anyhow!("invalid private DVC grant: {error}"))?;
        self.config.disable_server_redirection = true;
        self.config.connector.enable_tls = false; // Offer only TLS-protected NLA.
        self.resize_reconnect = false;
        #[cfg(feature = "udp")]
        {
            self.config.udp_transport_enabled = false;
        }
        let access = PrivateDvcAccess(Arc::new(Shared {
            scope,
            target: self.config.destination.clone(),
            state: Mutex::new(State {
                pending: Some(grant),
                control: None,
                revoked: false,
            }),
        }));
        self.input_event_sender.private_dvc = Some(access.clone());
        self.private_dvc = Some(PrivateDvcOwner(access.clone()));
        Ok((self, access))
    }

    pub(super) fn private_dvc_config_supported(&self) -> bool {
        #[cfg(feature = "rustls")]
        if self.trusted_rdcleanpath.is_some() {
            return false;
        }
        allowed_config(&self.config) && self.cloud_stream.is_none() && self.auto_reconnect_maximum_attempts.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rdp::{CliprdrFactoryRef, RdpdrFactoryRef};
    use ironrdp_core::{decode, encode_vec};
    use ironrdp_dvc::pdu::{CreateRequestPdu, CreationStatus, DrdynvcClientPdu, DrdynvcDataPdu, DrdynvcServerPdu};
    use ironrdp_svc::SvcProcessor;
    use std::{net::SocketAddr, time::Duration};
    use tokio::{io::AsyncWriteExt, net::windows::named_pipe::ClientOptions, time};

    const SCOPE: DirectDvcScope = DirectDvcScope {
        profile: 7,
        connection: 11,
    };
    const NAME: &str = "FixtureVendor::Synthetic";

    fn client() -> RdpClient {
        let config = crate::config::ConfigBuilder::new()
            .with_destination(Destination::from_parts("synthetic.example.invalid", 3389))
            .with_client_build(1)
            .with_client_dir("BATAT")
            .with_client_name("BATAT")
            .with_platform(ironrdp_pdu::rdp::capability_sets::MajorPlatformType::WINDOWS)
            .with_transport(crate::config::TransportKind::Direct)
            .with_tls(false)
            .with_credssp(true)
            .with_username("fixture")
            .with_password("fixture")
            .with_certificate_validation(ironrdp_tls::CertificateValidation::Strict)
            .build()
            .unwrap();
        let (output, _) = crate::output_channel::output_channel(4);
        RdpClient::new(config, output)
    }

    #[test]
    fn private_dvc_route_requires_explicit_original_direct_session() {
        assert!(client().with_auto_reconnect(3).with_private_dvc(SCOPE, NAME).is_err());
        assert!(client().with_private_dvc(SCOPE, "RdCamera_Device_Enumerator").is_err());
        let (client, handle) = client().with_private_dvc(SCOPE, NAME).unwrap();
        assert!(client.config.disable_server_redirection && !client.resize_reconnect);
        assert!(handle.local_pipe_path().is_none());
        assert!(!client.with_auto_reconnect(1).private_dvc_config_supported());

        let mut invalid = self::client();
        invalid.config.tcp_connector = Some(Arc::new(|_, _, _| {
            Box::pin(async {
                panic!("a private DVC must never dial through an injected connector");
            })
        }));
        assert!(invalid.with_private_dvc(SCOPE, NAME).is_err());
    }

    #[tokio::test]
    async fn registered_vendor_channel_feeds_the_active_writer_gate_and_revokes_queued_event() {
        #[cfg(feature = "clipboard")]
        let clipboard: CliprdrFactoryRef<'static> = None;
        #[cfg(not(feature = "clipboard"))]
        let clipboard: CliprdrFactoryRef<'static> = core::marker::PhantomData;
        #[cfg(feature = "rdpdr")]
        let drives: RdpdrFactoryRef<'static> = None;
        #[cfg(not(feature = "rdpdr"))]
        let drives: RdpdrFactoryRef<'static> = core::marker::PhantomData;

        let (mut rdp, handle) = client().with_private_dvc(SCOPE, NAME).unwrap();
        let mut connector = super::super::build_connector(
            &rdp.config,
            SocketAddr::from(([127, 0, 0, 1], 0)),
            (&rdp.input_event_sender, &rdp.output_event_sender),
            clipboard,
            drives,
            super::super::RdpdrDevicePolicy::ALLOW_ALL,
            false,
            false,
            None,
        )
        .unwrap();
        let client = connector.get_static_channel_processor_mut::<DrdynvcClient>().unwrap();
        let pdu = DrdynvcServerPdu::Create(CreateRequestPdu::new(7, NAME.to_owned()));
        let response = client.process(&encode_vec(&pdu).unwrap()).unwrap();
        assert!(response.iter().any(|message| matches!(
            decode::<DrdynvcClientPdu>(&message.encode_unframed_pdu().unwrap()).unwrap(),
            DrdynvcClientPdu::Create(ack) if ack.creation_status() == CreationStatus::OK
        )));
        let path = time::timeout(Duration::from_secs(2), async {
            loop {
                if let Some(path) = handle.local_pipe_path() {
                    break path;
                }
                time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let mut helper = ClientOptions::new().open(&path).unwrap();

        for (payload, revoke) in [(b"ordinary".as_slice(), false), (b"queued".as_slice(), true)] {
            helper.write_all(payload).await.unwrap();
            let receive = time::timeout(Duration::from_secs(2), rdp.input_event_receiver.recv())
                .await
                .unwrap();
            let Some(RdpInputEvent::PrivateDvcWrite(event)) = receive else {
                panic!("wrong input event");
            };
            assert!(handle.owns_channel(7));
            if revoke {
                rdp.input_event_sender.request_close();
            }
            let decoded = handle.dispatch(event, |id, messages| {
                assert_eq!(id, 7);
                decode::<DrdynvcClientPdu>(&messages[0].encode_unframed_pdu().unwrap()).unwrap()
            });
            if revoke {
                assert!(decoded.is_none());
                assert!(handle.local_pipe_path().is_none());
            } else {
                let Some(DrdynvcClientPdu::Data(DrdynvcDataPdu::Data(data))) = decoded else {
                    panic!("wrong wire frame");
                };
                assert_eq!(data.data(), payload);
            }
        }
        drop(connector);
        assert!(ClientOptions::new().open(&path).is_err());
    }
}
