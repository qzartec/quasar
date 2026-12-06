use std::collections::BTreeMap;
use std::sync::mpsc;

use sha2::{Digest, Sha256};

const FILE: &str = "ssh-recent-directories.json";
pub const MAX_RECENT: usize = 20;
type Paths = BTreeMap<String, Vec<String>>;

pub fn endpoint(profile: &crate::session::Session) -> String {
    let identity = serde_json::to_vec(&(
        profile.host.to_ascii_lowercase(),
        profile.port,
        &profile.user,
        &profile.jump,
        &profile.file_proxy,
    ))
    .expect("serializable SSH endpoint");
    format!("{:x}", Sha256::digest(identity))
}

enum Write {
    Path(String, String),
    Flush(mpsc::Sender<()>),
}

#[derive(Default)]
pub struct Recent {
    items: Option<Paths>,
    writer: Option<mpsc::Sender<Write>>,
}

impl Recent {
    pub fn load(&mut self) {
        self.items
            .get_or_insert_with(|| crate::storage::load(FILE).unwrap_or_default());
    }

    pub fn get(&self, key: &str) -> &[String] {
        self.items
            .as_ref()
            .and_then(|items| items.get(key))
            .map_or(&[], Vec::as_slice)
    }

    pub fn record(&mut self, key: String, path: &str) {
        if !path.starts_with('/') || path.len() > 8192 || path.chars().any(char::is_control) {
            return;
        }
        self.load();
        if !remember(
            self.items.as_mut().expect("loaded directory history"),
            &key,
            path,
        ) {
            return;
        }
        let writer = self.writer.get_or_insert_with(|| {
            let (send, receive) = mpsc::channel::<Write>();
            std::thread::spawn(move || {
                while let Ok(write) = receive.recv() {
                    let (key, path) = match write {
                        Write::Path(key, path) => (key, path),
                        Write::Flush(done) => {
                            let _ = done.send(());
                            continue;
                        }
                    };
                    for _ in 0..3 {
                        let (mut snapshot, loaded) =
                            crate::storage::JsonSnapshot::load::<Paths>(FILE);
                        let Ok(mut items) = loaded else { break };
                        if !remember(&mut items, &key, &path) || snapshot.save(FILE, &items).is_ok()
                        {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                }
            });
            send
        });
        let _ = writer.send(Write::Path(key, path.to_owned()));
    }

    pub fn flush(&self) {
        if let Some(writer) = &self.writer {
            let (done, received) = mpsc::channel();
            if writer.send(Write::Flush(done)).is_ok() {
                let _ = received.recv_timeout(std::time::Duration::from_millis(500));
            }
        }
    }
}

fn remember(items: &mut Paths, key: &str, path: &str) -> bool {
    let paths = items.entry(key.to_owned()).or_default();
    if paths.first().is_some_and(|first| first == path) {
        return false;
    }
    paths.retain(|other| other != path);
    paths.insert(0, path.to_owned());
    paths.truncate(MAX_RECENT);
    true
}


