use super::*;

#[tokio::test]
#[ignore = "requires matching binaries, Python 3 and a pseudo-terminal"]
async fn private_capacity_cli_and_terminal_agree_after_a_withdrawal() {
    let lab = Pilot::open(2).await;
    let root = lab._dir.path().join("network");
    std::fs::create_dir(&root).unwrap();
    let owner = Credentials::new("github:alice", "home.example", key(2));
    let bob = Credentials::new("github:bob", "home.example", key(93));
    lab.home
        .add_member(bob.identity.clone(), Utc::now())
        .unwrap();
    owner.create(&root.join("alice.toml")).unwrap();
    bob.create(&root.join("bob.toml")).unwrap();
    let pin = lab.plan.order.body.provider.guild.key.clone();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (stop, done) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(serve(lab.home.clone(), listener, async {
        let _ = done.await;
    }));
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/capacity.py");
    let result = tokio::task::spawn_blocking(move || {
        std::process::Command::new("python3")
            .arg("-B")
            .arg(script)
            .arg(root)
            .arg(url)
            .arg(pin)
            .arg(key(93).public_key())
            .arg(MlxRuntime::reference())
            .status()
    })
    .await
    .unwrap();
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    assert!(result.unwrap().success());
    let out = lab
        .home
        .managed_view(
            &lab.plan.order.body.provider,
            &hearth_client::managed::view::Inspect::Status {
                job: lab.plan.order.body.job.clone(),
                from: 0,
            },
        )
        .unwrap();
    let hearth_client::managed::view::Readout::Status { page } = out.data else {
        panic!()
    };
    assert_eq!(page.counts.open, 4);
    assert_eq!(page.counts.held, 0);
}
