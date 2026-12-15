//! Run one save job at a time.
//!
//! A Velocity manager on the local network runs the job when it is answering.
//! Otherwise Desktop uploads the save to the Velocity API and waits. The API
//! hands back a one-time read token. No submit token is stored.

use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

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
            let _ = conn.execute(
                "UPDATE save_jobs SET state = 'failed', phase = ?1, error = ?1 WHERE id = ?2 AND state = 'running'",
                params![message, id],
            );
        }
    }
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
    let conn = db::open(db_path).map_err(|err| err.to_string())?;
    let api_url = settings::pairing_api_url(&conn).map_err(|err| err.to_string())?;
    let library = settings::load(&conn)
        .map_err(|err| err.to_string())?
        .library_path;
    let managers = manager_targets(&conn)?;
    drop(conn);
    let label = operation_label(&request.operation).unwrap_or("Job");
    if let Some(save_id) = catalog_save_id(&request.save_id) {
        if let Some(target) = managers.iter().find(|item| item.0 == request.source) {
            note(db_path, id, "manager", "Running the job on your network.");
            return match run_manager_job(target.1, target.2, &request.operation, save_id, request, stop) {
                ManagerAttempt::Done(summary) => Ok(finished(summary)),
                ManagerAttempt::Rejected(message) => Err(message),
                ManagerAttempt::Unreachable(_) => {
                    submit_api(request, &library, &api_url, db_path, id, stop, label)
                }
            };
        }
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
        match run_manager_upload(target.1, target.2, request, &library, stop) {
            ManagerAttempt::Done(summary) => return Ok(finished(summary)),
            ManagerAttempt::Rejected(message) => return Err(message),
            ManagerAttempt::Unreachable(message) => unreachable = Some(message),
        }
    }
    let _ = unreachable;
    submit_api(request, &library, &api_url, db_path, id, stop, label)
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
    run_api_job(api_url, &file, request, db_path, id, stop, label)
}

enum ManagerAttempt {
    Done(String),
    Rejected(String),
    Unreachable(String),
}

fn manager_targets(conn: &Connection) -> Result<Vec<(String, Ipv4Addr, u16)>, String> {
    let consoles = consoles::list(conn).map_err(|err| err.to_string())?;
    let mut targets = Vec::new();
    for console in consoles {
        if console.kind == "playstation" || !console.engine_running {
            continue;
        }
        if console.environment.as_deref() == Some("host-preview") {
            continue;
        }
        let Ok(ip) = console.address.parse::<Ipv4Addr>() else {
            continue;
        };
        if !allowed_address(ip) || console.port == 0 {
            continue;
        }
        if probe::probe_manager(ip, console.port, Duration::from_millis(700)).is_err() {
            continue;
        }
        targets.push((format!("{}:{}", console.address, console.port), ip, console.port));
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

fn run_manager_job(
    ip: Ipv4Addr,
    port: u16,
    operation: &str,
    save_id: &str,
    request: &SaveJobRequest,
    stop: &AtomicBool,
) -> ManagerAttempt {
    if stop.load(Ordering::SeqCst) {
        return ManagerAttempt::Rejected("cancelled".into());
    }
    let url = format!("http://{ip}:{port}/v1/jobs");
    let body = manager_body(operation, save_id, request);
    match post_json(&url, &body) {
        Ok(value) => match outcome(&value, operation) {
            Ok(summary) => ManagerAttempt::Done(summary),
            Err(message) => ManagerAttempt::Rejected(message),
        },
        Err(message) if message == "unreachable" => {
            ManagerAttempt::Unreachable("The Velocity manager did not answer.".into())
        }
        Err(message) => ManagerAttempt::Rejected(message),
    }
}

fn run_manager_upload(
    ip: Ipv4Addr,
    port: u16,
    request: &SaveJobRequest,
    library: &Option<String>,
    stop: &AtomicBool,
) -> ManagerAttempt {
    let file = match payload_for_request(request, library) {
        Ok(file) => file,
        Err(message) => return ManagerAttempt::Rejected(message),
    };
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
    run_manager_job(ip, port, &request.operation, save_id, request, stop)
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
    let submitted = client
        .post(format!("{base}/v1/jobs"))
        .json(&api_job_body(request))
        .send()
        .map_err(|_| "Velocity could not be reached. Keep this window open, or try again.".to_string())?;
    if !submitted.status().is_success() {
        return Err("Velocity did not accept the job.".into());
    }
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
    poll_api(&client, base, job_id, read_token, db_path, id, stop, label)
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
) -> Result<FinishedJob, String> {
    let deadline = Instant::now() + API_WAIT;
    loop {
        if stop.load(Ordering::SeqCst) {
            let _ = cancel_api(client, base, job_id, read_token);
            return Err("cancelled".into());
        }
        if Instant::now() >= deadline {
            return Err("Velocity did not finish the job yet. Try again in a little while.".into());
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
                fetch_named_output(base, job_id, read_token, &result, db_path, id)
            } else {
                None
            };
            return Ok(FinishedJob { summary, output_path });
        }
        thread::sleep(Duration::from_secs(1));
    }
}

fn cancel_api(client: &reqwest::blocking::Client, base: &str, job_id: &str, read_token: &str) -> Result<(), String> {
    let _ = client
        .post(format!("{base}/v1/jobs/{job_id}/cancel"))
        .bearer_auth(read_token)
        .send();
    Ok(())
}

fn post_json(url: &str, body: &serde_json::Value) -> Result<serde_json::Value, String> {
    let client = http_client(Duration::from_secs(60))?;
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

fn finished(summary: String) -> FinishedJob {
    FinishedJob {
        summary,
        output_path: None,
    }
}

pub(crate) fn api_wait_phase(state: &str) -> Option<&'static str> {
    match state {
        "queued" | "holding" => Some(QUEUE_WAIT),
        "claimed" => Some(WORKING),
        _ => None,
    }
}

pub(crate) fn preferred_output(result: &serde_json::Value) -> Option<&'static str> {
    let outputs = result.get("outputs")?.as_array()?;
    OUTPUT_ORDER.iter().copied().find(|name| {
        outputs
            .iter()
            .any(|item| item.get("id").and_then(|value| value.as_str()) == Some(*name))
    })
}

fn output_file_name(name: &str) -> String {
    match name {
        "inspect-report" => "inspect-report.json".into(),
        "validate-report" => "validate-report.json".into(),
        "transform-report" => "transform-report.json".into(),
        "save-image" => "save-image.bin".into(),
        "save-tree" => "save-tree.bin".into(),
        _ => "result.bin".into(),
    }
}

fn fetch_named_output(
    base: &str,
    job_id: &str,
    read_token: &str,
    result: &serde_json::Value,
    db_path: &Path,
    id: i64,
) -> Option<String> {
    let name = preferred_output(result)?;
    let client = http_client(Duration::from_secs(120)).ok()?;
    let response = client
        .get(format!("{base}/v1/jobs/{job_id}/outputs/{name}"))
        .bearer_auth(read_token)
        .send()
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let bytes = response.bytes().ok()?;
    if bytes.is_empty() {
        return None;
    }
    let dir = db_path.parent()?.join("job-results").join(id.to_string());
    fs::create_dir_all(&dir).ok()?;
    let path = dir.join(output_file_name(name));
    fs::write(&path, &bytes).ok()?;
    Some(path.to_string_lossy().into_owned())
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
        assert!(body.get("read_token").is_none());
    }

    #[test]
    fn artifact_name_drops_unsafe_characters() {
        assert_eq!(artifact_name("my save.bin"), "mysave.bin");
        assert_eq!(artifact_name("@@@"), "save.bin");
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
}
