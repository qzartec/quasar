use eframe::egui::{self, Response, Sense, Stroke, Ui};

pub const CONTROL: f32 = 32.0;
pub const RAIL_CONTROL: f32 = 42.0;
pub const GAP: f32 = 6.0;
pub const PANEL_SPLITTER_PADDING: f32 = 5.0;
pub const PANEL_SPLITTER_GAP: f32 = GAP + 2.0 * PANEL_SPLITTER_PADDING;
pub const BUTTON_BORDER: egui::Color32 = egui::Color32::from_rgb(68, 118, 76);
pub const DESTRUCTIVE_FILL: egui::Color32 = egui::Color32::from_rgb(124, 30, 34);
pub const DESTRUCTIVE_BORDER: egui::Color32 = egui::Color32::from_rgb(208, 78, 82);
pub const DESTRUCTIVE_TEXT: egui::Color32 = egui::Color32::from_rgb(255, 240, 240);

#[cfg(any(test, feature = "test-support"))]
pub fn run_test_frame(
    ctx: &egui::Context,
    new_input: egui::RawInput,
    run_ui: impl FnMut(&mut egui::Ui),
) -> egui::FullOutput {
    let mut output = ctx.run_ui(new_input, run_ui);
    output.textures_delta.clear();
    output
}

static REPAINT_CTX: std::sync::OnceLock<std::sync::Mutex<Option<egui::Context>>> =
    std::sync::OnceLock::new();

pub fn register_repaint_context(ctx: &egui::Context) {
    let lock = REPAINT_CTX.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        if guard.is_none() || cfg!(test) {
            *guard = Some(ctx.clone());
        }
    }
}

pub fn wake_ui() {
    let ctx = REPAINT_CTX
        .get()
        .and_then(|lock| lock.lock().ok().and_then(|guard| guard.clone()));
    if let Some(ctx) = ctx {
        ctx.request_repaint();
    }
}

pub struct WakeSender<T>(std::sync::mpsc::Sender<T>);

impl<T> Clone for WakeSender<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> WakeSender<T> {
    pub fn new(tx: std::sync::mpsc::Sender<T>) -> Self {
        Self(tx)
    }

    pub fn inner(&self) -> std::sync::mpsc::Sender<T> {
        self.0.clone()
    }

    pub fn send(&self, value: T) -> Result<(), std::sync::mpsc::SendError<T>> {
        let res = self.0.send(value);
        if res.is_ok() {
            wake_ui();
        }
        res
    }
}

impl<T> std::ops::Deref for WakeSender<T> {
    type Target = std::sync::mpsc::Sender<T>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

pub struct WakeSyncSender<T>(std::sync::mpsc::SyncSender<T>);

impl<T> Clone for WakeSyncSender<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> WakeSyncSender<T> {
    pub fn new(tx: std::sync::mpsc::SyncSender<T>) -> Self {
        Self(tx)
    }

    pub fn send(&self, value: T) -> Result<(), std::sync::mpsc::SendError<T>> {
        let res = self.0.send(value);
        if res.is_ok() {
            wake_ui();
        }
        res
    }

    pub fn try_send(&self, value: T) -> Result<(), std::sync::mpsc::TrySendError<T>> {
        let res = self.0.try_send(value);
        if res.is_ok() {
            wake_ui();
        }
        res
    }
}

#[derive(Clone)]
struct NoticeItem {
    viewport: egui::ViewportId,
    message: String,
    started_at: f64,
    until: f64,
    success: bool,
    cursor_pos: Option<egui::Pos2>,
    fade: bool,
}

#[derive(Clone, Default)]
struct Notifications {
    seen: std::collections::HashMap<(egui::ViewportId, egui::Id), String>,
    active: Vec<NoticeItem>,
}
const NOTICE_SECONDS: f64 = 3.0;

#[track_caller]
pub fn error_notification(ui: &mut Ui, text: impl AsRef<str>) {
    let caller = std::panic::Location::caller();
    let source = ui
        .scope_id()
        .with((caller.file(), caller.line(), caller.column()));
    notify(ui.ctx(), source, text.as_ref());
}

pub fn notify(ctx: &egui::Context, source: egui::Id, text: &str) {
    let now = ctx.input(|input| input.time);
    let viewport = ctx.viewport_id();
    ctx.data_mut(|data| {
        let state =
            data.get_temp_mut_or_default::<Notifications>(egui::Id::unique("app-notifications"));
        let key = (viewport, source);
        if text.trim().is_empty() {
            state.seen.remove(&key);
            return;
        }
        if state
            .seen
            .get(&key)
            .is_some_and(|previous| previous == text)
        {
            return;
        }
        state.seen.insert(key, text.into());
        state.active.retain(|item| item.until > now);
        if !state
            .active
            .iter()
            .any(|item| item.viewport == viewport && item.message == text)
        {
            state.active.push(NoticeItem {
                viewport,
                message: text.into(),
                started_at: now,
                until: now + NOTICE_SECONDS,
                success: false,
                cursor_pos: None,
                fade: false,
            });
        }
        while state.active.len() > 16 {
            state.active.remove(0);
        }
    });
}

pub fn success_notification(ctx: &egui::Context, key: &'static str) {
    success_message_at(ctx, key.to_owned(), None);
}

pub fn copy_text_with_toast(ctx: &egui::Context, text: String) {
    if text.is_empty() {
        return;
    }
    ctx.copy_text(text);
    let cursor = ctx.input(|i| i.pointer.latest_pos().or(i.pointer.interact_pos()));
    success_message_at(ctx, "msg.cfe5de1fa143a9e5".to_owned(), cursor);
}

pub fn success_message(ctx: &egui::Context, message: String) {
    success_message_at(ctx, message, None);
}

pub fn cursor_toast_with_fade(
    ctx: &egui::Context,
    key: &'static str,
    cursor_pos: Option<egui::Pos2>,
    duration_secs: f64,
) {
    let pos = cursor_pos.or_else(|| ctx.input(|i| i.pointer.latest_pos().or(i.pointer.interact_pos())));
    let pos = pos.unwrap_or_else(|| ctx.content_rect().center());
    success_message_at_with_options(ctx, key.to_owned(), Some(pos), duration_secs, true);
}

#[cfg(any(test, feature = "test-support"))]
pub fn cursor_toast_active(ctx: &egui::Context, key: &'static str) -> bool {
    let viewport = ctx.viewport_id();
    ctx.data(|data| {
        data.get_temp::<Notifications>(egui::Id::unique("app-notifications"))
            .is_some_and(|state| {
                state
                    .active
                    .iter()
                    .any(|item| item.viewport == viewport && item.success && item.message == key)
            })
    })
}

fn success_message_at(ctx: &egui::Context, message: String, cursor_pos: Option<egui::Pos2>) {
    success_message_at_with_options(ctx, message, cursor_pos, NOTICE_SECONDS, false);
}

fn success_message_at_with_options(
    ctx: &egui::Context,
    message: String,
    cursor_pos: Option<egui::Pos2>,
    duration_secs: f64,
    fade: bool,
) {
    let now = ctx.input(|i| i.time);
    let viewport = ctx.viewport_id();
    let duration = duration_secs.max(0.5);
    ctx.data_mut(|data| {
        let state =
            data.get_temp_mut_or_default::<Notifications>(egui::Id::unique("app-notifications"));
        if let Some(existing) = state
            .active
            .iter_mut()
            .find(|item| item.viewport == viewport && item.success && item.message == message)
        {
            existing.started_at = now;
            existing.until = now + duration;
            existing.fade = fade;
            if cursor_pos.is_some() {
                existing.cursor_pos = cursor_pos;
            }
        } else {
            state.active.push(NoticeItem {
                viewport,
                message,
                started_at: now,
                until: now + duration,
                success: true,
                cursor_pos,
                fade,
            });
        }
        while state.active.len() > 16 {
            state.active.remove(0);
        }
    });
    ctx.request_repaint();
}

pub fn cursor_toast_position(
    pointer: egui::Pos2,
    box_size: egui::Vec2,
    screen: egui::Rect,
) -> egui::Pos2 {
    let margin = 8.0;
    let gap_x = 12.0;
    let gap_y = 18.0;
    let mut x = pointer.x - box_size.x - gap_x;
    if x < screen.left() + margin {
        x = pointer.x + gap_x;
    }
    let max_x = (screen.right() - box_size.x - margin).max(screen.left() + margin);
    x = x.clamp(screen.left() + margin, max_x);

    let mut y = pointer.y + gap_y;
    if y + box_size.y > screen.bottom() - margin {
        y = pointer.y - box_size.y - 10.0;
    }
    let max_y = (screen.bottom() - box_size.y - margin).max(screen.top() + margin);
    y = y.clamp(screen.top() + margin, max_y);

    egui::pos2(x, y)
}

pub fn show_notifications(ctx: &egui::Context) {
    for key in crate::export_file::take_notices() {
        success_notification(ctx, key);
    }

    let already_copied = ctx.output(|o| {
        o.commands
            .iter()
            .any(|cmd| matches!(cmd, egui::OutputCommand::CopyText(text) if !text.is_empty()))
    });
    let pending_label_copy_id = egui::Id::unique("pending-label-copy-toast");
    let has_label_selection = ctx
        .plugin::<egui::text_selection::LabelSelectionState>()
        .lock()
        .has_selection();
    let dragged_release = ctx.input(|i| {
        i.pointer.primary_released()
            && i.pointer
                .press_origin()
                .zip(i.pointer.interact_pos())
                .is_some_and(|(a, b)| a.distance(b) > 3.0)
    });
    if dragged_release && has_label_selection && !already_copied {
        let cursor = ctx.input(|i| i.pointer.latest_pos().or(i.pointer.interact_pos()));
        ctx.data_mut(|d| d.insert_temp(pending_label_copy_id, cursor));
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestCopy);
        ctx.request_repaint();
    }
    let copy_event_for_label = !already_copied
        && has_label_selection
        && ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)));
    if copy_event_for_label {
        let saved_cursor = ctx
            .data_mut(|d| d.remove_temp::<Option<egui::Pos2>>(pending_label_copy_id))
            .flatten();
        let cursor = saved_cursor
            .or_else(|| ctx.input(|i| i.pointer.latest_pos().or(i.pointer.interact_pos())));
        cursor_toast_with_fade(ctx, "msg.cfe5de1fa143a9e5", cursor, 2.5);
    } else if already_copied {
        ctx.data_mut(|d| d.remove::<Option<egui::Pos2>>(pending_label_copy_id));
        let cursor = ctx.input(|i| i.pointer.latest_pos().or(i.pointer.interact_pos()));
        cursor_toast_with_fade(ctx, "msg.cfe5de1fa143a9e5", cursor, 2.5);
    }

    let now = ctx.input(|input| input.time);
    let viewport = ctx.viewport_id();
    let notices = ctx.data_mut(|data| {
        let state =
            data.get_temp_mut_or_default::<Notifications>(egui::Id::unique("app-notifications"));
        state.active.retain(|item| item.until > now);
        state
            .active
            .iter()
            .filter(|item| item.viewport == viewport)
            .cloned()
            .collect::<Vec<_>>()
    });
    if notices.is_empty() {
        return;
    }
    let (cursor_notices, corner_notices): (Vec<_>, Vec<_>) =
        notices.into_iter().partition(|item| item.cursor_pos.is_some());

    if !corner_notices.is_empty() {
        egui::Area::new(egui::Id::unique("app-notification-overlay"))
            .order(egui::Order::Tooltip)
            .anchor(egui::Align2::RIGHT_TOP, [-12., 12.])
            .interactable(false)
            .show(ctx, |ui| {
                ui.set_max_width((ctx.content_rect().width() - 24.).clamp(80., 480.));
                for item in &corner_notices {
                    egui::Frame::popup(ui.style())
                        .inner_margin(10.)
                        .show(ui, |ui| {
                            let visible = if item.success {
                                crate::i18n::text(&item.message)
                            } else {
                                item.message.as_str()
                            };
                            ui.add(
                                egui::Label::new(egui::RichText::new(visible).color(
                                    if item.success {
                                        egui::Color32::LIGHT_GREEN
                                    } else {
                                        egui::Color32::LIGHT_RED
                                    },
                                ))
                                .wrap(),
                            );
                        });
                    ctx.request_repaint_after(std::time::Duration::from_secs_f64(
                        (item.until - now).max(0.001),
                    ));
                }
            });
    }

    if let Some(item) = cursor_notices.last() {
        if let Some(pointer) = item.cursor_pos {
            let visible = if item.success {
                crate::i18n::text(&item.message)
            } else {
                item.message.as_str()
            };
            let remaining = (item.until - now).max(0.0);
            let reduced_motion = ctx.global_style().animation_time <= 0.0;
            let should_fade = item.fade && !reduced_motion;
            let alpha = if should_fade {
                let total = (item.until - item.started_at).max(0.1);
                let hold = (total * 0.25).min(0.7);
                let fade_window = (total - hold).max(0.1);
                if remaining >= fade_window {
                    1.0_f32
                } else {
                    (remaining / fade_window).clamp(0.0, 1.0) as f32
                }
            } else {
                1.0_f32
            };
            let text_color = egui::Color32::LIGHT_GREEN.gamma_multiply(alpha);
            let screen = ctx.content_rect();
            let max_w = (screen.width() - 24.0).clamp(80.0, 360.0);
            let font = egui::TextStyle::Body.resolve(&ctx.global_style());
            let galley = ctx.fonts_mut(|fonts| {
                fonts.layout(visible.to_owned(), font, text_color, max_w - 20.0)
            });
            let box_size = galley.size() + egui::vec2(22.0, 22.0);
            let pos = cursor_toast_position(pointer, box_size, screen);
            egui::Area::new(egui::Id::unique("app-cursor-notification-overlay"))
                .order(egui::Order::Tooltip)
                .fixed_pos(pos)
                .interactable(false)
                .show(ctx, |ui| {
                    ui.set_max_width(max_w);
                    let mut frame = egui::Frame::popup(ui.style()).inner_margin(10.);
                    if should_fade && alpha < 1.0 {
                        frame.fill = frame.fill.gamma_multiply(alpha);
                        frame.stroke.color = frame.stroke.color.gamma_multiply(alpha);
                        frame.shadow.color = frame.shadow.color.gamma_multiply(alpha);
                    }
                    frame.show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(visible).color(text_color),
                            )
                            .wrap(),
                        );
                    });
                });
            let next_delay = if should_fade {
                std::time::Duration::from_millis(33)
                    .min(std::time::Duration::from_secs_f64(remaining.max(0.001)))
            } else {
                std::time::Duration::from_secs_f64(remaining.max(0.001))
            };
            ctx.request_repaint_after(next_delay);
        }
    }
}

pub fn editor_save_badge(ui: &mut Ui, saving: bool, saved_at: Option<f64>) {
    let now = ui.input(|i| i.time);
    let (text, color, alpha) = if saving {
        (
            crate::i18n::text("msg.2fd7cd0f3d8753bf"),
            egui::Color32::from_rgb(255, 165, 50),
            1.0_f32,
        )
    } else if let Some(at) = saved_at {
        let elapsed = (now - at).max(0.0);
        if elapsed >= 3.0 {
            return;
        }
        let reduced_motion = ui.style().animation_time <= 0.0;
        let alpha = if reduced_motion || elapsed <= 1.5 {
            1.0
        } else {
            ((3.0 - elapsed) / 1.5).clamp(0.0, 1.0) as f32
        };
        if reduced_motion {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(
                (3.0 - elapsed).max(0.001),
            ));
        } else {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(33));
        }
        (
            crate::i18n::text("msg.2fe8f2fd72439d26"),
            egui::Color32::from_rgb(80, 225, 115),
            alpha,
        )
    } else {
        return;
    };
    let fill = egui::Color32::from_rgba_unmultiplied(0, 0, 0, (235.0 * alpha).round() as u8);
    let fg = color.gamma_multiply(alpha);
    let border = fg.gamma_multiply(0.55);
    egui::Frame::NONE
        .fill(fill)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .corner_radius(5.0)
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).color(fg).strong());
        });
}

#[cfg(any(test, feature = "test-support"))]
pub fn notification_active(ctx: &egui::Context, text: &str) -> bool {
    let now = ctx.input(|input| input.time);
    let viewport_id = ctx.viewport_id();
    ctx.data(|data| {
        data.get_temp::<Notifications>(egui::Id::unique("app-notifications"))
            .is_some_and(|state| {
                state.active.iter().any(|item| {
                    item.viewport == viewport_id && item.message == text && item.until > now
                })
            })
    })
}

pub fn field_label(ui: &mut Ui, text: impl Into<egui::WidgetText>) -> Response {
    ui.add(
        egui::Label::new(text)
            .extend()
            .sense(Sense::hover())
            .selectable(false),
    )
}

pub fn checkbox_enabled(ui: &mut Ui, enabled: bool, checked: &mut bool, label: &str) -> Response {
    let effective = enabled && ui.is_enabled();
    if effective {
        let mut response = ui.checkbox(checked, label);
        let auto_id = crate::ui_automation::register_node(
            ui.ctx(),
            None,
            None,
            crate::ui_automation::UiRole::Checkbox,
            label,
            &response,
            *checked,
            Some(if *checked { "true" } else { "false" }),
            crate::ui_automation::UiNodeSecurityClass::Public,
        );
        if !auto_id.is_empty()
            && crate::ui_automation::take_invoke_for(
                ui.ctx(),
                &auto_id,
                crate::ui_automation::UiNodeSecurityClass::Public,
                true,
            )
        {
            *checked = !*checked;
            response
                .flags
                .insert(egui::response::Flags::FAKE_PRIMARY_CLICKED);
            response.mark_changed();
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::CheckBox, true, *checked, label)
            });
        }
        return response;
    }
    ui.add_enabled_ui(false, |ui| {
        let spacing = ui.spacing();
        let inset = spacing.icon_width + spacing.icon_spacing;
        let galley = egui::WidgetText::from(label)
            .into_galley(ui, None, (ui.available_width() - inset).max(0.0), egui::TextStyle::Button);
        let size = (galley.size() + egui::vec2(inset, 0.0))
            .max(spacing.interact_size)
            .max(egui::vec2(0.0, spacing.icon_width));
        let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
        let visuals = ui.style().interact(&response);
        let (mark, square) = ui.spacing().icon_rectangles(rect);
        ui.painter().rect(
            square,
            visuals.corner_radius,
            visuals.bg_fill,
            visuals.bg_stroke,
            egui::StrokeKind::Inside,
        );
        if *checked {
            ui.painter().add(egui::Shape::line(
                vec![egui::pos2(mark.left(), mark.center().y), mark.center_bottom(), mark.right_top()],
                visuals.fg_stroke,
            ));
        }
        let text_pos = egui::pos2(rect.left() + inset, rect.center().y - galley.size().y * 0.5);
        ui.painter().galley(text_pos, galley, visuals.text_color());
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, false, *checked, label));
        let auto_id = crate::ui_automation::register_node(
            ui.ctx(),
            None,
            None,
            crate::ui_automation::UiRole::Checkbox,
            label,
            &response,
            *checked,
            Some(if *checked { "true" } else { "false" }),
            crate::ui_automation::UiNodeSecurityClass::Public,
        );
        if !auto_id.is_empty() {
            let _ = crate::ui_automation::take_invoke_for(
                ui.ctx(),
                &auto_id,
                crate::ui_automation::UiNodeSecurityClass::Public,
                false,
            );
        }
        response
    }).inner
}

pub fn button_enabled(ui: &mut Ui, enabled: bool, label: impl Into<egui::WidgetText>) -> Response {
    let effective = enabled && ui.is_enabled();
    let wt: egui::WidgetText = label.into();
    let label_text = wt.text().to_owned();
    let button = egui::Button::new(wt);
    let mut response = ui.add_enabled(effective, if effective { button } else { button.sense(Sense::hover()) });
    paint_button_focus_ring_if_focused(ui, response.rect, 4.0, effective && response.has_focus());
    let auto_id = crate::ui_automation::register_node(
        ui.ctx(),
        None,
        None,
        crate::ui_automation::UiRole::Button,
        &label_text,
        &response,
        false,
        None,
        crate::ui_automation::UiNodeSecurityClass::Public,
    );
    let invoked = !auto_id.is_empty()
        && crate::ui_automation::take_invoke_for(
            ui.ctx(),
            &auto_id,
            crate::ui_automation::UiNodeSecurityClass::Public,
            effective,
        );
    if invoked && effective {
        response
            .flags
            .insert(egui::response::Flags::FAKE_PRIMARY_CLICKED);
    }
    if !effective || invoked {
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, effective, &label_text));
    }
    response
}

pub fn selectable_value_enabled<Value: PartialEq>(
    ui: &mut Ui,
    enabled: bool,
    current_value: &mut Value,
    selected_value: Value,
    text: impl Into<egui::WidgetText>,
) -> Response {
    let effective = enabled && ui.is_enabled();
    let wt: egui::WidgetText = text.into();
    let label_text = wt.text().to_owned();
    let selected = *current_value == selected_value;
    if effective {
        let mut response = ui.selectable_label(selected, wt);
        let auto_id = crate::ui_automation::register_node(
            ui.ctx(),
            None,
            None,
            crate::ui_automation::UiRole::Radio,
            &label_text,
            &response,
            selected,
            None,
            crate::ui_automation::UiNodeSecurityClass::Public,
        );
        let invoked = !auto_id.is_empty()
            && crate::ui_automation::take_invoke_for(
                ui.ctx(),
                &auto_id,
                crate::ui_automation::UiNodeSecurityClass::Public,
                true,
            );
        if invoked {
            response
                .flags
                .insert(egui::response::Flags::FAKE_PRIMARY_CLICKED);
        }
        let mut new_selected = selected;
        if response.clicked() && *current_value != selected_value {
            *current_value = selected_value;
            new_selected = true;
            response.mark_changed();
        }
        if invoked {
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::RadioButton, true, new_selected, &label_text)
            });
        }
        return response;
    }
    ui.add_enabled_ui(false, |ui| {
        let galley = wt
            .into_galley(ui, None, ui.available_width().max(0.0), egui::TextStyle::Button);
        let padding = ui.spacing().button_padding;
        let size = (galley.size() + padding * 2.0).max(ui.spacing().interact_size);
        let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
        let visuals = ui.style().interact_selectable(&response, selected);
        if selected {
            ui.painter().rect(
                rect,
                visuals.corner_radius,
                visuals.weak_bg_fill,
                visuals.bg_stroke,
                egui::StrokeKind::Inside,
            );
        }
        let text_pos = egui::pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        );
        ui.painter().galley(text_pos, galley, visuals.text_color());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::RadioButton, false, selected, &label_text)
        });
        let auto_id = crate::ui_automation::register_node(
            ui.ctx(),
            None,
            None,
            crate::ui_automation::UiRole::Radio,
            &label_text,
            &response,
            selected,
            None,
            crate::ui_automation::UiNodeSecurityClass::Public,
        );
        if !auto_id.is_empty() {
            let _ = crate::ui_automation::take_invoke_for(
                ui.ctx(),
                &auto_id,
                crate::ui_automation::UiNodeSecurityClass::Public,
                false,
            );
        }
        response
    })
    .inner
}

pub fn text_edit_enabled<'a>(
    ui: &mut Ui,
    enabled: bool,
    edit: egui::TextEdit<'a>,
) -> Response {
    let effective = enabled && ui.is_enabled();
    let id = ui.next_auto_id();
    let auto_id_key = egui::Id::unique(("text-edit-auto-id", id));
    let mut orig_events: Option<Vec<egui::Event>> = None;
    if effective && (crate::ui_automation::is_collection_active(ui.ctx()) || cfg!(test)) {
        if let Some(prev_auto_id) = ui.ctx().data(|d| d.get_temp::<String>(auto_id_key)) {
            if !prev_auto_id.is_empty() {
                if let Some(value) = crate::ui_automation::take_set_value_for(
                    ui.ctx(),
                    &prev_auto_id,
                    crate::ui_automation::UiNodeSecurityClass::Public,
                    true,
                ) {
                    let clean = sanitize_singleline_segment(&value, false);
                    ui.memory_mut(|m| m.request_focus(id));
                    orig_events = Some(ui.input_mut(|input| {
                        let saved = std::mem::take(&mut input.events);
                        input.events.push(egui::Event::Key {
                            key: egui::Key::A,
                            physical_key: Some(egui::Key::A),
                            pressed: true,
                            repeat: false,
                            modifiers: egui::Modifiers::COMMAND,
                        });
                        input.events.push(egui::Event::Key {
                            key: egui::Key::Backspace,
                            physical_key: Some(egui::Key::Backspace),
                            pressed: true,
                            repeat: false,
                            modifiers: egui::Modifiers::NONE,
                        });
                        if !clean.is_empty() {
                            input.events.push(egui::Event::Text(clean));
                        }
                        saved
                    }));
                }
            }
        }
    }
    let mut response = if effective {
        pasteable_singleline_with_id(ui, id, edit.desired_width(ui.available_width()))
    } else {
        ui.add_enabled(
            false,
            edit.id(id).interactive(false).desired_width(ui.available_width()),
        )
    };
    if let Some(saved) = orig_events {
        ui.input_mut(|input| input.events = saved);
        response.mark_changed();
    }
    let auto_id = crate::ui_automation::register_node(
        ui.ctx(),
        None,
        None,
        crate::ui_automation::UiRole::TextInput,
        "",
        &response,
        false,
        None,
        crate::ui_automation::UiNodeSecurityClass::Public,
    );
    if !auto_id.is_empty() {
        ui.ctx().data_mut(|d| d.insert_temp(auto_id_key, auto_id.clone()));
        if !effective {
            let _ = crate::ui_automation::take_set_value_for(
                ui.ctx(),
                &auto_id,
                crate::ui_automation::UiNodeSecurityClass::Public,
                false,
            );
        }
    }
    response
}

pub fn clear_secret_text_edit_state(ctx: &egui::Context, id: egui::Id) {
    let mut state = egui::text_edit::TextEditState::default();
    state.clear_undoer();
    state.store(ctx, id);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SinglelinePasteKind {
    Single(String),
    Multiple(Vec<String>),
}

fn is_paste_line_break(ch: char) -> bool {
    matches!(
        ch,
        '\n' | '\r' | '\u{000B}' | '\u{000C}' | '\u{0085}' | '\u{2028}' | '\u{2029}'
    )
}

fn sanitize_singleline_segment(segment: &str, trim_end: bool) -> String {
    let mut out: String = segment
        .chars()
        .filter(|&c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{200b}' | '\u{2028}' | '\u{2029}' | '\u{2060}' | '\u{feff}'
                )
        })
        .collect();
    if trim_end {
        out.truncate(out.trim_end().len());
    }
    out
}

pub fn classify_singleline_paste(raw: &str, masked: bool) -> SinglelinePasteKind {
    if !raw.chars().any(is_paste_line_break) {
        return SinglelinePasteKind::Single(sanitize_singleline_segment(raw, !masked));
    }
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                let _ = chars.next();
            }
            lines.push(std::mem::take(&mut current));
        } else if is_paste_line_break(ch) {
            lines.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    lines.push(current);

    let non_empty: Vec<String> = lines
        .into_iter()
        .map(|line| sanitize_singleline_segment(&line, !masked))
        .filter(|line| {
            if masked {
                !line.is_empty()
            } else {
                !line.trim().is_empty()
            }
        })
        .collect();

    match non_empty.len() {
        0 => SinglelinePasteKind::Single(String::new()),
        1 => SinglelinePasteKind::Single(non_empty.into_iter().next().unwrap_or_default()),
        _ => SinglelinePasteKind::Multiple(non_empty),
    }
}

const SINGLELINE_PASTE_PENDING_KEY: &str = "singleline-multiline-paste-pending";
const SINGLELINE_PASTE_APPROVED_KEY: &str = "singleline-multiline-paste-approved";

#[derive(Clone)]
struct PendingSinglelinePaste {
    target_id: egui::Id,
    viewport_id: egui::ViewportId,
    lines: Vec<zeroize::Zeroizing<String>>,
    selected: usize,
    masked: bool,
    saved_cursor: Option<egui::text::CCursorRange>,
}

impl Default for PendingSinglelinePaste {
    fn default() -> Self {
        Self {
            target_id: egui::Id::NULL,
            viewport_id: egui::ViewportId::ROOT,
            lines: Vec::new(),
            selected: 0,
            masked: false,
            saved_cursor: None,
        }
    }
}

#[derive(Clone)]
struct ApprovedSinglelinePaste {
    target_id: egui::Id,
    text: zeroize::Zeroizing<String>,
    saved_cursor: Option<egui::text::CCursorRange>,
}

impl Default for ApprovedSinglelinePaste {
    fn default() -> Self {
        Self {
            target_id: egui::Id::NULL,
            text: zeroize::Zeroizing::new(String::new()),
            saved_cursor: None,
        }
    }
}

fn restore_singleline_cursor_and_focus(
    ctx: &egui::Context,
    id: egui::Id,
    saved_cursor: Option<egui::text::CCursorRange>,
) {
    if let Some(range) = saved_cursor {
        if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
            state.cursor.set_char_range(Some(range));
            state.store(ctx, id);
        }
    }
    ctx.memory_mut(|memory| memory.request_focus(id));
}

fn prepare_singleline_paste_events(ui: &Ui, id: egui::Id, masked: bool) {
    let approved_key = egui::Id::unique(SINGLELINE_PASTE_APPROVED_KEY);
    let approved = ui.ctx().data_mut(|data| {
        let matches = data
            .get_temp::<ApprovedSinglelinePaste>(approved_key)
            .is_some_and(|entry| entry.target_id == id);
        if matches {
            data.remove_temp::<ApprovedSinglelinePaste>(approved_key)
        } else {
            None
        }
    });
    if let Some(entry) = approved {
        restore_singleline_cursor_and_focus(ui.ctx(), id, entry.saved_cursor);
        ui.input_mut(|input| {
            input.events.push(egui::Event::Paste((*entry.text).clone()));
        });
        return;
    }

    if !ui.memory(|memory| memory.has_focus(id)) {
        return;
    }
    let saved_cursor = egui::TextEdit::load_state(ui.ctx(), id)
        .and_then(|state| state.cursor.char_range());
    let mut deferred_lines: Option<Vec<String>> = None;
    ui.input_mut(|input| {
        let mut idx = 0;
        while idx < input.events.len() {
            if let egui::Event::Paste(text) = &mut input.events[idx] {
                match classify_singleline_paste(text, masked) {
                    SinglelinePasteKind::Single(clean) => {
                        *text = clean;
                        idx += 1;
                    }
                    SinglelinePasteKind::Multiple(lines) => {
                        deferred_lines = Some(lines);
                        input.events.remove(idx);
                    }
                }
            } else {
                idx += 1;
            }
        }
    });
    if let Some(lines) = deferred_lines {
        let pending = PendingSinglelinePaste {
            target_id: id,
            viewport_id: ui.ctx().viewport_id(),
            lines: lines.into_iter().map(zeroize::Zeroizing::new).collect(),
            selected: 0,
            masked,
            saved_cursor,
        };
        ui.ctx().data_mut(|data| {
            data.insert_temp(egui::Id::unique(SINGLELINE_PASTE_PENDING_KEY), pending);
        });
        ui.ctx().request_repaint();
    }
}

fn show_singleline_paste_picker(ui: &Ui, id: egui::Id) {
    let pending_key = egui::Id::unique(SINGLELINE_PASTE_PENDING_KEY);
    let viewport_id = ui.ctx().viewport_id();
    let mut pending = match ui.ctx().data(|data| {
        data.get_temp::<PendingSinglelinePaste>(pending_key)
            .filter(|entry| entry.target_id == id && entry.viewport_id == viewport_id)
    }) {
        Some(entry) => entry,
        None => return,
    };

    crate::ui_dialogs::suppress_escape_close(ui.ctx());
    let escape = ui
        .ctx()
        .input_mut(|input| consume_key_exact(input, egui::Modifiers::NONE, egui::Key::Escape));
    let mut open = true;
    let mut chosen: Option<usize> = None;
    let mut cancel = false;

    egui::Window::new(crate::i18n::text("msg.69bd1217fc522f4c"))
        .id(egui::Id::unique(("singleline-paste-picker-modal", id)))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .default_width(420.0)
        .show(ui.ctx(), |ui| {
            let prompt = if pending.masked {
                crate::tr_format!("msg.f526fed5150dc0fc", count = pending.lines.len())
            } else {
                crate::tr_format!("msg.43ecca263077e1ce", count = pending.lines.len())
            };
            ui.add(egui::Label::new(prompt).wrap());
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .id_salt(("singleline-paste-lines", id))
                .max_height(160.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for (idx, line) in pending.lines.iter().enumerate() {
                        let label = if pending.masked {
                            crate::tr_format!(
                                "msg.7a9f34b4f394203e",
                                index = idx + 1,
                                chars = line.chars().count()
                            )
                        } else {
                            format!("{}. {}", idx + 1, line.as_str())
                        };
                        if ui
                            .selectable_label(pending.selected == idx, label)
                            .clicked()
                        {
                            pending.selected = idx;
                        }
                    }
                });
            if !pending.masked {
                if let Some(selected_line) = pending.lines.get(pending.selected) {
                    ui.add_space(6.0);
                    ui.small(crate::i18n::text("msg.e193d2bb223e0b9f"));
                    egui::Frame::NONE
                        .fill(egui::Color32::from_rgb(14, 18, 15))
                        .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(44, 62, 48)))
                        .inner_margin(6.0)
                        .corner_radius(4.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(selected_line.as_str()).monospace(),
                                )
                                .wrap(),
                            );
                        });
                }
            }
            ui.add_space(6.0);
            dialog_actions(ui, |ui| {
                if ui
                    .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                    .clicked()
                {
                    cancel = true;
                }
                if pending.selected > 0 {
                    if ui
                        .button(crate::i18n::text("msg.3d37ff34a878fb6d"))
                        .clicked()
                    {
                        chosen = Some(0);
                    }
                    if primary_action(ui, crate::i18n::text("msg.3d55703e563d6445")).clicked() {
                        chosen = Some(pending.selected);
                    }
                } else if primary_action(ui, crate::i18n::text("msg.3d37ff34a878fb6d")).clicked() {
                    chosen = Some(0);
                }
            });
        });

    if escape || !open || cancel {
        ui.ctx().data_mut(|data| {
            data.remove_temp::<PendingSinglelinePaste>(pending_key);
        });
        restore_singleline_cursor_and_focus(ui.ctx(), id, pending.saved_cursor);
        ui.ctx().request_repaint();
    } else if let Some(idx) = chosen {
        ui.ctx().data_mut(|data| {
            data.remove_temp::<PendingSinglelinePaste>(pending_key);
            if let Some(line) = pending.lines.get(idx).cloned() {
                data.insert_temp(
                    egui::Id::unique(SINGLELINE_PASTE_APPROVED_KEY),
                    ApprovedSinglelinePaste {
                        target_id: id,
                        text: line,
                        saved_cursor: pending.saved_cursor,
                    },
                );
            }
        });
        restore_singleline_cursor_and_focus(ui.ctx(), id, pending.saved_cursor);
        ui.ctx().request_repaint();
    } else {
        ui.ctx().data_mut(|data| {
            data.insert_temp(pending_key, pending);
        });
    }
}

fn sanitize_multiline_paste(pasted: &mut String) {
    let normalized = pasted.replace("\r\n", "\n").replace('\r', "\n");
    pasted.clear();
    for c in normalized.chars() {
        if (c == '\n' || c == '\t' || !c.is_control())
            && !matches!(
                c,
                '\u{200b}' | '\u{2028}' | '\u{2029}' | '\u{2060}' | '\u{feff}'
            )
        {
            pasted.push(c);
        }
    }
}

fn apply_pending_text_edit_undo(ui: &Ui, id: egui::Id) {
    let pending = ui.ctx().data_mut(|data| {
        data.remove_temp::<bool>(egui::Id::unique(("text-edit-pending-undo", id)))
            .unwrap_or(false)
    });
    if pending && ui.memory(|memory| memory.has_focus(id)) {
        ui.input_mut(|input| {
            input.events.push(egui::Event::Key {
                key: egui::Key::Z,
                physical_key: Some(egui::Key::Z),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            });
        });
    }
}

fn text_menu_caps_from_output(
    output: &egui::text_edit::TextEditOutput,
    editable: bool,
) -> TextMenuCaps {
    let cursor_range = output.state.cursor.char_range();
    let has_selection = cursor_range.is_some_and(|range| range.primary != range.secondary);
    let current_text = output.galley.text();
    let has_text = !current_text.is_empty();
    let can_undo = if editable {
        let undoer = output.state.undoer();
        let range = cursor_range.unwrap_or_else(|| {
            egui::text::CCursorRange::one(egui::text::CCursor::new(current_text.chars().count()))
        });
        undoer.has_undo(&(range, current_text.to_owned()))
    } else {
        false
    };
    TextMenuCaps {
        editable,
        masked: false,
        has_selection,
        has_text,
        can_undo,
    }
}

pub const MAX_SPLIT_PANES: usize = 4;
pub const SPLIT_RATIO_MIN: f32 = 0.15;
pub const SPLIT_RATIO_MAX: f32 = 0.85;
pub const SPLIT_RATIO_DEFAULT: f32 = 0.5;
pub const MIN_PANE_WIDTH_PT: f32 = 120.0;
pub const MIN_PANE_HEIGHT_PT: f32 = 72.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SplitLayout {
    #[default]
    Auto,
    SideBySide,
    Stacked,
    OnePlusTwo,
    TwoPlusOne,
    Grid2x2,
}

impl SplitLayout {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => crate::i18n::text("msg.8dca2f78313073c6"),
            Self::SideBySide => crate::i18n::text("msg.de5c415b1d45fd9f"),
            Self::Stacked => crate::i18n::text("msg.775c45dbe242aeba"),
            Self::OnePlusTwo => "1+2",
            Self::TwoPlusOne => "2+1",
            Self::Grid2x2 => "2×2",
        }
    }

    pub fn max_panes(self) -> usize {
        match self {
            Self::Auto | Self::SideBySide | Self::Stacked => 2,
            Self::OnePlusTwo | Self::TwoPlusOne => 3,
            Self::Grid2x2 => MAX_SPLIT_PANES,
        }
    }

    pub fn for_pane_count(self, count: usize) -> Self {
        match count {
            0..=2 => match self {
                Self::Auto | Self::SideBySide | Self::Stacked => self,
                Self::OnePlusTwo | Self::TwoPlusOne | Self::Grid2x2 => Self::Auto,
            },
            3 => match self {
                Self::OnePlusTwo | Self::TwoPlusOne => self,
                _ => Self::OnePlusTwo,
            },
            _ => Self::Grid2x2,
        }
    }

    pub fn rectangles(self, area: egui::Rect) -> [egui::Rect; 2] {
        let stacked = self == Self::Stacked || (self == Self::Auto && area.width() < 760.0);
        let center = area.center();
        if stacked {
            let gap = 4.0_f32.min(area.height() / 2.0);
            [
                egui::Rect::from_min_max(area.min, egui::pos2(area.right(), center.y - gap)),
                egui::Rect::from_min_max(egui::pos2(area.left(), center.y + gap), area.max),
            ]
        } else {
            let gap = 4.0_f32.min(area.width() / 2.0);
            [
                egui::Rect::from_min_max(area.min, egui::pos2(center.x - gap, area.bottom())),
                egui::Rect::from_min_max(egui::pos2(center.x + gap, area.top()), area.max),
            ]
        }
    }
}

pub const SPLIT_SNAP_PRESETS: &[(SplitLayout, f32)] = &[
    (SplitLayout::SideBySide, 0.50),
    (SplitLayout::SideBySide, 0.65),
    (SplitLayout::Stacked, 0.50),
    (SplitLayout::OnePlusTwo, 0.50),
    (SplitLayout::TwoPlusOne, 0.50),
    (SplitLayout::Grid2x2, 0.50),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplitSnapSelection {
    pub tab_index: usize,
    pub layout: SplitLayout,
    pub ratio: f32,
    pub slot: usize,
}

pub const SPLIT_TAB_BORDER_COLOR: egui::Color32 = egui::Color32::from_rgb(76, 224, 118);
pub const SPLIT_GROUP_FRAME_COLOR: egui::Color32 = egui::Color32::from_rgb(38, 116, 58);
pub const ACTIVE_TAB_BG_COLOR: egui::Color32 = egui::Color32::from_rgb(24, 56, 34);

const ACTIVE_SPLIT_SECTOR_RECTS_KEY: &str = "quasar-active-split-sector-rects";

pub fn set_active_split_sector_rects(ctx: &egui::Context, rects: &[egui::Rect]) {
    ctx.data_mut(|data| {
        if rects.is_empty() {
            data.remove_temp::<Vec<egui::Rect>>(egui::Id::unique(ACTIVE_SPLIT_SECTOR_RECTS_KEY));
        } else {
            data.insert_temp(
                egui::Id::unique(ACTIVE_SPLIT_SECTOR_RECTS_KEY),
                rects.to_vec(),
            );
        }
    });
}

fn active_split_sector_rects(ctx: &egui::Context) -> Vec<egui::Rect> {
    ctx.data(|data| {
        data.get_temp::<Vec<egui::Rect>>(egui::Id::unique(ACTIVE_SPLIT_SECTOR_RECTS_KEY))
            .unwrap_or_default()
    })
}

#[derive(Clone, Debug)]
pub struct ActiveSplitPreview {
    pub layout: SplitLayout,
    pub ratio: f32,
    pub secondary_ratio: f32,
    pub slot_titles: Vec<Option<String>>,
    pub tab_ids: Vec<u64>,
}

pub fn split_layout_preview_rects(
    area: egui::Rect,
    layout: SplitLayout,
    ratio: f32,
    secondary_ratio: f32,
    gap: f32,
) -> Vec<egui::Rect> {
    if area.width() <= 0.0 || area.height() <= 0.0 {
        return Vec::new();
    }
    let ratio = if ratio.is_finite() {
        ratio.clamp(SPLIT_RATIO_MIN, SPLIT_RATIO_MAX)
    } else {
        SPLIT_RATIO_DEFAULT
    };
    let secondary = if secondary_ratio.is_finite() {
        secondary_ratio.clamp(SPLIT_RATIO_MIN, SPLIT_RATIO_MAX)
    } else {
        SPLIT_RATIO_DEFAULT
    };
    let split_h = |rect: egui::Rect, r: f32| -> [egui::Rect; 2] {
        let g = gap.max(0.0).min((rect.width() - 2.0).max(0.0));
        let usable = (rect.width() - g).max(2.0);
        let first_w = (usable * r).clamp(1.0, (usable - 1.0).max(1.0));
        [
            egui::Rect::from_min_max(rect.min, egui::pos2(rect.left() + first_w, rect.bottom())),
            egui::Rect::from_min_max(
                egui::pos2((rect.left() + first_w + g).min(rect.right() - 1.0), rect.top()),
                rect.max,
            ),
        ]
    };
    let split_v = |rect: egui::Rect, r: f32| -> [egui::Rect; 2] {
        let g = gap.max(0.0).min((rect.height() - 2.0).max(0.0));
        let usable = (rect.height() - g).max(2.0);
        let first_h = (usable * r).clamp(1.0, (usable - 1.0).max(1.0));
        [
            egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), rect.top() + first_h)),
            egui::Rect::from_min_max(
                egui::pos2(rect.left(), (rect.top() + first_h + g).min(rect.bottom() - 1.0)),
                rect.max,
            ),
        ]
    };
    match layout {
        SplitLayout::Auto | SplitLayout::SideBySide => split_h(area, ratio).to_vec(),
        SplitLayout::Stacked => split_v(area, ratio).to_vec(),
        SplitLayout::OnePlusTwo => {
            let [left, right] = split_h(area, ratio);
            let [top_right, bottom_right] = split_v(right, secondary);
            vec![left, top_right, bottom_right]
        }
        SplitLayout::TwoPlusOne => {
            let [left, right] = split_h(area, ratio);
            let [top_left, bottom_left] = split_v(left, secondary);
            vec![top_left, bottom_left, right]
        }
        SplitLayout::Grid2x2 => {
            let [left, right] = split_h(area, ratio);
            let [top_left, bottom_left] = split_v(left, secondary);
            let [top_right, bottom_right] = split_v(right, secondary);
            vec![top_left, top_right, bottom_left, bottom_right]
        }
    }
}

pub const CURSOR_ENGLISH_COLOR: egui::Color32 = egui::Color32::from_rgb(76, 224, 118);
pub const CURSOR_NON_ENGLISH_COLOR: egui::Color32 = egui::Color32::from_rgb(255, 148, 42);

pub fn cursor_color_for_layout(is_english: bool) -> egui::Color32 {
    if is_english {
        CURSOR_ENGLISH_COLOR
    } else {
        CURSOR_NON_ENGLISH_COLOR
    }
}

#[allow(dead_code)]
fn hkl_is_english(hkl: usize) -> bool {
    let lang_id = hkl & 0xFFFF;
    let primary_lang = lang_id & 0x03FF;
    primary_lang == 0x09
}

#[allow(dead_code)]
fn xkb_layout_code_is_english(code: &str) -> bool {
    let base = code
        .split(['+', ':', '(', ','])
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    matches!(
        base.as_str(),
        "us" | "gb" | "en" | "au" | "ie" | "nz" | "za"
    ) || base.starts_with("en_")
        || base.starts_with("en-")
}

#[allow(dead_code)]
fn parse_gsettings_input_sources(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'(' {
            i += 1;
            let mut strings = Vec::with_capacity(2);
            while i < bytes.len() && bytes[i] != b')' {
                if bytes[i] == b'\'' || bytes[i] == b'"' {
                    let quote = bytes[i];
                    i += 1;
                    let start = i;
                    while i < bytes.len() && bytes[i] != quote {
                        i += 1;
                    }
                    if let Ok(s) = std::str::from_utf8(&bytes[start..i]) {
                        strings.push(s.to_owned());
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            if strings.len() >= 2 {
                out.push((strings[0].clone(), strings[1].clone()));
            }
        }
        i += 1;
    }
    out
}

#[allow(dead_code)]
fn gsettings_source_is_english(kind: &str, id: &str) -> bool {
    if kind.eq_ignore_ascii_case("xkb") {
        xkb_layout_code_is_english(id)
    } else {
        xkb_layout_code_is_english(id)
    }
}

#[allow(dead_code)]
fn text_layout_hint(text: &str) -> Option<bool> {
    let mut saw_ascii_alpha = false;
    for ch in text.chars() {
        if ch.is_alphabetic() {
            if !ch.is_ascii() {
                return Some(false);
            }
            saw_ascii_alpha = true;
        }
    }
    saw_ascii_alpha.then_some(true)
}

#[cfg(windows)]
pub fn is_english_keyboard_layout(_ctx: &egui::Context, _focused: bool) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };

    unsafe {
        let mut hkl = GetKeyboardLayout(0);
        if hkl.is_null() {
            let fg = GetForegroundWindow();
            if !fg.is_null() {
                let tid = GetWindowThreadProcessId(fg, std::ptr::null_mut());
                if tid != 0 {
                    hkl = GetKeyboardLayout(tid);
                }
            }
        }
        if hkl.is_null() {
            true
        } else {
            hkl_is_english(hkl as usize)
        }
    }
}

#[allow(dead_code)]
fn should_probe_x11_keyboard_layout(
    wayland_display: Option<&std::ffi::OsStr>,
    x11_display: Option<&std::ffi::OsStr>,
    winit_backend: Option<&str>,
) -> bool {
    let has_display = x11_display.is_some_and(|v| !v.is_empty());
    if !has_display {
        return false;
    }
    let has_wayland = wayland_display.is_some_and(|v| !v.is_empty());
    let forced_x11 = winit_backend.is_some_and(|v| v.eq_ignore_ascii_case("x11"));
    !has_wayland || forced_x11
}

#[cfg(target_os = "linux")]
mod linux_layout {
    use super::{
        gsettings_source_is_english, parse_gsettings_input_sources,
        should_probe_x11_keyboard_layout, text_layout_hint, xkb_layout_code_is_english,
    };
    use eframe::egui;
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Condvar, Mutex, OnceLock};
    use std::time::{Duration, Instant};

    struct Monitor {
        is_english: Arc<AtomicBool>,
        last_trigger_ms: AtomicU64,
        epoch: Instant,
        wake: Arc<(Mutex<Option<egui::Context>>, Condvar)>,
    }

    #[repr(C)]
    struct XkbStateRec {
        group: u8,
        _rest: [u8; 31],
    }

    type XInitThreads = unsafe extern "C" fn() -> std::ffi::c_int;
    type XOpenDisplay = unsafe extern "C" fn(*const std::ffi::c_char) -> *mut std::ffi::c_void;
    type XCloseDisplay = unsafe extern "C" fn(*mut std::ffi::c_void) -> std::ffi::c_int;
    type XkbGetState = unsafe extern "C" fn(
        *mut std::ffi::c_void,
        std::ffi::c_uint,
        *mut XkbStateRec,
    ) -> std::ffi::c_int;

    struct X11Api {
        open: XOpenDisplay,
        close: XCloseDisplay,
        get_state: XkbGetState,
    }

    // Keep libX11 loaded for process lifetime instead of dlopen/dlclose on a worker thread.
    fn x11_api() -> Option<&'static X11Api> {
        static API: OnceLock<Option<X11Api>> = OnceLock::new();
        API.get_or_init(|| unsafe {
            let x11 = libc::dlopen(b"libX11.so.6\0".as_ptr().cast(), libc::RTLD_LAZY);
            if x11.is_null() {
                return None;
            }
            let init_sym = libc::dlsym(x11, b"XInitThreads\0".as_ptr().cast());
            let open_sym = libc::dlsym(x11, b"XOpenDisplay\0".as_ptr().cast());
            let close_sym = libc::dlsym(x11, b"XCloseDisplay\0".as_ptr().cast());
            let state_sym = libc::dlsym(x11, b"XkbGetState\0".as_ptr().cast());
            if open_sym.is_null() || close_sym.is_null() || state_sym.is_null() {
                return None;
            }
            if !init_sym.is_null() {
                let init_threads: XInitThreads = std::mem::transmute(init_sym);
                let _ = init_threads();
            }
            Some(X11Api {
                open: std::mem::transmute(open_sym),
                close: std::mem::transmute(close_sym),
                get_state: std::mem::transmute(state_sym),
            })
        })
        .as_ref()
    }

    fn query_gnome_input_source_english() -> Option<bool> {
        let run = |key: &str| -> Option<String> {
            let out = Command::new("gsettings")
                .args(["get", "org.gnome.desktop.input-sources", key])
                .output()
                .ok()?;
            if !out.status.success() {
                return None;
            }
            String::from_utf8(out.stdout).ok()
        };
        if let Some(mru) = run("mru-sources") {
            let parsed = parse_gsettings_input_sources(&mru);
            if let Some((kind, id)) = parsed.first() {
                return Some(gsettings_source_is_english(kind, id));
            }
        }
        let sources_raw = run("sources")?;
        let sources = parse_gsettings_input_sources(&sources_raw);
        if sources.is_empty() {
            return None;
        }
        let idx = run("current")
            .and_then(|s| s.split_whitespace().last()?.parse::<usize>().ok())
            .unwrap_or(0);
        let (kind, id) = sources.get(idx).or_else(|| sources.first())?;
        Some(gsettings_source_is_english(kind, id))
    }

    fn query_x11_layout_english() -> Option<bool> {
        let wayland = std::env::var_os("WAYLAND_DISPLAY");
        let display = std::env::var_os("DISPLAY");
        let backend = std::env::var("WINIT_UNIX_BACKEND").ok();
        if !should_probe_x11_keyboard_layout(
            wayland.as_deref(),
            display.as_deref(),
            backend.as_deref(),
        ) {
            return None;
        }
        let api = x11_api()?;
        let group = unsafe {
            let mut result = None;
            let dpy = (api.open)(std::ptr::null());
            if !dpy.is_null() {
                let mut st = XkbStateRec {
                    group: 0,
                    _rest: [0; 31],
                };
                if (api.get_state)(dpy, 0x0100, &mut st) == 0 {
                    result = Some(usize::from(st.group));
                }
                (api.close)(dpy);
            }
            result
        }?;

        let out = Command::new("setxkbmap").arg("-query").output().ok()?;
        if !out.status.success() {
            return None;
        }
        let stdout = String::from_utf8(out.stdout).ok()?;
        let layouts_line = stdout
            .lines()
            .find_map(|line| line.strip_prefix("layout:"))?
            .trim();
        let layouts: Vec<&str> = layouts_line
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        let active = layouts.get(group).or_else(|| layouts.first())?;
        Some(xkb_layout_code_is_english(active))
    }

    fn probe_linux_layout_english() -> Option<bool> {
        query_gnome_input_source_english().or_else(query_x11_layout_english)
    }

    fn monitor() -> &'static Monitor {
        static MONITOR: OnceLock<Monitor> = OnceLock::new();
        MONITOR.get_or_init(|| {
            let is_english = Arc::new(AtomicBool::new(true));
            let wake = Arc::new((Mutex::new(None::<egui::Context>), Condvar::new()));
            let worker_flag = Arc::clone(&is_english);
            let worker_wake = Arc::clone(&wake);
            let _ = std::thread::Builder::new()
                .name("quasar-kbd-layout".into())
                .spawn(move || loop {
                    let ctx = {
                        let (lock, cv) = &*worker_wake;
                        let mut guard = match lock.lock() {
                            Ok(g) => g,
                            Err(poison) => poison.into_inner(),
                        };
                        while guard.is_none() {
                            guard = match cv.wait(guard) {
                                Ok(g) => g,
                                Err(poison) => poison.into_inner(),
                            };
                        }
                        guard.take()
                    };
                    if let Some(eng) = probe_linux_layout_english() {
                        let prev = worker_flag.swap(eng, Ordering::AcqRel);
                        if prev != eng {
                            if let Some(c) = ctx {
                                c.request_repaint();
                            }
                        }
                    }
                    std::thread::sleep(Duration::from_millis(80));
                });
            Monitor {
                is_english,
                last_trigger_ms: AtomicU64::new(0),
                epoch: Instant::now(),
                wake,
            }
        })
    }

    pub fn is_english(ctx: &egui::Context, focused: bool) -> bool {
        let m = monitor();
        if focused {
            let mut has_input_activity = false;
            ctx.input(|i| {
                for ev in &i.events {
                    match ev {
                        egui::Event::Text(text) => {
                            if let Some(hint) = text_layout_hint(text) {
                                m.is_english.store(hint, Ordering::Release);
                            }
                            has_input_activity = true;
                        }
                        egui::Event::Key { .. } => {
                            has_input_activity = true;
                        }
                        _ => {}
                    }
                }
                if i.modifiers.alt || i.modifiers.shift || i.modifiers.ctrl {
                    has_input_activity = true;
                }
            });
            let now_ms = m.epoch.elapsed().as_millis() as u64;
            let min_interval = if has_input_activity { 80 } else { 350 };
            let last = m.last_trigger_ms.load(Ordering::Acquire);
            if now_ms.saturating_sub(last) >= min_interval
                && m.last_trigger_ms
                    .compare_exchange(last, now_ms, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
            {
                let (lock, cv) = &*m.wake;
                if let Ok(mut guard) = lock.try_lock() {
                    *guard = Some(ctx.clone());
                    cv.notify_one();
                }
            }
        }
        m.is_english.load(Ordering::Acquire)
    }
}

#[cfg(target_os = "linux")]
pub fn is_english_keyboard_layout(ctx: &egui::Context, focused: bool) -> bool {
    linux_layout::is_english(ctx, focused)
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn is_english_keyboard_layout(_ctx: &egui::Context, _focused: bool) -> bool {
    true
}

pub fn command_button(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    selected: bool,
    enabled: bool,
) -> egui::Response {
    let response = icon_button(ui, icon, label, selected, enabled);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    reveal_focused(ui, &response);
    response.on_disabled_hover_text(label)
}

pub fn command_menu<R>(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    let menu = icon_menu(ui, icon, label, contents);
    menu.response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    reveal_focused(ui, &menu.response);
    menu
}

pub fn command_menu_keep_open<R>(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    let response = sized_icon_button_inner(
        ui,
        icon,
        label,
        false,
        true,
        CONTROL,
        0.,
        crate::ui_automation::UiRole::MenuButton,
    );
    let inner = egui::Popup::menu(&response)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            configure_singleline_menu(ui);
            contents(ui)
        })
        .map(|menu| menu.inner);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    reveal_focused(ui, &response);
    egui::InnerResponse::new(inner, response)
}

pub fn take_font_zoom_with_reset_for(
    events: &mut Vec<egui::Event>,
    keys: bool,
    wheel: bool,
) -> (f32, bool) {
    let mut steps = 0.0_f32;
    let mut reset = false;
    let ctrl = |m: &egui::Modifiers| m.ctrl && !m.alt && !m.mac_cmd;
    let mut zoom_key = false;
    events.retain(|event| {
        let change = match event {
            egui::Event::Key {
                key,
                pressed,
                modifiers,
                ..
            } if keys && ctrl(modifiers) => {
                if *key == egui::Key::Num0 {
                    zoom_key = *pressed;
                    if *pressed {
                        reset = true;
                    }
                    0.0_f32
                } else {
                    let change = match key {
                        egui::Key::Plus | egui::Key::Equals => 1.0_f32,
                        egui::Key::Minus => -1.0_f32,
                        _ => return true,
                    };
                    zoom_key = *pressed;
                    if *pressed {
                        change
                    } else {
                        0.0_f32
                    }
                }
            }
            egui::Event::Text(text)
                if zoom_key && matches!(text.as_str(), "+" | "=" | "-" | "0") =>
            {
                return false;
            }
            egui::Event::MouseWheel {
                unit,
                delta,
                modifiers,
                ..
            } if wheel && ctrl(modifiers) && delta.y != 0.0_f32 => {
                zoom_key = false;
                match unit {
                    egui::MouseWheelUnit::Point => (delta.y / 36.0_f32).clamp(-4.0_f32, 4.0_f32),
                    _ => delta.y.clamp(-4.0_f32, 4.0_f32),
                }
            }
            _ => {
                zoom_key = false;
                return true;
            }
        };
        steps += change;
        false
    });
    (steps, reset)
}

pub fn secret_field_border_color(layout_english: bool) -> egui::Color32 {
    cursor_color_for_layout(layout_english)
}

fn register_secret_input(
    ctx: &egui::Context,
    response: &Response,
    i18n_key: &'static str,
    enabled: bool,
) {
    let auto_id = crate::ui_automation::register_node(
        ctx,
        None,
        Some(i18n_key),
        crate::ui_automation::UiRole::SecretInput,
        "",
        response,
        false,
        None,
        crate::ui_automation::UiNodeSecurityClass::MaskedSecret,
    );
    crate::ui_automation::register_secret_rect(
        ctx,
        response.rect,
        crate::ui_automation::UiRole::SecretInput,
        (!auto_id.is_empty()).then_some(auto_id.as_str()),
    );
    if !auto_id.is_empty() {
        let _ = crate::ui_automation::take_invoke_for(
            ctx,
            &auto_id,
            crate::ui_automation::UiNodeSecurityClass::MaskedSecret,
            enabled,
        );
        let _ = crate::ui_automation::take_set_value_for(
            ctx,
            &auto_id,
            crate::ui_automation::UiNodeSecurityClass::MaskedSecret,
            enabled,
        );
    }
}

pub fn secret_text_edit_enabled(
    ui: &mut Ui,
    enabled: bool,
    id: egui::Id,
    size: Option<egui::Vec2>,
    text: &mut String,
) -> Response {
    let effective = enabled && ui.is_enabled();
    if effective {
        let focused = ui.memory(|memory| memory.has_focus(id));
        if focused {
            ui.input_mut(|input| {
                input
                    .events
                    .retain(|event| !matches!(event, egui::Event::Cut | egui::Event::Copy));
            });
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        }
        let layout_english = is_english_keyboard_layout(ui.ctx(), focused);
        let border_color = secret_field_border_color(layout_english);
        prepare_singleline_paste_events(ui, id, true);
        let mut edit = egui::TextEdit::singleline(text)
            .id(id)
            .password(true)
            .desired_width(f32::INFINITY);
        let (mut output, outer_rect) = ui
            .scope(|ui| {
                let inactive_width = if focused { 1.5_f32 } else { 1.0_f32 };
                ui.visuals_mut().widgets.inactive.bg_stroke =
                    egui::Stroke::new(inactive_width, border_color);
                ui.visuals_mut().widgets.hovered.bg_stroke =
                    egui::Stroke::new(1.5_f32, border_color);
                ui.visuals_mut().widgets.active.bg_stroke =
                    egui::Stroke::new(1.5_f32, border_color);
                ui.visuals_mut().selection.stroke = egui::Stroke::new(1.5_f32, border_color);
                if let Some(size) = size {
                    edit = edit.min_size(size);
                    let allocated = ui.allocate_ui_with_layout(
                        size,
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| edit.show(ui),
                    );
                    (allocated.inner, Some(allocated.response.rect))
                } else {
                    (edit.show(ui), None)
                }
            })
            .inner;
        if let Some(rect) = outer_rect {
            output.response.rect = rect;
        }
        ui.painter().rect_stroke(
            output.response.rect,
            ui.visuals().widgets.inactive.corner_radius,
            egui::Stroke::new(if focused { 1.5_f32 } else { 1.25_f32 }, border_color),
            egui::StrokeKind::Inside,
        );
        output.state.clear_undoer();
        if text.is_empty() {
            output.state.cursor.set_char_range(None);
        }
        output.state.store(ui.ctx(), output.response.id);
        text_edit_context_menu_ex(
            &output.response,
            TextMenuCaps {
                editable: true,
                masked: true,
                has_selection: false,
                has_text: !text.is_empty(),
                can_undo: false,
            },
        );
        show_singleline_paste_picker(ui, id);
        register_secret_input(ui.ctx(), &output.response, "secret.singleline", true);
        output.response.response
    } else {
        if text.is_empty() {
            clear_secret_text_edit_state(ui.ctx(), id);
        }
        let edit = egui::TextEdit::singleline(text)
            .id(id)
            .password(true)
            .interactive(false)
            .desired_width(f32::INFINITY);
        let response = if let Some(size) = size {
            ui.add_enabled_ui(false, |ui| ui.add_sized(size, edit)).inner
        } else {
            ui.add_enabled(false, edit)
        };
        register_secret_input(ui.ctx(), &response, "secret.singleline", false);
        response
    }
}

pub fn secret_multiline_edit_enabled(
    ui: &mut Ui,
    enabled: bool,
    id: egui::Id,
    desired_rows: usize,
    text: &mut String,
) -> Response {
    ui.ctx()
        .data_mut(|data| data.insert_temp(egui::Id::unique(("multiline-text-edit", id)), true));
    let effective = enabled && ui.is_enabled();
    if effective {
        let focused = ui.memory(|memory| memory.has_focus(id));
        if focused {
            ui.input_mut(|input| {
                input
                    .events
                    .retain(|event| !matches!(event, egui::Event::Cut | egui::Event::Copy));
                for event in &mut input.events {
                    if let egui::Event::Paste(pasted) = event {
                        sanitize_multiline_paste(pasted);
                    }
                }
            });
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        }
        let layout_english = is_english_keyboard_layout(ui.ctx(), focused);
        let border_color = secret_field_border_color(layout_english);
        let mut output = ui
            .scope(|ui| {
                let inactive_width = if focused { 1.5_f32 } else { 1.0_f32 };
                ui.visuals_mut().widgets.inactive.bg_stroke =
                    egui::Stroke::new(inactive_width, border_color);
                ui.visuals_mut().widgets.hovered.bg_stroke =
                    egui::Stroke::new(1.5_f32, border_color);
                ui.visuals_mut().widgets.active.bg_stroke =
                    egui::Stroke::new(1.5_f32, border_color);
                ui.visuals_mut().selection.stroke = egui::Stroke::new(1.5_f32, border_color);
                egui::TextEdit::multiline(text)
                    .id(id)
                    .password(true)
                    .desired_rows(desired_rows)
                    .desired_width(f32::INFINITY)
                    .show(ui)
            })
            .inner;
        ui.painter().rect_stroke(
            output.response.rect,
            ui.visuals().widgets.inactive.corner_radius,
            egui::Stroke::new(if focused { 1.5_f32 } else { 1.25_f32 }, border_color),
            egui::StrokeKind::Inside,
        );
        output.state.clear_undoer();
        if text.is_empty() {
            output.state.cursor.set_char_range(None);
        }
        output.state.store(ui.ctx(), output.response.id);
        text_edit_context_menu_ex(
            &output.response,
            TextMenuCaps {
                editable: true,
                masked: true,
                has_selection: false,
                has_text: !text.is_empty(),
                can_undo: false,
            },
        );
        register_secret_input(ui.ctx(), &output.response, "secret.multiline", true);
        output.response.response
    } else {
        if text.is_empty() {
            clear_secret_text_edit_state(ui.ctx(), id);
        }
        let response = ui.add_enabled(
            false,
            egui::TextEdit::multiline(text)
                .id(id)
                .password(true)
                .desired_rows(desired_rows)
                .interactive(false)
                .desired_width(f32::INFINITY),
        );
        register_secret_input(ui.ctx(), &response, "secret.multiline", false);
        response
    }
}

pub fn sized_text_edit_enabled<'a>(
    ui: &mut Ui,
    enabled: bool,
    size: impl Into<egui::Vec2>,
    edit: egui::TextEdit<'a>,
) -> Response {
    let effective = enabled && ui.is_enabled();
    let size = size.into();
    if effective {
        let id = ui.next_auto_id();
        apply_pending_text_edit_undo(ui, id);
        prepare_singleline_paste_events(ui, id, false);
        let response = ui.add_sized(size, edit.id(id).desired_width(f32::INFINITY));
        text_edit_context_menu(&response, true);
        show_singleline_paste_picker(ui, id);
        response
    } else {
        ui.add_enabled_ui(false, |ui| {
            ui.add_sized(size, edit.interactive(false).desired_width(f32::INFINITY))
        })
        .inner
    }
}

pub fn drag_value_enabled<Num: egui::emath::Numeric>(
    ui: &mut Ui,
    enabled: bool,
    value: &mut Num,
    range: std::ops::RangeInclusive<Num>,
    width: Option<f32>,
) -> Response {
    let effective = enabled && ui.is_enabled();
    let min_v = range.start().to_f64();
    let max_v = range.end().to_f64();
    let format_num = |num: f64| -> String {
        if Num::INTEGRAL {
            format!("{}", num.round() as i64)
        } else {
            format!("{num}")
        }
    };
    let box_w = width.unwrap_or(72.0);
    if !effective {
        let mut display = format_num(value.to_f64());
        return ui
            .add_enabled_ui(false, |ui| {
                ui.add_sized(
                    [box_w, 28.],
                    egui::TextEdit::singleline(&mut display)
                        .interactive(false)
                        .align(egui::Align2::CENTER_CENTER)
                        .desired_width(f32::INFINITY),
                )
            })
            .inner;
    }
    let id = ui.next_auto_id();
    apply_pending_text_edit_undo(ui, id);
    let state_id = id.with("num-buf");
    let focused = ui.memory(|m| m.has_focus(id));
    let mut buf = if focused {
        ui.data_mut(|d| {
            d.get_temp::<String>(state_id)
                .unwrap_or_else(|| format_num(value.to_f64()))
        })
    } else {
        format_num(value.to_f64())
    };
    let mut stepped = false;
    if focused {
        let step_delta = if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp))
        {
            1.0
        } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)) {
            -1.0
        } else {
            0.0
        };
        if step_delta != 0.0 {
            let next = (value.to_f64() + step_delta).clamp(min_v, max_v);
            *value = Num::from_f64(next);
            buf = format_num(value.to_f64());
            ui.data_mut(|d| d.insert_temp(state_id, buf.clone()));
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
                let end = egui::text::CCursor::new(buf.chars().count());
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::one(end)));
                state.store(ui.ctx(), id);
            }
            stepped = true;
        }
    }
    let mut response = ui.add_sized(
        [box_w, 28.],
        egui::TextEdit::singleline(&mut buf)
            .id(id)
            .align(egui::Align2::CENTER_CENTER)
            .desired_width(f32::INFINITY),
    );
    if stepped {
        response.mark_changed();
    }
    text_edit_context_menu(&response, true);
    if response.gained_focus() {
        buf = format_num(value.to_f64());
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
            state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(buf.chars().count()),
            )));
            state.store(ui.ctx(), id);
        }
        ui.data_mut(|d| d.insert_temp(state_id, buf.clone()));
        ui.ctx().request_repaint();
    } else if response.has_focus() && !stepped && response.changed() {
        let allow_minus = min_v < 0.0;
        let allow_dot = !Num::INTEGRAL;
        let mut filtered = String::with_capacity(buf.len());
        for (idx, ch) in buf.chars().enumerate() {
            if ch.is_ascii_digit()
                || (allow_minus && ch == '-' && idx == 0)
                || (allow_dot && ch == '.' && !filtered.contains('.'))
            {
                filtered.push(ch);
            }
        }
        let was_filtered = filtered != buf;
        buf = filtered;
        if let Ok(parsed) = buf.parse::<f64>() {
            if parsed.is_finite() {
                let clamped = parsed.clamp(min_v, max_v);
                *value = Num::from_f64(clamped);
            }
        }
        ui.data_mut(|d| d.insert_temp(state_id, buf.clone()));
        if was_filtered {
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
                let len = buf.chars().count();
                if let Some(range) = state.cursor.char_range() {
                    let p = range.primary.index.0.min(len);
                    let s = range.secondary.index.0.min(len);
                    state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                        egui::text::CCursor::new(s),
                        egui::text::CCursor::new(p),
                    )));
                    state.store(ui.ctx(), id);
                }
            }
            ui.ctx().request_repaint();
        }
    }
    if response.lost_focus() {
        if let Ok(parsed) = buf.trim().parse::<f64>() {
            if parsed.is_finite() {
                let clamped = parsed.clamp(min_v, max_v);
                *value = Num::from_f64(clamped);
            }
        }
        ui.data_mut(|d| d.remove::<String>(state_id));
        if buf != format_num(value.to_f64()) {
            ui.ctx().request_repaint();
        }
    }
    response
}

pub fn combo_box_enabled<R>(
    ui: &mut Ui,
    enabled: bool,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    width: Option<f32>,
    wrap: bool,
    selected_text: impl Into<egui::WidgetText>,
    menu_contents: impl FnOnce(&mut Ui) -> R,
) -> Response {
    let effective = enabled && ui.is_enabled();
    let wt: egui::WidgetText = selected_text.into();
    let label_text = wt.text().to_owned();
    let mut response = if effective {
        let mut combo = egui::ComboBox::from_id_salt(id_salt).selected_text(wt);
        if let Some(w) = width {
            combo = combo.width(w);
        }
        if wrap {
            combo = combo.wrap();
        }
        combo.show_ui(ui, menu_contents).response
    } else {
        ui.add_enabled_ui(false, |ui| {
            let desired_w = width.unwrap_or_else(|| ui.spacing().combo_width);
            let icon_space = 18.0;
            let wrap_width = (desired_w - ui.spacing().button_padding.x * 2.0 - icon_space).max(24.0);
            let galley = wt.into_galley(ui, wrap.then_some(egui::TextWrapMode::Wrap), wrap_width, egui::TextStyle::Button);
            let height = (galley.size().y + ui.spacing().button_padding.y * 2.0).max(ui.spacing().interact_size.y);
            let actual_w = if width.is_some() {
                desired_w
            } else {
                (galley.size().x + ui.spacing().button_padding.x * 2.0 + icon_space).max(desired_w)
            };
            let (rect, response) = ui.allocate_exact_size(egui::vec2(actual_w, height), Sense::hover());
            let visuals = *ui.style().interact(&response);
            ui.painter().rect(
                rect,
                visuals.corner_radius,
                visuals.bg_fill,
                visuals.bg_stroke,
                egui::StrokeKind::Inside,
            );
            let text_pos = egui::pos2(
                rect.left() + ui.spacing().button_padding.x,
                rect.center().y - galley.size().y * 0.5,
            );
            ui.painter().galley(text_pos, galley, visuals.text_color());
            let cx = rect.right() - 10.0;
            let cy = rect.center().y;
            ui.painter().add(egui::Shape::line(
                vec![
                    egui::pos2(cx - 3.5, cy - 1.5),
                    egui::pos2(cx, cy + 2.0),
                    egui::pos2(cx + 3.5, cy - 1.5),
                ],
                visuals.fg_stroke,
            ));
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::ComboBox, false, &label_text)
            });
            response
        })
        .inner
    };
    let auto_id = crate::ui_automation::register_node(
        ui.ctx(),
        None,
        None,
        crate::ui_automation::UiRole::ComboBox,
        &label_text,
        &response,
        false,
        Some(&label_text),
        crate::ui_automation::UiNodeSecurityClass::Public,
    );
    if !auto_id.is_empty()
        && crate::ui_automation::take_invoke_for(
            ui.ctx(),
            &auto_id,
            crate::ui_automation::UiNodeSecurityClass::Public,
            effective,
        )
        && effective
    {
        response
            .flags
            .insert(egui::response::Flags::FAKE_PRIMARY_CLICKED);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::ComboBox, true, &label_text)
        });
    }
    response
}

pub fn measure_caption_width(ui: &egui::Ui, labels: &[&str]) -> f32 {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let color = ui.visuals().text_color();
    labels
        .iter()
        .map(|label| {
            ui.painter()
                .layout_no_wrap((*label).into(), font.clone(), color)
                .size()
                .x
        })
        .fold(0_f32, f32::max)
}

pub fn connection_field_with_width(
    ui: &mut egui::Ui,
    label: &str,
    caption_width: f32,
    contents: impl FnOnce(&mut egui::Ui),
) {
    const MIN_INPUT_WIDTH: f32 = 120.0;
    let own_width = measure_caption_width(ui, &[label]);
    let desired_caption = caption_width.max(own_width);
    let available = ui.available_width();
    let max_caption = (available * 0.40).min((available - MIN_INPUT_WIDTH - GAP).max(0.0));
    if desired_caption > max_caption || available < MIN_INPUT_WIDTH + GAP + 40.0 {
        ui.vertical(|ui| {
            ui.add(
                egui::Label::new(label)
                    .wrap()
                    .sense(Sense::hover())
                    .selectable(false),
            );
            contents(ui);
        });
        return;
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        ui.allocate_ui_with_layout(
            egui::vec2(desired_caption, 28.),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(desired_caption);
                field_label(ui, label);
            },
        );
        contents(ui);
    });
}

pub fn connection_field(
    ui: &mut egui::Ui,
    label: &str,
    right: bool,
    contents: impl FnOnce(&mut egui::Ui),
) {
    let labels = if right {
        [
            crate::i18n::text("msg.cb1a2074b3a027ff"),
            crate::i18n::text("msg.7ad4b7be8f9b03c5"),
        ]
    } else {
        [
            crate::i18n::text("msg.2a5c42af7c00743b"),
            crate::i18n::text("msg.2dc15cfdf25f3ad1"),
        ]
    };
    let width = measure_caption_width(ui, &labels);
    connection_field_with_width(ui, label, width, contents);
}
pub fn connection_pair(
    ui: &mut egui::Ui,
    left: impl FnOnce(&mut egui::Ui),
    right: impl FnOnce(&mut egui::Ui),
) {
    if ui.available_width() < 560. {
        left(ui);
        right(ui);
        return;
    }
    let width = (ui.available_width() - 12.) * 0.5;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.;
        ui.allocate_ui_with_layout(
            egui::vec2(width, 28.),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_min_width(width);
                left(ui);
            },
        );
        ui.allocate_ui_with_layout(
            egui::vec2(width, 28.),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_min_width(width);
                right(ui);
            },
        );
    });
}

#[derive(Clone, Default)]
struct PanelPreference {
    widths: Vec<f32>,
    error: Option<String>,
    generation: u64,
}
type PanelPreferences =
    std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<String, PanelPreference>>>;
enum PanelWrite {
    Load(String, egui::Context),
    Reload(String, egui::Context),
    Save(String, Vec<f32>, egui::Context),
    Flush(std::sync::mpsc::Sender<()>),
}
struct PanelStore {
    cache: PanelPreferences,
    sender: std::sync::mpsc::Sender<PanelWrite>,
}
static PANEL_STORE: std::sync::OnceLock<PanelStore> = std::sync::OnceLock::new();
fn panel_store() -> &'static PanelStore {
    PANEL_STORE.get_or_init(|| {
        let cache: PanelPreferences = Default::default();
        let shared = cache.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut pending = std::collections::BTreeMap::new();
            loop {
                let mut flush = false;
                let mut completed = None;
                match receiver.recv_timeout(std::time::Duration::from_millis(150)) {
                    Ok(PanelWrite::Load(key, ctx)) => {
                        let result =
                            crate::storage::load::<Vec<f32>>(&format!("panel-layout-{key}.json"));
                        let value = match result {
                            Ok(widths) => PanelPreference {
                                widths,
                                error: None,
                                generation: 1,
                            },
                            Err(error) => PanelPreference {
                                widths: Vec::new(),
                                error: Some(error.to_string()),
                                generation: 1,
                            },
                        };
                        let needs_repaint = !value.widths.is_empty() || value.error.is_some();
                        let mut cache = shared.lock().unwrap_or_else(|e| e.into_inner());
                        let applied = if cache.get(&key).is_none_or(|value| value.widths.is_empty())
                        {
                            cache.insert(key, value);
                            true
                        } else {
                            false
                        };
                        drop(cache);
                        if applied && needs_repaint {
                            ctx.request_repaint();
                        }
                    }
                    Ok(PanelWrite::Reload(key, ctx)) => {
                        if pending.contains_key(&key) {
                            continue;
                        }
                        if let Ok(widths) =
                            crate::storage::load::<Vec<f32>>(&format!("panel-layout-{key}.json"))
                        {
                            let mut cache = shared.lock().unwrap_or_else(|e| e.into_inner());
                            let entry = cache.entry(key).or_default();
                            let changed = entry.widths != widths;
                            if changed {
                                entry.widths = widths;
                                entry.error = None;
                                entry.generation = entry.generation.wrapping_add(1);
                            }
                            drop(cache);
                            if changed {
                                ctx.request_repaint();
                            }
                        }
                    }
                    Ok(PanelWrite::Save(key, widths, ctx)) => {
                        pending.insert(key, (widths, ctx));
                    }
                    Ok(PanelWrite::Flush(answer)) => {
                        flush = true;
                        completed = Some(answer);
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => flush = true,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
                if flush {
                    for (key, (widths, ctx)) in std::mem::take(&mut pending) {
                        let error =
                            crate::storage::save(&format!("panel-layout-{key}.json"), &widths)
                                .err()
                                .map(|error| error.to_string());
                        let mut cache = shared.lock().unwrap_or_else(|e| e.into_inner());
                        let mut changed = false;
                        if let Some(value) = cache.get_mut(&key) {
                            if value.error != error {
                                value.error = error;
                                changed = true;
                            }
                        }
                        drop(cache);
                        if changed {
                            ctx.request_repaint();
                        }
                    }
                }
                if let Some(answer) = completed {
                    let _ = answer.send(());
                }
            }
        });
        PanelStore { cache, sender }
    })
}
pub fn reload_panel_preference(ctx: &egui::Context, key: &str) {
    if let Some(store) = PANEL_STORE.get() {
        let _ = store
            .sender
            .send(PanelWrite::Reload(key.into(), ctx.clone()));
    }
}

pub fn flush_panel_preferences() {
    if let Some(store) = PANEL_STORE.get() {
        let (send, receive) = std::sync::mpsc::channel();
        if store.sender.send(PanelWrite::Flush(send)).is_ok() {
            let _ = receive.recv_timeout(std::time::Duration::from_secs(3));
        }
    }
    crate::ui_dialogs::flush_window_placements();
}
fn panel_preference(ctx: &egui::Context, key: &str) -> PanelPreference {
    let store = panel_store();
    let mut cache = store.cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(value) = cache.get(key) {
        return value.clone();
    }
    cache.insert(key.into(), PanelPreference::default());
    drop(cache);
    let _ = store.sender.send(PanelWrite::Load(key.into(), ctx.clone()));
    PanelPreference::default()
}
fn save_panel_preference(ctx: &egui::Context, key: &str, widths: Vec<f32>) {
    let store = panel_store();
    {
        let mut cache = store.cache.lock().unwrap_or_else(|e| e.into_inner());
        let entry = cache.entry(key.into()).or_default();
        entry.widths = widths.clone();
        entry.generation = entry.generation.wrapping_add(1);
    }
    let _ = store
        .sender
        .send(PanelWrite::Save(key.into(), widths, ctx.clone()));
}

pub fn restore_side_panel(ctx: &egui::Context, id: &str) {
    let key = format!("sidebar-{id}");
    let done = egui::Id::unique((&key, "restored-gen"));
    if ctx.input(|input| input.pointer.is_decidedly_dragging()) {
        return;
    }
    let value = panel_preference(ctx, &key);
    if ctx.data(|data| data.get_temp::<Option<u64>>(done).flatten()) == Some(value.generation) {
        return;
    }
    if let Some(width) = value
        .widths
        .first()
        .copied()
        .filter(|v| v.is_finite() && *v >= 32.)
    {
        let panel_id = egui::Id::unique(id);
        let mut rect = egui::containers::panel::PanelState::load(ctx, panel_id)
            .map(|state| state.outer_rect)
            .unwrap_or(ctx.content_rect());
        rect.max.x = rect.min.x + width.min(ctx.content_rect().width() * 0.8);
        ctx.data_mut(|data| {
            data.insert_persisted(panel_id, egui::containers::panel::PanelState { outer_rect: rect });
            data.insert_temp(done, Some(value.generation));
        });
    }
}
pub fn set_side_panel_width(ctx: &egui::Context, id: &str, width: f32) {
    if !width.is_finite() || width < 32. {
        return;
    }
    let panel_id = egui::Id::unique(id);
    let mut rect = egui::containers::panel::PanelState::load(ctx, panel_id)
        .map(|state| state.outer_rect)
        .unwrap_or(ctx.content_rect());
    rect.max.x = rect.min.x + width.min(ctx.content_rect().width() * 0.8);
    ctx.data_mut(|data| {
        data.insert_persisted(panel_id, egui::containers::panel::PanelState { outer_rect: rect });
    });
}
pub fn remember_side_panel(ctx: &egui::Context, id: &str, width: f32) {
    if ctx.input(|input| input.pointer.is_decidedly_dragging()) {
        let key = format!("sidebar-{id}");
        let previous = panel_preference(ctx, &key)
            .widths
            .first()
            .copied()
            .unwrap_or(0.);
        if width.is_finite() && (width - previous).abs() > 0.5 {
            save_panel_preference(ctx, &key, vec![width]);
        }
    }
}

pub fn resizable_pair(ui: &mut Ui, key: &str, area: egui::Rect, stacked: bool) -> [egui::Rect; 2] {
    let key = format!("{key}-{}", if stacked { "vertical" } else { "horizontal" });
    let preference = panel_preference(ui.ctx(), &key);
    let length = if stacked { area.height() } else { area.width() };
    let gap = PANEL_SPLITTER_GAP.min(length * 0.1);
    let usable = (length - gap).max(0.);
    let minimum = 96_f32.min(usable * 0.25);
    let ratio = preference
        .widths
        .first()
        .copied()
        .filter(|v| v.is_finite())
        .unwrap_or(0.5)
        .clamp(0., 1.);
    let mut first = (usable * ratio).clamp(minimum, (usable - minimum).max(minimum));
    let divider = if stacked {
        egui::Rect::from_min_size(
            area.min + egui::vec2(0., first),
            egui::vec2(area.width(), gap),
        )
    } else {
        egui::Rect::from_min_size(
            area.min + egui::vec2(first, 0.),
            egui::vec2(gap, area.height()),
        )
    };
    let padding = ((gap - GAP) * 0.5).max(0.);
    let divider = divider.shrink2(if stacked {
        egui::vec2(0., padding)
    } else {
        egui::vec2(padding, 0.)
    });
    let response = ui
        .interact(
            divider,
            ui.scope_id().with(&key),
            Sense::CLICK | Sense::DRAG,
        )
        .on_hover_cursor(if stacked {
            egui::CursorIcon::ResizeVertical
        } else {
            egui::CursorIcon::ResizeHorizontal
        });
    if response.dragged() || response.double_clicked() {
        let delta = ui.input(|input| {
            if stacked {
                input.pointer.delta().y
            } else {
                input.pointer.delta().x
            }
        });
        first = if response.double_clicked() {
            usable * 0.5
        } else {
            (first + delta).clamp(minimum, (usable - minimum).max(minimum))
        };
        if usable > 0. {
            save_panel_preference(ui.ctx(), &key, vec![first / usable]);
        }
    }
    let stroke = Stroke::new(
        if response.hovered() || response.dragged() {
            2.0_f32
        } else {
            1.0_f32
        },
        ui.visuals().selection.stroke.color,
    );
    response.on_hover_text(crate::i18n::text("msg.6b48e4f60857c06d"));
    if stacked {
        let middle = area.top() + first + gap * 0.5;
        ui.painter().line_segment(
            [
                egui::pos2(area.left(), middle),
                egui::pos2(area.right(), middle),
            ],
            stroke,
        );
        [
            egui::Rect::from_min_max(area.min, egui::pos2(area.right(), area.top() + first)),
            egui::Rect::from_min_max(egui::pos2(area.left(), area.top() + first + gap), area.max),
        ]
    } else {
        let middle = area.left() + first + gap * 0.5;
        ui.painter().line_segment(
            [
                egui::pos2(middle, area.top()),
                egui::pos2(middle, area.bottom()),
            ],
            stroke,
        );
        [
            egui::Rect::from_min_max(area.min, egui::pos2(area.left() + first, area.bottom())),
            egui::Rect::from_min_max(egui::pos2(area.left() + first + gap, area.top()), area.max),
        ]
    }
}

fn clamp_multi_split_ratio(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(SPLIT_RATIO_MIN, SPLIT_RATIO_MAX)
    } else {
        SPLIT_RATIO_DEFAULT
    }
}

fn multi_split_divider(
    ui: &mut Ui,
    divider_id: egui::Id,
    area: egui::Rect,
    stacked: bool,
    ratio: &mut f32,
    min_pane: f32,
) -> ([egui::Rect; 2], bool) {
    let length = if stacked { area.height() } else { area.width() }.max(2.0);
    let gap = PANEL_SPLITTER_GAP.min(length * 0.1).min((length - 2.0).max(0.0));
    let usable = (length - gap).max(2.0);
    let minimum = min_pane.min(usable * 0.45).max(1.0);
    *ratio = clamp_multi_split_ratio(*ratio);
    let mut first = (usable * *ratio).clamp(minimum, (usable - minimum).max(minimum));
    let divider = if stacked {
        egui::Rect::from_min_size(
            area.min + egui::vec2(0.0, first),
            egui::vec2(area.width(), gap),
        )
    } else {
        egui::Rect::from_min_size(
            area.min + egui::vec2(first, 0.0),
            egui::vec2(gap, area.height()),
        )
    };
    let padding = ((gap - GAP) * 0.5).max(0.0);
    let hit_rect = divider.shrink2(if stacked {
        egui::vec2(0.0, padding)
    } else {
        egui::vec2(padding, 0.0)
    });
    let response = ui
        .interact(
            hit_rect,
            divider_id,
            Sense::CLICK | Sense::DRAG,
        )
        .on_hover_cursor(if stacked {
            egui::CursorIcon::ResizeVertical
        } else {
            egui::CursorIcon::ResizeHorizontal
        });
    let mut changed = false;
    if response.double_clicked() {
        *ratio = SPLIT_RATIO_DEFAULT;
        first = (usable * *ratio).clamp(minimum, (usable - minimum).max(minimum));
        changed = true;
    } else if response.dragged() {
        let delta = ui.input(|input| {
            if stacked {
                input.pointer.delta().y
            } else {
                input.pointer.delta().x
            }
        });
        let next_first = (first + delta).clamp(minimum, (usable - minimum).max(minimum));
        let next_ratio = clamp_multi_split_ratio(next_first / usable);
        if (next_ratio - *ratio).abs() > f32::EPSILON {
            *ratio = next_ratio;
        }
        first = (usable * *ratio).clamp(minimum, (usable - minimum).max(minimum));
        changed = true;
    }
    let stroke = Stroke::new(
        if response.hovered() || response.dragged() {
            2.0_f32
        } else {
            1.0_f32
        },
        ui.visuals().selection.stroke.color,
    );
    response.on_hover_text(crate::i18n::text("msg.6b48e4f60857c06d"));
    let rects = if stacked {
        let middle = area.top() + first + gap * 0.5;
        ui.painter().line_segment(
            [
                egui::pos2(area.left(), middle),
                egui::pos2(area.right(), middle),
            ],
            stroke,
        );
        [
            egui::Rect::from_min_max(area.min, egui::pos2(area.right(), area.top() + first)),
            egui::Rect::from_min_max(
                egui::pos2(area.left(), (area.top() + first + gap).min(area.bottom() - 1.0)),
                area.max,
            ),
        ]
    } else {
        let middle = area.left() + first + gap * 0.5;
        ui.painter().line_segment(
            [
                egui::pos2(middle, area.top()),
                egui::pos2(middle, area.bottom()),
            ],
            stroke,
        );
        [
            egui::Rect::from_min_max(area.min, egui::pos2(area.left() + first, area.bottom())),
            egui::Rect::from_min_max(
                egui::pos2((area.left() + first + gap).min(area.right() - 1.0), area.top()),
                area.max,
            ),
        ]
    };
    (rects, changed)
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn resizable_multi_split(
    ui: &mut Ui,
    id: &str,
    area: egui::Rect,
    layout: SplitLayout,
    ratio: &mut f32,
    secondary_ratio: &mut f32,
) -> (Vec<egui::Rect>, bool) {
    if area.width() <= 0.0 || area.height() <= 0.0 {
        return (Vec::new(), false);
    }
    let primary_id = ui.scope_id().with((id, "primary"));
    let secondary_id = ui.scope_id().with((id, "secondary"));
    match layout {
        SplitLayout::Auto | SplitLayout::SideBySide | SplitLayout::Stacked => {
            let stacked = layout == SplitLayout::Stacked
                || (layout == SplitLayout::Auto && area.width() < 760.0);
            let min_pane = if stacked {
                MIN_PANE_HEIGHT_PT
            } else {
                MIN_PANE_WIDTH_PT
            };
            let ([first, second], changed) =
                multi_split_divider(ui, primary_id, area, stacked, ratio, min_pane);
            (vec![first, second], changed)
        }
        SplitLayout::OnePlusTwo => {
            let ([left, right], changed_primary) =
                multi_split_divider(ui, primary_id, area, false, ratio, MIN_PANE_WIDTH_PT);
            let ([top_right, bottom_right], changed_secondary) = multi_split_divider(
                ui,
                secondary_id,
                right,
                true,
                secondary_ratio,
                MIN_PANE_HEIGHT_PT,
            );
            (
                vec![left, top_right, bottom_right],
                changed_primary || changed_secondary,
            )
        }
        SplitLayout::TwoPlusOne => {
            let ([left, right], changed_primary) =
                multi_split_divider(ui, primary_id, area, false, ratio, MIN_PANE_WIDTH_PT);
            let ([top_left, bottom_left], changed_secondary) = multi_split_divider(
                ui,
                secondary_id,
                left,
                true,
                secondary_ratio,
                MIN_PANE_HEIGHT_PT,
            );
            (
                vec![top_left, bottom_left, right],
                changed_primary || changed_secondary,
            )
        }
        SplitLayout::Grid2x2 => {
            let ([left, right], changed_primary) =
                multi_split_divider(ui, primary_id, area, false, ratio, MIN_PANE_WIDTH_PT);
            let ([top_band, bottom_band], changed_secondary) = multi_split_divider(
                ui,
                secondary_id,
                area,
                true,
                secondary_ratio,
                MIN_PANE_HEIGHT_PT,
            );
            let top_left = egui::Rect::from_min_max(
                egui::pos2(left.left(), top_band.top()),
                egui::pos2(left.right(), top_band.bottom()),
            );
            let top_right = egui::Rect::from_min_max(
                egui::pos2(right.left(), top_band.top()),
                egui::pos2(right.right(), top_band.bottom()),
            );
            let bottom_left = egui::Rect::from_min_max(
                egui::pos2(left.left(), bottom_band.top()),
                egui::pos2(left.right(), bottom_band.bottom()),
            );
            let bottom_right = egui::Rect::from_min_max(
                egui::pos2(right.left(), bottom_band.top()),
                egui::pos2(right.right(), bottom_band.bottom()),
            );
            (
                vec![top_left, top_right, bottom_left, bottom_right],
                changed_primary || changed_secondary,
            )
        }
    }
}

pub fn resizable_columns<R>(
    ui: &mut Ui,
    key: &str,
    count: usize,
    contents: impl FnOnce(&mut [Ui]) -> R,
) -> R {
    resizable_columns_with_defaults(ui, key, count, &[], contents)
}

pub fn resizable_columns_with_defaults<R>(
    ui: &mut Ui,
    key: &str,
    count: usize,
    default_proportions: &[f32],
    contents: impl FnOnce(&mut [Ui]) -> R,
) -> R {
    assert!(count > 0);
    let key = format!("{key}-{count}");
    let preference = panel_preference(ui.ctx(), &key);
    let width = ui.available_width().max(1.);
    let gap = PANEL_SPLITTER_GAP.min(width / (count * 2) as f32);
    let usable = (width - gap * count.saturating_sub(1) as f32).max(1.);
    let mut widths = preference.widths;
    if widths.len() != count || widths.iter().any(|v| !v.is_finite() || *v <= 0.) {
        widths = if default_proportions.len() == count {
            default_proportions.to_vec()
        } else {
            vec![1. / count as f32; count]
        };
    }
    let sum: f32 = widths.iter().sum();
    if !sum.is_finite() || sum <= 0. {
        widths.fill(1. / count as f32);
    }
    let sum: f32 = widths.iter().sum();
    for value in &mut widths {
        *value = *value / sum * usable;
    }
    let minimum = if default_proportions.len() == count {
        120_f32.min(usable / count as f32 * 0.75)
    } else {
        320_f32.min(usable / count as f32 * 0.75)
    };
    for value in &mut widths {
        *value = value.max(minimum);
    }
    let excess = widths.iter().sum::<f32>() - usable;
    if excess > 0. {
        let spare: f32 = widths.iter().map(|v| v - minimum).sum();
        for value in &mut widths {
            *value -= excess * (*value - minimum) / spare.max(1.);
        }
    }
    let origin = ui.cursor().min;
    let height_id = ui.scope_id().with((&key, "panel-height"));
    let previous_height = ui
        .ctx()
        .data(|data| data.get_temp::<f32>(height_id))
        .unwrap_or(ui.available_height().min(ui.ctx().content_rect().height()))
        .max(CONTROL);
    let mut x = origin.x;
    let mut changed = false;
    let mut dividers = Vec::new();
    for index in 0..count.saturating_sub(1) {
        x += widths[index];
        let padding = ((gap - GAP) * 0.5).max(0.);
        let rect = egui::Rect::from_min_size(
            egui::pos2(x + padding, origin.y),
            egui::vec2(gap - 2. * padding, previous_height),
        );
        let response = ui
            .interact(
                rect,
                ui.scope_id().with((&key, index)),
                Sense::CLICK | Sense::DRAG,
            )
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        if response.dragged() {
            let delta = ui
                .input(|input| input.pointer.delta().x)
                .clamp(minimum - widths[index], widths[index + 1] - minimum);
            widths[index] += delta;
            widths[index + 1] -= delta;
            changed = true;
        }
        if response.double_clicked() {
            let half = (widths[index] + widths[index + 1]) * 0.5;
            widths[index] = half;
            widths[index + 1] = half;
            changed = true;
        }
        let active = response.hovered() || response.dragged();
        if let Some(error) = &preference.error {
            response.on_hover_text(crate::tr_format!("msg.32d77a30cb43a509", error = error));
        } else {
            response.on_hover_text(crate::i18n::text("msg.936ec52d5afa54f2"));
        }
        dividers.push((index, active));
        x += gap;
    }
    if changed {
        save_panel_preference(ui.ctx(), &key, widths.iter().map(|v| v / usable).collect());
    }
    let mut x = origin.x;
    let mut panels: Vec<Ui> = widths
        .iter()
        .enumerate()
        .map(|(index, width)| {
            let rect = egui::Rect::from_min_max(
                egui::pos2(x, origin.y),
                egui::pos2(x + width, ui.max_rect().bottom()),
            );
            x += width + gap;
            let mut panel = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt((&key, index))
                    .max_rect(rect)
                    .layout(egui::Layout::top_down_justified(egui::Align::Min)),
            );
            panel.set_width(*width);
            panel.set_clip_rect(ui.clip_rect().intersect(egui::Rect::from_min_max(
                rect.min,
                egui::pos2(rect.right(), ui.clip_rect().bottom()),
            )));
            panel.spacing_mut().text_edit_width = *width;
            panel.spacing_mut().slider_width = (*width - 80.).max(40.);
            panel.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            panel
        })
        .collect();
    let result = contents(&mut panels);
    let height = panels
        .iter()
        .map(|panel| panel.min_size().y)
        .fold(0_f32, f32::max);
    let clamped_height = height.max(CONTROL);
    ui.ctx()
        .data_mut(|data| data.insert_temp(height_id, clamped_height));
    if (clamped_height - previous_height).abs() > 1.0 {
        ui.ctx().request_repaint();
    }
    #[cfg(any(test, feature = "test-support"))]
    let mut separator_lines = Vec::with_capacity(dividers.len());
    for (index, active) in dividers {
        let x = origin.x + widths[..=index].iter().sum::<f32>() + gap * index as f32 + gap * 0.5;
        #[cfg(any(test, feature = "test-support"))]
        separator_lines.push(x);
        ui.painter().line_segment(
            [
                egui::pos2(x, origin.y),
                egui::pos2(x, origin.y + height.max(CONTROL)),
            ],
            Stroke::new(
                if active { 2.0_f32 } else { 1.0_f32 },
                ui.visuals()
                    .selection
                    .stroke
                    .color
                    .gamma_multiply(if active { 1.0_f32 } else { 0.45_f32 }),
            ),
        );
    }
    #[cfg(any(test, feature = "test-support"))]
    ui.ctx().data_mut(|data| {
        data.insert_temp(
            egui::Id::unique(("qa-panel-divider-lines", &key)),
            std::mem::take(&mut separator_lines),
        )
    });
    ui.advance_cursor_after_rect(egui::Rect::from_min_size(origin, egui::vec2(width, height)));
    result
}

pub fn reveal_focused(ui: &Ui, response: &Response) {
    if response.has_focus() && !ui.clip_rect().contains_rect(response.rect) {
        response.scroll_to_me(None);
    }
}

#[allow(dead_code)]
pub fn reveal_focused_child(ui: &Ui) {
    if let Some(response) = ui
        .ctx()
        .memory(|memory| memory.focused())
        .and_then(|id| ui.ctx().read_response(id))
    {
        if response.layer_id == ui.layer_id() && ui.min_rect().contains_rect(response.rect) {
            reveal_focused(ui, &response);
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Icon {
    Compare,
    DiskAuditor,
    Vault,
    NewConnection,
    DualPane,
    SplitTerminals,
    ResetSplit,
    Tools,
    Settings,
    Schedule,
    Copy,
    Paste,
    Cut,
    Undo,
    Redo,
    ChevronLeft,
    ChevronRight,
    Record,
    Stop,
    Play,
    Search,
    Tabs,
    HistoryBubble,
    Encoding,
    Break,
    Ai,
    Explorer,
    Folder,
    Drive,
    File,
    Log,
    Macros,
    Snippets,
    Connections,
    PortForward,
    Monitor,
    Reconnect,
    Up,
    Down,
    ArrowLeft,
    ArrowRight,
    SortAZ,
    SortZA,
    Eye,
    DocumentStart,
    DocumentEnd,
    Refresh,
    NewFolder,
    Transfer,
    Upload,
    Download,
    Save,
    Spreadsheet,
    Edit,
    Rename,
    Delete,
    Archive,
    Extract,
    Power,
    SelectAll,
    Permissions,
    Plus,
    Minimize,
    Maximize,
    Restore,
    FitScreen,
    Pin,
    Close,
    CommandPalette,
    Calculator,
    TextEditor,
    ImageViewer,
    WakeOnLan,
    LocalServers,
    OpenPorts,
    PortScanner,
    NetworkTopology,
    Ping,
    Traceroute,
    TracerouteMap,
    RunOnHosts,
    KnownHosts,
    SaveWorkspaceSet,
    WorkspaceSets,
    KeyGenerator,
    SshAgent,
    Tunnels,
    WinRm,
}

pub fn icon_button(ui: &mut Ui, icon: Icon, tip: &str, selected: bool, enabled: bool) -> Response {
    sized_icon_button(ui, icon, tip, selected, enabled, CONTROL, 0.)
}

pub fn clamp_response_to_rect(ui: &Ui, rect: egui::Rect, response: &mut Response) -> bool {
    let inside = ui.rect_contains_pointer(rect);
    if !inside {
        response.flags.remove(egui::response::Flags::HOVERED);
        if ui.input(|i| i.pointer.interact_pos().is_some()) {
            response.flags.remove(egui::response::Flags::CLICKED);
        }
    }
    inside
}

pub fn paint_button_focus_ring(ui: &egui::Ui, rect: egui::Rect, corner_radius: f32) {
    let color = ui.visuals().selection.stroke.color;
    let inner_sep = egui::Color32::from_rgba_unmultiplied(8, 12, 10, 230);
    ui.painter().rect_stroke(
        rect,
        corner_radius,
        Stroke::new(1.0, inner_sep),
        egui::StrokeKind::Outside,
    );
    ui.painter().rect_stroke(
        rect.expand(1.0),
        corner_radius + 1.0,
        Stroke::new(2.0, color),
        egui::StrokeKind::Outside,
    );
    #[cfg(any(test, feature = "test-support"))]
    ui.ctx().data_mut(|data| {
        data.insert_temp(egui::Id::unique("b1-last-focus-ring-rect"), rect);
    });
}

fn paint_button_focus_ring_if_focused(
    ui: &mut Ui,
    rect: egui::Rect,
    corner_radius: f32,
    has_focus: bool,
) {
    if !has_focus {
        return;
    }
    ui.scroll_to_rect(rect, None);
    paint_button_focus_ring(ui, rect, corner_radius);
}

pub fn icon_button_with_disabled_reason(
    ui: &mut Ui,
    icon: Icon,
    tip: &str,
    selected: bool,
    enabled: bool,
    disabled_reason: Option<&str>,
) -> Response {
    let effective = enabled && ui.is_enabled();
    let effective_tip = match (!effective, disabled_reason) {
        (true, Some(reason)) if !reason.trim().is_empty() => {
            if tip.is_empty() {
                reason.to_owned()
            } else {
                format!("{tip} — {reason}")
            }
        }
        _ => tip.to_owned(),
    };
    sized_icon_button(ui, icon, &effective_tip, selected, enabled, CONTROL, 0.)
}

pub fn rail_icon_button(ui: &mut Ui, icon: Icon, tip: &str, active: bool, enabled: bool) -> Response {
    let effective = enabled && ui.is_enabled();
    let sense = if effective { Sense::click() } else { Sense::hover() };
    let (id, allocated) = ui.allocate_space(egui::Vec2::splat(RAIL_CONTROL));
    let rect = egui::Rect::from_min_size(allocated.min, egui::Vec2::splat(RAIL_CONTROL));
    let mut response = ui.interact(rect, id, sense);
    let inside = clamp_response_to_rect(ui, rect, &mut response);
    if !effective {
        response.flags.remove(egui::response::Flags::CLICKED);
    }
    let hovered = effective && response.hovered() && inside;
    if ui.is_rect_visible(rect) {
        let bg = rect.shrink(1.5);
        if active {
            ui.painter().rect(
                bg,
                6.0,
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 20),
                Stroke::new(1.2, egui::Color32::from_rgba_unmultiplied(255, 255, 255, 190)),
                egui::StrokeKind::Inside,
            );
        } else if hovered {
            ui.painter().rect_filled(
                bg,
                6.0,
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 16),
            );
        }
        paint_button_focus_ring_if_focused(ui, bg, 6.0, effective && response.has_focus());
        let color = if !effective {
            egui::Color32::from_rgb(82, 88, 96)
        } else if active {
            egui::Color32::WHITE
        } else if hovered {
            egui::Color32::from_rgb(200, 206, 214)
        } else {
            egui::Color32::from_rgb(135, 142, 152)
        };
        let stroke = Stroke::new(if active { 1.8 } else { 1.5 }, color);
        let icon_rect = rect.shrink(9.0);
        paint_icon(ui, icon_rect, icon, stroke);
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, effective, active, tip)
    });
    if !tip.is_empty() && inside {
        response = response.on_hover_text(tip);
    }
    response
}

pub fn rail_taskbar_icon_button(ui: &mut Ui, icon: Icon, tip: &str, active: bool) -> Response {
    let effective = ui.is_enabled();
    let sense = if effective { Sense::click() } else { Sense::hover() };
    let (id, allocated) = ui.allocate_space(egui::vec2(RAIL_CONTROL, CONTROL));
    let slot = egui::Rect::from_min_size(allocated.min, egui::vec2(RAIL_CONTROL, CONTROL));
    let rect = egui::Rect::from_center_size(slot.center(), egui::Vec2::splat(CONTROL));
    let mut response = ui.interact(rect, id, sense);
    let inside = clamp_response_to_rect(ui, rect, &mut response);
    if !effective {
        response.flags.remove(egui::response::Flags::CLICKED);
    }
    let hovered = effective && response.hovered() && inside;
    if ui.is_rect_visible(rect) {
        let bg = rect.shrink(1.0);
        if active {
            ui.painter().rect(
                bg,
                5.0,
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 24),
                Stroke::new(1.2, egui::Color32::from_rgba_unmultiplied(255, 255, 255, 215)),
                egui::StrokeKind::Inside,
            );
            let bar = egui::Rect::from_min_size(
                egui::pos2(slot.left() - 2.0, rect.center().y - 8.0),
                egui::vec2(3.0, 16.0),
            );
            ui.painter().rect_filled(bar, 1.5, egui::Color32::WHITE);
        } else if hovered {
            ui.painter().rect_filled(
                bg,
                5.0,
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 18),
            );
        }
        paint_button_focus_ring_if_focused(ui, bg, 5.0, effective && response.has_focus());
        let color = if !effective {
            egui::Color32::from_rgb(82, 88, 96)
        } else if active {
            egui::Color32::WHITE
        } else if hovered {
            egui::Color32::from_rgb(212, 218, 226)
        } else {
            egui::Color32::from_rgb(142, 150, 160)
        };
        let stroke = Stroke::new(if active { 1.75 } else { 1.45 }, color);
        paint_icon(ui, rect.shrink(7.0), icon, stroke);
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, effective, active, tip)
    });
    if !tip.is_empty() && inside {
        response = response.on_hover_text(tip);
    }
    response
}

pub fn rail_scroll_arrow_button(ui: &mut Ui, up: bool, tip: &str, enabled: bool) -> Response {
    let effective = enabled && ui.is_enabled();
    let sense = if effective { Sense::click() } else { Sense::hover() };
    let (id, allocated) = ui.allocate_space(egui::vec2(RAIL_CONTROL, 24.0));
    let slot = egui::Rect::from_min_size(allocated.min, egui::vec2(RAIL_CONTROL, 24.0));
    let rect = egui::Rect::from_center_size(slot.center(), egui::vec2(CONTROL, 24.0));
    let mut response = ui.interact(rect, id, sense);
    let inside = clamp_response_to_rect(ui, rect, &mut response);
    let hovered = effective && response.hovered() && inside;
    if ui.is_rect_visible(rect) {
        if hovered {
            ui.painter().rect_filled(
                rect,
                4.0,
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 18),
            );
        }
        paint_button_focus_ring_if_focused(ui, rect, 4.0, effective && response.has_focus());
        let color = if !effective {
            egui::Color32::from_rgb(72, 78, 86)
        } else if hovered {
            egui::Color32::WHITE
        } else {
            egui::Color32::from_rgb(156, 164, 174)
        };
        let c = rect.center();
        let pts = if up {
            vec![
                egui::pos2(c.x - 5.0, c.y + 2.5),
                egui::pos2(c.x, c.y - 3.0),
                egui::pos2(c.x + 5.0, c.y + 2.5),
            ]
        } else {
            vec![
                egui::pos2(c.x - 5.0, c.y - 2.5),
                egui::pos2(c.x, c.y + 3.0),
                egui::pos2(c.x + 5.0, c.y - 2.5),
            ]
        };
        ui.painter()
            .add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, effective, tip));
    if !tip.is_empty() && inside {
        response = response.on_hover_text(tip);
    }
    response
}

pub fn pulsing_icon_button(
    ui: &mut Ui,
    icon: Icon,
    tip: &str,
    selected: bool,
    enabled: bool,
    animate: bool,
) -> Response {
    let reduced_motion = ui.style().animation_time <= 0.0;
    let pulse = if animate && !reduced_motion {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
        let phase = ui.input(|input| input.time) * std::f64::consts::PI / 1.4;
        0.25 + 0.75 * phase.sin().powi(2) as f32
    } else {
        0.0
    };
    sized_icon_button(ui, icon, tip, selected, enabled, CONTROL, pulse)
}

pub fn sliding_chevron(ui: &mut Ui, tip: &str, animate: bool) -> Response {
    pulsing_icon_button(ui, Icon::ChevronLeft, tip, false, true, animate)
}

fn split_layout_automation_key(layout: SplitLayout) -> &'static str {
    match layout {
        SplitLayout::Auto => "auto",
        SplitLayout::SideBySide => "side_by_side",
        SplitLayout::Stacked => "stacked",
        SplitLayout::OnePlusTwo => "one_plus_two",
        SplitLayout::TwoPlusOne => "two_plus_one",
        SplitLayout::Grid2x2 => "grid_2x2",
    }
}

fn icon_automation_key(icon: Icon) -> &'static str {
    match icon {
        Icon::Compare => "icon.compare",
        Icon::DiskAuditor => "icon.disk_auditor",
        Icon::Vault => "icon.vault",
        Icon::NewConnection => "icon.new_connection",
        Icon::DualPane => "icon.dual_pane",
        Icon::SplitTerminals => "icon.split_terminals",
        Icon::ResetSplit => "icon.reset_split",
        Icon::Tools => "icon.tools",
        Icon::Settings => "icon.settings",
        Icon::Schedule => "icon.schedule",
        Icon::Copy => "icon.copy",
        Icon::Paste => "icon.paste",
        Icon::Cut => "icon.cut",
        Icon::Undo => "icon.undo",
        Icon::Redo => "icon.redo",
        Icon::ChevronLeft => "icon.chevron_left",
        Icon::ChevronRight => "icon.chevron_right",
        Icon::Record => "icon.record",
        Icon::Stop => "icon.stop",
        Icon::Play => "icon.play",
        Icon::Search => "icon.search",
        Icon::Tabs => "icon.tabs",
        Icon::HistoryBubble => "icon.history_bubble",
        Icon::Encoding => "icon.encoding",
        Icon::Break => "icon.break",
        Icon::Ai => "icon.ai",
        Icon::Explorer => "icon.explorer",
        Icon::Folder => "icon.folder",
        Icon::Drive => "icon.drive",
        Icon::File => "icon.file",
        Icon::Log => "icon.log",
        Icon::Macros => "icon.macros",
        Icon::Snippets => "icon.snippets",
        Icon::Connections => "icon.connections",
        Icon::PortForward => "icon.port_forward",
        Icon::Monitor => "icon.monitor",
        Icon::Reconnect => "icon.reconnect",
        Icon::Up => "icon.up",
        Icon::Down => "icon.down",
        Icon::ArrowLeft => "icon.arrow_left",
        Icon::ArrowRight => "icon.arrow_right",
        Icon::SortAZ => "icon.sort_az",
        Icon::SortZA => "icon.sort_za",
        Icon::Eye => "icon.eye",
        Icon::DocumentStart => "icon.document_start",
        Icon::DocumentEnd => "icon.document_end",
        Icon::Refresh => "icon.refresh",
        Icon::NewFolder => "icon.new_folder",
        Icon::Transfer => "icon.transfer",
        Icon::Upload => "icon.upload",
        Icon::Download => "icon.download",
        Icon::Save => "icon.save",
        Icon::Spreadsheet => "icon.spreadsheet",
        Icon::Edit => "icon.edit",
        Icon::Rename => "icon.rename",
        Icon::Delete => "icon.delete",
        Icon::Archive => "icon.archive",
        Icon::Extract => "icon.extract",
        Icon::Power => "icon.power",
        Icon::SelectAll => "icon.select_all",
        Icon::Permissions => "icon.permissions",
        Icon::Plus => "icon.plus",
        Icon::Minimize => "icon.minimize",
        Icon::Maximize => "icon.maximize",
        Icon::Restore => "icon.restore",
        Icon::FitScreen => "icon.fit_screen",
        Icon::Pin => "icon.pin",
        Icon::Close => "icon.close",
        Icon::CommandPalette => "icon.command_palette",
        Icon::Calculator => "icon.calculator",
        Icon::TextEditor => "icon.text_editor",
        Icon::ImageViewer => "icon.image_viewer",
        Icon::WakeOnLan => "icon.wake_on_lan",
        Icon::LocalServers => "icon.local_servers",
        Icon::OpenPorts => "icon.open_ports",
        Icon::PortScanner => "icon.port_scanner",
        Icon::NetworkTopology => "icon.network_topology",
        Icon::Ping => "icon.ping",
        Icon::Traceroute => "icon.traceroute",
        Icon::TracerouteMap => "icon.traceroute_map",
        Icon::RunOnHosts => "icon.run_on_hosts",
        Icon::KnownHosts => "icon.known_hosts",
        Icon::SaveWorkspaceSet => "icon.save_workspace_set",
        Icon::WorkspaceSets => "icon.workspace_sets",
        Icon::KeyGenerator => "icon.key_generator",
        Icon::SshAgent => "icon.ssh_agent",
        Icon::Tunnels => "icon.tunnels",
        Icon::WinRm => "icon.winrm",
    }
}

pub fn sized_icon_button(
    ui: &mut Ui,
    icon: Icon,
    tip: &str,
    selected: bool,
    enabled: bool,
    size: f32,
    pulse: f32,
) -> Response {
    sized_icon_button_inner(
        ui,
        icon,
        tip,
        selected,
        enabled,
        size,
        pulse,
        crate::ui_automation::UiRole::IconButton,
    )
}

#[allow(clippy::too_many_arguments)]
fn sized_icon_button_inner(
    ui: &mut Ui,
    icon: Icon,
    tip: &str,
    selected: bool,
    enabled: bool,
    size: f32,
    pulse: f32,
    role: crate::ui_automation::UiRole,
) -> Response {
    let effective = enabled && ui.is_enabled();
    ui.add_enabled(effective, |ui: &mut Ui| {
        let sense = if effective { Sense::click() } else { Sense::hover() };
        let (rect, mut response) = ui.allocate_exact_size(egui::Vec2::splat(size), sense);
        #[cfg(any(test, feature = "test-support"))]
        if matches!(icon, Icon::Stop) {
            let key = egui::Id::unique(("qa-visible-stop-icons", ui.ctx().viewport_id()));
            let frame = ui.input(|input| input.time.to_bits());
            let visible = ui.is_rect_visible(rect);
            ui.ctx().data_mut(|data| {
                let (previous, mut icons) =
                    data.get_temp::<(u64, Vec<egui::Id>)>(key).unwrap_or_default();
                if previous != frame {
                    icons.clear();
                }
                if visible && !icons.contains(&response.id) {
                    icons.push(response.id);
                }
                data.insert_temp(key, (frame, icons));
            });
        }
        if ui.is_rect_visible(rect) {
            let visuals = ui.style().interact_selectable(&response, selected);
            let background = rect.shrink(1.5);
            ui.painter().rect(
                background,
                5.0,
                visuals.weak_bg_fill,
                visuals.bg_stroke,
                egui::StrokeKind::Inside,
            );
            paint_button_focus_ring_if_focused(ui, background, 5.0, effective && response.has_focus());
            let icon_rect = rect
                .shrink(size * (0.25 - 0.07 * pulse))
                .translate(egui::vec2(
                    if matches!(icon, Icon::ChevronLeft) { -3.0 * pulse } else { 0.0 },
                    0.0,
                ));
            let mut stroke = visuals.fg_stroke;
            if pulse > 0.0 {
                let highlight = ui.visuals().selection.stroke.color;
                stroke.color = (egui::Rgba::from(stroke.color) * (1.0 - pulse)
                    + egui::Rgba::from(highlight) * pulse)
                    .into();
                stroke.width += 0.8 * pulse;
            }
            paint_icon(ui, icon_rect, icon, stroke);
        }
        let auto_id = crate::ui_automation::register_node(
            ui.ctx(),
            None,
            Some(icon_automation_key(icon)),
            role,
            tip,
            &response,
            selected,
            None,
            crate::ui_automation::UiNodeSecurityClass::Public,
        );
        if !auto_id.is_empty()
            && crate::ui_automation::take_invoke_for(
                ui.ctx(),
                &auto_id,
                crate::ui_automation::UiNodeSecurityClass::Public,
                effective,
            )
            && effective
        {
            response
                .flags
                .insert(egui::response::Flags::FAKE_PRIMARY_CLICKED);
        }
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, effective, selected, tip)
        });
        response.on_hover_text(tip)
    })
}

#[allow(dead_code)]
pub fn labeled_icon_button(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    enabled: bool,
) -> Response {
    let effective = enabled && ui.is_enabled();
    ui.add_enabled(effective, |ui: &mut Ui| {
        let text = egui::WidgetText::from(label);
        let galley = text.into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Body);
        let icon_size = 16.;
        let gap = 6.;
        let width = (CONTROL + gap + galley.size().x).ceil();
        let sense = if effective { Sense::click() } else { Sense::hover() };
        let (rect, mut response) = ui.allocate_exact_size(egui::vec2(width, CONTROL), sense);
        if ui.is_rect_visible(rect) {
            let visuals = *ui.style().interact(&response);
            let background = rect.shrink(1.5);
            ui.painter().rect(
                background,
                5.0,
                visuals.weak_bg_fill,
                visuals.bg_stroke,
                egui::StrokeKind::Inside,
            );
            paint_button_focus_ring_if_focused(ui, background, 5.0, effective && response.has_focus());
            let icon_rect = egui::Rect::from_center_size(
                egui::pos2(rect.left() + 1.5 + CONTROL / 2., rect.center().y),
                egui::Vec2::splat(icon_size),
            );
            paint_icon(ui, icon_rect, icon, visuals.fg_stroke);
            let text_pos = egui::pos2(
                icon_rect.right() + gap,
                rect.center().y - galley.size().y / 2.,
            );
            ui.painter().galley(text_pos, galley, visuals.fg_stroke.color);
        }
        let auto_id = crate::ui_automation::register_node(
            ui.ctx(),
            None,
            Some(icon_automation_key(icon)),
            crate::ui_automation::UiRole::Button,
            label,
            &response,
            false,
            None,
            crate::ui_automation::UiNodeSecurityClass::Public,
        );
        if !auto_id.is_empty()
            && crate::ui_automation::take_invoke_for(
                ui.ctx(),
                &auto_id,
                crate::ui_automation::UiNodeSecurityClass::Public,
                effective,
            )
            && effective
        {
            response
                .flags
                .insert(egui::response::Flags::FAKE_PRIMARY_CLICKED);
        }
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, effective, label)
        });
        response.on_hover_text(label)
    })
}

#[derive(Clone, Default)]
struct UpwardMenuState {
    open: bool,
    active_submenu: Option<egui::Id>,
    submenu_rect: Option<egui::Rect>,
    parent_right: f32,
    hovered_submenu: Option<egui::Id>,
    opened_explicitly: bool,
    close_requested: bool,
}

const UPWARD_MENU_CURRENT_KEY: &str = "quasar-upward-menu-current";

pub fn close_upward_menu(ctx: &egui::Context) {
    let current = ctx.data(|data| data.get_temp::<egui::Id>(egui::Id::unique(UPWARD_MENU_CURRENT_KEY)));
    if let Some(popup) = current {
        ctx.data_mut(|data| {
            let mut state = data.get_temp::<UpwardMenuState>(popup).unwrap_or_default();
            state.close_requested = true;
            data.insert_temp(popup, state);
        });
    }
}

pub fn menu_popup_frame(style: &egui::Style) -> egui::Frame {
    egui::Frame::popup(style)
        .inner_margin(egui::Margin {
            left: 6,
            right: 6,
            top: 6,
            bottom: 8,
        })
        .outer_margin(egui::Margin::same(4))
}

pub fn configure_singleline_menu(ui: &mut Ui) {
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
    ui.style_mut().spacing.menu_margin = egui::Margin {
        left: 6,
        right: 6,
        top: 6,
        bottom: 8,
    };
}

pub fn measure_menu_width(
    ui: &Ui,
    items: &[(&str, &str)],
    extra_horizontal: f32,
    min_width: f32,
    max_width: f32,
) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let small_font = egui::TextStyle::Small.resolve(ui.style());
    let color = ui.visuals().text_color();
    let mut widest = min_width;
    for &(label, shortcut) in items {
        let label_w = ui
            .painter()
            .layout_no_wrap(label.to_owned(), font.clone(), color)
            .size()
            .x;
        let shortcut_w = if shortcut.is_empty() {
            0.0
        } else {
            16.0
                + ui.painter()
                    .layout_no_wrap(shortcut.to_owned(), small_font.clone(), color)
                    .size()
                    .x
        };
        widest = widest.max((label_w + shortcut_w + extra_horizontal).ceil());
    }
    widest.min(max_width.max(min_width))
}

pub fn measure_ctx_menu_width(
    ctx: &egui::Context,
    items: &[(&str, &str)],
    extra_horizontal: f32,
    min_width: f32,
    max_width: f32,
) -> f32 {
    let style = ctx.global_style();
    let font = egui::TextStyle::Button.resolve(&style);
    let small_font = egui::TextStyle::Small.resolve(&style);
    let color = style.visuals.text_color();
    let mut widest = min_width;
    ctx.fonts_mut(|fonts| {
        for &(label, shortcut) in items {
            let label_w = fonts
                .layout_no_wrap(label.to_owned(), font.clone(), color)
                .size()
                .x;
            let shortcut_w = if shortcut.is_empty() {
                0.0
            } else {
                18.0
                    + fonts
                        .layout_no_wrap(shortcut.to_owned(), small_font.clone(), color)
                        .size()
                        .x
            };
            widest = widest.max((label_w + shortcut_w + extra_horizontal).ceil());
        }
    });
    widest.min(max_width.max(min_width))
}

pub fn upward_submenu_with_width(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    sub_min_width: f32,
    contents: impl FnOnce(&mut Ui),
) -> Response {
    let popup = ui
        .ctx()
        .data(|data| data.get_temp::<egui::Id>(egui::Id::unique(UPWARD_MENU_CURRENT_KEY)));
    let sub_id = ui.scope_id().with(id_salt);
    let state = popup
        .and_then(|id| ui.ctx().data(|data| data.get_temp::<UpwardMenuState>(id)))
        .unwrap_or_default();
    let is_open = state.active_submenu == Some(sub_id);

    let font = egui::TextStyle::Button.resolve(ui.style());
    let text_galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, ui.visuals().text_color());
    let min_row_width = (text_galley.size().x + 48.0).ceil();
    let desired_width = ui.available_width().max(min_row_width);
    let height = ui
        .spacing()
        .interact_size
        .y
        .max(text_galley.size().y + 6.0)
        .max(24.0);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(desired_width, height), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, response.enabled(), is_open, label)
    });

    if ui.is_rect_visible(rect) {
        let visuals = if is_open && !response.hovered() {
            &ui.style().visuals.widgets.open
        } else {
            ui.style().interact(&response)
        };
        if response.hovered() || response.has_focus() || is_open {
            ui.painter()
                .rect_filled(rect, visuals.corner_radius, visuals.weak_bg_fill);
        }

        let anim_time = ui.style().animation_time;
        let active_dot = is_open || response.hovered();
        let amount = if anim_time <= 0.0 {
            if active_dot { 1.0 } else { 0.0 }
        } else {
            ui.ctx().animate_bool_with_time(
                response.id.with("tree-dot"),
                active_dot,
                0.10_f32.min(anim_time),
            )
        };
        let x = rect.left() + 7.;
        let weak = ui.visuals().weak_text_color();
        ui.painter().line_segment(
            [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
            Stroke::new(1.0_f32, weak.gamma_multiply(0.45)),
        );
        ui.painter().line_segment(
            [
                egui::pos2(x, rect.center().y),
                egui::pos2(x + 7., rect.center().y),
            ],
            Stroke::new(1.0_f32, weak.gamma_multiply(0.45)),
        );
        let highlight = ui.visuals().selection.stroke.color;
        let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * amount) as u8;
        let dot = egui::Color32::from_rgb(
            mix(weak.r(), highlight.r()),
            mix(weak.g(), highlight.g()),
            mix(weak.b(), highlight.b()),
        );
        ui.painter()
            .circle_filled(egui::pos2(x + 7., rect.center().y), 2.3 + amount, dot);

        let text_left = rect.left() + 22.0;
        let galley = ui.painter().layout_no_wrap(
            label.to_owned(),
            egui::TextStyle::Button.resolve(ui.style()),
            visuals.text_color(),
        );
        let text_pos = egui::pos2(text_left, rect.center().y - galley.size().y * 0.5);
        ui.painter().galley(text_pos, galley, visuals.text_color());

        let cx = rect.right() - 9.0;
        let cy = rect.center().y;
        let half_h = 4.0;
        let half_w = 2.5;
        let arrow_color = if is_open || response.hovered() {
            visuals.text_color()
        } else {
            weak
        };
        let arrow = egui::Shape::convex_polygon(
            vec![
                egui::pos2(cx - half_w, cy - half_h),
                egui::pos2(cx + half_w, cy),
                egui::pos2(cx - half_w, cy + half_h),
            ],
            arrow_color,
            Stroke::NONE,
        );
        ui.painter().add(arrow);
        #[cfg(any(test, feature = "test-support"))]
        ui.ctx().data_mut(|data| {
            data.insert_temp(
                sub_id.with("qa-arrow-rect"),
                egui::Rect::from_center_size(
                    egui::pos2(cx, cy),
                    egui::vec2(half_w * 2.0, half_h * 2.0),
                ),
            );
        });
    }

    reveal_focused(ui, &response);

    let open_key = response.has_focus()
        && ui.input(|i| i.key_pressed(egui::Key::ArrowRight) || i.key_pressed(egui::Key::Enter));
    let close_key = is_open && ui.input(|i| i.key_pressed(egui::Key::ArrowLeft));

    let scrolling = ui.input(|i| i.smooth_scroll_delta.length_sq() > 0.0);
    let hovered = response.hovered();
    let clicked = response.clicked();
    let mut now_open = is_open;
    if let Some(popup_id) = popup {
        if (hovered && !scrolling) || clicked || open_key {
            now_open = true;
            ui.ctx().data_mut(|data| {
                let mut st = data.get_temp::<UpwardMenuState>(popup_id).unwrap_or_default();
                let switched = st.active_submenu != Some(sub_id);
                st.active_submenu = Some(sub_id);
                if hovered {
                    st.hovered_submenu = Some(sub_id);
                }
                if clicked || open_key {
                    st.opened_explicitly = true;
                } else if switched {
                    st.opened_explicitly = false;
                }
                data.insert_temp(popup_id, st);
            });
        } else if close_key {
            now_open = false;
            ui.ctx().data_mut(|data| {
                let mut st = data.get_temp::<UpwardMenuState>(popup_id).unwrap_or_default();
                if st.active_submenu == Some(sub_id) {
                    st.active_submenu = None;
                    st.submenu_rect = None;
                    st.opened_explicitly = false;
                }
                data.insert_temp(popup_id, st);
            });
        }
    }

    if now_open {
        let screen = ui.ctx().content_rect();
        let max_sub = (screen.width() - 24.0).max(180.0);
        let sub_width = sub_min_width.clamp(180.0, max_sub);
        let parent_right = if state.parent_right > rect.right() {
            state.parent_right
        } else {
            rect.right() + 6.0
        };
        let right_avail = screen.max.x - parent_right - 4.0;
        let left_avail = rect.left() - screen.min.x - 4.0;
        let open_right =
            parent_right + sub_width + 16.0 <= screen.max.x || right_avail >= left_avail;
        let x = if open_right {
            (parent_right - 2.0).min((screen.max.x - sub_width - 4.0).max(screen.min.x + 4.0))
        } else {
            (rect.left() - sub_width - 18.0).max(screen.min.x + 4.0)
        };
        let y = (rect.top() - 6.0).clamp(
            screen.min.y + 4.0,
            (screen.max.y - 64.0).max(screen.min.y + 4.0),
        );
        let sub_area = egui::Area::new(sub_id.with("side-popup"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(x, y))
            .constrain_to(screen.shrink(4.0))
            .show(ui.ctx(), |ui| {
                menu_popup_frame(ui.style()).show(ui, |ui| {
                    configure_singleline_menu(ui);
                    ui.set_min_width(sub_width);
                    contents(ui);
                });
            });
        if let Some(popup_id) = popup {
            ui.ctx().data_mut(|data| {
                let mut st = data.get_temp::<UpwardMenuState>(popup_id).unwrap_or_default();
                if st.active_submenu == Some(sub_id) {
                    st.submenu_rect = Some(sub_area.response.rect);
                }
                data.insert_temp(popup_id, st);
            });
        }
        #[cfg(any(test, feature = "test-support"))]
        ui.ctx().data_mut(|data| {
            data.insert_temp(sub_id.with("qa-submenu-rect"), sub_area.response.rect);
        });
    }

    response
}

pub fn upward_icon_menu<R>(
    ui: &mut Ui, icon: Icon, tip: &str, contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    sized_upward_icon_menu(ui, icon, tip, CONTROL, contents)
}

pub fn sized_upward_icon_menu<R>(
    ui: &mut Ui, icon: Icon, tip: &str, size: f32, contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    let response = sized_icon_button_inner(
        ui,
        icon,
        tip,
        false,
        true,
        size,
        0.,
        crate::ui_automation::UiRole::MenuButton,
    );
    let popup = response.id.with("upward-menu");
    let mut state = ui
        .ctx()
        .data(|data| data.get_temp::<UpwardMenuState>(popup).unwrap_or_default());
    if response.clicked() {
        state.open = !state.open;
        if !state.open {
            state.active_submenu = None;
            state.submenu_rect = None;
            state.opened_explicitly = false;
        }
    }
    state.hovered_submenu = None;
    state.close_requested = false;
    ui.ctx().data_mut(|data| data.insert_temp(popup, state.clone()));

    let inner = state.open.then(|| {
        let nested = egui::Popup::is_any_open(ui.ctx());
        let screen = ui.ctx().content_rect();
        let max_popup_width = (screen.width() - 16.).max(180.);
        let available_above = (response.rect.top() - screen.top() - 12.).max(64.);
        let popup_bounds = egui::Rect::from_min_max(
            egui::pos2(screen.min.x + 4., screen.min.y + 4.),
            egui::pos2(screen.max.x - 4., response.rect.top()),
        );
        let prev_current = ui
            .ctx()
            .data(|data| data.get_temp::<egui::Id>(egui::Id::unique(UPWARD_MENU_CURRENT_KEY)));
        ui.ctx().data_mut(|data| {
            data.insert_temp(egui::Id::unique(UPWARD_MENU_CURRENT_KEY), popup);
        });
        let area = egui::Area::new(popup)
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(response.rect.left_top())
            .constrain_to(popup_bounds)
            .default_size(egui::vec2(max_popup_width.min(320.), available_above))
            .show(ui.ctx(), |ui| {
                menu_popup_frame(ui.style()).show(ui, |ui| {
                    configure_singleline_menu(ui);
                    ui.set_max_width(max_popup_width);
                    contents(ui)
                }).inner
            });
        ui.ctx().data_mut(|data| {
            if let Some(prev) = prev_current {
                data.insert_temp(egui::Id::unique(UPWARD_MENU_CURRENT_KEY), prev);
            } else {
                data.remove::<egui::Id>(egui::Id::unique(UPWARD_MENU_CURRENT_KEY));
            }
        });

        let mut latest = ui
            .ctx()
            .data(|data| data.get_temp::<UpwardMenuState>(popup).unwrap_or_default());
        latest.parent_right = area.response.rect.right();

        let pointer_pos = ui.ctx().input(|i| i.pointer.hover_pos().or(i.pointer.interact_pos()));
        let pointer_moved = ui.ctx().input(|i| i.pointer.delta().length_sq() > 0.0);
        let in_submenu = latest
            .submenu_rect
            .is_some_and(|r| pointer_pos.is_some_and(|p| r.expand(6.0).contains(p)));
        let in_parent = pointer_pos.is_some_and(|p| area.response.rect.contains(p));
        if latest.hovered_submenu.is_none()
            && !latest.opened_explicitly
            && pointer_moved
            && in_parent
            && !in_submenu
        {
            latest.active_submenu = None;
            latest.submenu_rect = None;
        }
        let clicked_in_submenu = latest.submenu_rect.is_some_and(|r| {
            ui.ctx()
                .input(|i| i.pointer.interact_pos().is_some_and(|p| r.expand(2.0).contains(p)))
        });
        if latest.close_requested
            || (!nested
                && ((response.clicked_elsewhere()
                    && area.response.clicked_elsewhere()
                    && !clicked_in_submenu)
                    || ui.input(|i| i.key_pressed(egui::Key::Escape))))
        {
            latest.open = false;
            latest.active_submenu = None;
            latest.submenu_rect = None;
            latest.opened_explicitly = false;
            latest.close_requested = false;
        }
        state = latest;
        area.inner
    });
    ui.ctx().data_mut(|data| data.insert_temp(popup, state));
    egui::InnerResponse::new(inner, response)
}

pub fn icon_menu<R>(
    ui: &mut Ui,
    icon: Icon,
    tip: &str,
    contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    sized_icon_menu(ui, icon, tip, CONTROL, contents)
}

pub fn sized_icon_menu<R>(
    ui: &mut Ui,
    icon: Icon,
    tip: &str,
    size: f32,
    contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    let response = sized_icon_button_inner(
        ui,
        icon,
        tip,
        false,
        true,
        size,
        0.,
        crate::ui_automation::UiRole::MenuButton,
    );
    let inner = egui::Popup::menu(&response)
        .show(|ui| {
            configure_singleline_menu(ui);
            contents(ui)
        })
        .map(|menu| menu.inner);
    egui::InnerResponse::new(inner, response)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextMenuCaps {
    pub editable: bool,
    pub masked: bool,
    pub has_selection: bool,
    pub has_text: bool,
    pub can_undo: bool,
}

pub fn text_edit_context_menu_ex(response: &Response, caps: TextMenuCaps) {
    response.context_menu(|ui| {
        configure_singleline_menu(ui);
        if !caps.masked && caps.editable {
            if ui
                .add_enabled(
                    caps.can_undo,
                    egui::Button::new(crate::i18n::text("msg.7c47f7292ba4f2ae"))
                        .shortcut_text("Ctrl+Z"),
                )
                .clicked()
            {
                ui.close();
                response.request_focus();
                ui.ctx().data_mut(|data| {
                    data.insert_temp(egui::Id::unique(("text-edit-pending-undo", response.id)), true);
                });
                ui.ctx().request_repaint();
            }
            ui.separator();
        }
        if !caps.masked {
            if ui
                .add_enabled(
                    caps.editable && caps.has_selection,
                    egui::Button::new(crate::i18n::text("msg.1ea87aea0a4f1c25"))
                        .shortcut_text("Ctrl+X"),
                )
                .clicked()
            {
                ui.close();
                response.request_focus();
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestCut);
            }
            if ui
                .add_enabled(
                    caps.has_selection,
                    egui::Button::new(crate::i18n::text("msg.1ecddf40bfeb28ab"))
                        .shortcut_text("Ctrl+C"),
                )
                .clicked()
            {
                ui.close();
                response.request_focus();
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestCopy);
            }
        }
        if ui
            .add_enabled(
                caps.editable,
                egui::Button::new(crate::i18n::text("msg.ec79f4d0c884351f"))
                    .shortcut_text("Ctrl+V"),
            )
            .clicked()
        {
            ui.close();
            response.request_focus();
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
        }
        ui.separator();
        if ui
            .add_enabled(
                caps.has_text,
                egui::Button::new(crate::i18n::text("msg.694df0097fdefe5a"))
                    .shortcut_text("Ctrl+A"),
            )
            .clicked()
        {
            ui.close();
            response.request_focus();
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), response.id) {
                state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(usize::MAX),
                )));
                state.store(ui.ctx(), response.id);
            }
        }
    });
}

pub fn text_edit_context_menu(response: &Response, editable: bool) {
    let has_selection = egui::TextEdit::load_state(&response.ctx, response.id)
        .and_then(|state| state.cursor.char_range())
        .is_some_and(|range| range.primary != range.secondary);
    text_edit_context_menu_ex(
        response,
        TextMenuCaps {
            editable,
            masked: false,
            has_selection,
            has_text: true,
            can_undo: editable,
        },
    );
}

pub fn pasteable_singleline_with_id(
    ui: &mut Ui,
    id: egui::Id,
    field: egui::TextEdit<'_>,
) -> Response {
    apply_pending_text_edit_undo(ui, id);
    prepare_singleline_paste_events(ui, id, false);
    let output = field.id(id).show(ui);
    let caps = text_menu_caps_from_output(&output, ui.is_enabled());
    text_edit_context_menu_ex(&output.response, caps);
    show_singleline_paste_picker(ui, id);
    output.response.response
}

pub fn pasteable_singleline(ui: &mut Ui, field: egui::TextEdit<'_>) -> Response {
    pasteable_singleline_with_id(
        ui,
        ui.next_auto_id(),
        field.desired_width(ui.available_width()),
    )
}

pub fn pasteable_multiline_with_id(
    ui: &mut Ui,
    id: egui::Id,
    field: egui::TextEdit<'_>,
) -> Response {
    ui.ctx()
        .data_mut(|data| data.insert_temp(egui::Id::unique(("multiline-text-edit", id)), true));
    apply_pending_text_edit_undo(ui, id);
    if ui.memory(|memory| memory.has_focus(id)) {
        ui.input_mut(|input| {
            for event in &mut input.events {
                if let egui::Event::Paste(text) = event {
                    sanitize_multiline_paste(text);
                }
            }
        });
    }
    let output = field.id(id).show(ui);
    let caps = text_menu_caps_from_output(&output, ui.is_enabled());
    text_edit_context_menu_ex(&output.response, caps);
    output.response.response
}

pub fn pasteable_multiline(ui: &mut Ui, field: egui::TextEdit<'_>) -> Response {
    pasteable_multiline_with_id(
        ui,
        ui.next_auto_id(),
        field.desired_width(ui.available_width()),
    )
}

pub fn pasteable_readonly_multiline(ui: &mut Ui, field: egui::TextEdit<'_>) -> Response {
    let output = field.show(ui);
    let cursor_range = output.state.cursor.char_range();
    let has_selection = cursor_range.is_some_and(|range| range.primary != range.secondary);
    let has_text = !output.galley.text().is_empty();
    text_edit_context_menu_ex(
        &output.response,
        TextMenuCaps {
            editable: false,
            masked: false,
            has_selection,
            has_text,
            can_undo: false,
        },
    );
    output.response.response
}

pub fn copyable_monospace(ui: &mut Ui, text: &str) -> Response {
    ui.horizontal_wrapped(|ui| {
        let copy_tip = crate::i18n::text("msg.ac848ea8ff2381e6");
        let label = ui.add(egui::Label::new(egui::RichText::new(text).monospace()).selectable(true));
        label.context_menu(|ui| {
            configure_singleline_menu(ui);
            if ui
                .add_enabled(!text.is_empty(), egui::Button::new(copy_tip))
                .clicked()
            {
                copy_text_with_toast(ui.ctx(), text.to_owned());
                ui.close();
            }
        });
        if !text.is_empty()
            && sized_icon_button(ui, Icon::Copy, copy_tip, false, true, 22.0, 0.0).clicked()
        {
            copy_text_with_toast(ui.ctx(), text.to_owned());
        }
        label
    })
    .inner
}

pub fn copyable_table_cell(ui: &mut Ui, full_text: &str, display_text: &str) -> Response {
    let mut response = ui.add(
        egui::Label::new(display_text)
            .truncate()
            .sense(Sense::click()),
    );
    if !full_text.is_empty() {
        response = response.on_hover_text(full_text);
    }
    response.context_menu(|ui| {
        configure_singleline_menu(ui);
        if ui
            .add_enabled(
                !full_text.is_empty(),
                egui::Button::new(crate::i18n::text("msg.ac848ea8ff2381e6")),
            )
            .clicked()
        {
            copy_text_with_toast(ui.ctx(), full_text.to_owned());
            ui.close();
        }
    });
    response
}

pub fn tooltip_with_shortcut(label: &str, shortcut: &str) -> String {
    if shortcut.is_empty() {
        label.to_owned()
    } else {
        format!("{label} ({shortcut})")
    }
}

fn modifiers_match_exact(actual: egui::Modifiers, expected: egui::Modifiers) -> bool {
    let actual_ctrl = actual.ctrl || actual.command;
    let expected_ctrl = expected.ctrl || expected.command;
    actual.alt == expected.alt
        && actual.shift == expected.shift
        && actual.mac_cmd == expected.mac_cmd
        && actual_ctrl == expected_ctrl
}

pub fn consume_key_exact(
    input: &mut egui::InputState,
    modifiers: egui::Modifiers,
    key: egui::Key,
) -> bool {
    let mut matched = false;
    input.events.retain(|event| {
        if !matched {
            if let egui::Event::Key {
                key: event_key,
                pressed: true,
                modifiers: event_modifiers,
                ..
            } = event
            {
                if *event_key == key && modifiers_match_exact(*event_modifiers, modifiers) {
                    matched = true;
                    return false;
                }
            }
        }
        true
    });
    matched
}

#[derive(Default, Clone, Debug)]
pub struct ListCursorState {
    pub index: Option<usize>,
    type_ahead: String,
    last_type_time: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKeyAction {
    None,
    Moved(usize),
    Activate(usize),
}

impl ListCursorState {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn handle_keys_for_focus(
        &mut self,
        ui: &egui::Ui,
        focus_id: egui::Id,
        count: usize,
        page_size: usize,
        labels: impl Fn(usize) -> String,
    ) -> ListKeyAction {
        if !ui.memory(|memory| memory.has_focus(focus_id)) {
            if count == 0 {
                self.index = None;
            } else if let Some(current) = self.index {
                if current >= count {
                    self.index = Some(count - 1);
                }
            }
            return ListKeyAction::None;
        }
        self.handle_keys(ui, count, page_size, labels)
    }

    pub fn handle_keys(
        &mut self,
        ui: &egui::Ui,
        count: usize,
        page_size: usize,
        labels: impl Fn(usize) -> String,
    ) -> ListKeyAction {
        if count == 0 {
            self.index = None;
            return ListKeyAction::None;
        }
        if let Some(current) = self.index {
            if current >= count {
                self.index = Some(count - 1);
            }
        }
        if egui::Popup::is_any_open(ui.ctx()) {
            return ListKeyAction::None;
        }
        let text_edit_focused = ui
            .ctx()
            .memory(|memory| memory.focused())
            .is_some_and(|id| egui::TextEdit::load_state(ui.ctx(), id).is_some());
        if text_edit_focused {
            return ListKeyAction::None;
        }
        let page = page_size.max(1);
        let now = ui.input(|input| input.time);
        if now - self.last_type_time > 0.8 && !self.type_ahead.is_empty() {
            self.type_ahead.clear();
        }
        let move_to = |cursor: &mut Self, next: usize| {
            cursor.index = Some(next);
            ListKeyAction::Moved(next)
        };
        if ui.input_mut(|input| consume_key_exact(input, egui::Modifiers::NONE, egui::Key::ArrowDown)) {
            let next = self.index.map_or(0, |i| (i + 1).min(count - 1));
            return move_to(self, next);
        }
        if ui.input_mut(|input| consume_key_exact(input, egui::Modifiers::NONE, egui::Key::ArrowUp)) {
            let next = self.index.map_or(count - 1, |i| i.saturating_sub(1));
            return move_to(self, next);
        }
        if ui.input_mut(|input| consume_key_exact(input, egui::Modifiers::NONE, egui::Key::Home)) {
            return move_to(self, 0);
        }
        if ui.input_mut(|input| consume_key_exact(input, egui::Modifiers::NONE, egui::Key::End)) {
            return move_to(self, count - 1);
        }
        if ui.input_mut(|input| consume_key_exact(input, egui::Modifiers::NONE, egui::Key::PageDown)) {
            let next = self.index.map_or(0, |i| (i + page).min(count - 1));
            return move_to(self, next);
        }
        if ui.input_mut(|input| consume_key_exact(input, egui::Modifiers::NONE, egui::Key::PageUp)) {
            let next = self.index.map_or(0, |i| i.saturating_sub(page));
            return move_to(self, next);
        }
        if let Some(current) = self.index.filter(|&i| i < count) {
            if ui.input_mut(|input| consume_key_exact(input, egui::Modifiers::NONE, egui::Key::Enter)) {
                return ListKeyAction::Activate(current);
            }
        }
        let typed = ui.input(|input| {
            if input.modifiers.ctrl || input.modifiers.alt || input.modifiers.mac_cmd {
                return String::new();
            }
            let mut buf = String::new();
            for event in &input.events {
                if let egui::Event::Text(text) = event {
                    for ch in text.chars() {
                        if !ch.is_control() {
                            buf.push(ch);
                        }
                    }
                }
            }
            buf
        });
        if !typed.is_empty() && !(self.type_ahead.is_empty() && typed.trim().is_empty()) {
            if now - self.last_type_time > 0.8 {
                self.type_ahead.clear();
            }
            self.type_ahead.push_str(&typed.to_lowercase());
            self.last_type_time = now;
            let start = self.index.map_or(0, |i| {
                if self.type_ahead.chars().count() == 1 {
                    (i + 1) % count
                } else {
                    i
                }
            });
            for offset in 0..count {
                let candidate = (start + offset) % count;
                if labels(candidate)
                    .to_lowercase()
                    .starts_with(&self.type_ahead)
                {
                    return move_to(self, candidate);
                }
            }
        }
        ListKeyAction::None
    }
}

pub fn vertical_splitter(
    ui: &mut Ui,
    rect: egui::Rect,
    id: egui::Id,
    height: &mut f32,
    available: f32,
    accent: egui::Color32,
) -> Response {
    let response = ui
        .interact(
            rect.shrink2(egui::vec2(
                0.,
                ((rect.height() - GAP) * 0.5).clamp(0., PANEL_SPLITTER_PADDING),
            )),
            id,
            Sense::DRAG,
        )
        .on_hover_cursor(egui::CursorIcon::ResizeVertical)
        .on_hover_text(crate::i18n::text("msg.5dd1d9ae4b71efe9"));
    if response.dragged() {
        *height = (*height - ui.input(|i| i.pointer.delta().y))
            .max(32.)
            .min((available - 80.).max(0.));
    }
    ui.painter().line_segment(
        [rect.left_center(), rect.right_center()],
        Stroke::new(
            if response.hovered() || response.dragged() {
                2_f32
            } else {
                1_f32
            },
            accent.gamma_multiply(0.55),
        ),
    );
    response
}

#[allow(dead_code)]
pub fn session_tab(ui: &mut Ui, title: &str, selected: bool) -> (Response, Response) {
    let (response, close, _) = plaque(
        ui,
        title,
        selected,
        Icon::Close,
        &crate::tr_format!("msg.147a87cb48aaad0b", title = title),
        None,
        false,
        false,
        false,
        false,
        false,
    );
    (response, close)
}

#[derive(Default)]
pub struct TabAction {
    pub selected: Option<usize>,
    pub double_clicked: Option<usize>,
    pub close: Option<usize>,
    pub duplicate: bool,
    pub toggle_pin: Option<usize>,
    pub rename: Option<usize>,
    pub connect: Option<usize>,
    pub disconnect: Option<usize>,
    pub duplicate_tab: Option<usize>,
    pub detach: Option<usize>,
    pub copy_host: Option<usize>,
    pub copy_ssh_command: Option<usize>,
    pub close_others: Option<usize>,
    pub close_right: Option<usize>,
    pub close_ended: bool,
    pub reorder: Option<(usize, usize)>,
    pub reopen_closed: bool,
    pub split_snap: Option<SplitSnapSelection>,
    pub reset_split: bool,
}

#[allow(dead_code)]
pub fn tab_strip(
    ui: &mut Ui,
    tabs: &[(u64, String)],
    selected: usize,
    offset: &mut f32,
    duplicate: bool,
) -> TabAction {
    tab_strip_with_activity(ui, tabs, selected, offset, duplicate, &[], &[])
}

pub fn tab_picker(
    ui: &mut Ui,
    tabs: &[(u64, String)],
    selected: usize,
    reduced_motion: bool,
    endpoint: impl Fn(usize) -> Option<String>,
) -> Option<usize> {
    let id = ui.make_persistent_id("open-tab-search");
    let tip = crate::i18n::text("msg.84520e055a5ad339");
    let open = egui::Popup::is_id_open(ui.ctx(), id);
    let button = icon_button(ui, Icon::Search, tip, open, true);
    let request = ui.make_persistent_id("open-tab-search-request");
    if ui
        .data_mut(|d| d.remove_temp::<bool>(request))
        .unwrap_or(false)
    {
        egui::Popup::open_id(ui.ctx(), id);
    } else if button.clicked() {
        egui::Popup::toggle_id(ui.ctx(), id);
    }
    egui::Popup::from_response(&button)
        .id(id)
        .open_memory(None)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(760.0_f32.min(ui.ctx().content_rect().width() - 16.).max(1.));
            let cursor_id = id.with("cursor");
            let mut query = if open {
                ui.data(|d| d.get_temp::<String>(id)).unwrap_or_default()
            } else {
                String::new()
            };
            let mut cursor = if open {
                ui.data(|d| d.get_temp::<ListCursorState>(cursor_id))
                    .unwrap_or_default()
            } else {
                ListCursorState::default()
            };
            let nav_down =
                ui.input_mut(|i| consume_key_exact(i, egui::Modifiers::NONE, egui::Key::ArrowDown));
            let nav_up =
                ui.input_mut(|i| consume_key_exact(i, egui::Modifiers::NONE, egui::Key::ArrowUp));
            let nav_page_down =
                ui.input_mut(|i| consume_key_exact(i, egui::Modifiers::NONE, egui::Key::PageDown));
            let nav_page_up =
                ui.input_mut(|i| consume_key_exact(i, egui::Modifiers::NONE, egui::Key::PageUp));
            let escape_pressed =
                ui.input_mut(|i| consume_key_exact(i, egui::Modifiers::NONE, egui::Key::Escape));
            if escape_pressed {
                egui::Popup::close_id(ui.ctx(), id);
                return None;
            }
            let input = pasteable_singleline_with_id(
                ui,
                id.with("query"),
                egui::TextEdit::singleline(&mut query)
                    .hint_text(tip)
                    .desired_width(f32::INFINITY),
            );
            if !open {
                input.request_focus();
            }
            let enter = (input.lost_focus() || input.has_focus())
                && ui.input_mut(|i| consume_key_exact(i, egui::Modifiers::NONE, egui::Key::Enter));
            let filter = query.to_lowercase();
            ui.data_mut(|d| d.insert_temp(id, query));
            let matches = tabs
                .iter()
                .enumerate()
                .filter_map(|(index, (_, title))| {
                    if filter.trim().is_empty() {
                        return Some(index);
                    }
                    let text = format!(
                        "{} {} {}",
                        index + 1,
                        title,
                        endpoint(index).unwrap_or_default()
                    )
                    .to_lowercase();
                    filter
                        .split_whitespace()
                        .all(|term| text.contains(term))
                        .then_some(index)
                })
                .collect::<Vec<_>>();
            let width = 760.0_f32
                .min(ui.ctx().content_rect().width() - 16.)
                .max(1.);
            let columns = ((width / 195.) as usize).clamp(1, 3).max(1);
            if matches.is_empty() {
                cursor.index = None;
            } else if input.changed() {
                cursor.index = Some(0);
            } else if !open || cursor.index.is_none() {
                cursor.index = matches
                    .iter()
                    .position(|&idx| idx == selected)
                    .or(Some(0));
            } else if let Some(pos) = cursor.index {
                if pos >= matches.len() {
                    cursor.index = Some(matches.len() - 1);
                }
            }
            let mut moved = false;
            if !matches.is_empty() {
                let page_step = (columns * 3).max(1);
                if nav_down {
                    let next = cursor
                        .index
                        .map_or(0, |i| (i + 1).min(matches.len() - 1));
                    cursor.index = Some(next);
                    moved = true;
                } else if nav_up {
                    let next = cursor
                        .index
                        .map_or(matches.len() - 1, |i| i.saturating_sub(1));
                    cursor.index = Some(next);
                    moved = true;
                } else if nav_page_down {
                    let next = cursor
                        .index
                        .map_or(0, |i| (i + page_step).min(matches.len() - 1));
                    cursor.index = Some(next);
                    moved = true;
                } else if nav_page_up {
                    let next = cursor.index.map_or(0, |i| i.saturating_sub(page_step));
                    cursor.index = Some(next);
                    moved = true;
                }
                if moved {
                    input.request_focus();
                }
            }
            let active_match = cursor.index;
            ui.data_mut(|d| d.insert_temp(cursor_id, cursor));
            let mut choice = if enter {
                active_match
                    .and_then(|pos| matches.get(pos).copied())
                    .or_else(|| matches.first().copied())
            } else {
                None
            };
            let stable_rows = tabs.len().div_ceil(columns);
            let body_height = (stable_rows as f32 * 60.)
                .min((ui.ctx().content_rect().height() * 0.5).min(380.))
                .max(70.);
            let (body, _) =
                ui.allocate_exact_size(egui::vec2(width, body_height), Sense::hover());
            ui.ctx().data_mut(|data| {
                data.insert_temp(egui::Id::unique("tab-picker-body-height"), body.height())
            });
            ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
                if matches.is_empty() {
                    ui.label(crate::i18n::text("msg.74ebc564da570583"));
                    return;
                }
                let card_columns = columns.min(matches.len());
                let card_width = (body.width()
                    - ui.spacing().item_spacing.x * (card_columns - 1) as f32)
                    / card_columns as f32;
                let mut scroll = egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height(body.height())
                    .min_scrolled_height(body.height());
                if input.changed() || !open {
                    scroll = scroll.vertical_scroll_offset(0.);
                }
                scroll.show_rows(
                    ui,
                    60.,
                    matches.len().div_ceil(card_columns),
                    |ui, rows| {
                        for row in rows {
                            ui.horizontal(|ui| {
                                let row_start = row * card_columns;
                                let row_end = ((row + 1) * card_columns).min(matches.len());
                                for (col_offset, &index) in
                                    matches[row_start..row_end].iter().enumerate()
                                {
                                    let match_pos = row_start + col_offset;
                                    let (tab_id, title) = &tabs[index];
                                    let address = endpoint(index);
                                    let subtitle = match address {
                                        Some(address) => format!("#{}  {}", index + 1, address),
                                        None => format!("#{}", index + 1),
                                    };
                                    let (rect, _) = ui.allocate_exact_size(
                                        egui::vec2(card_width, 60.),
                                        Sense::hover(),
                                    );
                                    let response =
                                        ui.interact(rect, id.with(tab_id), Sense::click());
                                    let is_cursor = active_match == Some(match_pos);
                                    if moved && is_cursor {
                                        response.scroll_to_me(None);
                                    }
                                    let visuals = ui.style().interact_selectable(
                                        &response,
                                        index == selected || is_cursor,
                                    );
                                    ui.painter().rect(
                                        rect.shrink(1.),
                                        9.,
                                        visuals.weak_bg_fill,
                                        if is_cursor {
                                            ui.visuals().selection.stroke
                                        } else {
                                            visuals.bg_stroke
                                        },
                                        egui::StrokeKind::Inside,
                                    );
                                    let motion = if reduced_motion {
                                        0.
                                    } else {
                                        ui.ctx().animate_bool(
                                            response.id.with("hover"),
                                            response.hovered(),
                                        )
                                    };
                                    let center = egui::pos2(
                                        rect.left() + 21.,
                                        rect.center().y - 2. * motion,
                                    );
                                    paint_icon(
                                        ui,
                                        egui::Rect::from_center_size(
                                            center,
                                            egui::Vec2::splat(19. + 6. * motion),
                                        ),
                                        Icon::Tabs,
                                        Stroke::new(1.5_f32, visuals.text_color()),
                                    );
                                    let left = rect.left() + 41.;
                                    let painter = ui.painter_at(egui::Rect::from_min_max(
                                        egui::pos2(left, rect.top()),
                                        rect.right_bottom() - egui::vec2(7., 0.),
                                    ));
                                    for (y, label, style) in [
                                        (18., title.as_str(), egui::TextStyle::Button),
                                        (41., subtitle.as_str(), egui::TextStyle::Small),
                                    ] {
                                        painter.text(
                                            egui::pos2(left, rect.top() + y),
                                            egui::Align2::LEFT_CENTER,
                                            label,
                                            style.resolve(ui.style()),
                                            visuals.text_color(),
                                        );
                                    }
                                    if response
                                        .on_hover_text(format!("{title}\n{subtitle}"))
                                        .clicked()
                                    {
                                        choice = Some(index);
                                    }
                                }
                            });
                        }
                    },
                );
            });
            if choice.is_some() {
                egui::Popup::close_id(ui.ctx(), id);
            }
            choice
        },
    )
    .and_then(|r| r.inner)
}











#[allow(dead_code)]
pub fn tab_strip_with_activity(
    ui: &mut Ui,
    tabs: &[(u64, String)],
    selected: usize,
    offset: &mut f32,
    duplicate: bool,
    active: &[bool],
    ended: &[bool],
) -> TabAction {
    tab_strip_with_status(ui, tabs, selected, offset, duplicate, active, ended, &[], &[])
}

#[allow(dead_code)]
pub fn tab_strip_with_status(
    ui: &mut Ui,
    tabs: &[(u64, String)],
    selected: usize,
    offset: &mut f32,
    duplicate: bool,
    active: &[bool],
    ended: &[bool],
    reconnected: &[bool],
    pinned: &[bool],
) -> TabAction {
    tab_strip_with_capabilities(
        ui,
        tabs,
        selected,
        offset,
        duplicate,
        active,
        ended,
        reconnected,
        pinned,
        &[],
    )
}

#[allow(dead_code)]
pub fn tab_strip_with_capabilities(
    ui: &mut Ui,
    tabs: &[(u64, String)],
    selected: usize,
    offset: &mut f32,
    duplicate: bool,
    active: &[bool],
    ended: &[bool],
    reconnected: &[bool],
    pinned: &[bool],
    supports_terminal_actions: &[bool],
) -> TabAction {
    tab_strip_with_environments(
        ui,
        tabs,
        selected,
        offset,
        duplicate,
        active,
        ended,
        reconnected,
        pinned,
        supports_terminal_actions,
        &[],
        &[],
        &[],
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn tab_strip_with_environments(
    ui: &mut Ui,
    tabs: &[(u64, String)],
    selected: usize,
    offset: &mut f32,
    duplicate: bool,
    active: &[bool],
    ended: &[bool],
    reconnected: &[bool],
    pinned: &[bool],
    supports_terminal_actions: &[bool],
    environments: &[crate::env_labels::ResolvedEnvironment],
    can_copy_host: &[bool],
    can_copy_ssh: &[bool],
    can_reopen_closed: bool,
) -> TabAction {
    tab_strip_with_split(
        ui,
        tabs,
        selected,
        offset,
        duplicate,
        active,
        ended,
        reconnected,
        pinned,
        supports_terminal_actions,
        environments,
        can_copy_host,
        can_copy_ssh,
        can_reopen_closed,
        None,
    )
}

const TAB_LONG_PRESS_SECS: f64 = 0.38;
const TAB_LONG_PRESS_PROGRESS_DELAY_SECS: f64 = 0.10;
const TAB_LONG_PRESS_MOVE_TOLERANCE_PT: f32 = 8.0;

#[derive(Clone, Copy)]
struct TabLongPressState {
    tab_index: usize,
    tab_id: u64,
    press_time: f64,
    press_pos: egui::Pos2,
    tab_rect: egui::Rect,
}

#[derive(Clone, Copy)]
struct SplitSnapPopupState {
    tab_index: usize,
    tab_id: u64,
    anchor_rect: egui::Rect,
    released_after_open: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn tab_strip_with_split(
    ui: &mut Ui,
    tabs: &[(u64, String)],
    selected: usize,
    offset: &mut f32,
    duplicate: bool,
    active: &[bool],
    ended: &[bool],
    reconnected: &[bool],
    pinned: &[bool],
    supports_terminal_actions: &[bool],
    environments: &[crate::env_labels::ResolvedEnvironment],
    can_copy_host: &[bool],
    can_copy_ssh: &[bool],
    can_reopen_closed: bool,
    active_split: Option<&ActiveSplitPreview>,
) -> TabAction {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let reserved = if duplicate { CONTROL + GAP } else { 0.0 };
    const MIN_TAB_WIDTH: f32 = 148.;
    let cap = (ui.available_width() - reserved - 2.0 * (CONTROL + GAP)).max(MIN_TAB_WIDTH);
    let widths: Vec<_> = tabs
        .iter()
        .enumerate()
        .map(|(idx, (_, title))| {
            let env_extra = environments
                .get(idx)
                .filter(|e| !e.is_none())
                .map_or(0.0_f32, |e| {
                    (crate::env_labels::badge_size(ui, e).x + 6.0_f32).min(86.0_f32)
                });
            (ui.painter()
                .layout_no_wrap(title.clone(), font.clone(), ui.visuals().text_color())
                .size()
                .x
                + 46.0
                + env_extra)
                .clamp(MIN_TAB_WIDTH, cap)
        })
        .collect();
    let last_split_strip_idx = active_split.and_then(|s| {
        tabs.iter()
            .rposition(|(id, _)| s.tab_ids.contains(id))
    });
    let has_split_tabs = last_split_strip_idx.is_some();
    const SPLIT_GROUP_CLOSE_SLOT_W: f32 = 26.0;
    const SPLIT_GROUP_PAD_X: f32 = 4.0;
    const SPLIT_GROUP_PAD_Y: f32 = 3.0;
    let strip_h = if has_split_tabs {
        36.0 + SPLIT_GROUP_PAD_Y * 2.0
    } else {
        36.0_f32
    };
    let split_extra = if has_split_tabs {
        // Leading pad + GAP, close slot + GAP, trailing pad + GAP, plus 2pt DPI rounding headroom.
        SPLIT_GROUP_PAD_X * 2.0 + SPLIT_GROUP_CLOSE_SLOT_W + GAP * 3.0 + 2.0
    } else {
        0.0
    };
    let total = widths.iter().sum::<f32>() + GAP * tabs.len().saturating_sub(1) as f32 + split_extra;
    let overflow = total > ui.available_width() - reserved;
    let width = if overflow {
        (ui.available_width() - reserved - 2.0 * (CONTROL + GAP)).max(64.0)
    } else {
        total.max(1.0)
    };
    let max_offset = (total - width).max(0.0);
    *offset = offset.clamp(0.0, max_offset);
    let selected_id = tabs.get(selected).map(|tab| tab.0);
    let id = ui.scope_id().with("visible-terminal-tab");
    let previous = ui.ctx().data_mut(|data| {
        let old = data.get_temp::<Option<u64>>(id).flatten();
        data.insert_temp(id, selected_id);
        old
    });
    if previous != selected_id && selected < widths.len() {
        let left = widths[..selected].iter().sum::<f32>() + GAP * selected as f32;
        if widths[selected] > width {
            *offset = left;
        } else if left < *offset {
            *offset = left;
        } else if left + widths[selected] > *offset + width {
            *offset = left + widths[selected] - width;
        }
    }
    let mut action = TabAction::default();
    ui.horizontal(|ui| {
        if overflow {
            if *offset > 1.0 {
                if icon_button(
                    ui,
                    Icon::ChevronLeft,
                    crate::i18n::text("msg.9c67ed79ee761e03"),
                    false,
                    true,
                )
                .clicked()
                {
                    *offset = (*offset - width * 0.7).max(0.0);
                }
            } else {
                ui.allocate_space(egui::vec2(CONTROL, strip_h));
            }
        }
        ui.allocate_ui_with_layout(
            egui::vec2(width, strip_h),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                let strip_rect =
                    egui::Rect::from_min_size(ui.cursor().min, egui::vec2(width, strip_h));
                if overflow && ui.rect_contains_pointer(strip_rect) {
                    let wheel = ui.input(|input| {
                        let smooth = input.smooth_scroll_delta;
                        if smooth.x.abs() <= 0.01 {
                            smooth.y
                        } else {
                            0.0
                        }
                    });
                    if wheel.abs() > 0.01 {
                        *offset = (*offset - wheel).clamp(0.0, max_offset);
                    }
                }
                let drag_key = ui.scope_id().with("terminal-tab-drag");
                let mut dragging = ui
                    .ctx()
                    .data(|data| data.get_temp::<Option<usize>>(drag_key).flatten())
                    .filter(|&idx| idx < tabs.len());
                let long_press_key = ui.scope_id().with("terminal-tab-long-press");
                let mut long_press = ui
                    .ctx()
                    .data(|data| data.get_temp::<Option<TabLongPressState>>(long_press_key).flatten())
                    .filter(|lp| {
                        lp.tab_index < tabs.len() && tabs[lp.tab_index].0 == lp.tab_id
                    });
                let snap_popup_key = ui.scope_id().with("terminal-tab-split-snap-popup");
                let mut snap_popup = ui
                    .ctx()
                    .data(|data| data.get_temp::<Option<SplitSnapPopupState>>(snap_popup_key).flatten())
                    .filter(|sp| {
                        sp.tab_index < tabs.len() && tabs[sp.tab_index].0 == sp.tab_id
                    });
                let now = ui.input(|i| i.time);
                let primary_down = ui.input(|i| i.pointer.primary_down());
                let primary_pressed = ui.input(|i| i.pointer.primary_pressed());
                let pointer_pos =
                    ui.input(|i| i.pointer.latest_pos().or(i.pointer.interact_pos()));
                if !primary_down {
                    long_press = None;
                }
                let mut tab_rects = Vec::with_capacity(tabs.len());
                let mut split_group_rect: Option<egui::Rect> = None;
                let mut split_group_close_slot: Option<egui::Rect> = None;
                #[cfg(any(test, feature = "test-support"))]
                let mut qa_split_frame_rect: Option<egui::Rect> = None;
                #[cfg(any(test, feature = "test-support"))]
                let mut qa_split_close_rect: Option<egui::Rect> = None;
                #[cfg(any(test, feature = "test-support"))]
                let mut qa_split_clip_rect: Option<egui::Rect> = None;
                let mut opened_snap_from_menu = false;
                let has_ended = ended
                    .iter()
                    .enumerate()
                    .any(|(i, &is_ended)| is_ended && !pinned.get(i).copied().unwrap_or(false));
                let output = egui::ScrollArea::horizontal()
                    .id_salt("terminal-tab-scroll")
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .horizontal_scroll_offset(*offset)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.scope(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(GAP, 0.0);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                if has_split_tabs {
                                    ui.add_space(SPLIT_GROUP_PAD_Y);
                                }
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = GAP;
                                    if has_split_tabs {
                                        ui.allocate_exact_size(
                                            egui::vec2(SPLIT_GROUP_PAD_X, 36.0),
                                            Sense::hover(),
                                        );
                                    }
                                    for (index, (id, title)) in tabs.iter().enumerate() {
                                    ui.push_id(id, |ui| {
                                        let is_ended = ended.get(index).copied().unwrap_or(false);
                                        let is_pinned = pinned.get(index).copied().unwrap_or(false);
                                        let env = environments.get(index).filter(|e| !e.is_none());
                                        let is_in_split =
                                            active_split.is_some_and(|s| s.tab_ids.contains(id));
                                        let (response, close, pin_resp) = plaque_with_env(
                                            ui,
                                            title,
                                            index == selected,
                                            Icon::Close,
                                            &crate::tr_format!("msg.147a87cb48aaad0b", title = title),
                                            Some(widths[index]),
                                            active.get(index).copied().unwrap_or(false),
                                            is_ended,
                                            reconnected.get(index).copied().unwrap_or(false),
                                            is_pinned,
                                            true,
                                            env,
                                            is_in_split,
                                        );
                                        let full_tab_rect = egui::Rect::from_min_max(
                                            egui::pos2(
                                                pin_resp
                                                    .as_ref()
                                                    .map_or(response.rect.left(), |r| r.rect.left() - 4.0),
                                                response.rect.top(),
                                            ),
                                            egui::pos2(close.rect.right() + 4.0, response.rect.bottom()),
                                        );
                                        tab_rects.push(response.rect);
                                        if is_in_split {
                                            split_group_rect = Some(match split_group_rect {
                                                Some(r) => r.union(full_tab_rect),
                                                None => full_tab_rect,
                                            });
                                        }
                                    let can_split = supports_terminal_actions
                                        .get(index)
                                        .copied()
                                        .unwrap_or(true);
                                    if can_split
                                        && primary_pressed
                                        && pointer_pos.is_some_and(|p| response.rect.contains(p))
                                        && !close.hovered()
                                        && !pin_resp.as_ref().is_some_and(|r| r.hovered())
                                    {
                                        long_press = Some(TabLongPressState {
                                            tab_index: index,
                                            tab_id: *id,
                                            press_time: now,
                                            press_pos: pointer_pos
                                                .unwrap_or_else(|| response.rect.center()),
                                            tab_rect: response.rect,
                                        });
                                        if snap_popup.is_some_and(|sp| sp.tab_id != *id) {
                                            snap_popup = None;
                                        }
                                    }
                                    if let Some(mut lp) = long_press.filter(|lp| lp.tab_id == *id) {
                                        lp.tab_rect = response.rect;
                                        if !primary_down {
                                            long_press = None;
                                        } else if pointer_pos.is_some_and(|p| {
                                            p.distance(lp.press_pos) > TAB_LONG_PRESS_MOVE_TOLERANCE_PT
                                        }) {
                                            long_press = None;
                                            if (tabs.len() > 1 || active_split.is_some())
                                                && snap_popup.is_none()
                                            {
                                                dragging = Some(index);
                                            }
                                        } else {
                                            let elapsed = (now - lp.press_time).max(0.0);
                                            if elapsed >= TAB_LONG_PRESS_SECS {
                                                snap_popup = Some(SplitSnapPopupState {
                                                    tab_index: index,
                                                    tab_id: *id,
                                                    anchor_rect: response.rect,
                                                    released_after_open: false,
                                                });
                                                long_press = None;
                                                dragging = None;
                                            } else {
                                                long_press = Some(lp);
                                                ui.ctx().request_repaint_after(
                                                    std::time::Duration::from_millis(33),
                                                );
                                                if elapsed >= TAB_LONG_PRESS_PROGRESS_DELAY_SECS {
                                                    let frac = ((elapsed
                                                        - TAB_LONG_PRESS_PROGRESS_DELAY_SECS)
                                                        / (TAB_LONG_PRESS_SECS
                                                            - TAB_LONG_PRESS_PROGRESS_DELAY_SECS))
                                                        .clamp(0.0, 1.0)
                                                        as f32;
                                                    let bar = egui::Rect::from_min_max(
                                                        egui::pos2(
                                                            response.rect.left() + 4.0,
                                                            response.rect.bottom() - 3.5,
                                                        ),
                                                        egui::pos2(
                                                            response.rect.left()
                                                                + 4.0
                                                                + (response.rect.width() - 8.0)
                                                                    .max(0.0)
                                                                    * frac,
                                                            response.rect.bottom() - 1.5,
                                                        ),
                                                    );
                                                    ui.painter().rect_filled(
                                                        bar,
                                                        1.0,
                                                        ui.visuals().selection.stroke.color,
                                                    );
                                                }
                                            }
                                        }
                                    }
                                    let popup_owns_tab =
                                        snap_popup.is_some_and(|sp| sp.tab_id == *id);
                                    if (tabs.len() > 1 || (active_split.is_some() && can_split))
                                        && !popup_owns_tab
                                        && long_press.is_none()
                                        && response.drag_started_by(egui::PointerButton::Primary)
                                    {
                                        dragging = Some(index);
                                    }
                                    if response.double_clicked_by(egui::PointerButton::Primary) {
                                        action.double_clicked = Some(index);
                                    } else if response.clicked() && !popup_owns_tab {
                                        action.selected = Some(index);
                                    }
                                    if pin_resp.is_some_and(|r| r.clicked()) {
                                        action.toggle_pin = Some(index);
                                    }
                                    if !is_pinned && (close.clicked() || response.middle_clicked())
                                    {
                                        action.close = Some(index);
                                    }
                                    egui::Popup::context_menu(&response)
                                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                                        .show(|ui| {
                                        configure_singleline_menu(ui);
                                        let can_manage = supports_terminal_actions
                                            .get(index)
                                            .copied()
                                            .unwrap_or(true);
                                        if is_ended {
                                            if ui
                                                .button(crate::i18n::text("msg.36b4c0b07f08c596"))
                                                .clicked()
                                            {
                                                action.connect = Some(index);
                                                ui.close();
                                            }
                                        } else if ui
                                            .button(crate::i18n::text("msg.dd8dcdb10a840eae"))
                                            .clicked()
                                        {
                                            action.disconnect = Some(index);
                                            ui.close();
                                        }
                                        if ui
                                            .add_enabled(
                                                can_manage,
                                                egui::Button::new(crate::i18n::text(
                                                    "msg.00fea8a656bd30e2",
                                                )),
                                            )
                                            .clicked()
                                        {
                                            action.duplicate_tab = Some(index);
                                            ui.close();
                                        }
                                        if ui
                                            .button(crate::i18n::text("msg.97ad9275535df287"))
                                            .clicked()
                                        {
                                            action.detach = Some(index);
                                            ui.close();
                                        }
                                        let split_menu_key = if active_split.is_some() {
                                            "msg.87cd63ae8c6cbff5"
                                        } else {
                                            "msg.0007a8c523693779"
                                        };
                                        if ui
                                            .add_enabled(
                                                can_manage,
                                                egui::Button::new(crate::i18n::text(split_menu_key)),
                                            )
                                            .clicked()
                                        {
                                            snap_popup = Some(SplitSnapPopupState {
                                                tab_index: index,
                                                tab_id: *id,
                                                anchor_rect: response.rect,
                                                released_after_open: true,
                                            });
                                            long_press = None;
                                            dragging = None;
                                            opened_snap_from_menu = true;
                                            ui.close();
                                        }
                                        if active_split.is_some()
                                            && ui
                                                .add_enabled(
                                                    can_manage,
                                                    egui::Button::new(crate::i18n::text(
                                                        "msg.df9cc9068b5cd284",
                                                    )),
                                                )
                                                .clicked()
                                        {
                                            action.reset_split = true;
                                            snap_popup = None;
                                            ui.close();
                                        }
                                        ui.separator();
                                        let host_copy_ok = can_copy_host
                                            .get(index)
                                            .copied()
                                            .unwrap_or(false);
                                        let ssh_copy_ok = can_copy_ssh
                                            .get(index)
                                            .copied()
                                            .unwrap_or(false);
                                        if ui
                                            .add_enabled(
                                                host_copy_ok,
                                                egui::Button::new(crate::i18n::text(
                                                    "msg.c740fb7dd53b3b78",
                                                )),
                                            )
                                            .clicked()
                                        {
                                            action.copy_host = Some(index);
                                            ui.close();
                                        }
                                        if ui
                                            .add_enabled(
                                                ssh_copy_ok,
                                                egui::Button::new(crate::i18n::text(
                                                    "msg.f04b024eb9d46185",
                                                )),
                                            )
                                            .clicked()
                                        {
                                            action.copy_ssh_command = Some(index);
                                            ui.close();
                                        }
                                        ui.separator();
                                        let pin_key = if is_pinned {
                                            "msg.9fb423fbc9181142"
                                        } else {
                                            "msg.22d1d6cdd386d5ff"
                                        };
                                        if ui
                                            .add_enabled(
                                                can_manage,
                                                egui::Button::new(crate::i18n::text(pin_key)),
                                            )
                                            .clicked()
                                        {
                                            action.toggle_pin = Some(index);
                                            ui.close();
                                        }
                                        if ui
                                            .add_enabled(
                                                can_reopen_closed,
                                                egui::Button::new(crate::i18n::text(
                                                    "msg.4ea37f68f868f7df",
                                                ))
                                                .shortcut_text("Ctrl+Shift+T"),
                                            )
                                            .clicked()
                                        {
                                            action.reopen_closed = true;
                                            ui.close();
                                        }
                                        ui.separator();
                                        if ui
                                            .add_enabled(
                                                can_manage,
                                                egui::Button::new(crate::i18n::text(
                                                    "msg.194306e20807e8a7",
                                                )),
                                            )
                                            .clicked()
                                        {
                                            action.rename = Some(index);
                                            ui.close();
                                        }
                                        if ui
                                            .add_enabled(
                                                !is_pinned,
                                                egui::Button::new(crate::i18n::text(
                                                    "msg.adeace01fc3b5269",
                                                ))
                                                .shortcut_text("Ctrl+Shift+W"),
                                            )
                                            .clicked()
                                        {
                                            action.close = Some(index);
                                            ui.close();
                                        }
                                        if ui
                                            .add_enabled(
                                                tabs.len() > 1,
                                                egui::Button::new(crate::i18n::text(
                                                    "msg.a8fa5135f7f6eb95",
                                                )),
                                            )
                                            .clicked()
                                        {
                                            action.close_others = Some(index);
                                            ui.close();
                                        }
                                        if ui
                                            .add_enabled(
                                                index + 1 < tabs.len(),
                                                egui::Button::new(crate::i18n::text(
                                                    "msg.d97496166470b2d9",
                                                )),
                                            )
                                            .clicked()
                                        {
                                            action.close_right = Some(index);
                                            ui.close();
                                        }
                                        if has_ended
                                            && ui
                                                .button(crate::i18n::text("msg.fb029cfa6272f837"))
                                                .clicked()
                                        {
                                            action.close_ended = true;
                                            ui.close();
                                        }
                                    });
                                });
                                        if last_split_strip_idx == Some(index) {
                                            let (slot_rect, _) = ui.allocate_exact_size(
                                                egui::vec2(SPLIT_GROUP_CLOSE_SLOT_W, 36.0),
                                                Sense::hover(),
                                            );
                                            split_group_close_slot = Some(slot_rect);
                                            if let Some(group) = split_group_rect {
                                                split_group_rect = Some(group.union(slot_rect));
                                            }
                                        }
                                    }
                                    if has_split_tabs {
                                        ui.allocate_exact_size(
                                            egui::vec2(SPLIT_GROUP_PAD_X, 36.0),
                                            Sense::hover(),
                                        );
                                    }
                                });
                                if let Some(group_rect) = split_group_rect {
                                    let clip = ui.clip_rect();
                                    let frame_rect = egui::Rect::from_min_max(
                                        egui::pos2(
                                            group_rect.left() - 2.0,
                                            (group_rect.top() - 2.0).max(clip.top() + 0.5),
                                        ),
                                        egui::pos2(
                                            group_rect.right() + 2.0,
                                            (group_rect.bottom() + 2.0).min(clip.bottom() - 0.5),
                                        ),
                                    );
                                    ui.painter().rect(
                                        frame_rect,
                                        6.5,
                                        egui::Color32::TRANSPARENT,
                                        Stroke::new(2.0_f32, SPLIT_GROUP_FRAME_COLOR),
                                        egui::StrokeKind::Inside,
                                    );
                                    let close_size = 24.0_f32;
                                    let close_right = split_group_close_slot
                                        .map_or(frame_rect.right() - 2.0, |slot| slot.right());
                                    let split_close_rect = egui::Rect::from_min_size(
                                        egui::pos2(close_right - close_size, frame_rect.top() + 2.0),
                                        egui::Vec2::splat(close_size),
                                    );
                                    let mut split_close_resp = ui.interact(
                                        split_close_rect,
                                        ui.scope_id().with("split-group-close"),
                                        Sense::click(),
                                    );
                                    let inside_close = clamp_response_to_rect(
                                        ui,
                                        split_close_rect,
                                        &mut split_close_resp,
                                    );
                                    let close_hovered = split_close_resp.hovered() && inside_close;
                                    let reset_tip = crate::i18n::text("msg.df9cc9068b5cd284");
                                    let auto_id = crate::ui_automation::register_node(
                                        ui.ctx(),
                                        None,
                                        Some("split.reset"),
                                        crate::ui_automation::UiRole::Button,
                                        reset_tip,
                                        &split_close_resp,
                                        false,
                                        None,
                                        crate::ui_automation::UiNodeSecurityClass::Public,
                                    );
                                    if !auto_id.is_empty()
                                        && crate::ui_automation::take_invoke_for(
                                            ui.ctx(),
                                            &auto_id,
                                            crate::ui_automation::UiNodeSecurityClass::Public,
                                            true,
                                        )
                                    {
                                        split_close_resp
                                            .flags
                                            .insert(egui::response::Flags::FAKE_PRIMARY_CLICKED);
                                    }
                                    split_close_resp.widget_info(|| {
                                        egui::WidgetInfo::labeled(
                                            egui::Role::Button,
                                            true,
                                            reset_tip,
                                        )
                                    });
                                    let (badge_fill, badge_border, icon_color) = if close_hovered {
                                        (
                                            egui::Color32::from_rgb(48, 134, 72),
                                            egui::Color32::from_rgb(160, 224, 178),
                                            egui::Color32::WHITE,
                                        )
                                    } else {
                                        (
                                            egui::Color32::from_rgb(20, 52, 30),
                                            SPLIT_GROUP_FRAME_COLOR,
                                            egui::Color32::from_rgb(185, 228, 196),
                                        )
                                    };
                                    ui.painter().rect(
                                        split_close_rect,
                                        4.0,
                                        badge_fill,
                                        Stroke::new(1.0_f32, badge_border),
                                        egui::StrokeKind::Inside,
                                    );
                                    paint_button_focus_ring_if_focused(
                                        ui,
                                        split_close_rect,
                                        4.0,
                                        split_close_resp.has_focus(),
                                    );
                                    paint_icon(
                                        ui,
                                        split_close_rect.shrink(6.0),
                                        Icon::Close,
                                        Stroke::new(1.5_f32, icon_color),
                                    );
                                    if close_hovered {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                        split_close_resp =
                                            split_close_resp.on_hover_text(reset_tip);
                                    }
                                    if split_close_resp.clicked() {
                                        action.reset_split = true;
                                        snap_popup = None;
                                    }
                                    #[cfg(any(test, feature = "test-support"))]
                                    {
                                        qa_split_frame_rect = Some(frame_rect);
                                        qa_split_close_rect = Some(split_close_rect);
                                        qa_split_clip_rect = Some(clip);
                                    }
                                }
                                if has_split_tabs {
                                    ui.add_space(SPLIT_GROUP_PAD_Y);
                                }
                            });
                        });
                    });
                #[cfg(any(test, feature = "test-support"))]
                ui.ctx().data_mut(|data| {
                    data.insert_temp(
                        egui::Id::unique("qa-split-group-frame-rect"),
                        qa_split_frame_rect,
                    );
                    data.insert_temp(
                        egui::Id::unique("qa-split-group-close-rect"),
                        qa_split_close_rect,
                    );
                    data.insert_temp(
                        egui::Id::unique("qa-split-group-clip-rect"),
                        qa_split_clip_rect,
                    );
                });
                *offset = output.state.clamped_offset().x;
                if let Some(from_idx) = dragging {
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        dragging = None;
                    } else if let Some(pointer_pos) =
                        ui.input(|i| i.pointer.latest_pos().or(i.pointer.interact_pos()))
                    {
                        let can_drop_in_split = active_split.is_some()
                            && supports_terminal_actions
                                .get(from_idx)
                                .copied()
                                .unwrap_or(true);
                        let sector_rects = if can_drop_in_split {
                            active_split_sector_rects(ui.ctx())
                        } else {
                            Vec::new()
                        };
                        let hovered_split_slot = sector_rects
                            .iter()
                            .position(|r| r.contains(pointer_pos));
                        if let (Some(active), Some(target_slot)) =
                            (active_split, hovered_split_slot)
                        {
                            let target_rect = sector_rects[target_slot];
                            let fg = ui.ctx().layer_painter(egui::LayerId::new(
                                egui::Order::Foreground,
                                ui.scope_id().with("split-drag-drop-overlay"),
                            ));
                            fg.rect(
                                target_rect.shrink(2.0),
                                5.0,
                                SPLIT_TAB_BORDER_COLOR.gamma_multiply(0.20),
                                Stroke::new(2.5_f32, SPLIT_TAB_BORDER_COLOR),
                                egui::StrokeKind::Inside,
                            );
                            if let Some((_, drag_title)) = tabs.get(from_idx) {
                                let pill_font = egui::TextStyle::Button.resolve(ui.style());
                                let galley = ui.fonts_mut(|f| {
                                    f.layout_no_wrap(
                                        drag_title.clone(),
                                        pill_font,
                                        ui.visuals().strong_text_color(),
                                    )
                                });
                                let pill_size = galley.size() + egui::vec2(16.0, 10.0);
                                let screen = ui.ctx().content_rect();
                                let pill_pos = egui::pos2(
                                    (pointer_pos.x + 12.0).clamp(
                                        screen.left() + 4.0,
                                        (screen.right() - pill_size.x - 4.0)
                                            .max(screen.left() + 4.0),
                                    ),
                                    (pointer_pos.y + 12.0).clamp(
                                        screen.top() + 4.0,
                                        (screen.bottom() - pill_size.y - 4.0)
                                            .max(screen.top() + 4.0),
                                    ),
                                );
                                let pill_rect = egui::Rect::from_min_size(pill_pos, pill_size);
                                fg.rect(
                                    pill_rect,
                                    5.0,
                                    egui::Color32::from_rgba_unmultiplied(18, 22, 28, 235),
                                    Stroke::new(1.5_f32, SPLIT_TAB_BORDER_COLOR),
                                    egui::StrokeKind::Inside,
                                );
                                fg.galley(
                                    pill_rect.min + egui::vec2(8.0, 5.0),
                                    galley,
                                    ui.visuals().strong_text_color(),
                                );
                            }
                            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                            if !ui.input(|i| i.pointer.primary_down()) {
                                action.split_snap = Some(SplitSnapSelection {
                                    tab_index: from_idx,
                                    layout: active.layout,
                                    ratio: active.ratio,
                                    slot: target_slot,
                                });
                                dragging = None;
                            }
                        } else if !tab_rects.is_empty() && tabs.len() > 1 {
                            let insert_slot = tab_rects
                                .iter()
                                .enumerate()
                                .find(|(_, r)| pointer_pos.x < r.center().x)
                                .map(|(i, _)| i)
                                .unwrap_or(tab_rects.len());
                            let marker_x = if insert_slot < tab_rects.len() {
                                tab_rects[insert_slot].left()
                            } else {
                                tab_rects[tab_rects.len() - 1].right()
                            };
                            let top = tab_rects[0].top() + 2.0;
                            let bottom = tab_rects[0].bottom() - 2.0;
                            ui.painter().line_segment(
                                [egui::pos2(marker_x, top), egui::pos2(marker_x, bottom)],
                                Stroke::new(2.5_f32, ui.visuals().selection.stroke.color),
                            );
                            if !ui.input(|i| i.pointer.primary_down()) {
                                let target = if insert_slot > from_idx {
                                    insert_slot.saturating_sub(1)
                                } else {
                                    insert_slot
                                }
                                .min(tabs.len() - 1);
                                if target != from_idx {
                                    action.reorder = Some((from_idx, target));
                                }
                                dragging = None;
                            }
                        } else if !ui.input(|i| i.pointer.primary_down()) {
                            dragging = None;
                        }
                    } else if !ui.input(|i| i.pointer.primary_down()) {
                        dragging = None;
                    }
                }
                ui.ctx()
                    .data_mut(|data| data.insert_temp(drag_key, dragging));
                #[cfg(any(test, feature = "test-support"))]
                if let Some(first) = tab_rects.first().copied() {
                    ui.ctx()
                        .data_mut(|data| data.insert_temp(egui::Id::unique("qa-first-tab-rect"), first));
                }
                if let Some(mut popup) = snap_popup {
                    if let Some(rect) = tab_rects.get(popup.tab_index).copied() {
                        popup.anchor_rect = rect;
                    }
                    let mut close_popup = ui.input(|i| i.key_pressed(egui::Key::Escape));
                    let primary_released = ui.input(|i| i.pointer.primary_released());
                    let any_pressed = ui.input(|i| i.pointer.any_pressed());
                    let accent = ui.visuals().selection.stroke.color;
                    let screen = ui.ctx().content_rect();
                    let popup_pos = egui::pos2(
                        popup.anchor_rect.left().clamp(screen.left() + 6.0, (screen.right() - 240.0).max(screen.left() + 6.0)),
                        (popup.anchor_rect.bottom() + 4.0).clamp(screen.top() + 6.0, (screen.bottom() - 160.0).max(screen.top() + 6.0)),
                    );
                    #[cfg(any(test, feature = "test-support"))]
                    let mut qa_sector_rects: Vec<(SplitLayout, f32, usize, egui::Rect)> = Vec::new();
                    let area_resp = egui::Area::new(snap_popup_key.with("area"))
                        .order(egui::Order::Foreground)
                        .fixed_pos(popup_pos)
                        .constrain_to(screen.shrink(6.0))
                        .show(ui.ctx(), |ui| {
                            menu_popup_frame(ui.style()).show(ui, |ui| {
                                ui.set_min_width(220.0);
                                if let Some(active_preview) = active_split {
                                    ui.strong(crate::i18n::text("msg.87cd63ae8c6cbff5"));
                                    ui.add_space(6.0);
                                    let card_size = egui::vec2(224.0, 132.0);
                                    let (card_rect, _) =
                                        ui.allocate_exact_size(card_size, Sense::hover());
                                    ui.painter().rect(
                                        card_rect,
                                        6.0,
                                        egui::Color32::from_rgb(24, 28, 34),
                                        Stroke::new(1.0_f32, egui::Color32::from_rgb(60, 68, 78)),
                                        egui::StrokeKind::Inside,
                                    );
                                    let sectors = split_layout_preview_rects(
                                        card_rect.shrink(6.0),
                                        active_preview.layout,
                                        active_preview.ratio,
                                        active_preview.secondary_ratio,
                                        5.0,
                                    );
                                    let small_font = egui::TextStyle::Small.resolve(ui.style());
                                    for (slot, sector_rect) in sectors.into_iter().enumerate() {
                                        #[cfg(any(test, feature = "test-support"))]
                                        qa_sector_rects.push((
                                            active_preview.layout,
                                            active_preview.ratio,
                                            slot,
                                            sector_rect,
                                        ));
                                        let mut resp = ui.interact(
                                            sector_rect,
                                            ui.scope_id().with(("split-snap-active-slot", slot)),
                                            Sense::click(),
                                        );
                                        let hovered = resp.hovered()
                                            || pointer_pos.is_some_and(|p| sector_rect.contains(p));
                                        let occupant = active_preview
                                            .slot_titles
                                            .get(slot)
                                            .and_then(|t| t.as_deref());
                                        let (fill, stroke) = if hovered {
                                            (
                                                accent.gamma_multiply(0.45),
                                                Stroke::new(2.0_f32, accent),
                                            )
                                        } else if occupant.is_some() {
                                            (
                                                egui::Color32::from_rgb(50, 60, 72),
                                                Stroke::new(1.2_f32, egui::Color32::from_rgb(96, 112, 128)),
                                            )
                                        } else {
                                            (
                                                egui::Color32::from_rgb(38, 44, 52),
                                                Stroke::new(1.0_f32, egui::Color32::from_rgb(76, 86, 98)),
                                            )
                                        };
                                        ui.painter().rect(
                                            sector_rect,
                                            4.0,
                                            fill,
                                            stroke,
                                            egui::StrokeKind::Inside,
                                        );
                                        let label_text = occupant.map(str::to_owned).unwrap_or_else(
                                            || crate::tr_format!("msg.353b5d239cf6637f", number = slot + 1),
                                        );
                                        let sector_id = format!(
                                            "tab_split.active.{}.slot.{}",
                                            split_layout_automation_key(active_preview.layout),
                                            slot
                                        );
                                        let auto_id = crate::ui_automation::register_node(
                                            ui.ctx(),
                                            Some(&sector_id),
                                            Some("tab_split.sector"),
                                            crate::ui_automation::UiRole::SplitSector,
                                            &label_text,
                                            &resp,
                                            occupant.is_some(),
                                            Some(split_layout_automation_key(active_preview.layout)),
                                            crate::ui_automation::UiNodeSecurityClass::Public,
                                        );
                                        if !auto_id.is_empty()
                                            && crate::ui_automation::take_invoke_for(
                                                ui.ctx(),
                                                &auto_id,
                                                crate::ui_automation::UiNodeSecurityClass::Public,
                                                true,
                                            )
                                        {
                                            resp.flags.insert(
                                                egui::response::Flags::FAKE_PRIMARY_CLICKED,
                                            );
                                        }
                                        resp.widget_info(|| {
                                            egui::WidgetInfo::selected(
                                                egui::Role::Button,
                                                true,
                                                occupant.is_some(),
                                                &label_text,
                                            )
                                        });
                                        let label_color = if hovered {
                                            ui.visuals().strong_text_color()
                                        } else if occupant.is_some() {
                                            ui.visuals().text_color()
                                        } else {
                                            ui.visuals().weak_text_color()
                                        };
                                        let inner = sector_rect.shrink(4.0);
                                        let mut job = egui::text::LayoutJob::simple_singleline(
                                            label_text,
                                            small_font.clone(),
                                            label_color,
                                        );
                                        job.wrap = egui::text::TextWrapping {
                                            max_width: inner.width().max(8.0),
                                            max_rows: 1,
                                            break_anywhere: true,
                                            overflow_character: Some('…'),
                                        };
                                        let galley = ui.fonts_mut(|f| f.layout_job(job));
                                        let text_pos = egui::pos2(
                                            inner.center().x - galley.size().x * 0.5,
                                            inner.center().y - galley.size().y * 0.5,
                                        );
                                        ui.painter_at(inner).galley(text_pos, galley, label_color);
                                        if hovered {
                                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        if resp.clicked()
                                            || (!popup.released_after_open
                                                && primary_released
                                                && hovered)
                                        {
                                            action.split_snap = Some(SplitSnapSelection {
                                                tab_index: popup.tab_index,
                                                layout: active_preview.layout,
                                                ratio: active_preview.ratio,
                                                slot,
                                            });
                                            close_popup = true;
                                        }
                                    }
                                } else {
                                    ui.strong(crate::i18n::text("msg.0007a8c523693779"));
                                    ui.small(
                                        egui::RichText::new(crate::i18n::text("msg.d7a0de1c5e4a5e93"))
                                            .color(ui.visuals().weak_text_color()),
                                    );
                                    ui.add_space(6.0);
                                    let card_size = egui::vec2(84.0, 52.0);
                                    for row in 0..2 {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                                            for col in 0..3 {
                                                let preset_idx = row * 3 + col;
                                                let (layout, ratio) = SPLIT_SNAP_PRESETS[preset_idx];
                                                let (card_rect, _) = ui.allocate_exact_size(
                                                    card_size,
                                                    Sense::hover(),
                                                );
                                                ui.painter().rect(
                                                    card_rect,
                                                    6.0,
                                                    egui::Color32::from_rgb(24, 28, 34),
                                                    Stroke::new(
                                                        1.0_f32,
                                                        egui::Color32::from_rgb(56, 64, 74),
                                                    ),
                                                    egui::StrokeKind::Inside,
                                                );
                                                let sectors = split_layout_preview_rects(
                                                    card_rect.shrink(4.0),
                                                    layout,
                                                    ratio,
                                                    SPLIT_RATIO_DEFAULT,
                                                    3.0,
                                                );
                                                for (slot, sector_rect) in
                                                    sectors.into_iter().enumerate()
                                                {
                                                    #[cfg(any(test, feature = "test-support"))]
                                                    qa_sector_rects
                                                        .push((layout, ratio, slot, sector_rect));
                                                    let mut resp = ui.interact(
                                                        sector_rect,
                                                        ui.scope_id().with((
                                                            "split-snap-preset",
                                                            preset_idx,
                                                            slot,
                                                        )),
                                                        Sense::click(),
                                                    );
                                                    let sector_label = crate::tr_format!(
                                                        "msg.353b5d239cf6637f",
                                                        number = slot + 1
                                                    );
                                                    let sector_id = format!(
                                                        "tab_split.preset.{}.{}.slot.{}",
                                                        preset_idx,
                                                        split_layout_automation_key(layout),
                                                        slot
                                                    );
                                                    let auto_id = crate::ui_automation::register_node(
                                                        ui.ctx(),
                                                        Some(&sector_id),
                                                        Some("tab_split.sector"),
                                                        crate::ui_automation::UiRole::SplitSector,
                                                        &sector_label,
                                                        &resp,
                                                        false,
                                                        Some(split_layout_automation_key(layout)),
                                                        crate::ui_automation::UiNodeSecurityClass::Public,
                                                    );
                                                    if !auto_id.is_empty()
                                                        && crate::ui_automation::take_invoke_for(
                                                            ui.ctx(),
                                                            &auto_id,
                                                            crate::ui_automation::UiNodeSecurityClass::Public,
                                                            true,
                                                        )
                                                    {
                                                        resp.flags.insert(
                                                            egui::response::Flags::FAKE_PRIMARY_CLICKED,
                                                        );
                                                    }
                                                    resp.widget_info(|| {
                                                        egui::WidgetInfo::labeled(
                                                            egui::Role::Button,
                                                            true,
                                                            &sector_label,
                                                        )
                                                    });
                                                    let hovered = resp.hovered()
                                                        || pointer_pos.is_some_and(|p| {
                                                            sector_rect.contains(p)
                                                        });
                                                    let (fill, stroke) = if hovered {
                                                        (
                                                            accent.gamma_multiply(0.45),
                                                            Stroke::new(1.8_f32, accent),
                                                        )
                                                    } else {
                                                        (
                                                            egui::Color32::from_rgb(44, 51, 60),
                                                            Stroke::new(
                                                                1.0_f32,
                                                                egui::Color32::from_rgb(
                                                                    78, 88, 100,
                                                                ),
                                                            ),
                                                        )
                                                    };
                                                    ui.painter().rect(
                                                        sector_rect,
                                                        3.0,
                                                        fill,
                                                        stroke,
                                                        egui::StrokeKind::Inside,
                                                    );
                                                    if hovered {
                                                        ui.ctx().set_cursor_icon(
                                                            egui::CursorIcon::PointingHand,
                                                        );
                                                    }
                                                    if resp.clicked()
                                                        || (!popup.released_after_open
                                                            && primary_released
                                                            && hovered)
                                                    {
                                                        action.split_snap =
                                                            Some(SplitSnapSelection {
                                                                tab_index: popup.tab_index,
                                                                layout,
                                                                ratio,
                                                                slot,
                                                            });
                                                        close_popup = true;
                                                    }
                                                }
                                            }
                                        });
                                        if row == 0 {
                                            ui.add_space(6.0);
                                        }
                                    }
                                }
                            });
                        });
                    let popup_rect = area_resp.response.rect;
                    #[cfg(any(test, feature = "test-support"))]
                    ui.ctx().data_mut(|data| {
                        data.insert_temp(egui::Id::unique("qa-split-snap-popup-rect"), popup_rect);
                        data.insert_temp(
                            egui::Id::unique("qa-split-snap-sector-rects"),
                            qa_sector_rects,
                        );
                    });
                    if !popup.released_after_open {
                        if !primary_down {
                            popup.released_after_open = true;
                        }
                    } else if !opened_snap_from_menu
                        && any_pressed
                        && pointer_pos.is_some_and(|p| !popup_rect.contains(p))
                    {
                        close_popup = true;
                    }
                    snap_popup = (!close_popup).then_some(popup);
                }
                ui.ctx()
                    .data_mut(|data| data.insert_temp(long_press_key, long_press));
                ui.ctx()
                    .data_mut(|data| data.insert_temp(snap_popup_key, snap_popup));
            },
        );
        if overflow {
            if *offset < max_offset - 1.0 {
                if icon_button(
                    ui,
                    Icon::ChevronRight,
                    crate::i18n::text("msg.2a5f87bdb0ee0487"),
                    false,
                    true,
                )
                .clicked()
                {
                    *offset = (*offset + width * 0.7).min(max_offset);
                }
            } else {
                ui.allocate_space(egui::vec2(CONTROL, strip_h));
            }
        }
        if duplicate {
            action.duplicate = icon_button(
                ui,
                Icon::Plus,
                crate::i18n::text("msg.5f3ac69f1d595651"),
                false,
                true,
            )
            .clicked();
        }
    });
    action
}

#[allow(dead_code)]
pub fn connection_card(ui: &mut Ui, title: &str) -> (Response, Response) {
    let (response, close, _) = plaque(
        ui,
        title,
        false,
        Icon::Edit,
        crate::i18n::text("msg.4bc581e8d7c99bc8"),
        Some(ui.available_width()),
        false,
        false,
        false,
        false,
        false,
    );
    (response, close)
}

pub fn primary_button(ui: &Ui, label: &str) -> egui::Button<'static> {
    let accent = ui.visuals().selection.stroke.color;
    egui::Button::new(
        egui::RichText::new(label.to_owned()).color(egui::Color32::from_rgb(12, 20, 12)),
    )
    .fill(accent)
    .stroke(Stroke::new(1.0_f32, BUTTON_BORDER))
}

pub fn primary_action(ui: &mut Ui, label: &str) -> Response {
    let button = primary_button(ui, label);
    let response = ui.add(button);
    paint_button_focus_ring_if_focused(ui, response.rect, 4.0, ui.is_enabled() && response.has_focus());
    response
}

pub fn primary_enabled(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    let effective = enabled && ui.is_enabled();
    let button = primary_button(ui, label);
    let mut response = ui.add_enabled(
        effective,
        if effective {
            button
        } else {
            button.sense(Sense::hover())
        },
    );
    paint_button_focus_ring_if_focused(ui, response.rect, 4.0, effective && response.has_focus());
    let auto_id = crate::ui_automation::register_node(
        ui.ctx(),
        None,
        None,
        crate::ui_automation::UiRole::Button,
        label,
        &response,
        false,
        None,
        crate::ui_automation::UiNodeSecurityClass::Public,
    );
    let invoked = !auto_id.is_empty()
        && crate::ui_automation::take_invoke_for(
            ui.ctx(),
            &auto_id,
            crate::ui_automation::UiNodeSecurityClass::Public,
            effective,
        );
    if invoked && effective {
        response
            .flags
            .insert(egui::response::Flags::FAKE_PRIMARY_CLICKED);
    }
    if !effective || invoked {
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, effective, label)
        });
    }
    response
}

pub fn destructive_button(label: impl Into<egui::WidgetText>) -> egui::Button<'static> {
    let wt: egui::WidgetText = label.into();
    egui::Button::new(egui::RichText::new(wt.text().to_owned()).color(DESTRUCTIVE_TEXT))
        .fill(DESTRUCTIVE_FILL)
        .stroke(Stroke::new(1.0_f32, DESTRUCTIVE_BORDER))
}

pub fn destructive_enabled(
    ui: &mut egui::Ui,
    enabled: bool,
    label: impl Into<egui::WidgetText>,
) -> egui::Response {
    let effective = enabled && ui.is_enabled();
    let wt: egui::WidgetText = label.into();
    let label_text = wt.text().to_owned();
    let button = destructive_button(wt);
    let mut response = ui.add_enabled(
        effective,
        if effective {
            button
        } else {
            button.sense(Sense::hover())
        },
    );
    paint_button_focus_ring_if_focused(ui, response.rect, 4.0, effective && response.has_focus());
    let auto_id = crate::ui_automation::register_node(
        ui.ctx(),
        None,
        None,
        crate::ui_automation::UiRole::Button,
        &label_text,
        &response,
        false,
        None,
        crate::ui_automation::UiNodeSecurityClass::Public,
    );
    let invoked = !auto_id.is_empty()
        && crate::ui_automation::take_invoke_for(
            ui.ctx(),
            &auto_id,
            crate::ui_automation::UiNodeSecurityClass::Public,
            effective,
        );
    if invoked && effective {
        response
            .flags
            .insert(egui::response::Flags::FAKE_PRIMARY_CLICKED);
    }
    if !effective || invoked {
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, effective, &label_text)
        });
    }
    response
}

pub fn modal_enter_pressed(ui: &egui::Ui) -> bool {
    if egui::Popup::is_any_open(ui.ctx()) {
        return false;
    }
    if let Some(focused) = ui.memory(|memory| memory.focused()) {
        let is_text_edit = egui::TextEdit::load_state(ui.ctx(), focused).is_some();
        if !is_text_edit {
            return false;
        }
        let is_multiline = ui.ctx().data(|data| {
            data.get_temp::<bool>(egui::Id::unique(("multiline-text-edit", focused)))
                .unwrap_or(false)
        });
        if is_multiline {
            return false;
        }
    }
    ui.input(|input| {
        input.events.iter().any(|event| {
            matches!(
                event,
                egui::Event::Key {
                    key: egui::Key::Enter,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } if modifiers.is_none()
            )
        })
    })
}

pub fn confirm_save(ctx: &egui::Context, id: egui::Id, requested: bool) -> bool {
    let key = id.with("save-confirmation-pending");
    if requested {
        ctx.data_mut(|d| d.insert_temp(key, true));
    }
    if !ctx.data(|d| d.get_temp::<bool>(key).unwrap_or(false)) {
        return false;
    }
    let mut open = true;
    let mut accepted = false;
    let mut cancelled = false;
    crate::ui_dialogs::Window::new("msg.f961ceb26b51f0c7")
        .id(key)
        .open(&mut open)
        .modal(true)
        .resizable(false)
        .show(ctx, |ui| {
            ui.label(crate::i18n::text("msg.a7cee260fe3249f8"));
            dialog_actions(ui, |ui| {
                cancelled = ui
                    .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                    .clicked();
                let accept = primary_action(ui, crate::i18n::text("msg.727bd1986c9db3fd"));
                accepted = accept.clicked();
                #[cfg(any(test, feature = "test-support"))]
                ui.ctx()
                    .data_mut(|d| d.insert_temp(id.with("qa-save-confirm-accept"), accept.rect));
            });
            cancelled |= ui.input(|i| i.key_pressed(egui::Key::Escape));
            if !requested && !cancelled && modal_enter_pressed(ui) {
                accepted = true;
            }
        });
    if accepted || cancelled || !open {
        ctx.data_mut(|d| d.remove::<bool>(key));
    }
    accepted
}

pub fn save_button(ui: &mut Ui, label: &str, enabled: bool) -> bool {
    profile_save_button(ui, true, label, enabled)
}

pub fn profile_save_button(ui: &mut Ui, existing: bool, label: &str, enabled: bool) -> bool {
    profile_save_button_with_hover(ui, existing, label, enabled, None)
}

pub fn profile_save_button_with_hover(
    ui: &mut Ui,
    existing: bool,
    label: &str,
    enabled: bool,
    disabled_hover: Option<&str>,
) -> bool {
    let mut response = primary_enabled(ui, label, enabled);
    if let Some(hover) = disabled_hover {
        response = response.on_disabled_hover_text(hover);
    }
    #[cfg(any(test, feature = "test-support"))]
    ui.ctx().data_mut(|data| {
        let key = egui::Id::unique("qa-save-button-rects");
        let mut rects = data
            .get_temp::<Vec<(egui::Id, egui::Rect, bool, egui::Rect)>>(key)
            .unwrap_or_default();
        rects.retain(|(id, ..)| id != &response.id);
        rects.push((response.id, response.rect, enabled, ui.clip_rect()));
        data.insert_temp(key, rects);
    });
    if existing {
        confirm_save(ui.ctx(), response.id, response.clicked())
    } else {
        response.clicked()
    }
}

fn action_wrap(ui: &Ui) -> bool {
    if ui.available_width() + 40. < ui.ctx().content_rect().width() {
        return true;
    }
    let viewport_id = ui.ctx().viewport_id();
    let maximum = ui.ctx().data(|data| {
        data.get_temp::<f32>(egui::Id::unique((
            "dialog-max-inner-width",
            viewport_id,
        )))
    });
    maximum.is_none_or(|maximum| ui.ctx().content_rect().width() >= maximum - 2.)
}

fn remember_action_width(ui: &Ui, rect: egui::Rect) {
    let screen = ui.ctx().content_rect();
    let overflow = screen.left() + 12. - rect.left();
    if overflow <= 1. {
        return;
    }
    let width = screen.width() + overflow;
    let key = egui::Id::unique(("dialog-action-width", ui.ctx().viewport_id()));
    ui.ctx().data_mut(|data| {
        let previous = data.get_temp::<f32>(key).unwrap_or(0.);
        data.insert_temp(key, previous.max(width));
    });
}

fn run_rtl_focus_ordered<R>(
    row_ui: &mut Ui,
    focus_key: egui::Id,
    base_salt: u64,
    contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    let order_key = focus_key.with("rtl-focus-order");
    let ordered = row_ui
        .ctx()
        .data(|data| data.get_temp::<Vec<egui::Id>>(order_key))
        .unwrap_or_default();
    let tab_pressed = row_ui.input(|input| input.key_pressed(egui::Key::Tab));
    let shift = row_ui.input(|input| input.modifiers.shift);
    let mut exit_guard: Option<egui::Id> = None;
    if ordered.len() >= 2 {
        let focused = row_ui.ctx().memory(|memory| memory.focused());
        let layer_id = row_ui.layer_id();
        if let Some(pos) = focused.and_then(|id| ordered.iter().position(|item| *item == id)) {
            if tab_pressed && !shift {
                let cur = ordered[pos];
                if pos + 1 < ordered.len() {
                    let next = ordered[pos + 1];
                    row_ui.ctx().memory_mut(|memory| {
                        memory.interested_in_focus(cur, layer_id);
                        memory.interested_in_focus(next, layer_id);
                    });
                } else {
                    let sentinel = focus_key.with("rtl-focus-exit");
                    row_ui.ctx().memory_mut(|memory| {
                        memory.interested_in_focus(cur, layer_id);
                        memory.interested_in_focus(sentinel, layer_id);
                    });
                    exit_guard = Some(sentinel);
                }
            } else if tab_pressed && shift {
                let cur = ordered[pos];
                if pos > 0 {
                    let prev = ordered[pos - 1];
                    row_ui.ctx().memory_mut(|memory| {
                        memory.interested_in_focus(prev, layer_id);
                        memory.interested_in_focus(cur, layer_id);
                    });
                } else {
                    row_ui.ctx().memory_mut(|memory| {
                        memory.interested_in_focus(cur, layer_id);
                    });
                }
                row_ui.ctx().request_repaint();
            }
        } else if tab_pressed && !shift {
            row_ui.ctx().memory_mut(|memory| {
                memory.interested_in_focus(ordered[0], layer_id);
            });
        }
    }
    let inner = contents(row_ui);
    if let Some(sentinel) = exit_guard {
        row_ui
            .ctx()
            .memory_mut(|memory| memory.surrender_focus(sentinel));
    } else if !tab_pressed {
        if let Some(&last) = ordered.last() {
            let layer_id = row_ui.layer_id();
            row_ui
                .ctx()
                .memory_mut(|memory| memory.interested_in_focus(last, layer_id));
        }
    }
    let end_id = row_ui.next_auto_id();
    let mut items: Vec<(i32, i32, egui::Id)> = Vec::new();
    for k in 0..32u64 {
        let candidate = egui::Id::unique(base_salt.wrapping_add(k));
        if candidate == end_id {
            break;
        }
        if let Some(resp) = row_ui.ctx().read_response(candidate) {
            if resp.enabled() && resp.sense.is_focusable() {
                items.push((
                    resp.rect.top().round() as i32,
                    resp.rect.left().round() as i32,
                    candidate,
                ));
            }
        }
    }
    items.sort_by_key(|&(top, left, _)| (top, left));
    let next_order: Vec<egui::Id> = items.into_iter().map(|(_, _, id)| id).collect();
    row_ui
        .ctx()
        .data_mut(|data| data.insert_temp(order_key, next_order));
    inner
}

pub fn right_actions<R>(
    ui: &mut Ui,
    contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    let wrap = action_wrap(ui);
    ui.horizontal_wrapped(|ui| {
        let row = ui.with_layout(
            egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(wrap),
            |ui| {
                let base_salt = ui.unique_id().value().wrapping_add(1);
                run_rtl_focus_ordered(ui, ui.unique_id(), base_salt, contents)
            },
        );
        remember_action_width(ui, row.response.rect);
        row.inner
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SnapshotRecoveryAction {
    pub reset: bool,
    pub reload: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapshotRecoveryReason {
    Corrupted,
    Conflict,
}

impl SnapshotRecoveryReason {
    pub fn summary(self) -> &'static str {
        match self {
            Self::Corrupted => crate::i18n::text("msg.4b6c4935bcf838e3"),
            Self::Conflict => crate::i18n::text("msg.8a2dfbdc009a5862"),
        }
    }
}

pub fn scrub_snapshot_recovery_details(raw: &str) -> String {
    const MAX_CHARS: usize = 600;
    let redacted = crate::ai_security::redact_text(raw);
    let trimmed = redacted.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut chars = trimmed.chars();
    let prefix: String = chars.by_ref().take(MAX_CHARS).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

pub fn snapshot_recovery_actions_with_label(
    ui: &mut Ui,
    reload_label: &str,
) -> SnapshotRecoveryAction {
    let mut action = SnapshotRecoveryAction::default();
    ui.add(
        egui::Label::new(
            egui::RichText::new(crate::i18n::text("msg.ad9a55c3de21fc4d"))
                .small()
                .color(ui.visuals().weak_text_color()),
        )
        .wrap(),
    );
    ui.add_space(4.0);
    right_actions(ui, |ui| {
        let read = ui.add(egui::Button::new(reload_label).wrap());
        let create = ui.add(egui::Button::new(crate::i18n::text("msg.c786a1c5bcc46eba")).wrap());
        action.reload = read.clicked();
        action.reset = create.clicked();
        #[cfg(any(test, feature = "test-support"))]
        ui.ctx().data_mut(|d| {
            d.insert_temp(
                egui::Id::unique("audit-recovery-rects"),
                vec![create.rect, read.rect],
            )
        });
        #[cfg(any(test, feature = "test-support"))]
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::unique("audit-recovery-clip"), ui.clip_rect()));
    });
    action
}

pub fn snapshot_recovery_actions(ui: &mut Ui) -> (bool, bool) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(crate::i18n::text("msg.2c616a67aa0a31f5"))
                .small()
                .color(ui.visuals().weak_text_color()),
        )
        .wrap(),
    );
    let action = snapshot_recovery_actions_with_label(ui, crate::i18n::text("msg.50844b9d67d5aa3c"));
    (action.reset, action.reload)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableSortDirection {
    Ascending,
    Descending,
}

#[derive(Clone, Copy, Debug)]
pub struct TableColumnSpec<'a> {
    pub id: &'a str,
    pub label: &'a str,
    pub sortable: bool,
    pub numeric: bool,
    pub min_width: f32,
    pub default_proportion: f32,
    pub visible: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableHeaderOutcome {
    pub toggle_sort: Option<usize>,
    pub resized: bool,
    pub auto_fit_column: Option<usize>,
    pub reset_widths: bool,
    pub hidden_active_sort: bool,
}

pub fn reset_table_column_proportions(columns: &[TableColumnSpec<'_>], proportions: &mut [f32]) {
    let n = columns.len().min(proportions.len());
    if n == 0 {
        return;
    }
    let visible_sum: f32 = columns[..n]
        .iter()
        .filter(|c| c.visible)
        .map(|c| c.default_proportion.max(0.01))
        .sum();
    let denom = if visible_sum > 0.0 { visible_sum } else { 1.0 };
    for i in 0..n {
        if columns[i].visible {
            proportions[i] = columns[i].default_proportion.max(0.01) / denom;
        }
    }
}

pub fn compute_table_column_widths(
    columns: &[TableColumnSpec<'_>],
    proportions: &mut [f32],
    total_width: f32,
) -> Vec<(usize, f32)> {
    let n = columns.len().min(proportions.len());
    let visible: Vec<usize> = (0..n).filter(|&i| columns[i].visible).collect();
    if visible.is_empty() {
        return Vec::new();
    }
    let usable = total_width.max(1.0);
    let sum: f32 = visible
        .iter()
        .map(|&i| {
            let p = proportions[i];
            if p.is_finite() && p > 0.0 {
                p
            } else {
                columns[i].default_proportion.max(0.01)
            }
        })
        .sum();
    let norm = if sum > 0.0 { sum } else { visible.len() as f32 };
    let mut widths: Vec<(usize, f32)> = visible
        .iter()
        .map(|&i| {
            let p = if proportions[i].is_finite() && proportions[i] > 0.0 {
                proportions[i]
            } else {
                columns[i].default_proportion.max(0.01)
            };
            proportions[i] = p / norm;
            (i, (proportions[i] * usable).max(columns[i].min_width.min(usable / visible.len() as f32)))
        })
        .collect();
    let actual_sum: f32 = widths.iter().map(|(_, w)| *w).sum();
    if actual_sum > 0.0 {
        let scale = usable / actual_sum;
        for (_, w) in &mut widths {
            *w *= scale;
        }
    }
    widths
}

pub fn table_header_row(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    columns: &[TableColumnSpec<'_>],
    proportions: &mut [f32],
    active_sort: Option<(usize, TableSortDirection)>,
) -> TableHeaderOutcome {
    const DIVIDER_HIT_WIDTH: f32 = 8.0;
    let mut outcome = TableHeaderOutcome::default();
    let total_width = ui.available_width().max(1.0);
    let row_height = (ui.text_style_height(&egui::TextStyle::Body) + 10.0).max(26.0);
    let col_widths = compute_table_column_widths(columns, proportions, total_width);
    if col_widths.is_empty() {
        return outcome;
    }

    if let Some((sort_idx, _)) = active_sort {
        if columns.get(sort_idx).is_some_and(|c| !c.visible) {
            outcome.hidden_active_sort = true;
        }
    }

    let (row_rect, _) = ui.allocate_exact_size(egui::vec2(total_width, row_height), Sense::hover());
    ui.painter().rect_filled(
        row_rect,
        2.0,
        ui.visuals().faint_bg_color,
    );
    ui.painter().line_segment(
        [
            egui::pos2(row_rect.left(), row_rect.bottom()),
            egui::pos2(row_rect.right(), row_rect.bottom()),
        ],
        ui.visuals().widgets.noninteractive.bg_stroke,
    );

    let base_id = ui.make_persistent_id(id_salt);
    let mut x = row_rect.left();
    let mut rects = Vec::with_capacity(col_widths.len());
    for &(col_idx, w) in &col_widths {
        let rect = egui::Rect::from_min_size(egui::pos2(x, row_rect.top()), egui::vec2(w, row_height));
        rects.push((col_idx, rect));
        x += w;
    }

    // Interact with resize dividers FIRST so grabbing a border never triggers sort.
    let mut divider_active = false;
    for pos in 0..rects.len().saturating_sub(1) {
        let (left_idx, left_rect) = rects[pos];
        let (right_idx, right_rect) = rects[pos + 1];
        let divider_rect = egui::Rect::from_center_size(
            egui::pos2(left_rect.right(), row_rect.center().y),
            egui::vec2(DIVIDER_HIT_WIDTH, row_height),
        );
        let div_resp = ui
            .interact(
                divider_rect,
                base_id.with(("divider", columns[left_idx].id, columns[right_idx].id)),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        if div_resp.dragged() || div_resp.clicked() || div_resp.double_clicked() {
            divider_active = true;
        }
        if div_resp.double_clicked() {
            outcome.auto_fit_column = Some(left_idx);
        } else if div_resp.dragged() {
            let delta = div_resp.drag_delta().x;
            if delta.abs() > f32::EPSILON {
                let pair_width = (left_rect.width() + right_rect.width()).max(1.0);
                let min_l = columns[left_idx].min_width.min(pair_width * 0.45);
                let min_r = columns[right_idx].min_width.min(pair_width * 0.45);
                let new_l = (left_rect.width() + delta).clamp(min_l, (pair_width - min_r).max(min_l));
                let new_r = (pair_width - new_l).max(min_r);
                let pair_prop = proportions[left_idx] + proportions[right_idx];
                if pair_prop > 0.0 {
                    proportions[left_idx] = pair_prop * (new_l / (new_l + new_r));
                    proportions[right_idx] = pair_prop * (new_r / (new_l + new_r));
                    outcome.resized = true;
                }
            }
        }
        let stroke = if div_resp.hovered() || div_resp.dragged() {
            ui.visuals().selection.stroke
        } else {
            ui.visuals().widgets.noninteractive.bg_stroke
        };
        ui.painter().line_segment(
            [
                egui::pos2(left_rect.right(), row_rect.top() + 4.0),
                egui::pos2(left_rect.right(), row_rect.bottom() - 4.0),
            ],
            stroke,
        );
    }

    // Render header cells with unified sort arrow and focus ring.
    for (pos, &(col_idx, cell_rect)) in rects.iter().enumerate() {
        let col = &columns[col_idx];
        let inset_right = if pos + 1 < rects.len() {
            DIVIDER_HIT_WIDTH * 0.5
        } else {
            0.0
        };
        let inset_left = if pos > 0 { DIVIDER_HIT_WIDTH * 0.5 } else { 0.0 };
        let click_rect = egui::Rect::from_min_max(
            egui::pos2(cell_rect.left() + inset_left, cell_rect.top()),
            egui::pos2((cell_rect.right() - inset_right).max(cell_rect.left() + inset_left + 1.0), cell_rect.bottom()),
        );
        let sense = if col.sortable { Sense::click() } else { Sense::hover() };
        let resp = ui.interact(click_rect, base_id.with(("header", col.id)), sense);
        if col.sortable && resp.clicked() && !divider_active {
            outcome.toggle_sort = Some(col_idx);
        }
        if resp.hovered() && col.sortable {
            ui.painter().rect_filled(
                click_rect.shrink(1.0),
                2.0,
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 14),
            );
        }
        paint_button_focus_ring_if_focused(ui, click_rect.shrink(1.0), 2.0, col.sortable && resp.has_focus());

        let is_sorted = active_sort.filter(|(idx, _)| *idx == col_idx);
        let label_text = match is_sorted {
            Some((_, TableSortDirection::Ascending)) => format!("{} ▲", col.label),
            Some((_, TableSortDirection::Descending)) => format!("{} ▼", col.label),
            None => col.label.to_owned(),
        };
        let text_color = if is_sorted.is_some() {
            ui.visuals().strong_text_color()
        } else {
            ui.visuals().text_color()
        };
        let mut job = egui::text::LayoutJob::simple_singleline(
            label_text,
            egui::TextStyle::Body.resolve(ui.style()),
            text_color,
        );
        job.wrap = egui::text::TextWrapping {
            max_width: (click_rect.width() - 12.0).max(1.0),
            max_rows: 1,
            break_anywhere: true,
            overflow_character: Some('…'),
        };
        let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
        let text_x = if col.numeric {
            (click_rect.right() - 6.0 - galley.size().x).max(click_rect.left() + 6.0)
        } else {
            click_rect.left() + 6.0
        };
        ui.painter().galley(
            egui::pos2(text_x, click_rect.center().y - galley.size().y * 0.5),
            galley,
            text_color,
        );
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, col.sortable, col.label));
    }

    outcome
}

pub fn show_workspace_snapshot_recovery(
    ui: &mut Ui,
    id_salt: &str,
    reason: SnapshotRecoveryReason,
    raw_details: &str,
) -> SnapshotRecoveryAction {
    ui.add(egui::Label::new(reason.summary()).wrap());
    let details = scrub_snapshot_recovery_details(raw_details);
    if !details.is_empty() {
        ui.add_space(4.0);
        egui::CollapsingHeader::new(crate::i18n::text("msg.85dcf639a545508d"))
            .id_salt((id_salt, "snapshot-recovery-details"))
            .default_open(false)
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&details)
                            .monospace()
                            .small()
                            .color(ui.visuals().weak_text_color()),
                    )
                    .wrap(),
                );
            });
    }
    ui.add_space(6.0);
    let (reset, reload) = snapshot_recovery_actions(ui);
    SnapshotRecoveryAction { reset, reload }
}

pub fn application_exit_actions(ui: &mut Ui) -> (bool, bool) {
    let mut exit = false;
    let mut cancel = false;
    dialog_actions(ui, |ui| {
        let back = ui.button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"));
        let action = primary_action(ui, crate::i18n::text("msg.5690c2e63b9da5a0"));
        exit = action.clicked();
        cancel = back.clicked();
        #[cfg(any(test, feature = "test-support"))]
        ui.ctx().data_mut(|data| {
            data.insert_temp(
                egui::Id::unique("application-exit-action-rects"),
                (back.rect, action.rect),
            )
        });
    });
    (cancel, exit)
}

pub fn dialog_actions<R>(
    ui: &mut Ui,
    contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    action_row(ui, contents, crate::ui_dialogs::native_modal(ui.ctx()))
}

pub fn bottom_actions<R>(
    ui: &mut Ui,
    contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    action_row(
        ui,
        contents,
        ui.ctx().viewport_id() != egui::ViewportId::ROOT,
    )
}

#[derive(Clone, Copy)]
struct FooterLayoutState {
    height: f32,
    width: f32,
    retries: u8,
}

const FOOTER_HEIGHT_HYSTERESIS: f32 = 4.0;
const FOOTER_MAX_RETRIES: u8 = 3;

fn action_row<R>(
    ui: &mut Ui,
    contents: impl FnOnce(&mut Ui) -> R,
    bottom: bool,
) -> egui::InnerResponse<R> {
    if bottom {
        let viewport = ui.ctx().viewport_id();
        let screen = ui.ctx().content_rect();
        let id = ui.next_auto_id().with("dialog-footer");
        let height_key = id.with(viewport);
        let mut state = ui
            .ctx()
            .data(|data| data.get_temp::<FooterLayoutState>(height_key))
            .unwrap_or(FooterLayoutState {
                height: CONTROL,
                width: screen.width(),
                retries: 0,
            });
        if (screen.width() - state.width).abs() > 2.0 {
            state.width = screen.width();
            state.retries = 0;
        }
        ui.ctx().data_mut(|data| {
            data.insert_temp(egui::Id::unique(("dialog-footer-seen", viewport)), true);
        });
        let slot_rect = ui.ctx().data(|data| {
            data.get_temp::<egui::Rect>(egui::Id::unique(("dialog-footer-rect", viewport)))
        });
        let (rect, layer_order, height) = if let Some(slot) = slot_rect {
            (slot, egui::Order::Middle, slot.height())
        } else {
            let height = state.height.min((screen.height() - 24.).max(CONTROL));
            ui.allocate_space(egui::vec2(ui.available_width(), height + GAP));
            let rect = egui::Rect::from_min_max(
                egui::pos2(screen.left() + 12., screen.bottom() - height - 12.),
                egui::pos2(screen.right() - 12., screen.bottom() - 12.),
            );
            (rect, egui::Order::Foreground, height)
        };
        let layout = egui::Layout::right_to_left(egui::Align::Min).with_main_wrap(action_wrap(ui));
        let mut footer = egui::Ui::new(
            ui.ctx().clone(),
            id,
            egui::UiBuilder::new()
                .layer_id(egui::LayerId::new(layer_order, id))
                .max_rect(rect)
                .style(ui.style().clone())
                .layout(layout),
        );
        if !ui.is_enabled() {
            footer.disable();
        }
        footer.set_clip_rect(rect.expand(6.));
        footer
            .painter()
            .rect_filled(rect.expand(6.), 0., ui.visuals().window_fill);
        footer.interact(rect, id.with("background"), egui::Sense::CLICK);
        let base_salt = id.with("auto").value();
        let inner = run_rtl_focus_ordered(&mut footer, id, base_salt, contents);
        remember_action_width(&footer, footer.min_rect());
        let response = egui::InnerResponse {
            inner,
            response: footer.response(),
        };
        let needed = footer.min_rect().height().max(CONTROL);
        let reserved_key = egui::Id::unique(("dialog-footer-reserved", viewport));
        let prev_reserved = ui.ctx().data(|data| data.get_temp::<f32>(reserved_key));
        let needs_slot_init = slot_rect.is_none() && prev_reserved.is_none();
        let height_delta = (needed - height).abs();
        if (needs_slot_init || height_delta > FOOTER_HEIGHT_HYSTERESIS)
            && state.retries < FOOTER_MAX_RETRIES
        {
            state.height = needed;
            state.retries = state.retries.saturating_add(1);
            ui.ctx().data_mut(|data| {
                data.insert_temp(height_key, state);
                data.insert_temp(reserved_key, needed);
            });
            ui.ctx().request_repaint();
        } else {
            ui.ctx().data_mut(|data| {
                data.insert_temp(height_key, state);
                if prev_reserved.is_none() {
                    data.insert_temp(reserved_key, needed);
                }
            });
        }
        #[cfg(any(test, feature = "test-support"))]
        ui.ctx().data_mut(|data| {
            data.insert_temp(egui::Id::unique(("qa-dialog-footer-rect", viewport)), rect);
        });
        response
    } else {
        right_actions(ui, contents)
    }
}

#[allow(dead_code)]
fn plaque(
    ui: &mut Ui,
    title: &str,
    selected: bool,
    action: Icon,
    tip: &str,
    width: Option<f32>,
    activity: bool,
    ended: bool,
    reconnected: bool,
    pinned: bool,
    show_pin: bool,
) -> (Response, Response, Option<Response>) {
    plaque_with_env(
        ui,
        title,
        selected,
        action,
        tip,
        width,
        activity,
        ended,
        reconnected,
        pinned,
        show_pin,
        None,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn plaque_with_env(
    ui: &mut Ui,
    title: &str,
    selected: bool,
    action: Icon,
    tip: &str,
    width: Option<f32>,
    activity: bool,
    ended: bool,
    reconnected: bool,
    pinned: bool,
    show_pin: bool,
    env: Option<&crate::env_labels::ResolvedEnvironment>,
    in_split: bool,
) -> (Response, Response, Option<Response>) {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(title.to_owned(), font, ui.visuals().text_color());
    let pin_reserve = if show_pin { 26.0_f32 } else { 0.0_f32 };
    let env_reserve = env
        .filter(|e| !e.is_none())
        .map_or(0.0_f32, |e| {
            (crate::env_labels::badge_size(ui, e).x + 6.0_f32).min(86.0_f32)
        });
    let width = width
        .unwrap_or_else(|| (galley.size().x + 48.0_f32 + pin_reserve + env_reserve).min(280.0_f32));
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 36.0), Sense::hover());
    let pin_rect = show_pin.then(|| {
        egui::Rect::from_min_size(
            egui::pos2(rect.left() + 4.0, rect.center().y - 12.0),
            egui::vec2(24.0, 24.0),
        )
    });
    let close_rect = egui::Rect::from_min_size(
        egui::pos2(rect.right() - 28.0, rect.center().y - 12.0),
        egui::vec2(24.0, 24.0),
    );
    let title_left = pin_rect.map_or(rect.left(), |r| r.right() + 2.0);
    let title_rect = egui::Rect::from_min_max(
        egui::pos2(title_left, rect.top()),
        egui::pos2(close_rect.left() - 2.0, rect.bottom()),
    );
    let pin_resp = pin_rect.map(|r| {
        let mut pr = ui.interact(r, ui.scope_id().with("pin"), Sense::click());
        let pin_label = crate::i18n::text(if pinned {
            "msg.9fb423fbc9181142"
        } else {
            "msg.22d1d6cdd386d5ff"
        });
        let auto_id = crate::ui_automation::register_node(
            ui.ctx(),
            None,
            Some("tab.pin"),
            crate::ui_automation::UiRole::TabPin,
            pin_label,
            &pr,
            pinned,
            None,
            crate::ui_automation::UiNodeSecurityClass::Public,
        );
        if !auto_id.is_empty()
            && crate::ui_automation::take_invoke_for(
                ui.ctx(),
                &auto_id,
                crate::ui_automation::UiNodeSecurityClass::Public,
                true,
            )
        {
            pr.flags
                .insert(egui::response::Flags::FAKE_PRIMARY_CLICKED);
        }
        pr.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, true, pinned, pin_label)
        });
        pr.on_hover_text(pin_label)
    });
    let mut response = ui.interact(
        title_rect,
        ui.scope_id().with("select"),
        if show_pin {
            Sense::click_and_drag()
        } else {
            Sense::click()
        },
    );
    let tab_state = if ended {
        "ended"
    } else if pinned {
        "pinned"
    } else if in_split {
        "split"
    } else {
        "open"
    };
    let tab_auto_id = crate::ui_automation::register_node(
        ui.ctx(),
        None,
        Some("tab.select"),
        crate::ui_automation::UiRole::Tab,
        title,
        &response,
        selected,
        Some(tab_state),
        crate::ui_automation::UiNodeSecurityClass::Public,
    );
    if !tab_auto_id.is_empty()
        && crate::ui_automation::take_invoke_for(
            ui.ctx(),
            &tab_auto_id,
            crate::ui_automation::UiNodeSecurityClass::Public,
            true,
        )
    {
        response
            .flags
            .insert(egui::response::Flags::FAKE_PRIMARY_CLICKED);
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, selected, title)
    });
    let close_enabled = !pinned;
    let mut close = if close_enabled {
        ui.interact(close_rect, ui.scope_id().with("close"), Sense::click())
    } else {
        ui.add_enabled_ui(false, |ui| {
            ui.interact(close_rect, ui.scope_id().with("close"), Sense::hover())
        })
        .inner
    };
    let close_auto_id = crate::ui_automation::register_node(
        ui.ctx(),
        None,
        Some("tab.close"),
        crate::ui_automation::UiRole::TabClose,
        tip,
        &close,
        false,
        None,
        crate::ui_automation::UiNodeSecurityClass::Public,
    );
    if !close_auto_id.is_empty()
        && crate::ui_automation::take_invoke_for(
            ui.ctx(),
            &close_auto_id,
            crate::ui_automation::UiNodeSecurityClass::Public,
            close_enabled,
        )
        && close_enabled
    {
        close
            .flags
            .insert(egui::response::Flags::FAKE_PRIMARY_CLICKED);
    }
    close.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, close_enabled, tip)
    });
    let close = close.on_hover_text(tip);
    let visuals = ui.style().interact_selectable(&response, selected);
    let ended_fill = egui::Color32::from_rgb(46, 48, 52);
    let ended_ink = egui::Color32::from_rgb(196, 200, 206);
    let pulse_green = reconnected && !selected && !ended;
    let (mut fill, mut stroke, text_color) = if pulse_green {
        let reduced_motion = ui.style().animation_time <= 0.0;
        let phase = if reduced_motion {
            0.5
        } else {
            let t = ui.input(|i| i.time);
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(33));
            ((t * 3.2).sin() as f32 * 0.5 + 0.5).clamp(0.0, 1.0)
        };
        let lerp = |a: u8, b: u8| -> u8 {
            (a as f32 + (b as f32 - a as f32) * phase).round().clamp(0.0, 255.0) as u8
        };
        (
            egui::Color32::from_rgb(lerp(20, 42), lerp(74, 158), lerp(36, 76)),
            Stroke::new(
                1.5_f32,
                egui::Color32::from_rgb(lerp(62, 118), lerp(196, 255), lerp(104, 150)),
            ),
            egui::Color32::WHITE,
        )
    } else if ended {
        (
            ended_fill,
            Stroke::new(1.0_f32, egui::Color32::from_rgb(122, 126, 134)),
            ended_ink,
        )
    } else if env.is_some_and(|e| e.is_prod()) && selected {
        (
            visuals.weak_bg_fill,
            Stroke::new(1.5_f32, env.unwrap().border_color()),
            visuals.text_color(),
        )
    } else if activity {
        (
            visuals.weak_bg_fill,
            Stroke::new(1.0_f32, egui::Color32::from_rgb(79, 175, 240)),
            visuals.text_color(),
        )
    } else {
        (visuals.weak_bg_fill, visuals.bg_stroke, visuals.text_color())
    };
    if selected && !pulse_green && !ended {
        fill = ACTIVE_TAB_BG_COLOR;
    }
    if in_split && !pulse_green {
        stroke = Stroke::new(
            if selected { 2.2_f32 } else { 1.8_f32 },
            SPLIT_TAB_BORDER_COLOR,
        );
    }
    ui.painter().rect(
        rect.shrink(1.0),
        5.0,
        fill,
        stroke,
        egui::StrokeKind::Inside,
    );
    paint_button_focus_ring_if_focused(ui, rect.shrink(1.0), 5.0, response.has_focus());
    if let (Some(r), Some(pr)) = (pin_rect, &pin_resp) {
        if pr.hovered() {
            let pvis = ui.style().interact(pr);
            ui.painter().rect(
                r.shrink(1.0),
                4.0,
                pvis.weak_bg_fill,
                pvis.bg_stroke,
                egui::StrokeKind::Inside,
            );
        }
        paint_button_focus_ring_if_focused(ui, r.shrink(1.0), 4.0, pr.has_focus());
        let pin_color = if pinned {
            egui::Color32::from_rgb(245, 168, 72)
        } else if pr.hovered() {
            ui.visuals().strong_text_color()
        } else {
            ui.visuals().weak_text_color()
        };
        paint_icon(ui, r.shrink(5.5), Icon::Pin, Stroke::new(1.4_f32, pin_color));
    }
    let mut text_rect = title_rect.shrink2(egui::vec2(6.0, 0.0));
    if let Some(env_badge) = env.filter(|e| !e.is_none()) {
        let max_badge_w = (text_rect.width() * 0.48_f32)
            .min(text_rect.width() - 18.0_f32)
            .max(0.0_f32);
        if max_badge_w >= 20.0_f32 {
            let slot = egui::Rect::from_min_size(
                egui::pos2(text_rect.left(), rect.center().y - 9.0_f32),
                egui::vec2(max_badge_w, 18.0_f32),
            );
            if let Some(badge_rect) =
                crate::env_labels::draw_badge_at(ui, slot, false, env_badge)
            {
                text_rect.min.x = badge_rect.right() + 4.0_f32;
            }
        }
    }
    ui.painter_at(text_rect).galley(
        egui::pos2(text_rect.left(), rect.center().y - galley.size().y * 0.5),
        galley,
        text_color,
    );
    if !pinned && (close.hovered() || close.has_focus()) {
        let close_visuals = ui.style().interact(&close);
        ui.painter().rect(
            close_rect.shrink(1.0),
            4.0,
            close_visuals.weak_bg_fill,
            close_visuals.bg_stroke,
            egui::StrokeKind::Inside,
        );
    }
    paint_button_focus_ring_if_focused(
        ui,
        close_rect.shrink(1.0),
        4.0,
        !pinned && close.has_focus(),
    );
    let close_stroke = if pinned {
        Stroke::new(1.2_f32, ui.visuals().weak_text_color().gamma_multiply(0.35))
    } else {
        ui.style().interact(&close).fg_stroke
    };
    paint_icon(ui, close_rect.shrink(5.0), action, close_stroke);
    (response.on_hover_text(title), close, pin_resp)
}

pub fn icon_label(ui: &mut Ui, icon: Icon, text: &str, selected: bool) -> Response {
    icon_label_height(ui, icon, text, selected, CONTROL)
}

pub fn icon_label_height(
    ui: &mut Ui,
    icon: Icon,
    text: &str,
    selected: bool,
    height: f32,
) -> Response {
    icon_label_elided(ui, icon, text, selected, height).0
}

pub fn icon_label_elided(
    ui: &mut Ui,
    icon: Icon,
    text: &str,
    selected: bool,
    height: f32,
) -> (Response, bool) {
    let (rect, mut response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        Sense::click_and_drag(),
    );
    let effective = ui.is_enabled();
    let auto_id = crate::ui_automation::register_node(
        ui.ctx(),
        None,
        Some(icon_automation_key(icon)),
        crate::ui_automation::UiRole::ListItem,
        text,
        &response,
        selected,
        None,
        crate::ui_automation::UiNodeSecurityClass::Public,
    );
    if !auto_id.is_empty()
        && crate::ui_automation::take_invoke_for(
            ui.ctx(),
            &auto_id,
            crate::ui_automation::UiNodeSecurityClass::Public,
            effective,
        )
        && effective
    {
        response
            .flags
            .insert(egui::response::Flags::FAKE_PRIMARY_CLICKED);
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, effective, selected, text)
    });
    let visuals = ui.style().interact_selectable(&response, selected);
    let painter = ui.painter_at(rect.shrink(0.5));
    if selected || response.hovered() {
        painter.rect(
            rect.shrink(1.5),
            4.0,
            visuals.weak_bg_fill,
            visuals.bg_stroke,
            egui::StrokeKind::Inside,
        );
    }
    let icon_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 7.0, rect.center().y - 8.0),
        egui::vec2(16.0, 16.0),
    );
    paint_icon(ui, icon_rect, icon, visuals.fg_stroke);
    let text_max_width = (rect.width() - 36.0).max(1.0);
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_owned(),
        egui::TextStyle::Body.resolve(ui.style()),
        visuals.text_color(),
    );
    job.wrap = egui::text::TextWrapping {
        max_width: text_max_width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    let elided = galley.elided;
    painter.galley(
        egui::pos2(rect.left() + 30.0, rect.center().y - galley.size().y * 0.5),
        galley,
        visuals.text_color(),
    );
    paint_button_focus_ring_if_focused(ui, rect.shrink(1.5), 4.0, effective && response.has_focus());
    (response, elided)
}

pub fn paint_icon(ui: &Ui, rect: egui::Rect, icon: Icon, stroke: Stroke) {
    let p =
        |x: f32, y: f32| rect.min + egui::vec2(x * rect.width() / 16.0, y * rect.height() / 16.0);
    let line = |points: &[(f32, f32)]| {
        ui.painter().add(egui::Shape::line(
            points.iter().map(|&(x, y)| p(x, y)).collect(),
            Stroke::new(1.5_f32, stroke.color),
        ))
    };
    let box_at = |left: f32, top: f32, right: f32, bottom: f32| {
        ui.painter().rect_stroke(
            egui::Rect::from_min_max(p(left, top), p(right, bottom)),
            1.0,
            Stroke::new(1.5_f32, stroke.color),
            egui::StrokeKind::Inside,
        )
    };
    match icon {
        Icon::NewConnection => {
            box_at(1., 2., 15., 13.);
            line(&[(3., 5.), (6., 8.), (3., 11.)]);
            line(&[(8., 10.), (12., 10.)]);
            line(&[(12., 0.), (12., 5.)]);
            line(&[(9.5, 2.5), (14.5, 2.5)]);
        }
        Icon::DualPane => {
            box_at(1., 1., 15., 15.);
            line(&[(8., 1.), (8., 15.)]);
            line(&[(1., 4.), (15., 4.)]);
            for x in [3., 10.] {
                for y in [7., 10., 13.] {
                    line(&[(x, y), (x + 3., y)]);
                }
            }
        }
        Icon::Compare => {
            // Two document sheets with highlighted diff markers (distinct from Transfer).
            box_at(1.0, 1.5, 7.5, 14.5);
            box_at(8.5, 1.5, 15.0, 14.5);
            line(&[(2.6, 5.0), (5.9, 5.0)]);
            line(&[(2.6, 8.2), (5.9, 8.2)]);
            line(&[(4.25, 6.6), (4.25, 9.8)]);
            line(&[(10.1, 5.0), (13.4, 5.0)]);
            line(&[(10.1, 11.2), (13.4, 11.2)]);
        }
        Icon::Vault => {
            box_at(1., 6., 15., 15.);
            line(&[
                (4., 6.),
                (4., 3.),
                (6., 1.),
                (10., 1.),
                (12., 3.),
                (12., 6.),
            ]);
            line(&[(8., 9.), (8., 12.)]);
        }
        Icon::Tools => {
            line(&[
                (1., 15.),
                (8., 8.),
                (6., 6.),
                (6., 2.),
                (8., 0.),
                (8., 4.),
                (11., 5.),
                (13., 3.),
                (13., 7.),
                (10., 10.),
                (3., 16.),
                (1., 15.),
            ]);
            box_at(9., 10., 16., 16.);
            line(&[(10., 10.), (10., 8.), (15., 8.), (15., 10.)]);
            for x in [10.5, 12., 13.5, 15.] {
                line(&[(x, 12.), (x, 15.)]);
            }
        }
        Icon::Settings => {
            let points: Vec<_> = (0..32)
                .map(|i| {
                    let angle = i as f32 * std::f32::consts::TAU / 32.;
                    let radius = if i % 4 == 0 || i % 4 == 3 { 7. } else { 5.5 };
                    p(8. + radius * angle.cos(), 8. + radius * angle.sin())
                })
                .collect();
            ui.painter().add(egui::Shape::closed_line(points, stroke));
            ui.painter()
                .circle_stroke(p(8., 8.), rect.width() * 0.17, stroke);
        }
        Icon::Schedule => {
            ui.painter()
                .circle_stroke(p(8., 8.), rect.width() * 0.43, stroke);
            line(&[(8., 3.), (8., 8.), (12., 10.)]);
        }
        Icon::DiskAuditor => {
            // Colorful segmented donut ("бублик") chart icon.
            let center = p(8., 8.);
            let radius = rect.width() * 0.36;
            let thickness = (rect.width() * 0.17).max(2.2);
            let alpha = if ui.is_enabled() { 255 } else { 105 };
            let segments: [(f32, f32, egui::Color32); 5] = [
                (0.0, 0.28, egui::Color32::from_rgba_unmultiplied(45, 212, 191, alpha)),
                (0.28, 0.50, egui::Color32::from_rgba_unmultiplied(56, 189, 248, alpha)),
                (0.50, 0.69, egui::Color32::from_rgba_unmultiplied(250, 204, 21, alpha)),
                (0.69, 0.86, egui::Color32::from_rgba_unmultiplied(251, 146, 60, alpha)),
                (0.86, 1.00, egui::Color32::from_rgba_unmultiplied(192, 132, 252, alpha)),
            ];
            let gap = 0.015_f32;
            for (start_t, end_t, color) in segments {
                let a0 = (start_t + gap) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                let a1 = (end_t - gap) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                let steps = 8usize;
                let pts: Vec<egui::Pos2> = (0..=steps)
                    .map(|i| {
                        let t = i as f32 / steps as f32;
                        let a = a0 + (a1 - a0) * t;
                        egui::pos2(center.x + a.cos() * radius, center.y + a.sin() * radius)
                    })
                    .collect();
                ui.painter().add(egui::Shape::line(pts, Stroke::new(thickness, color)));
            }
        }

        Icon::SplitTerminals => {
            box_at(0., 2., 7., 14.);
            box_at(9., 2., 16., 14.);
            line(&[(1.5, 5.), (3.5, 7.), (1.5, 9.)]);
            line(&[(4., 11.), (6., 11.)]);
            line(&[(10.5, 5.), (12.5, 7.), (10.5, 9.)]);
            line(&[(13., 11.), (15., 11.)]);
        }
        Icon::ResetSplit => {
            // Single unified pane with inward converging brackets (no close-like X).
            box_at(1.5, 2.0, 14.5, 14.0);
            line(&[(4.5, 8.0), (6.8, 8.0)]);
            line(&[(5.5, 6.2), (6.8, 8.0), (5.5, 9.8)]);
            line(&[(11.5, 8.0), (9.2, 8.0)]);
            line(&[(10.5, 6.2), (9.2, 8.0), (10.5, 9.8)]);
        }
        Icon::Copy => {
            line(&[(2., 11.), (2., 2.), (11., 2.)]);
            line(&[(5., 5.), (14., 5.), (14., 14.), (5., 14.), (5., 5.)]);
        }
        Icon::Cut => {
            line(&[(2., 9.), (2., 1.), (10., 1.), (14., 5.), (14., 10.)]);
            line(&[(10., 1.), (10., 5.), (14., 5.)]);
            ui.painter()
                .circle_stroke(p(3.5, 13.), rect.width() * 0.13, stroke);
            ui.painter()
                .circle_stroke(p(9., 13.), rect.width() * 0.13, stroke);
            line(&[(4.7, 11.4), (10., 6.)]);
            line(&[(7.8, 11.4), (3., 6.)]);
        }
        Icon::Paste => {
            line(&[(4.0, 2.5), (2.0, 2.5), (2.0, 13.5), (6.5, 13.5)]);
            line(&[(9.0, 2.5), (11.0, 2.5), (11.0, 5.5)]);
            ui.painter().rect_stroke(
                egui::Rect::from_min_max(p(4.0, 1.0), p(9.0, 3.6)),
                1.0,
                stroke,
                egui::StrokeKind::Inside,
            );
            ui.painter().add(egui::Shape::closed_line(
                vec![
                    p(6.5, 5.5),
                    p(11.5, 5.5),
                    p(14.5, 8.5),
                    p(14.5, 15.0),
                    p(6.5, 15.0),
                ],
                stroke,
            ));
            line(&[(11.5, 5.5), (11.5, 8.5), (14.5, 8.5)]);
            line(&[(8.2, 9.8), (12.6, 9.8)]);
            line(&[(8.2, 12.6), (11.8, 12.6)]);
        }
        Icon::Undo => {
            line(&[
                (12.0, 12.8),
                (13.2, 10.4),
                (12.8, 7.6),
                (10.8, 5.6),
                (7.8, 5.2),
                (4.6, 6.2),
                (3.0, 7.4),
            ]);
            line(&[(3.0, 3.8), (3.0, 7.4), (6.6, 7.4)]);
        }
        Icon::Redo => {
            line(&[
                (4.0, 12.8),
                (2.8, 10.4),
                (3.2, 7.6),
                (5.2, 5.6),
                (8.2, 5.2),
                (11.4, 6.2),
                (13.0, 7.4),
            ]);
            line(&[(13.0, 3.8), (13.0, 7.4), (9.4, 7.4)]);
        }
        Icon::ChevronLeft => {
            line(&[(11., 2.), (5., 8.), (11., 14.)]);
        }
        Icon::ChevronRight => {
            line(&[(5., 2.), (11., 8.), (5., 14.)]);
        }
        Icon::Record => {
            let red = if ui.is_enabled() {
                egui::Color32::from_rgb(230, 68, 68)
            } else {
                egui::Color32::from_rgba_unmultiplied(230, 68, 68, 105)
            };
            ui.painter()
                .circle_filled(p(8., 8.), rect.width() * 0.32, red);
        }
        Icon::Stop => {
            ui.painter().rect_filled(
                egui::Rect::from_min_max(p(3., 3.), p(13., 13.)),
                1.0,
                stroke.color,
            );
        }
        Icon::Play => {
            ui.painter().add(egui::Shape::convex_polygon(
                vec![p(4., 2.), p(14., 8.), p(4., 14.)],
                stroke.color,
                Stroke::NONE,
            ));
        }
        Icon::Search => {
            ui.painter().circle_stroke(
                p(6.5, 6.5),
                rect.width() * 5.0 / 16.0,
                Stroke::new(1.5_f32, stroke.color),
            );
            line(&[(10., 10.), (15., 15.)]);
        }
        Icon::Encoding => {
            // Clean globe/character-set grid without tiny illegible "UTF" text.
            ui.painter().circle_stroke(
                p(8.0, 8.0),
                rect.width() * 0.40,
                Stroke::new(1.5_f32, stroke.color),
            );
            line(&[(2.0, 8.0), (14.0, 8.0)]);
            line(&[(8.0, 1.8), (8.0, 14.2)]);
            line(&[(3.2, 4.8), (12.8, 4.8)]);
            line(&[(3.2, 11.2), (12.8, 11.2)]);
        }
        Icon::Break => {
            let center = rect.center();
            ui.painter().add(egui::Shape::line(vec![
                egui::pos2(center.x + 3., rect.top()),
                egui::pos2(center.x - 4., center.y + 1.),
                egui::pos2(center.x + 4., center.y + 1.),
                egui::pos2(center.x - 3., rect.bottom()),
            ], stroke));
        }
        Icon::Ai => {
            let alpha = if ui.is_enabled() { 255 } else { 105 };
            let fill_alpha = if ui.is_enabled() { 72 } else { 28 };
            let primary = egui::Color32::from_rgba_unmultiplied(168, 118, 255, alpha);
            let fill = egui::Color32::from_rgba_unmultiplied(148, 92, 255, fill_alpha);
            let cyan = egui::Color32::from_rgba_unmultiplied(56, 189, 248, alpha);
            let gold = egui::Color32::from_rgba_unmultiplied(250, 204, 21, alpha);
            let star = vec![
                p(7.6, 1.4),
                p(9.2, 6.2),
                p(13.8, 8.0),
                p(9.2, 9.8),
                p(7.6, 14.6),
                p(6.0, 9.8),
                p(1.4, 8.0),
                p(6.0, 6.2),
            ];
            let center = p(7.6, 8.0);
            for idx in 0..star.len() {
                let next = (idx + 1) % star.len();
                ui.painter().add(egui::Shape::convex_polygon(
                    vec![center, star[idx], star[next]],
                    fill,
                    Stroke::NONE,
                ));
            }
            ui.painter()
                .add(egui::Shape::closed_line(star, Stroke::new(1.5_f32, primary)));
            let cyan_stroke = Stroke::new(1.5_f32, cyan);
            ui.painter()
                .line_segment([p(13.0, 1.4), p(13.0, 4.6)], cyan_stroke);
            ui.painter()
                .line_segment([p(11.4, 3.0), p(14.6, 3.0)], cyan_stroke);
            let gold_stroke = Stroke::new(1.4_f32, gold);
            ui.painter()
                .line_segment([p(12.8, 11.6), p(12.8, 14.2)], gold_stroke);
            ui.painter()
                .line_segment([p(11.5, 12.9), p(14.1, 12.9)], gold_stroke);
        }
        Icon::HistoryBubble => {
            // Clock with counter-clockwise history arrow (distinct from chat bubble).
            let center = p(8.5, 8.5);
            let radius = rect.width() * 0.36;
            let a0 = std::f32::consts::PI * 0.85;
            let a1 = a0 - std::f32::consts::TAU * 0.78;
            let steps = 18usize;
            let pts: Vec<egui::Pos2> = (0..=steps)
                .map(|i| {
                    let t = i as f32 / steps as f32;
                    let a = a0 + (a1 - a0) * t;
                    egui::pos2(center.x + a.cos() * radius, center.y + a.sin() * radius)
                })
                .collect();
            ui.painter()
                .add(egui::Shape::line(pts, Stroke::new(1.5_f32, stroke.color)));
            line(&[(2.4, 4.2), (2.8, 7.6), (6.0, 6.6)]);
            line(&[(8.5, 5.2), (8.5, 8.5), (11.2, 9.8)]);
        }
        Icon::Tabs => {
            box_at(1., 4., 12., 15.);
            line(&[(4., 4.), (4., 1.), (15., 1.), (15., 12.), (12., 12.)]);
        }
        Icon::Explorer => {
            line(&[(2., 2.), (2., 11.), (6., 11.)]);
            line(&[(2., 5.), (6., 5.)]);
            box_at(6., 2., 14., 7.);
            box_at(6., 9., 14., 14.);
            line(&[(9., 11.5), (11., 11.5)]);
        }
        Icon::Drive => {
            box_at(2., 4., 14., 12.);
            line(&[(2., 8.), (14., 8.)]);
            ui.painter().circle_filled(p(11., 10.), 0.9, stroke.color);
        }
        Icon::Folder | Icon::NewFolder => {
            line(&[
                (1., 13.),
                (1., 3.),
                (6., 3.),
                (8., 5.),
                (15., 5.),
                (15., 13.),
                (1., 13.),
            ]);
            if matches!(icon, Icon::NewFolder) {
                line(&[(8., 9.), (12., 9.)]);
                line(&[(10., 7.), (10., 11.)]);
            }
        }
        Icon::File => {
            line(&[
                (3., 1.),
                (10., 1.),
                (14., 5.),
                (14., 15.),
                (3., 15.),
                (3., 1.),
            ]);
            line(&[(10., 1.), (10., 5.), (14., 5.)]);
        }
        Icon::Log => {
            line(&[
                (3., 1.),
                (10., 1.),
                (14., 5.),
                (14., 15.),
                (3., 15.),
                (3., 1.),
            ]);
            line(&[(10., 1.), (10., 5.), (14., 5.)]);
            line(&[(5., 8.), (12., 8.)]);
            line(&[(5., 10.5), (12., 10.5)]);
            line(&[(5., 13.), (9.5, 13.)]);
        }
        Icon::Macros => {
            line(&[(7.0, 1.5), (3.0, 8.2), (7.2, 8.2), (5.5, 14.5), (12.0, 6.8), (7.8, 6.8), (9.4, 1.5)]);
            ui.painter().add(egui::Shape::convex_polygon(
                vec![p(10.5, 10.0), p(15.0, 12.5), p(10.5, 15.0)],
                stroke.color,
                Stroke::NONE,
            ));
        }
        Icon::Snippets => {
            line(&[(5.0, 4.0), (1.5, 8.0), (5.0, 12.0)]);
            line(&[(9.5, 2.5), (6.5, 13.5)]);
            line(&[(11.0, 4.0), (14.5, 8.0), (11.0, 12.0)]);
        }
        Icon::Connections => {
            for x in [1., 6., 11.] {
                box_at(x, 2., x + 4., 15.);
                line(&[(x + 1., 5.), (x + 3., 5.)]);
                line(&[(x + 1., 12.), (x + 3., 12.)]);
            }
        }
        Icon::PortForward => {
            ui.painter()
                .circle_stroke(p(3.0, 5.2), rect.width() * 0.11, stroke);
            ui.painter()
                .circle_stroke(p(13.0, 10.8), rect.width() * 0.11, stroke);
            line(&[(5.0, 5.2), (13.8, 5.2)]);
            line(&[(11.2, 2.8), (13.8, 5.2), (11.2, 7.6)]);
            line(&[(11.0, 10.8), (2.2, 10.8)]);
            line(&[(4.8, 8.4), (2.2, 10.8), (4.8, 13.2)]);
        }
        Icon::Monitor => {
            box_at(1.0, 2.0, 15.0, 14.0);
            line(&[
                (2.2, 8.8),
                (4.6, 8.8),
                (6.0, 4.4),
                (7.8, 11.8),
                (9.6, 6.2),
                (11.0, 8.8),
                (13.8, 8.8),
            ]);
        }
        Icon::Reconnect => {
            let center = p(8.0, 8.0);
            let radius = rect.width() * 0.36;
            let arrow_len = rect.width() * 0.21;
            let draw_arc = |a0: f32, a1: f32| {
                let steps = 14usize;
                let pts: Vec<egui::Pos2> = (0..=steps)
                    .map(|i| {
                        let t = i as f32 / steps as f32;
                        let a = a0 + (a1 - a0) * t;
                        egui::pos2(center.x + a.cos() * radius, center.y + a.sin() * radius)
                    })
                    .collect();
                ui.painter().add(egui::Shape::line(pts, stroke));
            };
            let top_start = -std::f32::consts::PI * 0.85;
            let top_end = -std::f32::consts::PI * 0.10;
            draw_arc(top_start, top_end);
            let top_tip = egui::pos2(
                center.x + top_end.cos() * radius,
                center.y + top_end.sin() * radius,
            );
            ui.painter().add(egui::Shape::line(
                vec![
                    egui::pos2(top_tip.x - arrow_len * 0.95, top_tip.y - arrow_len * 0.15),
                    top_tip,
                    egui::pos2(top_tip.x + arrow_len * 0.15, top_tip.y - arrow_len * 0.95),
                ],
                stroke,
            ));
            let bot_start = std::f32::consts::PI * 0.15;
            let bot_end = std::f32::consts::PI * 0.90;
            draw_arc(bot_start, bot_end);
            let bot_tip = egui::pos2(
                center.x + bot_end.cos() * radius,
                center.y + bot_end.sin() * radius,
            );
            ui.painter().add(egui::Shape::line(
                vec![
                    egui::pos2(bot_tip.x + arrow_len * 0.95, bot_tip.y + arrow_len * 0.15),
                    bot_tip,
                    egui::pos2(bot_tip.x - arrow_len * 0.15, bot_tip.y + arrow_len * 0.95),
                ],
                stroke,
            ));
        }
        Icon::Up | Icon::Upload => {
            line(&[(8., 13.), (8., 2.)]);
            line(&[(3., 7.), (8., 2.), (13., 7.)]);
            if matches!(icon, Icon::Upload) {
                line(&[(2., 12.), (2., 15.), (14., 15.), (14., 12.)]);
            }
        }
        Icon::Down | Icon::Download => {
            line(&[(8., 2.), (8., 13.)]);
            line(&[(3., 8.), (8., 13.), (13., 8.)]);
            if matches!(icon, Icon::Download) {
                line(&[(2., 12.), (2., 15.), (14., 15.), (14., 12.)]);
            }
        }
        Icon::ArrowLeft => {
            line(&[(13.5, 8.), (2.5, 8.)]);
            line(&[(7.2, 3.3), (2.5, 8.), (7.2, 12.7)]);
        }
        Icon::ArrowRight => {
            line(&[(2.5, 8.), (13.5, 8.)]);
            line(&[(8.8, 3.3), (13.5, 8.), (8.8, 12.7)]);
        }
        Icon::SortAZ => {
            let letter = Stroke::new(1.35_f32, stroke.color);
            ui.painter().add(egui::Shape::line(
                vec![p(1.8, 7.2), p(4.5, 1.6), p(7.2, 7.2)],
                letter,
            ));
            ui.painter().line_segment([p(2.8, 5.2), p(6.2, 5.2)], letter);
            ui.painter().add(egui::Shape::line(
                vec![p(2.0, 9.4), p(7.0, 9.4), p(2.0, 14.6), p(7.0, 14.6)],
                letter,
            ));
            line(&[(12.2, 2.0), (12.2, 14.0)]);
            line(&[(9.6, 11.2), (12.2, 14.0), (14.8, 11.2)]);
        }
        Icon::SortZA => {
            let letter = Stroke::new(1.35_f32, stroke.color);
            ui.painter().add(egui::Shape::line(
                vec![p(1.8, 7.2), p(4.5, 1.6), p(7.2, 7.2)],
                letter,
            ));
            ui.painter().line_segment([p(2.8, 5.2), p(6.2, 5.2)], letter);
            ui.painter().add(egui::Shape::line(
                vec![p(2.0, 9.4), p(7.0, 9.4), p(2.0, 14.6), p(7.0, 14.6)],
                letter,
            ));
            line(&[(12.2, 14.0), (12.2, 2.0)]);
            line(&[(9.6, 4.8), (12.2, 2.0), (14.8, 4.8)]);
        }
        Icon::Eye => {
            line(&[(1.5, 8.), (4.5, 4.2), (8., 3.2), (11.5, 4.2), (14.5, 8.)]);
            line(&[(1.5, 8.), (4.5, 11.8), (8., 12.8), (11.5, 11.8), (14.5, 8.)]);
            ui.painter().circle_stroke(
                p(8., 8.),
                rect.width() * 0.17,
                Stroke::new(1.4_f32, stroke.color),
            );
        }
        Icon::DocumentStart => {
            line(&[(2., 2.), (14., 2.)]);
            line(&[(8., 14.), (8., 5.)]);
            line(&[(3.5, 9.5), (8., 5.), (12.5, 9.5)]);
        }
        Icon::DocumentEnd => {
            line(&[(8., 2.), (8., 11.)]);
            line(&[(3.5, 6.5), (8., 11.), (12.5, 6.5)]);
            line(&[(2., 14.), (14., 14.)]);
        }
        Icon::Save => {
            box_at(2., 1., 14., 15.);
            line(&[(5., 1.), (5., 6.), (11., 6.), (11., 1.)]);
            box_at(5., 9., 11., 15.);
        }
        Icon::Spreadsheet => {
            // Table grid with outward export arrow (no tiny illegible "XLS" insert).
            box_at(1.0, 2.0, 10.5, 14.0);
            line(&[(1.0, 6.0), (10.5, 6.0)]);
            line(&[(1.0, 10.0), (10.5, 10.0)]);
            line(&[(5.5, 2.0), (5.5, 14.0)]);
            line(&[(11.5, 8.0), (15.2, 8.0)]);
            line(&[(13.0, 5.6), (15.2, 8.0), (13.0, 10.4)]);
        }
        Icon::Refresh => {
            let center = p(8.0, 8.0);
            let radius = rect.width() * 0.36;
            let a0 = -std::f32::consts::FRAC_PI_6;
            let a1 = a0 + std::f32::consts::TAU * 0.80;
            let steps = 20usize;
            let pts: Vec<egui::Pos2> = (0..=steps)
                .map(|i| {
                    let t = i as f32 / steps as f32;
                    let a = a0 - (a1 - a0) * t;
                    egui::pos2(center.x + a.cos() * radius, center.y + a.sin() * radius)
                })
                .collect();
            ui.painter().add(egui::Shape::line(pts, stroke));
            let head = egui::pos2(center.x + a0.cos() * radius, center.y + a0.sin() * radius);
            let al = rect.width() * 0.2;
            ui.painter().add(egui::Shape::line(
                vec![
                    egui::pos2(head.x - al * 1.1, head.y),
                    head,
                    egui::pos2(head.x, head.y - al * 1.1),
                ],
                stroke,
            ));
        }
        Icon::Transfer => {
            // Document sheet with single directional arrow (distinct from swap/sync & Compare).
            line(&[(1.5, 2.0), (7.5, 2.0), (9.5, 4.0), (9.5, 14.0), (1.5, 14.0), (1.5, 2.0)]);
            line(&[(7.0, 8.0), (14.8, 8.0)]);
            line(&[(11.8, 5.0), (14.8, 8.0), (11.8, 11.0)]);
        }
        Icon::Rename => {
            // Input field box with vertical text caret (replaces A + I).
            box_at(1.0, 4.0, 15.0, 12.0);
            line(&[(10.2, 2.2), (10.2, 13.8)]);
            line(&[(8.6, 2.2), (11.8, 2.2)]);
            line(&[(8.6, 13.8), (11.8, 13.8)]);
            line(&[(3.2, 8.0), (7.4, 8.0)]);
        }
        Icon::Edit => {
            line(&[
                (2., 14.),
                (3., 10.),
                (11., 2.),
                (14., 5.),
                (6., 13.),
                (2., 14.),
            ]);
            line(&[(9., 4.), (12., 7.)]);
        }
        Icon::Delete => {
            line(&[(2., 4.), (14., 4.)]);
            line(&[(5., 4.), (5., 2.), (11., 2.), (11., 4.)]);
            line(&[(3., 4.), (4., 14.), (12., 14.), (13., 4.)]);
            line(&[(7., 7.), (7., 11.)]);
            line(&[(10., 7.), (10., 11.)]);
        }
        Icon::Archive => {
            // Archive box with zipper track and inward compress arrow.
            box_at(1.5, 2.0, 14.5, 5.0);
            box_at(2.5, 5.0, 13.5, 14.5);
            // Zipper teeth
            line(&[(6.5, 7.0), (8.2, 7.0)]);
            line(&[(7.8, 9.0), (9.5, 9.0)]);
            // Downward arrow
            line(&[(8.0, 10.6), (8.0, 13.3)]);
            line(&[(6.2, 11.7), (8.0, 13.3), (9.8, 11.7)]);
        }
        Icon::Extract => {
            // Open archive box with upward extract arrow.
            line(&[(2.5, 7.0), (2.5, 14.5), (13.5, 14.5), (13.5, 7.0)]);
            line(&[(2.5, 7.0), (1.0, 4.5)]);
            line(&[(13.5, 7.0), (15.0, 4.5)]);
            line(&[(8.0, 12.2), (8.0, 2.2)]);
            line(&[(4.8, 5.4), (8.0, 2.2), (11.2, 5.4)]);
        }
        Icon::Power => {
            line(&[(8., 1.), (8., 8.)]);
            line(&[
                (4., 3.),
                (2., 6.),
                (2., 10.),
                (5., 14.),
                (11., 14.),
                (14., 10.),
                (14., 6.),
                (12., 3.),
            ]);
        }
        Icon::SelectAll => {
            line(&[(2., 6.), (2., 2.), (6., 2.)]);
            line(&[(10., 2.), (14., 2.), (14., 6.)]);
            line(&[(14., 10.), (14., 14.), (10., 14.)]);
            line(&[(6., 14.), (2., 14.), (2., 10.)]);
            line(&[(5., 8.), (7., 10.), (11., 6.)]);
        }
        Icon::Permissions => {
            // Shield with keyhole.
            ui.painter().add(egui::Shape::closed_line(
                vec![
                    p(8.0, 1.5),
                    p(14.0, 3.8),
                    p(13.5, 9.5),
                    p(8.0, 14.8),
                    p(2.5, 9.5),
                    p(2.0, 3.8),
                ],
                stroke,
            ));
            ui.painter()
                .circle_stroke(p(8.0, 7.2), rect.width() * 0.12, stroke);
            line(&[(8.0, 9.0), (8.0, 11.6)]);
        }
        Icon::Plus => {
            line(&[(2., 8.), (14., 8.)]);
            line(&[(8., 2.), (8., 14.)]);
        }
        Icon::Minimize => {
            line(&[(3., 12.), (13., 12.)]);
        }
        Icon::Maximize => {
            line(&[(3., 3.), (13., 3.), (13., 13.), (3., 13.), (3., 3.)]);
        }
        Icon::FitScreen => {
            box_at(2., 2., 14., 14.);
            box_at(4., 5., 12., 11.);
        }
        Icon::Pin => {
            line(&[(7., 10.), (3., 14.)]);
            line(&[
                (5., 8.),
                (8., 11.),
                (10., 9.),
                (10., 7.),
                (13., 4.),
                (11., 2.),
                (8., 5.),
                (6., 5.),
                (5., 8.),
            ]);
        }
        Icon::Restore => {
            line(&[(6., 3.), (13., 3.), (13., 10.)]);
            line(&[(3., 6.), (10., 6.), (10., 13.), (3., 13.), (3., 6.)]);
        }
        Icon::CommandPalette => {
            // Magnifying glass with command list lines (distinct from terminal prompt).
            ui.painter().circle_stroke(
                p(5.4, 5.6),
                rect.width() * 0.22,
                Stroke::new(1.5_f32, stroke.color),
            );
            line(&[(7.8, 8.0), (10.2, 10.4)]);
            line(&[(10.6, 3.6), (14.8, 3.6)]);
            line(&[(10.6, 7.2), (14.8, 7.2)]);
            line(&[(3.0, 13.2), (14.8, 13.2)]);
        }
        Icon::Calculator => {
            box_at(1.5, 1.5, 14.5, 14.5);
            line(&[(8.0, 1.5), (8.0, 14.5)]);
            line(&[(1.5, 8.0), (14.5, 8.0)]);
            line(&[(3.2, 4.8), (6.4, 4.8)]);
            line(&[(4.8, 3.2), (4.8, 6.4)]);
            line(&[(9.6, 4.8), (12.8, 4.8)]);
            line(&[(3.5, 10.0), (6.1, 12.6)]);
            line(&[(6.1, 10.0), (3.5, 12.6)]);
            line(&[(9.6, 10.4), (12.8, 10.4)]);
            line(&[(9.6, 12.4), (12.8, 12.4)]);
        }
        Icon::TextEditor => {
            line(&[(2.0, 1.5), (9.5, 1.5), (12.0, 4.0), (12.0, 7.0)]);
            line(&[(2.0, 1.5), (2.0, 14.5), (9.0, 14.5)]);
            line(&[(4.2, 5.5), (8.8, 5.5)]);
            line(&[(4.2, 8.5), (7.8, 8.5)]);
            line(&[(4.2, 11.5), (6.8, 11.5)]);
            line(&[(9.2, 13.8), (14.5, 8.5), (13.0, 7.0), (7.7, 12.3), (7.2, 14.3), (9.2, 13.8)]);
        }
        Icon::ImageViewer => {
            box_at(1.0, 2.0, 15.0, 14.0);
            ui.painter()
                .circle_stroke(p(5.2, 5.8), rect.width() * 0.1, stroke);
            line(&[(2.0, 12.8), (6.2, 8.4), (9.2, 11.2), (11.6, 8.8), (14.2, 12.8)]);
        }
        Icon::WakeOnLan => {
            line(&[(7.0, 3.0), (7.0, 8.5)]);
            line(&[
                (4.0, 4.8),
                (2.2, 7.2),
                (2.2, 10.8),
                (4.6, 13.8),
                (9.4, 13.8),
                (11.8, 10.8),
                (11.8, 7.6),
            ]);
            line(&[(10.2, 3.6), (12.4, 4.4), (13.2, 6.6)]);
            line(&[(10.8, 1.4), (14.0, 2.8), (15.0, 6.0)]);
        }
        Icon::LocalServers => {
            box_at(1.5, 1.5, 14.5, 5.3);
            box_at(1.5, 6.1, 14.5, 9.9);
            box_at(1.5, 10.7, 14.5, 14.5);
            for y in [3.4, 8.0, 12.6] {
                ui.painter()
                    .circle_filled(p(4.0, y), (rect.width() * 0.055).max(1.2), stroke.color);
                line(&[(7.2, y), (12.5, y)]);
            }
        }
        Icon::OpenPorts => {
            box_at(1.5, 2.5, 14.5, 13.5);
            line(&[(4.5, 2.5), (4.5, 6.5)]);
            line(&[(8.0, 2.5), (8.0, 6.5)]);
            line(&[(11.5, 2.5), (11.5, 6.5)]);
            line(&[(4.0, 10.2), (12.0, 10.2)]);
            ui.painter()
                .circle_filled(p(12.2, 10.2), (rect.width() * 0.065).max(1.3), stroke.color);
        }
        Icon::PortScanner => {
            ui.painter()
                .circle_stroke(p(8.0, 8.0), rect.width() * 0.42, stroke);
            ui.painter()
                .circle_stroke(p(8.0, 8.0), rect.width() * 0.22, Stroke::new(1.1, stroke.color));
            line(&[(8.0, 8.0), (13.2, 3.6)]);
            ui.painter()
                .circle_filled(p(11.4, 5.2), (rect.width() * 0.075).max(1.5), stroke.color);
            ui.painter()
                .circle_filled(p(5.2, 10.6), (rect.width() * 0.065).max(1.3), stroke.color);
        }
        Icon::NetworkTopology => {
            let r = (rect.width() * 0.11).max(1.8);
            line(&[(8.0, 8.0), (3.0, 3.2)]);
            line(&[(8.0, 8.0), (13.0, 3.2)]);
            line(&[(8.0, 8.0), (3.0, 12.8)]);
            line(&[(8.0, 8.0), (13.0, 12.8)]);
            ui.painter().circle_filled(p(8.0, 8.0), r * 1.15, stroke.color);
            for (x, y) in [(3.0, 3.2), (13.0, 3.2), (3.0, 12.8), (13.0, 12.8)] {
                ui.painter().circle_stroke(p(x, y), r, stroke);
            }
        }
        Icon::Ping => {
            line(&[
                (1.0, 8.5),
                (4.2, 8.5),
                (5.8, 3.0),
                (8.2, 13.2),
                (10.2, 6.2),
                (11.8, 8.5),
                (15.0, 8.5),
            ]);
        }
        Icon::Traceroute => {
            let r = (rect.width() * 0.1).max(1.6);
            ui.painter().circle_stroke(p(3.0, 12.5), r, stroke);
            ui.painter().circle_stroke(p(8.0, 7.5), r, stroke);
            ui.painter().circle_filled(p(13.0, 3.5), r, stroke.color);
            line(&[(4.2, 11.3), (6.8, 8.7)]);
            line(&[(9.2, 6.5), (11.8, 4.5)]);
            line(&[(10.2, 3.2), (13.0, 3.5), (12.6, 6.3)]);
        }
        Icon::TracerouteMap => {
            ui.painter()
                .circle_stroke(p(7.5, 8.5), rect.width() * 0.36, stroke);
            line(&[(2.2, 8.5), (12.8, 8.5)]);
            line(&[(7.5, 3.0), (5.5, 8.5), (7.5, 14.0)]);
            line(&[(7.5, 3.0), (9.5, 8.5), (7.5, 14.0)]);
            ui.painter()
                .circle_filled(p(12.6, 3.6), (rect.width() * 0.11).max(1.8), stroke.color);
            line(&[(8.8, 7.2), (12.2, 4.0)]);
        }
        Icon::RunOnHosts => {
            box_at(1.0, 1.5, 11.0, 9.5);
            line(&[(3.2, 4.0), (5.6, 5.6), (3.2, 7.2)]);
            line(&[(6.5, 7.0), (9.2, 7.0)]);
            line(&[(4.0, 11.5), (13.5, 11.5), (13.5, 4.5)]);
            line(&[(6.0, 14.0), (15.0, 14.0), (15.0, 7.5)]);
        }
        Icon::KnownHosts => {
            ui.painter().add(egui::Shape::closed_line(
                vec![
                    p(8.0, 1.5),
                    p(14.0, 3.8),
                    p(13.4, 9.6),
                    p(8.0, 14.8),
                    p(2.6, 9.6),
                    p(2.0, 3.8),
                ],
                stroke,
            ));
            line(&[(5.2, 8.2), (7.4, 10.4), (11.2, 6.0)]);
        }
        Icon::SaveWorkspaceSet => {
            box_at(1.5, 2.0, 14.5, 14.0);
            line(&[(1.5, 5.2), (14.5, 5.2)]);
            line(&[(5.5, 2.0), (5.5, 5.2)]);
            line(&[(9.8, 2.0), (9.8, 5.2)]);
            line(&[(8.0, 7.0), (8.0, 12.2)]);
            line(&[(5.5, 9.8), (8.0, 12.2), (10.5, 9.8)]);
        }
        Icon::WorkspaceSets => {
            box_at(1.5, 4.5, 12.0, 14.0);
            line(&[(1.5, 7.5), (12.0, 7.5)]);
            line(&[(4.5, 2.0), (14.5, 2.0), (14.5, 11.5), (12.0, 11.5)]);
            line(&[(4.5, 2.0), (4.5, 4.5)]);
        }
        Icon::KeyGenerator => {
            ui.painter()
                .circle_stroke(p(5.2, 8.0), rect.width() * 0.21, stroke);
            line(&[(8.5, 8.0), (15.0, 8.0)]);
            line(&[(12.2, 8.0), (12.2, 11.0)]);
            line(&[(14.4, 8.0), (14.4, 10.5)]);
        }
        Icon::SshAgent => {
            ui.painter().add(egui::Shape::closed_line(
                vec![
                    p(8.0, 1.5),
                    p(14.0, 3.8),
                    p(13.4, 9.6),
                    p(8.0, 14.8),
                    p(2.6, 9.6),
                    p(2.0, 3.8),
                ],
                stroke,
            ));
            ui.painter()
                .circle_stroke(p(6.4, 7.8), rect.width() * 0.11, stroke);
            line(&[(8.0, 7.8), (11.6, 7.8)]);
            line(&[(10.4, 7.8), (10.4, 9.8)]);
        }
        Icon::Tunnels => {
            box_at(1.5, 3.5, 14.5, 12.5);
            line(&[(4.0, 6.6), (12.0, 6.6)]);
            line(&[(9.8, 4.8), (12.0, 6.6), (9.8, 8.4)]);
            line(&[(12.0, 9.8), (4.0, 9.8)]);
            line(&[(6.2, 8.0), (4.0, 9.8), (6.2, 11.6)]);
        }
        Icon::WinRm => {
            box_at(1.0, 4.0, 12.5, 14.0);
            line(&[(3.2, 7.2), (5.8, 9.2), (3.2, 11.2)]);
            line(&[(6.8, 11.0), (10.2, 11.0)]);
            line(&[(10.8, 2.2), (13.6, 2.2), (14.8, 5.0)]);
            line(&[(11.5, 4.2), (13.0, 4.8)]);
        }
        Icon::Close => {
            line(&[(3., 3.), (13., 13.)]);
            line(&[(13., 3.), (3., 13.)]);
        }
    }
}





pub fn tree_menu_item(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    tree_menu_item_with_shortcut(ui, label, enabled, None)
}

pub fn tree_menu_item_with_shortcut(
    ui: &mut Ui,
    label: &str,
    enabled: bool,
    shortcut: Option<&str>,
) -> Response {
    tree_menu_item_selected_with_shortcut(ui, label, enabled, false, shortcut)
}

pub fn tree_menu_item_selected_with_shortcut(
    ui: &mut Ui,
    label: &str,
    enabled: bool,
    selected: bool,
    shortcut: Option<&str>,
) -> Response {
    let mut button = egui::Button::new(format!("      {label}"))
        .wrap_mode(egui::TextWrapMode::Extend)
        .frame(false)
        .selected(selected);
    if let Some(shortcut) = shortcut.filter(|s| !s.is_empty()) {
        button = button.shortcut_text(
            egui::RichText::new(shortcut)
                .small()
                .color(ui.visuals().weak_text_color()),
        );
    }
    let response = ui.add_enabled(enabled, button);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, response.enabled(), selected, label)
    });
    let amount = ui.ctx().animate_bool_with_time(
        response.id.with("tree-dot"),
        selected || response.hovered(),
        0.10,
    );
    let rect = response.rect;
    let x = rect.left() + 7.;
    let color = ui.visuals().weak_text_color();
    ui.painter().line_segment(
        [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
        Stroke::new(1.0_f32, color.gamma_multiply(0.45)),
    );
    ui.painter().line_segment(
        [
            egui::pos2(x, rect.center().y),
            egui::pos2(x + 7., rect.center().y),
        ],
        Stroke::new(1.0_f32, color.gamma_multiply(0.45)),
    );
    let highlight = ui.visuals().selection.stroke.color;
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * amount) as u8;
    let dot = egui::Color32::from_rgb(
        mix(color.r(), highlight.r()),
        mix(color.g(), highlight.g()),
        mix(color.b(), highlight.b()),
    );
    ui.painter()
        .circle_filled(egui::pos2(x + 7., rect.center().y), 2.3 + amount, dot);
    reveal_focused(ui, &response);
    if response.clicked() {
        close_upward_menu(ui.ctx());
    }
    response
}

#[derive(Default)]
pub struct ValueFilter {
    selected: std::collections::BTreeSet<String>,
    search: String,
}
impl ValueFilter {
    pub fn matches(&self, value: &str) -> bool {
        self.selected.is_empty() || self.selected.contains(value)
    }
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        label: &str,
        values: impl Iterator<Item = String>,
    ) {
        self.show_mapped(ui, id, label, values, |value| value.to_owned());
    }
    pub fn show_mapped(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        label: &str,
        values: impl Iterator<Item = String>,
        display: impl Fn(&str) -> String,
    ) {
        let values: std::collections::BTreeSet<_> = values.collect();
        self.selected.retain(|v| values.contains(v));
        let mut values: Vec<_> = values.into_iter().collect();
        values.sort_by_key(|v| display(v).to_lowercase());
        egui::ComboBox::from_id_salt(id)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .selected_text(format!(
                "{}: {}",
                label,
                if self.selected.is_empty() {
                    crate::i18n::text("msg.215816bf42103f1f").into()
                } else {
                    self.selected.len().to_string()
                }
            ))
            .show_ui(ui, |ui| {
                pasteable_singleline(
                    ui,
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text(crate::i18n::text("msg.180f58ab975323f9")),
                );
                if ui
                    .button(crate::i18n::text("msg.215816bf42103f1f"))
                    .clicked()
                {
                    self.selected.clear();
                }
                let needle = self.search.to_lowercase();
                for value in values
                    .iter()
                    .filter(|v| display(v).to_lowercase().contains(&needle))
                {
                    let mut checked = self.selected.contains(value);
                    if ui.checkbox(&mut checked, display(value)).changed() {
                        if checked {
                            self.selected.insert(value.clone());
                        } else {
                            self.selected.remove(value);
                        }
                    }
                }
            });
    }
}






