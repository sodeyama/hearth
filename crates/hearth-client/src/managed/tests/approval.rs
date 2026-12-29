use super::*;
use crate::{Credentials, auth::manifest_payload, document};

fn signer(name: &str, n: u8) -> Credentials {
    Credentials::new(name, "home.example", key(n))
}

#[test]
fn consent_covers_every_byte_and_an_independent_controller_pin() {
    let a = owner();
    let raw = roster::raw("automatic", 32, 8);
    let alice = signer("github:alice", 2);
    let k = &a.guild.key;
    let draft = ScopeDraft::preview(&raw, &a).unwrap();
    let review = draft.review.reference();
    assert!(ScopeApproval::approve(&raw, &signer("github:other", 2), k, &review).is_none());
    assert!(ScopeApproval::approve(&raw, &signer("github:alice", 220), k, &review).is_none());
    assert!(ScopeApproval::approve(&raw, &alice, &key(221).public_key(), &review).is_none());
    let signed = ScopeApproval::approve(&raw, &alice, k, &review).unwrap();
    let encoded = serde_json::to_vec(&signed).unwrap();
    let envelope = document::decode::<ScopeApproval>(&encoded).unwrap();
    assert_eq!(envelope, signed);
    let job = signed.verify(&raw, &a).unwrap();
    assert_eq!(job.id(), draft.review.job);
    assert_eq!(job.draft().assignment, draft.assignment);
    let mut other = a.clone();
    other.guild.key = key(221).public_key();
    let moved = ScopeDraft::preview(&raw, &other).unwrap();
    assert_eq!(moved.review.job, job.id());
    assert_ne!(moved.review.reference(), review);
    assert!(signed.verify(&raw, &other).is_none());
    let mut altered = signed.clone();
    altered.review.body.requester = other.clone();
    assert!(altered.verify(&raw, &other).is_none());
    other = a.clone();
    other.member = "github:alice2@home.example".into();
    assert!(signed.verify(&raw, &other).is_none());
    for text in [
        format!("{raw}\n"),
        raw.replace(&key(90).public_key(), &key(135).public_key()),
        raw.replace(&key(3).public_key(), &key(140).public_key()),
        raw.replace("1.25", "3.5"),
        raw.replace("alice/outputs", "alice/later"),
    ] {
        assert_ne!(ScopeDraft::preview(&text, &a).unwrap().review.job, job.id());
        assert!(ScopeApproval::approve(&text, &alice, k, &review).is_none());
        assert!(signed.verify(&text, &a).is_none());
        let mut mixed = signed.clone();
        mixed.manifest_signature = alice.key.sign(&manifest_payload(&a.guild.domain, &text));
        assert!(mixed.verify(&text, &a).is_none());
        assert!(mixed.verify(&raw, &a).is_none());
    }
}

#[test]
fn a_signature_alone_cannot_change_the_assignment_protocol() {
    let a = owner();
    let raw = roster::raw("named", 1, 0);
    let draft = ScopeDraft::preview(&raw, &a).unwrap();
    assert!(document::decode::<ScopeApproval>(&serde_json::to_vec(&draft).unwrap()).is_err());
    let alice = signer("github:alice", 2);
    let k = &a.guild.key;
    let signed = ScopeApproval::approve(&raw, &alice, k, &draft.review.reference()).unwrap();
    let mut invalid = signed.clone();
    invalid.version = 2;
    assert!(invalid.verify(&raw, &a).is_none());
    let mut invalid = signed.clone();
    invalid.review.version = 2;
    assert!(invalid.verify(&raw, &a).is_none());
    let mut invalid = signed.clone();
    invalid.manifest_signature = invalid.review.signature.clone();
    assert!(invalid.verify(&raw, &a).is_none());
    assert!(signed.verify(include_str!("owner.toml"), &a).is_none());
    assert!(ApprovedJob::verify(&raw, &signed.manifest_signature, &a).is_none());
}
