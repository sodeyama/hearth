use super::*;
use crate::{
    api::MAX_OUTPUT_BYTES,
    auth::sha256_hex,
    managed::{CheckedResult, Draw, Role, Task},
};
use hearth_core::{RESULT_RULES, Score, ShardOutput, models::scoring_price};

impl ScopedJob {
    pub fn writing_task(&self, s: &Selection) -> Option<Task> {
        let c = &s.choice.body;
        let d = self.draft();
        let r = &s.route.willing.body;
        if r.requester != d.review.requester
            || r.review != d.review.reference()
            || !d.assignment.writers.contains(&r.writer)
            || !d.workload.runtimes.contains(&r.runtime)
            || c.job != self.id()
            || c.shard >= d.quote.shards
            || c.bid != s.bid.body.reference()
            || !s.bid.offered(&s.route, &r.writer.guild, c.issued)
            || !s.choice.authentic(&d.review.requester.guild.key)
            || !id(&c.lease)
            || c.attempt == 0
            || c.issued >= c.expires
            || c.expires > s.bid.body.expires
        {
            return None;
        }
        let start = c.shard.checked_mul(d.shard_size)?;
        let w = &d.workload;
        let model = SigningPayload::new("hearth/managed/model/v1")
            .field(&w.model_uri)
            .field(&w.model_revision);
        let task = Task {
            job: c.job.clone(),
            manifest: d.review.manifest_sha256.clone(),
            shard: c.shard,
            role: Role::Generate,
            slot: c.lease.clone(),
            start,
            end: start.saturating_add(d.shard_size).min(w.dataset_items),
            runtime: r.runtime.clone(),
            dataset: w.dataset_sha256.clone(),
            model: sha256_hex(model.as_bytes()),
            max_output_bytes: MAX_OUTPUT_BYTES as u32,
            rules: RESULT_RULES,
            audit: "likelihood".into(),
            pricing: 1,
            quote: d.ncu_per_shard,
            writer_output: String::new(),
            sample: vec![],
        };
        task.digest()?;
        Some(task)
    }

    pub fn check_writing(
        &self,
        s: &Selection,
        output: &ShardOutput,
        answers: &[f64],
    ) -> Option<CheckedResult> {
        let task = self.writing_task(s)?;
        CheckedResult::generation(
            &task,
            &self.draft().workload,
            output,
            answers,
            Some(s.choice.body.reference()),
        )
    }

    pub fn scoring_task(
        &self,
        s: &Selection,
        draw: &Draw,
        runtime: &str,
        slot: &str,
    ) -> Option<Task> {
        let d = self.draft();
        let mut task = self.writing_task(s)?;
        if !draw.for_choice(&task, &s.choice.body.reference()) {
            return None;
        }
        if !id(slot) || slot == task.slot || !d.workload.runtimes.iter().any(|r| r == runtime) {
            return None;
        }
        let full = d
            .workload
            .dataset_items
            .min(d.shard_size)
            .checked_mul(d.rollouts_per_prompt)?;
        task.role = Role::Score;
        task.slot = slot.into();
        task.runtime = runtime.into();
        task.writer_output = draw.output().into();
        task.sample = draw.places().to_vec();
        task.quote = scoring_price(d.ncu_per_shard, full, task.sample.len().try_into().ok()?);
        if !draw.matches(&task) {
            return None;
        }
        task.digest()?;
        Some(task)
    }

    pub fn check_scores(
        &self,
        s: &Selection,
        draw: &Draw,
        task: &Task,
        scores: &[(u32, Score)],
    ) -> Option<CheckedResult> {
        if self.scoring_task(s, draw, &task.runtime, &task.slot)? != *task {
            return None;
        }
        CheckedResult::score(task, scores)
    }
}
