use anyhow::{bail, Context, Result};
use std::{ffi::OsString, path::PathBuf};

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub enum Action {
    Focus,
    Terminal,
    SshProfile(String),
    ConnectionLink(String),
    Folder(PathBuf),
    Settings,
    Setup,
    Downgrade,
    Image(PathBuf),
    LocalPorts,
    Calculator,
    Browser(String),
}

#[derive(Default)]
pub struct Startup {
    pub portable: bool,
    pub temporary: bool,
    pub new_window: bool,
    pub action: Option<Action>,
    pub ctl: Option<crate::runtime_ctl::CtlCommand>,
    pub mcp: bool,
    pub mcp_guide: bool,
    pub mcp_ctl_dir: Option<PathBuf>,
}

pub fn parse_ctl_command(
    arguments: &mut impl Iterator<Item = OsString>,
) -> Result<crate::runtime_ctl::CtlCommand> {
    use crate::runtime_ctl::CtlCommand;

    let sub = arguments
        .next()
        .and_then(|value| value.into_string().ok())
        .context("Missing ctl subcommand.")?;

    let next_str = |iter: &mut dyn Iterator<Item = OsString>, label: &str| -> Result<String> {
        iter.next()
            .and_then(|value| value.into_string().ok())
            .filter(|value| !value.is_empty())
            .with_context(|| format!("Missing value for {label}."))
    };

    let inline_val = |raw: &str, prefix: &str, label: &str| -> Option<Result<String>> {
        let rest = raw.strip_prefix(prefix)?;
        if rest.is_empty() {
            Some(Err(anyhow::anyhow!("Missing value for {label}.")))
        } else {
            Some(Ok(rest.to_owned()))
        }
    };

    let ensure_non_empty = |value: String, label: &str| -> Result<String> {
        anyhow::ensure!(
            !value.trim().is_empty() && !value.contains('\0'),
            "Invalid value for {label}."
        );
        Ok(value)
    };

    let parse_positive_usize = |raw: &str, label: &str| -> Result<usize> {
        let value: usize = raw
            .parse()
            .with_context(|| format!("Invalid integer value for {label}: {raw}"))?;
        anyhow::ensure!(value > 0, "Value for {label} must be greater than zero.");
        Ok(value)
    };

    match sub.as_str() {
        "list-tabs" => {
            let mut json = false;
            for arg in arguments {
                if arg == "--json" {
                    json = true;
                } else {
                    bail!("Unknown ctl list-tabs option: {}", arg.to_string_lossy());
                }
            }
            Ok(CtlCommand::ListTabs { json })
        }
        "new-tab" => {
            let mut cwd = None;
            let mut ssh = None;
            while let Some(arg) = arguments.next() {
                match arg.to_str() {
                    Some("--cwd") => cwd = Some(next_str(arguments, "--cwd")?),
                    Some("--ssh") => ssh = Some(next_str(arguments, "--ssh")?),
                    Some(raw) if raw.starts_with("--cwd=") => {
                        cwd = Some(inline_val(raw, "--cwd=", "--cwd").unwrap()?);
                    }
                    Some(raw) if raw.starts_with("--ssh=") => {
                        ssh = Some(inline_val(raw, "--ssh=", "--ssh").unwrap()?);
                    }
                    _ => bail!("Unknown ctl new-tab option: {}", arg.to_string_lossy()),
                }
            }
            Ok(CtlCommand::NewTab { cwd, ssh })
        }
        "split" => {
            let mut direction = None;
            let mut cwd = None;
            let mut tab = None;
            while let Some(arg) = arguments.next() {
                match arg.to_str() {
                    Some("--direction") => direction = Some(next_str(arguments, "--direction")?),
                    Some("--cwd") => cwd = Some(next_str(arguments, "--cwd")?),
                    Some("--tab") => tab = Some(next_str(arguments, "--tab")?),
                    Some(raw) if raw.starts_with("--direction=") => {
                        direction = Some(inline_val(raw, "--direction=", "--direction").unwrap()?);
                    }
                    Some(raw) if raw.starts_with("--cwd=") => {
                        cwd = Some(inline_val(raw, "--cwd=", "--cwd").unwrap()?);
                    }
                    Some(raw) if raw.starts_with("--tab=") => {
                        tab = Some(inline_val(raw, "--tab=", "--tab").unwrap()?);
                    }
                    Some(pos) if !pos.starts_with('-') && direction.is_none() => {
                        direction = Some(pos.to_owned());
                    }
                    _ => bail!("Unknown ctl split option: {}", arg.to_string_lossy()),
                }
            }
            let direction = direction
                .unwrap_or_else(|| "horizontal".to_owned())
                .to_ascii_lowercase();
            anyhow::ensure!(
                matches!(
                    direction.as_str(),
                    "horizontal" | "vertical" | "left" | "right" | "up" | "down"
                ),
                "Unsupported split direction: {direction}"
            );
            Ok(CtlCommand::Split {
                direction,
                cwd,
                tab,
            })
        }
        "focus" => {
            let mut tab = None;
            while let Some(arg) = arguments.next() {
                match arg.to_str() {
                    Some("--tab") => tab = Some(next_str(arguments, "--tab")?),
                    Some(raw) if raw.starts_with("--tab=") => {
                        tab = Some(inline_val(raw, "--tab=", "--tab").unwrap()?);
                    }
                    Some(pos) if !pos.starts_with('-') && tab.is_none() => {
                        tab = Some(pos.to_owned());
                    }
                    _ => bail!("Unknown ctl focus option: {}", arg.to_string_lossy()),
                }
            }
            let tab = tab.context("Missing target tab for ctl focus.")?;
            Ok(CtlCommand::Focus { tab })
        }
        "notify" => {
            let mut message: Option<String> = None;
            let mut explicit_message = false;
            let mut tab = None;
            while let Some(arg) = arguments.next() {
                match arg.to_str() {
                    Some("--message") => {
                        message = Some(next_str(arguments, "--message")?);
                        explicit_message = true;
                    }
                    Some("--tab") => tab = Some(next_str(arguments, "--tab")?),
                    Some(raw) if raw.starts_with("--message=") => {
                        message = Some(inline_val(raw, "--message=", "--message").unwrap()?);
                        explicit_message = true;
                    }
                    Some(raw) if raw.starts_with("--tab=") => {
                        tab = Some(inline_val(raw, "--tab=", "--tab").unwrap()?);
                    }
                    Some(pos) if !pos.starts_with('-') && !explicit_message => {
                        match &mut message {
                            Some(existing) => {
                                existing.push(' ');
                                existing.push_str(pos);
                            }
                            None => message = Some(pos.to_owned()),
                        }
                    }
                    _ => bail!("Unknown ctl notify option: {}", arg.to_string_lossy()),
                }
            }
            let message = message
                .filter(|value| !value.trim().is_empty())
                .context("Missing message for ctl notify.")?;
            Ok(CtlCommand::Notify { message, tab })
        }
        "paste" => {
            let mut tab = None;
            let mut text = None;
            while let Some(arg) = arguments.next() {
                match arg.to_str() {
                    Some("--tab") => tab = Some(next_str(arguments, "--tab")?),
                    Some("--text") => text = Some(next_str(arguments, "--text")?),
                    Some(raw) if raw.starts_with("--tab=") => {
                        tab = Some(inline_val(raw, "--tab=", "--tab").unwrap()?);
                    }
                    Some(raw) if raw.starts_with("--text=") => {
                        text = Some(inline_val(raw, "--text=", "--text").unwrap()?);
                    }
                    Some(pos) if !pos.starts_with('-') && tab.is_none() => {
                        tab = Some(pos.to_owned());
                    }
                    Some(pos) if !pos.starts_with('-') && text.is_none() => {
                        text = Some(pos.to_owned());
                    }
                    _ => bail!("Unknown ctl paste option: {}", arg.to_string_lossy()),
                }
            }
            let tab = tab.context("Missing target tab for ctl paste.")?;
            let text = text.context("Missing text for ctl paste.")?;
            Ok(CtlCommand::Paste { tab, text })
        }
        "snapshot" => {
            if let Some(arg) = arguments.next() {
                bail!("Unknown ctl snapshot option: {}", arg.to_string_lossy());
            }
            Ok(CtlCommand::WorkspaceSnapshot)
        }
        "read-screen" => {
            let mut tab = None;
            let mut max_chars = None;
            while let Some(arg) = arguments.next() {
                match arg.to_str() {
                    Some("--tab") => {
                        tab = Some(ensure_non_empty(next_str(arguments, "--tab")?, "--tab")?);
                    }
                    Some("--max-chars") => {
                        let raw = next_str(arguments, "--max-chars")?;
                        max_chars = Some(parse_positive_usize(&raw, "--max-chars")?);
                    }
                    Some(raw) if raw.starts_with("--tab=") => {
                        tab = Some(ensure_non_empty(
                            inline_val(raw, "--tab=", "--tab").unwrap()?,
                            "--tab",
                        )?);
                    }
                    Some(raw) if raw.starts_with("--max-chars=") => {
                        let val = inline_val(raw, "--max-chars=", "--max-chars").unwrap()?;
                        max_chars = Some(parse_positive_usize(&val, "--max-chars")?);
                    }
                    Some(pos) if !pos.starts_with('-') && tab.is_none() => {
                        tab = Some(ensure_non_empty(pos.to_owned(), "tab")?);
                    }
                    _ => bail!("Unknown ctl read-screen option: {}", arg.to_string_lossy()),
                }
            }
            let tab = tab.context("Missing target tab for ctl read-screen.")?;
            Ok(CtlCommand::ReadScreen { tab, max_chars })
        }
        "list-blocks" => {
            let mut tab = None;
            let mut limit = None;
            while let Some(arg) = arguments.next() {
                match arg.to_str() {
                    Some("--tab") => {
                        tab = Some(ensure_non_empty(next_str(arguments, "--tab")?, "--tab")?);
                    }
                    Some("--limit") => {
                        let raw = next_str(arguments, "--limit")?;
                        limit = Some(parse_positive_usize(&raw, "--limit")?);
                    }
                    Some(raw) if raw.starts_with("--tab=") => {
                        tab = Some(ensure_non_empty(
                            inline_val(raw, "--tab=", "--tab").unwrap()?,
                            "--tab",
                        )?);
                    }
                    Some(raw) if raw.starts_with("--limit=") => {
                        let val = inline_val(raw, "--limit=", "--limit").unwrap()?;
                        limit = Some(parse_positive_usize(&val, "--limit")?);
                    }
                    Some(pos) if !pos.starts_with('-') && tab.is_none() => {
                        tab = Some(ensure_non_empty(pos.to_owned(), "tab")?);
                    }
                    _ => bail!("Unknown ctl list-blocks option: {}", arg.to_string_lossy()),
                }
            }
            let tab = tab.context("Missing target tab for ctl list-blocks.")?;
            Ok(CtlCommand::ListBlocks { tab, limit })
        }
        "list-windows" => {
            if let Some(arg) = arguments.next() {
                bail!("Unknown ctl list-windows option: {}", arg.to_string_lossy());
            }
            Ok(CtlCommand::ListWindows)
        }
        "run-command" => {
            let mut command_id = None;
            while let Some(arg) = arguments.next() {
                match arg.to_str() {
                    Some("--id") => {
                        command_id = Some(ensure_non_empty(next_str(arguments, "--id")?, "--id")?);
                    }
                    Some("--command-id") => {
                        command_id = Some(ensure_non_empty(
                            next_str(arguments, "--command-id")?,
                            "--command-id",
                        )?);
                    }
                    Some(raw) if raw.starts_with("--id=") => {
                        command_id = Some(ensure_non_empty(
                            inline_val(raw, "--id=", "--id").unwrap()?,
                            "--id",
                        )?);
                    }
                    Some(raw) if raw.starts_with("--command-id=") => {
                        command_id = Some(ensure_non_empty(
                            inline_val(raw, "--command-id=", "--command-id").unwrap()?,
                            "--command-id",
                        )?);
                    }
                    Some(pos) if !pos.starts_with('-') && command_id.is_none() => {
                        command_id = Some(ensure_non_empty(pos.to_owned(), "command_id")?);
                    }
                    _ => bail!("Unknown ctl run-command option: {}", arg.to_string_lossy()),
                }
            }
            let command_id = command_id.context("Missing command id for ctl run-command.")?;
            anyhow::ensure!(
                !command_id.chars().any(|c| c.is_whitespace() || c.is_control()),
                "Invalid command id for ctl run-command."
            );
            Ok(CtlCommand::RunCommand { command_id })
        }
        "ui-tree" => {
            let mut window = None;
            while let Some(arg) = arguments.next() {
                match arg.to_str() {
                    Some("--window") => {
                        window = Some(ensure_non_empty(
                            next_str(arguments, "--window")?,
                            "--window",
                        )?);
                    }
                    Some(raw) if raw.starts_with("--window=") => {
                        window = Some(ensure_non_empty(
                            inline_val(raw, "--window=", "--window").unwrap()?,
                            "--window",
                        )?);
                    }
                    Some(pos) if !pos.starts_with('-') && window.is_none() => {
                        window = Some(ensure_non_empty(pos.to_owned(), "window")?);
                    }
                    _ => bail!("Unknown ctl ui-tree option: {}", arg.to_string_lossy()),
                }
            }
            Ok(CtlCommand::UiTree { window })
        }
        "reset-split" => {
            if let Some(arg) = arguments.next() {
                bail!("Unknown ctl reset-split option: {}", arg.to_string_lossy());
            }
            Ok(CtlCommand::ResetSplit)
        }
        "set-split" => {
            let mut layout = None;
            let mut tabs = Vec::new();
            while let Some(arg) = arguments.next() {
                match arg.to_str() {
                    Some("--layout") => {
                        layout = Some(ensure_non_empty(
                            next_str(arguments, "--layout")?,
                            "--layout",
                        )?);
                    }
                    Some(raw) if raw.starts_with("--layout=") => {
                        layout = Some(ensure_non_empty(
                            inline_val(raw, "--layout=", "--layout").unwrap()?,
                            "--layout",
                        )?);
                    }
                    Some("--tabs") => {
                        let raw = next_str(arguments, "--tabs")?;
                        for item in raw.split(',') {
                            tabs.push(ensure_non_empty(item.to_owned(), "--tabs")?);
                        }
                    }
                    Some(raw) if raw.starts_with("--tabs=") => {
                        let raw_tabs = inline_val(raw, "--tabs=", "--tabs").unwrap()?;
                        for item in raw_tabs.split(',') {
                            tabs.push(ensure_non_empty(item.to_owned(), "--tabs")?);
                        }
                    }
                    Some("--tab") => {
                        tabs.push(ensure_non_empty(next_str(arguments, "--tab")?, "--tab")?);
                    }
                    Some(raw) if raw.starts_with("--tab=") => {
                        tabs.push(ensure_non_empty(
                            inline_val(raw, "--tab=", "--tab").unwrap()?,
                            "--tab",
                        )?);
                    }
                    Some(pos) if !pos.starts_with('-') && layout.is_none() => {
                        layout = Some(ensure_non_empty(pos.to_owned(), "layout")?);
                    }
                    _ => bail!("Unknown ctl set-split option: {}", arg.to_string_lossy()),
                }
            }
            let layout = layout
                .context("Missing layout for ctl set-split.")?
                .to_ascii_lowercase();
            anyhow::ensure!(
                matches!(
                    layout.as_str(),
                    "auto"
                        | "side-by-side"
                        | "side_by_side"
                        | "horizontal"
                        | "stacked"
                        | "vertical"
                        | "one-plus-two"
                        | "one_plus_two"
                        | "1+2"
                        | "two-plus-one"
                        | "two_plus_one"
                        | "2+1"
                        | "grid"
                        | "grid-2x2"
                        | "grid_2x2"
                        | "2x2"
                ),
                "Unsupported split layout: {layout}"
            );
            Ok(CtlCommand::SetSplitLayout { layout, tabs })
        }
        other => bail!("Unsupported ctl subcommand: {other}"),
    }
}

impl Startup {
    pub fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Self> {
        let mut startup = Self::default();
        let mut arguments = arguments.into_iter();
        while let Some(argument) = arguments.next() {
            if argument == "--portable" {
                startup.portable = true;
                continue;
            }
            if argument == "--temporary" {
                startup.temporary = true;
                continue;
            }
            if argument == "--new-window" {
                startup.new_window = true;
                continue;
            }
            if argument == "ctl" {
                anyhow::ensure!(
                    startup.action.is_none()
                        && startup.ctl.is_none()
                        && !startup.mcp
                        && !startup.new_window,
                    crate::i18n::text("msg.77c4d926f6852364")
                );
                startup.ctl = Some(parse_ctl_command(&mut arguments)?);
                break;
            }
            if argument == "mcp" {
                anyhow::ensure!(
                    startup.action.is_none()
                        && startup.ctl.is_none()
                        && !startup.mcp
                        && !startup.new_window,
                    crate::i18n::text("msg.77c4d926f6852364")
                );
                startup.mcp = true;
                while let Some(mcp_arg) = arguments.next() {
                    match mcp_arg.to_str() {
                        Some("--guide") => {
                            anyhow::ensure!(
                                !startup.mcp_guide,
                                "Duplicate --guide option for mcp."
                            );
                            startup.mcp_guide = true;
                        }
                        Some("--ctl-dir") => {
                            anyhow::ensure!(
                                startup.mcp_ctl_dir.is_none(),
                                "Duplicate --ctl-dir option for mcp."
                            );
                            let value = arguments
                                .next()
                                .filter(|v| {
                                    !v.is_empty()
                                        && !v
                                            .to_str()
                                            .is_some_and(|s| s.trim().is_empty() || s.contains('\0'))
                                })
                                .context("Missing value for --ctl-dir.")?;
                            startup.mcp_ctl_dir =
                                Some(std::path::absolute(PathBuf::from(value))?);
                        }
                        Some(raw) if raw.starts_with("--ctl-dir=") => {
                            anyhow::ensure!(
                                startup.mcp_ctl_dir.is_none(),
                                "Duplicate --ctl-dir option for mcp."
                            );
                            let rest = &raw["--ctl-dir=".len()..];
                            anyhow::ensure!(
                                !rest.trim().is_empty() && !rest.contains('\0'),
                                "Missing value for --ctl-dir."
                            );
                            startup.mcp_ctl_dir =
                                Some(std::path::absolute(PathBuf::from(rest))?);
                        }
                        _ => bail!("Unknown mcp option: {}", mcp_arg.to_string_lossy()),
                    }
                }
                break;
            }
            if startup.action.is_some() || startup.ctl.is_some() || startup.mcp {
                bail!(crate::i18n::text("msg.77c4d926f6852364"));
            }
            let mut path = |label: &'static str| -> Result<PathBuf> {
                let value = arguments
                    .next()
                    .filter(|value| !value.is_empty())
                    .context(label)?;
                Ok(std::path::absolute(PathBuf::from(value))?)
            };
            startup.action = Some(match argument.to_str() {
                Some("--terminal") => Action::Terminal,
                Some("--protocol-handler" | "-protocolHandler") => {
                    let link = arguments
                        .next()
                        .and_then(|link| link.into_string().ok())
                        .context(crate::i18n::text("msg.4b790df27b3516ee"))?;
                    anyhow::ensure!(
                        arguments.next().is_none(),
                        crate::i18n::text("msg.77c4d926f6852364")
                    );
                    Action::ConnectionLink(link)
                }
                Some("--ssh-profile") => {
                    let id = arguments
                        .next()
                        .and_then(|id| id.into_string().ok())
                        .filter(|id| crate::session_shortcut::valid_id(id))
                        .context(crate::i18n::text("msg.55a757d423632b03"))?;
                    Action::SshProfile(id)
                }
                Some("--folder") => {
                    Action::Folder(path(crate::i18n::text("msg.da199c62381519a0"))?)
                }
                Some("--settings") => Action::Settings,
                Some("-setup" | "--setup") => Action::Setup,
                Some("-downgrade" | "--downgrade") => Action::Downgrade,
                Some("--image") => Action::Image(path(crate::i18n::text("msg.d26909e7815d7f08"))?),
                Some("--local-ports") => Action::LocalPorts,
                Some("--calculator") => Action::Calculator,
                Some("--browser") => {
                    let target = arguments
                        .next()
                        .and_then(|target| target.into_string().ok())
                        .context(crate::i18n::text("msg.884199a2e89ab1bc"))?;
                    Action::Browser(crate::browser::web_url(&target)?.to_string())
                }
                Some(link)
                    if link.split_once("://").is_some_and(|(scheme, _)| {
                        scheme.eq_ignore_ascii_case("ssh")
                            || scheme.eq_ignore_ascii_case("mobaxterm")
                    }) =>
                {
                    Action::ConnectionLink(link.to_owned())
                }
                _ => bail!(crate::tr_format!(
                    "msg.47147d27b6d5c66a",
                    argument.to_string_lossy()
                )),
            });
        }
        anyhow::ensure!(
            !(startup.portable && startup.temporary),
            crate::i18n::text("msg.fe33e9ec77c9347c")
        );
        Ok(startup)
    }
}


