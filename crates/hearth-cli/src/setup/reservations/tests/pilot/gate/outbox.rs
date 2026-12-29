use super::super::evidence::returned;
use super::*;
use hearth_client::managed::{
    CheckedResult, Delivery, Ending as Outcome, Event, Kind, OwnerRun, WritingProof,
};
use hearth_core::{Completion, FinishReason, ShardEncoder, ShardOutput};

fn output(run: &OwnerRun<'_>) -> (CheckedResult, ShardOutput) {
    let task = &run.reply.award.as_ref().unwrap().task;
    let job = run.plan.verified().unwrap();
    let rule = job.workload().verifier.as_ref();
    let answers = if rule.is_some() {
        vec![42.0; (task.end - task.start) as usize]
    } else {
        vec![]
    };
    let answer = Completion {
        text: "#### 42".into(),
        tokens: None,
        finish_reason: FinishReason::Stop,
    };
    let raw = ShardEncoder {
        items: task.start..task.end,
        rollouts_per_prompt: 1,
        verifier: rule.map(|rule| (rule, answers.as_slice())),
    }
    .encode(&vec![answer; (task.end - task.start) as usize])
    .unwrap();
    let checked = job.check_writing(task, &raw, &answers).unwrap();
    (checked, raw)
}

fn evidence(
    book: &mut Book,
    node: &Node,
    run: &OwnerRun<'_>,
    checked: &CheckedResult,
) -> WritingProof {
    let a = run.reply.award.as_ref().unwrap();
    let grant = a.grant.body.reference();
    let permit = a.permit.body.reference();
    let c = checked.commitment();
    let at = now();
    let handback = returned(
        book,
        node,
        run.reply,
        Outcome::Finished,
        c.digest().into(),
        at,
    );
    let mut previous = grant.clone();
    let kinds = [Kind::Claim, Kind::Started, Kind::Finished, Kind::Released];
    let events = std::array::from_fn(|i| {
        let e = Event {
            grant: grant.clone(),
            sequence: i as u32 + 1,
            previous: previous.clone(),
            permit: permit.clone(),
            kind: kinds[i],
            stop: String::new(),
            local_barrier: node.consent.local_barrier,
            stop_revision: node.consent.stop_revision,
            result: if i < 2 {
                String::new()
            } else {
                c.digest().into()
            },
            observed: at,
        };
        previous = e.reference();
        e.sign(&key(node.n + 10)).unwrap()
    });
    let delivery = Delivery {
        grant,
        event: previous,
        permit,
        role: Role::Generate,
        result: c.digest().into(),
        bytes: c.bytes(),
        issued: now(),
    }
    .sign(&key(node.n + 10))
    .unwrap();
    WritingProof {
        events,
        handback,
        delivery,
    }
}

fn launch(
    book: &mut Book,
    held: Hold,
    node: &Node,
    broker: &Broker,
    plan: &OwnerPlan,
    r: &Request,
    d: &Disposition,
) {
    let mut guard = Backend {
        node,
        state: &Cell::new(State::Ready),
        starts: 0,
    };
    let assignment = Assignment {
        home: broker,
        plan,
        request: r,
        reply: d,
    };
    let fetch = assignment.before_inputs(book, held, &mut guard).unwrap();
    let unit = fetch
        .prepare(book, [r.poll.body.id.as_bytes()[1]; 32])
        .unwrap();
    let target = unit.launch(book).unwrap();
    assert_eq!(guard.starts, 1);
    assert!(target.attempt.is_some());
}

pub(in super::super) async fn lost_acceptance(
    lab: &mut Pilot,
) -> hearth_client::document::Signed<hearth_client::managed::Accepted> {
    let node = &mut lab.nodes[0];
    let (mut book, hold, request, reply) = node.poll(&lab.home, &lab.plan, 1);
    launch(
        &mut book, hold, node, &lab.home, &lab.plan, &request, &reply,
    );
    let run = OwnerRun {
        plan: &lab.plan,
        policy: &node.consent,
        request: &request,
        reply: &reply,
    };
    let (checked, raw) = output(&run);
    let proof = evidence(&mut book, node, &run, &checked);
    assert!(book.stage(&run, &proof, &raw, &checked, now()).unwrap());
    lab.home.accept_writing(&proof, &raw).await.unwrap()
}
mod console;
mod recovery;
mod stop_console;

#[tokio::test]
async fn reloading_the_host_after_a_lost_acknowledgement_only_sends_the_staged_result() {
    let mut lab = Pilot::new(1, true).await;
    let node = &mut lab.nodes[0];
    let (mut book, held, r, d) = node.poll(&lab.home, &lab.plan, 1);
    launch(&mut book, held, node, &lab.home, &lab.plan, &r, &d);
    let run = OwnerRun {
        plan: &lab.plan,
        policy: &node.consent,
        request: &r,
        reply: &d,
    };
    let (checked, raw) = output(&run);
    let proof = evidence(&mut book, node, &run, &checked);
    let reference = &proof.delivery.body.grant;
    let mut wrong = raw.clone();
    wrong.bytes.pop();
    assert!(book.stage(&run, &proof, &wrong, &checked, now()).is_err());
    assert!(book.awaiting_ack().unwrap().is_empty());
    assert!(book.stage(&run, &proof, &raw, &checked, now()).unwrap());
    assert!(!book.stage(&run, &proof, &raw, &checked, now()).unwrap());
    let dataset = lab
        .plan
        .verified()
        .unwrap()
        .workload()
        .dataset_sha256
        .clone();
    let path = lab
        .home
        .config()
        .data_dir
        .join("datasets")
        .join(format!("{dataset}.jsonl"));
    let original = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"{}\n").unwrap();
    assert!(lab.home.accept_writing(&proof, &raw).await.is_err());
    std::fs::write(&path, original).unwrap();
    let committed = lab.home.accept_writing(&proof, &raw).await.unwrap();
    std::fs::write(&path, b"{}\n").unwrap();
    let retained = reference.to_owned();
    drop((book, raw, proof, checked, r, d, lab.plan));
    let reference = &retained;
    let cfg = lab.home.config().clone();
    drop(lab.home);
    let broker = Broker::open(cfg).unwrap().with_device_control().unwrap();
    let mut book = Book::open(&node.local).unwrap();
    assert_eq!(book.awaiting_ack().unwrap(), vec![reference.clone()]);
    let host = &node.consent.host;
    let other = Pilot::open(1).await;
    let wrong = book
        .retry_delivery(&node.local, &other.home, host, reference)
        .await;
    assert_eq!(wrong.stop, Ok(None));
    assert!(wrong.writing.is_err());
    let mut changed = host.clone();
    changed.device.target.generation += 1;
    assert!(
        book.retry_delivery(&node.local, &broker, &changed, reference)
            .await
            .writing
            .is_err()
    );
    let unavailable = book
        .retry_delivery(&other.nodes[0].local, &broker, host, reference)
        .await;
    assert!(unavailable.stop.is_err() && unavailable.writing.is_err());
    assert_eq!(book.awaiting_ack().unwrap(), vec![reference.clone()]);
    let mut pending = book.pending_writing(reference).unwrap().unwrap();
    pending.output.bytes.pop();
    assert!(book.acknowledge(&pending, &committed).is_err());
    let pending = book.pending_writing(reference).unwrap().unwrap();
    let replay = broker
        .accept_writing(&pending.proof, &pending.output)
        .await
        .unwrap();
    assert_eq!(replay, committed);
    let fake = replay.body.clone().sign(&key(2)).unwrap();
    assert!(book.acknowledge(&pending, &fake).is_err());
    let recovered = book
        .retry_delivery(&node.local, &broker, host, reference)
        .await;
    assert_eq!(recovered.stop, Ok(None));
    assert_eq!(recovered.writing.unwrap(), Some(replay.clone()));
    assert!(!book.acknowledge(&pending, &replay).unwrap());
    let nothing = book
        .retry_delivery(&node.local, &broker, host, reference)
        .await;
    assert_eq!(nothing.stop, Ok(None));
    assert!(nothing.writing.unwrap().is_none());
    assert!(book.pending_writing(reference).unwrap().is_none());
    assert!(
        Book::open(&node.local)
            .unwrap()
            .awaiting_ack()
            .unwrap()
            .is_empty()
    );
}
