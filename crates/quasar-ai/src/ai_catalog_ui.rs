use crate::ai_registry::catalog_store::{self, CatalogPreview, CatalogSource};
use crate::ai_transport::{Consent, HttpRequest, LeaseAuthority, Operation};
use eframe::egui;
use std::{sync::mpsc, time::Duration};
const SOURCE: &str =
    "https://models.opencode.ai/experimental/v2.0/api.json?type=chat,decision,image";
#[cfg_attr(not(test), allow(dead_code))]
enum Work {
    Preview(CatalogPreview),
    Applied,
    Exported,
    #[cfg_attr(not(test), allow(dead_code))]
    ExportCancelled,
}
#[derive(Default)]
pub struct Manager {
    pub visible: bool,
    consent: bool,
    accepted: bool,
    reviewed: bool,
    preview: Option<CatalogPreview>,
    pending: Option<mpsc::Receiver<Result<Work, String>>>,
    committing: bool,
    fetching: bool,
    authority: LeaseAuthority,
    error: String,
    message: Option<&'static str>,
    export_picker: Option<(
        crate::file_picker_broker::Ticket,
        crate::ui_dialogs::OwnerIdentity,
        String,
    )>,
}
#[cfg_attr(not(test), allow(dead_code))]
impl Manager {
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn qa_scene(&mut self, consent: bool) {
        self.visible = true;
        self.consent = consent;
        self.accepted = false;
        if self.preview.is_none() {
            let Ok(catalog) = crate::ai_registry::Catalog::bundled() else {
                return;
            };
            let Ok(fingerprint) = catalog_store::fingerprint(&catalog) else {
                return;
            };
            let mut updated = catalog.clone();
            if let Some(model) = updated.models.first_mut() {
                model.wire_model_id.push_str("-qa-route-update");
                model
                    .metadata
                    .insert("context".into(), serde_json::json!(262144));
            }
            if let Some(mut model) = updated.models.pop() {
                model.catalog_key.push_str("-qa-added");
                updated.models.push(model);
            }
            let Ok(updated_fingerprint) = catalog_store::fingerprint(&updated) else {
                return;
            };
            self.preview = Some(CatalogPreview {
                diff: catalog.diff(&updated),
                fingerprint: updated_fingerprint,
                catalog: updated,
                source: CatalogSource {
                    source: SOURCE.into(),
                    source_sha256: "0".repeat(64),
                    observed_at: "UI fixture · no HTTP".into(),
                    license_attribution: "MIT · fixture".into(),
                },
                expected_current_fingerprint: fingerprint,
            });
        }
    }
    
    pub fn reset(&mut self) {
        self.authority.set_enabled(false);
        self.authority.revoke();
        self.pending = None;
        self.committing = false;
        self.fetching = false;
        self.preview = None;
        self.consent = false;
        self.accepted = false;
        self.reviewed = false;
        self.visible = false;
        self.export_picker = None;
    }
    fn fetch(&mut self) -> anyhow::Result<()> {
        self.committing = false;
        self.authority.enable_operation(Operation::Catalog);
        let lease = self.authority.issue(Consent {
            target_id: 0,
            session_epoch: 0,
            ssh_fingerprint: String::new(),
            connection_id: "catalog-update".into(),
            account_scope: "public-catalog".into(),
            credential_generation: 0,
            access_generation: 0,
            revision: 0,
            model_route: SOURCE.into(),
            proxy_binding: crate::network_proxy::ai_binding(),
            operation: Operation::Catalog,
            destinations: vec![SOURCE.into()],
            ttl: Duration::from_secs(120),
        })?;
        let (send, receive) = mpsc::sync_channel(1);
        self.pending = Some(receive);
        self.fetching = true;
        self.preview = None;
        self.reviewed = false;
        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<Work> {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let response = runtime.block_on(crate::ai_transport::execute(
                    HttpRequest {
                        method: reqwest::Method::GET,
                        url: url::Url::parse(SOURCE)?,
                        headers: Default::default(),
                        body: Vec::new(),
                        max_response_bytes: 32 * 1024 * 1024,
                    },
                    &lease,
                ))?;
                let source = CatalogSource {
                    source: SOURCE.into(), source_sha256: String::new(),
                    observed_at: format!("unix:{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs()),
                    license_attribution: "OpenCode models catalog · MIT; attribution retained with bundled catalog licenses".into(),
                };
                lease.check()?;
                let preview = catalog_store::preview_raw(&response.body, source)?;
                lease.check()?;
                Ok(Work::Preview(preview))
            })();
            let _ = send.send(result.map_err(|e| format!("{e:#}")));
        });
        Ok(())
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn show(&mut self, ctx: &egui::Context) -> bool {
        self.show_with_broker(ctx, None)
    }
    pub fn show_with_broker(
        &mut self,
        ctx: &egui::Context,
        broker: Option<&mut crate::file_picker_broker::Broker>,
    ) -> bool {
        let mut changed = false;
        if let Some(receiver) = &self.pending {
            match receiver.try_recv() {
                Ok(result) => {
                    self.pending = None;
                    self.committing = false;
                    self.fetching = false;
                    self.authority.set_enabled(false);
                    match result {
                        Ok(Work::Preview(preview)) => {
                            self.preview = Some(preview);
                            self.error.clear();
                        }
                        Ok(Work::Applied) => {
                            changed = true;
                            self.message = Some("msg.47cd5395b3b381e8");
                            self.preview = None;
                        }
                        Ok(Work::Exported) => self.message = Some("msg.97675d1d5f5bbd21"),
                        Ok(Work::ExportCancelled) => self.message = Some("msg.0c34dad74d49295f"),
                        Err(error) => self.error = error,
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.pending = None;
                    self.committing = false;
                    self.fetching = false;
                    self.error = crate::i18n::text("msg.9b023ba4dbfd53ae").into();
                }
                _ => {}
            }
        }
        if !self.visible {
            self.export_picker = None;
            return changed;
        }
        if let Some((ticket, picker_owner, fingerprint)) = self.export_picker.take() {
            if crate::ui_dialogs::owner_identity_live(ctx, picker_owner)
                && self.pending.is_none()
                && self
                    .preview
                    .as_ref()
                    .is_some_and(|preview| preview.fingerprint == fingerprint)
            {
                match ticket.try_take() {
                    None => self.export_picker = Some((ticket, picker_owner, fingerprint)),
                    Some(crate::file_picker_broker::Reply::Cancelled) => {
                        self.message = Some("msg.0c34dad74d49295f")
                    }
                    Some(crate::file_picker_broker::Reply::Failed(error)) => {
                        self.error = crate::i18n::phrase(
                            "msg.c6b9df78c0d73c03",
                            &[("error", error.to_string())],
                        )
                    }
                    Some(crate::file_picker_broker::Reply::Selected(selection)) => {
                        if let (Some(path), Some(diff)) = (
                            selection.paths.into_iter().next(),
                            self.preview.as_ref().map(|preview| preview.diff.clone()),
                        ) {
                            let overwrite = selection.overwrite_confirmed;
                            let (send, receive) = mpsc::sync_channel(1);
                            self.pending = Some(receive);
                            std::thread::spawn(move || {
                                let result = (|| -> anyhow::Result<Work> {
                                    use std::io::Write;
                                    let bytes = serde_json::to_vec_pretty(&diff)?;
                                    if overwrite {
                                        crate::export_file::write(&path, &bytes)?;
                                    } else {
                                        let mut file = tempfile::NamedTempFile::new_in(
                                            path.parent()
                                                .unwrap_or_else(|| std::path::Path::new(".")),
                                        )?;
                                        file.write_all(&bytes)?;
                                        file.as_file().sync_all()?;
                                        file.persist_noclobber(&path)
                                            .map_err(|error| error.error)?;
                                        crate::export_file::success();
                                    }
                                    Ok(Work::Exported)
                                })();
                                let _ =
                                    send.send(result.map_err(|_| {
                                        crate::i18n::text("msg.5411ff301a42cc93").into()
                                    }));
                            });
                        }
                    }
                }
            }
        }
        let mut open = true;
        let mut fetch = false;
        let mut apply = false;
        let mut cancel = false;
        let mut export = false;
        let mut owner = ctx.viewport_id();
        crate::ui_dialogs::Window::new("msg.472972d7c031c4be")
            .id(egui::Id::unique("ai-catalog-review"))
            .open(&mut open)
            .default_size([960., 540.])
            .show(ctx, |ui| {
                owner = ui.ctx().viewport_id();
                ui.label(crate::i18n::text("msg.4ae83370cc95ffbe"));
                crate::ui_widgets::copyable_monospace(ui, SOURCE);
                crate::ui_widgets::right_actions(ui, |ui| {
                    if ui
                        .add_enabled(
                            self.pending.is_none() && self.export_picker.is_none(),
                            egui::Button::new(crate::i18n::text("msg.aae2840c038f3210")),
                        )
                        .clicked()
                    {
                        self.accepted = false;
                        self.consent = true;
                    }
                    cancel = ui
                        .add_enabled(
                            self.fetching && self.pending.is_some(),
                            egui::Button::new(crate::i18n::text("msg.d60ea58ec4dd9a80")),
                        )
                        .clicked();
                });
                if self.pending.is_some() {
                    ui.spinner();
                }
                if self.committing {
                    ui.label(crate::i18n::text("msg.fa57bb6d4d43fecf"));
                }
                crate::ui_widgets::error_notification(ui, &self.error);
                if let Some(message) = self.message {
                    ui.label(crate::i18n::text(message));
                }
                if let Some(preview) = &self.preview {
                    ui.label(crate::tr_format!(
                        "msg.036fc4d533ec42bd",
                        preview.catalog.providers.len(),
                        preview.catalog.models.len()
                    ));
                    ui.horizontal_wrapped(|ui| {
                        ui.small("SHA-256:");
                        crate::ui_widgets::copyable_monospace(ui, &preview.source.source_sha256);
                    });
                    ui.vertical(|ui| {
                            for (title, entries) in [
                                (
                                    crate::i18n::text("msg.ef111a045a072eba"),
                                    &preview.diff.added,
                                ),
                                (
                                    crate::i18n::text("msg.55e0cfb737c0d2e3"),
                                    &preview.diff.removed,
                                ),
                                (
                                    crate::i18n::text("msg.1f0252bda36122b1"),
                                    &preview.diff.changed_routes,
                                ),
                            ] {
                                ui.collapsing(format!("{title}: {}", entries.len()), |ui| {
                                    for entry in entries {
                                        ui.label(format!(
                                            "{} / {}",
                                            entry.provider_id, entry.catalog_key
                                        ));
                                    }
                                });
                            }
                            ui.collapsing(
                                crate::tr_format!(
                                    "msg.e1a672e6bf243cdb",
                                    preview.diff.changed_models.len()
                                ),
                                |ui| {
                                    for change in &preview.diff.changed_models {
                                        ui.push_id(
                                            (&change.model.provider_id, &change.model.catalog_key),
                                            |ui| {
                                                ui.collapsing(
                                                    format!(
                                                        "{} / {}",
                                                        change.model.provider_id,
                                                        change.model.catalog_key
                                                    ),
                                                    |ui| render_fields(ui, &change.fields),
                                                );
                                            },
                                        );
                                    }
                                },
                            );
                            for (title, entries) in [
                                (
                                    crate::i18n::text("msg.97e9adedd89c3510"),
                                    &preview.diff.added_providers,
                                ),
                                (
                                    crate::i18n::text("msg.7d2f42470b32a650"),
                                    &preview.diff.removed_providers,
                                ),
                            ] {
                                ui.collapsing(format!("{title}: {}", entries.len()), |ui| {
                                    for id in entries {
                                        ui.label(id);
                                    }
                                });
                            }
                            ui.collapsing(
                                crate::tr_format!(
                                    "msg.4025442cb88b705e",
                                    preview.diff.changed_providers.len()
                                ),
                                |ui| {
                                    for change in &preview.diff.changed_providers {
                                        ui.collapsing(&change.provider_id, |ui| {
                                            render_fields(ui, &change.fields)
                                        });
                                    }
                                },
                            );
                            ui.collapsing(
                                crate::tr_format!(
                                    "msg.36cbf968adeb4905",
                                    preview.diff.dynamic_changes.len()
                                ),
                                |ui| {
                                    for change in &preview.diff.dynamic_changes {
                                        ui.collapsing(
                                            format!("{} · {}", change.id, change.kind),
                                            |ui| {
                                                render_fields(ui, &change.fields);
                                                ui.collapsing(
                                                    crate::i18n::text("msg.4a38273155aa88a4"),
                                                    |ui| render_json(ui, change.before.as_ref(), 0),
                                                );
                                                ui.collapsing(
                                                    crate::i18n::text("msg.d39f228868d1ab35"),
                                                    |ui| render_json(ui, change.after.as_ref(), 0),
                                                );
                                            },
                                        );
                                    }
                                },
                            );
                        });
                    ui.checkbox(
                        &mut self.reviewed,
                        crate::i18n::text("msg.19b25c5a4b194cf7"),
                    );
                    crate::ui_widgets::right_actions(ui, |ui| {
                        export = crate::ui_widgets::save_button(
                            ui,
                            crate::i18n::text("msg.09b7d334a46aed34"),
                            self.pending.is_none() && self.export_picker.is_none(),
                        );
                        apply = crate::ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text("msg.e15f960d93eb4ee8"),
                            self.reviewed && self.pending.is_none() && self.export_picker.is_none(),
                        )
                        .clicked();
                    });
                }
            });
        if self.consent {
            let mut consent_open = true;
            crate::ui_dialogs::Window::new("msg.d3ec19e21f05061e")
                .id(egui::Id::unique("ai-catalog-network-consent"))
                .owner(owner)
                .open(&mut consent_open)
                .modal(true)
                .show(ctx, |ui| {
                    ui.label(crate::i18n::text("msg.dcf555cfe96af804"));
                    crate::ui_widgets::copyable_monospace(ui, SOURCE);
                    ui.checkbox(
                        &mut self.accepted,
                        crate::i18n::text("msg.8b6d7a2476a96678"),
                    );
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
                            self.consent = false;
                        }

                        fetch = crate::ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text("msg.9053d64435f1e2f9"),
                            self.accepted,
                        )
                        .clicked();
                    });
                });
            if !consent_open {
                self.consent = false;
            }
        }
        if fetch {
            self.consent = false;
            if let Err(error) = self.fetch() {
                self.error = error.to_string();
            }
        }
        if export {
            if let Some(preview) = &self.preview {
                if let (Some(identity), Some(broker)) =
                    (crate::ui_dialogs::owner_identity(ctx, owner), broker)
                {
                    broker.activate_owner(identity);
                    let request = crate::file_picker::Request {
                        id: egui::Id::unique("ai-catalog-diff-picker"),
                        owner,
                        title: None,
                        mode: crate::file_picker::Mode::SaveFile,
                        directory: directories::BaseDirs::new()
                            .map(|dirs| dirs.home_dir().to_path_buf())
                            .unwrap_or_default(),
                        suggested_name: "catalog-diff.json".into(),
                        filters: Vec::new(),
                    };
                    match broker.client().submit(request, identity) {
                        Ok(ticket) => {
                            self.export_picker =
                                Some((ticket, identity, preview.fingerprint.clone()))
                        }
                        Err(_) => self.error = crate::i18n::text("msg.cc993a7d4be5ccd4").into(),
                    }
                } else {
                    self.error = crate::i18n::text("msg.cc993a7d4be5ccd4").into();
                }
            }
        }
        if apply {
            if let Some(preview) = self.preview.take() {
                let (send, receive) = mpsc::sync_channel(1);
                self.pending = Some(receive);
                self.committing = true;
                std::thread::spawn(move || {
                    let _ = send.send(
                        catalog_store::save_reviewed(&preview)
                            .map(|()| Work::Applied)
                            .map_err(|e| format!("{e:#}")),
                    );
                });
            }
        }
        if !open && self.committing {
            self.visible = false;
            self.consent = false;
            self.accepted = false;
        } else if cancel || !open {
            self.reset();
        }
        if self.pending.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        changed
    }
}

fn render_fields(ui: &mut egui::Ui, fields: &[crate::ai_registry::FieldChange]) {
    for field in fields {
        ui.collapsing(&field.field, |ui| {
            ui.collapsing(crate::i18n::text("msg.4a38273155aa88a4"), |ui| {
                render_json(ui, field.before.as_ref(), 0)
            });
            ui.collapsing(crate::i18n::text("msg.d39f228868d1ab35"), |ui| {
                render_json(ui, field.after.as_ref(), 0)
            });
        });
    }
}
fn render_json(ui: &mut egui::Ui, value: Option<&serde_json::Value>, depth: usize) {
    use serde_json::Value;
    let Some(value) = value else {
        ui.weak(crate::i18n::text("msg.3216ad4199b61fb8"));
        return;
    };
    if depth >= 12 {
        ui.weak(crate::i18n::text("msg.d0c0ca1e8434434a"));
        return;
    }
    match value {
        Value::Object(entries) => {
            let rows = json_page(ui, entries.len());
            for (key, value) in entries.iter().skip(rows.start).take(rows.len()) {
                ui.collapsing(key, |ui| render_json(ui, Some(value), depth + 1));
            }
        }
        Value::Array(entries) => {
            for index in json_page(ui, entries.len()) {
                ui.collapsing(index.to_string(), |ui| {
                    render_json(ui, Some(&entries[index]), depth + 1)
                });
            }
        }
        Value::String(value) => {
            ui.add(egui::Label::new(value.chars().take(4096).collect::<String>()).selectable(true));
            if value.chars().take(4097).count() > 4096 {
                ui.weak(crate::i18n::text("msg.c8fb6f654e412453"));
            }
        }
        _ => {
            let text = value.to_string();
            crate::ui_widgets::copyable_monospace(ui, &text);
        }
    }
}
fn json_page(ui: &mut egui::Ui, count: usize) -> std::ops::Range<usize> {
    let id = ui.scope_id().with("catalog-json-page");
    let pages = count.div_ceil(100).max(1);
    let mut page = ui
        .ctx()
        .data(|data| data.get_temp::<usize>(id))
        .unwrap_or(0)
        .min(pages - 1);
    if pages > 1 {
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    page > 0,
                    egui::Button::new(crate::i18n::text("msg.1a9fb1f3cf8e189a")),
                )
                .clicked()
            {
                page -= 1;
            }
            ui.label(crate::tr_format!(
                "msg.15c898839c3d68e0",
                page + 1,
                pages,
                count
            ));
            if ui
                .add_enabled(
                    page + 1 < pages,
                    egui::Button::new(crate::i18n::text("msg.dc9450d2c273120f")),
                )
                .clicked()
            {
                page += 1;
            }
        });
    }
    ui.ctx().data_mut(|data| data.insert_temp(id, page));
    page * 100..((page + 1) * 100).min(count)
}


