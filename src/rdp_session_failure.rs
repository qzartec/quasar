
use ironrdp_client::rdp::{is_retryable_connection_error, SessionErrorKind};
use ironrdp_pdu::rdp::server_error_info::{ErrorInfo, ProtocolIndependentCode, RdpSpecificCode};
use std::{error::Error, io};

pub(crate) fn runtime_label(
    kind: &SessionErrorKind,
    error: &(dyn Error + 'static),
) -> Option<&'static str> {
    match kind {
        SessionErrorKind::FastPathBulkDecompression(_)
        | SessionErrorKind::SlowPathBulkDecompression { .. } => Some("msg.db50ef4a75a6ac8d"),
        SessionErrorKind::Custom => transport_label(error),
        _ => None,
    }
}

fn transport_label(error: &(dyn Error + 'static)) -> Option<&'static str> {
    let mut cause = Some(error);
    while let Some(error) = cause {
        if let Some(io_error) = error.downcast_ref::<io::Error>() {
            return (io_error.kind() != io::ErrorKind::InvalidData
                && is_retryable_connection_error(io_error))
            .then_some("msg.eb39ba7862bb09a0");
        }
        cause = error.source();
    }
    None
}

pub(crate) fn server_label(info: ErrorInfo) -> Option<&'static str> {
    use ProtocolIndependentCode as Code;

    match info {
        ErrorInfo::ProtocolIndependentCode(
            Code::RpcInitiatedDisconnect
            | Code::RpcInitiatedLogoff
            | Code::RpcInitiatedDisconnectByuser
            | Code::DisconnectedByOtherconnection
            | Code::LogoffByUser,
        ) => Some("msg.5ff63cc3dcbae6b6"),
        ErrorInfo::ProtocolIndependentCode(Code::IdleTimeout) => Some("msg.ffe1ddd3d45b28ba"),
        ErrorInfo::ProtocolIndependentCode(Code::LogonTimeout) => Some("msg.eb2d6d115621eeb4"),
        ErrorInfo::ProtocolIndependentCode(
            Code::ServerDeniedConnection | Code::ServerInsufficientPrivileges,
        ) => Some("msg.55720a135c10b1eb"),
        ErrorInfo::ProtocolIndependentCode(Code::ServerFreshCredentialsRequired) => {
            Some("msg.68bde03e794bfbcf")
        }
        ErrorInfo::ProtocolIndependentCode(
            Code::OutOfMemory | Code::ServerShutdown | Code::ServerReboot,
        ) => Some("msg.eb39ba7862bb09a0"),
        ErrorInfo::ProtocolIndependentLicensingCode(_) => Some("msg.a2e29eb9620d1973"),
        ErrorInfo::ProtocolIndependentConnectionBrokerCode(_) => Some("msg.79eecf4b62d81d3b"),
        ErrorInfo::RdpSpecificCode(
            RdpSpecificCode::RemoteAppsNotEnabled | RdpSpecificCode::VirtualDesktopTooLarge,
        ) => Some("msg.6ed4da1ff2f47a5f"),
        _ => None,
    }
}


