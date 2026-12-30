use super::*;
use std::{
    fs::{self, File},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
};

pub(super) fn directory() -> PathBuf {
    let dir = PathBuf::from(
        std::env::var_os("HEARTH_TEST_TRIAL_EVIDENCE")
            .expect("a fresh private evidence directory is required"),
    );
    create(dir)
}

fn create(dir: PathBuf) -> PathBuf {
    let parent = dir.parent().unwrap();
    assert!(
        parent.is_absolute() && parent.canonicalize().unwrap().as_os_str() == parent.as_os_str()
    );
    crate::setup::roots::controller_dir(parent).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    crate::setup::roots::controller_dir(&dir).unwrap();
    File::open(parent).unwrap().sync_all().unwrap();
    dir
}

fn keep(dir: &Path, record: &serde_json::Value) -> String {
    let path = dir.join("trial.json");
    let bytes = serde_json::to_vec(record).unwrap();
    assert!(bytes.len() <= 65536);
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    file.write_all(&bytes).unwrap();
    file.sync_all().unwrap();
    drop(file);
    File::open(dir).unwrap().sync_all().unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes);
    hearth_client::auth::sha256_hex(&bytes)
}

pub(super) struct Record<'a> {
    pub watch: &'a outer::OuterWatch,
    pub terminal: &'a hearth_daemon::custody::Terminal,
    pub unit: &'a Unit,
    pub handback: &'a Signed<Handback>,
    pub receipt: Receipt,
    pub activity: i64,
    pub withdrawal: Option<(i64, i64)>,
    pub observed: i64,
    pub checked: i64,
    pub returned: i64,
}

impl Record<'_> {
    pub(super) fn retain(&self, dir: &Path) {
        let saved = self.unit.retain(dir, self.terminal.clone()).unwrap();
        saved.verify(self.unit).unwrap();
        assert_eq!(self.receipt.exit.proof, self.terminal.fingerprint());
        assert_eq!(self.receipt.exit.target.unit, Some(self.unit.fingerprint()));
        let commitment = self.receipt.exit.target.reservation.commitment();
        assert_eq!(commitment, self.handback.body.reservation);
        let bytes = serde_json::to_vec(saved.record()).unwrap();
        let record = serde_json::json!({
            "version":1,"allocation":self.watch.terms(),
            "terminal":saved.record(),"terminal_sha256":hearth_client::auth::sha256_hex(&bytes),
            "receipt":self.receipt,"reservation":commitment,
            "handback":self.handback,"activity_ms":self.activity,
            "accepted_ms":self.withdrawal.map(|x|x.0),
            "stop_ms":self.withdrawal.map(|x|x.1),
            "exit_observed_ms":self.observed,
            "handback_checked_ms":self.checked,
            "returned_ms":self.returned,
        });
        let digest = keep(dir, &record);
        eprintln!("hearth-evidence {digest}");
    }
}

#[test]
fn require_a_fresh_private_directory_before_the_trial() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    fs::set_permissions(&base, fs::Permissions::from_mode(0o700)).unwrap();
    let dir = create(base.join("first"));
    let saved = dir.join("kept");
    fs::write(&saved, b"original").unwrap();
    let alias = base.join("alias");
    symlink(&dir, &alias).unwrap();
    for path in [dir.clone(), alias.join("trial")] {
        assert!(std::panic::catch_unwind(|| create(path)).is_err());
    }
    assert!(!dir.join("trial").exists());
    assert_eq!(fs::read(saved).unwrap(), b"original");
}

#[test]
fn retain_only_one_record_and_reopen_it_after_the_writer_has_closed() {
    let d = tempfile::tempdir().unwrap();
    let v = serde_json::json!({"a":42});
    let digest = keep(d.path(), &v);
    let old = d.path().join("trial.json");
    let bytes = fs::read(&old).unwrap();
    assert_eq!(digest, hearth_client::auth::sha256_hex(&bytes));
    assert!(
        File::options()
            .write(true)
            .create_new(true)
            .open(&old)
            .is_err()
    );
    assert_eq!(fs::read(old).unwrap(), bytes);
}
