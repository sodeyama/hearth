use super::*;
use hearth_client::managed::view::{CapacityQuery, Constraint, Inspect, Preflight, Readout};
use std::collections::BTreeMap;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Counts {
    selected: u32,
    reasons: BTreeMap<Constraint, u32>,
}

impl Counts {
    fn from_report(report: &Preflight) -> Self {
        let mut reasons = BTreeMap::new();
        for row in &report.rows {
            *reasons.entry(row.reason).or_default() += 1;
        }
        Self {
            selected: report.rows.len() as u32,
            reasons,
        }
    }

    pub(super) fn valid(&self, s: &Summary) -> bool {
        self.selected <= 32
            && self.reasons.values().all(|n| (1..=32).contains(n))
            && self.reasons.values().sum::<u32>() == self.selected
            && s.expires_at.saturating_sub(s.observed_at) <= Preflight::TTL_SECONDS
    }

    pub(super) fn respond(&self, req: Request, reply: &mut Value) -> Result<(), Failure> {
        reply["mode"] = json!("capacity_snapshot");
        match req {
            Request::Capabilities {} => {
                reply["tools"] = json!(["hearth_capabilities", "hearth_get_capacity"])
            }
            Request::GetCapacity {} => {
                reply["capacity"] = json!(self);
                reply["confirmed_free_slots"] = json!(0);
                reply["reserved"] = json!(false);
                reply["exit_confirmed"] = Value::Null;
                reply["handback_confirmed"] = Value::Null;
                reply["next_action"] = json!(if self.selected == 0 {
                    "select_devices"
                } else {
                    "review_constraints"
                });
            }
            _ => return Err(Failure::Unavailable),
        }
        Ok(())
    }
}

pub(crate) fn handoff(
    query: CapacityQuery,
    profile: &str,
    out: &Path,
) -> Result<(Value, Vec<String>), Failure> {
    use crate::managed::read;
    let route = read::route(profile)?;
    let features = read::current(&route, Inspect::Capabilities {})?;
    if features.owner != query.owner
        || !matches!(
            features.data,
            Readout::Capabilities {
                capacity_version: 1,
                managed_submission: false,
                managed_intake: false
            }
        )
    {
        return Err(Failure::Unavailable);
    }
    let obs = read::current(
        &route,
        Inspect::Capacity {
            query: Box::new(query),
        },
    )?;
    if !obs.recent_capacity(Utc::now().timestamp_millis()) {
        return Err(Failure::Unavailable);
    }
    let Readout::Capacity { report } = obs.data else {
        return Err(Failure::InvalidResponse);
    };
    let counts = Counts::from_report(&report);
    let observed = obs.observed_at_ms / 1000;
    let expires = observed + Preflight::TTL_SECONDS;
    let mut lines = vec![
        format!(
            "Private capacity check at {}",
            read::timestamp(obs.observed_at_ms)
        ),
        format!(
            "{} selected. 0 confirmed free slots. No reservation or charge.",
            counts.selected
        ),
        "This check does not confirm execution exit or return.".into(),
    ];
    for row in &report.rows {
        lines.push(format!(
            "{}   generation {}   {}",
            row.target.id,
            row.target.generation,
            json!(row.reason)
                .as_str()
                .ok_or(Failure::InvalidResponse)?
                .replace('_', " ")
        ));
    }
    lines.push(format!(
        "Counts for one reader expire {}",
        read::timestamp(expires * 1000)
    ));
    Snapshot::save(Content::Capacity { counts }, observed, expires, out)?;
    Ok((
        json!({"ok":true,"scope":"capacity","observed_at_ms":obs.observed_at_ms,
        "expires_at":expires,"targets":report.rows,"confirmed_free_slots":0,"reserved":false,"charged":false}),
        lines,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::brief;

    #[test]
    fn expired_or_inconsistent_counts_never_describe_an_empty_selection() {
        for selected in [0, 1, 32] {
            let mut reasons = BTreeMap::new();
            if selected != 0 {
                reasons.insert(Constraint::ReservationUnverified, selected);
            }
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("counts");
            let now = Utc::now().timestamp();
            let counts = Counts { selected, reasons };
            Snapshot::save(Content::Capacity { counts }, now, now + 45, &file).unwrap();
            let mut s = Summary::read(&file).unwrap();
            let response = brief::read(Some(&s)).unwrap();
            assert_eq!(response["capacity"]["selected"], selected);
            assert_eq!(response["confirmed_free_slots"], 0);
            assert_eq!(response["reserved"], false);
            assert!(response["exit_confirmed"].is_null());
            assert!(
                brief::text(&response)
                    .unwrap()
                    .contains("0 confirmed free slots")
            );
            assert!(Request::GetSetup {}.respond(Some(&s)).is_err());
            assert!(s.check(now + 44));
            assert!(!s.check(now + 45));
            s.expires_at += 1;
            assert!(!s.check(now));
        }
        for (selected, n) in [(1, 0), (1, 2), (0, 1), (33, 33), (1, u32::MAX)] {
            let counts = Counts {
                selected,
                reasons: BTreeMap::from([(Constraint::Expired, n)]),
            };
            let now = Utc::now().timestamp();
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("invalid");
            assert!(Snapshot::save(Content::Capacity { counts }, now, now + 45, &file).is_err());
            assert!(!file.exists());
        }
    }
}
