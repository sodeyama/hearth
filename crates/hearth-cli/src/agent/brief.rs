use super::*;
use hearth_client::auth::sha256_hex;
mod render;
pub(super) use render::{print, text};

impl Source {
    pub(super) fn grant(&self, s: &Summary) -> String {
        if self.brief && !s.live {
            let bytes = serde_json::to_vec(s).expect("bounded projection");
            return format!("brief/{}", sha256_hex(&bytes));
        }
        s.grant()
    }
}

pub(super) fn read(source: Option<&Summary>) -> Result<Value, Failure> {
    let Some(s) = source else {
        return Request::Capabilities {}.respond(None);
    };
    let request = if let Some(plan) = &s.planning {
        plan.brief()
    } else if s.stop.is_some() {
        Request::GetStop {}
    } else if let Some(d) = &s.decision {
        Request::Draft {
            draft_id: d.draft_id.clone(),
        }
    } else if let Some(p) = &s.proposal {
        Request::Prepare {
            template: p.template.clone(),
        }
    } else if s.job.is_some() {
        Request::ListJobs {}
    } else {
        return Err(Failure::Unavailable);
    };
    let mut response = request.respond(Some(s))?;
    if response.get("mode").is_none() {
        response["mode"] = if s.live { "live" } else { "snapshot" }.into();
    }
    Ok(response)
}
