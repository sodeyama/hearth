use super::*;

pub(super) async fn observe(home: &Arc<Broker>, plan: &OwnerPlan, step: usize) {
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
            .arg("-B")
            .arg(script)
            .arg("--receipt-step")
            .arg(step.to_string())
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
