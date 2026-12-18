#![cfg_attr(windows, windows_subsystem = "windows")]

mod artwork;
mod i18n;
mod installer;
mod trailer;
mod ui;

use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut is_update = false;
    let mut is_uninstall = false;
    let mut silent = false;
    let mut portable = false;
    let mut no_launch = false;
    let mut dir: Option<PathBuf> = None;
    let mut target_exe: Option<PathBuf> = None;
    let mut parent_pid: Option<u32> = None;
    let mut protocol_log: Option<PathBuf> = None;
    let mut lang_arg: Option<String> = None;
    let mut scale_override: Option<f32> = std::env::var("QUASAR_SETUP_SCALE")
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .map(|v| if v > 10.0 { v / 100.0 } else { v });

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--update" => is_update = true,
            "--uninstall" => is_uninstall = true,
            "--silent" | "/S" | "/silent" => silent = true,
            "--portable" => portable = true,
            "--no-launch" => no_launch = true,
            "--dir" => {
                if let Some(v) = args.get(i + 1) {
                    dir = Some(PathBuf::from(v));
                    i += 1;
                }
            }
            "--target-exe" => {
                if let Some(v) = args.get(i + 1) {
                    target_exe = Some(PathBuf::from(v));
                    i += 1;
                }
            }
            "--parent-pid" => {
                if let Some(v) = args.get(i + 1) {
                    parent_pid = v.parse().ok();
                    i += 1;
                }
            }
            "--protocol-log" => {
                if let Some(v) = args.get(i + 1) {
                    protocol_log = Some(PathBuf::from(v));
                    i += 1;
                }
            }
            "--lang" => {
                if let Some(v) = args.get(i + 1) {
                    lang_arg = Some(v.clone());
                    i += 1;
                }
            }
            "--scale" => {
                if let Some(v) = args.get(i + 1) {
                    if let Ok(parsed) = v.trim().parse::<f32>() {
                        scale_override = Some(if parsed > 10.0 { parsed / 100.0 } else { parsed });
                    }
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }

    let lang = lang_arg
        .as_deref()
        .and_then(i18n::Lang::from_code)
        .unwrap_or_else(i18n::Lang::detect_system);
    let strings = i18n::strings(lang);

    if is_uninstall {
        let install_dir = dir.unwrap_or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(PathBuf::from))
                .unwrap_or_else(installer::default_install_dir)
        });
        if !silent && !ui::confirm_uninstall(strings) {
            std::process::exit(0);
        }
        match installer::run_uninstall(&install_dir) {
            Ok(()) => {
                if !silent {
                    ui::show_message(strings.uninstall_title, strings.uninstall_done, false);
                }
                std::process::exit(0);
            }
            Err(err) => {
                if !silent {
                    ui::show_message(
                        strings.uninstall_title,
                        &format!("{}\n\n{err}", strings.uninstall_failed),
                        true,
                    );
                }
                std::process::exit(1);
            }
        }
    }

    let install_dir = dir
        .or_else(|| target_exe.as_ref().and_then(|p| p.parent().map(PathBuf::from)))
        .unwrap_or_else(installer::default_install_dir);

    let existing_version = installer::installed_version_in(&install_dir);
    let target_version = std::env::current_exe()
        .ok()
        .and_then(|p| std::fs::File::open(p).ok())
        .and_then(|mut f| trailer::Trailer::read_from_file(&mut f).ok())
        .map(|t| t.version)
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| env!("QUASAR_SETUP_VERSION").to_owned());

    let config = installer::InstallConfig {
        install_dir,
        target_exe,
        parent_pid,
        portable,
        is_update,
        create_start_menu: !is_update && !portable,
        create_desktop: !is_update && !portable,
        launch_after: !no_launch,
        protocol_log,
    };

    if silent {
        match installer::run_install(&config, |_| {}) {
            Ok(_) => std::process::exit(0),
            Err(_) => std::process::exit(1),
        }
    }

    let code = ui::run_gui(
        config,
        strings,
        target_version,
        existing_version,
        scale_override,
    );
    std::process::exit(code);
}
