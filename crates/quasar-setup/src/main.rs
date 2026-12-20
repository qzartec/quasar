#![cfg_attr(windows, windows_subsystem = "windows")]

mod artwork;
mod i18n;
mod installer;
mod trailer;
mod ui;

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
struct CliArgs {
    is_update: bool,
    is_uninstall: bool,
    silent: bool,
    portable: bool,
    no_launch: bool,
    dir: Option<PathBuf>,
    target_exe: Option<PathBuf>,
    parent_pid: Option<u32>,
    protocol_log: Option<PathBuf>,
    lang_arg: Option<String>,
    scale_override: Option<f32>,
}

fn parse_scale_value(raw: &str) -> Option<f32> {
    raw.trim()
        .parse::<f32>()
        .ok()
        .map(|v| if v > 10.0 { v / 100.0 } else { v })
}

fn parse_args_with_env(args: &[String], env_scale: Option<&str>) -> CliArgs {
    let mut parsed = CliArgs {
        is_update: false,
        is_uninstall: false,
        silent: false,
        portable: false,
        no_launch: false,
        dir: None,
        target_exe: None,
        parent_pid: None,
        protocol_log: None,
        lang_arg: None,
        scale_override: env_scale.and_then(parse_scale_value),
    };

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--update" => parsed.is_update = true,
            "--uninstall" => parsed.is_uninstall = true,
            "--silent" | "/S" | "/silent" => parsed.silent = true,
            "--portable" => parsed.portable = true,
            "--no-launch" => parsed.no_launch = true,
            "--dir" => {
                if let Some(v) = args.get(i + 1) {
                    parsed.dir = Some(PathBuf::from(v));
                    i += 1;
                }
            }
            "--target-exe" => {
                if let Some(v) = args.get(i + 1) {
                    parsed.target_exe = Some(PathBuf::from(v));
                    i += 1;
                }
            }
            "--parent-pid" => {
                if let Some(v) = args.get(i + 1) {
                    parsed.parent_pid = v.parse().ok();
                    i += 1;
                }
            }
            "--protocol-log" => {
                if let Some(v) = args.get(i + 1) {
                    parsed.protocol_log = Some(PathBuf::from(v));
                    i += 1;
                }
            }
            "--lang" => {
                if let Some(v) = args.get(i + 1) {
                    parsed.lang_arg = Some(v.clone());
                    i += 1;
                }
            }
            "--scale" => {
                if let Some(v) = args.get(i + 1) {
                    if let Some(scale) = parse_scale_value(v) {
                        parsed.scale_override = Some(scale);
                    }
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }

    parsed
}

fn resolve_lang(lang_arg: Option<&str>) -> i18n::Lang {
    lang_arg
        .and_then(i18n::Lang::from_code)
        .unwrap_or_else(i18n::Lang::detect_system)
}

fn resolve_install_dir(
    dir: Option<PathBuf>,
    target_exe: Option<&Path>,
    fallback: impl FnOnce() -> PathBuf,
) -> PathBuf {
    dir.or_else(|| target_exe.and_then(|p| p.parent().map(PathBuf::from)))
        .unwrap_or_else(fallback)
}

fn resolve_uninstall_dir(
    dir: Option<PathBuf>,
    current_exe: Option<&Path>,
    fallback: impl FnOnce() -> PathBuf,
) -> PathBuf {
    dir.or_else(|| current_exe.and_then(|p| p.parent().map(PathBuf::from)))
        .unwrap_or_else(fallback)
}

fn resolve_target_version_from_file(path: Option<&Path>) -> String {
    path.and_then(|p| std::fs::File::open(p).ok())
        .and_then(|mut f| trailer::Trailer::read_from_file(&mut f).ok())
        .map(|t| t.version)
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| env!("QUASAR_SETUP_VERSION").to_owned())
}

fn build_install_config(cli: CliArgs, install_dir: PathBuf) -> installer::InstallConfig {
    installer::InstallConfig {
        install_dir,
        target_exe: cli.target_exe,
        parent_pid: cli.parent_pid,
        portable: cli.portable,
        is_update: cli.is_update,
        create_start_menu: !cli.is_update && !cli.portable,
        create_desktop: !cli.is_update && !cli.portable,
        launch_after: !cli.no_launch,
        protocol_log: cli.protocol_log,
    }
}

fn run_uninstall_flow(
    install_dir: &Path,
    silent: bool,
    strings: &'static i18n::Strings,
    confirm: impl FnOnce() -> bool,
    notify: impl FnOnce(&str, &str, bool),
    uninstall: impl FnOnce(&Path) -> Result<(), String>,
) -> i32 {
    if !silent && !confirm() {
        return 0;
    }
    match uninstall(install_dir) {
        Ok(()) => {
            if !silent {
                notify(strings.uninstall_title, strings.uninstall_done, false);
            }
            0
        }
        Err(err) => {
            if !silent {
                notify(
                    strings.uninstall_title,
                    &format!("{}\n\n{err}", strings.uninstall_failed),
                    true,
                );
            }
            1
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let env_scale = std::env::var("QUASAR_SETUP_SCALE").ok();
    let cli = parse_args_with_env(&args, env_scale.as_deref());
    let lang = resolve_lang(cli.lang_arg.as_deref());
    let strings = i18n::strings(lang);

    if cli.is_uninstall {
        let cur_exe = std::env::current_exe().ok();
        let install_dir =
            resolve_uninstall_dir(cli.dir, cur_exe.as_deref(), installer::default_install_dir);
        let code = run_uninstall_flow(
            &install_dir,
            cli.silent,
            strings,
            || ui::confirm_uninstall(strings),
            ui::show_message,
            installer::run_uninstall,
        );
        std::process::exit(code);
    }

    let install_dir = resolve_install_dir(
        cli.dir.clone(),
        cli.target_exe.as_deref(),
        installer::default_install_dir,
    );
    let existing_version = installer::installed_version_in(&install_dir);
    let cur_exe = std::env::current_exe().ok();
    let target_version = resolve_target_version_from_file(cur_exe.as_deref());
    let scale_override = cli.scale_override;
    let silent = cli.silent;
    let config = build_install_config(cli, install_dir);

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


