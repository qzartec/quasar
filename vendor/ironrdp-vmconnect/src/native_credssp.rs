use ironrdp_async::{Framed, FramedRead, FramedWrite};
use ironrdp_connector::sspi::credssp::{CredSspMode, TsRequest, write_ts_credentials};
use ironrdp_connector::sspi::{AuthIdentityBuffers, CredentialsBuffers};
use ironrdp_connector::{ConnectorResult, ServerName, custom_err, general_err};
use ironrdp_pdu::PduHint;
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;
use tracing::{debug, trace};
use windows::Win32::Foundation::{SEC_E_OK, SEC_I_COMPLETE_AND_CONTINUE, SEC_I_COMPLETE_NEEDED, SEC_I_CONTINUE_NEEDED};
use windows::Win32::Security::Authentication::Identity::{
    AcquireCredentialsHandleW, CompleteAuthToken, DecryptMessage, DeleteSecurityContext, EncryptMessage,
    FreeContextBuffer, FreeCredentialsHandle, ISC_REQ_CONFIDENTIALITY, ISC_REQ_FLAGS, ISC_REQ_INTEGRITY, ISC_REQ_MUTUAL_AUTH,
    ISC_REQ_USE_SESSION_KEY, ISC_RET_CONFIDENTIALITY, ISC_RET_INTEGRITY, InitializeSecurityContextW,
    QueryContextAttributesW, SECBUFFER_DATA, SECBUFFER_EMPTY, SECBUFFER_PADDING, SECBUFFER_STREAM, SECBUFFER_TOKEN,
    SECBUFFER_VERSION, SECPKG_ATTR_NEGOTIATION_INFO, SECPKG_ATTR_SIZES, SECPKG_CRED_OUTBOUND, SECURITY_NATIVE_DREP,
    SecBuffer, SecBufferDesc, SecPkgContext_NegotiationInfoW, SecPkgContext_Sizes,
};
use windows::Win32::Security::Credentials::SecHandle;
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::core::{HRESULT, PCWSTR, w};

const TS_REQUEST_VERSION: u32 = 6;
const NONCE_SIZE: usize = 32;
const MAX_NEGOTIATE_TOKEN_SIZE: usize = 64 * 1024;
const CLIENT_SERVER_HASH_MAGIC: &[u8] = b"CredSSP Client-To-Server Binding Hash\0";
const SERVER_CLIENT_HASH_MAGIC: &[u8] = b"CredSSP Server-To-Client Binding Hash\0";
#[derive(Clone, Copy, Debug)]
pub(super) enum NativeService {
    VmConnect,
    RestrictedAdmin,
}

impl NativeService {
    fn spn(self, host: &str) -> String {
        let class = match self {
            Self::VmConnect => "Microsoft Virtual Console Service",
            Self::RestrictedAdmin => "TERMSRV",
        };
        format!("{class}/{host}")
    }
}

#[derive(Clone, Copy, Debug)]
struct CredsspTsRequestHint(Option<usize>);

impl PduHint for CredsspTsRequestHint {
    fn find_size(&self, bytes: &[u8]) -> ironrdp_core::DecodeResult<Option<(bool, usize)>> {
        match TsRequest::read_length(bytes) {
            Ok(length) if self.0.is_none_or(|maximum| length <= maximum) => Ok(Some((true, length))),
            Ok(_) => Err(ironrdp_core::other_err!(
                "native Restricted Admin CredSSP frame",
                source: std::io::Error::other("TSRequest exceeds the size limit"),
            )),
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
            Err(error) => Err(ironrdp_core::other_err!("CredsspTsRequestHint", source: error)),
        }
    }
}

pub(super) async fn perform<S>(
    framed: &mut Framed<S>,
    server_name: ServerName,
    server_public_key: &[u8],
    service: NativeService,
) -> ConnectorResult<()>
where
    S: FramedRead + FramedWrite,
{
    let mut sequence = NativeCredssp::new(server_name, server_public_key, service)?;
    let restricted_admin = matches!(service, NativeService::RestrictedAdmin);
    let hint = CredsspTsRequestHint(restricted_admin.then_some(128 * 1024));
    let mut incoming = None;
    let mut rounds = 0;

    loop {
        if restricted_admin {
            rounds += 1;
            if rounds > 32 {
                return Err(general_err!("native Restricted Admin CredSSP exceeded the exchange limit"));
            }
        }
        let outgoing = sequence.process(incoming.take())?;
        let mut encoded = Vec::with_capacity(usize::from(
            outgoing
                .buffer_len()
                .map_err(|error| custom_err!("native CredSSP request length", error))?,
        ));
        outgoing
            .encode_ts_request(&mut encoded)
            .map_err(|error| custom_err!("encode native CredSSP request", error))?;
        trace!(length = encoded.len(), "Send native CredSSP request");
        framed
            .write_all(&encoded)
            .await
            .map_err(|error| custom_err!("write native CredSSP request", error))?;

        if sequence.is_finished() {
            return Ok(());
        }

        let response = framed
            .read_by_hint(&hint)
            .await
            .map_err(|error| custom_err!("read native CredSSP response", error))?;
        trace!(length = response.len(), "Received native CredSSP response");
        incoming = Some(
            TsRequest::from_buffer(&response).map_err(|error| custom_err!("decode native CredSSP response", error))?,
        );
    }
}

#[derive(Debug)]
enum State {
    NegoToken,
    PubKeyAuth,
    Finished,
}

struct NativeCredssp {
    state: State,
    security: NativeSecurityContext,
    public_key: Vec<u8>,
    nonce: [u8; NONCE_SIZE],
    peer_version: Option<u32>,
}

impl NativeCredssp {
    fn new(server_name: ServerName, public_key: &[u8], service: NativeService) -> ConnectorResult<Self> {
        let mut nonce = [0u8; NONCE_SIZE];
        // SAFETY: `nonce` is a writable byte slice and the system-preferred RNG needs no algorithm handle.
        unsafe { BCryptGenRandom(None, &mut nonce, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }
            .ok()
            .map_err(|error| custom_err!("generate native CredSSP nonce", error))?;

        let target_name = service.spn(server_name.as_str());
        Ok(Self {
            state: State::NegoToken,
            security: NativeSecurityContext::new(&target_name, service)?,
            public_key: public_key.to_vec(),
            nonce,
            peer_version: None,
        })
    }

    fn is_finished(&self) -> bool {
        matches!(self.state, State::Finished)
    }

    fn process(&mut self, incoming: Option<TsRequest>) -> ConnectorResult<TsRequest> {
        match self.state {
            State::NegoToken => self.process_nego_token(incoming),
            State::PubKeyAuth => self.process_pub_key_auth(incoming),
            State::Finished => Err(general_err!("native CredSSP sequence is already finished")),
        }
    }

    fn process_nego_token(&mut self, incoming: Option<TsRequest>) -> ConnectorResult<TsRequest> {
        let input_token = if let Some(request) = incoming {
            request
                .check_error()
                .map_err(|error| custom_err!("native CredSSP server status", error))?;
            self.observe_peer_version(request.version)?;
            request.nego_tokens.unwrap_or_default()
        } else {
            Vec::new()
        };

        let step = self.security.initialize(&input_token)?;
        let mut request = TsRequest {
            version: TS_REQUEST_VERSION,
            nego_tokens: (!step.token.is_empty()).then_some(step.token),
            auth_info: None,
            pub_key_auth: None,
            error_code: None,
            client_nonce: None,
        };

        if step.complete {
            let peer_version = self
                .peer_version
                .ok_or_else(|| general_err!("native CredSSP completed before receiving the server version"))?;
            if peer_version < 5 {
                return Err(general_err!(
                    "native current-user CredSSP requires server version 5 or later"
                ));
            }
            let binding = binding_hash(CLIENT_SERVER_HASH_MAGIC, &self.nonce, &self.public_key);
            request.pub_key_auth = Some(self.security.encrypt(&binding, 0)?);
            if peer_version >= 5 {
                request.client_nonce = Some(self.nonce);
            }
            self.state = State::PubKeyAuth;
            debug!("Native CredSSP completed the Negotiate stage");
        }

        Ok(request)
    }

    fn process_pub_key_auth(&mut self, incoming: Option<TsRequest>) -> ConnectorResult<TsRequest> {
        let request = incoming.ok_or_else(|| general_err!("native CredSSP expected the server public-key binding"))?;
        request
            .check_error()
            .map_err(|error| custom_err!("native CredSSP server status", error))?;
        self.observe_peer_version(request.version)?;
        let encrypted_binding = request
            .pub_key_auth
            .ok_or_else(|| general_err!("native CredSSP server omitted its public-key binding"))?;
        let binding = self.security.decrypt(&encrypted_binding, 0)?;
        let expected = binding_hash(SERVER_CLIENT_HASH_MAGIC, &self.nonce, &self.public_key);
        if !binding_matches(&binding, &expected) {
            return Err(general_err!("native CredSSP server public-key binding mismatch"));
        }

        let credentials = CredentialsBuffers::AuthIdentity(AuthIdentityBuffers::default());
        let credentials = write_ts_credentials(&credentials, CredSspMode::CredentialLess)
            .map_err(|error| custom_err!("encode credential-less native CredSSP credentials", error))?;
        let auth_info = self.security.encrypt(&credentials, 1)?;
        self.state = State::Finished;
        debug!("Native CredSSP authenticated with current Windows credentials");

        Ok(TsRequest {
            version: TS_REQUEST_VERSION,
            nego_tokens: None,
            auth_info: Some(auth_info),
            pub_key_auth: None,
            error_code: None,
            client_nonce: (request.version >= 5).then_some(self.nonce),
        })
    }

    fn observe_peer_version(&mut self, version: u32) -> ConnectorResult<()> {
        match self.peer_version {
            Some(peer_version) if peer_version != version => {
                Err(general_err!("native CredSSP server changed protocol version"))
            }
            Some(_) => Ok(()),
            None => {
                self.peer_version = Some(version);
                Ok(())
            }
        }
    }
}

struct NativeSecurityContext {
    credentials: SecHandle,
    context: Option<SecHandle>,
    target_name: Vec<u16>,
    sizes: Option<SecPkgContext_Sizes>,
    security_trailer_length: Option<usize>,
    restricted_admin: bool,
    kerberos_wrap: bool,
}

struct InitializeStep {
    token: Vec<u8>,
    complete: bool,
}

impl NativeSecurityContext {
    fn new(target_name: &str, service: NativeService) -> ConnectorResult<Self> {
        let mut credentials = SecHandle::default();
        // SAFETY: null principal/auth data request the current process token; the output handle is writable.
        unsafe {
            AcquireCredentialsHandleW(
                PCWSTR::null(),
                w!("Negotiate"),
                SECPKG_CRED_OUTBOUND,
                None,
                None,
                None,
                None,
                &mut credentials,
                None,
            )
        }
        .map_err(|error| custom_err!("acquire current Windows credentials", error))?;

        Ok(Self {
            credentials,
            context: None,
            target_name: target_name.encode_utf16().chain(core::iter::once(0)).collect(),
            sizes: None,
            security_trailer_length: None,
            restricted_admin: matches!(service, NativeService::RestrictedAdmin),
            kerberos_wrap: false,
        })
    }

    fn initialize(&mut self, input_token: &[u8]) -> ConnectorResult<InitializeStep> {
        let has_context = self.context.is_some();
        let mut input = input_token.to_vec();
        let mut input_buffers = [
            SecBuffer {
                cbBuffer: u32::try_from(input.len())
                    .map_err(|_| general_err!("native Negotiate input token is too large"))?,
                BufferType: SECBUFFER_TOKEN,
                pvBuffer: input.as_mut_ptr().cast(),
            },
            SecBuffer {
                cbBuffer: 0,
                BufferType: SECBUFFER_EMPTY,
                pvBuffer: core::ptr::null_mut(),
            },
        ];
        let input_desc = SecBufferDesc {
            ulVersion: SECBUFFER_VERSION,
            cBuffers: u32::try_from(input_buffers.len()).expect("fixed buffer count fits"),
            pBuffers: input_buffers.as_mut_ptr(),
        };

        let mut output = vec![0u8; MAX_NEGOTIATE_TOKEN_SIZE];
        let mut output_buffer = SecBuffer {
            cbBuffer: u32::try_from(output.len()).expect("fixed token buffer fits"),
            BufferType: SECBUFFER_TOKEN,
            pvBuffer: output.as_mut_ptr().cast(),
        };
        let mut output_desc = SecBufferDesc {
            ulVersion: SECBUFFER_VERSION,
            cBuffers: 1,
            pBuffers: &mut output_buffer,
        };
        let mut context_attributes = 0u32;
        let mut new_context = self.context.unwrap_or_default();
        let context_requirements: ISC_REQ_FLAGS =
            ISC_REQ_MUTUAL_AUTH | ISC_REQ_USE_SESSION_KEY | ISC_REQ_INTEGRITY | ISC_REQ_CONFIDENTIALITY;

        // SAFETY: all descriptors point to live buffers for this call and both SSPI handles are valid.
        let status = unsafe {
            InitializeSecurityContextW(
                Some(&self.credentials),
                self.context.as_ref().map(core::ptr::from_ref),
                Some(self.target_name.as_ptr()),
                context_requirements,
                0,
                SECURITY_NATIVE_DREP,
                has_context.then_some(&input_desc),
                0,
                Some(&mut new_context),
                Some(&mut output_desc),
                &mut context_attributes,
                None,
            )
        };
        remember_initialized_context(&mut self.context, status, new_context);

        let (complete, continue_needed) = match status {
            SEC_E_OK => (true, false),
            SEC_I_CONTINUE_NEEDED => (false, true),
            SEC_I_COMPLETE_NEEDED => {
                self.complete_auth_token(&output_desc)?;
                (true, false)
            }
            SEC_I_COMPLETE_AND_CONTINUE => {
                self.complete_auth_token(&output_desc)?;
                (false, true)
            }
            error => {
                return Err(custom_err!(
                    "initialize current Windows security context",
                    windows::core::Error::from_hresult(error)
                ));
            }
        };

        let output_length = usize::try_from(output_buffer.cbBuffer)
            .map_err(|_| general_err!("native Negotiate output token length does not fit usize"))?;
        if output_length > output.len() {
            return Err(general_err!("native Negotiate returned an oversized output token"));
        }
        output.truncate(output_length);
        if complete {
            let required_attributes = ISC_RET_INTEGRITY | ISC_RET_CONFIDENTIALITY;
            if context_attributes & required_attributes != required_attributes {
                return Err(general_err!(
                    "native Windows security context lacks integrity or confidentiality"
                ));
            }
            self.query_sizes()?;
            self.kerberos_wrap = self.negotiated_kerberos()?;
        }
        trace!(continue_needed, output_length, "Advanced native Negotiate context");
        Ok(InitializeStep {
            token: output,
            complete,
        })
    }

    fn complete_auth_token(&self, output: &SecBufferDesc) -> ConnectorResult<()> {
        let context = self
            .context
            .as_ref()
            .ok_or_else(|| general_err!("native Negotiate context is missing"))?;
        // SAFETY: the context and output descriptor are valid for the current SSPI exchange.
        unsafe { CompleteAuthToken(context, output) }
            .map_err(|error| custom_err!("complete current Windows authentication token", error))
    }

    fn query_sizes(&mut self) -> ConnectorResult<()> {
        let context = self
            .context
            .as_ref()
            .ok_or_else(|| general_err!("native Negotiate context is missing"))?;
        let mut sizes = SecPkgContext_Sizes::default();
        // SAFETY: `sizes` is the correct output structure for SECPKG_ATTR_SIZES.
        unsafe { QueryContextAttributesW(context, SECPKG_ATTR_SIZES, core::ptr::addr_of_mut!(sizes).cast()) }
            .map_err(|error| custom_err!("query current Windows security context sizes", error))?;
        self.sizes = Some(sizes);
        Ok(())
    }

    fn negotiated_kerberos(&self) -> ConnectorResult<bool> {
        let context = self.context.as_ref().ok_or_else(|| general_err!("native Negotiate context is missing"))?;
        let mut info = SecPkgContext_NegotiationInfoW::default();
        // SAFETY: the output structure matches the requested context attribute.
        unsafe {
            QueryContextAttributesW(
                context, SECPKG_ATTR_NEGOTIATION_INFO, core::ptr::addr_of_mut!(info).cast(),
            )
        }.map_err(|error| custom_err!("query native Negotiate mechanism", error))?;
        if info.PackageInfo.is_null() {
            return Err(general_err!("native Negotiate returned no mechanism"));
        }
        // SAFETY: the successful query returns an SSPI allocation with a terminated package name.
        let name = unsafe { PCWSTR((*info.PackageInfo).Name).to_string() };
        // SAFETY: the successful SSPI query transfers ownership of the package information.
        unsafe { FreeContextBuffer(info.PackageInfo.cast()) }
            .map_err(|error| custom_err!("release native Negotiate mechanism information", error))?;
        classify_restricted_admin_mechanism(&name
            .map_err(|error| custom_err!("read native Negotiate mechanism name", error))?)
    }

    fn encrypt(&mut self, plaintext: &[u8], sequence: u32) -> ConnectorResult<Vec<u8>> {
        let context = self
            .context
            .as_ref()
            .ok_or_else(|| general_err!("native Negotiate context is missing"))?;
        let sizes = self
            .sizes
            .as_ref()
            .ok_or_else(|| general_err!("native Negotiate context sizes are missing"))?;
        let mut token = vec![
            0u8;
            usize::try_from(sizes.cbSecurityTrailer)
                .map_err(|_| general_err!("native security trailer size does not fit usize"))?
        ];
        let mut data = plaintext.to_vec();
        // Kerberos GSS wrapping includes a separate padding buffer. VMConnect and NTLM
        // retain the original token/data layout.
        let mut padding = vec![0; if self.kerberos_wrap {
            usize::try_from(sizes.cbBlockSize)
                .map_err(|_| general_err!("native Kerberos padding size does not fit usize"))?
        } else {
            0
        }];
        let mut buffers = [
            SecBuffer {
                cbBuffer: u32::try_from(token.len())
                    .map_err(|_| general_err!("native security trailer is too large"))?,
                BufferType: SECBUFFER_TOKEN,
                pvBuffer: token.as_mut_ptr().cast(),
            },
            SecBuffer {
                cbBuffer: u32::try_from(data.len())
                    .map_err(|_| general_err!("native CredSSP plaintext is too large"))?,
                BufferType: SECBUFFER_DATA,
                pvBuffer: data.as_mut_ptr().cast(),
            },
            SecBuffer {
                cbBuffer: u32::try_from(padding.len())
                    .map_err(|_| general_err!("native Kerberos padding is too large"))?,
                BufferType: SECBUFFER_PADDING,
                pvBuffer: padding.as_mut_ptr().cast(),
            },
        ];
        let desc = SecBufferDesc {
            ulVersion: SECBUFFER_VERSION,
            cBuffers: if self.kerberos_wrap { 3 } else { 2 },
            pBuffers: buffers.as_mut_ptr(),
        };
        // SAFETY: context and mutable buffers are valid for the duration of the call.
        let status = unsafe { EncryptMessage(context, 0, &desc, if self.kerberos_wrap { 0 } else { sequence }) };
        status
            .ok()
            .map_err(|error| custom_err!("encrypt native CredSSP message", error))?;

        let token_length = usize::try_from(buffers[0].cbBuffer)
            .map_err(|_| general_err!("native security trailer length does not fit usize"))?;
        if token_length > token.len() {
            return Err(general_err!("native Negotiate returned an oversized security trailer"));
        }
        token.truncate(token_length);
        self.security_trailer_length = Some(token_length);

        data.truncate(
            usize::try_from(buffers[1].cbBuffer)
                .map_err(|_| general_err!("native encrypted data length does not fit usize"))?,
        );
        token.extend_from_slice(&data);
        if self.kerberos_wrap {
            let length = usize::try_from(buffers[2].cbBuffer)
                .map_err(|_| general_err!("native Kerberos padding length does not fit usize"))?;
            token.extend_from_slice(padding.get(..length)
                .ok_or_else(|| general_err!("native Kerberos returned oversized padding"))?);
        }
        Ok(token)
    }

    fn decrypt(&self, ciphertext: &[u8], sequence: u32) -> ConnectorResult<Vec<u8>> {
        let context = self
            .context
            .as_ref()
            .ok_or_else(|| general_err!("native Negotiate context is missing"))?;
        if self.kerberos_wrap {
            return decrypt_kerberos(context, ciphertext);
        }
        let trailer_length = self
            .security_trailer_length
            .ok_or_else(|| general_err!("native Negotiate security trailer length is missing"))?;
        if ciphertext.len() < trailer_length {
            return Err(general_err!("native CredSSP ciphertext is truncated"));
        }

        let mut ciphertext = ciphertext.to_vec();
        let (token, data) = ciphertext.split_at_mut(trailer_length);
        let mut buffers = [
            SecBuffer {
                cbBuffer: u32::try_from(data.len())
                    .map_err(|_| general_err!("native CredSSP ciphertext is too large"))?,
                BufferType: SECBUFFER_DATA,
                pvBuffer: data.as_mut_ptr().cast(),
            },
            SecBuffer {
                cbBuffer: u32::try_from(token.len())
                    .map_err(|_| general_err!("native security trailer is too large"))?,
                BufferType: SECBUFFER_TOKEN,
                pvBuffer: token.as_mut_ptr().cast(),
            },
        ];
        let desc = SecBufferDesc {
            ulVersion: SECBUFFER_VERSION,
            cBuffers: u32::try_from(buffers.len()).expect("fixed buffer count fits"),
            pBuffers: buffers.as_mut_ptr(),
        };
        // SAFETY: context and mutable buffers are valid for the duration of the call.
        let mut qop = 0;
        let status = unsafe {
            DecryptMessage(context, &desc, sequence, self.restricted_admin.then_some(&raw mut qop))
        };
        status
            .ok()
            .map_err(|error| custom_err!("decrypt native CredSSP message", error))?;
        if self.restricted_admin && qop != 0 {
            return Err(general_err!("native Restricted Admin server binding is not confidential"));
        }

        let data_length = usize::try_from(buffers[0].cbBuffer)
            .map_err(|_| general_err!("native decrypted data length does not fit usize"))?;
        if data_length > data.len() {
            return Err(general_err!("native Negotiate returned oversized decrypted data"));
        }
        Ok(data[..data_length].to_vec())
    }
}

fn classify_restricted_admin_mechanism(name: &str) -> ConnectorResult<bool> {
    if name.eq_ignore_ascii_case("Kerberos") {
        Ok(true)
    } else if name.eq_ignore_ascii_case("NTLM") {
        Ok(false)
    } else {
        Err(general_err!("native CredSSP negotiated an unsupported mechanism"))
    }
}

// Use the SSPI GSS_Unwrap input layout for Kerberos. The returned DATA pointer is
// only accepted if it refers back into the caller-owned STREAM allocation.
fn decrypt_kerberos(context: &SecHandle, ciphertext: &[u8]) -> ConnectorResult<Vec<u8>> {
    let mut stream = ciphertext.to_vec();
    let mut buffers = [
        SecBuffer {
            cbBuffer: u32::try_from(stream.len())
                .map_err(|_| general_err!("native Kerberos message is too large"))?,
            BufferType: SECBUFFER_STREAM,
            pvBuffer: stream.as_mut_ptr().cast(),
        },
        SecBuffer {
            cbBuffer: 0,
            BufferType: SECBUFFER_DATA,
            pvBuffer: core::ptr::null_mut(),
        },
    ];
    let desc = SecBufferDesc {
        ulVersion: SECBUFFER_VERSION,
        cBuffers: 2,
        pBuffers: buffers.as_mut_ptr(),
    };
    let mut qop = 0;
    // SAFETY: both buffers and the established SSPI context remain live for the call.
    unsafe { DecryptMessage(context, &desc, 0, Some(&mut qop)) }
        .ok()
        .map_err(|error| custom_err!("decrypt native Kerberos CredSSP message", error))?;
    if qop != 0 || buffers[1].BufferType != SECBUFFER_DATA {
        return Err(general_err!("native Restricted Admin server binding is not confidential"));
    }
    let start = buffers[1].pvBuffer.addr().checked_sub(stream.as_ptr().addr())
        .ok_or_else(|| general_err!("native Kerberos returned unrelated plaintext"))?;
    let length = usize::try_from(buffers[1].cbBuffer)
        .map_err(|_| general_err!("native Kerberos plaintext length does not fit usize"))?;
    let end = start.checked_add(length).ok_or_else(|| general_err!("native Kerberos plaintext length overflow"))?;
    stream.get(start..end).map(<[u8]>::to_vec)
        .ok_or_else(|| general_err!("native Kerberos returned unrelated plaintext"))
}

#[cfg(test)]
#[test]
fn restricted_admin_native_service_and_mechanism_are_explicit() {
    assert_eq!(NativeService::VmConnect.spn("fixture"), "Microsoft Virtual Console Service/fixture");
    assert_eq!(NativeService::RestrictedAdmin.spn("rdp.example.invalid"), "TERMSRV/rdp.example.invalid");
    assert!(classify_restricted_admin_mechanism("Kerberos").unwrap());
    assert!(!classify_restricted_admin_mechanism("NTLM").unwrap());
    assert!(classify_restricted_admin_mechanism("unknown").is_err());
}

fn remember_initialized_context(context: &mut Option<SecHandle>, status: HRESULT, new_context: SecHandle) {
    if matches!(status, SEC_E_OK | SEC_I_CONTINUE_NEEDED | SEC_I_COMPLETE_NEEDED | SEC_I_COMPLETE_AND_CONTINUE) {
        *context = Some(new_context);
    }
}

fn binding_matches(binding: &[u8], expected: &[u8]) -> bool {
    bool::from(binding.ct_eq(expected))
}

#[cfg(test)]
#[test]
fn only_successful_or_continuing_sspi_steps_record_a_context() {
    use windows::Win32::Foundation::{SEC_E_INVALID_TOKEN, SEC_E_LOGON_DENIED};

    let mut context = None;
    for failure in [SEC_E_INVALID_TOKEN, SEC_E_LOGON_DENIED] {
        remember_initialized_context(&mut context, failure, SecHandle::default());
        assert!(context.is_none(), "there is no context for Drop to delete on failure");
    }

    for success in [SEC_I_CONTINUE_NEEDED, SEC_I_COMPLETE_NEEDED, SEC_I_COMPLETE_AND_CONTINUE, SEC_E_OK] {
        let acquired = SecHandle { dwLower: 1, dwUpper: 2 };
        remember_initialized_context(&mut context, success, acquired);
        remember_initialized_context(&mut context, SEC_E_INVALID_TOKEN, SecHandle::default());
        let retained = context.take().unwrap();
        assert_eq!((retained.dwLower, retained.dwUpper), (1, 2));
    }
}

#[cfg(test)]
#[test]
fn public_key_binding_compares_all_digest_bytes() {
    let expected = binding_hash(SERVER_CLIENT_HASH_MAGIC, &[7; NONCE_SIZE], b"fixture public key");
    assert!(binding_matches(&expected, &expected));
    for index in 0..expected.len() {
        let mut different = expected.clone();
        different[index] ^= 1;
        assert!(!binding_matches(&different, &expected));
    }
    assert!(!binding_matches(&expected[1..], &expected));
}

impl Drop for NativeSecurityContext {
    fn drop(&mut self) {
        if let Some(context) = self.context.as_ref() {
            // SAFETY: this object owns the initialized context handle.
            let _ = unsafe { DeleteSecurityContext(context) };
        }
        // SAFETY: this object owns the acquired credential handle.
        let _ = unsafe { FreeCredentialsHandle(&self.credentials) };
    }
}

pub(super) fn binding_hash(magic: &[u8], nonce: &[u8; NONCE_SIZE], public_key: &[u8]) -> Vec<u8> {
    let mut hasher = Sha256::new();
    hasher.update(magic);
    hasher.update(nonce);
    hasher.update(public_key);
    hasher.finalize().to_vec()
}
