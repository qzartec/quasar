
use ironrdp_client::rdp::{is_retryable_connection_error, SessionErrorKind};
use ironrdp_pdu::rdp::server_error_info::{ErrorInfo, ProtocolIndependentCode, RdpSpecificCode};
use std::{error::Error, io};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RdpDetailedCode {
    AccountLocked,
    PasswordExpired,
    AccountDisabledOrExpired,
    LogonRightDenied,
    KerberosSpnMismatch,
    ClockSkew,
    GatewayCapDenied,
    GatewayRapDenied,
    DisconnectedByOtherConnection,
}

impl RdpDetailedCode {
    #[allow(dead_code)]
    pub(crate) fn is_non_retryable(self) -> bool {
        matches!(
            self,
            Self::AccountLocked
                | Self::PasswordExpired
                | Self::AccountDisabledOrExpired
                | Self::LogonRightDenied
                | Self::GatewayCapDenied
                | Self::GatewayRapDenied
                | Self::DisconnectedByOtherConnection
        )
    }

    pub(crate) fn russian_hint(self) -> &'static str {
        match self {
            Self::AccountLocked => quasar_base::i18n::text("msg.e050fc013e74a58d"),
            Self::PasswordExpired => quasar_base::i18n::text("msg.65aacf320a0cd20a"),
            Self::AccountDisabledOrExpired => quasar_base::i18n::text("msg.73c8ef0a90116957"),
            Self::LogonRightDenied => quasar_base::i18n::text("msg.a733dc2e64de5a07"),
            Self::KerberosSpnMismatch => quasar_base::i18n::text("msg.93b4c9bfedc222d6"),
            Self::ClockSkew => quasar_base::i18n::text("msg.9fee620de762c0ab"),
            Self::GatewayCapDenied => quasar_base::i18n::text("msg.dcedf30ff361cc22"),
            Self::GatewayRapDenied => quasar_base::i18n::text("msg.e597460fed7d76d7"),
            Self::DisconnectedByOtherConnection => quasar_base::i18n::text("msg.8748cf3fe345f599"),
        }
    }
}

pub(crate) fn classify_detailed_code(text: &str) -> Option<RdpDetailedCode> {
    let lower = text.to_ascii_lowercase();
    if lower.contains("0xc0000234") || lower.contains("status_account_locked_out") {
        return Some(RdpDetailedCode::AccountLocked);
    }
    if lower.contains("0xc0000071")
        || lower.contains("0xc0000224")
        || lower.contains("status_password_expired")
        || lower.contains("status_password_must_change")
    {
        return Some(RdpDetailedCode::PasswordExpired);
    }
    if lower.contains("0xc0000072")
        || lower.contains("0xc0000193")
        || lower.contains("status_account_disabled")
        || lower.contains("status_account_expired")
    {
        return Some(RdpDetailedCode::AccountDisabledOrExpired);
    }
    if lower.contains("0xc000015b") || lower.contains("status_logon_type_not_granted") {
        return Some(RdpDetailedCode::LogonRightDenied);
    }
    if lower.contains("0x80090322") || lower.contains("sec_e_wrong_principal") {
        return Some(RdpDetailedCode::KerberosSpnMismatch);
    }
    if lower.contains("0x80090324") || lower.contains("sec_e_time_skew") {
        return Some(RdpDetailedCode::ClockSkew);
    }
    if lower.contains("0x800759d9") || lower.contains("tsg_cap") {
        return Some(RdpDetailedCode::GatewayCapDenied);
    }
    if lower.contains("0x800759da") || lower.contains("tsg_rap") {
        return Some(RdpDetailedCode::GatewayRapDenied);
    }
    if lower.contains("errinfo_disconnected_by_otherconnection")
        || lower.contains("disconnectedbyotherconnection")
    {
        return Some(RdpDetailedCode::DisconnectedByOtherConnection);
    }
    None
}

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


