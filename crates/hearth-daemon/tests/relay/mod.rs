//! The working Guild has its own key, workers and database.

#![allow(dead_code)]

use hearth_daemon::{GuildConfig, create_missing_broker_key};

use crate::home::{AWAY, HOME, Home, bob, eve, open};
use crate::wire::start;

pub async fn connect(home: &mut Home) -> GuildConfig {
    let mut config = home.config.clone();
    config.domain = AWAY.into();
    config.data_dir = home.dir.path().join("working");
    let key = create_missing_broker_key(&config.data_dir).unwrap();
    home.config.peers[0].public_key = key.public_key();
    home.broker = open(&home.config);
    let server = start(home).await;
    config.peers.truncate(1);
    let peer = &mut config.peers[0];
    peer.domain = HOME.into();
    peer.public_key = server.key;
    peer.broker = Some(format!("http://{}", server.address));
    let broker = open(&config);
    for worker in [bob(), eve()] {
        broker
            .add_member(worker.identity, super::home::t0())
            .unwrap();
    }
    config
}

/// The other broker claims to have read this dataset. We still check it ourselves.
pub fn scored(home: &Home, config: &GuildConfig, rows: &str) -> String {
    use hearth_client::api::SubmitJob;
    use hearth_client::auth::{manifest_payload, sha256_hex};
    let digest = sha256_hex(rows.as_bytes());
    let datasets = config.data_dir.join("datasets");
    std::fs::create_dir_all(&datasets).unwrap();
    std::fs::write(datasets.join(format!("{digest}.jsonl")), rows).unwrap();
    let revision = "a".repeat(40);
    let manifest = crate::home::manifest("sums", 2)
        .replace(
            "hf://org/data",
            &format!("hf://datasets/lab/data@{revision}/sums.jsonl"),
        )
        .replace(&"3".repeat(64), &digest)
        + "[workload.verifier]\nname = \"hearth.verifiers.numeric_answer_v1\"\nanswer_field = \"a\"\n";
    let signed = SubmitJob {
        signature: home.alice.key.sign(&manifest_payload(HOME, &manifest)),
        manifest,
    };
    home.broker
        .submit_job(
            &home.alice.identity,
            &signed,
            &[2.0, 3.0],
            crate::home::t0(),
        )
        .unwrap()
        .job_id
}

/// Start the working broker with the same background tasks as hearthd.
pub async fn serve_member(broker: std::sync::Arc<hearth_daemon::Broker>) -> crate::wire::Server {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let key = hearth_daemon::broker_key(&broker.config().data_dir)
        .unwrap()
        .public_key();
    tokio::spawn(hearth_daemon::serve(
        broker,
        listener,
        std::future::pending(),
    ));
    crate::wire::Server { address, key }
}

/// Put an observer or an uncooperative peer on the other end of the real client.
pub async fn replace_peer(config: &mut GuildConfig, app: axum::Router) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    config.peers[0].broker = Some(format!("http://{}", listener.local_addr().unwrap()));
    tokio::spawn(async move { axum::serve(listener, app).await });
}
