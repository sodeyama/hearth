use super::*;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};

const ALLOWANCE: Duration = Duration::from_millis(250);

impl Timing {
    pub(crate) fn fits_mlx(self, window: &Window) -> bool {
        self.fits(window)
            && self
                .confirm_within
                .checked_add(ALLOWANCE)
                .is_some_and(|extended| {
                    Self {
                        confirm_within: extended,
                        ..self
                    }
                    .fits(window)
                })
    }
}

impl Boundaries {
    pub(crate) fn before_launch(
        mut self,
        window: &Window,
        sample: Sample,
        taken: Instant,
    ) -> Option<Self> {
        let end = self.anchor(window, sample, taken)?;
        let now = Instant::now();
        (taken <= now && now < end).then_some(self)
    }

    fn read_until(&self) -> Option<Instant> {
        let (_, permit) = self.permit?;
        let end = permit.min(Instant::now().checked_add(ALLOWANCE)?);
        Some(self.reservation.map_or(end, |(_, expiry)| expiry.min(end)))
    }
}

struct Sampler {
    requests: SyncSender<()>,
    replies: Receiver<Reading>,
}

impl Sampler {
    fn spawn(mut clock: impl FnMut() -> Option<Reading> + Send + 'static) -> io::Result<Self> {
        let (requests, pending) = mpsc::sync_channel(1);
        let (answers, replies) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("hearth-mlx-clock".into())
            .spawn(move || {
                while pending.recv().is_ok() {
                    let Some(reading) = clock() else { break };
                    if answers.try_send(reading).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self { requests, replies })
    }

    fn read(&self, limits: &Boundaries, latch: &AtomicU8, interval: Duration) -> Option<Reading> {
        let until = limits.read_until()?;
        let live = || latch.load(Ordering::Acquire) < VETO && Instant::now() < until;
        if !live() {
            return None;
        }
        self.requests.try_send(()).ok()?;
        while live() {
            let left = until.checked_duration_since(Instant::now())?;
            match self.replies.recv_timeout(left.min(interval)) {
                Ok(reading) => return live().then_some(reading),
                Err(RecvTimeoutError::Disconnected) => return None,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        None
    }
}

pub(crate) fn watch_mlx(
    unit: impl Unit,
    window: Window,
    limits: Boundaries,
    clock: impl FnMut() -> Option<Reading> + Send + 'static,
    timing: Timing,
) -> io::Result<Watch> {
    let live = Live(Some(unit));
    if !timing.fits_mlx(&window) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "insufficient MLX clock budget",
        ));
    }
    let sampler = Sampler::spawn(clock)?;
    spawn(
        live,
        window,
        limits,
        move |limits, latch| sampler.read(limits, latch, timing.interval),
        timing,
    )
}
