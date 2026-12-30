use super::*;
use crate::setup::reservations::outer::{Allocation, AllocationReply, OUTER_LIMIT, OuterWatch};
use std::io::{BufRead, Read, Write};
use std::sync::mpsc;

fn exchange(challenge: &str) -> Option<AllocationReply> {
    {
        let mut out = std::io::stdout().lock();
        writeln!(out, "hearth-allocation {challenge}").ok()?;
        out.flush().ok()?;
    }
    let mut response = Vec::new();
    std::io::stdin()
        .lock()
        .take(4097)
        .read_until(b'\n', &mut response)
        .ok()?;
    if response.len() > 4096 || response.pop()? != b'\n' {
        return None;
    }
    serde_json::from_slice(&response).ok()
}

pub(super) fn connect(r: Reservation) -> Arc<OuterWatch> {
    let deadline = Duration::from_millis(BUDGET.get());
    let local = Duration::from_millis(MONITOR_MS + 250) + TIMING.confirm_within + TIMING.interval;
    assert!(local + OUTER_LIMIT < deadline);
    let pin = std::env::var("HEARTH_TEST_ALLOCATION").expect("operator pin required");
    assert!(pin.len() <= 4096);
    let pin: Allocation = serde_json::from_str(&pin).expect("invalid allocation");
    let (watch, mut probe) = OuterWatch::bind(pin, r).expect("allocation mismatch");
    let gate = Arc::downgrade(&watch);
    let (send, ready) = mpsc::sync_channel(1);
    thread::spawn(move || {
        if !probe.refresh(exchange) || send.send(()).is_err() {
            return;
        }
        loop {
            thread::sleep(Duration::from_millis(200));
            if gate.strong_count() <= 1 || !probe.refresh(exchange) {
                break;
            }
        }
    });
    ready
        .recv_timeout(OUTER_LIMIT)
        .expect("missing observation");
    assert!(watch.covers(r));
    watch
}
