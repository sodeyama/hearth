use super::*;
use hearth_core::SecretKey;

fn application() -> (Application, SecretKey, SecretKey) {
    let (member, broker) = (SecretKey::from_seed([1; 32]), SecretKey::from_seed([2; 32]));
    let proposal = Application {
        id: "01".repeat(16),
        home: Guild {
            domain: "home.example".into(),
            key: broker.public_key(),
        },
        handle: "github:alice".into(),
        member_key: member.public_key(),
        audience: vec![Guild {
            domain: "away.example".into(),
            key: SecretKey::from_seed([3; 32]).public_key(),
        }],
        issued: 100,
        expires: 100 + DAY,
    };
    (proposal, member, broker)
}

#[test]
fn signatures_cover_the_application_and_exact_reply() {
    let (app, member, broker) = application();
    let request = app.clone().sign(&member).unwrap();
    assert!(request.valid());
    let bytes = serde_json::to_vec(&request).unwrap();
    assert_eq!(decode::<Signed<Application>>(&bytes).unwrap(), request);
    for choice in [Choice::Approve, Choice::Decline] {
        let reply = Decision {
            application: app.reference(),
            choice,
            decided: 101,
        }
        .sign(&broker)
        .unwrap();
        let check = |r: &Signed<Application>, d: &Signed<Decision>| {
            d.matches(r, &app.home, &app.member_key, 102)
        };
        assert!(check(&request, &reply));
        assert!(!reply.matches(&request, &app.home, &app.member_key, 100));
        let mut altered = reply.clone();
        altered.body.decided = 100;
        assert!(!check(&request, &altered));
        assert!(!check(&request, &reply.body.clone().sign(&member).unwrap()));
        for at in [app.issued - 1, app.expires] {
            let late = Decision {
                decided: at,
                ..reply.body.clone()
            }
            .sign(&broker)
            .unwrap();
            assert!(!late.matches(&request, &app.home, &app.member_key, at + 5));
        }
        let mut changed = app.clone();
        changed.audience.clear();
        assert!(!check(&changed.sign(&member).unwrap(), &reply));
    }
    let mut altered = request.clone();
    altered.body.audience[0].domain = "other.example".into();
    assert!(!altered.valid());
    assert!(!app.sign(&broker).unwrap().valid());
}

#[test]
fn strict_size_and_shape() {
    let (mut app, _, _) = application();
    let mut encoded = serde_json::to_vec(&app).unwrap();
    encoded.resize(LIMIT, b' ');
    assert_eq!(decode::<Application>(&encoded).unwrap(), app);
    encoded.push(b' ');
    assert!(decode::<Application>(&encoded).is_err());
    let json = serde_json::to_string(&app).unwrap();
    for bad in [
        json.replacen('{', r#"{"id":"duplicate","#, 1),
        json.replacen('{', r#"{"path":"extra","#, 1),
        json.replace(
            &serde_json::to_string(&app.home).unwrap(),
            &serde_json::to_string(&[&app.home.domain, &app.home.key]).unwrap(),
        ),
    ] {
        assert!(decode::<Application>(bad.as_bytes()).is_err());
    }
    assert!(app.live(100));
    assert!(!app.live(app.expires));
    app.expires += 1;
    assert!(!app.valid());
    app.expires -= 1;
    app.audience.push(app.audience[0].clone());
    assert!(!app.valid());
    app.audience[1].domain = "second.example".into();
    assert!(!app.valid());
    app.audience[1].key = SecretKey::from_seed([4; 32]).public_key();
    assert!(app.valid());
    app.audience.reverse();
    assert!(!app.valid());
}

#[test]
fn public_documents_do_not_overwrite_existing_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("request");
    let (app, key, _) = application();
    let doc = app.sign(&key).unwrap();
    create(&path, &doc).unwrap();
    assert!(create(&path, &doc.body).is_err());
    assert_eq!(read::<Signed<Application>>(&path).unwrap(), doc);
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains(&key.to_secret_hex())
    );
}
