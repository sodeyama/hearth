use super::*;
use crate::device::Device as Registered;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopStamp {
    pub stopped_ms: i64,
    targets: Vec<(String, u32)>,
}

impl Record for StopStamp {
    fn payload(&self) -> SigningPayload {
        let mut payload = SigningPayload::new("hearth/managed/stop-set/v1")
            .field(self.stopped_ms.to_be_bytes())
            .field((self.targets.len() as u32).to_be_bytes());
        for (reference, floor) in &self.targets {
            payload = payload.field(reference).field(floor.to_be_bytes());
        }
        payload
    }
}

impl StopStamp {
    pub fn capture(stopped_ms: i64, barriers: &[(Barrier, u32)]) -> Option<Self> {
        Counts::control_only(0, barriers.len())?;
        if barriers
            .windows(2)
            .any(|p| p[0].0.host.device.target.id >= p[1].0.host.device.target.id)
            || barriers.first()?.0.mode != Kind::Intake
        {
            return None;
        }
        StopSet::freeze(stopped_ms, barriers.to_vec())?;
        let targets = barriers
            .iter()
            .map(|(b, floor)| Some((b.digest()?, *floor)))
            .collect::<Option<_>>()?;
        Some(Self {
            stopped_ms,
            targets,
        })
    }
}

impl Signed<StopStamp> {
    pub fn open_set(
        &self,
        owner: &Account,
        request: &str,
        revision: u32,
        barriers: &[(Barrier, u32)],
        rows: &[Registered],
        now: i64,
    ) -> Option<StopSet> {
        let stopped = self.body.stopped_ms;
        let first = &barriers.first()?.0;
        if barriers.len() != rows.len()
            || stopped > now
            || &first.host.owner != owner
            || first.request != request
            || first.revision != revision
            || self.body != StopStamp::capture(stopped, barriers)?
            || !self.authentic(&owner.guild.key)
        {
            return None;
        }
        let mut set = StopSet::freeze(stopped, barriers.to_vec())?;
        for ((b, _), row) in barriers.iter().zip(rows) {
            if row.target != b.host.device.target
                || row.registered_at <= 0
                || row.registered_at > stopped / 1000
                || row.revoked_at.is_some_and(|v| v < stopped / 1000)
                || !set.observe(row, None, now)
            {
                return None;
            }
        }
        Some(set)
    }
}
