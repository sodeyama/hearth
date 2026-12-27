//! Looks at a publish target the way anyone else would (RFC-0005 §4).

use hearth_client::api::VerifiedOutput;
use hearth_core::{Finding, PublishTarget};
use reqwest::header::LINK;
use reqwest::{Response, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

const HUGGING_FACE: &str = "https://huggingface.co";
const GITHUB: &str = "https://github.com";
const GITHUB_API: &str = "https://api.github.com";
/// Answers to the questions below are far smaller.
const MAX_ANSWER_BYTES: usize = 4 << 20;
const COMMITS: u32 = 1000;

/// Everything that a requester promised about one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Publication {
    pub target: PublishTarget,
    pub license: String,
    pub revision: String,
    pub path: String,
    pub sha256: String,
    /// Size of the artifact in bytes.
    pub size: u64,
}

/// Checks publications without an account on any host.
#[derive(Debug, Clone)]
pub struct PublicationChecker {
    hugging_face: String,
    github: String,
    github_api: String,
    http: reqwest::Client,
}

/// Fails with the finding, so that `?` ends a check at the first problem.
type Checked<T> = Result<T, Finding>;

fn refuted<T>(problem: impl Into<String>) -> Checked<T> {
    Err(Finding::Refuted(problem.into()))
}

fn undecided<T>(problem: impl Into<String>) -> Checked<T> {
    Err(Finding::Undecided(problem.into()))
}

fn unanswered(err: reqwest::Error) -> Finding {
    Finding::Undecided(format!("no answer: {err}"))
}

impl PublicationChecker {
    pub fn new() -> reqwest::Result<Self> {
        Self::with_hosts(HUGGING_FACE, GITHUB, GITHUB_API)
    }

    /// Use other servers that speak the APIs of these hosts.
    pub fn with_hosts(hugging_face: &str, github: &str, github_api: &str) -> reqwest::Result<Self> {
        let hosts = [hugging_face, github, github_api];
        let https_only = hosts.iter().all(|host| host.starts_with("https://"));
        Ok(Self {
            hugging_face: hugging_face.to_string(),
            github: github.to_string(),
            github_api: github_api.to_string(),
            http: crate::http_client(https_only)?,
        })
    }

    /// Find out whether a publication is as promised. Downloads the file.
    pub async fn check(&self, publication: &Publication) -> Finding {
        self.download(publication, None)
            .await
            .unwrap_or_else(Finding::Refuted)
    }

    /// Do the same check for a peer. A file that contradicts the list opens a
    /// case immediately. Other problems may only mean the host needs more time.
    pub async fn check_parts(
        &self,
        publication: &Publication,
        parts: &[VerifiedOutput],
    ) -> Result<Finding, String> {
        self.download(publication, Some(parts)).await
    }

    async fn location(&self, publication: &Publication) -> Checked<String> {
        match &publication.target {
            PublishTarget::HuggingFaceDataset(repo) => {
                let api = format!("{}/api/datasets/{repo}", self.hugging_face);
                let files = format!("{}/datasets/{repo}", self.hugging_face);
                self.check_hugging_face(publication, &api, &files).await
            }
            PublishTarget::HuggingFaceModel(repo) => {
                let api = format!("{}/api/models/{repo}", self.hugging_face);
                let files = format!("{}/{repo}", self.hugging_face);
                self.check_hugging_face(publication, &api, &files).await
            }
            PublishTarget::GitHub(repo) => self.check_github(publication, repo).await,
            PublishTarget::Zenodo(_) => undecided("an operator has to check Zenodo records"),
        }
    }

    async fn check_hugging_face(
        &self,
        publication: &Publication,
        api: &str,
        files: &str,
    ) -> Checked<String> {
        let revision = &publication.revision;
        // Without a selection, the answer lists every file of the repository.
        let fields = "expand[]=private&expand[]=gated&expand[]=disabled&expand[]=cardData";
        let url = format!("{api}/revision/{revision}?{fields}");
        let repo: HubRepository = json(self.get(&url).await?).await?;
        if repo.private || repo.disabled || repo.gated != serde_json::Value::Bool(false) {
            return refuted(format!("{files} is not open to everyone"));
        }
        match repo.card_data.and_then(|card| card.license) {
            None => return refuted("the repository card names no license"),
            Some(OneOrMore::One(license)) => check_license(publication, &license)?,
            Some(OneOrMore::More(licenses)) => match licenses.as_slice() {
                [license] => check_license(publication, license)?,
                _ => return refuted("the repository card names several licenses or none"),
            },
        }

        // Commits of unmerged pull requests are readable, but not listed here.
        let response = self
            .get(&format!("{api}/commits/main?limit={COMMITS}"))
            .await?;
        let has_more = response.headers().contains_key(LINK);
        let commits: Vec<HubCommit> = json(response).await?;
        if !commits.iter().any(|commit| commit.id == *revision) {
            return if has_more {
                undecided(format!(
                    "{revision} is not among the last {COMMITS} commits"
                ))
            } else {
                refuted(format!("{revision} is not on the main branch"))
            };
        }
        let url = format!("{files}/resolve/{revision}/{}", publication.path);
        Ok(url)
    }

    async fn check_github(&self, publication: &Publication, repo: &str) -> Checked<String> {
        let revision = &publication.revision;
        let api = format!("{}/repos/{repo}", self.github_api);
        // GitHub also serves the commits of forks. The second page leaves out
        // the changed files, which can be large.
        let url = format!("{api}/compare/{revision}...HEAD?per_page=1&page=2");
        let comparison: GitHubComparison = json(self.get(&url).await?).await?;
        if comparison.behind_by != 0 {
            return refuted(format!("{revision} is not on the default branch"));
        }

        let url = format!("{api}/license?ref={revision}");
        let found: GitHubLicenseFile = json(self.get(&url).await?).await?;
        match found.license.and_then(|license| license.spdx_id) {
            Some(license) if license != "NOASSERTION" => check_license(publication, &license)?,
            _ => return undecided("GitHub does not recognize the license of the repository"),
        }

        // This address also resolves files in LFS.
        let url = format!("{}/{repo}/raw/{revision}/{}", self.github, publication.path);
        Ok(url)
    }

    async fn get(&self, url: &str) -> Checked<Response> {
        let response = self.http.get(url).send().await.map_err(unanswered)?;
        match response.status() {
            status if status.is_success() => Ok(response),
            // Hosts do not tell strangers whether something is private or missing.
            status @ (StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND | StatusCode::GONE) => {
                refuted(format!("{url} is not public ({status})"))
            }
            // Among others 403, with which GitHub limits requests.
            status => undecided(format!("{url} answered {status}")),
        }
    }

    async fn download(
        &self,
        publication: &Publication,
        mut parts: Option<&[VerifiedOutput]>,
    ) -> Result<Finding, String> {
        let url = match self.location(publication).await {
            Ok(url) => url,
            Err(finding) => return Ok(finding),
        };
        let mut response = match self.get(&url).await {
            Ok(file) => file,
            Err(finding) => return Ok(finding),
        };
        let mut hasher = Sha256::new();
        let mut size = 0;
        let mut part = Sha256::new();
        let mut seen = 0;
        loop {
            let chunk = match response.chunk().await {
                Ok(Some(bytes)) => bytes,
                Ok(None) => break,
                Err(err) => return Ok(unanswered(err)),
            };
            size += chunk.len() as u64;
            if size > publication.size {
                return Err(format!("{url} is larger than the artifact"));
            }
            hasher.update(&chunk);
            // The host can split any shard across chunks or send several at once.
            if let Some(rest) = &mut parts {
                let mut bytes = chunk.as_ref();
                while !bytes.is_empty() {
                    let Some(output) = rest.first() else {
                        return Err("unlisted bytes after the last shard".into());
                    };
                    let take = (output.size - seen).min(bytes.len() as u64) as usize;
                    part.update(&bytes[..take]);
                    seen += take as u64;
                    bytes = &bytes[take..];
                    if seen == output.size {
                        if hex::encode(part.finalize_reset()) != output.sha256 {
                            return Err(format!(
                                "published shard {} differs from the list",
                                output.shard_index
                            ));
                        }
                        *rest = &rest[1..];
                        seen = 0;
                    }
                }
            }
        }
        if parts.is_some_and(|rest| !rest.is_empty()) {
            return Err("the file ends before the last listed byte".into());
        }
        let actual = hex::encode(hasher.finalize());
        if actual != publication.sha256 {
            return Err(format!(
                "{url} has digest {actual}, not that of the artifact"
            ));
        }
        Ok(Finding::Confirmed)
    }
}

/// Hugging Face writes SPDX identifiers in lower case.
fn check_license(publication: &Publication, found: &str) -> Checked<()> {
    if found.eq_ignore_ascii_case(&publication.license) {
        Ok(())
    } else {
        refuted(format!(
            "the repository has the license {found}, but the manifest promises {}",
            publication.license
        ))
    }
}

async fn json<T: DeserializeOwned>(mut response: Response) -> Checked<T> {
    let url = response.url().clone();
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(unanswered)? {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_ANSWER_BYTES {
            return undecided(format!("the answer of {url} is too long"));
        }
    }
    serde_json::from_slice(&body)
        .or_else(|err| undecided(format!("unexpected answer from {url}: {err}")))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HubRepository {
    private: bool,
    disabled: bool,
    /// `false`, or how access is granted.
    gated: serde_json::Value,
    card_data: Option<HubCard>,
}

#[derive(Debug, Deserialize)]
struct HubCard {
    license: Option<OneOrMore>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum OneOrMore {
    One(String),
    More(Vec<String>),
}

#[derive(Debug, Deserialize)]
struct HubCommit {
    id: String,
}

/// How the default branch relates to the reported commit.
#[derive(Debug, Deserialize)]
struct GitHubComparison {
    /// Commits that the default branch lacks.
    behind_by: u64,
}

#[derive(Debug, Deserialize)]
struct GitHubLicenseFile {
    license: Option<GitHubLicense>,
}

#[derive(Debug, Deserialize)]
struct GitHubLicense {
    spdx_id: Option<String>,
}
