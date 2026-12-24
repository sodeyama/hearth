//! The driver is written in Python, and so are its tests.

use std::path::Path;
use std::process::Command;

#[test]
fn the_driver_passes_its_own_tests() {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/driver_tests.py");
    let output = Command::new("python3")
        .args(["-I", "-B", "-X", "utf8"])
        .arg(tests)
        .output()
        .expect("python3 is installed");
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{log}");
    assert!(log.contains("\nOK"), "{log}");
}
