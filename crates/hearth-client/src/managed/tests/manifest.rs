use super::*;
use crate::auth::manifest_payload;

pub(super) const RAW: &str = include_str!("owner.toml");
const SIGNATURE: &str = "ed25519:0b21a414f9eca3bb4fd891e03c6ae69cc91b3154e767f51d56c23f8d1ed1613c060b7a2182702a543421dc230585e3daeaf618b46e99afa8d15b7fbc82311b0c";

pub(super) fn approved() -> ApprovedJob {
    ApprovedJob::verify(RAW, SIGNATURE, &owner()).unwrap()
}

pub(super) fn authorizes(raw: &str) -> Option<ApprovedJob> {
    let signature = key(2).sign(&manifest_payload("home.example", raw));
    ApprovedJob::verify(raw, &signature, &owner())
}

pub(super) fn writer(job: &ApprovedJob) -> Task {
    Task {
        job: job.id().into(),
        manifest: job.digest().into(),
        model: job.model().into(),
        pricing: 1,
        ..task::writer()
    }
}

#[test]
fn requester_approves_the_entire_original_document() {
    let j = approved();
    assert_eq!(j.id(), "93f6568782c7254bd2c74cc939b1ac6e");
    assert_eq!(
        j.digest(),
        "a18bfb7bddb56f4084b8a4c0dbeadcf6d372f8740e0e73827c6b42211c2bc2b9"
    );
    assert_eq!(
        j.model(),
        "a2b4bc035721b5b4b0a3c1afde867450065fbd8357a5950ad093e87146d59ef8"
    );
    assert!(hearth_core::parse_manifest_toml(RAW).is_err());
    assert!(j.writer_scope(&[offer(0).device], &token(9)));
    assert!(!j.writer_scope(&[offer(0).device, offer(1).device], &token(9)));
    assert!(!j.writer_scope(&[offer(0).device], &token(8)));
    assert!(ApprovedJob::verify(&format!("{RAW}\n"), SIGNATURE, &owner()).is_none());
    let other = Account {
        key: key(11).public_key(),
        ..owner()
    };
    assert!(ApprovedJob::verify(RAW, SIGNATURE, &other).is_none());
    assert_ne!(j.id(), authorizes(&format!("{RAW}\n")).unwrap().id());
}

#[test]
fn explicit_own_jobs_cannot_use_old_defaults_or_widen_the_audience() {
    for (a, b) in [
        ("v1alpha2", "v1alpha1"),
        ("named", "automatic"),
        ("device_scope", "other"),
        ("mode =", "peers = false\nmode ="),
        ("[scheduling]", "[scheduling]\npeers = false"),
        ("[scheduling]", "[scheduling]\npeers = true"),
        ("score_guilds = []", "score_guilds = [{}]"),
        ("github:alice@", "github:bob@"),
        ("github:alice", "github:bob"),
        ("likelihood", "rerun"),
        ("1.0", "0.5"),
        ("Apache-2.0", "private"),
        ("min_vram_gb = 2", "min_vram_gb = 0"),
        ("eval.jsonl", "../eval.jsonl"),
        ("[workload]", "[workload]\nparams = { command = \"other\" }"),
        ("hf://alice/model", "file:///alice/model"),
    ] {
        let raw = RAW.replace(a, b);
        assert_ne!(raw, RAW);
        assert!(authorizes(&raw).is_none(), "{a}");
    }
    let (prefix, writer) = RAW.split_once("[[scheduling.assignment.writers]]").unwrap();
    assert!(authorizes(prefix).is_none());
    assert!(authorizes(&format!("{RAW}[[scheduling.assignment.writers]]{writer}")).is_none());
    let other = writer
        .replace("github:alice", "github:bob")
        .replace(&owner().key, &key(77).public_key());
    assert!(authorizes(&format!("{RAW}[[scheduling.assignment.writers]]{other}")).is_none());
    assert!(authorizes(&format!("{prefix}writers = []\n")).is_none());
}

#[test]
fn price_model_and_positions_must_belong_to_the_approved_shard() {
    let j = approved();
    let t = writer(&j);
    assert_eq!(j.shards(), 4);
    assert!(j.covers(&t));
    let score = Task {
        role: Role::Score,
        sample: vec![0, 3],
        writer_output: hash(61),
        ..t.clone()
    };
    assert!(j.covers(&score));
    for changed in [
        Task {
            pricing: 3,
            ..t.clone()
        },
        Task {
            quote: 0.5,
            ..t.clone()
        },
        Task {
            model: hash(17),
            ..t.clone()
        },
        Task {
            dataset: hash(31),
            ..t.clone()
        },
        Task {
            shard: 1,
            ..t.clone()
        },
        Task {
            end: 3,
            ..t.clone()
        },
        Task {
            start: 1,
            ..t.clone()
        },
        Task {
            sample: vec![3, 0],
            ..score.clone()
        },
        Task {
            sample: vec![0, 4],
            ..score.clone()
        },
        Task {
            sample: vec![0],
            ..score
        },
    ] {
        assert!(!j.covers(&changed));
    }
    assert_eq!(j.items(3), Some(12..16));
    assert_eq!(j.items(4), None);
    assert_eq!(j.items(u32::MAX), None);
    assert_eq!(
        authorizes(&RAW.replace("items = 16", "items = 15"))
            .unwrap()
            .items(3),
        Some(12..15)
    );
}
