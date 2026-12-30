use super::*;
use super::{
    assess::advertise,
    crew::Crew,
    fixture::ProofCase,
    journal::entries,
    panel::voter,
    release::proof,
    screen::{Rig, install},
    witness::reopen,
};
use hearth_client::{
    auth::sha256_hex,
    invitation::Transcript,
    scoped::{Fetch, Observation, PublicFile, Report},
};
use hearth_core::{ReportVerdict, Score, ShardOutput};

pub(super) struct Recorded {
    pub out: ShardOutput,
    pub scores: [Vec<Score>; 2],
}

fn direction(origin: &Crew, destination: &Crew, doc: &Transcript, automatic: bool) {
    let mut writers = vec![destination.writer];
    if automatic {
        writers.push(destination.writer + 1);
    }
    let file = origin.register(destination, &writers);
    replay(origin, destination, doc, &writers, &file, None)
}

pub(super) fn replay(
    origin: &Crew,
    destination: &Crew,
    doc: &Transcript,
    writers: &[u8],
    file: &Submission,
    recordings: Option<Vec<Recorded>>,
) {
    let (a, b) = (&origin.lab, &destination.lab);
    let (h, p) = (&a.broker, &b.broker);
    let group = origin.auditor;
    for i in group..group + 3 {
        advertise(a, &voter(a, i), 2, 1);
    }
    let automatic = writers.len() > 1;
    if let Some(inputs) = &recordings {
        assert_eq!(inputs.len(), 4);
    }
    let job = file.verify(&a.owner, file.stage.body.issued).unwrap();
    assert_eq!(job.draft().workload.runtimes, [fixture_runtime(a)]);
    let mut expected = Vec::new();
    let before = (entries(h), entries(p));
    let mut cumulative = 0.0;
    assert_eq!(job.draft().quote.shards, 4);
    let mut choices = Vec::new();
    let actors = |i: usize| {
        let member = writers[i % writers.len()];
        let n = destination.device + i as u8;
        let host = install(b, &voter(b, member), member, n);
        let rig = Rig::new(a, b, Some(doc), file, &host, member, n);
        (member, n, rig)
    };
    let poll = |(member, n, rig): (u8, u8, Rig)| {
        let c = ProofCase::from_output(a, b, file, rig, (member, n, origin.author), |shard| {
            recordings
                .as_ref()
                .map(|items| items[shard as usize].out.clone())
        });
        let shard = c.trial.selection.choice.body.shard as usize;
        let votes = recordings.as_ref().map(|items| items[shard].scores.clone());
        assert_eq!(
            c.trial.selection.route.willing.body.writer,
            voter(b, member)
        );
        (c, n, votes)
    };
    for offset in [0, 2] {
        let x = actors(offset);
        let y = actors(offset + 1);
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|t| {
            let first = t.spawn(|| {
                start.wait();
                poll(x)
            });
            start.wait();
            choices.push(poll(y));
            choices.push(first.join().unwrap());
        });
    }
    choices.sort_by_key(|(c, _, _)| c.trial.selection.choice.body.shard);
    assert!(
        choices
            .iter()
            .map(|(c, _, _)| c.trial.selection.choice.body.shard)
            .eq(0..4)
    );
    assert!(writers.iter().all(|m| {
        choices
            .iter()
            .any(|(c, _, _)| c.trial.selection.route.willing.body.writer == voter(b, *m))
    }));
    for (c, n, votes) in choices {
        let vote = |position: usize| {
            let judge = group + position as u8;
            if let Some(arr) = &votes {
                c.ballot_with(a, b, judge, |sample| {
                    assert!(sample.iter().copied().eq(0..12));
                    arr[position].clone()
                })
            } else {
                c.ballot(a, b, judge, 0.0)
            }
        };
        let selected = &c.trial.selection;
        assert_eq!(selected.route.willing.body.runtime, fixture_runtime(a));
        assert!(
            p.witness_scoped_trial(h, &c.rig.offer(&|| None), &c.trial, &c.capture, &c.out)
                .is_err()
        );
        let first = c.observe(h, p).unwrap();
        let response = c.observe(&reopen(h), &reopen(p)).unwrap();
        assert_eq!(first, response);
        let sample = c.accept(h, p, &response).unwrap();
        assert_eq!(sample, c.accept(&reopen(h), &reopen(p), &response).unwrap());
        let a1 = vote(0);
        assert!(c.count(h, p, &a1).unwrap());
        assert!(reopen(h).post_scoped_trial(&c.trial).is_err());
        assert!(!c.count(&reopen(h), p, &a1).unwrap());
        let a2 = vote(1);
        c.count(h, p, &a2).unwrap();
        let line = h.post_scoped_trial(&c.trial).unwrap();
        cumulative += 1.25;
        assert_eq!(line.body.total_ncu, cumulative);
        let release = p
            .release_scoped(
                h,
                &c.rig.job,
                &c.rig.route,
                &selected.bid,
                &proof(&c.rig, &selected.bid, n),
            )
            .unwrap();
        assert!(h.acknowledge_scoped_return(&c.rig.job, &release).unwrap());
        let ack = p.import_scoped_trial(h, &line).unwrap();
        assert_eq!(
            ack,
            reopen(p).import_scoped_trial(&reopen(h), &line).unwrap()
        );
        assert!(h.acknowledge_scoped_post(&c.trial, &ack).unwrap());
        assert!(!reopen(h).acknowledge_scoped_post(&c.trial, &ack).unwrap());
        expected.extend_from_slice(&c.out.bytes);
    }
    assert_eq!((entries(h), entries(p)), (before.0 + 4, before.1 + 4));
    let me = &a.owner;
    let identity = format!("{}.key", origin.author);
    let request = origin.request(
        "hearth",
        &[
            "scope",
            "prepare-fetch",
            "job.toml",
            "--approval",
            "approval",
            "--identity",
            &identity,
            "--broker-key",
            &me.guild.key,
            "--confirm",
            &job.draft().review.reference(),
            "--out",
            "fetch",
            "--json",
        ],
    );
    assert_eq!(request["state"], "fetch_prepared");
    assert_eq!(request["applied"], false);
    let fetch: Signed<Fetch> = hearth_client::document::read(&origin.path("fetch")).unwrap();
    assert_eq!(fetch.body.reference(), request["reference"]);
    assert!(h.fetch_scoped_trial(&b.owner, job.id(), &fetch).is_err());
    let (receipt, bytes) = reopen(h)
        .fetch_scoped_trial(&a.owner, job.id(), &fetch)
        .unwrap();
    assert_eq!(bytes, expected);
    let rows = bytes.iter().filter(|&&c| c == b'\n').count();
    let d = job.draft();
    assert_eq!(
        rows,
        (d.workload.dataset_items * d.rollouts_per_prompt) as usize
    );
    assert!(receipt.confirms_download(&job, &bytes, Utc::now().timestamp_millis()));
    assert_eq!(receipt.body.digest, sha256_hex(&expected));
    hearth_client::document::create(&origin.path("receipt"), &receipt).unwrap();
    std::fs::write(origin.path("artifact.jsonl"), &bytes).unwrap();
    let checked = origin.request(
        "hearth",
        &[
            "scope",
            "verify-download",
            "job.toml",
            "--approval",
            "approval",
            "--requester",
            &me.member,
            "--member-key",
            &me.key,
            "--broker-key",
            &me.guild.key,
            "--artifact",
            "artifact.jsonl",
            "--receipt",
            "receipt",
            "--json",
        ],
    );
    assert_eq!(checked["state"], "trial_bytes_match");
    assert_eq!(checked["sha256"], receipt.body.digest);
    assert_eq!(checked["rows"], rows);
    assert_eq!(checked["publication_checked"], false);
    let observer = voter(a, origin.observer);
    assert!(
        h.prepare_trial_publication(job.id(), &receipt, &observer)
            .unwrap()
    );
    let report = Report {
        artifact: receipt.body.reference(),
        path: "result/output.jsonl".into(),
        revision: "cd".repeat(20),
        issued: Utc::now().timestamp_millis(),
    }
    .sign(&key(origin.author))
    .unwrap();
    assert!(h.report_scoped_trial(&a.owner, job.id(), &report).unwrap());
    let read = PublicFile {
        target: &receipt.body.target,
        path: &report.body.path,
        revision: &report.body.revision,
        license: &receipt.body.license,
        bytes: &bytes,
    };
    let checked = Observation::simulate(
        &receipt.body,
        &report.body,
        Some(read),
        Utc::now().timestamp_millis(),
    )
    .unwrap()
    .sign(&key(origin.observer))
    .unwrap();
    for db in [reopen(h), reopen(h)] {
        assert_eq!(
            db.observe_scoped_trial(job.id(), &checked, Some(read))
                .unwrap(),
            ReportVerdict::Settle
        );
    }
    assert!(h.jobs().unwrap().is_empty() && p.jobs().unwrap().is_empty());
    for db in [h, p] {
        db.transact(|conn| {
            let counts: (u32, u32, u32, u32) = conn.query_row(
                "SELECT (SELECT COUNT(*) FROM leases),
                  (SELECT COUNT(*) FROM scoped_bids WHERE returned_ms IS NULL),
                  (SELECT COUNT(*) FROM scoped_choices WHERE returned_ms IS NULL),
                  (SELECT COUNT(*) FROM scoped_journal WHERE ack IS NULL)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
            assert_eq!(counts, (0, 0, 0, 0));
            Ok(())
        })
        .unwrap();
    }
    println!(
        "trial home={} automatic={} shards=4 rows={} bytes={} sha256={} writer_ncu={} publication=simulated",
        a.owner.guild.domain,
        automatic,
        rows,
        bytes.len(),
        receipt.body.digest,
        cumulative
    );
}

#[test]
#[ignore = "requires matching CLI and daemon binaries"]
fn signed_cross_guild_rehearsal_in_both_directions_with_restarts() {
    in_both_directions(crate::MlxRuntime::reference());
}

#[test]
#[ignore = "requires matching CLI and daemon binaries, no GPU"]
fn signed_cross_guild_vllm_rosters_keep_the_pinned_runtime_in_both_directions() {
    in_both_directions(crate::VllmRuntime::reference());
}

fn in_both_directions(runtime: String) {
    let a = Crew::with_runtime(false, runtime.clone());
    let b = Crew::with_runtime(true, runtime);
    a.team();
    b.team();
    let doc = a.partner(&b);
    direction(&a, &b, &doc, false);
    direction(&b, &a, &doc, true);
}
