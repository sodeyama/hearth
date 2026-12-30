use super::*;
use crate::{device::Target, managed::Account};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Control {
    pub version: u32,
    pub request: Command,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Prepare {
        owner: Account,
        target: Target,
        audience: Audience,
    },
    Update {
        notice: Box<Signed<Notice>>,
    },
    Read {
        query: Browse,
    },
}
impl Command {
    pub fn caller(&self) -> &Account {
        match self {
            Self::Prepare { owner, .. } => owner,
            Self::Update { notice } => &notice.body.host.owner,
            Self::Read { query } => &query.audience.viewer,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case", deny_unknown_fields)]
pub enum Answer {
    Prepared {
        challenge: Box<Challenge>,
    },
    Recorded {
        reference: String,
        applied: bool,
        observed_ms: i64,
    },
    Directory {
        reply: Reply,
    },
}
