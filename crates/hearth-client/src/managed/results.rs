use super::*;
use hearth_core::{
    GenerationParams, Score, ShardEncoder, ShardOutput, draw_sample, most_tokens,
    sample::possible_sample,
};

#[derive(Clone)]
pub struct CheckedResult {
    commitment: Commitment,
    writer: Option<Writer>,
}

#[derive(Clone)]
struct Writer {
    choice: Option<String>,
    job: String,
    shard: u32,
    hash: String,
    tokens: Vec<u32>,
}

#[derive(Clone)]
pub struct Draw {
    source: String,
    choice: Option<String>,
    job: String,
    shard: u32,
    output: String,
    places: Vec<u32>,
}

impl Draw {
    pub(crate) fn for_choice(&self, task: &Task, reference: &str) -> bool {
        self.choice.as_deref() == Some(reference)
            && task.role == Role::Generate
            && task.digest().as_ref() == Some(&self.source)
    }
    pub fn output(&self) -> &str {
        &self.output
    }
    pub fn places(&self) -> &[u32] {
        &self.places
    }
    pub fn matches(&self, task: &Task) -> bool {
        task.role == Role::Score
            && self.job == task.job
            && self.shard == task.shard
            && self.output == task.writer_output
            && self.places == task.sample
    }
}

impl CheckedResult {
    pub fn commitment(&self) -> &Commitment {
        &self.commitment
    }
    pub fn restore_draw(&self, places: &[u32]) -> Option<Draw> {
        let w = self.writer.as_ref()?;
        possible_sample(&w.tokens, places).then(|| Draw {
            source: self.commitment.task().into(),
            choice: w.choice.clone(),
            job: w.job.clone(),
            shard: w.shard,
            output: w.hash.clone(),
            places: places.to_vec(),
        })
    }

    pub fn draw(&self, mut dice: impl FnMut() -> Option<f64>) -> Option<Draw> {
        let tokens = &self.writer.as_ref()?.tokens;
        let places = draw_sample(tokens, || {
            dice().filter(|n| (0.0..1.0).contains(n)).ok_or(())
        })
        .ok()?;
        self.restore_draw(&places)
    }
}

impl ApprovedJob {
    pub fn check_writing(
        &self,
        task: &Task,
        output: &ShardOutput,
        answers: &[f64],
    ) -> Option<CheckedResult> {
        if !self.covers(task) {
            return None;
        }
        CheckedResult::generation(task, self.workload(), output, answers, None)
    }

    pub fn check_scores(
        &self,
        task: &Task,
        draw: &Draw,
        scores: &[(u32, Score)],
    ) -> Option<CheckedResult> {
        if draw.choice.is_some() || !draw.matches(task) || !self.covers(task) {
            return None;
        }
        CheckedResult::score(task, scores)
    }
}
impl CheckedResult {
    pub(crate) fn generation(
        task: &Task,
        w: &hearth_core::WorkloadSpec,
        output: &ShardOutput,
        answers: &[f64],
        choice: Option<String>,
    ) -> Option<Self> {
        if task.role != Role::Generate
            || task.start >= task.end
            || output.bytes.len() > task.max_output_bytes as usize
        {
            return None;
        }
        let items = task.start..task.end;
        let params = GenerationParams::from_workload(w).ok()?;
        let verifier = match &w.verifier {
            Some(rule) if answers.len() == items.len() && answers.iter().all(|n| n.is_finite()) => {
                Some((rule, answers))
            }
            None if answers.is_empty() => None,
            _ => return None,
        };
        let count = items
            .len()
            .checked_mul(params.rollouts_per_prompt as usize)?;
        if output.bytes.iter().filter(|&&b| b == b'\n').count() != count {
            return None;
        }
        let encoder = ShardEncoder {
            items,
            rollouts_per_prompt: params.rollouts_per_prompt,
            verifier,
        };
        let (completions, metrics) = encoder.check(&output.bytes).ok()?;
        if output.metrics.len() != metrics.len()
            || metrics.iter().any(|(name, value)| {
                output.metrics.get(name).map(|n| n.to_bits()) != Some(value.to_bits())
            })
        {
            return None;
        }
        let fields: Vec<_> = metrics
            .iter()
            .map(|(name, &v)| (name.as_str(), v))
            .collect();
        let commitment = task.result(&output.bytes, &fields, &[])?;
        let tokens = completions
            .iter()
            .map(|c| most_tokens(c, params.max_tokens))
            .collect();
        Some(CheckedResult {
            commitment,
            writer: Some(Writer {
                choice,
                job: task.job.clone(),
                shard: task.shard,
                hash: sha256_hex(&output.bytes),
                tokens,
            }),
        })
    }

    pub(crate) fn score(task: &Task, scores: &[(u32, Score)]) -> Option<Self> {
        if task.role != Role::Score {
            return None;
        }
        Some(Self {
            commitment: task.result(&[], &[], scores)?,
            writer: None,
        })
    }
}
