pub mod agent_protocol;
pub mod agent_security;
pub mod ai_security;
pub mod bridges;
pub mod connection_error_log;
pub mod connection_errors;
pub mod dpapi;
pub mod enterprise_policy;
pub mod env_labels;
pub mod export_file;
pub mod file_picker;
pub mod file_picker_broker;
pub mod i18n;
pub mod i18n_format;
pub mod net_keepalive;
pub mod network_proxy;
pub mod panel_zoom;
pub mod paste_guard;
pub mod remote_surface;
pub mod resilient_session;
pub mod saved_profile;
pub mod shell_lexer;
pub mod storage;
pub mod ui_automation;
pub mod ui_dialogs;
pub mod ui_fonts;
pub mod ui_widgets;
pub mod vault_types;

pub use bridges::{ssh_permission_identity_parts, AiTerminal, RemoteMacroRecorder};
#[cfg(all(any(test, feature = "test-support"), windows))]
pub use bridges::qa_hooks;

pub const LINUX_APP_ID: &str = "codebase";
pub const LINUX_HELPER_ARG: &str = "--network-webview";

pub fn window_icon() -> std::sync::Arc<eframe::egui::IconData> {
    static ICON: std::sync::OnceLock<std::sync::Arc<eframe::egui::IconData>> =
        std::sync::OnceLock::new();
    ICON.get_or_init(|| {
        let image = image::load_from_memory_with_format(
            include_bytes!("../../../assets/codebase-256.png"),
            image::ImageFormat::Png,
        )
        .expect("embedded application icon")
        .to_rgba8();
        let (width, height) = (image.width(), image.height());
        std::sync::Arc::new(eframe::egui::IconData {
            rgba: image.into_raw(),
            width,
            height,
        })
    })
    .clone()
}
