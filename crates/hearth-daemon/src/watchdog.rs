mod boot;
pub use boot::BootWatch;
pub(crate) mod deadline;
mod sampler;
pub(crate) use sampler::watch_driver;

use hearth_core::execution::{Action, Observation, Sample, Window};
use std::{
    io,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU8, Ordering},
    },
    thread::{self, JoinHandle, Thread},
    time::{Duration, Instant, SystemTime},
};

const ATTACHING: u8 = 0;
const AUTHORIZED: u8 = 1;
const RUN: u8 = 2;
const FINISH: u8 = 3;
const VETO: u8 = 4;
const DONE: u8 = 5;

pub struct Reading {
    pub sample: Sample,
    pub taken: Instant,
    pub observation: Observation,
}

pub trait Unit: Send + 'static {
    fn try_exit(&mut self) -> io::Result<Option<bool>>;
    fn interrupt(&mut self) -> io::Result<()>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Outcome {
    Completed,
    Failed,
    Interrupted,
    Unconfirmed,
}

#[derive(Clone)]
pub struct Control {
    latch: Arc<AtomicU8>,
    guard: Thread,
    loss: Arc<OnceLock<ReservationStop>>,
}

#[derive(Clone, Copy, Debug)]
pub struct ReservationStop {
    pub sample: Instant,
    pub decision: Instant,
    pub wall: SystemTime,
}

impl Control {
    pub fn reservation_stop(&self) -> Option<ReservationStop> {
        self.loss.get().copied()
    }
    fn request(&self, value: u8) -> bool {
        let before = self
            .latch
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |old| {
                Some(if old < RUN { VETO } else { old.max(value) })
            })
            .unwrap();
        self.guard.unpark();
        before != DONE
    }
    pub fn finish(&self) -> bool {
        self.request(FINISH)
    }
    pub fn interrupt(&self) -> bool {
        self.request(VETO)
    }
}

pub struct Watch {
    control: Control,
    guard: Option<JoinHandle<Outcome>>,
}

struct Closed(Arc<AtomicU8>);
impl Drop for Closed {
    fn drop(&mut self) {
        self.0.store(DONE, Ordering::Release);
    }
}

impl Watch {
    pub fn input_closed(&self) -> bool {
        self.control.latch.load(Ordering::Acquire) >= VETO
    }

    pub fn authorize_input(&self) -> bool {
        let ok = self
            .control
            .latch
            .compare_exchange(ATTACHING, AUTHORIZED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok();
        self.control.guard.unpark();
        ok
    }

    pub fn input_ready(&self) -> bool {
        matches!(self.control.latch.load(Ordering::Acquire), RUN | FINISH)
    }

    pub fn control(&self) -> Control {
        self.control.clone()
    }
    pub fn finished(&self) -> bool {
        self.guard.as_ref().is_none_or(JoinHandle::is_finished)
    }
    pub fn wait(mut self) -> Outcome {
        self.guard
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or(Outcome::Unconfirmed)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if self.guard.is_some() {
            self.control.interrupt();
        }
    }
}

struct Live<U: Unit>(Option<U>);

impl<U: Unit> Drop for Live<U> {
    fn drop(&mut self) {
        if let Some(unit) = self.0.as_mut() {
            let _ = unit.interrupt();
        }
    }
}

#[derive(Clone, Copy)]
pub struct Timing {
    pub interval: Duration,
    pub confirm_within: Duration,
}

impl Timing {
    pub fn fits(self, window: &Window) -> bool {
        !self.interval.is_zero()
            && !self.confirm_within.is_zero()
            && self
                .interval
                .checked_add(self.confirm_within)
                .and_then(|elapsed| {
                    elapsed.checked_add(Duration::from_millis(
                        window.max_silence_ms().map_or(0, |t| t.get()),
                    ))
                })
                .is_some_and(|total| total < Duration::from_millis(window.shutdown_ms().get()))
    }
}

pub fn watch<U: Unit>(
    unit: U,
    window: Window,
    mut clock: impl FnMut() -> Option<Reading> + Send + 'static,
    timing: Timing,
) -> io::Result<Watch> {
    spawn(
        Live(Some(unit)),
        window,
        Boundaries::default(),
        move |_, _| clock(),
        timing,
    )
}

fn spawn<U: Unit>(
    mut live: Live<U>,
    window: Window,
    limits: Boundaries,
    clock: impl FnMut(&Boundaries, &AtomicU8) -> Option<Reading> + Send + 'static,
    timing: Timing,
) -> io::Result<Watch> {
    if !timing.fits(&window) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "missing guard bounds",
        ));
    }
    let latch = Arc::new(AtomicU8::new(if limits.attaching {
        ATTACHING
    } else {
        RUN
    }));
    let state = latch.clone();
    let loss = Arc::new(OnceLock::new());
    let record = loss.clone();
    let guard = thread::Builder::new()
        .name("hearth-stop".into())
        .spawn(move || {
            let closed = Closed(state);
            let outcome = supervise(
                live.0.as_mut().unwrap(),
                window,
                limits,
                clock,
                timing,
                &closed.0,
                &record,
            );
            if outcome != Outcome::Unconfirmed {
                drop(live.0.take());
            }
            outcome
        })?;
    let control = Control {
        latch,
        guard: guard.thread().clone(),
        loss,
    };
    Ok(Watch {
        control,
        guard: Some(guard),
    })
}

#[derive(Default)]
pub(crate) struct Boundaries {
    pub(crate) attaching: bool,
    permit: Option<(u64, Instant)>,
    reservation: Option<(u64, Instant)>,
}

impl Boundaries {
    fn cutoff(&mut self, window: &mut Window, reading: Reading, intent: u8) -> Option<Instant> {
        let Reading {
            sample,
            taken,
            observation,
        } = reading;
        if intent >= VETO
            || (intent < RUN && observation != Observation::Valid)
            || taken > Instant::now()
            || self
                .reservation
                .is_some_and(|(_, old)| Instant::now() >= old)
            || window.observe(sample, observation) != Action::Continue
        {
            return None;
        }
        if intent == FINISH && window.observe(sample, Observation::Finish) != Action::Continue {
            return None;
        }
        self.anchor(window, sample, taken)
    }

    fn anchor(&mut self, window: &Window, sample: Sample, taken: Instant) -> Option<Instant> {
        let anchored = |ms: u64| {
            taken.checked_add(Duration::from_millis(ms.checked_sub(sample.monotonic_ms)?))
        };
        let mut ms = window.cutoff_ms();
        let mut hard = anchored(ms)?;
        if let Some((last, prior)) = self.permit {
            ms = ms.min(last);
            hard = hard.min(prior.checked_sub(Duration::from_millis(last - ms))?);
        }
        self.permit = Some((ms, hard));
        let Some(ms) = window.observation_ms() else {
            return self.reservation.is_none().then_some(hard);
        };
        let mut bound = anchored(ms)?.min(window.observation_deadline()?);
        if let Some((last, prior)) = self.reservation {
            if Instant::now() >= prior {
                return None;
            }
            let shift = Duration::from_millis(ms.abs_diff(last));
            bound = bound.min(if ms >= last {
                prior.checked_add(shift)?
            } else {
                prior.checked_sub(shift)?
            });
        }
        self.reservation = Some((ms, bound));
        Some(hard.min(bound))
    }
}

fn supervise(
    unit: &mut impl Unit,
    mut window: Window,
    mut limits: Boundaries,
    mut clock: impl FnMut(&Boundaries, &AtomicU8) -> Option<Reading>,
    timing: Timing,
    latch: &AtomicU8,
    loss: &OnceLock<ReservationStop>,
) -> Outcome {
    let mut refused = None;
    loop {
        let intent = latch.load(Ordering::Acquire);
        if intent >= VETO {
            break;
        }
        let Some(reading) = clock(&limits, latch) else {
            break;
        };
        let sample = reading.taken;
        let Some(end) = limits.cutoff(&mut window, reading, intent) else {
            if intent == RUN && window.stopped_on_reservation_loss() {
                refused = limits.launch_deadline().map(|until| (sample, until));
            }
            break;
        };
        if Instant::now() >= end {
            break;
        }
        if intent == AUTHORIZED
            && latch
                .compare_exchange(AUTHORIZED, RUN, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            break;
        }
        match unit.try_exit() {
            Ok(Some(ok)) => {
                let still_valid = clock(&limits, latch)
                    .and_then(|s| limits.cutoff(&mut window, s, latch.load(Ordering::Acquire)));
                let state = latch.swap(DONE, Ordering::AcqRel);
                return if intent < RUN
                    || state >= VETO
                    || still_valid.is_none_or(|bound| Instant::now() >= bound.min(end))
                {
                    Outcome::Interrupted
                } else if ok {
                    Outcome::Completed
                } else {
                    Outcome::Failed
                };
            }
            Ok(None) => thread::park_timeout(
                timing
                    .interval
                    .min(end.saturating_duration_since(Instant::now())),
            ),
            Err(_) => break,
        }
    }
    let prior = latch.fetch_max(VETO, Ordering::AcqRel);
    let start = Instant::now();
    let mut sent = false;
    let report = refused.and_then(|(sample, until)| {
        let wall = SystemTime::now();
        let decision = Instant::now();
        (prior == RUN && sample <= decision && decision < until).then_some(ReservationStop {
            sample,
            decision,
            wall,
        })
    });
    let status = interrupt_and_confirm(unit, timing, || start.elapsed(), &mut sent);
    if let Some(record) = report
        && sent
        && status == Outcome::Interrupted
    {
        let _ = loss.set(record);
    }
    status
}

fn interrupt_and_confirm(
    unit: &mut impl Unit,
    timing: Timing,
    elapsed: impl Fn() -> Duration,
    sent: &mut bool,
) -> Outcome {
    let observed = || {
        if elapsed() < timing.confirm_within {
            Outcome::Interrupted
        } else {
            Outcome::Unconfirmed
        }
    };
    let live = match unit.try_exit() {
        Ok(Some(_)) => return observed(),
        Ok(None) => true,
        Err(_) => false,
    };
    *sent = unit.interrupt().is_ok() && live;
    while elapsed() < timing.confirm_within {
        if let Ok(Some(_)) = unit.try_exit() {
            return observed();
        }
        let left = timing.confirm_within.saturating_sub(elapsed());
        if !left.is_zero() {
            thread::park_timeout(timing.interval.min(left));
        }
    }
    Outcome::Unconfirmed
}

#[cfg(test)]
mod tests;
