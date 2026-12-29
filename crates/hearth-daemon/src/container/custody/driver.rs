use super::*;
use crate::watchdog::{self, Boundaries, Control, Outcome, Reading, Timing, Watch};
use hearth_core::execution::Window;
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Child,
    time::{sleep, timeout},
};

const STEP: Duration = Duration::from_millis(5);

#[must_use]
pub(crate) struct Attachment {
    watch: Watch,
    witness: Witness,
    client: Child,
    requested: bool,
}

pub(crate) struct Capture {
    pub outcome: Outcome,
    pub exit: Option<Terminal>,
    pub output: io::Result<Vec<u8>>,
}

impl LocalEngine {
    pub(crate) fn attach(
        &self,
        unit: &Unit,
        window: Window,
        mut limits: Boundaries,
        timing: Timing,
        clock: impl FnMut() -> Option<Reading> + Send + 'static,
    ) -> io::Result<Attachment> {
        let mut cmd = self.command("start")?;
        cmd.args(["--attach", "--interactive", &unit.id()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (monitor, witness) = self.monitor_starting(unit)?;
        limits.attaching = true;
        let watch = watchdog::watch_driver(monitor, window, limits, clock, timing)?;
        if watch.input_closed() {
            return Err(unknown());
        }
        let client = cmd.spawn()?;
        Ok(Attachment {
            watch,
            witness,
            client,
            requested: false,
        })
    }
}

impl Attachment {
    #[cfg(test)]
    pub(crate) fn witness_for_test(&self) -> Witness {
        self.witness.clone()
    }

    pub fn control(&self) -> Control {
        self.watch.control()
    }

    fn live(&mut self) -> bool {
        if self.watch.input_closed() || !matches!(self.client.try_wait(), Ok(None)) {
            self.control().interrupt();
            return false;
        }
        true
    }

    pub async fn running(&mut self) -> bool {
        while self.live() {
            if self.witness.observed_running() {
                return true;
            }
            sleep(STEP).await;
        }
        false
    }

    pub fn authorize(&mut self) -> bool {
        if !self.requested
            && self.live()
            && self.witness.observed_running()
            && self.watch.authorize_input()
        {
            self.requested = true;
            true
        } else {
            self.control().interrupt();
            false
        }
    }

    pub async fn collect(mut self, line: Vec<u8>, limit: u64) -> Capture {
        let control = self.control();
        if !self.requested {
            control.interrupt();
        }
        while self.live() && !self.watch.input_ready() {
            sleep(STEP).await;
        }
        let Self {
            watch,
            witness,
            mut client,
            ..
        } = self;
        let mut captured = None;
        if watch.input_ready() && witness.observed_running() {
            let stream = transfer(&mut client, &line, limit);
            tokio::pin!(stream);
            while !watch.finished() && !watch.input_closed() {
                tokio::select! {
                    biased;
                    value = &mut stream => {
                        if value.is_err() { control.interrupt(); }
                        captured = Some(value);
                        break;
                    }
                    _ = sleep(STEP) => {}
                }
            }
            while !watch.finished() && !watch.input_closed() {
                sleep(STEP).await;
            }
            if captured.is_none() && witness.exit().is_some() {
                captured = timeout(Duration::from_secs(2), &mut stream).await.ok();
            }
        } else {
            control.interrupt();
        }
        drop(client);
        while !watch.finished() {
            sleep(STEP).await;
        }
        let mut outcome = watch.wait();
        let exit = witness.exit().cloned();
        let normal = exit.as_ref().is_some_and(|t| {
            t.status()
                == State::Exited {
                    code: 0,
                    oom: false,
                }
        });
        let output = if normal && outcome == Outcome::Completed {
            captured.unwrap_or_else(|| Err(unknown()))
        } else {
            Err(unknown())
        };
        if output.is_err() && outcome == Outcome::Completed {
            outcome = Outcome::Failed;
        }
        Capture {
            outcome,
            exit,
            output,
        }
    }
}

async fn transfer(client: &mut Child, line: &[u8], limit: u64) -> io::Result<Vec<u8>> {
    let mut input = client.stdin.take().ok_or_else(unknown)?;
    let mut out = client.stdout.take().ok_or_else(unknown)?.take(limit + 1);
    let mut log = client.stderr.take().ok_or_else(unknown)?;
    let mut sink = tokio::io::sink();
    let read = async {
        let mut bytes = Vec::new();
        out.read_to_end(&mut bytes).await?;
        if bytes.len() as u64 > limit {
            return Err(unknown());
        }
        Ok(bytes)
    };
    let (_, bytes, _, status) = tokio::try_join!(
        input.write_all(line),
        read,
        tokio::io::copy(&mut log, &mut sink),
        client.wait(),
    )?;
    if !status.success() {
        return Err(unknown());
    }
    Ok(bytes)
}
