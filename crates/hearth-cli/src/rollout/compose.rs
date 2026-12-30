use super::{DATASET, Mode, Request, manifest};
use crate::machine::Failure;
use hearth_core::{
    JobManifest, manifest::validate_manifest, models::LikelihoodEstimate, parse_manifest_toml,
};
use serde_json::{Value, json};

fn estimate(job: &JobManifest, rollouts: u32, roster: bool) -> Result<Value, Failure> {
    let s = &job.scheduling;
    let items = job.workload.dataset_items;
    let rate = s.spot_check_rate;
    let mut quote = if roster {
        let q = LikelihoodEstimate::all_shards(items, s.shard_size, rollouts, s.ncu_per_shard)
            .ok_or(Failure::Input)?;
        json!(q)
    } else {
        let shards = job.shard_count();
        let writing = f64::from(shards) * s.ncu_per_shard;
        let total = job.estimated_ncu();
        json!({"shards":shards,"writing_ncu":writing,"audit_ncu":total-writing,"estimated_ncu":total})
    };
    quote["answers"] = (u64::from(items) * u64::from(rollouts)).into();
    quote["audit_rate"] = rate.into();
    quote["extra_scoring_possible"] = true.into();
    quote["escrow_ncu"] = Value::Null;
    quote["enforced_cap_ncu"] = Value::Null;
    Ok(quote)
}

pub(super) fn build(source: &Request) -> Result<(String, Value), Failure> {
    if source.dataset != DATASET {
        return Err(Failure::Input);
    }
    let mut job = manifest(&source.model)?;
    job.metadata.name.clone_from(&source.name);
    job.metadata.guild.clone_from(&source.guild);
    job.metadata.author.clone_from(&source.author);
    job.metadata.license.clone_from(&source.license);
    job.artifact
        .publish_target
        .clone_from(&source.publish_target);
    job.scheduling.shard_size = source.shard_size;
    let roster = source.mode != Mode::Guild;
    if roster {
        job.scheduling.spot_check_rate = 1.0;
    }
    let params = &mut job.workload.params;
    params.insert(
        "rollouts_per_prompt".into(),
        i64::from(source.rollouts_per_prompt).into(),
    );
    params.insert("max_tokens".into(), i64::from(source.max_tokens).into());
    validate_manifest(&job).map_err(|_| Failure::Input)?;
    if job.scheduling.peers {
        return Err(Failure::InvalidResponse);
    }
    let quote = estimate(&job, source.rollouts_per_prompt, roster)?;
    let raw = if roster {
        let mut doc = toml::Table::try_from(&job).map_err(|_| Failure::InvalidResponse)?;
        doc.insert("api_version".into(), "hearth/v1alpha2".into());
        let schedule = doc
            .get_mut("scheduling")
            .and_then(toml::Value::as_table_mut)
            .ok_or(Failure::InvalidResponse)?;
        schedule.remove("peers");
        let mut assignment = toml::Table::new();
        let mode = match source.mode {
            Mode::Named => "named",
            Mode::Automatic => "automatic",
            Mode::Guild => return Err(Failure::Input),
        };
        assignment.insert("mode".into(), mode.into());
        schedule.insert("assignment".into(), assignment.into());
        toml::to_string(&doc).map_err(|_| Failure::InvalidResponse)?
    } else {
        let text = toml::to_string(&job).map_err(|_| Failure::InvalidResponse)?;
        if parse_manifest_toml(&text).as_ref().ok() != Some(&job) {
            return Err(Failure::InvalidResponse);
        }
        text
    };
    Ok((raw, quote))
}

#[test]
fn quote_counts_every_answer_and_rounds_up_the_last_shard() {
    let mut job = manifest("qwen-0.5b").unwrap();
    job.workload.dataset_items = 1000;
    job.scheduling.shard_size = 100;
    for roster in [false, true] {
        let q = estimate(&job, 4, roster).unwrap();
        assert_eq!(q["shards"], 10);
        assert_eq!(q["answers"], 4000);
    }
    job.workload.dataset_items = 1001;
    assert_eq!(estimate(&job, 4, false).unwrap()["shards"], 11);
}
