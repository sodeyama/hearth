use super::*;
use crate::watchdog;
use std::{
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::oneshot;

#[derive(Default)]
struct Reports {
    lost: AtomicBool,
    running: AtomicBool,
    exit: OnceLock<Terminal>,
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
        self.0.exit.get()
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
        self.witness.0.lost.store(true, Ordering::Release);
        if let Some(tx) = self.veto.take() {
            let _ = tx.send(());
        }
        Ok(())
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
    async fn follow(&self, engine: &LocalEngine, unit: &Unit, mut veto: oneshot::Receiver<()>) {
        let normal = async {
            while !self.0.running.load(Ordering::Acquire) {
                match engine.state(unit).await? {
                    State::Created => tokio::time::sleep(Duration::from_millis(50)).await,
                    State::Running => self.0.running.store(true, Ordering::Release),
                    State::Exited { .. } => return Err(unknown()),
                }
            }
            loop {
                if let Some(value) = engine.exit(unit).await? {
                    return io::Result::Ok(value);
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        };
        tokio::select! {
            biased;
            _=&mut veto=>{},
            observed=normal=>match observed{
                Ok(value)=>{let _=self.0.exit.set(value);return;}
                Err(_)=>self.0.lost.store(true,Ordering::Release)
            }
        }
        self.0.lost.store(true, Ordering::Release);
        let limit = std::time::Instant::now() + Duration::from_secs(8);
        loop {
            if let Ok(value) = engine.interrupt(unit).await {
                let _ = self.0.exit.set(value);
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
        let engine = self.clone();
        let target = unit.clone();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        std::thread::Builder::new()
            .name("hearth-container".into())
            .spawn(move || {
                runtime.block_on(observer.follow(&engine, &target, rx));
            })?;
        Ok((monitor, witness))
    }
}

#[cfg(test)]
pub(super) fn disconnected(
    engine: LocalEngine,
    unit: Unit,
) -> (Monitor, Witness, tokio::task::JoinHandle<()>) {
    let (monitor, observer, rx) = channel();
    let witness = monitor.witness.clone();
    let task = tokio::spawn(async move { observer.follow(&engine, &unit, rx).await });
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
            .set(u.corroborate(&bytes, b"0", &bytes).unwrap())
            .unwrap();
        assert!(monitor.try_exit().is_err());
        monitor.interrupt().unwrap();
        assert_eq!(monitor.try_exit().unwrap(), Some(true));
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
