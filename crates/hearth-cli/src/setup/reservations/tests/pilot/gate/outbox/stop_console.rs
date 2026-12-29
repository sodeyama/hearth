use super::*;
use hearth_client::{
    device::{Response, Scope},
    managed::{Attestation, Cessation, Proof, Stage, Surrender},
};
use std::process::Command as Child;

#[tokio::test]
#[ignore = "requires matching owner binaries and a pseudo-terminal"]
async fn owner_terminal_and_agent_observe_a_private_stop_after_losing_one_report() {
    let mut lab = Pilot::open(2).await;
    let home = &lab.home;
    let plan = &lab.plan;
    let job = plan.verified().unwrap();
    let owner = job.requester();
    let controller = &owner.guild.key;
    let root = lab._dir.path().join("watch-stop");
    std::fs::create_dir(&root).unwrap();
    let user = || Credentials::new("github:alice", "home.example", key(2));
    user().create(&root.join("member.toml")).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (stop, done) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(serve(home.clone(), listener, async {
        let _ = done.await;
    }));
    let client = OwnerClient::new(&url, controller, user()).unwrap();
    let [first, second] = lab.nodes.as_mut_slice() else {
        unreachable!()
    };
    let (mut book, hold, r, d) = first.poll(home, plan, 1);
    launch(&mut book, hold, first, home, plan, &r, &d);
    let id = id(211);
    let message = Command::Stop {
        request_id: id.clone(),
        scope: Scope::All,
    };
    let Response::Stop {
        targets, revision, ..
    } = client.send(message.clone()).await.unwrap()
    else {
        panic!()
    };
    assert_eq!((targets.len(), revision), (2, 1));
    assert!(
        home.current_assignment(plan, &first.consent, &r, &d)
            .is_err()
    );
    let host = &first.consent.host;
    let (barrier, floor, started) = home.managed_stop_barrier(host, &id).unwrap();
    let target = StopTarget::read(home, host, &id).unwrap();
    let local = returned(
        &mut book,
        first,
        &d,
        Outcome::Interrupted,
        String::new(),
        now(),
    );
    let surrender = Surrender {
        grant: local.body.grant.clone(),
        handback: local.body.reference(),
        issued: now(),
    }
    .sign(&key(first.n + 10))
    .unwrap();
    let run = OwnerRun {
        plan,
        policy: &first.consent,
        request: &r,
        reply: &d,
    };
    let report = Cessation {
        barrier: barrier.digest().unwrap(),
        local_barrier: first.consent.local_barrier,
        stage: Stage::Returned,
        exit: local.body.exit.clone(),
        handback: local.body.reference(),
        observed: now(),
    }
    .sign(&key(first.n + 10))
    .unwrap();
    assert!(report.body.observed >= started);
    let restored = Book::open(&first.local).unwrap();
    restored
        .check_stop_return(&first.local, &run, &barrier, floor, &local, &report)
        .unwrap();
    let seal = Attestation {
        cessation: report.body.reference(),
        issued: now(),
    }
    .sign(&key(first.n + 20))
    .unwrap();
    let proof = Proof { report, seal };
    assert!(
        restored
            .queue_stop_return(&first.local, &run, &target, &local, &proof)
            .unwrap()
    );
    assert!(home.reconcile_own(&local, Some(&surrender)).unwrap());
    assert!(restored.forward_stop(&first.local, home, host).is_err());
    drop(restored);
    for node in [&*first, &*second] {
        let reporter = Reporter::new(&url, &node.proof.pairing, key(node.n + 50)).unwrap();
        let question = reporter.report(2, 0).await.unwrap();
        assert_eq!(question.stop_revision, revision);
        reporter
            .report_with(3, revision, question.challenge.as_deref())
            .await
            .unwrap();
    }
    let (_, before) = home.managed_stop_counts(owner, &id).unwrap();
    assert_eq!((before.intake_closed, before.execution_confirmed), (2, 0));
    let reconnected = Book::open(&first.local).unwrap();
    assert_eq!(
        reconnected.forward_stop(&first.local, home, host),
        Ok(Some(true))
    );
    assert_eq!(reconnected.forward_stop(&first.local, home, host), Ok(None));
    assert!(!home.record_managed_stop(host, &id, &proof).unwrap());
    let (_, counts) = home.managed_stop_counts(owner, &id).unwrap();
    assert_eq!(
        (
            counts.intake_closed,
            counts.execution_confirmed,
            counts.handback_confirmed
        ),
        (2, 1, 1)
    );
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/managed.py");
    let args = [url, controller.clone(), job.id().to_owned(), id.clone()];
    let result = tokio::task::spawn_blocking(move || {
        Child::new("python3")
            .arg("-B")
            .arg(script)
            .arg(root)
            .args(args)
            .status()
    })
    .await
    .unwrap();
    let Response::Stop {
        revision: current,
        targets,
        ..
    } = client.send(message).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(revision, current);
    assert!(targets.iter().all(|d| d.stop_revision == 1));
    assert_eq!(home.managed_stop_counts(owner, &id).unwrap().1, counts);
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    assert!(result.unwrap().success());
}
