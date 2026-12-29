use crate::globe::{canvas_rgba as rgba, scene_random};
use eframe::egui::{self, epaint, Align2, Color32, FontId, Pos2, Rect, Stroke, Vec2};
use std::{collections::BTreeMap, sync::mpsc, time::Duration};

const LAYOUT: &str = "welcome-server-layout.json";

type Positions = BTreeMap<String, [f32; 2]>;

pub struct ServerTarget {
    pub key: String,
    pub label: String,
    pub address: String,
    pub group: String,
    pub ping_host: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum CardContextAction {
    Connect(usize),
    Edit(usize),
    Duplicate(usize),
    Delete(usize),
    ResetPosition(usize),
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WelcomeCardSnapshot {
    pub key: String,
    pub label: String,
    pub address: String,
    pub group: String,
    pub selected: bool,
    pub reachability: String,
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WelcomeSnapshot {
    pub query: String,
    pub page: usize,
    pub total_matches: usize,
    pub selected_key: Option<String>,
    pub cards: Vec<WelcomeCardSnapshot>,
}

#[cfg_attr(not(test), allow(dead_code))]
fn sanitize_snapshot_address(address: &str) -> String {
    let trimmed = address.trim();
    let (prefix, rest) = if let Some(idx) = trimmed.find("://") {
        (&trimmed[..idx + 3], &trimmed[idx + 3..])
    } else {
        ("", trimmed)
    };
    if let Some((userinfo, host)) = rest.rsplit_once('@') {
        if let Some((user, _)) = userinfo.split_once(':') {
            return format!("{prefix}{user}@{host}");
        }
    }
    trimmed.to_owned()
}

const DEFAULT_PING_PORT: u16 = 22;

#[cfg_attr(not(test), allow(dead_code))]
pub fn format_ping_endpoint(host: &str, port: u16) -> String {
    let trimmed = host.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let effective_port = if port == 0 { DEFAULT_PING_PORT } else { port };
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        format!("{trimmed}:{effective_port}")
    } else if trimmed.contains(':') {
        format!("[{trimmed}]:{effective_port}")
    } else {
        format!("{trimmed}:{effective_port}")
    }
}

fn split_host_and_port(raw: &str) -> Option<(String, Option<u16>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let without_user = match trimmed.rsplit_once('@') {
        Some((_, right)) if !right.is_empty() => right.trim(),
        _ => trimmed,
    };
    if let Some(rest) = without_user.strip_prefix('[') {
        if let Some((host, tail)) = rest.split_once(']') {
            let host = host.trim();
            if host.is_empty() {
                return None;
            }
            let port = tail
                .strip_prefix(':')
                .and_then(|p| p.trim().parse::<u16>().ok())
                .filter(|&p| p != 0);
            return Some((host.to_owned(), port));
        }
    }
    let colon_count = without_user.bytes().filter(|&b| b == b':').count();
    if colon_count == 1 {
        if let Some((host, port_str)) = without_user.rsplit_once(':') {
            let host = host.trim();
            if !host.is_empty() {
                if let Ok(port) = port_str.trim().parse::<u16>() {
                    return Some((host.to_owned(), (port != 0).then_some(port)));
                }
            }
        }
    }
    Some((without_user.to_owned(), None))
}

impl ServerTarget {
    pub fn ping_endpoint(&self) -> Option<(String, u16)> {
        let raw = self.ping_host.as_deref()?;
        let (host, explicit_port) = split_host_and_port(raw)?;
        let port = explicit_port
            .or_else(|| {
                split_host_and_port(&self.address).and_then(|(addr_host, addr_port)| {
                    addr_host
                        .eq_ignore_ascii_case(&host)
                        .then_some(addr_port)
                        .flatten()
                })
            })
            .unwrap_or(DEFAULT_PING_PORT);
        Some((host, port))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reachability {
    Waiting,
    Replied,
    Unanswered,
}

impl Reachability {
    fn from_probe(probe: Option<crate::ssh_reachability::Probe>) -> Self {
        use crate::ssh_reachability::Probe;
        match probe {
            Some(Probe::Replied | Probe::ViaJump) => Self::Replied,
            Some(Probe::NoReply | Probe::NoIpv4 | Probe::SkippedProxy) => Self::Unanswered,
            None => Self::Waiting,
        }
    }

    fn pulse(self, phase: f32) -> Option<(f32, [u8; 3])> {
        match self {
            Self::Waiting => None,
            Self::Replied => Some((1. - (phase * 2. - 1.).abs(), [68, 255, 128])),
            Self::Unanswered => Some((phase, [255, 135, 25])),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Replied => "replied",
            Self::Unanswered => "unanswered",
        }
    }
}

enum LayoutCommand {
    Save(String, [f32; 2]),
    Remove(String),
    Reload,
}

struct LayoutWorker {
    send: Option<mpsc::Sender<LayoutCommand>>,
    receive: mpsc::Receiver<Result<Positions, String>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl LayoutWorker {
    fn start(ctx: egui::Context) -> Self {
        let (send, requests) = mpsc::channel::<LayoutCommand>();
        let (updates, receive) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let (mut snapshot, data) = crate::storage::JsonSnapshot::load::<Positions>(LAYOUT);
            let mut positions = data.as_ref().cloned().unwrap_or_default();
            let _ = updates.send(data.map_err(|e| e.to_string()));
            ctx.request_repaint();
            for command in requests {
                match command {
                    LayoutCommand::Save(key, position) => {
                        positions.insert(key.clone(), position);
                        let mut result = snapshot.save(LAYOUT, &positions);
                        if result.is_err() && snapshot.is_blocked() {
                            let (fresh, data) =
                                crate::storage::JsonSnapshot::load::<Positions>(LAYOUT);
                            if let Ok(mut data) = data {
                                data.insert(key, position);
                                positions = data;
                                snapshot = fresh;
                                result = snapshot.save(LAYOUT, &positions);
                            }
                        }
                        if let Err(error) = result {
                            let _ = updates.send(Err(error.to_string()));
                            ctx.request_repaint();
                        }
                    }
                    LayoutCommand::Remove(key) => {
                        positions.remove(&key);
                        let mut result = snapshot.save(LAYOUT, &positions);
                        if result.is_err() && snapshot.is_blocked() {
                            let (fresh, data) =
                                crate::storage::JsonSnapshot::load::<Positions>(LAYOUT);
                            if let Ok(mut data) = data {
                                data.remove(&key);
                                positions = data;
                                snapshot = fresh;
                                result = snapshot.save(LAYOUT, &positions);
                            }
                        }
                        if let Err(error) = result {
                            let _ = updates.send(Err(error.to_string()));
                            ctx.request_repaint();
                        }
                    }
                    LayoutCommand::Reload => {
                        let (fresh, data) =
                            crate::storage::JsonSnapshot::load::<Positions>(LAYOUT);
                        if let Ok(data) = data {
                            snapshot = fresh;
                            positions = data.clone();
                            let _ = updates.send(Ok(data));
                            ctx.request_repaint();
                        }
                    }
                }
            }
        });
        Self {
            send: Some(send),
            receive,
            thread: Some(thread),
        }
    }
}

impl Drop for LayoutWorker {
    fn drop(&mut self) {
        self.send.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Default)]
pub struct Scene {
    query: String,
    displayed_query: String,
    page: usize,
    turn: Option<Turn>,
    pending: Option<PlaneRequest>,
    search_at: Option<f64>,
    positions: Positions,
    storage: Option<LayoutWorker>,
    drag: Option<(egui::Id, Pos2, Pos2)>,
    time: f32,
    last: Option<f64>,
    angle: f32,
    hovers: BTreeMap<String, Hover>,
    selected: Option<String>,
    ripple: Option<(String, f32)>,
    reachability: crate::ssh_reachability::Monitor,
}

struct Turn {
    start: f64,
    last: f64,
    switched: bool,
    request: PlaneRequest,
}

struct PlaneRequest {
    direction: f32,
    page: usize,
    query: String,
}

#[derive(Default)]
struct Hover {
    started: f64,
    from: f32,
    active: bool,
    duration: f64,
    scan_at: f64,
}

impl Hover {
    fn value(&self, now: f64) -> f32 {
        let target = u8::from(self.active) as f32;
        if self.duration == 0. {
            return target;
        }
        let t = ((now - self.started) / self.duration).clamp(0., 1.) as f32;
        egui::lerp(self.from..=target, eased_bezier(t, [0.22, 0.72, 0.25, 1.]))
    }

    fn update(&mut self, now: f64, hovered: bool, instant: bool) -> f32 {
        if hovered != self.active || instant {
            let current = self.value(now);
            if hovered && !self.active {
                self.scan_at = now;
            }
            self.started = now;
            self.from = current;
            self.active = hovered;
            self.duration = if instant {
                0.
            } else {
                0.30 * f64::from(if hovered { 1. - current } else { current })
            };
        }
        self.value(now)
    }
}

impl Scene {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_reachability_mode(&mut self, mode: crate::ssh_reachability::MonitorMode) {
        self.reachability.set_mode(mode);
    }

    

    pub fn reload_layout(&self) {
        if let Some(worker) = &self.storage {
            if let Some(sender) = &worker.send {
                let _ = sender.send(LayoutCommand::Reload);
            }
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn export_welcome_snapshot(&self, servers: &[ServerTarget]) -> WelcomeSnapshot {
        let matched = matching(servers, &self.displayed_query);
        let cards = matched
            .iter()
            .map(|&index| {
                let server = &servers[index];
                let status = Reachability::from_probe(
                    server
                        .ping_endpoint()
                        .and_then(|(host, port)| self.reachability.state_endpoint(&host, port)),
                );
                let safe_address = sanitize_snapshot_address(&server.address);
                let label = if server.label.trim().is_empty() {
                    safe_address.clone()
                } else {
                    server.label.clone()
                };
                WelcomeCardSnapshot {
                    key: server.key.clone(),
                    label,
                    address: safe_address,
                    group: server.group.clone(),
                    selected: self.selected.as_deref() == Some(server.key.as_str()),
                    reachability: status.as_str().to_owned(),
                }
            })
            .collect();
        WelcomeSnapshot {
            query: self.displayed_query.clone(),
            page: self.page,
            total_matches: matched.len(),
            selected_key: self.selected.clone(),
            cards,
        }
    }

    

    pub fn show_with_actions(
        &mut self,
        ui: &mut egui::Ui,
        reduced: bool,
        glow: bool,
        servers: &[ServerTarget],
    ) -> Option<CardContextAction> {
        if self.storage.is_none() {
            self.storage = Some(LayoutWorker::start(ui.ctx().clone()));
        }
        if let Some(worker) = &self.storage {
            for update in worker.receive.try_iter() {
                match update {
                    Ok(positions) => {
                        if self.drag.is_none() {
                            self.positions = positions;
                        } else {
                            for (key, pos) in positions {
                                self.positions.entry(key).or_insert(pos);
                            }
                        }
                    }
                    Err(error) => crate::ui_widgets::error_notification(ui, &error),
                }
            }
        }
        if ui.available_height() < 190. {
            return egui::ScrollArea::vertical()
                .id_salt("welcome-scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.draw_with_actions(ui, 200., reduced, glow, servers)
                })
                .inner;
        }
        self.draw_with_actions(ui, ui.available_height(), reduced, glow, servers)
    }

    fn change_plane(
        &mut self,
        now: f64,
        reduced: bool,
        page: usize,
        query: String,
        direction: f32,
    ) {
        let request = PlaneRequest {
            page,
            query,
            direction,
        };
        if reduced {
            self.page = page;
            self.displayed_query = request.query;
            self.turn = None;
            self.pending = None;
        } else if self.turn.is_some() {
            self.pending = Some(request);
        } else {
            self.turn = Some(Turn {
                start: now,
                last: now,
                switched: false,
                request,
            });
        }
    }

    

    fn draw_with_actions(
        &mut self,
        ui: &mut egui::Ui,
        height: f32,
        reduced: bool,
        glow: bool,
        servers: &[ServerTarget],
    ) -> Option<CardContextAction> {
        let now = ui.input(|input| input.time);
        let minimized = ui
            .ctx()
            .input(|i| i.viewport().minimized.unwrap_or(false));
        let focused = ui.ctx().input(|i| i.raw.focused);
        let modal_open = crate::ui_dialogs::modal_is_open(ui.ctx());
        let quasar_active = !minimized && focused && !modal_open;
        let elapsed = self
            .last
            .replace(now)
            .map_or(0., |last| (now - last).clamp(0., 0.05)) as f32;
        if !reduced && quasar_active {
            self.time += elapsed;
        }
        if reduced {
            if let Some(request) = self
                .pending
                .take()
                .or_else(|| self.turn.take().map(|turn| turn.request))
            {
                self.page = request.page;
                self.displayed_query = request.query;
            }
            self.turn = None;
        }
        let mut swing = 0.;
        let mut plane_angle = 0.;
        if let Some(turn) = &mut self.turn {
            let progress = ((now - turn.start) / 0.76).clamp(0., 1.) as f32;
            (swing, plane_angle) = plane_motion(progress, turn.request.direction);
            self.angle += turn.request.direction
                * 3.5
                * (now - turn.last).clamp(0., 0.036) as f32
                * swing.abs();
            turn.last = now;
            if progress >= 0.5 && !turn.switched {
                self.displayed_query.clone_from(&turn.request.query);
                self.page = turn.request.page;
                turn.switched = true;
            }
            if progress >= 1. {
                self.turn = None;
                if let Some(request) = self.pending.take() {
                    self.change_plane(now, reduced, request.page, request.query, request.direction);
                }
            }
        }

        let width = ui.available_width().max(1.);
        if width < 40. {
            return None;
        }
        let card_height: f32 = 52.;
        let columns = if width >= 1050. {
            4
        } else if width >= 270. {
            2
        } else {
            1
        };
        let rows =
            (((height - 67.) / 70.).floor() as usize).clamp(1, if columns == 2 { 6 } else { 4 });
        let capacity = columns * rows;
        let results = matching(servers, &self.displayed_query);
        let page_count = results.len().div_ceil(capacity);
        self.page = self.page.min(page_count.saturating_sub(1));
        let active_pages = (((width - 78.) / 33.).floor() as usize).clamp(1, 4);
        let page = self.page;
        let mut target = page;
        let mut search_changed = false;
        let mut search_had_focus = false;
        let narrow = width < 335. && page_count > 1;
        ui.horizontal_wrapped(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if page_count > 1 {
                    use crate::ui_widgets::{icon_button, Icon};
                    let next_enabled = page + 1 < page_count;
                    let next_label = crate::i18n::text("msg.fe23379de9dc0d92");
                    let next_resp = icon_button(
                        ui,
                        Icon::ChevronRight,
                        next_label,
                        false,
                        next_enabled,
                    );
                    next_resp.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::Role::Button,
                            next_enabled,
                            next_label,
                        )
                    });
                    let next_id = crate::ui_automation::register_node(
                        ui.ctx(),
                        Some("welcome.pager.next"),
                        Some("msg.fe23379de9dc0d92"),
                        crate::ui_automation::UiRole::IconButton,
                        next_label,
                        &next_resp,
                        false,
                        None,
                        crate::ui_automation::UiNodeSecurityClass::Public,
                    );
                    if next_resp.clicked()
                        || (!next_id.is_empty()
                            && crate::ui_automation::take_invoke_for(
                                ui.ctx(),
                                &next_id,
                                crate::ui_automation::UiNodeSecurityClass::Public,
                                next_enabled,
                            ))
                    {
                        target = page + 1;
                    }
                    let first = page / active_pages * active_pages;
                    for number in (first..(first + active_pages).min(page_count)).rev() {
                        let page_label = (number + 1).to_string();
                        let page_selected = number == page;
                        let page_resp = ui.add_sized(
                            [26., 32.],
                            egui::Button::new(page_label.clone()).selected(page_selected),
                        );
                        page_resp.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::Role::Button,
                                true,
                                page_selected,
                                &page_label,
                            )
                        });
                        let page_auto_id = format!("welcome.pager.page.{}", number + 1);
                        let page_id = crate::ui_automation::register_node(
                            ui.ctx(),
                            Some(&page_auto_id),
                            None,
                            crate::ui_automation::UiRole::Button,
                            &page_label,
                            &page_resp,
                            page_selected,
                            None,
                            crate::ui_automation::UiNodeSecurityClass::Public,
                        );
                        if page_resp.clicked()
                            || (!page_id.is_empty()
                                && crate::ui_automation::take_invoke_for(
                                    ui.ctx(),
                                    &page_id,
                                    crate::ui_automation::UiNodeSecurityClass::Public,
                                    true,
                                ))
                        {
                            target = number;
                        }
                    }
                    let prev_enabled = page > 0;
                    let prev_label = crate::i18n::text("msg.1a9fb1f3cf8e189a");
                    let prev_resp = icon_button(
                        ui,
                        Icon::ChevronLeft,
                        prev_label,
                        false,
                        prev_enabled,
                    );
                    prev_resp.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::Role::Button,
                            prev_enabled,
                            prev_label,
                        )
                    });
                    let prev_id = crate::ui_automation::register_node(
                        ui.ctx(),
                        Some("welcome.pager.prev"),
                        Some("msg.1a9fb1f3cf8e189a"),
                        crate::ui_automation::UiRole::IconButton,
                        prev_label,
                        &prev_resp,
                        false,
                        None,
                        crate::ui_automation::UiNodeSecurityClass::Public,
                    );
                    if prev_resp.clicked()
                        || (!prev_id.is_empty()
                            && crate::ui_automation::take_invoke_for(
                                ui.ctx(),
                                &prev_id,
                                crate::ui_automation::UiNodeSecurityClass::Public,
                                prev_enabled,
                            ))
                    {
                        target = page - 1;
                    }
                }
                let search_width = ui.available_width().min(280.);
                if !narrow {
                    let search_hint = crate::i18n::text("msg.2539fd163c97d98b");
                    let search_resp = crate::ui_widgets::pasteable_singleline_with_id(
                        ui,
                        ui.make_persistent_id("welcome-server-search"),
                        egui::TextEdit::singleline(&mut self.query)
                            .desired_width((search_width - 10.).max(24.))
                            .hint_text(search_hint),
                    );
                    search_resp.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::TextInput, true, search_hint)
                    });
                    let search_id = crate::ui_automation::register_node(
                        ui.ctx(),
                        Some("welcome.search"),
                        Some("msg.2539fd163c97d98b"),
                        crate::ui_automation::UiRole::TextInput,
                        search_hint,
                        &search_resp,
                        false,
                        Some(&self.query),
                        crate::ui_automation::UiNodeSecurityClass::Public,
                    );
                    search_changed = search_resp.changed();
                    search_had_focus |= search_resp.has_focus() || search_resp.lost_focus();
                    if !search_id.is_empty() {
                        if let Some(next_query) = crate::ui_automation::take_set_value_for(
                            ui.ctx(),
                            &search_id,
                            crate::ui_automation::UiNodeSecurityClass::Public,
                            true,
                        ) {
                            if self.query != next_query {
                                self.query = next_query;
                                search_changed = true;
                            }
                        }
                    }
                }
            });
        });
        if narrow {
            let search_hint = crate::i18n::text("msg.2539fd163c97d98b");
            let search_resp = crate::ui_widgets::pasteable_singleline_with_id(
                ui,
                ui.make_persistent_id("welcome-server-search-narrow"),
                egui::TextEdit::singleline(&mut self.query)
                    .desired_width((width - 10.).max(24.))
                    .hint_text(search_hint),
            );
            search_resp.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::TextInput, true, search_hint)
            });
            let search_id = crate::ui_automation::register_node(
                ui.ctx(),
                Some("welcome.search"),
                Some("msg.2539fd163c97d98b"),
                crate::ui_automation::UiRole::TextInput,
                search_hint,
                &search_resp,
                false,
                Some(&self.query),
                crate::ui_automation::UiNodeSecurityClass::Public,
            );
            search_changed |= search_resp.changed();
            search_had_focus |= search_resp.has_focus() || search_resp.lost_focus();
            if !search_id.is_empty() {
                if let Some(next_query) = crate::ui_automation::take_set_value_for(
                    ui.ctx(),
                    &search_id,
                    crate::ui_automation::UiNodeSecurityClass::Public,
                    true,
                ) {
                    if self.query != next_query {
                        self.query = next_query;
                        search_changed = true;
                    }
                }
            }
        }
        if search_changed {
            self.search_at = Some(now + 0.18);
        }
        let search_ready = self
            .search_at
            .is_some_and(|deadline| reduced || now >= deadline);
        if search_ready {
            self.search_at = None;
            let previous = self
                .pending
                .as_ref()
                .or_else(|| self.turn.as_ref().map(|turn| &turn.request))
                .map_or(&self.displayed_query, |request| &request.query);
            let direction = if self.query.len() >= previous.len() {
                1.
            } else {
                -1.
            };
            self.change_plane(now, reduced, 0, self.query.clone(), direction);
        } else if target != page && self.search_at.is_none() {
            self.change_plane(
                now,
                reduced,
                target,
                self.displayed_query.clone(),
                if target > page { 1. } else { -1. },
            );
        }

        let results = if reduced && search_ready {
            matching(servers, &self.displayed_query)
        } else {
            results
        };
        let board_height = (height - if narrow { 69. } else { 38. }).max(100.);
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(width, board_height), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        crate::globe::paint_atmosphere(&painter, rect);
        paint_subpixel(&painter, "matrix-rain", |layer| {
            paint_rain(layer, rect, self.time)
        });
        let center = rect.center();
        let diameter: f32 = if width < 620. { 156. } else { 198. };
        let hit = Rect::from_center_size(
            center,
            Vec2::splat(diameter.min(rect.size().min_elem() - 2.)),
        );
        
        if let Some(deadline) = self.search_at {
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64((deadline - now).max(0.)));
        }

        let card_width = (rect.width() / columns as f32 * 0.79)
            .clamp(40., 186.)
            .min((rect.width() - 4.).max(1.));
        let card_size = egui::vec2(card_width, card_height.min(rect.height() - 4.));
        let move_area = Rect::from_min_size(
            rect.min + Vec2::splat(2.),
            (rect.size() - card_size - Vec2::splat(4.)).max(Vec2::splat(1.)),
        );
        let items: Vec<_> = results
            .into_iter()
            .skip(self.page * capacity)
            .take(capacity)
            .collect();
        let endpoints: Vec<(String, u16)> = items
            .iter()
            .filter_map(|&index| servers[index].ping_endpoint())
            .collect();
        self.reachability.watch_endpoints(&endpoints);
        if quasar_active && !endpoints.is_empty() {
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }
        let mut cards = Vec::with_capacity(items.len());
        let mut card_action = None;
        let mut selected_visible_index = None;
        let pointer = ui.input(|input| input.pointer.hover_pos());
        for (slot, index) in items.into_iter().enumerate() {
            let server = &servers[index];
            let status = Reachability::from_probe(
                server
                    .ping_endpoint()
                    .and_then(|(host, port)| self.reachability.state_endpoint(&host, port)),
            );
            let column = slot % columns;
            let row = slot / columns;
            let jitter = (scene_random(index + 260) - 0.5) * 0.055;
            let x = match columns {
                4 => [0.02, 0.25, 0.75, 0.98][column],
                2 => [0.04, 0.96][column],
                _ => 0.5,
            };
            let y = if rows == 1 {
                0.72
            } else if columns == 1 {
                [0.04, 0.91, 0.26, 0.72][row]
            } else {
                0.06 + 0.88 * row as f32 / (rows - 1) as f32
            };
            let key = &server.key;
            let position = self
                .positions
                .get(key)
                .copied()
                .unwrap_or([x + jitter, y + jitter]);
            let mut top_left = normalized_to_pixel(move_area, position);
            let id = ui.scope_id().with(("welcome-server", key, index));
            let normal = Rect::from_min_size(top_left, card_size);
            
            let mut amount = 0.;
            let mut scan = None;
            if self.turn.is_none() {
                let hover = self.hovers.entry(key.clone()).or_default();
                let before = hover.value(now);
                let target = if !reduced && before > 0. {
                    scale_card(rect, normal, 1. + before)
                } else {
                    normal
                };
                let response =
                    ui.interact(target.intersect(rect), id, egui::Sense::click_and_drag());
                if response.drag_started() {
                    if let Some(pointer) = ui.input(|input| input.pointer.press_origin()) {
                        self.drag = Some((id, top_left, pointer));
                    }
                }
                if response.dragged() || response.drag_stopped() {
                    if let Some((_, start, pointer)) =
                        self.drag.filter(|(owner, _, _)| *owner == id)
                    {
                        if let Some(current) = response.interact_pointer_pos() {
                            top_left = move_area.clamp(start + (current - pointer));
                            self.positions
                                .insert(key.clone(), pixel_to_normalized(move_area, top_left));
                        }
                        if response.drag_stopped() {
                            self.drag = None;
                            if let (Some(worker), Some(position)) =
                                (&self.storage, self.positions.get(key))
                            {
                                if let Some(sender) = &worker.send {
                                    let _ = sender
                                        .send(LayoutCommand::Save(key.clone(), *position));
                                }
                            }
                        }
                    }
                }
                let dragging = self.drag.is_some_and(|(owner, _, _)| owner == id);
                let hovered = response.hovered()
                    || (hover.active && ui.rect_contains_pointer(target) && pointer.is_some());
                if !reduced && quasar_active {
                    amount = hover.update(now, hovered && !dragging, dragging);
                    if now < hover.started + hover.duration {
                        ui.ctx().request_repaint_after(Duration::from_millis(33));
                    }
                    let t = ((now - hover.scan_at) / 1.35) as f32;
                    if hovered && (0. ..1.).contains(&t) {
                        scan = Some(eased_bezier(t, [0., 0., 0.58, 1.]));
                        ui.ctx().request_repaint_after(Duration::from_millis(33));
                    }
                }
                if response.clicked() || response.secondary_clicked() {
                    self.selected = Some(key.clone());
                    response.request_focus();
                    if response.clicked() {
                        self.ripple = Some((key.clone(), self.time));
                    }
                }
                let card_selected = self.selected.as_deref() == Some(key.as_str());
                let card_label = if server.label.trim().is_empty() {
                    server.address.as_str()
                } else {
                    server.label.as_str()
                };
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::Role::Button,
                        true,
                        card_selected,
                        card_label,
                    )
                });
                let card_auto_id = format!("welcome.card.{key}");
                let card_reg_id = crate::ui_automation::register_node(
                    ui.ctx(),
                    Some(&card_auto_id),
                    None,
                    crate::ui_automation::UiRole::ServerCard,
                    card_label,
                    &response,
                    card_selected,
                    None,
                    crate::ui_automation::UiNodeSecurityClass::Public,
                );
                if card_action.is_none()
                    && !card_reg_id.is_empty()
                    && crate::ui_automation::take_invoke_for(
                        ui.ctx(),
                        &card_reg_id,
                        crate::ui_automation::UiNodeSecurityClass::Public,
                        true,
                    )
                {
                    self.selected = Some(key.clone());
                    card_action = Some(CardContextAction::Connect(index));
                }
                if self.selected.as_deref() == Some(key.as_str()) {
                    selected_visible_index = Some(index);
                }
                let has_custom_position = self.positions.contains_key(key);
                let mut reset_position = false;
                response.context_menu(|ui| {
                    crate::ui_widgets::configure_singleline_menu(ui);
                    if ui
                        .add(
                            egui::Button::new(crate::i18n::text("msg.36b4c0b07f08c596"))
                                .shortcut_text("Enter"),
                        )
                        .clicked()
                    {
                        card_action = Some(CardContextAction::Connect(index));
                        ui.close();
                    }
                    ui.separator();
                    if ui
                        .button(crate::i18n::text("msg.4bc581e8d7c99bc8"))
                        .clicked()
                    {
                        card_action = Some(CardContextAction::Edit(index));
                        ui.close();
                    }
                    if ui
                        .button(crate::i18n::text("msg.405d7000d00d7ca6"))
                        .clicked()
                    {
                        card_action = Some(CardContextAction::Duplicate(index));
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            has_custom_position,
                            egui::Button::new(crate::i18n::text("msg.bb6e35d7e4333b2f")),
                        )
                        .clicked()
                    {
                        reset_position = true;
                        ui.close();
                    }
                    ui.separator();
                    if ui
                        .button(crate::i18n::text("msg.2dc5cc03535b33b3"))
                        .clicked()
                    {
                        card_action = Some(CardContextAction::Delete(index));
                        ui.close();
                    }
                });
                if reset_position {
                    self.positions.remove(key);
                    top_left = normalized_to_pixel(move_area, [x + jitter, y + jitter]);
                    if let Some(worker) = &self.storage {
                        if let Some(sender) = &worker.send {
                            let _ = sender.send(LayoutCommand::Remove(key.clone()));
                        }
                    }
                    card_action = Some(CardContextAction::ResetPosition(index));
                }
                if card_action.is_none()
                    && (response.double_clicked()
                        || (response.has_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter))))
                {
                    card_action = Some(CardContextAction::Connect(index));
                }
                response
                    .on_hover_cursor(if self.drag.is_some_and(|(owner, _, _)| owner == id) {
                        egui::CursorIcon::Grabbing
                    } else {
                        egui::CursorIcon::Grab
                    })
                    .on_hover_text(crate::tr_format!(
                        "msg.e217912c42ea030f",
                        name = &server.label
                    ));
            }
            let normal = Rect::from_min_size(top_left, card_size);
            let selected = self.selected.as_ref() == Some(key);
            let active = selected || self.drag.is_some_and(|(owner, _, _)| owner == id);
            paint_link(
                &painter,
                center,
                normal.center(),
                self.time,
                index,
                swing,
                active,
                status,
            );
            let card = scale_card(rect, normal, 1. + amount);
            cards.push((
                card.width() / normal.width() - 1.,
                card,
                server,
                selected,
                scan,
                status,
            ));
        }
        let text_edit_focused = search_had_focus
            || ui
                .ctx()
                .memory(|m| m.focused())
                .is_some_and(|id| egui::TextEdit::load_state(ui.ctx(), id).is_some());
        if card_action.is_none()
            && self.turn.is_none()
            && !modal_open
            && !egui::Popup::is_any_open(ui.ctx())
            && !text_edit_focused
        {
            if let Some(index) = selected_visible_index {
                let enter_pressed = ui.input(|input| {
                    input.key_pressed(egui::Key::Enter)
                        && !input.modifiers.alt
                        && !input.modifiers.ctrl
                        && !input.modifiers.command
                        && !input.modifiers.shift
                });
                if enter_pressed {
                    card_action = Some(CardContextAction::Connect(index));
                }
            }
        }
        let core_hovered = ui.rect_contains_pointer(hit);
        if quasar_active && (self.turn.is_some() || !reduced) {
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        }
        paint_subpixel(&painter, "matrix-quasar", |layer| {
            crate::globe::paint_quasar(
                layer,
                rect,
                self.time,
                glow,
                -0.28 + self.angle + swing * 0.5,
                swing,
            );
        });
        painter.circle_stroke(
            center,
            hit.width() * 0.5,
            Stroke::new(
                1_f32,
                rgba(
                    [255, 162, 100],
                    if core_hovered {
                        145. / 255.
                    } else {
                        74. / 255.
                    },
                ),
            ),
        );
        if let Some((key, start)) = &self.ripple {
            let progress = (self.time - start) / 0.78;
            if !reduced && (0. ..1.).contains(&progress) {
                if let Some((_, card, _, _, _, _)) =
                    cards.iter().find(|(_, _, server, _, _, _)| &server.key == key)
                {
                    let size = egui::vec2(13. + progress * 120., 10. + progress * 72.);
                    let points = (0..=48)
                        .map(|i| {
                            let (sin, cos) = (std::f32::consts::TAU * i as f32 / 48.).sin_cos();
                            card.center() + size * egui::vec2(cos, sin)
                        })
                        .collect();
                    painter.add(egui::Shape::line(
                        points,
                        Stroke::new(1_f32, rgba([156, 255, 182], (1. - progress) * 0.56)),
                    ));
                }
            }
        }
        cards.sort_by(|left, right| left.0.total_cmp(&right.0));
        for (amount, card, server, selected, scan, status) in cards {
            let shapes = card_shapes(
                &painter,
                card,
                server,
                amount,
                selected,
                !self.displayed_query.trim().is_empty(),
                scan,
                1. - swing.abs() * 0.96,
                status,
            );
            if plane_angle.abs() > 0.001 {
                for primitive in tessellate_subpixel(
                    ui.ctx(),
                    vec![epaint::ClippedShape {
                        clip_rect: rect,
                        shape: egui::Shape::Vec(shapes),
                        transform_after_tessellation: egui::emath::TSTransform::IDENTITY,
                    }],
                ) {
                    if let epaint::Primitive::Mesh(mut mesh) = primitive.primitive {
                        for vertex in &mut mesh.vertices {
                            vertex.pos =
                                project_plane(rect.center(), vertex.pos, plane_angle, swing);
                        }
                        painter.add(egui::Shape::mesh(mesh));
                    }
                }
            } else {
                painter.extend(shapes);
            }
        }
        card_action
    }
}

fn matching(servers: &[ServerTarget], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    servers
        .iter()
        .enumerate()
        .filter(|(_, server)| {
            query.is_empty()
                || server.label.to_lowercase().contains(&query)
                || server.address.to_lowercase().contains(&query)
        })
        .map(|(index, _)| index)
        .collect()
}

fn normalized_to_pixel(area: Rect, pos: [f32; 2]) -> Pos2 {
    area.min + area.size() * egui::vec2(pos[0].clamp(0., 1.), pos[1].clamp(0., 1.))
}
fn pixel_to_normalized(area: Rect, pos: Pos2) -> [f32; 2] {
    let delta = (area.clamp(pos) - area.min) / area.size();
    [delta.x, delta.y]
}

fn eased_bezier(t: f32, [x1, y1, x2, y2]: [f32; 4]) -> f32 {
    if t <= 0. || t >= 1. {
        return t.clamp(0., 1.);
    }
    let coordinate = |u: f32, p1: f32, p2: f32| {
        let v = 1. - u;
        3. * v * v * u * p1 + 3. * v * u * u * p2 + u * u * u
    };
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..18 {
        let mid = (lo + hi) * 0.5;
        if coordinate(mid, x1, x2) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    coordinate((lo + hi) * 0.5, y1, y2)
}

fn tessellate_subpixel(
    ctx: &egui::Context,
    shapes: Vec<epaint::ClippedShape>,
) -> Vec<epaint::ClippedPrimitive> {
    let prev = ctx.tessellation_options(|options| options.round_text_to_pixels);
    ctx.options_mut(|options| options.tessellation_options.round_text_to_pixels = false);
    let primitives = ctx.tessellate(shapes, ctx.pixels_per_point());
    ctx.options_mut(|options| options.tessellation_options.round_text_to_pixels = prev);
    primitives
}

fn paint_subpixel(painter: &egui::Painter, name: &str, draw: impl FnOnce(&egui::Painter)) {
    let layer = egui::LayerId::new(egui::Order::Background, painter.layer_id().id.with(name));
    draw(&painter.clone().with_layer_id(layer));
    let shapes = painter.ctx().graphics_mut(|graphics| {
        let list = std::mem::take(graphics.entry(layer));
        list.all_entries().cloned().collect()
    });
    for primitive in tessellate_subpixel(painter.ctx(), shapes) {
        if let epaint::Primitive::Mesh(mesh) = primitive.primitive {
            painter.add(egui::Shape::mesh(mesh));
        }
    }
}

fn plane_motion(progress: f32, direction: f32) -> (f32, f32) {
    let phase = progress * std::f32::consts::PI;
    let eased = 0.5 - 0.5 * phase.cos();
    let angle = if progress < 0.5 { eased } else { eased - 1. };
    (
        phase.sin() * direction,
        (angle * 150. * direction).to_radians(),
    )
}

fn project_plane(center: Pos2, point: Pos2, angle: f32, orbit: f32) -> Pos2 {
    let (sin, cos) = angle.sin_cos();
    let offset = (point - center) * (1. - orbit.abs() * 0.13);
    let depth = -offset.x * sin;
    let projection = 950. / (950. - depth).max(1.);
    center + egui::vec2(offset.x * cos, offset.y) * projection
}

fn scale_card(board: Rect, card: Rect, scale: f32) -> Rect {
    let max_scale = (board.width() / card.width())
        .min(board.height() / card.height())
        .min(2.);
    let scale = scale.min(max_scale);
    let origin = |offset: f32, length: f32, available: f32| {
        let min = (offset + max_scale * length - available).max(0.);
        let max = offset.min(length).max(min);
        (length * 0.5).clamp(min, max)
    };
    let x = origin(card.left() - board.left(), card.width(), board.width());
    let y = origin(card.top() - board.top(), card.height(), board.height());
    let origin = egui::vec2(x, y);
    Rect::from_min_size(card.min - origin * (scale - 1.), card.size() * scale)
}

fn paint_rain(painter: &egui::Painter, rect: Rect, time: f32) {
    const GLYPHS: &[char] = &[
        '0', '1', 'ア', 'イ', 'ウ', 'エ', 'カ', 'キ', 'サ', 'シ', 'ナ', 'ハ', 'ﾐ', 'ﾎ', 'ﾗ',
    ];
    let spacing = if rect.width() < 620. { 14. } else { 16. };
    let columns = (rect.width() / spacing).ceil() as usize;
    for column in 0..columns {
        let x = 5. + column as f32 * spacing;
        let tail = 18 + (scene_random(column + 16) * 11.) as usize;
        let travel = rect.height() + tail as f32 * 15.;
        let speed = 36. + scene_random(column + 4) * 68.;
        let edge = ((x - rect.width() * 0.5).abs() / (rect.width() * 0.34)).min(1.);
        for stream in 0..2 {
            let head =
                ((scene_random(column) + stream as f32 * 0.5) * travel + time * speed) % travel;
            for step in 0..tail {
                let row = head - step as f32 * 15.;
                if !(0. ..=rect.height()).contains(&row) {
                    continue;
                }
                let strength = (0.49 + 0.51 * edge) * if stream == 0 { 1. } else { 0.57 };
                let (rgb, alpha, rate) = if step == 0 {
                    ([184, 255, 195], 0.88, 7.)
                } else {
                    (
                        [65, 246, 110],
                        0.56 * (1. - step as f32 / tail as f32).powf(1.3),
                        2.,
                    )
                };
                let index = column * 31 + step + stream * 113 + (time * rate) as usize;
                let glyph = GLYPHS[(scene_random(index) * GLYPHS.len() as f32) as usize];
                painter.text(
                    rect.min + egui::vec2(x, row),
                    Align2::LEFT_BOTTOM,
                    glyph,
                    FontId::monospace(13.),
                    rgba(rgb, strength * alpha),
                );
            }
        }
    }
}

fn paint_link(
    painter: &egui::Painter,
    start: Pos2,
    end: Pos2,
    time: f32,
    index: usize,
    swing: f32,
    active: bool,
    status: Reachability,
) {
    let middle = egui::pos2(start.x + (end.x - start.x) * 0.38, end.y);
    let point = |u: f32| {
        let v = 1. - u;
        (start.to_vec2() * (v * v) + middle.to_vec2() * (2. * v * u) + end.to_vec2() * (u * u))
            .to_pos2()
    };
    let strength = 1. - swing.abs() * 0.72;
    let color = match (status, active) {
        (Reachability::Waiting, _) => [130, 137, 135],
        (Reachability::Unanswered, _) => [235, 120, 30],
        (Reachability::Replied, true) => [85, 255, 140],
        (Reachability::Replied, false) => [55, 195, 100],
    };
    let points: Vec<_> = (0..=24).map(|i| point(i as f32 / 24.)).collect();
    let stroke = Stroke::new(3_f32, rgba(color, strength * if active { 0.6 } else { 0.28 }));
    if active {
        painter.add(egui::Shape::line(points, stroke));
    } else {
        painter.extend(egui::Shape::dashed_line(&points, stroke, 3., 6.));
    }
    let speed = if status == Reachability::Replied { 0.24 } else { 0.38 };
    if let Some((position, color)) = status.pulse((time * speed + scene_random(index + 7)).fract()) {
        let pt = point(position);
        let base_radius = if active { 3.5 } else { 2.5 };
        painter.circle_filled(pt, base_radius * 2.2, rgba(color, strength * 0.4));
        painter.circle_filled(pt, base_radius, rgba(color, strength));
    }
}

fn card_shapes(
    painter: &egui::Painter,
    card: Rect,
    server: &ServerTarget,
    amount: f32,
    selected: bool,
    matched: bool,
    scan: Option<f32>,
    alpha: f32,
    status: Reachability,
) -> Vec<egui::Shape> {
    let scale = 1. + amount;
    let rounding = 10. * scale;
    let mut shapes = Vec::with_capacity(7);
    shapes.push(
        epaint::RectShape::filled(
            card.translate(egui::vec2(0., 12. * scale)),
            rounding,
            rgba([0, 0, 0], 0.47 * alpha),
        )
        .with_blur_width(32. * scale)
        .into(),
    );
    let accent = if selected || matched { 1. } else { amount };
    let (background, hover_background, border, hover_border, glow, title, address) = match status {
        Reachability::Waiting => (
            [26, 30, 29], [36, 40, 39], [105, 112, 110], [166, 173, 171],
            [160, 170, 166], [218, 225, 221], [171, 178, 175],
        ),
        Reachability::Replied => (
            [12, 34, 20], [18, 48, 28], [55, 195, 95], [130, 255, 165],
            [70, 235, 115], [85, 250, 135], [115, 225, 150],
        ),
        Reachability::Unanswered => (
            [40, 22, 12], [58, 30, 15], [235, 120, 25], [255, 165, 55],
            [245, 115, 25], [255, 150, 40], [240, 135, 45],
        ),
    };
    if accent > 0. {
        shapes.push(
            epaint::RectShape::filled(
                card.expand(2.),
                rounding,
                rgba(glow, 0.22 * accent * alpha),
            )
            .with_blur_width(24. * scale)
            .into(),
        );
    }
    let mixed = |normal: [u8; 3], hovered: [u8; 3]| {
        std::array::from_fn(|i| {
            egui::lerp(normal[i] as f32..=hovered[i] as f32, accent).round() as u8
        })
    };
    let border_width = if status != Reachability::Waiting {
        1.5 * scale
    } else {
        scale
    };
    shapes.push(
        epaint::RectShape::new(
            card,
            rounding,
            rgba(mixed(background, hover_background), alpha * 0.96),
            Stroke::new(border_width, rgba(mixed(border, hover_border), alpha)),
            egui::StrokeKind::Inside,
        )
        .into(),
    );
    let group_label = server.group.trim();
    if !group_label.is_empty() {
        let group_color = rgba(mixed(border, hover_border), alpha);
        let mut group_job = egui::text::LayoutJob::simple_singleline(
            group_label.to_string(),
            FontId::monospace(8.5 * scale),
            group_color,
        );
        group_job.wrap.max_width = (card.width() - 22.0 * scale).max(1.0);
        group_job.wrap.max_rows = 1;
        group_job.wrap.break_anywhere = true;
        let group_galley = painter.layout_job(group_job);
        let g_size = group_galley.size();
        let gx = card.left() + 10.0 * scale;
        let gy = card.top() - g_size.y * 0.5;
        let notch = Rect::from_min_size(
            egui::pos2(gx - 3.0 * scale, gy - 1.0 * scale),
            egui::vec2(g_size.x + 6.0 * scale, g_size.y + 2.0 * scale),
        );
        shapes.push(
            epaint::RectShape::filled(
                notch,
                2.0 * scale,
                rgba(mixed(background, hover_background), alpha * 0.98),
            )
            .into(),
        );
        shapes.push(egui::Shape::galley(
            egui::pos2(gx, gy),
            group_galley,
            group_color,
        ));
    }
    if let Some(t) = scan {
        let height = card.height() * 0.35;
        let top = card.top() + height * 1.85 * t;
        let opacity = if t < 0.25 { t / 0.25 } else { (1. - t) / 0.75 };
        let bright = rgba(title, alpha * opacity * 0.082);
        let mut mesh = epaint::Mesh::default();
        for (offset, color) in [
            (0., Color32::TRANSPARENT),
            (0.5, bright),
            (1., Color32::TRANSPARENT),
        ] {
            let y = (top + offset * height).min(card.bottom() - 1.);
            mesh.colored_vertex(egui::pos2(card.left() + rounding * 0.5, y), color);
            mesh.colored_vertex(egui::pos2(card.right() - rounding * 0.5, y), color);
        }
        for start in [0, 2] {
            mesh.add_triangle(start, start + 1, start + 2);
            mesh.add_triangle(start + 1, start + 3, start + 2);
        }
        shapes.push(egui::Shape::mesh(mesh));
    }
    let name = if server.label.trim().is_empty() {
        &server.address
    } else {
        &server.label
    };
    let left = card.left() + 9. * scale;
    let title_size = (painter.ctx().content_rect().width() * 0.0112).clamp(10.88, 16.);
    for (value, size, color, y) in [
        (name.to_uppercase(), title_size, title, -14.),
        (server.address.clone(), 9.6, address, 4.),
    ] {
        let color = rgba(color, alpha);
        let mut job =
            egui::text::LayoutJob::simple_singleline(value, FontId::monospace(size * scale), color);
        job.wrap.max_width = (card.right() - left - 5.).max(1.);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        shapes.push(egui::Shape::galley(
            egui::pos2(left, card.center().y + y * scale),
            painter.layout_job(job),
            color,
        ));
    }
    shapes
}


