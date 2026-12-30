use super::*;
use hearth_client::managed::Counts;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Snapshot {
    pub reference: String,
    pub counts: Counts,
}

impl Snapshot {
    pub fn valid(&self, summary: &Summary) -> bool {
        !summary.live
            && summary.job.is_none()
            && summary.proposal.is_none()
            && summary.decision.is_none()
            && summary.observed_at > 0
            && summary.expires_at.saturating_sub(summary.observed_at) <= 60
            && hearth_core::names::is_lower_hex(&self.reference, 32)
            && self.counts.consistent()
    }

    pub fn respond(&self, req: Request, s: &Summary) -> Result<Value, Failure> {
        let mut reply = json!({
            "ok":true,"mode":"stop_snapshot","observed_at":s.observed_at,"expires_at":s.expires_at,
            "live":false,"read_only":true
        });
        match req {
            Request::Capabilities {} => {
                reply["tools"] = json!(["hearth_capabilities", "hearth_get_stop"])
            }
            Request::GetStop {} => reply["stop_counts"] = json!(self.counts),
            _ => return Err(Failure::Unavailable),
        }
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh() -> Value {
        let now = chrono::Utc::now().timestamp();
        json!({"version":2,"observed_at":now-1,"expires_at":now+59,
            "stop":{"reference":"b".repeat(32),"counts":{
             "total":2,"intake_closed":2,"execution_confirmed":1,"interruption_pending":0,
             "exit_unconfirmed":1,"idle":0,"handback_confirmed":1
        }}})
    }
    fn read(s: &Value) -> Result<Summary, Failure> {
        Summary::decode(&serde_json::to_vec(s).unwrap())
    }

    #[test]
    fn one_private_observation_has_no_identifiers_and_no_query_parameters() {
        let s = read(&fresh()).unwrap();
        let caps = Request::Capabilities {}.respond(Some(&s)).unwrap();
        assert!(caps.get("stop_counts").is_none());
        assert_eq!(
            caps["tools"],
            json!(["hearth_capabilities", "hearth_get_stop"])
        );
        let reply = Request::GetStop {}.respond(Some(&s)).unwrap();
        assert_eq!(reply["stop_counts"], fresh()["stop"]["counts"]);
        assert!(!reply.to_string().contains(&"b".repeat(32)));
        assert!(Request::GetStop {}.respond(None).is_err());
        assert!(Request::ListJobs {}.respond(Some(&s)).is_err());
        assert!(
            Request::Draft {
                draft_id: "b".repeat(32)
            }
            .respond(Some(&s))
            .is_err()
        );
        assert!(request(br#"{"op":"hearth_get_stop"}"#.as_slice()).is_ok());
        for extra in ["request_id", "command", "profile", "device", "job_id"] {
            assert!(
                request(
                    json!({"op":"hearth_get_stop",(extra):"ignored"})
                        .to_string()
                        .as_bytes()
                )
                .is_err()
            );
        }
    }
    #[test]
    fn a_stop_projection_is_short_lived_unmixed_and_internally_consistent() {
        let doc = fresh();
        assert!(read(&doc).is_ok());
        let invalid = |f: fn(&mut Value)| {
            let mut bad = doc.clone();
            f(&mut bad);
            assert!(read(&bad).is_err());
        };
        invalid(|b| b["version"] = 1.into());
        invalid(|b| b["observed_at"] = (b["observed_at"].as_i64().unwrap() - 1).into());
        invalid(|b| b["expires_at"] = chrono::Utc::now().timestamp().into());
        invalid(|b| {
            b["proposal"] = json!({"template":"a".repeat(32),"draft_id":"b".repeat(32),
            "shards":1,"estimated_ncu":1.0})
        });
        invalid(|b| b["stop"]["counts"]["exit_unconfirmed"] = 0.into());
        invalid(|b| b["stop"]["counts"]["idle"] = 1.into());
        invalid(|b| b["stop"]["counts"]["intake_closed"] = 0.into());
        invalid(|b| b["stop"]["counts"]["device"] = "a".into());
        invalid(|b| b["stop"]["reference"] = "ABC".into());
        invalid(|b| b["stop"]["request_id"] = "x".into());
        invalid(|b| b["stop"] = Value::Null);
    }
}
