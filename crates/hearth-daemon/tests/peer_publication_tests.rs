//! What a working Guild knows about the other Guild's publication (RFC-0008 §7).

mod home;
mod hub;
mod relay;
mod wire;

use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use hearth_client::api::{Lease, PublicationClaim};
use hearth_client::auth::sha256_hex;
use hearth_daemon::{
    Broker, PeerBroker, PublicationChecker, PublicationDecision, PublicationState,
};
use home::*;

async fn take(broker: &Arc<Broker>) -> Option<Lease> {
    broker
        .lease_for_member(bob().id(), signed(Utc::now()), offer())
        .await
        .unwrap()
}

fn write(broker: &Broker, lease: &Lease, now: DateTime<Utc>) -> String {
    let output = text(lease.items_start, "real");
    let id = &lease.lease_id;
    let sent = receipt(&bob(), lease, &output, &[]);
    broker
        .store_output(&bob().id(), id, output.as_bytes(), now)
        .unwrap();
    broker.submit_receipt(&bob().id(), id, &sent, now).unwrap();
    output
}

#[tokio::test]
async fn a_case_survives_removal_and_only_an_operator_can_close_it() {
    let mut home = guild(4);
    let mut config = relay::connect(&mut home).await;
    home.stay_awake(Utc::now());
    let id = home.submit(&manifest("remote", 2));
    let working = || Arc::new(open(&config).with_peer_limit(HOME, 10.0).unwrap());
    let broker = working();
    let lease = take(&broker).await.unwrap();
    assert!(broker.peer_publications(HOME).unwrap().is_empty());
    let first = Utc::now();
    write(&broker, &lease, first);
    let report = broker.peer_report(HOME, &id).unwrap();
    assert_eq!(report.manifest.metadata.license, "MIT");
    assert_eq!(
        report.job.first_at.timestamp_millis(),
        first.timestamp_millis()
    );
    assert_eq!(report.job.state, PublicationState::Pending);
    assert_eq!(report.job.deadline, None);
    assert_eq!(report.job.claim, None);
    assert_eq!(
        broker.peer_publications(HOME).unwrap(),
        std::slice::from_ref(&id)
    );
    assert_eq!(broker.peer_status(HOME).unwrap().pending_publications, 1);
    for choice in [
        PublicationDecision::Confirm,
        PublicationDecision::Reject,
        PublicationDecision::CloseCase,
    ] {
        assert!(
            broker
                .decide_peer_publication(HOME, &id, report.job.version, choice)
                .is_err()
        );
    }
    let db = rusqlite::Connection::open(config.data_dir.join("guild.db")).unwrap();
    db.execute(
        "UPDATE peer_publications SET state = 'case', version = version + 1",
        [],
    )
    .unwrap();
    assert!(take(&working()).await.is_none());
    let peer = config.peers.pop().unwrap();
    let detached = open(&config);
    let case = detached.peer_publication(HOME, &id).unwrap();
    assert_eq!(case.state, PublicationState::Case);
    let close = |v| detached.decide_peer_publication(HOME, &id, v, PublicationDecision::CloseCase);
    assert!(close(report.job.version).is_err());
    close(case.version).unwrap();
    assert!(close(case.version).is_err());
    assert!(detached.peer_publications(HOME).unwrap().is_empty());
    config.peers.push(peer);
    let restarted = Arc::new(open(&config).with_peer_limit(HOME, 10.0).unwrap());
    assert!(take(&restarted).await.is_some());
}

async fn finished() -> (Home, Arc<Broker>, String, String) {
    let mut home = guild(4);
    let config = relay::connect(&mut home).await;
    home.stay_awake(Utc::now());
    let id = home.submit(&manifest("publish", 1));
    let broker = Arc::new(open(&config).with_peer_limit(HOME, 10.0).unwrap());
    let lease = take(&broker).await.unwrap();
    let output = write(&broker, &lease, Utc::now());
    assert!(broker.forward_one(HOME, Utc::now()).await.unwrap());
    for member in &home.members[..2] {
        home.score_at(member, &output, &FITTING, Utc::now());
    }
    home.broker.tick(Utc::now()).unwrap();
    (home, broker, id, output)
}

async fn pay(broker: &Arc<Broker>) {
    let peer = PeerBroker::new(broker.config(), HOME).unwrap();
    peer.sync_account(broker).await.unwrap();
    assert_eq!(
        broker.peer_status(HOME).unwrap().earnings,
        [(bob().id(), 1.0)]
    );
}

#[tokio::test]
async fn the_first_delivery_starts_the_clock_even_if_the_peer_goes_away() {
    let mut home = guild(4);
    let mut config = relay::connect(&mut home).await;
    home.stay_awake(Utc::now());
    let job = home.submit(&manifest("later", 3));
    let broker = Arc::new(open(&config).with_peer_limit(HOME, 10.0).unwrap());
    let one = take(&broker).await.unwrap();
    let first = Utc::now();
    write(&broker, &one, first);
    let two = take(&broker).await.unwrap();
    write(&broker, &two, first + Duration::seconds(10));
    let end = broker.peer_publication(HOME, &job).unwrap().first_at + Duration::days(90);
    let early = broker
        .refresh_peer_publication(HOME, &job, end - Duration::hours(1))
        .await
        .unwrap();
    assert_eq!(early.state, PublicationState::Pending);
    assert_eq!(early.problem, None);
    config.peers[0].broker = None;
    let restarted = Arc::new(open(&config));
    let late = restarted
        .refresh_peer_publication(HOME, &job, end)
        .await
        .unwrap();
    assert_eq!(late.state, PublicationState::Case);
    assert!(late.problem.unwrap().contains("90 days"));
}

#[tokio::test]
async fn a_missing_text_counts_in_either_order_without_costing_the_member() {
    for paid_first in [true, false] {
        for omitted in [false, true] {
            let (home, broker, job, output) = finished().await;
            if paid_first {
                pay(&broker).await;
            }
            if omitted {
                home.db()
                    .execute("UPDATE shards SET phase = 'failed'", [])
                    .unwrap();
            }
            let seen = broker
                .refresh_peer_publication(HOME, &job, Utc::now())
                .await
                .unwrap();
            if omitted && !paid_first {
                assert_eq!(seen.state, PublicationState::Confirmed);
            }
            if !paid_first {
                pay(&broker).await;
            }
            let saved = open(broker.config()).peer_report(HOME, &job).unwrap();
            if omitted {
                assert_eq!(saved.job.state, PublicationState::Case);
                assert!(saved.job.problem.unwrap().contains("paid text"));
            } else {
                assert_eq!(saved.job.state, PublicationState::Pending);
                assert_eq!(saved.parts[0].sha256, sha256_hex(output.as_bytes()));
                let end = saved.job.deadline.unwrap();
                let check = |at| broker.refresh_peer_publication(HOME, &job, at);
                assert_eq!(check(end).await.unwrap().state, PublicationState::Pending);
                let late = check(end + Duration::milliseconds(1)).await.unwrap();
                assert_eq!(late.state, PublicationState::Case);
                assert!(late.problem.unwrap().contains("deadline"));
            }
        }
    }
}

const REVISION: &str = "960448f73503112d4226baeb8eb41d3fb5ae2506";

fn publish(home: &Home, job: &str, path: &str) {
    let now = Utc::now();
    let claim = PublicationClaim {
        revision: REVISION.into(),
        path: path.into(),
        sha256: home
            .broker
            .job_status(job)
            .unwrap()
            .artifact_sha256
            .unwrap(),
    };
    home.broker
        .claim_publication(&home.alice.id(), job, &signed(now), &claim, now)
        .unwrap();
}

async fn host(config: &hearth_daemon::GuildConfig, bytes: &[u8]) -> (Arc<Broker>, hub::Hub) {
    let site = hub::Hub::default();
    let url = site.start().await;
    let description = serde_json::json!({
        "private": false, "disabled": false, "gated": false, "cardData": {"license": "mit"}
    });
    site.put(
        &format!("/api/models/alice/results/revision/{REVISION}"),
        description.to_string().as_bytes(),
    );
    site.put(
        "/api/models/alice/results/commits/main",
        serde_json::json!([{"id": REVISION}]).to_string().as_bytes(),
    );
    site.put(&format!("/alice/results/resolve/{REVISION}/file"), bytes);
    let checker = PublicationChecker::with_hosts(&url, &url, &url).unwrap();
    (Arc::new(open(config).with_publications(checker)), site)
}

#[tokio::test]
async fn a_later_status_cannot_rewrite_the_first_list_or_extend_the_window() {
    let (home, broker, job, output) = finished().await;
    let deadline = |at: DateTime<Utc>| {
        home.db()
            .execute("UPDATE escrows SET deadline = ?1", [at.timestamp_millis()])
            .unwrap();
    };
    let now = Utc::now();
    let check = || broker.refresh_peer_publication(HOME, &job, now);
    deadline(now + Duration::days(2));
    let first = check().await.unwrap();
    let from_list = first.deadline.unwrap() - Duration::hours(24);
    assert!(from_list.timestamp_millis() >= now.timestamp_millis());
    assert!(from_list <= Utc::now() + Duration::seconds(1));
    let earlier = now + Duration::hours(1);
    deadline(earlier);
    let short = check().await.unwrap();
    assert_eq!(
        short.deadline.unwrap().timestamp_millis(),
        earlier.timestamp_millis()
    );
    assert!(short.version > first.version);
    deadline(now + Duration::hours(2));
    let same = check().await.unwrap();
    assert_eq!(same.deadline, short.deadline);
    assert_eq!(same.version, short.version);
    home.db()
        .execute("UPDATE shards SET phase = 'failed'", [])
        .unwrap();
    let changed = check().await.unwrap();
    assert_eq!(changed.state, PublicationState::Case);
    assert!(
        changed
            .problem
            .unwrap()
            .contains("list of verified outputs changed")
    );
    let copy = open(broker.config()).peer_report(HOME, &job).unwrap();
    assert_eq!(copy.parts[0].sha256, sha256_hex(output.as_bytes()));
}

#[tokio::test]
async fn the_first_list_must_arrive_within_ninety_days() {
    for on_time in [true, false] {
        let (home, broker, job, _) = finished().await;
        publish(&home, &job, "file");
        let start = broker.peer_publication(HOME, &job).unwrap().first_at;
        // Even a request sent exactly at the limit receives its answer later.
        let asked = start + Duration::days(if on_time { 89 } else { 90 });
        let seen = broker
            .refresh_peer_publication(HOME, &job, asked)
            .await
            .unwrap();
        if on_time {
            assert_eq!(seen.state, PublicationState::Pending);
            assert_eq!(broker.peer_report(HOME, &job).unwrap().parts.len(), 1);
        } else {
            assert_eq!(seen.state, PublicationState::Case);
            assert!(seen.problem.unwrap().contains("90 days"));
        }
    }
}

#[tokio::test]
async fn the_report_must_arrive_between_closure_and_the_deadline() {
    for when in ["before", "last", "after"] {
        let (home, broker, job, _) = finished().await;
        publish(&home, &job, "file");
        let status = home.broker.job_status(&job).unwrap();
        let end = status.escrow.deadline.unwrap();
        let reported = match when {
            "before" => status.closed_at.unwrap() - Duration::milliseconds(1),
            "last" => end,
            _ => end + Duration::milliseconds(1),
        };
        home.db()
            .execute(
                "UPDATE escrows SET claimed_at = ?1",
                [reported.timestamp_millis()],
            )
            .unwrap();
        let seen = broker
            .refresh_peer_publication(HOME, &job, end + Duration::minutes(5))
            .await
            .unwrap();
        if when == "last" {
            assert_eq!(seen.state, PublicationState::Pending);
            assert_eq!(seen.reported_at, Some(end));
        } else {
            assert_eq!(seen.state, PublicationState::Case);
            assert!(seen.problem.unwrap().contains("outside the agreed window"));
        }
    }
}

#[tokio::test]
async fn every_part_must_fit_in_one_nonempty_output() {
    let limit = hearth_client::api::MAX_OUTPUT_BYTES as u64;
    for size in [0, 1, limit, limit + 1] {
        let (home, broker, job, output) = finished().await;
        let path = home
            .config
            .data_dir
            .join("outputs")
            .join(sha256_hex(output.as_bytes()));
        std::fs::File::create(path).unwrap().set_len(size).unwrap();
        let seen = broker
            .refresh_peer_publication(HOME, &job, Utc::now())
            .await
            .unwrap();
        if (1..=limit).contains(&size) {
            assert_eq!(seen.state, PublicationState::Pending);
            assert_eq!(broker.peer_report(HOME, &job).unwrap().parts[0].size, size);
        } else {
            assert_eq!(seen.state, PublicationState::Case);
            assert!(seen.problem.unwrap().contains("invalid list"));
        }
    }
}

#[tokio::test]
async fn a_settled_escrow_does_not_replace_a_look_at_the_file() {
    for changed in [false, true] {
        let (home, working, id, output) = finished().await;
        pay(&working).await;
        publish(&home, &id, "file");
        home.broker.confirm_publication(&id, Utc::now()).unwrap();
        let mut bytes = output.into_bytes();
        if changed {
            bytes[0] = b'!';
        }
        let (broker, site) = host(working.config(), &bytes).await;
        let now = Utc::now();
        let job = broker
            .refresh_peer_publication(HOME, &id, now)
            .await
            .unwrap();
        assert_eq!(job.state, PublicationState::Pending);
        let seen = broker.check_peer_publication(HOME, &id, now).await.unwrap();
        assert_eq!(site.requested("/file"), 1);
        if changed {
            assert_eq!(seen.state, PublicationState::Case);
            assert!(seen.problem.unwrap().contains("shard 0"));
        } else {
            assert_eq!(seen.state, PublicationState::Confirmed);
            assert!(broker.peer_publications(HOME).unwrap().is_empty());
        }
        assert!(
            broker
                .decide_peer_publication(HOME, &id, job.version, PublicationDecision::Reject)
                .is_err()
        );
    }
}

#[tokio::test]
async fn check_again_after_a_missing_file_and_leave_an_outage_undecided() {
    let (home, working, id, output) = finished().await;
    let (broker, site) = host(working.config(), output.as_bytes()).await;
    publish(&home, &id, "missing");
    let now = Utc::now();
    let saved = broker
        .refresh_peer_publication(HOME, &id, now)
        .await
        .unwrap();
    let check = |at| broker.check_peer_publication(HOME, &id, at);
    let early = check(now).await.unwrap();
    assert!(early.problem.unwrap().contains("404"));
    assert_eq!(early.state, PublicationState::Pending);
    let after = saved.deadline.unwrap() + Duration::minutes(1);
    let path = format!("/alice/results/resolve/{REVISION}/missing");
    site.answer(&path, axum::http::StatusCode::TOO_MANY_REQUESTS, b"");
    assert_eq!(check(after).await.unwrap().state, PublicationState::Pending);
    site.answer(&path, axum::http::StatusCode::NOT_FOUND, b"");
    assert_eq!(check(after).await.unwrap().state, PublicationState::Case);
}

#[tokio::test]
async fn a_last_minute_correction_can_arrive_before_our_next_poll() {
    let (home, working, id, output) = finished().await;
    let (broker, site) = host(working.config(), output.as_bytes()).await;
    publish(&home, &id, "missing");
    let old = broker
        .refresh_peer_publication(HOME, &id, Utc::now())
        .await
        .unwrap();
    let end = old.deadline.unwrap();
    let corrected = PublicationClaim {
        path: "file".into(),
        ..old.claim.unwrap()
    };
    home.broker
        .claim_publication(&home.alice.id(), &id, &signed(end), &corrected, end)
        .unwrap();
    let after = end + Duration::seconds(1);
    let seen = broker
        .check_peer_publication(HOME, &id, after)
        .await
        .unwrap();
    assert_eq!(site.requested("/missing"), 1);
    assert_eq!(seen.claim, Some(corrected));
    assert_eq!(seen.state, PublicationState::Pending);
    let confirmed = broker
        .check_peer_publication(HOME, &id, after)
        .await
        .unwrap();
    assert_eq!(confirmed.state, PublicationState::Confirmed);
}

#[tokio::test]
async fn an_overdue_report_pauses_new_work_until_the_final_poll() {
    let (home, broker, job, output) = finished().await;
    let end = Utc::now() - Duration::minutes(1);
    home.db()
        .execute(
            "UPDATE jobs SET closed_at = ?1",
            [(end - Duration::hours(24)).timestamp_millis()],
        )
        .unwrap();
    home.db()
        .execute("UPDATE escrows SET deadline = ?1", [end.timestamp_millis()])
        .unwrap();
    let before = broker
        .refresh_peer_publication(HOME, &job, end - Duration::seconds(1))
        .await
        .unwrap();
    assert_eq!(before.state, PublicationState::Pending);
    assert_eq!(before.claim, None);
    let claim = PublicationClaim {
        revision: REVISION.into(),
        path: "file".into(),
        sha256: sha256_hex(output.as_bytes()),
    };
    let deadline = before.deadline.unwrap();
    home.broker
        .claim_publication(&home.alice.id(), &job, &signed(deadline), &claim, deadline)
        .unwrap();
    home.submit(&manifest("another", 1));
    assert!(take(&broker).await.is_none());
    assert_eq!(home.broker.peer_status(AWAY).unwrap().open_shards, 0);
    assert_eq!(broker.peer_status(HOME).unwrap().publication_cases, 0);
    let after = broker
        .refresh_peer_publication(HOME, &job, Utc::now())
        .await
        .unwrap();
    assert_eq!(after.claim, Some(claim));
    assert_eq!(after.state, PublicationState::Pending);
    assert!(take(&broker).await.is_some());
}

#[tokio::test]
async fn losing_the_final_poll_does_not_lose_a_timely_report_or_correction() {
    for correction in [false, true] {
        let (home, working, job, output) = finished().await;
        if correction {
            publish(&home, &job, "old");
        }
        let old = working
            .refresh_peer_publication(HOME, &job, Utc::now())
            .await
            .unwrap();
        let end = old.deadline.unwrap();
        let claim = PublicationClaim {
            revision: REVISION.into(),
            path: "file".into(),
            sha256: sha256_hex(output.as_bytes()),
        };
        home.broker
            .claim_publication(&home.alice.id(), &job, &signed(end), &claim, end)
            .unwrap();
        let mut offline = working.config().clone();
        offline.peers[0].broker = None;
        let (lost, _) = host(&offline, output.as_bytes()).await;
        let after = end + Duration::seconds(1);
        let pending = if correction {
            lost.check_peer_publication(HOME, &job, after)
                .await
                .unwrap()
        } else {
            lost.refresh_peer_publication(HOME, &job, after)
                .await
                .unwrap()
        };
        assert_eq!(pending.state, PublicationState::Pending);
        assert_eq!(pending.claim, old.claim);
        assert!(pending.status_error.is_some());
        drop(lost);
        let (online, _) = host(working.config(), output.as_bytes()).await;
        if correction {
            home.submit(&manifest("more", 1));
            assert!(
                take(&Arc::new(
                    open(working.config()).with_peer_limit(HOME, 10.0).unwrap()
                ))
                .await
                .is_none()
            );
        }
        let seen = online
            .refresh_peer_publication(HOME, &job, after)
            .await
            .unwrap();
        assert_eq!(seen.claim, Some(claim));
        assert_eq!(seen.state, PublicationState::Pending);
        let checked = online
            .check_peer_publication(HOME, &job, after)
            .await
            .unwrap();
        assert_eq!(checked.state, PublicationState::Confirmed);
        if correction {
            assert!(take(&working).await.is_some());
        }
    }
}

#[tokio::test]
async fn the_operator_can_decide_only_the_report_they_read() {
    for accept in [true, false] {
        let (home, working, id, output) = finished().await;
        let mut config = working.config().clone();
        config.policy.check_publications = false;
        config.peers[0].closing = true;
        let (broker, site) = host(&config, output.as_bytes()).await;
        let refresh = || broker.refresh_peer_publication(HOME, &id, Utc::now());
        publish(&home, &id, "old");
        let old = refresh().await.unwrap();
        publish(&home, &id, "file");
        let new = refresh().await.unwrap();
        let manual = broker
            .check_peer_publication(HOME, &id, Utc::now())
            .await
            .unwrap();
        assert_eq!(new.version, manual.version);
        assert!(manual.problem.unwrap().contains("operator"));
        assert!(site.requests.lock().unwrap().is_empty());
        let (choice, expected) = if accept {
            (PublicationDecision::Confirm, PublicationState::Confirmed)
        } else {
            (PublicationDecision::Reject, PublicationState::Case)
        };
        let decide = |v| broker.decide_peer_publication(HOME, &id, v, choice);
        assert!(decide(old.version).is_err());
        decide(new.version).unwrap();
        assert_eq!(refresh().await.unwrap().state, expected);
    }
}

#[tokio::test]
async fn serve_follows_a_publication_after_restart_even_while_closing() {
    let (home, working, id, output) = finished().await;
    publish(&home, &id, "file");
    let mut config = working.config().clone();
    config.peers[0].closing = true;
    drop(working);
    let (broker, site) = host(&config, output.as_bytes()).await;
    let server = relay::serve_member(broker.clone()).await;
    let member = server.member(&bob());
    for _ in 0..200 {
        member.member_status().await.unwrap();
        let saved = broker.peer_publication(HOME, &id).unwrap();
        if saved.state == PublicationState::Confirmed {
            assert_eq!(site.requested("/file"), 1);
            return;
        }
    }
    panic!("a pending publication was not checked");
}

#[tokio::test]
async fn a_correction_gets_a_new_download_even_before_the_old_retry() {
    let (home, working, id, output) = finished().await;
    publish(&home, &id, "mistake");
    let (broker, site) = host(working.config(), output.as_bytes()).await;
    let first = Utc::now();
    assert!(broker.follow_one_publication(HOME, first).await.unwrap());
    assert!(!broker.follow_one_publication(HOME, first).await.unwrap());
    assert!(broker.check_one_peer_file(first).await.unwrap());
    let next = first + Duration::minutes(1);
    assert!(!broker.check_one_peer_file(next).await.unwrap());
    publish(&home, &id, "file");
    let (restarted, second) = host(working.config(), output.as_bytes()).await;
    assert!(restarted.follow_one_publication(HOME, next).await.unwrap());
    assert!(restarted.check_one_peer_file(next).await.unwrap());
    assert_eq!(site.requested("/mistake"), 1);
    assert_eq!(second.requested("/file"), 1);
    let later = next + Duration::days(1);
    assert!(!restarted.follow_one_publication(HOME, later).await.unwrap());
    assert!(!restarted.check_one_peer_file(later).await.unwrap());
}

async fn hearthd(config: &std::path::Path, args: &[&str], success: bool) -> String {
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_hearthd"));
    cmd.arg("peer").args(args).arg("--config").arg(config);
    let out = tokio::task::spawn_blocking(move || cmd.output().unwrap())
        .await
        .unwrap();
    let text = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
    assert_eq!(out.status.success(), success, "{text}");
    text
}

#[tokio::test]
async fn the_operator_can_see_each_part_and_decide_by_version() {
    let (home, broker, id, output) = finished().await;
    let path = home.dir.path().join("working.toml");
    let peer = &broker.config().peers[0];
    std::fs::write(
        &path,
        format!(
            r#"
domain = "{AWAY}"
data_dir = "working"
approved_runtimes = ["{CUDA}"]
[policy]
check_publications = false
[[peers]]
domain = "{HOME}"
public_key = "{}"
broker = "{}"
"#,
            peer.public_key,
            peer.broker.as_deref().unwrap()
        ),
    )
    .unwrap();
    publish(&home, &id, "file");
    let list = hearthd(&path, &["publications", HOME], true).await;
    assert!(
        list.contains(&id) && list.contains("state=Pending"),
        "{list}"
    );
    let report = hearthd(&path, &["publications", HOME, &id, "--refresh"], true).await;
    let online = std::fs::read_to_string(&path).unwrap();
    let offline = online
        .lines()
        .filter(|line| !line.starts_with("broker ="))
        .collect::<Vec<_>>();
    std::fs::write(&path, offline.join("\n")).unwrap();
    let stale = hearthd(&path, &["publications", HOME, &id, "--refresh"], true).await;
    assert!(
        stale.contains("status request failed") && stale.contains("operator"),
        "{stale}"
    );
    assert!(
        broker
            .peer_publication(HOME, &id)
            .unwrap()
            .status_error
            .is_some()
    );
    std::fs::write(&path, online).unwrap();
    broker
        .refresh_peer_publication(HOME, &id, Utc::now())
        .await
        .unwrap();
    let saved = hearthd(&path, &["publications", HOME, &id], true).await;
    assert!(
        !saved.contains("status request failed") && saved.contains("operator"),
        "{saved}"
    );
    let sha = sha256_hex(output.as_bytes());
    for field in [
        "version=1",
        "operator",
        "hf://alice/results",
        "MIT",
        REVISION,
        "file",
        &format!("shard=0 bytes={} sha256={sha}", output.len()),
    ] {
        assert!(report.contains(field), "missing {field} in {report}");
    }
    hearthd(
        &path,
        &["decide-publication", HOME, &id, "0", "confirm"],
        false,
    )
    .await;
    hearthd(
        &path,
        &["decide-publication", HOME, &id, "1", "reject"],
        true,
    )
    .await;
    let peers = hearthd(&path, &["list"], true).await;
    assert!(
        peers.contains("cases=0") && peers.contains("publication_cases=1"),
        "{peers}"
    );
    hearthd(
        &path,
        &["decide-publication", HOME, &id, "2", "close-case"],
        true,
    )
    .await;
    assert!(broker.peer_publications(HOME).unwrap().is_empty());
}
