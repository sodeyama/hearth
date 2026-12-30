use super::*;

fn inventory() -> Inventory {
    Inventory {
        version: 1,
        owner: owner(),
        observed_at_ms: START,
        devices: (0..2).map(|i| offer(i).device).collect(),
        salt: token(9),
    }
}
fn template() -> String {
    manifest::RAW.replace(
        &scope(&owner(), &[offer(0).device], &token(9)).unwrap(),
        "@owner_devices@",
    )
}

#[test]
fn a_preview_commits_the_exact_same_bytes_as_a_subsequent_owner_signature() {
    let all = inventory();
    let raw = template();
    let one = all.preview(&raw, &[token(4)]).unwrap();
    let real = manifest::approved();
    assert_eq!(one.job, real.id());
    assert_eq!(one.manifest_sha256, real.digest());
    assert_eq!(one.quote.shards, real.shards());
    assert_eq!(one.quote.writing_ncu, 5.);
    assert_eq!(one.quote.audit_ncu, 10.);
    assert_eq!(one.quote.estimated_ncu, 15.);
    assert_eq!(one.selected, [offer(0).device]);
    assert_eq!(one.owner, owner());
    assert_eq!(one.license, "Apache-2.0");
    assert_eq!(one.artifact.publication_deadline_hours, 48);
    let both = all.preview(&raw, &[token(5), token(4)]).unwrap();
    assert_eq!(both.selected, all.devices);
    assert_ne!(both.job, one.job);
    assert_ne!(both.device_scope, one.device_scope);
    let mut fresh = all.clone();
    fresh.devices[0].target.generation += 1;
    assert_ne!(fresh.preview(&raw, &[token(4)]).unwrap().job, real.id());
    assert_ne!(
        all.preview(&format!("{raw}\n"), &[token(4)]).unwrap().job,
        one.job
    );
    assert!(manifest::authorizes(&raw).is_none());
}

#[test]
fn no_empty_implicit_or_duplicate_targets_and_no_edited_approved_bytes() {
    let all = inventory();
    let raw = template();
    for ids in [
        vec![],
        vec![token(4), token(4)],
        vec![token(88)],
        vec!["*".into()],
    ] {
        assert!(all.preview(&raw, &ids).is_none());
    }
    for changed in [
        manifest::RAW.to_owned(),
        format!("{}\n# \"@owner_devices@\"", manifest::RAW),
        format!("{raw}\n# \"@owner_devices@\""),
        raw.replace("github:alice", "github:bob"),
        raw.replace("likelihood", "rerun"),
        raw.replace("1.25", "1e308"),
        raw.replace("mode =", "peers = false\nmode ="),
    ] {
        assert!(all.preview(&changed, &[token(4)]).is_none());
    }
    let mut bad = all.clone();
    bad.devices.swap(0, 1);
    assert!(!bad.valid());
    let mut bad = all.clone();
    bad.devices[0].execution = all.devices[1].execution.clone();
    assert!(bad.preview(&raw, &[token(4)]).is_none());
    let mut wide = all;
    wide.devices = (0..33).map(|i| offer(i).device).collect();
    assert!(wide.valid());
    let many: Vec<_> = (4..37).map(token).collect();
    assert!(wide.preview(&raw, &many[..32]).is_some());
    assert!(wide.preview(&raw, &many).is_none());
}

#[test]
fn single_and_split_gpu_templates_cover_the_same_forty_eight_answers() {
    let inventory = inventory();
    let split = include_str!("gpu.toml");
    let single = split.replace("shard_size = 3", "shard_size = 12");
    let mut jobs = Vec::new();
    for (raw, devices, shards) in [
        (single.as_str(), vec![token(4)], 1),
        (split, vec![token(4), token(5)], 4),
    ] {
        let p = inventory.preview(raw, &devices).unwrap();
        let exact = raw.replace("@owner_devices@", &p.device_scope);
        let job = manifest::authorizes(&exact).unwrap();
        assert_eq!(p.job, job.id());
        assert_eq!(p.manifest_sha256, job.digest());
        assert_eq!(job.shards(), shards);
        assert_eq!(p.quote.shards, shards);
        assert_eq!(p.rollouts_per_prompt, 4);
        assert_eq!(p.workload.dataset_items, 12);
        assert_eq!(p.workload.runtimes.len(), 2);
        assert!(job.writer_scope(&p.selected, &inventory.salt));
        let inputs: Vec<_> = (0..shards).flat_map(|i| job.items(i).unwrap()).collect();
        assert_eq!(inputs, (0..12).collect::<Vec<_>>());
        assert_eq!(inputs.len() * p.rollouts_per_prompt as usize, 48);
        assert!(job.items(shards).is_none());
        assert!(inventory.preview(raw, &[token(6)]).is_none());
        jobs.push(p);
    }
    assert_eq!(jobs[0].workload, jobs[1].workload);
    assert_ne!(jobs[0].job, jobs[1].job);
}
