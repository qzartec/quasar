use anyhow::{ensure, Result};
use std::path::PathBuf;
fn require_absent(paths: &[PathBuf]) -> Result<()> {
    for path in paths {
        match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) => anyhow::bail!(crate::i18n::text("msg.5f27b1634d62adc1")),
            Err(_) => anyhow::bail!(crate::i18n::text("msg.fd7079b96a506479")),
        }
    }
    Ok(())
}
pub fn claude_local_policy_absent() -> Result<()> {
    #[cfg(windows)]
    {
        let mut roots = vec![PathBuf::from(r"C:\Program Files\ClaudeCode")];
        if let Some(p) = std::env::var_os("ProgramFiles") {
            let p = PathBuf::from(p).join("ClaudeCode");
            if !roots.contains(&p) {
                roots.push(p);
            }
        }
        let paths: Vec<_> = roots
            .iter()
            .flat_map(|root| {
                [
                    root.join("managed-settings.json"),
                    root.join("managed-settings.d"),
                    root.join("managed-mcp.json"),
                ]
            })
            .collect();
        require_absent(&paths)?;
        registry_absent()?;
    }
    #[cfg(target_os = "macos")]
    {
        require_absent(&[
            PathBuf::from("/Library/Application Support/ClaudeCode/managed-settings.json"),
            PathBuf::from("/Library/Application Support/ClaudeCode/managed-settings.d"),
            PathBuf::from("/Library/Application Support/ClaudeCode/managed-mcp.json"),
            PathBuf::from("/Library/Managed Preferences/com.anthropic.claudecode.plist"),
        ])?;
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        require_absent(&[
            PathBuf::from("/etc/claude-code/managed-settings.json"),
            PathBuf::from("/etc/claude-code/managed-settings.d"),
            PathBuf::from("/etc/claude-code/managed-mcp.json"),
        ])?;
    }
    Ok(())
}
#[cfg(windows)]
fn registry_absent() -> Result<()> {
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::*,
    };
    let path: Vec<u16> = "SOFTWARE\\Policies\\ClaudeCode\0".encode_utf16().collect();
    let name: Vec<u16> = "Settings\0".encode_utf16().collect();
    for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            unsafe {
                let mut key = std::ptr::null_mut();
                let status =
                    RegOpenKeyExW(root, path.as_ptr(), 0, KEY_QUERY_VALUE | view, &mut key);
                if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
                    continue;
                }
                ensure!(
                    status == ERROR_SUCCESS,
                    crate::i18n::text("msg.7755e5958610c96f")
                );
                let mut size = 0;
                let status = RegQueryValueExW(
                    key,
                    name.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    &mut size,
                );
                RegCloseKey(key);
                ensure!(
                    status == ERROR_FILE_NOT_FOUND,
                    crate::i18n::text("msg.90aa51b1365e635c")
                );
            }
        }
    }
    Ok(())
}
pub fn validate_version(provider: super::Provider, bytes: &[u8]) -> Result<(u32, u32, u32)> {
    ensure!(
        bytes.len() <= 4096,
        crate::i18n::text("msg.aa2064b791c744e0")
    );
    let text = std::str::from_utf8(bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.4a5c98721e75a9dc")))?;
    let versions: Vec<_> = text
        .split_whitespace()
        .filter_map(|s| {
            let s = s
                .trim_matches(|c: char| matches!(c, '(' | ')' | ',' | ';'))
                .trim_start_matches('v');
            let parts: Vec<_> = s.split('.').collect();
            if parts.len() != 3 {
                return None;
            }
            Some((
                parts[0].parse::<u32>().ok()?,
                parts[1].parse::<u32>().ok()?,
                parts[2].parse::<u32>().ok()?,
            ))
        })
        .collect();
    ensure!(
        versions.len() == 1,
        crate::i18n::text("msg.7aadab841fd323b0")
    );
    let version = versions[0];
    let minimum = match provider {
        super::Provider::ClaudeCli => (2, 1, 314),
        super::Provider::CodexCli => (0, 167, 2),
        super::Provider::GrokCli => (1, 0, 77),
        _ => anyhow::bail!(crate::i18n::text("msg.682cdd9796eb9b1d")),
    };
    ensure!(
        version >= minimum,
        crate::i18n::text("msg.5cd3ee925e206d68")
    );
    Ok(version)
}

