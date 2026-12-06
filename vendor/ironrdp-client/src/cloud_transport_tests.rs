use super::*;
use ironrdp_pdu::{
    ironrdp_core::{decode, encode_vec},
    nego::{ConnectionConfirm, ConnectionRequest, RequestFlags, ResponseFlags, SecurityProtocol},
    rdp::capability_sets::MajorPlatformType,
    x224::X224,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject};
use std::sync::Arc;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

const BROKER: &str = "wrong.example.org";
const TARGET: &str = "cdn.example.org";
const TIMEOUT: Duration = Duration::from_secs(5);

fn config_for_certificate(pem: &[u8]) -> Arc<rustls::ServerConfig> {
    let certs = CertificateDer::pem_slice_iter(pem)
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let key = PrivateKeyDer::from_pem_slice(include_bytes!(
        "../../../tests/fixtures/image-tls/server-key.pem"
    ))
    .unwrap();
    Arc::new(
        rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap(),
    )
}

#[tokio::test]
async fn cloud_websocket_negotiates_rdp_and_rejects_untrusted_nested_tls() {
    run_nested_tls_refusal_fixture(SecurityProtocol::SSL).await;
}

#[cfg(feature = "entra-auth")]
#[tokio::test]
async fn cloud_websocket_entra_requires_rdsaad_and_rejects_nested_tls_before_auth() {
    run_nested_tls_refusal_fixture(SecurityProtocol::RDSAAD).await;
}

fn install_test_crypto_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}

async fn run_nested_tls_refusal_fixture(expected_protocol: SecurityProtocol) {
    install_test_crypto_provider();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let outer = tokio_rustls::TlsAcceptor::from(config_for_certificate(include_bytes!(
            "../../../tests/fixtures/image-tls/wrong-san.pem"
        )))
        .accept(tcp)
        .await
        .unwrap();
        assert_eq!(outer.get_ref().1.server_name(), Some(BROKER));
        let ws = tokio_tungstenite::accept_async(outer).await.unwrap();
        let mut raw = crate::ws::binary_websocket_compat(ws);

        let mut header = [0; 4];
        raw.read_exact(&mut header).await.unwrap();
        let len = usize::from(u16::from_be_bytes([header[2], header[3]]));
        assert!((4..=64).contains(&len));
        let mut bytes = vec![0; len];
        bytes[..4].copy_from_slice(&header);
        raw.read_exact(&mut bytes[4..]).await.unwrap();
        let req = decode::<X224<ConnectionRequest>>(&bytes).unwrap().0;
        assert_eq!(req.flags, RequestFlags::empty());
        assert_eq!(req.protocol, expected_protocol);
        assert!(req.nego_data.is_none());
        raw.write_all(
            &encode_vec(&X224(ConnectionConfirm::Response {
                flags: ResponseFlags::empty(),
                protocol: expected_protocol,
            }))
            .unwrap(),
        )
        .await
        .unwrap();
        raw.flush().await.unwrap();

        let nested =
            tokio_rustls::LazyConfigAcceptor::new(rustls::server::Acceptor::default(), raw)
                .await
                .unwrap();
        assert_eq!(nested.client_hello().server_name(), Some(TARGET));
        assert!(
            nested
                .into_stream(config_for_certificate(include_bytes!(
                    "../../../tests/fixtures/image-tls/server.pem"
                )))
                .await
                .is_err(),
            "nested TLS unexpectedly succeeded"
        );
    };
    let client = async move {
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(
                CertificateDer::from_pem_slice(include_bytes!(
                    "../../../tests/fixtures/image-tls/ca.pem"
                ))
                .unwrap(),
            )
            .unwrap();
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
        let outer = tokio_rustls::TlsConnector::from(Arc::new(tls))
            .connect(
                ServerName::try_from(BROKER).unwrap(),
                TcpStream::connect(addr).await.unwrap(),
            )
            .await
            .unwrap();
        let (ws, _) = tokio_tungstenite::client_async("wss://wrong.example.org/session", outer)
            .await
            .unwrap();
        let target = crate::config::Destination::from_parts(TARGET, 3389);
        let builder = crate::config::ConfigBuilder::new()
            .with_destination(target.clone())
            .with_client_build(1000)
            .with_client_dir("BATAT")
            .with_client_name("BATAT")
            .with_platform(MajorPlatformType::WINDOWS)
            .with_username("")
            .with_password("")
            .with_tls(true)
            .with_credssp(false)
            .with_autologon(false)
            .with_certificate_validation(ironrdp_tls::CertificateValidation::Strict);
        let (tx, mut rx) = crate::output_channel::output_channel(32);
        let client = if expected_protocol == SecurityProtocol::SSL {
            RdpClient::new(builder.build().unwrap(), tx)
                .with_preverified_cloud_socket(&target, ws)
                .unwrap()
        } else {
            #[cfg(feature = "entra-auth")]
            {
                let auth = fictional_entra_session(TARGET);
                let config = builder.with_entra_auth(auth).build().unwrap();
                let client = RdpClient::new(config, tx);
                assert!(
                    client
                        .validate_cloud_entra_target(&crate::config::Destination::from_parts(
                            BROKER, 3389
                        ))
                        .is_err()
                );
                client
                    .with_preverified_cloud_entra_socket(&target, ws)
                    .unwrap()
            }
            #[cfg(not(feature = "entra-auth"))]
            unreachable!()
        };
        client.run().await;
        let mut saw_protocol = false;
        let mut saw_tls_failure = false;
        while let Some(event) = rx.recv().await {
            match event {
                RdpOutputEvent::NegotiatedSecurity(protocol) => {
                    assert_eq!(protocol, expected_protocol);
                    saw_protocol = true;
                }
                RdpOutputEvent::ConnectionFailure(error) => {
                    assert!(error.to_string().contains("TLS upgrade"), "{error:?}");
                    let error = std::error::Error::source(&error)
                        .and_then(|source| source.downcast_ref::<io::Error>())
                        .and_then(io::Error::get_ref)
                        .and_then(|source| source.downcast_ref::<rustls::Error>());
                    assert!(
                        matches!(
                            error,
                            Some(rustls::Error::InvalidCertificate(
                                rustls::CertificateError::UnknownIssuer
                            ))
                        ),
                        "{error:?}"
                    );
                    saw_tls_failure = true;
                }
                RdpOutputEvent::Connected | RdpOutputEvent::LoginComplete => {
                    panic!("the rejected target reached activation");
                }
                _ => {}
            }
        }
        assert!(saw_protocol && saw_tls_failure);
    };
    tokio::time::timeout(TIMEOUT, async {
        tokio::join!(server, client);
    })
    .await
    .unwrap();
}

#[test]
fn cloud_websocket_rejects_wrong_target_and_password_configuration() {
    let builder = || {
        crate::config::ConfigBuilder::new()
            .with_destination(crate::config::Destination::from_parts(TARGET, 3389))
            .with_client_build(1000)
            .with_client_dir("BATAT")
            .with_client_name("BATAT")
            .with_platform(MajorPlatformType::WINDOWS)
            .with_username("")
            .with_password("")
            .with_tls(true)
            .with_credssp(false)
            .with_autologon(false)
            .with_certificate_validation(ironrdp_tls::CertificateValidation::Strict)
    };
    let attach = |config, target: crate::config::Destination| {
        let (tx, _) = crate::output_channel::output_channel(1);
        let (stream, _) = tokio::io::duplex(1);
        RdpClient::new(config, tx).with_cloud_rdp_stream(
            &target,
            stream,
            "127.0.0.1:1".parse().unwrap(),
        )
    };
    for (host, port) in [(BROKER, 3389), (TARGET, 3390)] {
        assert!(
            attach(
                builder().build().unwrap(),
                crate::config::Destination::from_parts(host, port)
            )
            .is_err()
        );
    }
    let target = || crate::config::Destination::from_parts(TARGET, 3389);
    for config in [
        builder().with_password("synthetic").build().unwrap(),
        builder().with_credssp(true).build().unwrap(),
        builder()
            .with_certificate_validation(
                ironrdp_tls::CertificateValidation::DangerouslyAcceptInvalidCertificate,
            )
            .build()
            .unwrap(),
    ] {
        assert!(attach(config, target()).is_err());
    }
    assert!(
        attach(builder().build().unwrap(), target())
            .unwrap()
            .config
            .disable_server_redirection
    );
}

#[cfg(feature = "entra-auth")]
fn fictional_entra_session(resource_host: &str) -> Arc<crate::entra::EntraAuthSession> {
    use crate::entra::{EntraAuthSession, EntraPopKey, RdpResource};

    install_test_crypto_provider();
    Arc::new(
        EntraAuthSession::from_pop_token(
            "synthetic-offline-test".to_owned(),
            Duration::from_secs(30),
            EntraPopKey::generate().unwrap(),
            RdpResource::HostName(resource_host.to_owned())
                .uri()
                .unwrap(),
            None,
        )
        .unwrap(),
    )
}

#[cfg(feature = "entra-auth")]
#[test]
fn cloud_websocket_entra_rejects_a_token_resource_for_another_host() {
    let target = crate::config::Destination::from_parts(TARGET, 3389);
    let config = crate::config::ConfigBuilder::new()
        .with_destination(target.clone())
        .with_client_build(1000)
        .with_client_dir("BATAT")
        .with_client_name("BATAT")
        .with_platform(MajorPlatformType::WINDOWS)
        .with_certificate_validation(ironrdp_tls::CertificateValidation::Strict)
        .with_entra_auth(fictional_entra_session(BROKER))
        .build()
        .unwrap();
    let (tx, _) = crate::output_channel::output_channel(1);
    assert!(
        RdpClient::new(config, tx)
            .validate_cloud_entra_target(&target)
            .is_err()
    );
}
