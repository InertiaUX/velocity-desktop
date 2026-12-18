//! Upload a prepared Community share to the connected GitHub account.
//!
//! Creates `velocity-saves` when needed, drafts a release, uploads files,
//! then publishes. Paste-a-link remains the fallback when Connect is off.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::community::{self, ShareFile, SharePackage};
use super::github_auth::{self, GithubAccount};
use crate::error::CoreError;

const USER_AGENT: &str = "Velocity-Desktop";
const API: &str = "https://api.github.com";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GithubShareStatus {
    pub active: bool,
    pub phase: String,
    pub current_file: Option<String>,
    pub completed_files: u32,
    pub total_files: u32,
    pub bytes_sent: u64,
    pub bytes_total: Option<u64>,
    pub release_url: Option<String>,
    pub error: Option<String>,
    pub done: bool,
    pub generation: u64,
}

impl Default for GithubShareStatus {
    fn default() -> Self {
        Self {
            active: false,
            phase: String::new(),
            current_file: None,
            completed_files: 0,
            total_files: 0,
            bytes_sent: 0,
            bytes_total: None,
            release_url: None,
            error: None,
            done: false,
            generation: 0,
        }
    }
}

#[derive(Debug, Deserialize)]
struct RepoReply {}

#[derive(Debug, Deserialize)]
struct ReleaseReply {
    id: u64,
    html_url: String,
    upload_url: String,
}

pub struct ShareRuntime {
    status: Arc<Mutex<GithubShareStatus>>,
    stop: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl ShareRuntime {
    pub fn new() -> Self {
        Self {
            status: Arc::new(Mutex::new(GithubShareStatus::default())),
            stop: Arc::new(AtomicBool::new(false)),
            generation: Arc::new(AtomicU64::new(0)),
            worker: Mutex::new(None),
        }
    }

    pub fn status(&self) -> Result<GithubShareStatus, CoreError> {
        self.status
            .lock()
            .map(|guard| guard.clone())
            .map_err(|_| CoreError::Lock)
    }

    pub fn cancel(&self) -> Result<GithubShareStatus, CoreError> {
        self.stop.store(true, Ordering::SeqCst);
        let mut guard = self.status.lock().map_err(|_| CoreError::Lock)?;
        if guard.active {
            guard.phase = "Cancelling the GitHub upload.".into();
        }
        Ok(guard.clone())
    }

    pub fn start(
        &self,
        data_dir: PathBuf,
        source: String,
        title_name: Option<String>,
        description: String,
    ) -> Result<GithubShareStatus, CoreError> {
        let account = github_auth::account()?;
        ensure_ready(&account)?;

        {
            let guard = self.status.lock().map_err(|_| CoreError::Lock)?;
            if guard.active {
                return Err(CoreError::Probe("A GitHub share is already uploading.".into()));
            }
        }
        if let Ok(mut worker) = self.worker.lock() {
            if let Some(handle) = worker.take() {
                let _ = handle.join();
            }
        }

        self.stop.store(false, Ordering::SeqCst);
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        {
            let mut guard = self.status.lock().map_err(|_| CoreError::Lock)?;
            *guard = GithubShareStatus {
                active: true,
                phase: "Preparing the save for GitHub.".into(),
                generation,
                ..GithubShareStatus::default()
            };
        }

        let status = Arc::clone(&self.status);
        let stop = Arc::clone(&self.stop);
        let handle = thread::spawn(move || {
            let outcome = run_share(
                &data_dir,
                &source,
                title_name,
                description,
                &stop,
                generation,
                &status,
            );
            if let Ok(mut guard) = status.lock() {
                if guard.generation != generation {
                    return;
                }
                match outcome {
                    Ok(url) => {
                        guard.active = false;
                        guard.done = true;
                        guard.phase = "This save is listed in Community.".into();
                        guard.release_url = Some(url);
                        guard.error = None;
                        guard.current_file = None;
                    }
                    Err(err) => {
                        let cancelled =
                            stop.load(Ordering::SeqCst) || err.to_string() == "cancelled";
                        guard.active = false;
                        guard.done = true;
                        guard.current_file = None;
                        if cancelled {
                            guard.phase = "Cancelled.".into();
                            guard.error = None;
                        } else {
                            guard.phase = "GitHub share failed.".into();
                            guard.error = Some(err.to_string());
                        }
                    }
                }
            }
        });
        *self.worker.lock().map_err(|_| CoreError::Lock)? = Some(handle);
        self.status()
    }
}

fn ensure_ready(account: &GithubAccount) -> Result<(), CoreError> {
    if !account.configured {
        return Err(CoreError::InvalidSetting(
            "GitHub Connect needs a VelocitySaves Client ID."
                .into(),
        ));
    }
    if !account.connected {
        return Err(CoreError::InvalidSetting(
            "Connect GitHub in Settings before sharing a save.".into(),
        ));
    }
    if account.installed == Some(false) {
        return Err(CoreError::InvalidSetting(
            "Install the Velocity GitHub App, then share again.".into(),
        ));
    }
    Ok(())
}

fn set_phase(status: &Mutex<GithubShareStatus>, generation: u64, phase: &str) -> Result<(), CoreError> {
    let mut guard = status.lock().map_err(|_| CoreError::Lock)?;
    if guard.generation != generation {
        return Err(CoreError::Probe("cancelled".into()));
    }
    guard.phase = phase.into();
    Ok(())
}

fn check_stop(stop: &AtomicBool) -> Result<(), CoreError> {
    if stop.load(Ordering::SeqCst) {
        return Err(CoreError::Probe("cancelled".into()));
    }
    Ok(())
}

fn http() -> Result<reqwest::blocking::Client, CoreError> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(120))
        .user_agent(USER_AGENT)
        .build()
        .map_err(|_| CoreError::Probe("Velocity could not start a GitHub request.".into()))
}

fn run_share(
    data_dir: &Path,
    source: &str,
    title_name: Option<String>,
    description: String,
    stop: &AtomicBool,
    generation: u64,
    status: &Mutex<GithubShareStatus>,
) -> Result<String, CoreError> {
    check_stop(stop)?;
    set_phase(status, generation, "Removing account info for this upload.")?;
    let package = community::prepare_share(
        data_dir,
        source,
        community::ShareDetails {
            title_name,
            description,
        },
    )?;
    check_stop(stop)?;

    let username = github_auth::username()?;
    let token = github_auth::bearer_token()?;
    let client = http()?;
    let repo = github_auth::saves_repo_name();

    set_phase(
        status,
        generation,
        &format!("Creating your {repo} repository."),
    )?;
    ensure_repo(&client, &token, &username, repo)?;
    check_stop(stop)?;

    let files = upload_files(&package);
    let bytes_total: u64 = files.iter().map(|(_, meta)| meta.size).sum();
    {
        let mut guard = status.lock().map_err(|_| CoreError::Lock)?;
        if guard.generation != generation {
            return Err(CoreError::Probe("cancelled".into()));
        }
        guard.total_files = files.len() as u32;
        guard.bytes_total = Some(bytes_total);
        guard.phase = "Creating a draft GitHub release.".into();
    }

    let release = create_draft_release(&client, &token, &username, repo, &package)?;
    check_stop(stop)?;

    let upload_base = release
        .upload_url
        .split('{')
        .next()
        .unwrap_or(&release.upload_url)
        .to_string();

    for (index, (path, file)) in files.iter().enumerate() {
        check_stop(stop)?;
        {
            let mut guard = status.lock().map_err(|_| CoreError::Lock)?;
            if guard.generation != generation {
                return Err(CoreError::Probe("cancelled".into()));
            }
            guard.current_file = Some(file.name.clone());
            guard.phase = format!("Uploading {} of {} files.", index + 1, files.len());
        }
        upload_asset(&client, &token, &upload_base, path, &file.name)?;
        {
            let mut guard = status.lock().map_err(|_| CoreError::Lock)?;
            if guard.generation != generation {
                return Err(CoreError::Probe("cancelled".into()));
            }
            guard.completed_files = (index + 1) as u32;
            guard.bytes_sent = files.iter().take(index + 1).map(|(_, meta)| meta.size).sum();
        }
    }

    check_stop(stop)?;
    set_phase(status, generation, "Publishing the GitHub release.")?;
    let published = publish_release(&client, &token, &username, repo, release.id)?;
    // Draft releases use an untagged-* URL that 404s after publish. Prefer the
    // published html_url, then fall back to the known tag URL.
    if !published.html_url.contains("/untagged-") {
        return Ok(published.html_url);
    }
    let tag = connected_release_tag(&package);
    Ok(format!(
        "https://github.com/{username}/{repo}/releases/tag/{tag}"
    ))
}

fn upload_files(package: &SharePackage) -> Vec<(PathBuf, ShareFile)> {
    let share_dir = Path::new(&package.share_dir);
    package
        .files
        .iter()
        .filter(|file| file.name != "github-release.txt")
        .map(|file| (share_dir.join(&file.name), file.clone()))
        .collect()
}

fn ensure_repo(
    client: &reqwest::blocking::Client,
    token: &str,
    owner: &str,
    repo: &str,
) -> Result<(), CoreError> {
    let get = client
        .get(format!("{API}/repos/{owner}/{repo}"))
        .header("Accept", "application/vnd.github+json")
        .header("Authorization", format!("Bearer {token}"))
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .map_err(|_| CoreError::Probe("GitHub could not be reached.".into()))?;
    if get.status().as_u16() == 200 {
        let _: RepoReply = get
            .json()
            .map_err(|_| CoreError::Probe("GitHub returned an unreadable repository reply.".into()))?;
        return Ok(());
    }
    if get.status().as_u16() != 404 {
        return Err(CoreError::Probe(format!(
            "GitHub returned {} while checking {repo}.",
            get.status().as_u16()
        )));
    }
    let create = client
        .post(format!("{API}/user/repos"))
        .header("Accept", "application/vnd.github+json")
        .header("Authorization", format!("Bearer {token}"))
        .header("X-GitHub-Api-Version", "2022-11-28")
        .json(&json!({
            "name": repo,
            "description": "PlayStation saves shared with Velocity Community",
            "private": false,
            "auto_init": true,
            "has_issues": false,
            "has_projects": false,
            "has_wiki": false,
        }))
        .send()
        .map_err(|_| CoreError::Probe("GitHub could not create velocity-saves.".into()))?;
    if !(create.status().as_u16() == 201 || create.status().as_u16() == 200) {
        return Err(CoreError::Probe(format!(
            "GitHub did not create velocity-saves ({}).",
            create.status().as_u16()
        )));
    }
    let _: RepoReply = create
        .json()
        .map_err(|_| CoreError::Probe("GitHub returned an unreadable create-repo reply.".into()))?;
    Ok(())
}

fn create_draft_release(
    client: &reqwest::blocking::Client,
    token: &str,
    owner: &str,
    repo: &str,
    package: &SharePackage,
) -> Result<ReleaseReply, CoreError> {
    let tag = connected_release_tag(package);
    let response = client
        .post(format!("{API}/repos/{owner}/{repo}/releases"))
        .header("Accept", "application/vnd.github+json")
        .header("Authorization", format!("Bearer {token}"))
        .header("X-GitHub-Api-Version", "2022-11-28")
        .json(&json!({
            "tag_name": tag,
            "name": package.release_title,
            "body": package.release_notes,
            "draft": true,
            "prerelease": false,
        }))
        .send()
        .map_err(|_| CoreError::Probe("GitHub could not create the draft release.".into()))?;
    if response.status().as_u16() != 201 {
        return Err(CoreError::Probe(format!(
            "GitHub did not create the draft release ({}).",
            response.status().as_u16()
        )));
    }
    response
        .json()
        .map_err(|_| CoreError::Probe("GitHub returned an unreadable draft release.".into()))
}

fn publish_release(
    client: &reqwest::blocking::Client,
    token: &str,
    owner: &str,
    repo: &str,
    release_id: u64,
) -> Result<ReleaseReply, CoreError> {
    let response = client
        .patch(format!("{API}/repos/{owner}/{repo}/releases/{release_id}"))
        .header("Accept", "application/vnd.github+json")
        .header("Authorization", format!("Bearer {token}"))
        .header("X-GitHub-Api-Version", "2022-11-28")
        .json(&json!({ "draft": false }))
        .send()
        .map_err(|_| CoreError::Probe("GitHub could not publish the release.".into()))?;
    if !response.status().is_success() {
        return Err(CoreError::Probe(format!(
            "GitHub did not publish the release ({}).",
            response.status().as_u16()
        )));
    }
    response
        .json()
        .map_err(|_| CoreError::Probe("GitHub returned an unreadable published release.".into()))
}

fn upload_asset(
    client: &reqwest::blocking::Client,
    token: &str,
    upload_base: &str,
    path: &Path,
    name: &str,
) -> Result<(), CoreError> {
    let mut file = File::open(path)
        .map_err(|_| CoreError::Probe(format!("Velocity could not read {name} for upload.")))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|_| CoreError::Probe(format!("Velocity could not read {name} for upload.")))?;
    let url = format!("{upload_base}?name={}", urlencoding(name));
    let response = client
        .post(url)
        .header("Accept", "application/vnd.github+json")
        .header("Authorization", format!("Bearer {token}"))
        .header("Content-Type", "application/octet-stream")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .body(bytes)
        .send()
        .map_err(|_| CoreError::Probe(format!("GitHub could not upload {name}.")))?;
    if response.status().as_u16() != 201 {
        return Err(CoreError::Probe(format!(
            "GitHub did not accept {name} ({}).",
            response.status().as_u16()
        )));
    }
    Ok(())
}

fn connected_release_tag(package: &SharePackage) -> String {
    let title_id = package.title_id.as_deref().unwrap_or("save");
    let slug = format!("{}-{}-{}", title_id, package.save_name, package.description)
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>();
    let slug = slug
        .split('-')
        .filter(|part| !part.is_empty())
        .take(12)
        .collect::<Vec<_>>()
        .join("-");
    if slug.is_empty() {
        "velocity-save".into()
    } else {
        slug
    }
}

fn urlencoding(value: &str) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        match ch {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' | '~' => out.push(ch),
            _ => {
                for byte in ch.to_string().into_bytes() {
                    out.push_str(&format!("%{byte:02X}"));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::connected_release_tag;
    use crate::core::community::SharePackage;

    #[test]
    fn connected_tag_stays_github_safe() {
        let package = SharePackage {
            share_dir: "/tmp".into(),
            files: Vec::new(),
            over_limit: false,
            size: 1,
            title_id: Some("PPSA17221".into()),
            title_name: "Minecraft".into(),
            save_name: "world@1".into(),
            description: "100%".into(),
            cover_data_url: None,
            repo_name: "velocity-saves".into(),
            release_tag: "old".into(),
            release_title: "Minecraft · 100%".into(),
            release_notes: String::new(),
            github_new_url: String::new(),
            listing_issue_url: String::new(),
        };
        let tag = connected_release_tag(&package);
        assert!(tag.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-'));
        assert!(tag.contains("ppsa17221"));
    }
}
