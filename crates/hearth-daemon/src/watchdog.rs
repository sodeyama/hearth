use hearth_core::execution::{Action, Observation, Sample, Window};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    thread::{self, JoinHandle, Thread},
    time::{Duration, Instant},
};

const RUN: u8 = 0;
const FINISH: u8 = 1;
const VETO: u8 = 2;
const DONE: u8 = 3;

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
}

impl Control {
    fn request(&self, value: u8) -> bool {
        let before = self.latch.fetch_max(value, Ordering::AcqRel);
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
                .is_some_and(|total| total < Duration::from_millis(window.shutdown_ms().get()))
    }
}

pub fn watch<U: Unit>(
    unit: U,
    window: Window,
    clock: impl FnMut() -> Option<Reading> + Send + 'static,
    timing: Timing,
) -> io::Result<Watch> {
    let mut live = Live(Some(unit));
    if !timing.fits(&window) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "missing guard bounds",
        ));
    }
    let latch = Arc::new(AtomicU8::new(RUN));
    let state = latch.clone();
    let guard = thread::Builder::new()
        .name("hearth-stop".into())
        .spawn(move || {
            let closed = Closed(state);
            let outcome = supervise(live.0.as_mut().unwrap(), window, clock, timing, &closed.0);
            if outcome != Outcome::Unconfirmed {
                drop(live.0.take());
            }
            outcome
        })?;
    let control = Control {
        latch,
        guard: guard.thread().clone(),
    };
    Ok(Watch {
        control,
        guard: Some(guard),
    })
}

fn cutoff(window: &mut Window, reading: Reading, intent: u8) -> Option<Instant> {
    let Reading {
        sample,
        taken,
        observation,
    } = reading;
    if intent >= VETO
        || taken > Instant::now()
        || window.observe(sample, observation) != Action::Continue
    {
        return None;
    }
    if intent == FINISH && window.observe(sample, Observation::Finish) != Action::Continue {
        return None;
    }
    let remaining = window.cutoff_ms().checked_sub(sample.monotonic_ms)?;
    taken.checked_add(Duration::from_millis(remaining))
}

fn supervise(
    unit: &mut impl Unit,
    mut window: Window,
    mut clock: impl FnMut() -> Option<Reading>,
    timing: Timing,
    latch: &AtomicU8,
) -> Outcome {
    let mut limit = None::<Instant>;
    loop {
        let intent = latch.load(Ordering::Acquire);
        if intent >= VETO {
            break;
        }
        let Some(bound) = clock().and_then(|s| cutoff(&mut window, s, intent)) else {
            break;
        };
        let end = limit.map_or(bound, |old| old.min(bound));
        limit = Some(end);
        if Instant::now() >= end {
            break;
        }
        match unit.try_exit() {
            Ok(Some(ok)) => {
                let still_valid =
                    clock().and_then(|s| cutoff(&mut window, s, latch.load(Ordering::Acquire)));
                let state = latch.swap(DONE, Ordering::AcqRel);
                return if state >= VETO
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
    let start = Instant::now();
    if let Ok(Some(_)) = unit.try_exit() {
        return Outcome::Interrupted;
    }
    let _ = unit.interrupt();
    loop {
        if let Ok(Some(_)) = unit.try_exit() {
            return Outcome::Interrupted;
        }
        let Some(left) = timing.confirm_within.checked_sub(start.elapsed()) else {
            return Outcome::Unconfirmed;
        };
        thread::park_timeout(timing.interval.min(left));
    }
}

#[cfg(test)]
mod tests;
