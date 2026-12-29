use anyhow::{anyhow, bail, Result};
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256, Sha384, Sha512};
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use x509_cert::der::asn1::{ObjectIdentifier, SequenceRef, UintRef};
use x509_cert::der::{Decode, Reader, SliceReader};
use x509_cert::Certificate;
use zeroize::Zeroizing;

#[cfg(any(windows, test))]
use std::ffi::{c_int, c_void};
#[cfg(windows)]
use std::ffi::CString;
#[cfg(windows)]
use std::ptr;
#[cfg(windows)]
use std::sync::{Condvar, Mutex};
#[cfg(windows)]
use std::time::Duration;

const PIV_AID: &[u8] = &[
    0xA0, 0x00, 0x00, 0x03, 0x08, 0x00, 0x00, 0x10, 0x00, 0x01, 0x00,
];
const MAX_CERT_BYTES: usize = 64 * 1024;
const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const MAX_GET_RESPONSE_ROUNDS: usize = 64;
const MAX_APDU_CHUNK: usize = 255;
const MAX_PIN_ATTEMPTS: usize = 2;

const PIV_ALG_RSA_2048: u8 = 0x07;
const PIV_ALG_RSA_3072: u8 = 0x05;
const PIV_ALG_RSA_4096: u8 = 0x16;
const PIV_ALG_ECDSA_P256: u8 = 0x11;
const PIV_ALG_ECDSA_P384: u8 = 0x14;
const PIV_ALG_ED25519: u8 = 0xE0;

const OID_RSA_ENCRYPTION: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.1");
const OID_EC_PUBLIC_KEY: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.2.1");
const OID_PRIME256V1: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.3.1.7");
const OID_SECP384R1: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.132.0.34");
const OID_ED25519: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.101.112");

const DIGEST_INFO_SHA256: &[u8] = &[
    0x30, 0x31, 0x30, 0x0D, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01,
    0x05, 0x00, 0x04, 0x20,
];
const DIGEST_INFO_SHA512: &[u8] = &[
    0x30, 0x51, 0x30, 0x0D, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x03,
    0x05, 0x00, 0x04, 0x40,
];

#[cfg(any(windows, test))]
const LIBSSH2_ERROR_ALLOC: c_int = -6;
#[cfg(any(windows, test))]
const LIBSSH2_ERROR_METHOD_NONE: c_int = -17;
#[cfg(any(windows, test))]
const LIBSSH2_ERROR_AUTHENTICATION_FAILED: c_int = -18;
#[cfg(any(windows, test))]
const LIBSSH2_ERROR_PUBLICKEY_UNVERIFIED: c_int = -19;
#[cfg(any(windows, test))]
const LIBSSH2_ERROR_CALLBACK_FAIL: c_int = -31;
#[cfg(any(windows, test))]
const LIBSSH2_ERROR_ALGO_UNSUPPORTED: c_int = -51;

#[cfg(any(windows, test))]
extern "C" {
    fn malloc(size: usize) -> *mut u8;
    
}

#[cfg(windows)]
type Libssh2SignCallback = unsafe extern "C" fn(
    session: *mut c_void,
    sig: *mut *mut u8,
    sig_len: *mut usize,
    data: *const u8,
    data_len: usize,
    abstract_ptr: *mut *mut c_void,
) -> c_int;

#[cfg(windows)]
extern "C" {
    fn libssh2_userauth_publickey(
        session: *mut c_void,
        username: *const std::ffi::c_char,
        pubkeydata: *const u8,
        pubkeydata_len: usize,
        sign_callback: Libssh2SignCallback,
        abstract_ptr: *mut *mut c_void,
    ) -> c_int;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum PivSlot {
    #[default]
    Auto,
    Slot9a,
    Slot9c,
    Slot9d,
    Slot9e,
}

impl PivSlot {
    pub const ALL: [Self; 5] = [
        Self::Auto,
        Self::Slot9a,
        Self::Slot9c,
        Self::Slot9d,
        Self::Slot9e,
    ];

    pub fn is_auto(&self) -> bool {
        matches!(self, Self::Auto)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => crate::i18n::text("msg.090e190c93e67eb0"),
            Self::Slot9a => crate::i18n::text("msg.590308559d2577b8"),
            Self::Slot9c => crate::i18n::text("msg.fc54ad1dacfe719f"),
            Self::Slot9d => crate::i18n::text("msg.f0fabeb2579ece7d"),
            Self::Slot9e => crate::i18n::text("msg.451b42db654420ee"),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn short_code(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Slot9a => "9A",
            Self::Slot9c => "9C",
            Self::Slot9d => "9D",
            Self::Slot9e => "9E",
        }
    }

    #[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
    fn candidate_slots(self) -> &'static [u8] {
        match self {
            Self::Auto => &[0x9A, 0x9C, 0x9D, 0x9E],
            Self::Slot9a => &[0x9A],
            Self::Slot9c => &[0x9C],
            Self::Slot9d => &[0x9D],
            Self::Slot9e => &[0x9E],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SignInOutcome {
    Authenticated,
    PartialSuccess,
    Fallback,
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PivKeyKind {
    Rsa { modulus_bytes: usize, piv_alg: u8 },
    EcdsaP256,
    EcdsaP384,
    Ed25519,
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
impl PivKeyKind {
    fn piv_alg(self) -> u8 {
        match self {
            Self::Rsa { piv_alg, .. } => piv_alg,
            Self::EcdsaP256 => PIV_ALG_ECDSA_P256,
            Self::EcdsaP384 => PIV_ALG_ECDSA_P384,
            Self::Ed25519 => PIV_ALG_ED25519,
        }
    }
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
struct PivPublicKey {
    kind: PivKeyKind,
    ssh_blob: Vec<u8>,
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
enum SignCallbackError {
    AlgoUnsupported,
    Failed(anyhow::Error),
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
trait CardTransport {
    fn transmit(&mut self, apdu: &[u8]) -> Result<Vec<u8>>;

    fn pause_transaction_for_prompt(&mut self) -> Result<()> {
        Ok(())
    }

    fn resume_transaction_after_prompt(&mut self) -> Result<bool> {
        Ok(false)
    }
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
struct TouchGuard<'a, 'b> {
    on_touch: &'a mut (dyn FnMut(Option<u8>) + 'b),
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
impl<'a, 'b> TouchGuard<'a, 'b> {
    fn new(on_touch: &'a mut (dyn FnMut(Option<u8>) + 'b), slot: u8) -> Self {
        on_touch(Some(slot));
        Self { on_touch }
    }
}

impl Drop for TouchGuard<'_, '_> {
    fn drop(&mut self) {
        (self.on_touch)(None);
    }
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
struct PivCard<T: CardTransport> {
    transport: T,
    pin_verified: bool,
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
impl<T: CardTransport> PivCard<T> {
    fn new(transport: T) -> Self {
        Self {
            transport,
            pin_verified: false,
        }
    }

    fn transmit_apdu(
        &mut self,
        cla: u8,
        ins: u8,
        p1: u8,
        p2: u8,
        data: &[u8],
        expect_response: bool,
    ) -> Result<(Vec<u8>, u16)> {
        let mut final_apdu = Zeroizing::new(Vec::new());
        if data.is_empty() {
            final_apdu.extend_from_slice(&[cla & !0x10, ins, p1, p2]);
            if expect_response {
                final_apdu.push(0x00);
            }
        } else if data.len() <= MAX_APDU_CHUNK {
            final_apdu.reserve(5 + data.len() + usize::from(expect_response));
            final_apdu.extend_from_slice(&[cla & !0x10, ins, p1, p2, data.len() as u8]);
            final_apdu.extend_from_slice(data);
            if expect_response {
                final_apdu.push(0x00);
            }
        } else {
            let chunks: Vec<&[u8]> = data.chunks(MAX_APDU_CHUNK).collect();
            for chunk in &chunks[..chunks.len() - 1] {
                let mut part = Zeroizing::new(Vec::with_capacity(5 + chunk.len()));
                part.extend_from_slice(&[cla | 0x10, ins, p1, p2, chunk.len() as u8]);
                part.extend_from_slice(chunk);
                let resp = self.transport.transmit(&part)?;
                if resp.len() < 2 {
                    bail!("short APDU response");
                }
                let sw = u16::from_be_bytes([resp[resp.len() - 2], resp[resp.len() - 1]]);
                if sw != 0x9000 {
                    return Ok((resp[..resp.len() - 2].to_vec(), sw));
                }
            }
            let last = *chunks
                .last()
                .ok_or_else(|| anyhow!("empty APDU chunk list"))?;
            final_apdu.reserve(5 + last.len() + usize::from(expect_response));
            final_apdu.extend_from_slice(&[cla & !0x10, ins, p1, p2, last.len() as u8]);
            final_apdu.extend_from_slice(last);
            if expect_response {
                final_apdu.push(0x00);
            }
        }

        let mut resp = self.transport.transmit(&final_apdu)?;
        if resp.len() < 2 {
            bail!("short APDU response");
        }
        let mut sw1 = resp[resp.len() - 2];
        let mut sw2 = resp[resp.len() - 1];

        if sw1 == 0x6C && expect_response {
            if let Some(le) = final_apdu.last_mut() {
                *le = sw2;
            }
            resp = self.transport.transmit(&final_apdu)?;
            if resp.len() < 2 {
                bail!("short APDU response");
            }
            sw1 = resp[resp.len() - 2];
            sw2 = resp[resp.len() - 1];
        }

        let initial_body = &resp[..resp.len() - 2];
        if initial_body.len() > MAX_RESPONSE_BYTES {
            bail!("APDU response exceeds maximum allowed size");
        }
        let mut out = Vec::with_capacity(initial_body.len());
        out.extend_from_slice(initial_body);

        let mut rounds = 0usize;
        while sw1 == 0x61 {
            rounds += 1;
            if rounds > MAX_GET_RESPONSE_ROUNDS {
                bail!("APDU GET RESPONSE continuation limit exceeded");
            }
            let get_resp = [0x00, 0xC0, 0x00, 0x00, sw2];
            let next = self.transport.transmit(&get_resp)?;
            if next.len() < 2 {
                bail!("short GET RESPONSE APDU");
            }
            let chunk = &next[..next.len() - 2];
            if out.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
                bail!("APDU response exceeds maximum allowed size");
            }
            out.extend_from_slice(chunk);
            sw1 = next[next.len() - 2];
            sw2 = next[next.len() - 1];
        }

        Ok((out, u16::from_be_bytes([sw1, sw2])))
    }

    fn select_piv(&mut self) -> Result<bool> {
        let (_, sw) = self.transmit_apdu(0x00, 0xA4, 0x04, 0x00, PIV_AID, true)?;
        Ok(sw == 0x9000)
    }

    fn read_slot_key(&mut self, slot: u8) -> Result<Option<PivPublicKey>> {
        let Some(object_id) = cert_object_id(slot) else {
            return Ok(None);
        };
        let req = [0x5C, 0x03, object_id[0], object_id[1], object_id[2]];
        let (body, sw) = self.transmit_apdu(0x00, 0xCB, 0x3F, 0xFF, &req, true)?;
        if matches!(sw, 0x6A82 | 0x6A88) {
            return Ok(None);
        }
        if sw != 0x9000 {
            bail!("GET DATA failed with 0x{sw:04X}");
        }
        let der = extract_piv_cert_der(&body)?;
        let key = parse_certificate_key(&der)?;
        Ok(Some(key))
    }

    fn verify_pin_with_prompt(
        &mut self,
        slot: u8,
        stop: &AtomicBool,
        ask_pin: &mut dyn FnMut(u8, Option<u8>) -> Result<Option<Zeroizing<String>>>,
    ) -> Result<()> {
        let mut remaining_hint: Option<u8> = None;
        for attempt in 0..MAX_PIN_ATTEMPTS {
            if stop.load(Ordering::Relaxed) {
                bail!(crate::i18n::text("msg.efdfb28539c04e04"));
            }
            self.transport.pause_transaction_for_prompt()?;
            let prompt_res = ask_pin(slot, remaining_hint);
            let pin = match prompt_res {
                Ok(Some(pin)) => pin,
                Ok(None) => bail!(crate::i18n::text("msg.8f7e1b76b9afbe31")),
                Err(err) => return Err(err),
            };
            if stop.load(Ordering::Relaxed) {
                bail!(crate::i18n::text("msg.efdfb28539c04e04"));
            }
            let apdu = build_pin_verify_apdu(&pin)?;
            drop(pin);
            if self.transport.resume_transaction_after_prompt()? {
                self.pin_verified = false;
                if !self.select_piv()? {
                    bail!(crate::tr_format!(
                        "msg.1d59fafe85f45315",
                        code = "piv-reselect"
                    ));
                }
            }
            let resp = self.transport.transmit(&apdu)?;
            drop(apdu);
            if resp.len() < 2 {
                bail!(crate::tr_format!(
                    "msg.ce0ae424d341eb30",
                    code = "short-response"
                ));
            }
            let sw = u16::from_be_bytes([resp[resp.len() - 2], resp[resp.len() - 1]]);
            if sw == 0x9000 {
                self.pin_verified = true;
                return Ok(());
            }
            if (0x63C0..=0x63CF).contains(&sw) {
                let remaining = (sw & 0x000F) as u8;
                if attempt + 1 < MAX_PIN_ATTEMPTS && remaining > 0 {
                    remaining_hint = Some(remaining);
                    continue;
                }
            }
            bail!(crate::tr_format!(
                "msg.ce0ae424d341eb30",
                code = format!("0x{sw:04X}")
            ));
        }
        bail!(crate::tr_format!(
            "msg.ce0ae424d341eb30",
            code = "pin-retry-limit"
        ))
    }

    fn general_authenticate(&mut self, piv_alg: u8, slot: u8, challenge: &[u8]) -> Result<(Vec<u8>, u16)> {
        let mut inner = Vec::with_capacity(challenge.len() + 8);
        push_ber_tlv(&mut inner, 0x82, &[])?;
        push_ber_tlv(&mut inner, 0x81, challenge)?;
        let mut template = Vec::with_capacity(inner.len() + 4);
        push_ber_tlv(&mut template, 0x7C, &inner)?;
        self.transmit_apdu(0x00, 0x87, piv_alg, slot, &template, true)
    }

    fn sign(
        &mut self,
        slot: u8,
        key: &PivPublicKey,
        ssh_data: &[u8],
        stop: &AtomicBool,
        ask_pin: &mut dyn FnMut(u8, Option<u8>) -> Result<Option<Zeroizing<String>>>,
        on_touch: &mut dyn FnMut(Option<u8>),
    ) -> std::result::Result<Vec<u8>, SignCallbackError> {
        if stop.load(Ordering::Relaxed) {
            return Err(SignCallbackError::Failed(anyhow!(
                crate::i18n::text("msg.efdfb28539c04e04")
            )));
        }
        let alg = parse_ssh_signing_algorithm(ssh_data).map_err(SignCallbackError::Failed)?;
        let challenge = build_sign_challenge(key.kind, alg, ssh_data)?;

        if slot != 0x9E && (!self.pin_verified || slot == 0x9C) {
            self.verify_pin_with_prompt(slot, stop, ask_pin)
                .map_err(SignCallbackError::Failed)?;
        }

        let (mut body, mut sw) = {
            let _touch_guard = TouchGuard::new(on_touch, slot);
            self.general_authenticate(key.kind.piv_alg(), slot, &challenge)
                .map_err(SignCallbackError::Failed)?
        };

        if sw == 0x6982 && !self.pin_verified {
            self.verify_pin_with_prompt(slot, stop, ask_pin)
                .map_err(SignCallbackError::Failed)?;
            let retry = {
                let _touch_guard = TouchGuard::new(on_touch, slot);
                self.general_authenticate(key.kind.piv_alg(), slot, &challenge)
                    .map_err(SignCallbackError::Failed)?
            };
            body = retry.0;
            sw = retry.1;
        }

        if sw == 0x6982 {
            return Err(SignCallbackError::Failed(anyhow!(
                crate::i18n::text("msg.cfce72abb961df6f")
            )));
        }
        if sw != 0x9000 {
            return Err(SignCallbackError::Failed(anyhow!(crate::tr_format!(
                "msg.1824243292272c44",
                code = format!("0x{sw:04X}")
            ))));
        }

        let raw_sig = extract_general_auth_signature(&body).map_err(SignCallbackError::Failed)?;
        format_ssh_signature(key.kind, raw_sig).map_err(SignCallbackError::Failed)
    }
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
fn cert_object_id(slot: u8) -> Option<[u8; 3]> {
    match slot {
        0x9A => Some([0x5F, 0xC1, 0x05]),
        0x9C => Some([0x5F, 0xC1, 0x0A]),
        0x9D => Some([0x5F, 0xC1, 0x0B]),
        0x9E => Some([0x5F, 0xC1, 0x01]),
        _ => None,
    }
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
fn build_pin_verify_apdu(pin: &str) -> Result<Zeroizing<Vec<u8>>> {
    if pin.is_empty() || pin.len() > 8 || !pin.is_ascii() {
        bail!(crate::i18n::text("msg.3201c5d218d87e0e"));
    }
    let mut padded = Zeroizing::new([0xFFu8; 8]);
    padded[..pin.len()].copy_from_slice(pin.as_bytes());
    let mut apdu = Zeroizing::new(Vec::with_capacity(13));
    apdu.extend_from_slice(&[0x00, 0x20, 0x00, 0x80, 0x08]);
    apdu.extend_from_slice(&*padded);
    Ok(apdu)
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
fn push_ber_tlv(out: &mut Vec<u8>, tag: u8, value: &[u8]) -> Result<()> {
    let len = value.len();
    out.push(tag);
    if len < 0x80 {
        out.push(len as u8);
    } else if len <= 0xFF {
        out.push(0x81);
        out.push(len as u8);
    } else if len <= 0xFFFF {
        out.push(0x82);
        out.push((len >> 8) as u8);
        out.push((len & 0xFF) as u8);
    } else {
        bail!("BER-TLV value exceeds 65535 bytes");
    }
    out.extend_from_slice(value);
    Ok(())
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
fn read_ber_tlv<'a>(data: &'a [u8], pos: &mut usize) -> Result<(u32, &'a [u8])> {
    let first = *data.get(*pos).ok_or_else(|| anyhow!("truncated BER-TLV tag"))?;
    *pos += 1;
    let mut tag = u32::from(first);
    if (first & 0x1F) == 0x1F {
        let mut extra = 0usize;
        loop {
            extra += 1;
            if extra > 3 {
                bail!("BER-TLV tag too long");
            }
            let b = *data
                .get(*pos)
                .ok_or_else(|| anyhow!("truncated multi-byte BER-TLV tag"))?;
            *pos += 1;
            tag = (tag << 8) | u32::from(b);
            if (b & 0x80) == 0 {
                break;
            }
        }
    }
    let len_byte = *data
        .get(*pos)
        .ok_or_else(|| anyhow!("truncated BER-TLV length"))?;
    *pos += 1;
    let len = if len_byte < 0x80 {
        usize::from(len_byte)
    } else if len_byte == 0x80 {
        bail!("indefinite BER-TLV length unsupported");
    } else {
        let count = usize::from(len_byte & 0x7F);
        if count == 0 || count > 3 {
            bail!("BER-TLV length octets out of range");
        }
        let len_slice = data
            .get(*pos..*pos + count)
            .ok_or_else(|| anyhow!("truncated BER-TLV length bytes"))?;
        *pos += count;
        let mut value = 0usize;
        for &b in len_slice {
            value = (value << 8) | usize::from(b);
        }
        value
    };
    let end = pos
        .checked_add(len)
        .ok_or_else(|| anyhow!("BER-TLV length overflow"))?;
    let val = data
        .get(*pos..end)
        .ok_or_else(|| anyhow!("BER-TLV value out of bounds"))?;
    *pos = end;
    Ok((tag, val))
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
fn find_ber_tlv<'a>(data: &'a [u8], target: u32) -> Result<Option<&'a [u8]>> {
    let mut pos = 0usize;
    while pos < data.len() {
        let (tag, value) = read_ber_tlv(data, &mut pos)?;
        if tag == target {
            return Ok(Some(value));
        }
    }
    Ok(None)
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
fn extract_piv_cert_der(body: &[u8]) -> Result<Vec<u8>> {
    let inner = find_ber_tlv(body, 0x53)?
        .ok_or_else(|| anyhow!("missing PIV discretionary data tag 0x53"))?;
    let cert_raw =
        find_ber_tlv(inner, 0x70)?.ok_or_else(|| anyhow!("missing PIV certificate tag 0x70"))?;
    let cert_info = find_ber_tlv(inner, 0x71)?.and_then(|v| v.first().copied()).unwrap_or(0);
    let is_gzip = (cert_info & 0x01) != 0 || cert_raw.starts_with(&[0x1F, 0x8B]);
    if is_gzip {
        let mut decoder = GzDecoder::new(cert_raw);
        let mut decompressed = Vec::new();
        decoder
            .by_ref()
            .take(MAX_CERT_BYTES as u64 + 1)
            .read_to_end(&mut decompressed)?;
        if decompressed.len() > MAX_CERT_BYTES {
            bail!("decompressed PIV certificate exceeds size limit");
        }
        Ok(decompressed)
    } else {
        if cert_raw.len() > MAX_CERT_BYTES {
            bail!("PIV certificate exceeds size limit");
        }
        Ok(cert_raw.to_vec())
    }
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
fn extract_general_auth_signature(body: &[u8]) -> Result<&[u8]> {
    let inner = find_ber_tlv(body, 0x7C)?
        .ok_or_else(|| anyhow!("missing dynamic auth template tag 0x7C"))?;
    find_ber_tlv(inner, 0x82)?.ok_or_else(|| anyhow!("missing signature response tag 0x82"))
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
fn parse_certificate_key(der: &[u8]) -> Result<PivPublicKey> {
    let cert = Certificate::from_der(der).map_err(|err| anyhow!("invalid X.509 DER: {err}"))?;
    let spki = cert.tbs_certificate().subject_public_key_info();
    if spki.subject_public_key.unused_bits() != 0 {
        bail!("non-zero unused bits in SPKI public key");
    }
    let key_bytes = spki
        .subject_public_key
        .as_bytes()
        .ok_or_else(|| anyhow!("non-octet-aligned SPKI public key"))?;

    if spki.algorithm.oid == OID_RSA_ENCRYPTION {
        if let Some(params) = spki.algorithm.parameters.as_ref() {
            if !params.is_null() {
                bail!("unexpected non-NULL RSA SPKI parameters");
            }
        }
        let seq = <&SequenceRef>::from_der(key_bytes)
            .map_err(|err| anyhow!("invalid PKCS#1 RSA SPKI: {err}"))?;
        let mut reader = SliceReader::new(seq.as_bytes())
            .map_err(|err| anyhow!("invalid PKCS#1 RSA reader: {err}"))?;
        let n = UintRef::decode(&mut reader).map_err(|err| anyhow!("invalid RSA modulus: {err}"))?;
        let e = UintRef::decode(&mut reader).map_err(|err| anyhow!("invalid RSA exponent: {err}"))?;
        reader
            .finish()
            .map_err(|err| anyhow!("trailing data in RSA SPKI: {err}"))?;
        let n_bytes = n.as_bytes();
        let e_bytes = e.as_bytes();
        if n_bytes.is_empty() || e_bytes.is_empty() || (e_bytes[e_bytes.len() - 1] & 1) == 0 {
            bail!("invalid RSA public key parameters");
        }
        if e_bytes.len() == 1 && e_bytes[0] < 3 {
            bail!("invalid RSA public exponent");
        }
        let modulus_bits = n_bytes
            .len()
            .saturating_mul(8)
            .saturating_sub(n_bytes[0].leading_zeros() as usize);
        let (modulus_bytes, piv_alg) = match modulus_bits {
            2047..=2048 => (256, PIV_ALG_RSA_2048),
            3071..=3072 => (384, PIV_ALG_RSA_3072),
            4095..=4096 => (512, PIV_ALG_RSA_4096),
            _ => bail!("unsupported RSA modulus length: {modulus_bits} bits"),
        };
        let rsa_pub = ssh_key::public::RsaPublicKey {
            e: ssh_key::Mpint::from_positive_bytes(e_bytes)
                .map_err(|err| anyhow!("invalid RSA e mpint: {err}"))?,
            n: ssh_key::Mpint::from_positive_bytes(n_bytes)
                .map_err(|err| anyhow!("invalid RSA n mpint: {err}"))?,
        };
        let ssh_blob = ssh_key::PublicKey::new(ssh_key::public::KeyData::Rsa(rsa_pub), String::new())
            .to_bytes()
            .map_err(|err| anyhow!("failed encoding SSH RSA key: {err}"))?;
        return Ok(PivPublicKey {
            kind: PivKeyKind::Rsa {
                modulus_bytes,
                piv_alg,
            },
            ssh_blob,
        });
    }

    if spki.algorithm.oid == OID_EC_PUBLIC_KEY {
        let params = spki
            .algorithm
            .parameters
            .as_ref()
            .ok_or_else(|| anyhow!("missing EC curve parameter OID"))?;
        let curve_oid = params
            .decode_as::<ObjectIdentifier>()
            .map_err(|err| anyhow!("invalid EC curve OID: {err}"))?;
        let (kind, expected_len, expected_curve) = if curve_oid == OID_PRIME256V1 {
            (PivKeyKind::EcdsaP256, 65usize, ssh_key::EcdsaCurve::NistP256)
        } else if curve_oid == OID_SECP384R1 {
            (PivKeyKind::EcdsaP384, 97usize, ssh_key::EcdsaCurve::NistP384)
        } else {
            bail!("unsupported EC curve OID: {curve_oid}");
        };
        if key_bytes.len() != expected_len || key_bytes.first().copied() != Some(0x04) {
            bail!("invalid uncompressed EC point");
        }
        let ecdsa = ssh_key::public::EcdsaPublicKey::from_sec1_bytes(key_bytes)
            .map_err(|err| anyhow!("invalid SEC1 EC public key: {err}"))?;
        if ecdsa.curve() != expected_curve {
            bail!("EC curve mismatch");
        }
        let ssh_blob =
            ssh_key::PublicKey::new(ssh_key::public::KeyData::Ecdsa(ecdsa), String::new())
                .to_bytes()
                .map_err(|err| anyhow!("failed encoding SSH ECDSA key: {err}"))?;
        return Ok(PivPublicKey { kind, ssh_blob });
    }

    if spki.algorithm.oid == OID_ED25519 {
        if spki.algorithm.parameters.is_some() {
            bail!("unexpected Ed25519 SPKI parameters");
        }
        if key_bytes.len() != 32 {
            bail!("invalid Ed25519 public key length");
        }
        let ed = ssh_key::public::Ed25519PublicKey::try_from(key_bytes)
            .map_err(|err| anyhow!("invalid Ed25519 key: {err}"))?;
        let ssh_blob =
            ssh_key::PublicKey::new(ssh_key::public::KeyData::Ed25519(ed), String::new())
                .to_bytes()
                .map_err(|err| anyhow!("failed encoding SSH Ed25519 key: {err}"))?;
        return Ok(PivPublicKey {
            kind: PivKeyKind::Ed25519,
            ssh_blob,
        });
    }

    bail!("unsupported SPKI algorithm OID: {}", spki.algorithm.oid)
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
fn read_ssh_string<'a>(data: &'a [u8], pos: &mut usize) -> Result<&'a [u8]> {
    let header = data
        .get(*pos..*pos + 4)
        .ok_or_else(|| anyhow!("truncated SSH string length"))?;
    let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
    *pos += 4;
    let end = pos
        .checked_add(len)
        .ok_or_else(|| anyhow!("SSH string length overflow"))?;
    let slice = data
        .get(*pos..end)
        .ok_or_else(|| anyhow!("truncated SSH string body"))?;
    *pos = end;
    Ok(slice)
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
fn parse_ssh_signing_algorithm(data: &[u8]) -> Result<&str> {
    let mut pos = 0usize;
    let _session_id = read_ssh_string(data, &mut pos)?;
    let msg_type = *data
        .get(pos)
        .ok_or_else(|| anyhow!("missing SSH_MSG_USERAUTH_REQUEST byte"))?;
    if msg_type != 0x32 {
        bail!("unexpected SSH userauth packet type: 0x{msg_type:02X}");
    }
    pos += 1;
    let _username = read_ssh_string(data, &mut pos)?;
    let service = read_ssh_string(data, &mut pos)?;
    if service != b"ssh-connection" {
        bail!("unexpected SSH service name");
    }
    let method = read_ssh_string(data, &mut pos)?;
    if method != b"publickey" {
        bail!("unexpected SSH userauth method");
    }
    let sig_flag = *data
        .get(pos)
        .ok_or_else(|| anyhow!("missing SSH publickey signature flag"))?;
    if sig_flag != 0x01 {
        bail!("unexpected SSH publickey signature flag: 0x{sig_flag:02X}");
    }
    pos += 1;
    let alg_bytes = read_ssh_string(data, &mut pos)?;
    let alg = std::str::from_utf8(alg_bytes).map_err(|_| anyhow!("non-UTF-8 SSH algorithm"))?;
    let _pubkey = read_ssh_string(data, &mut pos)?;
    if pos != data.len() {
        bail!("unexpected trailing data in SSH signing payload");
    }
    Ok(alg)
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
fn build_emsa_pkcs1_v1_5(
    modulus_bytes: usize,
    digest_info_prefix: &[u8],
    digest: &[u8],
) -> Result<Vec<u8>> {
    let t_len = digest_info_prefix
        .len()
        .checked_add(digest.len())
        .ok_or_else(|| anyhow!("DigestInfo length overflow"))?;
    if modulus_bytes < t_len + 11 {
        bail!("RSA modulus too short for EMSA-PKCS1-v1_5");
    }
    let ps_len = modulus_bytes - t_len - 3;
    let mut em = Vec::with_capacity(modulus_bytes);
    em.push(0x00);
    em.push(0x01);
    em.resize(2 + ps_len, 0xFF);
    em.push(0x00);
    em.extend_from_slice(digest_info_prefix);
    em.extend_from_slice(digest);
    Ok(em)
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
fn build_sign_challenge(
    kind: PivKeyKind,
    alg: &str,
    ssh_data: &[u8],
) -> std::result::Result<Vec<u8>, SignCallbackError> {
    match kind {
        PivKeyKind::Rsa { modulus_bytes, .. } => match alg {
            "rsa-sha2-512" => {
                let digest = Sha512::digest(ssh_data);
                build_emsa_pkcs1_v1_5(modulus_bytes, DIGEST_INFO_SHA512, &digest)
                    .map_err(SignCallbackError::Failed)
            }
            "rsa-sha2-256" => {
                let digest = Sha256::digest(ssh_data);
                build_emsa_pkcs1_v1_5(modulus_bytes, DIGEST_INFO_SHA256, &digest)
                    .map_err(SignCallbackError::Failed)
            }
            _ => Err(SignCallbackError::AlgoUnsupported),
        },
        PivKeyKind::EcdsaP256 => {
            if alg != "ecdsa-sha2-nistp256" {
                return Err(SignCallbackError::AlgoUnsupported);
            }
            Ok(Sha256::digest(ssh_data).to_vec())
        }
        PivKeyKind::EcdsaP384 => {
            if alg != "ecdsa-sha2-nistp384" {
                return Err(SignCallbackError::AlgoUnsupported);
            }
            Ok(Sha384::digest(ssh_data).to_vec())
        }
        PivKeyKind::Ed25519 => {
            if alg != "ssh-ed25519" {
                return Err(SignCallbackError::AlgoUnsupported);
            }
            Ok(ssh_data.to_vec())
        }
    }
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
fn parse_der_ecdsa_rs<'a>(sig: &'a [u8], coord_len: usize) -> Result<(&'a [u8], &'a [u8])> {
    let mut pos = 0usize;
    let (seq_tag, seq_body) = read_ber_tlv(sig, &mut pos)?;
    if seq_tag != 0x30 || pos != sig.len() {
        bail!("invalid ECDSA DER sequence");
    }
    let mut inner = 0usize;
    let (r_tag, r_raw) = read_ber_tlv(seq_body, &mut inner)?;
    let (s_tag, s_raw) = read_ber_tlv(seq_body, &mut inner)?;
    if r_tag != 0x02 || s_tag != 0x02 || inner != seq_body.len() {
        bail!("invalid ECDSA DER integer pair");
    }
    let r = normalize_positive_der_int(r_raw, coord_len)?;
    let s = normalize_positive_der_int(s_raw, coord_len)?;
    Ok((r, s))
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
fn normalize_positive_der_int<'a>(raw: &'a [u8], max_len: usize) -> Result<&'a [u8]> {
    let first = *raw.first().ok_or_else(|| anyhow!("empty DER integer"))?;
    if (first & 0x80) != 0 {
        bail!("negative DER integer in ECDSA signature");
    }
    let mut trimmed = raw;
    while trimmed.len() > 1 && trimmed[0] == 0x00 {
        trimmed = &trimmed[1..];
    }
    if trimmed.is_empty() || trimmed.len() > max_len || trimmed.iter().all(|&b| b == 0) {
        bail!("ECDSA signature integer out of range");
    }
    Ok(trimmed)
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
fn push_ssh_mpint(out: &mut Vec<u8>, positive_be: &[u8]) -> Result<()> {
    let mut trimmed = positive_be;
    while trimmed.first().copied() == Some(0) {
        trimmed = &trimmed[1..];
    }
    if trimmed.is_empty() {
        out.extend_from_slice(&0u32.to_be_bytes());
        return Ok(());
    }
    let need_zero = (trimmed[0] & 0x80) != 0;
    let total = trimmed
        .len()
        .checked_add(usize::from(need_zero))
        .ok_or_else(|| anyhow!("mpint length overflow"))?;
    let len_u32 = u32::try_from(total).map_err(|_| anyhow!("mpint too large"))?;
    out.extend_from_slice(&len_u32.to_be_bytes());
    if need_zero {
        out.push(0x00);
    }
    out.extend_from_slice(trimmed);
    Ok(())
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
fn format_ecdsa_ssh_signature(raw_sig: &[u8], coord_len: usize) -> Result<Vec<u8>> {
    let (r, s) = match parse_der_ecdsa_rs(raw_sig, coord_len) {
        Ok(pair) => pair,
        Err(_) if raw_sig.len() == coord_len * 2 => {
            let (r_slice, s_slice) = raw_sig.split_at(coord_len);
            if r_slice.iter().all(|&b| b == 0) || s_slice.iter().all(|&b| b == 0) {
                bail!("zero component in raw ECDSA signature");
            }
            (r_slice, s_slice)
        }
        Err(err) => return Err(err),
    };
    let mut out = Vec::with_capacity(coord_len * 2 + 10);
    push_ssh_mpint(&mut out, r)?;
    push_ssh_mpint(&mut out, s)?;
    Ok(out)
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
fn format_ssh_signature(kind: PivKeyKind, raw_sig: &[u8]) -> Result<Vec<u8>> {
    match kind {
        PivKeyKind::Rsa { modulus_bytes, .. } => {
            if raw_sig.is_empty() {
                bail!("empty RSA signature");
            }
            let normalized = if raw_sig.len() == modulus_bytes + 1 && raw_sig[0] == 0x00 {
                &raw_sig[1..]
            } else if raw_sig.len() <= modulus_bytes {
                raw_sig
            } else {
                bail!("oversized RSA signature");
            };
            if normalized.len() == modulus_bytes {
                Ok(normalized.to_vec())
            } else {
                let mut padded = vec![0u8; modulus_bytes];
                let start = modulus_bytes - normalized.len();
                padded[start..].copy_from_slice(normalized);
                Ok(padded)
            }
        }
        PivKeyKind::EcdsaP256 => format_ecdsa_ssh_signature(raw_sig, 32),
        PivKeyKind::EcdsaP384 => format_ecdsa_ssh_signature(raw_sig, 48),
        PivKeyKind::Ed25519 => {
            if raw_sig.len() != 64 {
                bail!("invalid Ed25519 signature length: {}", raw_sig.len());
            }
            Ok(raw_sig.to_vec())
        }
    }
}

#[cfg_attr(all(not(windows), not(test)), allow(dead_code))]
fn is_partial_success(before: Option<&str>, after: Option<&str>) -> bool {
    let Some(after_list) = after else {
        return false;
    };
    let had_pubkey = before
        .map(|list| list.split(',').any(|m| m.trim() == "publickey"))
        .unwrap_or(false);
    if !had_pubkey {
        return false;
    }
    let mut any_next = false;
    for method in after_list.split(',').map(str::trim).filter(|m| !m.is_empty()) {
        if method == "publickey" {
            return false;
        }
        any_next = true;
    }
    any_next
}

#[cfg(any(windows, test))]
struct PivSignCtx<'a, T: CardTransport> {
    card: &'a mut PivCard<T>,
    slot: u8,
    key: &'a PivPublicKey,
    stop: &'a AtomicBool,
    ask_pin: &'a mut dyn FnMut(u8, Option<u8>) -> Result<Option<Zeroizing<String>>>,
    on_touch: &'a mut dyn FnMut(Option<u8>),
    invoked: bool,
    error: Option<anyhow::Error>,
}

#[cfg(any(windows, test))]
// SAFETY: Called by libssh2 (or unit tests) via C ABI during `libssh2_userauth_publickey`.
// All pointer parameters are null-checked before dereference, `abstract_ptr` must point to a
// pointer referencing a live `PivSignCtx<T>` on the caller's stack for the call duration, and
// all panics are caught before crossing the FFI boundary.
unsafe extern "C" fn piv_sign<T: CardTransport>(
    _session: *mut c_void,
    sig: *mut *mut u8,
    sig_len: *mut usize,
    data: *const u8,
    data_len: usize,
    abstract_ptr: *mut *mut c_void,
) -> c_int {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if sig.is_null()
            || sig_len.is_null()
            || data.is_null()
            || data_len == 0
            || abstract_ptr.is_null()
        {
            return LIBSSH2_ERROR_CALLBACK_FAIL;
        }
        // SAFETY: `abstract_ptr` was validated non-null above and points to the
        // `ctx_ptr` local passed by the caller into `libssh2_userauth_publickey`.
        let raw_ctx = unsafe { *abstract_ptr };
        if raw_ctx.is_null() {
            return LIBSSH2_ERROR_CALLBACK_FAIL;
        }
        // SAFETY: `raw_ctx` points to a live, exclusively borrowed `PivSignCtx<T>`
        // on the caller's stack and libssh2 invokes this callback synchronously.
        let ctx = unsafe { &mut *raw_ctx.cast::<PivSignCtx<'_, T>>() };
        // SAFETY: `data` was validated non-null with `data_len > 0` and remains
        // valid for the duration of the callback invocation.
        let payload = unsafe { std::slice::from_raw_parts(data, data_len) };
        ctx.invoked = true;
        match ctx.card.sign(
            ctx.slot,
            ctx.key,
            payload,
            ctx.stop,
            ctx.ask_pin,
            ctx.on_touch,
        ) {
            Ok(signature) => {
                if signature.is_empty() {
                    return LIBSSH2_ERROR_CALLBACK_FAIL;
                }
                // SAFETY: Allocates the signature buffer with the same C allocator
                // that libssh2 releases via `ssh2_default_free` (`free`).
                let buf = unsafe { malloc(signature.len()) };
                if buf.is_null() {
                    return LIBSSH2_ERROR_ALLOC;
                }
                // SAFETY: `buf` is non-null with `signature.len()` writable bytes
                // and does not overlap `signature`; `sig` and `sig_len` are non-null.
                unsafe {
                    std::ptr::copy_nonoverlapping(signature.as_ptr(), buf, signature.len());
                    *sig = buf;
                    *sig_len = signature.len();
                }
                0
            }
            Err(SignCallbackError::AlgoUnsupported) => LIBSSH2_ERROR_ALGO_UNSUPPORTED,
            Err(SignCallbackError::Failed(err)) => {
                ctx.error = Some(err);
                LIBSSH2_ERROR_CALLBACK_FAIL
            }
        }
    }));
    match result {
        Ok(rc) => rc,
        Err(_) => LIBSSH2_ERROR_CALLBACK_FAIL,
    }
}

#[cfg(windows)]
mod win_pcsc {
    use super::*;

    const SCARD_SCOPE_USER: u32 = 0;
    const SCARD_SHARE_SHARED: u32 = 2;
    const SCARD_PROTOCOL_T0: u32 = 0x0000_0001;
    const SCARD_PROTOCOL_T1: u32 = 0x0000_0002;
    const SCARD_PROTOCOL_ANY: u32 = SCARD_PROTOCOL_T0 | SCARD_PROTOCOL_T1;
    const SCARD_RESET_CARD: u32 = 1;

    const SCARD_S_SUCCESS: i32 = 0;
    const SCARD_E_CANCELLED: i32 = 0x8010_0002u32 as i32;
    const SCARD_E_INSUFFICIENT_BUFFER: i32 = 0x8010_0008u32 as i32;
    const SCARD_E_SHARING_VIOLATION: i32 = 0x8010_000Bu32 as i32;
    const SCARD_E_NO_SMARTCARD: i32 = 0x8010_000Cu32 as i32;
    const SCARD_E_NO_SERVICE: i32 = 0x8010_001Du32 as i32;
    const SCARD_E_SERVICE_STOPPED: i32 = 0x8010_001Eu32 as i32;
    const SCARD_E_NO_READERS_AVAILABLE: i32 = 0x8010_002Eu32 as i32;
    const SCARD_W_UNRESPONSIVE_CARD: i32 = 0x8010_0066u32 as i32;
    const SCARD_W_REMOVED_CARD: i32 = 0x8010_0069u32 as i32;

    const MAX_READERS_WIDE_LEN: usize = 256 * 1024;
    const RECV_BUFFER_LEN: usize = 4096;

    #[repr(C)]
    struct ScardIoRequest {
        dw_protocol: u32,
        cb_pci_length: u32,
    }

    const SCARD_PCI_T0: ScardIoRequest = ScardIoRequest {
        dw_protocol: SCARD_PROTOCOL_T0,
        cb_pci_length: 8,
    };
    const SCARD_PCI_T1: ScardIoRequest = ScardIoRequest {
        dw_protocol: SCARD_PROTOCOL_T1,
        cb_pci_length: 8,
    };

    #[link(name = "winscard")]
    extern "system" {
        fn SCardEstablishContext(
            dw_scope: u32,
            pv_reserved1: *const c_void,
            pv_reserved2: *const c_void,
            ph_context: *mut usize,
        ) -> i32;
        fn SCardReleaseContext(h_context: usize) -> i32;
        fn SCardListReadersW(
            h_context: usize,
            msz_groups: *const u16,
            msz_readers: *mut u16,
            pcch_readers: *mut u32,
        ) -> i32;
        fn SCardConnectW(
            h_context: usize,
            sz_reader: *const u16,
            dw_share_mode: u32,
            dw_preferred_protocols: u32,
            ph_card: *mut usize,
            pdw_active_protocol: *mut u32,
        ) -> i32;
        fn SCardDisconnect(h_card: usize, dw_disposition: u32) -> i32;
        fn SCardBeginTransaction(h_card: usize) -> i32;
        fn SCardEndTransaction(h_card: usize, dw_disposition: u32) -> i32;
        fn SCardTransmit(
            h_card: usize,
            pio_send_pci: *const ScardIoRequest,
            pb_send_buffer: *const u8,
            cb_send_length: u32,
            pio_recv_pci: *mut ScardIoRequest,
            pb_recv_buffer: *mut u8,
            pcb_recv_length: *mut u32,
        ) -> i32;
        fn SCardCancel(h_context: usize) -> i32;
    }

    pub(super) struct PcscContext {
        handle: usize,
    }

    impl PcscContext {
        pub(super) fn establish() -> Result<Option<Self>> {
            let mut handle = 0usize;
            // SAFETY: Valid output pointer `handle` and null reserved pointers per WinSCard API.
            let rc = unsafe {
                SCardEstablishContext(SCARD_SCOPE_USER, ptr::null(), ptr::null(), &mut handle)
            };
            if matches!(
                rc,
                SCARD_E_NO_SERVICE | SCARD_E_SERVICE_STOPPED | SCARD_E_NO_READERS_AVAILABLE
            ) {
                return Ok(None);
            }
            if rc != SCARD_S_SUCCESS || handle == 0 {
                bail!(crate::tr_format!(
                    "msg.1d59fafe85f45315",
                    code = format!("pcsc:0x{:08X}", rc as u32)
                ));
            }
            Ok(Some(Self { handle }))
        }

        pub(super) fn list_readers(&self) -> Result<Vec<Vec<u16>>> {
            for _ in 0..2 {
                let mut cch = 0u32;
                // SAFETY: `self.handle` is an active PC/SC context; querying required buffer size.
                let rc = unsafe {
                    SCardListReadersW(self.handle, ptr::null(), ptr::null_mut(), &mut cch)
                };
                if matches!(
                    rc,
                    SCARD_E_NO_READERS_AVAILABLE | SCARD_E_NO_SERVICE | SCARD_E_SERVICE_STOPPED
                ) || cch <= 1
                {
                    return Ok(Vec::new());
                }
                if rc != SCARD_S_SUCCESS {
                    bail!(crate::tr_format!(
                        "msg.1d59fafe85f45315",
                        code = format!("pcsc:0x{:08X}", rc as u32)
                    ));
                }
                let count = cch as usize;
                if count > MAX_READERS_WIDE_LEN {
                    bail!("PC/SC reader list exceeds maximum length");
                }
                let mut buf = vec![0u16; count];
                // SAFETY: `buf` has `cch` writable `u16` elements for `SCardListReadersW`.
                let rc = unsafe {
                    SCardListReadersW(self.handle, ptr::null(), buf.as_mut_ptr(), &mut cch)
                };
                if rc == SCARD_E_INSUFFICIENT_BUFFER {
                    continue;
                }
                if matches!(
                    rc,
                    SCARD_E_NO_READERS_AVAILABLE | SCARD_E_NO_SERVICE | SCARD_E_SERVICE_STOPPED
                ) {
                    return Ok(Vec::new());
                }
                if rc != SCARD_S_SUCCESS {
                    bail!(crate::tr_format!(
                        "msg.1d59fafe85f45315",
                        code = format!("pcsc:0x{:08X}", rc as u32)
                    ));
                }
                let used = (cch as usize).min(buf.len());
                return Ok(parse_multi_sz_wide(&buf[..used]));
            }
            Ok(Vec::new())
        }

        fn with_cancel<F: FnOnce() -> i32>(&self, stop: &AtomicBool, op: F) -> i32 {
            if stop.load(Ordering::Relaxed) {
                return SCARD_E_CANCELLED;
            }
            let done = (Mutex::new(false), Condvar::new());
            let ctx_handle = self.handle;
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    let (lock, cvar) = &done;
                    let mut finished = lock
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    while !*finished {
                        if stop.load(Ordering::Relaxed) {
                            // SAFETY: `ctx_handle` remains alive for the duration of `std::thread::scope`
                            // because `PcscContext` is borrowed by `&self` and `SCardCancel` is thread-safe.
                            unsafe {
                                SCardCancel(ctx_handle);
                            }
                            break;
                        }
                        let (guard, _) = cvar
                            .wait_timeout(finished, Duration::from_millis(50))
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        finished = guard;
                    }
                });
                let rc = op();
                let (lock, cvar) = &done;
                let mut finished = lock
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                *finished = true;
                cvar.notify_one();
                rc
            })
        }
    }

    impl Drop for PcscContext {
        fn drop(&mut self) {
            if self.handle != 0 {
                // SAFETY: `self.handle` was created by `SCardEstablishContext` and is released once on drop.
                unsafe {
                    SCardReleaseContext(self.handle);
                }
                self.handle = 0;
            }
        }
    }

    pub(super) struct PcscCard<'a> {
        ctx: &'a PcscContext,
        reader: Vec<u16>,
        handle: usize,
        protocol: u32,
        in_transaction: bool,
        stop: &'a AtomicBool,
    }

    impl<'a> PcscCard<'a> {
        pub(super) fn connect(
            ctx: &'a PcscContext,
            reader: Vec<u16>,
            stop: &'a AtomicBool,
        ) -> Result<Option<Self>> {
            let mut card = Self {
                ctx,
                reader,
                handle: 0,
                protocol: 0,
                in_transaction: false,
                stop,
            };
            if !card.connect_and_lock(true)? {
                return Ok(None);
            }
            Ok(Some(card))
        }

        fn connect_and_lock(&mut self, allow_absent: bool) -> Result<bool> {
            if self.stop.load(Ordering::Relaxed) {
                bail!(crate::i18n::text("msg.efdfb28539c04e04"));
            }
            let mut handle = 0usize;
            let mut protocol = 0u32;
            let reader_ptr = self.reader.as_ptr();
            let ctx_handle = self.ctx.handle;
            let rc = self.ctx.with_cancel(self.stop, || {
                // SAFETY: `ctx_handle` is a live context, `reader_ptr` is NUL-terminated UTF-16,
                // and `handle`/`protocol` are valid output pointers.
                unsafe {
                    SCardConnectW(
                        ctx_handle,
                        reader_ptr,
                        SCARD_SHARE_SHARED,
                        SCARD_PROTOCOL_ANY,
                        &mut handle,
                        &mut protocol,
                    )
                }
            });
            if rc == SCARD_S_SUCCESS && handle != 0 {
                self.handle = handle;
                self.protocol = protocol;
            }
            if self.stop.load(Ordering::Relaxed) || rc == SCARD_E_CANCELLED {
                self.reset_and_disconnect();
                bail!(crate::i18n::text("msg.efdfb28539c04e04"));
            }
            if allow_absent
                && matches!(
                    rc,
                    SCARD_E_NO_SMARTCARD
                        | SCARD_W_REMOVED_CARD
                        | SCARD_W_UNRESPONSIVE_CARD
                        | SCARD_E_SHARING_VIOLATION
                )
            {
                return Ok(false);
            }
            if rc != SCARD_S_SUCCESS || self.handle == 0 {
                self.reset_and_disconnect();
                bail!(crate::tr_format!(
                    "msg.1d59fafe85f45315",
                    code = format!("pcsc:0x{:08X}", rc as u32)
                ));
            }

            let tx_rc = self.ctx.with_cancel(self.stop, || {
                // SAFETY: `self.handle` is a connected smart card handle owned by `self`.
                unsafe { SCardBeginTransaction(self.handle) }
            });
            if tx_rc == SCARD_S_SUCCESS {
                self.in_transaction = true;
            }
            if self.stop.load(Ordering::Relaxed) || tx_rc == SCARD_E_CANCELLED {
                self.reset_and_disconnect();
                bail!(crate::i18n::text("msg.efdfb28539c04e04"));
            }
            if tx_rc != SCARD_S_SUCCESS {
                self.reset_and_disconnect();
                if allow_absent
                    && matches!(
                        tx_rc,
                        SCARD_W_REMOVED_CARD
                            | SCARD_W_UNRESPONSIVE_CARD
                            | SCARD_E_SHARING_VIOLATION
                    )
                {
                    return Ok(false);
                }
                bail!(crate::tr_format!(
                    "msg.1d59fafe85f45315",
                    code = format!("pcsc:0x{:08X}", tx_rc as u32)
                ));
            }
            Ok(true)
        }

        fn reset_and_disconnect(&mut self) {
            if self.in_transaction && self.handle != 0 {
                // SAFETY: Ends the transaction started by `SCardBeginTransaction` and resets card state.
                unsafe {
                    SCardEndTransaction(self.handle, SCARD_RESET_CARD);
                }
                self.in_transaction = false;
            }
            if self.handle != 0 {
                // SAFETY: Disconnects the handle created by `SCardConnectW` and resets card state.
                unsafe {
                    SCardDisconnect(self.handle, SCARD_RESET_CARD);
                }
                self.handle = 0;
            }
        }
    }

    impl CardTransport for PcscCard<'_> {
        fn transmit(&mut self, apdu: &[u8]) -> Result<Vec<u8>> {
            if self.stop.load(Ordering::Relaxed) {
                bail!(crate::i18n::text("msg.efdfb28539c04e04"));
            }
            if self.handle == 0 {
                bail!(crate::tr_format!(
                    "msg.1d59fafe85f45315",
                    code = "card-disconnected"
                ));
            }
            let send_len = u32::try_from(apdu.len())
                .map_err(|_| anyhow!("APDU length exceeds u32"))?;
            let send_pci = if self.protocol == SCARD_PROTOCOL_T0 {
                &SCARD_PCI_T0
            } else {
                &SCARD_PCI_T1
            };
            let mut recv = vec![0u8; RECV_BUFFER_LEN];
            let mut recv_len = recv.len() as u32;
            let handle = self.handle;
            let rc = self.ctx.with_cancel(self.stop, || {
                // SAFETY: `handle` is connected in an active transaction, `send_pci` points to a
                // valid static `ScardIoRequest`, `apdu` has `send_len` readable bytes, and `recv`
                // has `recv_len` writable bytes.
                unsafe {
                    SCardTransmit(
                        handle,
                        send_pci,
                        apdu.as_ptr(),
                        send_len,
                        ptr::null_mut(),
                        recv.as_mut_ptr(),
                        &mut recv_len,
                    )
                }
            });
            if self.stop.load(Ordering::Relaxed) || rc == SCARD_E_CANCELLED {
                bail!(crate::i18n::text("msg.efdfb28539c04e04"));
            }
            if rc != SCARD_S_SUCCESS {
                bail!(crate::tr_format!(
                    "msg.1d59fafe85f45315",
                    code = format!("pcsc:0x{:08X}", rc as u32)
                ));
            }
            let actual = recv_len as usize;
            if actual > recv.len() || actual < 2 {
                bail!(crate::tr_format!(
                    "msg.1d59fafe85f45315",
                    code = "pcsc:invalid-recv-len"
                ));
            }
            recv.truncate(actual);
            Ok(recv)
        }

        fn pause_transaction_for_prompt(&mut self) -> Result<()> {
            self.reset_and_disconnect();
            Ok(())
        }

        fn resume_transaction_after_prompt(&mut self) -> Result<bool> {
            self.connect_and_lock(false)?;
            Ok(true)
        }
    }

    impl Drop for PcscCard<'_> {
        fn drop(&mut self) {
            self.reset_and_disconnect();
        }
    }

    pub(super) fn parse_multi_sz_wide(units: &[u16]) -> Vec<Vec<u16>> {
        let mut readers = Vec::new();
        let mut start = 0usize;
        while start < units.len() {
            if units[start] == 0 {
                break;
            }
            let mut end = start;
            while end < units.len() && units[end] != 0 {
                end += 1;
            }
            if end > start {
                let mut name = Vec::with_capacity(end - start + 1);
                name.extend_from_slice(&units[start..end]);
                name.push(0);
                readers.push(name);
            }
            start = end + 1;
        }
        readers
    }

    pub(super) fn wide_reader_label(reader: &[u16]) -> String {
        let trimmed = match reader.iter().position(|&u| u == 0) {
            Some(pos) => &reader[..pos],
            None => reader,
        };
        String::from_utf16_lossy(trimmed)
    }
}

#[cfg(windows)]
fn log_connect(log: Option<&crate::terminal_io::Output>, line: impl Into<String>) {
    if let Some(output) = log {
        let _ = output.try_send(crate::terminal_io::Event::ConnectLog(line.into()));
    }
}

#[cfg(any(windows, test))]
fn is_fatal_ssh_rc(rc: c_int) -> bool {
    !matches!(
        rc,
        0 | LIBSSH2_ERROR_METHOD_NONE
            | LIBSSH2_ERROR_AUTHENTICATION_FAILED
            | LIBSSH2_ERROR_PUBLICKEY_UNVERIFIED
            | LIBSSH2_ERROR_ALGO_UNSUPPORTED
    )
}

#[cfg(windows)]
pub(crate) fn sign_in(
    session: &ssh2::Session,
    username: &str,
    preferred_slot: PivSlot,
    stop: &AtomicBool,
    log: Option<&crate::terminal_io::Output>,
    ask_pin: &mut dyn FnMut(u8, Option<u8>) -> Result<Option<Zeroizing<String>>>,
    on_touch: &mut dyn FnMut(Option<u8>),
) -> Result<SignInOutcome> {
    if stop.load(Ordering::Relaxed) {
        bail!(crate::i18n::text("msg.efdfb28539c04e04"));
    }
    let c_username = CString::new(username).map_err(|_| {
        anyhow!(crate::tr_format!(
            "msg.1d59fafe85f45315",
            code = "invalid-username"
        ))
    })?;
    let Some(ctx) = win_pcsc::PcscContext::establish()? else {
        return Ok(SignInOutcome::Fallback);
    };
    let readers = ctx.list_readers()?;
    if readers.is_empty() {
        return Ok(SignInOutcome::Fallback);
    }
    let before_methods = session.auth_methods(username).ok().map(str::to_owned);
    let slots = preferred_slot.candidate_slots();

    for reader in readers {
        if stop.load(Ordering::Relaxed) {
            bail!(crate::i18n::text("msg.efdfb28539c04e04"));
        }
        let reader_name = win_pcsc::wide_reader_label(&reader);
        let Some(pcsc_card) = win_pcsc::PcscCard::connect(&ctx, reader, stop)? else {
            continue;
        };
        let mut card = PivCard::new(pcsc_card);
        let has_piv = match card.select_piv() {
            Ok(selected) => selected,
            Err(err) => {
                if stop.load(Ordering::Relaxed) {
                    return Err(err);
                }
                log_connect(log, format!("Skipping reader {reader_name}: {err:#}"));
                continue;
            }
        };
        if !has_piv {
            continue;
        }
        for &slot in slots {
            if stop.load(Ordering::Relaxed) {
                bail!(crate::i18n::text("msg.efdfb28539c04e04"));
            }
            let key = match card.read_slot_key(slot) {
                Ok(Some(key)) => key,
                Ok(None) => continue,
                Err(err) => {
                    if stop.load(Ordering::Relaxed) {
                        return Err(err);
                    }
                    log_connect(
                        log,
                        format!("Skipping PIV slot {slot:02X} on {reader_name}: {err:#}"),
                    );
                    continue;
                }
            };
            log_connect(
                log,
                format!("Trying PIV smart card slot {slot:02X} ({reader_name})..."),
            );
            let mut sign_ctx = PivSignCtx {
                card: &mut card,
                slot,
                key: &key,
                stop,
                ask_pin,
                on_touch,
                invoked: false,
                error: None,
            };
            let mut ctx_ptr: *mut c_void =
                (&mut sign_ctx as *mut PivSignCtx<'_, win_pcsc::PcscCard<'_>>).cast::<c_void>();
            let rc = {
                let mut raw_guard = session.raw();
                let raw_sess: *mut c_void =
                    std::ptr::from_mut(&mut *raw_guard).cast::<c_void>();
                // SAFETY: `raw_sess` is exclusively locked by `raw_guard`, `c_username` is
                // NUL-terminated, `key.ssh_blob` is valid for `len` bytes, and `ctx_ptr`
                // points to `sign_ctx` which lives for the entire synchronous call.
                unsafe {
                    libssh2_userauth_publickey(
                        raw_sess,
                        c_username.as_ptr(),
                        key.ssh_blob.as_ptr(),
                        key.ssh_blob.len(),
                        piv_sign::<win_pcsc::PcscCard<'_>>,
                        &mut ctx_ptr,
                    )
                }
            };
            if session.authenticated() {
                log_connect(
                    log,
                    format!("Authenticated with PIV smart card slot {slot:02X}."),
                );
                return Ok(SignInOutcome::Authenticated);
            }
            if let Some(err) = sign_ctx.error.take() {
                return Err(err);
            }
            if stop.load(Ordering::Relaxed) {
                bail!(crate::i18n::text("msg.efdfb28539c04e04"));
            }
            if sign_ctx.invoked || rc == 0 {
                let after_methods = session.auth_methods(username).ok().map(str::to_owned);
                if is_partial_success(before_methods.as_deref(), after_methods.as_deref()) {
                    return Ok(SignInOutcome::PartialSuccess);
                }
            }
            if is_fatal_ssh_rc(rc) {
                bail!(crate::tr_format!(
                    "msg.1d59fafe85f45315",
                    code = format!("ssh:{rc}")
                ));
            }
        }
    }

    Ok(SignInOutcome::Fallback)
}

#[cfg(not(windows))]
pub(crate) fn sign_in(
    _session: &ssh2::Session,
    _username: &str,
    _preferred_slot: PivSlot,
    _stop: &AtomicBool,
    log: Option<&crate::terminal_io::Output>,
    _ask_pin: &mut dyn FnMut(u8, Option<u8>) -> Result<Option<Zeroizing<String>>>,
    _on_touch: &mut dyn FnMut(Option<u8>),
) -> Result<SignInOutcome> {
    if let Some(out) = log {
        let _ = out.try_send(crate::terminal_io::Event::ConnectLog(
            "PIV hardware smartcard sign-in is only available on Windows; falling back to standard SSH authentication."
                .to_owned(),
        ));
    }
    Ok(SignInOutcome::Fallback)
}


