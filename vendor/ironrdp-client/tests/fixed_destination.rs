#![cfg(feature = "__test")]

use std::error::Error as _;

use ironrdp_client::ServerRedirectionDisabled;
use ironrdp_client::config::{ConfigBuilder, Destination};
use ironrdp_pdu::rdp::capability_sets::MajorPlatformType;
use ironrdp_pdu::rdp::server_redirection::ServerRedirectionPdu;

#[test]
fn fixed_destination_rejects_redirection_before_replacing_identity() {
    let original = Destination::from_parts("original.example", 3389);
    let mut config = ConfigBuilder::new()
        .with_destination(original.clone())
        .with_username("fixture")
        .with_password("")
        .with_client_build(1)
        .with_client_dir(r"C:\")
        .with_platform(MajorPlatformType::WINDOWS)
        .with_client_name("client")
        .with_server_redirection_disabled(true)
        .build()
        .unwrap();
    let redirect = ServerRedirectionPdu {
        target_net_address: Some("original.example".into()),
        target_fqdn: Some("other.example".into()),
        username: Some("replacement".into()),
        ..Default::default()
    };

    let error = ironrdp_client::__test_apply_server_redirection(&mut config, &redirect).unwrap_err();

    assert!(
        error
            .source()
            .is_some_and(|cause| cause.is::<ServerRedirectionDisabled>())
    );
    assert_eq!(config.destination(), &original);
}
