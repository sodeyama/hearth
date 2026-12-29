use super::super::{
    panel::voter,
    release::proof,
    screen::{Rig, install},
    witness::reopen,
};
use super::*;

#[test]
#[ignore = "requires matching CLI and daemon binaries"]
fn signed_cross_guild_choices_need_both_active_copies_and_end_on_either_side() {
    for reverse in [false, true] {
        let a = Crew::new(reverse);
        let b = Crew::new(!reverse);
        let third = Crew::new(reverse);
        b.join(b.writer);
        let (left, right) = (&a.lab.owner.guild, &b.lab.owner.guild);
        let propose = a.request(
            "hearthd",
            &[
                "invite",
                "propose",
                "--config",
                "guild.toml",
                "--origin",
                &format!("https://{}/", left.domain),
                "--peer",
                &right.domain,
                "--peer-key",
                &right.key,
                "--peer-origin",
                &format!("https://{}/", right.domain),
                "--out",
                "proposal",
                "--json",
            ],
        );
        let tag = propose["reference"].as_str().unwrap();
        let step = |at: &Crew,
                    peer: &Guild,
                    action: &str,
                    input: &std::path::Path,
                    name: &str,
                    expected: Option<&str>| {
            let raw = at.call(
                "hearthd",
                &[
                    "invite",
                    action,
                    "--config",
                    "guild.toml",
                    "--document",
                    input.to_str().unwrap(),
                    "--peer-key",
                    &peer.key,
                    "--confirm",
                    tag,
                    "--out",
                    name,
                    "--json",
                ],
                expected.is_some(),
            );
            let path = at.path(name);
            if let Some(phase) = expected {
                let value: Value = serde_json::from_str(&raw).unwrap();
                assert_eq!(value["phase"], phase);
                assert_eq!(value["work_access"], false);
            } else {
                assert!(!path.exists());
            }
            path
        };
        let first = step(
            &a,
            right,
            "approve",
            &a.path("proposal"),
            "first",
            Some("pending"),
        );
        step(&third, right, "approve", &first, "copied", None);
        let agreed = step(&b, left, "approve", &first, "agreement", Some("agreed"));
        let active = step(&a, right, "exchange", &agreed, "active", Some("active"));
        let doc: Transcript = read(&active).unwrap();
        let file = a.register(&b, &[b.writer]);
        let who = voter(&b.lab, b.writer);
        let device = install(&b.lab, &who, b.writer, b.device);
        let rig = Rig::new(
            &a.lab,
            &b.lab,
            Some(&doc),
            &file,
            &device,
            b.writer,
            b.device,
        );
        let here = || rig.local();
        let x = rig.offer(&here);
        let check = |enabled: bool| {
            let h = reopen(&a.lab.broker);
            let p = reopen(&b.lab.broker);
            assert_eq!(
                p.recognizes_scoped_route(&h, &rig.job, rig.invite.as_deref(), &rig.route),
                enabled
            );
            if !enabled {
                assert!(p.reserve_scoped(&h, &x).is_err());
            }
        };
        check(false);
        let both = step(&b, left, "exchange", &active, "both", Some("active"));
        check(true);
        let (h, p) = (&a.lab.broker, &b.lab.broker);
        let bid = p.reserve_scoped(h, &x).unwrap();
        let choice = p.choose_scoped(h, &x, &bid).unwrap().unwrap();
        assert!(p.current_scoped(h, &x, &choice));
        let (closer, other) = if reverse { (&a, &b) } else { (&b, &a) };
        let closed = step(
            closer,
            &other.lab.owner.guild,
            "end",
            &both,
            "closed",
            Some("closed"),
        );
        check(false);
        assert!(!p.current_scoped(h, &x, &choice));
        assert!(p.choose_scoped(h, &x, &bid).is_err());
        let release = proof(&rig, &bid, b.device);
        let end = p
            .release_scoped(h, &rig.job, &rig.route, &bid, &release)
            .unwrap();
        assert!(h.acknowledge_scoped_return(&rig.job, &end).unwrap());
        step(
            other,
            &closer.lab.owner.guild,
            "exchange",
            &closed,
            "notice",
            Some("closed"),
        );
        step(
            closer,
            &other.lab.owner.guild,
            "exchange",
            &active,
            "stale",
            None,
        );
        check(false);
        let retry = p
            .release_scoped(h, &rig.job, &rig.route, &bid, &release)
            .unwrap();
        assert_eq!(end, retry);
        for (db, n, m) in [(h, 1, 0), (p, 0, 1)] {
            db.transact(|db| {
                let stats: (u32, u32, u32, u32) = db.query_row(
                    "SELECT
                    (SELECT COUNT(*) FROM scoped_choices WHERE returned_ms IS NOT NULL),
                    (SELECT COUNT(*) FROM scoped_bids WHERE returned_ms IS NOT NULL),
                    (SELECT COUNT(*) FROM scoped_commitments),(SELECT COUNT(*) FROM leases)",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )?;
                assert_eq!(stats, (n, m, 0, 0));
                Ok(())
            })
            .unwrap();
        }
    }
}
