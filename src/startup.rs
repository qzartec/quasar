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
            if startup.action.is_some() {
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


