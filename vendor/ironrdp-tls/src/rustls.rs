use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt as _, ReadBuf};
use tokio_rustls::rustls::pki_types::ServerName;

use crate::{CertificateValidation, CertificateValidationCallback};

pub enum TlsStream<S> {
    Rustls(tokio_rustls::client::TlsStream<S>),
    #[cfg(feature = "openssl-compat")]
    OpenSsl(crate::openssl_compat::OpenSslStream<S>),
}

impl<S> TlsStream<S> {
    pub fn get_ref(&self) -> (&S, ()) {
        match self {
            Self::Rustls(inner) => (inner.get_ref().0, ()),
            #[cfg(feature = "openssl-compat")]
            Self::OpenSsl(inner) => (inner.get_ref(), ()),
        }
    }
}

impl<S: Unpin + AsyncRead + AsyncWrite> AsyncRead for TlsStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Rustls(inner) => Pin::new(inner).poll_read(cx, buf),
            #[cfg(feature = "openssl-compat")]
            Self::OpenSsl(inner) => Pin::new(inner).poll_read(cx, buf),
        }
    }
}

impl<S: Unpin + AsyncRead + AsyncWrite> AsyncWrite for TlsStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Rustls(inner) => Pin::new(inner).poll_write(cx, buf),
            #[cfg(feature = "openssl-compat")]
            Self::OpenSsl(inner) => Pin::new(inner).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Rustls(inner) => Pin::new(inner).poll_flush(cx),
            #[cfg(feature = "openssl-compat")]
            Self::OpenSsl(inner) => Pin::new(inner).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Rustls(inner) => Pin::new(inner).poll_shutdown(cx),
            #[cfg(feature = "openssl-compat")]
            Self::OpenSsl(inner) => Pin::new(inner).poll_shutdown(cx),
        }
    }
}

pub async fn upgrade<S>(stream: S, server_name: &str) -> io::Result<(TlsStream<S>, x509_cert::Certificate)>
where
    S: Unpin + AsyncRead + AsyncWrite,
{
    upgrade_with_certificate_validation(stream, server_name, CertificateValidation::default()).await
}

fn normalize_tls_server_name(server_name: &str) -> &str {
    if let Some(inner) = server_name.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        if inner.parse::<std::net::Ipv6Addr>().is_ok() {
            return inner;
        }
    }
    server_name
}

/// Upgrades `stream` to TLS using the explicitly selected certificate-validation policy.
///
/// The dangerous policy is intended only for controlled development and test environments.
pub async fn upgrade_with_certificate_validation<S>(
    stream: S,
    server_name: &str,
    certificate_validation: CertificateValidation,
) -> io::Result<(TlsStream<S>, x509_cert::Certificate)>
where
    S: Unpin + AsyncRead + AsyncWrite,
{
    let server_name = normalize_tls_server_name(server_name);
    let mut tls_stream = {
        let config = Arc::new(crate::rustls_client_config(certificate_validation, server_name, None)?);

        let domain = ServerName::try_from(server_name.to_owned()).map_err(io::Error::other)?;

        tokio_rustls::TlsConnector::from(config).connect(domain, stream).await?
    };

    tls_stream.flush().await?;

    let tls_cert = {
        use x509_cert::der::Decode as _;

        let cert = tls_stream
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|certificates| certificates.first())
            .ok_or_else(|| io::Error::other("peer certificate is missing"))?;

        x509_cert::Certificate::from_der(cert).map_err(io::Error::other)?
    };

    Ok((TlsStream::Rustls(tls_stream), tls_cert))
}

/// Upgrades a stream with normal platform-root and server-name validation.
///
/// If validation fails, `callback` is invoked synchronously on the handshake thread
/// with the leaf certificate and validation error. A callback approval accepts that
/// certificate for this handshake only.
pub async fn upgrade_with_certificate_validation_callback<S>(
    stream: S,
    server_name: &str,
    callback: CertificateValidationCallback,
) -> io::Result<(TlsStream<S>, x509_cert::Certificate)>
where
    S: Unpin + AsyncRead + AsyncWrite,
{
    upgrade_with_certificate_validation_callback_for_endpoint(stream, server_name, server_name, callback).await
}

/// Upgrades a stream with normal platform-root and server-name validation.
///
/// On validation failure, invokes `callback` with `endpoint` so callers can scope
/// certificate exceptions to the configured connection endpoint.
pub async fn upgrade_with_certificate_validation_callback_for_endpoint<S>(
    stream: S,
    server_name: &str,
    endpoint: &str,
    callback: CertificateValidationCallback,
) -> io::Result<(TlsStream<S>, x509_cert::Certificate)>
where
    S: Unpin + AsyncRead + AsyncWrite,
{
    let server_name = normalize_tls_server_name(server_name);
    let config = crate::rustls_client_config(CertificateValidation::Strict, endpoint, Some(callback))?;
    let domain = ServerName::try_from(server_name.to_owned()).map_err(io::Error::other)?;
    let mut tls_stream = tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(domain, stream)
        .await?;
    tls_stream.flush().await?;

    let tls_cert = {
        use x509_cert::der::Decode as _;

        let cert = tls_stream
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|certificates| certificates.first())
            .ok_or_else(|| io::Error::other("peer certificate is missing"))?;

        x509_cert::Certificate::from_der(cert).map_err(io::Error::other)?
    };

    Ok((TlsStream::Rustls(tls_stream), tls_cert))
}

/// Report the TLS version and cipher suite negotiated for `stream`.
pub fn negotiated<S>(stream: &TlsStream<S>) -> crate::NegotiatedTls {
    match stream {
        TlsStream::Rustls(inner) => {
            let (_, connection) = inner.get_ref();
            crate::NegotiatedTls {
                version: connection.protocol_version().map(|version| format!("{version:?}")),
                cipher_suite: connection
                    .negotiated_cipher_suite()
                    .map(|suite| format!("{:?}", suite.suite())),
            }
        }
        #[cfg(feature = "openssl-compat")]
        TlsStream::OpenSsl(inner) => inner.negotiated(),
    }
}

#[cfg(feature = "openssl-compat")]
pub async fn upgrade_compat_with_certificate_validation<S>(
    stream: S,
    server_name: &str,
    certificate_validation: CertificateValidation,
) -> io::Result<(TlsStream<S>, x509_cert::Certificate)>
where
    S: Unpin + AsyncRead + AsyncWrite,
{
    let server_name = normalize_tls_server_name(server_name);
    let (tls_stream, tls_cert) = crate::openssl_compat::upgrade_compat_for_endpoint(
        stream,
        server_name,
        server_name,
        certificate_validation,
        None,
    )
    .await?;
    Ok((TlsStream::OpenSsl(tls_stream), tls_cert))
}

#[cfg(feature = "openssl-compat")]
pub async fn upgrade_compat_with_certificate_validation_callback_for_endpoint<S>(
    stream: S,
    server_name: &str,
    endpoint: &str,
    callback: CertificateValidationCallback,
) -> io::Result<(TlsStream<S>, x509_cert::Certificate)>
where
    S: Unpin + AsyncRead + AsyncWrite,
{
    let server_name = normalize_tls_server_name(server_name);
    let (tls_stream, tls_cert) = crate::openssl_compat::upgrade_compat_for_endpoint(
        stream,
        server_name,
        endpoint,
        CertificateValidation::Strict,
        Some(callback),
    )
    .await?;
    Ok((TlsStream::OpenSsl(tls_stream), tls_cert))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bracketed_ipv6_normalizes_for_rustls_server_name() {
        let normalized = normalize_tls_server_name("[::1]");
        assert_eq!(normalized, "::1");
        let parsed = ServerName::try_from(normalized.to_owned()).expect("bare IPv6 should parse as IpAddress");
        assert!(matches!(parsed, ServerName::IpAddress(_)));
    }
}
