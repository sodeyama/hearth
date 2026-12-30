use super::{Request, Summary};
use crate::{draft, machine::Failure};
use chrono::Utc;
use hearth_core::names::is_lower_hex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

mod progress;
mod proposal;
pub(crate) use progress::handoff as handoff_progress;
pub(crate) use proposal::handoff as handoff_proposal;
mod capacity;
pub(crate) use capacity::handoff as handoff_capacity;
mod setup;
pub(crate) use setup::handoff;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Snapshot {
    reference: String,
    content: Content,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Content {
    Setup { guidance: setup::Guidance },
    Capacity { counts: capacity::Counts },
    Proposal { estimate: proposal::Estimate },
    ManagedProgress { counts: progress::Counts },
}

impl Snapshot {
    fn save(
        content: Content,
        observed_at: i64,
        expires_at: i64,
        out: &Path,
    ) -> Result<(), Failure> {
        let summary = Summary {
            version: 3,
            live: false,
            observed_at,
            expires_at,
            job: None,
            proposal: None,
            decision: None,
            stop: None,
            planning: Some(Self {
                reference: draft::reference()?,
                content,
            }),
        };
        if !summary.check(Utc::now().timestamp()) {
            return Err(Failure::Unavailable);
        }
        summary.write(out)
    }

    pub(super) fn valid(&self, s: &Summary) -> bool {
        !s.live
            && s.job.is_none()
            && s.proposal.is_none()
            && s.decision.is_none()
            && s.stop.is_none()
            && s.observed_at > 0
            && is_lower_hex(&self.reference, 32)
            && s.expires_at.saturating_sub(s.observed_at) <= draft::TTL
            && match &self.content {
                Content::Setup { guidance } => guidance.valid(),
                Content::Capacity { counts } => counts.valid(s),
                Content::Proposal { estimate } => estimate.valid(),
                Content::ManagedProgress { counts } => counts.valid(),
            }
    }

    pub(super) fn tools(&self) -> Vec<Value> {
        match self.content {
            Content::ManagedProgress { .. } => super::mcp::job_tools(),
            Content::Proposal { .. } => vec![
                super::mcp::tool(
                    "hearth_prepare",
                    "Return the one sealed proposal for an owner-selected template. No submission.",
                    &["template"],
                ),
                super::mcp::tool(
                    "hearth_get_draft",
                    "Read the exported proposal as of preparation.",
                    &["draft_id"],
                ),
            ],
            Content::Capacity { .. } => vec![super::mcp::tool(
                "hearth_get_capacity",
                "Read the selected capacity counts. No device names or reservations.",
                &[],
            )],
            Content::Setup { .. } => vec![super::mcp::tool(
                "hearth_get_setup",
                "Read the selected setup gaps. No changes or host data.",
                &[],
            )],
        }
    }

    pub(super) fn brief(&self) -> Request {
        match self.content {
            Content::Setup { .. } => Request::GetSetup {},
            Content::Capacity { .. } => Request::GetCapacity {},
            Content::Proposal { ref estimate } => estimate.brief(),
            Content::ManagedProgress { .. } => Request::ListJobs {},
        }
    }

    pub(super) fn respond(&self, req: Request, s: &Summary) -> Result<Value, Failure> {
        let mut reply = json!({"ok":true,"observed_at":s.observed_at,"expires_at":s.expires_at,
            "read_only":true,"live":false});
        match &self.content {
            Content::Capacity { counts } => counts.respond(req, &mut reply)?,
            Content::Proposal { estimate } => estimate.respond(req, &mut reply)?,
            Content::ManagedProgress { counts } => {
                counts.respond(&self.reference, req, &mut reply)?
            }
            Content::Setup { guidance } => {
                reply["mode"] = "setup_snapshot".into();
                match req {
                    Request::Capabilities {} => {
                        reply["tools"] = json!(["hearth_capabilities", "hearth_get_setup"])
                    }
                    Request::GetSetup {} => {
                        reply["guidance"] = json!(guidance);
                        reply["next_action"] = json!(guidance.next());
                    }
                    _ => return Err(Failure::Unavailable),
                }
            }
        }
        Ok(reply)
    }
}
