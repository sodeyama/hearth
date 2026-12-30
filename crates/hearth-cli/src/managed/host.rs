use serde_json::{Value, json};
use std::time::{Duration, Instant};

type Report = (Value, Vec<String>);

const MAX_GAP: Duration = Duration::from_millis(250);

#[derive(Debug, PartialEq, Eq)]
struct Series {
    requested: u16,
    accepted: u16,
    gap: Option<Duration>,
    status: &'static str,
    modes: Vec<&'static str>,
}

impl Series {
    fn new(requested: u16) -> Self {
        Self {
            requested,
            accepted: 0,
            gap: None,
            status: "unavailable",
            modes: Vec::new(),
        }
    }

    fn collect(
        mut self,
        start: Instant,
        mut read: impl FnMut() -> (Instant, bool, Option<Vec<&'static str>>),
    ) -> Self {
        let mut last = start;
        for _ in 0..self.requested {
            let (at, consistent, modes) = read();
            let Some(interval) = at.checked_duration_since(last) else {
                self.status = "inconsistent";
                return self;
            };
            self.gap = self.gap.max(Some(interval));
            if interval >= MAX_GAP {
                self.status = "sampling_gap";
                return self;
            }
            let Some(modes) = modes else {
                return self;
            };
            if !consistent || (self.accepted != 0 && modes != self.modes) {
                self.status = "inconsistent";
                return self;
            }
            self.accepted += 1;
            self.modes = modes;
            last = at;
        }
        self.status = "consistent";
        self
    }

    fn report(&self) -> Report {
        let ms = self.gap.and_then(|d| u64::try_from(d.as_millis()).ok());
        let gap = ms.map_or_else(|| "unknown".into(), |v| format!("{v} ms"));
        let known = (self.status == "consistent").then_some(&self.modes);
        let modes = known.map_or_else(|| "unknown".into(), |names| names.join(", "));
        (
            json!({
                "ok":true, "observation":self.status, "requested":self.requested,
                "accepted":self.accepted, "max_gap_ms":ms, "sleep_modes":known,
                "supported":false, "managed_intake":false, "exclusive_pool":"unverified",
                "wake_fence":"unverified", "handoff":"unverified", "shutdown_bound_ms":null
            }),
            vec![
                format!(
                    "Local observation: {} ({}/{} samples, max gap {gap})",
                    self.status, self.accepted, self.requested
                ),
                format!("Advertised sleep modes: {modes}"),
                "Managed execution unsupported. Intake OFF.".into(),
                "Pool exclusion, wake fence, shutdown bound and handoff unverified.".into(),
            ],
        )
    }
}

fn parse_modes(bytes: &[u8]) -> Option<Vec<&'static str>> {
    const KNOWN: [&str; 4] = ["freeze", "standby", "mem", "disk"];
    if bytes.len() > 64 {
        return None;
    }
    let line = std::str::from_utf8(bytes.strip_suffix(b"\n")?).ok()?;
    let mut modes = Vec::new();
    for name in line.split(' ') {
        let mode = KNOWN.into_iter().find(|&known| known == name)?;
        if modes.contains(&mode) {
            return None;
        }
        modes.push(mode);
    }
    Some(modes)
}

pub(super) fn observe(count: u16) -> Report {
    use hearth_daemon::watchdog::BootWatch;
    let mut series = Series::new(count);
    if !cfg!(target_os = "linux") {
        series.status = "unsupported";
        return series.report();
    }
    inspect(series, BootWatch::capture, Instant::now)
}

fn inspect(
    series: Series,
    capture: impl FnOnce() -> Option<hearth_daemon::watchdog::BootWatch>,
    mut clock: impl FnMut() -> Instant,
) -> Report {
    use std::io::Read;
    let start = clock();
    let watch = capture();
    let mut first = true;
    series
        .collect(start, || {
            let Some(watch) = watch.as_ref() else {
                return (clock(), false, None);
            };
            if !first {
                std::thread::sleep(Duration::from_millis(100));
            }
            first = false;
            let mut bytes = Vec::new();
            let modes = std::fs::File::open("/sys/power/state")
                .and_then(|f| f.take(65).read_to_end(&mut bytes))
                .ok()
                .and_then(|_| parse_modes(&bytes));
            let valid = watch.current();
            (clock(), valid, modes)
        })
        .report()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kernel_listing_is_bounded_and_only_known_modes_are_repeated_to_the_owner() {
        assert_eq!(
            parse_modes(b"freeze mem disk\n").unwrap(),
            ["freeze", "mem", "disk"]
        );
        for bad in [
            b"".as_slice(),
            b"\n",
            b"none\n",
            b"mem  disk\n",
            b"disk disk\n",
            b"standby",
            b"mem\ndisk\n",
            b"mem\0\n",
            &[b'a'; 65],
            &[0xff, b'\n'],
        ] {
            assert_eq!(parse_modes(bad), None);
        }
    }

    #[test]
    fn failed_initial_read_still_counts_towards_the_observed_gap() {
        let t = Instant::now();
        for (ms, status) in [
            (0, "unavailable"),
            (249, "unavailable"),
            (250, "sampling_gap"),
            (300, "sampling_gap"),
        ] {
            let captured = std::cell::Cell::new(false);
            let mut calls = 0;
            let (data, _) = inspect(
                Series::new(3),
                || {
                    captured.set(true);
                    None
                },
                || {
                    calls += 1;
                    if captured.get() {
                        t + Duration::from_millis(ms)
                    } else {
                        t
                    }
                },
            );
            assert_eq!(calls, 2);
            assert_eq!(data["accepted"], 0);
            assert_eq!(data["observation"], status);
            assert_eq!(data["max_gap_ms"], ms);
            assert_eq!(data["managed_intake"], false);
            assert!(data["sleep_modes"].is_null());
        }
    }

    #[test]
    fn loss_and_gaps_end_an_observation_even_if_later_samples_would_pass() {
        let t = Instant::now();
        let first = t + Duration::from_millis(2);
        let end = first + MAX_GAP;
        let good = Some(vec!["freeze", "mem"]);
        let early = end - Duration::from_millis(1);
        for (when, valid, modes, status) in [
            (early, true, good.clone(), "consistent"),
            (end, true, good.clone(), "sampling_gap"),
            (end + MAX_GAP, true, good.clone(), "sampling_gap"),
            (t, true, good.clone(), "inconsistent"),
            (early, false, good.clone(), "inconsistent"),
            (early, true, Some(vec!["disk"]), "inconsistent"),
            (early, true, None, "unavailable"),
        ] {
            let mut input = [
                (first, true, good.clone()),
                (when, valid, modes),
                (end, true, good.clone()),
            ]
            .into_iter();
            let series = Series::new(3).collect(t, || input.next().unwrap());
            assert_eq!(series.status, status);
            assert_eq!(series.accepted, if status == "consistent" { 3 } else { 1 });
            assert_eq!(input.len(), usize::from(status != "consistent"));
            let (data, _) = series.report();
            assert_eq!(data["managed_intake"], false);
            assert_eq!(data["supported"], false);
            assert!(data["shutdown_bound_ms"].is_null());
        }
        let series = Series::new(2).collect(t, || (t + MAX_GAP, true, good.clone()));
        assert_eq!(series.accepted, 0);
        assert_eq!(series.status, "sampling_gap");
    }
}
