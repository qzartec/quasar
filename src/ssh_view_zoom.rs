use crate::{session::Session, storage};
pub(crate) use quasar_base::panel_zoom::{
    apply_panel_zoom, editor_zoom_or_average, file_panel_zoom, record_editor_zoom,
    record_file_panel_zoom,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::mpsc, thread};

const FILE: &str = "ssh-view-zoom.json";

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
enum StoreWrite {
    Set(String, View, f32),
    Reset(String),
}

#[derive(Default)]
pub(crate) struct Store {
    profiles: Profiles,
    writer: Option<(mpsc::Sender<StoreWrite>, thread::JoinHandle<()>)>,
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
        let sender = self.ensure_writer();
        let _ = sender.send(StoreWrite::Set(key, view, size));
    }

    pub(crate) fn has_profile(&self, profile: &Session) -> bool {
        let key = profile_key(profile);
        self.profiles.get(&key).is_some_and(|sizes| {
            sizes.terminal.is_some()
                || sizes.explorer.is_some()
                || sizes.ai.is_some()
                || sizes.explorer_width.is_some()
        })
    }

    pub(crate) fn reset_profile(&mut self, profile: &Session) -> bool {
        let key = profile_key(profile);
        let removed = self.profiles.remove(&key).is_some();
        if removed {
            let sender = self.ensure_writer();
            let _ = sender.send(StoreWrite::Reset(key));
        }
        removed
    }

    fn ensure_writer(&mut self) -> &mpsc::Sender<StoreWrite> {
        let (sender, _) = self.writer.get_or_insert_with(|| {
            let (sender, receiver) = mpsc::channel::<StoreWrite>();
            let worker = thread::spawn(move || {
                while let Ok(update) = receiver.recv() {
                    let updates: Vec<_> =
                        std::iter::once(update).chain(receiver.try_iter()).collect();
                    for _ in 0..3 {
                        let (mut snapshot, result) = storage::JsonSnapshot::load::<Profiles>(FILE);
                        let Ok(mut profiles) = result else { break };
                        for op in &updates {
                            match op {
                                StoreWrite::Set(key, view, size) => {
                                    *profiles.entry(key.clone()).or_default().view(*view) =
                                        Some(*size);
                                }
                                StoreWrite::Reset(key) => {
                                    profiles.remove(key);
                                }
                            }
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
        sender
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








