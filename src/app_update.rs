use anyhow::{bail, ensure, Context, Result};
use eframe::egui;
use serde::Deserialize;
use sha2::{Digest, Sha256};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(target_os = "linux")]
use std::path::Path;
#[cfg(windows)]
use std::path::PathBuf;
use std::{
    cell::RefCell,
    io::{Read, Seek, SeekFrom, Write},
    process::{Command, Stdio},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
        Arc,
    },
    time::{Duration, Instant},
};

const RELEASES: &str = "https://api.github.com/repos/qzartec/quasar/releases";
const DOWNLOADS: &str = "https://github.com/qzartec/quasar/releases/download";
const PREFERENCES_FILE: &str = "update-preferences.json";
const REMIND_LATER_SECS: i64 = 24 * 60 * 60;
const CHECK_INTERVAL: Duration = Duration::from_secs(15 * 60);
const RETRY_DELAYS: &[Duration] = &[
    Duration::from_secs(15),
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(300),
    CHECK_INTERVAL,
];
const MAX_ARCHIVE: u64 = 512 * 1024 * 1024;
const UPDATE_ERROR: &str = "msg.dd696035083446f7";
const UPDATE_TITLE: &str = "msg.61bd74f8aecbcb7d";
const UPDATE_CANCELLED: &str = "msg.04dd7eac191f617d";

fn retry_delay(failures: u32) -> Duration {
    RETRY_DELAYS[(failures.saturating_sub(1) as usize).min(RETRY_DELAYS.len() - 1)]
}

type Version = [u16; 4];

#[derive(Clone, Copy)]
enum Platform {
    Windows,
    Fedora(u16),
}

impl Platform {
    fn number(self, tag: &str) -> Option<Version> {
        match self {
            Self::Windows => version(tag),
            Self::Fedora(distro) => {
                let tag = tag.strip_prefix('v').unwrap_or(tag);
                let (base, release) = tag.split_once('-')?;
                let (revision, suffix) = release.split_once(".fc")?;
                if suffix != distro.to_string() || base.split('.').count() != 3 {
                    return None;
                }
                version(&format!("{base}.{revision}"))
            }
        }
    }

    fn asset_name(self, version: &str) -> String {
        match self {
            Self::Windows => format!("QUASAR-{version}-win64.zip"),
            Self::Fedora(_) => format!("quasar-terminal-{version}.x86_64.rpm"),
        }
    }

    fn branch(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Fedora(_) => "linux",
        }
    }

    fn installed() -> Option<Self> {
        #[cfg(windows)]
        return Some(Self::Windows);
        #[cfg(target_os = "linux")]
        {
            let version = env!("QUASAR_RELEASE_VERSION");
            let (_, distro) = version.rsplit_once(".fc")?;
            let os = std::fs::read_to_string("/etc/os-release").ok()?;
            let field = |key| {
                os.lines()
                    .filter_map(|line| line.split_once('='))
                    .find_map(|(name, value)| (name == key).then_some(value.trim_matches('"')))
            };
            if field("ID") != Some("fedora")
                || field("VERSION_ID") != Some(distro)
                || std::env::current_exe().ok()?.as_path() != Path::new(FEDORA_EXE)
                || fedora_installed().as_deref() != Some(version)
                || !["/usr/bin/dnf5", "/usr/bin/pkexec"]
                    .iter()
                    .all(|path| Path::new(path).is_file())
            {
                return None;
            }
            Some(Self::Fedora(distro.parse().ok()?))
        }
    }
}

fn version(tag: &str) -> Option<Version> {
    let mut parts = tag.strip_prefix('v').unwrap_or(tag).split('.');
    let mut number = [0; 4];
    for (index, slot) in number.iter_mut().enumerate() {
        let Some(part) = parts.next() else {
            return (index == 3).then_some(number);
        };
        if part.len() > 1 && part.starts_with('0') || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    parts.next().is_none().then_some(number)
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    target_commitish: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
    #[serde(default)]
    state: String,
    digest: Option<String>,
}

#[derive(Clone)]
struct Release {
    version: String,
    notes: String,
    url: String,
    size: u64,
    sha256: String,
}

#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct UpdatePreferences {
    skipped_version: Option<String>,
    remind_version: Option<String>,
    remind_after_unix: Option<i64>,
}

fn now_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn clean_release_notes(raw: &str) -> String {
    let mut lines: Vec<&str> = raw.trim().lines().collect();
    while let Some(last) = lines.last() {
        let trimmed = last.trim();
        if trimmed.is_empty()
            || (trimmed.starts_with('[') && trimmed.contains("LICENSE.txt"))
        {
            lines.pop();
        } else {
            break;
        }
    }
    lines.join("\n").trim().to_owned()
}

fn collect_release_notes(
    releases: &[GitHubRelease],
    platform: Platform,
    eligible: &impl Fn(Version) -> bool,
) -> Vec<(Version, String, String)> {
    releases
        .iter()
        .filter(|release| {
            !release.draft && !release.prerelease && release.target_commitish == platform.branch()
        })
        .filter_map(|release| {
            let number = platform.number(&release.tag_name)?;
            if !eligible(number) {
                return None;
            }
            let version = release.tag_name.trim_start_matches('v').to_owned();
            let cleaned = clean_release_notes(release.body.as_deref().unwrap_or_default());
            Some((number, version, cleaned))
        })
        .collect()
}

fn compose_release_notes(entries: &[(Version, String, String)], target: Version) -> String {
    let mut relevant: Vec<(Version, &str, &str)> = entries
        .iter()
        .filter(|(number, _, _)| *number <= target)
        .map(|(number, version, notes)| (*number, version.as_str(), notes.as_str()))
        .collect();
    relevant.sort_by(|a, b| b.0.cmp(&a.0));
    relevant.dedup_by_key(|(number, _, _)| *number);
    if relevant.len() <= 1 {
        return relevant
            .first()
            .map(|(_, _, notes)| (*notes).to_owned())
            .unwrap_or_default();
    }
    let sections: Vec<String> = relevant
        .into_iter()
        .filter(|(_, _, notes)| !notes.is_empty())
        .map(|(_, version, notes)| format!("## v{version}\n{notes}"))
        .collect();
    sections.join("\n\n")
}

fn select_release(
    releases: Vec<GitHubRelease>,
    platform: Platform,
    eligible: impl Fn(Version) -> bool,
) -> Option<(Version, Release)> {
    let notes_entries = collect_release_notes(&releases, platform, &eligible);
    let (target_number, mut selected) = releases
        .into_iter()
        .filter(|release| {
            !release.draft && !release.prerelease && release.target_commitish == platform.branch()
        })
        .filter_map(|release| {
            let number = platform.number(&release.tag_name)?;
            if !eligible(number) {
                return None;
            }
            let version = release.tag_name.trim_start_matches('v');
            let name = platform.asset_name(version);
            let url = format!("{DOWNLOADS}/{}/{name}", release.tag_name);
            let asset = release.assets.into_iter().find(|asset| {
                asset.name == name
                    && asset.browser_download_url == url
                    && asset.state == "uploaded"
                    && (1..=MAX_ARCHIVE).contains(&asset.size)
            })?;
            let sha256 = asset.digest?.strip_prefix("sha256:")?.to_ascii_lowercase();
            if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let notes = clean_release_notes(release.body.as_deref().unwrap_or_default());
            Some((
                number,
                Release {
                    version: version.into(),
                    notes,
                    url,
                    size: asset.size,
                    sha256,
                },
            ))
        })
        .max_by_key(|(number, _)| *number)?;
    let composed = compose_release_notes(&notes_entries, target_number);
    if !composed.is_empty() {
        selected.notes = composed;
    }
    Some((target_number, selected))
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

fn configure_reqwest_for_route(
    builder: reqwest::ClientBuilder,
    route: &crate::network_proxy::Route,
    password: &str,
) -> Result<reqwest::ClientBuilder> {
    if !route.enabled {
        return Ok(builder.no_proxy());
    }
    ensure!(
        route.user.is_empty() || !password.is_empty(),
        crate::i18n::text("msg.c02ee1f80acd485a")
    );
    let scheme = match (route.kind, route.remote_dns) {
        (crate::network_proxy::Kind::Http, _) => "http",
        (crate::network_proxy::Kind::Socks4, false) => "socks4",
        (crate::network_proxy::Kind::Socks4, true) => "socks4a",
        (crate::network_proxy::Kind::Socks5, false) => "socks5",
        (crate::network_proxy::Kind::Socks5, true) => "socks5h",
    };
    let host = if route.host.contains(':') && !route.host.starts_with('[') {
        format!("[{}]", route.host)
    } else {
        route.host.clone()
    };
    let url = format!("{scheme}://{host}:{}", route.port);
    let mut proxy = reqwest::Proxy::all(&url)?;
    if !route.user.is_empty() {
        proxy = proxy.basic_auth(&route.user, password);
    }
    if !route.bypass.trim().is_empty() {
        proxy = proxy.no_proxy(reqwest::NoProxy::from_string(&route.bypass));
    }
    Ok(builder.no_proxy().proxy(proxy))
}

fn build_http_client(builder: reqwest::ClientBuilder) -> Result<reqwest::Client> {
    let (route, password) = crate::network_proxy::connection_snapshot();
    if !route.enabled && crate::network_proxy::connection_enabled() {
        crate::network_proxy::require_direct_transport("api.github.com", "HTTPS")?;
    }
    Ok(configure_reqwest_for_route(builder, &route, &password)?.build()?)
}

enum DiscoverOutcome {
    Found {
        release: Option<Release>,
        etag: Option<String>,
    },
    NotModified,
}

#[derive(Debug)]
struct HttpStatusError {
    message: String,
    retry_after: Option<Duration>,
}

impl std::fmt::Display for HttpStatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HttpStatusError {}

fn parse_rate_limit_delay(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    if let Some(raw) = headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
    {
        if let Ok(secs) = raw.trim().parse::<u64>() {
            return Some(Duration::from_secs(secs.clamp(1, 3600)));
        }
    }
    if let Some(raw) = headers
        .get("x-ratelimit-reset")
        .and_then(|v| v.to_str().ok())
    {
        if let Ok(reset_epoch) = raw.trim().parse::<u64>() {
            let now_epoch = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            if reset_epoch > now_epoch {
                let delta = (reset_epoch - now_epoch).clamp(1, 3600);
                return Some(Duration::from_secs(delta));
            }
        }
    }
    None
}

enum CheckResult {
    Found {
        release: Option<Release>,
        etag: Option<String>,
    },
    NotModified,
    Failed {
        detail: Option<String>,
        retry_after: Option<Duration>,
    },
}

async fn discover_from(
    releases_url: &str,
    platform: Platform,
    eligible: impl Fn(Version) -> bool,
    etag: Option<&str>,
) -> Result<DiscoverOutcome> {
    let client = build_http_client(
        reqwest::Client::builder()
            .user_agent(concat!("QUASAR/", env!("QUASAR_RELEASE_VERSION")))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                let url = attempt.url();
                if attempt.previous().len() <= 3
                    && url.scheme() == "https"
                    && url.port_or_known_default() == Some(443)
                    && url.host_str() == Some("api.github.com")
                {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(25)),
    )?;
    let mut latest = None;
    let mut collected_notes = Vec::new();
    let mut page1_etag = None;
    for page in 1..=10 {
        let mut request = client
            .get(releases_url)
            .header(reqwest::header::ACCEPT, "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .query(&[("per_page", 100), ("page", page)]);
        if page == 1 {
            if let Some(tag) = etag {
                request = request.header(reqwest::header::IF_NONE_MATCH, tag);
            }
        }
        let mut response = request.send().await?;
        if page == 1 && response.status() == reqwest::StatusCode::NOT_MODIFIED {
            return Ok(DiscoverOutcome::NotModified);
        }
        if !response.status().is_success() {
            let retry_after = parse_rate_limit_delay(response.headers());
            return Err(anyhow::Error::new(HttpStatusError {
                message: format!(
                    "{} (HTTP {})",
                    crate::i18n::text("msg.a3a3f339cb45fe61"),
                    response.status()
                ),
                retry_after,
            }));
        }
        if page == 1 {
            page1_etag = response
                .headers()
                .get(reqwest::header::ETAG)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
        }
        let mut json = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                json.len() + chunk.len() <= 16 * 1024 * 1024,
                crate::i18n::text("msg.0a9fbd658466f40f")
            );
            json.extend_from_slice(&chunk);
        }
        let items: Vec<serde_json::Value> = serde_json::from_slice(&json)?;
        let last = items.len() < 100;
        let releases: Vec<GitHubRelease> = items
            .into_iter()
            .filter_map(|item| serde_json::from_value(item).ok())
            .collect();
        collected_notes.extend(collect_release_notes(&releases, platform, &eligible));
        if let Some(found) = select_release(releases, platform, &eligible) {
            if latest.as_ref().is_none_or(|(number, _)| found.0 > *number) {
                latest = Some(found);
            }
        }
        if last {
            break;
        }
    }
    let release = latest.map(|(target_number, mut release)| {
        let composed = compose_release_notes(&collected_notes, target_number);
        if !composed.is_empty() {
            release.notes = composed;
        }
        release
    });
    Ok(DiscoverOutcome::Found {
        release,
        etag: page1_etag,
    })
}

async fn discover(
    platform: Platform,
    eligible: impl Fn(Version) -> bool,
) -> Result<Option<Release>> {
    match discover_from(RELEASES, platform, eligible, None).await? {
        DiscoverOutcome::Found { release, .. } => Ok(release),
        DiscoverOutcome::NotModified => Ok(None),
    }
}

fn check_latest_update(etag: Option<String>) -> CheckResult {
    let Some(platform) = Platform::installed() else {
        return CheckResult::Found {
            release: None,
            etag: None,
        };
    };
    let Some(number) = platform.number(env!("QUASAR_RELEASE_VERSION")) else {
        return CheckResult::Failed {
            detail: Some(crate::i18n::text("msg.4fe6b93ac20a1f0e").to_owned()),
            retry_after: None,
        };
    };
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(err) => {
            return CheckResult::Failed {
                detail: Some(err.to_string()),
                retry_after: None,
            };
        }
    };
    match rt.block_on(async {
        tokio::time::timeout(
            Duration::from_secs(45),
            discover_from(
                RELEASES,
                platform,
                |candidate| candidate > number,
                etag.as_deref(),
            ),
        )
        .await
    }) {
        Ok(Ok(DiscoverOutcome::Found { release, etag })) => CheckResult::Found { release, etag },
        Ok(Ok(DiscoverOutcome::NotModified)) => CheckResult::NotModified,
        Ok(Err(err)) => {
            let retry_after = err
                .downcast_ref::<HttpStatusError>()
                .and_then(|e| e.retry_after);
            CheckResult::Failed {
                detail: Some(err.to_string()),
                retry_after,
            }
        }
        Err(_) => CheckResult::Failed {
            detail: Some("timeout".into()),
            retry_after: None,
        },
    }
}

fn latest_update() -> Result<Option<Release>> {
    let Some(platform) = Platform::installed() else {
        return Ok(None);
    };
    let number = platform
        .number(env!("QUASAR_RELEASE_VERSION"))
        .context(crate::i18n::text("msg.4fe6b93ac20a1f0e"))?;
    runtime()?.block_on(async {
        tokio::time::timeout(
            Duration::from_secs(30),
            discover(platform, |candidate| candidate > number),
        )
        .await?
    })
}

async fn download(
    release: &Release,
    mut file: std::fs::File,
    cancel: &AtomicBool,
    mut progress: impl FnMut(f32),
) -> Result<()> {
    ensure!(
        !cancel.load(Ordering::Relaxed),
        crate::i18n::text(UPDATE_CANCELLED)
    );
    let client = build_http_client(
        reqwest::Client::builder()
            .user_agent(concat!("QUASAR/", env!("QUASAR_RELEASE_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(30))
            .timeout(Duration::from_secs(30 * 60))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                let url = attempt.url();
                if attempt.previous().len() <= 4
                    && url.scheme() == "https"
                    && url.port_or_known_default() == Some(443)
                    && matches!(
                        url.host_str(),
                        Some(
                            "release-assets.githubusercontent.com"
                                | "objects.githubusercontent.com"
                        )
                    )
                {
                    attempt.follow()
                } else {
                    attempt.error(crate::i18n::text("msg.33f9cfb260bcf0d3"))
                }
            })),
    )?;
    let mut received: u64 = 0;
    let mut hash = Sha256::new();
    let mut percent = 0;
    let mut last_error: Option<anyhow::Error> = None;
    for attempt in 0..4u32 {
        ensure!(
            !cancel.load(Ordering::Relaxed),
            crate::i18n::text(UPDATE_CANCELLED)
        );
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(500 * u64::from(attempt))).await;
            ensure!(
                !cancel.load(Ordering::Relaxed),
                crate::i18n::text(UPDATE_CANCELLED)
            );
        }
        let mut req = client.get(&release.url);
        if received > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={received}-"));
        }
        let mut response = match req.send().await {
            Ok(resp) => resp,
            Err(err) => {
                last_error = Some(err.into());
                continue;
            }
        };
        ensure!(
            !cancel.load(Ordering::Relaxed),
            crate::i18n::text(UPDATE_CANCELLED)
        );
        let status = response.status();
        if !status.is_success() {
            let err = anyhow::anyhow!(
                "{} (HTTP {})",
                crate::i18n::text("msg.fcfd897173c7ee76"),
                status
            );
            if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                last_error = Some(err);
                continue;
            }
            return Err(err);
        }
        if received > 0 && status == reqwest::StatusCode::OK {
            file.seek(SeekFrom::Start(0))?;
            file.set_len(0)?;
            received = 0;
            hash = Sha256::new();
            percent = 0;
        }
        let mut stream_err: Option<anyhow::Error> = None;
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    ensure!(
                        !cancel.load(Ordering::Relaxed),
                        crate::i18n::text(UPDATE_CANCELLED)
                    );
                    received += chunk.len() as u64;
                    ensure!(
                        received <= release.size,
                        crate::i18n::text("msg.21eaf039d9bb045b")
                    );
                    file.write_all(&chunk)?;
                    hash.update(&chunk);
                    let next = 100 * received / release.size.max(1);
                    if next != percent {
                        percent = next;
                        progress(received as f32 / release.size.max(1) as f32);
                    }
                }
                Ok(None) => break,
                Err(err) => {
                    stream_err = Some(err.into());
                    break;
                }
            }
        }
        if let Some(err) = stream_err {
            last_error = Some(err);
            continue;
        }
        if received == release.size {
            last_error = None;
            break;
        }
        last_error = Some(anyhow::anyhow!(
            "{} (size mismatch: received {} of {} bytes)",
            crate::i18n::text("msg.990e7529fcf7b0ea"),
            received,
            release.size
        ));
    }
    if let Some(err) = last_error {
        return Err(err);
    }
    ensure!(
        !cancel.load(Ordering::Relaxed),
        crate::i18n::text(UPDATE_CANCELLED)
    );
    ensure!(
        received == release.size,
        "{} (size mismatch: received {} of {} bytes)",
        crate::i18n::text("msg.990e7529fcf7b0ea"),
        received,
        release.size
    );
    let actual_sha256 = format!("{:x}", hash.finalize());
    ensure!(
        actual_sha256 == release.sha256,
        "{} (SHA-256 mismatch)",
        crate::i18n::text("msg.990e7529fcf7b0ea")
    );
    Ok(())
}

struct Prepared {
    stage: tempfile::TempDir,
    #[cfg(windows)]
    powershell: PathBuf,
    #[cfg(target_os = "linux")]
    target: String,
    #[cfg(target_os = "linux")]
    candidate_sha256: String,
    #[cfg(target_os = "linux")]
    recovery_sha256: String,
}

#[cfg(windows)]
fn powershell() -> Result<PathBuf> {
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buffer = [0; 32768];
    let size = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    ensure!(
        size > 0 && size < buffer.len(),
        crate::i18n::text("msg.248a6be2b229cdac")
    );
    use std::os::windows::ffi::OsStringExt;
    Ok(
        PathBuf::from(std::ffi::OsString::from_wide(&buffer[..size]))
            .join("WindowsPowerShell/v1.0/powershell.exe"),
    )
}

impl Prepared {
    #[cfg(windows)]
    fn command(&self, mode: &str) -> Command {
        let mut command = Command::new(&self.powershell);
        command
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(self.stage.path().join("update.ps1"))
            .args(["-Mode", mode])
            .current_dir(self.stage.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x08000000);
        command
    }

    fn launch(self) -> Result<()> {
        #[cfg(windows)]
        self.command("Install").spawn()?;
        #[cfg(target_os = "linux")]
        Command::new("/bin/sh")
            .args([
                "update.sh",
                env!("QUASAR_RELEASE_VERSION"),
                &self.target,
                &self.candidate_sha256,
                &self.recovery_sha256,
                &std::process::id().to_string(),
            ])
            .current_dir(self.stage.path())
            .env_remove("QUASAR_UPDATE_FAILED")
            .env_remove("QUASAR_UPDATE_RECOVERY")
            .env_remove("QUASAR_UPDATE_CANCELLED")
            .env_remove("QUASAR_UPDATE_ERROR")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let _ = self.stage.keep();
        Ok(())
    }
}



fn rpm_digest_ok(status_ok: bool, output: &str) -> bool {
    status_ok && output.contains("digests") && output.contains("OK") && !output.contains("NOT OK")
}

fn prepare(
    release: &Release,
    portable: bool,
    ctx: &egui::Context,
    sender: &Sender<Event>,
    cancel: &AtomicBool,
) -> Result<Prepared> {
    ensure!(
        !cancel.load(Ordering::Relaxed),
        crate::i18n::text(UPDATE_CANCELLED)
    );
    let stage = tempfile::Builder::new()
        .prefix("QUASAR-update-")
        .tempdir()?;
    #[cfg(windows)]
    crate::ssh_server::protect_directory(stage.path())?;
    let mut prepared = Prepared {
        stage,
        #[cfg(windows)]
        powershell: powershell()?,
        #[cfg(target_os = "linux")]
        target: release.version.clone(),
        #[cfg(target_os = "linux")]
        candidate_sha256: release.sha256.clone(),
        #[cfg(target_os = "linux")]
        recovery_sha256: String::new(),
    };
    let dir = prepared.stage.path();
    #[cfg(windows)]
    let file = std::fs::File::create_new(dir.join("package.zip"))?;
    #[cfg(target_os = "linux")]
    let file = std::fs::File::create_new(dir.join("candidate.rpm"))?;
    runtime()?.block_on(download(release, file, cancel, |fraction| {
        publish(ctx, sender, Event::Progress(fraction));
    }))?;
    ensure!(
        !cancel.load(Ordering::Relaxed),
        crate::i18n::text(UPDATE_CANCELLED)
    );
    publish(ctx, sender, Event::Extracting);
    #[cfg(windows)]
    prepare_windows(&prepared, release, portable, cancel)?;
    #[cfg(target_os = "linux")]
    {
        let _ = portable;
        prepare_fedora(&mut prepared, release, cancel)?;
    }
    ensure!(
        !cancel.load(Ordering::Relaxed),
        crate::i18n::text(UPDATE_CANCELLED)
    );
    Ok(prepared)
}

#[cfg(windows)]
fn prepare_windows(
    prepared: &Prepared,
    release: &Release,
    portable: bool,
    cancel: &AtomicBool,
) -> Result<()> {
    ensure!(
        !cancel.load(Ordering::Relaxed),
        crate::i18n::text(UPDATE_CANCELLED)
    );
    let dir = prepared.stage.path();
    std::fs::write(dir.join("update.ps1"), include_bytes!("app_update.ps1"))?;
    let exe_str = std::env::current_exe()?
        .to_str()
        .context(crate::i18n::text("msg.4c0156c1511093f0"))?
        .to_owned();
    let base_plan = serde_json::json!({
        "version": release.version,
        "current_version": env!("BATAT_VERSION"),
        "exe": exe_str,
        "pid": std::process::id(),
        "portable": portable,
        "error": crate::i18n::text(UPDATE_ERROR),
        "rollback_error": crate::i18n::text("msg.b23998989a319a48"),
        "title": crate::i18n::text(UPDATE_TITLE),
    });
    std::fs::write(dir.join("plan.json"), serde_json::to_vec(&base_plan)?)?;
    let mut child = prepared
        .command("Prepare")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let child_stdout = child.stdout.take();
    let child_stderr = child.stderr.take();
    let stdout_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = child_stdout {
            let _ = s.take(65536).read_to_end(&mut buf);
        }
        buf
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = child_stderr {
            let _ = s.take(65536).read_to_end(&mut buf);
        }
        buf
    });
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stdout_reader.join();
            let _ = stderr_reader.join();
            bail!(crate::i18n::text(UPDATE_CANCELLED));
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    let stdout_bytes = stdout_reader.join().unwrap_or_default();
    let stderr_bytes = stderr_reader.join().unwrap_or_default();
    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_owned();
        let stdout = String::from_utf8_lossy(&stdout_bytes).trim().to_owned();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        if detail.is_empty() {
            bail!("{}", crate::i18n::text("msg.6c719bd1ea288c39"));
        }
        bail!("{}: {detail}", crate::i18n::text("msg.6c719bd1ea288c39"));
    }
    ensure!(
        !cancel.load(Ordering::Relaxed),
        crate::i18n::text(UPDATE_CANCELLED)
    );
    let manifest_bytes = std::fs::read(dir.join("payload").join("manifest.json"))?;
    let manifest_sha256 = format!("{:x}", Sha256::digest(&manifest_bytes));
    let mut final_plan = base_plan;
    final_plan["manifest_sha256"] = serde_json::Value::String(manifest_sha256);
    std::fs::write(dir.join("plan.json"), serde_json::to_vec(&final_plan)?)?;
    Ok(())
}

#[cfg(target_os = "linux")]
const FEDORA_EXE: &str = "/usr/bin/quasar-terminal";

#[cfg(target_os = "linux")]
const RPM_FORMAT: &str = "%{NAME} %{EPOCHNUM} %{VERSION}-%{RELEASE} %{ARCH}\n";

#[cfg(target_os = "linux")]
fn rpm_version(mut command: Command) -> Option<String> {
    let output = command.args(["--queryformat", RPM_FORMAT]).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = std::str::from_utf8(&output.stdout).ok()?.trim();
    let version = text
        .strip_prefix("quasar-terminal 0 ")?
        .strip_suffix(" x86_64")?;
    (!version.contains(char::is_whitespace)).then(|| version.to_owned())
}

#[cfg(target_os = "linux")]
fn fedora_installed() -> Option<String> {
    let mut rpm = Command::new("/usr/bin/rpm");
    rpm.args(["-qf", FEDORA_EXE]);
    rpm_version(rpm)
}

#[cfg(target_os = "linux")]
fn verify_rpm(path: &Path, version: &str) -> Result<()> {
    let sig_output = Command::new("/usr/bin/rpm")
        .args(["-K", "--nosignature"])
        .arg(path)
        .output()?;
    let sig_text = String::from_utf8_lossy(&sig_output.stdout);
    let sig_err = String::from_utf8_lossy(&sig_output.stderr);
    ensure!(
        rpm_digest_ok(sig_output.status.success(), &sig_text),
        "RPM digest verification failed: {} {}",
        sig_text.trim(),
        sig_err.trim()
    );
    let mut rpm = Command::new("/usr/bin/rpm");
    rpm.arg("-qp").arg(path);
    let actual = rpm_version(rpm);
    ensure!(
        actual.as_deref() == Some(version),
        "RPM package version mismatch: expected {version}, found {}",
        actual.as_deref().unwrap_or("unknown")
    );
    Ok(())
}

#[cfg(target_os = "linux")]
fn prepare_fedora(
    prepared: &mut Prepared,
    release: &Release,
    cancel: &AtomicBool,
) -> Result<()> {
    ensure!(
        !cancel.load(Ordering::Relaxed),
        crate::i18n::text(UPDATE_CANCELLED)
    );
    let platform = Platform::installed()
        .context("Fedora package changed or /usr/bin/dnf5 / /usr/bin/pkexec missing")?;
    let installed = env!("QUASAR_RELEASE_VERSION");
    let version = platform
        .number(installed)
        .context("Invalid installed RPM version")?;
    let dir = prepared.stage.path();
    verify_rpm(&dir.join("candidate.rpm"), &release.version)?;
    if let Ok(rt) = runtime() {
        let recovery = rt
            .block_on(tokio::time::timeout(
                Duration::from_secs(15),
                discover(platform, |number| number == version),
            ))
            .ok()
            .and_then(|res| res.ok())
            .flatten();
        if let Some(recovery) = recovery {
            let backup = dir.join("recovery.rpm");
            if let Ok(file) = std::fs::File::create_new(&backup) {
                if rt.block_on(download(&recovery, file, cancel, |_| {})).is_ok()
                    && verify_rpm(&backup, installed).is_ok()
                {
                    prepared.recovery_sha256 = recovery.sha256;
                } else {
                    let _ = std::fs::remove_file(&backup);
                }
            }
        }
    }
    ensure!(
        !cancel.load(Ordering::Relaxed),
        crate::i18n::text(UPDATE_CANCELLED)
    );
    std::fs::copy(FEDORA_EXE, dir.join("quasar-recovery"))?;
    std::fs::write(dir.join("update.sh"), include_bytes!("app_update.sh"))?;
    Ok(())
}

enum Event {
    Checked(CheckResult),
    Superseded(Release),
    Progress(f32),
    Extracting,
    Prepared(Result<Prepared>),
}

fn publish(ctx: &egui::Context, sender: &Sender<Event>, event: Event) {
    if sender.send(event).is_ok() {
        ctx.request_repaint();
    }
}

#[derive(Clone, Default)]
pub(crate) struct InstallOnExit(Rc<RefCell<Option<Prepared>>>);

impl InstallOnExit {
    pub(crate) fn launch(self) {
        if let Some(prepared) = self.0.borrow_mut().take() {
            if let Err(error) = prepared.launch() {
                let reason = format!("{error:#}");
                #[cfg(windows)]
                {
                    use windows_sys::Win32::UI::WindowsAndMessaging::{
                        MessageBoxW, MB_ICONERROR, MB_SETFOREGROUND, MB_TOPMOST,
                    };
                    let wide = |text: &str| {
                        text.encode_utf16().chain([0]).collect::<Vec<_>>()
                    };
                    let body = format!("{}\n\n{reason}", crate::i18n::text(UPDATE_ERROR));
                    unsafe {
                        MessageBoxW(
                            std::ptr::null_mut(),
                            wide(&body).as_ptr(),
                            wide(crate::i18n::text(UPDATE_TITLE)).as_ptr(),
                            MB_ICONERROR | MB_TOPMOST | MB_SETFOREGROUND,
                        );
                    }
                    let mut restart = std::env::current_exe().map(Command::new);
                    if let Ok(restart) = &mut restart {
                        if crate::storage::is_portable() {
                            restart.arg("--portable");
                        }
                        let _ = restart.spawn();
                    }
                }
                #[cfg(target_os = "linux")]
                {
                    let mut restart = Command::new(FEDORA_EXE);
                    if crate::storage::is_portable() {
                        restart.arg("--portable");
                    }
                    let _ = restart
                        .env_remove("QUASAR_UPDATE_RECOVERY")
                        .env_remove("QUASAR_UPDATE_CANCELLED")
                        .env("QUASAR_UPDATE_FAILED", "1")
                        .env("QUASAR_UPDATE_ERROR", &reason)
                        .spawn();
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ManualNotice {
    Checking,
    UpToDate,
    Failed(Option<String>),
}

fn cleanup_stale_update_dirs() {
    let max_age = Duration::from_secs(24 * 60 * 60);
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with("QUASAR-update-") {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            if meta.is_dir() {
                let stale = meta
                    .modified()
                    .ok()
                    .and_then(|m| now.duration_since(m).ok())
                    .is_some_and(|age| age >= max_age);
                if stale {
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Update {
    worker: Option<Receiver<Event>>,
    worker_cancel: Option<Arc<AtomicBool>>,
    release: Option<Release>,
    preferences: UpdatePreferences,
    etag: Option<String>,
    consecutive_failures: u32,
    proxy_state: Option<(bool, String)>,
    confirm: bool,
    manual_check: bool,
    manual_notice: Option<ManualNotice>,
    progress: Option<f32>,
    extracting: bool,
    failed: bool,
    failure_detail: Option<String>,
    cancelled: bool,
    recovery: Option<String>,
    preparing_generation: Option<u64>,
    ready: Option<(u64, Prepared)>,
    waiting_disconnect: bool,
    closing: bool,
    next_check: Option<Instant>,
    portable: bool,
    exit: InstallOnExit,
}

impl Update {
    

    fn load_preferences() -> UpdatePreferences {
        crate::storage::load(PREFERENCES_FILE).unwrap_or_default()
    }

    fn save_preferences(&self) {
        let _ = crate::storage::save(PREFERENCES_FILE, &self.preferences);
    }

    fn is_banner_visible(&self, release: &Release, now_unix: i64) -> bool {
        if self.progress.is_some() || self.extracting || self.ready.is_some() {
            return true;
        }
        if self.preferences.skipped_version.as_deref() == Some(release.version.as_str()) {
            return false;
        }
        if self.preferences.remind_version.as_deref() == Some(release.version.as_str())
            && self
                .preferences
                .remind_after_unix
                .is_some_and(|until| now_unix < until)
        {
            return false;
        }
        true
    }

    fn skip_version(&mut self, version: &str) {
        self.preferences.skipped_version = Some(version.to_owned());
        self.preferences.remind_version = None;
        self.preferences.remind_after_unix = None;
        self.save_preferences();
    }

    fn remind_later(&mut self, version: &str, now_unix: i64) {
        self.preferences.remind_version = Some(version.to_owned());
        self.preferences.remind_after_unix = Some(now_unix.saturating_add(REMIND_LATER_SECS));
        self.save_preferences();
    }

    pub(crate) fn start(&mut self, ctx: &egui::Context, portable: bool, exit: InstallOnExit) {
        self.portable = portable;
        self.exit = exit;
        self.preferences = Self::load_preferences();
        let _ = std::thread::Builder::new()
            .name("quasar-update-cleanup".into())
            .spawn(cleanup_stale_update_dirs);
        #[cfg(target_os = "linux")]
        {
            self.failed = std::env::var_os("QUASAR_UPDATE_FAILED").is_some();
            self.cancelled = !self.failed && std::env::var_os("QUASAR_UPDATE_CANCELLED").is_some();
            self.recovery = std::env::var("QUASAR_UPDATE_RECOVERY").ok();
            self.failure_detail = std::env::var("QUASAR_UPDATE_ERROR")
                .ok()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
        }
        self.next_check = Some(Instant::now());
        self.check(ctx);
    }

    fn check(&mut self, ctx: &egui::Context) {
        let Some(next) = self.next_check else { return };
        if self.worker.is_some() || self.confirm || self.ready.is_some() || self.closing {
            return;
        }
        let now = Instant::now();
        if now < next {
            ctx.request_repaint_after(next - now);
            return;
        }
        self.next_check = Some(now + CHECK_INTERVAL);
        ctx.request_repaint_after(CHECK_INTERVAL);
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        let etag = self.etag.clone();
        if std::thread::Builder::new()
            .name("batat-release-check".into())
            .spawn(move || {
                let result = check_latest_update(etag);
                publish(&ctx, &tx, Event::Checked(result));
            })
            .is_ok()
        {
            self.worker = Some(rx);
        }
    }

    pub(crate) fn check_now(&mut self, ctx: &egui::Context) {
        if self.progress.is_some() || self.extracting || self.ready.is_some() || self.closing {
            return;
        }
        if self.release.is_some() {
            self.manual_check = false;
            self.manual_notice = None;
            self.confirm = true;
            ctx.request_repaint();
            return;
        }
        self.manual_check = true;
        self.manual_notice = Some(ManualNotice::Checking);
        self.etag = None;
        if self.worker.is_none() {
            let now = Instant::now();
            self.next_check = Some(now + CHECK_INTERVAL);
            ctx.request_repaint_after(CHECK_INTERVAL);
            let worker_ctx = ctx.clone();
            let (tx, rx) = mpsc::channel();
            match std::thread::Builder::new()
                .name("batat-release-check".into())
                .spawn(move || {
                    let result = check_latest_update(None);
                    publish(&worker_ctx, &tx, Event::Checked(result));
                }) {
                Ok(_) => self.worker = Some(rx),
                Err(err) => {
                    self.manual_check = false;
                    self.manual_notice = Some(ManualNotice::Failed(Some(err.to_string())));
                }
            }
        }
        ctx.request_repaint();
    }

    pub(crate) fn poll(&mut self, ctx: &egui::Context, active_connections: bool) -> bool {
        let proxy_state = (
            crate::network_proxy::credentials_ready(),
            crate::network_proxy::connection_binding(),
        );
        if self.proxy_state.as_ref() != Some(&proxy_state) {
            self.proxy_state = Some(proxy_state.clone());
            if proxy_state.0
                && (self.consecutive_failures > 0 || self.release.is_none())
                && self.next_check.is_some()
            {
                self.etag = None;
                self.next_check = Some(Instant::now());
            }
        }
        let generation = crate::ui_dialogs::application_exit_generation(ctx);
        if self
            .preparing_generation
            .is_some_and(|approved| approved != generation)
        {
            if let Some(cancel) = self.worker_cancel.take() {
                cancel.store(true, Ordering::Relaxed);
            }
            self.worker = None;
            self.preparing_generation = None;
            self.progress = None;
            self.extracting = false;
        }
        if self
            .ready
            .as_ref()
            .is_some_and(|(approved, _)| *approved != generation)
        {
            self.cancel_pending();
        }
        while let Some(worker) = &self.worker {
            match worker.try_recv() {
                Ok(Event::Checked(result)) => {
                    let manual = std::mem::take(&mut self.manual_check);
                    match result {
                        CheckResult::Found { release, etag } => {
                            self.consecutive_failures = 0;
                            self.etag = etag;
                            if release.is_some() {
                                self.release = release;
                                if manual {
                                    self.confirm = true;
                                    self.manual_notice = None;
                                }
                            } else if manual {
                                self.manual_notice = Some(ManualNotice::UpToDate);
                            }
                            self.next_check = Some(Instant::now() + CHECK_INTERVAL);
                            ctx.request_repaint_after(CHECK_INTERVAL);
                        }
                        CheckResult::NotModified => {
                            self.consecutive_failures = 0;
                            if manual {
                                if self.release.is_some() {
                                    self.confirm = true;
                                    self.manual_notice = None;
                                } else {
                                    self.manual_notice = Some(ManualNotice::UpToDate);
                                }
                            }
                            self.next_check = Some(Instant::now() + CHECK_INTERVAL);
                            ctx.request_repaint_after(CHECK_INTERVAL);
                        }
                        CheckResult::Failed {
                            detail,
                            retry_after,
                        } => {
                            self.consecutive_failures = self.consecutive_failures.saturating_add(1);
                            if manual {
                                self.manual_notice = Some(ManualNotice::Failed(detail));
                            }
                            let base_delay = retry_delay(self.consecutive_failures);
                            let delay = retry_after
                                .map(|d| d.max(base_delay))
                                .unwrap_or(base_delay);
                            self.next_check = Some(Instant::now() + delay);
                            ctx.request_repaint_after(delay);
                        }
                    }
                    self.worker = None;
                }
                Ok(Event::Superseded(release)) => {
                    self.release = Some(release);
                    self.worker = None;
                    self.worker_cancel = None;
                    self.preparing_generation = None;
                    self.progress = None;
                    self.extracting = false;
                    self.confirm = true;
                }
                Ok(Event::Progress(fraction)) => self.progress = Some(fraction),
                Ok(Event::Extracting) => self.extracting = true,
                Ok(Event::Prepared(result)) => {
                    self.worker = None;
                    self.worker_cancel = None;
                    self.preparing_generation = None;
                    self.progress = None;
                    self.extracting = false;
                    match result {
                        Ok(prepared) => {
                            self.ready = Some((generation, prepared));
                            self.waiting_disconnect = active_connections;
                        }
                        Err(error) => {
                            self.failed = true;
                            self.failure_detail = Some(format!("{error:#}"));
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.worker = None;
                    let was_preparing =
                        self.preparing_generation.take().is_some() || self.progress.take().is_some();
                    self.failed = was_preparing;
                    self.extracting = false;
                    if !was_preparing {
                        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
                        if std::mem::take(&mut self.manual_check) {
                            self.manual_notice = Some(ManualNotice::Failed(None));
                        }
                        let delay = retry_delay(self.consecutive_failures);
                        self.next_check = Some(Instant::now() + delay);
                        ctx.request_repaint_after(delay);
                    }
                }
            }
        }
        self.check(ctx);
        if self.ready.is_some() && !self.waiting_disconnect && !self.closing {
            self.closing = true;
            return true;
        }
        false
    }

    pub(crate) fn cancel_pending(&mut self) {
        self.waiting_disconnect = false;
        self.closing = false;
        if let Some((_, prepared)) = self.ready.take() {
            std::thread::spawn(move || drop(prepared));
        }
    }

    pub(crate) fn commit_shutdown(&mut self, ctx: &egui::Context) {
        if self.closing
            && !self.waiting_disconnect
            && self.ready.as_ref().is_some_and(|(approved, _)| {
                *approved == crate::ui_dialogs::application_exit_generation(ctx)
            })
        {
            *self.exit.0.borrow_mut() = self.ready.take().map(|(_, prepared)| prepared);
        }
    }

    pub(crate) fn show_banner(&mut self, ctx: &egui::Context, reduced_motion: bool, enabled: bool) {
        let Some(release) = &self.release else { return };
        if !self.is_banner_visible(release, now_unix_secs()) {
            return;
        }
        let version = &release.version;
        let caption = if self.extracting {
            "msg.a6a7cbc1f41c14c7"
        } else {
            "msg.1fc09051717381fc"
        };
        let label = crate::tr_format!("msg.20c87e5a586aa6ab", version = version);

        let avail = ctx.available_rect();
        let margin = (avail.width().min(avail.height()) * 0.04).clamp(6.0, 16.0);
        let max_w = (avail.width() - 2.0 * margin).max(120.0);
        let max_h = (avail.height() - 2.0 * margin).max(80.0);
        let mut width = max_w.min(270.0).min(max_h * 1.5);
        let height = (width * 2.0 / 3.0).min(max_h);
        width = (height * 1.5).min(max_w);
        let bubble_size = egui::vec2(width, height);
        let pos = egui::pos2(avail.right() - margin - width, avail.bottom() - margin - height);

        let interactive = enabled
            && self.ready.is_none()
            && self.progress.is_none()
            && !self.failed
            && !self.cancelled;
        let pulse = if reduced_motion {
            0.5_f32
        } else {
            let time = ctx.input(|input| input.time);
            ctx.request_repaint_after(Duration::from_millis(33));
            (0.5 + 0.5 * (time * 3.5).sin()) as f32
        };

        let order = if self.confirm || self.failed || self.cancelled || self.waiting_disconnect {
            egui::Order::Middle
        } else {
            egui::Order::Foreground
        };
        egui::Area::new(egui::Id::new("quasar-update-banner"))
            .order(order)
            .fixed_pos(pos)
            .movable(false)
            .fade_in(false)
            .show(ctx, |ui| {
                let sense = if interactive {
                    egui::Sense::click()
                } else {
                    egui::Sense::hover()
                };
                let (rect, response) = ui.allocate_exact_size(bubble_size, sense);
                if interactive && response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }

                let rounding = egui::Rounding::same((height * 0.16).clamp(16.0, 26.0));
                let painter = ui.painter();

                if !reduced_motion && self.progress.is_none() {
                    let halo_alpha = (28.0 + 95.0 * (1.0 - pulse)) as u8;
                    painter.rect_stroke(
                        rect.expand(4.0 + 7.0 * pulse),
                        rounding,
                        egui::Stroke::new(
                            3.0,
                            egui::Color32::from_rgba_unmultiplied(255, 130, 30, halo_alpha),
                        ),
                    );
                    let glow_alpha = (75.0 + 115.0 * pulse) as u8;
                    painter.rect_stroke(
                        rect.expand(1.5 + 3.0 * pulse),
                        rounding,
                        egui::Stroke::new(
                            2.5,
                            egui::Color32::from_rgba_unmultiplied(255, 188, 66, glow_alpha),
                        ),
                    );
                }

                let lerp_u8 = |a: u8, b: u8, t: f32| -> u8 {
                    (a as f32 + (b as f32 - a as f32) * t).round().clamp(0.0, 255.0) as u8
                };
                let base_fill = if reduced_motion {
                    egui::Color32::from_rgb(196, 74, 0)
                } else {
                    egui::Color32::from_rgb(
                        lerp_u8(184, 232, pulse),
                        lerp_u8(62, 106, pulse),
                        lerp_u8(0, 12, pulse),
                    )
                };
                let fill = if interactive && response.hovered() {
                    egui::Color32::from_rgb(
                        base_fill.r().saturating_add(16),
                        base_fill.g().saturating_add(18),
                        base_fill.b().saturating_add(8),
                    )
                } else {
                    base_fill
                };
                let border_color = egui::Color32::from_rgb(
                    255,
                    lerp_u8(180, 226, pulse),
                    lerp_u8(72, 138, pulse),
                );
                painter.rect(
                    rect,
                    rounding,
                    fill,
                    egui::Stroke::new(2.0 + 1.2 * pulse, border_color),
                );
                painter.rect_stroke(
                    rect.shrink(1.5),
                    rounding,
                    egui::Stroke::new(
                        1.0,
                        egui::Color32::from_rgba_unmultiplied(
                            255,
                            240,
                            200,
                            (32.0 + 28.0 * pulse) as u8,
                        ),
                    ),
                );

                let pad = (height * 0.10).clamp(8.0, 16.0);
                let inner = rect.shrink(pad);

                let badge_r = (height * 0.11).clamp(9.0, 15.0);
                let badge_center = egui::pos2(inner.center().x, inner.top() + badge_r);
                painter.circle_filled(
                    badge_center,
                    badge_r,
                    egui::Color32::from_rgba_unmultiplied(255, 255, 255, 42),
                );
                let arrow_h = badge_r * 0.55;
                let arrow_w = badge_r * 0.45;
                let arrow_stroke = egui::Stroke::new(2.0, egui::Color32::WHITE);
                painter.line_segment(
                    [
                        egui::pos2(badge_center.x, badge_center.y + arrow_h),
                        egui::pos2(badge_center.x, badge_center.y - arrow_h),
                    ],
                    arrow_stroke,
                );
                painter.line_segment(
                    [
                        egui::pos2(badge_center.x, badge_center.y - arrow_h),
                        egui::pos2(badge_center.x - arrow_w, badge_center.y - arrow_h * 0.15),
                    ],
                    arrow_stroke,
                );
                painter.line_segment(
                    [
                        egui::pos2(badge_center.x, badge_center.y - arrow_h),
                        egui::pos2(badge_center.x + arrow_w, badge_center.y - arrow_h * 0.15),
                    ],
                    arrow_stroke,
                );

                let title_font = egui::FontId::proportional((height * 0.085).clamp(9.5, 13.0));
                let title_galley = painter.layout(
                    crate::i18n::text(UPDATE_TITLE).to_owned(),
                    title_font,
                    egui::Color32::from_rgb(255, 232, 196),
                    inner.width(),
                );
                let title_y = badge_center.y + badge_r + (height * 0.04).clamp(3.0, 6.0);
                let title_pos = egui::pos2(
                    inner.center().x - title_galley.size().x * 0.5,
                    title_y,
                );
                painter.galley(title_pos, title_galley.clone(), egui::Color32::WHITE);

                let body_top = title_pos.y + title_galley.size().y + (height * 0.04).clamp(3.0, 6.0);
                let body_rect = egui::Rect::from_min_max(
                    egui::pos2(inner.left(), body_top),
                    inner.max,
                );

                if let Some(progress) = self.progress {
                    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(body_rect), |ui| {
                        ui.vertical_centered(|ui| {
                            ui.label(
                                egui::RichText::new(crate::i18n::text(caption))
                                    .color(egui::Color32::WHITE)
                                    .small(),
                            );
                            let bar_width = (inner.width() - 8.0).max(80.0);
                            let bar_response = ui.add(
                                egui::ProgressBar::new(progress)
                                    .desired_width(bar_width),
                            );
                            let pct = format!("{}%", (progress.clamp(0.0, 1.0) * 100.0).round() as u32);
                            ui.painter().text(
                                bar_response.rect.center(),
                                egui::Align2::CENTER_CENTER,
                                pct,
                                egui::FontId::proportional(12.0),
                                egui::Color32::WHITE,
                            );
                        });
                    });
                } else {
                    let mut chosen = None;
                    for size in [15.0_f32, 13.5, 12.0, 10.5, 9.0] {
                        let mut job = egui::text::LayoutJob::simple(
                            label.clone(),
                            egui::FontId::proportional(size),
                            egui::Color32::WHITE,
                            inner.width(),
                        );
                        job.halign = egui::Align::Center;
                        let galley = ui.fonts(|fonts| fonts.layout_job(job));
                        chosen = Some(galley.clone());
                        if galley.size().y <= body_rect.height().max(1.0)
                            && galley.size().x <= inner.width() + 0.5
                        {
                            break;
                        }
                    }
                    if let Some(galley) = chosen {
                        let text_y = (body_rect.center().y - galley.size().y * 0.5)
                            .max(body_rect.top());
                        let text_pos = egui::pos2(inner.center().x, text_y);
                        painter.galley(text_pos, galley, egui::Color32::WHITE);
                    }
                    self.confirm |= response.clicked();
                }
            });
    }

    pub(crate) fn dialogs(&mut self, ctx: &egui::Context) {
        if self.confirm {
            let release = self.release.as_ref().expect("confirmed release").clone();
            let version = &release.version;
            let mut open = true;
            let mut decline = false;
            let mut remind_later = false;
            let mut install = false;
            let screen = ctx.screen_rect();
            let modal_w = (screen.width() - 48.0).clamp(480.0, 1080.0);
            let modal_h = (screen.height() - 64.0).clamp(360.0, 740.0);
            let notes_max_height = (modal_h - 140.0).max(160.0);
            crate::ui_dialogs::Window::new(UPDATE_TITLE)
                .id(egui::Id::new("batat-update-confirmation"))
                .default_size(egui::vec2(modal_w, modal_h))
                .modal_min_width(540.0)
                .open(&mut open)
                .modal(true)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.strong(crate::tr_format!("msg.46ca806fb2b8ea75", version = version));
                    ui.add_space(6.0);
                    ui.spacing_mut().scroll.floating = false;
                    let scroll_h = (ui.available_height() - 48.0).clamp(140.0, notes_max_height);
                    egui::ScrollArea::vertical()
                        .id_salt("quasar-update-release-notes")
                        .auto_shrink([false, false])
                        .min_scrolled_height(scroll_h)
                        .max_height(scroll_h)
                        .show(ui, |ui| {
                            if release.notes.is_empty() {
                                ui.add(
                                    egui::Label::new(crate::i18n::text("msg.71ff47b9c27790ae"))
                                        .wrap(),
                                );
                            } else {
                                for raw_line in release.notes.lines() {
                                    let line = raw_line.trim();
                                    if line.is_empty() {
                                        ui.add_space(4.0);
                                    } else if let Some(heading) = line.strip_prefix("## ") {
                                        ui.add_space(6.0);
                                        ui.strong(egui::RichText::new(heading).size(14.5));
                                    } else if let Some(heading) = line.strip_prefix("### ") {
                                        ui.add_space(4.0);
                                        ui.strong(heading);
                                    } else if let Some(bullet) = line
                                        .strip_prefix("- ")
                                        .or_else(|| line.strip_prefix("* "))
                                    {
                                        ui.add(
                                            egui::Label::new(format!("• {bullet}")).wrap(),
                                        );
                                    } else {
                                        ui.add(egui::Label::new(line).wrap());
                                    }
                                }
                            }
                        });
                    ui.add_space(8.0);
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        install = crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.eb3c6de3f4ba09b7"),
                        )
                        .clicked();
                        remind_later = ui
                            .button(crate::i18n::text("msg.b4d2c8d6477fd09a"))
                            .clicked();
                        decline = ui
                            .button(crate::i18n::text("msg.c2cb9369f54d12e8"))
                            .clicked();
                    });
                });
            if decline {
                self.skip_version(version);
            } else if remind_later {
                self.remind_later(version, now_unix_secs());
            } else if install && open {
                let generation = crate::ui_dialogs::application_exit_generation(ctx);
                let (tx, rx) = mpsc::channel();
                let cancel_flag = Arc::new(AtomicBool::new(false));
                let worker_cancel = cancel_flag.clone();
                let ctx = ctx.clone();
                let portable = self.portable;
                match std::thread::Builder::new()
                    .name("batat-update-download".into())
                    .spawn(move || {
                        if worker_cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        let result = latest_update().and_then(|candidate| {
                            candidate.context(
                                "Selected release is no longer available on GitHub Releases.",
                            )
                        });
                        if worker_cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        match result {
                            Ok(candidate) if candidate.version != release.version => {
                                publish(&ctx, &tx, Event::Superseded(candidate));
                            }
                            Ok(candidate) => {
                                let result =
                                    prepare(&candidate, portable, &ctx, &tx, &worker_cancel);
                                if !worker_cancel.load(Ordering::Relaxed) {
                                    publish(&ctx, &tx, Event::Prepared(result));
                                }
                            }
                            Err(error) => publish(&ctx, &tx, Event::Prepared(Err(error))),
                        }
                    }) {
                    Ok(_) => {
                        self.worker = Some(rx);
                        self.worker_cancel = Some(cancel_flag);
                        self.preparing_generation = Some(generation);
                        self.progress = Some(0.0);
                    }
                    Err(error) => {
                        self.failed = true;
                        self.failure_detail = Some(error.to_string());
                    }
                }
            }
            self.confirm = open && !decline && !remind_later && !install;
        }
        if self.waiting_disconnect {
            let mut open = true;
            let mut cancel = false;
            let mut install = false;
            crate::ui_dialogs::Window::new(UPDATE_TITLE)
                .id(egui::Id::new("quasar-update-disconnect"))
                .default_width(420.0)
                .open(&mut open)
                .modal(true)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label(crate::i18n::text("msg.1945d0d27c429ea4"));
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        cancel = ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked();
                        install = crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.dc0de6b1dc5cf3af"),
                        )
                        .clicked();
                    });
                });
            if cancel || !open {
                self.cancel_pending();
            } else if install {
                self.waiting_disconnect = false;
            }
        }
        if self.failed || self.cancelled || self.manual_notice.is_some() {
            let screen = ctx.screen_rect();
            egui::Area::new(egui::Id::new("quasar-update-notice-backdrop"))
                .order(egui::Order::Foreground)
                .fixed_pos(screen.min)
                .movable(false)
                .fade_in(false)
                .show(ctx, |ui| {
                    let (rect, _) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
                    ui.painter()
                        .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(150));
                });

            let mut dismiss = ctx.input_mut(|input| {
                input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                    || input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
            });
            let max_card = if self.failure_detail.is_some() {
                560.0
            } else {
                440.0
            };
            let card_width = (screen.width() - 32.0).clamp(240.0, max_card);
            egui::Area::new(egui::Id::new("quasar-update-notice-card"))
                .order(egui::Order::Tooltip)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .movable(false)
                .fade_in(false)
                .show(ctx, |ui| {
                    egui::Frame::window(ui.style())
                        .inner_margin(16.0)
                        .show(ui, |ui| {
                            ui.set_width(card_width);
                            ui.horizontal(|ui| {
                                ui.strong(crate::i18n::text(UPDATE_TITLE));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if crate::ui_widgets::icon_button(
                                            ui,
                                            crate::ui_widgets::Icon::Close,
                                            crate::i18n::text("msg.db9cc7b22ffdf323"),
                                            false,
                                            true,
                                        )
                                        .clicked()
                                        {
                                            dismiss = true;
                                        }
                                    },
                                );
                            });
                            ui.separator();
                            ui.add_space(4.0);
                            if self.failed {
                                if let Some(directory) = &self.recovery {
                                    ui.add(
                                        egui::Label::new(crate::i18n::text(
                                            "msg.b23998989a319a48",
                                        ))
                                        .wrap(),
                                    );
                                    ui.add(egui::Label::new(directory).wrap());
                                } else {
                                    ui.add(
                                        egui::Label::new(crate::i18n::text(UPDATE_ERROR)).wrap(),
                                    );
                                }
                                if let Some(detail) = &self.failure_detail {
                                    ui.add_space(6.0);
                                    egui::Frame::none()
                                        .fill(ui.visuals().extreme_bg_color)
                                        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                                        .rounding(4.0)
                                        .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            egui::ScrollArea::vertical()
                                                .id_salt("quasar-update-failure-detail")
                                                .max_height(180.0)
                                                .show(ui, |ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            egui::RichText::new(detail)
                                                                .monospace()
                                                                .small()
                                                                .color(egui::Color32::LIGHT_RED),
                                                        )
                                                        .wrap()
                                                        .selectable(true),
                                                    );
                                                });
                                        });
                                }
                            } else if self.cancelled {
                                ui.add(
                                    egui::Label::new(crate::i18n::text(UPDATE_CANCELLED)).wrap(),
                                );
                            } else if let Some(notice) = &self.manual_notice {
                                let text = match notice {
                                    ManualNotice::Checking => {
                                        crate::i18n::text("msg.1049118a1425336e").to_owned()
                                    }
                                    ManualNotice::UpToDate => crate::tr_format!(
                                        "msg.6af13e5d3d654a0d",
                                        version = env!("QUASAR_RELEASE_VERSION")
                                    ),
                                    ManualNotice::Failed(detail) => {
                                        let base = crate::i18n::text("msg.1a5ebdb20fded0b8");
                                        match detail {
                                            Some(reason) if !reason.trim().is_empty() => {
                                                format!("{base}\n{reason}")
                                            }
                                            _ => base.to_owned(),
                                        }
                                    }
                                };
                                ui.add(egui::Label::new(text).wrap());
                            }
                            ui.add_space(8.0);
                            crate::ui_widgets::dialog_actions(ui, |ui| {
                                if crate::ui_widgets::primary_action(
                                    ui,
                                    crate::i18n::text("msg.dc0de6b1dc5cf3af"),
                                )
                                .clicked()
                                {
                                    dismiss = true;
                                }
                            });
                        });
                });
            if dismiss {
                self.failed = false;
                self.failure_detail = None;
                self.cancelled = false;
                self.recovery = None;
                self.manual_notice = None;
                self.manual_check = false;
            }
        }
    }
}
