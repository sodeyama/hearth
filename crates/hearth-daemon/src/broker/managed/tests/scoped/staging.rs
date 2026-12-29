use super::*;
use super::{
    assess::terms,
    crew::Crew,
    panel::voter,
    release::proof,
    screen::{Rig, install},
};
use hearth_client::{document::read, scoped::Assessment};

impl Crew {
    pub(super) fn register(&self, other: &Self, writers: &[u8]) -> Submission {
        self.register_with(other, writers, |s| s)
    }

    pub(super) fn register_with(
        &self,
        other: &Self,
        writers: &[u8],
        customize: impl FnOnce(String) -> String,
    ) -> Submission {
        let me = &self.lab.owner;
        let sample = include_str!("../../../../../../hearth-client/src/managed/tests/owner.toml");
        let (prefix, _) = sample.split_once("[scheduling.assignment]").unwrap();
        let mut manifest = prefix
            .replace("home.example", &me.guild.domain)
            .replace("github:alice", &format!("github:member{}", self.author))
            .replace("Owner rehearsal", "Cross guild trial")
            .replace(
                &format!("hearth/mlx-lm@sha256:{}", hash(12)),
                &crate::MlxRuntime::reference(),
            );
        let mode = if writers.len() == 1 {
            "named"
        } else {
            "automatic"
        };
        writeln!(manifest, "[scheduling.assignment]\nmode='{mode}'").unwrap();
        for &n in writers {
            let w = voter(&other.lab, n);
            writeln!(manifest,"[[scheduling.assignment.writers]]\nguild={{domain='{}',key='{}'}}\nmember='{}'\nkey='{}'",
                w.guild.domain,w.guild.key,w.member,w.key).unwrap();
        }
        let manifest = customize(manifest);
        std::fs::write(self.path("job.toml"), &manifest).unwrap();
        let invoke = |args: &[&str]| {
            let data = self.request("hearth", args);
            assert_eq!(data["ok"], true);
            assert_eq!(data["applied"], false);
            assert_eq!(data["submitted"], false);
            data
        };
        let plan = invoke(&[
            "scope",
            "plan",
            "job.toml",
            "--requester",
            &me.member,
            "--member-key",
            &me.key,
            "--broker-key",
            &me.guild.key,
            "--json",
        ]);
        assert_eq!(plan["state"], "unsigned");
        let tag = plan["reference"].as_str().unwrap();
        let identity = format!("{}.key", self.author);
        let sign = invoke(&[
            "scope",
            "sign",
            "job.toml",
            "--broker-key",
            &me.guild.key,
            "--confirm",
            tag,
            "--out",
            "approval",
            "--identity",
            &identity,
            "--json",
        ]);
        assert_eq!(sign["state"], "signed");
        let intent = invoke(&[
            "scope",
            "prepare-stage",
            "job.toml",
            "--approval",
            "approval",
            "--broker-key",
            &me.guild.key,
            "--confirm",
            tag,
            "--out",
            "stage",
            "--identity",
            &identity,
            "--json",
        ]);
        assert_eq!(intent["state"], "stage_prepared");
        let file = Submission {
            manifest,
            approval: read(&self.path("approval")).unwrap(),
            stage: read(&self.path("stage")).unwrap(),
        };
        let h = &self.lab.broker;
        assert!(h.stage_scoped(&other.lab.owner, &file).is_err());
        assert!(h.stage_scoped(me, &file).unwrap());
        assert!(!h.stage_scoped(me, &file).unwrap());
        file
    }
}

#[test]
#[ignore = "requires matching CLI and daemon binaries"]
fn signed_cross_guild_two_members_can_connect_but_cannot_commission_generation() {
    let left = Crew::new(false);
    let right = Crew::new(true);
    let doc = left.partner(&right);
    let (a, b) = (&left.lab, &right.lab);
    let (h, p) = (&a.broker, &b.broker);
    let file = left.register(&right, &[right.author]);
    let host = install(b, &b.owner, right.author, right.device);
    let r = Rig::new(a, b, Some(&doc), &file, &host, right.author, right.device);
    let local = || r.local();
    let x = r.offer(&local);
    let bid = p.reserve_scoped(h, &x).unwrap();
    let selection = p.choose_scoped(h, &x, &bid).unwrap().unwrap();
    let caps = terms(a, b, &selection, 4, 10.0);
    assert_eq!(
        p.assess_scoped(h, &x, &selection, &caps).unwrap(),
        Assessment::AuditorsUnavailable
    );
    assert!(
        p.prepare_scoped_budget(h, &x, &selection, &caps)
            .unwrap()
            .is_none()
    );
    let returned = p
        .release_scoped(h, &r.job, &r.route, &bid, &proof(&r, &bid, right.device))
        .unwrap();
    assert!(h.acknowledge_scoped_return(&r.job, &returned).unwrap());
    for db in [h, p] {
        db.transact(|d|{
            let (budget,delivery,runs):(u32,u32,u32)=d.query_row(
                "SELECT (SELECT COUNT(*) FROM scoped_preparations),(SELECT COUNT(*) FROM scoped_journal),
                (SELECT COUNT(*) FROM leases)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
            assert_eq!((budget,delivery,runs),(0,0,0));
            Ok(())
        }).unwrap();
    }
}
