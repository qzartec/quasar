
use std::{fmt, str::FromStr};

use eframe::egui;
use serde::{Deserialize, Serialize};
use url::Url;

const WINDOWS_APP_WEBCLIENT: &str = "https://windows.cloud.microsoft/webclient/";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct CloudLaunchId(String);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct InvalidCloudLaunch;

impl fmt::Display for InvalidCloudLaunch {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("invalid Windows App launch destination")
    }
}

impl FromStr for CloudLaunchId {
    type Err = InvalidCloudLaunch;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let value = value.trim();
        if value.len() != 36
            || !value.bytes().enumerate().all(|(index, byte)| {
                if matches!(index, 8 | 13 | 18 | 23) {
                    byte == b'-'
                } else {
                    byte.is_ascii_hexdigit()
                }
            })
            || value == "00000000-0000-0000-0000-000000000000"
        {
            return Err(InvalidCloudLaunch);
        }
        Ok(Self(value.to_ascii_lowercase()))
    }
}

impl TryFrom<String> for CloudLaunchId {
    type Error = InvalidCloudLaunch;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl From<CloudLaunchId> for String {
    fn from(value: CloudLaunchId) -> Self {
        value.0
    }
}

impl CloudLaunchId {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "service", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum CloudLaunch {
    Avd {
        workspace_id: CloudLaunchId,
        resource_id: CloudLaunchId,
        tenant_id: Option<CloudLaunchId>,
    },
    Windows365 {
        cloud_pc_id: CloudLaunchId,
        tenant_id: Option<CloudLaunchId>,
    },
}

impl CloudLaunch {
    pub(crate) fn browser_url(&self) -> Url {
        let mut url = Url::parse(WINDOWS_APP_WEBCLIENT).expect("valid Windows App webclient URL");
        let tenant_id = {
            let mut path = url
                .path_segments_mut()
                .expect("Windows App URL has hierarchical path");
            path.pop_if_empty();
            match self {
                Self::Avd {
                    workspace_id,
                    resource_id,
                    tenant_id,
                } => {
                    path.extend(["avd", workspace_id.as_str(), resource_id.as_str()]);
                    tenant_id
                }
                Self::Windows365 {
                    cloud_pc_id,
                    tenant_id,
                } => {
                    path.extend(["ent", cloud_pc_id.as_str()]);
                    tenant_id
                }
            }
        };
        if let Some(id) = tenant_id {
            url.query_pairs_mut().append_pair("tenant", id.as_str());
        }
        url
    }

    pub(crate) fn parse_browser_url(value: &str) -> Result<Self, InvalidCloudLaunch> {
        let route = value
            .strip_prefix(WINDOWS_APP_WEBCLIENT)
            .ok_or(InvalidCloudLaunch)?;
        if route.bytes().any(|byte| byte.is_ascii_whitespace()) {
            return Err(InvalidCloudLaunch);
        }
        let (path, tenant_id) = match route.split_once('?') {
            Some((path, query)) => {
                let tenant = query.strip_prefix("tenant=").ok_or(InvalidCloudLaunch)?;
                (path, Some(parse_url_id(tenant)?))
            }
            None => (route, None),
        };
        let mut segments = path.split('/');
        let launch = match segments.next() {
            Some("avd") => Self::Avd {
                workspace_id: parse_url_id(segments.next().ok_or(InvalidCloudLaunch)?)?,
                resource_id: parse_url_id(segments.next().ok_or(InvalidCloudLaunch)?)?,
                tenant_id,
            },
            Some("ent") => Self::Windows365 {
                cloud_pc_id: parse_url_id(segments.next().ok_or(InvalidCloudLaunch)?)?,
                tenant_id,
            },
            _ => return Err(InvalidCloudLaunch),
        };
        if segments.next().is_some() {
            return Err(InvalidCloudLaunch);
        }
        Ok(launch)
    }
}

fn parse_url_id(value: &str) -> Result<CloudLaunchId, InvalidCloudLaunch> {
    if value.len() != 36 {
        return Err(InvalidCloudLaunch);
    }
    value.parse()
}

#[derive(Default)]
pub(crate) struct CloudLaunchDialog {
    owner: Option<egui::ViewportId>,
    link: String,
    destination: Option<CloudLaunch>,
    launch_failed: bool,
}

impl CloudLaunchDialog {
    const WINDOW_ID: &str = "rdp-cloud-launch";
    const TITLE: &str = "msg.c4abee57a1e66952";

    pub(crate) fn open(&mut self, ctx: &egui::Context) {
        let viewport = ctx.viewport_id();
        if self.owner == Some(viewport) {
            crate::ui_dialogs::Window::new(Self::TITLE)
                .id(egui::Id::unique(Self::WINDOW_ID))
                .focus_existing(ctx);
            return;
        }
        if self.owner.is_some() {
            self.dismiss();
        }
        self.owner = Some(viewport);
        ctx.request_repaint();
    }

    pub(crate) fn dismiss(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn show(&mut self, ctx: &egui::Context) {
        let Some(owner) = self.owner else {
            return;
        };
        if owner != ctx.viewport_id() {
            return;
        }

        let mut visible = true;
        let mut cancel = false;
        let mut launch = false;
        crate::ui_dialogs::Window::new(Self::TITLE)
            .id(egui::Id::unique(Self::WINDOW_ID))
            .owner(owner)
            .default_width(540.0)
            .open(&mut visible)
            .show(ctx, |ui| {
                use crate::{i18n::text, ui_widgets};

                ui.label(text("msg.2ae1baf3f004a896"));
                let mut changed = false;
                ui_widgets::connection_field(ui, text("msg.2e870f755ffae748"), true, |ui| {
                    changed = ui_widgets::pasteable_singleline_with_id(
                        ui,
                        ui.next_auto_id(),
                        egui::TextEdit::singleline(&mut self.link).desired_width(f32::INFINITY),
                    )
                    .changed();
                });
                if changed {
                    self.update_destination();
                }
                if self.launch_failed {
                    ui.label(text("msg.266c07776185aecb"));
                } else if !self.link.is_empty() && self.destination.is_none() {
                    ui.label(text("msg.06750fb254efeb09"));
                }
                ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui.button(text("msg.8fbe9b75cbdfbfa6")).clicked();
                    let button =
                        ui_widgets::primary_button(ui, text("msg.5a07ca917db2234d"));
                    launch = ui.add_enabled(self.destination.is_some(), button).clicked();
                });
            });
        self.finish_frame(visible, cancel, launch, |url| open::that_detached(url.as_str()));
    }

    fn update_destination(&mut self) {
        self.destination = CloudLaunch::parse_browser_url(self.link.trim()).ok();
        self.launch_failed = false;
    }

    fn finish_frame(
        &mut self,
        visible: bool,
        cancel: bool,
        launch: bool,
        open_url: impl FnOnce(&Url) -> std::io::Result<()>,
    ) {
        if !visible || cancel {
            self.dismiss();
            return;
        }
        let Some(destination) = self.destination.as_ref().filter(|_| launch) else {
            return;
        };
        if open_url(&destination.browser_url()).is_ok() {
            self.dismiss();
        } else {
            self.launch_failed = true;
        }
    }
}


