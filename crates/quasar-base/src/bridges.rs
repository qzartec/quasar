pub fn ssh_permission_identity_parts(
    user: &str,
    host: &str,
    port: u16,
    profile: &impl serde::Serialize,
) -> Option<String> {
    use sha2::{Digest, Sha256};
    let fingerprint = Sha256::digest(serde_json::to_vec(profile).ok()?);
    Some(format!("{user}@{host}:{port}\u{1f}{fingerprint:x}"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfirmedAiUiAction {
    pub tab_id: u64,
    pub action_json: String,
    pub summary: String,
}

pub trait AiTerminal {
    fn tab_id(&self) -> u64;
    fn is_ended(&self) -> bool;
    fn ssh_permission_identity(&self) -> Option<String>;
    fn input_revision(&self) -> u64;
    fn ai_shell_ready(&self) -> bool;
    fn screen_revision(&self) -> u64;
    fn screen_contents(&self) -> String;
    fn write_bytes(&mut self, bytes: &[u8]) -> anyhow::Result<()>;
    fn is_scrolled_up(&self) -> bool {
        false
    }
    fn scroll_to_bottom(&mut self) {}
    fn is_alternate_screen(&self) -> bool {
        false
    }
    fn is_cursor_hidden(&self) -> bool {
        false
    }
}

pub trait RemoteMacroRecorder {
    fn recording_remote(&self) -> bool;
    fn stop_recording(&mut self, reason: &str);
    fn record_key(&mut self, symbol: u32, down: bool);
    fn record_pointer(&mut self, x: u16, y: u16, buttons: u8);
    fn record_text(&mut self, text: &str);
}

#[cfg(all(any(test, feature = "test-support"), windows))]
pub mod qa_hooks {
    use eframe::egui;
    use std::sync::OnceLock;

    type ProbeControlFn = fn(&egui::Ui, &'static str, &'static str, &egui::Response);
    type CaptureFn = fn(&egui::Context, &str);

    static PROBE_CONTROL: OnceLock<ProbeControlFn> = OnceLock::new();
    static UI_QA_CAPTURE: OnceLock<CaptureFn> = OnceLock::new();

    pub fn register_probe_control(hook: ProbeControlFn) {
        let _ = PROBE_CONTROL.set(hook);
    }

    pub fn register_ui_qa_capture(hook: CaptureFn) {
        let _ = UI_QA_CAPTURE.set(hook);
    }

    pub fn probe_control(
        ui: &egui::Ui,
        tool: &'static str,
        action: &'static str,
        response: &egui::Response,
    ) {
        if let Some(hook) = PROBE_CONTROL.get() {
            hook(ui, tool, action, response);
        }
    }

    pub fn ui_qa_capture(ctx: &egui::Context, title: &str) {
        if let Some(hook) = UI_QA_CAPTURE.get() {
            hook(ctx, title);
        }
    }
}
