use anyhow::{bail, ensure, Result};
use sha2::{Digest, Sha256, Sha512};
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TotpAlgorithm {
    #[default]
    Sha1,
    Sha256,
    Sha512,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TotpConfig {
    pub algorithm: TotpAlgorithm,
    pub digits: u32,
    pub period: u64,
    pub step_offset: i64,
}

impl Default for TotpConfig {
    fn default() -> Self {
        Self {
            algorithm: TotpAlgorithm::Sha1,
            digits: 6,
            period: 30,
            step_offset: 0,
        }
    }
}

impl TotpConfig {
    pub fn normalized(self) -> Self {
        Self {
            algorithm: self.algorithm,
            digits: if self.digits == 8 { 8 } else { 6 },
            period: self.period.clamp(15, 300),
            step_offset: self.step_offset.clamp(-2, 2),
        }
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(self.period > 0, "totp period must be positive");
        ensure!(self.digits == 6 || self.digits == 8, "totp digits must be 6 or 8");
        Ok(())
    }

    pub fn generate(&self, secret_base32: &str, unix_secs: u64) -> Result<Zeroizing<String>> {
        self.validate()?;
        generate_totp(
            secret_base32,
            unix_secs,
            self.period,
            self.digits,
            self.algorithm,
            self.step_offset,
        )
    }
}

pub fn validate_base32_secret(input: &str) -> Result<()> {
    decode_base32(input)
        .map(|_| ())
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.95a7fee4b50c9853")))
}

pub fn decode_base32(input: &str) -> Result<Zeroizing<Vec<u8>>> {
    let mut out = Zeroizing::new(Vec::with_capacity(input.len() * 5 / 8));
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    let mut saw_padding = false;
    for byte in input.bytes() {
        if byte.is_ascii_whitespace() || byte == b'-' {
            continue;
        }
        if byte == b'=' {
            saw_padding = true;
            continue;
        }
        ensure!(!saw_padding, "invalid base32 padding");
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a',
            b'2'..=b'7' => byte - b'2' + 26,
            _ => bail!("invalid base32 character"),
        };
        buffer = (buffer << 5) | u32::from(value);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xff) as u8);
        }
    }
    ensure!(!out.is_empty(), "empty base32 secret");
    Ok(out)
}

fn hmac_sha1_zeroizing(key: &[u8], data: &[u8]) -> Zeroizing<[u8; 20]> {
    let mut key_block = Zeroizing::new([0u8; 64]);
    if key.len() > 64 {
        key_block[..20].copy_from_slice(&crate::known_hosts_ui::sha1(key));
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Zeroizing::new(Vec::with_capacity(64 + data.len()));
    for &byte in key_block.iter() {
        inner.push(byte ^ 0x36);
    }
    inner.extend_from_slice(data);
    let inner_hash = Zeroizing::new(crate::known_hosts_ui::sha1(&inner));

    let mut outer = Zeroizing::new([0u8; 84]);
    for (idx, &byte) in key_block.iter().enumerate() {
        outer[idx] = byte ^ 0x5c;
    }
    outer[64..84].copy_from_slice(&*inner_hash);
    Zeroizing::new(crate::known_hosts_ui::sha1(&*outer))
}

fn hmac_sha256_zeroizing(key: &[u8], data: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut key_block = Zeroizing::new([0u8; 64]);
    if key.len() > 64 {
        let digest = Sha256::digest(key);
        key_block[..32].copy_from_slice(&digest);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut inner_hasher = Sha256::new();
    let mut ipad = Zeroizing::new([0u8; 64]);
    let mut opad = Zeroizing::new([0u8; 64]);
    for i in 0..64 {
        ipad[i] = key_block[i] ^ 0x36;
        opad[i] = key_block[i] ^ 0x5c;
    }
    inner_hasher.update(&*ipad);
    inner_hasher.update(data);
    let mut inner_hash = Zeroizing::new([0u8; 32]);
    inner_hash.copy_from_slice(&inner_hasher.finalize());

    let mut outer_hasher = Sha256::new();
    outer_hasher.update(&*opad);
    outer_hasher.update(&*inner_hash);
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&outer_hasher.finalize());
    out
}

fn hmac_sha512_zeroizing(key: &[u8], data: &[u8]) -> Zeroizing<[u8; 64]> {
    let mut key_block = Zeroizing::new([0u8; 128]);
    if key.len() > 128 {
        let digest = Sha512::digest(key);
        key_block[..64].copy_from_slice(&digest);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut inner_hasher = Sha512::new();
    let mut ipad = Zeroizing::new([0u8; 128]);
    let mut opad = Zeroizing::new([0u8; 128]);
    for i in 0..128 {
        ipad[i] = key_block[i] ^ 0x36;
        opad[i] = key_block[i] ^ 0x5c;
    }
    inner_hasher.update(&*ipad);
    inner_hasher.update(data);
    let mut inner_hash = Zeroizing::new([0u8; 64]);
    inner_hash.copy_from_slice(&inner_hasher.finalize());

    let mut outer_hasher = Sha512::new();
    outer_hasher.update(&*opad);
    outer_hasher.update(&*inner_hash);
    let mut out = Zeroizing::new([0u8; 64]);
    out.copy_from_slice(&outer_hasher.finalize());
    out
}

fn truncate_hotp(mac: &[u8], digits: u32) -> Zeroizing<String> {
    let offset = (mac[mac.len() - 1] & 0x0f) as usize;
    let bin_code = (u32::from(mac[offset] & 0x7f) << 24)
        | (u32::from(mac[offset + 1]) << 16)
        | (u32::from(mac[offset + 2]) << 8)
        | u32::from(mac[offset + 3]);
    let modulo = 10u32.pow(digits);
    let code = bin_code % modulo;
    Zeroizing::new(format!("{code:0width$}", width = digits as usize))
}

pub fn generate_totp(
    secret_base32: &str,
    unix_secs: u64,
    period: u64,
    digits: u32,
    alg: TotpAlgorithm,
    step_offset: i64,
) -> Result<Zeroizing<String>> {
    ensure!(period > 0, "totp period must be positive");
    ensure!(digits == 6 || digits == 8, "totp digits must be 6 or 8");
    let secret = decode_base32(secret_base32)?;
    let base_step = unix_secs / period;
    let step = i128::from(base_step) + i128::from(step_offset);
    ensure!(step >= 0, "totp step underflow");
    let counter = (step as u64).to_be_bytes();
    match alg {
        TotpAlgorithm::Sha1 => {
            let mac = hmac_sha1_zeroizing(&secret, &counter);
            Ok(truncate_hotp(&*mac, digits))
        }
        TotpAlgorithm::Sha256 => {
            let mac = hmac_sha256_zeroizing(&secret, &counter);
            Ok(truncate_hotp(&*mac, digits))
        }
        TotpAlgorithm::Sha512 => {
            let mac = hmac_sha512_zeroizing(&secret, &counter);
            Ok(truncate_hotp(&*mac, digits))
        }
    }
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    let bytes = haystack.as_bytes();
    let nlen = needle.len();
    if nlen == 0 || nlen > bytes.len() {
        return false;
    }
    let mut start = 0usize;
    while let Some(rel) = haystack[start..].find(needle) {
        let idx = start + rel;
        let before_ok = idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric();
        let after_idx = idx + nlen;
        let after_ok = after_idx == bytes.len() || !bytes[after_idx].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        start = idx + 1;
    }
    false
}

pub fn is_otp_prompt(prompt: &str) -> bool {
    let lower = prompt.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    const PHRASES: [&str; 6] = [
        "verification code",
        "authenticator",
        "one-time",
        "one time",
        "two-factor",
        "two factor",
    ];
    if PHRASES.iter().any(|phrase| lower.contains(phrase)) {
        return true;
    }
    const WORDS: [&str; 5] = ["otp", "2fa", "totp", "mfa", "token"];
    WORDS.iter().any(|word| contains_word(&lower, word))
}


