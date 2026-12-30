use super::*;
use hearth_client::{auth::sha256_hex, managed::view::Page};

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Counts {
    total: u32,
    queued: u32,
    held: u32,
    pending_audit: u32,
    exhausted: u32,
    order_expired: bool,
}

impl Counts {
    pub(super) fn valid(&self) -> bool {
        self.total > 0
            && self
                .queued
                .checked_add(self.held)
                .and_then(|v| v.checked_add(self.pending_audit))
                .and_then(|v| v.checked_add(self.exhausted))
                == Some(self.total)
    }

    fn next(&self) -> &'static str {
        if self.exhausted > 0 || self.order_expired && (self.queued > 0 || self.held > 0) {
            "owner_review"
        } else if self.pending_audit == self.total {
            "await_audit"
        } else {
            "wait"
        }
    }

    pub(super) fn respond(
        &self,
        reference: &str,
        req: Request,
        reply: &mut Value,
    ) -> Result<(), Failure> {
        reply["mode"] = "managed_progress".into();
        let job = json!({
            "job_id":reference,"total":self.total,"queued":self.queued,"held":self.held,
            "open":self.total-self.exhausted,"received":self.pending_audit,
            "pending_audit":self.pending_audit,"failed":self.exhausted,"exhausted":self.exhausted,
            "verified":0,"audited":0,
            "settled":false,"published":false,"artifact_ready":false,"order_expired":self.order_expired,
            "next": self.next()
        });
        let bytes = serde_json::to_vec(&job).map_err(|_| Failure::InvalidResponse)?;
        let current = sha256_hex(&bytes)[..32].to_owned();
        match req {
            Request::Capabilities {} => {
                reply["tools"] = json!([
                    "hearth_capabilities",
                    "hearth_list_jobs",
                    "hearth_get_job",
                    "hearth_changes"
                ]);
                return Ok(());
            }
            Request::ListJobs {} => reply["jobs"] = json!([job]),
            Request::GetJob { job_id } if job_id == reference => reply["job"] = job,
            Request::Changes { job_id, cursor }
                if job_id == reference && is_lower_hex(&cursor, 32) =>
            {
                reply["changed"] = (cursor != current).into();
                if cursor != current {
                    reply["job"] = job;
                }
            }
            _ => return Err(Failure::Unavailable),
        }
        reply["cursor"] = current.into();
        Ok(())
    }
}

pub(crate) fn handoff(page: &Page, observed: i64, out: &Path) -> Result<i64, Failure> {
    let now = Utc::now().timestamp_millis();
    let observed_at = crate::agent::summary::observed_second(page, observed, now)?;
    let expires_at = observed_at + draft::TTL;
    let c = page.counts;
    let counts = Counts {
        total: c.total,
        queued: c.open,
        held: c.held,
        pending_audit: c.pending_audit,
        exhausted: c.exhausted,
        order_expired: observed >= page.order_expires_ms,
    };
    Snapshot::save(
        Content::ManagedProgress { counts },
        observed_at,
        expires_at,
        out,
    )?;
    Ok(expires_at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_client::{
        device::Target,
        managed::view::{Phase, Row, Totals},
    };
    #[test]
    fn no_row_or_private_identity_leaves_the_owner_snapshot() {
        let now = Utc::now().timestamp_millis();
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("report");
        let p = Page {
            from: 64,
            job: "a7".repeat(16),
            order_expires_ms: now - 1,
            counts: Totals {
                total: 65,
                open: 2,
                held: 3,
                pending_audit: 60,
                exhausted: 0,
            },
            targets: vec![Target {
                id: "cb".repeat(16),
                generation: 7,
            }],
            rows: vec![Row {
                shard: 64,
                phase: Phase::Waiting,
                last: None,
            }],
        };
        for skew in [-10_000, 10_000, -10_001, 10_001] {
            assert_eq!(
                crate::agent::summary::observed_second(&p, now, now + skew).is_ok(),
                skew.abs() <= 10_000
            );
        }
        let basic = dir.path().join("basic");
        crate::agent::managed_handoff(&p, now, &basic).unwrap();
        let legacy = Summary::read(&basic).unwrap();
        let old = Request::ListJobs {}.respond(Some(&legacy)).unwrap();
        assert_eq!(old["jobs"][0]["next"], "owner_review");
        for skew in [-20_000, 20_000] {
            assert!(handoff(&p, now + skew, &out).is_err());
            assert!(!out.exists());
        }
        let expires = handoff(&p, now, &out).unwrap();
        assert!(handoff(&p, now, &out).is_err());
        let raw = std::fs::read_to_string(&out).unwrap();
        for text in [
            &p.job,
            &p.targets[0].id,
            "shard",
            "targets",
            "generation",
            "rows",
            "last",
        ] {
            assert!(!raw.contains(text));
        }
        let summary = Summary::read(&out).unwrap();
        assert!(!summary.check(expires));
        let read = |req: Request| req.respond(Some(&summary));
        let result = read(Request::ListJobs {}).unwrap();
        let job = &result["jobs"][0];
        assert_eq!(job["next"], "owner_review");
        assert_eq!(job["open"], 65);
        assert_eq!(job["received"], 60);
        assert_eq!(job["held"], 3);
        for lines in [
            crate::managed::read::lines(&p, now),
            crate::managed::read::placement(&p, now),
        ] {
            let view = lines.join("\n");
            assert!(view.contains(&crate::managed::read::timestamp(now)));
            assert!(view.contains(&format!("{}/{} received", job["received"], job["total"])));
            assert!(view.contains(&format!(
                "{} queued   {} held   {} exhausted",
                job["queued"], job["held"], job["exhausted"]
            )));
            assert!(view.contains(&format!("{} verified", job["verified"])));
        }
        assert_eq!(job["verified"], 0);
        assert_eq!(job["settled"], false);
        assert_eq!(job["published"], false);
        let job_id = job["job_id"].as_str().unwrap().to_owned();
        assert_eq!(
            read(Request::GetJob {
                job_id: job_id.clone()
            })
            .unwrap()["job"],
            *job
        );
        assert!(read(Request::GetJob { job_id: p.job }).is_err());
        assert!(read(Request::GetCapacity {}).is_err());
        let change = |c: &str| {
            read(Request::Changes {
                job_id: job_id.clone(),
                cursor: c.to_owned(),
            })
        };
        let same = change(result["cursor"].as_str().unwrap()).unwrap();
        assert_eq!(same["changed"], false);
        assert!(same.get("job").is_none());
        assert_eq!(change(&"b1".repeat(16)).unwrap()["job"], *job);
        assert!(change("bad").is_err());
        let mut wire: Value = serde_json::from_str(&raw).unwrap();
        for (key, value) in [
            ("queued", json!(u32::MAX)),
            ("total", json!(64)),
            ("verified", json!(60)),
            ("output", json!("opaque")),
        ] {
            wire["planning"]["content"]["counts"][key] = value;
            assert!(Summary::decode(wire.to_string().as_bytes()).is_err());
            wire = serde_json::from_str(&raw).unwrap();
        }
    }
    #[test]
    fn only_receipts_count_and_pending_is_unverified() {
        let mut c = Counts {
            total: 4,
            queued: 0,
            held: 0,
            pending_audit: 4,
            exhausted: 0,
            order_expired: true,
        };
        assert!(c.valid());
        assert_eq!(c.next(), "await_audit");
        c.pending_audit = 3;
        c.exhausted = 1;
        assert!(c.valid());
        assert_eq!(c.next(), "owner_review");
        c.exhausted = 0;
        c.held = 1;
        assert_eq!(c.next(), "owner_review");
        c.order_expired = false;
        assert_eq!(c.next(), "wait");
        c.held = 0;
        c.pending_audit = 0;
        c.total = 0;
        assert!(!c.valid());
    }
}
