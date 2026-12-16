use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenDecision {
    AllowSystemApp,
    RedirectToSafeTextEditor(PathBuf),
    Block(&'static str),
}

const BLOCKED_EXTENSIONS: &[&str] = &[
    "exe",
    "msi",
    "lnk",
    "bat",
    "cmd",
    "ps1",
    "psm1",
    "psd1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "chm",
    "xll",
    "pyz",
    "pyw",
    "desktop",
    "kdelnk",
    "appimage",
    "com",
    "scr",
    "pif",
    "hta",
    "cpl",
    "msc",
    "reg",
    "url",
    "scf",
    "jar",
    "dll",
    "ocx",
    "sys",
    "drv",
];

const SCRIPT_EXTENSIONS: &[&str] = &[
    "py",
    "sh",
    "bash",
    "zsh",
    "ksh",
    "csh",
    "fish",
    "rb",
    "pl",
    "pm",
    "php",
    "lua",
    "awk",
    "ts",
    "mjs",
    "cjs",
];

const TEXT_EXTENSIONS: &[&str] = &[
    "txt",
    "log",
    "md",
    "markdown",
    "json",
    "jsonc",
    "yaml",
    "yml",
    "toml",
    "ini",
    "cfg",
    "conf",
    "env",
    "csv",
    "tsv",
    "xml",
    "html",
    "htm",
    "css",
    "scss",
    "sql",
    "rs",
    "c",
    "h",
    "cc",
    "cpp",
    "hpp",
    "go",
    "java",
    "kt",
    "cs",
    "swift",
    "diff",
    "patch",
    "service",
    "socket",
    "timer",
    "dockerfile",
    "makefile",
];

const DANGEROUS_HANDLERS: &[&str] = &[
    "wscript",
    "cscript",
    "mshta",
    "powershell",
    "pwsh",
    "python",
    "python3",
    "pythonw",
    "node",
    "rundll32",
    "cmd",
    "regsvr32",
    "msiexec",
    "sh",
    "bash",
];

pub fn safe_text_editor_path() -> PathBuf {
    #[cfg(windows)]
    {
        let root = std::env::var_os("SystemRoot")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        root.join("System32").join("notepad.exe")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("builtin://remote-editor")
    }
}

fn sanitize_basename(filename: &str) -> Option<String> {
    if filename.is_empty() || filename.contains('\0') {
        return None;
    }
    let base = filename
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or(filename);
    let trimmed = base.trim_end_matches(|c: char| c == '.' || c.is_ascii_whitespace());
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return None;
    }
    Some(trimmed.to_owned())
}

fn extract_lowercase_extension(sanitized_name: &str) -> Option<String> {
    let (_, ext) = sanitized_name.rsplit_once('.')?;
    let ext = ext.trim();
    if ext.is_empty() {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

fn has_ntfs_ads_colon(sanitized_name: &str) -> bool {
    sanitized_name.contains(':')
}

fn is_blocked_extension(ext: &str) -> bool {
    BLOCKED_EXTENSIONS.contains(&ext)
}

fn is_script_extension(ext: &str) -> bool {
    SCRIPT_EXTENSIONS.contains(&ext)
}

fn is_text_or_script_extension(ext: &str) -> bool {
    TEXT_EXTENSIONS.contains(&ext) || SCRIPT_EXTENSIONS.contains(&ext)
}

fn extract_handler_stem(handler: &str) -> Option<String> {
    let trimmed = handler.trim();
    if trimmed.is_empty() {
        return None;
    }
    let token = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or(rest)
    } else if let Some(pos) = trimmed.to_ascii_lowercase().find(".exe") {
        &trimmed[..pos + 4]
    } else {
        trimmed.split_whitespace().next().unwrap_or(trimmed)
    };
    let basename = token
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or(token)
        .trim_matches('"')
        .to_ascii_lowercase();
    let stem = basename
        .strip_suffix(".exe")
        .or_else(|| basename.strip_suffix(".com"))
        .or_else(|| basename.strip_suffix(".bat"))
        .or_else(|| basename.strip_suffix(".cmd"))
        .unwrap_or(&basename);
    if stem.is_empty() {
        None
    } else {
        Some(stem.to_owned())
    }
}

pub fn is_dangerous_handler(handler: &str) -> bool {
    extract_handler_stem(handler)
        .map(|stem| {
            DANGEROUS_HANDLERS.contains(&stem.as_str())
                || stem.starts_with("python3.")
                || stem.starts_with("python2.")
        })
        .unwrap_or(false)
}

pub fn classify_handler_decision(
    ext: Option<&str>,
    handler: Option<&str>,
    safe_editor: PathBuf,
) -> OpenDecision {
    if let Some(h) = handler {
        if is_dangerous_handler(h) {
            return match ext {
                Some(e) if is_text_or_script_extension(e) => {
                    OpenDecision::RedirectToSafeTextEditor(safe_editor)
                }
                None => OpenDecision::RedirectToSafeTextEditor(safe_editor),
                _ => OpenDecision::Block("dangerous_system_handler"),
            };
        }
    }
    if let Some(e) = ext {
        if is_script_extension(e) {
            return OpenDecision::RedirectToSafeTextEditor(safe_editor);
        }
    }
    OpenDecision::AllowSystemApp
}

#[cfg(windows)]
#[link(name = "shlwapi")]
extern "system" {
    fn AssocQueryStringW(
        flags: u32,
        str_kind: i32,
        psz_assoc: *const u16,
        psz_extra: *const u16,
        psz_out: *mut u16,
        pcch_out: *mut u32,
    ) -> i32;
}

#[cfg(windows)]
fn query_windows_assoc_kind(ext: &str, str_kind: i32) -> Option<String> {
    const ASSOCF_INIT_IGNOREUNKNOWN: u32 = 0x0000_0400;
    let assoc_wide: Vec<u16> = format!(".{ext}\0").encode_utf16().collect();
    let mut len: u32 = 0;
    // SAFETY: `assoc_wide` is a valid NUL-terminated UTF-16 string; `psz_out` is null to query required buffer length.
    let _ = unsafe {
        AssocQueryStringW(
            ASSOCF_INIT_IGNOREUNKNOWN,
            str_kind,
            assoc_wide.as_ptr(),
            std::ptr::null(),
            std::ptr::null_mut(),
            &mut len,
        )
    };
    if len == 0 || len > 4096 {
        return None;
    }
    let mut buf = vec![0u16; len as usize];
    // SAFETY: `buf` has capacity `len` UTF-16 code units matching `pcch_out`; `assoc_wide` is NUL-terminated.
    let hr = unsafe {
        AssocQueryStringW(
            ASSOCF_INIT_IGNOREUNKNOWN,
            str_kind,
            assoc_wide.as_ptr(),
            std::ptr::null(),
            buf.as_mut_ptr(),
            &mut len,
        )
    };
    if hr < 0 {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let value = String::from_utf16_lossy(&buf[..end]).trim().to_owned();
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

#[cfg(windows)]
fn query_system_association(ext: &str) -> Option<String> {
    const ASSOCSTR_COMMAND: i32 = 1;
    const ASSOCSTR_EXECUTABLE: i32 = 2;
    query_windows_assoc_kind(ext, ASSOCSTR_EXECUTABLE)
        .or_else(|| query_windows_assoc_kind(ext, ASSOCSTR_COMMAND))
}

#[cfg(not(windows))]
fn query_system_association(_ext: &str) -> Option<String> {
    None
}

fn check_single_name_block(name: &str) -> Result<Option<String>, &'static str> {
    let sanitized = sanitize_basename(name).ok_or("invalid_filename")?;
    if has_ntfs_ads_colon(&sanitized) {
        return Err("blocked_alternate_data_stream");
    }
    let ext = extract_lowercase_extension(&sanitized);
    if let Some(ref e) = ext {
        if is_blocked_extension(e) {
            return Err("blocked_executable_or_container");
        }
    }
    Ok(ext)
}

pub fn decide_remote_open(filename: &str, local_temp_path: &Path) -> OpenDecision {
    let ext = match check_single_name_block(filename) {
        Ok(ext) => ext,
        Err(reason) => return OpenDecision::Block(reason),
    };
    if let Some(local_name) = local_temp_path.file_name().and_then(|n| n.to_str()) {
        if let Err(reason) = check_single_name_block(local_name) {
            return OpenDecision::Block(reason);
        }
    }
    let handler = ext.as_deref().and_then(query_system_association);
    classify_handler_decision(ext.as_deref(), handler.as_deref(), safe_text_editor_path())
}


