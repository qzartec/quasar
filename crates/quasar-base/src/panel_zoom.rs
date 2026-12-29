use crate::storage;
use std::{collections::BTreeMap, sync::mpsc, thread};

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
    #[cfg(any(test, feature = "test-support"))]
    Flush(mpsc::Sender<()>),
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
                    #[cfg(any(test, feature = "test-support"))]
                    let mut flushers: Vec<mpsc::Sender<()>> = Vec::new();
                    let mut ingest = |msg: MapWrite| match msg {
                        MapWrite::Update { file, key, size } => {
                            pending.entry(file).or_default().insert(key, size);
                        }
                        #[cfg(any(test, feature = "test-support"))]
                        MapWrite::Flush(ack) => flushers.push(ack),
                    };
                    ingest(first);
                    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(30);
                    loop {
                        let remaining =
                            deadline.saturating_duration_since(std::time::Instant::now());
                        if remaining.is_zero() {
                            break;
                        }
                        match receiver.recv_timeout(remaining) {
                            Ok(msg) => {
                                #[cfg(any(test, feature = "test-support"))]
                                let is_flush = matches!(msg, MapWrite::Flush(_));
                                ingest(msg);
                                #[cfg(any(test, feature = "test-support"))]
                                if is_flush {
                                    break;
                                }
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
                    #[cfg(any(test, feature = "test-support"))]
                    for ack in flushers {
                        let _ = ack.send(());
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

pub fn file_panel_zoom(key: &str) -> Option<f32> {
    let map = file_panel_zoom_map().lock().ok()?;
    map.get(key)
        .copied()
        .filter(|s| s.is_finite())
        .map(|s| s.clamp(8.0, 40.0))
}

pub fn record_file_panel_zoom(key: &str, size: f32) {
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
        #[cfg(any(test, feature = "test-support"))]
        {
            let (mut snapshot, result) =
                storage::JsonSnapshot::load::<BTreeMap<String, f32>>(FILE_PANEL_FILE);
            if let Ok(mut disk) = result {
                disk.insert(key.to_string(), size);
                let _ = snapshot.save(FILE_PANEL_FILE, &disk);
            }
        }
        #[cfg(not(any(test, feature = "test-support")))]
        let _ = map_writer().send(MapWrite::Update {
            file: FILE_PANEL_FILE,
            key: key.to_string(),
            size,
        });
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn flush_panel_zoom_writer_for_test() {
    let (tx, rx) = mpsc::channel();
    if map_writer().send(MapWrite::Flush(tx)).is_ok() {
        let _ = rx.recv_timeout(std::time::Duration::from_secs(3));
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn reload_file_panel_zoom_for_test() {
    flush_panel_zoom_writer_for_test();
    if let Ok(mut map) = file_panel_zoom_map().lock() {
        *map = storage::load(FILE_PANEL_FILE).unwrap_or_default();
    }
}

pub fn apply_panel_zoom(ui: &mut eframe::egui::Ui, size: f32) {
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

pub fn editor_zoom_or_average(key: &str) -> Option<f32> {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoomArea {
    Interface,
    Terminal,
    FilePanel,
    Editor,
}

pub fn reset_file_panel_zoom(key: &str, default_size: f32) -> f32 {
    let size = if default_size.is_finite() {
        default_size.clamp(8.0, 40.0)
    } else {
        14.0
    };
    record_file_panel_zoom(key, size);
    size
}

pub fn reset_editor_zoom(key: &str, default_size: f32) -> f32 {
    let size = if default_size.is_finite() {
        default_size.clamp(8.0, 40.0)
    } else {
        14.0
    };
    record_editor_zoom(key, size);
    size
}

pub fn record_editor_zoom(key: &str, size: f32) {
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


