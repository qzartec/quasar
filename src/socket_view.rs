use anyhow::{bail, Context, Result};
use eframe::egui;
use serde::Deserialize;
use std::{
    process::Command,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::Instant,
};

#[derive(Clone, Deserialize)]
struct Row {
    protocol: String,
    local: String,
    remote: String,
    state: String,
    pid: Option<u32>,
}

#[derive(Default)]
enum SocketError {
    #[default]
    Empty,
    Start(std::io::Error),
    Detailed(anyhow::Error),
    Phrase(&'static str),
}
impl SocketError {
    fn clear(&mut self) {
        *self = Self::Empty;
    }
    fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }
    fn display(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Start(error) => crate::tr_format!("msg.5f63b2478c0c0340", error = error),
            Self::Detailed(error) => format!("{error:#}"),
            Self::Phrase(key) => crate::i18n::text(key).to_owned(),
        }
    }
}
#[derive(Debug)]
struct SocketCommandFailure {
    windows: bool,
    stderr: String,
}
impl std::fmt::Display for SocketCommandFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = if self.windows {
            crate::tr_format!("msg.dded5b06aa2c7c31", self.stderr)
        } else {
            crate::tr_format!("msg.7b15f8f97690a7d2", self.stderr)
        };
        f.write_str(&text)
    }
}
impl std::error::Error for SocketCommandFailure {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SortColumn {
    #[default]
    Protocol,
    Local,
    Remote,
    State,
    Pid,
}

impl SortColumn {
    const ALL: [Self; 5] = [
        Self::Protocol,
        Self::Local,
        Self::Remote,
        Self::State,
        Self::Pid,
    ];
}

#[derive(Default)]
pub struct Manager {
    pub visible: bool,
    rows: Vec<Row>,
    filter: String,
    protocol_filter: crate::ui_widgets::ValueFilter,
    state_filter: crate::ui_widgets::ValueFilter,
    sort_column: SortColumn,
    sort_descending: bool,
    pending: Option<Receiver<Result<Vec<Row>>>>,
    error: SocketError,
    updated: Option<Instant>,
    export: Option<crate::network_xlsx::ExportTask>,
}

impl Manager {
    fn refresh(&mut self) {
        if self.pending.is_some() {
            return;
        }
        self.error.clear();
        let (send, receive) = mpsc::channel();
        match thread::Builder::new()
            .name("codebase-ports".into())
            .spawn(move || {
                let _ = send.send(read_sockets());
            }) {
            Ok(_) => self.pending = Some(receive),
            Err(error) => self.error = SocketError::Start(error),
        }
    }

    pub fn poll(&mut self) {
        let Some(receive) = &self.pending else {
            return;
        };
        let result = match receive.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!(
                crate::network_diagnostics::NetworkError("msg.04cf662f353bcd13")
            )),
        };
        self.pending = None;
        match result {
            Ok(mut rows) => {
                rows.sort_by(|a, b| {
                    a.protocol
                        .cmp(&b.protocol)
                        .then_with(|| a.local.cmp(&b.local))
                        .then_with(|| a.pid.cmp(&b.pid))
                });
                self.rows = rows;
                self.updated = Some(Instant::now());
            }
            Err(error) => self.error = SocketError::Detailed(error),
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
                if let Err(error) = result {
                    self.error = SocketError::Detailed(error);
                }
                self.export = None;
            }
        }
        if self.updated.is_none() && self.error.is_empty() {
            self.refresh();
        }
        let mut visible = self.visible;
        crate::ui_dialogs::Window::new("msg.74160c38485f6064")
            .open(&mut visible)
            .default_size([960., 560.])
            .body_scroll(false)
            .show(ctx, |ui| self.contents(ui, &mut broker));
        self.visible = visible;
        if !visible {
            self.export = None;
        }
    }
    fn toggle_sort(&mut self, column: SortColumn) {
        if self.sort_column == column {
            self.sort_descending = !self.sort_descending;
        } else {
            self.sort_column = column;
            self.sort_descending = false;
        }
    }

    fn contents(
        &mut self,
        ui: &mut egui::Ui,
        broker: &mut Option<&mut crate::file_picker_broker::Broker>,
    ) {
        let filter_id = ui.make_persistent_id("socket-view-filter");
        if !crate::ui_dialogs::modal_is_open(ui.ctx()) {
            if ui.input_mut(|input| {
                input.consume_shortcut(&egui::KeyboardShortcut::new(
                    egui::Modifiers::COMMAND,
                    egui::Key::F,
                ))
            }) {
                ui.memory_mut(|memory| memory.request_focus(filter_id));
            }
            if self.pending.is_none()
                && ui.input_mut(|input| {
                    input.consume_key(egui::Modifiers::NONE, egui::Key::F5)
                        || input.consume_shortcut(&egui::KeyboardShortcut::new(
                            egui::Modifiers::COMMAND,
                            egui::Key::R,
                        ))
                })
            {
                self.refresh();
            }
        }
        ui.horizontal(|ui| {
            crate::ui_widgets::field_label(ui, crate::i18n::text("msg.da82e80563d75a61"));
            let focus_state_id = filter_id.with("had-focus");
            let filter_had_focus =
                ui.data(|data| data.get_temp::<bool>(focus_state_id).unwrap_or(false));
            if filter_had_focus {
                crate::ui_dialogs::suppress_escape_close(ui.ctx());
                if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                {
                    if !self.filter.is_empty() {
                        self.filter.clear();
                        ui.memory_mut(|memory| memory.request_focus(filter_id));
                    } else {
                        ui.memory_mut(|memory| memory.surrender_focus(filter_id));
                    }
                }
            }
            let filter_resp = crate::ui_widgets::pasteable_singleline_with_id(
                ui,
                filter_id,
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text(crate::ui_widgets::tooltip_with_shortcut(
                        crate::i18n::text("msg.be6156b8e4de367a"),
                        "Ctrl+F",
                    ))
                    .desired_width(f32::INFINITY),
            );
            let filter_has_focus = filter_resp.has_focus();
            ui.data_mut(|data| data.insert_temp(focus_state_id, filter_has_focus));
        });
        ui.horizontal_wrapped(|ui| {
            self.protocol_filter.show(
                ui,
                "socket-protocol",
                crate::i18n::text("msg.b3680d4b20719aa3"),
                self.rows.iter().map(|r| r.protocol.clone()),
            );
            self.state_filter.show_mapped(
                ui,
                "socket-state",
                crate::i18n::text("msg.ca285db3dd751eb1"),
                self.rows.iter().map(|r| state_key(&r.state).to_owned()),
                |state| state_name(state).to_owned(),
            );
        });
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 32.),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                let refresh_tip = crate::ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.603e460bf59cac0f"),
                    "F5 / Ctrl+R",
                );
                if crate::ui_widgets::icon_button(
                    ui,
                    crate::ui_widgets::Icon::Refresh,
                    &refresh_tip,
                    false,
                    self.pending.is_none(),
                )
                .clicked()
                {
                    self.refresh();
                }
                if self.pending.is_some() {
                    ui.spinner();
                }
                crate::ui_widgets::right_actions(ui, |ui| {
                    if crate::ui_widgets::icon_button(
                        ui,
                        crate::ui_widgets::Icon::Spreadsheet,
                        crate::i18n::text("msg.4754a83558d649a1"),
                        false,
                        self.export.is_none() && !self.rows.is_empty(),
                    )
                    .clicked()
                    {
                        let selected: Vec<Row> =
                            self.filtered_rows().into_iter().cloned().collect();
                        if let Some(broker) = broker.as_deref_mut() {
                            match crate::network_xlsx::ExportTask::start(
                                ui.ctx(),
                                broker,
                                ui.ctx().viewport_id(),
                                move || {
                                    let mut rows = vec![[
                                        crate::i18n::text("msg.b3680d4b20719aa3"),
                                        crate::i18n::text("msg.645ba66046ed439c"),
                                        crate::i18n::text("msg.abdaa34ea5007d20"),
                                        crate::i18n::text("msg.ca285db3dd751eb1"),
                                        "PID",
                                    ]
                                    .map(str::to_owned)
                                    .to_vec()];
                                    rows.extend(selected.into_iter().map(|r| {
                                        vec![
                                            r.protocol,
                                            r.local,
                                            r.remote,
                                            state_name(&r.state).into(),
                                            r.pid.map(|p| p.to_string()).unwrap_or_default(),
                                        ]
                                    }));
                                    rows
                                },
                                true,
                                "open-network-ports",
                            ) {
                                Ok(task) => self.export = Some(task),
                                Err(error) => self.error = SocketError::Detailed(error),
                            }
                        } else {
                            self.error = SocketError::Phrase("msg.cc993a7d4be5ccd4");
                        }
                    }
                });
            },
        );
        ui.separator();
        if let Some(clicked_col) = header_cells(
            ui,
            [
                crate::i18n::text("msg.b3680d4b20719aa3"),
                crate::i18n::text("msg.645ba66046ed439c"),
                crate::i18n::text("msg.abdaa34ea5007d20"),
                crate::i18n::text("msg.ca285db3dd751eb1"),
                "PID",
            ],
            self.sort_column,
            self.sort_descending,
        ) {
            self.toggle_sort(clicked_col);
        }
        let rows = self.filtered_rows();
        let height = ui.text_style_height(&egui::TextStyle::Monospace).max(20.0) + 8.;
        egui::ScrollArea::vertical()
            .id_salt("socket-view")
            .auto_shrink([false, false])
            .max_height((ui.available_height() - 28.).clamp(40., 420.))
            .show_rows(ui, height, rows.len(), |ui, range| {
                for row in &rows[range] {
                    let pid = row
                        .pid
                        .map(|pid| pid.to_string())
                        .unwrap_or_else(|| "—".into());
                    cells(
                        ui,
                        [
                            &row.protocol,
                            &row.local,
                            &row.remote,
                            state_name(&row.state),
                            &pid,
                        ],
                    );
                }
            });
        ui.small(crate::tr_format!(
            "msg.36a6c1422784be1e",
            rows.len(),
            self.rows.len()
        ));
        crate::ui_widgets::error_notification(ui, &self.error.display());
    }

    fn matches_filter(&self, row: &Row) -> bool {
        if !self.protocol_filter.matches(&row.protocol)
            || !self.state_filter.matches(state_key(&row.state))
        {
            return false;
        }
        let needle = self.filter.trim().to_lowercase();
        if needle.is_empty() {
            return true;
        }
        [
            row.protocol.as_str(),
            row.local.as_str(),
            row.remote.as_str(),
            row.state.as_str(),
            state_name(&row.state),
        ]
        .iter()
        .any(|value| value.to_lowercase().contains(&needle))
            || row
                .pid
                .is_some_and(|pid| pid.to_string().contains(&needle))
    }

    fn filtered_rows(&self) -> Vec<&Row> {
        let mut matched: Vec<&Row> = self
            .rows
            .iter()
            .filter(|row| self.matches_filter(row))
            .collect();
        let col = self.sort_column;
        let desc = self.sort_descending;
        matched.sort_by(|a, b| {
            let ord = match col {
                SortColumn::Protocol => a
                    .protocol
                    .cmp(&b.protocol)
                    .then_with(|| a.local.cmp(&b.local)),
                SortColumn::Local => endpoint_sort_key(&a.local)
                    .cmp(&endpoint_sort_key(&b.local))
                    .then_with(|| a.protocol.cmp(&b.protocol)),
                SortColumn::Remote => endpoint_sort_key(&a.remote)
                    .cmp(&endpoint_sort_key(&b.remote))
                    .then_with(|| a.local.cmp(&b.local)),
                SortColumn::State => state_name(&a.state)
                    .cmp(state_name(&b.state))
                    .then_with(|| a.local.cmp(&b.local)),
                SortColumn::Pid => a.pid.cmp(&b.pid).then_with(|| a.local.cmp(&b.local)),
            };
            if desc {
                ord.reverse()
            } else {
                ord
            }
        });
        matched
    }
}

fn endpoint_sort_key(endpoint: &str) -> (&str, u16) {
    if let Some((host, port)) = endpoint.rsplit_once(':') {
        if let Ok(port_num) = port.parse::<u16>() {
            return (host, port_num);
        }
    }
    (endpoint, 0)
}

fn header_cells(
    ui: &mut egui::Ui,
    values: [&str; 5],
    sort_column: SortColumn,
    sort_descending: bool,
) -> Option<SortColumn> {
    let height = ui.text_style_height(&egui::TextStyle::Monospace).max(20.) + 8.;
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width().max(0.), height),
        egui::Sense::hover(),
    );
    ui.painter()
        .rect_filled(rect, 0., ui.visuals().faint_bg_color);
    let mut clicked = None;
    let mut x = rect.left();
    for ((value, part), col) in values
        .into_iter()
        .zip([0.12, 0.27, 0.27, 0.23, 0.11])
        .zip(SortColumn::ALL)
    {
        let cell = egui::Rect::from_min_max(
            egui::pos2(x, rect.top()),
            egui::pos2(x + rect.width() * part, rect.bottom()),
        );
        x = cell.right();
        let resp = ui.interact(cell, ui.scope_id().with(("socket-col-hdr", col as usize)), egui::Sense::click());
        if resp.hovered() {
            ui.painter()
                .rect_filled(cell, 0., ui.visuals().widgets.hovered.weak_bg_fill);
        }
        let inner = cell.shrink2(egui::vec2(4., 2.));
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        child.set_clip_rect(inner.intersect(ui.clip_rect()));
        child.spacing_mut().item_spacing.x = 3.0;
        let active = col == sort_column;
        let label_resp = child
            .add(
                egui::Label::new(egui::RichText::new(value).strong())
                    .truncate()
                    .sense(egui::Sense::click()),
            )
            .on_hover_text(value);
        if active {
            child.label(
                egui::RichText::new(if sort_descending { "▼" } else { "▲" })
                    .small()
                    .weak(),
            );
        }
        if resp.clicked() || label_resp.clicked() {
            clicked = Some(col);
        }
        ui.painter().line_segment(
            [cell.right_top(), cell.right_bottom()],
            ui.visuals().widgets.noninteractive.bg_stroke,
        );
    }
    ui.painter().line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        ui.visuals().widgets.noninteractive.bg_stroke,
    );
    clicked
}

fn cells(ui: &mut egui::Ui, values: [&str; 5]) {
    let height = ui.text_style_height(&egui::TextStyle::Monospace).max(20.) + 8.;
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width().max(0.), height),
        egui::Sense::hover(),
    );
    let mut x = rect.left();
    for (value, part) in values.into_iter().zip([0.12, 0.27, 0.27, 0.23, 0.11]) {
        let cell = egui::Rect::from_min_max(
            egui::pos2(x, rect.top()),
            egui::pos2(x + rect.width() * part, rect.bottom()),
        );
        x = cell.right();
        let inner = cell.shrink2(egui::vec2(4., 2.));
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        child.set_clip_rect(inner.intersect(ui.clip_rect()));
        crate::ui_widgets::copyable_table_cell(&mut child, value, value);
        ui.painter().line_segment(
            [cell.right_top(), cell.right_bottom()],
            ui.visuals().widgets.noninteractive.bg_stroke,
        );
    }
    ui.painter().line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        ui.visuals().widgets.noninteractive.bg_stroke,
    );
}

fn state_key(state: &str) -> &str {
    match state {
        "LISTEN" | "Listen" => "LISTEN",
        "ESTAB" | "Established" => "ESTAB",
        "UNCONN" | "Bound" => "UNCONN",
        "TIME-WAIT" | "TimeWait" => "TIME-WAIT",
        "CLOSE-WAIT" | "CloseWait" => "CLOSE-WAIT",
        state => state,
    }
}

fn state_name(state: &str) -> &str {
    match state_key(state) {
        "LISTEN" => crate::i18n::text("msg.89c9e3a11aee33c4"),
        "ESTAB" => crate::i18n::text("msg.0b29a3640f4cad3a"),
        "UNCONN" => crate::i18n::text("msg.dcd4171ccfe9df0e"),
        "TIME-WAIT" => crate::i18n::text("msg.eb058aeccb9d786b"),
        "CLOSE-WAIT" => crate::i18n::text("msg.42cf1a69cc21f805"),
        _ => state,
    }
}

fn run_command_with_timeout(
    command: &mut Command,
    timeout: std::time::Duration,
    windows: bool,
) -> Result<std::process::Output> {
    use std::io::Read;
    let mut child = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_t = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stdout {
            let _ = s.take(8 * 1024 * 1024).read_to_end(&mut buf);
        }
        buf
    });
    let err_t = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stderr {
            let _ = s.take(4096).read_to_end(&mut buf);
        }
        buf
    });
    let deadline = std::time::Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if std::time::Instant::now() >= deadline {
            timed_out = true;
            let _ = child.kill();
            break child.wait()?;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    };
    if timed_out {
        bail!(SocketCommandFailure {
            windows,
            stderr: "timeout".into(),
        });
    }
    let stdout = out_t.join().unwrap_or_default();
    let stderr = err_t.join().unwrap_or_default();
    Ok(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

#[cfg(windows)]
fn read_sockets() -> Result<Vec<Row>> {
    use std::os::windows::process::CommandExt;
    let script = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$tcpErr = @()
$udpErr = @()
$rows = @(
  Get-NetTCPConnection -ErrorAction SilentlyContinue -ErrorVariable tcpErr | ForEach-Object {
    [pscustomobject]@{
      protocol = 'TCP'; local = ('[{0}]:{1}' -f $_.LocalAddress,$_.LocalPort)
      remote = ('[{0}]:{1}' -f $_.RemoteAddress,$_.RemotePort)
      state = [string]$_.State; pid = $_.OwningProcess
    }
  }
  Get-NetUDPEndpoint -ErrorAction SilentlyContinue -ErrorVariable udpErr | ForEach-Object {
    [pscustomobject]@{
      protocol = 'UDP'; local = ('[{0}]:{1}' -f $_.LocalAddress,$_.LocalPort)
      remote = '—'; state = 'Bound'; pid = $_.OwningProcess
    }
  }
)
if ($rows.Count -eq 0 -and $tcpErr.Count -gt 0 -and $udpErr.Count -gt 0) {
  [Console]::Error.WriteLine(($tcpErr + $udpErr | ForEach-Object { $_.ToString() }) -join '; ')
  exit 1
}
ConvertTo-Json -InputObject $rows -Compress
"#;
    let mut cmd = Command::new(crate::network_diagnostics::windows_powershell_path());
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script])
        .creation_flags(0x0800_0000);
    let output = run_command_with_timeout(&mut cmd, std::time::Duration::from_secs(15), true)
        .context(crate::network_diagnostics::NetworkError(
            "msg.b400ce29ca654bcf",
        ))?;
    if !output.status.success() {
        bail!(SocketCommandFailure {
            windows: true,
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned()
        });
    }
    serde_json::from_slice(&output.stdout).context(crate::network_diagnostics::NetworkError(
        "msg.56cee687dca19d81",
    ))
}

#[cfg(target_os = "linux")]
fn read_sockets() -> Result<Vec<Row>> {
    let mut cmd = Command::new("ss");
    cmd.args(["-H", "-n", "-t", "-u", "-a", "-p"])
        .env("LC_ALL", "C");
    let output = run_command_with_timeout(&mut cmd, std::time::Duration::from_secs(15), false)
        .context(crate::network_diagnostics::NetworkError(
            "msg.33397d5b8e5e65b5",
        ))?;
    if !output.status.success() {
        bail!(SocketCommandFailure {
            windows: false,
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned()
        });
    }
    let data = String::from_utf8_lossy(&output.stdout);
    Ok(data
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let protocol = fields.next()?.to_ascii_uppercase();
            let state = fields.next()?.to_owned();
            let _receive_queue = fields.next()?;
            let _send_queue = fields.next()?;
            let local = fields.next()?.to_owned();
            let remote = fields.next()?.to_owned();
            let pid = line.split_once(",pid=").and_then(|(_, rest)| {
                rest.split(|character: char| !character.is_ascii_digit())
                    .next()?
                    .parse()
                    .ok()
            });
            Some(Row {
                protocol,
                local,
                remote,
                state,
                pid,
            })
        })
        .collect())
}

#[cfg(not(any(windows, target_os = "linux")))]
fn read_sockets() -> Result<Vec<Row>> {
    bail!(crate::network_diagnostics::NetworkError(
        "msg.22477f4d6640d989"
    ))
}




