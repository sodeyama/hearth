use super::*;
use hearth_core::models::LikelihoodEstimate;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Named,
    Automatic,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Roster {
    pub mode: Mode,
    pub writers: Vec<Account>,
    #[serde(default)]
    pub score_guilds: Vec<Guild>,
}

impl Roster {
    fn operators(&self, requester: &Account) -> Option<Vec<Guild>> {
        if !requester.valid()
            || !(1..=32).contains(&self.writers.len())
            || (self.mode == Mode::Named && self.writers.len() != 1)
            || self.score_guilds.len() > 8
        {
            return None;
        }
        let mut people = vec![requester];
        for writer in &self.writers {
            if !writer.valid() {
                return None;
            }
            let handle = writer.member.split_once('@')?.0;
            for prior in &people {
                if prior.key == writer.key
                    || prior.member.split_once('@')?.0.eq_ignore_ascii_case(handle)
                {
                    return None;
                }
            }
            people.push(writer);
        }
        if self
            .score_guilds
            .iter()
            .enumerate()
            .any(|(i, g)| g.domain == requester.guild.domain || self.score_guilds[..i].contains(g))
        {
            return None;
        }
        let mut pins: Vec<Guild> = Vec::new();
        for g in people.iter().map(|a| &a.guild).chain(&self.score_guilds) {
            if !g.valid() || people.iter().any(|a| a.key == g.key) {
                return None;
            }
            if pins.contains(g) {
                continue;
            }
            if pins.iter().any(|p| p.domain == g.domain || p.key == g.key) {
                return None;
            }
            pins.push(g.clone());
        }
        Some(pins)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub requester: Account,
    pub job: String,
    pub manifest_sha256: String,
}

impl Record for Review {
    fn payload(&self) -> SigningPayload {
        self.requester
            .fields(SigningPayload::new("hearth/scoped/review/v1"))
            .field(&self.job)
            .field(&self.manifest_sha256)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ScopeDraft {
    pub review: Review,
    pub metadata: MetadataSpec,
    pub assignment: Roster,
    pub operators: Vec<Guild>,
    pub workload: WorkloadSpec,
    pub artifact: ArtifactSpec,
    pub shard_size: u32,
    pub min_vram_gb: u32,
    pub ncu_per_shard: f64,
    pub rollouts_per_prompt: u32,
    pub quote: LikelihoodEstimate,
}

impl ScopeDraft {
    pub fn preview(raw: &str, requester: &Account) -> Option<Self> {
        let (spec, rollouts) = Experiment::<Roster>::common(raw, requester)?;
        let s = spec.scheduling;
        let operators = s.assignment.operators(requester)?;
        let quote = LikelihoodEstimate::all_shards(
            spec.workload.dataset_items,
            s.shard_size,
            rollouts,
            s.ncu_per_shard,
        )?;
        if !quote.estimated_ncu.is_finite() {
            return None;
        }
        Some(Self {
            review: Review {
                requester: requester.clone(),
                job: job_id(&requester.guild.domain, &requester.member, raw),
                manifest_sha256: sha256_hex(raw.as_bytes()),
            },
            metadata: spec.metadata,
            assignment: s.assignment,
            operators,
            workload: spec.workload,
            artifact: spec.artifact,
            shard_size: s.shard_size,
            min_vram_gb: s.min_vram_gb,
            ncu_per_shard: s.ncu_per_shard,
            rollouts_per_prompt: rollouts,
            quote,
        })
    }
}
