use super::*;
use futures_util::{SinkExt as _, StreamExt as _};
use ironrdp_connector::{
    ConnectorErrorKind,
    sspi::credssp::{NStatusCode, TsRequest},
};
use ironrdp_pdu::{
    ironrdp_core::{decode, encode_vec},
    nego::{ConnectionConfirm, ConnectionRequest, ResponseFlags, SecurityProtocol},
    rdp::capability_sets::MajorPlatformType,
    x224::X224,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject};
use std::sync::Arc;
use tokio_tungstenite::tungstenite::Message;
use zeroize::Zeroizing;

const PROXY: &str = "wss://wrong.example.org/path";
const TARGET: &str = "cdn.example.org";
const TOKEN: &str = "synthetic-proxy-only";

fn certificate(pem: &[u8]) -> CertificateDer<'static> {
    CertificateDer::from_pem_slice(pem).unwrap()
}

fn target_leaf() -> CertificateDer<'static> {
    certificate(include_bytes!("../../../tests/fixtures/image-tls/server.pem"))
}

fn proxy_leaf() -> CertificateDer<'static> {
    certificate(include_bytes!("../../../tests/fixtures/image-tls/wrong-san.pem"))
}

fn config() -> Config {
    crate::config::ConfigBuilder::new()
        .with_destination(crate::config::Destination::from_parts(TARGET, 3389))
        .with_client_build(1000)
        .with_client_dir("BATAT")
        .with_client_name("BATAT")
        .with_platform(MajorPlatformType::WINDOWS)
        .with_transport(crate::config::TransportKind::Direct)
        .with_tls(true)
        .with_credssp(true)
        .with_autologon(false)
        .with_username("fixture-user")
        .with_password("fixture-password")
        .with_certificate_validation(ironrdp_tls::CertificateValidation::Strict)
        .build()
        .unwrap()
}

#[test]
fn trusted_rdcleanpath_refuses_another_target_before_dial() {
    let (tx, _) = crate::output_channel::output_channel(4);
    let route = crate::rdcleanpath_probe::ProbePolicy::new(
        PROXY,
        crate::config::Destination::from_parts("different.example.org", 3389),
        target_leaf().as_ref(),
    )
    .unwrap();
    assert!(
        RdpClient::new(config(), tx)
            .with_trusted_rdcleanpath(route, Zeroizing::new(TOKEN.to_owned()))
            .is_err()
    );
}

#[derive(Clone, Copy, Debug)]
enum RelayResponse {
    Trusted(SecurityProtocol),
    StalePin,
    TrailingBytes,
    NonCredSspProtocol,
}

impl RelayResponse {
    fn protocol(self) -> SecurityProtocol {
        match self {
            Self::Trusted(protocol) => protocol,
            Self::NonCredSspProtocol => SecurityProtocol::SSL,
            Self::StalePin | Self::TrailingBytes => SecurityProtocol::HYBRID,
        }
    }
}

#[tokio::test]
async fn trusted_rdcleanpath_wss_reaches_initial_credssp_for_hybrid_and_hybrid_ex() {
    for protocol in [SecurityProtocol::HYBRID, SecurityProtocol::HYBRID_EX] {
        run_relay_response(RelayResponse::Trusted(protocol)).await;
    }
}

#[tokio::test]
async fn trusted_rdcleanpath_wss_rejects_stale_pin() {
    run_relay_response(RelayResponse::StalePin).await;
}

#[tokio::test]
async fn trusted_rdcleanpath_wss_rejects_nonstandalone_response() {
    run_relay_response(RelayResponse::TrailingBytes).await;
}

#[tokio::test]
async fn trusted_rdcleanpath_wss_rejects_non_credssp_protocol() {
    run_relay_response(RelayResponse::NonCredSspProtocol).await;
}

async fn run_relay_response(response_case: RelayResponse) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let key =
        PrivateKeyDer::from_pem_slice(include_bytes!("../../../tests/fixtures/image-tls/server-key.pem")).unwrap();
    let server_tls = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![proxy_leaf()], key)
        .unwrap();
    let server = async {
        let (tcp, _) = listener.accept().await.unwrap();
        let tls = tokio_rustls::TlsAcceptor::from(Arc::new(server_tls))
            .accept(tcp)
            .await
            .unwrap();
        assert_eq!(tls.get_ref().1.server_name(), Some("wrong.example.org"));
        let mut ws = tokio_tungstenite::accept_hdr_async(
            tls,
            |request: &tokio_tungstenite::tungstenite::handshake::server::Request, response| {
                assert_eq!(request.uri().path(), "/path");
                assert!(!request.headers().contains_key("authorization"));
                Ok(response)
            },
        )
        .await
        .unwrap();
        let Message::Binary(data) = ws.next().await.unwrap().unwrap() else {
            panic!("expected request")
        };
        let request = ironrdp_rdcleanpath::RDCleanPathPdu::from_der(&data).unwrap();
        assert_eq!(request.proxy_auth.as_deref(), Some(TOKEN));
        assert_eq!(request.destination.as_deref(), Some("cdn.example.org:3389"));
        assert!(request.server_auth.is_none());
        let x224 = request.x224_connection_pdu.unwrap();
        let x224 = decode::<X224<ConnectionRequest>>(x224.as_bytes()).unwrap().0;
        assert!(x224.nego_data.is_none());
        assert_eq!(x224.protocol, SecurityProtocol::HYBRID | SecurityProtocol::HYBRID_EX);
        let response = encode_vec(&X224(ConnectionConfirm::Response {
            flags: ResponseFlags::empty(),
            protocol: response_case.protocol(),
        }))
        .unwrap();
        let leaf = match response_case {
            RelayResponse::StalePin => proxy_leaf(),
            _ => target_leaf(),
        };
        let mut response =
            ironrdp_rdcleanpath::RDCleanPathPdu::new_response("192.0.2.2".into(), response, [leaf.to_vec()])
                .unwrap()
                .to_der()
                .unwrap();
        if matches!(response_case, RelayResponse::TrailingBytes) {
            response.extend_from_slice(&[0x30, 0x00]);
        }
        if matches!(response_case, RelayResponse::Trusted(_)) {
            let challenge = b"fixture-ping";
            ws.send(Message::Ping(challenge.as_slice().into())).await.unwrap();
            assert!(matches!(
                ws.next().await,
                Some(Ok(Message::Pong(data))) if data.as_ref() == challenge
            ));
        }
        ws.send(Message::Binary(response.into())).await.unwrap();
        if matches!(response_case, RelayResponse::Trusted(_)) {
            let Message::Binary(credssp) = ws.next().await.unwrap().unwrap() else {
                panic!("expected a target CredSSP frame");
            };
            assert_eq!(TsRequest::read_length(credssp.as_ref()).unwrap(), credssp.len());
            let request = TsRequest::from_buffer(&credssp).unwrap();
            assert!(request.nego_tokens.is_some_and(|token| !token.is_empty()));
            assert!(request.auth_info.is_none() && request.pub_key_auth.is_none());
            assert!(request.error_code.is_none());
            for private in [TOKEN.as_bytes(), b"fixture-user", b"fixture-password"] {
                assert!(!credssp.windows(private.len()).any(|part| part == private));
            }
            let mut failure = Vec::new();
            TsRequest {
                error_code: Some(NStatusCode::LOGON_FAILURE),
                ..TsRequest::default()
            }
            .encode_ts_request(&mut failure)
            .unwrap();
            ws.send(Message::Binary(failure.into())).await.unwrap();
        } else {
            assert!(matches!(
                ws.next().await,
                None | Some(Err(_)) | Some(Ok(Message::Close(_)))
            ));
        }
    };

    let client = async {
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(certificate(include_bytes!("../../../tests/fixtures/image-tls/ca.pem")))
            .unwrap();
        let tls = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let tcp = TcpStream::connect(addr).await.unwrap();
        let local_addr = tcp.local_addr().unwrap();
        let tls = tokio_rustls::TlsConnector::from(Arc::new(tls))
            .connect(ServerName::try_from("wrong.example.org").unwrap(), tcp)
            .await
            .unwrap();
        let (socket, _) = tokio_tungstenite::client_async(PROXY, tls).await.unwrap();

        let config = config();
        let (tx, mut rx) = crate::output_channel::output_channel(4);
        let policy =
            crate::rdcleanpath_probe::ProbePolicy::new(PROXY, config.destination.clone(), target_leaf().as_ref())
                .unwrap();
        let mut client = RdpClient::new(config, tx)
            .with_trusted_rdcleanpath(policy, Zeroizing::new(TOKEN.to_owned()))
            .unwrap();
        let connector = ironrdp_connector::ClientConnector::new(client.config.connector.clone(), local_addr);
        let error = finish_trusted_rdcleanpath(
            socket,
            connector,
            client.trusted_rdcleanpath.take().unwrap(),
            &client.config,
            &client.output_event_sender,
        )
        .await
        .err()
        .expect("fixture stops before authentication completes");
        let expected = match response_case {
            RelayResponse::Trusted(protocol) => {
                assert!(
                    matches!(rx.recv().await, Some(RdpOutputEvent::NegotiatedSecurity(selected)) if selected == protocol)
                );
                assert!(
                    matches!(error.kind(), ConnectorErrorKind::Credssp(status)
                    if status.nstatus == Some(NStatusCode::LOGON_FAILURE)),
                    "{error:?}"
                );
                return;
            }
            RelayResponse::StalePin | RelayResponse::TrailingBytes => "metadata did not match",
            RelayResponse::NonCredSspProtocol => "requires CredSSP",
        };
        assert!(error.to_string().contains(expected), "{response_case:?}: {error:?}");
        drop(client);
        assert!(
            rx.recv().await.is_none(),
            "rejected response reached security negotiation"
        );
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(server, client);
    })
    .await
    .unwrap();
}
