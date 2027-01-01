use super::*;
use crate::setup::{schema::Role as ProfileRole, settings::Profile, store::Store};
use serde_json::json;
use std::{process, time::Duration};

async fn signal(root: &Path, name: &str) {
    tokio::time::timeout(Duration::from_secs(25), async {
        while !root.join(name).exists() {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("terminal did not reach the next step");
}

pub(super) fn desk(root: &Path, pin: &str, url: &str) {
    let credentials = Credentials::new("github:alice", "home.example", key(2));
    let identity = root.join("owner");
    credentials.create(&identity).unwrap();
    let p = Profile {
        roles: [ProfileRole::Console].into(),
        settings: [
            ("console.broker".into(), json!(url)),
            ("console.broker_key".into(), json!(pin)),
            ("console.identity".into(), json!(identity)),
        ]
        .into(),
    };
    let store = Store::open(&root.join("profiles-v1"), true).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO revisions(name,revision,body) VALUES('desk',1,?1)",
            [serde_json::to_string(&p).unwrap()],
        )
        .unwrap();
}

#[tokio::test]
#[ignore = "set HEARTH_TEST_CLI to an absolute path to this checkout's hearth binary, with Python 3 and a pseudo-terminal"]
async fn one_private_page_survives_switches_and_clears_on_connection_loss() {
    let binary = PathBuf::from(std::env::var_os("HEARTH_TEST_CLI").unwrap());
    assert!(binary.is_absolute() && binary.is_file());
    let mut lab = Pilot::open(2).await;
    for node in lab.nodes.iter_mut().rev() {
        let (_, _, _, assignment) = node.poll(&lab.home, &lab.plan, 1);
        assert!(assignment.award.is_some());
    }
    let dir = tempdir().unwrap();
    let root = dir.path().to_owned();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let order = &lab.plan.order.body;
    desk(&root, &order.provider.guild.key, &format!("http://{addr}"));
    let job = order.job.clone();
    let (stop, done) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(serve(lab.home.clone(), listener, async {
        let _ = done.await;
    }));
    let mut console = tokio::task::spawn_blocking(move || {
        let status = process::Command::new("python3")
            .args(["-B", "-S", "-c", include_str!("terminal.py")])
            .arg(binary)
            .arg(job)
            .current_dir(&root)
            .status()
            .unwrap();
        assert!(status.success(), "{status}");
    });
    tokio::select! {
        ()=signal(dir.path(),"disconnect")=>(),
        r=&mut console=>panic!("console exited before disconnect: {r:?}"),
    }
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    tokio::select! {
        ()=signal(dir.path(),"reconnect")=>(),
        r=&mut console=>panic!("console exited before reconnect: {r:?}"),
    }
    let listener = TcpListener::bind(addr).await.unwrap();
    let (stop, done) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(serve(lab.home.clone(), listener, async {
        let _ = done.await;
    }));
    console.await.unwrap();
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
}
