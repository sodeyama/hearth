use super::*;
use crate::auth::{job_id, manifest_payload};
use hearth_core::{
    ArtifactSpec, AuditMethod, GenerationParams, MetadataSpec, WorkloadSpec,
    manifest::validate_experiment,
    models::scoring_price,
    names::{is_commit, is_file_path, is_repository},
    verify_signature,
};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Experiment<A = Audience> {
    api_version: String,
    kind: String,
    metadata: MetadataSpec,
    artifact: ArtifactSpec,
    workload: WorkloadSpec,
    scheduling: Schedule<A>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Schedule<A> {
    shard_size: u32,
    min_vram_gb: u32,
    ncu_per_shard: f64,
    spot_check_rate: f64,
    audit: AuditMethod,
    assignment: A,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Audience {
    mode: String,
    writers: Vec<Account>,
    #[serde(default)]
    score_guilds: Vec<Guild>,
    device_scope: String,
}

#[derive(Debug, Clone)]
pub struct ApprovedJob {
    job: String,
    digest: String,
    model: String,
    spec: Experiment,
    rollouts: u32,
}

fn public_inputs(workload: &WorkloadSpec) -> Option<()> {
    let model = workload.model_uri.strip_prefix("hf://")?;
    let (dataset, rest) = workload
        .dataset_uri
        .strip_prefix("hf://datasets/")?
        .split_once('@')?;
    let (revision, path) = rest.split_once('/')?;
    (is_repository(model)
        && is_commit(&workload.model_revision)
        && is_repository(dataset)
        && is_commit(revision)
        && is_file_path(path))
    .then_some(())
}

pub(super) mod approval;
mod preview;
pub(super) mod roster;
pub use preview::{Inventory, Preview};

impl<A: DeserializeOwned> Experiment<A> {
    fn common(raw: &str, requester: &Account) -> Option<(Self, u32)> {
        let home = &requester.guild.domain;
        if raw.len() > 64 * 1024 || !requester.valid() {
            return None;
        }
        let spec: Self = toml::from_str(raw).ok()?;
        let w = &spec.workload;
        let s = &spec.scheduling;
        if spec.api_version != "hearth/v1alpha2"
            || &spec.metadata.guild != home
            || !requester
                .member
                .rsplit_once('@')?
                .0
                .eq_ignore_ascii_case(&spec.metadata.author)
            || s.shard_size == 0
            || s.min_vram_gb == 0
            || !s.ncu_per_shard.is_finite()
            || s.ncu_per_shard <= 0.0
            || s.spot_check_rate != 1.0
            || s.audit != AuditMethod::Likelihood
            || w.primitive == hearth_core::WorkloadPrimitive::TrainLocalStep
            || !w.runtimes.iter().all(|v| runtime(v))
        {
            return None;
        }
        validate_experiment(&spec.kind, &spec.metadata, &spec.artifact, w).ok()?;
        public_inputs(w)?;
        let rollouts = GenerationParams::from_workload(w).ok()?.rollouts_per_prompt;
        s.shard_size.min(w.dataset_items).checked_mul(rollouts)?;
        Some((spec, rollouts))
    }
}

impl Experiment {
    fn check(raw: &str, requester: &Account) -> Option<(Self, u32)> {
        let (spec, rollouts) = Self::common(raw, requester)?;
        let a = &spec.scheduling.assignment;
        if a.mode != "named"
            || a.writers.as_slice() != std::slice::from_ref(requester)
            || !a.score_guilds.is_empty()
            || !digest(&a.device_scope)
        {
            return None;
        }
        Some((spec, rollouts))
    }
}

fn model_hash(w: &WorkloadSpec) -> String {
    let model = SigningPayload::new("hearth/managed/model/v1")
        .field(&w.model_uri)
        .field(&w.model_revision);
    sha256_hex(model.as_bytes())
}

impl ApprovedJob {
    pub fn verify(raw: &str, signature: &str, requester: &Account) -> Option<Self> {
        let home = &requester.guild.domain;
        if raw.len() > 64 * 1024 || !requester.valid() {
            return None;
        }
        verify_signature(&requester.key, &manifest_payload(home, raw), signature).ok()?;
        let (spec, rollouts) = Experiment::check(raw, requester)?;
        let model = model_hash(&spec.workload);
        Some(Self {
            job: job_id(home, &requester.member, raw),
            digest: sha256_hex(raw.as_bytes()),
            model,
            spec,
            rollouts,
        })
    }

    pub fn id(&self) -> &str {
        &self.job
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn model(&self) -> &str {
        &self.model
    }
    pub fn workload(&self) -> &WorkloadSpec {
        &self.spec.workload
    }
    pub fn requester(&self) -> &Account {
        &self.spec.scheduling.assignment.writers[0]
    }
    pub fn memory_gb(&self) -> u32 {
        self.spec.scheduling.min_vram_gb
    }
    pub fn shards(&self) -> u32 {
        self.workload()
            .dataset_items
            .div_ceil(self.spec.scheduling.shard_size)
    }
    pub fn writer_scope(&self, devices: &[Device], salt: &str) -> bool {
        scope(self.requester(), devices, salt).as_deref()
            == Some(&self.spec.scheduling.assignment.device_scope)
    }
    pub fn items(&self, shard: u32) -> Option<std::ops::Range<u32>> {
        let size = self.spec.scheduling.shard_size;
        let start = shard.checked_mul(size)?;
        let end = self
            .workload()
            .dataset_items
            .min(start.saturating_add(size));
        (start < end).then_some(start..end)
    }
    pub fn quote(&self, scored: Option<u32>) -> f64 {
        let s = &self.spec.scheduling;
        let count = s.shard_size.min(self.workload().dataset_items) * self.rollouts;
        scored.map_or(s.ncu_per_shard, |n| {
            scoring_price(s.ncu_per_shard, count, n)
        })
    }
    pub fn covers(&self, task: &Task) -> bool {
        let Some(range) = self.items(task.shard) else {
            return false;
        };
        let count = (range.end - range.start) * self.rollouts;
        let scored = (task.role == Role::Score).then_some(task.sample.len() as u32);
        task.job == self.job
            && task.manifest == self.digest
            && task.digest().is_some()
            && task.start == range.start
            && task.end == range.end
            && self.workload().runtimes.contains(&task.runtime)
            && task.dataset == self.workload().dataset_sha256
            && task.model == self.model
            && task.sample.iter().all(|i| *i < count)
            && task.pricing == 1
            && task.quote.to_bits() == self.quote(scored).to_bits()
    }
}
