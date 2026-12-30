use super::*;
use crate::watchdog;
use std::{
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::oneshot;

#[derive(Default)]
struct Reports {
    lost: AtomicBool,
    running: AtomicBool,
    reaping: AtomicBool,
    exit: OnceLock<(Terminal, Instant, SystemTime)>,
}

#[derive(Clone)]
pub struct Witness(Arc<Reports>);

impl Witness {
    pub fn observed_running(&self) -> bool {
        self.0.running.load(Ordering::Acquire)
            && !self.0.lost.load(Ordering::Acquire)
            && self.exit().is_none()
    }

    pub fn exit(&self) -> Option<&Terminal> {
        self.0.exit.get().map(|(exit, ..)| exit)
    }

    pub(super) fn confirmed(
        &self,
        outcome: watchdog::Outcome,
    ) -> Option<(&Terminal, Instant, SystemTime)> {
        if outcome == watchdog::Outcome::Unconfirmed {
            return None;
        }
        self.0
            .exit
            .get()
            .map(|(record, at, wall)| (record, *at, *wall))
    }
}

pub struct Monitor {
    witness: Witness,
    veto: Option<oneshot::Sender<()>>,
}

impl watchdog::Unit for Monitor {
    fn try_exit(&mut self) -> io::Result<Option<bool>> {
        let value = self.witness.exit();
        if self.veto.is_some() && self.witness.0.lost.load(Ordering::Acquire) {
            return Err(unknown());
        }
        Ok(value.map(|t| {
            t.status()
                == State::Exited {
                    code: 0,
                    oom: false,
                }
        }))
    }

    fn interrupt(&mut self) -> io::Result<()> {
        self.signal();
        Ok(())
    }
}

impl Monitor {
    pub(super) fn signal(&mut self) -> bool {
        let prior = self.witness.0.lost.swap(true, Ordering::AcqRel);
        let sent = self.veto.take().is_some_and(|tx| tx.send(()).is_ok());
        sent && !prior && self.witness.exit().is_none()
    }
}

struct Observer(Arc<Reports>);

impl Drop for Observer {
    fn drop(&mut self) {
        if self.0.exit.get().is_none() {
            self.0.lost.store(true, Ordering::Release);
        }
    }
}

impl Observer {
    async fn follow(&self, engine: &LocalEngine, unit: &Unit) {
        while !self.0.lost.load(Ordering::Acquire) {
            if self.0.running.load(Ordering::Acquire) {
                match engine.exit(unit).await {
                    Ok(Some(value)) => {
                        let _ = self.0.exit.set((value, Instant::now(), SystemTime::now()));
                        return;
                    }
                    Ok(None) => tokio::time::sleep(Duration::from_millis(300)).await,
                    Err(_) => break,
                }
            } else {
                match engine.state(unit).await {
                    Ok(State::Created) => tokio::time::sleep(Duration::from_millis(50)).await,
                    Ok(State::Running) => self.0.running.store(true, Ordering::Release),
                    _ => break,
                }
            }
        }
        self.stop(engine, unit).await;
    }

    async fn fallback(&self, engine: &LocalEngine, unit: &Unit, mut veto: oneshot::Receiver<()>) {
        while !self.0.lost.load(Ordering::Acquire) && self.0.exit.get().is_none() {
            tokio::select! {
                _=&mut veto => break,
                _=tokio::time::sleep(Duration::from_millis(20)) => {}
            }
        }
        self.stop(engine, unit).await;
    }

    async fn stop(&self, engine: &LocalEngine, unit: &Unit) {
        if self.0.exit.get().is_some() {
            return;
        }
        self.0.lost.store(true, Ordering::Release);
        let limit = std::time::Instant::now() + Duration::from_secs(8);
        while self.0.reaping.swap(true, Ordering::AcqRel) {
            if self.0.exit.get().is_some() || std::time::Instant::now() >= limit {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        struct Holding<'a>(&'a AtomicBool);
        impl Drop for Holding<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _holding = Holding(&self.0.reaping);
        if self.0.exit.get().is_some() {
            return;
        }
        loop {
            if let Ok(value) = engine.interrupt(unit).await {
                let _ = self.0.exit.set((value, Instant::now(), SystemTime::now()));
                return;
            }
            if std::time::Instant::now() >= limit {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

fn channel() -> (Monitor, Observer, oneshot::Receiver<()>) {
    let state = Arc::new(Reports::default());
    let (tx, rx) = oneshot::channel();
    let monitor = Monitor {
        witness: Witness(state.clone()),
        veto: Some(tx),
    };
    (monitor, Observer(state), rx)
}

impl LocalEngine {
    pub async fn monitor_running(&self, unit: &Unit) -> io::Result<(Monitor, Witness)> {
        if self.state(unit).await? != State::Running {
            return Err(unknown());
        }
        self.observe_unit(unit, true)
    }

    pub fn monitor_starting(&self, unit: &Unit) -> io::Result<(Monitor, Witness)> {
        self.observe_unit(unit, false)
    }

    fn observe_unit(&self, unit: &Unit, running: bool) -> io::Result<(Monitor, Witness)> {
        let (monitor, observer, rx) = channel();
        observer.0.running.store(running, Ordering::Release);
        let witness = monitor.witness.clone();
        self.arm_fallback(unit, &witness, rx)?;
        let engine = self.clone();
        let target = unit.clone();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        std::thread::Builder::new()
            .name("hearth-container".into())
            .spawn(move || {
                runtime.block_on(observer.follow(&engine, &target));
            })?;
        Ok((monitor, witness))
    }

    fn arm_fallback(
        &self,
        unit: &Unit,
        witness: &Witness,
        rx: oneshot::Receiver<()>,
    ) -> io::Result<()> {
        let fallback = Observer(witness.0.clone());
        let engine = self.clone();
        let target = unit.clone();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        std::thread::Builder::new()
            .name("hearth-container-stop".into())
            .spawn(move || runtime.block_on(fallback.fallback(&engine, &target, rx)))?;
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn disconnected(
    engine: LocalEngine,
    unit: Unit,
) -> (Monitor, Witness, tokio::task::JoinHandle<()>) {
    let (monitor, observer, rx) = channel();
    let witness = monitor.witness.clone();
    engine.arm_fallback(&unit, &witness, rx).unwrap();
    let task = tokio::spawn(async move { observer.follow(&engine, &unit).await });
    (monitor, witness, task)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watchdog::Unit as _;
    use tokio::sync::oneshot::error::TryRecvError;

    #[test]
    fn a_watchdog_never_waits_for_a_stalled_observer_and_notifies_loss_once() {
        let (mut monitor, observer, mut rx) = channel();
        for _ in 0..10 {
            assert_eq!(monitor.try_exit().unwrap(), None);
        }
        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
        monitor.interrupt().unwrap();
        monitor.interrupt().unwrap();
        assert_eq!(rx.try_recv(), Ok(()));
        assert_eq!(monitor.try_exit().unwrap(), None);
        drop(observer);
        assert!(monitor.witness.exit().is_none());
    }

    #[test]
    fn a_zero_exit_after_lost_observations_is_not_a_success() {
        let (mut monitor, observer, _rx) = channel();
        observer.0.lost.store(true, Ordering::Release);
        let u = super::super::tests::unit();
        let mut finished = super::super::tests::exited(&u);
        finished["code"] = serde_json::json!(0);
        let bytes = serde_json::to_vec(&finished).unwrap();
        observer
            .0
            .exit
            .set((
                u.corroborate(&bytes, b"0", &bytes).unwrap(),
                Instant::now(),
                SystemTime::now(),
            ))
            .unwrap();
        assert!(monitor.try_exit().is_err());
        monitor.interrupt().unwrap();
        assert_eq!(monitor.try_exit().unwrap(), Some(true));
    }

    #[test]
    fn a_late_exit_stays_available_for_reconciliation_only() {
        use watchdog::Outcome::{Interrupted, Unconfirmed};
        let (monitor, observer, _) = channel();
        let witness = monitor.witness.clone();
        assert!(witness.confirmed(Interrupted).is_none());
        let unit = super::super::tests::unit();
        let row = super::super::tests::exited(&unit);
        let bytes = serde_json::to_vec(&row).unwrap();
        let status = row["code"].to_string();
        let record = unit.corroborate(&bytes, status.as_bytes(), &bytes).unwrap();
        let first = Instant::now();
        let wall = SystemTime::UNIX_EPOCH + Duration::from_secs(1200);
        observer.0.exit.set((record.clone(), first, wall)).unwrap();
        assert!(
            observer
                .0
                .exit
                .set((
                    record.clone(),
                    first + Duration::from_secs(1),
                    wall + Duration::from_secs(1)
                ))
                .is_err()
        );
        assert!(witness.confirmed(Unconfirmed).is_none());
        assert_eq!(witness.exit(), Some(&record));
        assert_eq!(witness.confirmed(Interrupted), Some((&record, first, wall)));
    }

    #[test]
    fn losing_either_watcher_forces_a_veto_and_never_proves_an_exit() {
        let (monitor, _observer, mut rx) = channel();
        drop(monitor);
        assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));
        let (mut monitor, observer, _rx) = channel();
        drop(observer);
        assert!(monitor.try_exit().is_err());
        monitor.interrupt().unwrap();
        assert!(monitor.try_exit().unwrap().is_none());
    }
}
