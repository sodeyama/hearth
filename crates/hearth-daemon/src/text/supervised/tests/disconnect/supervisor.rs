use super::*;
use std::{
    io::{Read, Write},
    process::{Child as OwnerProcess, Stdio},
};

const MODE: &str = "HEARTH_TEST_MLX_INPUT_OWNER";

struct Owner(Option<mpsc::Sender<()>>);

impl Unit for Owner {
    fn try_exit(&mut self) -> std::io::Result<Option<bool>> {
        if let Some(ready) = self.0.take() {
            ready.send(()).unwrap();
        }
        Ok(None)
    }

    fn interrupt(&mut self) -> std::io::Result<()> {
        std::process::exit(76)
    }
}

#[test]
#[ignore = "private helper for the supervised MLX parent loss test"]
fn hold_input_for_one_guarded_driver() {
    if std::env::var_os(MODE).as_deref() != Some(std::ffi::OsStr::new("1")) {
        return;
    }
    let (mut guard, _) = setup(None);
    assert!(guard.window.start((guard.clock)().unwrap().sample));
    let (started, ready) = mpsc::channel();
    let watch = watchdog::watch(
        Owner(Some(started)),
        guard.window,
        guard.clock,
        guard.timing,
    )
    .unwrap();
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    let mut input = std::io::stdin().lock();
    let mut len = [0; 4];
    input.read_exact(&mut len).unwrap();
    let size = u32::from_be_bytes(len) as usize;
    assert!((1..=1024 * 1024).contains(&size));
    let mut data = vec![0; size];
    input.read_exact(&mut data).unwrap();
    let mut output = std::io::stderr().lock();
    output.write_all(&data).unwrap();
    output.flush().unwrap();
    let mut signal = [0; 1];
    input.read_exact(&mut signal).unwrap();
    assert_eq!(signal, [1]);
    assert!(!watch.finished());
    std::process::exit(75)
}

pub(super) struct Supervisor(OwnerProcess);
impl Drop for Supervisor {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

impl Supervisor {
    pub(super) fn attach(driver: &mut tokio::process::Command) -> (Self, ChildStdin) {
        let mut owner = Self(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "hold_input_for_one_guarded_driver",
                    "--nocapture",
                    "--ignored",
                    "--test-threads=1",
                ])
                .env_clear()
                .env(MODE, "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        driver.stdin(owner.0.stderr.take().unwrap());
        let input = ChildStdin::from_std(owner.0.stdin.take().unwrap()).unwrap();
        (owner, input)
    }

    pub(super) async fn verify(&mut self) {
        for _ in 0..100 {
            if let Some(code) = self.0.try_wait().unwrap() {
                assert_eq!(code.code(), Some(75));
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("supervisor did not exit at the requested phase");
    }
}
