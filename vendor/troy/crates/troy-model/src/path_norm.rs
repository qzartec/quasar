use crate::diagnostics::RichErrorCode;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowsPathKind<'a> {
    ExtendedUnc { server_and_share_tail: &'a str },
    ExtendedDrive { drive_letter: u8, path_tail: &'a str },
    ExtendedVolumeGuid { guid_and_tail: &'a str },
    BlockedDeviceNamespace { raw: &'a str },
    MalformedExtendedEmpty,
    StandardUnc { server_and_share_tail: &'a str },
    StandardLocalOrRelative { raw: &'a str },
}

#[inline]
const fn is_win_sep(b: u8) -> bool {
    b == b'\\' || b == b'/'
}

#[must_use]
pub fn classify_windows_path_bytes(raw: &str) -> WindowsPathKind<'_> {
    let b = raw.as_bytes();
    if b.len() >= 4 && is_win_sep(b[0]) && is_win_sep(b[1]) && b[2] == b'.' && is_win_sep(b[3]) {
        return WindowsPathKind::BlockedDeviceNamespace { raw };
    }
    if b.len() >= 4 && is_win_sep(b[0]) && is_win_sep(b[1]) && b[2] == b'?' && is_win_sep(b[3]) {
        let rest = &raw[4..];
        let rb = rest.as_bytes();
        if rb.is_empty() {
            return WindowsPathKind::MalformedExtendedEmpty;
        }
        if rb.len() >= 4 && rb[..3].eq_ignore_ascii_case(b"unc") && is_win_sep(rb[3]) {
            return WindowsPathKind::ExtendedUnc {
                server_and_share_tail: &rest[4..],
            };
        }
        if rb.len() >= 2
            && rb[0].is_ascii_alphabetic()
            && rb[1] == b':'
            && (rb.len() == 2 || is_win_sep(rb[2]))
        {
            return WindowsPathKind::ExtendedDrive {
                drive_letter: rb[0],
                path_tail: rest,
            };
        }
        if rb.len() >= 8 && rb[..7].eq_ignore_ascii_case(b"volume{") {
            if let Some(close_pos) = rest.find('}') {
                let after = rb.get(close_pos + 1).copied();
                if after.is_none() || after.is_some_and(is_win_sep) {
                    return WindowsPathKind::ExtendedVolumeGuid {
                        guid_and_tail: rest,
                    };
                }
            }
        }
        return WindowsPathKind::BlockedDeviceNamespace { raw };
    }
    if b.len() >= 2 && is_win_sep(b[0]) && is_win_sep(b[1]) {
        return WindowsPathKind::StandardUnc {
            server_and_share_tail: &raw[2..],
        };
    }
    WindowsPathKind::StandardLocalOrRelative { raw }
}

#[must_use]
pub fn is_blocked_windows_device_path(raw: &str) -> bool {
    matches!(
        classify_windows_path_bytes(raw),
        WindowsPathKind::BlockedDeviceNamespace { .. } | WindowsPathKind::MalformedExtendedEmpty
    )
}

pub fn strip_windows_verbatim_prefix(raw: &str) -> Result<String, RichErrorCode> {
    match classify_windows_path_bytes(raw) {
        WindowsPathKind::ExtendedUnc {
            server_and_share_tail,
        } => Ok(format!("\\\\{server_and_share_tail}")),
        WindowsPathKind::ExtendedDrive { path_tail, .. } => Ok(path_tail.to_string()),
        WindowsPathKind::ExtendedVolumeGuid { guid_and_tail } => Ok(guid_and_tail.to_string()),
        WindowsPathKind::BlockedDeviceNamespace { .. } => {
            Err(RichErrorCode::DeviceNamespaceBlocked)
        }
        WindowsPathKind::MalformedExtendedEmpty => Err(RichErrorCode::InvalidPathSyntax),
        WindowsPathKind::StandardUnc { .. } | WindowsPathKind::StandardLocalOrRelative { .. } => {
            Ok(raw.to_string())
        }
    }
}

#[must_use]
pub fn extract_unc_share_root_safe(raw: &str) -> Option<String> {
    let tail = match classify_windows_path_bytes(raw) {
        WindowsPathKind::ExtendedUnc {
            server_and_share_tail,
        }
        | WindowsPathKind::StandardUnc {
            server_and_share_tail,
        } => server_and_share_tail,
        _ => return None,
    };
    let mut parts = tail.split(['\\', '/']).filter(|s| !s.is_empty());
    let server = parts.next()?;
    let share = parts.next()?;
    if server == "." || server == ".." || share == "." || share == ".." {
        return None;
    }
    Some(format!("\\\\{server}\\{share}"))
}

#[must_use]
pub fn has_windows_drive_prefix(segment: &str) -> bool {
    let b = segment.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

#[must_use]
pub fn is_safe_path_segment(segment: &str, posix_style: bool) -> bool {
    if segment.is_empty() || segment == "." || segment == ".." {
        return false;
    }
    if segment.bytes().any(|b| b == 0 || b == b'/') {
        return false;
    }
    if !posix_style && (segment.bytes().any(|b| b == b'\\' || b == b':') || has_windows_drive_prefix(segment)) {
        return false;
    }
    true
}

#[must_use]
pub fn sanitize_path_segment(segment: &str, posix_style: bool) -> Option<String> {
    let trimmed = if posix_style {
        segment.trim_matches('/')
    } else {
        segment.trim_matches(|c| c == '/' || c == '\\')
    };
    if is_safe_path_segment(trimmed, posix_style) {
        Some(trimmed.to_string())
    } else {
        None
    }
}

#[must_use]
pub fn split_relative_path_segments(raw: &str, posix_style: bool) -> Vec<String> {
    let mut stack: Vec<String> = Vec::new();
    let iter = if posix_style {
        raw.split('/').collect::<Vec<_>>()
    } else {
        raw.split(['/', '\\']).collect::<Vec<_>>()
    };

    for part in iter {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            stack.pop();
            continue;
        }
        if part.bytes().any(|b| b == 0) {
            continue;
        }
        if !posix_style && (has_windows_drive_prefix(part) || part.contains(':')) {
            continue;
        }
        stack.push(part.to_string());
    }
    stack
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_handles_non_ascii_verbatim_paths_without_panicking() {
        for path in [
            r"\\?\D:\Фото\альбом.jpg",
            r"\\?\C:\Папка",
            r"\\?\E:\备份\データ",
            r"\\?\aБВ",
        ] {
            let kind = classify_windows_path_bytes(path);
            if path.starts_with(r"\\?\aБВ") {
                assert!(matches!(kind, WindowsPathKind::BlockedDeviceNamespace { .. }));
            } else {
                assert!(matches!(kind, WindowsPathKind::ExtendedDrive { .. }));
            }
        }

        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\D:\Фото\альбом.jpg"),
            Ok(r"D:\Фото\альбом.jpg".to_string())
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\UNC\nas\Фото\img.png"),
            Ok(r"\\nas\Фото\img.png".to_string())
        );
    }

    #[test]
    fn classify_blocks_device_namespaces_and_malformed_empty() {
        for blocked in [
            r"\\.\C:",
            r"\\.\PhysicalDrive0",
            r"\\?\GLOBALROOT\Device\HarddiskVolume1",
            r"\\?\PhysicalDrive0",
            r"\\?\pipe\troy-helper",
            r"\\?\Volume{bad",
            r"\\?\Volume{1234}extra",
        ] {
            assert!(
                is_blocked_windows_device_path(blocked),
                "expected blocked: {blocked}"
            );
            assert_eq!(
                strip_windows_verbatim_prefix(blocked),
                Err(RichErrorCode::DeviceNamespaceBlocked)
            );
        }

        assert_eq!(
            classify_windows_path_bytes(r"\\?\"),
            WindowsPathKind::MalformedExtendedEmpty
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\"),
            Err(RichErrorCode::InvalidPathSyntax)
        );
    }

    #[test]
    fn classify_accepts_volume_guid_and_standard_unc() {
        let guid = r"\\?\Volume{12345678-1234-1234-1234-123456789abc}\Users";
        assert!(matches!(
            classify_windows_path_bytes(guid),
            WindowsPathKind::ExtendedVolumeGuid { .. }
        ));
        assert_eq!(
            strip_windows_verbatim_prefix(guid),
            Ok(r"Volume{12345678-1234-1234-1234-123456789abc}\Users".to_string())
        );

        assert_eq!(
            extract_unc_share_root_safe(r"\\nas\media\movies\a.mkv"),
            Some(r"\\nas\media".to_string())
        );
        assert_eq!(
            extract_unc_share_root_safe(r"\\?\UNC\nas\media\movies"),
            Some(r"\\nas\media".to_string())
        );
        assert_eq!(extract_unc_share_root_safe(r"\\?\D:\Фото"), None);
        assert_eq!(extract_unc_share_root_safe(r"\\?\GLOBALROOT\a\b"), None);
        assert_eq!(extract_unc_share_root_safe(r"\\.\pipe\test"), None);
        assert_eq!(extract_unc_share_root_safe(r"\\..\share"), None);
        assert_eq!(
            strip_windows_verbatim_prefix(r"C:\Users\Alice"),
            Ok(r"C:\Users\Alice".to_string())
        );
    }

    #[test]
    fn segment_sanitization_blocks_traversal_and_preserves_posix_backslash() {
        assert!(!is_safe_path_segment("", true));
        assert!(!is_safe_path_segment(".", true));
        assert!(!is_safe_path_segment("..", true));
        assert!(!is_safe_path_segment("a/b", true));
        assert!(!is_safe_path_segment("a\0b", true));
        assert!(is_safe_path_segment(r"backup\2026", true));
        assert!(!is_safe_path_segment(r"backup\2026", false));
        assert!(!is_safe_path_segment("D:", false));
        assert!(!is_safe_path_segment("file:ads", false));
        assert!(is_safe_path_segment("report.pdf", false));

        assert_eq!(
            sanitize_path_segment(r"/backup\2026/", true),
            Some(r"backup\2026".to_string())
        );
        assert_eq!(sanitize_path_segment("../etc", true), None);
        assert_eq!(sanitize_path_segment("C:", false), None);

        assert_eq!(
            split_relative_path_segments(r"a/backup\2026/../c", true),
            vec!["a".to_string(), "c".to_string()]
        );
        assert_eq!(
            split_relative_path_segments("../../../etc/passwd", true),
            vec!["etc".to_string(), "passwd".to_string()]
        );
        assert_eq!(
            split_relative_path_segments(r"C:\sub\..\keep\file.txt", false),
            vec!["keep".to_string(), "file.txt".to_string()]
        );
    }
}
