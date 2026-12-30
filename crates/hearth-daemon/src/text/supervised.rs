use super::*;
use crate::{
    MlxRuntime, Sandbox,
    watchdog::{self, Control, Outcome, Reading, Timing, Unit},
};
use hearth_core::execution::Window;
use std::{sync::mpsc::Sender, time::Duration};
use tokio::process::{ChildStderr, ChildStdin, ChildStdout};
mod staged;
pub use staged::{ActiveWrite, PreparedWrite};

#[cfg(test)]
mod tests;

pub struct MlxGuard<F> {
    pub window: Window,
    pub timing: Timing,
    pub clock: F,
    pub ready: Sender<Control>,
    #[cfg(test)]
    probe: Option<tests::Probe>,
}

pub struct LocalRun<T> {
    pub outcome: Outcome,
    pub result: Result<T, RunnerError>,
}

impl<T> LocalRun<T> {
    fn validate<U>(self, decode: impl FnOnce(T) -> Result<U, RunnerError>) -> LocalRun<U> {
        LocalRun {
            outcome: self.outcome,
            result: self.result.and_then(decode),
        }
    }
}

struct Single {
    child: Child,
    confinement: Option<Sandbox>,
}

impl Unit for Single {
    fn try_exit(&mut self) -> io::Result<Option<bool>> {
        let Some(status) = self.child.try_wait()? else {
            return Ok(None);
        };
        self.confinement.take();
        Ok(Some(status.success()))
    }

    fn interrupt(&mut self) -> io::Result<()> {
        self.child.start_kill()
    }
}

impl Drop for Single {
    fn drop(&mut self) {
        if let Some(sandbox) = self.confinement.take() {
            let _ = self.child.start_kill();
            if !matches!(self.child.try_wait(), Ok(Some(_))) {
                sandbox.quarantine();
            }
        }
    }
}

impl<F: FnMut() -> Option<Reading>> MlxGuard<F> {
    fn check(
        &mut self,
        prepared: Option<watchdog::Boundaries>,
    ) -> Result<watchdog::Boundaries, RunnerError> {
        check_window(&mut self.window, self.timing, &mut self.clock, prepared)
    }
}

fn check_window(
    window: &mut Window,
    timing: Timing,
    clock: &mut impl FnMut() -> Option<Reading>,
    prepared: Option<watchdog::Boundaries>,
) -> Result<watchdog::Boundaries, RunnerError> {
    watchdog::Boundaries::checked(window, timing, clock, prepared)
        .ok_or_else(|| RunnerError("no live local execution window".into()))
}

struct Pipes {
    #[cfg(test)]
    probe: Option<tests::Probe>,
    input: ChildStdin,
    output: ChildStdout,
    error: ChildStderr,
}

impl TextRunner<MlxRuntime> {
    pub async fn supervised_write<F>(
        &self,
        lease: &Lease,
        mut guard: MlxGuard<F>,
    ) -> Result<LocalRun<ShardOutput>, RunnerError>
    where
        F: FnMut() -> Option<Reading> + Send + 'static,
    {
        let staged = self
            .prepare_supervised_write(lease, &mut guard.window, guard.timing, &mut guard.clock)
            .await?;
        Ok(staged.launch(lease, guard)?.finish().await)
    }

    pub async fn supervised_score<F>(
        &self,
        lease: &Lease,
        output: &[u8],
        mut guard: MlxGuard<F>,
    ) -> Result<LocalRun<ShardScores>, RunnerError>
    where
        F: FnMut() -> Option<Reading> + Send + 'static,
    {
        check_lease(lease, &guard.window, Some(output))?;
        let limits = guard.check(None)?;
        let shard = self.prepare(lease).await?;
        let (all, metrics) = shard.encoder(lease).check(output).map_err(failed)?;
        let completions = pick(all, &lease.completions_to_score)?;
        let run = self
            .single(shard.request(lease, Some(&completions)), guard, limits)
            .await?;
        Ok(run.validate(|bytes| {
            let found: Vec<Option<Likelihood>> = parse_lines(&bytes)?;
            if found.len() != completions.len() {
                return Err(RunnerError("the runtime skipped completions".to_string()));
            }
            Ok(ShardScores {
                metrics,
                scores: scores(&found, &shard.params),
            })
        }))
    }

    async fn single<F>(
        &self,
        request: Request<'_>,
        guard: MlxGuard<F>,
        limits: watchdog::Boundaries,
    ) -> Result<LocalRun<Vec<u8>>, RunnerError>
    where
        F: FnMut() -> Option<Reading> + Send + 'static,
    {
        Ok(begin(&self.runtime, request, guard, limits)?.finish().await)
    }
}

struct Started {
    watch: watchdog::Watch,
    pipes: Option<Pipes>,
    line: Vec<u8>,
    limit: u64,
}

impl Started {
    async fn finish(self) -> LocalRun<Vec<u8>> {
        let Self {
            watch,
            pipes,
            line,
            limit,
        } = self;
        if let Some(pipes) = pipes {
            drive(pipes, watch, line, limit).await
        } else {
            while !watch.finished() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            LocalRun {
                outcome: watch.wait(),
                result: Err(RunnerError("missing local supervisor".into())),
            }
        }
    }
}

fn begin<F>(
    runtime: &MlxRuntime,
    request: Request<'_>,
    mut guard: MlxGuard<F>,
    prepared: watchdog::Boundaries,
) -> Result<Started, RunnerError>
where
    F: FnMut() -> Option<Reading> + Send + 'static,
{
    let mut line = serde_json::to_vec(&request).map_err(failed)?;
    line.push(b'\n');
    let limit = request.max_output_bytes();
    let (sandbox, mut command, script) = runtime.prepare_single(request.model).map_err(failed)?;
    command.arg("-c");
    #[cfg(test)]
    if let Some(probe) = guard.probe.as_ref() {
        command
            .arg(format!(
                "{}\n{}",
                watchdog::deadline::ARM,
                include_str!("supervised/phase.py")
            ))
            .arg(probe.phase);
        command.arg("continue");
    } else {
        command.arg(watchdog::deadline::DRIVER);
    }
    #[cfg(not(test))]
    command.arg(watchdog::deadline::DRIVER);
    command.arg(script);
    let limits = guard.check(Some(prepared))?;
    limits
        .frame_driver(&mut line)
        .ok_or_else(|| RunnerError("missing driver deadline".into()))?;
    let mut process = Single {
        child: command.spawn().map_err(failed)?,
        confinement: Some(sandbox),
    };
    let pipes = Pipes {
        #[cfg(test)]
        probe: guard.probe,
        input: process.child.stdin.take().expect("stdin is piped"),
        output: process.child.stdout.take().expect("stdout is piped"),
        error: process.child.stderr.take().expect("stderr is piped"),
    };
    let watch = watchdog::watch_driver(process, guard.window, limits, guard.clock, guard.timing)
        .map_err(failed)?;
    let stop = watch.control();
    let pipes = if guard.ready.send(stop.clone()).is_err() {
        stop.interrupt();
        None
    } else {
        Some(pipes)
    };
    Ok(Started {
        watch,
        pipes,
        line,
        limit,
    })
}

fn check_lease(lease: &Lease, window: &Window, output: Option<&[u8]>) -> Result<(), RunnerError> {
    let places = &lease.completions_to_score;
    let role = match (output, &lease.output_to_score) {
        (None, None) => places.is_empty(),
        (Some(bytes), Some(digest)) => {
            !bytes.is_empty()
                && bytes.len() <= lease.max_output_bytes
                && !places.is_empty()
                && places.windows(2).all(|pair| pair[0] < pair[1])
                && hearth_client::auth::sha256_hex(bytes) == *digest
        }
        _ => false,
    };
    if !role
        || window.lease_end_ms() > lease.expires_at.timestamp_millis()
        || lease.items_start >= lease.items_end
        || lease.items_end > lease.workload.dataset_items
        || !(1..=hearth_client::api::MAX_OUTPUT_BYTES).contains(&lease.max_output_bytes)
        || lease.runtime != MlxRuntime::reference()
        || !lease.workload.runtimes.contains(&lease.runtime)
    {
        return Err(RunnerError("invalid supervised MLX assignment".into()));
    }
    Ok(())
}

async fn drive(
    pipes: Pipes,
    watch: watchdog::Watch,
    line: Vec<u8>,
    limit: u64,
) -> LocalRun<Vec<u8>> {
    let Pipes {
        #[cfg(test)]
        probe,
        mut input,
        output,
        error,
    } = pipes;
    let control = watch.control();
    let stream = async {
        let mut bytes = vec![];
        let mut limited = output.take(limit + 1);
        #[cfg(test)]
        let log = tests::observe(error, probe, &control);
        #[cfg(not(test))]
        let log = tail(error);
        let (write, read, _log) =
            tokio::join!(input.write_all(&line), limited.read_to_end(&mut bytes), log);
        write.map_err(failed)?;
        read.map_err(failed)?;
        if bytes.len() as u64 > limit {
            return Err(RunnerError("the runtime wrote too much output".into()));
        }
        Ok(bytes)
    };
    tokio::pin!(stream);
    let mut output = None;
    while !watch.finished() {
        tokio::select! {
            read=&mut stream,if output.is_none()=>{
                if read.is_err(){control.interrupt();}
                output=Some(read);
            }
            _=tokio::time::sleep(Duration::from_millis(5))=>{}
        }
    }
    let outcome = watch.wait();
    let result = if outcome == Outcome::Completed {
        match output {
            Some(value) => value,
            None => tokio::time::timeout(Duration::from_secs(2), stream)
                .await
                .unwrap_or_else(|_| Err(RunnerError("unconfirmed driver output".into()))),
        }
    } else {
        Err(RunnerError(format!("local MLX invocation: {outcome:?}")))
    };
    LocalRun { outcome, result }
}
