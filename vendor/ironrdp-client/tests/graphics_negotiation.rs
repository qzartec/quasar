#![cfg(feature = "__test")]

use ironrdp_client::config::{Config, ConfigBuilder, Destination};
use ironrdp_core::{decode, encode_vec};
use ironrdp_dvc::DrdynvcClient;
use ironrdp_dvc::pdu::{ClosePdu, CreateRequestPdu, CreationStatus, DataPdu, DrdynvcClientPdu, DrdynvcDataPdu, DrdynvcServerPdu};
use ironrdp_egfx::pdu::{CapabilitiesConfirmPdu, CapabilitiesV8Flags, CapabilitySet, GfxPdu};
use ironrdp_pdu::rdp::capability_sets::MajorPlatformType;
use ironrdp_svc::SvcProcessor as _;

fn graphics_fixture(enabled: bool) -> Config {
    ConfigBuilder::new()
        .with_destination(Destination::from_parts("127.0.0.1", 3389))
        .with_username("fixture")
        .with_password("")
        .with_client_build(1)
        .with_client_dir(r"C:\")
        .with_platform(MajorPlatformType::WINDOWS)
        .with_client_name("fixture")
        .with_h264_decoder(None)
        .with_graphics_pipeline(enabled)
        .build()
        .unwrap()
}

#[test]
fn graphics_channel_follows_config_without_advertising_avc() {
    for graphics_pipeline in [false, true] {
        let config = graphics_fixture(graphics_pipeline);
        let mut connector = ironrdp_client::__test_build_connector(&config, None).unwrap();
        let client = connector.get_static_channel_processor_mut::<DrdynvcClient>().unwrap();
        assert!(client.has_channel_name(ironrdp_displaycontrol::CHANNEL_NAME));

        // Probe EGFX even if the client did not set the GCC support flag.
        let create = DrdynvcServerPdu::Create(CreateRequestPdu::new(7, ironrdp_egfx::CHANNEL_NAME.to_owned()));
        let responses = client.process(&encode_vec(&create).unwrap()).unwrap();
        assert_eq!(responses.len(), if graphics_pipeline { 3 } else { 2 });
        let DrdynvcClientPdu::Create(response) = decode(&responses[1].encode_unframed_pdu().unwrap()).unwrap() else {
            panic!("expected Create Response after the DRDYNVC Capabilities Response");
        };
        assert_eq!(response.channel_id(), 7);
        if graphics_pipeline {
            assert_eq!(response.creation_status(), CreationStatus::OK);
            let DrdynvcClientPdu::Data(data) = decode(&responses[2].encode_unframed_pdu().unwrap()).unwrap() else {
                panic!("expected EGFX Capabilities Advertise data");
            };
            assert_eq!(data.channel_id(), 7);
            let DrdynvcDataPdu::Data(data) = data else {
                panic!("expected an unfragmented EGFX Capabilities Advertise");
            };
            let GfxPdu::CapabilitiesAdvertise(advertised) = decode(data.data()).unwrap() else {
                panic!("expected EGFX Capabilities Advertise PDU");
            };
            assert_eq!(advertised.0.len(), 1);
            assert!(matches!(
                advertised.0[0].parsed().unwrap(),
                Some(CapabilitySet::V8 { .. })
            ));
        } else {
            assert_eq!(response.creation_status(), CreationStatus::NO_LISTENER);
        }
    }
}

#[tokio::test]
async fn egfx_decline_and_close_keep_other_dynamic_channels_available() {
    use ironrdp_client::output_channel::output_channel;
    use ironrdp_client::rdp::{GraphicsChannelState, RdpOutputEvent};

    let config = graphics_fixture(true);
    let (output, mut events) = output_channel(4);
    let (_close, mut closing) = tokio::sync::watch::channel(false);
    let mut connector = ironrdp_client::__test_build_connector_with_output(&config, &output).unwrap();
    let client = connector.get_static_channel_processor_mut::<DrdynvcClient>().unwrap();

    for accepted in [false, true] {
        let create = DrdynvcServerPdu::Create(CreateRequestPdu::new(7, ironrdp_egfx::CHANNEL_NAME.to_owned()));
        client.process(&encode_vec(&create).unwrap()).unwrap();
        if accepted {
            let data = encode_vec(&GfxPdu::CapabilitiesConfirm(
                CapabilitiesConfirmPdu::from_typed(&CapabilitySet::V8 { flags: CapabilitiesV8Flags::empty() }),
            )).unwrap();
            let data = ironrdp_graphics::zgfx::wrap_uncompressed(&data);
            let confirm = DrdynvcServerPdu::Data(DrdynvcDataPdu::Data(DataPdu::new(7, data)));
            client.process(&encode_vec(&confirm).unwrap()).unwrap();
        }
        let close = DrdynvcServerPdu::Close(ClosePdu::new(7));
        client.process(&encode_vec(&close).unwrap()).unwrap();
        assert!(output.__test_send_deferred(&mut closing).await.unwrap());
        let expected: &[GraphicsChannelState] = if accepted {
            &[GraphicsChannelState::Negotiated, GraphicsChannelState::Closed]
        } else {
            &[GraphicsChannelState::Declined]
        };
        for &state in expected {
            let event = tokio::time::timeout(std::time::Duration::from_secs(1), events.recv())
                .await
                .expect("graphics status event");
            assert!(matches!(event, Some(RdpOutputEvent::GraphicsChannel(received)) if received == state));
        }
        assert!(client.has_channel_name(ironrdp_displaycontrol::CHANNEL_NAME));
    }
}
