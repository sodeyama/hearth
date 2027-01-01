use super::*;

#[tokio::test]
#[ignore = "requires the matching hearth binary, Python 3 and a pseudo-terminal"]
async fn expired_private_order_in_the_terminal_and_agent_summary() {
    use hearth_client::Credentials;
    use std::{path::Path, sync::Arc};

    let lab = Lab::new();
    let (plan, devices) = pool(&lab, 2, 16);
    let b = &lab.broker;
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let r = request(&devices[0], 1, 1);
    let a = b.poll_at(&r, || BASE + 200).unwrap();
    let other = b
        .poll_at(&request(&devices[1], 2, 1), || BASE + 201)
        .unwrap();
    assert_eq!(other.award.unwrap().task.shard, 1);
    let (proof, _) = valid(&plan, &devices[0], &r, &a);
    b.start_at(&proof.start(), || BASE + 220).unwrap();
    let (h, s) = interrupted(&a, 1, Ending::Interrupted);
    assert!(b.reconcile_at(&h, Some(&s), || BASE + 245).unwrap());
    let config = b.config.clone();
    drop(lab.broker);
    let b = Broker::open(config).unwrap().with_device_control().unwrap();
    let root = tempfile::tempdir().unwrap();
    Credentials::new("github:alice", "home.example", key(2))
        .create(&root.path().join("member.toml"))
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (stop, done) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(crate::serve(Arc::new(b), listener, async {
        let _ = done.await;
    }));
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/managed.py");
    let owner = plan.order.body.provider;
    let result = tokio::task::spawn_blocking(move || {
        std::process::Command::new("python3")
            .args(["-E", "-B"])
            .arg(script)
            .arg("--expired-order")
            .arg(root.path())
            .arg(url)
            .arg(owner.guild.key)
            .arg(plan.order.body.job)
            .status()
    })
    .await;
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    assert!(result.unwrap().unwrap().success());
}
