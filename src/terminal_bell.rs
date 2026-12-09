use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Bell {
    last: Option<Instant>,
    #[cfg(target_os = "linux")]
    worker: Option<std::sync::mpsc::SyncSender<Instant>>,
}

impl Bell {
    pub fn play(&mut self) {
        let now = Instant::now();
        if self
            .last
            .is_some_and(|last| now.duration_since(last) < Duration::from_millis(350))
        {
            return;
        }
        self.last = Some(now);

        #[cfg(windows)]
        {
            #[link(name = "user32")]
            extern "system" {
                fn MessageBeep(sound: u32) -> i32;
            }
            unsafe {
                MessageBeep(0);
            }
        }

        #[cfg(target_os = "linux")]
        {
            if self.worker.is_none() {
                self.worker = spawn_worker().ok();
            }
            if let Some(worker) = &self.worker {
                let _ = worker.try_send(now);
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn spawn_worker() -> std::io::Result<std::sync::mpsc::SyncSender<Instant>> {
    use std::{
        process::{Command, Stdio},
        sync::mpsc,
        thread,
    };

    let (sender, receiver) = mpsc::sync_channel::<Instant>(1);
    thread::Builder::new()
        .name("codebase-terminal-bell".into())
        .spawn(move || {
            for requested in receiver {
                if requested.elapsed() > Duration::from_millis(500) {
                    continue;
                }
                let mut played = false;
                for event in ["bell-terminal", "bell"] {
                    match Command::new("canberra-gtk-play")
                        .arg("--id")
                        .arg(event)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status()
                    {
                        Ok(status) if status.success() => {
                            played = true;
                            break;
                        }
                        Ok(_) => continue,
                        Err(_) => break,
                    }
                }
                if !played {
                    const SOUND_FILES: &[&str] = &[
                        "/usr/share/sounds/freedesktop/stereo/bell.oga",
                        "/usr/share/sounds/freedesktop/stereo/message.oga",
                        "/usr/share/sounds/gnome/default/alerts/glass.ogg",
                    ];
                    if let Some(sound) = SOUND_FILES
                        .iter()
                        .find(|path| std::path::Path::new(path).is_file())
                    {
                        let ok = Command::new("pw-play")
                            .arg(sound)
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status()
                            .is_ok_and(|s| s.success());
                        if !ok {
                            let _ = Command::new("paplay")
                                .arg(sound)
                                .stdin(Stdio::null())
                                .stdout(Stdio::null())
                                .stderr(Stdio::null())
                                .status();
                        }
                    }
                }
            }
        })?;
    Ok(sender)
}
