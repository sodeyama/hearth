use std::path::Path;

use chrono::Utc;
use hearth_client::Client;
use hearth_client::api::JobStatus;
use hearth_core::names::is_lower_hex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Request, Summary};
use crate::draft::{self, Draft};
use crate::machine::Failure;
use crate::remote::Connection;

#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Resolution {
    Rejected,
    Expired,
    Uncertain,
    Submitted,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub(super) struct Decision {
    pub(super) draft_id: String,
    state: Resolution,
}

impl Decision {
    pub fn read<'a>(
        dir: &Path,
        id: &str,
        connection: &Connection,
        client: &Client,
        jobs: &'a [JobStatus],
    ) -> Result<(Self, Option<&'a JobStatus>), Failure> {
        let invalid = Failure::Unavailable;
        if !is_lower_hex(id, 32) || !draft::private(dir, &connection.identity) {
            return Err(invalid);
        }
        let path = dir.join(format!("{id}.json"));
        let identity = &client.credentials().identity;
        let request = Draft::open(&path, &connection.broker, identity)?;
        let marker = path.with_extension("decision");
        let target = request.id(identity);
        let mut found = None;
        let state = if marker.try_exists().map_err(|_| invalid)? {
            let choice = draft::limited(&marker, 64)?;
            if choice == "rejected" {
                Resolution::Rejected
            } else if choice == target {
                found = jobs.iter().find(|job| job.job_id == target);
                if found.is_some() {
                    Resolution::Submitted
                } else {
                    Resolution::Uncertain
                }
            } else {
                return Err(invalid);
            }
        } else if request.expires_at <= Utc::now().timestamp() {
            Resolution::Expired
        } else {
            return Err(Failure::Input);
        };
        Ok((
            Self {
                draft_id: id.into(),
                state,
            },
            found,
        ))
    }

    pub fn valid(&self, has_job: bool) -> bool {
        is_lower_hex(&self.draft_id, 32) && (self.state == Resolution::Submitted) == has_job
    }

    pub fn response(&self, req: &Request, summary: &Summary) -> Option<Value> {
        let mut body = match req {
            Request::Capabilities {} => {
                let mut tools = vec!["hearth_capabilities", "hearth_get_draft"];
                if summary.job.is_some() {
                    tools.extend(["hearth_list_jobs", "hearth_get_job", "hearth_changes"]);
                }
                json!({"tools":tools})
            }
            Request::Draft { draft_id } if *draft_id == self.draft_id => {
                let submitted = match self.state {
                    Resolution::Uncertain => None,
                    Resolution::Submitted => Some(true),
                    Resolution::Expired | Resolution::Rejected => Some(false),
                };
                json!({"state":self.state,"submitted":submitted,
                  "job_id":summary.job.as_ref().map(|j|&j.job_id)})
            }
            _ => return None,
        };
        body["ok"] = true.into();
        body["mode"] = "decision".into();
        body["draft_id"] = self.draft_id.clone().into();
        body["observed_at"] = summary.observed_at.into();
        body["expires_at"] = summary.expires_at.into();
        Some(body)
    }
}
