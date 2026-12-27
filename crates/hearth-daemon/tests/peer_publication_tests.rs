//! What a working Guild knows about the other Guild's publication (RFC-0008 §7).

mod home;
mod relay;
mod wire;

use std::sync::Arc;

use chrono::{DateTime, Utc};
use hearth_client::api::Lease;
use hearth_daemon::{Broker, PublicationDecision, PublicationState};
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
