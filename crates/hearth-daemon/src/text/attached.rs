use super::*;
#[cfg(test)]
mod calibration;
use crate::{
    VllmRuntime,
    custody::{Attachment, LocalEngine, Terminal, Unit},
    watchdog::{Boundaries, Control, Outcome, Reading, Timing},
};
use hearth_client::{
    document::Record,
    managed::{OwnerRun, Role},
};
use hearth_core::execution::{Window, WindowBinding};

fn unavailable() -> RunnerError {
    RunnerError("no current fixed container assignment".into())
}

#[derive(PartialEq)]
struct Pin {
    grant: String,
    permit: String,
    lease: Lease,
}

impl Pin {
    fn verify(run: &OwnerRun<'_>) -> Option<Self> {
        let job = run.reply.verify_own(run.plan, run.policy, run.request)?;
        let a = run.reply.award.as_ref()?;
        let t = &a.task;
        let g = &a.grant.body;
        let p = &a.permit.body;
        if t.role != Role::Generate
            || t.runtime != VllmRuntime::reference()
            || !job.covers(t)
            || !(p.issued..p.expires).contains(&chrono::Utc::now().timestamp_millis())
        {
            return None;
        }
        let lease = Lease {
            lease_id: g.lease.clone(),
            job_id: job.id().to_owned(),
            shard_index: t.shard,
            items_start: t.start,
            items_end: t.end,
            runtime: t.runtime.clone(),
            workload: job.workload().clone(),
            output_to_score: None,
            completions_to_score: Vec::new(),
            max_output_bytes: t.max_output_bytes as usize,
            quoted_ncu: t.quote,
            expires_at: chrono::DateTime::from_timestamp_millis(g.expires)?,
        };
        Some(Self {
            lease,
            grant: g.reference(),
            permit: p.reference(),
        })
    }

    fn matches(&self, run: &OwnerRun<'_>, window: &Window) -> bool {
        let Some(award) = &run.reply.award else {
            return false;
        };
        window.carries(award.permit.body.window_permit())
            && window.lease_end_ms() == award.grant.body.expires
            && Self::verify(run).as_ref() == Some(self)
    }
}

struct Writer {
    pin: Pin,
    unit: Unit,
    shard: Shard,
    line: Vec<u8>,
    limit: u64,
}

#[must_use]
pub struct PreparedContainer {
    writer: Writer,
    engine: LocalEngine,
    window: WindowBinding,
    limits: Boundaries,
    cutoff: u64,
}

#[must_use]
pub struct ActiveContainer {
    writer: Writer,
    attachment: Attachment,
}

#[must_use]
pub struct ContainerReport {
    pub outcome: Outcome,
    pub exit: Option<Terminal>,
    pub observed: Option<std::time::Instant>,
    pub observed_wall: Option<std::time::SystemTime>,
    pub result: Result<ShardOutput, RunnerError>,
}

impl TextRunner<VllmRuntime> {
    pub async fn prepare_container(
        &self,
        engine: &LocalEngine,
        run: &OwnerRun<'_>,
        window: &mut Window,
        timing: Timing,
        clock: &mut impl FnMut() -> Option<Reading>,
    ) -> Result<PreparedContainer, RunnerError> {
        let pin = Pin::verify(run).ok_or_else(unavailable)?;
        if !pin.matches(run, window) || engine.gpu_for(&run.policy.host.pool).is_err() {
            return Err(unavailable());
        }
        let limits = Boundaries::checked(window, timing, clock, None).ok_or_else(unavailable)?;
        let model = self
            .runtime
            .pinned_model(&pin.lease, self.memory_bytes)
            .map_err(failed)?;
        let shard = self.prepare(&pin.lease).await?;
        if shard.model != model {
            return Err(unavailable());
        }
        let mut request = shard.request(&pin.lease, None);
        request.model = Path::new("/model");
        let mut line = serde_json::to_vec(&request).map_err(failed)?;
        line.push(b'\n');
        let limit = request.max_output_bytes();
        let unit = self
            .runtime
            .prepare_inert(engine, run)
            .await
            .map_err(failed)?;
        Ok(PreparedContainer {
            writer: Writer {
                pin,
                unit,
                shard,
                line,
                limit,
            },
            engine: engine.clone(),
            cutoff: window.cutoff_ms(),
            window: window.binding(),
            limits,
        })
    }
}

impl PreparedContainer {
    pub fn unit(&self) -> &Unit {
        &self.writer.unit
    }

    pub fn launch(
        mut self,
        run: &OwnerRun<'_>,
        durable_unit: [u8; 32],
        mut window: Window,
        timing: Timing,
        mut clock: impl FnMut() -> Option<Reading> + Send + 'static,
    ) -> Result<ActiveContainer, RunnerError> {
        if !self.window.matches(&window)
            || window.cutoff_ms() > self.cutoff
            || durable_unit != self.writer.unit.fingerprint()
            || !self.writer.pin.matches(run, &window)
        {
            return Err(unavailable());
        }
        let limits = Boundaries::checked(&mut window, timing, &mut clock, Some(self.limits))
            .ok_or_else(unavailable)?;
        limits
            .frame_driver(&mut self.writer.line)
            .ok_or_else(unavailable)?;
        let attachment = self
            .engine
            .attach(&self.writer.unit, window, limits, timing, clock)
            .map_err(failed)?;
        Ok(ActiveContainer {
            writer: self.writer,
            attachment,
        })
    }
}

impl ActiveContainer {
    pub fn control(&self) -> Control {
        self.attachment.control()
    }

    pub async fn running(&mut self) -> bool {
        self.attachment.running().await
    }

    pub fn authorize_input(&mut self, run: &OwnerRun<'_>, durable_unit: [u8; 32]) -> bool {
        if durable_unit != self.writer.unit.fingerprint()
            || Pin::verify(run).as_ref() != Some(&self.writer.pin)
        {
            self.control().interrupt();
            return false;
        }
        self.attachment.authorize()
    }

    pub async fn input_open(&mut self) -> bool {
        self.attachment.input_open().await
    }

    pub async fn finish(self) -> ContainerReport {
        let Self { writer, attachment } = self;
        let lease = &writer.pin.lease;
        let capture = attachment.collect(writer.line, writer.limit).await;
        let result = capture.output.map_err(failed).and_then(|bytes| {
            let completions: Vec<Completion> = parse_lines(&bytes)?;
            let out = writer
                .shard
                .encoder(lease)
                .encode(&completions)
                .map_err(failed)?;
            if out.bytes.len() > lease.max_output_bytes {
                return Err(unavailable());
            }
            Ok(out)
        });
        let outcome = if result.is_err() && capture.outcome == Outcome::Completed {
            Outcome::Failed
        } else {
            capture.outcome
        };
        ContainerReport {
            outcome,
            exit: capture.exit,
            observed: capture.observed,
            observed_wall: capture.observed_wall,
            result,
        }
    }
}
