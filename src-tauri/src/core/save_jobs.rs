//! Run one save job at a time.
//!
//! A Velocity manager on the local network runs the job when it is answering.
//! A save listed from that manager stays on the manager. A library file can
//! still go to the Velocity API when no manager answers. The API hands back a
//! one-time read token. No submit token is stored.

use std::fs;
use std::io::{Read, Write};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::consoles;
use super::db;
use super::net::allowed_address;
use super::probe;
use super::settings;
use super::sfo;
use crate::error::CoreError;

const MAX_BYTES: u64 = 512 * 1024 * 1024;
const API_WAIT: Duration = Duration::from_secs(10 * 60);
const QUEUE_WAIT: &str = "Waiting for the API for your turn in the queue.";
const WORKING: &str = "Velocity is working on the save.";
#[cfg(test)]
const OUTPUT_ORDER: &[&str] = &[
    "save-image",
    "save-tree",
    "inspect-report",
    "validate-report",
    "transform-report",
];

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveJobRequest {
    pub save_id: String,
    pub path: String,
    pub source: String,
    pub platform: Option<String>,
    pub title_name: String,
    pub save_name: String,
    pub operation: String,
    pub account_id: Option<String>,
    pub title_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveJob {
    pub id: i64,
    pub operation: String,
    pub save_id: String,
    pub save_name: String,
    pub title_name: String,
    pub route: String,
    pub phase: String,
    pub state: String,
    pub error: Option<String>,
    pub summary: Option<String>,
    pub output_path: Option<String>,
}

struct FinishedJob {
    summary: String,
    output_path: Option<String>,
}

pub struct SaveJobRuntime {
    db_path: PathBuf,
    gate: Mutex<()>,
    stop: Mutex<Option<(i64, Arc<AtomicBool>)>>,
    /// Dropped without joining so cancel does not freeze the window.
    _worker: Mutex<Option<JoinHandle<()>>>,
}

impl SaveJobRuntime {
    pub fn new(db_path: PathBuf) -> Self {
        Self {
            db_path,
            gate: Mutex::new(()),
            stop: Mutex::new(None),
            _worker: Mutex::new(None),
        }
    }

    pub fn start(&self, conn: &Connection, request: SaveJobRequest) -> Result<SaveJob, String> {
        let _guard = self.gate.lock().map_err(|_| "Desktop core is busy.")?;
        validate_request(&request)?;
        if active_count(conn)? > 0 {
            return Err("A save job is already running. Wait for it to finish.".into());
        }
        let id = insert_job(conn, &request)?;
        let stop = Arc::new(AtomicBool::new(false));
        if let Ok(mut slot) = self.stop.lock() {
            *slot = Some((id, stop.clone()));
        }
        let db_path = self.db_path.clone();
        let handle = thread::spawn(move || {
            let outcome = execute(&request, &db_path, id, &stop);
            finish(&db_path, id, outcome, &stop);
        });
        if let Ok(mut worker) = self._worker.lock() {
            *worker = Some(handle);
        }
        load_job(conn, id).map_err(|err| err.to_string())
    }

    pub fn cancel(&self, id: i64) -> Result<(), String> {
        let slot = self.stop.lock().map_err(|_| "Desktop core is busy.")?;
        if let Some((running, stop)) = slot.as_ref() {
            if *running == id {
                stop.store(true, Ordering::SeqCst);
            }
        }
        Ok(())
    }
}

pub fn list(conn: &Connection) -> Result<Vec<SaveJob>, CoreError> {
    let mut stmt = conn.prepare(
        "
        SELECT id, operation, save_id, save_name, title_name, route, phase, state, error, summary, output_path
        FROM save_jobs
        ORDER BY id DESC
        LIMIT 40
        ",
    )?;
    let rows = stmt.query_map([], read_job)?;
    let mut jobs = Vec::new();
    for row in rows {
        jobs.push(row?);
    }
    Ok(jobs)
}

pub fn active_count(conn: &Connection) -> Result<u32, CoreError> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM save_jobs WHERE state = 'running'",
        [],
        |row| row.get(0),
    )?;
    Ok(count as u32)
}

fn validate_request(request: &SaveJobRequest) -> Result<(), String> {
    if operation_label(&request.operation).is_none() {
        return Err("Choose inspect, validate, decrypt, encrypt, re-sign, or change region.".into());
    }
    if request.operation == "resign" && clean_account(request.account_id.as_deref()).is_none() {
        return Err("Enter the account ID for re-sign.".into());
    }
    if request.operation == "reregion" {
        let title = request.title_id.as_deref().unwrap_or("").trim();
        if !sfo::looks_like_title_id(title) {
            return Err("Enter the new title ID, such as PPSA01234.".into());
        }
    }
    if request.save_id.trim().is_empty() {
        return Err("Choose a save first.".into());
    }
    Ok(())
}

fn clean_account(value: Option<&str>) -> Option<String> {
    let value = value.unwrap_or("").trim();
    if value.is_empty() || value.len() > 32 {
        return None;
    }
    if value
        .chars()
        .all(|ch| ch.is_ascii_hexdigit() || ch.is_ascii_digit())
    {
        Some(value.to_string())
    } else {
        None
    }
}

fn operation_label(operation: &str) -> Option<&'static str> {
    Some(match operation {
        "inspect" => "Inspect",
        "validate" => "Validate",
        "decrypt" => "Decrypt",
        "encrypt" => "Encrypt",
        "resign" => "Re-sign",
        "reregion" => "Change region",
        _ => return None,
    })
}

fn insert_job(conn: &Connection, request: &SaveJobRequest) -> Result<i64, String> {
    conn.execute(
        "
        INSERT INTO save_jobs (operation, save_id, save_name, title_name, route, phase, state)
        VALUES (?1, ?2, ?3, ?4, 'pending', 'Starting the job', 'running')
        ",
        params![
            request.operation,
            request.save_id,
            clip(&request.save_name, 120),
            clip(&request.title_name, 120),
        ],
    )
    .map_err(|err| err.to_string())?;
    Ok(conn.last_insert_rowid())
}

fn clip(value: &str, max: usize) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return "Save".into();
    }
    trimmed.chars().take(max).collect()
}

fn load_job(conn: &Connection, id: i64) -> Result<SaveJob, CoreError> {
    conn.query_row(
        "
        SELECT id, operation, save_id, save_name, title_name, route, phase, state, error, summary, output_path
        FROM save_jobs WHERE id = ?1
        ",
        [id],
        read_job,
    )
    .optional()?
    .ok_or_else(|| CoreError::InvalidSetting("The save job was not saved.".into()))
}

fn read_job(row: &rusqlite::Row<'_>) -> rusqlite::Result<SaveJob> {
    Ok(SaveJob {
        id: row.get(0)?,
        operation: row.get(1)?,
        save_id: row.get(2)?,
        save_name: row.get(3)?,
        title_name: row.get(4)?,
        route: row.get(5)?,
        phase: row.get(6)?,
        state: row.get(7)?,
        error: row.get(8)?,
        summary: row.get(9)?,
        output_path: row.get(10)?,
    })
}

fn note(db_path: &Path, id: i64, route: &str, phase: &str) {
    let Ok(conn) = db::open(db_path) else {
        return;
    };
    let _ = conn.execute(
        "UPDATE save_jobs SET route = ?1, phase = ?2 WHERE id = ?3 AND state = 'running'",
        params![route, phase, id],
    );
}

fn finish(db_path: &Path, id: i64, outcome: Result<FinishedJob, String>, stop: &AtomicBool) {
    let Ok(conn) = db::open(db_path) else {
        return;
    };
    if stop.load(Ordering::SeqCst) {
        let _ = conn.execute(
            "UPDATE save_jobs SET state = 'cancelled', phase = 'Cancelled', error = NULL WHERE id = ?1 AND state = 'running'",
            [id],
        );
        return;
    }
    match outcome {
        Ok(done) => {
            let _ = conn.execute(
                "UPDATE save_jobs SET state = 'completed', phase = ?1, summary = ?1, error = NULL, output_path = ?2 WHERE id = ?3 AND state = 'running'",
                params![done.summary, done.output_path, id],
            );
        }
        Err(message) if message == "cancelled" => {
            let _ = conn.execute(
                "UPDATE save_jobs SET state = 'cancelled', phase = 'Cancelled', error = NULL WHERE id = ?1 AND state = 'running'",
                [id],
            );
        }
        Err(message) => {
            super::debug_log::error("save_jobs", &format!("job {id} failed: {message}"));
            super::issue_reports::report_save_job_failure(db_path, id, &message);
            let _ = conn.execute(
                "UPDATE save_jobs SET state = 'failed', phase = ?1, error = ?1 WHERE id = ?2 AND state = 'running'",
                params![message, id],
            );
        }
    }
}

pub(crate) fn resign_steps(encrypted: bool) -> &'static [&'static str] {
    if encrypted {
        &["resign"]
    } else {
        &["encrypt", "resign", "decrypt"]
    }
}

fn run_resign(
    request: &SaveJobRequest,
    db_path: &Path,
    id: i64,
    stop: &AtomicBool,
) -> Result<FinishedJob, String> {
    let conn = db::open(db_path).map_err(|err| err.to_string())?;
    let api_url = settings::pairing_api_url(&conn).map_err(|err| err.to_string())?;
    let library = settings::load(&conn)
        .map_err(|err| err.to_string())?
        .library_path;
    drop(conn);
    let source = library_save_path(request, &library)?;
    let encrypted = sealed_image(&source);
    if !encrypted && param_sfo_path(&source).is_none() {
        return Err("Re-sign needs a decrypted save folder or an encrypted save.".into());
    }
    let steps = resign_steps(encrypted);
    let mut current: Option<PathBuf> = None;
    for (index, step) in steps.iter().enumerate() {
        if stop.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        let mut job = request.clone();
        job.operation = (*step).to_string();
        if *step != "resign" {
            job.account_id = None;
        }
        let done = if *step == "encrypt" {
            note(db_path, id, "api", "Encrypting the save before re-sign.");
            submit_api(&job, &library, &api_url, db_path, id, stop, "Encrypt")?
        } else {
            let file = if let Some(path) = current.as_ref() {
                path.clone()
            } else {
                source.clone()
            };
            let phase = if *step == "decrypt" {
                "Decrypting the re-signed save."
            } else {
                "Re-signing the encrypted save."
            };
            note(db_path, id, "api", phase);
            run_api_job(&api_url, &file, &job, db_path, id, stop, operation_label(step).unwrap_or("Re-sign"))?
        };
        let path = done
            .output_path
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("{} finished, but the result did not come back.", operation_label(step).unwrap_or("Re-sign")))?;
        if index + 1 == steps.len() {
            return Ok(FinishedJob {
                summary: "Re-sign finished.".into(),
                output_path: Some(path),
            });
        }
        let kept = if *step == "encrypt" {
            "encrypted-before-resign.bin"
        } else {
            "resigned.bin"
        };
        current = Some(keep_result(db_path, id, &path, kept)?);
    }
    Err("Re-sign did not finish.".into())
}

fn keep_result(db_path: &Path, id: i64, source: &str, name: &str) -> Result<PathBuf, String> {
    let parent = db_path
        .parent()
        .ok_or_else(|| "The finished file could not be kept.".to_string())?;
    let dir = parent.join("job-results").join(id.to_string());
    fs::create_dir_all(&dir).map_err(|_| "The finished file could not be kept.".to_string())?;
    let dest = dir.join(name);
    fs::copy(source, &dest).map_err(|_| "The finished file could not be kept.".to_string())?;
    Ok(dest)
}

fn rewrite_open_save(request: &SaveJobRequest, db_path: &Path) -> Result<FinishedJob, String> {
    let conn = db::open(db_path).map_err(|err| err.to_string())?;
    let library = settings::load(&conn)
        .map_err(|err| err.to_string())?
        .library_path;
    drop(conn);
    let path = library_save_path(request, &library)?;
    if sealed_image(&path) {
        return Err(if request.operation == "resign" {
            "Decrypt this save before re-signing.".into()
        } else {
            "Decrypt this save before changing its region.".into()
        });
    }
    let sfo_path = param_sfo_path(&path).ok_or_else(|| {
        format!("PARAM.SFO not found in {}.", path.display())
    })?;
    let mut bytes = fs::read(&sfo_path).map_err(|_| "PARAM.SFO could not be read.".to_string())?;
    if request.operation == "resign" {
        let account = clean_account(request.account_id.as_deref())
            .ok_or_else(|| "Enter the account ID for re-sign.".to_string())?;
        sfo::patch_account_id(&mut bytes, &account)?;
    } else {
        let title = request.title_id.as_deref().unwrap_or("").trim();
        if !sfo::looks_like_title_id(title) {
            return Err("Enter the new title ID, such as PPSA01234.".into());
        }
        sfo::patch_text(&mut bytes, "TITLE_ID", title)?;
    }
    let backup = sfo_path.with_file_name("param.sfo.bak");
    if !backup.exists() {
        fs::copy(&sfo_path, &backup).map_err(|_| "PARAM.SFO could not be backed up.".to_string())?;
    }
    fs::write(&sfo_path, &bytes).map_err(|_| "PARAM.SFO could not be saved.".to_string())?;
    let summary = if request.operation == "resign" {
        "Re-sign finished."
    } else {
        "Change region finished."
    };
    Ok(FinishedJob {
        summary: summary.into(),
        output_path: Some(sfo_path.to_string_lossy().into_owned()),
    })
}

fn library_save_path(request: &SaveJobRequest, library: &Option<String>) -> Result<PathBuf, String> {
    let Some(library) = library.as_deref().filter(|value| !value.is_empty()) else {
        return Err("Choose a library folder before running a job on a saved file.".into());
    };
    let root = Path::new(library)
        .canonicalize()
        .map_err(|_| "The library folder could not be opened.".to_string())?;
    let candidate = Path::new(&request.path)
        .canonicalize()
        .map_err(|_| "That save could not be opened.".to_string())?;
    if !candidate.starts_with(&root) {
        return Err("That save is not in the library folder.".into());
    }
    Ok(candidate)
}

fn sealed_image(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    if !meta.is_file() || meta.len() < 2048 {
        return false;
    }
    let mut byte = [0u8; 1];
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    file.read_exact(&mut byte).is_ok() && (byte[0] == 0x01 || byte[0] == 0x02)
}

fn param_sfo_path(path: &Path) -> Option<PathBuf> {
    if path.is_file() {
        let name = path.file_name()?.to_string_lossy();
        return name.eq_ignore_ascii_case("param.sfo").then(|| path.to_path_buf());
    }
    let direct = [path.join("sce_sys").join("param.sfo"), path.join("param.sfo")];
    if let Some(found) = direct.into_iter().find(|candidate| candidate.is_file()) {
        return Some(found);
    }
    let entries = fs::read_dir(path).ok()?;
    for entry in entries.flatten() {
        let child = entry.path();
        if !child.is_dir() {
            continue;
        }
        let nested = child.join("sce_sys").join("param.sfo");
        if nested.is_file() {
            return Some(nested);
        }
    }
    None
}

fn execute(
    request: &SaveJobRequest,
    db_path: &Path,
    id: i64,
    stop: &AtomicBool,
) -> Result<FinishedJob, String> {
    if stop.load(Ordering::SeqCst) {
        return Err("cancelled".into());
    }
    if request.operation == "reregion" && !request.save_id.starts_with("manager:") {
        note(db_path, id, "local", "Updating the open save.");
        return rewrite_open_save(request, db_path);
    }
    if request.operation == "resign" && !request.save_id.starts_with("manager:") {
        return run_resign(request, db_path, id, stop);
    }
    let conn = db::open(db_path).map_err(|err| err.to_string())?;
    let api_url = settings::pairing_api_url(&conn).map_err(|err| err.to_string())?;
    let library = settings::load(&conn)
        .map_err(|err| err.to_string())?
        .library_path;
    let managers = manager_targets(&conn)?;
    drop(conn);
    let label = operation_label(&request.operation).unwrap_or("Job");
    if request.save_id.starts_with("manager:") {
        return run_catalog_job(request, &managers, db_path, id, stop, label);
    }
    let mut unreachable = None;
    for target in managers {
        if stop.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        note(
            db_path,
            id,
            "manager",
            "Sending the save to the Velocity manager on your network.",
        );
        match run_manager_upload(target.1, target.2, request, &library, db_path, id, stop) {
            ManagerAttempt::Done(done) => return Ok(done),
            ManagerAttempt::Rejected(message) => return Err(message),
            ManagerAttempt::Unreachable(message) => unreachable = Some(message),
        }
    }
    let _ = unreachable;
    submit_api(request, &library, &api_url, db_path, id, stop, label)
}

fn run_catalog_job(
    request: &SaveJobRequest,
    managers: &[(String, Ipv4Addr, u16)],
    db_path: &Path,
    id: i64,
    stop: &AtomicBool,
    label: &str,
) -> Result<FinishedJob, String> {
    note(db_path, id, "manager", "Running the job on your network.");
    let Some(save_id) = catalog_save_id(&request.save_id) else {
        return Err("That console save could not be opened.".into());
    };
    let Some(target) = managers.iter().find(|item| item.0 == request.source) else {
        return Err(catalog_manager_missing(&request.source));
    };
    match run_manager_job(
        target.1,
        target.2,
        &request.operation,
        save_id,
        request,
        db_path,
        id,
        stop,
        label,
    ) {
        ManagerAttempt::Done(done) => Ok(done),
        ManagerAttempt::Rejected(message) => Err(message),
        ManagerAttempt::Unreachable(_) => Err(format!(
            "The Velocity manager at {} did not answer.",
            request.source
        )),
    }
}

fn catalog_manager_missing(source: &str) -> String {
    let source = source.trim();
    if source.is_empty() {
        "That console save needs its Velocity manager to be answering.".into()
    } else {
        format!("The Velocity manager at {source} is not answering.")
    }
}

fn submit_api(
    request: &SaveJobRequest,
    library: &Option<String>,
    api_url: &str,
    db_path: &Path,
    id: i64,
    stop: &AtomicBool,
    label: &str,
) -> Result<FinishedJob, String> {
    note(db_path, id, "api", QUEUE_WAIT);
    let file = payload_for_request(request, library)?;
    let result = run_api_job(api_url, &file, request, db_path, id, stop, label);
    discard_staging(&file);
    result
}

enum ManagerAttempt {
    Done(FinishedJob),
    Rejected(String),
    Unreachable(String),
}

fn manager_candidates(conn: &Connection) -> Result<Vec<(String, Ipv4Addr, u16)>, String> {
    let consoles = consoles::list_all(conn).map_err(|err| err.to_string())?;
    let mut targets = Vec::new();
    for console in consoles {
        if console.kind == "playstation" || !console.engine_running {
            continue;
        }
        let Ok(ip) = console.address.parse::<Ipv4Addr>() else {
            continue;
        };
        if !allowed_address(ip) || console.port == 0 {
            continue;
        }
        targets.push((format!("{}:{}", console.address, console.port), ip, console.port));
    }
    Ok(targets)
}

fn manager_targets(conn: &Connection) -> Result<Vec<(String, Ipv4Addr, u16)>, String> {
    let mut targets = Vec::new();
    for (source, ip, port) in manager_candidates(conn)? {
        if probe::probe_manager(ip, port, Duration::from_millis(700)).is_err() {
            continue;
        }
        targets.push((source, ip, port));
    }
    Ok(targets)
}

fn catalog_save_id(id: &str) -> Option<&str> {
    let rest = id.strip_prefix("manager:")?;
    let (_, save_id) = rest.split_once(':')?;
    if save_id.is_empty() { None } else { Some(save_id) }
}

fn payload_for_request(request: &SaveJobRequest, library: &Option<String>) -> Result<PathBuf, String> {
    if request.save_id.starts_with("manager:") {
        return Err("That console save needs a Velocity manager on your network.".into());
    }
    let Some(library) = library.as_deref().filter(|value| !value.is_empty()) else {
        return Err("Choose a library folder before running a job on a saved file.".into());
    };
    let root = Path::new(library)
        .canonicalize()
        .map_err(|_| "The library folder could not be opened.".to_string())?;
    let candidate = Path::new(&request.path)
        .canonicalize()
        .map_err(|_| "That save could not be opened.".to_string())?;
    if !candidate.starts_with(&root) {
        return Err("That save is not in the library folder.".into());
    }
    if request.operation == "encrypt" {
        return encrypt_payload(&candidate, &root);
    }
    choose_payload(&candidate)
}

pub(crate) fn choose_payload(path: &Path) -> Result<PathBuf, String> {
    if path.is_file() {
        return size_ok(path);
    }
    if !path.is_dir() {
        return Err("That save could not be opened.".into());
    }
    let mut best: Option<(u64, PathBuf)> = None;
    let mut sfo: Option<PathBuf> = None;
    consider_dir(path, &mut best, &mut sfo)?;
    if let Some(nested) = path.join("sce_sys").is_dir().then(|| path.join("sce_sys")) {
        consider_dir(&nested, &mut best, &mut sfo)?;
    }
    if let Some((_, file)) = best {
        return size_ok(&file);
    }
    if let Some(file) = sfo {
        return size_ok(&file);
    }
    Err("That save does not contain a file Velocity can send.".into())
}

fn consider_dir(dir: &Path, best: &mut Option<(u64, PathBuf)>, sfo: &mut Option<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|_| "That save could not be opened.".to_string())?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name == "param.sfo" || name == "param.sfo.bak" {
            if sfo.is_none() && name == "param.sfo" {
                *sfo = Some(path);
            }
            continue;
        }
        if !is_image_name(&name) {
            continue;
        }
        let len = path.metadata().map(|meta| meta.len()).unwrap_or(0);
        if name.ends_with(".bin") && (len == 32 || len == 96) {
            continue;
        }
        if best.as_ref().map(|(size, _)| len > *size).unwrap_or(true) {
            *best = Some((len, path));
        }
    }
    Ok(())
}

fn is_image_name(name: &str) -> bool {
    if name.ends_with(".bin") && (name.contains("key") || name.len() < 8) {
        return name.starts_with("sdimg_") || name.ends_with(".sdimg");
    }
    name.starts_with("sdimg_") || name.ends_with(".bin") || name == "ps5image" || name.ends_with(".sdimg")
}

fn size_ok(path: &Path) -> Result<PathBuf, String> {
    let len = path
        .metadata()
        .map_err(|_| "That save could not be opened.".to_string())?
        .len();
    if len == 0 {
        return Err("That save file is empty.".into());
    }
    if len > MAX_BYTES {
        return Err("That save is too large to send.".into());
    }
    Ok(path.to_path_buf())
}

const ENCRYPT_SIDECARS: &[&str] = &[
    "PS5IMAGE",
    "PS5KEY",
    "PS5PARAM_SIZE",
    "vty.json",
    "chives.json",
];

fn encrypt_payload(path: &Path, library: &Path) -> Result<PathBuf, String> {
    let save_folder = if path.is_file() {
        if sealed_image(path) {
            return size_ok(path);
        }
        let is_decrypted_image = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("decrypted"));
        if !is_decrypted_image {
            return Err("Encrypt needs a decrypted save folder or a .decrypted file with its save metadata.".into());
        }
        path.parent()
            .ok_or_else(|| "That decrypted save could not be opened.".to_string())?
    } else {
        path
    };
    let sfo = param_sfo_path(save_folder)
        .ok_or_else(|| "That folder does not contain PARAM.SFO for a decrypted save.".to_string())?;
    let tree = save_tree_root(&sfo);
    if !tree.starts_with(library) {
        return Err("That save is not in the library folder.".into());
    }
    let mut extras: Vec<(String, PathBuf)> = Vec::new();
    for name in ENCRYPT_SIDECARS {
        if tree.join(name).is_file() {
            continue;
        }
        if let Some(found) = sidecar_beside(&tree, library, name) {
            extras.push((name.to_string(), found));
        }
    }
    if sidecar_path(&tree, &extras, "PS5IMAGE").is_none() {
        return Err("Encrypt needs the original image next to this save. Decrypt it on the console first.".into());
    }
    let vty = sidecar_path(&tree, &extras, "vty.json");
    let chives = sidecar_path(&tree, &extras, "chives.json");
    match (vty, chives) {
        (None, None) => {
            return Err("Encrypt needs the image details next to this save. Decrypt it on the console first.".into());
        }
        // Engines up to v0.4.4 only read chives.json; the same geometry is sent under both names.
        (Some(vty), None) => extras.push(("chives.json".into(), vty)),
        _ => {}
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dest = std::env::temp_dir().join(format!("velocity-encrypt-{}-{stamp}.zip", std::process::id()));
    write_store_zip(&dest, &tree, &extras)?;
    match size_ok(&dest) {
        Ok(path) => Ok(path),
        Err(err) => {
            discard_staging(&dest);
            Err(err)
        }
    }
}

fn save_tree_root(sfo: &Path) -> PathBuf {
    let parent = sfo.parent().unwrap_or(sfo);
    if parent
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("sce_sys"))
    {
        parent.parent().unwrap_or(parent).to_path_buf()
    } else {
        parent.to_path_buf()
    }
}

fn sidecar_beside(tree: &Path, library: &Path, name: &str) -> Option<PathBuf> {
    let parent = tree.parent()?;
    if !parent.starts_with(library) {
        return None;
    }
    let candidate = parent.join(name);
    candidate.is_file().then_some(candidate)
}

fn sidecar_path(tree: &Path, extras: &[(String, PathBuf)], name: &str) -> Option<PathBuf> {
    let direct = tree.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    extras
        .iter()
        .find(|(entry, _)| entry.eq_ignore_ascii_case(name))
        .map(|(_, path)| path.clone())
}

fn discard_staging(path: &Path) {
    let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
        return;
    };
    if name.starts_with("velocity-encrypt-") && name.ends_with(".zip") {
        let _ = fs::remove_file(path);
    }
}

fn write_store_zip(dest: &Path, tree: &Path, extras: &[(String, PathBuf)]) -> Result<(), String> {
    let mut files = Vec::new();
    collect_tree(tree, tree, &mut files, 0)?;
    for (name, extra) in extras {
        if files.iter().any(|(existing, _)| existing.eq_ignore_ascii_case(name)) {
            continue;
        }
        files.push((name.clone(), extra.clone()));
    }
    if files.is_empty() {
        return Err("That save folder is empty.".into());
    }
    if files.len() > 256 {
        return Err("That save has too many files to send.".into());
    }
    let mut out = fs::File::create(dest).map_err(|_| "That save could not be packed.".to_string())?;
    let mut entries = Vec::new();
    let mut offset: u32 = 0;
    for (name, path) in &files {
        if name.len() > 200 {
            let _ = fs::remove_file(dest);
            return Err("That save could not be packed.".into());
        }
        let bytes = fs::read(path).map_err(|_| "That save could not be opened.".to_string())?;
        if bytes.len() > u32::MAX as usize {
            let _ = fs::remove_file(dest);
            return Err("That save is too large to send.".into());
        }
        let crc = crc32(&bytes);
        let size = bytes.len() as u32;
        let local = local_header(name, crc, size);
        out.write_all(&local)
            .and_then(|_| out.write_all(&bytes))
            .map_err(|_| "That save could not be packed.".to_string())?;
        entries.push((name.clone(), crc, size, offset));
        offset = offset
            .checked_add(local.len() as u32)
            .and_then(|value| value.checked_add(size))
            .ok_or_else(|| "That save is too large to send.".to_string())?;
    }
    let cd_start = offset;
    for (name, crc, size, local_at) in &entries {
        let header = central_header(name, *crc, *size, *local_at);
        out.write_all(&header)
            .map_err(|_| "That save could not be packed.".to_string())?;
        offset = offset
            .checked_add(header.len() as u32)
            .ok_or_else(|| "That save is too large to send.".to_string())?;
    }
    let cd_size = offset.checked_sub(cd_start).ok_or_else(|| "That save could not be packed.".to_string())?;
    out.write_all(&eocd(entries.len() as u16, cd_size, cd_start))
        .map_err(|_| "That save could not be packed.".to_string())?;
    Ok(())
}

fn collect_tree(root: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>, depth: usize) -> Result<(), String> {
    if depth > 8 {
        return Err("That save folder is nested too deep.".into());
    }
    let entries = fs::read_dir(dir).map_err(|_| "That save could not be opened.".to_string())?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = path.symlink_metadata() else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_tree(root, &path, files, depth + 1)?;
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .map_err(|_| "That save could not be opened.".to_string())?;
        let name = rel
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        if name.is_empty() || name.len() > 200 || name.contains("..") || name.starts_with('/') {
            return Err("That save could not be packed.".into());
        }
        files.push((name, path));
    }
    Ok(())
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn put16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn local_header(name: &str, crc: u32, size: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(30 + name.len());
    put32(&mut out, 0x0403_4b50);
    put16(&mut out, 20);
    put16(&mut out, 0);
    put16(&mut out, 0);
    put16(&mut out, 0);
    put16(&mut out, 0);
    put32(&mut out, crc);
    put32(&mut out, size);
    put32(&mut out, size);
    put16(&mut out, name.len() as u16);
    put16(&mut out, 0);
    out.extend_from_slice(name.as_bytes());
    out
}

fn central_header(name: &str, crc: u32, size: u32, local_at: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(46 + name.len());
    put32(&mut out, 0x0201_4b50);
    put16(&mut out, 20);
    put16(&mut out, 20);
    put16(&mut out, 0);
    put16(&mut out, 0);
    put16(&mut out, 0);
    put16(&mut out, 0);
    put32(&mut out, crc);
    put32(&mut out, size);
    put32(&mut out, size);
    put16(&mut out, name.len() as u16);
    put16(&mut out, 0);
    put16(&mut out, 0);
    put16(&mut out, 0);
    put16(&mut out, 0);
    put32(&mut out, 0);
    put32(&mut out, local_at);
    out.extend_from_slice(name.as_bytes());
    out
}

fn eocd(count: u16, cd_size: u32, cd_start: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(22);
    put32(&mut out, 0x0605_4b50);
    put16(&mut out, 0);
    put16(&mut out, 0);
    put16(&mut out, count);
    put16(&mut out, count);
    put32(&mut out, cd_size);
    put32(&mut out, cd_start);
    put16(&mut out, 0);
    out
}

fn run_manager_job(
    ip: Ipv4Addr,
    port: u16,
    operation: &str,
    save_id: &str,
    request: &SaveJobRequest,
    db_path: &Path,
    id: i64,
    stop: &AtomicBool,
    label: &str,
) -> ManagerAttempt {
    if stop.load(Ordering::SeqCst) {
        return ManagerAttempt::Rejected("cancelled".into());
    }
    let url = format!("http://{ip}:{port}/v1/jobs");
    let body = manager_body(operation, save_id, request);
    match post_json_with_timeout(&url, &body, API_WAIT) {
        Ok(value) => match outcome(&value, operation) {
            Ok(summary) => match take_manager_output(ip, port, &value, db_path, id, operation, label, summary) {
                Ok(done) => ManagerAttempt::Done(done),
                Err(message) => ManagerAttempt::Rejected(message),
            },
            Err(message) => ManagerAttempt::Rejected(message),
        },
        Err(message) if message == "unreachable" => {
            ManagerAttempt::Unreachable("The Velocity manager did not answer.".into())
        }
        Err(message) => ManagerAttempt::Rejected(message),
    }
}

fn take_manager_output(
    ip: Ipv4Addr,
    port: u16,
    result: &serde_json::Value,
    db_path: &Path,
    id: i64,
    operation: &str,
    label: &str,
    summary: String,
) -> Result<FinishedJob, String> {
    let fetched = fetch_manager_output(ip, port, result, db_path, id, operation);
    let output_path = completed_save_result(label, fetched.path, fetched.error)?;
    Ok(FinishedJob {
        summary,
        output_path,
    })
}

fn local_output_fallback(
    outputs: &[serde_json::Value],
    name: &str,
    db_path: &Path,
    id: i64,
) -> Option<String> {
    let item = outputs
        .iter()
        .find(|item| item.get("id").and_then(|v| v.as_str()) == Some(name))?;
    let local = item.get("local_path").and_then(|v| v.as_str())?;
    if local.is_empty() {
        return None;
    }
    let meta = fs::metadata(local).ok()?;
    if !meta.is_file() {
        return None;
    }
    let bytes = fs::read(local).ok()?;
    if bytes.is_empty() {
        return None;
    }
    let parent = db_path.parent()?;
    let dir = parent.join("job-results").join(id.to_string());
    fs::create_dir_all(&dir).ok()?;
    let path = dir.join(output_file_name(name, &bytes));
    fs::write(&path, &bytes).ok()?;
    Some(path.to_string_lossy().into_owned())
}

fn output_download_error(name: &str, status: u16) -> String {
    if status == 404 {
        format!("{name} did not download (404). The manager may need to be updated.")
    } else {
        format!("{name} did not download ({status})")
    }
}

fn fetch_manager_output(
    ip: Ipv4Addr,
    port: u16,
    result: &serde_json::Value,
    db_path: &Path,
    id: i64,
    operation: &str,
) -> OutputFetch {
    let Some(outputs) = result.get("outputs").and_then(|value| value.as_array()) else {
        return OutputFetch {
            path: None,
            error: None,
        };
    };
    let Some(job_id) = manager_job_id(result) else {
        return OutputFetch {
            path: None,
            error: Some("The Velocity manager reply was not valid.".into()),
        };
    };
    let client = match http_client(Duration::from_secs(120)) {
        Ok(client) => client,
        Err(message) => {
            return OutputFetch {
                path: None,
                error: Some(message),
            };
        }
    };
    let mut last_error = None;
    let mut listed_any = false;
    for name in output_order(operation) {
        let listed = outputs
            .iter()
            .any(|item| item.get("id").and_then(|value| value.as_str()) == Some(*name));
        if !listed {
            continue;
        }
        listed_any = true;
        for attempt in 0..3 {
            if attempt > 0 {
                thread::sleep(Duration::from_millis(400));
            }
            let response = client
                .get(format!("http://{ip}:{port}/v1/jobs/{job_id}/outputs/{name}"))
                .send();
            let response = match response {
                Ok(response) => response,
                Err(_) => {
                    last_error = Some(format!("{name} did not download"));
                    continue;
                }
            };
            let status = response.status();
            if !status.is_success() {
                last_error = Some(output_download_error(name, status.as_u16()));
                continue;
            }
            let Ok(bytes) = response.bytes() else {
                last_error = Some(format!("{name} did not download"));
                continue;
            };
            if bytes.is_empty() {
                last_error = Some(format!("{name} did not download"));
                continue;
            }
            let Some(parent) = db_path.parent() else {
                last_error = Some(format!("{name} did not download"));
                continue;
            };
            let dir = parent.join("job-results").join(id.to_string());
            if fs::create_dir_all(&dir).is_err() {
                last_error = Some(format!("{name} did not download"));
                continue;
            }
            let path = dir.join(output_file_name(name, &bytes));
            if fs::write(&path, &bytes).is_err() {
                last_error = Some(format!("{name} did not download"));
                continue;
            }
            return OutputFetch {
                path: Some(path.to_string_lossy().into_owned()),
                error: None,
            };
        }
        if let Some(path) = local_output_fallback(outputs, name, db_path, id) {
            return OutputFetch {
                path: Some(path),
                error: None,
            };
        }
    }
    OutputFetch {
        path: None,
        error: if listed_any { last_error } else { None },
    }
}

fn manager_job_id(result: &serde_json::Value) -> Option<&str> {
    let id = result.get("job_id").and_then(|value| value.as_str())?;
    if id.is_empty() || id.len() > 64 {
        return None;
    }
    if id
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        Some(id)
    } else {
        None
    }
}

fn run_manager_upload(
    ip: Ipv4Addr,
    port: u16,
    request: &SaveJobRequest,
    library: &Option<String>,
    db_path: &Path,
    id: i64,
    stop: &AtomicBool,
) -> ManagerAttempt {
    let file = match payload_for_request(request, library) {
        Ok(file) => file,
        Err(message) => return ManagerAttempt::Rejected(message),
    };
    let label = operation_label(&request.operation).unwrap_or("Job");
    let attempt = run_manager_upload_file(ip, port, request, &file, db_path, id, stop, label);
    discard_staging(&file);
    attempt
}

fn run_manager_upload_file(
    ip: Ipv4Addr,
    port: u16,
    request: &SaveJobRequest,
    file: &Path,
    db_path: &Path,
    id: i64,
    stop: &AtomicBool,
    label: &str,
) -> ManagerAttempt {
    if stop.load(Ordering::SeqCst) {
        return ManagerAttempt::Rejected("cancelled".into());
    }
    let name = artifact_name(file.file_name().and_then(|value| value.to_str()).unwrap_or("save.bin"));
    let bytes = match fs::read(&file) {
        Ok(bytes) => bytes,
        Err(_) => return ManagerAttempt::Rejected("That save could not be opened.".into()),
    };
    let client = match http_client(Duration::from_secs(120)) {
        Ok(client) => client,
        Err(message) => return ManagerAttempt::Rejected(message),
    };
    let uploaded = client
        .post(format!("http://{ip}:{port}/v1/uploads"))
        .header("X-Filename", &name)
        .body(bytes)
        .send();
    let uploaded = match uploaded {
        Ok(response) => response,
        Err(_) => return ManagerAttempt::Unreachable("The Velocity manager did not answer.".into()),
    };
    if !uploaded.status().is_success() {
        return ManagerAttempt::Rejected("The Velocity manager did not accept that save.".into());
    }
    let uploaded: serde_json::Value = match uploaded.json() {
        Ok(value) => value,
        Err(_) => return ManagerAttempt::Rejected("The Velocity manager reply was not valid.".into()),
    };
    let Some(save_id) = uploaded.get("id").and_then(|value| value.as_str()) else {
        return ManagerAttempt::Rejected("The Velocity manager reply was not valid.".into());
    };
    run_manager_job(
        ip,
        port,
        &request.operation,
        save_id,
        request,
        db_path,
        id,
        stop,
        label,
    )
}

fn run_api_job(
    api_url: &str,
    file: &Path,
    request: &SaveJobRequest,
    db_path: &Path,
    id: i64,
    stop: &AtomicBool,
    label: &str,
) -> Result<FinishedJob, String> {
    if stop.load(Ordering::SeqCst) {
        return Err("cancelled".into());
    }
    let base = api_url.trim_end_matches('/');
    let client = http_client(Duration::from_secs(30))?;
    let submitted = submit_api_job(&client, &format!("{base}/v1/jobs"), request)?;
    let submitted: serde_json::Value = submitted
        .json()
        .map_err(|_| "The Velocity reply was not valid.".to_string())?;
    let job_id = submitted
        .get("job_id")
        .and_then(|value| value.as_str())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "The Velocity reply was not valid.".to_string())?;
    let read_token = submitted
        .get("read_token")
        .and_then(|value| value.as_str())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "The Velocity reply was not valid.".to_string())?;
    let name = artifact_name(file.file_name().and_then(|value| value.to_str()).unwrap_or("save.bin"));
    let bytes = fs::read(file).map_err(|_| "That save could not be opened.".to_string())?;
    if stop.load(Ordering::SeqCst) {
        let _ = cancel_api(&client, base, job_id, read_token);
        return Err("cancelled".into());
    }
    let uploaded = client
        .post(format!("{base}/v1/artifacts"))
        .bearer_auth(read_token)
        .header("X-Velocity-Job", job_id)
        .header("X-Velocity-Name", name)
        .body(bytes)
        .send()
        .map_err(|_| "Velocity could not take the save.".to_string())?;
    if !uploaded.status().is_success() {
        let _ = cancel_api(&client, base, job_id, read_token);
        return Err("Velocity could not take the save.".into());
    }
    poll_api(
        &client,
        base,
        job_id,
        read_token,
        db_path,
        id,
        stop,
        label,
        &request.operation,
    )
}

fn poll_api(
    client: &reqwest::blocking::Client,
    base: &str,
    job_id: &str,
    read_token: &str,
    db_path: &Path,
    id: i64,
    stop: &AtomicBool,
    label: &str,
    operation: &str,
) -> Result<FinishedJob, String> {
    let deadline = Instant::now() + API_WAIT;
    loop {
        if stop.load(Ordering::SeqCst) {
            let _ = cancel_api(client, base, job_id, read_token);
            return Err("cancelled".into());
        }
        if Instant::now() >= deadline {
            // Nobody reads this job once we stop waiting, so free its place in the shared queue.
            let _ = cancel_api(client, base, job_id, read_token);
            return Err("Velocity did not finish the job yet. The queue is busy, so try again in a little while.".into());
        }
        let reply = client
            .get(format!("{base}/v1/jobs/{job_id}/result"))
            .bearer_auth(read_token)
            .send()
            .map_err(|_| "Velocity could not be reached. Keep this window open, or try again.".to_string())?;
        if !reply.status().is_success() {
            return Err("Velocity did not return the job.".into());
        }
        let body: serde_json::Value = reply
            .json()
            .map_err(|_| "The Velocity reply was not valid.".to_string())?;
        let state = body
            .get("state")
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .to_string();
        if let Some(phase) = api_wait_phase(&state) {
            note(db_path, id, "api", phase);
        }
        if state == "completed" || state == "failed" || state == "cancelled" {
            let result = body
                .get("result")
                .filter(|value| !value.is_null())
                .cloned()
                .unwrap_or(body);
            let summary = outcome(&result, label)?;
            let output_path = if state == "completed" {
                let fetched = fetch_named_output(base, job_id, read_token, &result, db_path, id, operation);
                completed_save_result(label, fetched.path, fetched.error)?
            } else {
                None
            };
            return Ok(FinishedJob { summary, output_path });
        }
        thread::sleep(Duration::from_secs(1));
    }
}

fn submit_api_job(
    client: &reqwest::blocking::Client,
    url: &str,
    request: &SaveJobRequest,
) -> Result<reqwest::blocking::Response, String> {
    let mut refusal = String::new();
    for attempt in 0..2 {
        if attempt > 0 {
            thread::sleep(Duration::from_millis(500));
        }
        let response = client.post(url).json(&api_job_body(request)).send().map_err(|_| {
            "Velocity could not be reached. Keep this window open, or try again.".to_string()
        })?;
        if response.status().is_success() {
            return Ok(response);
        }
        let status = response.status().as_u16();
        let body = response.text().unwrap_or_default();
        refusal = submit_refusal(status, &body);
        if !submit_can_retry(status) {
            break;
        }
    }
    Err(refusal)
}

pub(crate) fn submit_refusal(status: u16, body: &str) -> String {
    let message = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .as_ref()
        .and_then(error_text);
    match message {
        Some(message) => format!("Velocity did not accept the job ({status}: {message})."),
        None => format!("Velocity did not accept the job ({status})."),
    }
}

pub(crate) fn submit_can_retry(status: u16) -> bool {
    status == 429 || (500..600).contains(&status)
}

pub(crate) fn completed_save_result(
    label: &str,
    output_path: Option<String>,
    download_error: Option<String>,
) -> Result<Option<String>, String> {
    if let Some(path) = output_path.filter(|path| !path.is_empty()) {
        return Ok(Some(path));
    }
    if let Some(error) = download_error.filter(|error| !error.is_empty()) {
        return Err(error);
    }
    let name = operation_label(label).unwrap_or(label);
    Err(format!("{name} finished, but the result did not come back."))
}

fn cancel_api(client: &reqwest::blocking::Client, base: &str, job_id: &str, read_token: &str) -> Result<(), String> {
    let _ = client
        .post(format!("{base}/v1/jobs/{job_id}/cancel"))
        .bearer_auth(read_token)
        .send();
    Ok(())
}

fn post_json_with_timeout(
    url: &str,
    body: &serde_json::Value,
    timeout: Duration,
) -> Result<serde_json::Value, String> {
    let client = http_client(timeout)?;
    let response = client
        .post(url)
        .json(body)
        .send()
        .map_err(|_| "unreachable".to_string())?;
    let status = response.status();
    let value: serde_json::Value = response
        .json()
        .unwrap_or_else(|_| serde_json::json!({"message": "The Velocity manager reply was not valid."}));
    if !status.is_success() {
        return Err(error_text(&value).unwrap_or_else(|| "The Velocity manager did not accept the job.".into()));
    }
    Ok(value)
}

fn http_client(timeout: Duration) -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(timeout)
        .https_only(false)
        .build()
        .map_err(|_| "Velocity could not start the request.".to_string())
}

fn manager_body(operation: &str, save_id: &str, request: &SaveJobRequest) -> serde_json::Value {
    let mut body = serde_json::json!({
        "operation": operation,
        "save_id": save_id,
    });
    if let Some(account) = clean_account(request.account_id.as_deref()) {
        body["account_id"] = serde_json::Value::String(account);
    }
    if let Some(title) = request.title_id.as_deref().map(str::trim).filter(|value| !value.is_empty()) {
        body["title_id"] = serde_json::Value::String(title.to_string());
    }
    body
}

pub(crate) fn api_job_body(request: &SaveJobRequest) -> serde_json::Value {
    let platform = if request.platform.as_deref() == Some("ps4") {
        "ps4"
    } else {
        "ps5"
    };
    let mut body = serde_json::json!({
        "platform": platform,
        "operation": request.operation,
        "inputs": [{"id": "save", "artifact_id": "pending"}],
    });
    let mut options = serde_json::Map::new();
    if let Some(account) = clean_account(request.account_id.as_deref()) {
        options.insert("account_id".into(), serde_json::Value::String(account));
    }
    if let Some(title) = request.title_id.as_deref().map(str::trim).filter(|value| sfo::looks_like_title_id(value)) {
        options.insert("title_id".into(), serde_json::Value::String(title.to_string()));
    }
    if request.operation == "resign" {
        options.insert("output_image".into(), serde_json::Value::String("true".into()));
    }
    if !options.is_empty() {
        body["options"] = serde_json::Value::Object(options);
    }
    body
}

pub(crate) fn artifact_name(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '.' || ch == '-' || ch == '_' {
            out.push(ch);
        }
    }
    if out.is_empty() || out.len() > 60 {
        return "save.bin".into();
    }
    out
}

pub(crate) fn api_wait_phase(state: &str) -> Option<&'static str> {
    match state {
        "queued" | "holding" => Some(QUEUE_WAIT),
        "claimed" => Some(WORKING),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) fn preferred_output(result: &serde_json::Value) -> Option<&'static str> {
    let outputs = result.get("outputs")?.as_array()?;
    OUTPUT_ORDER.iter().copied().find(|name| {
        outputs
            .iter()
            .any(|item| item.get("id").and_then(|value| value.as_str()) == Some(*name))
    })
}

fn output_order(operation: &str) -> &'static [&'static str] {
    match operation {
        "inspect" => &["inspect-report"],
        "validate" => &["validate-report"],
        _ => &["save-image", "save-tree"],
    }
}

pub(crate) fn output_file_name(name: &str, bytes: &[u8]) -> String {
    let zip = bytes.len() >= 4 && bytes.starts_with(b"PK\x03\x04");
    match (name, zip) {
        ("inspect-report", _) => "inspect-report.json".into(),
        ("validate-report", _) => "validate-report.json".into(),
        ("transform-report", _) => "transform-report.json".into(),
        ("save-image", _) => "save-image.bin".into(),
        ("save-tree", true) => "save-tree.zip".into(),
        ("save-tree", false) => "save-tree.bin".into(),
        (_, true) => "result.zip".into(),
        _ => "result.bin".into(),
    }
}

struct OutputFetch {
    path: Option<String>,
    error: Option<String>,
}

fn fetch_named_output(
    base: &str,
    job_id: &str,
    read_token: &str,
    result: &serde_json::Value,
    db_path: &Path,
    id: i64,
    operation: &str,
) -> OutputFetch {
    let Some(outputs) = result.get("outputs").and_then(|value| value.as_array()) else {
        return OutputFetch {
            path: None,
            error: None,
        };
    };
    let client = match http_client(Duration::from_secs(120)) {
        Ok(client) => client,
        Err(message) => {
            return OutputFetch {
                path: None,
                error: Some(message),
            };
        }
    };
    let mut last_error = None;
    let mut listed_any = false;
    for name in output_order(operation) {
        let listed = outputs
            .iter()
            .any(|item| item.get("id").and_then(|value| value.as_str()) == Some(*name));
        if !listed {
            continue;
        }
        listed_any = true;
        for attempt in 0..3 {
            if attempt > 0 {
                thread::sleep(Duration::from_millis(400));
            }
            let response = client
                .get(format!("{base}/v1/jobs/{job_id}/outputs/{name}"))
                .bearer_auth(read_token)
                .send();
            let response = match response {
                Ok(response) => response,
                Err(_) => {
                    last_error = Some(format!("{name} did not download"));
                    continue;
                }
            };
            let status = response.status();
            if !status.is_success() {
                last_error = Some(output_download_error(name, status.as_u16()));
                continue;
            }
            let Ok(bytes) = response.bytes() else {
                last_error = Some(format!("{name} did not download"));
                continue;
            };
            if bytes.is_empty() {
                last_error = Some(format!("{name} did not download"));
                continue;
            }
            let Some(parent) = db_path.parent() else {
                last_error = Some(format!("{name} did not download"));
                continue;
            };
            let dir = parent.join("job-results").join(id.to_string());
            if fs::create_dir_all(&dir).is_err() {
                last_error = Some(format!("{name} did not download"));
                continue;
            }
            let path = dir.join(output_file_name(name, &bytes));
            if fs::write(&path, &bytes).is_err() {
                last_error = Some(format!("{name} did not download"));
                continue;
            }
            return OutputFetch {
                path: Some(path.to_string_lossy().into_owned()),
                error: None,
            };
        }
    }
    OutputFetch {
        path: None,
        error: if listed_any { last_error } else { None },
    }
}

pub fn save_output_to(conn: &Connection, id: i64, dest: &str) -> Result<String, String> {
    let job = load_job(conn, id).map_err(|err| err.to_string())?;
    let source = job
        .output_path
        .filter(|path| !path.is_empty())
        .ok_or_else(|| "This job does not have a file to save.".to_string())?;
    let src = PathBuf::from(&source);
    if !src.is_file() {
        return Err("The finished file is no longer there.".into());
    }
    let dest_path = PathBuf::from(dest.trim());
    if dest_path.as_os_str().is_empty()
        || !dest_path.is_absolute()
        || dest_path
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return Err("Choose where to save the result.".into());
    }
    if dest_path.is_dir() || dest_path.parent().is_none_or(|path| !path.is_dir()) {
        return Err("That folder could not be opened.".into());
    }
    fs::copy(&src, &dest_path).map_err(|_| "The result could not be saved.".to_string())?;
    Ok(dest_path.to_string_lossy().into_owned())
}

pub fn place_output(conn: &Connection, id: i64, beside: &str) -> Result<String, String> {
    let job = load_job(conn, id).map_err(|err| err.to_string())?;
    let source = job
        .output_path
        .filter(|path| !path.is_empty())
        .ok_or_else(|| "This job does not have a file to save.".to_string())?;
    let src = PathBuf::from(&source);
    if !src.is_file() {
        return Err("The finished file is no longer there.".into());
    }
    let library = settings::load(conn)
        .map_err(|err| err.to_string())?
        .library_path
        .filter(|path| !path.is_empty())
        .ok_or_else(|| "Choose a library folder before saving the result.".to_string())?;
    let root = Path::new(&library)
        .canonicalize()
        .map_err(|_| "The library folder could not be opened.".to_string())?;
    let beside_path = Path::new(beside)
        .canonicalize()
        .map_err(|_| "That save could not be opened.".to_string())?;
    if !beside_path.starts_with(&root) {
        return Err("That save is not in the library folder.".into());
    }
    let dir = beside_path
        .parent()
        .filter(|path| path.starts_with(&root))
        .ok_or_else(|| "That save is not in the library folder.".to_string())?;
    let file_name = src
        .file_name()
        .ok_or_else(|| "The finished file is no longer there.".to_string())?;
    let dest = unique_beside(dir, file_name, &beside_path);
    if !dest.starts_with(&root) {
        return Err("That save is not in the library folder.".into());
    }
    fs::copy(&src, &dest).map_err(|_| "The result could not be saved.".to_string())?;
    Ok(dest.to_string_lossy().into_owned())
}

fn unique_beside(dir: &Path, file_name: &std::ffi::OsStr, original: &Path) -> PathBuf {
    let candidate = dir.join(file_name);
    if candidate != original && !candidate.exists() {
        return candidate;
    }
    let parsed = Path::new(file_name);
    let stem = parsed
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("result");
    let extension = parsed.extension().and_then(|value| value.to_str());
    for index in 0..40 {
        let name = match (extension, index) {
            (Some(extension), 0) => format!("{stem}-finished.{extension}"),
            (Some(extension), index) => format!("{stem}-finished-{index}.{extension}"),
            (None, 0) => format!("{stem}-finished"),
            (None, index) => format!("{stem}-finished-{index}"),
        };
        let path = dir.join(name);
        if path != original && !path.exists() {
            return path;
        }
    }
    dir.join(format!("{stem}-finished-extra"))
}

fn outcome(value: &serde_json::Value, operation_or_label: &str) -> Result<String, String> {
    let state = value.get("state").and_then(|item| item.as_str()).unwrap_or("");
    let label = operation_label(operation_or_label).unwrap_or(operation_or_label);
    if state == "completed" || value.get("error").and_then(|item| item.get("code")).and_then(|item| item.as_str()) == Some("OK")
    {
        return Ok(format!("{label} finished."));
    }
    if state == "failed" || state == "cancelled" || value.get("error").is_some() {
        return Err(error_text(value).unwrap_or_else(|| format!("{label} did not finish.")));
    }
    if state.is_empty() {
        return Err("The job reply was not valid.".into());
    }
    Err(format!("{label} did not finish."))
}

fn error_text(value: &serde_json::Value) -> Option<String> {
    let error = value.get("error").unwrap_or(value);
    let message = error
        .get("message")
        .and_then(|item| item.as_str())
        .filter(|item| !item.is_empty());
    let detail = error
        .get("detail")
        .and_then(|item| item.as_str())
        .filter(|item| !item.is_empty());
    match (message, detail) {
        (Some(message), Some(detail)) if detail != message => Some(format!("{message} {detail}")),
        (Some(message), _) => Some(message.to_string()),
        (None, Some(detail)) => Some(detail.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::db;

    fn request(operation: &str) -> SaveJobRequest {
        SaveJobRequest {
            save_id: "folder:game".into(),
            path: "/tmp/save".into(),
            source: "folder".into(),
            platform: Some("ps5".into()),
            title_name: "Game".into(),
            save_name: "Slot".into(),
            operation: operation.into(),
            account_id: None,
            title_id: None,
        }
    }

    #[test]
    fn api_body_keeps_a_pending_file_and_resign_account() {
        let mut job = request("resign");
        job.account_id = Some("0123456789abcdef".into());
        let body = api_job_body(&job);
        assert_eq!(body["inputs"][0]["artifact_id"], "pending");
        assert_eq!(body["options"]["account_id"], "0123456789abcdef");
        assert_eq!(body["options"]["output_image"], "true");
        assert!(body.get("read_token").is_none());
    }

    #[test]
    fn resign_order_depends_on_whether_the_save_is_encrypted() {
        assert_eq!(resign_steps(true), ["resign"]);
        assert_eq!(resign_steps(false), ["encrypt", "resign", "decrypt"]);
    }

    fn seed_colocated_manager(conn: &Connection) {
        conn.execute(
            "
            INSERT INTO consoles (
              id, address, port, name, source, kind, link_state, environment, engine_ok,
              last_seen_at, last_probe_at
            )
            VALUES
              (
                'ps5-test', '192.168.50.20', 9302, 'PlayStation', 'ddp', 'playstation', 'linked',
                NULL, 0, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
              ),
              (
                'con-192-168-50-20-8888', '192.168.50.20', 8888, 'PlayStation', 'beacon', 'manager',
                'unlinked', 'ps5-unverified', 1, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'),
                strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
              )
            ",
            [],
        )
        .unwrap();
    }

    #[test]
    fn colocated_manager_stays_a_job_target_when_consoles_hides_the_row() {
        let conn = Connection::open_in_memory().unwrap();
        db::migrate(&conn).unwrap();
        seed_colocated_manager(&conn);
        let visible = consoles::list(&conn).unwrap();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].kind, "playstation");
        let candidates = manager_candidates(&conn).unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].0, "192.168.50.20:8888");
    }

    #[test]
    fn catalog_job_names_the_manager_that_is_not_answering() {
        let root = std::env::temp_dir().join(format!("velocity-catalog-job-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let db_path = root.join("test.db");
        let conn = Connection::open(&db_path).unwrap();
        db::migrate(&conn).unwrap();
        seed_colocated_manager(&conn);
        let mut job = request("decrypt");
        job.save_id = "manager:con-192-168-50-20-8888:sav-ps5-alpha-1".into();
        job.source = "192.168.50.20:8888".into();
        job.path = "http://192.168.50.20:8888/".into();
        let id = insert_job(&conn, &job).unwrap();
        drop(conn);
        let stop = AtomicBool::new(false);
        let err = match execute(&job, &db_path, id, &stop) {
            Err(message) => message,
            Ok(_) => panic!("a catalog job ran without its manager"),
        };
        assert!(err.contains("192.168.50.20:8888"));
        assert!(!err.contains("needs a Velocity manager"));
        let conn = Connection::open(&db_path).unwrap();
        let route: String = conn
            .query_row("SELECT route FROM save_jobs WHERE id = ?1", [id], |row| row.get(0))
            .unwrap();
        assert_eq!(route, "manager");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn catalog_manager_missing_names_the_source() {
        assert_eq!(
            catalog_manager_missing("192.168.50.248:8890"),
            "The Velocity manager at 192.168.50.248:8890 is not answering."
        );
    }

    #[test]
    fn completed_manager_job_needs_the_downloaded_file() {
        let missing = completed_save_result(
            "Decrypt",
            None,
            Some("save-tree did not download (404)".into()),
        );
        assert_eq!(missing, Err("save-tree did not download (404)".into()));
        assert!(manager_job_id(&serde_json::json!({"job_id":"job-1"})).is_some());
        assert!(manager_job_id(&serde_json::json!({"job_id":"../job"})).is_none());
    }

    #[test]
    fn refused_submit_keeps_the_api_message() {
        let body = r#"{"error":{"message":"queue full"}}"#;
        assert_eq!(
            submit_refusal(409, body),
            "Velocity did not accept the job (409: queue full)."
        );
        assert_eq!(submit_refusal(400, "not json"), "Velocity did not accept the job (400).");
        assert!(submit_can_retry(429));
        assert!(submit_can_retry(500));
        assert!(submit_can_retry(503));
        assert!(!submit_can_retry(400));
        assert!(!submit_can_retry(409));
    }

    #[test]
    fn completed_encrypt_without_a_file_is_a_failure() {
        let missing = completed_save_result("Encrypt", None, Some("save-image did not download (404)".into()));
        assert_eq!(missing, Err("save-image did not download (404)".into()));
        assert!(completed_save_result("Encrypt", None, None).is_err());
        let saved = completed_save_result("Encrypt", Some("/tmp/save-image.bin".into()), None).unwrap();
        assert_eq!(saved.as_deref(), Some("/tmp/save-image.bin"));
    }

    #[test]
    fn artifact_name_drops_unsafe_characters() {
        assert_eq!(artifact_name("my save.bin"), "mysave.bin");
        assert_eq!(artifact_name("@@@"), "save.bin");
    }

    #[test]
    fn resign_updates_param_sfo_in_the_open_folder() {
        let root = std::env::temp_dir().join(format!("velocity-resign-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let save = root.join("game").join("slot");
        fs::create_dir_all(save.join("sce_sys")).unwrap();
        fs::write(save.join("sce_sys").join("param.sfo"), account_sfo()).unwrap();
        let db_path = root.join("test.db");
        let conn = Connection::open(&db_path).unwrap();
        db::migrate(&conn).unwrap();
        settings::update(
            &conn,
            settings::DesktopSettings {
                library_path: Some(root.to_string_lossy().into_owned()),
                ..settings::DesktopSettings::default()
            },
        )
        .unwrap();
        drop(conn);
        let mut job = request("resign");
        job.path = save.to_string_lossy().into_owned();
        job.account_id = Some("0123456789abcdef".into());
        let done = rewrite_open_save(&job, &db_path).unwrap();
        assert_eq!(done.summary, "Re-sign finished.");
        let bytes = fs::read(save.join("sce_sys").join("param.sfo")).unwrap();
        assert_eq!(
            &bytes[bytes.len() - 8..],
            &[0xef, 0xcd, 0xab, 0x89, 0x67, 0x45, 0x23, 0x01]
        );
        assert!(save.join("sce_sys").join("param.sfo.bak").is_file());
        let sealed = root.join("sealed.bin");
        fs::write(&sealed, vec![0x02u8; 2048]).unwrap();
        job.path = sealed.to_string_lossy().into_owned();
        match rewrite_open_save(&job, &db_path) {
            Err(err) => assert!(err.contains("Decrypt")),
            Ok(_) => panic!("a sealed save was re-signed"),
        }
        let _ = fs::remove_dir_all(&root);
    }

    fn account_sfo() -> Vec<u8> {
        let key = b"ACCOUNT_ID\0";
        let value = [0u8; 8];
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
        out
    }

    #[test]
    fn directory_payload_prefers_the_image() {
        let dir = std::env::temp_dir().join(format!("velocity-save-job-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sce_sys")).unwrap();
        fs::write(dir.join("sce_sys").join("param.sfo"), b"sfo").unwrap();
        fs::write(dir.join("sdimg_game.bin"), b"IMAGE").unwrap();
        let picked = choose_payload(&dir).unwrap();
        assert_eq!(picked.file_name().unwrap(), "sdimg_game.bin");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn encrypt_packs_the_open_tree_and_sidecars_beside_it() {
        let root = std::env::temp_dir().join(format!("velocity-encrypt-tree-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let bundle = root.join("bundle");
        let save = bundle.join("game");
        fs::create_dir_all(save.join("sce_sys")).unwrap();
        fs::write(save.join("sce_sys").join("param.sfo"), b"\x00PSF").unwrap();
        fs::write(save.join("data.bin"), b"SAVE").unwrap();
        fs::write(bundle.join("PS5IMAGE"), vec![0x02u8; 32]).unwrap();
        fs::write(bundle.join("vty.json"), b"{\"ok\":true}").unwrap();
        fs::write(bundle.join("PS5KEY"), vec![0x11u8; 32]).unwrap();
        let mut job = request("encrypt");
        job.path = save.to_string_lossy().into_owned();
        let library = Some(root.to_string_lossy().into_owned());
        let packed = payload_for_request(&job, &library).unwrap();
        let bytes = fs::read(&packed).unwrap();
        assert!(bytes.starts_with(b"PK\x03\x04"));
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("sce_sys/param.sfo"));
        assert!(text.contains("data.bin"));
        assert!(text.contains("PS5IMAGE"));
        assert!(text.contains("vty.json"));
        assert!(text.contains("chives.json"));
        assert!(text.contains("PS5KEY"));
        discard_staging(&packed);
        assert!(!packed.exists());
        fs::remove_file(bundle.join("PS5IMAGE")).unwrap();
        let err = payload_for_request(&job, &library).unwrap_err();
        assert!(err.contains("original image"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn encrypt_sends_vty_geometry_under_both_names() {
        let root = std::env::temp_dir().join(format!("velocity-encrypt-vty-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let save = root.join("SAVEDATASARC0000-decrypted");
        fs::create_dir_all(save.join("sce_sys")).unwrap();
        fs::write(save.join("sce_sys").join("param.sfo"), b"\x00PSF").unwrap();
        fs::write(save.join("PS5IMAGE"), vec![0x02u8; 32]).unwrap();
        fs::write(save.join("vty.json"), b"{\"geometry\":1}").unwrap();
        let mut job = request("encrypt");
        job.path = save.to_string_lossy().into_owned();
        let library = Some(root.to_string_lossy().into_owned());
        let packed = payload_for_request(&job, &library).unwrap();
        let bytes = fs::read(&packed).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert_eq!(text.matches("vty.json").count(), 2);
        assert_eq!(text.matches("chives.json").count(), 2);
        assert_eq!(text.matches("{\"geometry\":1}").count(), 2);
        discard_staging(&packed);

        fs::write(save.join("chives.json"), b"{\"geometry\":2}").unwrap();
        let packed = payload_for_request(&job, &library).unwrap();
        let text = String::from_utf8_lossy(&fs::read(&packed).unwrap()).into_owned();
        assert_eq!(text.matches("chives.json").count(), 2);
        assert_eq!(text.matches("{\"geometry\":1}").count(), 1);
        discard_staging(&packed);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_running_job_blocks_another() {
        let conn = Connection::open_in_memory().unwrap();
        db::migrate(&conn).unwrap();
        let job = request("inspect");
        insert_job(&conn, &job).unwrap();
        assert!(active_count(&conn).unwrap() > 0);
        let runtime = SaveJobRuntime::new(PathBuf::from(":memory:"));
        let err = runtime.start(&conn, job).unwrap_err();
        assert!(err.contains("already running"));
    }

    #[test]
    fn library_file_must_stay_inside_the_folder() {
        let root = std::env::temp_dir().join(format!("velocity-lib-job-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("game")).unwrap();
        fs::write(root.join("game").join("sdimg_game.bin"), b"IMAGE").unwrap();
        let outside = std::env::temp_dir().join(format!("velocity-outside-{}", std::process::id()));
        fs::write(&outside, b"NO").unwrap();
        let mut job = request("inspect");
        job.path = outside.to_string_lossy().into_owned();
        let library = Some(root.to_string_lossy().into_owned());
        let err = payload_for_request(&job, &library).unwrap_err();
        assert!(err.contains("library folder"));
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_file(&outside);
    }

    #[test]
    fn queue_phase_names_the_wait_and_the_claimed_job() {
        assert_eq!(
            api_wait_phase("queued"),
            Some("Waiting for the API for your turn in the queue.")
        );
        assert_eq!(api_wait_phase("holding"), api_wait_phase("queued"));
        assert_eq!(
            api_wait_phase("claimed"),
            Some("Velocity is working on the save.")
        );
        assert!(api_wait_phase("completed").is_none());
    }

    #[test]
    fn finished_result_prefers_the_save_image() {
        let body = serde_json::json!({
            "state": "completed",
            "outputs": [
                {"id": "transform-report"},
                {"id": "save-tree"},
                {"id": "save-image"}
            ]
        });
        assert_eq!(preferred_output(&body), Some("save-image"));
        let report = serde_json::json!({"outputs":[{"id":"inspect-report"}]});
        assert_eq!(preferred_output(&report), Some("inspect-report"));
        assert!(preferred_output(&serde_json::json!({"summary":"ok"})).is_none());
    }

    #[test]
    fn place_output_saves_beside_the_original() {
        let root = std::env::temp_dir().join(format!("velocity-place-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("game")).unwrap();
        let original = root.join("game").join("sdimg_game.bin");
        fs::write(&original, b"IMAGE").unwrap();
        let staged = root.join("staged");
        fs::create_dir_all(&staged).unwrap();
        let output = staged.join("save-image.bin");
        fs::write(&output, b"DONE").unwrap();
        let conn = Connection::open_in_memory().unwrap();
        db::migrate(&conn).unwrap();
        settings::update(
            &conn,
            settings::DesktopSettings {
                library_path: Some(root.to_string_lossy().into_owned()),
                backup_path: None,
                ..settings::DesktopSettings::default()
            },
        )
        .unwrap();
        let id = insert_job(&conn, &request("inspect")).unwrap();
        conn.execute(
            "UPDATE save_jobs SET state = 'completed', output_path = ?1 WHERE id = ?2",
            params![output.to_string_lossy().to_string(), id],
        )
        .unwrap();
        let saved = place_output(&conn, id, original.to_str().unwrap()).unwrap();
        assert_eq!(
            Path::new(&saved).parent().unwrap().canonicalize().unwrap(),
            original.parent().unwrap().canonicalize().unwrap()
        );
        assert_eq!(fs::read(&saved).unwrap(), b"DONE");
        assert_ne!(Path::new(&saved), original.as_path());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_zipped_save_tree_keeps_a_zip_name() {
        assert_eq!(output_file_name("save-tree", b"PK\x03\x04tree"), "save-tree.zip");
        assert_eq!(output_file_name("save-tree", b"IMAGE"), "save-tree.bin");
        assert_eq!(output_file_name("save-image", b"PK\x03\x04"), "save-image.bin");
    }

    #[test]
    fn save_output_to_uses_the_chosen_path() {
        let root = std::env::temp_dir().join(format!("velocity-saveas-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("chosen")).unwrap();
        let staged = root.join("staged.bin");
        fs::write(&staged, b"DONE").unwrap();
        let conn = Connection::open_in_memory().unwrap();
        db::migrate(&conn).unwrap();
        let id = insert_job(&conn, &request("decrypt")).unwrap();
        conn.execute(
            "UPDATE save_jobs SET state = 'completed', output_path = ?1 WHERE id = ?2",
            params![staged.to_string_lossy().to_string(), id],
        )
        .unwrap();
        let dest = root.join("chosen").join("sdimg-decrypted.bin");
        let saved = save_output_to(&conn, id, dest.to_str().unwrap()).unwrap();
        assert_eq!(Path::new(&saved), dest.as_path());
        assert_eq!(fs::read(&saved).unwrap(), b"DONE");
        let outside = root.join("missing").join("nope.bin");
        assert!(save_output_to(&conn, id, outside.to_str().unwrap()).is_err());
        let _ = fs::remove_dir_all(&root);
    }
}
