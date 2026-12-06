//! Bounded inspection of the metadata asserted by an authenticated RD Clean Path relay.
//!
//! The relay terminates the target TLS handshake. A matching certificate is a metadata
//! consistency check only. This API has no credential input and never starts an RDP session.

use crate::config::Destination;
use ironrdp_pdu::{
    ironrdp_core::Encode as _,
    nego::{ConnectionConfirm, SecurityProtocol},
    x224::X224,
};
use ironrdp_rdcleanpath::{DetectionResult, RDCleanPathMessage, RDCleanPathPdu};
use url::{Host, Url};
use x509_cert::{Certificate, der::Decode as _};

/// A conservative limit for ordinary relay responses, including their DER certificates.
pub const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const MAX_CERTIFICATE_BYTES: usize = 16 * 1024;
const MAX_CHAIN_CERTIFICATES: usize = 8;
const MAX_PROXY_URL_BYTES: usize = 2048;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProbeError {
    InvalidProxy,
    InvalidTarget,
    InvalidPinnedCertificate,
    UnexpectedProxyOrTarget,
    InvalidResponseSize,
    InvalidResponse,
    UnexpectedResponse,
    InvalidCertificateChain,
    CertificateMismatch,
    InvalidNegotiation,
}

/// Independently configured route identity and DER leaf certificate.
pub struct ProbePolicy {
    proxy: Url,
    target: Destination,
    pinned_leaf: Vec<u8>,
}

impl ProbePolicy {
    pub fn new(
        proxy_url: &str,
        target: Destination,
        pinned_leaf: &[u8],
    ) -> Result<Self, ProbeError> {
        if proxy_url.len() > MAX_PROXY_URL_BYTES
            || proxy_url
                .bytes()
                .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
        {
            return Err(ProbeError::InvalidProxy);
        }
        let proxy = Url::parse(proxy_url).map_err(|_| ProbeError::InvalidProxy)?;
        if proxy.scheme() != "wss"
            || !proxy.host_str().is_some_and(is_dns_name)
            || !proxy.username().is_empty()
            || proxy.password().is_some()
            || proxy.fragment().is_some()
            || proxy.query().is_some()
            || proxy.port() == Some(0)
        {
            return Err(ProbeError::InvalidProxy);
        }
        if !is_dns_name(target.name()) || target.port() == 0 {
            return Err(ProbeError::InvalidTarget);
        }
        if !(1..=MAX_CERTIFICATE_BYTES).contains(&pinned_leaf.len())
            || Certificate::from_der(pinned_leaf).is_err()
        {
            return Err(ProbeError::InvalidPinnedCertificate);
        }
        Ok(Self {
            proxy,
            target,
            pinned_leaf: pinned_leaf.to_vec(),
        })
    }

    pub fn proxy(&self) -> &Url {
        &self.proxy
    }

    pub fn target(&self) -> &Destination {
        &self.target
    }

    /// Check a single complete binary response read from the explicitly selected proxy.
    ///
    /// The caller must establish strict WSS to that exact URL before attempting the probe.
    /// The return value is the relay's reported negotiation, not authentication evidence.
    pub fn check_relay_response(
        &self,
        authenticated_proxy: &Url,
        requested_target: &Destination,
        response: &[u8],
    ) -> Result<SecurityProtocol, ProbeError> {
        self.inspect_relay_response(authenticated_proxy, requested_target, response)
            .map(|(protocol, _)| protocol)
    }

    #[cfg(feature = "rustls")]
    pub(crate) fn pinned_target_key(&self) -> Option<Vec<u8>> {
        let certificate = Certificate::from_der(&self.pinned_leaf).ok()?;
        Some(ironrdp_tls::extract_tls_server_public_key(&certificate)?.to_vec())
    }

    pub(crate) fn inspect_relay_response(
        &self,
        authenticated_proxy: &Url,
        requested_target: &Destination,
        response: &[u8],
    ) -> Result<(SecurityProtocol, Vec<u8>), ProbeError> {
        if authenticated_proxy != &self.proxy || requested_target != &self.target {
            return Err(ProbeError::UnexpectedProxyOrTarget);
        }
        if !(1..=MAX_RESPONSE_BYTES).contains(&response.len()) {
            return Err(ProbeError::InvalidResponseSize);
        }
        if !matches!(
            RDCleanPathPdu::detect(response),
            DetectionResult::Detected { total_length, .. } if total_length == response.len()
        ) {
            return Err(ProbeError::InvalidResponse);
        }
        let response =
            RDCleanPathPdu::from_der(response).map_err(|_| ProbeError::InvalidResponse)?;
        if response.destination.is_some()
            || response.proxy_auth.is_some()
            || response.server_auth.is_some()
            || response.preconnection_blob.is_some()
        {
            return Err(ProbeError::UnexpectedResponse);
        }
        let response = response
            .into_message()
            .map_err(|_| ProbeError::InvalidResponse)?;
        let RDCleanPathMessage::Response {
            x224_connection_response,
            server_cert_chain,
            ..
        } = response
        else {
            return Err(ProbeError::UnexpectedResponse);
        };
        if !(1..=MAX_CHAIN_CERTIFICATES).contains(&server_cert_chain.len())
            || server_cert_chain.iter().any(|certificate| {
                !(1..=MAX_CERTIFICATE_BYTES).contains(&certificate.as_bytes().len())
                    || Certificate::from_der(certificate.as_bytes()).is_err()
            })
        {
            return Err(ProbeError::InvalidCertificateChain);
        }
        if server_cert_chain[0].as_bytes() != self.pinned_leaf {
            return Err(ProbeError::CertificateMismatch);
        }

        let packet = x224_connection_response.as_bytes();
        let x224 = ironrdp_pdu::ironrdp_core::decode::<X224<ConnectionConfirm>>(packet)
            .map_err(|_| ProbeError::InvalidNegotiation)?;
        if packet.len() != x224.size()
            || packet.get(2..4)
                != Some(
                    u16::try_from(packet.len())
                        .map_err(|_| ProbeError::InvalidNegotiation)?
                        .to_be_bytes()
                        .as_slice(),
                )
        {
            return Err(ProbeError::InvalidNegotiation);
        }
        match x224.0 {
            ConnectionConfirm::Response { protocol, .. }
                if matches!(
                    protocol,
                    SecurityProtocol::SSL | SecurityProtocol::HYBRID | SecurityProtocol::HYBRID_EX
                ) =>
            {
                Ok((protocol, packet.to_vec()))
            }
            _ => Err(ProbeError::InvalidNegotiation),
        }
    }
}

fn is_dns_name(host: &str) -> bool {
    host.len() <= 253
        && host.contains('.')
        && matches!(Host::parse(host), Ok(Host::Domain(domain)) if domain == host)
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ironrdp_pdu::{ironrdp_core::encode_vec, nego::ResponseFlags};
    use rustls::pki_types::{CertificateDer, pem::PemObject};

    const PROXY: &str = "wss://relay.example.org/rdp";
    const TARGET: &str = "cdn.example.org";

    fn certificate(pem: &[u8]) -> CertificateDer<'static> {
        CertificateDer::from_pem_slice(pem).unwrap()
    }

    fn leaf() -> CertificateDer<'static> {
        certificate(include_bytes!(
            "../../../tests/fixtures/image-tls/server.pem"
        ))
    }

    fn target() -> Destination {
        Destination::from_parts(TARGET, 3389)
    }

    fn offer(protocol: SecurityProtocol, chain: Vec<Vec<u8>>) -> Vec<u8> {
        let x224 = encode_vec(&X224(ConnectionConfirm::Response {
            flags: ResponseFlags::empty(),
            protocol,
        }))
        .unwrap();
        RDCleanPathPdu::new_response("192.0.2.1".into(), x224, chain)
            .unwrap()
            .to_der()
            .unwrap()
    }

    #[test]
    fn rdcleanpath_probe_requires_exact_wss_route_and_pinned_leaf() {
        let leaf = leaf();
        let policy = ProbePolicy::new(PROXY, target(), leaf.as_ref()).unwrap();
        let valid = offer(SecurityProtocol::HYBRID, vec![leaf.to_vec()]);
        assert_eq!(
            policy.check_relay_response(policy.proxy(), policy.target(), &valid),
            Ok(SecurityProtocol::HYBRID)
        );
        let other_proxy = Url::parse("wss://relay.example.org/another-route").unwrap();
        assert_eq!(
            policy.check_relay_response(&other_proxy, policy.target(), &valid),
            Err(ProbeError::UnexpectedProxyOrTarget)
        );
        let other_target = Destination::from_parts(TARGET, 3390);
        assert_eq!(
            policy.check_relay_response(policy.proxy(), &other_target, &valid),
            Err(ProbeError::UnexpectedProxyOrTarget)
        );
        let other_leaf = certificate(include_bytes!(
            "../../../tests/fixtures/image-tls/wrong-san.pem"
        ));
        let other_offer = offer(
            SecurityProtocol::HYBRID,
            vec![other_leaf.to_vec(), leaf.to_vec()],
        );
        assert_eq!(
            policy.check_relay_response(policy.proxy(), policy.target(), &other_offer),
            Err(ProbeError::CertificateMismatch)
        );
        for proxy in [
            "ws://relay.example.org/rdp",
            "wss://relay.example.org/rdp?auth=x",
            "wss://user@relay.example.org/rdp",
            "wss://relay.example.org/rdp#x",
            "wss://127.0.0.1/rdp",
        ] {
            assert!(matches!(
                ProbePolicy::new(proxy, target(), leaf.as_ref()),
                Err(ProbeError::InvalidProxy)
            ));
        }
    }

    #[test]
    fn rdcleanpath_probe_rejects_invalid_bounds_vmconnect_and_legacy_rdp() {
        let leaf = leaf();
        let policy = ProbePolicy::new(PROXY, target(), leaf.as_ref()).unwrap();
        let check = |ba: &[u8]| policy.check_relay_response(policy.proxy(), policy.target(), ba);
        assert_eq!(
            check(&vec![0; MAX_RESPONSE_BYTES + 1]),
            Err(ProbeError::InvalidResponseSize)
        );
        let mut valid = offer(SecurityProtocol::SSL, vec![leaf.to_vec()]);
        valid.push(0);
        assert_eq!(check(&valid), Err(ProbeError::InvalidResponse));
        let vmconnect = RDCleanPathPdu::new_vmconnect_response("192.0.2.1".into(), [leaf.to_vec()])
            .unwrap()
            .to_der()
            .unwrap();
        assert_eq!(check(&vmconnect), Err(ProbeError::UnexpectedResponse));
        assert_eq!(
            check(&offer(SecurityProtocol::empty(), vec![leaf.to_vec()])),
            Err(ProbeError::InvalidNegotiation)
        );
        assert_eq!(
            check(&offer(SecurityProtocol::SSL, vec![leaf.to_vec(); 9])),
            Err(ProbeError::InvalidCertificateChain)
        );
    }
}
