use std::path::Path;

use chrono::Utc;
use hearth_client::auth::sha256_hex;
use hearth_core::{Identity, JobManifest};

use super::state::Data;
use crate::draft::{self, Draft};
use crate::remote::Connection;

pub struct Review {
    pub request: Draft,
    pub job_id: String,
    pub checking: bool,
    lines: Vec<String>,
}

pub fn scan(data: &mut Data, dir: &Path, connection: &Connection, who: &Identity) {
    if !draft::private(dir, &connection.identity) {
        return;
    }
    let Ok(entries) = dir.read_dir() else { return };
    let now = Utc::now().timestamp();
    let mut reviews = Vec::new();
    for entry in entries.take(256).flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let Ok(request) = Draft::open(&path, &connection.broker, who) else {
            continue;
        };

        let job_id = request.id(who);
        let marker = path.with_extension("decision");
        let checking = match marker.try_exists() {
            Ok(false) => false,
            _ => {
                let content = draft::limited(&marker, 64);
                if content.as_deref() == Ok("rejected") {
                    continue;
                }
                if content.as_deref() == Ok(job_id.as_str()) && data.job(&job_id).is_some() {
                    data.delivered.push((request.draft_id, job_id));
                    continue;
                }
                true
            }
        };
        if data.job(&job_id).is_some() || (!checking && request.expires_at <= now) {
            continue;
        }
        let lines = if checking {
            vec![
                "Submission uncertain. Checking the same job ID on refresh.".into(),
                "Do not resubmit. Ask the operator if it remains missing.".into(),
            ]
        } else {
            let Ok(terms) = request.terms(who) else {
                continue;
            };
            describe(&terms, &request, who, &job_id)
        };
        reviews.push(Review {
            request,
            job_id,
            lines,
            checking,
        });

        if reviews.len() == 64 {
            break;
        }
    }
    reviews.sort_unstable_by(|a, b| a.request.draft_id.cmp(&b.request.draft_id));
    data.proposals = reviews.iter().map(|r| r.request.draft_id.clone()).collect();
    data.reviews = reviews;
}

impl Data {
    pub fn review(&self, id: &str) -> Option<&Review> {
        self.reviews.iter().find(|r| r.request.draft_id == id)
    }
}

impl Review {
    pub fn lines(&self) -> Vec<String> {
        let mut text = vec![format!("Job ID  {}", self.job_id)];
        for line in &self.lines {
            let mut width = 0;
            let mut segment = String::new();
            for ch in line.chars().filter(|c| super::view::visible(*c)) {
                let size = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
                if width + size > 76 {
                    text.push(std::mem::take(&mut segment));
                    width = 0;
                }
                segment.push(ch);
                width += size;
            }
            text.push(segment);
        }
        text
    }
}

fn describe(m: &JobManifest, d: &Draft, who: &Identity, job_id: &str) -> Vec<String> {
    let s = &m.scheduling;
    let w = &m.workload;
    let a = &m.artifact;
    let expiry = chrono::DateTime::from_timestamp(d.expires_at, 0)
        .map(|t| t.format("%F %T UTC").to_string())
        .unwrap_or_default();
    let mut lines = vec![
        format!("Requester    {}", who.canonical_id()),
        format!(
            "Audience     {} only. Any eligible writer in this Guild.",
            m.metadata.guild
        ),
        format!("Signing key  {}", who.public_key),
        format!("Name         {:?}", m.metadata.name),
        format!(
            "Input        {} items, {} shards of up to {}",
            w.dataset_items,
            m.shard_count(),
            s.shard_size
        ),
        format!(
            "Work         {}   minimum VRAM {} GB",
            w.primitive, s.min_vram_gb
        ),
        format!("Model        {}", w.model_uri),
        format!("Revision     {}", w.model_revision),
        format!("Dataset      {}", w.dataset_uri),
        format!("SHA256       {}", w.dataset_sha256),
    ];
    for runtime in &w.runtimes {
        lines.push(format!("Runtime      {runtime}"));
    }
    let params = hearth_core::GenerationParams::from_workload(w)
        .map(|p| {
            format!(
                "field {:?}, {} per input, max {} tokens, temperature {}, seed {}",
                p.prompt_field, p.rollouts_per_prompt, p.max_tokens, p.temperature, p.seed
            )
        })
        .expect("validated generation parameters");
    let verifier = serde_json::to_string(&w.verifier).unwrap_or_default();
    lines.extend([
        format!("Parameters   {params}"),
        format!("Verifier     {verifier}"),
        format!(
            "Audit        {:?}, rate {}%",
            s.audit,
            s.spot_check_rate * 100.0
        ),
        format!("Price        {} NCU per shard", s.ncu_per_shard),
        format!(
            "Estimate     {} NCU. Extra checks can increase the cost.",
            m.estimated_ncu()
        ),
        "Escrow       Unknown until accepted. No spending cap.".into(),
        format!("Publish to   {}", a.publish_target),
        format!("License      {}", m.metadata.license),
        format!(
            "Deadline     {} hours after closure",
            a.publication_deadline_hours
        ),
        format!("Draft until  {expiry}"),
        format!("Manifest  {}", sha256_hex(d.manifest.as_bytes())),
        format!("Job ID    {job_id}"),
    ]);
    lines
}
