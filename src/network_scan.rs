use anyhow::{bail, Context, Result};
use eframe::egui;
use std::{
    collections::{BTreeMap, BTreeSet},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc, Mutex, OnceLock,
    },
    thread,
    time::Duration,
};


#[derive(Debug, PartialEq, Eq)]
enum HostRange {
    V4(u32),
    V6(u128),
}

impl HostRange {
    fn at(&self, offset: usize) -> IpAddr {
        match *self {
            Self::V4(first) => IpAddr::V4(Ipv4Addr::from(first.wrapping_add(offset as u32))),
            Self::V6(first) => IpAddr::V6(Ipv6Addr::from(first.wrapping_add(offset as u128))),
        }
    }
}

struct Plan {
    first: HostRange,
    ports: Vec<u16>,
    total: usize,
    timeout: Duration,
}

struct Running {
    stop: Arc<AtomicBool>,
    done: Arc<AtomicUsize>,
    total: usize,
    receive: Receiver<Event>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

enum Event {
    Open(crate::network_probe::Port),
    Intercepted,
    Finished,
    Failed(std::io::Error),
}

fn scan_plan_with_probe<F>(
    plan: &Plan,
    information: bool,
    cancelled: &AtomicBool,
    completed: &AtomicUsize,
    send: &mpsc::Sender<Event>,
    probe_fn: &F,
) -> Option<std::io::Error>
where
    F: Fn(IpAddr, u16, Duration, bool) -> Option<crate::network_probe::Port> + Sync,
{
    let next = AtomicUsize::new(0);
    let check_canaries = plan.ports.len() >= 16;
    let canaries = crate::network_probe::pick_canary_ports(
        *plan.ports.first().unwrap_or(&1),
        *plan.ports.last().unwrap_or(&65535),
    );
    let canary_timeout = plan.timeout.min(Duration::from_millis(300));
    let canary_cache: Mutex<BTreeMap<IpAddr, Arc<OnceLock<bool>>>> = Mutex::new(BTreeMap::new());
    let intercepted_any = AtomicBool::new(false);
    let mut launch_error = None;
    thread::scope(|scope| {
        let next = &next;
        let canary_cache = &canary_cache;
        let intercepted_any = &intercepted_any;
        for index in 0..64.min(plan.total) {
            let worker = thread::Builder::new()
                .name(format!("codebase-tcp-check-{index}"))
                .spawn_scoped(scope, move || {
                    while !cancelled.load(Ordering::Relaxed) {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        if index >= plan.total {
                            break;
                        }
                        let address = plan.first.at(index / plan.ports.len());
                        let port = plan.ports[index % plan.ports.len()];
                        if check_canaries {
                            let cell = {
                                let mut guard = canary_cache
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner());
                                guard
                                    .entry(address)
                                    .or_insert_with(|| Arc::new(OnceLock::new()))
                                    .clone()
                            };
                            let intercepted = *cell.get_or_init(|| {
                                crate::network_probe::is_tcp_catch_all(
                                    &canaries,
                                    canary_timeout,
                                    |canary, timeout| {
                                        if cancelled.load(Ordering::Relaxed) {
                                            return false;
                                        }
                                        probe_fn(address, canary, timeout, false).is_some()
                                    },
                                )
                            });
                            if cancelled.load(Ordering::Relaxed) {
                                break;
                            }
                            if intercepted {
                                intercepted_any.store(true, Ordering::Release);
                                completed.fetch_add(1, Ordering::Relaxed);
                                continue;
                            }
                        }
                        if let Some(result) = probe_fn(address, port, plan.timeout, information) {
                            if send.send(Event::Open(result)).is_err() {
                                break;
                            }
                        }
                        completed.fetch_add(1, Ordering::Relaxed);
                    }
                });
            if let Err(error) = worker {
                cancelled.store(true, Ordering::Relaxed);
                launch_error = Some(error);
                break;
            }
        }
    });
    if launch_error.is_none() && intercepted_any.load(Ordering::Acquire) {
        let _ = send.send(Event::Intercepted);
    }
    launch_error
}

#[derive(Default)]
enum ScanStatus {
    #[default]
    Empty,
    Phrase(&'static str),
    Finished {
        done: usize,
        total: usize,
        open: usize,
    },
}
impl ScanStatus {
    fn clear(&mut self) {
        *self = Self::Empty;
    }
    fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }
    fn display(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Phrase(key) => crate::i18n::text(key).to_owned(),
            Self::Finished { done, total, open } => {
                crate::tr_format!("msg.be56fc96999fe2ae", total, open, done = done)
            }
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Default)]
enum ScanError {
    #[default]
    Empty,
    Phrase(&'static str),
    Start(std::io::Error),
    Interrupted(std::io::Error),
    #[allow(dead_code)]
    External(String),
    Detailed(anyhow::Error),
}
impl ScanError {
    fn clear(&mut self) {
        *self = Self::Empty;
    }
    fn display(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Phrase(key) => crate::i18n::text(key).to_owned(),
            Self::Start(error) => crate::tr_format!("msg.ba43db467942328f", error = error),
            Self::Interrupted(error) => crate::tr_format!("msg.7547704dd34efbb3", error = error),
            Self::External(value) => value.clone(),
            Self::Detailed(error) => format!("{error:#}"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ScanSortColumn {
    #[default]
    Address,
    Port,
    Service,
    State,
}

fn compare_scan_ip(a: &str, b: &str) -> std::cmp::Ordering {
    match (a.parse::<IpAddr>().ok(), b.parse::<IpAddr>().ok()) {
        (Some(IpAddr::V4(av)), Some(IpAddr::V4(bv))) => av.cmp(&bv),
        (Some(IpAddr::V6(av)), Some(IpAddr::V6(bv))) => av.cmp(&bv),
        (Some(IpAddr::V4(_)), Some(IpAddr::V6(_))) => std::cmp::Ordering::Less,
        (Some(IpAddr::V6(_)), Some(IpAddr::V4(_))) => std::cmp::Ordering::Greater,
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => crate::file_picker::natural_cmp(a, b),
    }
}

fn compare_scan_ports(
    a: &crate::network_probe::Port,
    b: &crate::network_probe::Port,
    col: ScanSortColumn,
    desc: bool,
) -> std::cmp::Ordering {
    let tie = || {
        compare_scan_ip(&a.ip, &b.ip)
            .then_with(|| a.port.cmp(&b.port))
            .then_with(|| crate::file_picker::natural_cmp(&a.service, &b.service))
    };
    let ord = match col {
        ScanSortColumn::Address => compare_scan_ip(&a.ip, &b.ip).then_with(|| a.port.cmp(&b.port)),
        ScanSortColumn::Port => a.port.cmp(&b.port).then_with(|| compare_scan_ip(&a.ip, &b.ip)),
        ScanSortColumn::Service => crate::file_picker::natural_cmp(&a.service, &b.service),
        ScanSortColumn::State => a.latency_ms.total_cmp(&b.latency_ms),
    }
    .then_with(tie);
    if desc {
        ord.reverse()
    } else {
        ord
    }
}

fn format_scan_row_line(result: &crate::network_probe::Port) -> String {
    let state = crate::i18n::text("msg.2348f99874421257");
    let desc = result.display_description();
    let mut parts = vec![
        format!("{}:{}", result.ip, result.port),
        result.service.clone(),
        state.to_owned(),
    ];
    if !desc.is_empty() {
        parts.push(desc.to_owned());
    }
    if !result.banner.is_empty() {
        parts.push(result.banner.clone());
    }
    parts.join(" · ")
}

pub struct Manager {
    pub visible: bool,
    details: Vec<crate::network_probe::Port>,
    sort_col: ScanSortColumn,
    sort_desc: bool,
    export: Option<crate::network_xlsx::ExportTask>,
    exported: bool,
    information: bool,
    range: String,
    port_from: u16,
    port_to: u16,
    timeout: u16,
    running: Option<Running>,
    results: Vec<(SocketAddr, Duration)>,
    status: ScanStatus,
    error: ScanError,
}

impl Default for Manager {
    fn default() -> Self {
        Self {
            visible: false,
            details: Vec::new(),
            sort_col: ScanSortColumn::Address,
            sort_desc: false,
            export: None,
            exported: false,
            information: true,
            range: "127.0.0.1".into(),
            port_from: 1,
            port_to: 65535,
            timeout: 400,
            running: None,
            results: Vec::new(),
            status: ScanStatus::default(),
            error: ScanError::default(),
        }
    }
}

impl Manager {
    
    pub(crate) fn stop(&mut self) {
        if let Some(running) = &self.running {
            running.stop.store(true, Ordering::Relaxed);
        }
    }
    fn start(&mut self) {
        if !crate::enterprise_policy::current().allow_network_scanner {
            self.error = ScanError::Phrase("msg.596ebff47c93b467");
            return;
        }
        if self.running.is_some() {
            return;
        }
        self.error.clear();
        let plan = match range_plan(&self.range, self.port_from, self.port_to, self.timeout) {
            Ok(plan) => plan,
            Err(error) => {
                self.error = ScanError::Detailed(error);
                return;
            }
        };
        let information = self.information;
        let total = plan.total;
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicUsize::new(0));
        let cancelled = stop.clone();
        let completed = done.clone();
        let (send, receive) = mpsc::channel();
        let launch = thread::Builder::new()
            .name("codebase-network-scan".into())
            .spawn(move || {
                let launch_error = scan_plan_with_probe(
                    &plan,
                    information,
                    &cancelled,
                    &completed,
                    &send,
                    &crate::network_probe::probe,
                );
                let _ = send.send(match launch_error {
                    Some(error) => Event::Failed(error),
                    None => Event::Finished,
                });
            });
        match launch {
            Ok(_) => {
                self.running = Some(Running {
                    stop,
                    done,
                    total,
                    receive,
                });
                self.results.clear();
                self.details.clear();
                self.status.clear();
            }
            Err(error) => self.error = ScanError::Start(error),
        }
    }

    pub fn open_host(&mut self, ip: &str) {
        if !crate::enterprise_policy::current().allow_network_scanner {
            self.error = ScanError::Phrase("msg.596ebff47c93b467");
            return;
        }
        self.visible = true;
        if self.running.is_none() {
            self.range = ip.into();
        }
    }
    pub fn poll(&mut self) {
        let Some(running) = &self.running else {
            return;
        };
        for _ in 0..256 {
            match running.receive.try_recv() {
                Ok(Event::Open(result)) => {
                    if let Ok(ip) = result.ip.parse::<IpAddr>() {
                        self.results.push((
                            SocketAddr::new(ip, result.port),
                            Duration::from_secs_f64(result.latency_ms / 1000.),
                        ));
                    }
                    self.details.push(result);
                }
                Ok(Event::Intercepted) => {
                    self.error = ScanError::Phrase("msg.ace8194008762970");
                }
                Ok(Event::Finished) => {
                    let done = running.done.load(Ordering::Relaxed);
                    self.status = ScanStatus::Finished {
                        done,
                        total: running.total,
                        open: self.results.len(),
                    };
                    self.results.sort_by_key(|(endpoint, _)| *endpoint);
                    self.sort_details();
                    self.running = None;
                    break;
                }
                Ok(Event::Failed(error)) => {
                    self.error = ScanError::Interrupted(error);
                    self.running = None;
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.error = ScanError::Phrase("msg.aef23a5d2d28345c");
                    self.running = None;
                    break;
                }
            }
        }
    }

    pub fn show_with_broker(
        &mut self,
        ctx: &egui::Context,
        mut broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        if !self.visible {
            self.export = None;
            return;
        }
        if let Some(task) = &mut self.export {
            if let Some(result) = task.poll(ctx) {
                match result {
                    Ok(saved) => {
                        self.exported = saved;
                        self.status = ScanStatus::Phrase(if saved {
                            "msg.c60dcf56fe118990"
                        } else {
                            "msg.1637675005db4afb"
                        });
                    }
                    Err(error) => self.error = ScanError::Detailed(error),
                }
                self.export = None;
            }
        }
        let mut visible = self.visible;
        let mut close_clicked = false;
        crate::ui_dialogs::Window::new("msg.e50df7e7e82f7aed")
            .independent(true)
            .open(&mut visible)
            .default_width(1050.0)
            .show(ctx, |ui| {
                ui.add_enabled_ui(self.running.is_none(), |ui| {
                    egui::Grid::new("tcp-scan-params")
                        .num_columns(2)
                        .show(ui, |ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.d2e084f3f8b00759"),
                            );
                            let range_resp = crate::ui_widgets::pasteable_singleline(
                                ui,
                                egui::TextEdit::singleline(&mut self.range)
                                    .hint_text("192.168.1.0/24")
                                    .char_limit(64),
                            );
                            crate::ui_dialogs::focus_first_field_if_new(ui, &range_resp);
                            ui.end_row();
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.8266cb941c9e44e2"),
                            );
                            ui.horizontal(|ui| {
                                let width = ((ui.available_width() - 72.) * 0.5).max(50.);
                                crate::ui_widgets::field_label(
                                    ui,
                                    crate::i18n::text("msg.5f201355756a6245"),
                                );
                                ui.add_sized(
                                    [width, 28.],
                                    egui::DragValue::new(&mut self.port_from).range(1..=65535),
                                );
                                crate::ui_widgets::field_label(
                                    ui,
                                    crate::i18n::text("msg.102dcd5d8636066d"),
                                );
                                ui.add_sized(
                                    [width, 28.],
                                    egui::DragValue::new(&mut self.port_to).range(1..=65535),
                                );
                            });
                            ui.end_row();
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.44163bbaaf706f11"),
                            );
                            ui.add(egui::DragValue::new(&mut self.timeout).range(100..=3000));
                            ui.end_row();
                        });
                    ui.checkbox(
                        &mut self.information,
                        crate::i18n::text("msg.78884ba93dbc330f"),
                    );
                });
                if self.exported {
                    crate::ui_widgets::notify(ctx, egui::Id::unique("scan-export"), "");
                    self.exported = false;
                }
                ui.horizontal(|ui| {
                    ui.strong(crate::i18n::text("msg.74160c38485f6064"));
                    crate::ui_widgets::right_actions(ui, |ui| {
                        let response = crate::ui_widgets::icon_button(
                            ui,
                            crate::ui_widgets::Icon::Spreadsheet,
                            crate::i18n::text("msg.d08c83d31aa4aa09"),
                            false,
                            !self.details.is_empty() && self.export.is_none(),
                        );
                        if response.clicked() {
                            let details = self.details.clone();
                            if let Some(broker) = broker.as_deref_mut() {
                                match crate::network_xlsx::ExportTask::start(
                                    ui.ctx(),
                                    broker,
                                    ui.ctx().viewport_id(),
                                    move || export_rows(&details),
                                    true,
                                    "network-ports",
                                ) {
                                    Ok(task) => self.export = Some(task),
                                    Err(error) => self.error = ScanError::Detailed(error),
                                }
                            } else {
                                self.error = ScanError::Phrase("msg.cc993a7d4be5ccd4");
                            }
                        }
                        response.context_menu(|ui| {
                            crate::ui_widgets::configure_singleline_menu(ui);
                            if ui
                                .add_enabled(
                                    !self.details.is_empty() && self.export.is_none(),
                                    egui::Button::new(crate::i18n::text("msg.ad618e866cee3838")),
                                )
                                .clicked()
                            {
                                let details = self.details.clone();
                                if let Some(broker) = broker.as_deref_mut() {
                                    match crate::network_xlsx::ExportTask::start(
                                        ui.ctx(),
                                        broker,
                                        ui.ctx().viewport_id(),
                                        move || export_rows(&details),
                                        false,
                                        "network-ports",
                                    ) {
                                        Ok(task) => self.export = Some(task),
                                        Err(error) => self.error = ScanError::Detailed(error),
                                    }
                                } else {
                                    self.error = ScanError::Phrase("msg.cc993a7d4be5ccd4");
                                }
                                ui.close();
                            }
                        });
                    });
                });
                let row_height = ui.text_style_height(&egui::TextStyle::Monospace).max(20.) + 6.;
                let mut clicked_sort = None;
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    let total_w = ui.available_width().max(320.0);
                    let w_addr = (total_w * 0.28).max(110.0);
                    let w_port = (total_w * 0.14).max(64.0);
                    let w_state = (total_w * 0.18).max(76.0);
                    let w_service = (total_w - w_addr - w_port - w_state - 24.0).max(100.0);
                    let cols = [
                        (ScanSortColumn::Address, crate::i18n::text("msg.da82e80563d75a61"), w_addr),
                        (ScanSortColumn::Port, crate::i18n::text("msg.90947197f86bfdea"), w_port),
                        (ScanSortColumn::Service, crate::i18n::text("msg.52ed18b3145a0f02"), w_service),
                        (ScanSortColumn::State, crate::i18n::text("msg.ca285db3dd751eb1"), w_state),
                    ];
                    ui.horizontal(|ui| {
                        for (col, title, width) in cols {
                            let label = if self.sort_col == col {
                                format!("{title} {}", if self.sort_desc { "▼" } else { "▲" })
                            } else {
                                title.to_owned()
                            };
                            let resp = ui.add_sized(
                                [width, row_height],
                                egui::Button::new(egui::RichText::new(label).strong()).frame(false),
                            );
                            if resp.clicked() {
                                clicked_sort = Some(col);
                            }
                        }
                    });
                    ui.separator();
                    let open_state = crate::i18n::text("msg.2348f99874421257");
                    egui::ScrollArea::vertical()
                        .id_salt("tcp-scan-results")
                        .auto_shrink([false, false])
                        .max_height(row_height * 7. + ui.spacing().item_spacing.y * 6.)
                        .min_scrolled_height(row_height * 7. + ui.spacing().item_spacing.y * 6.)
                        .show_rows(ui, row_height, self.details.len(), |ui, range| {
                            for result in &self.details[range] {
                                let full_line = format_scan_row_line(result);
                                let port_str = result.port.to_string();
                                let service_display = if result.display_description().is_empty() {
                                    result.service.clone()
                                } else {
                                    format!("{} · {}", result.service, result.display_description())
                                };
                                let state_display = if result.latency_ms > 0.0 {
                                    format!("{open_state} ({:.1} ms)", result.latency_ms)
                                } else {
                                    open_state.to_owned()
                                };
                                ui.horizontal(|ui| {
                                    let scan_cell = |ui: &mut egui::Ui, text: &str| {
                                        let mut resp = ui.add(
                                            egui::Label::new(text)
                                                .truncate()
                                                .sense(egui::Sense::click()),
                                        );
                                        if !text.is_empty() {
                                            resp = resp.on_hover_text(text);
                                        }
                                        resp
                                    };
                                    let r_addr = ui
                                        .allocate_ui_with_layout(
                                            egui::vec2(w_addr, row_height),
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| scan_cell(ui, &result.ip),
                                        )
                                        .inner;
                                    let r_port = ui
                                        .allocate_ui_with_layout(
                                            egui::vec2(w_port, row_height),
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| scan_cell(ui, &port_str),
                                        )
                                        .inner;
                                    let r_svc = ui
                                        .allocate_ui_with_layout(
                                            egui::vec2(w_service, row_height),
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| scan_cell(ui, &service_display),
                                        )
                                        .inner;
                                    let r_state = ui
                                        .allocate_ui_with_layout(
                                            egui::vec2(w_state, row_height),
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| scan_cell(ui, &state_display),
                                        )
                                        .inner;
                                    for (cell_resp, cell_text) in [
                                        (r_addr, result.ip.as_str()),
                                        (r_port, port_str.as_str()),
                                        (r_svc, service_display.as_str()),
                                        (r_state, state_display.as_str()),
                                    ] {
                                        let cell_copy = cell_text.to_owned();
                                        cell_resp.context_menu(|ui| {
                                            crate::ui_widgets::configure_singleline_menu(ui);
                                            if ui
                                                .add_enabled(
                                                    !cell_copy.is_empty(),
                                                    egui::Button::new(crate::i18n::text(
                                                        "msg.ac848ea8ff2381e6",
                                                    )),
                                                )
                                                .clicked()
                                            {
                                                crate::ui_widgets::copy_text_with_toast(
                                                    ui.ctx(),
                                                    cell_copy.clone(),
                                                );
                                                ui.close();
                                            }
                                            if ui
                                                .button(crate::i18n::text("msg.e7738e2cb98ec6db"))
                                                .clicked()
                                            {
                                                crate::ui_widgets::copy_text_with_toast(
                                                    ui.ctx(),
                                                    result.ip.clone(),
                                                );
                                                ui.close();
                                            }
                                            if ui
                                                .button(crate::i18n::text("msg.db57a57f0e3139df"))
                                                .clicked()
                                            {
                                                crate::ui_widgets::copy_text_with_toast(
                                                    ui.ctx(),
                                                    full_line.clone(),
                                                );
                                                ui.close();
                                            }
                                        });
                                    }
                                });
                            }
                        });
                });
                if let Some(col) = clicked_sort {
                    if self.sort_col == col {
                        self.sort_desc = !self.sort_desc;
                    } else {
                        self.sort_col = col;
                        self.sort_desc = false;
                    }
                    self.sort_details();
                }
                let (progress, text) = if let Some(run) = &self.running {
                    let done = run.done.load(Ordering::Relaxed);
                    (
                        done as f32 / run.total as f32,
                        format!("{done} / {}", run.total),
                    )
                } else {
                    (
                        if self.status.is_empty() { 0. } else { 1. },
                        self.status.display(),
                    )
                };
                ui.add(egui::ProgressBar::new(progress).text(text));
                let mut start_clicked = false;
                let validation = range_count(
                    &self.range,
                    self.port_from,
                    self.port_to,
                    self.timeout,
                );
                let scan_allowed = crate::enterprise_policy::current().allow_network_scanner;
                let can_start = self.running.is_none() && scan_allowed && validation.is_ok();
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    close_clicked = ui
                        .button(crate::i18n::text("msg.a7a4033657e89fc9"))
                        .clicked();
                    if self.running.is_some() {
                        if crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.3396400da0c46e24"),
                        )
                        .clicked()
                        {
                            self.stop();
                        }
                    } else {
                        start_clicked = crate::ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text("msg.75168b402337248a"),
                            can_start,
                        )
                        .on_disabled_hover_text(if !scan_allowed {
                            crate::i18n::text("msg.596ebff47c93b467").to_owned()
                        } else {
                            validation.err().map(|e| e.to_string()).unwrap_or_default()
                        })
                        .clicked();
                    }
                });
                if start_clicked
                    || (!close_clicked && can_start && crate::ui_widgets::modal_enter_pressed(ui))
                {
                    self.start();
                }
                crate::ui_widgets::error_notification(ui, self.error.display());
            });
        if close_clicked {
            visible = false;
        }
        self.visible = visible;
        if !visible {
            self.export = None;
        }
        if !visible {
            self.stop();
        }
        if self.running.is_some() || self.export.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    fn sort_details(&mut self) {
        let col = self.sort_col;
        let desc = self.sort_desc;
        self.details
            .sort_by(|a, b| compare_scan_ports(a, b, col, desc));
    }
}

fn range_count(range: &str, first: u16, last: u16, timeout: u16) -> Result<usize> {
    anyhow::ensure!(
        first > 0 && first <= last,
        crate::network_diagnostics::NetworkError("msg.c3e68efb49d0f347")
    );
    let hosts = parse_plan(range, "1", timeout)?.total;
    let total = hosts
        .checked_mul(usize::from(last) - usize::from(first) + 1)
        .context(crate::network_diagnostics::NetworkError(
            "msg.c6f07f234aa96638",
        ))?;
    anyhow::ensure!(
        total <= 1_048_576,
        crate::network_diagnostics::NetworkError("msg.194a25dfe49a0550")
    );
    Ok(total)
}
fn range_plan(range: &str, first: u16, last: u16, timeout: u16) -> Result<Plan> {
    let total = range_count(range, first, last, timeout)?;
    let mut plan = parse_plan(range, "1", timeout)?;
    plan.ports = (first..=last).collect();
    plan.total = total;
    Ok(plan)
}

fn parse_plan(range: &str, ports: &str, timeout: u16) -> Result<Plan> {
    let range = range.trim();
    let (first_range, hosts): (HostRange, u64) = if range.contains(':') {
        let parse_v6 = |value: &str| -> Result<u128> {
            Ok(u128::from(
                value
                    .trim()
                    .trim_matches(['[', ']'])
                    .parse::<Ipv6Addr>()
                    .context(crate::network_diagnostics::NetworkError(
                        "msg.1bcfafc5485d6adf",
                    ))?,
            ))
        };
        let (first, last) = if let Some((host, prefix)) = range.split_once('/') {
            let prefix: u8 =
                prefix
                    .trim()
                    .parse()
                    .context(crate::network_diagnostics::NetworkError(
                        "msg.1262e5bdf41c60a7",
                    ))?;
            if !(116..=128).contains(&prefix) {
                bail!(crate::network_diagnostics::NetworkError(
                    "msg.05eed7e3edfd2de7"
                ));
            }
            let mask = if prefix == 0 {
                0
            } else {
                u128::MAX << (128 - prefix)
            };
            let base = parse_v6(host)? & mask;
            let end = base | !mask;
            (base, end)
        } else if let Some((start, end)) = range.split_once('-') {
            (parse_v6(start)?, parse_v6(end)?)
        } else {
            let address = parse_v6(range)?;
            (address, address)
        };
        let diff = last
            .checked_sub(first)
            .context(crate::network_diagnostics::NetworkError(
                "msg.4fbb85621a95c94a",
            ))?;
        let hosts = u64::try_from(diff)
            .ok()
            .and_then(|d| d.checked_add(1))
            .unwrap_or(u64::MAX);
        if hosts > 4096
            || first == 0
            || Ipv6Addr::from(first).is_multicast()
            || Ipv6Addr::from(last).is_multicast()
        {
            bail!(crate::network_diagnostics::NetworkError(
                "msg.dd65c6fcf7f11e63"
            ));
        }
        (HostRange::V6(first), hosts)
    } else {
        let ip = |value: &str| -> Result<u32> {
            Ok(u32::from(value.trim().parse::<Ipv4Addr>().context(
                crate::network_diagnostics::NetworkError("msg.1bcfafc5485d6adf"),
            )?))
        };
        let (first, last) = if let Some((host, prefix)) = range.split_once('/') {
            let prefix: u8 =
                prefix
                    .trim()
                    .parse()
                    .context(crate::network_diagnostics::NetworkError(
                        "msg.1262e5bdf41c60a7",
                    ))?;
            if !(20..=32).contains(&prefix) {
                bail!(crate::network_diagnostics::NetworkError(
                    "msg.05eed7e3edfd2de7"
                ));
            }
            let mask = u32::MAX << (32 - prefix);
            let base = ip(host)? & mask;
            let broadcast = base | !mask;
            if prefix < 31 {
                (base + 1, broadcast - 1)
            } else {
                (base, broadcast)
            }
        } else if let Some((start, end)) = range.split_once('-') {
            (ip(start)?, ip(end)?)
        } else {
            let address = ip(range)?;
            (address, address)
        };
        let hosts = u64::from(last).checked_sub(u64::from(first)).context(
            crate::network_diagnostics::NetworkError("msg.4fbb85621a95c94a"),
        )? + 1;
        if hosts > 4096
            || Ipv4Addr::from(first).octets()[0] == 0
            || last >= u32::from(Ipv4Addr::new(224, 0, 0, 0))
        {
            bail!(crate::network_diagnostics::NetworkError(
                "msg.dd65c6fcf7f11e63"
            ));
        }
        (HostRange::V4(first), hosts)
    };
    let mut selected = BTreeSet::new();
    let port = |value: &str| -> Result<u16> {
        let port: u16 = value
            .trim()
            .parse()
            .context(crate::network_diagnostics::NetworkError(
                "msg.67c0602b7b98e5a4",
            ))?;
        if port == 0 {
            bail!(crate::network_diagnostics::NetworkError(
                "msg.8b858e3f17573e58"
            ));
        }
        Ok(port)
    };
    for value in ports.split(',') {
        let (first, last) = if let Some((first, last)) = value.split_once('-') {
            (port(first)?, port(last)?)
        } else {
            let port = port(value)?;
            (port, port)
        };
        if first > last {
            bail!(crate::network_diagnostics::NetworkError(
                "msg.24a00e8db2ff7ffc"
            ));
        }
        for port in first..=last {
            selected.insert(port);
            if selected.len() > 65535 {
                bail!(crate::network_diagnostics::NetworkError(
                    "msg.00ac36a733b8777e"
                ));
            }
        }
    }
    let total = hosts as usize * selected.len();
    if total == 0 || total > 1_048_576 {
        bail!(crate::network_diagnostics::NetworkError(
            "msg.589661e8b5eb2e10"
        ));
    }
    Ok(Plan {
        first: first_range,
        ports: selected.into_iter().collect(),
        total,
        timeout: Duration::from_millis(u64::from(timeout)),
    })
}



fn export_rows(results: &[crate::network_probe::Port]) -> Vec<Vec<String>> {
    let mut rows = vec![[
        crate::i18n::text("msg.da82e80563d75a61"),
        crate::i18n::text("msg.90947197f86bfdea"),
        crate::i18n::text("msg.b3680d4b20719aa3"),
        crate::i18n::text("msg.ca285db3dd751eb1"),
        crate::i18n::text("msg.52ed18b3145a0f02"),
        crate::i18n::text("msg.b3680f2cba5f35d0"),
        crate::i18n::text("msg.791d019ed9d4eba8"),
        crate::i18n::text("msg.c7bad1df2f4e1c30"),
        crate::i18n::text("msg.08d40ecc83485362"),
        crate::i18n::text("msg.5fcca1576ab8ed12"),
        crate::i18n::text("msg.b2de7fdce49615c8"),
    ]
    .map(str::to_owned)
    .to_vec()];
    rows.extend(results.iter().map(|r| {
        vec![
            r.ip.clone(),
            r.port.to_string(),
            r.protocol.clone(),
            crate::i18n::text("msg.2348f99874421257").into(),
            r.service.clone(),
            r.display_description().to_owned(),
            format!("{:.3}", r.latency_ms),
            r.banner.clone(),
            r.observed.clone(),
            crate::i18n::text("msg.88558c30e8939c52").into(),
            crate::i18n::text("msg.0033120af89b6711").into(),
        ]
    }));
    rows
}
