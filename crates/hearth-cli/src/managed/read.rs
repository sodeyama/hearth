use super::*;
use hearth_cli::setup::owner::Route;
use hearth_client::managed::view::{Inspect, Observation, Page, Phase, Readout};

pub(crate) fn current(route: &Route, query: Inspect) -> Result<Observation, Failure> {
    if !query.valid() {
        return Err(Failure::Input);
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Failure::Offline)?;
    let _guard = rt.enter();
    let (before, client) = Route::current(&route.name).ok_or(Failure::Unavailable)?;
    if before != *route {
        return Err(Failure::Unavailable);
    }
    let result = rt.block_on(machine::bounded(client.inspect(query)))?;
    if Route::current(&route.name).is_none_or(|(after, _)| after != *route) {
        return Err(Failure::Unavailable);
    }
    Ok(result)
}

pub(crate) fn route(profile: &str) -> Result<Route, Failure> {
    Route::current(profile)
        .map(|(r, _)| r)
        .ok_or(Failure::Unavailable)
}

pub(super) fn inventory(profile: &str, dest: Option<&Path>) -> Output {
    let report = current(&route(profile)?, Inspect::Inventory)?;
    let Readout::Inventory { devices } = report.data else {
        return Err(Failure::InvalidResponse);
    };
    let mut lines = vec![
        "hearth   /   My devices   /   Private inventory".into(),
        format!(
            "{} registered for managed work   No confirmation of current availability",
            devices.len()
        ),
    ];
    let targets = devices
        .iter()
        .map(|d| {
            lines.push(format!(
                "{}    generation {}",
                d.target.id, d.target.generation
            ));
            &d.target
        })
        .collect::<Vec<_>>();
    let data = json!({"ok":true,"observed_at_ms":report.observed_at_ms,"targets":targets,
        "saved":dest.is_some(),"managed_intake":false});
    if let Some(path) = dest {
        let file = Inventory {
            version: 1,
            owner: report.owner,
            devices,
            salt: draft::reference()?,
            observed_at_ms: report.observed_at_ms,
        };
        let bytes = serde_json::to_vec(&file).map_err(|_| Failure::InvalidResponse)?;
        if !file.valid() || bytes.len() > 64 * 1024 {
            return Err(Failure::InvalidResponse);
        }
        draft::exclusive(path, &bytes).map_err(|_| Failure::Input)?;
        lines.push("Private inventory saved for this draft. Keep it with the owner.".into());
    }
    Ok((data, lines))
}

pub(crate) fn timestamp(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map_or_else(
        || ms.to_string(),
        |t| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    )
}

fn header(p: &Page, at: i64) -> Vec<String> {
    let c = p.counts;
    let received = c.pending_audit + c.audit_expired;
    let resolved = received + c.exhausted;
    let blocks = (u64::from(received) * 20 / u64::from(c.total)) as usize;
    let mut lines = vec![
        format!("hearth   /   Private experiment   /   {}", p.job),
        format!(
            "[{}{}] {}/{} received   {} awaiting audit   0 verified",
            "#".repeat(blocks),
            ".".repeat(20 - blocks),
            received,
            c.total,
            c.pending_audit
        ),
        format!(
            "{} queued   {} held   {} exhausted   0 NCU posted",
            c.open, c.held, c.exhausted
        ),
        format!(
            "As of {}   {}   {} authorized",
            timestamp(at),
            target_mode(p.targets.len()),
            p.targets.len()
        ),
        "A start report describes a past event. Current GPU use is unknown.".into(),
    ];
    if c.audit_expired > 0 {
        lines.push(format!(
            "{} unverified after audit expiry. Owner review required.",
            c.audit_expired
        ));
    }
    if c.exhausted > 0 {
        lines.push("Retry limit reached. Owner review required.".into());
    }
    if resolved < c.total && at >= p.order_expires_ms {
        lines.push("Order expired. No new grants. Owner review required.".into());
    }
    lines.push(
        "Held means assigned or awaiting return. It does not confirm a live GPU reservation."
            .into(),
    );
    lines.push(format!(
        "Shards {}..{} on this page   Counts cover all {} shards",
        p.from,
        p.rows.last().map_or(p.from, |r| r.shard),
        p.counts.total
    ));
    lines
}

fn phase(row: &hearth_client::managed::view::Row, expired: bool) -> &'static str {
    match row.phase {
        Phase::Waiting if expired => "Unassigned. Order expired",
        Phase::Retry if expired => "Returned. Order expired",
        Phase::Waiting => "Waiting for assignment",
        Phase::Retry => "Returned. Waiting to retry",
        Phase::Assigned => "Assigned. Start unknown",
        Phase::StartReported => "Start reported",
        Phase::AwaitingReturn if row.last.as_ref().is_some_and(|l| l.stop_requested) => {
            "Stop requested. Return pending"
        }
        Phase::AwaitingReturn => "Permit expired. Return pending",
        Phase::PendingAudit => "Awaiting independent audit",
        Phase::AuditExpired => "Audit expired. Unverified",
        Phase::Exhausted => "Retry limit. Unverified",
    }
}

pub(crate) fn placement(p: &Page, at: i64) -> Vec<String> {
    let mut lines = header(p, at);
    let expired = at >= p.order_expires_ms;
    lines.push("Last attempt by device on this page only".into());
    let mut unmapped = Vec::new();
    for row in &p.rows {
        if row.last.is_none() {
            unmapped.push(row.shard.to_string());
        }
    }
    if !unmapped.is_empty() {
        let note = if expired { "   Order expired" } else { "" };
        lines.push(format!("  Unassigned   #{}{note}", unmapped.join(", #")));
    }
    for target in &p.targets {
        lines.push(format!(
            "  +-- {}   generation {}",
            target.id, target.generation
        ));
        let mut any = false;
        for row in &p.rows {
            let Some(run) = row.last.as_ref().filter(|run| run.device == *target) else {
                continue;
            };
            any = true;
            lines.push(format!(
                "  |   +-- #{}  try {}   {}",
                row.shard,
                run.attempt,
                phase(row, expired)
            ));
            if let Some(r) = run.returned {
                lines.push(format!(
                    "  |       {:?}   return recorded {}",
                    r.ending,
                    timestamp(r.recorded_ms)
                ));
                if let Some(end) = r.audit_deadline_ms {
                    lines.push(format!("  |       Audit deadline {}", timestamp(end)));
                }
            }
        }
        if !any {
            lines.push("  |   No attempt on this page".into());
        }
    }
    lines
}

pub(crate) fn lines(p: &Page, at: i64) -> Vec<String> {
    let mut lines = header(p, at);
    for target in &p.targets {
        lines.push(format!(
            "  {}   generation {}",
            target.id, target.generation
        ));
    }
    lines.push(String::new());
    lines.push("Shard   Try   Last device                         Status".into());
    for row in &p.rows {
        let phase = phase(row, at >= p.order_expires_ms);
        if let Some(info) = &row.last {
            lines.push(format!(
                "{:<7} {:<5} {:<35} {}",
                row.shard, info.attempt, info.device.id, phase
            ));
            lines.push(format!(
                "  Generation {}   assigned {}",
                info.device.generation,
                timestamp(info.assigned_ms)
            ));
            if let Some(s) = info.start {
                lines.push(format!(
                    "  Started {}   observed {}",
                    timestamp(s.started_ms),
                    timestamp(s.recorded_ms)
                ));
            }
            if let Some(t) = info.returned {
                lines.push(format!(
                    "  {:?}   return recorded {}",
                    t.ending,
                    timestamp(t.recorded_ms)
                ));
                if let Some(end) = t.audit_deadline_ms {
                    lines.push(format!("  Audit deadline {}", timestamp(end)));
                }
            } else {
                lines.push(format!(
                    "  Permit ends {}",
                    timestamp(info.permit_expires_ms)
                ));
            }
        } else {
            lines.push(format!("{:<7} {:<5} {:<35} {}", row.shard, "-", "-", phase));
        }
    }
    if let Some(next) = p.next() {
        lines.push(format!("Next page   --from {next}"));
    }
    lines
}

pub(super) fn status(profile: &str, job: String, from: u32) -> Output {
    let report = current(&route(profile)?, Inspect::Status { job, from })?;
    let Readout::Status { page } = report.data else {
        return Err(Failure::InvalidResponse);
    };
    let at = report.observed_at_ms;
    let data = json!({"ok":true,"as_of_ms":at,"page":page,"next":page.next(),"managed_intake":false,
        "posted_ncu":0,"verified":0});
    Ok((data, lines(&page, at)))
}
#[cfg(test)]
mod tests {
    use super::*;
    use hearth_client::{
        device::Target,
        managed::view::{Row, RunInfo, StartTime, Totals},
    };

    #[test]
    fn assigned_and_started_are_separate_reasons_in_the_owner_view() {
        let target = Target {
            id: "ab".repeat(16),
            generation: 2,
        };
        let last = RunInfo {
            attempt: 2,
            device: target.clone(),
            assigned_ms: 1,
            permit_expires_ms: 60_001,
            start: None,
            stop_requested: false,
            returned: None,
        };
        let mut p = Page {
            job: "ac".repeat(16),
            from: 0,
            targets: vec![target],
            order_expires_ms: 90_001,
            counts: Totals {
                held: 1,
                total: 1,
                ..Totals::default()
            },
            rows: vec![Row {
                shard: 0,
                phase: Phase::Assigned,
                last: Some(last),
            }],
        };
        assert!(p.valid(10));
        let root = tempfile::tempdir().unwrap();
        let export = |n: &str| {
            let file = root.path().join(n);
            let now = chrono::Utc::now().timestamp_millis();
            let mut view = p.clone();
            view.rows[0].phase = Phase::AwaitingReturn;
            assert!(crate::agent::managed_handoff(&view, now - 60_000, &file).is_err());
            crate::agent::managed_handoff(&view, now, &file).unwrap();
            assert!(crate::agent::managed_handoff(&view, now, &file).is_err());
            let body = std::fs::read_to_string(file).unwrap();
            assert!(!body.contains(&view.job) && !body.contains(&view.targets[0].id));
            let data: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(data["job"]["open"], 1);
            assert_eq!(data["job"]["verified"], 0);
            assert_eq!(data["job"]["next"], "owner_review");
            assert!(data["job"].get("device").is_none());
            assert!(data.get("proposal").is_none());
            data["job"]["job_id"].clone()
        };
        assert_ne!(export("first"), export("second"));
        let mut fresh = p.clone();
        let now = chrono::Utc::now().timestamp_millis();
        fresh.order_expires_ms = now + 60_000;
        fresh.rows[0].phase = Phase::AwaitingReturn;
        let file = root.path().join("current");
        crate::agent::managed_handoff(&fresh, now, &file).unwrap();
        let data: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        assert_eq!(data["job"]["next"], "wait");
        let first = lines(&p, 10).join("\n");
        assert!(first.contains("Assigned. Start unknown"));
        assert!(!first.contains("Started ") && !first.to_lowercase().contains("running"));
        let row = &mut p.rows[0];
        row.phase = Phase::StartReported;
        row.last.as_mut().unwrap().start = Some(StartTime {
            started_ms: 10,
            recorded_ms: 11,
        });
        assert!(p.valid(12));
        let next = lines(&p, 12).join("\n");
        assert!(next.contains("Start reported") && next.contains(&timestamp(11)));
        assert!(!next.to_lowercase().contains("running"));
        let mut map = p.clone();
        map.counts.total = 2;
        map.counts.open = 1;
        map.rows.push(Row {
            shard: 1,
            phase: Phase::Waiting,
            last: None,
        });
        let other = Target {
            id: "bc".repeat(16),
            generation: 5,
        };
        map.targets.push(other.clone());
        assert!(map.valid(12));
        let diagram = placement(&map, 12).join("\n");
        for detail in [
            map.targets[0].id.as_str(),
            other.id.as_str(),
            "generation 2",
            "generation 5",
            "No attempt on this page",
            "Unassigned   #1",
            "#0  try 2   Start reported",
            "Shards 0..1",
            "0 verified",
        ] {
            assert!(diagram.contains(detail), "{diagram}");
        }
        assert!(!diagram.to_lowercase().contains("running"));
        assert_eq!(diagram.matches("#0 ").count(), 1);
        map.rows[0].phase = Phase::AwaitingReturn;
        map.rows[0].last.as_mut().unwrap().stop_requested = true;
        assert!(map.valid(12));
        for lines in [lines(&map, 12), placement(&map, 12)] {
            assert!(lines.join("\n").contains("Stop requested. Return pending"));
            assert!(!lines.join("\n").contains("return recorded"));
        }
        map.from = 1;
        map.rows.remove(0);
        assert!(map.valid(12));
        let next = placement(&map, 12).join("\n");
        assert!(next.contains("Shards 1..1") && next.contains("1 held") && !next.contains("#0 "));
        p.rows[0].phase = Phase::AwaitingReturn;
        assert!(p.valid(60_001));
        assert!(
            lines(&p, 60_001)
                .join("\n")
                .contains("Permit expired. Return pending")
        );
    }
}
