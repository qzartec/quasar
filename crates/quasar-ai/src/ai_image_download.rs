use super::*;
use std::net::{IpAddr, SocketAddr};
pub fn canonical_artifact_destination(url: &Url) -> Result<Url> {
    ensure!(
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && url.as_str().len() <= 16384,
        crate::ai_runtime::RuntimePhrase("msg.daaf117b8eb1258e")
    );
    let host = url
        .host_str()
        .ok_or_else(|| anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.915be8c69d80fb95")))?;
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
        ensure!(
            public_ip(ip),
            crate::ai_runtime::RuntimePhrase("msg.0cc69402893e3cbb")
        );
    } else {
        ensure!(
            host.contains('.')
                && !host.ends_with('.')
                && ![
                    ".localhost",
                    ".local",
                    ".internal",
                    ".home",
                    ".test",
                    ".invalid"
                ]
                .iter()
                .any(|s| host.ends_with(s)),
            crate::ai_runtime::RuntimePhrase("msg.9dbd9715ef6ac6a1")
        );
    }
    Ok(url.clone())
}
fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            !v.is_private()
                && !v.is_loopback()
                && !v.is_link_local()
                && !v.is_multicast()
                && !v.is_broadcast()
                && !v.is_documentation()
                && o[0] != 0
                && o[0] < 224
                && !(o[0] == 100 && (64..=127).contains(&o[1]))
                && !(o[0] == 198 && (o[1] == 18 || o[1] == 19))
                && !(o[0] == 192 && o[1] == 0)
                && o != [168, 63, 129, 16]
        }
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return public_ip(IpAddr::V4(v4));
            }
            let s = v.segments();
            (s[0] & 0xe000) == 0x2000
                && s[0] != 0x2002
                && !(s[0] == 0x2001 && (s[1] < 0x200 || s[1] == 0xdb8))
        }
    }
}
fn validate_addresses(addresses: &[SocketAddr]) -> Result<()> {
    ensure!(
        !addresses.is_empty()
            && addresses.len() <= 64
            && addresses.iter().all(|a| public_ip(a.ip())),
        crate::ai_runtime::RuntimePhrase("msg.8a558554e176837a")
    );
    Ok(())
}
pub async fn download_image(
    url: &Url,
    lease: &RequestLease,
) -> Result<crate::ai_protocols::GeneratedImage> {
    download_image_inner(
        url,
        lease,
        
    )
    .await
}
async fn download_image_inner(
    url: &Url,
    lease: &RequestLease,
    
) -> Result<crate::ai_protocols::GeneratedImage> {
    lease.check()?;
    ensure!(
        lease.consent.operation == Operation::ImageDownload
            && lease.consent.target_id == 0
            && lease.consent.credential_generation == 0
            && lease.consent.access_generation == 0,
        crate::ai_runtime::RuntimePhrase("msg.ad96c3a2b66e9cb2")
    );
    ensure!(
        crate::network_proxy::ai_direct_route_available()?,
        crate::ai_runtime::RuntimePhrase("msg.9bfb66576f4ecd81")
    );
    let url = lease.check_url(url)?;
    let host = url
        .host_str()
        .ok_or_else(|| anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.915be8c69d80fb95")))?
        .trim_matches(['[', ']'])
        .to_owned();
    let port = url.port_or_known_default().unwrap_or(443);
    let addresses: Vec<SocketAddr> = if let Some(answers) = fixture_answers(
        
    ) {
        answers
    } else if let Ok(ip) = host.parse::<IpAddr>() {
        vec![SocketAddr::new(ip, port)]
    } else {
        let lookup = tokio::time::timeout(
            Duration::from_secs(10),
            tokio::net::lookup_host((host.as_str(), port)),
        );
        tokio::select! {biased;_=lease.until_cancelled()=>bail!(crate::ai_runtime::RuntimePhrase("msg.f86672d7ad5b802b")),r=lookup=>r.map_err(|_|anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.ed4ba46dc0fc5c92")))?.map_err(|_|anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.39a1f2d9f90f3a9a")))?.collect()}
    };
    lease.check()?;
    validate_addresses(&addresses)?;
    
    let request = HttpRequest {
        method: Method::GET,
        url,
        headers: HeaderMap::new(),
        body: vec![],
        max_response_bytes: 16 * 1024 * 1024,
    };
    let mut response = super::execute_inner_config(
        request,
        lease,
        false,
        Some((&host, &addresses)),
        
        #[cfg(all(feature = "test-support", not(test)))]
        None,
    )
    .await?;
    lease.check()?;
    let mime = response
        .content_type
        .as_deref()
        .unwrap_or("application/octet-stream");
    ensure!(
        matches!(
            mime,
            "image/png"
                | "image/jpeg"
                | "image/webp"
                | "image/svg+xml"
                | "application/octet-stream"
        ),
        crate::ai_runtime::RuntimePhrase("msg.bb561e867ca6f443")
    );
    if mime == "image/svg+xml" {
        ensure!(
            response.body.len() <= crate::ai_protocols::MAX_SVG_BYTES,
            crate::ai_runtime::RuntimePhrase("msg.02c872dc0c85ebd8")
        );
        let image = crate::ai_protocols::render_svg(std::mem::take(&mut response.body))?;
        lease.check()?;
        return Ok(image);
    }
    let declared = if mime == "application/octet-stream" {
        "image/auto"
    } else {
        mime
    };
    let (_, _, canonical) =
        crate::ai_protocols::validate_image_bytes(declared, &response.body, 16 * 1024 * 1024)?;
    lease.check()?;
    Ok(crate::ai_protocols::GeneratedImage::Inline {
        mime: canonical.to_owned(),
        bytes: std::mem::take(&mut response.body),
    })
}


fn fixture_answers() -> Option<Vec<SocketAddr>> {
    
    #[cfg(not(test))]
    {
        None
    }
}


