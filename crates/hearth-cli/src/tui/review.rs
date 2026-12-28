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

pub fn scan(
    data: &mut Data,
    dir: &Path,
    connection: &Connection,
    who: &Identity,
    requested: Option<&str>,
) {
    if !draft::private(dir, &connection.identity) {
        data.incomplete_inbox = dir.try_exists().unwrap_or(true);
        return;
    }
    let Ok(entries) = dir.read_dir() else {
        data.incomplete_inbox = true;
        return;
    };
    let priority = requested
        .filter(|id| hearth_core::names::is_lower_hex(id, 32))
        .map(|id| dir.join(format!("{id}.json")));
    let rest = entries
        .map(|entry| entry.map(|item| item.path()))
        .filter(|path| !matches!(path, Ok(p) if Some(p) == priority.as_ref()));
    let paths = priority.iter().cloned().map(Ok).chain(rest);
    let now = Utc::now().timestamp();
    let mut reviews = Vec::new();
    for (index, path) in paths.enumerate() {
        if index == 256 || reviews.len() == 64 {
            data.incomplete_inbox = true;
            break;
        }
        let Ok(path) = path else {
            data.incomplete_inbox = true;
            continue;
        };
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::tui::state::{Link, Page, View};
    use crate::tui::view;
    use hearth_client::Credentials;
    use hearth_core::SecretKey;

    #[test]
    fn an_explicit_draft_survives_the_list_limit_without_duplicates() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("inbox");
        let input = root.path().join("work.toml");
        let connection = Connection {
            profile: None,
            broker: "http://127.0.0.1:7717".into(),
            identity: root.path().join("key"),
        };
        let credentials = Credentials::new(
            "github:alice",
            "guild.tokyo-oss-lab.example",
            SecretKey::from_seed([9; 32]),
        );
        credentials.create(&connection.identity).unwrap();
        Draft::inbox(&dir, &connection.identity).unwrap();
        let manifest = include_str!("../../../../examples/dry-run.hearth.toml")
            .replace("github:sodeyama", "github:alice");
        std::fs::write(&input, manifest).unwrap();
        let now = Utc::now().timestamp();
        let read = |requested: Option<&str>| {
            let mut data = Data::empty(Link::Online);
            scan(
                &mut data,
                &dir,
                &connection,
                &credentials.identity,
                requested,
            );
            data
        };
        let mut ids = Vec::new();
        for _ in 0..65 {
            let (draft, _) = Draft::prepare(&input, &credentials, &connection.broker, now).unwrap();
            draft.save(&dir).unwrap();
            ids.push(draft.draft_id);
            if ids.len() == 1 {
                let single = read(Some(&ids[0]));
                assert!(!single.incomplete_inbox);
                assert_eq!(single.proposals, ids);
            }
        }

        let partial = read(None);
        assert!(partial.incomplete_inbox);
        assert_eq!(partial.proposals.len(), 64);
        let list = View::at(Page::Review, None, "");
        assert!(
            view::lines(&partial, &list, false)
                .join("\n")
                .contains("Partial inbox")
        );
        let target = ids.iter().find(|id| partial.review(id).is_none()).unwrap();
        assert_eq!(partial.home(None, Some(target)).page, Page::Missing);
        let explicit = read(Some(target));
        assert_eq!(explicit.proposals.len(), 64);
        assert_eq!(
            explicit.home(None, Some(target)).detail.as_ref(),
            Some(target)
        );
        assert_eq!(explicit.home(None, Some("../other")).page, Page::Missing);
    }
}
