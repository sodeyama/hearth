//! Fetches and checks the models and datasets that jobs name (RFC-0003 §3).

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use hearth_core::WorkloadSpec;
use reqwest::header::LINK;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::io::AsyncWriteExt;

const HUB: &str = "https://huggingface.co";
/// Everything else in a repository is ignored, above all Python files and
/// pickled weights, which can run code when they are loaded.
const MODEL_FILES: [&str; 5] = [".safetensors", ".json", ".txt", ".model", ".jinja"];
const WEIGHTS: &str = ".safetensors";
const DEFAULT_MAX_DATASET_BYTES: u64 = 1 << 30;
const TIMEOUT: Duration = Duration::from_secs(60);

/// Why an input could not be used.
#[derive(Debug, Error)]
pub enum InputError {
    #[error("'{0}' is not a supported Hugging Face reference")]
    Reference(String),
    #[error("cannot download: {0}")]
    Http(#[from] reqwest::Error),
    #[error("cannot store: {0}")]
    Io(#[from] io::Error),
    #[error("{0}")]
    Refused(String),
}

type Result<T> = std::result::Result<T, InputError>;

/// Models and datasets on disk. Nothing appears under its final name before
/// it has been checked.
#[derive(Debug, Clone)]
pub struct InputStore {
    dir: PathBuf,
    hub: String,
    http: reqwest::Client,
    max_dataset_bytes: u64,
}

/// An entry of the hub's file listing.
#[derive(Debug, Deserialize)]
struct HubFile {
    path: String,
    size: u64,
    /// Present for files that the hub stores by digest.
    lfs: Option<HubDigest>,
}

#[derive(Debug, Deserialize)]
struct HubDigest {
    oid: String,
}

impl InputStore {
    /// Keep inputs from the Hugging Face hub below `dir`.
    pub fn new(dir: PathBuf) -> Result<Self> {
        Self::with_hub(dir, HUB)
    }

    /// Use another server that speaks the hub's API.
    pub fn with_hub(dir: PathBuf, hub: &str) -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("hearthd/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(TIMEOUT)
            .read_timeout(TIMEOUT)
            // Large files redirect to a CDN, which must not downgrade to HTTP.
            .https_only(hub.starts_with("https://"))
            .build()?;
        Ok(Self {
            dir,
            hub: hub.to_string(),
            http,
            max_dataset_bytes: DEFAULT_MAX_DATASET_BYTES,
        })
    }

    /// Refuse datasets that are larger than this.
    #[must_use]
    pub fn max_dataset_bytes(mut self, bytes: u64) -> Self {
        self.max_dataset_bytes = bytes;
        self
    }

    /// Directory with the files of a model. Downloads it on first use; an
    /// interrupted download continues with the files that are missing.
    pub async fn model(&self, uri: &str, revision: &str, max_bytes: u64) -> Result<PathBuf> {
        let repo = uri
            .strip_prefix("hf://")
            .filter(|repo| is_repo(repo) && is_hex(revision, 40))
            .ok_or_else(|| InputError::Reference(format!("{uri}@{revision}")))?;
        let models = self.dir.join("models").join(repo.replace('/', "--"));
        let target = models.join(revision);
        if target.is_dir() {
            return Ok(target);
        }

        let files = self.model_files(repo, revision).await?;
        let total: u64 = files.iter().map(|file| file.size).sum();
        if total > max_bytes {
            return Err(InputError::Refused(format!(
                "{uri} needs {total} bytes, more than the {max_bytes} this worker offers"
            )));
        }
        let partial = models.join(format!("{revision}.partial"));
        fs::create_dir_all(&partial)?;
        for file in &files {
            let path = partial.join(&file.path);
            if path.is_file() {
                continue;
            }
            tracing::info!(repo, file = file.path, bytes = file.size, "downloading");
            let url = format!("{}/{repo}/resolve/{revision}/{}", self.hub, file.path);
            let digest = file.lfs.as_ref().map(|lfs| lfs.oid.as_str());
            let size = self.download(&url, &path, file.size, digest).await?;
            if size != file.size {
                fs::remove_file(&path)?;
                return Err(InputError::Refused(format!("{url} is truncated")));
            }
        }
        fs::rename(&partial, &target)?;
        Ok(target)
    }

    async fn model_files(&self, repo: &str, revision: &str) -> Result<Vec<HubFile>> {
        let url = format!("{}/api/models/{repo}/tree/{revision}", self.hub);
        let response = self.http.get(&url).send().await?.error_for_status()?;
        if response.headers().contains_key(LINK) {
            return Err(InputError::Refused(format!("{repo} has too many files")));
        }
        let entries: Vec<HubFile> = serde_json::from_slice(&response.bytes().await?)
            .map_err(|err| InputError::Refused(format!("unexpected answer from {url}: {err}")))?;
        let files: Vec<HubFile> = entries
            .into_iter()
            .filter(|file| {
                is_name(&file.path) && MODEL_FILES.iter().any(|end| file.path.ends_with(end))
            })
            .collect();
        let mut weights = files.iter().filter(|file| file.path.ends_with(WEIGHTS));
        if weights.clone().next().is_none() {
            return Err(InputError::Refused(format!("{repo} has no {WEIGHTS} file")));
        }
        if weights.any(|file| file.lfs.is_none()) {
            return Err(InputError::Refused(format!(
                "{repo} has weights without a digest"
            )));
        }
        Ok(files)
    }

    /// What `read` takes from each of the given dataset items, after checking
    /// the whole dataset.
    pub async fn dataset_items<T: Send + 'static>(
        &self,
        workload: &WorkloadSpec,
        items: Range<u32>,
        read: impl Fn(&Value) -> std::result::Result<T, String> + Send + 'static,
    ) -> Result<Vec<T>> {
        let (uri, sha256) = (&workload.dataset_uri, &workload.dataset_sha256);
        let url = self
            .dataset_url(uri)
            .filter(|_| is_hex(sha256, 64))
            .ok_or_else(|| InputError::Reference(uri.clone()))?;
        let datasets = self.dir.join("datasets");
        let path = datasets.join(format!("{sha256}.jsonl"));
        if !path.is_file() {
            fs::create_dir_all(&datasets)?;
            self.download(&url, &path, self.max_dataset_bytes, Some(sha256))
                .await?;
        }
        let expected = workload.dataset_items;
        tokio::task::spawn_blocking(move || read_items(&path, expected, items, read))
            .await
            .map_err(io::Error::other)?
    }

    /// `hf://datasets/<owner>/<name>@<commit>/<path>` as a URL.
    fn dataset_url(&self, uri: &str) -> Option<String> {
        let (repo, rest) = uri.strip_prefix("hf://datasets/")?.split_once('@')?;
        let (commit, path) = rest.split_once('/')?;
        (is_repo(repo) && is_hex(commit, 40) && path.split('/').all(is_name))
            .then(|| format!("{}/datasets/{repo}/resolve/{commit}/{path}", self.hub))
    }

    /// Download to a temporary name and move to `target` if the checks pass.
    /// Returns the size.
    async fn download(
        &self,
        url: &str,
        target: &Path,
        max_bytes: u64,
        sha256: Option<&str>,
    ) -> Result<u64> {
        let mut response = self.http.get(url).send().await?.error_for_status()?;
        let mut temporary = target.as_os_str().to_owned();
        temporary.push(format!(".{}.tmp", crate::random_id()?));
        let temporary = Temporary(temporary.into());
        let mut file = tokio::fs::File::create(&temporary.0).await?;
        let mut hasher = Sha256::new();
        let mut size = 0;
        while let Some(chunk) = response.chunk().await? {
            size += chunk.len() as u64;
            if size > max_bytes {
                return Err(InputError::Refused(format!(
                    "{url} is larger than {max_bytes} bytes"
                )));
            }
            hasher.update(&chunk);
            file.write_all(&chunk).await?;
        }
        file.sync_all().await?;
        let actual = hex::encode(hasher.finalize());
        if let Some(expected) = sha256
            && actual != expected
        {
            return Err(InputError::Refused(format!(
                "{url} has digest {actual}, expected {expected}"
            )));
        }
        fs::rename(&temporary.0, target)?;
        Ok(size)
    }
}

/// Deletes an unfinished download, also when the lease ends in the middle.
struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        // After a successful download the file is gone already.
        let _ = fs::remove_file(&self.0);
    }
}

fn read_items<T>(
    path: &Path,
    expected: u32,
    items: Range<u32>,
    read: impl Fn(&Value) -> std::result::Result<T, String>,
) -> Result<Vec<T>> {
    let mut selected = Vec::new();
    let mut count = 0;
    for line in BufReader::new(File::open(path)?).lines() {
        let line = line?;
        if items.contains(&count) {
            let item = serde_json::from_str(&line)
                .map_err(|err| err.to_string())
                .and_then(|item| read(&item))
                .map_err(|err| InputError::Refused(format!("dataset item {count}: {err}")))?;
            selected.push(item);
        }
        count += 1;
    }
    if count != expected {
        return Err(InputError::Refused(format!(
            "the dataset has {count} items, but the manifest says {expected}"
        )));
    }
    Ok(selected)
}

fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A single path component that is safe in a URL and on disk.
fn is_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn is_repo(repo: &str) -> bool {
    repo.split_once('/')
        .is_some_and(|(owner, name)| is_name(owner) && is_name(name))
}
