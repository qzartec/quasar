use eframe::egui::{self, Response, Sense, Stroke, Ui};

pub const CONTROL: f32 = 32.0;
pub const GAP: f32 = 6.0;
pub const PANEL_SPLITTER_PADDING: f32 = 5.0;
pub const PANEL_SPLITTER_GAP: f32 = GAP + 2.0 * PANEL_SPLITTER_PADDING;
pub const BUTTON_BORDER: egui::Color32 = egui::Color32::from_rgb(37, 69, 42);

static REPAINT_CTX: std::sync::OnceLock<std::sync::Mutex<Option<egui::Context>>> =
    std::sync::OnceLock::new();

pub(crate) fn register_repaint_context(ctx: &egui::Context) {
    let lock = REPAINT_CTX.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        if guard.is_none() || cfg!(test) {
            *guard = Some(ctx.clone());
        }
    }
}

pub(crate) fn wake_ui() {
    let ctx = REPAINT_CTX
        .get()
        .and_then(|lock| lock.lock().ok().and_then(|guard| guard.clone()));
    if let Some(ctx) = ctx {
        ctx.request_repaint();
    }
}

pub(crate) struct WakeSender<T>(std::sync::mpsc::Sender<T>);

impl<T> Clone for WakeSender<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> WakeSender<T> {
    pub(crate) fn new(tx: std::sync::mpsc::Sender<T>) -> Self {
        Self(tx)
    }

    pub(crate) fn inner(&self) -> std::sync::mpsc::Sender<T> {
        self.0.clone()
    }

    pub(crate) fn send(&self, value: T) -> Result<(), std::sync::mpsc::SendError<T>> {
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

pub(crate) struct WakeSyncSender<T>(std::sync::mpsc::SyncSender<T>);

impl<T> Clone for WakeSyncSender<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> WakeSyncSender<T> {
    pub(crate) fn new(tx: std::sync::mpsc::SyncSender<T>) -> Self {
        Self(tx)
    }

    pub(crate) fn send(&self, value: T) -> Result<(), std::sync::mpsc::SendError<T>> {
        let res = self.0.send(value);
        if res.is_ok() {
            wake_ui();
        }
        res
    }

    pub(crate) fn try_send(&self, value: T) -> Result<(), std::sync::mpsc::TrySendError<T>> {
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
        .id()
        .with((caller.file(), caller.line(), caller.column()));
    notify(ui.ctx(), source, text.as_ref());
}

pub fn notify(ctx: &egui::Context, source: egui::Id, text: &str) {
    let now = ctx.input(|input| input.time);
    let viewport = ctx.viewport_id();
    ctx.data_mut(|data| {
        let state =
            data.get_temp_mut_or_default::<Notifications>(egui::Id::new("app-notifications"));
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

pub(crate) fn success_message(ctx: &egui::Context, message: String) {
    success_message_at(ctx, message, None);
}

pub fn cursor_toast_with_fade(
    ctx: &egui::Context,
    key: &'static str,
    cursor_pos: Option<egui::Pos2>,
    duration_secs: f64,
) {
    let pos = cursor_pos.or_else(|| ctx.input(|i| i.pointer.latest_pos().or(i.pointer.interact_pos())));
    let pos = pos.unwrap_or_else(|| ctx.screen_rect().center());
    success_message_at_with_options(ctx, key.to_owned(), Some(pos), duration_secs, true);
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
            data.get_temp_mut_or_default::<Notifications>(egui::Id::new("app-notifications"));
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

    let pending_label_copy_id = egui::Id::new("pending-label-copy-toast");
    let has_label_selection =
        egui::text_selection::LabelSelectionState::load(ctx).has_selection();
    let dragged_release = ctx.input(|i| {
        i.pointer.primary_released()
            && i.pointer
                .press_origin()
                .zip(i.pointer.interact_pos())
                .is_some_and(|(a, b)| a.distance(b) > 3.0)
    });
    if dragged_release && has_label_selection {
        let cursor = ctx.input(|i| i.pointer.latest_pos().or(i.pointer.interact_pos()));
        ctx.data_mut(|d| d.insert_temp(pending_label_copy_id, cursor));
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestCopy);
        ctx.request_repaint();
    }
    let copy_event_for_label = has_label_selection
        && ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)));
    if copy_event_for_label {
        let saved_cursor = ctx
            .data_mut(|d| d.remove_temp::<Option<egui::Pos2>>(pending_label_copy_id))
            .flatten();
        let cursor = saved_cursor
            .or_else(|| ctx.input(|i| i.pointer.latest_pos().or(i.pointer.interact_pos())));
        cursor_toast_with_fade(ctx, "msg.cfe5de1fa143a9e5", cursor, 2.5);
    } else if ctx.output(|o| !o.copied_text.is_empty()) {
        ctx.data_mut(|d| d.remove::<Option<egui::Pos2>>(pending_label_copy_id));
        let cursor = ctx.input(|i| i.pointer.latest_pos().or(i.pointer.interact_pos()));
        cursor_toast_with_fade(ctx, "msg.cfe5de1fa143a9e5", cursor, 2.5);
    }

    let now = ctx.input(|input| input.time);
    let viewport = ctx.viewport_id();
    let notices = ctx.data_mut(|data| {
        let state =
            data.get_temp_mut_or_default::<Notifications>(egui::Id::new("app-notifications"));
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
        egui::Area::new(egui::Id::new("app-notification-overlay"))
            .order(egui::Order::Tooltip)
            .anchor(egui::Align2::RIGHT_TOP, [-12., 12.])
            .interactable(false)
            .show(ctx, |ui| {
                ui.set_max_width((ctx.screen_rect().width() - 24.).clamp(80., 480.));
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
            let alpha = if item.fade {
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
            let screen = ctx.screen_rect();
            let max_w = (screen.width() - 24.0).clamp(80.0, 360.0);
            let font = egui::TextStyle::Body.resolve(&ctx.style());
            let galley = ctx.fonts(|fonts| {
                fonts.layout(visible.to_owned(), font, text_color, max_w - 20.0)
            });
            let box_size = galley.size() + egui::vec2(22.0, 22.0);
            let pos = cursor_toast_position(pointer, box_size, screen);
            egui::Area::new(egui::Id::new("app-cursor-notification-overlay"))
                .order(egui::Order::Tooltip)
                .fixed_pos(pos)
                .interactable(false)
                .show(ctx, |ui| {
                    ui.set_max_width(max_w);
                    let mut frame = egui::Frame::popup(ui.style()).inner_margin(10.);
                    if item.fade && alpha < 1.0 {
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
            let next_delay = if item.fade {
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
        let alpha = if elapsed <= 1.5 {
            1.0
        } else {
            ((3.0 - elapsed) / 1.5).clamp(0.0, 1.0) as f32
        };
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(33));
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
    egui::Frame::none()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0, border))
        .rounding(5.0)
        .inner_margin(egui::Margin::symmetric(8.0, 3.0))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).color(fg).strong());
        });
}



pub fn field_label(ui: &mut Ui, text: impl Into<egui::WidgetText>) -> Response {
    ui.add(
        egui::Label::new(text)
            .extend()
            .sense(Sense::hover())
            .selectable(false),
    )
}

pub(crate) fn checkbox_enabled(ui: &mut Ui, enabled: bool, checked: &mut bool, label: &str) -> Response {
    let effective = enabled && ui.is_enabled();
    if effective {
        return ui.checkbox(checked, label);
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
        ui.painter().rect(square, visuals.rounding, visuals.bg_fill, visuals.bg_stroke);
        if *checked {
            ui.painter().add(egui::Shape::line(
                vec![egui::pos2(mark.left(), mark.center().y), mark.center_bottom(), mark.right_top()],
                visuals.fg_stroke,
            ));
        }
        let text_pos = egui::pos2(rect.left() + inset, rect.center().y - galley.size().y * 0.5);
        ui.painter().galley(text_pos, galley, visuals.text_color());
        response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, false, *checked, label));
        response
    }).inner
}

pub(crate) fn button_enabled(ui: &mut Ui, enabled: bool, label: impl Into<egui::WidgetText>) -> Response {
    let effective = enabled && ui.is_enabled();
    let button = egui::Button::new(label);
    ui.add_enabled(effective, if effective { button } else { button.sense(Sense::hover()) })
}

pub(crate) fn selectable_value_enabled<Value: PartialEq>(
    ui: &mut Ui,
    enabled: bool,
    current_value: &mut Value,
    selected_value: Value,
    text: impl Into<egui::WidgetText>,
) -> Response {
    let effective = enabled && ui.is_enabled();
    if effective {
        return ui.selectable_value(current_value, selected_value, text);
    }
    let selected = *current_value == selected_value;
    ui.add_enabled_ui(false, |ui| {
        let galley = text
            .into()
            .into_galley(ui, None, ui.available_width().max(0.0), egui::TextStyle::Button);
        let padding = ui.spacing().button_padding;
        let size = (galley.size() + padding * 2.0).max(ui.spacing().interact_size);
        let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
        let visuals = ui.style().interact_selectable(&response, selected);
        if selected {
            ui.painter().rect(
                rect,
                visuals.rounding,
                visuals.weak_bg_fill,
                visuals.bg_stroke,
            );
        }
        let text_pos = egui::pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        );
        ui.painter().galley(text_pos, galley, visuals.text_color());
        response
    })
    .inner
}

pub(crate) fn text_edit_enabled<'a>(
    ui: &mut Ui,
    enabled: bool,
    edit: egui::TextEdit<'a>,
) -> Response {
    let effective = enabled && ui.is_enabled();
    if effective {
        pasteable_singleline(ui, edit)
    } else {
        ui.add_enabled(
            false,
            edit.interactive(false).desired_width(ui.available_width()),
        )
    }
}

pub fn clear_secret_text_edit_state(ctx: &egui::Context, id: egui::Id) {
    let mut state = egui::text_edit::TextEditState::default();
    state.clear_undoer();
    state.store(ctx, id);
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
        if ui.memory(|memory| memory.has_focus(id)) {
            ui.input_mut(|input| {
                for event in &mut input.events {
                    if let egui::Event::Paste(pasted) = event {
                        pasted.retain(|c| {
                            !c.is_control()
                                && !matches!(
                                    c,
                                    '\u{200b}' | '\u{2028}' | '\u{2029}' | '\u{2060}' | '\u{feff}'
                                )
                        });
                    }
                }
            });
        }
        let mut edit = egui::TextEdit::singleline(text)
            .id(id)
            .password(true)
            .desired_width(f32::INFINITY);
        let mut output = if let Some(size) = size {
            edit = edit.min_size(size);
            ui.allocate_ui_with_layout(
                size,
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| edit.show(ui),
            )
            .inner
        } else {
            edit.show(ui)
        };
        output.state.clear_undoer();
        if text.is_empty() {
            output.state.cursor.set_char_range(None);
        }
        output.state.store(ui.ctx(), output.response.id);
        text_edit_context_menu(&output.response, true);
        output.response
    } else {
        if text.is_empty() {
            clear_secret_text_edit_state(ui.ctx(), id);
        }
        let edit = egui::TextEdit::singleline(text)
            .id(id)
            .password(true)
            .interactive(false)
            .desired_width(f32::INFINITY);
        if let Some(size) = size {
            ui.add_enabled_ui(false, |ui| ui.add_sized(size, edit)).inner
        } else {
            ui.add_enabled(false, edit)
        }
    }
}

pub(crate) fn sized_text_edit_enabled<'a>(
    ui: &mut Ui,
    enabled: bool,
    size: impl Into<egui::Vec2>,
    edit: egui::TextEdit<'a>,
) -> Response {
    let effective = enabled && ui.is_enabled();
    let size = size.into();
    if effective {
        let id = ui.next_auto_id();
        if ui.memory(|memory| memory.has_focus(id)) {
            ui.input_mut(|input| {
                for event in &mut input.events {
                    if let egui::Event::Paste(text) = event {
                        text.retain(|c| {
                            !c.is_control()
                                && !matches!(
                                    c,
                                    '\u{200b}' | '\u{2028}' | '\u{2029}' | '\u{2060}' | '\u{feff}'
                                )
                        });
                        text.truncate(text.trim_end().len());
                    }
                }
            });
        }
        let response = ui.add_sized(size, edit.id(id).desired_width(f32::INFINITY));
        text_edit_context_menu(&response, true);
        response
    } else {
        ui.add_enabled_ui(false, |ui| {
            ui.add_sized(size, edit.interactive(false).desired_width(f32::INFINITY))
        })
        .inner
    }
}

pub(crate) fn drag_value_enabled<Num: egui::emath::Numeric>(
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
                        .horizontal_align(egui::Align::Center)
                        .desired_width(f32::INFINITY),
                )
            })
            .inner;
    }
    let id = ui.next_auto_id();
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
            .horizontal_align(egui::Align::Center)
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
                    let p = range.primary.index.min(len);
                    let s = range.secondary.index.min(len);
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

pub(crate) fn combo_box_enabled<R>(
    ui: &mut Ui,
    enabled: bool,
    id_salt: impl std::hash::Hash,
    width: Option<f32>,
    wrap: bool,
    selected_text: impl Into<egui::WidgetText>,
    menu_contents: impl FnOnce(&mut Ui) -> R,
) -> Response {
    let effective = enabled && ui.is_enabled();
    if effective {
        let mut combo = egui::ComboBox::from_id_salt(id_salt).selected_text(selected_text);
        if let Some(w) = width {
            combo = combo.width(w);
        }
        if wrap {
            combo = combo.wrap();
        }
        combo.show_ui(ui, menu_contents).response
    } else {
        ui.add_enabled_ui(false, |ui| {
            let text = selected_text.into();
            let desired_w = width.unwrap_or_else(|| ui.spacing().combo_width);
            let icon_space = 18.0;
            let wrap_width = (desired_w - ui.spacing().button_padding.x * 2.0 - icon_space).max(24.0);
            let galley = text.into_galley(ui, wrap.then_some(egui::TextWrapMode::Wrap), wrap_width, egui::TextStyle::Button);
            let height = (galley.size().y + ui.spacing().button_padding.y * 2.0).max(ui.spacing().interact_size.y);
            let actual_w = if width.is_some() {
                desired_w
            } else {
                (galley.size().x + ui.spacing().button_padding.x * 2.0 + icon_space).max(desired_w)
            };
            let (rect, response) = ui.allocate_exact_size(egui::vec2(actual_w, height), Sense::hover());
            let visuals = ui.style().interact(&response);
            ui.painter().rect(rect, visuals.rounding, visuals.bg_fill, visuals.bg_stroke);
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
            response
        })
        .inner
    }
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
                        let mut cache = shared.lock().unwrap_or_else(|e| e.into_inner());
                        if cache.get(&key).is_none_or(|value| value.widths.is_empty()) {
                            cache.insert(key, value);
                        }
                        drop(cache);
                        ctx.request_repaint();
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
                            if entry.widths != widths {
                                entry.widths = widths;
                                entry.error = None;
                                entry.generation = entry.generation.wrapping_add(1);
                            }
                            drop(cache);
                            ctx.request_repaint();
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
                        if let Some(value) = cache.get_mut(&key) {
                            value.error = error;
                        }
                        drop(cache);
                        ctx.request_repaint();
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
    let done = egui::Id::new((&key, "restored-gen"));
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
        let panel_id = egui::Id::new(id);
        let mut rect = egui::containers::panel::PanelState::load(ctx, panel_id)
            .map(|state| state.rect)
            .unwrap_or(ctx.screen_rect());
        rect.max.x = rect.min.x + width.min(ctx.screen_rect().width() * 0.8);
        ctx.data_mut(|data| {
            data.insert_persisted(panel_id, egui::containers::panel::PanelState { rect });
            data.insert_temp(done, Some(value.generation));
        });
    }
}
pub fn set_side_panel_width(ctx: &egui::Context, id: &str, width: f32) {
    if !width.is_finite() || width < 32. {
        return;
    }
    let panel_id = egui::Id::new(id);
    let mut rect = egui::containers::panel::PanelState::load(ctx, panel_id)
        .map(|state| state.rect)
        .unwrap_or(ctx.screen_rect());
    rect.max.x = rect.min.x + width.min(ctx.screen_rect().width() * 0.8);
    ctx.data_mut(|data| {
        data.insert_persisted(panel_id, egui::containers::panel::PanelState { rect });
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
            ui.id().with(&key),
            Sense {
                focusable: false,
                ..Sense::click_and_drag()
            },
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
            2.
        } else {
            1.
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

pub fn resizable_columns<R>(
    ui: &mut Ui,
    key: &str,
    count: usize,
    contents: impl FnOnce(&mut [Ui]) -> R,
) -> R {
    resizable_columns_with_defaults(ui, key, count, &[], contents)
}

pub(crate) fn resizable_columns_with_defaults<R>(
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
    let height_id = ui.id().with((&key, "panel-height"));
    let previous_height = ui
        .ctx()
        .data(|data| data.get_temp::<f32>(height_id))
        .unwrap_or(ui.available_height().min(ui.ctx().screen_rect().height()))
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
                ui.id().with((&key, index)),
                Sense { focusable: false, ..Sense::click_and_drag() },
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
    
    for (index, active) in dividers {
        let x = origin.x + widths[..=index].iter().sum::<f32>() + gap * index as f32 + gap * 0.5;
        
        ui.painter().line_segment(
            [
                egui::pos2(x, origin.y),
                egui::pos2(x, origin.y + height.max(CONTROL)),
            ],
            Stroke::new(
                if active { 2. } else { 1. },
                ui.visuals()
                    .selection
                    .stroke
                    .color
                    .gamma_multiply(if active { 1. } else { 0.45 }),
            ),
        );
    }
    
    ui.advance_cursor_after_rect(egui::Rect::from_min_size(origin, egui::vec2(width, height)));
    result
}

pub(crate) fn reveal_focused(ui: &Ui, response: &Response) {
    if response.has_focus() && !ui.clip_rect().contains_rect(response.rect) {
        response.scroll_to_me(None);
    }
}

pub(crate) fn reveal_focused_child(ui: &Ui) {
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

pub(crate) fn remote_sessions_menu(
    ui: &mut Ui,
    rdp: &mut crate::rdp::Manager,
    vnc: &mut crate::vnc::Manager,
) {
    let rdp_live = rdp.live_count();
    let vnc_live = vnc.live_count();
    if rdp_live + vnc_live == 0 {
        return;
    }
    let menu = ui.menu_button(format!("RDP/VNC: {}", rdp_live + vnc_live), |ui| {
        if ui
            .add_enabled(
                rdp_live > 0,
                egui::Button::new(crate::tr_format!("msg.b80e347af8a9bdee", rdp_live = rdp_live)),
            )
            .clicked()
        {
            rdp.visible = true;
            crate::rdp::Manager::focus_window(ui.ctx());
            ui.close_menu();
        }
        let show_vnc = ui.add_enabled(
            vnc_live > 0,
            egui::Button::new(crate::tr_format!("msg.bd52722a6e1c21e7", vnc_live = vnc_live)),
        );
        
        if show_vnc.clicked() {
            vnc.visible = true;
            crate::vnc::Manager::focus_window(ui.ctx());
            ui.close_menu();
        }
        let disconnect = ui.button(crate::i18n::text("msg.ae32037791c45ec1"));
        
        if disconnect.clicked() {
            rdp.disconnect_all();
            vnc.disconnect_all();
            ui.close_menu();
        }
    });
    
    menu.response
        .on_hover_text(crate::i18n::text("msg.7c35f67fc83bae8a"));
}

#[derive(Clone, Copy, Debug)]
pub enum Icon {
    Compare,
    Vault,
    NewConnection,
    DualPane,
    SplitTerminals,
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
    Connections,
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
}

pub fn icon_button(ui: &mut Ui, icon: Icon, tip: &str, selected: bool, enabled: bool) -> Response {
    sized_icon_button(ui, icon, tip, selected, enabled, CONTROL, 0.)
}

pub(crate) fn pulsing_icon_button(
    ui: &mut Ui,
    icon: Icon,
    tip: &str,
    selected: bool,
    enabled: bool,
    animate: bool,
) -> Response {
    let pulse = if animate {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
        let phase = ui.input(|input| input.time) * std::f64::consts::PI / 1.4;
        0.25 + 0.75 * phase.sin().powi(2) as f32
    } else {
        0.0
    };
    sized_icon_button(ui, icon, tip, selected, enabled, CONTROL, pulse)
}

pub(crate) fn sliding_chevron(ui: &mut Ui, tip: &str, animate: bool) -> Response {
    pulsing_icon_button(ui, Icon::ChevronLeft, tip, false, true, animate)
}

pub(crate) fn sized_icon_button(
    ui: &mut Ui,
    icon: Icon,
    tip: &str,
    selected: bool,
    enabled: bool,
    size: f32,
    pulse: f32,
) -> Response {
    let effective = enabled && ui.is_enabled();
    ui.add_enabled(effective, |ui: &mut Ui| {
        let sense = if effective { Sense::click() } else { Sense::hover() };
        let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(size), sense);
        
        if ui.is_rect_visible(rect) {
            let visuals = ui.style().interact_selectable(&response, selected);
            let background = rect.shrink(1.5);
            ui.painter()
                .rect(background, 5.0, visuals.weak_bg_fill, visuals.bg_stroke);
            if response.has_focus() {
                ui.painter()
                    .rect_stroke(background, 5.0, ui.visuals().selection.stroke);
            }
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
        response.on_hover_text(tip)
    })
}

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
        let (rect, response) = ui.allocate_exact_size(egui::vec2(width, CONTROL), sense);
        if ui.is_rect_visible(rect) {
            let visuals = ui.style().interact(&response);
            let background = rect.shrink(1.5);
            ui.painter()
                .rect(background, 5.0, visuals.weak_bg_fill, visuals.bg_stroke);
            if response.has_focus() {
                ui.painter()
                    .rect_stroke(background, 5.0, ui.visuals().selection.stroke);
            }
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
        response.on_hover_text(label)
    })
}

pub fn upward_icon_menu<R>(
    ui: &mut Ui, icon: Icon, tip: &str, contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    let response = icon_button(ui, icon, tip, false, true);
    let popup = response.id.with("upward-menu");
    let mut open = ui.ctx().data(|data| data.get_temp::<bool>(popup).unwrap_or(false));
    if response.clicked() { open = !open; }
    let inner = open.then(|| {
        let nested = ui.memory(|memory| memory.any_popup_open());
        let screen = ui.ctx().screen_rect();
        let popup_width = (screen.width() - 24.).clamp(1., 360.);
        let available_above = (response.rect.top() - screen.top() - 8.).max(64.);
        let popup_bounds = egui::Rect::from_min_max(
            screen.min,
            egui::pos2(screen.max.x, response.rect.top()),
        );
        let area = egui::Area::new(popup)
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(response.rect.left_top())
            .constrain_to(popup_bounds)
            .default_size(egui::vec2(popup_width, available_above))
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(popup_width);
                    contents(ui)
                }).inner
            });
        if !nested && ((response.clicked_elsewhere() && area.response.clicked_elsewhere())
            || ui.input(|i| i.key_pressed(egui::Key::Escape))) {
            open = false;
        }
        area.inner
    });
    ui.ctx().data_mut(|data| data.insert_temp(popup, open));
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

pub(crate) fn sized_icon_menu<R>(
    ui: &mut Ui,
    icon: Icon,
    tip: &str,
    size: f32,
    contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    let bar_id = ui.id();
    let mut bar_state = egui::menu::BarState::load(ui.ctx(), bar_id);
    let response = sized_icon_button(ui, icon, tip, false, true, size, 0.);
    let inner = bar_state.bar_menu(&response, contents).map(|menu| menu.inner);
    bar_state.store(ui.ctx(), bar_id);
    egui::InnerResponse::new(inner, response)
}

pub(crate) fn text_edit_context_menu(response: &Response, editable: bool) {
    response.context_menu(|ui| {
        for (key, shortcut, requires_edit, cmd) in [
            ("msg.1ea87aea0a4f1c25", "Ctrl+X", true, egui::ViewportCommand::RequestCut),
            ("msg.1ecddf40bfeb28ab", "Ctrl+C", false, egui::ViewportCommand::RequestCopy),
            ("msg.ec79f4d0c884351f", "Ctrl+V", true, egui::ViewportCommand::RequestPaste),
        ] {
            if ui
                .add_enabled(
                    !requires_edit || editable,
                    egui::Button::new(crate::i18n::text(key)).shortcut_text(shortcut),
                )
                .clicked()
            {
                ui.close_menu();
                response.request_focus();
                ui.ctx().send_viewport_cmd(cmd);
            }
        }
        ui.separator();
        if ui
            .add(
                egui::Button::new(crate::i18n::text("msg.694df0097fdefe5a"))
                    .shortcut_text("Ctrl+A"),
            )
            .clicked()
        {
            ui.close_menu();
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

pub(crate) fn pasteable_singleline_with_id(
    ui: &mut Ui,
    id: egui::Id,
    field: egui::TextEdit<'_>,
) -> Response {
    if ui.memory(|memory| memory.has_focus(id)) {
        ui.input_mut(|input| {
            for event in &mut input.events {
                if let egui::Event::Paste(text) = event {
                    text.retain(|c| {
                        !c.is_control()
                            && !matches!(
                                c,
                                '\u{200b}' | '\u{2028}' | '\u{2029}' | '\u{2060}' | '\u{feff}'
                            )
                    });
                    text.truncate(text.trim_end().len());
                }
            }
        });
    }
    let response = ui.add(field.id(id));
    text_edit_context_menu(&response, ui.is_enabled());
    response
}

pub(crate) fn pasteable_singleline(ui: &mut Ui, field: egui::TextEdit<'_>) -> Response {
    pasteable_singleline_with_id(
        ui,
        ui.next_auto_id(),
        field.desired_width(ui.available_width()),
    )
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
            Sense {
                focusable: false,
                ..Sense::drag()
            },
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
}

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
    let open = ui.memory(|m| m.is_popup_open(id));
    let button = icon_button(ui, Icon::Search, tip, open, true);
    let request = ui.make_persistent_id("open-tab-search-request");
    if ui
        .data_mut(|d| d.remove_temp::<bool>(request))
        .unwrap_or(false)
    {
        ui.memory_mut(|m| m.open_popup(id));
    } else if button.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    egui::popup_below_widget(
        ui,
        id,
        &button,
        egui::popup::PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            ui.set_width(760.0_f32.min(ui.ctx().screen_rect().width() - 16.).max(1.));
            let mut query = if open {
                ui.data(|d| d.get_temp::<String>(id)).unwrap_or_default()
            } else {
                String::new()
            };
            let input = ui.add(
                egui::TextEdit::singleline(&mut query)
                    .hint_text(tip)
                    .desired_width(f32::INFINITY),
            );
            if !open {
                input.request_focus();
            }
            let enter = input.lost_focus()
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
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
            let mut choice = if enter {
                matches.first().copied()
            } else {
                None
            };
            let width = 760.0_f32
                .min(ui.ctx().screen_rect().width() - 16.)
                .max(1.);
            let columns = ((width / 195.) as usize).clamp(1, 3).max(1);
            let stable_rows = tabs.len().div_ceil(columns);
            let body_height = (stable_rows as f32 * 60.)
                .min((ui.ctx().screen_rect().height() * 0.5).min(380.))
                .max(70.);
            let (body, _) =
                ui.allocate_exact_size(egui::vec2(width, body_height), Sense::hover());
            ui.ctx().data_mut(|data| {
                data.insert_temp(egui::Id::new("tab-picker-body-height"), body.height())
            });
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(body), |ui| {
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
                                for &index in &matches[row * card_columns
                                    ..((row + 1) * card_columns).min(matches.len())]
                                {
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
                                    let visuals = ui
                                        .style()
                                        .interact_selectable(&response, index == selected);
                                    ui.painter().rect(
                                        rect.shrink(1.),
                                        9.,
                                        visuals.weak_bg_fill,
                                        visuals.bg_stroke,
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
                                        Stroke::new(1.5, visuals.text_color()),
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
                ui.memory_mut(|m| m.close_popup());
            }
            choice
        },
    )
    .flatten()
}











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
    let font = egui::TextStyle::Button.resolve(ui.style());
    let reserved = if duplicate { CONTROL + GAP } else { 0.0 };
    const MIN_TAB_WIDTH: f32 = 148.;
    let cap = (ui.available_width() - reserved - 2.0 * (CONTROL + GAP)).max(MIN_TAB_WIDTH);
    let widths: Vec<_> = tabs
        .iter()
        .map(|(_, title)| {
            (ui.painter()
                .layout_no_wrap(title.clone(), font.clone(), ui.visuals().text_color())
                .size()
                .x
                + 46.0)
                .clamp(MIN_TAB_WIDTH, cap)
        })
        .collect();
    let total = widths.iter().sum::<f32>() + GAP * tabs.len().saturating_sub(1) as f32;
    let overflow = total > ui.available_width() - reserved;
    let width = if overflow {
        (ui.available_width() - reserved - 2.0 * (CONTROL + GAP)).max(64.0)
    } else {
        total.max(1.0)
    };
    let max_offset = (total - width).max(0.0);
    *offset = offset.clamp(0.0, max_offset);
    let selected_id = tabs.get(selected).map(|tab| tab.0);
    let id = ui.id().with("visible-terminal-tab");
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
                ui.allocate_space(egui::vec2(CONTROL, 36.0));
            }
        }
        ui.allocate_ui_with_layout(
            egui::vec2(width, 36.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                let output = egui::ScrollArea::horizontal()
                    .id_salt("terminal-tab-scroll")
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .horizontal_scroll_offset(*offset)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for (index, (id, title)) in tabs.iter().enumerate() {
                                ui.push_id(id, |ui| {
                                    let is_ended = ended.get(index).copied().unwrap_or(false);
                                    let is_pinned = pinned.get(index).copied().unwrap_or(false);
                                    let (response, close, pin_resp) = plaque(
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
                                    );
                                    if response.double_clicked_by(egui::PointerButton::Primary) {
                                        action.double_clicked = Some(index);
                                    } else if response.clicked() {
                                        action.selected = Some(index);
                                    }
                                    if pin_resp.is_some_and(|r| r.clicked()) {
                                        action.toggle_pin = Some(index);
                                    }
                                    if !is_pinned && close.clicked() {
                                        action.close = Some(index);
                                    }
                                    response.context_menu(|ui| {
                                        let can_manage = supports_terminal_actions
                                            .get(index)
                                            .copied()
                                            .unwrap_or(true);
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
                                            ui.close_menu();
                                        }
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
                                            ui.close_menu();
                                        }
                                        ui.separator();
                                        if is_ended {
                                            if ui
                                                .button(crate::i18n::text("msg.36b4c0b07f08c596"))
                                                .clicked()
                                            {
                                                action.connect = Some(index);
                                                ui.close_menu();
                                            }
                                        } else if ui
                                            .button(crate::i18n::text("msg.dd8dcdb10a840eae"))
                                            .clicked()
                                        {
                                            action.disconnect = Some(index);
                                            ui.close_menu();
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
                                            ui.close_menu();
                                        }
                                    });
                                });
                            }
                        });
                    });
                *offset = output.state.offset.x;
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
                ui.allocate_space(egui::vec2(CONTROL, 36.0));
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
    ui.add(button)
}

pub fn primary_enabled(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    let effective = enabled && ui.is_enabled();
    let button = primary_button(ui, label);
    ui.add_enabled(
        effective,
        if effective {
            button
        } else {
            button.sense(Sense::hover())
        },
    )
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
                
            });
            cancelled |= ui.input(|i| i.key_pressed(egui::Key::Escape));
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

pub(crate) fn profile_save_button_with_hover(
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
    
    if existing {
        confirm_save(ui.ctx(), response.id, response.clicked())
    } else {
        response.clicked()
    }
}

fn action_wrap(ui: &Ui) -> bool {
    if ui.available_width() + 40. < ui.ctx().screen_rect().width() {
        return true;
    }
    let maximum = ui.ctx().data(|data| {
        data.get_temp::<f32>(egui::Id::new((
            "dialog-max-inner-width",
            ui.ctx().viewport_id(),
        )))
    });
    maximum.is_none_or(|maximum| ui.ctx().screen_rect().width() >= maximum - 2.)
}

fn remember_action_width(ui: &Ui, rect: egui::Rect) {
    let screen = ui.ctx().screen_rect();
    let overflow = screen.left() + 12. - rect.left();
    if overflow <= 1. {
        return;
    }
    let width = screen.width() + overflow;
    let key = egui::Id::new(("dialog-action-width", ui.ctx().viewport_id()));
    ui.ctx().data_mut(|data| {
        let previous = data.get_temp::<f32>(key).unwrap_or(0.);
        data.insert_temp(key, previous.max(width));
    });
}

pub fn right_actions<R>(
    ui: &mut Ui,
    contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    let wrap = action_wrap(ui);
    ui.horizontal_wrapped(|ui| {
        let row = ui.with_layout(
            egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(wrap),
            contents,
        );
        remember_action_width(ui, row.response.rect);
        row.inner
    })
}

pub(crate) fn snapshot_recovery_actions(ui: &mut Ui) -> (bool, bool) {
    let mut reset = false;
    let mut reload = false;
    right_actions(ui, |ui| {
        let read = ui.add(egui::Button::new(crate::i18n::text("msg.9098b3954e7253ed")).wrap());
        let create = ui.add(egui::Button::new(crate::i18n::text("msg.ad9a55c3de21fc4d")).wrap());
        reload = read.clicked();
        reset = create.clicked();
        
        
    });
    (reset, reload)
}

pub(crate) fn application_exit_actions(ui: &mut Ui) -> (bool, bool) {
    let mut exit = false;
    let mut cancel = false;
    dialog_actions(ui, |ui| {
        let back = ui.button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"));
        let action = primary_action(ui, crate::i18n::text("msg.5690c2e63b9da5a0"));
        exit = action.clicked();
        cancel = back.clicked();
        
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
        let screen = ui.ctx().screen_rect();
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
            data.insert_temp(egui::Id::new(("dialog-footer-seen", viewport)), true);
        });
        let slot_rect = ui.ctx().data(|data| {
            data.get_temp::<egui::Rect>(egui::Id::new(("dialog-footer-rect", viewport)))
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
            egui::LayerId::new(layer_order, id),
            id,
            egui::UiBuilder::new()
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
        footer.interact(rect, id.with("background"), egui::Sense { focusable: false, ..egui::Sense::click() });
        let inner = contents(&mut footer);
        remember_action_width(&footer, footer.min_rect());
        let response = egui::InnerResponse {
            inner,
            response: footer.response(),
        };
        let needed = footer.min_rect().height().max(CONTROL);
        let reserved_key = egui::Id::new(("dialog-footer-reserved", viewport));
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
        
        response
    } else {
        right_actions(ui, contents)
    }
}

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
    let font = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(title.to_owned(), font, ui.visuals().text_color());
    let pin_reserve = if show_pin { 22.0 } else { 0.0 };
    let width = width.unwrap_or_else(|| (galley.size().x + 46.0 + pin_reserve).min(280.0));
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 36.0), Sense::hover());
    let pin_rect = show_pin.then(|| {
        egui::Rect::from_min_size(
            egui::pos2(rect.left() + 4.0, rect.center().y - 10.0),
            egui::vec2(20.0, 20.0),
        )
    });
    let close_rect = egui::Rect::from_min_size(
        egui::pos2(rect.right() - 26.0, rect.top() + 3.0),
        egui::vec2(22.0, 22.0),
    );
    let title_left = pin_rect.map_or(rect.left(), |r| r.right() + 2.0);
    let title_rect = egui::Rect::from_min_max(
        egui::pos2(title_left, rect.top()),
        egui::pos2(close_rect.left() - 2.0, rect.bottom()),
    );
    let pin_resp = pin_rect.map(|r| {
        ui.interact(r, ui.id().with("pin"), Sense::click())
            .on_hover_text(crate::i18n::text(if pinned {
                "msg.9fb423fbc9181142"
            } else {
                "msg.22d1d6cdd386d5ff"
            }))
    });
    let response = ui.interact(title_rect, ui.id().with("select"), Sense::click());
    let close = ui
        .interact(
            close_rect,
            ui.id().with("close"),
            if pinned { Sense::hover() } else { Sense::click() },
        )
        .on_hover_text(tip);
    let visuals = ui.style().interact_selectable(&response, selected);
    let ended_fill = egui::Color32::from_rgb(58, 60, 64);
    let ended_ink = egui::Color32::from_rgb(138, 142, 148);
    let pulse_green = reconnected && !selected && !ended;
    let (fill, stroke, text_color) = if pulse_green {
        let t = ui.input(|i| i.time);
        let phase = ((t * 3.2).sin() as f32 * 0.5 + 0.5).clamp(0.0, 1.0);
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
        let lerp = |a: u8, b: u8| -> u8 {
            (a as f32 + (b as f32 - a as f32) * phase).round().clamp(0.0, 255.0) as u8
        };
        (
            egui::Color32::from_rgb(lerp(20, 42), lerp(74, 158), lerp(36, 76)),
            Stroke::new(1.5, egui::Color32::from_rgb(lerp(62, 118), lerp(196, 255), lerp(104, 150))),
            egui::Color32::WHITE,
        )
    } else if ended {
        (
            ended_fill,
            Stroke::new(1., egui::Color32::from_rgb(96, 100, 106)),
            ended_ink,
        )
    } else if activity {
        (
            visuals.weak_bg_fill,
            Stroke::new(1., egui::Color32::from_rgb(79, 175, 240)),
            visuals.text_color(),
        )
    } else {
        (visuals.weak_bg_fill, visuals.bg_stroke, visuals.text_color())
    };
    ui.painter().rect(rect.shrink(1.0), 5.0, fill, stroke);
    if let (Some(r), Some(pr)) = (pin_rect, &pin_resp) {
        if pr.hovered() {
            let pvis = ui.style().interact(pr);
            ui.painter().rect(r.shrink(1.0), 4.0, pvis.weak_bg_fill, pvis.bg_stroke);
        }
        let pin_color = if pinned {
            egui::Color32::from_rgb(245, 168, 72)
        } else if pr.hovered() {
            ui.visuals().strong_text_color()
        } else {
            ui.visuals().weak_text_color()
        };
        paint_icon(ui, r.shrink(3.5), Icon::Pin, Stroke::new(1.4, pin_color));
    }
    let text_rect = title_rect.shrink2(egui::vec2(6.0, 0.0));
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
        );
    }
    let close_stroke = if pinned {
        Stroke::new(1.2, ui.visuals().weak_text_color().gamma_multiply(0.35))
    } else {
        ui.style().interact(&close).fg_stroke
    };
    paint_icon(ui, close_rect.shrink(4.0), action, close_stroke);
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

pub(crate) fn icon_label_elided(
    ui: &mut Ui,
    icon: Icon,
    text: &str,
    selected: bool,
    height: f32,
) -> (Response, bool) {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        Sense::click_and_drag(),
    );
    let visuals = ui.style().interact_selectable(&response, selected);
    let painter = ui.painter_at(rect.shrink(0.5));
    if selected || response.hovered() {
        painter.rect(
            rect.shrink(1.5),
            4.0,
            visuals.weak_bg_fill,
            visuals.bg_stroke,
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
    let galley = ui.fonts(|fonts| fonts.layout_job(job));
    let elided = galley.elided;
    painter.galley(
        egui::pos2(rect.left() + 30.0, rect.center().y - galley.size().y * 0.5),
        galley,
        visuals.text_color(),
    );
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
            box_at(0., 1., 6., 15.);
            box_at(10., 1., 16., 15.);
            line(&[(3., 5.), (13., 5.)]);
            line(&[(10., 3.), (13., 5.), (10., 7.)]);
            line(&[(13., 11.), (3., 11.)]);
            line(&[(6., 9.), (3., 11.), (6., 13.)]);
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

        Icon::SplitTerminals => {
            box_at(0., 2., 7., 14.);
            box_at(9., 2., 16., 14.);
            line(&[(1.5, 5.), (3.5, 7.), (1.5, 9.)]);
            line(&[(4., 11.), (6., 11.)]);
            line(&[(10.5, 5.), (12.5, 7.), (10.5, 9.)]);
            line(&[(13., 11.), (15., 11.)]);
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
            ui.painter()
                .circle_filled(p(8., 8.), rect.width() * 0.32, stroke.color);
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
            let center = rect.center();
            let peak = egui::pos2(center.x, rect.top());
            ui.painter().add(egui::Shape::line(
                vec![rect.left_bottom(), peak, rect.right_bottom()], stroke,
            ));
            ui.painter().line_segment([
                egui::pos2(center.x - rect.width() * 0.27, center.y + 2.),
                egui::pos2(center.x + rect.width() * 0.27, center.y + 2.),
            ], stroke);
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
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "AI",
                egui::FontId::proportional(rect.height()),
                stroke.color,
            );
        }
        Icon::HistoryBubble => {
            box_at(1., 2., 15., 12.);
            line(&[(4., 12.), (4., 15.), (8., 12.)]);
            for x in [5., 8., 11.] {
                ui.painter().circle_filled(p(x, 7.), 0.9, stroke.color);
            }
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
        Icon::Macros => paint_icon(ui, rect, Icon::Play, stroke),
        Icon::Connections => {
            for x in [1., 6., 11.] {
                box_at(x, 2., x + 4., 15.);
                line(&[(x + 1., 5.), (x + 3., 5.)]);
                line(&[(x + 1., 12.), (x + 3., 12.)]);
            }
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
            box_at(1., 1., 11., 14.);
            line(&[(1., 5.), (11., 5.)]);
            line(&[(1., 9.), (11., 9.)]);
            line(&[(5., 1.), (5., 14.)]);
            line(&[(13., 2.), (13., 11.)]);
            line(&[(10., 8.), (13., 11.), (16., 8.)]);
            ui.painter().rect_filled(
                egui::Rect::from_min_max(p(1., 9.), p(11., 16.)),
                0.,
                ui.visuals().extreme_bg_color,
            );
            ui.painter().text(
                p(6., 12.5),
                egui::Align2::CENTER_CENTER,
                "XLS",
                egui::FontId::monospace(rect.height() * 0.29),
                stroke.color,
            );
        }
        Icon::Refresh => {
            line(&[
                (14., 6.),
                (12., 3.),
                (8., 2.),
                (4., 4.),
                (2., 8.),
                (4., 12.),
                (8., 14.),
                (12., 12.),
            ]);
            line(&[(10., 6.), (14., 6.), (14., 2.)]);
        }
        Icon::Transfer => {
            line(&[(1., 5.), (14., 5.), (11., 2.)]);
            line(&[(15., 11.), (2., 11.), (5., 14.)]);
        }
        Icon::Rename => {
            line(&[(1., 12.), (3., 4.), (5., 12.)]);
            line(&[(2., 9.), (4., 9.)]);
            line(&[(8., 2.), (14., 2.)]);
            line(&[(11., 2.), (11., 14.)]);
            line(&[(8., 14.), (14., 14.)]);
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
        Icon::Archive | Icon::Extract => {
            box_at(2., 6., 14., 14.);
            box_at(1., 3., 15., 6.);
            if matches!(icon, Icon::Extract) {
                line(&[(8., 12.), (8., 7.)]);
                line(&[(5., 10.), (8., 7.), (11., 10.)]);
            } else {
                line(&[(6., 9.), (10., 9.)]);
            }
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
            for (y, knob) in [(3., 5.), (8., 11.), (13., 7.)] {
                line(&[(2., y), (14., y)]);
                ui.painter().circle_filled(p(knob, y), rect.width() / 9., stroke.color);
            }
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
        Icon::Close => {
            line(&[(3., 3.), (13., 13.)]);
            line(&[(13., 3.), (3., 13.)]);
        }
    }
}





pub fn tree_menu_item(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    tree_menu_item_selected(ui, label, enabled, false)
}

pub(crate) fn tree_menu_item_selected(
    ui: &mut Ui, label: &str, enabled: bool, selected: bool,
) -> Response {
    let response = ui.add_enabled(
        enabled,
        egui::Button::new(format!("      {label}")).frame(false).selected(selected),
    );
    response.widget_info(|| egui::WidgetInfo::selected(
        egui::WidgetType::Button, response.enabled(), selected, label,
    ));
    let amount =
        ui.ctx()
            .animate_bool_with_time(response.id.with("tree-dot"), selected || response.hovered(), 0.10);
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
    response
}

#[derive(Default)]
pub(crate) struct ValueFilter {
    selected: std::collections::BTreeSet<String>,
    search: String,
}
impl ValueFilter {
    pub(crate) fn matches(&self, value: &str) -> bool {
        self.selected.is_empty() || self.selected.contains(value)
    }
    pub(crate) fn show(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        label: &str,
        values: impl Iterator<Item = String>,
    ) {
        self.show_mapped(ui, id, label, values, |value| value.to_owned());
    }
    pub(crate) fn show_mapped(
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
                ui.add(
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




