pub(crate) fn describe(protocol: &str, original: &str) -> String {
    if original.is_empty() {
        return String::new();
    }
    if crate::i18n::Language::ALL.into_iter().any(|language| {
        let template = crate::i18n::text_in(language, "msg.b08006928a0ccf84");
        let prefix = template.replace("{protocol}", protocol);
        let generic_marker = template.replace("{protocol}", "");
        original.contains(&prefix)
            || (!generic_marker.trim().is_empty() && original.contains(&generic_marker))
    }) {
        return original.into();
    }
    let text = original.to_lowercase();
    let mut numbers = Vec::new();
    let trimmed = text.trim();
    let leading_digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if leading_digits > 0 && trimmed.as_bytes().get(leading_digits) != Some(&b'.') {
        if let Ok(number) = trimmed[..leading_digits].parse::<u32>() {
            numbers.push(number);
        }
    }
    for marker in [
        "код ",
        "код:",
        "code ",
        "code:",
        "código ",
        "código:",
        "代码 ",
        "代码:",
        "os error ",
        "reply ",
        "status ",
        "windows error ",
        "win32 error ",
        "вернул ",
        "response ",
    ] {
        for suffix in text.split(marker).skip(1) {
            if let Some(number) = suffix
                .trim_start_matches([' ', ':', '='])
                .split(|c: char| !c.is_ascii_digit())
                .next()
                .and_then(|s| s.parse::<u32>().ok())
            {
                numbers.push(number);
            }
        }
    }
    for sep in [": ", "："] {
        for (idx, _) in text.match_indices(sep) {
            let prefix = &text[..idx];
            let segment = prefix.rsplit([':', '：']).next().unwrap_or(prefix);
            let has_keyword = segment.contains("code")
                || segment.contains("код")
                || segment.contains("código")
                || segment.contains("代码");
            if has_keyword && !segment.bytes().any(|b| b.is_ascii_digit()) {
                let suffix = text[idx + sep.len()..].trim_start_matches([' ', ':', '=']);
                let digits_len = suffix.bytes().take_while(|b| b.is_ascii_digit()).count();
                let next_char = suffix[digits_len..].chars().next();
                let word_boundary =
                    next_char.is_none_or(|ch| ch != '_' && !ch.is_alphanumeric());
                if digits_len > 0 && word_boundary {
                    if let Ok(number) = suffix[..digits_len].parse::<u32>() {
                        numbers.push(number);
                    }
                }
            }
        }
    }
    let code = |n| numbers.contains(&n);
    if protocol == "SSH / SFTP" || protocol == "SSH" || protocol == "SFTP" {
        for (number, hint) in [
            (2, crate::i18n::text("msg.94ea4b91a25a6477")),
            (3, crate::i18n::text("msg.f13ace60e61eb169")),
            (4, crate::i18n::text("msg.053e94142fa0b947")),
            (5, crate::i18n::text("msg.4146350008a5b577")),
            (6, crate::i18n::text("msg.12eaccb666110278")),
            (7, crate::i18n::text("msg.4c558919b6b6b3ba")),
            (8, crate::i18n::text("msg.143bc7b0650072a7")),
            (9, crate::i18n::text("msg.57141730793b4957")),
            (10, crate::i18n::text("msg.f13ace60e61eb169")),
            (11, crate::i18n::text("msg.57141730793b4957")),
            (12, crate::i18n::text("msg.aff9cd22d07a7b83")),
            (13, crate::i18n::text("msg.aff9cd22d07a7b83")),
            (14, crate::i18n::text("msg.aff9cd22d07a7b83")),
            (15, crate::i18n::text("msg.2214a5cb431a9a7b")),
            (16, crate::i18n::text("msg.4146350008a5b577")),
            (17, crate::i18n::text("msg.4c558919b6b6b3ba")),
            (18, crate::i18n::text("msg.4c558919b6b6b3ba")),
            (19, crate::i18n::text("msg.143bc7b0650072a7")),
            (20, crate::i18n::text("msg.4146350008a5b577")),
            (21, crate::i18n::text("msg.94ea4b91a25a6477")),
            (22, crate::i18n::text("msg.57141730793b4957")),
            (23, crate::i18n::text("msg.f13ace60e61eb169")),
        ] {
            if text.contains(&format!("sftp({number})")) {
                return crate::tr_format!(
                    "msg.1c374a2fda904bbc",
                    hint = hint,
                    original = original,
                    protocol = protocol
                );
            }
        }
        if text.contains("failed getting banner") || text.contains("session(-2)") {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = crate::i18n::text("msg.07df6e382d222d43"),
                original = original,
                protocol = protocol
            );
        }
        if text.contains("session(-13)") {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = crate::i18n::text("msg.11f8dfcd1b50d76f"),
                original = original,
                protocol = protocol
            );
        }
        if text.contains("session(-15)") {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = crate::i18n::text("msg.156bece3200ebdb9"),
                original = original,
                protocol = protocol
            );
        }
        if text.contains("session(-20)")
            || text.contains("session(-21)")
            || text.contains("session(-22)")
            || text.contains("session(-23)")
            || text.contains("session(-24)")
            || text.contains("session(-25)")
            || text.contains("session(-26)")
            || text.contains("session(-27)")
        {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = crate::i18n::text("msg.5d517a149198f3a8"),
                original = original,
                protocol = protocol
            );
        }
        if text.contains("session(-30)") {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = crate::i18n::text("msg.6f11bebcbcb1829e"),
                original = original,
                protocol = protocol
            );
        }
        if text.contains("session(-36)") {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = crate::i18n::text("msg.e3b09224739cb983"),
                original = original,
                protocol = protocol
            );
        }
        if text.contains("session(-16)")
            || text.contains("session(-17)")
            || text.contains("session(-18)")
            || text.contains("session(-19)")
            || text.contains("session(-48)")
        {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = crate::i18n::text("msg.553faae10f4314ca"),
                original = original,
                protocol = protocol
            );
        }
        if text.contains("session(-4)")
            || text.contains("session(-5)")
            || text.contains("session(-8)")
            || text.contains("session(-40)")
            || text.contains("session(-51)")
        {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = crate::i18n::text("msg.7cca69456258643b"),
                original = original,
                protocol = protocol
            );
        }
        if text.contains("session(-9)") || text.contains("session(-37)") {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = crate::i18n::text("msg.277eca5b1057d762"),
                original = original,
                protocol = protocol
            );
        }
        if text.contains("session(-1)")
            || text.contains("session(-7)")
            || text.contains("session(-43)")
        {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = crate::i18n::text("msg.f6d7d9a5ac329a7b"),
                original = original,
                protocol = protocol
            );
        }
    }
    if text.contains("socks") {
        let socks_hint = if text.contains("not allowed") || code(2) {
            Some(crate::i18n::text("msg.fa87926df4f46ec5"))
        } else if text.contains("unreachable") || code(3) || code(4) {
            Some(crate::i18n::text("msg.67d062fb6e2ca308"))
        } else if text.contains("refused") || code(5) {
            Some(crate::i18n::text("msg.d3821ec49dec9aac"))
        } else if text.contains("ttl expired") || code(6) {
            Some(crate::i18n::text("msg.277eca5b1057d762"))
        } else if text.contains("auth") || code(407) {
            Some(crate::i18n::text("msg.93b26e8ce8569c2e"))
        } else {
            None
        };
        if let Some(hint) = socks_hint {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = hint,
                original = original,
                protocol = protocol
            );
        }
    }
    if matches!(protocol, "SMB / NFS" | "SMB" | "NFS") {
        for (marker, hint) in [
            ("nfs3err_noent", crate::i18n::text("msg.dc4b5bfb5b5e5f68")),
            ("nfs3err_acces", crate::i18n::text("msg.d4952cc990bf307b")),
            ("nfs3err_rofs", crate::i18n::text("msg.e1ceebdc778c4433")),
            ("nfs3err_stale", crate::i18n::text("msg.54baac047ad40f7f")),
            ("nfs3err_nospc", crate::i18n::text("msg.9cfcd4fe77424c2a")),
        ] {
            if text.contains(marker) {
                return crate::tr_format!(
                    "msg.1c374a2fda904bbc",
                    hint = hint,
                    original = original,
                    protocol = protocol
                );
            }
        }
        let smb_hint = if code(1326) || text.contains("logon_failure") {
            Some(crate::i18n::text("msg.cb4a4238238aae87"))
        } else if code(53) || code(67) {
            Some(crate::i18n::text("msg.10dd89bb7b61e918"))
        } else if code(1219) {
            Some(crate::i18n::text("msg.1c84057bba14a2e8"))
        } else if code(64) || code(121) {
            Some(crate::i18n::text("msg.a0f8e0fd86053de1"))
        } else if code(86) || code(1330) || code(1909) {
            Some(crate::i18n::text("msg.e86dd23254f5982d"))
        } else if code(5) || text.contains("access denied") {
            Some(crate::i18n::text("msg.cbcc766d79f504f3"))
        } else {
            None
        };
        if let Some(hint) = smb_hint {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = hint,
                original = original,
                protocol = protocol
            );
        }
    }
    if protocol == "RDP" {
        for (marker, hint) in [
            (
                "errinfo_idle_timeout",
                crate::i18n::text("msg.505f23961c40e67c"),
            ),
            (
                "errinfo_logon_timeout",
                crate::i18n::text("msg.d56a66e528b9cfd4"),
            ),
            ("errinfo_license", crate::i18n::text("msg.a2e29eb9620d1973")),
            (
                "errinfo_rpc_initiated_disconnect",
                crate::i18n::text("msg.5ff63cc3dcbae6b6"),
            ),
            (
                "errinfo_disconnected_by_otherconnection",
                crate::i18n::text("msg.5ff63cc3dcbae6b6"),
            ),
            (
                "errinfo_server_denied_connection",
                crate::i18n::text("msg.55720a135c10b1eb"),
            ),
            (
                "0x800759d8",
                crate::i18n::text("msg.55720a135c10b1eb"),
            ),
            (
                "0x800759db",
                crate::i18n::text("msg.55720a135c10b1eb"),
            ),
            (
                "errinfo_server_fresh_credentials_required",
                crate::i18n::text("msg.9926e02a099e8504"),
            ),
        ] {
            if text.contains(marker) {
                return crate::tr_format!(
                    "msg.1c374a2fda904bbc",
                    hint = hint,
                    original = original,
                    protocol = protocol
                );
            }
        }
    }
    if matches!(protocol, "FTP" | "FTP/FTPS") {
        let ftp_hint = if code(530) {
            Some(crate::i18n::text("msg.e6988474b2065bf0"))
        } else if code(425) || code(426) {
            Some(crate::i18n::text("msg.1f8949d8ae108ef2"))
        } else if code(332) || code(532) {
            Some(crate::i18n::text("msg.32ee41abf4a1234e"))
        } else if code(430) {
            Some(crate::i18n::text("msg.e17b99b94921c7c5"))
        } else if code(434) {
            Some(crate::i18n::text("msg.21dd473219873c5e"))
        } else if code(522) {
            Some(crate::i18n::text("msg.227833532f85f05f"))
        } else if code(534) || code(535) || code(536) || code(537) {
            Some(crate::i18n::text("msg.4c3271eb11e768cd"))
        } else if code(551) {
            Some(crate::i18n::text("msg.81eaa2e23f47692f"))
        } else if code(552) {
            Some(crate::i18n::text("msg.346a794476478eae"))
        } else if code(553) {
            Some(crate::i18n::text("msg.012eb008c72d496b"))
        } else if code(503) {
            Some(crate::i18n::text("msg.0021dd2cd896f753"))
        } else if code(550) {
            Some(crate::i18n::text("msg.1d9db54987cdd938"))
        } else if code(421) {
            Some(crate::i18n::text("msg.8060c6711571cc75"))
        } else if code(450) || code(451) || code(452) {
            Some(crate::i18n::text("msg.21a5e4bb2b1c6a23"))
        } else if code(500) || code(501) || code(502) || code(504) {
            Some(crate::i18n::text("msg.f8d15054d773f93b"))
        } else {
            None
        };
        if let Some(hint) = ftp_hint {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = hint,
                original = original,
                protocol = protocol
            );
        }
    }
    if protocol == "S3" {
        let s3_hint = if text.contains("signaturedoesnotmatch") {
            Some(crate::i18n::text("msg.00700629ea950e8f"))
        } else if text.contains("invalidaccesskeyid") {
            Some(crate::i18n::text("msg.7ae56bafd919b913"))
        } else if text.contains("expiredtoken") {
            Some(crate::i18n::text("msg.a95fe440020efa9a"))
        } else if text.contains("slowdown") || code(429) || code(503) {
            Some(crate::i18n::text("msg.fbc63794ee8453a8"))
        } else if text.contains("permanentredirect")
            || text.contains("authorizationheadermalformed")
        {
            Some(crate::i18n::text("msg.e85c544cfdc57edd"))
        } else if text.contains("requesttimetoolskewed") || text.contains("requesttimetooskewed") {
            Some(crate::i18n::text("msg.df9faa0641789f88"))
        } else if text.contains("nosuchkey") {
            Some(crate::i18n::text("msg.1bf908437cc3c48e"))
        } else if text.contains("nosuchbucket") {
            Some(crate::i18n::text("msg.d15220bfe3c30c9e"))
        } else if text.contains("accessdenied") || code(403) {
            Some(crate::i18n::text("msg.f744f622e1acb8fe"))
        } else {
            None
        };
        if let Some(hint) = s3_hint {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = hint,
                original = original,
                protocol = protocol
            );
        }
    }
    if protocol == "VNC" {
        let vnc_hint = if text.contains("too many") {
            Some(crate::i18n::text("msg.cc6e5f5d23580ac9"))
        } else if text.contains("unsupported") || text.contains("version") {
            Some(crate::i18n::text("msg.22c43179a0361cd9"))
        } else if text.contains("auth") || text.contains("password") || text.contains("security") {
            Some(crate::i18n::text("msg.c512116db6f60d5e"))
        } else {
            None
        };
        if let Some(hint) = vnc_hint {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = hint,
                original = original,
                protocol = protocol
            );
        }
    }
    if matches!(protocol, "Serial / Telnet / TCP" | "Serial")
        && !text.contains("broken pipe")
    {
        let serial_hint = if code(2) || code(3) {
            Some(crate::i18n::text("msg.8e08814a2d27f3e2"))
        } else if code(87) {
            Some(crate::i18n::text("msg.8876d0f9b316e4b9"))
        } else if code(5) || code(32) || text.contains("access denied") || text.contains("busy") {
            Some(crate::i18n::text("msg.9952cfdcf8e5e399"))
        } else {
            None
        };
        if let Some(hint) = serial_hint {
            return crate::tr_format!(
                "msg.1c374a2fda904bbc",
                hint = hint,
                original = original,
                protocol = protocol
            );
        }
    }
    let hint = if code(10061) || code(111) || text.contains("connection refused") {
        crate::i18n::text("msg.d3821ec49dec9aac")
    } else if code(10013) || code(10048) || code(98) || code(13) {
        crate::i18n::text("msg.fa87926df4f46ec5")
    } else if code(10053) || code(10052) || code(103) {
        crate::i18n::text("msg.eb39ba7862bb09a0")
    } else if code(10060) || code(110) || text.contains("timed out") || text.contains("timeout") {
        crate::i18n::text("msg.277eca5b1057d762")
    } else if code(11001)
        || text.contains("failed to lookup")
        || text.contains("name or service not known")
    {
        crate::i18n::text("msg.5954be468605e339")
    } else if code(10054)
        || code(104)
        || text.contains("connection reset")
        || text.contains("broken pipe")
    {
        crate::i18n::text("msg.f6d7d9a5ac329a7b")
    } else if code(10051)
        || code(10065)
        || code(101)
        || code(113)
        || text.contains("network is unreachable")
        || text.contains("no route to host")
    {
        crate::i18n::text("msg.67d062fb6e2ca308")
    } else if text.contains("certificate") || text.contains("сертификат") {
        crate::i18n::text("msg.9b58e9f297e4f227")
    } else if protocol == "S3" {
        crate::i18n::text("msg.a814dc43f48373a8")
    } else if matches!(protocol, "FTP" | "FTP/FTPS") {
        crate::i18n::text("msg.9d03c924d5485f0e")
    } else if matches!(protocol, "SMB / NFS" | "SMB" | "NFS") {
        crate::i18n::text("msg.c05e1e8ecef49a7a")
    } else if protocol == "RDP" {
        if text.contains("logon")
            || text.contains("credssp")
            || text.contains("authentication")
            || text.contains("0xc000006d")
        {
            crate::i18n::text("msg.9926e02a099e8504")
        } else {
            return original.into();
        }
    } else if protocol == "VNC" {
        crate::i18n::text("msg.6d7b362741271509")
    } else if matches!(protocol, "Serial / Telnet / TCP" | "Serial" | "Telnet" | "TCP") {
        crate::i18n::text("msg.283c6398ffd57a1e")
    } else if text.contains("authentication")
        || text.contains("auth fail")
        || text.contains("permission denied")
    {
        crate::i18n::text("msg.93b26e8ce8569c2e")
    } else if text.contains("host key") || text.contains("known_hosts") {
        crate::i18n::text("msg.c378ed39cbf19f19")
    } else {
        crate::i18n::text("msg.4f12b1c538cc6149")
    };
    crate::tr_format!(
        "msg.1c374a2fda904bbc",
        hint = hint,
        original = original,
        protocol = protocol
    )
}








