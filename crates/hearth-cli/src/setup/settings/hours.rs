use super::{Profile, Window};
use crate::setup::schema::Role;
use chrono::{DateTime, Datelike, NaiveTime, Timelike};
use hearth_core::execution::Sample;

const DAY: i64 = 86_400_000;
const MINUTE: i64 = 60_000;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Hours {
    pub day_start_ms: i64,
    pub window_end_ms: i64,
    pub allowance_ms: i64,
}

fn millis(time: &str) -> Option<i64> {
    Some(
        i64::from(
            NaiveTime::parse_from_str(time, "%H:%M")
                .ok()?
                .num_seconds_from_midnight(),
        ) * 1000,
    )
}

fn closes(window: &Window, weekday: u8, elapsed: i64) -> Option<i64> {
    let starts = millis(&window.start)?;
    let ends = millis(&window.end)?;
    let today = window.days.contains(&weekday);
    if starts < ends {
        (today && (starts..ends).contains(&elapsed)).then_some(ends)
    } else if elapsed >= starts && today {
        Some(DAY)
    } else {
        let previous = if weekday == 1 { 7 } else { weekday - 1 };
        (elapsed < ends && window.days.contains(&previous)).then_some(ends)
    }
}

impl Profile {
    pub fn worker_hours(&self, at: Sample) -> Option<Hours> {
        self.validate().ok()?;
        if !self.roles.contains(&Role::Worker) {
            return None;
        }
        let windows: Vec<Window> = serde_json::from_value(self.get("worker.schedule")).ok()?;
        let zone = windows.first()?.utc_offset_minutes;
        let allowed = self.get("worker.daily_minutes").as_i64()?;
        if allowed <= 0 || windows.iter().any(|w| w.utc_offset_minutes != zone) {
            return None;
        }
        let earliest = at
            .unix_ms
            .checked_sub(i64::from(at.error_ms))
            .filter(|e| *e > 0)?;
        let latest = at.unix_ms.checked_add(i64::from(at.error_ms))?;
        let wall = earliest.checked_add(i64::from(zone) * MINUTE)?;
        let weekday = DateTime::from_timestamp_millis(wall)?
            .weekday()
            .number_from_monday() as u8;
        let elapsed = wall.rem_euclid(DAY);
        let day_start_ms = earliest - elapsed;
        let close = windows
            .iter()
            .filter_map(|w| closes(w, weekday, elapsed))
            .min()?;
        let window_end_ms = day_start_ms.checked_add(close)?;
        (latest < window_end_ms).then_some(Hours {
            day_start_ms,
            window_end_ms,
            allowance_ms: allowed * MINUTE,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};
    use serde_json::json;

    fn moment(day: u32, h: u32, m: u32) -> Sample {
        Sample {
            unix_ms: Utc
                .with_ymd_and_hms(2026, 12, day, h, m, 0)
                .unwrap()
                .timestamp_millis(),
            error_ms: 0,
            monotonic_ms: 0,
            wake_generation: 2,
        }
    }

    fn weekly() -> Profile {
        Profile {
            roles: [Role::Worker].into(),
            settings: [
                (
                    "worker.schedule".into(),
                    json!([{"days":[7],"start":"23:30","end":"01:15","utc_offset_minutes":540},
                   {"days":[1],"start":"12:00","end":"13:00","utc_offset_minutes":540}]),
                ),
                ("worker.daily_minutes".into(), json!(15)),
            ]
            .into(),
        }
    }

    #[test]
    fn overnight_uses_the_starting_day_and_a_new_budget_at_local_midnight() {
        let p = weekly();
        assert_eq!(p.worker_hours(moment(27, 14, 29)), None);
        let first = p.worker_hours(moment(27, 14, 30)).unwrap();
        assert_eq!(first.window_end_ms, moment(27, 15, 0).unix_ms);
        assert_eq!(first.allowance_ms, 15 * MINUTE);
        let second = p.worker_hours(moment(27, 15, 0)).unwrap();
        assert_eq!(second.day_start_ms, first.window_end_ms);
        assert_eq!(second.window_end_ms, moment(27, 16, 15).unix_ms);
        assert_eq!(p.worker_hours(moment(27, 16, 15)), None);
        assert!(p.worker_hours(moment(28, 3, 0)).is_some());
        assert_eq!(p.worker_hours(moment(28, 4, 0)), None);
        assert_eq!(p.worker_hours(moment(28, 15, 10)), None);
    }

    #[test]
    fn a_sample_may_not_straddle_a_boundary_or_an_ambiguous_offset() {
        let mut p = weekly();
        for base in [
            moment(27, 14, 30),
            moment(27, 15, 0),
            moment(27, 16, 15),
            moment(28, 3, 0),
        ] {
            assert_eq!(
                p.worker_hours(Sample {
                    error_ms: 1,
                    ..base
                }),
                None
            );
        }
        let at = moment(28, 3, 30);
        for ms in [0, i64::MIN, i64::MAX] {
            assert_eq!(
                p.worker_hours(Sample {
                    unix_ms: ms,
                    error_ms: 1,
                    ..at
                }),
                None
            );
        }
        assert_eq!(Profile::default().worker_hours(at), None);
        p.settings.remove("worker.daily_minutes");
        assert_eq!(p.worker_hours(at), None);
        p = weekly();
        p.settings.get_mut("worker.schedule").unwrap()[0]["utc_offset_minutes"] = json!(480);
        assert_eq!(p.worker_hours(at), None);
        p.settings.remove("worker.schedule");
        assert_eq!(p.worker_hours(at), None);
    }
}
