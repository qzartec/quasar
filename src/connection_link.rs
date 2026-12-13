use crate::session::Session;
use anyhow::{bail, ensure, Context, Result};
use std::net::Ipv6Addr;

pub fn ssh_profile(uri: &str) -> Result<Session> {
    ensure!(uri.len() <= 2048, crate::i18n::text("msg.77ac07c4b10263b1"));
    let (scheme, address) = uri
        .split_once("://")
        .context(crate::i18n::text("msg.7aab5bc86855e6fd"))?;
    if scheme.eq_ignore_ascii_case("mobaxterm") {
        bail!(crate::i18n::text("msg.bda7d13b4198790c"));
    }
    ensure!(
        scheme.eq_ignore_ascii_case("ssh"),
        crate::i18n::text("msg.8a5d50fabc49b974")
    );
    let authority = address.strip_suffix('/').unwrap_or(address);
    ensure!(
        !authority.contains(['/', '?', '#']),
        crate::i18n::text("msg.0271b8388f819e97")
    );
    let (user, endpoint) = if let Some((raw_user, endpoint)) = authority.rsplit_once('@') {
        let decoded_user = percent_decode_user(raw_user)
            .context(crate::i18n::text("msg.2a8ed262f98c38b9"))?;
        ensure!(
            !decoded_user.is_empty()
                && !decoded_user.starts_with('-')
                && decoded_user
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-@\\+=".contains(&byte)),
            crate::i18n::text("msg.2a8ed262f98c38b9")
        );
        (decoded_user, endpoint)
    } else {
        (String::new(), authority)
    };
    let (host, port) = if let Some(rest) = endpoint.strip_prefix('[') {
        let (host, suffix) = rest
            .split_once(']')
            .context(crate::i18n::text("msg.9610773e7e5f318e"))?;
        let host = host
            .parse::<Ipv6Addr>()
            .context(crate::i18n::text("msg.a222858f69183dae"))?;
        let port = if suffix.is_empty() {
            22
        } else {
            parse_port(
                suffix
                    .strip_prefix(':')
                    .context(crate::i18n::text("msg.83aca8d84809c760"))?,
            )?
        };
        (host.to_string(), port)
    } else {
        let (host, port) = match endpoint.split_once(':') {
            Some((host, port)) => (host, parse_port(port)?),
            None => (endpoint, 22),
        };
        ensure!(
            !host.is_empty()
                && !host.starts_with('-')
                && host
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte)),
            crate::i18n::text("msg.7e53a70a4888ca5d")
        );
        (host.to_owned(), port)
    };
    let name = if user.is_empty() {
        host.clone()
    } else {
        format!("{user}@{host}")
    };
    Ok(Session {
        name,
        host,
        port,
        user,
        ..Session::default()
    })
}

fn percent_decode_user(raw: &str) -> Result<String> {
    let mut bytes = Vec::with_capacity(raw.len());
    let mut iter = raw.bytes();
    while let Some(b) = iter.next() {
        if b == b'%' {
            let hi = iter
                .next()
                .and_then(|c| char::from(c).to_digit(16))
                .context(crate::i18n::text("msg.2a8ed262f98c38b9"))?;
            let lo = iter
                .next()
                .and_then(|c| char::from(c).to_digit(16))
                .context(crate::i18n::text("msg.2a8ed262f98c38b9"))?;
            bytes.push(((hi << 4) | lo) as u8);
        } else {
            bytes.push(b);
        }
    }
    String::from_utf8(bytes).map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.2a8ed262f98c38b9")))
}

fn parse_port(value: &str) -> Result<u16> {
    ensure!(
        value.bytes().all(|byte| byte.is_ascii_digit()),
        crate::i18n::text("msg.c8219f7bce31e321")
    );
    value
        .parse::<u16>()
        .ok()
        .filter(|&port| port != 0)
        .context(crate::i18n::text("msg.fcaa86f14cf572d0"))
}


