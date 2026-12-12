//! Sign an SSH login with a PIV key on a smart card.
//!
//! The card stays in the reader. QUASAR sends the signature request itself,
//! so a separate Pageant program is not required.

use anyhow::{bail, Result};
use sha2::{Digest, Sha256, Sha384};
use std::ffi::c_void;
use zeroize::Zeroizing;

#[cfg(windows)]
mod card {
    use super::*;
    use std::ptr;

    const SCOPE_USER: u32 = 0;
    const SHARE_SHARED: u32 = 2;
    const PROTO_T0: u32 = 1;
    const PROTO_T1: u32 = 2;
    const LEAVE_CARD: u32 = 0;
    const PIV_AID: &[u8] = &[0xA0, 0x00, 0x00, 0x03, 0x08, 0x00, 0x00, 0x10, 0x00, 0x01, 0x00];
    const SLOTS: &[(u8, [u8; 3], bool)] = &[
        (0x9E, [0x5F, 0xC1, 0x01], false),
        (0x9A, [0x5F, 0xC1, 0x05], true),
        (0x9C, [0x5F, 0xC1, 0x0A], true),
        (0x9D, [0x5F, 0xC1, 0x0B], true),
    ];

    #[repr(C)]
    struct IoRequest {
        protocol: u32,
        pci_length: u32,
    }

    #[link(name = "winscard")]
    extern "system" {
        fn SCardEstablishContext(scope: u32, a: *mut c_void, b: *mut c_void, ctx: *mut usize) -> i32;
        fn SCardReleaseContext(ctx: usize) -> i32;
        fn SCardListReadersW(ctx: usize, groups: *const u16, readers: *mut u16, chars: *mut u32) -> i32;
        fn SCardConnectW(
            ctx: usize,
            reader: *const u16,
            share: u32,
            protocols: u32,
            card: *mut usize,
            active: *mut u32,
        ) -> i32;
        fn SCardDisconnect(card: usize, disposition: u32) -> i32;
        fn SCardTransmit(
            card: usize,
            send_pci: *const IoRequest,
            send: *const u8,
            send_len: u32,
            recv_pci: *mut IoRequest,
            recv: *mut u8,
            recv_len: *mut u32,
        ) -> i32;
        static g_rgSCardT0Pci: IoRequest;
        static g_rgSCardT1Pci: IoRequest;
    }

    struct Context(usize);
    impl Drop for Context {
        fn drop(&mut self) {
            unsafe { SCardReleaseContext(self.0) };
        }
    }

    pub(crate) struct Card {
        handle: usize,
        protocol: u32,
    }
    impl Drop for Card {
        fn drop(&mut self) {
            unsafe { SCardDisconnect(self.handle, LEAVE_CARD) };
        }
    }

    pub(crate) struct Identity {
        // Disconnect the card before releasing the context. Field order is the drop order.
        pub(crate) card: Card,
        _context: Context,
        pub(crate) slot: u8,
        pub(crate) algo: u8,
        pub(crate) needs_pin: bool,
        pub(crate) blob: Vec<u8>,
    }

    pub(crate) fn first_identity() -> Result<Option<Identity>> {
        let mut raw = 0usize;
        let rc = unsafe { SCardEstablishContext(SCOPE_USER, ptr::null_mut(), ptr::null_mut(), &mut raw) };
        if rc != 0 {
            return Ok(None);
        }
        let context = Context(raw);
        let readers = readers(&context)?;
        for reader in readers {
            let Some(mut card) = connect(&context, &reader) else {
                continue;
            };
            if select_piv(&mut card).is_err() {
                continue;
            }
            for (slot, object_id, needs_pin) in SLOTS {
                match read_key(&card, object_id) {
                    Ok(Some((algo, blob))) => {
                        return Ok(Some(Identity {
                            card,
                            _context: context,
                            slot: *slot,
                            algo,
                            needs_pin: *needs_pin,
                            blob,
                        }));
                    }
                    Ok(None) => continue,
                    Err(error) => return Err(error.context(format!("PIV slot {slot:02X}"))),
                }
            }
        }
        Ok(None)
    }

    fn readers(context: &Context) -> Result<Vec<Vec<u16>>> {
        let mut chars = 0u32;
        let rc = unsafe { SCardListReadersW(context.0, ptr::null(), ptr::null_mut(), &mut chars) };
        if rc != 0 || chars < 2 {
            return Ok(Vec::new());
        }
        let mut buf = vec![0u16; chars as usize];
        let rc = unsafe { SCardListReadersW(context.0, ptr::null(), buf.as_mut_ptr(), &mut chars) };
        if rc != 0 {
            return Ok(Vec::new());
        }
        let mut found = Vec::new();
        for name in buf.split(|unit| *unit == 0) {
            if !name.is_empty() {
                let mut wide: Vec<u16> = name.to_vec();
                wide.push(0);
                found.push(wide);
            }
        }
        Ok(found)
    }

    fn connect(context: &Context, reader: &[u16]) -> Option<Card> {
        let mut handle = 0usize;
        let mut protocol = 0u32;
        let rc = unsafe {
            SCardConnectW(
                context.0,
                reader.as_ptr(),
                SHARE_SHARED,
                PROTO_T0 | PROTO_T1,
                &mut handle,
                &mut protocol,
            )
        };
        (rc == 0).then_some(Card { handle, protocol })
    }

    fn select_piv(card: &mut Card) -> Result<()> {
        let mut apdu = vec![0x00, 0xA4, 0x04, 0x00, PIV_AID.len() as u8];
        apdu.extend_from_slice(PIV_AID);
        let (_data, sw) = transmit(card, &apdu)?;
        if sw != 0x9000 {
            bail!("token has no PIV applet ({sw:04X})");
        }
        Ok(())
    }

    fn read_key(card: &Card, object_id: &[u8; 3]) -> Result<Option<(u8, Vec<u8>)>> {
        let mut query = vec![0x00, 0xCB, 0x3F, 0xFF, 5, 0x5C, 3];
        query.extend_from_slice(object_id);
        let (data, sw) = transmit(card, &query)?;
        if sw == 0x6A82 || sw == 0x6A83 {
            return Ok(None);
        }
        if sw != 0x9000 {
            bail!("certificate read failed ({sw:04X})");
        }
        let container = tlv_value(&data, 0x53).ok_or_else(|| anyhow::anyhow!("PIV object has no certificate container"))?;
        let der = certificate_der(&container)?;
        let (algo, point) = parse_spki(&der)?;
        Ok(Some((algo, ssh_public_blob(algo, &point))))
    }

    fn transmit(card: &Card, apdu: &[u8]) -> Result<(Vec<u8>, u16)> {
        let mut recv = vec![0u8; 4096];
        let mut recv_len = recv.len() as u32;
        let pci = unsafe { if card.protocol == PROTO_T0 { &g_rgSCardT0Pci } else { &g_rgSCardT1Pci } };
        let rc = unsafe {
            SCardTransmit(
                card.handle,
                pci,
                apdu.as_ptr(),
                apdu.len() as u32,
                ptr::null_mut(),
                recv.as_mut_ptr(),
                &mut recv_len,
            )
        };
        if rc != 0 {
            bail!("smart card transmit failed ({rc:#x})");
        }
        if recv_len < 2 {
            bail!("smart card returned a short response");
        }
        recv.truncate(recv_len as usize);
        let mut data = recv;
        let mut sw1 = data[data.len() - 2];
        let mut sw2 = data[data.len() - 1];
        data.truncate(data.len() - 2);
        while sw1 == 0x61 {
            let mut more = vec![0u8; 4096];
            let mut more_len = more.len() as u32;
            let get = [0x00, 0xC0, 0x00, 0x00, 0x00];
            let rc = unsafe {
                SCardTransmit(
                    card.handle,
                    pci,
                    get.as_ptr(),
                    get.len() as u32,
                    ptr::null_mut(),
                    more.as_mut_ptr(),
                    &mut more_len,
                )
            };
            if rc != 0 || more_len < 2 {
                bail!("smart card continuation failed");
            }
            more.truncate(more_len as usize);
            sw1 = more[more.len() - 2];
            sw2 = more[more.len() - 1];
            data.extend_from_slice(&more[..more.len() - 2]);
        }
        Ok((data, u16::from(sw1) << 8 | u16::from(sw2)))
    }

    pub(crate) fn verify_pin(card: &Card, pin: &str) -> Result<()> {
        if pin.is_empty() || pin.len() > 8 || !pin.is_ascii() {
            bail!(crate::i18n::text("PIN должен содержать от 1 до 8 символов ASCII."));
        }
        let mut block = [0xFFu8; 8];
        block[..pin.len()].copy_from_slice(pin.as_bytes());
        let mut apdu = vec![0x00, 0x20, 0x00, 0x80, 0x08];
        apdu.extend_from_slice(&block);
        let (_data, sw) = transmit(card, &apdu)?;
        if sw == 0x9000 {
            return Ok(());
        }
        if sw & 0xFFF0 == 0x63C0 {
            bail!(crate::i18n::phrase(
                "Неверный PIN, осталось {count}.",
                &[("count", (sw & 0x000F).to_string())],
            ));
        }
        bail!(crate::i18n::phrase(
            "PIN отклонён ({code}).",
            &[("code", format!("{sw:04X}"))],
        ));
    }

    pub(crate) fn sign(card: &Card, slot: u8, algo: u8, message: &[u8]) -> Result<Vec<u8>> {
        let digest = match algo {
            0x11 => Sha256::digest(message).to_vec(),
            0x14 => Sha384::digest(message).to_vec(),
            0xE0 => message.to_vec(),
            _ => bail!("unsupported PIV algorithm {algo:#x}"),
        };
        let mut challenge = vec![0x82, 0x00, 0x81, digest.len() as u8];
        challenge.extend_from_slice(&digest);
        let mut body = vec![0x7C, challenge.len() as u8];
        body.extend_from_slice(&challenge);
        let mut apdu = vec![0x00, 0x87, algo, slot, body.len() as u8];
        apdu.extend_from_slice(&body);
        let (data, sw) = transmit(card, &apdu)?;
        // 6982 is what the token returns when the touch was missed.
        let (data, sw) = if sw == 0x6982 {
            transmit(card, &apdu)?
        } else {
            (data, sw)
        };
        if sw == 0x6982 {
            bail!(crate::i18n::text(
                "Токен не дождался касания. Коснитесь мигающего индикатора и повторите вход.",
            ));
        }
        if sw != 0x9000 {
            bail!(crate::i18n::phrase(
                "Токен отклонил подпись ({code}).",
                &[("code", format!("{sw:04X}"))],
            ));
        }
        let inner = tlv_value(&data, 0x7C).ok_or_else(|| anyhow::anyhow!("signature response has no template"))?;
        tlv_value(&inner, 0x82).ok_or_else(|| anyhow::anyhow!("signature response has no signature"))
    }
}

#[cfg(windows)]
pub(crate) fn sign_in(
    session: &ssh2::Session,
    username: &str,
    log: Option<&crate::terminal_io::Output>,
    ask_pin: &mut dyn FnMut() -> Result<Option<Zeroizing<String>>>,
) -> Result<bool> {
    let Some(identity) = card::first_identity()? else {
        return Ok(false);
    };
    if identity.needs_pin {
        let Some(pin) = ask_pin()? else {
            bail!(crate::i18n::text("Ввод PIN отменён."));
        };
        card::verify_pin(&identity.card, pin.as_str())?;
    }
    if let Some(output) = log {
        let _ = output.try_send(crate::terminal_io::Event::ConnectLog(
            crate::i18n::text("Коснитесь YubiKey").into(),
        ));
    }
    let _prompt = TouchPrompt::show();
    let blob = identity.blob.clone();
    let mut ctx = SignCtx {
        identity,
        error: String::new(),
    };
    let c_user = std::ffi::CString::new(username)?;
    let mut holder = &mut ctx as *mut SignCtx as *mut c_void;
    let rc = unsafe {
        let mut raw = session.raw();
        let session_ptr = std::ptr::from_mut(&mut *raw).cast::<c_void>();
        libssh2_userauth_publickey(
            session_ptr,
            c_user.as_ptr(),
            blob.as_ptr(),
            blob.len(),
            piv_sign,
            &mut holder,
        )
    };
    if rc != 0 || !session.authenticated() {
        if ctx.error.is_empty() {
            bail!(crate::i18n::phrase(
                "Не удалось войти ключом PIV ({code}).",
                &[("code", rc.to_string())],
            ));
        }
        bail!("{}", ctx.error);
    }
    Ok(true)
}

#[cfg(windows)]
struct TouchPrompt;

#[cfg(windows)]
impl TouchPrompt {
    fn show() -> Self {
        let text = wide(crate::i18n::text(
            "На ключе мигает индикатор. Коснитесь его.\nОкно закроется само.",
        ));
        let title = wide(crate::i18n::text("Коснитесь YubiKey"));
        std::thread::spawn(move || unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                0x40 | 0x10000 | 0x40000,
            );
        });
        TouchPrompt
    }
}

#[cfg(windows)]
impl Drop for TouchPrompt {
    fn drop(&mut self) {
        unsafe {
            let title = wide(crate::i18n::text("Коснитесь YubiKey"));
            let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
            if !hwnd.is_null() {
                PostMessageW(hwnd, 0x10, 0, 0);
            }
        }
    }
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(hwnd: *mut c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    fn FindWindowW(class: *const u16, window: *const u16) -> *mut c_void;
    fn PostMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> i32;
}

#[cfg(not(windows))]
pub(crate) fn sign_in(
    _session: &ssh2::Session,
    _username: &str,
    _log: Option<&crate::terminal_io::Output>,
    _ask_pin: &mut dyn FnMut() -> Result<Option<Zeroizing<String>>>,
) -> Result<bool> {
    Ok(false)
}

#[cfg(windows)]
struct SignCtx {
    identity: card::Identity,
    error: String,
}

#[cfg(windows)]
unsafe extern "C" fn piv_sign(
    _session: *mut c_void,
    sig: *mut *mut u8,
    sig_len: *mut usize,
    data: *const u8,
    data_len: usize,
    abstract_: *mut *mut c_void,
) -> i32 {
    let ctx = &mut *(*abstract_).cast::<SignCtx>();
    let message = std::slice::from_raw_parts(data, data_len);
    let signature = match card::sign(&ctx.identity.card, ctx.identity.slot, ctx.identity.algo, message) {
        Ok(signature) => signature,
        Err(error) => {
            ctx.error = format!("{error:#}");
            return -31;
        }
    };
    let encoded = match ssh_signature(ctx.identity.algo, &signature) {
        Ok(encoded) => encoded,
        Err(_) => return -31,
    };
    let buffer = malloc(encoded.len());
    if buffer.is_null() {
        return -6;
    }
    std::ptr::copy_nonoverlapping(encoded.as_ptr(), buffer, encoded.len());
    *sig = buffer;
    *sig_len = encoded.len();
    0
}

#[cfg(windows)]
extern "C" {
    fn malloc(size: usize) -> *mut u8;
    fn libssh2_userauth_publickey(
        session: *mut c_void,
        username: *const i8,
        pubkeydata: *const u8,
        pubkeydata_len: usize,
        sign_callback: unsafe extern "C" fn(
            *mut c_void,
            *mut *mut u8,
            *mut usize,
            *const u8,
            usize,
            *mut *mut c_void,
        ) -> i32,
        abstract_: *mut *mut c_void,
    ) -> i32;
}

fn certificate_der(container: &[u8]) -> Result<Vec<u8>> {
    let mut cert = None;
    let mut compressed = false;
    for (tag, value) in tlvs(container)? {
        match tag {
            0x70 => cert = Some(value),
            0x71 => compressed = value.first() == Some(&1),
            0xFE => break,
            _ => {}
        }
    }
    let Some(cert) = cert else {
        bail!("PIV object does not contain a certificate");
    };
    if !compressed {
        return Ok(cert);
    }
    use std::io::Read;
    let mut decoded = Vec::new();
    flate2::read::GzDecoder::new(cert.as_slice()).read_to_end(&mut decoded)?;
    Ok(decoded)
}

fn parse_spki(der: &[u8]) -> Result<(u8, Vec<u8>)> {
    let mut cursor = Cursor(der);
    let certificate = cursor.sequence()?;
    let mut certificate = Cursor(certificate);
    let tbs = certificate.sequence()?;
    let mut body = Cursor(tbs);
    if body.peek_tag()? == 0xA0 {
        let _ = body.tlv()?;
    }
    for _ in 0..5 {
        let _ = body.tlv()?;
    }
    let spki = body.sequence()?;
    let mut key = Cursor(spki);
    let algorithm = key.sequence()?;
    let point = key.bit_string()?;
    let algo = if oid_contains(algorithm, &[0x2B, 0x65, 0x70]) {
        0xE0
    } else if point.len() == 97 {
        0x14
    } else if point.len() == 65 && point.first() == Some(&0x04) {
        0x11
    } else {
        bail!("certificate is not ECDSA P-256, ECDSA P-384, or Ed25519");
    };
    Ok((algo, point))
}

fn oid_contains(algorithm: &[u8], oid: &[u8]) -> bool {
    algorithm.windows(oid.len()).any(|window| window == oid)
}

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn peek_tag(&self) -> Result<u8> {
        self.0.first().copied().ok_or_else(|| anyhow::anyhow!("truncated certificate"))
    }
    fn tlv(&mut self) -> Result<(u8, &'a [u8])> {
        // Reborrow trick: split the lifetime by reading from the slice.
        let bytes = self.0;
        if bytes.is_empty() {
            bail!("truncated certificate");
        }
        let tag = bytes[0];
        let (len, rest) = der_length(&bytes[1..])?;
        if rest.len() < len {
            bail!("truncated certificate value");
        }
        self.0 = &rest[len..];
        Ok((tag, &rest[..len]))
    }
    fn sequence(&mut self) -> Result<&'a [u8]> {
        let (tag, value) = self.tlv()?;
        if tag != 0x30 {
            bail!("expected a certificate sequence");
        }
        Ok(value)
    }
    fn bit_string(&mut self) -> Result<Vec<u8>> {
        let (tag, value) = self.tlv()?;
        if tag != 0x03 || value.is_empty() {
            bail!("certificate has no public key");
        }
        Ok(value[1..].to_vec())
    }
}

fn der_length(bytes: &[u8]) -> Result<(usize, &[u8])> {
    let Some((first, rest)) = bytes.split_first() else {
        bail!("truncated length");
    };
    if first & 0x80 == 0 {
        return Ok((*first as usize, rest));
    }
    let count = (first & 0x7F) as usize;
    if count == 0 || count > 3 || rest.len() < count {
        bail!("invalid certificate length");
    }
    let mut len = 0usize;
    for byte in &rest[..count] {
        len = (len << 8) | *byte as usize;
    }
    Ok((len, &rest[count..]))
}

fn tlvs(bytes: &[u8]) -> Result<Vec<(u32, Vec<u8>)>> {
    let mut cursor = bytes;
    let mut found = Vec::new();
    while !cursor.is_empty() {
        let (tag, after_tag) = read_tag(cursor)?;
        let (len, rest) = der_length(after_tag)?;
        if rest.len() < len {
            bail!("truncated PIV object");
        }
        found.push((tag, rest[..len].to_vec()));
        cursor = &rest[len..];
    }
    Ok(found)
}

fn tlv_value(bytes: &[u8], want: u32) -> Option<Vec<u8>> {
    tlvs(bytes).ok()?.into_iter().find(|(tag, _)| *tag == want).map(|(_, value)| value)
}

fn read_tag(bytes: &[u8]) -> Result<(u32, &[u8])> {
    let Some((first, mut rest)) = bytes.split_first() else {
        bail!("truncated tag");
    };
    if first & 0x1F != 0x1F {
        return Ok((*first as u32, rest));
    }
    let mut tag = 0u32;
    loop {
        let Some((next, tail)) = rest.split_first() else {
            bail!("truncated long tag");
        };
        rest = tail;
        tag = (tag << 7) | (next & 0x7F) as u32;
        if next & 0x80 == 0 {
            return Ok((tag, rest));
        }
    }
}

fn ssh_string(data: &[u8]) -> Vec<u8> {
    let mut out = (data.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(data);
    out
}

fn mpint(bytes: &[u8]) -> Vec<u8> {
    let mut value = bytes;
    while value.len() > 1 && value[0] == 0 {
        value = &value[1..];
    }
    let mut body = Vec::new();
    if value.first().is_some_and(|byte| byte & 0x80 != 0) {
        body.push(0);
    }
    body.extend_from_slice(value);
    ssh_string(&body)
}

fn ssh_public_blob(algo: u8, point: &[u8]) -> Vec<u8> {
    match algo {
        0x11 => {
            let mut blob = ssh_string(b"ecdsa-sha2-nistp256");
            blob.extend(ssh_string(b"nistp256"));
            blob.extend(ssh_string(point));
            blob
        }
        0x14 => {
            let mut blob = ssh_string(b"ecdsa-sha2-nistp384");
            blob.extend(ssh_string(b"nistp384"));
            blob.extend(ssh_string(point));
            blob
        }
        _ => {
            let mut blob = ssh_string(b"ssh-ed25519");
            blob.extend(ssh_string(point));
            blob
        }
    }
}

fn ssh_signature(algo: u8, signature: &[u8]) -> Result<Vec<u8>> {
    if algo == 0xE0 {
        if signature.len() != 64 {
            bail!("Ed25519 signature must be 64 bytes");
        }
        return Ok(signature.to_vec());
    }
    Ok(ecdsa_der_to_ssh(signature)?)
}

fn ecdsa_der_to_ssh(der: &[u8]) -> Result<Vec<u8>> {
    if der.len() >= 2 && der[0] != 0x30 && matches!(der.len(), 64 | 96) {
        let half = der.len() / 2;
        let mut out = mpint(&der[..half]);
        out.extend(mpint(&der[half..]));
        return Ok(out);
    }
    if der.first() != Some(&0x30) {
        bail!("ECDSA signature is not DER");
    }
    let mut cursor = Cursor(&der[1..]);
    let (seq_len, seq) = {
        let (len, rest) = der_length(cursor.0)?;
        (len, &rest[..len])
    };
    let _ = seq_len;
    let mut body = Cursor(seq);
    let (r_tag, r) = body.tlv()?;
    let (s_tag, s) = body.tlv()?;
    if r_tag != 0x02 || s_tag != 0x02 {
        bail!("ECDSA signature is missing R or S");
    }
    let mut out = mpint(r);
    out.extend(mpint(s));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn der_ecdsa_signature_becomes_two_mpints() {
        let der = [0x30, 0x06, 0x02, 0x01, 0x7F, 0x02, 0x01, 0x80];
        let ssh = ecdsa_der_to_ssh(&der).unwrap();
        assert_eq!(ssh, [&1u32.to_be_bytes()[..], &[0x7F], &2u32.to_be_bytes()[..], &[0x00, 0x80]].concat());
    }

    #[test]
    fn public_key_is_read_from_the_inner_certificate() {
        let point = [0x04u8; 65];
        let algorithm = [
            0x30u8, 0x13, 0x06, 0x07, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01, 0x06, 0x08, 0x2A,
            0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07,
        ];
        let mut key_bits = vec![0x03, 66, 0x00];
        key_bits.extend_from_slice(&point);
        let mut spki = Vec::new();
        spki.push(0x30);
        spki.push((algorithm.len() + key_bits.len()) as u8);
        spki.extend_from_slice(&algorithm);
        spki.extend_from_slice(&key_bits);
        let mut tbs = vec![0xA0, 0x03, 0x02, 0x01, 0x02, 0x02, 0x01, 0x01, 0x30, 0x00, 0x30, 0x00, 0x30, 0x00, 0x30, 0x00];
        tbs.extend_from_slice(&spki);
        let mut tbs_seq = vec![0x30, tbs.len() as u8];
        tbs_seq.extend_from_slice(&tbs);
        let rest = [0x30u8, 0x00, 0x03, 0x00];
        let mut body = tbs_seq;
        body.extend_from_slice(&rest);
        let mut der = vec![0x30, body.len() as u8];
        der.extend_from_slice(&body);
        let (algo, found) = parse_spki(&der).unwrap();
        assert_eq!(algo, 0x11);
        assert_eq!(found, point);
    }
}
