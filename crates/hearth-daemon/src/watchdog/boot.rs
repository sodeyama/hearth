use std::sync::Mutex;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Epoch {
    boot: [u8; 16],
    suspended: u64,
}

#[derive(Clone, Copy)]
struct Stamp {
    epoch: Epoch,
    start: u64,
    boot: u64,
    wall: u64,
    end: u64,
}

impl Stamp {
    fn bounded(&self) -> bool {
        self.epoch.boot != [0; 16]
            && self.boot >= self.start
            && self.wall > 0
            && self
                .end
                .checked_sub(self.start)
                .is_some_and(|n| n < 20_000_000)
    }

    fn consistent(&self, anchor: Self, last: Self) -> bool {
        let offset = |t: Self| i128::from(t.wall) - i128::from(t.boot);
        self.bounded()
            && self.epoch == anchor.epoch
            && self.start >= last.end
            && self.boot >= last.boot
            && self.wall >= last.wall
            && offset(*self).abs_diff(offset(anchor)) < 250_000_000
            && self.boot.saturating_sub(self.end) <= anchor.boot - anchor.start
            && anchor.boot.saturating_sub(anchor.end) <= self.boot - self.start
    }
}

#[cfg(target_os = "linux")]
fn identity() -> Option<Epoch> {
    let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    let id = id.strip_suffix('\n')?;
    if id.len() != 36 || id.match_indices('-').map(|(at, _)| at).ne([8, 13, 18, 23]) {
        return None;
    }
    let mut boot = [0; 16];
    hex::decode_to_slice(id.replace('-', ""), &mut boot).ok()?;
    let count = std::fs::read_to_string("/sys/power/suspend_stats/success").ok()?;
    let suspended = count.strip_suffix('\n')?.parse().ok()?;
    Some(Epoch { boot, suspended })
}

#[cfg(target_os = "linux")]
fn sample() -> Option<Stamp> {
    use rustix::time::{ClockId, DynamicClockId, clock_gettime_dynamic};
    use std::time::Duration;

    let ns = |id| {
        let t = clock_gettime_dynamic(DynamicClockId::Known(id)).ok()?;
        u64::try_from(Duration::try_from(t).ok()?.as_nanos()).ok()
    };
    let start = ns(ClockId::Monotonic)?;
    let epoch = identity()?;
    let boot = ns(ClockId::Boottime)?;
    let wall = ns(ClockId::Realtime)?;
    if epoch != identity()? {
        return None;
    }
    Some(Stamp {
        epoch,
        start,
        boot,
        wall,
        end: ns(ClockId::Monotonic)?,
    })
}

#[cfg(not(target_os = "linux"))]
fn sample() -> Option<Stamp> {
    None
}

pub struct BootWatch {
    anchor: Stamp,
    last: Mutex<Option<Stamp>>,
}

impl BootWatch {
    pub fn capture() -> Option<Self> {
        Self::begin(sample()?)
    }

    fn begin(first: Stamp) -> Option<Self> {
        first.bounded().then(|| Self {
            anchor: first,
            last: Mutex::new(Some(first)),
        })
    }

    pub fn generation(&self) -> u64 {
        use hearth_core::SigningPayload;
        use sha2::{Digest, Sha256};
        let p = SigningPayload::new("hearth/linux/boot/v1")
            .field(self.anchor.epoch.boot)
            .field(self.anchor.epoch.suspended.to_be_bytes());
        let hash = Sha256::digest(p.as_bytes());
        u64::from_be_bytes(hash[..8].try_into().expect("eight digest bytes"))
    }

    pub fn current(&self) -> bool {
        self.check(sample)
    }

    fn check(&self, read: impl FnOnce() -> Option<Stamp>) -> bool {
        let Ok(mut last) = self.last.lock() else {
            return false;
        };
        let Some(prev) = last.take() else {
            return false;
        };
        *last = read().filter(|s| s.consistent(self.anchor, prev));
        last.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_at(at: u64) -> Stamp {
        Stamp {
            epoch: Epoch {
                boot: [7; 16],
                suspended: 2,
            },
            start: at,
            boot: at + 10_500,
            wall: at + 9_000_000_000,
            end: at + 1000,
        }
    }

    #[test]
    fn a_lost_or_delayed_sample_cannot_be_repaired_by_another_good_read() {
        let good = sample_at(2_000_000_000);
        let mut reboot = good;
        reboot.epoch.boot[0] += 1;
        let mut wake = good;
        wake.epoch.suspended += 1;
        for bad in [
            None,
            Some(reboot),
            Some(wake),
            Some(sample_at(10_001)),
            Some(Stamp {
                end: good.start - 1,
                ..good
            }),
            Some(Stamp {
                end: good.start + 20_000_000,
                ..good
            }),
            Some(Stamp {
                wall: good.wall + 250_000_000,
                ..good
            }),
            Some(Stamp {
                wall: good.wall - 250_000_000,
                ..good
            }),
            Some(Stamp {
                boot: good.boot + 1_001,
                ..good
            }),
            Some(Stamp {
                boot: good.boot - 1_001,
                ..good
            }),
        ] {
            let gate = BootWatch::begin(sample_at(1)).unwrap();
            assert!(gate.check(|| Some(sample_at(10_000))));
            assert!(!gate.check(|| bad));
            assert!(!gate.check(|| Some(good)));
            let fresh = BootWatch::begin(good).unwrap();
            assert!(fresh.check(|| Some(sample_at(good.end))));
        }
    }

    #[test]
    fn offsets_must_keep_overlapping_the_original_observation() {
        let gate = BootWatch::begin(sample_at(0)).unwrap();
        let mut reading = sample_at(100_000);
        reading.boot += 999;
        assert!(gate.check(|| Some(reading)));
        let mut later = sample_at(200_000);
        later.boot += 1001;
        assert!(!gate.check(|| Some(later)));
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires a readable host boot ID and kernel suspend counters"]
    fn the_kernel_observation_remains_consistent_while_awake() {
        let watch = BootWatch::capture().unwrap();
        for _ in 0..100 {
            assert!(watch.current());
        }
    }
}
