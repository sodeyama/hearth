use super::*;
pub(super) fn raw(mode: &str, writers: usize, scores: usize) -> String {
    use std::fmt::Write;
    let (prefix, _) = include_str!("owner.toml")
        .split_once("[scheduling.assignment]")
        .unwrap();
    let mut doc = format!("{prefix}[scheduling.assignment]\nmode='{mode}'\n");
    if writers == 0 {
        doc.push_str("writers=[]\n");
    }
    for n in 0..writers {
        writeln!(doc,"[[scheduling.assignment.writers]]\nguild={{domain='w{n}.example',key='{}'}}\nmember='github:user{n}@w{n}.example'\nkey='{}'",
            key(3+n as u8).public_key(),key(40+n as u8).public_key()).unwrap();
    }
    for n in 0..scores {
        writeln!(
            doc,
            "[[scheduling.assignment.score_guilds]]\ndomain='s{n}.example'\nkey='{}'",
            key(90 + n as u8).public_key()
        )
        .unwrap();
    }
    doc
}

#[test]
fn rosters_do_not_enable_legacy_or_own_device_work() {
    let a = owner();
    for mode in ["named", "automatic"] {
        let text = raw(mode, 1, 0);
        let draft = ScopeDraft::preview(&text, &a).unwrap();
        assert!(draft.assignment.score_guilds.is_empty());
        assert_eq!(draft.operators.len(), 2);
        assert_eq!(draft.quote.shards, 4);
        assert!(draft.quote.estimated_ncu > draft.quote.writing_ncu);
        assert!(hearth_core::manifest::parse_manifest_toml(&text).is_err());
        let signature = key(2).sign(&crate::auth::manifest_payload(&a.guild.domain, &text));
        assert!(ApprovedJob::verify(&text, &signature, &a).is_none());
    }
    let max = ScopeDraft::preview(&raw("automatic", 32, 8), &a).unwrap();
    assert_eq!(max.operators.len(), 41);
    assert_eq!(max.assignment.writers.len(), 32);
    assert_eq!(max.assignment.score_guilds.len(), 8);
    for (mode, w, s) in [
        ("named", 2, 0),
        ("named", 0, 1),
        ("automatic", 0, 0),
        ("automatic", 33, 0),
        ("automatic", 1, 9),
        ("any", 1, 0),
    ] {
        assert!(ScopeDraft::preview(&raw(mode, w, s), &a).is_none());
    }
    assert!(ScopeDraft::preview(include_str!("owner.toml"), &a).is_none());
}

#[test]
fn writers_and_scorers_cannot_change_the_key_or_role_of_an_identity() {
    let a = owner();
    let original = raw("automatic", 2, 2);
    let k = |n| key(n).public_key();
    let preview = |s: &str| ScopeDraft::preview(s, &a);
    let local = original
        .replace("w0.example", "home.example")
        .replace(&k(3), &a.guild.key);
    assert_eq!(preview(&local).unwrap().operators.len(), 4);
    let same = original
        .replace("s0.example", "w0.example")
        .replace(&k(90), &k(3));
    assert_eq!(preview(&same).unwrap().operators.len(), 4);
    for changed in [
        original.replace("user0", "ALIce"),
        original.replace("user0", "USER1"),
        original.replace(&k(40), &k(41)),
        original.replace(&k(40), &a.key),
        original.replace(&k(4), &k(3)),
        original.replace(&k(4), &k(40)),
        original.replace(&k(90), &a.key),
        original.replace(&k(90), &k(41)),
        original
            .replace("s0.example", "home.example")
            .replace(&k(90), &a.guild.key),
        original
            .replace("s0.example", "s1.example")
            .replace(&k(90), &k(91)),
        original.replace("w0.example", "w1.example"),
        original.replace("s1.example", "s0.example"),
        original.replace("v1alpha2", "v1alpha1"),
        original.replace("[scheduling]", "[scheduling]\npeers=false"),
        original.replace("mode=", "device_scope='unused'\nmode="),
        original.replace("mode=", "extra='unused'\nmode="),
        original.replace("likelihood", "replay"),
        original.replace("1.25", "1.5e308"),
        original.replace("github:alice", "github:other"),
        original.replace("home.example", "other.example"),
    ] {
        assert_ne!(changed, original);
        assert!(preview(&changed).is_none());
    }
}
