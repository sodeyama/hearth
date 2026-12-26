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
