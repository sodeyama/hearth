//! Downloads from a hub that lies, truncates, and ships code.

mod hub;

use std::path::Path;

use hearth_client::auth::sha256_hex;
use hearth_core::{WorkloadSpec, parse_manifest_toml};
use hearth_daemon::InputStore;
use hub::Hub;
use serde_json::{Value, json};
use tempfile::TempDir;

const COMMIT: &str = "a5339a4131f135d0fdc6a5c8b5bbed2753bbe0f3";
const MODEL: &str = "hf://lab/tiny";
const PLENTY: u64 = 1 << 20;

/// A store that downloads from this machine.
async fn start(hub: &Hub, dir: &Path) -> InputStore {
    InputStore::with_hub(dir.to_path_buf(), &hub.start().await).unwrap()
}

/// Publish a model whose listing describes `files` truthfully.
fn put_model(hub: &Hub, files: &[(&str, &[u8])]) {
    let listing = files.iter().map(|(name, body)| entry(name, body));
    put_listing(hub, &listing.collect());
    for (name, body) in files {
        hub.put(&format!("/lab/tiny/resolve/{COMMIT}/{name}"), body);
    }
}

fn put_listing(hub: &Hub, listing: &Value) {
    let path = format!("/api/models/lab/tiny/tree/{COMMIT}");
    hub.put(&path, listing.to_string().as_bytes());
}

fn entry(name: &str, body: &[u8]) -> Value {
    let mut entry = json!({ "type": "file", "path": name, "size": body.len() });
    if name.ends_with(".safetensors") {
        entry["lfs"] = json!({ "oid": sha256_hex(body), "size": body.len() });
    }
    entry
}

fn setup() -> (TempDir, Hub) {
    (tempfile::tempdir().unwrap(), Hub::default())
}

#[tokio::test]
async fn code_and_pickles_are_never_downloaded() {
    let (dir, hub) = setup();
    let files: [(&str, &[u8]); 9] = [
        ("config.json", b"{}"),
        ("model.safetensors", b"weights"),
        ("model.safetensors.index.json", b"{}"),
        ("consolidated.safetensors", b"the same weights again"),
        ("modeling_evil.py", b"import os"),
        ("pytorch_model.bin", b"pickle"),
        (".hidden.json", b"{}"),
        ("../../escape.json", b"{}"),
        ("sub/nested.json", b"{}"),
    ];
    put_model(&hub, &files);
    let store = start(&hub, dir.path()).await;
    let model = store.model(MODEL, COMMIT, PLENTY).await.unwrap();

    let mut names: Vec<_> = std::fs::read_dir(&model)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["config.json", "model.safetensors"]);
    assert_eq!(hub.requests.lock().unwrap().len(), 3);

    // The second job with this model needs no network.
    store.model(MODEL, COMMIT, PLENTY).await.unwrap();
    assert_eq!(hub.requests.lock().unwrap().len(), 3);
}

/// Which set a runtime takes depends on the runtime. Whoever wrote a text with one
/// would be judged by the other.
#[tokio::test]
async fn a_model_has_one_set_of_weights() {
    let (dir, hub) = setup();
    let store = start(&hub, dir.path()).await;
    let first = "model-00001-of-00002.safetensors";
    let second = "model-00002-of-00002.safetensors";
    for names in [
        vec!["model.safetensors", first, second],
        vec!["model.safetensors", "model-v2.safetensors"],
        vec![first],
        vec![first, second, "model-00001-of-00001.safetensors"],
    ] {
        let files: Vec<_> = names.iter().map(|name| (*name, name.as_bytes())).collect();
        put_model(&hub, &files);
        let err = store.model(MODEL, COMMIT, PLENTY).await.unwrap_err();
        assert!(
            err.to_string().contains("exactly one set"),
            "{names:?}: {err}"
        );
    }

    let index = "model.safetensors.index.json";
    put_model(&hub, &[(second, b"2"), (index, b"{}"), (first, b"1")]);
    let model = store.model(MODEL, COMMIT, PLENTY).await.unwrap();
    for name in [first, second, index] {
        assert!(model.join(name).is_file(), "{name}");
    }
}

#[tokio::test]
async fn a_download_must_match_and_resumes_after_a_failure() {
    let (dir, hub) = setup();
    put_model(
        &hub,
        &[("config.json", b"{}"), ("model.safetensors", b"weights")],
    );
    let weights = format!("/lab/tiny/resolve/{COMMIT}/model.safetensors");
    let store = start(&hub, dir.path()).await;

    for (body, reason) in [
        (b"WEIGHTS".as_slice(), "digest"),
        (b"weights and more", "larger than"),
        (b"weig", "digest"),
    ] {
        hub.put(&weights, body);
        let err = store.model(MODEL, COMMIT, PLENTY).await.unwrap_err();
        assert!(err.to_string().contains(reason), "{err}");
    }
    let partial = dir.path().join("models/lab--tiny");
    let partial = partial.join(format!("{COMMIT}.partial"));
    assert_eq!(std::fs::read_dir(partial).unwrap().count(), 1);
    hub.put(&weights, b"weights");
    let model = store.model(MODEL, COMMIT, PLENTY).await.unwrap();
    let stored = std::fs::read(model.join("model.safetensors")).unwrap();
    assert_eq!(stored, b"weights");
    assert_eq!(hub.requested("config.json"), 1);
}

#[tokio::test]
async fn unsuitable_models_are_refused_before_downloading() {
    let (dir, hub) = setup();
    let store = start(&hub, dir.path()).await;

    put_model(&hub, &[("model.safetensors", b"weights")]);
    let err = store.model(MODEL, COMMIT, 6).await.unwrap_err();
    assert!(err.to_string().contains("more than the 6"), "{err}");
    put_model(
        &hub,
        &[("config.json", b"{}"), ("pytorch_model.bin", b"pickle")],
    );
    let err = store.model(MODEL, COMMIT, PLENTY).await.unwrap_err();
    assert!(err.to_string().contains("no model.safetensors"), "{err}");
    put_listing(
        &hub,
        &json!([{ "type": "file", "path": "model.safetensors", "size": 7 }]),
    );
    let err = store.model(MODEL, COMMIT, PLENTY).await.unwrap_err();
    assert!(err.to_string().contains("without a digest"), "{err}");
    assert_eq!(hub.requested("model.safetensors"), 0);

    // A broker could send a lease that no manifest check has seen.
    for (uri, revision) in [
        (MODEL, "main"),
        (MODEL, "../../../../../../../../../../../../../x"),
        ("hf://../x", COMMIT),
        ("hf://lab/../x", COMMIT),
        ("https://example.com/x", COMMIT),
    ] {
        let err = store.model(uri, revision, PLENTY).await.unwrap_err();
        assert!(err.to_string().contains("not a supported"), "{uri}: {err}");
    }
}

fn workload(uri: &str, body: &[u8], items: u32) -> WorkloadSpec {
    let example = include_str!("../../../examples/dry-run.hearth.toml");
    let mut workload = parse_manifest_toml(example).unwrap().workload;
    workload.dataset_uri = uri.to_string();
    workload.dataset_sha256 = sha256_hex(body);
    workload.dataset_items = items;
    workload
}

fn whole(item: &Value) -> Result<Value, String> {
    Ok(item.clone())
}

#[tokio::test]
async fn a_shard_gets_its_items_of_a_verified_dataset() {
    let (dir, hub) = setup();
    let store = start(&hub, dir.path()).await;
    let uri = format!("hf://datasets/lab/questions@{COMMIT}/data/test.jsonl");
    let path = format!("/datasets/lab/questions/resolve/{COMMIT}/data/test.jsonl");
    let body = b"{\"q\":0}\n{\"q\":1}\n{\"q\":2}\n";

    hub.put(&path, b"{\"q\":9}\n");
    let honest = workload(&uri, body, 3);
    let err = store.dataset_items(&honest, 0..1, whole).await.unwrap_err();
    assert!(err.to_string().contains("digest"), "{err}");

    hub.put(&path, body);
    let items = store.dataset_items(&honest, 1..3, whole).await.unwrap();
    assert_eq!(items, [json!({ "q": 1 }), json!({ "q": 2 })]);

    let picky = |item: &Value| match item["q"].as_u64() {
        Some(2) => Err("not that one".to_string()),
        q => Ok(q),
    };
    let err = store.dataset_items(&honest, 0..3, picky).await.unwrap_err();
    assert_eq!(err.to_string(), "dataset item 2: not that one");

    let elsewhere = tempfile::tempdir().unwrap();
    let small = start(&hub, elsewhere.path()).await.max_dataset_bytes(23);
    let err = small.dataset_items(&honest, 0..1, whole).await.unwrap_err();
    assert!(err.to_string().contains("larger than 23"), "{err}");

    let miscounted = workload(&uri, body, 4);
    let err = store
        .dataset_items(&miscounted, 0..1, whole)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("has 3 items"), "{err}");
    for bad in [
        "hf://datasets/lab/questions@main/test.jsonl".to_string(),
        format!("hf://datasets/lab/questions@{COMMIT}/../x"),
        format!("hf://lab/questions@{COMMIT}/test.jsonl"),
    ] {
        let err = store
            .dataset_items(&workload(&bad, body, 3), 0..1, whole)
            .await;
        assert!(err.is_err(), "{bad}");
    }
}
