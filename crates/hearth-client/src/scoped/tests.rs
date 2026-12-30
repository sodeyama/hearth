mod access;
mod budget;
mod decision;
mod fetch;
mod machine;
mod pledge;
mod posting;
mod private;
mod publish;
mod rehearsal;
mod release;
mod route;
mod sample;
mod selection;
mod task;
mod trial;
mod vote;
mod written;
use super::*;
use crate::{Credentials, introduction::Guild, managed::ScopeDraft};
use hearth_core::SecretKey;

fn key(n: u8) -> SecretKey {
    SecretKey::from_seed([n; 32])
}

fn account(name: &str, n: u8, domain: &str, b: u8) -> Account {
    Account {
        member: format!("github:{name}@{domain}"),
        key: key(n).public_key(),
        guild: Guild {
            domain: domain.into(),
            key: key(b).public_key(),
        },
    }
}

fn submission() -> Submission {
    let requester = account("alice", 2, "home.example", 1);
    let writer = account("bob", 3, "away.example", 4);
    let (base, _) = include_str!("../managed/tests/owner.toml")
        .split_once("[scheduling.assignment]")
        .unwrap();
    let manifest = format!(
        "{base}[scheduling.assignment]\nmode='named'\n[[scheduling.assignment.writers]]\nguild={{domain='away.example',key='{}'}}\nmember='{}'\nkey='{}'\n",
        writer.guild.key, writer.member, writer.key
    );
    let review = ScopeDraft::preview(&manifest, &requester)
        .unwrap()
        .review
        .reference();
    let author = Credentials::new("github:alice", "home.example", key(2));
    let approval =
        ScopeApproval::approve(&manifest, &author, &requester.guild.key, &review).unwrap();
    let stage = Stage {
        review,
        request: "01".repeat(16),
        issued: 110,
    }
    .sign(&key(2))
    .unwrap();
    Submission {
        manifest,
        approval,
        stage,
    }
}

#[test]
fn a_review_does_not_stage_anything_and_a_different_member_cannot_act_for_the_requester() {
    let s = submission();
    let owner = s.requester();
    let stranger = account("bob", 3, "away.example", 4);
    let job = s.verify(owner, 111).unwrap();
    assert!(s.verify(owner, 109).is_none());
    assert!(s.verify(owner, 60110).is_none());
    assert!(s.verify(&stranger, 111).is_none());
    let mut proxy = s.clone();
    proxy.stage = proxy.stage.body.sign(&key(3)).unwrap();
    assert!(proxy.verify(owner, 111).is_none());
    assert!(proxy.verify(&stranger, 111).is_none());
    let mut different = s.clone();
    different.manifest.push('\n');
    assert!(different.verify(owner, 111).is_none());
    let close = Close {
        job: job.id().into(),
        stage: s.stage.body.reference(),
        request: "03".repeat(16),
        issued: 200,
    }
    .sign(&key(2))
    .unwrap();
    assert!(close.closes(&s, owner, 111, 201));
    assert!(!close.closes(&s, owner, 111, 60200));
    assert!(!close.closes(&s, &stranger, 111, 201));
    let mut next = s.clone();
    next.stage.body.request = "02".repeat(16);
    next.stage = next.stage.body.sign(&key(2)).unwrap();
    assert!(next.verify(owner, 111).is_some());
    assert!(!close.closes(&next, owner, 111, 201));
}
