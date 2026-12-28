use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Input(&'static str),
    Unavailable,
    Offline,
    InvalidResponse,
    Conflict,
    Approval,
}

pub type Result<T> = std::result::Result<T, Fault>;

impl Fault {
    pub fn code(self) -> (u8, &'static str, &'static str) {
        match self {
            Self::Input(_) => (2, "invalid_input", "check_arguments_and_schema"),
            Self::Unavailable => (3, "unavailable_or_denied", "check_target_and_scope"),
            Self::Offline => (4, "connection_failed", "check_operation_status"),
            Self::InvalidResponse => (5, "invalid_response", "stop_and_report"),
            Self::Conflict => (6, "conflict_replan", "regenerate_plan"),
            Self::Approval => (7, "approval_required", "request_owner_review"),
        }
    }

    pub fn object(self) -> Value {
        let (_, code, next) = self.code();
        let field = match self {
            Self::Input(f) => Some(f),
            _ => None,
        };
        json!({"code":code,"field":field,"retryable":false,"next_action":next})
    }
}

impl From<std::io::Error> for Fault {
    fn from(_: std::io::Error) -> Self {
        Self::Unavailable
    }
}
