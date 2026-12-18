use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InferenceFailure {
    Authorization,
    QuotaExceeded,
    RateLimit(Option<u32>),
    Overloaded(Option<u32>),
    ContextLimit,
    OutputLimit,
    Refused,
    TimedOut,
    PartialStream,
    InvalidFormat,
    InvalidReplyObject,
    EmptyReply,
}

impl InferenceFailure {
    pub fn diagnostic_code(self) -> &'static str {
        match self {
            Self::Authorization => "auth_error",
            Self::QuotaExceeded => "quota_exceeded",
            Self::RateLimit(_) => "rate_limit",
            Self::Overloaded(_) => "overloaded",
            Self::ContextLimit => "context_limit",
            Self::OutputLimit => "output_limit",
            Self::Refused => "refused",
            Self::TimedOut => "timeout",
            Self::PartialStream => "partial_stream",
            Self::InvalidFormat => "invalid_format",
            Self::InvalidReplyObject => "invalid_reply_object",
            Self::EmptyReply => "empty_reply",
        }
    }
}

impl std::fmt::Display for InferenceFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let key = match self {
            Self::Authorization => "msg.24ead90443eee07a",
            Self::QuotaExceeded => "msg.d4578f2847daa9b6",
            Self::RateLimit(Some(seconds)) | Self::Overloaded(Some(seconds)) => {
                return f.write_str(&crate::tr_format!(
                    "msg.9ad75095a1742b68",
                    seconds = seconds
                ));
            }
            Self::RateLimit(None) | Self::Overloaded(None) => "msg.d4578f2847daa9b6",
            Self::ContextLimit => "msg.e9cf4e8417117e74",
            Self::OutputLimit => "msg.d81a48b38f131954",
            Self::Refused => "msg.da045a755bcc8837",
            Self::TimedOut => "msg.1df2fbc25c29729f",
            Self::PartialStream => "msg.8745ad48304142cf",
            Self::InvalidFormat | Self::InvalidReplyObject => "msg.a6fad4d95fe7414c",
            Self::EmptyReply => "msg.42fd556321ce18eb",
        };
        f.write_str(crate::i18n::text(key))
    }
}

impl std::error::Error for InferenceFailure {}

#[derive(Clone, Copy, Debug)]
pub struct HttpInferenceFailure {
    pub status: u16,
    pub reason: InferenceFailure,
}

impl std::fmt::Display for HttpInferenceFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&crate::tr_format!(
            "msg.f9bb101e34bc687b",
            status = self.status,
            diagnostic = self.reason
        ))
    }
}

impl std::error::Error for HttpInferenceFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.reason)
    }
}

impl InferenceFailure {
    pub fn from_reason(reason: &str) -> Option<Self> {
        match reason {
            "UNAUTHENTICATED" | "PERMISSION_DENIED" | "accessDeniedException" => {
                Some(Self::Authorization)
            }
            "insufficient_quota"
            | "insufficient_balance"
            | "billing_hard_limit_reached"
            | "quota_exceeded" => Some(Self::QuotaExceeded),
            "RESOURCE_EXHAUSTED" | "rate_limit_exceeded" | "throttlingException" => {
                Some(Self::RateLimit(None))
            }
            "overloaded_error" | "UNAVAILABLE" | "serviceUnavailableException" => {
                Some(Self::Overloaded(None))
            }
            "modelTimeoutException" | "DEADLINE_EXCEEDED" => Some(Self::TimedOut),
            "context_length_exceeded"
            | "context_window_exceeded"
            | "prompt_too_long"
            | "input_too_long"
            | "model_context_window_exceeded" => Some(Self::ContextLimit),
            "length" | "max_tokens" | "max_output_tokens" | "MAX_TOKENS" => Some(Self::OutputLimit),
            "refusal"
            | "content_filter"
            | "content_filtered"
            | "guardrail_intervened"
            | "SAFETY"
            | "BLOCKLIST"
            | "PROHIBITED_CONTENT"
            | "SPII"
            | "TOXIC" => Some(Self::Refused),
            _ => None,
        }
    }

    pub fn check_reason(reason: Option<&str>) -> anyhow::Result<()> {
        match reason.and_then(Self::from_reason) {
            Some(failure) => Err(failure.into()),
            None => Ok(()),
        }
    }

    pub fn from_error(error: &anyhow::Error) -> Option<Self> {
        error
            .chain()
            .find_map(|cause| cause.downcast_ref::<Self>().copied())
    }
}

pub(crate) fn error_envelope(bytes: &[u8]) -> Option<InferenceFailure> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Code {
        Str(String),
        #[allow(dead_code)]
        Int(i64),
    }
    #[derive(Deserialize)]
    struct Details {
        #[serde(default)]
        code: Option<Code>,
        #[serde(default, rename = "type")]
        kind: Option<String>,
        #[serde(default)]
        status: Option<String>,
    }
    #[derive(Deserialize)]
    struct Envelope {
        error: Details,
    }
    let error = serde_json::from_slice::<Envelope>(bytes).ok()?.error;
    let code_str = match error.code {
        Some(Code::Str(s)) => Some(s),
        Some(Code::Int(_)) | None => None,
    };
    let result = [
        code_str.as_deref(),
        error.kind.as_deref(),
        error.status.as_deref(),
    ]
    .into_iter()
    .flatten()
    .find_map(InferenceFailure::from_reason);
    result
}


