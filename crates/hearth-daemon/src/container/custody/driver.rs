use super::*;
use crate::watchdog::{self, Boundaries, Control, Outcome, Reading, Timing, Watch};
use hearth_core::execution::Window;
use std::{
    future::poll_fn,
    pin::Pin,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::Poll,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWrite},
    process::{ChildStderr, ChildStdin, ChildStdout},
    time::{sleep, timeout},
};
mod client;

const STEP: Duration = Duration::from_millis(5);

#[must_use]
pub(crate) struct Attachment {
    watch: Watch,
    witness: Witness,
    input: ChildStdin,
    output: ChildStdout,
    log: ChildStderr,
    sent: Arc<AtomicBool>,
    requested: bool,
    #[cfg(test)]
    pub(crate) lose_client: Arc<AtomicBool>,
    #[cfg(test)]
    pub(crate) at_phase: Option<Box<dyn FnOnce() + Send>>,
}

pub(crate) struct Capture {
    pub outcome: Outcome,
    pub exit: Option<Terminal>,
    pub observed: Option<Instant>,
    pub observed_wall: Option<std::time::SystemTime>,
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
        let until = limits.launch_deadline().ok_or_else(unknown)?;
        let mut cmd = self.command("start")?;
        cmd.args(["--attach", "--interactive", &unit.id()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (monitor, witness) = self.monitor_starting(unit)?;
        let (target, pending) = client::supervise(monitor);
        limits.attaching = true;
        let watch = watchdog::watch_driver(target, window, limits, clock, timing)?;
        if watch.input_closed() || Instant::now() >= until {
            return Err(unknown());
        }
        let mut client = cmd.spawn()?;
        let attachment = Attachment {
            watch,
            witness,
            input: client.stdin.take().ok_or_else(unknown)?,
            output: client.stdout.take().ok_or_else(unknown)?,
            log: client.stderr.take().ok_or_else(unknown)?,
            sent: pending.sent,
            requested: false,
            #[cfg(test)]
            lose_client: pending.lose_client,
            #[cfg(test)]
            at_phase: None,
        };
        pending.child.send(client).map_err(|_| unknown())?;
        Ok(attachment)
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

    pub async fn running(&mut self) -> bool {
        while !self.watch.input_closed() {
            if self.witness.observed_running() {
                return true;
            }
            sleep(STEP).await;
        }
        false
    }

    pub fn authorize(&mut self) -> bool {
        if !self.requested && self.witness.observed_running() && self.watch.authorize_input() {
            self.requested = true;
            true
        } else {
            self.control().interrupt();
            false
        }
    }

    pub async fn input_open(&mut self) -> bool {
        if !self.requested {
            return false;
        }
        while !self.watch.input_closed() && !self.watch.input_ready() {
            sleep(STEP).await;
        }
        self.watch.input_ready() && self.witness.observed_running()
    }

    pub async fn collect(mut self, line: Vec<u8>, limit: u64) -> Capture {
        let control = self.control();
        if !self.input_open().await {
            control.interrupt();
        }
        let Self {
            watch,
            witness,
            mut input,
            output,
            log,
            sent,
            ..
        } = self;
        let mut captured = None;
        if watch.input_ready() && witness.observed_running() {
            let stream = capture(
                output,
                log,
                limit,
                #[cfg(test)]
                self.at_phase,
            );
            tokio::pin!(stream);
            {
                let write = deliver(&watch, &mut input, &line, &sent);
                tokio::pin!(write);
                while !watch.input_closed() {
                    tokio::select! {
                        biased;
                        value = &mut write, if !sent.load(Ordering::Acquire) => {
                            if value.is_err(){control.interrupt();break;}
                        }
                        value = &mut stream => {
                            if value.is_err() || !sent.load(Ordering::Acquire){control.interrupt();}
                            captured=Some(value);
                            break;
                        }
                        _=sleep(STEP)=>{}
                    }
                }
            }
            drop(input);
            if captured.is_none() && witness.exit().is_some() && sent.load(Ordering::Acquire) {
                captured = timeout(Duration::from_secs(2), &mut stream).await.ok();
            }
        } else {
            drop(input);
            control.interrupt();
        }
        while !watch.finished() {
            sleep(STEP).await;
        }
        let mut outcome = watch.wait();
        let evidence = witness.confirmed(outcome);
        let exit = evidence.map(|(t, ..)| t.clone());
        let normal = exit.as_ref().is_some_and(|t| {
            t.status()
                == State::Exited {
                    code: 0,
                    oom: false,
                }
        });
        let output = if normal && outcome == Outcome::Completed && sent.load(Ordering::Acquire) {
            captured.unwrap_or_else(|| Err(unknown()))
        } else {
            Err(unknown())
        };
        if output.is_err() && outcome == Outcome::Completed {
            outcome = Outcome::Failed;
        }
        Capture {
            observed: evidence.map(|(_, at, _)| at),
            observed_wall: evidence.map(|(_, _, wall)| wall),
            outcome,
            exit,
            output,
        }
    }
}

async fn deliver(
    watch: &Watch,
    input: &mut (impl AsyncWrite + Unpin),
    mut bytes: &[u8],
    sent: &AtomicBool,
) -> io::Result<()> {
    while !bytes.is_empty() {
        let n = poll_fn(|cx| {
            if !watch.input_ready() {
                return Poll::Ready(Err(unknown()));
            }
            Pin::new(&mut *input).poll_write(cx, bytes)
        })
        .await?;
        if n == 0 {
            return Err(unknown());
        }
        bytes = &bytes[n..];
    }
    sent.store(true, Ordering::Release);
    Ok(())
}

async fn capture(
    output: ChildStdout,
    mut log: ChildStderr,
    limit: u64,
    #[cfg(test)] phase: Option<Box<dyn FnOnce() + Send>>,
) -> io::Result<Vec<u8>> {
    let mut out = output.take(limit + 1);
    let mut sink = tokio::io::sink();
    let read = async {
        #[cfg(test)]
        if let Some(mark) = phase {
            let expected = b"hearth:measured-phase\n";
            let mut marker = [0; 22];
            out.read_exact(&mut marker).await?;
            if &marker != expected {
                return Err(unknown());
            }
            mark();
        }
        let mut bytes = Vec::new();
        out.read_to_end(&mut bytes).await?;
        if bytes.is_empty() || bytes.len() as u64 > limit {
            return Err(unknown());
        }
        Ok(bytes)
    };
    let (bytes, _) = tokio::try_join!(read, tokio::io::copy(&mut log, &mut sink))?;
    Ok(bytes)
}
