use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Review {
    Internal,
    Reader,
    ShortenNextWindow,
}

pub(super) fn check_windows(db: &rusqlite::Connection, review: Review) {
    let mut q = db
        .prepare(
            "SELECT w.hours,w.expired FROM managed_audit_windows w
        JOIN managed_slots s ON s.slot=w.slot ORDER BY s.shard",
        )
        .unwrap();
    let windows = q
        .query_map([], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, bool>(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    let later = if review == Review::ShortenNextWindow {
        (0, true)
    } else {
        (24, false)
    };
    assert_eq!(windows, [(24, false), later, later, later]);
}

pub(super) async fn observe(home: &Arc<Broker>, plan: &OwnerPlan, step: usize, review: Review) {
    if review == Review::Internal {
        return;
    }
    let expired = if review == Review::ShortenNextWindow {
        step.saturating_sub(2)
    } else {
        0
    };
    let job = plan.verified().unwrap();
    let root = tempdir().unwrap();
    Credentials::new("github:alice", "home.example", key(2))
        .create(&root.path().join("member.toml"))
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (stop, done) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(serve(home.clone(), listener, async {
        let _ = done.await;
    }));
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/managed.py");
    let status = tokio::task::spawn_blocking(move || {
        std::process::Command::new("python3")
            .arg("-E")
            .arg("-B")
            .arg(script)
            .arg("--receipt-step")
            .arg(step.to_string())
            .arg(expired.to_string())
            .arg(root.path())
            .arg(url)
            .arg(&job.requester().guild.key)
            .arg(job.id())
            .status()
    })
    .await;
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    assert!(status.unwrap().unwrap().success());
}
