use super::*;
use crate::setup::settings::Profile;
use hearth_client::managed::{Host, Policy, Role};
use hearth_daemon::{MlxRuntime, VllmRuntime};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Thermal {
    Nominal,
    Fair,
    Serious,
    Critical,
}

#[derive(Clone, Copy)]
pub struct Conditions<'a> {
    pub measured: Sample,
    pub expires_ms: i64,
    pub idle: Option<bool>,
    pub external_power: Option<bool>,
    pub thermal: Option<Thermal>,
    pub load_percent: Option<u8>,
    pub available_mib: Option<u64>,
    pub installed: Option<&'a str>,
    pub other_slots: Option<u32>,
}

#[derive(Clone, Copy)]
pub struct Selection<'a> {
    pub pin: &'a Host,
    pub terms: &'a Policy,
    pub digest: &'a str,
    pub profile_revision: u32,
    pub access: Access,
}

impl Selection<'_> {
    pub fn fits(&self, profile: &Profile, revision: u32, pool: Pool) -> bool {
        let p = self.terms;
        let mode = match self.access {
            Access::Shared { .. } => "external",
            Access::Dedicated => "dedicated",
        };
        let contains = |name: &str, value: &str| {
            profile
                .get(name)
                .as_array()
                .is_some_and(|values| values.iter().any(|s| s == value))
        };
        pool.valid()
            && pool.access == self.access
            && profile.validate().is_ok()
            && revision > 0
            && revision == self.profile_revision
            && p.role == Role::Generate
            && p.digest().as_deref() == Some(self.digest)
            && p.host == *self.pin
            && self.pin.pool == hex::encode(pool.physical)
            && self
                .pin
                .enforcer
                .strip_prefix("ed25519:")
                .is_some_and(|k| k == hex::encode(pool.enforcer))
            && profile.get("worker.reservation") == mode
            && profile.get("worker.slots") == 1
            && contains("worker.recipients", &p.requester.member)
            && contains("worker.primitives", p.primitive.as_str())
            && (p.runtime == MlxRuntime::reference() || p.runtime == VllmRuntime::reference())
            && profile
                .get("worker.runtimes")
                .as_array()
                .is_some_and(|rows| rows.iter().any(|r| r["reference"] == p.runtime))
            && profile
                .get("worker.vram_gb")
                .as_u64()
                .is_some_and(|n| n >= u64::from(p.memory_gib))
            && profile
                .get("worker.memory_budget_mib")
                .as_u64()
                .is_some_and(|n| n >= u64::from(p.memory_gib) * 1024)
    }
}

impl Conditions<'_> {
    fn sample_deadline(&self, profile: &Profile, p: &Policy, at: Sample) -> Option<i64> {
        let threshold = match profile.get("worker.thermal_stop").as_str()? {
            "fair" => Thermal::Fair,
            "serious" => Thermal::Serious,
            _ => return None,
        };
        let m = self.measured;
        let first = m.unix_ms.checked_sub(i64::from(m.error_ms))?;
        let earliest = at.unix_ms.checked_sub(i64::from(at.error_ms))?;
        let latest = at.unix_ms.checked_add(i64::from(at.error_ms))?;
        let until = self.expires_ms.min(p.ends);
        if !at.follows(m)
            || first < p.begins
            || earliest < p.begins
            || latest >= until
            || self.expires_ms > first.checked_add(1000)?
            || self.other_slots? != 0
            || self.installed? != p.runtime
            || self.available_mib? < u64::from(p.memory_gib) * 1024
            || profile.get("worker.ac_only").as_bool()? && !self.external_power?
            || profile.get("worker.idle_only").as_bool()? && !self.idle?
            || self.thermal? >= threshold
            || u64::from(self.load_percent?) >= profile.get("worker.load_limit").as_u64()?
        {
            return None;
        }
        Some(until)
    }
}

#[derive(Clone, Copy)]
pub struct WorkerCheck<'a> {
    pub selection: Selection<'a>,
    pub profile: &'a Profile,
    pub revision: u32,
    pub conditions: Conditions<'a>,
    pub active: Option<&'a Target>,
    pub at: Sample,
}

impl Book {
    pub fn worker_conditions_through(&mut self, check: &WorkerCheck<'_>) -> Result<i64> {
        let s = check.selection;
        let p = s.terms;
        let at = check.at;
        if !s.fits(check.profile, check.revision, self.pool)
            || check.active.is_some_and(|t| {
                let r = &t.reservation;
                Some(r.holder) != Holder::from_host(s.pin)
                    || r.begins_ms < p.begins
                    || r.ends_ms > p.ends
            })
        {
            return Err(Fault::Unavailable);
        }
        let until = check
            .conditions
            .sample_deadline(check.profile, p, at)
            .ok_or(Fault::Unavailable)?;
        let limit = self.worker_time(check.profile, at, check.active.map(|t| &t.reservation))?;
        if let Some(t) = check.active
            && self.target(&t.reservation)? != *t
        {
            return Err(Fault::Conflict);
        }
        Ok(until.min(limit.until_ms))
    }
}
