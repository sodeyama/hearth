use super::*;

#[tokio::test]
#[ignore = "requires the matching hearth binaries, Python 3 and a pseudo-terminal"]
async fn owner_terminal_and_agent_observe_a_private_queue() {
    use std::process::Command as Child;
    let mut lab = Pilot::open(2).await;
    let job = lab.plan.verified().unwrap();
    let plan = &lab.plan;
    let devices: Vec<_> = plan.offers.iter().map(|o| o.body.device.clone()).collect();
    let scope = scope(job.requester(), &devices, &plan.salt).unwrap();
    let template = plan.manifest.replace(&scope, "@owner_devices@");
    let root = lab._dir.path().join("console");
    std::fs::create_dir(&root).unwrap();
    Credentials::new("github:alice", "home.example", key(2))
        .create(&root.join("member.toml"))
        .unwrap();
    std::fs::write(root.join("draft.toml"), template).unwrap();
    for n in 0..2 {
        let node = &mut lab.nodes[n];
        let (mut book, held, r, d) = node.poll(&lab.home, plan, 1);
        launch(&mut book, held, node, &lab.home, plan, &r, &d);
        let run = OwnerRun {
            plan,
            policy: &node.consent,
            request: &r,
            reply: &d,
        };
        let (checked, raw) = output(&run);
        let proof = evidence(&mut book, node, &run, &checked);
        assert!(lab.home.note_start(&proof.start()).unwrap());
        if n == 0 {
            lab.home.accept_writing(&proof, &raw).await.unwrap();
        }
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (stop, done) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(serve(lab.home.clone(), listener, async {
        let _ = done.await;
    }));
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/managed.py");
    let result = tokio::task::spawn_blocking(move || {
        Child::new("python3")
            .arg("-B")
            .arg(script)
            .arg(root)
            .arg(url)
            .arg(&job.requester().guild.key)
            .arg(job.id())
            .status()
    })
    .await
    .unwrap();
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    assert!(result.unwrap().success());
    let view = lab
        .home
        .managed_view(
            &plan.order.body.provider,
            &hearth_client::managed::view::Inspect::Status {
                job: plan.order.body.job.clone(),
                from: 0,
            },
        )
        .unwrap();
    let hearth_client::managed::view::Readout::Status { page } = view.data else {
        panic!()
    };
    assert_eq!(
        (
            page.counts.held,
            page.counts.pending_audit,
            page.counts.open
        ),
        (1, 1, 2)
    );
}
