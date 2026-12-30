use super::*;
use hearth_core::models::LikelihoodEstimate;

const MARKER: &str = "\"@owner_devices@\"";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Inventory {
    pub version: u32,
    pub owner: Account,
    pub observed_at_ms: i64,
    pub devices: Vec<Device>,
    pub salt: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Preview {
    pub job: String,
    pub manifest_sha256: String,
    pub device_scope: String,
    pub owner: Account,
    pub selected: Vec<Device>,
    pub workload: WorkloadSpec,
    pub license: String,
    pub artifact: ArtifactSpec,
    pub shard_size: u32,
    pub min_vram_gb: u32,
    pub ncu_per_shard: f64,
    pub rollouts_per_prompt: u32,
    pub quote: LikelihoodEstimate,
}

impl Inventory {
    pub fn valid(&self) -> bool {
        self.version == 1
            && self.observed_at_ms > 0
            && self.owner.valid()
            && id(&self.salt)
            && self.salt != "0".repeat(32)
            && Self::valid_devices(&self.owner, &self.devices)
    }

    pub(crate) fn valid_devices(owner: &Account, devices: &[Device]) -> bool {
        devices.len() <= crate::device::MAX_DEVICES
            && devices.iter().enumerate().all(|(i, d)| {
                d.valid(owner)
                    && devices[..i].iter().all(|other| {
                        other.target.id < d.target.id
                            && other.pairing != d.pairing
                            && other.execution != d.execution
                    })
            })
    }

    fn template(&self, raw: &str) -> Option<()> {
        if !self.valid() || raw.len() > 64 * 1024 || raw.matches(MARKER).count() != 1 {
            return None;
        }
        let draft: Experiment = toml::from_str(raw).ok()?;
        (draft.scheduling.assignment.device_scope == "@owner_devices@").then_some(())
    }

    pub fn capacity(&self, template: &str, chosen: &[String]) -> Option<view::CapacityQuery> {
        let (devices, w, memory_gib) = if chosen.is_empty() {
            self.template(template)?;
            let raw = template.replacen(MARKER, &format!("\"{}\"", "0".repeat(64)), 1);
            let (spec, _) = Experiment::check(&raw, &self.owner)?;
            (vec![], spec.workload, spec.scheduling.min_vram_gb)
        } else {
            let p = self.preview(template, chosen)?;
            (p.selected, p.workload, p.min_vram_gb)
        };
        let query = view::CapacityQuery {
            owner: self.owner.clone(),
            devices,
            primitive: w.primitive,
            model: model_hash(&w),
            runtimes: w.runtimes,
            memory_gib,
        };
        query.valid().then_some(query)
    }

    pub fn preview(&self, template: &str, chosen: &[String]) -> Option<Preview> {
        self.template(template)?;
        if !(1..=MAX_DEVICES).contains(&chosen.len()) {
            return None;
        }
        let selected: Vec<_> = self
            .devices
            .iter()
            .filter(|d| chosen.contains(&d.target.id))
            .cloned()
            .collect();
        if selected.len() != chosen.len() {
            return None;
        }
        let commitment = scope(&self.owner, &selected, &self.salt)?;
        let raw = template.replacen(MARKER, &format!("\"{commitment}\""), 1);
        let (spec, rollouts) = Experiment::check(&raw, &self.owner)?;
        let s = spec.scheduling;
        if s.assignment.device_scope != commitment {
            return None;
        }
        let quote = LikelihoodEstimate::all_shards(
            spec.workload.dataset_items,
            s.shard_size,
            rollouts,
            s.ncu_per_shard,
        )?;
        Some(Preview {
            job: job_id(&self.owner.guild.domain, &self.owner.member, &raw),
            manifest_sha256: sha256_hex(raw.as_bytes()),
            device_scope: commitment,
            owner: self.owner.clone(),
            selected,
            workload: spec.workload,
            license: spec.metadata.license,
            artifact: spec.artifact,
            shard_size: s.shard_size,
            min_vram_gb: s.min_vram_gb,
            ncu_per_shard: s.ncu_per_shard,
            rollouts_per_prompt: rollouts,
            quote,
        })
    }
}
