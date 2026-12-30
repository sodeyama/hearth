use super::*;
use hearth_client::managed::view::{Inspect, Phase, Readout};

#[tokio::test]
async fn the_signed_reader_is_scoped_to_one_member_and_one_job_after_reconnect() {
    let mut lab = Pilot::open(2).await;
    let controller = lab.plan.order.body.provider.guild.key.clone();
    let bob = Identity::new("github:bob", "home.example", key(72).public_key());
    lab.home.add_member(bob.clone(), Utc::now()).unwrap();
    let job = lab.plan.order.body.job.clone();
    let q = Inspect::Status {
        job: job.clone(),
        from: 0,
    };
    let targets: Vec<_> = lab
        .nodes
        .iter()
        .map(|n| n.consent.host.device.clone())
        .collect();
    let connect = |url: &str, handle: &str, n: u8, pin: &str| {
        let identity = Identity::new(handle, "home.example", key(n).public_key());
        OwnerClient::new(
            url,
            pin,
            Credentials {
                identity,
                key: key(n),
            },
        )
        .unwrap()
    };
    for round in 0..2 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (stop, done) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(serve(lab.home.clone(), listener, async {
            let _ = done.await;
        }));
        let owner = connect(&url, "github:alice", 2, &controller);
        let reader = connect(&url, "github:bob", 72, &controller);
        let roster = owner.inspect(Inspect::Inventory).await.unwrap();
        assert_eq!(
            roster.data,
            Readout::Inventory {
                devices: targets.clone()
            }
        );
        assert_eq!(
            reader.inspect(Inspect::Inventory).await.unwrap().data,
            Readout::Inventory { devices: vec![] }
        );
        assert!(reader.inspect(q.clone()).await.is_err());
        for wrong in [
            connect(&url, "github:alice", 11, &controller),
            connect(&url, "github:alice", 51, &controller),
            connect(&url, "github:alice", 2, &key(99).public_key()),
        ] {
            assert!(wrong.inspect(q.clone()).await.is_err());
        }
        for bad in [
            Inspect::Status {
                job: job.clone(),
                from: 4,
            },
            Inspect::Status {
                job: id(91),
                from: 0,
            },
        ] {
            assert!(owner.inspect(bad).await.is_err());
        }
        let view = owner.inspect(q.clone()).await.unwrap();
        let Readout::Status { page } = view.data else {
            panic!()
        };
        assert_eq!(page.counts.total, 4);
        assert_eq!(page.counts.held, round);
        assert_eq!(
            page.rows[0].phase,
            if round == 0 {
                Phase::Waiting
            } else {
                Phase::Assigned
            }
        );
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
        if round == 0 {
            let _ = lab.nodes[0].poll(&lab.home, &lab.plan, 1);
            let cfg = lab.home.config().clone();
            drop(lab.home);
            lab.home = Arc::new(Broker::open(cfg).unwrap().with_device_control().unwrap());
        }
    }
}
