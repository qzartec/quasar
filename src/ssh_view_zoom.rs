use crate::{session::Session, storage};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::mpsc, thread};

const FILE: &str = "ssh-view-zoom.json";
const EDITOR_FILE: &str = "editor-view-zoom.json";
const FILE_PANEL_FILE: &str = "file-panel-zoom.json";

static EDITOR_ZOOMS: std::sync::OnceLock<std::sync::Mutex<BTreeMap<String, f32>>> =
    std::sync::OnceLock::new();
static FILE_PANEL_ZOOMS: std::sync::OnceLock<std::sync::Mutex<BTreeMap<String, f32>>> =
    std::sync::OnceLock::new();
static MAP_WRITER: std::sync::OnceLock<mpsc::Sender<MapWrite>> = std::sync::OnceLock::new();

enum MapWrite {
    Update {
        file: &'static str,
        key: String,
        size: f32,
    },
    
}

fn map_writer() -> &'static mpsc::Sender<MapWrite> {
    MAP_WRITER.get_or_init(|| {
        let (sender, receiver) = mpsc::channel::<MapWrite>();
        let _ = thread::Builder::new()
            .name("ssh-view-zoom-writer".into())
            .spawn(move || {
                while let Ok(first) = receiver.recv() {
                    let mut pending: BTreeMap<&'static str, BTreeMap<String, f32>> =
                        BTreeMap::new();
                    
                    let mut ingest = |msg: MapWrite| match msg {
                        MapWrite::Update { file, key, size } => {
                            pending.entry(file).or_default().insert(key, size);
                        }
                        
                    };
                    ingest(first);
                    // Brief debounce window to coalesce rapid Ctrl+Wheel bursts.
                    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(30);
                    loop {
                        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                        if remaining.is_zero() {
                            break;
                        }
                        match receiver.recv_timeout(remaining) {
                            Ok(msg) => {
                                
                                ingest(msg);
                                
                            }
                            Err(_) => break,
                        }
                    }
                    for msg in receiver.try_iter() {
                        ingest(msg);
                    }
                    for (file, updates) in pending {
                        for _ in 0..3 {
                            let (mut snapshot, result) =
                                storage::JsonSnapshot::load::<BTreeMap<String, f32>>(file);
                            let Ok(mut map) = result else { break };
                            for (key, size) in &updates {
                                map.insert(key.clone(), *size);
                            }
                            if snapshot.save(file, &map).is_ok() {
                                break;
                            }
                            thread::sleep(std::time::Duration::from_millis(20));
                        }
                    }
                    
                }
            });
        sender
    })
}

fn file_panel_zoom_map() -> &'static std::sync::Mutex<BTreeMap<String, f32>> {
    FILE_PANEL_ZOOMS.get_or_init(|| {
        std::sync::Mutex::new(storage::load(FILE_PANEL_FILE).unwrap_or_default())
    })
}

pub(crate) fn file_panel_zoom(key: &str) -> Option<f32> {
    let map = file_panel_zoom_map().lock().ok()?;
    map.get(key)
        .copied()
        .filter(|s| s.is_finite())
        .map(|s| s.clamp(8.0, 40.0))
}

pub(crate) fn record_file_panel_zoom(key: &str, size: f32) {
    if !size.is_finite() {
        return;
    }
    let size = size.clamp(8.0, 40.0);
    if let Ok(mut map) = file_panel_zoom_map().lock() {
        if map.get(key).copied() == Some(size) {
            return;
        }
        map.insert(key.to_string(), size);
        drop(map);
        
        #[cfg(not(test))]
        let _ = map_writer().send(MapWrite::Update {
            file: FILE_PANEL_FILE,
            key: key.to_string(),
            size,
        });
    }
}





pub(crate) fn apply_panel_zoom(ui: &mut eframe::egui::Ui, size: f32) {
    if !size.is_finite() {
        return;
    }
    let size = size.clamp(8.0, 40.0);
    let base_body = ui
        .style()
        .text_styles
        .get(&eframe::egui::TextStyle::Body)
        .map(|f| f.size)
        .unwrap_or(14.0)
        .max(1.0);
    let ratio = size / base_body;
    let styles = &mut ui.style_mut().text_styles;
    for style_key in [
        eframe::egui::TextStyle::Body,
        eframe::egui::TextStyle::Small,
        eframe::egui::TextStyle::Button,
        eframe::egui::TextStyle::Monospace,
    ] {
        if let Some(font) = styles.get_mut(&style_key) {
            font.size = (font.size * ratio).clamp(7.0, 42.0);
        }
    }
}

fn editor_zoom_map() -> &'static std::sync::Mutex<BTreeMap<String, f32>> {
    EDITOR_ZOOMS.get_or_init(|| {
        std::sync::Mutex::new(storage::load(EDITOR_FILE).unwrap_or_default())
    })
}

pub(crate) fn editor_zoom_or_average(key: &str) -> Option<f32> {
    let map = editor_zoom_map().lock().ok()?;
    if let Some(size) = map.get(key).copied().filter(|s| s.is_finite()) {
        return Some(size.clamp(8.0, 40.0));
    }
    let mut sum = 0.0_f64;
    let mut count = 0usize;
    for size in map.values().copied().filter(|s| s.is_finite()) {
        sum += f64::from(size.clamp(8.0, 40.0));
        count += 1;
    }
    if count == 0 {
        None
    } else {
        Some(((sum / count as f64) as f32).clamp(8.0, 40.0))
    }
}

pub(crate) fn record_editor_zoom(key: &str, size: f32) {
    if !size.is_finite() {
        return;
    }
    let size = size.clamp(8.0, 40.0);
    if let Ok(mut map) = editor_zoom_map().lock() {
        if map.get(key).copied() == Some(size) {
            return;
        }
        map.insert(key.to_string(), size);
        drop(map);
        let _ = map_writer().send(MapWrite::Update {
            file: EDITOR_FILE,
            key: key.to_string(),
            size,
        });
    }
}

#[derive(Clone, Copy)]
pub(crate) enum View {
    Terminal,
    Explorer,
    Ai,
    ExplorerWidth,
}

#[derive(Default, Serialize, Deserialize)]
struct Sizes {
    terminal: Option<f32>,
    explorer: Option<f32>,
    #[serde(default)]
    ai: Option<f32>,
    #[serde(default)]
    explorer_width: Option<f32>,
}

impl Sizes {
    fn view(&mut self, view: View) -> &mut Option<f32> {
        match view {
            View::Terminal => &mut self.terminal,
            View::Explorer => &mut self.explorer,
            View::Ai => &mut self.ai,
            View::ExplorerWidth => &mut self.explorer_width,
        }
    }
}

type Profiles = BTreeMap<String, Sizes>;
type Update = (String, View, f32);

#[derive(Default)]
pub(crate) struct Store {
    profiles: Profiles,
    writer: Option<(mpsc::Sender<Update>, thread::JoinHandle<()>)>,
}

impl Store {
    pub(crate) fn load() -> Self {
        Self {
            profiles: storage::load(FILE).unwrap_or_default(),
            writer: None,
        }
    }

    pub(crate) fn get(&self, profile: &Session, view: View) -> Option<f32> {
        let sizes = self.profiles.get(&profile_key(profile))?;
        let raw = match view {
            View::Terminal => sizes.terminal,
            View::Explorer => sizes.explorer,
            View::Ai => sizes.ai,
            View::ExplorerWidth => sizes.explorer_width,
        }?;
        if !raw.is_finite() {
            return None;
        }
        Some(match view {
            View::ExplorerWidth => raw.clamp(128.0, 2400.0),
            _ => raw.clamp(8.0, 40.0),
        })
    }

    pub(crate) fn get_explorer_width(&self, profile: &Session) -> Option<f32> {
        self.get(profile, View::ExplorerWidth)
    }

    pub(crate) fn set_explorer_width(&mut self, profile: &Session, width: f32) {
        self.set(profile, View::ExplorerWidth, width);
    }

    pub(crate) fn average(&self, view: View) -> Option<f32> {
        let mut sum = 0.0_f64;
        let mut count = 0usize;
        for sizes in self.profiles.values() {
            let value = match view {
                View::Terminal => sizes.terminal,
                View::Explorer => sizes.explorer,
                View::Ai => sizes.ai,
                View::ExplorerWidth => sizes.explorer_width,
            };
            if let Some(size) = value.filter(|size| size.is_finite()) {
                let clamped = match view {
                    View::ExplorerWidth => size.clamp(128.0, 2400.0),
                    _ => size.clamp(8.0, 40.0),
                };
                sum += f64::from(clamped);
                count += 1;
            }
        }
        if count == 0 {
            None
        } else {
            let avg = (sum / count as f64) as f32;
            Some(match view {
                View::ExplorerWidth => avg.clamp(128.0, 2400.0),
                _ => avg.clamp(8.0, 40.0),
            })
        }
    }

    pub(crate) fn get_or_average(&self, profile: &Session, view: View) -> Option<f32> {
        self.get(profile, view).or_else(|| self.average(view))
    }

    pub(crate) fn set(&mut self, profile: &Session, view: View, size: f32) {
        if !size.is_finite() {
            return;
        }
        let key = profile_key(profile);
        let value = self.profiles.entry(key.clone()).or_default().view(view);
        let size = match view {
            View::ExplorerWidth => size.clamp(128.0, 2400.0),
            _ => size.clamp(8.0, 40.0),
        };
        if value.is_some_and(|prev| (prev - size).abs() < 0.25) {
            return;
        }
        *value = Some(size);
        let (sender, _) = self.writer.get_or_insert_with(|| {
            let (sender, receiver) = mpsc::channel::<Update>();
            let worker = thread::spawn(move || {
                while let Ok(update) = receiver.recv() {
                    let updates: Vec<_> =
                        std::iter::once(update).chain(receiver.try_iter()).collect();
                    for _ in 0..3 {
                        let (mut snapshot, result) = storage::JsonSnapshot::load::<Profiles>(FILE);
                        let Ok(mut profiles) = result else { break };
                        for (key, view, size) in &updates {
                            *profiles.entry(key.clone()).or_default().view(*view) = Some(*size);
                        }
                        if snapshot.save(FILE, &profiles).is_ok() {
                            break;
                        }
                        thread::sleep(std::time::Duration::from_millis(20));
                    }
                }
            });
            (sender, worker)
        });
        let _ = sender.send((key, view, size));
    }

    pub(crate) fn reload_external(&mut self) -> bool {
        let Ok(profiles) = storage::load::<Profiles>(FILE) else {
            return false;
        };
        self.profiles = profiles;
        true
    }

    pub(crate) fn flush(&mut self) {
        if let Some((sender, worker)) = self.writer.take() {
            drop(sender);
            let _ = worker.join();
        }
    }
}

pub(crate) fn profile_key(profile: &Session) -> String {
    let endpoint = crate::ssh_recent::endpoint(profile);
    let identity = serde_json::to_vec(&(&profile.group, &profile.name, &profile.key, endpoint))
        .expect("serializable SSH profile identity");
    format!("{:x}", Sha256::digest(identity))
}








