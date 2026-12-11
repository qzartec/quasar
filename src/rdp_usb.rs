use std::sync::Arc;

use eframe::egui;
use ironrdp_client::usb::{RuntimeUsbControl, RuntimeUsbDevice};

#[path = "rdp_usb_core.rs"]
mod core;
use self::core::{Action, Backend, State};

impl Backend for RuntimeUsbControl {
    type Device = RuntimeUsbDevice;

    fn inventory(&self) -> Option<Vec<Self::Device>> {
        match self.local_inventory() {
            Ok(devices) => Some(devices),
            Err(err) => {
                tracing::warn!(error = %err, "RDP USB local_inventory failed");
                None
            }
        }
    }

    fn offer(&self, device: &Self::Device) -> bool {
        let ok = self.offer_local(device);
        if !ok {
            let local = device.local();
            tracing::warn!(
                vid = format_args!("{:04X}", local.identity.vendor_id),
                pid = format_args!("{:04X}", local.identity.product_id),
                "RDP USB offer_local failed"
            );
        }
        ok
    }

    fn revoke(&self, device: &Self::Device) -> bool {
        let ok = self.revoke_local(device);
        if !ok {
            let local = device.local();
            tracing::warn!(
                vid = format_args!("{:04X}", local.identity.vendor_id),
                pid = format_args!("{:04X}", local.identity.product_id),
                "RDP USB revoke_local failed"
            );
        }
        ok
    }
}

#[derive(Default)]
pub(crate) struct UsbTab(State<RuntimeUsbControl>);

impl UsbTab {
    pub(crate) fn authenticated(&mut self) {
        self.0.authenticated();
    }

    pub(crate) fn bind(&mut self, handle: Option<Arc<RuntimeUsbControl>>) {
        self.0.bind(handle);
    }

    pub(crate) fn show(&mut self, ui: &mut egui::Ui, view_only: bool) {
        show_controls(ui, &mut self.0, view_only, |selected| {
            let device = selected.local();
            let title = device
                .product
                .as_deref()
                .filter(|product| !product.is_empty())
                .unwrap_or_else(|| crate::i18n::text("msg.3b76ba075e32750c"));
            format!(
                "{title} · {:04X}:{:04X} · {}:{}",
                device.identity.vendor_id,
                device.identity.product_id,
                device.identity.bus_number,
                device.identity.address,
            )
        });
    }
}

fn show_controls<B: Backend>(
    ui: &mut egui::Ui,
    state: &mut State<B>,
    view_only: bool,
    label: impl Fn(&B::Device) -> String,
) {
    if !state.bound() || (view_only && state.offered.is_none()) {
        return;
    }
    let mut action = None;
    let ready = state.ready();
    egui::CollapsingHeader::new(crate::i18n::text("msg.f88e173f18fcbbb1"))
        .id_salt("rdp-usb-devices")
        .show(ui, |ui| {
            if state.offered.is_some() {
                ui.small(crate::i18n::text("msg.70a15155773c7dd9"));
                if crate::ui_widgets::primary_enabled(
                    ui,
                    crate::i18n::text("msg.0bc5146aff56eb88"),
                    ready,
                )
                .clicked()
                {
                    action = Some(Action::Revoke);
                }
            } else if !view_only {
                if crate::ui_widgets::primary_enabled(
                    ui,
                    crate::i18n::text("msg.2805311fc1adb60f"),
                    ready,
                )
                .clicked()
                {
                    action = Some(Action::Refresh);
                }
                if let Some(rows) = &state.rows {
                    if rows.is_empty() {
                        ui.small(crate::i18n::text("msg.7db85cf94c79af15"));
                    }
                    for (index, selected) in rows.iter().enumerate() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(label(selected));
                            if crate::ui_widgets::primary_enabled(
                                ui,
                                crate::i18n::text("msg.da0866c7d36689c9"),
                                ready,
                            )
                            .clicked()
                            {
                                action = Some(Action::Offer(index));
                            }
                        });
                    }
                }
            }
            if state.failed {
                crate::ui_widgets::error_notification(
                    ui,
                    crate::i18n::text("msg.93c1057fab4153b4"),
                );
            }
        });
    if let Some(action) = action {
        let context = ui.ctx().clone();
        state.dispatch(action, move || context.request_repaint());
    }
}


