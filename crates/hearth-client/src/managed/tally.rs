use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Counts {
    pub total: usize,
    pub intake_closed: usize,
    pub execution_confirmed: usize,
    pub interruption_pending: usize,
    pub exit_unconfirmed: usize,
    pub idle: usize,
    pub handback_confirmed: usize,
}

impl Counts {
    pub fn consistent(&self) -> bool {
        let Some(pending) = self
            .execution_confirmed
            .checked_add(self.interruption_pending)
        else {
            return false;
        };
        Self::control_only(self.intake_closed, self.total).is_some()
            && pending <= self.intake_closed
            && pending.checked_add(self.exit_unconfirmed) == Some(self.total)
            && self
                .idle
                .checked_add(self.handback_confirmed)
                .is_some_and(|n| n <= self.execution_confirmed)
    }

    pub fn control_only(acknowledged: usize, total: usize) -> Option<Self> {
        if total == 0 || acknowledged > total || total > crate::device::MAX_DEVICES {
            return None;
        }
        Some(Self {
            total,
            intake_closed: acknowledged,
            execution_confirmed: 0,
            interruption_pending: 0,
            exit_unconfirmed: total,
            idle: 0,
            handback_confirmed: 0,
        })
    }
}

pub struct StopSet {
    stopped_at: i64,
    entries: Vec<Entry>,
}

struct Entry {
    expected: Barrier,
    local_floor: u32,
    closed: bool,
    reports: Vec<Proof>,
}

impl Entry {
    fn next(&self, p: &Proof) -> bool {
        let Some(last) = self.reports.last() else {
            return true;
        };
        let r = &p.report.body;
        let prev = &last.report.body;
        p.seal.body.issued >= last.seal.body.issued
            && r.observed >= prev.observed
            && r.local_barrier >= prev.local_barrier
            && match prev.stage {
                Stage::Exited => r.stage == Stage::Returned && prev.exit == r.exit,
                Stage::Idle | Stage::Returned => false,
                Stage::Interrupting => r.stage != Stage::Interrupting,
                Stage::Uncertain => {
                    matches!(r.stage, Stage::Exited | Stage::Returned | Stage::Idle)
                }
            }
    }
}

impl StopSet {
    pub fn freeze(stopped_at: i64, targets: Vec<(Barrier, u32)>) -> Option<Self> {
        Counts::control_only(0, targets.len())?;
        let first = &targets[0].0;
        if stopped_at <= 0 {
            return None;
        }
        for (i, (b, _)) in targets.iter().enumerate() {
            b.digest()?;
            if b.host.owner != first.host.owner
                || b.request != first.request
                || b.revision != first.revision
                || b.mode != first.mode
                || targets[..i].iter().any(|(p, _)| {
                    let (a, d) = (&p.host, &b.host);
                    a.device.target.id == d.device.target.id
                        || a.device.execution == d.device.execution
                        || a.device.execution == d.enforcer
                        || a.enforcer == d.device.execution
                        || a.enforcer == d.enforcer
                        || a.pool == d.pool
                        || a.instance == d.instance
                        || a.device.pairing == d.device.pairing
                        || (b.attempt > 0 && (b.grant == p.grant || b.reservation == p.reservation))
                })
            {
                return None;
            }
        }
        let entries = targets
            .into_iter()
            .map(|(expected, local_floor)| Entry {
                expected,
                local_floor,
                closed: false,
                reports: vec![],
            })
            .collect();
        Some(Self {
            stopped_at,
            entries,
        })
    }

    pub fn observe(
        &mut self,
        device: &crate::device::Device,
        proof: Option<Proof>,
        now: i64,
    ) -> bool {
        let Some(e) = self
            .entries
            .iter_mut()
            .find(|e| e.expected.host.device.target == device.target)
        else {
            return false;
        };
        if e.expected.host.device.pairing != device.fingerprint
            || device.closed_through > device.stop_revision
            || device.stop_revision < e.expected.revision
            || now < self.stopped_at
        {
            return false;
        }
        let closed = device.closed_through >= e.expected.revision;
        if let Some(p) = proof {
            if p.stage(
                &e.expected,
                e.local_floor,
                device.closed_through,
                self.stopped_at,
                now,
            )
            .is_none()
            {
                return false;
            }
            if !e.reports.contains(&p) {
                if !e.next(&p) {
                    return false;
                }
                e.reports.push(p);
            }
        }
        e.closed |= closed;
        true
    }

    pub fn counts(&self) -> Counts {
        let mut c = Counts::control_only(0, self.entries.len()).expect("frozen stop targets");
        for e in &self.entries {
            c.intake_closed += usize::from(e.closed);
            let Some(p) = e.reports.last() else { continue };
            match p.report.body.stage {
                Stage::Interrupting => c.interruption_pending += 1,
                Stage::Uncertain => continue,
                stage => {
                    c.execution_confirmed += 1;
                    c.idle += usize::from(stage == Stage::Idle);
                    c.handback_confirmed += usize::from(stage == Stage::Returned);
                }
            }
            c.exit_unconfirmed -= 1;
        }
        c
    }
}
