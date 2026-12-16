use crate::session::Session;
use anyhow::{ensure, Result};
use directories::BaseDirs;
use std::{
    collections::{BTreeSet, HashSet},
    fs::File,
    io::Read,
    path::{Component, Path, PathBuf},
};

pub const MAX_INCLUDE_DEPTH: usize = 8;
pub const MAX_INCLUDE_FILES: usize = 64;
const MAX_CONFIG_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_IMPORT_HOSTS: usize = 10_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProxyCommandArgv {
    pub program: String,
    pub args: Vec<String>,
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct HostConfig {
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_files: Vec<PathBuf>,
    pub proxy_jump: Option<String>,
    pub proxy_command: Option<ProxyCommandArgv>,
    pub forward_x11: Option<bool>,
    pub compression: Option<bool>,
    pub server_alive_interval: Option<u16>,
    pub remote_command: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkippedHost {
    pub alias: String,
    pub reason: String,
}

#[derive(Clone, Default)]
pub struct SshConfigImport {
    pub sessions: Vec<Session>,
    pub skipped: Vec<SkippedHost>,
    pub unsupported_fields: Vec<String>,
    pub security_partial_hosts: BTreeSet<String>,
    
    pub cycle_detected: bool,
}

#[allow(dead_code)]
pub type ImportReport = SshConfigImport;

#[derive(Default)]
struct ResolveFlags {
    hostname: bool,
    user: bool,
    port: bool,
    proxy_jump: bool,
    proxy_command: bool,
    forward_x11: bool,
    compression: bool,
    server_alive_interval: bool,
    remote_command: bool,
    security_partial: bool,
    shell_proxy_reason: Option<String>,
    unevaluable_match_reason: Option<String>,
}

#[derive(Default)]
struct IncludeBudget {
    files_read: usize,
    active_stack: Vec<PathBuf>,
    cycle_detected: bool,
}

enum ProxyCommandParse {
    NoneDirective,
    Safe(ProxyCommandArgv),
    ShellDependent(String),
}

pub fn default_config_path() -> Option<PathBuf> {
    BaseDirs::new().map(|base| base.home_dir().join(".ssh").join("config"))
}

pub fn lookup(alias: &str) -> HostConfig {
    let mut config = HostConfig::default();
    let mut flags = ResolveFlags::default();
    let mut budget = IncludeBudget::default();
    for path in files() {
        let base_dir = include_base_for(&path);
        apply_file_tree(
            &path,
            base_dir.as_deref(),
            alias,
            &mut config,
            &mut flags,
            &mut budget,
            0,
            None,
        );
    }
    config
}





pub fn import_file(path: &Path) -> Result<SshConfigImport> {
    let metadata = std::fs::metadata(path)?;
    ensure!(
        metadata.is_file() && metadata.len() <= MAX_CONFIG_FILE_BYTES,
        "{}",
        crate::i18n::text(
            "msg.1188cbcd04181274"
        )
    );
    let base_dir = include_base_for(path);
    let mut aliases = Vec::new();
    let mut seen_aliases = HashSet::new();
    let mut collect_budget = IncludeBudget::default();
    collect_hosts_from_file(
        path,
        base_dir.as_deref(),
        &mut aliases,
        &mut seen_aliases,
        &mut collect_budget,
        0,
    );
    let mut result = SshConfigImport {
        
        cycle_detected: collect_budget.cycle_detected,
        ..SshConfigImport::default()
    };
    let mut unsupported = BTreeSet::new();
    let mut resolved_entries = Vec::new();
    for alias in aliases.into_iter().take(MAX_IMPORT_HOSTS) {
        let mut config = HostConfig::default();
        let mut flags = ResolveFlags::default();
        let mut budget = IncludeBudget::default();
        apply_file_tree(
            path,
            base_dir.as_deref(),
            &alias,
            &mut config,
            &mut flags,
            &mut budget,
            0,
            Some(&mut unsupported),
        );
        result.cycle_detected |= budget.cycle_detected;
        resolved_entries.push((alias, config, flags));
    }
    finalize_imported_hosts(resolved_entries, &mut result);
    result.unsupported_fields = unsupported.into_iter().collect();
    Ok(result)
}



fn finalize_imported_hosts(
    resolved_entries: Vec<(String, HostConfig, ResolveFlags)>,
    result: &mut SshConfigImport,
) {
    let trust_store = crate::command_proxy::load_trust_store();
    finalize_imported_hosts_with_trust_store(resolved_entries, &trust_store, result);
}

fn finalize_imported_hosts_with_trust_store(
    resolved_entries: Vec<(String, HostConfig, ResolveFlags)>,
    trust_store: &crate::command_proxy::ProxyCommandTrustStore,
    result: &mut SshConfigImport,
) {
    let eligible_hops: Vec<(String, HostConfig)> = resolved_entries
        .iter()
        .filter(|(_, cfg, flags)| {
            flags.unevaluable_match_reason.is_none()
                && flags.shell_proxy_reason.is_none()
                && cfg.proxy_command.is_none()
        })
        .map(|(alias, cfg, _)| (alias.clone(), cfg.clone()))
        .collect();
    for (alias, config, flags) in resolved_entries {
        if flags.security_partial {
            result.security_partial_hosts.insert(alias.clone());
        }
        push_imported_host(&alias, config, flags, &eligible_hops, trust_store, result);
    }
}

fn normalize_proxy_jump_list(raw: &str) -> String {
    raw.split(',')
        .map(unquote_and_trim_hop)
        .filter(|hop| !hop.is_empty())
        .collect::<Vec<_>>()
        .join(",")
}

fn unquote_and_trim_hop(hop: &str) -> &str {
    let trimmed = hop.trim();
    trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| trimmed.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
        .unwrap_or(trimmed)
        .trim()
}

fn resolve_intra_config_proxy_jump(
    raw_jump: &str,
    eligible_hops: &[(String, HostConfig)],
) -> String {
    let mut visited = Vec::new();
    let mut resolved = Vec::new();
    expand_proxy_jump_hops(raw_jump, eligible_hops, &mut visited, &mut resolved);
    resolved.join(",")
}

fn expand_proxy_jump_hops(
    raw_jump: &str,
    eligible_hops: &[(String, HostConfig)],
    visited: &mut Vec<String>,
    out: &mut Vec<String>,
) {
    for raw_hop in raw_jump.split(',') {
        let hop = unquote_and_trim_hop(raw_hop);
        if hop.is_empty() || out.len() >= 8 {
            continue;
        }
        let clean = hop.strip_prefix("ssh://").unwrap_or(hop);
        let (explicit_user, address) = match clean.rsplit_once('@') {
            Some((u, addr)) => (Some(u.trim()), addr.trim()),
            None => (None, clean.trim()),
        };
        if address.starts_with('[') || address.parse::<std::net::Ipv6Addr>().is_ok() {
            out.push(hop.to_owned());
            continue;
        }
        let (hop_host, explicit_port) = match address.split_once(':') {
            Some((h, p)) => (h.trim(), Some(p.trim())),
            None => (address, None),
        };
        let Some((matched_alias, hop_cfg)) = eligible_hops
            .iter()
            .find(|(alias, _)| alias.eq_ignore_ascii_case(hop_host))
        else {
            out.push(format_jump_hop(explicit_user, hop_host, explicit_port));
            continue;
        };
        let visit_key = matched_alias.to_ascii_lowercase();
        if visited.contains(&visit_key) {
            out.push(format_jump_hop(explicit_user, hop_host, explicit_port));
            continue;
        }
        visited.push(visit_key);
        if let Some(parent_jump) = hop_cfg.proxy_jump.as_deref() {
            expand_proxy_jump_hops(parent_jump, eligible_hops, visited, out);
        }
        if out.len() < 8 {
            let target_host = hop_cfg.hostname.as_deref().unwrap_or(hop_host);
            let target_user = explicit_user
                .filter(|u| !u.is_empty())
                .or_else(|| hop_cfg.user.as_deref().filter(|u| !u.is_empty()));
            let owned_port = match explicit_port.filter(|p| !p.is_empty()) {
                Some(p) => Some(p.to_owned()),
                None => hop_cfg
                    .port
                    .filter(|&p| p != 0 && p != 22)
                    .map(|p| p.to_string()),
            };
            out.push(format_jump_hop(
                target_user,
                target_host,
                owned_port.as_deref(),
            ));
        }
        visited.pop();
    }
}

fn format_jump_hop(user: Option<&str>, host: &str, port: Option<&str>) -> String {
    let bare = host.trim();
    let formatted_host = if !bare.starts_with('[') && bare.parse::<std::net::Ipv6Addr>().is_ok() {
        format!("[{bare}]")
    } else {
        bare.to_owned()
    };
    let mut out = String::new();
    if let Some(u) = user.filter(|u| !u.is_empty()) {
        out.push_str(u);
        out.push('@');
    }
    out.push_str(&formatted_host);
    if let Some(p) = port.filter(|p| !p.is_empty()) {
        out.push(':');
        out.push_str(p);
    }
    out
}

fn push_imported_host(
    alias: &str,
    config: HostConfig,
    flags: ResolveFlags,
    eligible_hops: &[(String, HostConfig)],
    trust_store: &crate::command_proxy::ProxyCommandTrustStore,
    result: &mut SshConfigImport,
) {
    if let Some(reason) = flags.unevaluable_match_reason {
        result.skipped.push(SkippedHost {
            alias: alias.to_owned(),
            reason,
        });
        return;
    }
    if let Some(reason) = flags.shell_proxy_reason {
        result.skipped.push(SkippedHost {
            alias: alias.to_owned(),
            reason,
        });
        return;
    }
    let host = config.hostname.unwrap_or_else(|| alias.to_owned());
    let mut session = Session {
        name: alias.to_owned(),
        host,
        port: config.port.unwrap_or(22),
        user: config.user.unwrap_or_default(),
        key: config
            .identity_files
            .first()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        jump: String::new(),
        x11: config.forward_x11.unwrap_or(false),
        compression: config.compression.unwrap_or(false),
        keepalive_seconds: config.server_alive_interval.unwrap_or(0),
        remote_command: config.remote_command.unwrap_or_default(),
        ..Session::default()
    };
    if let Some(jump) = config.proxy_jump {
        session.jump = resolve_intra_config_proxy_jump(&jump, eligible_hops);
    } else if let Some(argv) = config.proxy_command {
        let token_error = crate::command_proxy::validate_proxy_token(&session.host)
            .and_then(|()| crate::command_proxy::validate_proxy_token(alias))
            .and_then(|()| crate::command_proxy::validate_proxy_port(session.port))
            .and_then(|()| {
                if session.user.is_empty() {
                    Ok(())
                } else {
                    crate::command_proxy::validate_proxy_token(&session.user)
                }
            })
            .err();
        if let Some(err) = token_error {
            result.skipped.push(SkippedHost {
                alias: alias.to_owned(),
                reason: format!("ProxyCommand rejected unsafe token: {err}"),
            });
            return;
        }
        match convert_proxy_command_to_route(&argv) {
            Some(ConvertedRoute::Jump(jump)) => {
                session.jump = resolve_intra_config_proxy_jump(&jump, eligible_hops);
            }
            Some(ConvertedRoute::Proxy(proxy)) => {
                session.file_proxy = Some(proxy);
                session.terminal_proxy = true;
            }
            None => {
                let policy = crate::enterprise_policy::current();
                if crate::command_proxy::is_trusted_external_proxy(
                    &argv.program,
                    &argv.args,
                    trust_store,
                    &policy,
                ) {
                    match crate::command_proxy::expand_proxy_args(
                        &argv.args,
                        &session.host,
                        alias,
                        session.port,
                        &session.user,
                    ) {
                        Ok(expanded) => {
                            let escaped_args: Vec<String> =
                                expanded.into_iter().map(|a| a.replace('%', "%%")).collect();
                            session.file_proxy = Some(crate::ssh_proxy::Proxy {
                                kind: crate::ssh_proxy::Kind::LocalCommand,
                                program: argv.program.clone(),
                                arguments: escaped_args,
                                ..Default::default()
                            });
                            session.terminal_proxy = true;
                        }
                        Err(err) => {
                            result.skipped.push(SkippedHost {
                                alias: alias.to_owned(),
                                reason: format!("ProxyCommand rejected unsafe token: {err}"),
                            });
                            return;
                        }
                    }
                } else {
                    let reason = if crate::command_proxy::is_supported_external_proxy_program(
                        &argv.program,
                    ) && !crate::command_proxy::external_proxy_commands_allowed_by_policy(&policy)
                    {
                        format!(
                            "ProxyCommand '{}' is blocked by enterprise policy",
                            argv.program
                        )
                    } else {
                        format!(
                            "ProxyCommand '{}' requires external executable and cannot be imported without bypassing route",
                            argv.program
                        )
                    };
                    result.skipped.push(SkippedHost {
                        alias: alias.to_owned(),
                        reason,
                    });
                    return;
                }
            }
        }
    }
    result.sessions.push(session);
}

enum ConvertedRoute {
    Jump(String),
    Proxy(crate::ssh_proxy::Proxy),
}

fn convert_proxy_command_to_route(argv: &ProxyCommandArgv) -> Option<ConvertedRoute> {
    let base = Path::new(&argv.program)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&argv.program)
        .to_ascii_lowercase();
    let base = base.strip_suffix(".exe").unwrap_or(&base);
    if base == "ssh" {
        return convert_ssh_w_proxy(&argv.args).map(ConvertedRoute::Jump);
    }
    if matches!(base, "nc" | "ncat" | "connect") {
        return convert_nc_proxy(&argv.args).map(ConvertedRoute::Proxy);
    }
    None
}

fn convert_ssh_w_proxy(args: &[String]) -> Option<String> {
    let mut idx = 0usize;
    let mut saw_stdio_forward = false;
    let mut port: Option<u16> = None;
    let mut user: Option<String> = None;
    let mut destination: Option<String> = None;
    while idx < args.len() {
        let arg = &args[idx];
        if arg == "-W" {
            let target = args.get(idx + 1)?;
            if target != "%h:%p" && target != "[%h]:%p" {
                return None;
            }
            saw_stdio_forward = true;
            idx += 2;
        } else if let Some(rest) = arg.strip_prefix("-W") {
            if rest != "%h:%p" && rest != "[%h]:%p" {
                return None;
            }
            saw_stdio_forward = true;
            idx += 1;
        } else if arg == "-p" {
            let value = args.get(idx + 1)?.parse::<u16>().ok().filter(|&p| p > 0)?;
            port = Some(value);
            idx += 2;
        } else if let Some(rest) = arg.strip_prefix("-p") {
            let value = rest.parse::<u16>().ok().filter(|&p| p > 0)?;
            port = Some(value);
            idx += 1;
        } else if arg == "-l" {
            user = Some(args.get(idx + 1)?.clone());
            idx += 2;
        } else if let Some(rest) = arg.strip_prefix("-l") {
            user = Some(rest.to_owned());
            idx += 1;
        } else if arg == "-q" || arg == "-4" || arg == "-6" {
            idx += 1;
        } else if arg.starts_with('-') {
            return None;
        } else {
            if destination.is_some() {
                return None;
            }
            destination = Some(arg.clone());
            idx += 1;
        }
    }
    if !saw_stdio_forward {
        return None;
    }
    let mut dest = destination?;
    if !dest.contains('@') {
        if let Some(u) = user {
            dest = format!("{u}@{dest}");
        }
    }
    if let Some(p) = port {
        let host_part = dest.rsplit_once('@').map(|(_, h)| h).unwrap_or(&dest);
        if !host_part.contains(':') {
            dest = format!("{dest}:{p}");
        }
    }
    Some(dest)
}

fn convert_nc_proxy(args: &[String]) -> Option<crate::ssh_proxy::Proxy> {
    let mut kind: Option<crate::ssh_proxy::Kind> = None;
    let mut endpoint: Option<String> = None;
    let mut idx = 0usize;
    while idx < args.len() {
        let arg = &args[idx];
        if arg == "-X" {
            let mode = args.get(idx + 1)?.to_ascii_lowercase();
            kind = match mode.as_str() {
                "5" | "socks5" => Some(crate::ssh_proxy::Kind::Socks5),
                "4" | "socks4" => Some(crate::ssh_proxy::Kind::Socks4),
                "connect" | "http" => Some(crate::ssh_proxy::Kind::Http),
                _ => return None,
            };
            idx += 2;
        } else if arg == "--proxy-type" {
            let mode = args.get(idx + 1)?.to_ascii_lowercase();
            kind = match mode.as_str() {
                "socks5" => Some(crate::ssh_proxy::Kind::Socks5),
                "socks4" => Some(crate::ssh_proxy::Kind::Socks4),
                "http" => Some(crate::ssh_proxy::Kind::Http),
                _ => return None,
            };
            idx += 2;
        } else if arg == "-x" || arg == "--proxy" {
            endpoint = Some(args.get(idx + 1)?.clone());
            idx += 2;
        } else if arg == "%h" || arg == "%p" {
            idx += 1;
        } else {
            return None;
        }
    }
    let kind = kind?;
    let endpoint = endpoint?;
    let (host, port_str) = endpoint.rsplit_once(':')?;
    let port = port_str.parse::<u16>().ok().filter(|&p| p > 0)?;
    if host.is_empty() {
        return None;
    }
    Some(crate::ssh_proxy::Proxy {
        kind,
        host: host.trim_matches(['[', ']']).to_owned(),
        port,
        ..Default::default()
    })
}

fn files() -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Some(base) = BaseDirs::new() {
        files.push(base.home_dir().join(".ssh").join("config"));
    }
    #[cfg(unix)]
    files.push(PathBuf::from("/etc/ssh/ssh_config"));
    #[cfg(windows)]
    if let Some(program_data) = std::env::var_os("ProgramData") {
        files.push(PathBuf::from(program_data).join("ssh").join("ssh_config"));
    }
    files
}

fn include_base_for(path: &Path) -> Option<PathBuf> {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .or_else(|| BaseDirs::new().map(|b| b.home_dir().join(".ssh")))
}

fn read_bounded_text(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_FILE_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_CONFIG_FILE_BYTES {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn canonical_or_owned(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn collect_hosts_from_file(
    path: &Path,
    base_dir: Option<&Path>,
    aliases: &mut Vec<String>,
    seen_aliases: &mut HashSet<String>,
    budget: &mut IncludeBudget,
    depth: usize,
) {
    if depth > MAX_INCLUDE_DEPTH || budget.files_read >= MAX_INCLUDE_FILES {
        return;
    }
    let key = canonical_or_owned(path);
    if budget.active_stack.iter().any(|existing| existing == &key) {
        budget.cycle_detected = true;
        return;
    }
    let Some(text) = read_bounded_text(path) else {
        return;
    };
    budget.files_read += 1;
    budget.active_stack.push(key);
    let next_base = base_dir.or_else(|| path.parent());
    collect_hosts_from_text(&text, next_base, aliases, seen_aliases, budget, depth);
    budget.active_stack.pop();
}

fn collect_hosts_from_text(
    text: &str,
    base_dir: Option<&Path>,
    aliases: &mut Vec<String>,
    seen_aliases: &mut HashSet<String>,
    budget: &mut IncludeBudget,
    depth: usize,
) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for line in text.lines() {
        let line = strip_comment(line).trim();
        if line.is_empty() {
            continue;
        }
        let (keyword, value) = split_keyword_value(line);
        match keyword.to_ascii_lowercase().as_str() {
            "host" => {
                for pattern in split_config_args(value) {
                    if is_concrete_host_pattern(&pattern) {
                        let lower = pattern.to_ascii_lowercase();
                        if seen_aliases.insert(lower) {
                            aliases.push(pattern);
                        }
                    }
                }
            }
            "include" if depth < MAX_INCLUDE_DEPTH => {
                for pattern in split_config_args(value) {
                    for included in expand_include_pattern(&pattern, base_dir) {
                        collect_hosts_from_file(
                            &included,
                            base_dir,
                            aliases,
                            seen_aliases,
                            budget,
                            depth + 1,
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

fn is_concrete_host_pattern(pattern: &str) -> bool {
    !pattern.is_empty()
        && !pattern.starts_with('!')
        && !pattern.contains(['*', '?'])
        && !pattern.chars().any(|ch| ch.is_control() || ch.is_whitespace())
}

#[allow(clippy::too_many_arguments)]
fn apply_file_tree(
    path: &Path,
    base_dir: Option<&Path>,
    alias: &str,
    config: &mut HostConfig,
    flags: &mut ResolveFlags,
    budget: &mut IncludeBudget,
    depth: usize,
    mut unsupported: Option<&mut BTreeSet<String>>,
) {
    if depth > MAX_INCLUDE_DEPTH || budget.files_read >= MAX_INCLUDE_FILES {
        return;
    }
    let key = canonical_or_owned(path);
    if budget.active_stack.iter().any(|existing| existing == &key) {
        budget.cycle_detected = true;
        return;
    }
    let Some(text) = read_bounded_text(path) else {
        return;
    };
    budget.files_read += 1;
    budget.active_stack.push(key);
    let next_base = base_dir.or_else(|| path.parent());
    apply_text_tree(
        &text,
        next_base,
        alias,
        config,
        flags,
        budget,
        depth,
        unsupported.as_deref_mut(),
    );
    budget.active_stack.pop();
}

#[allow(clippy::too_many_arguments)]
fn apply_text_tree(
    text: &str,
    base_dir: Option<&Path>,
    alias: &str,
    config: &mut HostConfig,
    flags: &mut ResolveFlags,
    budget: &mut IncludeBudget,
    depth: usize,
    mut unsupported: Option<&mut BTreeSet<String>>,
) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut active = true;
    let mut in_unevaluable_match: Option<String> = None;
    for line in text.lines() {
        let line = strip_comment(line).trim();
        if line.is_empty() {
            continue;
        }
        let (keyword, value) = split_keyword_value(line);
        let lower = keyword.to_ascii_lowercase();
        match lower.as_str() {
            "host" => {
                active = matches_patterns(value, alias);
                in_unevaluable_match = None;
            }
            "match" => match evaluate_match_block(value, alias, config.hostname.as_deref()) {
                MatchOutcome::Active => {
                    active = true;
                    in_unevaluable_match = None;
                }
                MatchOutcome::Inactive => {
                    active = false;
                    in_unevaluable_match = None;
                }
                MatchOutcome::Unevaluable(reason) => {
                    active = false;
                    in_unevaluable_match = Some(reason);
                }
            },
            "include" => {
                if let Some(reason) = &in_unevaluable_match {
                    if flags.unevaluable_match_reason.is_none() {
                        flags.unevaluable_match_reason = Some(reason.clone());
                    }
                    continue;
                }
                if active && depth < MAX_INCLUDE_DEPTH {
                    for pattern in split_config_args(value) {
                        for included in expand_include_pattern(&pattern, base_dir) {
                            apply_file_tree(
                                &included,
                                base_dir,
                                alias,
                                config,
                                flags,
                                budget,
                                depth + 1,
                                unsupported.as_deref_mut(),
                            );
                        }
                    }
                }
            }
            _ => {
                if let Some(reason) = &in_unevaluable_match {
                    if is_routing_or_auth_directive(&lower)
                        && flags.unevaluable_match_reason.is_none()
                    {
                        flags.unevaluable_match_reason = Some(reason.clone());
                    }
                    continue;
                }
                if !active {
                    continue;
                }
                apply_directive(
                    &lower,
                    keyword,
                    value,
                    alias,
                    config,
                    flags,
                    unsupported.as_deref_mut(),
                );
            }
        }
    }
}

fn is_routing_or_auth_directive(keyword_lower: &str) -> bool {
    matches!(
        keyword_lower,
        "hostname"
            | "port"
            | "user"
            | "proxyjump"
            | "proxycommand"
            | "identityfile"
            | "remotecommand"
    )
}

enum MatchOutcome {
    Active,
    Inactive,
    Unevaluable(String),
}

fn evaluate_match_block(
    criteria: &str,
    alias: &str,
    resolved_hostname: Option<&str>,
) -> MatchOutcome {
    let tokens = split_config_args(criteria);
    if tokens.is_empty() {
        return MatchOutcome::Unevaluable(
            "Skipped because unevaluable 'Match' block may alter routing or bastion".into(),
        );
    }
    let mut idx = 0usize;
    let mut has_unevaluable = false;
    let mut unevaluable_kind = String::new();
    let mut host_filter_matched = true;
    while idx < tokens.len() {
        let raw = &tokens[idx];
        let (negated, key) = match raw.strip_prefix('!') {
            Some(rest) => (true, rest.to_ascii_lowercase()),
            None => (false, raw.to_ascii_lowercase()),
        };
        match key.as_str() {
            "all" => {
                if negated {
                    host_filter_matched = false;
                }
                idx += 1;
            }
            "canonical" | "final" => {
                has_unevaluable = true;
                if unevaluable_kind.is_empty() {
                    unevaluable_kind = key;
                }
                idx += 1;
            }
            "host" | "originalhost" => {
                if let Some(pattern_list) = tokens.get(idx + 1) {
                    let matched = if key == "host" {
                        resolved_hostname
                            .is_some_and(|host| matches_comma_patterns(pattern_list, host))
                            || matches_comma_patterns(pattern_list, alias)
                    } else {
                        matches_comma_patterns(pattern_list, alias)
                    };
                    let effective = if negated { !matched } else { matched };
                    if !effective {
                        host_filter_matched = false;
                    }
                    idx += 2;
                } else {
                    has_unevaluable = true;
                    if unevaluable_kind.is_empty() {
                        unevaluable_kind = key;
                    }
                    idx += 1;
                }
            }
            "exec" => {
                has_unevaluable = true;
                unevaluable_kind = "exec".into();
                idx += 2;
            }
            "user" | "localuser" | "localnetwork" | "tagged" => {
                has_unevaluable = true;
                if unevaluable_kind.is_empty() {
                    unevaluable_kind = key;
                }
                idx += 2;
            }
            _ => {
                has_unevaluable = true;
                if unevaluable_kind.is_empty() {
                    unevaluable_kind = key;
                }
                idx += 1;
            }
        }
    }
    if !host_filter_matched {
        MatchOutcome::Inactive
    } else if has_unevaluable {
        MatchOutcome::Unevaluable(format!(
            "Skipped because unevaluable 'Match {unevaluable_kind}' block may alter routing or bastion"
        ))
    } else {
        MatchOutcome::Active
    }
}

fn matches_comma_patterns(patterns: &str, alias: &str) -> bool {
    let mut matched = false;
    for pattern in patterns.split(',') {
        let pattern = pattern.trim();
        if pattern.is_empty() {
            continue;
        }
        if let Some(negative) = pattern.strip_prefix('!') {
            if wildcard(negative, alias) {
                return false;
            }
        } else if wildcard(pattern, alias) {
            matched = true;
        }
    }
    matched
}

fn is_security_partial_directive(keyword_lower: &str, value: &str) -> bool {
    if keyword_lower == "proxycommand" {
        let trimmed = value.trim();
        return !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("none");
    }
    matches!(
        keyword_lower,
        "stricthostkeychecking"
            | "hostkeyalias"
            | "identitiesonly"
            | "identityagent"
            | "certificatefile"
            | "userknownhostsfile"
            | "globalknownhostsfile"
            | "checkhostip"
            | "verifyhostkeydns"
            | "gssapiauthentication"
            | "gssapidelegatecredentials"
            | "forwardagent"
    )
}

fn apply_directive(
    keyword_lower: &str,
    original_keyword: &str,
    value: &str,
    alias: &str,
    config: &mut HostConfig,
    flags: &mut ResolveFlags,
    unsupported: Option<&mut BTreeSet<String>>,
) {
    if is_security_partial_directive(keyword_lower, value) {
        flags.security_partial = true;
    }
    match keyword_lower {
        "hostname" if !flags.hostname => {
            if let Some(value) = first_value(value) {
                config.hostname = Some(expand_hostname_tokens(&value, alias));
                flags.hostname = true;
            }
        }
        "user" if !flags.user => {
            if let Some(value) = first_value(value) {
                config.user = Some(value);
                flags.user = true;
            }
        }
        "port" if !flags.port => {
            if let Some(value) = first_value(value).and_then(|value| value.parse::<u16>().ok()) {
                if value != 0 {
                    config.port = Some(value);
                    flags.port = true;
                }
            }
        }
        "identityfile" => {
            if let Some(value) = first_value(value) {
                let expanded = crate::ssh_session_info::expand_user_path(&expand_hostname_tokens(
                    &value, alias,
                ));
                if !config.identity_files.contains(&expanded) {
                    config.identity_files.push(expanded);
                }
            }
        }
        "proxyjump" if !flags.proxy_jump => {
            if let Some(value) = first_value(value) {
                if !value.eq_ignore_ascii_case("none") {
                    let normalized = normalize_proxy_jump_list(&value);
                    if !normalized.is_empty() {
                        config.proxy_jump = Some(normalized);
                    }
                }
                flags.proxy_jump = true;
            }
        }
        "proxycommand" if !flags.proxy_command => {
            match parse_safe_proxy_command(value) {
                ProxyCommandParse::NoneDirective => {
                    flags.proxy_command = true;
                }
                ProxyCommandParse::Safe(argv) => {
                    config.proxy_command = Some(argv);
                    flags.proxy_command = true;
                }
                ProxyCommandParse::ShellDependent(reason) => {
                    flags.shell_proxy_reason = Some(reason);
                    flags.proxy_command = true;
                }
            }
        }
        "forwardx11" if !flags.forward_x11 => {
            if let Some(parsed) = parse_yes_no(value) {
                config.forward_x11 = Some(parsed);
                flags.forward_x11 = true;
            }
        }
        "compression" if !flags.compression => {
            if let Some(parsed) = parse_yes_no(value) {
                config.compression = Some(parsed);
                flags.compression = true;
            }
        }
        "serveraliveinterval" if !flags.server_alive_interval => {
            if let Some(secs) = first_value(value).and_then(|v| v.parse::<u16>().ok()) {
                config.server_alive_interval = Some(secs);
                flags.server_alive_interval = true;
            }
        }
        "remotecommand" if !flags.remote_command => {
            if let Some(value) = first_value(value) {
                if !value.eq_ignore_ascii_case("none") {
                    config.remote_command = Some(value);
                }
                flags.remote_command = true;
            }
        }
        "hostname" | "user" | "port" | "proxyjump" | "proxycommand" | "forwardx11"
        | "compression" | "serveraliveinterval" | "remotecommand" => {}
        _ => {
            if let Some(set) = unsupported {
                set.insert(original_keyword.to_owned());
            }
        }
    }
}

fn parse_yes_no(value: &str) -> Option<bool> {
    match first_value(value)?.to_ascii_lowercase().as_str() {
        "yes" | "true" | "1" => Some(true),
        "no" | "false" | "0" => Some(false),
        _ => None,
    }
}

fn parse_safe_proxy_command(raw: &str) -> ProxyCommandParse {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return ProxyCommandParse::NoneDirective;
    }
    if trimmed.chars().any(|ch| {
        ch.is_control()
            || crate::paste_guard::is_bidi_override(ch)
            || crate::paste_guard::is_zero_width(ch)
    }) {
        return ProxyCommandParse::ShellDependent(
            "ProxyCommand contains control or hidden characters".into(),
        );
    }
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = trimmed.chars().peekable();
    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else if q == '"' && ch == '\\' {
                if let Some(next) = chars.next() {
                    current.push(next);
                } else {
                    return ProxyCommandParse::ShellDependent(
                        "ProxyCommand has unterminated escape".into(),
                    );
                }
            } else if q == '"' && matches!(ch, '$' | '`') {
                return ProxyCommandParse::ShellDependent(
                    "ProxyCommand uses shell expansion".into(),
                );
            } else {
                current.push(ch);
            }
        } else {
            match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    in_token = true;
                }
                '|' | ';' | '&' | '`' | '$' | '>' | '<' | '(' | ')' | '{' | '}' => {
                    return ProxyCommandParse::ShellDependent(
                        "ProxyCommand uses shell-dependent syntax".into(),
                    );
                }
                c if c.is_whitespace() => {
                    if in_token {
                        args.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                }
                _ => {
                    current.push(ch);
                    in_token = true;
                }
            }
        }
    }
    if quote.is_some() {
        return ProxyCommandParse::ShellDependent("ProxyCommand has unterminated quote".into());
    }
    if in_token {
        args.push(current);
    }
    if args.is_empty() {
        return ProxyCommandParse::NoneDirective;
    }
    let program = args.remove(0);
    let prog_name = Path::new(&program)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&program)
        .to_ascii_lowercase();
    if matches!(
        prog_name.as_str(),
        "sh" | "bash"
            | "zsh"
            | "dash"
            | "fish"
            | "ksh"
            | "csh"
            | "tcsh"
            | "cmd"
            | "cmd.exe"
            | "powershell"
            | "powershell.exe"
            | "pwsh"
            | "pwsh.exe"
    ) {
        return ProxyCommandParse::ShellDependent(format!(
            "ProxyCommand invokes shell interpreter '{program}'"
        ));
    }
    ProxyCommandParse::Safe(ProxyCommandArgv { program, args })
}

fn expand_include_pattern(pattern: &str, base_dir: Option<&Path>) -> Vec<PathBuf> {
    let trimmed = pattern.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Vec::new();
    }
    let expanded = if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        crate::ssh_session_info::expand_user_path(trimmed)
    } else {
        let p = PathBuf::from(trimmed);
        if p.is_absolute() {
            p
        } else if let Some(base) = base_dir {
            base.join(p)
        } else if let Some(dirs) = BaseDirs::new() {
            dirs.home_dir().join(".ssh").join(p)
        } else {
            p
        }
    };
    expand_glob_path(&expanded)
}

fn expand_glob_path(path: &Path) -> Vec<PathBuf> {
    let mut prefix = PathBuf::new();
    let mut remaining: Vec<String> = Vec::new();
    let mut saw_glob = false;
    for comp in path.components() {
        if !saw_glob {
            match comp {
                Component::Normal(seg) => {
                    let s = seg.to_string_lossy();
                    if s.contains(['*', '?']) {
                        saw_glob = true;
                        remaining.push(s.into_owned());
                    } else {
                        prefix.push(seg);
                    }
                }
                other => prefix.push(other.as_os_str()),
            }
        } else if let Component::Normal(seg) = comp {
            remaining.push(seg.to_string_lossy().into_owned());
        } else if matches!(comp, Component::ParentDir) {
            return Vec::new();
        }
    }
    if !saw_glob {
        return if prefix.is_file() {
            vec![prefix]
        } else {
            Vec::new()
        };
    }
    let mut current = vec![prefix];
    for seg_pattern in &remaining {
        let mut next = Vec::new();
        for dir in &current {
            if seg_pattern.contains(['*', '?']) {
                let Ok(entries) = std::fs::read_dir(dir) else {
                    continue;
                };
                let mut matched_children = Vec::new();
                for entry in entries.flatten() {
                    let name = entry.file_name();
                    let name_str = name.to_string_lossy();
                    if wildcard_path_component(seg_pattern, &name_str) {
                        matched_children.push(entry.path());
                    }
                }
                matched_children.sort();
                next.extend(matched_children);
            } else {
                let candidate = dir.join(seg_pattern);
                if candidate.exists() {
                    next.push(candidate);
                }
            }
            if next.len() >= MAX_INCLUDE_FILES * 2 {
                break;
            }
        }
        current = next;
    }
    current.retain(|p| p.is_file());
    current.sort();
    current
}

fn wildcard_path_component(pattern: &str, name: &str) -> bool {
    #[cfg(windows)]
    {
        wildcard(pattern, name)
    }
    #[cfg(not(windows))]
    {
        wildcard_case_sensitive(pattern, name)
    }
}

#[cfg(not(windows))]
fn wildcard_case_sensitive(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    wildcard_chars(&pattern, &text)
}

fn split_keyword_value(line: &str) -> (&str, &str) {
    match line
        .char_indices()
        .find(|&(_, character)| character.is_whitespace() || character == '=')
    {
        Some((index, character)) => (
            &line[..index],
            line[index + character.len_utf8()..]
                .trim_start_matches(|c: char| c.is_whitespace() || c == '=')
                .trim(),
        ),
        None => (line, ""),
    }
}

fn split_config_args(value: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut in_token = false;
    for ch in value.chars() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
            in_token = true;
        } else if ch.is_whitespace() {
            if in_token {
                args.push(std::mem::take(&mut current));
                in_token = false;
            }
        } else {
            current.push(ch);
            in_token = true;
        }
    }
    if in_token {
        args.push(current);
    }
    args
}

fn expand_hostname_tokens(template: &str, alias: &str) -> String {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars();
    while let Some(ch) = chars.next() {
        if ch != '%' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('h') => out.push_str(alias),
            Some('%') => out.push('%'),
            Some(other) => {
                out.push('%');
                out.push(other);
            }
            None => out.push('%'),
        }
    }
    out
}

fn strip_comment(line: &str) -> &str {
    let mut quote = None;
    for (index, character) in line.char_indices() {
        match character {
            '"' | '\'' if quote == Some(character) => quote = None,
            '"' | '\'' if quote.is_none() => quote = Some(character),
            '#' if quote.is_none() => return &line[..index],
            _ => {}
        }
    }
    line
}

fn first_value(value: &str) -> Option<String> {
    let value = value.trim();
    let value = match value
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    {
        Some(inner) => inner,
        None => value,
    };
    let value = value.trim();
    (!value.is_empty() && !value.chars().any(char::is_control)).then(|| value.to_owned())
}

fn matches_patterns(patterns: &str, alias: &str) -> bool {
    let mut matched = false;
    for pattern in patterns.split_whitespace() {
        if let Some(negative) = pattern.strip_prefix('!') {
            if wildcard(negative, alias) {
                return false;
            }
        } else if wildcard(pattern, alias) {
            matched = true;
        }
    }
    matched
}

fn wildcard(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.to_ascii_lowercase().chars().collect();
    let text: Vec<char> = text.to_ascii_lowercase().chars().collect();
    wildcard_chars(&pattern, &text)
}

fn wildcard_chars(pattern: &[char], text: &[char]) -> bool {
    let (mut p, mut t) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, t));
            p += 1;
        } else if let Some((star_p, star_t)) = star {
            p = star_p + 1;
            t = star_t + 1;
            star = Some((star_p, star_t + 1));
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}


