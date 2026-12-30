use super::Boundaries;
use std::time::{Duration, Instant};

#[cfg(test)]
pub(crate) const ARM: &str = include_str!("deadline.py");
pub(crate) const DRIVER: &str = concat!(
    include_str!("deadline.py"),
    "\nimport runpy\nrunpy.run_path(sys.argv[1], run_name='__main__')\n"
);

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn clocks() -> Option<[Duration; 2]> {
    use rustix::time::{ClockId, DynamicClockId, clock_gettime_dynamic};

    #[cfg(target_os = "macos")]
    let clock = ClockId::Monotonic;
    #[cfg(target_os = "linux")]
    let clock = ClockId::Boottime;
    let read = |id| {
        let t = clock_gettime_dynamic(DynamicClockId::Known(id)).ok()?;
        Duration::try_from(t).ok()
    };
    Some([read(clock)?, read(ClockId::Realtime)?])
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn clocks() -> Option<[Duration; 2]> {
    None
}

fn header(until: Instant) -> Option<[u8; 16]> {
    let clocks = clocks()?;
    let left = until.checked_duration_since(Instant::now())?;
    if left.is_zero() || left > Duration::from_secs(60) {
        return None;
    }
    let mut bytes = [0; 16];
    for (chunk, at) in bytes.chunks_exact_mut(8).zip(clocks) {
        let end = u64::try_from(at.checked_add(left)?.as_nanos()).ok()?;
        chunk.copy_from_slice(&end.to_be_bytes());
    }
    Some(bytes)
}

impl Boundaries {
    pub(crate) fn frame_driver(&self, line: &mut Vec<u8>) -> Option<()> {
        let bytes = header(self.permit?.1)?;
        line.splice(0..0, bytes);
        Some(())
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use std::{
        io::Write,
        os::unix::process::ExitStatusExt,
        process::{Command, Stdio},
    };

    fn python(program: &str) -> std::process::Child {
        Command::new("python3")
            .args(["-I", "-B", "-c", &format!("{ARM}\n{program}")])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap()
    }

    #[test]
    fn the_timer_header_is_host_only_and_leaves_the_request_intact() {
        let request = b"{\"work\":1}\n";
        let mut data = request.to_vec();
        let mut limits = Boundaries::default();
        assert!(limits.frame_driver(&mut data).is_none());
        let until = Instant::now() + Duration::from_secs(10);
        limits.permit = Some((10_100, until));
        limits.reservation = Some((200, Instant::now() + Duration::from_millis(100)));
        limits.frame_driver(&mut data).unwrap();
        let mut child = python("sys.stdout.buffer.write(sys.stdin.buffer.readline())");
        child.stdin.take().unwrap().write_all(&data).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, request);
        assert!(header(Instant::now()).is_none());
        assert!(header(Instant::now() + Duration::from_secs(61)).is_none());
    }

    #[test]
    fn only_an_empty_pipe_reports_no_input() {
        for size in 0..16 {
            let mut child = python("print('started')");
            child
                .stdin
                .take()
                .unwrap()
                .write_all(&[1; 16][..size])
                .unwrap();
            let out = child.wait_with_output().unwrap();
            assert_eq!(out.status.code(), Some(if size == 0 { 66 } else { 1 }));
            assert!(out.stdout.is_empty());
        }
    }

    #[test]
    fn truncated_and_inconsistent_headers_never_reach_the_driver() {
        let good = header(Instant::now() + Duration::from_secs(10)).unwrap();
        let shorter = header(Instant::now() + Duration::from_secs(3)).unwrap();
        let mut mixed = good;
        mixed[..8].copy_from_slice(&shorter[..8]);
        for bytes in [&good[..15], &[0; 16], &mixed, &[255; 16]] {
            let mut child = python("print('started')");
            let mut data = bytes.to_vec();
            if bytes.len() == 16 {
                data.extend_from_slice(b"{}\n");
            }
            child.stdin.take().unwrap().write_all(&data).unwrap();
            let out = child.wait_with_output().unwrap();
            assert_eq!(out.status.code(), Some(1));
            assert!(out.stdout.is_empty());
        }
    }

    #[test]
    fn a_valid_deadline_without_one_complete_request_does_not_start_the_driver() {
        for body in ["", "{", "{}", "{}junk\n", "[]\n", "\n"] {
            let prefix = header(Instant::now() + Duration::from_secs(10)).unwrap();
            let mut child = python("print('started')");
            let mut input = child.stdin.take().unwrap();
            input.write_all(&prefix).unwrap();
            input.write_all(body.as_bytes()).unwrap();
            drop(input);
            let out = child.wait_with_output().unwrap();
            assert_eq!(out.status.code(), Some(1));
            assert!(out.stdout.is_empty());
        }
    }

    #[test]
    fn without_a_guard_the_process_expires_even_with_the_pipe_open() {
        let mut child = python("print('armed', flush=True)\ntime.sleep(5)");
        let mut held = child.stdin.take().unwrap();
        let end = Instant::now() + Duration::from_millis(1500);
        let prefix = header(end).unwrap();
        held.write_all(&prefix).unwrap();
        std::thread::sleep(Duration::from_millis(650));
        held.write_all(b"{}\n").unwrap();
        let out = child.wait_with_output().unwrap();
        let observed = Instant::now();
        drop(held);
        assert_eq!(out.stdout, b"armed\n");
        assert_eq!(out.status.signal(), Some(14));
        assert!(observed >= end - Duration::from_millis(150));
        assert!(observed < end + Duration::from_millis(500));
    }

    #[test]
    fn an_old_prefix_cannot_restart_a_budget_after_input_stalls() {
        let prefix = header(Instant::now() + Duration::from_millis(180)).unwrap();
        let mut child = python("print('started')");
        let mut input = child.stdin.take().unwrap();
        input.write_all(&prefix[..8]).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let mut rest = prefix[8..].to_vec();
        rest.extend_from_slice(b"{}\n");
        input.write_all(&rest).unwrap();
        drop(input);
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
    }
}
