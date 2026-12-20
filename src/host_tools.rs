use eframe::egui;



pub const JOURNAL_MAX_LINES: usize = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceManagerKind {
    Systemd,
    OpenRc,
    Procd,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainerRuntime {
    Docker,
    Podman,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostToolTab {
    ListeningPorts,
    Services,
    Containers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostToolAction {
    
    
    RestartService,
    StopService,
    RestartContainer,
    StopContainer,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionConfirmationPolicy {
    
    pub requires_confirmation: bool,
    pub requires_prod_enhanced_confirmation: bool,
    pub target_name: String,
}

pub fn evaluate_action_policy(
    action: HostToolAction,
    target_name: &str,
    is_prod: bool,
) -> ActionConfirmationPolicy {
    let is_mutating = match action {
        
        HostToolAction::RestartService
        | HostToolAction::StopService
        | HostToolAction::RestartContainer
        | HostToolAction::StopContainer => true,
        
    };
    ActionConfirmationPolicy {
        
        requires_confirmation: is_mutating,
        requires_prod_enhanced_confirmation: is_mutating && is_prod,
        target_name: target_name.to_string(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceRow {
    pub name: String,
    pub active_state: String,
    pub sub_state: String,
    
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListeningPortRow {
    pub proto: String,
    pub state: String,
    pub local_addr: String,
    pub port: u16,
    pub process: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainerRow {
    pub id: String,
    pub name: String,
    pub image: String,
    pub status: String,
    pub runtime: ContainerRuntime,
}





#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostToolsTarget {
    pub tab_id: u64,
    pub label: String,
    pub host: Option<String>,
    pub environment: String,
    pub is_prod: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum TargetBindingState {
    #[default]
    UnboundFirstOpen,
    Bound(HostToolsTarget),
    TargetLost {
        last_label: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingHostMutation {
    pub tab_id: u64,
    pub action: HostToolAction,
    pub target: String,
    pub runtime: Option<ContainerRuntime>,
    pub is_prod_confirm: bool,
    pub confirm_text: String,
}

#[derive(Clone, Debug)]
pub struct HostToolsPanelState {
    pub is_open: bool,
    pub active_tab: HostToolTab,
    pub loaded_once: bool,
    pub target_binding: TargetBindingState,
    pub generation: u64,
    pub active_request_id: Option<u64>,
    pub pending_command: Option<String>,
    pub service_manager: ServiceManagerKind,
    pub ports: Vec<ListeningPortRow>,
    pub services: Vec<ServiceRow>,
    pub containers: Vec<ContainerRow>,
    pub log_title: Option<String>,
    pub log_output: String,
    pub error: String,
    pub pending_mutation: Option<PendingHostMutation>,
    
    
}

impl Default for HostToolsPanelState {
    fn default() -> Self {
        Self {
            is_open: false,
            active_tab: HostToolTab::ListeningPorts,
            loaded_once: false,
            target_binding: TargetBindingState::UnboundFirstOpen,
            generation: 1,
            active_request_id: None,
            pending_command: None,
            service_manager: ServiceManagerKind::Unknown,
            ports: Vec::new(),
            services: Vec::new(),
            containers: Vec::new(),
            log_title: None,
            log_output: String::new(),
            error: String::new(),
            pending_mutation: None,
            
            
        }
    }
}

impl HostToolsPanelState {
    pub fn bound_tab_id(&self) -> Option<u64> {
        match &self.target_binding {
            TargetBindingState::Bound(target) => Some(target.tab_id),
            TargetBindingState::UnboundFirstOpen | TargetBindingState::TargetLost { .. } => None,
        }
    }

    

    

    pub fn accepts_response(&self, tab_id: u64, generation: u64) -> bool {
        self.generation == generation && self.bound_tab_id() == Some(tab_id)
    }

    pub fn clear_cached_results(&mut self) {
        self.active_request_id = None;
        self.pending_command = None;
        self.ports.clear();
        self.services.clear();
        self.containers.clear();
        self.log_title = None;
        self.log_output.clear();
        self.error.clear();
        self.pending_mutation = None;
        
    }

    pub fn bind_target(
        &mut self,
        target: HostToolsTarget,
        service_manager: ServiceManagerKind,
    ) -> Option<String> {
        let same_target = self.bound_tab_id() == Some(target.tab_id);
        if same_target {
            self.target_binding = TargetBindingState::Bound(target);
            if self.is_open && !self.loaded_once {
                self.loaded_once = true;
                let cmd = command_for_tab(self.active_tab, service_manager);
                self.pending_command = Some(cmd.clone());
                return Some(cmd);
            }
            return None;
        }
        self.generation = self.generation.wrapping_add(1).max(1);
        self.clear_cached_results();
        self.service_manager = service_manager;
        self.loaded_once = false;
        self.target_binding = TargetBindingState::Bound(target);
        if self.is_open {
            self.loaded_once = true;
            let cmd = command_for_tab(self.active_tab, service_manager);
            self.pending_command = Some(cmd.clone());
            
            Some(cmd)
        } else {
            None
        }
    }

    pub fn open_for_target(
        &mut self,
        target: Option<HostToolsTarget>,
        service_manager: ServiceManagerKind,
    ) -> Option<String> {
        self.is_open = true;
        if let Some(target) = target {
            self.bind_target(target, service_manager)
        } else {
            self.generation = self.generation.wrapping_add(1).max(1);
            self.clear_cached_results();
            self.loaded_once = false;
            self.target_binding = TargetBindingState::UnboundFirstOpen;
            None
        }
    }

    pub fn on_target_closed(&mut self, closed_tab_id: u64) -> bool {
        let last_label = match &self.target_binding {
            TargetBindingState::Bound(target) if target.tab_id == closed_tab_id => {
                target.label.clone()
            }
            _ => return false,
        };
        self.generation = self.generation.wrapping_add(1).max(1);
        self.clear_cached_results();
        self.loaded_once = false;
        self.target_binding = TargetBindingState::TargetLost { last_label };
        true
    }

    

    pub fn close(&mut self) {
        self.is_open = false;
        self.loaded_once = false;
        self.generation = self.generation.wrapping_add(1).max(1);
        self.clear_cached_results();
        self.target_binding = TargetBindingState::UnboundFirstOpen;
    }

    pub fn show_target_picker(
        ui: &mut egui::Ui,
        binding: &TargetBindingState,
        available: &[HostToolsTarget],
    ) -> Option<HostToolsTarget> {
        let mut chosen = None;
        let current_label = match binding {
            TargetBindingState::Bound(target) => target.label.as_str(),
            TargetBindingState::UnboundFirstOpen | TargetBindingState::TargetLost { .. } => {
                crate::i18n::text("msg.d7faab8e0139abda")
            }
        };
        ui.horizontal(|ui| {
            crate::ui_widgets::field_label(ui, crate::i18n::text("msg.ab71afb97f2e9ea6"));
            egui::ComboBox::from_id_salt("host-tools-target-picker")
                .selected_text(current_label)
                .width(ui.available_width().max(140.0))
                .show_ui(ui, |ui| {
                    for candidate in available {
                        let is_selected = matches!(
                            binding,
                            TargetBindingState::Bound(bound) if bound.tab_id == candidate.tab_id
                        );
                        let item_label = match &candidate.host {
                            Some(host) if !host.is_empty() && !candidate.label.contains(host) => {
                                format!("{} ({host})", candidate.label)
                            }
                            _ => candidate.label.clone(),
                        };
                        if ui.selectable_label(is_selected, item_label).clicked() && !is_selected {
                            chosen = Some(candidate.clone());
                        }
                    }
                });
        });
        match binding {
            TargetBindingState::Bound(target) => {
                ui.horizontal_wrapped(|ui| {
                    if target.is_prod {
                        ui.colored_label(egui::Color32::LIGHT_RED, "[PROD]");
                    } else if !target.environment.is_empty() {
                        ui.colored_label(
                            egui::Color32::from_rgb(130, 195, 145),
                            format!("[{}]", target.environment),
                        );
                    }
                    if let Some(host) = target.host.as_deref().filter(|h| !h.is_empty()) {
                        ui.small(host);
                    }
                });
            }
            TargetBindingState::TargetLost { last_label } => {
                ui.colored_label(
                    egui::Color32::from_rgb(245, 166, 35),
                    crate::tr_format!("msg.51f123c1ab231abd", label = last_label),
                );
            }
            TargetBindingState::UnboundFirstOpen => {
                ui.small(crate::i18n::text("msg.aaa235de1306f3d5"));
            }
        }
        chosen
    }

    pub fn select_tab(
        &mut self,
        tab: HostToolTab,
        service_manager: ServiceManagerKind,
    ) -> Option<String> {
        if self.active_tab == tab && self.loaded_once {
            return None;
        }
        self.active_tab = tab;
        self.loaded_once = true;
        
        Some(command_for_tab(self.active_tab, service_manager))
    }

    pub fn refresh(&mut self, service_manager: ServiceManagerKind) -> String {
        self.loaded_once = true;
        
        command_for_tab(self.active_tab, service_manager)
    }

    

    
}

pub fn command_for_tab(tab: HostToolTab, service_manager: ServiceManagerKind) -> String {
    match tab {
        HostToolTab::ListeningPorts => "env LC_ALL=C ss -tulnp".to_string(),
        HostToolTab::Services => match service_manager {
            ServiceManagerKind::Systemd => {
                "env LC_ALL=C systemctl list-units --type=service --all --no-pager --no-legend"
                    .to_string()
            }
            ServiceManagerKind::OpenRc => "env LC_ALL=C rc-status -a".to_string(),
            ServiceManagerKind::Procd => {
                "env LC_ALL=C sh -c 'for s in /etc/init.d/*; do [ -x \"$s\" ] && echo \"$(basename \"$s\") $($s enabled 2>/dev/null && echo enabled || echo disabled) $($s running 2>/dev/null && echo running || echo stopped)\"; done'"
                    .to_string()
            }
            ServiceManagerKind::Unknown => "env LC_ALL=C true".to_string(),
        },
        HostToolTab::Containers => {
            "env LC_ALL=C docker ps -a --format '{{.ID}}\t{{.Names}}\t{{.Image}}\t{{.Status}}\t{{.State}}\t{{.Ports}}'"
                .to_string()
        }
    }
}

pub fn detect_service_manager_command() -> &'static str {
    "env LC_ALL=C sh -c 'if command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ]; then echo systemd; elif command -v rc-status >/dev/null 2>&1; then echo openrc; elif [ -x /sbin/procd ] || [ -f /etc/openwrt_release ]; then echo procd; else echo unknown; fi'"
}

pub fn mutation_command(
    action: HostToolAction,
    target: &str,
    service_manager: ServiceManagerKind,
    runtime: Option<ContainerRuntime>,
) -> Option<String> {
    let trimmed = target.trim();
    if !is_safe_identifier(trimmed) {
        return None;
    }
    match action {
        
        HostToolAction::RestartService | HostToolAction::StopService => {
            let verb = if action == HostToolAction::RestartService {
                "restart"
            } else {
                "stop"
            };
            match service_manager {
                ServiceManagerKind::Systemd => {
                    Some(format!("env LC_ALL=C systemctl {verb} '{trimmed}'"))
                }
                ServiceManagerKind::OpenRc => {
                    Some(format!("env LC_ALL=C rc-service '{trimmed}' {verb}"))
                }
                ServiceManagerKind::Procd => {
                    Some(format!("env LC_ALL=C /etc/init.d/'{trimmed}' {verb}"))
                }
                ServiceManagerKind::Unknown => None,
            }
        }
        HostToolAction::RestartContainer | HostToolAction::StopContainer => {
            let verb = if action == HostToolAction::RestartContainer {
                "restart"
            } else {
                "stop"
            };
            let bin = match runtime.unwrap_or(ContainerRuntime::Docker) {
                ContainerRuntime::Docker => "docker",
                ContainerRuntime::Podman => "podman",
            };
            Some(format!("env LC_ALL=C {bin} {verb} '{trimmed}'"))
        }
        
    }
}

pub fn detect_service_manager(probe_output: &str) -> ServiceManagerKind {
    let lower = probe_output.to_ascii_lowercase();
    if lower.contains("systemd") {
        ServiceManagerKind::Systemd
    } else if lower.contains("openrc") || lower.contains("rc-status") {
        ServiceManagerKind::OpenRc
    } else if lower.contains("procd") || lower.contains("openwrt") {
        ServiceManagerKind::Procd
    } else {
        ServiceManagerKind::Unknown
    }
}

pub fn is_safe_identifier(value: &str) -> bool {
    let trimmed = value.trim();
    !trimmed.is_empty()
        && !trimmed.starts_with('-')
        && trimmed.len() <= 128
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'@' | b':'))
}

pub fn journalctl_command(unit: &str) -> Option<String> {
    let trimmed = unit.trim();
    if !is_safe_identifier(trimmed) {
        return None;
    }
    Some(format!(
        "env LC_ALL=C journalctl -u '{trimmed}' -n {JOURNAL_MAX_LINES} --no-pager"
    ))
}

pub fn parse_services(kind: ServiceManagerKind, output: &str) -> Vec<ServiceRow> {
    match kind {
        ServiceManagerKind::Systemd => parse_systemd_services(output),
        ServiceManagerKind::OpenRc => parse_openrc_services(output),
        ServiceManagerKind::Procd => parse_procd_services(output),
        ServiceManagerKind::Unknown => Vec::new(),
    }
}

fn parse_systemd_services(output: &str) -> Vec<ServiceRow> {
    let mut rows = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim().trim_start_matches(['●', '*', '•']).trim();
        if trimmed.is_empty() || trimmed.starts_with("UNIT ") {
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() < 4 {
            continue;
        }
        rows.push(ServiceRow {
            name: parts[0].to_string(),
            active_state: parts[2].to_string(),
            sub_state: parts[3].to_string(),
            
        });
    }
    rows
}

fn parse_openrc_services(output: &str) -> Vec<ServiceRow> {
    let mut rows = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("Runlevel:") {
            continue;
        }
        let Some((left, right)) = trimmed.split_once('[') else {
            continue;
        };
        let name = left.trim();
        let state = right.trim().trim_end_matches(']').trim();
        if name.is_empty() || state.is_empty() {
            continue;
        }
        let active_state = if state.eq_ignore_ascii_case("started") {
            "active"
        } else {
            "inactive"
        };
        rows.push(ServiceRow {
            name: name.to_string(),
            active_state: active_state.to_string(),
            sub_state: state.to_string(),
            
        });
    }
    rows
}

fn parse_procd_services(output: &str) -> Vec<ServiceRow> {
    let mut rows = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() < 3 {
            continue;
        }
        let active_state = if parts[2].eq_ignore_ascii_case("running") {
            "active"
        } else {
            "inactive"
        };
        rows.push(ServiceRow {
            name: parts[0].to_string(),
            active_state: active_state.to_string(),
            sub_state: parts[2].to_string(),
            
        });
    }
    rows
}

pub fn parse_ss_listening_ports(output: &str) -> Vec<ListeningPortRow> {
    let mut rows = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("Netid") {
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() < 5 {
            continue;
        }
        let proto = parts[0].to_string();
        let state = parts[1].to_string();
        let local_endpoint = parts[4];
        let Some((addr, port_str)) = split_host_port(local_endpoint) else {
            continue;
        };
        let Ok(port) = port_str.parse::<u16>() else {
            continue;
        };
        let process = if parts.len() > 6 {
            parts[6..].join(" ")
        } else {
            String::new()
        };
        rows.push(ListeningPortRow {
            proto,
            state,
            local_addr: addr.to_string(),
            port,
            process,
        });
    }
    rows
}

fn split_host_port(endpoint: &str) -> Option<(&str, &str)> {
    let idx = endpoint.rfind(':')?;
    let host = &endpoint[..idx];
    let port = &endpoint[idx + 1..];
    Some((host, port))
}

pub fn parse_containers(runtime: ContainerRuntime, output: &str) -> Vec<ContainerRow> {
    let mut rows = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("CONTAINER ID") {
            continue;
        }
        let cols: Vec<&str> = if trimmed.contains('\t') {
            trimmed.split('\t').collect()
        } else if trimmed.contains('|') {
            trimmed.split('|').collect()
        } else {
            continue;
        };
        if cols.len() < 5 {
            continue;
        }
        rows.push(ContainerRow {
            id: cols[0].trim().to_string(),
            name: cols[1].trim().to_string(),
            image: cols[2].trim().to_string(),
            status: cols[3].trim().to_string(),
            runtime,
        });
    }
    rows
}


