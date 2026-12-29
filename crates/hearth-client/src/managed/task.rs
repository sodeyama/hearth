use super::*;
use crate::api::MAX_OUTPUT_BYTES;
use hearth_core::{RESULT_RULES, Score, sample::most_to_score};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub job: String,
    pub manifest: String,
    pub shard: u32,
    pub role: Role,
    pub slot: String,
    pub start: u32,
    pub end: u32,
    pub runtime: String,
    pub dataset: String,
    pub model: String,
    pub max_output_bytes: u32,
    pub rules: u32,
    pub audit: String,
    pub pricing: u32,
    pub quote: f64,
    pub writer_output: String,
    pub sample: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commitment {
    task: String,
    digest: String,
    bytes: u32,
}

impl OwnerRun<'_> {
    pub fn accepted_start(
        &self,
        proof: &WritingProof,
        receipt: &Signed<Accepted>,
    ) -> Option<StartReport> {
        let task = &self.reply.award.as_ref()?.task;
        let delivery = &proof.delivery.body;
        let historical = Commitment {
            task: task.digest()?,
            digest: delivery.result.clone(),
            bytes: delivery.bytes,
        };
        self.confirms(proof, &historical, receipt)
            .then(|| proof.start())
    }
}

impl Commitment {
    pub fn task(&self) -> &str {
        &self.task
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn bytes(&self) -> u32 {
        self.bytes
    }
}

impl Task {
    pub fn digest(&self) -> Option<String> {
        if !id(&self.job)
            || !digest(&self.manifest)
            || !id(&self.slot)
            || self.start >= self.end
            || !runtime(&self.runtime)
            || !digest(&self.dataset)
            || !digest(&self.model)
            || !(1..=MAX_OUTPUT_BYTES).contains(&(self.max_output_bytes as usize))
            || self.rules != RESULT_RULES
            || self.audit != "likelihood"
            || self.pricing == 0
            || !self.quote.is_finite()
            || self.quote <= 0.0
        {
            return None;
        }
        match self.role {
            Role::Generate if !self.writer_output.is_empty() || !self.sample.is_empty() => {
                return None;
            }
            Role::Score
                if !digest(&self.writer_output)
                    || !(1..=most_to_score(u32::MAX) as usize).contains(&self.sample.len())
                    || !self.sample.windows(2).all(|s| s[0] < s[1]) =>
            {
                return None;
            }
            _ => {}
        }
        let mut p = SigningPayload::new("hearth/managed/task/v1")
            .field(&self.job)
            .field(&self.manifest)
            .field(self.shard.to_be_bytes())
            .field(self.role.code())
            .field(&self.slot)
            .field(self.start.to_be_bytes())
            .field(self.end.to_be_bytes())
            .field(&self.runtime)
            .field(&self.dataset)
            .field(&self.model)
            .field(self.max_output_bytes.to_be_bytes())
            .field(self.rules.to_be_bytes())
            .field(&self.audit)
            .field(self.pricing.to_be_bytes())
            .field(self.quote.to_be_bytes())
            .field(&self.writer_output)
            .field((self.sample.len() as u32).to_be_bytes());
        for place in &self.sample {
            p = p.field(place.to_be_bytes());
        }
        Some(sha256_hex(p.as_bytes()))
    }

    pub fn result(
        &self,
        output: &[u8],
        metrics: &[(&str, f64)],
        scores: &[(u32, Score)],
    ) -> Option<Commitment> {
        let task = self.digest()?;
        if output.len() > self.max_output_bytes as usize
            || output.is_empty() != (self.role == Role::Score)
            || self.sample.len() != scores.len()
            || !metrics.windows(2).all(|pair| pair[0].0 < pair[1].0)
        {
            return None;
        }
        let mut p = SigningPayload::new("hearth/managed/result/v1")
            .field(&task)
            .field(self.role.code())
            .field(output)
            .field(u32::try_from(metrics.len()).ok()?.to_be_bytes());
        for &(name, value) in metrics {
            if name.is_empty() || !value.is_finite() {
                return None;
            }
            p = p.field(name).field(value.to_be_bytes());
        }
        p = p.field((scores.len() as u32).to_be_bytes());
        for ((index, score), expected) in scores.iter().zip(&self.sample) {
            if index != expected || !score.temperature.is_finite() || !score.foreign.is_finite() {
                return None;
            }
            p = p
                .field(index.to_be_bytes())
                .field(score.temperature.to_be_bytes())
                .field(score.foreign.to_be_bytes());
        }
        Some(Commitment {
            task,
            digest: sha256_hex(p.as_bytes()),
            bytes: u32::try_from(p.as_bytes().len()).ok()?,
        })
    }
}
