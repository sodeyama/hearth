use super::*;
use std::os::unix::net::UnixListener;
use std::path::Path;

#[test]
fn a_managed_engine_needs_one_local_pin_matching_both_inventory_and_policy() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("engine.sock");
    let _server = UnixListener::bind(&file).unwrap();
    let inventory = b"GPU-00010203-0405-0607-0809-0a0b0c0d0e0f\n";
    let gpu = NvidiaGpu::from_inventory(inventory).unwrap();
    let pin = gpu.pool();
    let policy = hex::encode(pin);
    let legacy = LocalEngine::open(&file).unwrap();
    assert!(legacy.gpu_for(&policy).is_err());
    assert!(LocalEngine::open_pinned(&file, [3; 32], inventory).is_err());
    assert!(LocalEngine::open_pinned(&file, pin, b"0\n").is_err());
    let bound = LocalEngine::open_pinned(&file, pin, inventory).unwrap();
    assert_ne!(bound, legacy);
    assert!(bound.gpu_for(&hex::encode([3; 32])).is_err());
    assert_eq!(bound.gpu_for(&policy).unwrap(), gpu);
}

#[test]
fn engine_identity_cannot_follow_an_ambient_context_or_a_socket_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("engine.sock");
    assert!(LocalEngine::open(Path::new("engine.sock")).is_err());
    assert!(LocalEngine::open(dir.path()).is_err());
    assert!(LocalEngine::open(&file).is_err());
    let _original = UnixListener::bind(&file).unwrap();
    let engine = LocalEngine::open(&file).unwrap();
    let inspect = engine.command("inspect").unwrap();
    let mut args = inspect.as_std().get_args();
    assert_eq!(args.next().unwrap(), "--host");
    assert_eq!(
        args.next().unwrap().to_str().unwrap(),
        format!("unix://{}", file.canonicalize().unwrap().display())
    );
    for key in ["DOCKER_CONTEXT", "DOCKER_HOST", "DOCKER_TLS_VERIFY"] {
        assert!(
            inspect
                .as_std()
                .get_envs()
                .any(|(k, v)| k == key && v.is_none())
        );
    }
    std::fs::rename(&file, dir.path().join("old.sock")).unwrap();
    let _new = UnixListener::bind(&file).unwrap();
    assert!(engine.command("kill").is_err());
    assert!(engine.command("rm").is_err());
    let current = LocalEngine::open(&file).unwrap();
    assert_ne!(current, engine);
    assert!(current.command("inspect").is_ok());
}

#[tokio::test]
async fn engine_loss_or_an_unrecorded_exit_cannot_authorize_removal() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("engine.sock");
    let _listener = UnixListener::bind(&file).unwrap();
    let engine = LocalEngine::open(&file).unwrap();
    let u = unit();
    let bytes = serde_json::to_vec(&exited(&u)).unwrap();
    let proof = u.corroborate(&bytes, b"137", &bytes).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let saved = u.retain(dir.path(), proof).unwrap();
    let other = Unit::recover(u.binding, [9; 32]).unwrap();
    assert!(engine.remove(&other, &saved).await.is_err());
    std::fs::rename(&file, dir.path().join("gone")).unwrap();
    assert!(engine.state(&u).await.is_err());
    assert!(engine.interrupt(&u).await.is_err());
    assert!(engine.exit(&u).await.is_err());
    assert!(engine.remove(&u, &saved).await.is_err());
}
