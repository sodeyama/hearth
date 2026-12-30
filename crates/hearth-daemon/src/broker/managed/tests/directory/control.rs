use super::*;
use hearth_client::{
    Credentials,
    capacity::{Browse, Command, Control, Selection},
    control::OwnerClient,
};
use std::sync::Arc;

fn live() -> Display {
    let d = Display::new();
    d.lab
        .broker
        .transact(|db| {
            db.execute(
                "UPDATE owner_devices SET last_seen_s=?1",
                [Utc::now().timestamp()],
            )?;
            Ok(())
        })
        .unwrap();
    d
}

#[tokio::test]
async fn local_member_control_shows_only_the_authorized_label_and_slot() {
    let d = live();
    let b = Arc::new(d.lab.broker);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let client = |name: &str, n: u8| {
        OwnerClient::new(
            &url,
            &d.lab.owner.guild.key,
            Credentials {
                identity: Identity::new(name, "home.example", key(n).public_key()),
                key: key(n),
            },
        )
        .unwrap()
    };
    let (stop, rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(crate::serve(b, listener, async move {
        let _ = rx.await;
    }));
    let owner = client("github:alice", 2);
    let reader = client("github:bob", 200);
    let target = &d.host.device.target;
    let audience = &d.audience;
    let list = Selection::Page { after: None };
    assert!(reader.prepare_capacity(target, audience).await.is_err());
    let c = owner.prepare_capacity(target, audience).await.unwrap();
    let exact = Selection::Exact {
        slot: c.generation.clone(),
    };
    assert!(
        reader
            .capacity(list.clone())
            .await
            .unwrap()
            .page
            .rows
            .is_empty()
    );
    let mut n = Notice {
        host: c.host,
        audience: c.audience,
        generation: c.generation,
        revision: c.revision,
        sequence: 1,
        observed_ms: c.issued_ms,
        expires_ms: c.issued_ms + 45000,
        disclosure: Some(Disclosure {
            label: "Laptop".into(),
            runtime: crate::MlxRuntime::reference(),
            memory_gib: Some(8),
            free: true,
        }),
    };
    let ad = n.clone().sign(&key(2)).unwrap();
    assert!(reader.update_capacity(&ad).await.is_err());
    assert!(owner.update_capacity(&ad).await.unwrap());
    assert!(!owner.update_capacity(&ad).await.unwrap());
    for selection in [&list, &exact] {
        assert!(
            owner
                .capacity(selection.clone())
                .await
                .unwrap()
                .page
                .rows
                .is_empty()
        );
        let page = reader.capacity(selection.clone()).await.unwrap().page;
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.rows[0].disclosure, n.disclosure.clone().unwrap());
    }
    n.revision += 1;
    n.sequence += 1;
    n.disclosure = None;
    assert!(
        owner
            .update_capacity(&n.sign(&key(2)).unwrap())
            .await
            .unwrap()
    );
    assert!(owner.update_capacity(&ad).await.is_err());
    for s in [list, exact] {
        assert!(reader.capacity(s).await.unwrap().page.rows.is_empty());
    }
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
}

#[test]
fn only_the_real_viewer_can_use_a_control_request_once() {
    let d = live();
    let home = &d.lab.broker;
    let viewer = &d.audience.viewer;
    let read = Control {
        version: 1,
        request: Command::Read {
            query: Browse {
                issuer: d.lab.owner.guild.clone(),
                audience: d.audience.clone(),
                request: id(11),
                observed_ms: Utc::now().timestamp_millis(),
                selection: Selection::Page { after: None },
            },
        },
    };
    let request = crate::SignedRequest {
        sha256: hash(41),
        signed_at: Utc::now(),
    };
    let stranger = Identity::new("github:alice", "home.example", key(2).public_key());
    assert!(home.capacity_control(&stranger, &request, &read).is_err());
    let who = Identity::new("github:bob", "home.example", viewer.key.clone());
    assert!(home.capacity_control(&who, &request, &read).is_ok());
    assert!(home.capacity_control(&who, &request, &read).is_err());
}
