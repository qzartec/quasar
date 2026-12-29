use crate::network_diagnostics::{Host, Subnet};
use eframe::egui;
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    io::Write,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

const MAX_TILE_BYTES: usize = 1024 * 1024;
const MAX_TILE_DIMENSION: u32 = 512;
const TOPOLOGY_NAME_FONT_SIZE: f32 = 12.0;
const TOPOLOGY_IP_FONT_SIZE: f32 = 12.0;
const TOPOLOGY_CLUSTER_ZOOM_THRESHOLD: f32 = 0.75;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TopologyAction {
    StopScan,
    ExportXlsx,
    ScanHost(String),
    PingHost(String),
    TraceHost(String),
}

#[derive(Clone, Debug)]
struct Node3D {
    key: String,
    label: String,
    is_subnet: bool,
    ip: Option<String>,
    subnet: String,
    ports_count: usize,
    port_severity: u8,
    x: f32,
    y: f32,
    z: f32,
    pinned: bool,
}

#[derive(Clone, Debug)]
struct ProjectedNode {
    key: String,
    label: String,
    is_subnet: bool,
    ip: Option<String>,
    subnet: String,
    ports_count: usize,
    port_severity: u8,
    screen: egui::Pos2,
    radius: f32,
    depth: f32,
    scale: f32,
}

#[derive(Clone, Debug)]
struct NodeCluster {
    center: egui::Pos2,
    radius: f32,
    count: usize,
    max_severity: u8,
    subnet: String,
    member_ips: Vec<String>,
}

fn cluster_projected_nodes(
    projected: &[ProjectedNode],
    selected_ip: Option<&str>,
    zoom: f32,
) -> (Vec<ProjectedNode>, Vec<NodeCluster>) {
    if zoom >= TOPOLOGY_CLUSTER_ZOOM_THRESHOLD {
        return (projected.to_vec(), Vec::new());
    }
    let cell = ((0.82 - zoom) * 150.0).clamp(36.0, 96.0);
    let mut unclustered = Vec::with_capacity(projected.len());
    let mut buckets: BTreeMap<(String, i32, i32), Vec<ProjectedNode>> = BTreeMap::new();
    for node in projected {
        let is_selected = node
            .ip
            .as_deref()
            .is_some_and(|ip| selected_ip == Some(ip));
        if node.is_subnet || is_selected {
            unclustered.push(node.clone());
            continue;
        }
        let gx = (node.screen.x / cell).floor() as i32;
        let gy = (node.screen.y / cell).floor() as i32;
        buckets
            .entry((node.subnet.clone(), gx, gy))
            .or_default()
            .push(node.clone());
    }
    let mut clusters = Vec::new();
    for ((subnet, _, _), members) in buckets {
        if members.len() < 2 {
            unclustered.extend(members);
            continue;
        }
        let count = members.len();
        let sum = members
            .iter()
            .fold(egui::Vec2::ZERO, |acc, m| acc + m.screen.to_vec2());
        let center = (sum / count as f32).to_pos2();
        let max_severity = members.iter().map(|m| m.port_severity).max().unwrap_or(0);
        let member_ips = members.iter().filter_map(|m| m.ip.clone()).collect();
        let radius = (13.0 + (count as f32).sqrt() * 2.5).clamp(15.0, 26.0);
        clusters.push(NodeCluster {
            center,
            radius,
            count,
            max_severity,
            subnet,
            member_ips,
        });
    }
    unclustered.sort_by(|a, b| b.depth.total_cmp(&a.depth));
    (unclustered, clusters)
}

fn place_selected_label_rect(
    anchor: egui::Pos2,
    radius: f32,
    size: egui::Vec2,
    bounds: egui::Rect,
    card_rect: Option<egui::Rect>,
) -> egui::Rect {
    let mut avail = bounds;
    if let Some(card) = card_rect {
        if card.left() - bounds.left() >= size.x + 8.0 {
            avail.max.x = (card.left() - 6.0).max(avail.min.x);
        }
    }
    let desired_x = anchor.x - size.x * 0.5;
    let max_x = (avail.right() - size.x).max(avail.left());
    let x = desired_x.clamp(avail.left(), max_x);

    let below_y = anchor.y + radius + 5.0;
    let above_y = anchor.y - radius - 5.0 - size.y;
    let desired_y = if below_y + size.y <= avail.bottom() {
        below_y
    } else if above_y >= avail.top() {
        above_y
    } else {
        below_y
    };
    let max_y = (avail.bottom() - size.y).max(avail.top());
    let y = desired_y.clamp(avail.top(), max_y);
    egui::Rect::from_min_size(egui::pos2(x, y), size)
}

fn place_secondary_label_rect(
    anchor: egui::Pos2,
    radius: f32,
    size: egui::Vec2,
    bounds: egui::Rect,
    card_rect: Option<egui::Rect>,
    occupied: &[egui::Rect],
) -> Option<egui::Rect> {
    let candidate = egui::Rect::from_min_size(
        egui::pos2(anchor.x - size.x * 0.5, anchor.y + radius + 4.0),
        size,
    );
    if !bounds.contains_rect(candidate) {
        return None;
    }
    if card_rect.is_some_and(|card| card.expand(2.0).intersects(candidate)) {
        return None;
    }
    if occupied
        .iter()
        .any(|used| used.intersects(candidate.expand(2.0)))
    {
        return None;
    }
    Some(candidate)
}

fn host_port_severity(host: &Host) -> u8 {
    if host.ports.is_empty() {
        return 0;
    }
    const CRITICAL_PORTS: &[u16] = &[
        21, 23, 135, 139, 445, 1433, 1521, 2375, 3306, 3389, 5432, 5900, 6379, 9200, 11211, 27017,
    ];
    if host.ports.len() >= 6 || host.ports.iter().any(|p| CRITICAL_PORTS.contains(&p.port)) {
        2
    } else {
        1
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TopologySortColumn {
    #[default]
    Ip,
    Mac,
    Name,
    Interface,
    Latency,
    Ports,
    System,
}

pub(crate) struct NativeTopologyView {
    table_mode: bool,
    motion: bool,
    rotation: f32,
    tilt: f32,
    zoom: f32,
    search: String,
    sort_column: TopologySortColumn,
    sort_descending: bool,
    selected_ip: Option<String>,
    dragged_node: Option<String>,
    nodes: BTreeMap<String, Node3D>,
    last_signature: u64,
}

impl Default for NativeTopologyView {
    fn default() -> Self {
        Self {
            table_mode: false,
            motion: true,
            rotation: 0.45,
            tilt: 0.35,
            zoom: 1.0,
            search: String::new(),
            sort_column: TopologySortColumn::Ip,
            sort_descending: false,
            selected_ip: None,
            dragged_node: None,
            nodes: BTreeMap::new(),
            last_signature: 0,
        }
    }
}

fn topology_signature(hosts: &[Host], subnets: &[Subnet]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    let mut mix = |bytes: &[u8]| {
        for &b in bytes {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x100000001b3);
        }
    };
    mix(&(hosts.len() as u64).to_le_bytes());
    for h in hosts {
        mix(h.ip.as_bytes());
        mix(b"|");
        mix(h.subnet.as_bytes());
        mix(b"|");
        mix(h.name.as_bytes());
        mix(&(h.ports.len() as u64).to_le_bytes());
        for p in &h.ports {
            mix(&p.port.to_le_bytes());
        }
    }
    mix(&(subnets.len() as u64).to_le_bytes());
    for s in subnets {
        mix(s.ip.to_string().as_bytes());
        mix(&[s.prefix]);
    }
    hash
}

fn project_3d(
    x: f32,
    y: f32,
    z: f32,
    rotation: f32,
    tilt: f32,
    zoom: f32,
    center: egui::Pos2,
) -> (egui::Pos2, f32, f32) {
    let (sr, cr) = rotation.sin_cos();
    let (st, ct) = tilt.sin_cos();
    let rx = x * cr - z * sr;
    let rz = x * sr + z * cr;
    let ry = y * ct - rz * st;
    let depth = y * st + rz * ct;
    let perspective = (520.0 / (520.0 + depth).max(80.0)).clamp(0.35, 2.8) * zoom;
    let screen = egui::pos2(center.x + rx * perspective, center.y + ry * perspective);
    (screen, depth, perspective)
}

impl NativeTopologyView {
    
    pub(crate) fn reset_camera(&mut self) {
        self.rotation = 0.45;
        self.tilt = 0.35;
        self.zoom = 1.0;
        for node in self.nodes.values_mut() {
            node.pinned = false;
        }
        self.last_signature = 0;
    }

    fn sync_nodes(&mut self, hosts: &[Host], subnets: &[Subnet]) {
        let sig = topology_signature(hosts, subnets);
        if sig == self.last_signature && !self.nodes.is_empty() {
            return;
        }
        self.last_signature = sig;

        let mut subnet_labels: Vec<String> = Vec::new();
        for h in hosts {
            if !h.subnet.is_empty() && !subnet_labels.contains(&h.subnet) {
                subnet_labels.push(h.subnet.clone());
            }
        }
        if subnet_labels.is_empty() && hosts.is_empty() {
            for s in subnets {
                let label = if s.interface.is_empty() {
                    format!("{}/{}", s.ip, s.prefix)
                } else {
                    format!("{}/{} · {}", s.ip, s.prefix, s.interface)
                };
                if !subnet_labels.contains(&label) {
                    subnet_labels.push(label);
                }
            }
        }
        if subnet_labels.is_empty() && !hosts.is_empty() {
            subnet_labels.push("LAN".to_owned());
        }

        let mut valid_keys = HashSet::new();
        let sub_count = subnet_labels.len().max(1);
        let sub_radius = if sub_count == 1 { 0.0 } else { 150.0 };

        let mut subnet_centers: HashMap<String, (f32, f32, f32)> = HashMap::new();
        for (i, label) in subnet_labels.iter().enumerate() {
            let key = format!("subnet:{label}");
            valid_keys.insert(key.clone());
            let angle = (i as f32 / sub_count as f32) * std::f32::consts::TAU;
            let (x, y, z) = (angle.cos() * sub_radius, 0.0, angle.sin() * sub_radius);
            let entry = self.nodes.entry(key.clone()).or_insert_with(|| Node3D {
                key,
                label: label.clone(),
                is_subnet: true,
                ip: None,
                subnet: label.clone(),
                ports_count: 0,
                port_severity: 0,
                x,
                y,
                z,
                pinned: false,
            });
            if !entry.pinned {
                entry.x = x;
                entry.y = y;
                entry.z = z;
            }
            subnet_centers.insert(label.clone(), (entry.x, entry.y, entry.z));
        }

        let mut by_subnet: BTreeMap<String, Vec<&Host>> = BTreeMap::new();
        for h in hosts {
            let sub = if h.subnet.is_empty() {
                subnet_labels
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "LAN".to_owned())
            } else {
                h.subnet.clone()
            };
            by_subnet.entry(sub).or_default().push(h);
        }

        for (sub, group) in by_subnet {
            let (cx, cy, cz) = subnet_centers.get(&sub).copied().unwrap_or((0.0, 0.0, 0.0));
            let count = group.len().max(1);
            for (idx, host) in group.into_iter().enumerate() {
                let key = format!("host:{}", host.ip);
                valid_keys.insert(key.clone());
                let ring = (idx / 14) as f32;
                let in_ring = (idx % 14) as f32;
                let ring_cap = count.min(14) as f32;
                let angle = (in_ring / ring_cap.max(1.0)) * std::f32::consts::TAU + ring * 0.4;
                let radius = 120.0 + ring * 70.0;
                let elev = ((idx as f32 * 1.618).sin()) * 65.0;
                let (x, y, z) = (
                    cx + angle.cos() * radius,
                    cy + elev,
                    cz + angle.sin() * radius,
                );
                let trimmed_name = host.name.trim();
                let label = if trimmed_name.is_empty() || trimmed_name == host.ip {
                    host.ip.clone()
                } else {
                    format!("{trimmed_name}\n{}", host.ip)
                };
                let severity = host_port_severity(host);
                let entry = self.nodes.entry(key.clone()).or_insert_with(|| Node3D {
                    key,
                    label: label.clone(),
                    is_subnet: false,
                    ip: Some(host.ip.clone()),
                    subnet: sub.clone(),
                    ports_count: host.ports.len(),
                    port_severity: severity,
                    x,
                    y,
                    z,
                    pinned: false,
                });
                entry.label = label;
                entry.subnet = sub.clone();
                entry.ports_count = host.ports.len();
                entry.port_severity = severity;
                if !entry.pinned {
                    entry.x = x;
                    entry.y = y;
                    entry.z = z;
                }
            }
        }

        self.nodes.retain(|k, _| valid_keys.contains(k));
        if let Some(sel) = &self.selected_ip {
            if !hosts.iter().any(|h| &h.ip == sel) {
                self.selected_ip = None;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn show(
        &mut self,
        ui: &mut egui::Ui,
        hosts: &[Host],
        subnets: &[Subnet],
        scanning: bool,
        status: &str,
        export_busy: bool,
        export_notice: Option<(&str, bool)>,
    ) -> Vec<TopologyAction> {
        self.sync_nodes(hosts, subnets);
        let mut actions = Vec::new();

        ui.horizontal_wrapped(|ui| {
            let mode_label = if self.table_mode {
                crate::i18n::text("msg.c204f557b9df5c11")
            } else {
                crate::i18n::text("msg.0276529624052791")
            };
            if ui.button(mode_label).clicked() {
                self.table_mode = !self.table_mode;
            }
            if !self.table_mode {
                if ui
                    .selectable_label(self.motion, crate::i18n::text("msg.d2367711ef9d7eb4"))
                    .clicked()
                {
                    self.motion = !self.motion;
                }
                if ui.button(crate::i18n::text("msg.de3eec674f5115d9")).clicked() {
                    self.reset_camera();
                }
            }
            if ui
                .add_enabled(
                    scanning,
                    egui::Button::new(crate::i18n::text("msg.a51d7a486a9846a5")),
                )
                .clicked()
            {
                actions.push(TopologyAction::StopScan);
            }
            let search_w = (ui.available_width() - 210.0).max(180.0);
            let search_resp = crate::ui_widgets::pasteable_singleline_with_id(
                ui,
                ui.make_persistent_id("topology-search"),
                egui::TextEdit::singleline(&mut self.search)
                    .desired_width(search_w)
                    .hint_text(crate::i18n::text("msg.f859a812a1fdd863")),
            );
            if !self.search.trim().is_empty() {
                let matches: Vec<&Host> = hosts
                    .iter()
                    .filter(|h| self.matches_search(h))
                    .collect();
                let pressed_enter =
                    search_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if matches.len() == 1 && (pressed_enter || self.selected_ip.is_none()) {
                    self.selected_ip = Some(matches[0].ip.clone());
                } else if pressed_enter && !matches.is_empty() {
                    let current_matches = self
                        .selected_ip
                        .as_deref()
                        .is_some_and(|sel| matches.iter().any(|h| h.ip == sel));
                    if !current_matches {
                        self.selected_ip = Some(matches[0].ip.clone());
                    }
                }
            }
            if ui
                .add_enabled(
                    !hosts.is_empty() && !export_busy,
                    egui::Button::new(crate::i18n::text("msg.cccb00cea4481153")),
                )
                .clicked()
            {
                actions.push(TopologyAction::ExportXlsx);
            }
        });

        if let Some((msg, is_error)) = export_notice {
            let color = if is_error {
                egui::Color32::from_rgb(247, 186, 117)
            } else {
                egui::Color32::from_rgb(107, 243, 176)
            };
            ui.colored_label(color, msg);
        }

        ui.separator();

        let footer_h = 26.0;
        let body_h = (ui.available_height() - footer_h).max(120.0);

        if self.table_mode {
            self.show_table(ui, hosts, body_h, &mut actions);
        } else {
            self.show_graph(ui, hosts, body_h, &mut actions);
        }

        ui.separator();
        ui.horizontal(|ui| {
            let counts = crate::tr_format!(
                "msg.0b2c6867d9fe8eb5",
                nodes = hosts.len(),
                subnets = subnets.len()
            );
            ui.small(counts);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let text = if !status.is_empty() {
                    status
                } else if scanning {
                    crate::i18n::text("msg.7afa4a009b67e23d")
                } else {
                    crate::i18n::text("msg.3028fa0907c0ffb8")
                };
                ui.small(text);
            });
        });

        actions
    }

    fn matches_search(&self, host: &Host) -> bool {
        let q = self.search.trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        host.ip.to_lowercase().contains(&q)
            || host.mac.to_lowercase().contains(&q)
            || host.name.to_lowercase().contains(&q)
            || host.interface.to_lowercase().contains(&q)
            || host.subnet.to_lowercase().contains(&q)
            || host.system.to_lowercase().contains(&q)
            || host
                .ports
                .iter()
                .any(|p| p.port.to_string().contains(&q) || p.service.to_lowercase().contains(&q))
    }

    fn toggle_sort(&mut self, column: TopologySortColumn) {
        if self.sort_column == column {
            self.sort_descending = !self.sort_descending;
        } else {
            self.sort_column = column;
            self.sort_descending = false;
        }
    }

    fn show_table(
        &mut self,
        ui: &mut egui::Ui,
        hosts: &[Host],
        height: f32,
        actions: &mut Vec<TopologyAction>,
    ) {
        let mut filtered: Vec<&Host> = hosts.iter().filter(|h| self.matches_search(h)).collect();
        if filtered.is_empty() {
            ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
                ui.centered_and_justified(|ui| {
                    ui.label(crate::i18n::text("msg.1f6a06fa65dde010"));
                });
            });
            return;
        }
        let sort_col = self.sort_column;
        let sort_desc = self.sort_descending;
        filtered.sort_by(|a, b| {
            let ord = match sort_col {
                TopologySortColumn::Ip => a
                    .ip
                    .parse::<std::net::IpAddr>()
                    .ok()
                    .cmp(&b.ip.parse::<std::net::IpAddr>().ok())
                    .then_with(|| a.ip.cmp(&b.ip)),
                TopologySortColumn::Mac => a.mac.cmp(&b.mac).then_with(|| a.ip.cmp(&b.ip)),
                TopologySortColumn::Name => a
                    .name
                    .to_lowercase()
                    .cmp(&b.name.to_lowercase())
                    .then_with(|| a.ip.cmp(&b.ip)),
                TopologySortColumn::Interface => a
                    .interface
                    .to_lowercase()
                    .cmp(&b.interface.to_lowercase())
                    .then_with(|| a.ip.cmp(&b.ip)),
                TopologySortColumn::Latency => {
                    a.latency_ms.cmp(&b.latency_ms).then_with(|| a.ip.cmp(&b.ip))
                }
                TopologySortColumn::Ports => a
                    .ports
                    .len()
                    .cmp(&b.ports.len())
                    .then_with(|| a.ip.cmp(&b.ip)),
                TopologySortColumn::System => a
                    .system
                    .to_lowercase()
                    .cmp(&b.system.to_lowercase())
                    .then_with(|| a.ip.cmp(&b.ip)),
            };
            if sort_desc {
                ord.reverse()
            } else {
                ord
            }
        });

        let mut clicked_sort = None;
        egui::ScrollArea::both()
            .id_salt("native-topology-table")
            .max_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Grid::new("native-topology-table-grid")
                    .striped(true)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        for (col, title) in [
                            (TopologySortColumn::Ip, crate::i18n::text("msg.da82e80563d75a61")),
                            (TopologySortColumn::Mac, "MAC"),
                            (TopologySortColumn::Name, crate::i18n::text("msg.1da7e9372e2f45a2")),
                            (
                                TopologySortColumn::Interface,
                                crate::i18n::text("msg.517c6d91fcdb0055"),
                            ),
                            (
                                TopologySortColumn::Latency,
                                crate::i18n::text("msg.38e0c13192b60a70"),
                            ),
                            (
                                TopologySortColumn::Ports,
                                crate::i18n::text("msg.773a69332e58c610"),
                            ),
                            (
                                TopologySortColumn::System,
                                crate::i18n::text("msg.33349ca745908b00"),
                            ),
                        ] {
                            let label = if sort_col == col {
                                format!("{title} {}", if sort_desc { "▼" } else { "▲" })
                            } else {
                                title.to_owned()
                            };
                            if ui
                                .add(
                                    egui::Button::new(egui::RichText::new(label).strong())
                                        .frame(false),
                                )
                                .clicked()
                            {
                                clicked_sort = Some(col);
                            }
                        }
                        ui.strong("");
                        ui.end_row();

                        for host in filtered {
                            let is_selected = self.selected_ip.as_deref() == Some(host.ip.as_str());
                            let ip_display = if is_selected {
                                format!("▸ {}", host.ip)
                            } else {
                                host.ip.clone()
                            };
                            if crate::ui_widgets::copyable_table_cell(ui, &host.ip, &ip_display)
                                .clicked()
                            {
                                self.selected_ip = Some(host.ip.clone());
                            }
                            crate::ui_widgets::copyable_table_cell(ui, &host.mac, &host.mac);
                            if crate::ui_widgets::copyable_table_cell(ui, &host.name, &host.name)
                                .clicked()
                            {
                                self.selected_ip = Some(host.ip.clone());
                            }
                            crate::ui_widgets::copyable_table_cell(
                                ui,
                                &host.interface,
                                &host.interface,
                            );
                            let latency = host
                                .latency_ms
                                .map(|ms| format!("{ms} ms"))
                                .unwrap_or_default();
                            crate::ui_widgets::copyable_table_cell(ui, &latency, &latency);
                            let formatted_ports: Vec<String> = host
                                .ports
                                .iter()
                                .map(|p| {
                                    if p.service.is_empty()
                                        || p.service.eq_ignore_ascii_case("unknown")
                                    {
                                        p.port.to_string()
                                    } else {
                                        format!("{}/{}", p.port, p.service)
                                    }
                                })
                                .collect();
                            let full_ports = formatted_ports.join(", ");
                            let display_ports = formatted_ports
                                .iter()
                                .take(8)
                                .cloned()
                                .collect::<Vec<_>>()
                                .join(", ");
                            crate::ui_widgets::copyable_table_cell(ui, &full_ports, &display_ports);
                            crate::ui_widgets::copyable_table_cell(ui, &host.system, &host.system);
                            ui.horizontal(|ui| {
                                if ui
                                    .small_button(crate::i18n::text("msg.a8462b5f920646e2"))
                                    .clicked()
                                {
                                    actions.push(TopologyAction::ScanHost(host.ip.clone()));
                                }
                                if ui
                                    .small_button(crate::i18n::text("msg.87cb1172f2cd5834"))
                                    .clicked()
                                {
                                    actions.push(TopologyAction::PingHost(host.ip.clone()));
                                }
                                if ui
                                    .small_button(crate::i18n::text("msg.2db4957c9423643a"))
                                    .clicked()
                                {
                                    actions.push(TopologyAction::TraceHost(host.ip.clone()));
                                }
                            });
                            ui.end_row();
                        }
                    });
            });
        if let Some(col) = clicked_sort {
            self.toggle_sort(col);
        }
    }

    fn show_graph(
        &mut self,
        ui: &mut egui::Ui,
        hosts: &[Host],
        height: f32,
        actions: &mut Vec<TopologyAction>,
    ) {
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), height),
            egui::Sense::click_and_drag(),
        );
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 6.0, egui::Color32::from_rgb(5, 12, 17));
        painter.rect_stroke(
            rect,
            6.0,
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(28, 64, 56)), egui::StrokeKind::Inside,);

        if hosts.is_empty() && self.nodes.is_empty() {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                crate::i18n::text("msg.1f6a06fa65dde010"),
                egui::TextStyle::Body.resolve(ui.style()),
                egui::Color32::from_rgb(126, 166, 152),
            );
            return;
        }

        if self.motion && self.dragged_node.is_none() && !response.dragged() {
            let dt = ui.input(|i| i.stable_dt).clamp(0.0, 0.05);
            self.rotation += dt * 0.18;
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        }

        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll.abs() > 0.1 {
                let factor = if scroll > 0.0 { 1.1 } else { 0.9 };
                self.zoom = (self.zoom * factor).clamp(0.3, 4.0);
            }
        }

        let center = rect.center();
        let query = self.search.trim().to_lowercase();
        let matching_subnets: HashSet<&str> = if query.is_empty() {
            HashSet::new()
        } else {
            hosts
                .iter()
                .filter(|h| self.matches_search(h))
                .map(|h| h.subnet.as_str())
                .collect()
        };

        let mut projected: Vec<ProjectedNode> = self
            .nodes
            .values()
            .filter(|n| {
                if query.is_empty() {
                    return true;
                }
                if n.is_subnet {
                    return matching_subnets.contains(n.subnet.as_str())
                        || n.label.to_lowercase().contains(&query);
                }
                n.ip.as_ref()
                    .and_then(|ip| hosts.iter().find(|h| &h.ip == ip))
                    .is_some_and(|h| self.matches_search(h))
            })
            .map(|n| {
                let (screen, depth, scale) =
                    project_3d(n.x, n.y, n.z, self.rotation, self.tilt, self.zoom, center);
                let base_r = if n.is_subnet {
                    15.0
                } else if n.ports_count > 0 {
                    10.5
                } else {
                    8.5
                };
                ProjectedNode {
                    key: n.key.clone(),
                    label: n.label.clone(),
                    is_subnet: n.is_subnet,
                    ip: n.ip.clone(),
                    subnet: n.subnet.clone(),
                    ports_count: n.ports_count,
                    port_severity: n.port_severity,
                    screen,
                    radius: (base_r * scale).clamp(5.0, 28.0),
                    depth,
                    scale,
                }
            })
            .collect();
        projected.sort_by(|a, b| b.depth.total_cmp(&a.depth));
        let (visible_nodes, clusters) =
            cluster_projected_nodes(&projected, self.selected_ip.as_deref(), self.zoom);

        let pos_map: HashMap<String, egui::Pos2> = visible_nodes
            .iter()
            .map(|p| (p.key.clone(), p.screen))
            .collect();

        let active_card_rect = if self.selected_ip.is_some() {
            let card_w = 260.0_f32
                .min((rect.width() * 0.44).max(160.0))
                .min((rect.width() - 16.0).max(0.0));
            let card_left = (rect.right() - card_w - 8.0).max(rect.left() + 8.0);
            let card_right = (rect.right() - 8.0).max(card_left);
            let card_top = rect.top() + 8.0;
            let card_bottom = (rect.bottom() - 8.0).max(card_top);
            Some(
                egui::Rect::from_min_max(
                    egui::pos2(card_left, card_top),
                    egui::pos2(card_right, card_bottom),
                )
                .intersect(rect),
            )
        } else {
            None
        };

        let drag_origin_inside_card = ui.input(|i| {
            i.pointer
                .press_origin()
                .or_else(|| i.pointer.interact_pos())
                .is_some_and(|pos| active_card_rect.is_some_and(|r| r.contains(pos)))
        });

        if response.drag_started() && !drag_origin_inside_card {
            if let Some(pos) = response.interact_pointer_pos() {
                self.dragged_node = visible_nodes
                    .iter()
                    .rev()
                    .find(|p| p.screen.distance(pos) <= p.radius + 4.0)
                    .map(|p| p.key.clone());
            }
        }
        if response.dragged() && !drag_origin_inside_card {
            let delta = response.drag_delta();
            if let Some(key) = &self.dragged_node {
                let scale = visible_nodes
                    .iter()
                    .find(|p| &p.key == key)
                    .map(|p| p.scale.max(0.2))
                    .unwrap_or(1.0);
                if let Some(node) = self.nodes.get_mut(key) {
                    let rx = delta.x / scale;
                    let ry = delta.y / scale;
                    let (sr, cr) = self.rotation.sin_cos();
                    let (st, ct) = self.tilt.sin_cos();
                    node.x += rx * cr + ry * st * sr;
                    node.z += -rx * sr + ry * st * cr;
                    node.y += ry * ct;
                    node.pinned = true;
                }
            } else {
                self.rotation += delta.x * 0.008;
                self.tilt = (self.tilt + delta.y * 0.006).clamp(-1.1, 1.1);
            }
        }
        if response.drag_stopped() {
            self.dragged_node = None;
        }
        if response.clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                let inside_card = active_card_rect.is_some_and(|r| r.contains(pos));
                if !inside_card {
                    if let Some(hit) = visible_nodes
                        .iter()
                        .rev()
                        .find(|p| p.screen.distance(pos) <= p.radius + 4.0)
                    {
                        self.selected_ip = hit.ip.clone();
                    } else if clusters
                        .iter()
                        .any(|c| c.center.distance(pos) <= c.radius + 4.0)
                    {
                        self.zoom = (self.zoom * 1.45).clamp(0.3, 4.0);
                    } else {
                        self.selected_ip = None;
                    }
                }
            }
        }

        let subnet_keys: Vec<String> = self
            .nodes
            .values()
            .filter(|n| n.is_subnet)
            .map(|n| n.key.clone())
            .collect();
        for i in 1..subnet_keys.len() {
            if let (Some(&a), Some(&b)) =
                (pos_map.get(&subnet_keys[0]), pos_map.get(&subnet_keys[i]))
            {
                painter.line_segment(
                    [a, b],
                    egui::Stroke::new(
                        1.5_f32,
                        egui::Color32::from_rgba_unmultiplied(245, 190, 90, 90),
                    ),
                );
            }
        }
        for node in &visible_nodes {
            if node.is_subnet {
                continue;
            }
            let sub_key = format!("subnet:{}", node.subnet);
            if let Some(&a) = pos_map.get(&sub_key) {
                painter.line_segment(
                    [a, node.screen],
                    egui::Stroke::new(
                        1.1_f32,
                        egui::Color32::from_rgba_unmultiplied(64, 180, 140, 110),
                    ),
                );
            }
        }
        for cluster in &clusters {
            let sub_key = format!("subnet:{}", cluster.subnet);
            if let Some(&a) = pos_map.get(&sub_key) {
                painter.line_segment(
                    [a, cluster.center],
                    egui::Stroke::new(
                        1.2_f32,
                        egui::Color32::from_rgba_unmultiplied(64, 180, 140, 120),
                    ),
                );
            }
        }

        let hovered_key = response.hover_pos().and_then(|pos| {
            visible_nodes
                .iter()
                .rev()
                .find(|p| p.screen.distance(pos) <= p.radius + 4.0)
                .map(|p| p.key.clone())
        });
        let hovered_cluster = response.hover_pos().and_then(|pos| {
            clusters
                .iter()
                .position(|c| c.center.distance(pos) <= c.radius + 4.0)
        });

        let font = egui::FontId::proportional(TOPOLOGY_NAME_FONT_SIZE);
        let ip_font = egui::FontId::monospace(TOPOLOGY_IP_FONT_SIZE);
        for p in &visible_nodes {
            if !rect.expand(40.0).contains(p.screen) {
                continue;
            }
            let selected = p
                .ip
                .as_ref()
                .is_some_and(|ip| self.selected_ip.as_deref() == Some(ip.as_str()));
            let hovered = hovered_key.as_deref() == Some(p.key.as_str());
            let fill = if p.is_subnet {
                egui::Color32::from_rgb(116, 107, 145)
            } else if p.port_severity >= 2 {
                egui::Color32::from_rgb(229, 57, 53)
            } else if p.port_severity == 1 || p.ports_count > 0 {
                egui::Color32::from_rgb(255, 152, 0)
            } else {
                egui::Color32::from_rgb(82, 217, 145)
            };
            painter.circle_filled(p.screen, p.radius, fill);
            if selected || hovered {
                painter.circle_stroke(
                    p.screen,
                    p.radius + 3.0,
                    egui::Stroke::new(
                        2.0_f32,
                        if selected {
                            egui::Color32::from_rgb(255, 152, 56)
                        } else {
                            egui::Color32::WHITE
                        },
                    ),
                );
            }
        }

        for (idx, cluster) in clusters.iter().enumerate() {
            if !rect.expand(40.0).contains(cluster.center) {
                continue;
            }
            let fill = if cluster.max_severity >= 2 {
                egui::Color32::from_rgb(176, 46, 46)
            } else if cluster.max_severity == 1 {
                egui::Color32::from_rgb(184, 112, 24)
            } else {
                egui::Color32::from_rgb(38, 118, 92)
            };
            let is_hov = hovered_cluster == Some(idx);
            painter.circle_filled(cluster.center, cluster.radius, fill);
            painter.circle_stroke(
                cluster.center,
                cluster.radius + 2.0,
                egui::Stroke::new(
                    if is_hov { 2.0_f32 } else { 1.4_f32 },
                    if is_hov {
                        egui::Color32::WHITE
                    } else {
                        egui::Color32::from_rgb(174, 228, 206)
                    },
                ),
            );
            painter.text(
                cluster.center,
                egui::Align2::CENTER_CENTER,
                format!("+{}", cluster.count),
                font.clone(),
                egui::Color32::WHITE,
            );
        }

        let label_bounds = rect.shrink(6.0);
        let mut occupied_labels: Vec<egui::Rect> = Vec::new();
        for cluster in &clusters {
            if rect.contains(cluster.center) {
                occupied_labels.push(
                    egui::Rect::from_center_size(
                        cluster.center,
                        egui::Vec2::splat(cluster.radius * 2.0 + 4.0),
                    ),
                );
            }
        }

        let layout_node_label = |label: &str, name_color: egui::Color32, ip_color: egui::Color32| {
            let mut lines = label.lines();
            let first = lines.next().unwrap_or(label).to_owned();
            let second = lines.next().map(str::to_owned);
            let g1 = painter.layout_no_wrap(first, font.clone(), name_color);
            let g2 = second.map(|s| painter.layout_no_wrap(s, ip_font.clone(), ip_color));
            let text_w = g1
                .size()
                .x
                .max(g2.as_ref().map_or(0.0, |g| g.size().x));
            let line_gap = if g2.is_some() { 2.0_f32 } else { 0.0_f32 };
            let text_h = g1.size().y + line_gap + g2.as_ref().map_or(0.0, |g| g.size().y);
            (g1, g2, egui::vec2(text_w, text_h), line_gap)
        };

        // 1. Reserve screen space for the selected node label first (always readable near center and edges).
        if let Some(selected_node) = visible_nodes.iter().find(|p| {
            p.ip.as_ref()
                .is_some_and(|ip| self.selected_ip.as_deref() == Some(ip.as_str()))
        }) {
            let (g1, g2, text_size, line_gap) = layout_node_label(
                &selected_node.label,
                egui::Color32::WHITE,
                egui::Color32::from_rgb(255, 214, 158),
            );
            let pad = egui::vec2(7.0, 4.0);
            let pill_size = text_size + pad * 2.0;
            let pill_rect = place_selected_label_rect(
                selected_node.screen,
                selected_node.radius,
                pill_size,
                label_bounds,
                active_card_rect,
            );
            if !pill_rect
                .expand(selected_node.radius + 10.0)
                .contains(selected_node.screen)
            {
                let anchor_clamped = egui::pos2(
                    selected_node
                        .screen
                        .x
                        .clamp(rect.left() + 2.0, rect.right() - 2.0),
                    selected_node
                        .screen
                        .y
                        .clamp(rect.top() + 2.0, rect.bottom() - 2.0),
                );
                painter.line_segment(
                    [anchor_clamped, pill_rect.center()],
                    egui::Stroke::new(
                        1.2_f32,
                        egui::Color32::from_rgba_unmultiplied(255, 152, 56, 170),
                    ),
                );
            }
            painter.rect(
                pill_rect,
                5.0,
                egui::Color32::from_rgba_unmultiplied(10, 26, 34, 242),
                egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(255, 152, 56)),
                egui::StrokeKind::Inside,
            );
            let y1 = pill_rect.top() + pad.y;
            let x1 = pill_rect.center().x - g1.size().x * 0.5;
            let g1_h = g1.size().y;
            painter.galley(egui::pos2(x1, y1), g1, egui::Color32::WHITE);
            if let Some(g2) = g2 {
                let x2 = pill_rect.center().x - g2.size().x * 0.5;
                painter.galley(
                    egui::pos2(x2, y1 + g1_h + line_gap),
                    g2,
                    egui::Color32::from_rgb(255, 214, 158),
                );
            }
            occupied_labels.push(pill_rect.expand(4.0));
        }

        // 2. Hovered cluster tooltip label if free.
        if let Some(c_idx) = hovered_cluster {
            if let Some(cluster) = clusters.get(c_idx) {
                let text = crate::tr_format!("msg.744727c7546120f6", count = cluster.count);
                let g = painter.layout_no_wrap(text, font.clone(), egui::Color32::WHITE);
                let pad = egui::vec2(6.0, 3.0);
                let pill_size = g.size() + pad * 2.0;
                if let Some(pill_rect) = place_secondary_label_rect(
                    cluster.center,
                    cluster.radius,
                    pill_size,
                    label_bounds,
                    active_card_rect,
                    &occupied_labels,
                ) {
                    painter.rect(
                        pill_rect,
                        4.0,
                        egui::Color32::from_rgba_unmultiplied(14, 30, 38, 236),
                        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(138, 206, 180)),
                        egui::StrokeKind::Inside,
                    );
                    painter.galley(pill_rect.min + pad, g, egui::Color32::WHITE);
                    occupied_labels.push(pill_rect.expand(3.0));
                }
            }
        }

        // 3. Secondary labels: hovered node, then subnets, then front-to-back hosts; hide any colliding label.
        let mut secondary_order: Vec<&ProjectedNode> = Vec::with_capacity(visible_nodes.len());
        if let Some(hov) = hovered_key.as_deref() {
            if let Some(n) = visible_nodes.iter().find(|p| {
                p.key == hov
                    && !p
                        .ip
                        .as_ref()
                        .is_some_and(|ip| self.selected_ip.as_deref() == Some(ip.as_str()))
            }) {
                secondary_order.push(n);
            }
        }
        for p in visible_nodes.iter().rev() {
            let selected = p
                .ip
                .as_ref()
                .is_some_and(|ip| self.selected_ip.as_deref() == Some(ip.as_str()));
            let hovered = hovered_key.as_deref() == Some(p.key.as_str());
            if selected || hovered || !p.is_subnet {
                continue;
            }
            secondary_order.push(p);
        }
        for p in visible_nodes.iter().rev() {
            let selected = p
                .ip
                .as_ref()
                .is_some_and(|ip| self.selected_ip.as_deref() == Some(ip.as_str()));
            let hovered = hovered_key.as_deref() == Some(p.key.as_str());
            if selected || hovered || p.is_subnet || p.scale <= 0.55 {
                continue;
            }
            secondary_order.push(p);
        }

        for p in secondary_order {
            if !rect.contains(p.screen) {
                continue;
            }
            let (g1, g2, text_size, line_gap) = layout_node_label(
                &p.label,
                egui::Color32::from_rgb(207, 233, 222),
                egui::Color32::from_rgb(141, 184, 165),
            );
            let Some(label_rect) = place_secondary_label_rect(
                p.screen,
                p.radius,
                text_size,
                label_bounds,
                active_card_rect,
                &occupied_labels,
            ) else {
                continue;
            };
            let x1 = label_rect.center().x - g1.size().x * 0.5;
            let y1 = label_rect.top();
            let g1_h = g1.size().y;
            painter.galley(
                egui::pos2(x1, y1),
                g1,
                egui::Color32::from_rgb(207, 233, 222),
            );
            if let Some(g2) = g2 {
                let x2 = label_rect.center().x - g2.size().x * 0.5;
                painter.galley(
                    egui::pos2(x2, y1 + g1_h + line_gap),
                    g2,
                    egui::Color32::from_rgb(141, 184, 165),
                );
            }
            occupied_labels.push(label_rect.expand(2.0));
        }

        if let Some(sel_ip) = self.selected_ip.clone() {
            if let Some(host) = hosts.iter().find(|h| h.ip == sel_ip) {
                let card_rect = active_card_rect.unwrap_or(rect);
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(card_rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                child.set_clip_rect(card_rect);
                egui::Frame::NONE
                    .fill(egui::Color32::from_rgba_unmultiplied(8, 24, 32, 238))
                    .stroke(egui::Stroke::new(1.2_f32, egui::Color32::from_rgb(41, 104, 78)))
                    .corner_radius(10.0)
                    .inner_margin(10)
                    .show(&mut child, |ui| {
                        ui.horizontal(|ui| {
                            ui.horizontal(|ui| {
                                crate::ui_widgets::copyable_monospace(ui, &host.ip);
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if crate::ui_widgets::sized_icon_button(
                                        ui,
                                        crate::ui_widgets::Icon::Close,
                                        crate::i18n::text("msg.a7a4033657e89fc9"),
                                        false,
                                        true,
                                        22.0,
                                        0.0,
                                    )
                                    .clicked()
                                    {
                                        self.selected_ip = None;
                                    }
                                },
                            );
                        });
                        ui.separator();
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                if !host.name.is_empty() {
                                    ui.label(format!(
                                        "{}: {}",
                                        crate::i18n::text("msg.1da7e9372e2f45a2"),
                                        host.name
                                    ));
                                }
                                if !host.mac.is_empty() {
                                    ui.horizontal(|ui| {
                                        ui.label("MAC:");
                                        crate::ui_widgets::copyable_monospace(ui, &host.mac);
                                    });
                                }
                                if !host.interface.is_empty() {
                                    ui.label(format!(
                                        "{}: {}",
                                        crate::i18n::text("msg.517c6d91fcdb0055"),
                                        host.interface
                                    ));
                                }
                                if let Some(ms) = host.latency_ms {
                                    ui.label(format!(
                                        "{}: {ms} ms",
                                        crate::i18n::text("msg.38e0c13192b60a70")
                                    ));
                                }
                                if !host.system.is_empty() {
                                    ui.label(format!(
                                        "{}: {}",
                                        crate::i18n::text("msg.33349ca745908b00"),
                                        host.system
                                    ));
                                }
                                if !host.ports.is_empty() {
                                    let ports = host
                                        .ports
                                        .iter()
                                        .map(|p| {
                                            if p.service.is_empty()
                                                || p.service.eq_ignore_ascii_case("unknown")
                                            {
                                                p.port.to_string()
                                            } else {
                                                format!("{} ({})", p.port, p.service)
                                            }
                                        })
                                        .collect::<Vec<_>>()
                                        .join(", ");
                                    ui.label(format!(
                                        "{}: {ports}",
                                        crate::i18n::text("msg.773a69332e58c610")
                                    ));
                                }
                                ui.add_space(6.0);
                                ui.horizontal_wrapped(|ui| {
                                    if ui
                                        .button(crate::i18n::text("msg.a8462b5f920646e2"))
                                        .clicked()
                                    {
                                        actions.push(TopologyAction::ScanHost(host.ip.clone()));
                                    }
                                    if ui
                                        .button(crate::i18n::text("msg.87cb1172f2cd5834"))
                                        .clicked()
                                    {
                                        actions.push(TopologyAction::PingHost(host.ip.clone()));
                                    }
                                    if ui
                                        .button(crate::i18n::text("msg.2db4957c9423643a"))
                                        .clicked()
                                    {
                                        actions.push(TopologyAction::TraceHost(host.ip.clone()));
                                    }
                                });
                            });
                    });
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MapHopPoint {
    pub ip: String,
    pub ttl: u8,
    pub rtt: Option<u32>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub city: String,
    pub country: String,
}

pub(crate) fn parse_map_points(raw: &str) -> Vec<MapHopPoint> {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Vec::new();
    };
    items
        .into_iter()
        .map(|v| MapHopPoint {
            ip: v["ip"].as_str().unwrap_or("").to_owned(),
            ttl: v["ttl"].as_u64().unwrap_or(0) as u8,
            rtt: v["rtt"].as_u64().map(|n| n as u32),
            lat: v["lat"].as_f64().filter(|x| x.is_finite()),
            lon: v["lon"].as_f64().filter(|x| x.is_finite()),
            city: v["city"].as_str().unwrap_or("").to_owned(),
            country: v["country"].as_str().unwrap_or("").to_owned(),
        })
        .collect()
}

pub(crate) fn lat_lon_to_world(lat: f64, lon: f64, zoom: f64) -> (f64, f64) {
    let clamped_lat = lat.clamp(-85.05112878, 85.05112878);
    let scale = 256.0 * 2.0_f64.powf(zoom);
    let x = (lon + 180.0) / 360.0 * scale;
    let lat_rad = clamped_lat.to_radians();
    let y = (1.0 - (lat_rad.tan() + 1.0 / lat_rad.cos()).ln() / std::f64::consts::PI) / 2.0 * scale;
    (x, y)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct TileKey {
    z: u8,
    x: i32,
    y: i32,
}

struct LoadedTile {
    key: TileKey,
    image: Option<egui::ColorImage>,
    error: Option<String>,
}

struct TileRequest {
    key: TileKey,
    repaint_ctx: egui::Context,
}

fn decode_validated_tile_png(raw: &[u8]) -> Option<egui::ColorImage> {
    if raw.is_empty() || raw.len() > MAX_TILE_BYTES {
        return None;
    }
    let reader = image::ImageReader::with_format(
        std::io::Cursor::new(raw),
        image::ImageFormat::Png,
    );
    let (w, h) = reader.into_dimensions().ok()?;
    if w == 0 || h == 0 || w > MAX_TILE_DIMENSION || h > MAX_TILE_DIMENSION {
        return None;
    }
    let img = image::load_from_memory_with_format(raw, image::ImageFormat::Png)
        .ok()?
        .to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()))
}

fn write_tile_atomic(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    std::fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(data)?;
    tmp.flush()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

pub(crate) struct NativeMapView {
    center_lat: f64,
    center_lon: f64,
    zoom: f64,
    raw_points: String,
    points: Vec<MapHopPoint>,
    centered_for_points: bool,
    textures: HashMap<TileKey, egui::TextureHandle>,
    lru: VecDeque<TileKey>,
    in_flight: HashSet<TileKey>,
    failed: HashMap<TileKey, (Instant, u8)>,
    tile_error: Option<String>,
    tx: Option<mpsc::Sender<LoadedTile>>,
    rx: Option<mpsc::Receiver<LoadedTile>>,
    work_tx: Option<mpsc::Sender<TileRequest>>,
    stop: Arc<AtomicBool>,
    cache_dir: Option<PathBuf>,
}

impl Default for NativeMapView {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        let cache_dir = crate::storage::path("cache/osm-tiles").ok();
        Self {
            center_lat: 25.0,
            center_lon: 15.0,
            zoom: 2.0,
            raw_points: String::new(),
            points: Vec::new(),
            centered_for_points: false,
            textures: HashMap::new(),
            lru: VecDeque::new(),
            in_flight: HashSet::new(),
            failed: HashMap::new(),
            tile_error: None,
            tx: Some(tx),
            rx: Some(rx),
            work_tx: None,
            stop: Arc::new(AtomicBool::new(false)),
            cache_dir,
        }
    }
}

impl Drop for NativeMapView {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.work_tx = None;
    }
}

impl NativeMapView {
    pub(crate) fn reset_view(&mut self) {
        self.centered_for_points = false;
        self.failed.clear();
        self.tile_error = None;
        self.fit_to_points();
    }

    fn fit_to_points(&mut self) {
        let located: Vec<(f64, f64)> = self
            .points
            .iter()
            .filter_map(|p| Some((p.lat?, p.lon?)))
            .collect();
        if located.is_empty() {
            self.center_lat = 25.0;
            self.center_lon = 15.0;
            self.zoom = 2.0;
            return;
        }
        let mut min_lat = 90.0_f64;
        let mut max_lat = -90.0_f64;
        for (lat, _) in &located {
            min_lat = min_lat.min(*lat);
            max_lat = max_lat.max(*lat);
        }
        let mut xs: Vec<f64> = located
            .iter()
            .map(|(_, lon)| lon.rem_euclid(360.0))
            .collect();
        xs.sort_by(|a, b| a.total_cmp(b));
        let mut gap = -1.0_f64;
        let mut start = xs[0];
        for i in 0..xs.len() {
            let next = if i + 1 < xs.len() {
                xs[i + 1]
            } else {
                xs[0] + 360.0
            };
            if next - xs[i] > gap {
                gap = next - xs[i];
                start = next.rem_euclid(360.0);
            }
        }
        let mut min_lon = f64::INFINITY;
        let mut max_lon = f64::NEG_INFINITY;
        for (_, lon) in &located {
            let mut u = lon.rem_euclid(360.0);
            if u < start {
                u += 360.0;
            }
            min_lon = min_lon.min(u);
            max_lon = max_lon.max(u);
        }
        let mut mid_lon = (min_lon + max_lon) * 0.5;
        mid_lon = mid_lon.rem_euclid(360.0);
        if mid_lon > 180.0 {
            mid_lon -= 360.0;
        }
        self.center_lat = (min_lat + max_lat) * 0.5;
        self.center_lon = mid_lon;
        let span = (max_lat - min_lat).abs().max((max_lon - min_lon).abs());
        self.zoom = if span < 0.2 {
            10.0
        } else if span < 2.0 {
            7.0
        } else if span < 10.0 {
            5.0
        } else if span < 35.0 {
            3.5
        } else {
            2.2
        };
        self.centered_for_points = true;
    }

    fn ensure_workers(&mut self) {
        if self.work_tx.is_some() {
            return;
        }
        let Some(tx) = self.tx.clone() else {
            return;
        };
        let (work_tx, work_rx) = mpsc::channel::<TileRequest>();
        let work_rx = Arc::new(Mutex::new(work_rx));
        self.work_tx = Some(work_tx);
        for idx in 0..2 {
            let rx = work_rx.clone();
            let tx = tx.clone();
            let stop = self.stop.clone();
            let cache_dir = self.cache_dir.clone();
            let _ = std::thread::Builder::new()
                .name(format!("osm-tile-worker-{idx}"))
                .spawn(move || {
                    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    else {
                        return;
                    };
                    loop {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        let req = {
                            let guard = rx.lock().unwrap_or_else(|e| e.into_inner());
                            guard.recv()
                        };
                        let Ok(TileRequest { key, repaint_ctx }) = req else {
                            break;
                        };
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        let cache_path = cache_dir.as_ref().map(|dir| {
                            dir.join(key.z.to_string())
                                .join(key.x.to_string())
                                .join(format!("{}.png", key.y))
                        });
                        let mut loaded_img: Option<egui::ColorImage> = None;
                        if let Some(path) = &cache_path {
                            if let Ok(raw) = std::fs::read(path) {
                                if let Some(img) = decode_validated_tile_png(&raw) {
                                    loaded_img = Some(img);
                                } else {
                                    let _ = std::fs::remove_file(path);
                                }
                            }
                        }
                        let mut err_msg: Option<String> = None;
                        if loaded_img.is_none() {
                            let url = format!(
                                "https://tile.openstreetmap.org/{}/{}/{}.png",
                                key.z, key.x, key.y
                            );
                            let client_res = crate::network_map::build_connection_http_client(
                                reqwest::Client::builder()
                                    .redirect(reqwest::redirect::Policy::none())
                                    .user_agent(format!(
                                        "QUASAR-Terminal/{}",
                                        env!("CARGO_PKG_VERSION")
                                    ))
                                    .connect_timeout(Duration::from_secs(6))
                                    .timeout(Duration::from_secs(10)),
                            );
                            match client_res {
                                Err(e) => {
                                    err_msg = Some(e.to_string());
                                }
                                Ok(client) => {
                                    let fetched = rt.block_on(async {
                                        let fetch_fut = async {
                                            let mut resp = client.get(url).send().await?;
                                            if !resp.status().is_success() {
                                                anyhow::bail!("HTTP {}", resp.status().as_u16());
                                            }
                                            if resp.content_length().unwrap_or(0)
                                                > MAX_TILE_BYTES as u64
                                            {
                                                anyhow::bail!("tile too large");
                                            }
                                            let mut data = Vec::new();
                                            while let Some(chunk) = resp.chunk().await? {
                                                if data.len().saturating_add(chunk.len())
                                                    > MAX_TILE_BYTES
                                                {
                                                    anyhow::bail!("tile too large");
                                                }
                                                data.extend_from_slice(&chunk);
                                            }
                                            Ok::<Vec<u8>, anyhow::Error>(data)
                                        };
                                        tokio::pin!(fetch_fut);
                                        loop {
                                            if stop.load(Ordering::Relaxed) {
                                                anyhow::bail!("stopped");
                                            }
                                            tokio::select! {
                                                r = &mut fetch_fut => return r,
                                                _ = tokio::time::sleep(Duration::from_millis(50)) => {}
                                            }
                                        }
                                    });
                                    match fetched {
                                        Ok(data) => {
                                            if let Some(img) = decode_validated_tile_png(&data) {
                                                if let Some(path) = &cache_path {
                                                    let _ = write_tile_atomic(path, &data);
                                                }
                                                loaded_img = Some(img);
                                            } else {
                                                err_msg = Some("invalid tile PNG".into());
                                            }
                                        }
                                        Err(e) => {
                                            err_msg = Some(e.to_string());
                                        }
                                    }
                                }
                            }
                        }
                        let _ = tx.send(LoadedTile {
                            key,
                            image: loaded_img,
                            error: err_msg,
                        });
                        repaint_ctx.request_repaint();
                    }
                    rt.shutdown_background();
                });
        }
    }

    fn poll_tiles(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.rx else {
            return;
        };
        while let Ok(tile) = rx.try_recv() {
            self.in_flight.remove(&tile.key);
            if let Some(image) = tile.image {
                let name = format!("osm-tile-{}-{}-{}", tile.key.z, tile.key.x, tile.key.y);
                let handle = ctx.load_texture(name, image, egui::TextureOptions::LINEAR);
                self.textures.insert(tile.key, handle);
                self.failed.remove(&tile.key);
                self.tile_error = None;
                self.lru.push_back(tile.key);
                while self.lru.len() > 128 {
                    if let Some(old) = self.lru.pop_front() {
                        self.textures.remove(&old);
                    }
                }
            } else {
                let attempts = self
                    .failed
                    .get(&tile.key)
                    .map(|(_, c)| c.saturating_add(1))
                    .unwrap_or(1);
                let backoff_secs = match attempts {
                    1 => 5,
                    2 => 15,
                    3 => 45,
                    _ => 120,
                };
                self.failed.insert(
                    tile.key,
                    (Instant::now() + Duration::from_secs(backoff_secs), attempts),
                );
                if let Some(err) = tile.error {
                    self.tile_error = Some(err);
                }
            }
        }
    }

    fn request_tile(&mut self, key: TileKey, ctx: &egui::Context) {
        if self.textures.contains_key(&key)
            || self.in_flight.contains(&key)
            || self.in_flight.len() >= 8
        {
            return;
        }
        if let Some((until, _)) = self.failed.get(&key) {
            if Instant::now() < *until {
                return;
            }
        }
        self.ensure_workers();
        let Some(work_tx) = &self.work_tx else {
            return;
        };
        self.in_flight.insert(key);
        let _ = work_tx.send(TileRequest {
            key,
            repaint_ctx: ctx.clone(),
        });
    }

    pub(crate) fn show(
        &mut self,
        ui: &mut egui::Ui,
        raw_points: &str,
        total_hops: usize,
        height: f32,
    ) {
        if raw_points != self.raw_points {
            self.raw_points = raw_points.to_owned();
            self.points = parse_map_points(raw_points);
            self.centered_for_points = false;
            self.fit_to_points();
        }
        self.poll_tiles(ui.ctx());

        let located_count = self
            .points
            .iter()
            .filter(|p| p.lat.is_some() && p.lon.is_some())
            .count();

        ui.horizontal(|ui| {
            if ui.small_button("−").clicked() {
                self.zoom = (self.zoom - 1.0).clamp(1.0, 17.0);
            }
            if ui.small_button("+").clicked() {
                self.zoom = (self.zoom + 1.0).clamp(1.0, 17.0);
            }
            if ui
                .small_button(crate::i18n::text("msg.de3eec674f5115d9"))
                .clicked()
            {
                self.reset_view();
            }
            if let Some(err) = self.tile_error.clone() {
                ui.colored_label(egui::Color32::from_rgb(247, 186, 117), err);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.small(crate::tr_format!(
                    "msg.4f872de7f488c196",
                    hops = total_hops,
                    points = located_count
                ));
            });
        });

        let footer_h = 20.0;
        let map_h = (height - 46.0 - footer_h).max(100.0);
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), map_h),
            egui::Sense::click_and_drag(),
        );
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 6.0, egui::Color32::from_rgb(8, 22, 30));

        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll.abs() > 0.1 {
                let step = if scroll > 0.0 { 0.5 } else { -0.5 };
                self.zoom = (self.zoom + step).clamp(1.0, 17.0);
            }
        }
        if response.dragged() {
            let delta = response.drag_delta();
            let scale = 256.0 * 2.0_f64.powf(self.zoom);
            let (cx, cy) = lat_lon_to_world(self.center_lat, self.center_lon, self.zoom);
            let nx = cx - f64::from(delta.x);
            let ny = (cy - f64::from(delta.y)).clamp(0.0, scale);
            self.center_lon = ((nx / scale) * 360.0 - 180.0).rem_euclid(360.0);
            if self.center_lon > 180.0 {
                self.center_lon -= 360.0;
            }
            let merc_y = std::f64::consts::PI * (1.0 - 2.0 * ny / scale);
            self.center_lat = merc_y.sinh().atan().to_degrees().clamp(-85.0, 85.0);
        }

        let tile_z = self.zoom.floor().clamp(1.0, 17.0) as u8;
        let tile_scale = 2.0_f64.powf(self.zoom - f64::from(tile_z));
        let tile_px = (256.0 * tile_scale) as f32;
        let max_tile = 1i32 << tile_z;
        let (center_wx, center_wy) = lat_lon_to_world(self.center_lat, self.center_lon, self.zoom);
        let center_screen = rect.center();

        let min_tx = ((center_wx - f64::from(rect.width()) * 0.5) / f64::from(tile_px)).floor() as i32;
        let max_tx = ((center_wx + f64::from(rect.width()) * 0.5) / f64::from(tile_px)).ceil() as i32;
        let min_ty = ((center_wy - f64::from(rect.height()) * 0.5) / f64::from(tile_px)).floor() as i32;
        let max_ty = ((center_wy + f64::from(rect.height()) * 0.5) / f64::from(tile_px)).ceil() as i32;

        let mut needed_tiles = Vec::new();
        for ty in min_ty.max(0)..=max_ty.min(max_tile - 1) {
            for tx in min_tx..=max_tx {
                let wrapped_x = tx.rem_euclid(max_tile);
                let key = TileKey {
                    z: tile_z,
                    x: wrapped_x,
                    y: ty,
                };
                let left = center_screen.x + (tx as f64 * f64::from(tile_px) - center_wx) as f32;
                let top = center_screen.y + (ty as f64 * f64::from(tile_px) - center_wy) as f32;
                let tile_rect = egui::Rect::from_min_size(
                    egui::pos2(left, top),
                    egui::vec2(tile_px, tile_px),
                );
                if let Some(tex) = self.textures.get(&key) {
                    painter.image(
                        tex.id(),
                        tile_rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        egui::Color32::from_rgb(205, 224, 218),
                    );
                } else {
                    painter.rect_stroke(
                        tile_rect,
                        0.0,
                        egui::Stroke::new(0.5_f32, egui::Color32::from_rgb(20, 48, 44)), egui::StrokeKind::Inside,);
                    needed_tiles.push(key);
                }
            }
        }
        for key in needed_tiles {
            self.request_tile(key, ui.ctx());
        }

        let mut prev: Option<(egui::Pos2, u8)> = None;
        let mut markers: Vec<(egui::Pos2, &MapHopPoint)> = Vec::new();
        for point in &self.points {
            let (Some(lat), Some(lon)) = (point.lat, point.lon) else {
                continue;
            };
            let (wx, wy) = lat_lon_to_world(lat, lon, self.zoom);
            let pos = egui::pos2(
                center_screen.x + (wx - center_wx) as f32,
                center_screen.y + (wy - center_wy) as f32,
            );
            if let Some((prev_pos, prev_ttl)) = prev {
                let trace_stroke = egui::Stroke::new(5.0_f32, egui::Color32::from_rgb(229, 57, 53));
                let contiguous = point.ttl == prev_ttl.saturating_add(1);
                if contiguous {
                    painter.line_segment([prev_pos, pos], trace_stroke);
                } else {
                    let segs = 12;
                    for i in (0..segs).step_by(2) {
                        let t0 = i as f32 / segs as f32;
                        let t1 = (i + 1) as f32 / segs as f32;
                        let a = prev_pos.lerp(pos, t0);
                        let b = prev_pos.lerp(pos, t1);
                        painter.line_segment([a, b], trace_stroke);
                    }
                }
            }
            prev = Some((pos, point.ttl));
            markers.push((pos, point));
        }

        let mut hovered_hop: Option<&MapHopPoint> = None;
        let hover_pos = response.hover_pos();
        let badge_font = egui::FontId::proportional(10.5);
        for (idx, (pos, point)) in markers.iter().enumerate() {
            if !rect.expand(24.0).contains(*pos) {
                continue;
            }
            let is_end = idx + 1 == markers.len();
            let fill = if idx == 0 {
                egui::Color32::from_rgb(76, 198, 255)
            } else if is_end {
                egui::Color32::from_rgb(255, 134, 62)
            } else {
                egui::Color32::from_rgb(107, 243, 176)
            };
            painter.circle_filled(*pos, 8.5, fill);
            painter.circle_stroke(
                *pos,
                8.5,
                egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(8, 20, 26)),
            );
            painter.text(
                *pos,
                egui::Align2::CENTER_CENTER,
                point.ttl.to_string(),
                badge_font.clone(),
                egui::Color32::from_rgb(8, 20, 26),
            );
            if hover_pos.is_some_and(|hp| hp.distance(*pos) <= 12.0) {
                hovered_hop = Some(point);
            }
        }
        if located_count == 0 {
            let key = if total_hops > 0 || !self.points.is_empty() {
                "msg.a0fd8b165a1385f6"
            } else {
                "msg.44160456d205712d"
            };
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                crate::i18n::text(key),
                egui::FontId::proportional(14.0),
                egui::Color32::from_rgb(138, 178, 158),
            );
        }

        if let (Some(hp), Some(point)) = (hover_pos, hovered_hop) {
            let loc = match (point.city.is_empty(), point.country.is_empty()) {
                (false, false) => format!("{}, {}", point.city, point.country),
                (false, true) => point.city.clone(),
                (true, false) => point.country.clone(),
                (true, true) => String::new(),
            };
            let rtt = point
                .rtt
                .map(|v| format!(" · {v} ms"))
                .unwrap_or_default();
            let text = if loc.is_empty() {
                format!("#{} {}{}", point.ttl, point.ip, rtt)
            } else {
                format!("#{} {}{}\n{}", point.ttl, point.ip, rtt, loc)
            };
            egui::Tooltip::always_open(
                ui.ctx().clone(),
                ui.layer_id(),
                egui::Id::unique("native-map-hop-tooltip"),
                egui::PopupAnchor::Position(hp + egui::vec2(14.0, 14.0)),
            )
            .show(|ui| {
                ui.label(text);
            });
        }

        painter.rect_stroke(
            rect,
            6.0,
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(28, 64, 56)), egui::StrokeKind::Inside,);

        ui.horizontal(|ui| {
            ui.small("© OpenStreetMap contributors");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.small(crate::i18n::text("msg.a69b4f1277535a6b"));
            });
        });
    }
}


