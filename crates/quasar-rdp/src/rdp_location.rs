use std::time::Duration;

use eframe::egui;
use ironrdp_client::rdp::LocationDelivery;
use zeroize::Zeroize;

#[derive(Default)]
pub(crate) struct LocationTab {
    enabled: bool,
    authenticated: bool,
    dialog: bool,
    fields: [String; 3],
    delivery: Option<LocationDelivery>,
    status: Option<&'static str>,
    status_detail: Option<String>,
}

fn coordinates(fields: [&str; 3]) -> Option<(f64, f64, i32)> {
    let latitude = fields[0].trim().parse::<f64>().ok()?;
    let longitude = fields[1].trim().parse::<f64>().ok()?;
    let altitude = fields[2].trim().parse::<i32>().ok()?;
    ((-90.0..=90.0).contains(&latitude)
        && (-180.0..=180.0).contains(&longitude)
        && (-0x0fff_ffff..=0x0fff_ffff).contains(&altitude))
    .then_some((latitude, longitude, altitude))
}

impl LocationTab {
    pub(crate) fn authorize(&mut self) {
        self.enabled = true;
    }

    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(crate) fn authenticated(&mut self) {
        self.authenticated = self.enabled;
    }

    pub(crate) fn dismiss(&mut self) {
        self.dialog = false;
        self.fields.zeroize();
        if let Some(delivery) = self.delivery.take() {
            delivery.cancel();
        }
        self.status = None;
        self.status_detail = None;
    }

    pub(crate) fn revoke(&mut self) {
        self.dismiss();
        self.enabled = false;
        self.authenticated = false;
    }

    pub(crate) fn show(
        &mut self,
        ui: &mut egui::Ui,
        tab_id: u64,
        endpoint: &str,
        connection: &crate::rdp_transport::Connection,
        view_only: bool,
    ) {
        use crate::{i18n::text, ui_dialogs::Window, ui_widgets};
        if view_only || !self.authenticated {
            self.dismiss();
            return;
        }
        if let Some(delivery) = self.delivery.as_ref() {
            if let Some(result) = delivery.try_result() {
                self.delivery = None;
                match result {
                    Ok(Ok(())) => {
                        self.status = Some("msg.0cbc4881ca16ee05");
                        self.status_detail = None;
                    }
                    Ok(Err(err)) => {
                        tracing::warn!(error = ?err, "RDP location delivery rejected");
                        self.status = Some("msg.bd5994fb1644f4e4");
                        self.status_detail = Some(format!("{err:?}"));
                    }
                    Err(err) => {
                        tracing::warn!(error = ?err, "RDP location delivery channel failed");
                        self.status = Some("msg.bd5994fb1644f4e4");
                        self.status_detail = Some(format!("{err:?}"));
                    }
                }
            } else {
                ui.ctx().request_repaint_after(Duration::from_millis(50));
            }
        }
        if let Some(status) = self.status {
            if let Some(detail) = &self.status_detail {
                ui.small(format!("{} ({detail})", text(status)));
            } else {
                ui.small(text(status));
            }
        }
        if ui
            .add_enabled(
                self.delivery.is_none(),
                egui::Button::new(text("msg.04a9b42c1d7680b6")),
            )
            .clicked()
        {
            self.dialog = true;
            self.status = None;
            self.status_detail = None;
        }
        if !self.dialog {
            return;
        }
        let mut open = true;
        let mut cancel = false;
        let mut confirmed = None;
        Window::new("msg.b2bd643c2771df8a")
            .id(egui::Id::unique(("rdp-location-confirm", tab_id)))
            .owner(ui.ctx().viewport_id())
            .modal(true)
            .open(&mut open)
            .show(ui.ctx(), |ui| {
                ui.label(text("msg.3c13acb8def2868e"));
                ui.strong(endpoint);
                egui::Grid::new("rdp-location-coordinates")
                    .num_columns(2)
                    .show(ui, |ui| {
                        for (field, label) in self.fields.iter_mut().zip([
                            "msg.f361110be3a51fc6",
                            "msg.c794ec24e5ea40e1",
                            "msg.3e03dab0bb5c666d",
                        ]) {
                            ui_widgets::field_label(ui, text(label));
                            let resp = ui_widgets::pasteable_singleline_with_id(
                                ui,
                                ui.next_auto_id(),
                                egui::TextEdit::singleline(field)
                                    .desired_width(f32::INFINITY)
                                    .char_limit(32),
                            );
                            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), resp.id) {
                                state.clear_undoer();
                                state.store(ui.ctx(), resp.id);
                            }
                            ui.end_row();
                        }
                    });
                let parsed = coordinates(self.fields.each_ref().map(String::as_str));
                ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui.button(text("msg.8fbe9b75cbdfbfa6")).clicked();
                    if ui_widgets::primary_enabled(
                        ui,
                        text("msg.d3b65c36ef0011ec"),
                        parsed.is_some(),
                    )
                    .clicked()
                    {
                        confirmed = parsed;
                    }
                });
            });
        if !open || cancel {
            self.dismiss();
        } else if let Some(coords) = confirmed {
            self.dismiss();
            match connection.send_location(coords) {
                Ok(delivery) => {
                    self.delivery = Some(delivery);
                    ui.ctx().request_repaint_after(Duration::from_millis(50));
                }
                Err(err) => {
                    tracing::warn!(error = ?err, "RDP send_location failed");
                    self.status = Some("msg.bd5994fb1644f4e4");
                    self.status_detail = Some(format!("{err:?}"));
                }
            }
        }
    }
}

impl Drop for LocationTab {
    fn drop(&mut self) {
        self.dismiss();
    }
}


