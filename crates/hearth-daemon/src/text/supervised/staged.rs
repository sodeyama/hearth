use super::*;

#[must_use]
pub struct PreparedWrite {
    binding: hearth_core::execution::WindowBinding,
    lease: Lease,
    runtime: MlxRuntime,
    shard: Shard,
    limits: watchdog::Boundaries,
    cutoff_ms: u64,
    lease_end_ms: i64,
}

#[must_use]
pub struct ActiveWrite {
    lease: Lease,
    shard: Shard,
    process: Started,
}

impl TextRunner<MlxRuntime> {
    pub async fn prepare_supervised_write(
        &self,
        lease: &Lease,
        window: &mut Window,
        timing: Timing,
        clock: &mut impl FnMut() -> Option<Reading>,
    ) -> Result<PreparedWrite, RunnerError> {
        check_lease(lease, window, None)?;
        let limits = check_window(window, timing, clock, None)?;
        Ok(PreparedWrite {
            binding: window.binding(),
            limits,
            lease: lease.clone(),
            runtime: self.runtime.clone(),
            shard: self.prepare(lease).await?,
            cutoff_ms: window.cutoff_ms(),
            lease_end_ms: window.lease_end_ms(),
        })
    }
}

impl PreparedWrite {
    fn matches(&self, expected: &Lease, window: &Window) -> bool {
        self.binding.matches(window)
            && &self.lease == expected
            && self.lease.quoted_ncu.to_bits() == expected.quoted_ncu.to_bits()
            && window.cutoff_ms() <= self.cutoff_ms
            && window.lease_end_ms() == self.lease_end_ms
    }

    pub fn launch<F>(self, expected: &Lease, guard: MlxGuard<F>) -> Result<ActiveWrite, RunnerError>
    where
        F: FnMut() -> Option<Reading> + Send + 'static,
    {
        if !self.matches(expected, &guard.window) {
            return Err(RunnerError(
                "changed MLX assignment after preparation".into(),
            ));
        }
        check_lease(expected, &guard.window, None)?;
        let process = begin(
            &self.runtime,
            self.shard.request(expected, None),
            guard,
            self.limits,
        )?;
        Ok(ActiveWrite {
            lease: self.lease,
            shard: self.shard,
            process,
        })
    }
}

impl ActiveWrite {
    pub async fn finish(self) -> LocalRun<ShardOutput> {
        let Self {
            lease,
            shard,
            process,
        } = self;
        let run = process.finish().await;
        run.validate(|bytes| {
            let completions: Vec<Completion> = parse_lines(&bytes)?;
            let output = shard.encoder(&lease).encode(&completions).map_err(failed)?;
            if output.bytes.len() > lease.max_output_bytes {
                return Err(RunnerError("output exceeds the signed limit".into()));
            }
            Ok(output)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::supervised::tests::{setup, task};

    #[test]
    fn changing_the_assignment_or_extending_a_staged_window_rejects_launch() {
        let dir = tempfile::tempdir().unwrap();
        let lease = task();
        let (mut guard, _) = setup(None);
        let mut staged = PreparedWrite {
            binding: guard.window.binding(),
            limits: guard.check(None).unwrap(),
            runtime: MlxRuntime::new(dir.path()),
            lease: lease.clone(),
            shard: Shard {
                params: GenerationParams::from_workload(&lease.workload).unwrap(),
                prompts: vec![],
                answers: vec![],
                model: dir.path().to_owned(),
                memory_bytes: 1 << 30,
            },
            cutoff_ms: guard.window.cutoff_ms(),
            lease_end_ms: guard.window.lease_end_ms(),
        };
        assert!(staged.matches(&lease, &guard.window));
        let (mut other, _) = setup(None);
        let original = std::mem::replace(&mut staged.binding, other.window.binding());
        assert!(!staged.matches(&lease, &guard.window));
        staged.binding = original;
        assert!(staged.matches(&lease, &guard.window));
        for n in 0..9 {
            let mut other = lease.clone();
            match n {
                0 => other.lease_id.push('a'),
                1 => other.job_id.push('a'),
                2 => other.items_end -= 1,
                3 => other.quoted_ncu += 1.0,
                4 => other.max_output_bytes -= 1,
                5 => other.workload.model_revision.push('a'),
                6 => other.workload.dataset_uri.push('a'),
                7 => other.runtime.push('b'),
                _ => other.completions_to_score.push(1),
            }
            assert!(!staged.matches(&other, &guard.window));
        }
        staged.cutoff_ms -= 1;
        assert!(!staged.matches(&lease, &guard.window));
        assert!(staged.launch(&lease, guard).is_err());
    }
}
