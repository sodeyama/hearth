use super::*;
use crate::watchdog::Unit as Supervised;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, TryRecvError},
    },
    time::{Duration, Instant},
};
use tokio::process::Child;

struct Client {
    target: Monitor,
    arrival: mpsc::Receiver<Child>,
    child: Option<Child>,
    exited: bool,
    sent: Arc<AtomicBool>,
    engine_exit: Option<Instant>,
    stopped: bool,
    #[cfg(test)]
    lose_client: Arc<AtomicBool>,
}

impl Client {
    fn check(&mut self) -> io::Result<bool> {
        if self.exited {
            return Ok(true);
        }
        if self.child.is_none() {
            match self.arrival.try_recv() {
                Ok(child) => self.child = Some(child),
                Err(TryRecvError::Empty) => return Ok(false),
                Err(TryRecvError::Disconnected) => return Err(unknown()),
            }
        }
        let child = self.child.as_mut().ok_or_else(unknown)?;
        #[cfg(test)]
        if self.lose_client.swap(false, Ordering::AcqRel) {
            child.start_kill()?;
        }
        if let Some(status) = child.try_wait()? {
            if !status.success() || !self.sent.load(Ordering::Acquire) {
                return Err(unknown());
            }
            self.exited = true;
        }
        Ok(self.exited)
    }
}

impl Supervised for Client {
    fn try_exit(&mut self) -> io::Result<Option<bool>> {
        let status = self.target.try_exit()?;
        if self.stopped {
            return Ok(status);
        }
        let exited = self.check()?;
        if status.is_some() && !exited {
            let at = self.engine_exit.get_or_insert_with(Instant::now);
            if at.elapsed() >= Duration::from_secs(2) {
                return Err(unknown());
            }
            return Ok(None);
        }
        Ok(status)
    }

    fn interrupt(&mut self) -> io::Result<()> {
        self.stopped = true;
        let signalled = self.target.signal();
        if !self.exited
            && let Some(mut child) = self.child.take().or_else(|| self.arrival.try_recv().ok())
        {
            let _ = child.start_kill();
        }
        if signalled { Ok(()) } else { Err(unknown()) }
    }
}

pub(super) struct Pending {
    pub child: mpsc::Sender<Child>,
    pub sent: Arc<AtomicBool>,
    #[cfg(test)]
    pub lose_client: Arc<AtomicBool>,
}

pub(super) fn supervise(target: Monitor) -> (impl Supervised, Pending) {
    let (child, arrival) = mpsc::channel();
    let sent = Arc::new(AtomicBool::new(false));
    #[cfg(test)]
    let lose_client = Arc::new(AtomicBool::new(false));
    let unit = Client {
        target,
        arrival,
        child: None,
        exited: false,
        sent: sent.clone(),
        engine_exit: None,
        stopped: false,
        #[cfg(test)]
        lose_client: lose_client.clone(),
    };
    (
        unit,
        Pending {
            child,
            sent,
            #[cfg(test)]
            lose_client,
        },
    )
}
