#[cfg(any(test, feature = "test-support"))]
use crate::ai_connections::{exchange, ConnectionStore};

#[derive(Default)]
pub(super) struct Manager {
    #[cfg(any(test, feature = "test-support"))]
    preview: Option<exchange::ImportPreview>,
}

impl Manager {
    pub(super) fn busy(&self) -> bool {
        false
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn qa_preview(&mut self) {
        if self.preview.is_none() {
            let bytes = br#"{"schema_version":1,"providers":[{"name":"QA local provider","endpoint":"http://127.0.0.1:11434/v1","protocol":"chat-completions","auth":"none","models":["namespace/model:latest","qa-model-v2"]},{"name":"QA private API","endpoint":"https://api.example.invalid/v1","protocol":"responses","auth":"api-key","models":["namespace/model-v1"]}]}"#;
            self.preview =
                Some(exchange::preview_import(bytes, &ConnectionStore::default()).unwrap());
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn reset(&mut self) {
        self.preview = None;
    }
}
