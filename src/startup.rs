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
                    startup.action.is_none() && startup.ctl.is_none() && !startup.new_window,
                    crate::i18n::text("msg.77c4d926f6852364")
                );
                startup.ctl = Some(parse_ctl_command(&mut arguments)?);
                break;
            }
            if startup.action.is_some() || startup.ctl.is_some() {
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


