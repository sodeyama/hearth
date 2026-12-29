use super::*;

#[test]
fn an_approved_route_obeys_individual_and_partner_cases() {
    let home = Lab::new();
    let other = Lab::for_domain("z.example");
    let a = &home.broker;
    let b = &other.broker;
    let doc = locks::link(a, b);
    let member = participant(&other, 41);
    let file = locks::prepare(&home, std::slice::from_ref(&member), 9);
    let route = locks::route(
        &home,
        &other,
        41,
        Some(&doc),
        &file,
        Utc::now().timestamp_millis(),
    );
    let eligible = || {
        b.recognizes_scoped_route(
            a,
            &file.approval.review.body.job,
            Some(&doc.invitation.body.id),
            &route,
        )
    };
    let worker = Identity::new("github:member41", "z.example", member.key);
    assert!(eligible());
    a.transact(|db| {
        assert!(store::open_peer_case(db, &worker, Utc::now())?);
        Ok(())
    })
    .unwrap();
    assert!(!eligible());
    a.transact(|db| {
        assert!(store::close_peer_case(db, "z.example", "github:member41")?);
        Ok(())
    })
    .unwrap();
    assert!(eligible());
    for n in 51..54 {
        let who = Identity::new(
            format!("github:member{n}"),
            "z.example",
            key(n).public_key(),
        );
        a.transact(|db| {
            assert!(store::open_peer_case(db, &who, Utc::now())?);
            Ok(())
        })
        .unwrap();
        assert_eq!(eligible(), n < 53);
    }
}

#[test]
fn manual_partners_cannot_replace_an_invitation_on_either_controller() {
    let mut a = Lab::new();
    let mut b = Lab::for_domain("z.example");
    let doc = locks::link(&a.broker, &b.broker);
    let member = participant(&b, 41);
    let file = locks::prepare(&a, &[member], 9);
    let route = locks::route(&a, &b, 41, Some(&doc), &file, Utc::now().timestamp_millis());
    let eligible = |a: &Lab, b: &Lab| {
        b.broker.recognizes_scoped_route(
            &a.broker,
            &file.approval.review.body.job,
            Some(&doc.invitation.body.id),
            &route,
        )
    };
    assert!(eligible(&a, &b));
    let mut peer = crate::config::PeerConfig {
        domain: b.owner.guild.domain.clone(),
        public_key: key(91).public_key(),
        broker: None,
        max_open_shards: 1,
        credit_limit_ncu: None,
        primitives: [hearth_core::WorkloadPrimitive::EvalShard].into(),
        closing: true,
    };
    a.broker.config.peers.push(peer.clone());
    assert!(!eligible(&a, &b));
    a.broker.config.peers[0].closing = false;
    a.broker.config.peers[0].public_key = b.owner.guild.key.clone();
    assert!(!eligible(&a, &b));
    a.broker.config.peers.clear();
    assert!(eligible(&a, &b));
    peer.domain = a.owner.guild.domain.clone();
    peer.public_key = key(92).public_key();
    peer.closing = false;
    b.broker.config.peers.push(peer);
    assert!(!eligible(&a, &b));
    b.broker.config.peers[0].credit_limit_ncu = Some(0.0);
    assert!(!eligible(&a, &b));
    b.broker.config.peers.clear();
    assert!(eligible(&a, &b));
}
