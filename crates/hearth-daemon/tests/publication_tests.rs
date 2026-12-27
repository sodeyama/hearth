//! Publications that are not what the requester says.
//!
//! Every test starts from a publication that passes and changes one thing, so
//! that a refusal has the cause it claims to have. The tests that need the
//! network run with `cargo test --test publication_tests -- --ignored`.

mod hub;

use axum::http::StatusCode;
use hearth_client::api::VerifiedOutput;
use hearth_client::auth::sha256_hex;
use hearth_core::{Finding, PublishTarget};
use hearth_daemon::{Publication, PublicationChecker};
use hub::Hub;
use serde_json::{Value, json};

const COMMIT: &str = "960448f73503112d4226baeb8eb41d3fb5ae2506";
const OTHER: &str = "7ae4bf64bf64bf64bf64bf64bf64bf64bf64bf64";
const ARTIFACT: &[u8] = b"{\"item\":0}\n{\"item\":1}\n";

/// Where a host answers the questions of a check.
struct Site {
    hub: Hub,
    checker: PublicationChecker,
    publication: Publication,
    /// Whether it is public, and on Hugging Face also under which license.
    about: String,
    /// What is on the default branch.
    branch: String,
    file: String,
}

impl Site {
    async fn new(target: &str, about: String, branch: String, file: String) -> Self {
        let hub = Hub::default();
        let url = hub.start().await;
        hub.put(&file, ARTIFACT);
        Self {
            checker: PublicationChecker::with_hosts(&url, &url, &format!("{url}/github")).unwrap(),
            hub,
            publication: Publication {
                target: PublishTarget::parse(target).unwrap(),
                license: "Apache-2.0".to_string(),
                revision: COMMIT.to_string(),
                path: "data/artifact.jsonl".to_string(),
                sha256: sha256_hex(ARTIFACT),
                size: ARTIFACT.len() as u64,
            },
            about,
            branch,
            file,
        }
    }

    async fn hugging_face(target: &str, api: &str, files: &str) -> Self {
        let site = Self::new(
            target,
            format!("{api}/revision/{COMMIT}"),
            format!("{api}/commits/main"),
            format!("{files}/resolve/{COMMIT}/data/artifact.jsonl"),
        )
        .await;
        site.describe(|_| {});
        site.put(&site.branch, &json!([{ "id": OTHER }, { "id": COMMIT }]));
        site
    }

    async fn dataset() -> Self {
        let api = "/api/datasets/alice/results";
        Self::hugging_face(
            "hf://datasets/alice/results",
            api,
            "/datasets/alice/results",
        )
        .await
    }

    async fn github() -> Self {
        let api = "/github/repos/alice/results";
        let site = Self::new(
            "github://alice/results",
            format!("{api}/license"),
            format!("{api}/compare/{COMMIT}...HEAD"),
            format!("/alice/results/raw/{COMMIT}/data/artifact.jsonl"),
        )
        .await;
        site.put(
            &site.about,
            &json!({ "license": { "spdx_id": "Apache-2.0" } }),
        );
        site.put(&site.branch, &json!({ "ahead_by": 1, "behind_by": 0 }));
        site
    }

    fn put(&self, path: &str, body: &Value) {
        self.hub.put(path, body.to_string().as_bytes());
    }

    /// Describe an open Hugging Face repository, after `change`.
    fn describe(&self, change: impl FnOnce(&mut Value)) {
        let mut about = json!({
            "private": false,
            "gated": false,
            "disabled": false,
            "cardData": { "license": "apache-2.0" },
        });
        change(&mut about);
        self.put(&self.about, &about);
    }

    async fn check(&self) -> Finding {
        self.checker.check(&self.publication).await
    }

    async fn expect_confirmed(&self) {
        assert_eq!(self.check().await, Finding::Confirmed);
    }

    async fn expect_refuted(&self, reason: &str) {
        match self.check().await {
            Finding::Refuted(problem) => assert!(problem.contains(reason), "{problem}"),
            other => panic!("expected '{reason}', got {other:?}"),
        }
    }

    async fn expect_undecided(&self, reason: &str) {
        match self.check().await {
            Finding::Undecided(problem) => assert!(problem.contains(reason), "{problem}"),
            other => panic!("expected '{reason}', got {other:?}"),
        }
    }
}

#[tokio::test]
async fn an_artifact_that_is_public_as_promised_is_confirmed() {
    Site::dataset().await.expect_confirmed().await;
    Site::github().await.expect_confirmed().await;
    let model = Site::hugging_face(
        "hf://alice/results",
        "/api/models/alice/results",
        "/alice/results",
    );
    model.await.expect_confirmed().await;
}

#[tokio::test]
async fn a_repository_that_is_not_open_to_everyone_is_refuted() {
    let site = Site::dataset().await;
    for (field, value) in [
        ("private", json!(true)),
        ("disabled", json!(true)),
        ("gated", json!("auto")),
        ("gated", json!("manual")),
    ] {
        site.describe(|about| about[field] = value);
        site.expect_refuted("not open to everyone").await;
    }
    site.describe(|_| {});
    site.expect_confirmed().await;

    // What the hosts really answer for a private or missing repository.
    site.hub.answer(&site.about, StatusCode::UNAUTHORIZED, b"");
    site.expect_refuted("is not public (401").await;
    let site = Site::github().await;
    site.hub.answer(&site.branch, StatusCode::NOT_FOUND, b"");
    site.expect_refuted("is not public (404").await;
}

#[tokio::test]
async fn a_pull_request_that_nobody_merged_is_refuted() {
    // The file, the license, and the repository are all fine and readable.
    let site = Site::dataset().await;
    site.put(&site.branch, &json!([{ "id": OTHER }]));
    site.expect_refuted("not on the main branch").await;

    let site = Site::github().await;
    site.put(&site.branch, &json!({ "ahead_by": 3, "behind_by": 1 }));
    site.expect_refuted("not on the default branch").await;
}

#[tokio::test]
async fn the_license_has_to_be_the_promised_one() {
    let site = Site::dataset().await;
    // The hub writes a single license in either way.
    site.describe(|about| about["cardData"]["license"] = json!(["apache-2.0"]));
    site.expect_confirmed().await;
    for (license, reason) in [
        (json!("cc-by-nc-4.0"), "has the license cc-by-nc-4.0"),
        (json!("mit"), "has the license mit"),
        (json!("other"), "has the license other"),
        (json!(["apache-2.0", "cc-by-nc-4.0"]), "several licenses"),
        (json!([]), "several licenses or none"),
        (json!(null), "names no license"),
    ] {
        site.describe(|about| about["cardData"]["license"] = license);
        site.expect_refuted(reason).await;
    }
    site.describe(|about| about["cardData"] = json!(null));
    site.expect_refuted("names no license").await;

    let site = Site::github().await;
    site.put(&site.about, &json!({ "license": { "spdx_id": "GPL-3.0" } }));
    site.expect_refuted("has the license GPL-3.0").await;
    site.hub.answer(&site.about, StatusCode::NOT_FOUND, b"");
    site.expect_refuted("is not public").await;
    // There is a license, but GitHub cannot tell which.
    for unknown in [json!({ "spdx_id": "NOASSERTION" }), json!(null)] {
        site.put(&site.about, &json!({ "license": unknown }));
        site.expect_undecided("does not recognize").await;
    }
}

#[tokio::test]
async fn even_a_file_with_the_promised_digest_must_match_each_shard() {
    for mut site in [Site::dataset().await, Site::github().await] {
        let first = vec![b'a'; 128 * 1024 + 1];
        let file = [first.as_slice(), ARTIFACT].concat();
        site.hub.put(&site.file, &file);
        site.publication.sha256 = sha256_hex(&file);
        site.publication.size = file.len() as u64;
        let part = |shard_index, bytes: &[u8]| VerifiedOutput {
            shard_index,
            sha256: sha256_hex(bytes),
            size: bytes.len() as u64,
        };
        let parts = vec![part(1, &first), part(3, ARTIFACT)];
        let check = |parts| site.checker.check_parts(&site.publication, parts);
        assert_eq!(check(&parts).await, Ok(Finding::Confirmed));
        assert!(check(&parts[..1]).await.is_err());
        let mut wrong = parts.clone();
        wrong[1].sha256 = sha256_hex(b"else");
        assert!(check(&wrong).await.unwrap_err().contains("shard 3"));
        let mut moved = parts.clone();
        moved[0].size -= 1;
        moved[1].size += 1;
        assert!(check(&moved).await.unwrap_err().contains("shard 1"));
        site.hub.put(&site.file, &first);
        assert!(check(&parts).await.unwrap_err().contains("ends before"));
        site.hub.answer(&site.file, StatusCode::NOT_FOUND, b"");
        assert!(matches!(check(&parts).await, Ok(Finding::Refuted(_))));
        site.hub
            .answer(&site.file, StatusCode::TOO_MANY_REQUESTS, b"");
        assert!(matches!(check(&parts).await, Ok(Finding::Undecided(_))));
    }
}

#[tokio::test]
async fn the_file_has_to_be_the_artifact() {
    for site in [Site::dataset().await, Site::github().await] {
        let mut changed = ARTIFACT.to_vec();
        changed[8] = b'7';
        site.hub.put(&site.file, &changed);
        site.expect_refuted("not that of the artifact").await;
        site.hub.put(&site.file, &ARTIFACT[1..]);
        site.expect_refuted("not that of the artifact").await;
        site.hub.put(&site.file, &[ARTIFACT, b"\n"].concat());
        site.expect_refuted("larger than the artifact").await;
        site.hub.answer(&site.file, StatusCode::NOT_FOUND, b"");
        site.expect_refuted("is not public (404").await;
        site.hub.put(&site.file, ARTIFACT);
        site.expect_confirmed().await;
    }
}

#[tokio::test]
async fn a_host_that_does_not_answer_refutes_nothing() {
    for question in 0..3 {
        for site in [Site::dataset().await, Site::github().await] {
            let path = [&site.about, &site.branch, &site.file][question];
            // GitHub limits requests with 403 or 429.
            for status in [403, 429, 500, 503] {
                let status = StatusCode::from_u16(status).unwrap();
                site.hub.answer(path, status, ARTIFACT);
                site.expect_undecided(status.as_str()).await;
            }
            if path != &site.file {
                site.hub.put(path, b"<html>We'll be right back</html>");
                site.expect_undecided("unexpected answer").await;
            }
        }
    }
    let mut site = Site::dataset().await;
    site.checker = PublicationChecker::with_hosts("http://127.0.0.1:1", "", "").unwrap();
    site.expect_undecided("no answer").await;
}

#[tokio::test]
async fn an_old_commit_is_not_mistaken_for_a_pull_request() {
    let site = Site::dataset().await;
    site.put(&site.branch, &json!([{ "id": OTHER }]));
    site.hub.link_next_page(&site.branch);
    site.expect_undecided("not among the last 1000 commits")
        .await;
}

#[tokio::test]
async fn a_zenodo_record_waits_for_an_operator() {
    let mut site = Site::dataset().await;
    site.publication.target = PublishTarget::parse("zenodo://1234567").unwrap();
    site.expect_undecided("operator").await;
    assert_eq!(site.hub.requested(""), 0);
}

/// The rules above against the real hosts and files that others published.
#[tokio::test]
#[ignore = "needs the network"]
async fn the_real_hosts_answer_as_expected() {
    let checker = PublicationChecker::new().unwrap();
    let on_hub = Publication {
        target: PublishTarget::parse("hf://datasets/reasoning-machines/gsm-hard").unwrap(),
        license: "MIT".to_string(),
        revision: COMMIT.to_string(),
        path: "gsmhardv2.jsonl".to_string(),
        sha256: "2032b0188a49ac0ec38cbe1e695e7d62d6dddc44bbb64f920728aca710e9ddef".to_string(),
        size: 1_138_151,
    };
    // Stored in LFS, so the plain address of the file only returns a pointer.
    let on_github = Publication {
        target: PublishTarget::parse("github://openai/prm800k").unwrap(),
        revision: "7ecc794703b2877f63226f2477a49b34f9b25163".to_string(),
        path: "prm800k/data/phase1_test.jsonl".to_string(),
        sha256: "f4b3bc5b095e45c816453dc4d748b755c680d61d55f9895d929a335b487c727d".to_string(),
        size: 829_105,
        ..on_hub.clone()
    };
    for publication in [&on_hub, &on_github] {
        assert_eq!(checker.check(publication).await, Finding::Confirmed);
    }

    let target = |uri: &str| PublishTarget::parse(uri).unwrap();
    for (publication, reason) in [
        (
            Publication {
                license: "Apache-2.0".to_string(),
                ..on_hub.clone()
            },
            "has the license mit",
        ),
        (
            Publication {
                target: target("hf://datasets/reasoning-machines/no-such-dataset"),
                ..on_hub.clone()
            },
            "is not public (401",
        ),
        (
            Publication {
                target: target("hf://meta-llama/Llama-3.1-8B-Instruct"),
                revision: "0e9e39f249a16976918f6564b8830bc894c89659".to_string(),
                ..on_hub.clone()
            },
            "not open to everyone",
        ),
        // Both commits belong to pull requests that were never merged.
        (
            Publication {
                target: target("hf://datasets/openai/gsm8k"),
                revision: "d14e435e3a378c1bc8ad3ce2038b366968b8cf55".to_string(),
                ..on_hub.clone()
            },
            "not on the main branch",
        ),
        (
            Publication {
                revision: "3a83add38621a43deec58807b399f40032267142".to_string(),
                ..on_github.clone()
            },
            "not on the default branch",
        ),
        (
            Publication {
                target: target("github://openai/no-such-repository"),
                ..on_github.clone()
            },
            "is not public (404",
        ),
    ] {
        match checker.check(&publication).await {
            Finding::Refuted(problem) => assert!(problem.contains(reason), "{problem}"),
            other => panic!("expected '{reason}', got {other:?}"),
        }
    }
}
