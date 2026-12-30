use super::*;
use std::fs::{self, Permissions};
use std::os::unix::fs::{PermissionsExt, symlink};

fn terminal(u: &Unit, code: u8) -> Terminal {
    let mut data = exited(u);
    data["code"] = json!(code);
    let bytes = serde_json::to_vec(&data).unwrap();
    u.corroborate(&bytes, code.to_string().as_bytes(), &bytes)
        .unwrap()
}

#[test]
fn retain_one_exit_per_immutable_id_and_reverify_it_before_removal() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let u = unit();
    let other = Unit::recover(u.binding, [9; 32]).unwrap();
    fs::set_permissions(root, Permissions::from_mode(0o700)).unwrap();
    assert!(other.retain(root, terminal(&u, 137)).is_err());
    let saved = u.retain(root, terminal(&u, 137)).unwrap();
    let duplicate = u.retain(root, terminal(&u, 137)).unwrap();
    assert_eq!(saved.record(), duplicate.record());
    assert!(saved.verify(&other).is_err());
    let file = root.join(format!("exit-{}.json", u.id()));
    let bytes = fs::read(&file).unwrap();
    assert_eq!(bytes, serde_json::to_vec(saved.record()).unwrap());
    assert!(u.retain(root, terminal(&u, 0)).is_err());
    assert_eq!(bytes, fs::read(&file).unwrap());
    fs::set_permissions(&file, Permissions::from_mode(0o644)).unwrap();
    assert!(saved.verify(&u).is_err());
    fs::set_permissions(&file, Permissions::from_mode(0o600)).unwrap();
    saved.verify(&u).unwrap();
    fs::write(&file, b"{").unwrap();
    assert!(saved.verify(&u).is_err());
    assert!(u.retain(root, terminal(&u, 137)).is_err());
}

#[test]
fn aliases_are_not_a_private_journal() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let u = unit();
    fs::set_permissions(root, Permissions::from_mode(0o755)).unwrap();
    assert!(u.retain(root, terminal(&u, 0)).is_err());
    fs::set_permissions(root, Permissions::from_mode(0o700)).unwrap();
    let saved = u.retain(root, terminal(&u, 0)).unwrap();
    let file = root.join(format!("exit-{}.json", u.id()));
    let redirect = root.join("other");
    fs::rename(&file, &redirect).unwrap();
    symlink(&redirect, &file).unwrap();
    assert!(saved.verify(&u).is_err());
    assert!(u.retain(root, terminal(&u, 0)).is_err());
}
