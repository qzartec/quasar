use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};
use std::sync::OnceLock;
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

const MAX_PPK_BYTES: usize = 1024 * 1024;
const MAX_ARGON2_MEMORY_KIB: u32 = 256 * 1024;
const MAX_ARGON2_PASSES: u32 = 64;
const MAX_ARGON2_PARALLELISM: u32 = 16;

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0u8;
    for _ in 0..8 {
        if b & 1 != 0 {
            p ^= a;
        }
        let hi = a & 0x80;
        a <<= 1;
        if hi != 0 {
            a ^= 0x1b;
        }
        b >>= 1;
    }
    p
}

fn gf_inv(a: u8) -> u8 {
    if a == 0 {
        return 0;
    }
    let mut result = 1u8;
    let mut base = a;
    let mut exp = 254u8;
    while exp > 0 {
        if exp & 1 != 0 {
            result = gf_mul(result, base);
        }
        base = gf_mul(base, base);
        exp >>= 1;
    }
    result
}

fn aes_tables() -> &'static ([u8; 256], [u8; 256]) {
    static TABLES: OnceLock<([u8; 256], [u8; 256])> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut sbox = [0u8; 256];
        let mut inv = [0u8; 256];
        for i in 0..256usize {
            let x = gf_inv(i as u8);
            let s = x
                ^ x.rotate_left(1)
                ^ x.rotate_left(2)
                ^ x.rotate_left(3)
                ^ x.rotate_left(4)
                ^ 0x63;
            sbox[i] = s;
            inv[s as usize] = i as u8;
        }
        (sbox, inv)
    })
}

fn sub_word(word: u32, sbox: &[u8; 256]) -> u32 {
    let [b0, b1, b2, b3] = word.to_be_bytes();
    u32::from_be_bytes([
        sbox[b0 as usize],
        sbox[b1 as usize],
        sbox[b2 as usize],
        sbox[b3 as usize],
    ])
}

fn aes256_expand_key(key: &[u8; 32]) -> Zeroizing<[u32; 60]> {
    const RCON: [u8; 7] = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40];
    let (sbox, _) = aes_tables();
    let mut w = Zeroizing::new([0u32; 60]);
    for i in 0..8 {
        w[i] = u32::from_be_bytes([
            key[i * 4],
            key[i * 4 + 1],
            key[i * 4 + 2],
            key[i * 4 + 3],
        ]);
    }
    for i in 8..60 {
        let mut temp = w[i - 1];
        if i % 8 == 0 {
            temp = sub_word(temp.rotate_left(8), sbox) ^ (u32::from(RCON[i / 8 - 1]) << 24);
        } else if i % 8 == 4 {
            temp = sub_word(temp, sbox);
        }
        w[i] = w[i - 8] ^ temp;
    }
    w
}

fn add_round_key(state: &mut [u8; 16], rk: &[u32]) {
    for c in 0..4 {
        let kb = rk[c].to_be_bytes();
        for r in 0..4 {
            state[4 * c + r] ^= kb[r];
        }
    }
}

fn inv_shift_rows(s: &mut [u8; 16]) {
    let t = s[13];
    s[13] = s[9];
    s[9] = s[5];
    s[5] = s[1];
    s[1] = t;

    s.swap(2, 10);
    s.swap(6, 14);

    let t = s[3];
    s[3] = s[7];
    s[7] = s[11];
    s[11] = s[15];
    s[15] = t;
}

fn inv_mix_columns(s: &mut [u8; 16]) {
    for c in 0..4 {
        let idx = 4 * c;
        let (s0, s1, s2, s3) = (s[idx], s[idx + 1], s[idx + 2], s[idx + 3]);
        s[idx] = gf_mul(14, s0) ^ gf_mul(11, s1) ^ gf_mul(13, s2) ^ gf_mul(9, s3);
        s[idx + 1] = gf_mul(9, s0) ^ gf_mul(14, s1) ^ gf_mul(11, s2) ^ gf_mul(13, s3);
        s[idx + 2] = gf_mul(13, s0) ^ gf_mul(9, s1) ^ gf_mul(14, s2) ^ gf_mul(11, s3);
        s[idx + 3] = gf_mul(11, s0) ^ gf_mul(13, s1) ^ gf_mul(9, s2) ^ gf_mul(14, s3);
    }
}

fn aes256_decrypt_block(rk: &[u32; 60], block: &[u8; 16]) -> [u8; 16] {
    let (_, inv_sbox) = aes_tables();
    let mut state = *block;
    add_round_key(&mut state, &rk[56..60]);
    for round in (1..14).rev() {
        inv_shift_rows(&mut state);
        for b in &mut state {
            *b = inv_sbox[*b as usize];
        }
        add_round_key(&mut state, &rk[round * 4..round * 4 + 4]);
        inv_mix_columns(&mut state);
    }
    inv_shift_rows(&mut state);
    for b in &mut state {
        *b = inv_sbox[*b as usize];
    }
    add_round_key(&mut state, &rk[0..4]);
    state
}

fn aes256_cbc_decrypt(key: &[u8; 32], iv: &[u8; 16], ciphertext: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(
        !ciphertext.is_empty() && ciphertext.len() % 16 == 0,
        "invalid aes256-cbc ciphertext length"
    );
    let rk = aes256_expand_key(key);
    let mut out = Zeroizing::new(Vec::with_capacity(ciphertext.len()));
    let mut prev = *iv;
    for chunk in ciphertext.chunks_exact(16) {
        let block: [u8; 16] = chunk.try_into()?;
        let mut plain = aes256_decrypt_block(&rk, &block);
        for i in 0..16 {
            plain[i] ^= prev[i];
        }
        out.extend_from_slice(&plain);
        prev = block;
    }
    Ok(out)
}









fn hmac_sha256(key: &[u8], data: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut key_block = Zeroizing::new([0u8; 64]);
    if key.len() > 64 {
        let digest = Sha256::digest(key);
        key_block[..32].copy_from_slice(&digest);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = Zeroizing::new([0u8; 64]);
    let mut opad = Zeroizing::new([0u8; 64]);
    for i in 0..64 {
        ipad[i] = key_block[i] ^ 0x36;
        opad[i] = key_block[i] ^ 0x5c;
    }
    let mut inner = Sha256::new();
    inner.update(&*ipad);
    inner.update(data);
    let mut inner_hash = Zeroizing::new([0u8; 32]);
    inner_hash.copy_from_slice(&inner.finalize());

    let mut outer = Sha256::new();
    outer.update(&*opad);
    outer.update(&*inner_hash);
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&outer.finalize());
    out
}

fn hmac_sha1(key: &[u8], data: &[u8]) -> Zeroizing<[u8; 20]> {
    let mut key_block = Zeroizing::new([0u8; 64]);
    if key.len() > 64 {
        key_block[..20].copy_from_slice(&crate::known_hosts_ui::sha1(key));
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Zeroizing::new(Vec::with_capacity(64 + data.len()));
    for &b in key_block.iter() {
        inner.push(b ^ 0x36);
    }
    inner.extend_from_slice(data);
    let inner_hash = Zeroizing::new(crate::known_hosts_ui::sha1(&inner));

    let mut outer = Zeroizing::new([0u8; 84]);
    for (idx, &b) in key_block.iter().enumerate() {
        outer[idx] = b ^ 0x5c;
    }
    outer[64..84].copy_from_slice(&*inner_hash);
    Zeroizing::new(crate::known_hosts_ui::sha1(&*outer))
}

fn decode_hex(hex: &str) -> Result<Vec<u8>> {
    let trimmed = hex.trim();
    ensure!(trimmed.len() % 2 == 0, "odd hex length");
    let mut out = Vec::with_capacity(trimmed.len() / 2);
    let bytes = trimmed.as_bytes();
    for pair in bytes.chunks_exact(2) {
        let hi = (pair[0] as char)
            .to_digit(16)
            .context("invalid hex digit")?;
        let lo = (pair[1] as char)
            .to_digit(16)
            .context("invalid hex digit")?;
        out.push(((hi << 4) | lo) as u8);
    }
    Ok(out)
}

fn push_ssh_string(buf: &mut Vec<u8>, data: &[u8]) -> Result<()> {
    let len = u32::try_from(data.len()).context("ssh string too large")?;
    buf.extend_from_slice(&len.to_be_bytes());
    buf.extend_from_slice(data);
    Ok(())
}

fn read_ssh_string<'a>(cursor: &mut &'a [u8]) -> Result<&'a [u8]> {
    ensure!(cursor.len() >= 4, "truncated ssh string length");
    let len = u32::from_be_bytes([cursor[0], cursor[1], cursor[2], cursor[3]]) as usize;
    *cursor = &cursor[4..];
    ensure!(cursor.len() >= len, "truncated ssh string payload");
    let (head, tail) = cursor.split_at(len);
    *cursor = tail;
    Ok(head)
}

fn derive_v2_key(passphrase: &str) -> Zeroizing<[u8; 32]> {
    let mut input = Zeroizing::new(Vec::with_capacity(4 + passphrase.len()));
    input.extend_from_slice(&0u32.to_be_bytes());
    input.extend_from_slice(passphrase.as_bytes());
    let k1 = Zeroizing::new(crate::known_hosts_ui::sha1(&input));

    input[0..4].copy_from_slice(&1u32.to_be_bytes());
    let k2 = Zeroizing::new(crate::known_hosts_ui::sha1(&input));

    let mut key = Zeroizing::new([0u8; 32]);
    key[..20].copy_from_slice(&*k1);
    key[20..32].copy_from_slice(&k2[..12]);
    key
}

fn derive_v2_mac_key(passphrase: Option<&str>) -> Zeroizing<[u8; 20]> {
    let mut material = Zeroizing::new(b"putty-private-key-file-mac-key".to_vec());
    if let Some(pass) = passphrase {
        material.extend_from_slice(pass.as_bytes());
    }
    Zeroizing::new(crate::known_hosts_ui::sha1(&material))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PpkVersion {
    V2,
    V3,
}

struct ParsedPpk {
    version: PpkVersion,
    algorithm: String,
    encryption: String,
    comment: String,
    public_blob: Vec<u8>,
    private_blob: Zeroizing<Vec<u8>>,
    mac: Vec<u8>,
    kdf: Option<String>,
    argon2_memory: Option<u32>,
    argon2_passes: Option<u32>,
    argon2_parallelism: Option<u32>,
    argon2_salt: Option<Vec<u8>>,
}

fn parse_ppk(ppk_text: &str) -> Result<ParsedPpk> {
    ensure!(ppk_text.len() <= MAX_PPK_BYTES, "ppk input too large");
    let lines: Vec<&str> = ppk_text.lines().map(|l| l.trim_end_matches('\r')).collect();
    let mut idx = 0usize;
    while idx < lines.len() && lines[idx].trim().is_empty() {
        idx += 1;
    }
    ensure!(idx < lines.len(), "empty ppk file");

    let first = lines[idx];
    idx += 1;
    let (version, algorithm) = if let Some(alg) = first.strip_prefix("PuTTY-User-Key-File-2:") {
        (PpkVersion::V2, alg.trim().to_owned())
    } else if let Some(alg) = first.strip_prefix("PuTTY-User-Key-File-3:") {
        (PpkVersion::V3, alg.trim().to_owned())
    } else {
        bail!("unsupported or invalid ppk header");
    };

    let mut encryption: Option<String> = None;
    let mut comment: Option<String> = None;
    let mut public_blob: Option<Vec<u8>> = None;
    let mut private_blob: Option<Zeroizing<Vec<u8>>> = None;
    let mut mac: Option<Vec<u8>> = None;
    let mut kdf: Option<String> = None;
    let mut argon2_memory: Option<u32> = None;
    let mut argon2_passes: Option<u32> = None;
    let mut argon2_parallelism: Option<u32> = None;
    let mut argon2_salt: Option<Vec<u8>> = None;

    while idx < lines.len() {
        let line = lines[idx];
        idx += 1;
        if line.trim().is_empty() {
            continue;
        }
        let Some((header, raw_val)) = line.split_once(':') else {
            bail!("malformed ppk header line");
        };
        let value = raw_val.strip_prefix(' ').unwrap_or(raw_val);
        match header {
            "Encryption" => encryption = Some(value.trim().to_owned()),
            "Comment" => comment = Some(value.to_owned()),
            "Public-Lines" => {
                let count: usize = value.trim().parse().context("invalid Public-Lines count")?;
                ensure!(idx + count <= lines.len(), "truncated Public-Lines block");
                let mut b64 = String::new();
                for line in &lines[idx..idx + count] {
                    b64.push_str(line.trim());
                }
                idx += count;
                public_blob = Some(STANDARD.decode(&b64).context("invalid base64 public key")?);
            }
            "Key-Derivation" => kdf = Some(value.trim().to_owned()),
            "Argon2-Memory" => {
                argon2_memory = Some(value.trim().parse().context("invalid Argon2-Memory")?);
            }
            "Argon2-Passes" => {
                argon2_passes = Some(value.trim().parse().context("invalid Argon2-Passes")?);
            }
            "Argon2-Parallelism" => {
                argon2_parallelism =
                    Some(value.trim().parse().context("invalid Argon2-Parallelism")?);
            }
            "Argon2-Salt" => {
                argon2_salt = Some(decode_hex(value).context("invalid Argon2-Salt")?);
            }
            "Private-Lines" => {
                let count: usize = value.trim().parse().context("invalid Private-Lines count")?;
                ensure!(idx + count <= lines.len(), "truncated Private-Lines block");
                let mut b64 = Zeroizing::new(String::new());
                for line in &lines[idx..idx + count] {
                    b64.push_str(line.trim());
                }
                idx += count;
                let mut decoded = Zeroizing::new(Vec::new());
                STANDARD
                    .decode_vec(b64.as_bytes(), &mut decoded)
                    .context("invalid base64 private key")?;
                private_blob = Some(decoded);
            }
            "Private-MAC" => {
                mac = Some(decode_hex(value).context("invalid Private-MAC hex")?);
            }
            _ => {}
        }
    }

    Ok(ParsedPpk {
        version,
        algorithm,
        encryption: encryption.context("missing Encryption header")?,
        comment: comment.unwrap_or_default(),
        public_blob: public_blob.context("missing Public-Lines section")?,
        private_blob: private_blob.context("missing Private-Lines section")?,
        mac: mac.context("missing Private-MAC header")?,
        kdf,
        argon2_memory,
        argon2_passes,
        argon2_parallelism,
        argon2_salt,
    })
}

fn build_openssh_pem(
    algorithm: &str,
    comment: &str,
    public_blob: &[u8],
    private_plain: &[u8],
) -> Result<Zeroizing<String>> {
    let mut pub_cursor = public_blob;
    let pub_alg = read_ssh_string(&mut pub_cursor)?;
    ensure!(
        pub_alg == algorithm.as_bytes(),
        "ppk algorithm header mismatch"
    );

    let mut priv_cursor = private_plain;
    let mut priv_section = Zeroizing::new(Vec::new());
    let check_int = OsRng.next_u32();
    priv_section.extend_from_slice(&check_int.to_be_bytes());
    priv_section.extend_from_slice(&check_int.to_be_bytes());

    match algorithm {
        "ssh-ed25519" => {
            let pub_key = read_ssh_string(&mut pub_cursor)?;
            let priv_seed = read_ssh_string(&mut priv_cursor)?;
            ensure!(pub_key.len() == 32, "invalid ed25519 public key length");
            ensure!(priv_seed.len() == 32, "invalid ed25519 private key length");
            let mut combined = Zeroizing::new(Vec::with_capacity(64));
            combined.extend_from_slice(priv_seed);
            combined.extend_from_slice(pub_key);
            push_ssh_string(&mut priv_section, b"ssh-ed25519")?;
            push_ssh_string(&mut priv_section, pub_key)?;
            push_ssh_string(&mut priv_section, &combined)?;
        }
        "ssh-rsa" => {
            let e = read_ssh_string(&mut pub_cursor)?;
            let n = read_ssh_string(&mut pub_cursor)?;
            let d = read_ssh_string(&mut priv_cursor)?;
            let p = read_ssh_string(&mut priv_cursor)?;
            let q = read_ssh_string(&mut priv_cursor)?;
            let iqmp = read_ssh_string(&mut priv_cursor)?;
            push_ssh_string(&mut priv_section, b"ssh-rsa")?;
            push_ssh_string(&mut priv_section, n)?;
            push_ssh_string(&mut priv_section, e)?;
            push_ssh_string(&mut priv_section, d)?;
            push_ssh_string(&mut priv_section, iqmp)?;
            push_ssh_string(&mut priv_section, p)?;
            push_ssh_string(&mut priv_section, q)?;
        }
        "ecdsa-sha2-nistp256" | "ecdsa-sha2-nistp384" | "ecdsa-sha2-nistp521" => {
            let curve = read_ssh_string(&mut pub_cursor)?;
            let point = read_ssh_string(&mut pub_cursor)?;
            let scalar = read_ssh_string(&mut priv_cursor)?;
            push_ssh_string(&mut priv_section, algorithm.as_bytes())?;
            push_ssh_string(&mut priv_section, curve)?;
            push_ssh_string(&mut priv_section, point)?;
            push_ssh_string(&mut priv_section, scalar)?;
        }
        _ => bail!("unsupported ppk key algorithm: {algorithm}"),
    }

    push_ssh_string(&mut priv_section, comment.as_bytes())?;
    let mut pad = 1u8;
    while priv_section.len() % 8 != 0 {
        priv_section.push(pad);
        pad = pad.wrapping_add(1);
    }

    let mut blob = Zeroizing::new(Vec::new());
    blob.extend_from_slice(b"openssh-key-v1\0");
    push_ssh_string(&mut blob, b"none")?;
    push_ssh_string(&mut blob, b"none")?;
    push_ssh_string(&mut blob, b"")?;
    blob.extend_from_slice(&1u32.to_be_bytes());
    push_ssh_string(&mut blob, public_blob)?;
    push_ssh_string(&mut blob, &priv_section)?;

    let b64 = Zeroizing::new(STANDARD.encode(blob.as_slice()));
    let mut raw_pem = Zeroizing::new(String::with_capacity(b64.len() + 80));
    raw_pem.push_str("-----BEGIN OPENSSH PRIVATE KEY-----\n");
    for chunk in b64.as_bytes().chunks(70) {
        raw_pem.push_str(std::str::from_utf8(chunk)?);
        raw_pem.push('\n');
    }
    raw_pem.push_str("-----END OPENSSH PRIVATE KEY-----\n");

    let parsed = ssh_key::PrivateKey::from_openssh(raw_pem.as_str())
        .context("failed to validate converted openssh key")?;
    let canonical = parsed
        .to_openssh(ssh_key::LineEnding::LF)
        .context("failed to encode openssh pem")?;
    Ok(canonical)
}

pub fn decode_ppk_to_openssh_pem(
    ppk_text: &str,
    passphrase: Option<&str>,
) -> Result<Zeroizing<String>> {
    let parsed = parse_ppk(ppk_text)?;

    let (private_plain, mac_key): (Zeroizing<Vec<u8>>, Zeroizing<Vec<u8>>) =
        match parsed.encryption.as_str() {
            "none" => {
                let mac_key = match parsed.version {
                    PpkVersion::V2 => Zeroizing::new(derive_v2_mac_key(None).to_vec()),
                    PpkVersion::V3 => Zeroizing::new(Vec::new()),
                };
                (parsed.private_blob, mac_key)
            }
            "aes256-cbc" => {
                let pass = passphrase.context("passphrase required for encrypted ppk")?;
                match parsed.version {
                    PpkVersion::V2 => {
                        let aes_key = derive_v2_key(pass);
                        let iv = [0u8; 16];
                        let plain = aes256_cbc_decrypt(&aes_key, &iv, &parsed.private_blob)?;
                        let mac_key = Zeroizing::new(derive_v2_mac_key(Some(pass)).to_vec());
                        (plain, mac_key)
                    }
                    PpkVersion::V3 => {
                        let kdf_name = parsed
                            .kdf
                            .as_deref()
                            .context("missing Key-Derivation for encrypted ppk v3")?;
                        let alg = match kdf_name {
                            "Argon2id" => argon2::Algorithm::Argon2id,
                            "Argon2i" => argon2::Algorithm::Argon2i,
                            "Argon2d" => argon2::Algorithm::Argon2d,
                            _ => bail!("unsupported ppk v3 kdf: {kdf_name}"),
                        };
                        let memory = parsed
                            .argon2_memory
                            .context("missing Argon2-Memory")?;
                        let passes = parsed
                            .argon2_passes
                            .context("missing Argon2-Passes")?;
                        let parallelism = parsed
                            .argon2_parallelism
                            .context("missing Argon2-Parallelism")?;
                        let salt = parsed
                            .argon2_salt
                            .as_deref()
                            .context("missing Argon2-Salt")?;
                        ensure!(
                            memory > 0 && memory <= MAX_ARGON2_MEMORY_KIB,
                            "argon2 memory out of bounds"
                        );
                        ensure!(
                            passes > 0 && passes <= MAX_ARGON2_PASSES,
                            "argon2 passes out of bounds"
                        );
                        ensure!(
                            parallelism > 0 && parallelism <= MAX_ARGON2_PARALLELISM,
                            "argon2 parallelism out of bounds"
                        );
                        let params = argon2::Params::new(memory, passes, parallelism, Some(80))
                            .map_err(|e| anyhow::anyhow!("invalid argon2 params: {e}"))?;
                        let argon = argon2::Argon2::new(alg, argon2::Version::V0x13, params);
                        let mut derived = Zeroizing::new([0u8; 80]);
                        argon
                            .hash_password_into(pass.as_bytes(), salt, &mut *derived)
                            .map_err(|e| anyhow::anyhow!("argon2 derivation failed: {e}"))?;
                        let mut aes_key = Zeroizing::new([0u8; 32]);
                        aes_key.copy_from_slice(&derived[0..32]);
                        let mut iv = Zeroizing::new([0u8; 16]);
                        iv.copy_from_slice(&derived[32..48]);
                        let mac_key = Zeroizing::new(derived[48..80].to_vec());
                        let plain = aes256_cbc_decrypt(&aes_key, &iv, &parsed.private_blob)?;
                        (plain, mac_key)
                    }
                }
            }
            other => bail!("unsupported ppk encryption: {other}"),
        };

    let mut mac_input = Zeroizing::new(Vec::new());
    push_ssh_string(&mut mac_input, parsed.algorithm.as_bytes())?;
    push_ssh_string(&mut mac_input, parsed.encryption.as_bytes())?;
    push_ssh_string(&mut mac_input, parsed.comment.as_bytes())?;
    push_ssh_string(&mut mac_input, &parsed.public_blob)?;
    push_ssh_string(&mut mac_input, &private_plain)?;

    let mac_ok = match parsed.version {
        PpkVersion::V2 => {
            ensure!(parsed.mac.len() == 20, "invalid ppk v2 mac length");
            let computed = hmac_sha1(&mac_key, &mac_input);
            bool::from(computed.as_slice().ct_eq(parsed.mac.as_slice()))
        }
        PpkVersion::V3 => {
            ensure!(parsed.mac.len() == 32, "invalid ppk v3 mac length");
            let computed = hmac_sha256(&mac_key, &mac_input);
            bool::from(computed.as_slice().ct_eq(parsed.mac.as_slice()))
        }
    };
    ensure!(mac_ok, "ppk mac verification failed");

    build_openssh_pem(
        &parsed.algorithm,
        &parsed.comment,
        &parsed.public_blob,
        &private_plain,
    )
}




