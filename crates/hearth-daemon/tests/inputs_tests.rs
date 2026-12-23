//! Downloads from a hub that lies, truncates, and ships code.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use hearth_client::auth::sha256_hex;
use hearth_core::{WorkloadSpec, parse_manifest_toml};
use hearth_daemon::InputStore;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;

const COMMIT: &str = "a5339a4131f135d0fdc6a5c8b5bbed2753bbe0f3";
const MODEL: &str = "hf://lab/tiny";
const PLENTY: u64 = 1 << 20;

/// Serves fixed bodies by path and remembers what was asked for.
#[derive(Clone, Default)]
struct Hub {
    bodies: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    requests: Arc<Mutex<Vec<String>>>,
}

async fn respond(State(hub): State<Hub>, request: Request) -> Response {
    let path = request.uri().path().to_string();
    hub.requests.lock().unwrap().push(path.clone());
    match hub.bodies.lock().unwrap().get(&path) {
        Some(body) => body.clone().into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

impl Hub {
    async fn start(&self, dir: &Path) -> InputStore {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().fallback(respond).with_state(self.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        InputStore::with_hub(dir.to_path_buf(), &url).unwrap()
    }

    fn put(&self, path: &str, body: &[u8]) {
        let mut bodies = self.bodies.lock().unwrap();
        bodies.insert(path.to_string(), body.to_vec());
    }

    /// Publish a model whose listing describes `files` truthfully.
    fn put_model(&self, files: &[(&str, &[u8])]) {
        let listing = files.iter().map(|(name, body)| entry(name, body));
        self.put_listing(&listing.collect());
        for (name, body) in files {
            self.put(&format!("/lab/tiny/resolve/{COMMIT}/{name}"), body);
        }
    }

    fn put_listing(&self, listing: &Value) {
        let path = format!("/api/models/lab/tiny/tree/{COMMIT}");
        self.put(&path, listing.to_string().as_bytes());
    }

    fn requested(&self, name: &str) -> usize {
        let requests = self.requests.lock().unwrap();
        requests.iter().filter(|path| path.ends_with(name)).count()
    }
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
    let files: [(&str, &[u8]); 7] = [
        ("config.json", b"{}"),
        ("model.safetensors", b"weights"),
        ("modeling_evil.py", b"import os"),
        ("pytorch_model.bin", b"pickle"),
        (".hidden.json", b"{}"),
        ("../../escape.json", b"{}"),
        ("sub/nested.json", b"{}"),
    ];
    hub.put_model(&files);
    let store = hub.start(dir.path()).await;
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

#[tokio::test]
async fn a_download_must_match_and_resumes_after_a_failure() {
    let (dir, hub) = setup();
    hub.put_model(&[("config.json", b"{}"), ("model.safetensors", b"weights")]);
    let weights = format!("/lab/tiny/resolve/{COMMIT}/model.safetensors");
    let store = hub.start(dir.path()).await;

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
    let store = hub.start(dir.path()).await;

    hub.put_model(&[("model.safetensors", b"weights")]);
    let err = store.model(MODEL, COMMIT, 6).await.unwrap_err();
    assert!(err.to_string().contains("more than the 6"), "{err}");
    hub.put_model(&[("config.json", b"{}"), ("pytorch_model.bin", b"pickle")]);
    let err = store.model(MODEL, COMMIT, PLENTY).await.unwrap_err();
    assert!(err.to_string().contains("no .safetensors"), "{err}");
    hub.put_listing(&json!([{ "type": "file", "path": "model.safetensors", "size": 7 }]));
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
    let store = hub.start(dir.path()).await;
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
    let small = hub.start(elsewhere.path()).await.max_dataset_bytes(23);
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
