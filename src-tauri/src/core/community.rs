//! Community saves hosted on public GitHub Releases.
//!
//! Velocity prepares files under GitHub's size limit, checks a pasted
//! release against the manifest, then rebuilds the original save into
//! the local library. File hosts stay with the person who shared the save.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use super::db;
use super::library;
use super::paths::{self, path_to_string};
use super::settings;
use super::sfo;
use crate::error::CoreError;

/// GitHub Releases keep each file under 2 GiB.
pub const GITHUB_FILE_LIMIT: u64 = 2 * 1024 * 1024 * 1024 - 1;
const MANIFEST_NAME: &str = "velocity-community.json";
const ARCHIVE_NAME: &str = "save.zip";
const MAX_FILES: usize = 900;
const MAX_WALK: usize = 8;
const MAX_TITLE: usize = 80;
const MAX_DESCRIPTION: usize = 240;
const CATALOG_JSON: &str =
    "https://raw.githubusercontent.com/InertiaUX/velocity-desktop-releases/main/community-catalog.json";
const CATALOG_ISSUES: &str = "https://api.github.com/repos/InertiaUX/velocity-desktop-releases/issues?state=open&per_page=50";
const USER_AGENT: &str = "Velocity-Desktop";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommunityInspect {
    pub path: String,
    pub title_id: Option<String>,
    pub title_name: String,
    pub save_name: String,
    pub platform: Option<String>,
    pub seal: Option<String>,
    pub size: u64,
    pub kind: String,
    pub cover_data_url: Option<String>,
    pub account_present: bool,
    pub share_ready: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareFile {
    pub name: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharePackage {
    pub share_dir: String,
    pub files: Vec<ShareFile>,
    pub over_limit: bool,
    pub size: u64,
    pub title_id: Option<String>,
    pub title_name: String,
    pub save_name: String,
    pub description: String,
    pub cover_data_url: Option<String>,
    pub repo_name: String,
    pub release_tag: String,
    pub release_title: String,
    pub release_notes: String,
    pub github_new_url: String,
    pub listing_issue_url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommunityListing {
    pub id: String,
    pub title_id: Option<String>,
    pub title_name: String,
    pub save_name: String,
    pub description: Option<String>,
    pub platform: Option<String>,
    pub seal: Option<String>,
    pub size: u64,
    pub downloads: u64,
    pub file_count: u32,
    pub package: String,
    pub release_url: String,
    pub issue_url: Option<String>,
    pub cover_data_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommunityDownloadStatus {
    pub active: bool,
    pub phase: String,
    pub current_file: Option<String>,
    pub completed_files: u32,
    pub total_files: u32,
    pub bytes_received: u64,
    pub bytes_total: Option<u64>,
    pub output_path: Option<String>,
    pub error: Option<String>,
    pub done: bool,
    pub generation: u64,
}

impl Default for CommunityDownloadStatus {
    fn default() -> Self {
        Self {
            active: false,
            phase: "No community download is running.".into(),
            current_file: None,
            completed_files: 0,
            total_files: 0,
            bytes_received: 0,
            bytes_total: None,
            output_path: None,
            error: None,
            done: false,
            generation: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    format: String,
    version: u32,
    title_id: Option<String>,
    title_name: String,
    save_name: String,
    #[serde(default)]
    description: Option<String>,
    platform: Option<String>,
    seal: Option<String>,
    package: String,
    original_name: String,
    original_kind: String,
    total_size: u64,
    #[serde(default)]
    cover: Option<String>,
    files: Vec<ManifestFile>,
}

pub struct ShareDetails {
    pub title_name: Option<String>,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestFile {
    path: String,
    size: u64,
    sha256: String,
    assets: Vec<ManifestAsset>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestAsset {
    name: String,
    size: u64,
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    html_url: String,
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    size: u64,
    #[serde(default)]
    digest: Option<String>,
    #[serde(default)]
    download_count: u64,
    browser_download_url: String,
}

#[derive(Debug, Deserialize)]
struct GithubIssue {
    title: String,
    body: Option<String>,
    pull_request: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct CatalogFile {
    #[serde(default)]
    listings: Vec<CatalogEntry>,
}

#[derive(Debug, Deserialize)]
struct CatalogEntry {
    #[serde(rename = "releaseUrl", alias = "release_url")]
    release_url: String,
}

struct DownloadSession {
    status: Mutex<CommunityDownloadStatus>,
    stop: AtomicBool,
    thread: Mutex<Option<JoinHandle<()>>>,
    generation: u64,
}

pub struct CommunityRuntime {
    session: Mutex<Option<Arc<DownloadSession>>>,
    generation: AtomicU64,
}

impl CommunityRuntime {
    pub fn new() -> Self {
        Self {
            session: Mutex::new(None),
            generation: AtomicU64::new(0),
        }
    }

    pub fn status(&self) -> Result<CommunityDownloadStatus, CoreError> {
        let session = self.session.lock().map_err(|_| CoreError::Lock)?;
        match session.as_ref() {
            Some(session) => session
                .status
                .lock()
                .map(|status| status.clone())
                .map_err(|_| CoreError::Lock),
            None => Ok(CommunityDownloadStatus::default()),
        }
    }

    pub fn cancel(&self, generation: Option<u64>) -> Result<CommunityDownloadStatus, CoreError> {
        let session = self.session.lock().map_err(|_| CoreError::Lock)?;
        if let Some(session) = session.as_ref() {
            if generation.is_none_or(|value| value == session.generation) {
                session.stop.store(true, Ordering::SeqCst);
            }
        }
        drop(session);
        self.status()
    }

    pub fn start(
        &self,
        db_path: PathBuf,
        data_dir: PathBuf,
        release_url: String,
    ) -> Result<CommunityDownloadStatus, CoreError> {
        let mut slot = self.session.lock().map_err(|_| CoreError::Lock)?;
        if let Some(current) = slot.as_ref() {
            let status = current.status.lock().map_err(|_| CoreError::Lock)?;
            if status.active {
                return Err(CoreError::InvalidSetting(
                    "A community download is already running.".into(),
                ));
            }
        }
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let session = Arc::new(DownloadSession {
            status: Mutex::new(CommunityDownloadStatus {
                active: true,
                phase: "Reading the GitHub release.".into(),
                generation,
                ..CommunityDownloadStatus::default()
            }),
            stop: AtomicBool::new(false),
            thread: Mutex::new(None),
            generation,
        });
        let worker = session.clone();
        let handle = thread::spawn(move || {
            let result = download_and_rebuild(&worker, &db_path, &data_dir, &release_url);
            if let Ok(mut status) = worker.status.lock() {
                status.active = false;
                status.done = true;
                match result {
                    Ok(path) => {
                        status.phase = "The save is in Save Library.".into();
                        status.output_path = Some(path);
                    }
                    Err(err) => {
                        status.phase = "The community download stopped.".into();
                        status.error = Some(err.to_string());
                    }
                }
            }
        });
        *session.thread.lock().map_err(|_| CoreError::Lock)? = Some(handle);
        let status = session.status.lock().map_err(|_| CoreError::Lock)?.clone();
        *slot = Some(session);
        Ok(status)
    }
}

pub fn inspect_save(path: &str) -> Result<CommunityInspect, CoreError> {
    let save = library::inspect_dropped(path)?;
    let size = tree_size(Path::new(&save.path))?;
    let kind = if Path::new(&save.path).is_file() || save.seal.as_deref() == Some("encrypted") {
        "image".into()
    } else {
        "tree".into()
    };
    let share_ready = kind == "tree" && save.seal.as_deref() != Some("encrypted");
    let account_present = account_present(Path::new(&save.path), kind == "image");
    Ok(CommunityInspect {
        path: save.path,
        title_id: save.title_id,
        title_name: save.title_name,
        save_name: save.save_name,
        platform: save.platform,
        seal: save.seal,
        size,
        kind,
        cover_data_url: save.cover_data_url,
        account_present,
        share_ready,
    })
}

fn stage_share_source(share_dir: &Path, src: &Path) -> Result<PathBuf, CoreError> {
    let dest = share_dir.join(".account-stripped");
    copy_share_tree(src, &dest)?;
    Ok(dest)
}

fn strip_account_info(save: &Path) -> Result<(), CoreError> {
    let Some(sfo_path) = library::find_sfo(save) else {
        return Ok(());
    };
    let mut bytes = fs::read(&sfo_path)?;
    sfo::clear_account_id(&mut bytes).map_err(CoreError::InvalidSetting)?;
    fs::write(&sfo_path, bytes)?;
    let backup = sfo_path.with_file_name("param.sfo.bak");
    if backup.is_file() {
        let mut bak = fs::read(&backup)?;
        sfo::clear_account_id(&mut bak).map_err(CoreError::InvalidSetting)?;
        fs::write(&backup, bak)?;
    }
    Ok(())
}

fn account_present(path: &Path, image: bool) -> bool {
    if image {
        let bytes = fs::read(path).unwrap_or_default();
        return sfo::parse_embedded(&bytes)
            .and_then(|doc| doc.raw("ACCOUNT_ID").map(|raw| raw.iter().any(|byte| *byte != 0)))
            .unwrap_or(false);
    }
    let Some(sfo_path) = library::find_sfo(path) else {
        return false;
    };
    fs::read(sfo_path)
        .ok()
        .is_some_and(|bytes| sfo::account_id_present(&bytes))
}

fn copy_share_tree(src: &Path, dest: &Path) -> Result<(), CoreError> {
    if src.is_file() {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(src, dest)?;
        return Ok(());
    }
    fs::create_dir_all(dest)?;
    copy_share_dir(src, dest, 0)
}

fn copy_share_dir(src: &Path, dest: &Path, depth: usize) -> Result<(), CoreError> {
    if depth > MAX_WALK {
        return Ok(());
    }
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let from = entry.path();
        let to = dest.join(&name);
        if file_type.is_dir() {
            fs::create_dir_all(&to)?;
            copy_share_dir(&from, &to, depth + 1)?;
        } else if file_type.is_file() {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

pub fn prepare_share(
    data_dir: &Path,
    source: &str,
    details: ShareDetails,
) -> Result<SharePackage, CoreError> {
    prepare_share_with_limit(data_dir, source, details, GITHUB_FILE_LIMIT)
}

fn prepare_share_with_limit(
    data_dir: &Path,
    source: &str,
    details: ShareDetails,
    limit: u64,
) -> Result<SharePackage, CoreError> {
    let inspect = inspect_save(source)?;
    if !inspect.share_ready {
        return Err(CoreError::InvalidSetting(
            "Decrypt this save before sharing. Velocity removes account info from the decrypted save."
                .into(),
        ));
    }
    let (inspect, description) = apply_share_details(&inspect, &details)?;
    let src = PathBuf::from(&inspect.path);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_secs())
        .unwrap_or(0);
    let slug = inspect
        .title_id
        .clone()
        .unwrap_or_else(|| "save".into())
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect::<String>();
    let share_dir = data_dir
        .join("community")
        .join("shares")
        .join(format!("{slug}-{stamp}"));
    fs::create_dir_all(&share_dir)?;
    let staged = stage_share_source(&share_dir, &src)?;
    if let Err(err) = strip_account_info(&staged) {
        let _ = fs::remove_dir_all(&share_dir);
        return Err(err);
    }
    let files = collect_files(&staged)?;
    if files.is_empty() {
        let _ = fs::remove_dir_all(&share_dir);
        return Err(CoreError::InvalidSetting(
            "That save has no files to share.".into(),
        ));
    }
    if files.len() > MAX_FILES {
        let _ = fs::remove_dir_all(&share_dir);
        return Err(CoreError::InvalidSetting(
            "That save has too many files for one GitHub release.".into(),
        ));
    }
    if account_present(&staged, false) {
        let _ = fs::remove_dir_all(&share_dir);
        return Err(CoreError::InvalidSetting(
            "Velocity could not remove the account info from this save.".into(),
        ));
    }
    let total = files.iter().map(|file| file.size).sum::<u64>();
    let over_limit = total > limit;
    let original_kind = if src.is_file() { "image" } else { "tree" };
    let original_name = src
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "save".into());
    let mut manifest_files = Vec::new();
    if !over_limit {
        let zip_path = share_dir.join(ARCHIVE_NAME);
        write_archive(&staged, original_kind, &files, &zip_path)?;
        let hash = hash_file(&zip_path)?;
        let size = zip_path.metadata()?.len();
        if size > limit {
            let _ = fs::remove_file(&zip_path);
            manifest_files = pack_loose_files(&share_dir, &staged, original_kind, &files, limit)?;
        } else {
            manifest_files.push(ManifestFile {
                path: ARCHIVE_NAME.into(),
                size,
                sha256: hash.clone(),
                assets: vec![ManifestAsset {
                    name: ARCHIVE_NAME.into(),
                    size,
                    sha256: hash,
                }],
            });
        }
    } else {
        manifest_files = pack_loose_files(&share_dir, &staged, original_kind, &files, limit)?;
    }
    let package = if manifest_files.len() == 1 && manifest_files[0].path == ARCHIVE_NAME {
        "archive"
    } else {
        "files"
    };
    let manifest = Manifest {
        format: "velocity-community".into(),
        version: 1,
        title_id: inspect.title_id.clone(),
        title_name: inspect.title_name.clone(),
        save_name: inspect.save_name.clone(),
        description: Some(description.clone()),
        platform: inspect.platform.clone(),
        seal: inspect.seal.clone(),
        package: package.into(),
        original_name,
        original_kind: original_kind.into(),
        total_size: total,
        cover: write_cover(&staged, original_kind, &share_dir)?,
        files: manifest_files,
    };
    let manifest_path = share_dir.join(MANIFEST_NAME);
    fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest).map_err(|_| {
        CoreError::InvalidSetting("Velocity could not write the community manifest.".into())
    })?)?;
    let workflow = github_workflow(&inspect, &description, &share_dir, package == "files");
    fs::write(share_dir.join("github-release.txt"), workflow.release_notes.as_bytes())?;
    let _ = fs::remove_dir_all(&staged);
    let mut listed = Vec::new();
    for entry in fs::read_dir(&share_dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            listed.push(ShareFile {
                name: entry.file_name().to_string_lossy().into_owned(),
                size: entry.metadata()?.len(),
            });
        }
    }
    listed.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(SharePackage {
        share_dir: path_to_string(&share_dir),
        files: listed,
        over_limit: package == "files",
        size: total,
        title_id: inspect.title_id,
        title_name: inspect.title_name,
        save_name: inspect.save_name,
        description,
        cover_data_url: inspect.cover_data_url,
        repo_name: workflow.repo_name,
        release_tag: workflow.release_tag,
        release_title: workflow.release_title,
        release_notes: workflow.release_notes,
        github_new_url: workflow.github_new_url,
        listing_issue_url: workflow.listing_issue_url,
    })
}

pub fn list_saves(conn: &Connection) -> Result<Vec<CommunityListing>, CoreError> {
    let mut found = stored_listings(conn)?;
    let client = http_client(Duration::from_secs(20))?;
    for url in remote_release_urls(&client) {
        if let Ok(listing) = fetch_listing(&client, &url) {
            upsert_listing(conn, &listing)?;
            if let Some(existing) = found.iter_mut().find(|item| item.release_url == listing.release_url) {
                *existing = listing;
            } else {
                found.push(listing);
            }
        }
    }
    found.sort_by(|left, right| {
        right
            .downloads
            .cmp(&left.downloads)
            .then(left.title_name.to_lowercase().cmp(&right.title_name.to_lowercase()))
    });
    Ok(found)
}

pub fn verify_release(conn: &Connection, url: &str) -> Result<CommunityListing, CoreError> {
    let parsed = parse_release_url(url)?;
    let client = http_client(Duration::from_secs(30))?;
    let listing = fetch_listing(&client, &parsed)?;
    let release = fetch_release(&client, &parsed)?;
    let manifest = fetch_manifest(&client, &release)?;
    match_release_to_manifest(&release, &manifest)?;
    upsert_listing(conn, &listing)?;
    Ok(listing)
}

fn download_and_rebuild(
    session: &DownloadSession,
    db_path: &Path,
    data_dir: &Path,
    release_url: &str,
) -> Result<String, CoreError> {
    let parsed = parse_release_url(release_url)?;
    let client = http_client(Duration::from_secs(60 * 30))?;
    set_phase(session, "Reading the GitHub release.", None)?;
    let release = fetch_release(&client, &parsed)?;
    let manifest = fetch_manifest(&client, &release)?;
    match_release_to_manifest(&release, &manifest)?;
    let conn = db::open(db_path)?;
    let settings = settings::load(&conn)?;
    let Some(library) = settings.library_path.as_deref().filter(|value| !value.is_empty()) else {
        return Err(CoreError::InvalidSetting(
            "Choose a library folder before downloading a community save.".into(),
        ));
    };
    let library_path = Path::new(library);
    paths::require_download_space(library_path, manifest.total_size.saturating_add(manifest.files.iter().map(|file| file.size).sum()))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_secs())
        .unwrap_or(0);
    let work = data_dir.join("community").join("downloads").join(format!("job-{stamp}"));
    let parts = work.join("parts");
    let rebuilt = work.join("rebuilt");
    fs::create_dir_all(&parts)?;
    fs::create_dir_all(&rebuilt)?;
    let assets: Vec<&ManifestAsset> = manifest
        .files
        .iter()
        .flat_map(|file| file.assets.iter())
        .collect();
    {
        let mut status = session.status.lock().map_err(|_| CoreError::Lock)?;
        status.total_files = assets.len() as u32;
        status.bytes_total = Some(assets.iter().map(|asset| asset.size).sum());
        status.phase = "Downloading GitHub files.".into();
    }
    for (index, asset) in assets.iter().enumerate() {
        check_stop(session)?;
        set_phase(session, "Downloading GitHub files.", Some(asset.name.clone()))?;
        let github = release
            .assets
            .iter()
            .find(|item| item.name == asset.name)
            .ok_or_else(|| {
                CoreError::InvalidSetting(format!("The GitHub release is missing {}.", asset.name))
            })?;
        let dest = parts.join(&asset.name);
        download_file(session, &client, &github.browser_download_url, &dest)?;
        let hash = hash_file(&dest)?;
        let size = dest.metadata()?.len();
        if size != asset.size || hash != asset.sha256 {
            return Err(CoreError::InvalidSetting(format!(
                "{} failed the hash check. The save stays incomplete.",
                asset.name
            )));
        }
        if let Ok(mut status) = session.status.lock() {
            status.completed_files = (index + 1) as u32;
        }
    }
    check_stop(session)?;
    set_phase(session, "Rebuilding the original save.", None)?;
    let rebuilt_save = rebuild_save(&parts, &rebuilt, &manifest)?;
    confirm_playstation_save(&rebuilt_save)?;
    if rebuilt_save.is_dir() {
        set_phase(session, "Removing account info before adding the save.", None)?;
        strip_account_info(&rebuilt_save)?;
        if account_present(&rebuilt_save, false) {
            return Err(CoreError::InvalidSetting(
                "Velocity could not remove the account info from this save.".into(),
            ));
        }
    }
    set_phase(session, "Adding the save to Save Library.", None)?;
    let copied = library::import_save(&conn, &path_to_string(&rebuilt_save))?;
    let mut listing = listing_from_manifest(&parsed, &manifest, download_sum(&release));
    listing.package = manifest.package.clone();
    upsert_listing(&conn, &listing)?;
    let _ = fs::remove_dir_all(&work);
    Ok(copied)
}

fn rebuild_save(parts: &Path, dest_root: &Path, manifest: &Manifest) -> Result<PathBuf, CoreError> {
    if manifest.package == "archive" {
        let zip_path = parts.join(ARCHIVE_NAME);
        unpack_archive(&zip_path, dest_root)?;
        let rebuilt = dest_root.join(&manifest.original_name);
        if rebuilt.exists() {
            return Ok(rebuilt);
        }
        let mut found = Vec::new();
        walk_rebuilt(dest_root, &mut found)?;
        return found.into_iter().next().ok_or_else(|| {
            CoreError::InvalidSetting("The rebuilt files are not a PlayStation save.".into())
        });
    }
    let dest = dest_root.join(&manifest.original_name);
    if manifest.original_kind == "image" {
        if manifest.files.len() != 1 {
            return Err(CoreError::InvalidSetting(
                "The rebuilt files are not a PlayStation save.".into(),
            ));
        }
        join_file(parts, &manifest.files[0], &dest)?;
        return Ok(dest);
    }
    fs::create_dir_all(&dest)?;
    for file in &manifest.files {
        let rel = safe_rel(&file.path)?;
        let target = dest.join(rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        join_file(parts, file, &target)?;
        let hash = hash_file(&target)?;
        if hash != file.sha256 || target.metadata()?.len() != file.size {
            return Err(CoreError::InvalidSetting(
                "A rebuilt file failed the hash check. The save stays incomplete.".into(),
            ));
        }
    }
    Ok(dest)
}

fn join_file(parts: &Path, file: &ManifestFile, dest: &Path) -> Result<(), CoreError> {
    let mut out = File::create(dest)?;
    for asset in &file.assets {
        let name = asset_name(&asset.name)?;
        let path = parts.join(name);
        let mut input = File::open(&path).map_err(|_| {
            CoreError::InvalidSetting(format!("The GitHub release is missing {}.", asset.name))
        })?;
        std::io::copy(&mut input, &mut out)?;
    }
    Ok(())
}

fn confirm_playstation_save(path: &Path) -> Result<(), CoreError> {
    library::inspect_dropped(&path_to_string(path)).map(|_| ()).map_err(|_| {
        CoreError::InvalidSetting("The rebuilt files are not a PlayStation save.".into())
    })
}

fn unpack_archive(zip_path: &Path, dest: &Path) -> Result<(), CoreError> {
    let file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(file).map_err(|_| {
        CoreError::InvalidSetting("The GitHub archive could not be opened.".into())
    })?;
    if archive.len() > MAX_FILES * 2 {
        return Err(CoreError::InvalidSetting(
            "That archive has too many files.".into(),
        ));
    }
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|_| {
            CoreError::InvalidSetting("The GitHub archive could not be opened.".into())
        })?;
        let name = entry
            .name()
            .map_err(|_| CoreError::InvalidSetting("The GitHub archive could not be opened.".into()))?
            .replace('\\', "/");
        if name.ends_with('/') {
            let rel = safe_rel(name.trim_end_matches('/'))?;
            fs::create_dir_all(dest.join(rel))?;
            continue;
        }
        let rel = safe_rel(&name)?;
        let target = dest.join(rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = File::create(&target)?;
        std::io::copy(&mut entry, &mut out)?;
    }
    Ok(())
}

fn write_archive(
    src: &Path,
    kind: &str,
    files: &[CollectedFile],
    zip_path: &Path,
) -> Result<(), CoreError> {
    let file = File::create(zip_path)?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    if kind == "image" {
        zip.start_file(
            src.file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_else(|| "save".into()),
            options,
        )
        .map_err(|_| CoreError::InvalidSetting("Velocity could not write the GitHub archive.".into()))?;
        let mut input = File::open(src)?;
        std::io::copy(&mut input, &mut zip)?;
    } else {
        for file in files {
            zip.start_file(&file.rel, options).map_err(|_| {
                CoreError::InvalidSetting("Velocity could not write the GitHub archive.".into())
            })?;
            let mut input = File::open(&file.path)?;
            std::io::copy(&mut input, &mut zip)?;
        }
    }
    zip.finish().map_err(|_| {
        CoreError::InvalidSetting("Velocity could not write the GitHub archive.".into())
    })?;
    Ok(())
}

fn pack_loose_files(
    share_dir: &Path,
    src: &Path,
    kind: &str,
    files: &[CollectedFile],
    limit: u64,
) -> Result<Vec<ManifestFile>, CoreError> {
    let mut packed = Vec::new();
    if kind == "image" {
        let file = files.first().ok_or_else(|| {
            CoreError::InvalidSetting("That save has no files to share.".into())
        })?;
        packed.push(pack_one_file(share_dir, 1, file, limit)?);
        return Ok(packed);
    }
    for (index, file) in files.iter().enumerate() {
        let _ = src;
        packed.push(pack_one_file(share_dir, index + 1, file, limit)?);
    }
    Ok(packed)
}

fn pack_one_file(
    share_dir: &Path,
    index: usize,
    file: &CollectedFile,
    limit: u64,
) -> Result<ManifestFile, CoreError> {
    let hash = hash_file(&file.path)?;
    if file.size <= limit {
        let name = format!("f-{index:04}.bin");
        fs::copy(&file.path, share_dir.join(&name))?;
        return Ok(ManifestFile {
            path: file.rel.clone(),
            size: file.size,
            sha256: hash.clone(),
            assets: vec![ManifestAsset {
                name,
                size: file.size,
                sha256: hash,
            }],
        });
    }
    let mut assets = Vec::new();
    let mut input = File::open(&file.path)?;
    let mut remaining = file.size;
    let mut part = 1usize;
    while remaining > 0 {
        let chunk = remaining.min(limit);
        let name = format!("f-{index:04}.part{part:03}");
        let dest = share_dir.join(&name);
        let mut out = File::create(&dest)?;
        let copied = copy_n(&mut input, &mut out, chunk)?;
        if copied != chunk {
            return Err(CoreError::InvalidSetting(
                "Velocity could not split that save file.".into(),
            ));
        }
        assets.push(ManifestAsset {
            name,
            size: copied,
            sha256: hash_file(&dest)?,
        });
        remaining -= copied;
        part += 1;
    }
    Ok(ManifestFile {
        path: file.rel.clone(),
        size: file.size,
        sha256: hash,
        assets,
    })
}

struct CollectedFile {
    path: PathBuf,
    rel: String,
    size: u64,
}

fn collect_files(src: &Path) -> Result<Vec<CollectedFile>, CoreError> {
    if src.is_file() {
        return Ok(vec![CollectedFile {
            path: src.to_path_buf(),
            rel: src
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_else(|| "save".into()),
            size: src.metadata()?.len(),
        }]);
    }
    let mut files = Vec::new();
    collect_dir(src, src, 0, &mut files)?;
    files.sort_by(|left, right| left.rel.cmp(&right.rel));
    Ok(files)
}

fn collect_dir(
    root: &Path,
    dir: &Path,
    depth: usize,
    files: &mut Vec<CollectedFile>,
) -> Result<(), CoreError> {
    if depth > MAX_WALK {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        if file_type.is_dir() {
            collect_dir(root, &path, depth + 1, files)?;
        } else if file_type.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            files.push(CollectedFile {
                path,
                rel,
                size: entry.metadata()?.len(),
            });
        }
    }
    Ok(())
}

fn tree_size(path: &Path) -> Result<u64, CoreError> {
    Ok(collect_files(path)?.iter().map(|file| file.size).sum())
}

fn fetch_listing(client: &reqwest::blocking::Client, url: &str) -> Result<CommunityListing, CoreError> {
    let release = fetch_release(client, url)?;
    let manifest = fetch_manifest(client, &release)?;
    match_release_to_manifest(&release, &manifest)?;
    let mut listing = listing_from_manifest(
        &release.html_url,
        &manifest,
        download_sum(&release),
    );
    listing.cover_data_url = fetch_cover(client, &release, &manifest);
    Ok(listing)
}

fn listing_from_manifest(release_url: &str, manifest: &Manifest, downloads: u64) -> CommunityListing {
    CommunityListing {
        id: release_url.to_string(),
        title_id: manifest.title_id.clone(),
        title_name: crate::core::title_catalog::display_name(
            manifest.title_id.as_deref(),
            &manifest.title_name,
        ),
        save_name: manifest.save_name.clone(),
        description: manifest
            .description
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        platform: manifest.platform.clone(),
        seal: manifest.seal.clone(),
        size: manifest.total_size,
        downloads,
        file_count: manifest
            .files
            .iter()
            .map(|file| file.assets.len() as u32)
            .sum::<u32>()
            .saturating_add(1),
        package: manifest.package.clone(),
        release_url: release_url.to_string(),
        issue_url: None,
        cover_data_url: None,
    }
}

fn download_sum(release: &GithubRelease) -> u64 {
    release.assets.iter().map(|asset| asset.download_count).sum()
}

fn fetch_release(client: &reqwest::blocking::Client, url: &str) -> Result<GithubRelease, CoreError> {
    let parsed = parse_release_url(url)?;
    let (owner, repo, tag) = split_release(&parsed)?;
    let api = format!("https://api.github.com/repos/{owner}/{repo}/releases/tags/{tag}");
    let response = client
        .get(&api)
        .header("Accept", "application/vnd.github+json")
        .send()
        .map_err(|_| CoreError::InvalidSetting("Velocity could not reach GitHub.".into()))?;
    if !response.status().is_success() {
        return Err(CoreError::InvalidSetting(
            "That GitHub release could not be read. Use a public release link.".into(),
        ));
    }
    response.json().map_err(|_| {
        CoreError::InvalidSetting("GitHub returned a release Velocity could not read.".into())
    })
}

fn write_cover(src: &Path, kind: &str, share_dir: &Path) -> Result<Option<String>, CoreError> {
    let cover = if kind == "image" {
        src.parent().and_then(library::cover_file_from_dir)
    } else {
        library::cover_file_from_dir(src)
    };
    let Some(cover) = cover else {
        return Ok(None);
    };
    let dest = share_dir.join("cover.png");
    fs::copy(&cover, &dest)?;
    Ok(Some("cover.png".into()))
}

struct GithubWorkflow {
    repo_name: String,
    release_tag: String,
    release_title: String,
    release_notes: String,
    github_new_url: String,
    listing_issue_url: String,
}

fn clean_share_text(value: &str, max: usize) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max)
        .collect()
}

fn apply_share_details(
    inspect: &CommunityInspect,
    details: &ShareDetails,
) -> Result<(CommunityInspect, String), CoreError> {
    let description = clean_share_text(&details.description, MAX_DESCRIPTION);
    if description.is_empty() {
        return Err(CoreError::InvalidSetting(
            "Title a description for this save, such as 100%, Platinum, or what the save contains."
                .into(),
        ));
    }
    let provided = details
        .title_name
        .as_deref()
        .map(|value| clean_share_text(value, MAX_TITLE))
        .filter(|value| !value.is_empty());
    let title_name = if inspect.title_id.is_none() {
        provided.ok_or_else(|| {
            CoreError::InvalidSetting(
                "Type the game title so Community search can find this save.".into(),
            )
        })?
    } else {
        provided.unwrap_or_else(|| inspect.title_name.clone())
    };
    let mut next = inspect.clone();
    next.title_name = title_name;
    Ok((next, description))
}

fn github_workflow(
    inspect: &CommunityInspect,
    description: &str,
    share_dir: &Path,
    over_limit: bool,
) -> GithubWorkflow {
    let title_id = inspect
        .title_id
        .clone()
        .unwrap_or_else(|| "save".into());
    let slug = format!("{}-{}", title_id, inspect.save_name)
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
        .collect::<Vec<_>>()
        .join("-");
    let repo_name = format!("velocity-{slug}");
    let release_tag = format!("velocity-{slug}");
    let release_title = format!("{} · {}", inspect.title_name, description);
    let mut files = Vec::new();
    if let Ok(entries) = fs::read_dir(share_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == "github-release.txt" {
                continue;
            }
            files.push(name);
        }
    }
    files.sort();
    let release_notes = [
        "PlayStation game progression save".to_string(),
        "Account info was removed before this save was prepared.".into(),
        format!("Game: {}", inspect.title_name),
        format!("Title ID: {}", inspect.title_id.as_deref().unwrap_or("unknown")),
        format!("Save: {}", description),
        format!("Folder: {}", inspect.save_name),
        format!("Size: {}", inspect.size),
        String::new(),
        if over_limit {
            "This save is over 2 GB. Upload every prepared file listed below. Keep each GitHub file under the 2 GB limit.".into()
        } else {
            "Upload every prepared file listed below to this public release.".into()
        },
        String::new(),
        "Files:".into(),
        files.iter().map(|name| format!("- {name}")).collect::<Vec<_>>().join("\n"),
        String::new(),
        "The files stay in this GitHub repository. Velocity reads velocity-community.json and rebuilds the original save on download.".into(),
    ]
    .join("\n");
    let github_new_url = format!(
        "https://github.com/new?name={}&description={}",
        urlencoding(&repo_name),
        urlencoding(&format!(
            "PlayStation game progression save for {} ({}): {}",
            inspect.title_name,
            title_id,
            description
        ))
    );
    let listing_body = format!(
        "PlayStation game progression save\n\nGitHub release:\n\nGame: {}\nTitle ID: {}\nDescription: {}\nSave: {}\nPrepared tag: {}\nPrepared title: {}\n",
        inspect.title_name,
        inspect.title_id.as_deref().unwrap_or("unknown"),
        description,
        inspect.save_name,
        release_tag,
        release_title
    );
    let listing_issue_url = format!(
        "https://github.com/InertiaUX/velocity-desktop-releases/issues/new?title={}&body={}",
        urlencoding(&format!(
            "Community save: {} {}",
            inspect.title_name,
            description
        )),
        urlencoding(&listing_body)
    );
    GithubWorkflow {
        repo_name,
        release_tag,
        release_title,
        release_notes,
        github_new_url,
        listing_issue_url,
    }
}

fn fetch_cover(
    client: &reqwest::blocking::Client,
    release: &GithubRelease,
    manifest: &Manifest,
) -> Option<String> {
    let name = manifest.cover.as_deref().unwrap_or("cover.png");
    let asset = release.assets.iter().find(|asset| asset.name == name)?;
    if asset.size == 0 || asset.size > 2 * 1024 * 1024 {
        return None;
    }
    let bytes = client.get(&asset.browser_download_url).send().ok()?.bytes().ok()?;
    library::cover_data_url_from_bytes(&bytes)
}

fn fetch_manifest(
    client: &reqwest::blocking::Client,
    release: &GithubRelease,
) -> Result<Manifest, CoreError> {
    let asset = release
        .assets
        .iter()
        .find(|asset| asset.name == MANIFEST_NAME)
        .ok_or_else(|| {
            CoreError::InvalidSetting(
                "That GitHub release has no velocity-community.json file.".into(),
            )
        })?;
    let bytes = client
        .get(&asset.browser_download_url)
        .send()
        .and_then(|response| {
            if response.status().is_success() {
                response.bytes()
            } else {
                Err(response.error_for_status().unwrap_err())
            }
        })
        .map_err(|_| {
            CoreError::InvalidSetting("Velocity could not download the community manifest.".into())
        })?;
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|_| {
        CoreError::InvalidSetting("The community manifest is not valid.".into())
    })?;
    if manifest.format != "velocity-community" || manifest.version != 1 {
        return Err(CoreError::InvalidSetting(
            "That release is not a Velocity community save.".into(),
        ));
    }
    Ok(manifest)
}

fn match_release_to_manifest(release: &GithubRelease, manifest: &Manifest) -> Result<(), CoreError> {
    let mut needed = vec![MANIFEST_NAME.to_string()];
    for file in &manifest.files {
        for asset in &file.assets {
            needed.push(asset_name(&asset.name)?.to_string());
        }
    }
    for name in &needed {
        let Some(found) = release.assets.iter().find(|asset| asset.name == *name) else {
            return Err(CoreError::InvalidSetting(format!(
                "The GitHub release is missing {name}."
            )));
        };
        if name != MANIFEST_NAME {
            let expected = manifest
                .files
                .iter()
                .flat_map(|file| file.assets.iter())
                .find(|asset| asset.name == *name)
                .map(|asset| asset.size)
                .unwrap_or(0);
            if found.size != expected {
                return Err(CoreError::InvalidSetting(format!(
                    "{name} is a different size than the manifest."
                )));
            }
            if let Some(digest) = found.digest.as_deref() {
                if let Some(hash) = digest.strip_prefix("sha256:") {
                    let expected_hash = manifest
                        .files
                        .iter()
                        .flat_map(|file| file.assets.iter())
                        .find(|asset| asset.name == *name)
                        .map(|asset| asset.sha256.as_str())
                        .unwrap_or("");
                    if !hash.eq_ignore_ascii_case(expected_hash) {
                        return Err(CoreError::InvalidSetting(format!(
                            "{name} does not match the listed hash."
                        )));
                    }
                }
            }
        }
    }
    Ok(())
}

fn remote_release_urls(client: &reqwest::blocking::Client) -> Vec<String> {
    let mut urls = Vec::new();
    if let Ok(response) = client.get(CATALOG_JSON).send() {
        if response.status().is_success() {
            if let Ok(catalog) = response.json::<CatalogFile>() {
                for entry in catalog.listings {
                    if parse_release_url(&entry.release_url).is_ok() {
                        urls.push(entry.release_url);
                    }
                }
            }
        }
    }
    if let Ok(response) = client
        .get(CATALOG_ISSUES)
        .header("Accept", "application/vnd.github+json")
        .send()
    {
        if response.status().is_success() {
            if let Ok(issues) = response.json::<Vec<GithubIssue>>() {
                for issue in issues {
                    if issue.pull_request.is_some() {
                        continue;
                    }
                    if !issue.title.to_lowercase().contains("community save") {
                        continue;
                    }
                    let text = format!("{} {}", issue.title, issue.body.unwrap_or_default());
                    for url in github_urls(&text) {
                        if parse_release_url(&url).is_ok() {
                            urls.push(url);
                        }
                    }
                }
            }
        }
    }
    urls.sort();
    urls.dedup();
    urls
}

pub fn listing_issue_url(listing: &CommunityListing) -> String {
    let title = format!(
        "Community save: {} {}",
        listing.title_id.as_deref().unwrap_or("unknown"),
        listing.save_name
    );
    let body = format!(
        "GitHub release:\n{}\n\nTitle ID: {}\nGame: {}\nDescription: {}\nSave: {}\nSize: {}\nFiles: {}\n",
        listing.release_url,
        listing.title_id.as_deref().unwrap_or("unknown"),
        listing.title_name,
        listing.description.as_deref().unwrap_or(""),
        listing.save_name,
        listing.size,
        listing.file_count
    );
    format!(
        "https://github.com/InertiaUX/velocity-desktop-releases/issues/new?title={}&body={}",
        urlencoding(&title),
        urlencoding(&body)
    )
}

fn urlencoding(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn stored_listings(conn: &Connection) -> Result<Vec<CommunityListing>, CoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, release_url, title_id, title_name, save_name, description, platform, seal, size, downloads, file_count, package
         FROM community_listings
         ORDER BY downloads DESC, title_name COLLATE NOCASE",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(CommunityListing {
            id: row.get(0)?,
            release_url: row.get(1)?,
            title_id: row.get(2)?,
            title_name: row.get(3)?,
            save_name: row.get(4)?,
            description: row.get(5)?,
            platform: row.get(6)?,
            seal: row.get(7)?,
            size: row.get::<_, i64>(8)? as u64,
            downloads: row.get::<_, i64>(9)? as u64,
            file_count: row.get::<_, i64>(10)? as u32,
            package: row.get(11)?,
            issue_url: None,
            cover_data_url: None,
        })
    })?;
    let mut listings = Vec::new();
    for row in rows {
        let mut listing = row?;
        listing.title_name = crate::core::title_catalog::display_name(
            listing.title_id.as_deref(),
            &listing.title_name,
        );
        listings.push(listing);
    }
    Ok(listings)
}

fn upsert_listing(conn: &Connection, listing: &CommunityListing) -> Result<(), CoreError> {
    conn.execute(
        "INSERT INTO community_listings (id, release_url, title_id, title_name, save_name, description, platform, seal, size, downloads, file_count, package)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(id) DO UPDATE SET
            release_url = excluded.release_url,
            title_id = excluded.title_id,
            title_name = excluded.title_name,
            save_name = excluded.save_name,
            description = excluded.description,
            platform = excluded.platform,
            seal = excluded.seal,
            size = excluded.size,
            downloads = excluded.downloads,
            file_count = excluded.file_count,
            package = excluded.package,
            listed_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')",
        params![
            listing.id,
            listing.release_url,
            listing.title_id,
            listing.title_name,
            listing.save_name,
            listing.description,
            listing.platform,
            listing.seal,
            listing.size as i64,
            listing.downloads as i64,
            listing.file_count as i64,
            listing.package,
        ],
    )?;
    Ok(())
}

pub fn parse_release_url(input: &str) -> Result<String, CoreError> {
    let trimmed = input.trim();
    let url = trimmed
        .strip_prefix("http://")
        .map(|rest| format!("https://{rest}"))
        .unwrap_or_else(|| trimmed.to_string());
    let rest = url.strip_prefix("https://github.com/").ok_or_else(|| {
        CoreError::InvalidSetting("Paste a public GitHub release link.".into())
    })?;
    let parts: Vec<&str> = rest.split('/').filter(|part| !part.is_empty()).collect();
    if parts.len() < 5 || parts[2] != "releases" {
        return Err(CoreError::InvalidSetting(
            "Paste a public GitHub release link.".into(),
        ));
    }
    let owner = parts[0];
    let repo = parts[1];
    if !safe_github_name(owner) || !safe_github_name(repo) {
        return Err(CoreError::InvalidSetting(
            "Paste a public GitHub release link.".into(),
        ));
    }
    let tag = if parts[3] == "tag" {
        parts[4..].join("/")
    } else if parts[3] == "download" && parts.len() >= 6 {
        parts[4].to_string()
    } else {
        return Err(CoreError::InvalidSetting(
            "Paste a public GitHub release link.".into(),
        ));
    };
    if tag.is_empty() || tag.contains("..") {
        return Err(CoreError::InvalidSetting(
            "Paste a public GitHub release link.".into(),
        ));
    }
    Ok(format!(
        "https://github.com/{owner}/{repo}/releases/tag/{tag}"
    ))
}

fn split_release(url: &str) -> Result<(String, String, String), CoreError> {
    let rest = url
        .strip_prefix("https://github.com/")
        .ok_or_else(|| CoreError::InvalidSetting("Paste a public GitHub release link.".into()))?;
    let parts: Vec<&str> = rest.split('/').collect();
    if parts.len() < 5 {
        return Err(CoreError::InvalidSetting(
            "Paste a public GitHub release link.".into(),
        ));
    }
    Ok((
        parts[0].into(),
        parts[1].into(),
        parts[4..].join("/"),
    ))
}

fn safe_github_name(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.')
}

fn github_urls(text: &str) -> Vec<String> {
    let mut urls = Vec::new();
    let mut rest = text;
    while let Some(index) = rest.find("https://github.com/") {
        rest = &rest[index..];
        let end = rest
            .find(|ch: char| ch.is_whitespace() || matches!(ch, ')' | '"' | '\'' | '>' | ']'))
            .unwrap_or(rest.len());
        let url = rest[..end].trim_end_matches(['.', ',', ';']);
        urls.push(url.to_string());
        rest = if end >= rest.len() {
            ""
        } else {
            &rest[end..]
        };
    }
    urls
}

fn safe_rel(path: &str) -> Result<PathBuf, CoreError> {
    let path = path.replace('\\', "/");
    if path.is_empty() || path.starts_with('/') || path.contains(':') {
        return Err(CoreError::InvalidSetting(
            "The save package has a path Velocity will not unpack.".into(),
        ));
    }
    let mut out = PathBuf::new();
    for part in path.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err(CoreError::InvalidSetting(
                "The save package has a path Velocity will not unpack.".into(),
            ));
        }
        out.push(part);
    }
    if out.as_os_str().is_empty() {
        return Err(CoreError::InvalidSetting(
            "The save package has a path Velocity will not unpack.".into(),
        ));
    }
    Ok(out)
}

fn asset_name(name: &str) -> Result<&str, CoreError> {
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || name.starts_with('.')
    {
        return Err(CoreError::InvalidSetting(
            "The save package has a file name Velocity will not download.".into(),
        ));
    }
    Ok(name)
}

fn hash_file(path: &Path) -> Result<String, CoreError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(hex_encode(&hasher.finalize()))
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn copy_n(input: &mut File, output: &mut File, mut left: u64) -> Result<u64, CoreError> {
    let mut buf = [0u8; 64 * 1024];
    let mut written = 0u64;
    while left > 0 {
        let want = buf.len().min(left as usize);
        let read = input.read(&mut buf[..want])?;
        if read == 0 {
            break;
        }
        output.write_all(&buf[..read])?;
        written += read as u64;
        left -= read as u64;
    }
    Ok(written)
}

fn download_file(
    session: &DownloadSession,
    client: &reqwest::blocking::Client,
    url: &str,
    dest: &Path,
) -> Result<(), CoreError> {
    if !url.starts_with("https://") {
        return Err(CoreError::InvalidSetting(
            "GitHub download links must use HTTPS.".into(),
        ));
    }
    let mut response = client.get(url).send().map_err(|_| {
        CoreError::InvalidSetting("Velocity could not download a GitHub file.".into())
    })?;
    if !response.status().is_success() {
        return Err(CoreError::InvalidSetting(
            "A GitHub file could not be downloaded.".into(),
        ));
    }
    let mut file = File::create(dest)?;
    let mut buf = [0u8; 64 * 1024];
    loop {
        check_stop(session)?;
        let read = response.read(&mut buf)?;
        if read == 0 {
            break;
        }
        file.write_all(&buf[..read])?;
        if let Ok(mut status) = session.status.lock() {
            status.bytes_received = status.bytes_received.saturating_add(read as u64);
        }
    }
    Ok(())
}

fn http_client(timeout: Duration) -> Result<reqwest::blocking::Client, CoreError> {
    reqwest::blocking::Client::builder()
        .timeout(timeout)
        .user_agent(USER_AGENT)
        .https_only(true)
        .redirect(reqwest::redirect::Policy::limited(8))
        .build()
        .map_err(|_| CoreError::InvalidSetting("Velocity could not start a GitHub request.".into()))
}

fn set_phase(
    session: &DownloadSession,
    phase: &str,
    file: Option<String>,
) -> Result<(), CoreError> {
    let mut status = session.status.lock().map_err(|_| CoreError::Lock)?;
    status.phase = phase.into();
    status.current_file = file;
    Ok(())
}

fn check_stop(session: &DownloadSession) -> Result<(), CoreError> {
    if session.stop.load(Ordering::SeqCst) {
        return Err(CoreError::InvalidSetting(
            "The community download was stopped. The save stays incomplete.".into(),
        ));
    }
    Ok(())
}

fn walk_rebuilt(dir: &Path, found: &mut Vec<PathBuf>) -> Result<(), CoreError> {
    if library::is_save_tree(dir) {
        found.push(dir.to_path_buf());
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            walk_rebuilt(&path, found)?;
        } else if entry.file_type()?.is_file() && library::is_save_image(&path) {
            found.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::db;
    use crate::core::settings::{self, DesktopSettings};
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_dir() -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("velocity-community-{stamp}-{n}"));
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn write_sfo(path: &Path) {
        let keys = b"TITLE\0TITLE_ID\0PARAMS\0";
        let title = b"Community Game\0";
        let title_id = b"sd\0";
        let params = b"xxxxPPSA17221yyyyMINECRAFT\0";
        let key_off = 20 + 48;
        let data_off = key_off + keys.len() as u32;
        let mut out = vec![0u8; data_off as usize];
        out[..4].copy_from_slice(b"\x00PSF");
        out[8..12].copy_from_slice(&key_off.to_le_bytes());
        out[12..16].copy_from_slice(&data_off.to_le_bytes());
        out[16..20].copy_from_slice(&3u32.to_le_bytes());
        let entries = [
            (0u16, title.len() as u32, 0u32),
            (6u16, title_id.len() as u32, title.len() as u32),
            (
                15u16,
                params.len() as u32,
                (title.len() + title_id.len()) as u32,
            ),
        ];
        for (i, (key_rel, data_len, data_rel)) in entries.iter().enumerate() {
            let idx = 20 + i * 16;
            out[idx..idx + 2].copy_from_slice(&key_rel.to_le_bytes());
            out[idx + 3] = 0x02;
            out[idx + 4..idx + 8].copy_from_slice(&data_len.to_le_bytes());
            out[idx + 8..idx + 12].copy_from_slice(&data_rel.to_le_bytes());
        }
        out[key_off as usize..].copy_from_slice(keys);
        out.extend_from_slice(title);
        out.extend_from_slice(title_id);
        out.extend_from_slice(params);
        fs::create_dir_all(path.parent().expect("parent")).expect("sce_sys");
        fs::write(path, out).expect("write sfo");
    }

    fn write_account_sfo(path: &Path) {
        let key = b"ACCOUNT_ID\0";
        let value = [0xefu8, 0xcd, 0xab, 0x89, 0x67, 0x45, 0x23, 0x01];
        let key_off = 20 + 16;
        let data_off = key_off + key.len();
        let mut out = vec![0u8; data_off + value.len()];
        out[..4].copy_from_slice(b"\x00PSF");
        out[8..12].copy_from_slice(&(key_off as u32).to_le_bytes());
        out[12..16].copy_from_slice(&(data_off as u32).to_le_bytes());
        out[16..20].copy_from_slice(&1u32.to_le_bytes());
        out[22..24].copy_from_slice(&0x0004u16.to_le_bytes());
        out[24..28].copy_from_slice(&8u32.to_le_bytes());
        out[28..32].copy_from_slice(&8u32.to_le_bytes());
        out[key_off..key_off + key.len()].copy_from_slice(key);
        out[data_off..].copy_from_slice(&value);
        fs::create_dir_all(path.parent().expect("parent")).expect("sce_sys");
        fs::write(path, out).expect("write account sfo");
    }

    #[test]
    fn parses_github_release_links() {
        let tag = parse_release_url("https://github.com/octo/saves/releases/tag/mc-1").expect("tag");
        assert_eq!(tag, "https://github.com/octo/saves/releases/tag/mc-1");
        let download = parse_release_url(
            "https://github.com/octo/saves/releases/download/mc-1/velocity-community.json",
        )
        .expect("download");
        assert_eq!(download, tag);
        assert!(parse_release_url("https://example.com/save").is_err());
        assert!(parse_release_url("https://github.com/octo/saves").is_err());
    }

    #[test]
    fn rejects_path_tricks() {
        assert!(safe_rel("sce_sys/param.sfo").is_ok());
        assert!(safe_rel("../escape").is_err());
        assert!(safe_rel("/tmp/save").is_err());
        assert!(asset_name("../x").is_err());
        assert!(asset_name("save.zip").is_ok());
    }

    #[test]
    fn packs_a_small_save_as_one_archive() {
        let root = temp_dir();
        let save = root.join("slot");
        write_sfo(&save.join("sce_sys").join("param.sfo"));
        fs::write(save.join("savedata.bin"), b"hello-save").expect("payload");
        let inspect = inspect_save(save.to_str().expect("path")).expect("inspect");
        assert_eq!(inspect.title_id.as_deref(), Some("PPSA17221"));
        let data = temp_dir();
        let packed = prepare_share(
            &data,
            save.to_str().expect("path"),
            ShareDetails {
                title_name: None,
                description: "Platinum".into(),
            },
        )
        .expect("pack");
        assert!(!packed.over_limit);
        assert!(packed.files.iter().any(|file| file.name == MANIFEST_NAME));
        assert!(packed.files.iter().any(|file| file.name == ARCHIVE_NAME));
        let manifest: Manifest = serde_json::from_slice(
            &fs::read(Path::new(&packed.share_dir).join(MANIFEST_NAME)).expect("manifest"),
        )
        .expect("json");
        assert_eq!(manifest.package, "archive");
        assert_eq!(manifest.description.as_deref(), Some("Platinum"));
        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_dir_all(data);
    }

    #[test]
    fn prepare_strips_account_info_from_the_share_copy() {
        let root = temp_dir();
        let save = root.join("slot");
        write_account_sfo(&save.join("sce_sys").join("param.sfo"));
        fs::write(save.join("savedata.bin"), b"hello-save").expect("payload");
        let inspect = inspect_save(save.to_str().expect("path")).expect("inspect");
        assert!(inspect.account_present);
        assert!(inspect.share_ready);
        let data = temp_dir();
        let packed = prepare_share(
            &data,
            save.to_str().expect("path"),
            ShareDetails {
                title_name: Some("Minecraft".into()),
                description: "Platinum".into(),
            },
        )
        .expect("pack");
        let original = fs::read(save.join("sce_sys").join("param.sfo")).expect("original");
        assert!(sfo::account_id_present(&original));
        let zip_path = Path::new(&packed.share_dir).join(ARCHIVE_NAME);
        let file = File::open(&zip_path).expect("zip");
        let mut archive = ZipArchive::new(file).expect("archive");
        let mut entry = archive.by_name("sce_sys/param.sfo").expect("sfo");
        let mut packed_sfo = Vec::new();
        entry.read_to_end(&mut packed_sfo).expect("read sfo");
        assert!(!sfo::account_id_present(&packed_sfo));
        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_dir_all(data);
    }

    #[test]
    fn prepare_rejects_an_encrypted_save() {
        let root = temp_dir();
        let image = root.join("sdimg_SAVE");
        fs::write(&image, vec![0x02u8; 2048]).expect("image");
        let inspect = inspect_save(image.to_str().expect("path")).expect("inspect");
        assert!(!inspect.share_ready);
        let data = temp_dir();
        let err = prepare_share(
            &data,
            image.to_str().expect("path"),
            ShareDetails {
                title_name: Some("Minecraft".into()),
                description: "Platinum".into(),
            },
        )
        .expect_err("encrypted");
        assert!(err.to_string().contains("Decrypt"));
        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_dir_all(data);
    }

    #[test]
    fn splits_files_over_the_github_limit_and_rebuilds() {
        let root = temp_dir();
        let save = root.join("slot");
        write_sfo(&save.join("sce_sys").join("param.sfo"));
        fs::write(save.join("world.bin"), vec![7u8; 40]).expect("payload");
        let data = temp_dir();
        let packed = prepare_share_with_limit(
            &data,
            save.to_str().expect("path"),
            ShareDetails {
                title_name: None,
                description: "100%".into(),
            },
            16,
        )
        .expect("pack");
        assert!(packed.over_limit);
        let share = PathBuf::from(&packed.share_dir);
        let manifest: Manifest =
            serde_json::from_slice(&fs::read(share.join(MANIFEST_NAME)).expect("manifest"))
                .expect("json");
        assert_eq!(manifest.package, "files");
        assert!(manifest.files.iter().any(|file| file.assets.len() > 1));
        let parts = temp_dir();
        for file in &manifest.files {
            for asset in &file.assets {
                fs::copy(share.join(&asset.name), parts.join(&asset.name)).expect("copy part");
            }
        }
        let rebuilt = temp_dir();
        let dest = rebuild_save(&parts, &rebuilt, &manifest).expect("rebuild");
        confirm_playstation_save(&dest).expect("save");
        assert_eq!(fs::read(dest.join("world.bin")).expect("world"), vec![7u8; 40]);
        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_dir_all(data);
        let _ = fs::remove_dir_all(parts);
        let _ = fs::remove_dir_all(rebuilt);
    }

    #[test]
    fn prepare_requires_game_title_when_ppsa_is_missing() {
        let root = temp_dir();
        let save = root.join("slot");
        fs::create_dir_all(save.join("sce_sys")).expect("sce_sys");
        fs::write(save.join("savedata.bin"), b"hello-save").expect("payload");
        let inspect = inspect_save(save.to_str().expect("path")).expect("inspect");
        assert!(inspect.title_id.is_none());
        let data = temp_dir();
        let err = prepare_share(
            &data,
            save.to_str().expect("path"),
            ShareDetails {
                title_name: None,
                description: "All trophies".into(),
            },
        )
        .expect_err("title");
        assert!(err.to_string().contains("game title"));
        let packed = prepare_share(
            &data,
            save.to_str().expect("path"),
            ShareDetails {
                title_name: Some("Minecraft".into()),
                description: "All trophies".into(),
            },
        )
        .expect("pack");
        let manifest: Manifest = serde_json::from_slice(
            &fs::read(Path::new(&packed.share_dir).join(MANIFEST_NAME)).expect("manifest"),
        )
        .expect("json");
        assert_eq!(manifest.title_name, "Minecraft");
        assert_eq!(manifest.description.as_deref(), Some("All trophies"));
        assert!(packed.release_notes.contains("All trophies"));
        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_dir_all(data);
    }

    #[test]
    fn inspect_rejects_a_plain_file() {
        let root = temp_dir();
        let file = root.join("notes.txt");
        fs::write(&file, b"hello").expect("file");
        let err = inspect_save(file.to_str().expect("path")).expect_err("reject");
        assert!(err.to_string().contains("not a PlayStation save"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn listings_round_trip() {
        let conn = rusqlite::Connection::open_in_memory().expect("sqlite");
        db::migrate(&conn).expect("migrate");
        settings::update(
            &conn,
            DesktopSettings {
                library_path: Some(std::env::temp_dir().to_string_lossy().into_owned()),
                ..DesktopSettings::default()
            },
        )
        .expect("settings");
        let listing = CommunityListing {
            id: "https://github.com/octo/saves/releases/tag/mc-1".into(),
            title_id: Some("PPSA17221".into()),
            title_name: "Minecraft".into(),
            save_name: "world".into(),
            description: Some("Platinum".into()),
            platform: Some("ps5".into()),
            seal: Some("decrypted".into()),
            size: 100,
            downloads: 4,
            file_count: 2,
            package: "archive".into(),
            release_url: "https://github.com/octo/saves/releases/tag/mc-1".into(),
            issue_url: None,
            cover_data_url: None,
        };
        upsert_listing(&conn, &listing).expect("upsert");
        let listed = stored_listings(&conn).expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].title_id.as_deref(), Some("PPSA17221"));
        assert_eq!(listed[0].description.as_deref(), Some("Platinum"));
        assert_eq!(listed[0].downloads, 4);
    }
}
