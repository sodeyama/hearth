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

impl From<std::io::Error> for Fault {
    fn from(_: std::io::Error) -> Self {
        Self::Unavailable
    }
}
