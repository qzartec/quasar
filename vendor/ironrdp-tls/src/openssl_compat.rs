use std::ffi::{CStr, CString, c_int, c_long, c_void};
use std::io;
use std::pin::Pin;
use std::ptr;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, ReadBuf};

use crate::{CertificateValidation, CertificateValidationCallback, NegotiatedTls};

const COMPAT_CIPHER_LIST: &str = concat!(
    "ECDHE-ECDSA-AES256-GCM-SHA384:",
    "ECDHE-RSA-AES256-GCM-SHA384:",
    "ECDHE-ECDSA-AES128-GCM-SHA256:",
    "ECDHE-RSA-AES128-GCM-SHA256:",
    "ECDHE-ECDSA-CHACHA20-POLY1305:",
    "ECDHE-RSA-CHACHA20-POLY1305:",
    "ECDHE-RSA-AES256-SHA384:",
    "ECDHE-RSA-AES128-SHA256:",
    "AES256-GCM-SHA384:",
    "AES128-GCM-SHA256:",
    "AES256-SHA256:",
    "AES128-SHA256:",
    "ECDHE-RSA-AES256-SHA:",
    "ECDHE-RSA-AES128-SHA:",
    "AES256-SHA:",
    "AES128-SHA:",
    "@SECLEVEL=1"
);

pub struct OpenSslStream<S> {
    inner: S,
    ctx: *mut openssl_sys::SSL_CTX,
    ssl: *mut openssl_sys::SSL,
    rbio: *mut openssl_sys::BIO,
    wbio: *mut openssl_sys::BIO,
    out_buf: Vec<u8>,
    out_pos: usize,
    negotiated: NegotiatedTls,
}

// SAFETY: `OpenSslStream` has exclusive ownership of `ctx`, `ssl`, `rbio`, and `wbio`.
// All OpenSSL calls require `&mut self`, and `negotiated()` only reads immutable Rust strings.
unsafe impl<S: Send> Send for OpenSslStream<S> {}
unsafe impl<S: Sync> Sync for OpenSslStream<S> {}

impl<S> Drop for OpenSslStream<S> {
    fn drop(&mut self) {
        unsafe {
            if !self.ssl.is_null() {
                openssl_sys::SSL_free(self.ssl);
                self.ssl = ptr::null_mut();
            }
            if !self.ctx.is_null() {
                openssl_sys::SSL_CTX_free(self.ctx);
                self.ctx = ptr::null_mut();
            }
        }
    }
}

impl<S> OpenSslStream<S> {
    pub fn get_ref(&self) -> &S {
        &self.inner
    }

    pub fn negotiated(&self) -> NegotiatedTls {
        self.negotiated.clone()
    }

    fn drain_wbio(&mut self) {
        let mut tmp = [0u8; 4096];
        loop {
            let n = unsafe {
                openssl_sys::BIO_read(
                    self.wbio,
                    tmp.as_mut_ptr().cast::<c_void>(),
                    tmp.len() as c_int,
                )
            };
            if n <= 0 {
                break;
            }
            self.out_buf.extend_from_slice(&tmp[..n as usize]);
        }
    }

    fn poll_flush_out(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>>
    where
        S: Unpin + AsyncWrite,
    {
        self.drain_wbio();
        while self.out_pos < self.out_buf.len() {
            match Pin::new(&mut self.inner).poll_write(cx, &self.out_buf[self.out_pos..]) {
                Poll::Ready(Ok(0)) => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "failed to write OpenSSL TLS bytes to transport",
                    )));
                }
                Poll::Ready(Ok(n)) => {
                    self.out_pos += n;
                }
                Poll::Ready(Err(err)) => return Poll::Ready(Err(err)),
                Poll::Pending => return Poll::Pending,
            }
        }
        self.out_buf.clear();
        self.out_pos = 0;
        Poll::Ready(Ok(()))
    }

    fn poll_feed_rbio(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<usize>>
    where
        S: Unpin + AsyncRead,
    {
        let mut tmp = [0u8; 16384];
        let mut read_buf = ReadBuf::new(&mut tmp);
        match Pin::new(&mut self.inner).poll_read(cx, &mut read_buf) {
            Poll::Ready(Ok(())) => {
                let filled = read_buf.filled();
                if filled.is_empty() {
                    return Poll::Ready(Ok(0));
                }
                let written = unsafe {
                    openssl_sys::BIO_write(
                        self.rbio,
                        filled.as_ptr().cast::<c_void>(),
                        filled.len() as c_int,
                    )
                };
                if written <= 0 {
                    return Poll::Ready(Err(io::Error::other("OpenSSL rbio write failed")));
                }
                Poll::Ready(Ok(written as usize))
            }
            Poll::Ready(Err(err)) => Poll::Ready(Err(err)),
            Poll::Pending => Poll::Pending,
        }
    }
}

fn last_openssl_error(fallback: &str) -> io::Error {
    let code = unsafe { openssl_sys::ERR_get_error() };
    if code == 0 {
        return io::Error::other(fallback.to_owned());
    }
    let reason = unsafe { openssl_sys::ERR_reason_error_string(code) };
    if reason.is_null() {
        return io::Error::other(format!("{fallback} (OpenSSL error 0x{code:x})"));
    }
    let msg = unsafe { CStr::from_ptr(reason) }
        .to_string_lossy()
        .into_owned();
    io::Error::other(format!("{fallback}: {msg}"))
}

fn x509_to_der(cert: *mut openssl_sys::X509) -> io::Result<Vec<u8>> {
    if cert.is_null() {
        return Err(io::Error::other("null X509 certificate"));
    }
    let len = unsafe { openssl_sys::i2d_X509(cert, ptr::null_mut()) };
    if len <= 0 {
        return Err(last_openssl_error("failed to encode peer certificate to DER"));
    }
    let mut out = vec![0u8; len as usize];
    let mut ptr_out = out.as_mut_ptr();
    let written = unsafe { openssl_sys::i2d_X509(cert, &mut ptr_out) };
    if written <= 0 {
        return Err(last_openssl_error("failed to serialize peer certificate DER"));
    }
    out.truncate(written as usize);
    Ok(out)
}

fn extract_peer_chain(ssl: *mut openssl_sys::SSL) -> io::Result<(Vec<u8>, Vec<Vec<u8>>)> {
    let leaf = unsafe { openssl_sys::SSL_get1_peer_certificate(ssl) };
    if leaf.is_null() {
        return Err(io::Error::other("peer certificate is missing"));
    }
    let leaf_der = x509_to_der(leaf);
    unsafe { openssl_sys::X509_free(leaf) };
    let leaf_der = leaf_der?;

    let mut intermediates = Vec::new();
    let chain = unsafe { openssl_sys::SSL_get_peer_cert_chain(ssl) };
    if !chain.is_null() {
        let count = unsafe { openssl_sys::OPENSSL_sk_num(chain.cast()) };
        for i in 0..count {
            let cert = unsafe { openssl_sys::OPENSSL_sk_value(chain.cast(), i) }
                .cast::<openssl_sys::X509>();
            if let Ok(der) = x509_to_der(cert) {
                if i == 0 && der == leaf_der {
                    continue;
                }
                intermediates.push(der);
            }
        }
    }
    Ok((leaf_der, intermediates))
}

fn read_negotiated(ssl: *mut openssl_sys::SSL) -> NegotiatedTls {
    let version = unsafe {
        let ptr = openssl_sys::SSL_get_version(ssl);
        if ptr.is_null() {
            None
        } else {
            Some(CStr::from_ptr(ptr).to_string_lossy().into_owned())
        }
    };
    let cipher_suite = unsafe {
        let cipher = openssl_sys::SSL_get_current_cipher(ssl);
        if cipher.is_null() {
            None
        } else {
            let name = openssl_sys::SSL_CIPHER_get_name(cipher);
            if name.is_null() {
                None
            } else {
                Some(CStr::from_ptr(name).to_string_lossy().into_owned())
            }
        }
    };
    NegotiatedTls {
        version,
        cipher_suite,
    }
}

pub async fn upgrade_compat_for_endpoint<S>(
    stream: S,
    server_name: &str,
    endpoint: &str,
    certificate_validation: CertificateValidation,
    callback: Option<CertificateValidationCallback>,
) -> io::Result<(OpenSslStream<S>, x509_cert::Certificate)>
where
    S: Unpin + AsyncRead + AsyncWrite,
{
    let method = unsafe { openssl_sys::TLS_client_method() };
    if method.is_null() {
        return Err(last_openssl_error("TLS_client_method failed"));
    }
    let ctx = unsafe { openssl_sys::SSL_CTX_new(method) };
    if ctx.is_null() {
        return Err(last_openssl_error("SSL_CTX_new failed"));
    }

    let min_ok = unsafe {
        openssl_sys::SSL_CTX_ctrl(
            ctx,
            openssl_sys::SSL_CTRL_SET_MIN_PROTO_VERSION,
            openssl_sys::TLS1_2_VERSION as c_long,
            ptr::null_mut(),
        )
    };
    let max_ok = unsafe {
        openssl_sys::SSL_CTX_ctrl(
            ctx,
            openssl_sys::SSL_CTRL_SET_MAX_PROTO_VERSION,
            openssl_sys::TLS1_2_VERSION as c_long,
            ptr::null_mut(),
        )
    };
    if min_ok == 0 || max_ok == 0 {
        unsafe { openssl_sys::SSL_CTX_free(ctx) };
        return Err(last_openssl_error("failed to configure TLS 1.2 bounds"));
    }

    let ciphers = CString::new(COMPAT_CIPHER_LIST).map_err(io::Error::other)?;
    if unsafe { openssl_sys::SSL_CTX_set_cipher_list(ctx, ciphers.as_ptr()) } == 0 {
        unsafe { openssl_sys::SSL_CTX_free(ctx) };
        return Err(last_openssl_error("failed to configure TLS 1.2 compatibility cipher list"));
    }

    unsafe {
        openssl_sys::SSL_CTX_set_options(ctx, openssl_sys::SSL_OP_NO_TICKET);
        openssl_sys::SSL_CTX_set_verify(ctx, openssl_sys::SSL_VERIFY_NONE, None);
    }

    let ssl = unsafe { openssl_sys::SSL_new(ctx) };
    if ssl.is_null() {
        unsafe { openssl_sys::SSL_CTX_free(ctx) };
        return Err(last_openssl_error("SSL_new failed"));
    }

    if server_name.parse::<std::net::IpAddr>().is_err() {
        if let Ok(c_host) = CString::new(server_name) {
            unsafe {
                openssl_sys::SSL_set_tlsext_host_name(ssl, c_host.as_ptr().cast_mut());
            }
        }
    }

    let rbio = unsafe { openssl_sys::BIO_new(openssl_sys::BIO_s_mem()) };
    let wbio = unsafe { openssl_sys::BIO_new(openssl_sys::BIO_s_mem()) };
    if rbio.is_null() || wbio.is_null() {
        unsafe {
            if !rbio.is_null() {
                openssl_sys::BIO_free_all(rbio);
            }
            if !wbio.is_null() {
                openssl_sys::BIO_free_all(wbio);
            }
            openssl_sys::SSL_free(ssl);
            openssl_sys::SSL_CTX_free(ctx);
        }
        return Err(last_openssl_error("BIO_new(BIO_s_mem) failed"));
    }
    unsafe {
        openssl_sys::SSL_set_bio(ssl, rbio, wbio);
    }

    let mut tls = OpenSslStream {
        inner: stream,
        ctx,
        ssl,
        rbio,
        wbio,
        out_buf: Vec::new(),
        out_pos: 0,
        negotiated: NegotiatedTls::default(),
    };

    // Drive the TLS handshake asynchronously.
    let mut read_tmp = [0u8; 16384];
    loop {
        let ret = unsafe { openssl_sys::SSL_connect(tls.ssl) };
        tls.drain_wbio();
        while tls.out_pos < tls.out_buf.len() {
            let n = tls.inner.write(&tls.out_buf[tls.out_pos..]).await?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "transport closed while writing TLS handshake",
                ));
            }
            tls.out_pos += n;
        }
        tls.out_buf.clear();
        tls.out_pos = 0;
        tls.inner.flush().await?;

        if ret == 1 {
            break;
        }
        let err = unsafe { openssl_sys::SSL_get_error(tls.ssl, ret) };
        match err {
            openssl_sys::SSL_ERROR_WANT_READ => {
                let n = tls.inner.read(&mut read_tmp).await?;
                if n == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "peer closed connection during TLS 1.2 compatibility handshake",
                    ));
                }
                let written = unsafe {
                    openssl_sys::BIO_write(
                        tls.rbio,
                        read_tmp.as_ptr().cast::<c_void>(),
                        n as c_int,
                    )
                };
                if written <= 0 {
                    return Err(io::Error::other("OpenSSL rbio write failed during handshake"));
                }
            }
            openssl_sys::SSL_ERROR_WANT_WRITE => {}
            _ => {
                return Err(last_openssl_error("OpenSSL TLS 1.2 compatibility handshake failed"));
            }
        }
    }

    let (leaf_der, intermediates_der) = extract_peer_chain(tls.ssl)?;
    if let Err(verify_err) = crate::rustls_verifier::verify_der_chain(
        certificate_validation,
        endpoint,
        server_name,
        callback,
        &leaf_der,
        &intermediates_der,
    ) {
        unsafe {
            let _ = openssl_sys::SSL_shutdown(tls.ssl);
        }
        tls.drain_wbio();
        let _ = tls.inner.write_all(&tls.out_buf[tls.out_pos..]).await;
        let _ = tls.inner.flush().await;
        return Err(verify_err);
    }

    tls.negotiated = read_negotiated(tls.ssl);

    use x509_cert::der::Decode as _;
    let tls_cert = x509_cert::Certificate::from_der(&leaf_der).map_err(io::Error::other)?;
    Ok((tls, tls_cert))
}

impl<S: Unpin + AsyncRead + AsyncWrite> AsyncRead for OpenSslStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }

        loop {
            let unfilled = buf.initialize_unfilled();
            let cap = unfilled.len().min(c_int::MAX as usize) as c_int;
            let ret = unsafe {
                openssl_sys::SSL_read(this.ssl, unfilled.as_mut_ptr().cast::<c_void>(), cap)
            };
            if ret > 0 {
                buf.advance(ret as usize);
                // Best-effort drain any queued TLS alerts/replies.
                this.drain_wbio();
                return Poll::Ready(Ok(()));
            }
            let err = unsafe { openssl_sys::SSL_get_error(this.ssl, ret) };
            match err {
                openssl_sys::SSL_ERROR_ZERO_RETURN => return Poll::Ready(Ok(())),
                openssl_sys::SSL_ERROR_WANT_WRITE => match this.poll_flush_out(cx) {
                    Poll::Ready(Ok(())) => continue,
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                    Poll::Pending => return Poll::Pending,
                },
                openssl_sys::SSL_ERROR_WANT_READ => {
                    if let Poll::Ready(Err(e)) = this.poll_flush_out(cx) {
                        return Poll::Ready(Err(e));
                    }
                    match this.poll_feed_rbio(cx) {
                        Poll::Ready(Ok(0)) => return Poll::Ready(Ok(())),
                        Poll::Ready(Ok(_)) => continue,
                        Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                        Poll::Pending => return Poll::Pending,
                    }
                }
                _ => {
                    return Poll::Ready(Err(last_openssl_error("OpenSSL TLS read failed")));
                }
            }
        }
    }
}

impl<S: Unpin + AsyncRead + AsyncWrite> AsyncWrite for OpenSslStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        match this.poll_flush_out(cx) {
            Poll::Ready(Ok(())) => {}
            Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
            Poll::Pending => return Poll::Pending,
        }
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }

        loop {
            let len = buf.len().min(c_int::MAX as usize) as c_int;
            let ret = unsafe {
                openssl_sys::SSL_write(this.ssl, buf.as_ptr().cast::<c_void>(), len)
            };
            if ret > 0 {
                let _ = this.poll_flush_out(cx);
                return Poll::Ready(Ok(ret as usize));
            }
            let err = unsafe { openssl_sys::SSL_get_error(this.ssl, ret) };
            match err {
                openssl_sys::SSL_ERROR_WANT_WRITE => match this.poll_flush_out(cx) {
                    Poll::Ready(Ok(())) => continue,
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                    Poll::Pending => return Poll::Pending,
                },
                openssl_sys::SSL_ERROR_WANT_READ => match this.poll_feed_rbio(cx) {
                    Poll::Ready(Ok(0)) => {
                        return Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "peer closed connection during OpenSSL TLS write",
                        )));
                    }
                    Poll::Ready(Ok(_)) => continue,
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                    Poll::Pending => return Poll::Pending,
                },
                _ => {
                    return Poll::Ready(Err(last_openssl_error("OpenSSL TLS write failed")));
                }
            }
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        match this.poll_flush_out(cx) {
            Poll::Ready(Ok(())) => Pin::new(&mut this.inner).poll_flush(cx),
            other => other,
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        unsafe {
            let _ = openssl_sys::SSL_shutdown(this.ssl);
        }
        match this.poll_flush_out(cx) {
            Poll::Ready(Ok(())) => Pin::new(&mut this.inner).poll_shutdown(cx),
            other => other,
        }
    }
}
