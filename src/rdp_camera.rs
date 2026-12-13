
use eframe::egui;
use ironrdp_client::camera::{CameraConfig, CameraDeviceInfo, enumerate_cameras};
use std::sync::mpsc;

#[derive(Default)]
pub(crate) struct CameraPicker {
    devices: Vec<CameraDeviceInfo>,
    selected: Option<usize>,
    pending: Option<mpsc::Receiver<Result<Vec<CameraDeviceInfo>, String>>>,
    failed: bool,
    last_error: Option<String>,
}

#[derive(Clone)]
pub(crate) struct CameraGrant {
    endpoint: String,
    symbolic_link: String,
}

impl CameraGrant {
    

    pub(crate) fn into_config(self, endpoint: &str) -> Option<CameraConfig> {
        (self.endpoint == endpoint).then(|| CameraConfig::for_symbolic_link(self.symbolic_link))
    }
}

impl CameraPicker {
    pub(crate) fn devices(&self) -> &[CameraDeviceInfo] {
        &self.devices
    }

    pub(crate) fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub(crate) fn select(&mut self, index: Option<usize>) {
        self.selected = index.filter(|&index| index < self.devices.len());
    }

    pub(crate) fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn failed(&self) -> bool {
        self.failed
    }

    #[allow(dead_code)]
    pub(crate) fn error_detail(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub(crate) fn refresh(&mut self, ctx: &egui::Context) {
        if self.pending.is_some() {
            return;
        }
        self.devices.clear();
        self.selected = None;
        self.failed = false;
        self.last_error = None;
        let (sender, receiver) = mpsc::sync_channel(1);
        let viewport = ctx.viewport_id();
        let ctx = ctx.clone();
        let worker = std::thread::Builder::new().name("rdp-camera-list".into()).spawn(move || {
            let result = enumerate_cameras().map_err(|err| {
                let msg = err.to_string();
                tracing::warn!(error = %msg, "RDP camera enumeration failed");
                msg
            });
            let _ = sender.send(result);
            ctx.request_repaint_of(viewport);
        });
        if worker.is_ok() {
            self.pending = Some(receiver);
        } else {
            self.failed = true;
            self.last_error = Some("camera enumeration worker spawn failed".to_owned());
        }
    }

    pub(crate) fn poll(&mut self) {
        let Some(pending) = &self.pending else {
            return;
        };
        let result = match pending.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Disconnected) => Err("camera enumeration worker disconnected".to_owned()),
            Err(mpsc::TryRecvError::Empty) => return,
        };
        self.pending = None;
        match result {
            Ok(devices) => {
                self.failed = false;
                self.last_error = None;
                self.devices = devices;
            }
            Err(err) => {
                self.failed = true;
                self.last_error = Some(err);
                self.devices.clear();
            }
        }
        let mut identities = std::collections::HashSet::new();
        self.devices.retain(|device| {
            !device.symbolic_link.is_empty()
                && identities.insert(CameraDeviceInfo::identity_key(&device.symbolic_link))
        });
    }

    pub(crate) fn take_grant(&mut self, endpoint: String) -> Option<CameraGrant> {
        let index = self.selected.take()?;
        let device = self.devices.get(index)?;
        Some(CameraGrant { endpoint, symbolic_link: device.symbolic_link.clone() })
    }

    pub(crate) fn show(&mut self, ui: &mut egui::Ui) {
        use crate::i18n::text;

        self.poll();
        if crate::ui_widgets::button_enabled(
            ui,
            !self.is_pending(),
            text("msg.3fdfbc5feca82843"),
        )
        .clicked()
        {
            self.refresh(ui.ctx());
        }
        if self.is_pending() {
            ui.small(text("msg.b6d1af9908d4f6bd"));
        } else if self.failed() {
            ui.small(text("msg.dae6c67f1dabdc13"));
        }
        let mut selected = self.selected();
        crate::ui_widgets::connection_field(ui, text("msg.ac9b1450af7aec65"), false, |ui| {
            let label = |index: usize| {
                format!("{} ({})", self.devices()[index].friendly_name, index + 1)
            };
            let selected_text = selected
                .map(label)
                .unwrap_or_else(|| text("msg.a197482172589185").into());
            crate::ui_widgets::combo_box_enabled(
                ui,
                !self.devices().is_empty(),
                "rdp-camera-device",
                Some(ui.available_width()),
                false,
                selected_text,
                |ui| {
                    ui.selectable_value(&mut selected, None, text("msg.a197482172589185"));
                    for index in 0..self.devices().len() {
                        ui.selectable_value(&mut selected, Some(index), label(index));
                    }
                },
            );
        });
        self.select(selected);
    }
}


