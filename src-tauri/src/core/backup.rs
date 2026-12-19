//! Desktop download job for a paired PlayStation over Data Transfer.
//!
//! The console stays connected after the catalogue arrives. The user chooses
//! which saves to copy, and can copy another batch before finishing.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rusqlite::Connection;
use serde::Serialize;

use super::consoles;
use super::db;
use super::dt_download::{
    self, DownloadPick, DownloadProgress, DownloadTarget, SaveChoice, TransferProgress, backup_stamp,
};
use super::pairing;
use super::paths::{self, path_to_string};
use super::settings;
use crate::error::CoreError;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupStatus {
    pub active: bool,
    pub console_id: Option<String>,
    pub console_name: Option<String>,
    pub phase: String,
    pub current_entry_id: Option<u32>,
    pub completed_entries: u32,
    pub total_entries: u32,
    pub bytes_written: u64,
    /// True while a chosen save is still arriving.
    pub transferring: bool,
    pub current_file: Option<String>,
    pub bytes_received: u64,
    pub bytes_total: Option<u64>,
    pub output_dir: Option<String>,
    pub error: Option<String>,
    pub done: bool,
    pub generation: u64,
    /// True while the console session is open and waiting for a selection.
    pub awaiting_selection: bool,
    pub choices: Vec<SaveChoice>,
    /// True until the user says they are at the PS5 for the power button.
    pub awaiting_ready: bool,
    /// Unix millis when the power-button window ends. Empty when it is not open.
    pub power_deadline_unix_ms: Option<u64>,
    /// Length of that window, in milliseconds.
    pub power_window_ms: u64,
    /// True while the console is building the save list.
    pub preparing: bool,
    /// Free space on the drive that holds the backup folder.
    pub free_bytes: Option<u64>,
}

impl Default for BackupStatus {
    fn default() -> Self {
        Self {
            active: false,
            console_id: None,
            console_name: None,
            phase: "Backup is not running.".into(),
            current_entry_id: None,
            completed_entries: 0,
            total_entries: 0,
            bytes_written: 0,
            transferring: false,
            current_file: None,
            bytes_received: 0,
            bytes_total: None,
            output_dir: None,
            error: None,
            done: false,
            generation: 0,
            awaiting_selection: false,
            choices: Vec::new(),
            awaiting_ready: false,
            power_deadline_unix_ms: None,
            power_window_ms: 0,
            preparing: false,
            free_bytes: None,
        }
    }
}

struct BackupSession {
    status: Mutex<BackupStatus>,
    stop: AtomicBool,
    thread: Mutex<Option<JoinHandle<()>>>,
    generation: u64,
    pick_tx: Sender<DownloadPick>,
    pick_rx: Mutex<Receiver<DownloadPick>>,
    ready_tx: Sender<()>,
    ready_rx: Mutex<Receiver<()>>,
}

pub struct BackupRuntime {
    session: Mutex<Option<Arc<BackupSession>>>,
    generation: AtomicU64,
}

impl BackupRuntime {
    pub fn new() -> Self {
        Self {
            session: Mutex::new(None),
            generation: AtomicU64::new(0),
        }
    }

    pub fn start(&self, conn: &Connection, console_id: &str) -> Result<BackupStatus, CoreError> {
        let console = consoles::get(conn, console_id)?.ok_or_else(|| {
            CoreError::InvalidConsole("That console is not in the local registry.".into())
        })?;
        if console.kind != "playstation" {
            return Err(CoreError::InvalidConsole(
                "Backup is only for a paired PlayStation.".into(),
            ));
        }
        if console.link_state != "linked" {
            return Err(CoreError::InvalidConsole(
                "Pair this PlayStation before backing up saves.".into(),
            ));
        }
        let prefix = consoles::approval_prefix(conn, console_id)?.ok_or_else(|| {
            CoreError::InvalidConsole(
                "This PlayStation has no saved pairing prefix for Data Transfer backup.".into(),
            )
        })?;
        let root = backup_root(conn)?;
        let free = paths::available_bytes(&root)?;
        if free == 0 {
            return Err(CoreError::InvalidPath(
                "The backup folder has no free space. Free up space on that drive, or choose a different backup folder that has enough room.".into(),
            ));
        }
        let stamp = backup_stamp();
        let output = root.join(&console.id).join(&stamp);
        fs::create_dir_all(&output).map_err(CoreError::Io)?;

        self.cancel(None)?;

        let key_source = pairing::key_source_for_console(conn, &console)?.ok_or_else(|| {
            CoreError::InvalidConsole(
                "Velocity could not find a key source for this backup.".into(),
            )
        })?;
        let saved = consoles::dt_profile(conn, console_id)?;
        let hardware_id = saved.map(|(hardware, _)| hardware).unwrap_or(3);
        let saved_variant = saved.map(|(_, variant)| variant);
        let db_path = conn.path().map(PathBuf::from);

        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let (pick_tx, pick_rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let session = Arc::new(BackupSession {
            generation,
            stop: AtomicBool::new(false),
            status: Mutex::new(BackupStatus {
                active: true,
                console_id: Some(console.id.clone()),
                console_name: Some(console.name.clone()),
                phase: "Starting download…".into(),
                current_entry_id: None,
                completed_entries: 0,
                total_entries: 0,
                bytes_written: 0,
                transferring: false,
                current_file: None,
                bytes_received: 0,
                bytes_total: None,
                output_dir: Some(path_to_string(&output)),
                error: None,
                done: false,
                generation,
                awaiting_selection: false,
                choices: Vec::new(),
                awaiting_ready: false,
                power_deadline_unix_ms: None,
                power_window_ms: 0,
                preparing: false,
                free_bytes: Some(free),
            }),
            thread: Mutex::new(None),
            pick_tx,
            pick_rx: Mutex::new(pick_rx),
            ready_tx,
            ready_rx: Mutex::new(ready_rx),
        });

        let worker = Arc::clone(&session);
        let target = DownloadTarget {
            address: console.address.clone(),
            host_id: console.host_id.clone(),
            firmware: console.firmware.clone(),
            approval_prefix_hex: prefix,
            hardware_id,
            saved_variant,
        };
        let console_id_owned = console.id.clone();
        let handle = thread::spawn(move || {
            let names_db = db_path.clone();
            let mut progress = SessionProgress {
                session: Arc::clone(&worker),
                db_path,
                console_id: console_id_owned.clone(),
            };
            let result = dt_download::download_all(
                &target,
                &console_id_owned,
                &output,
                key_source.as_ref(),
                &worker.stop,
                &mut progress,
                names_db.as_deref(),
            );
            match result {
                Ok(manifest) => {
                    let count = manifest.entry_ids.len();
                    let bytes: u64 = manifest
                        .entries
                        .iter()
                        .flat_map(|entry| entry.files.iter().map(|file| file.size))
                        .sum();
                    set_status(&worker, |status| {
                        status.active = false;
                        status.done = true;
                        status.awaiting_selection = false;
                        status.awaiting_ready = false;
                        status.power_deadline_unix_ms = None;
                        status.power_window_ms = 0;
                        status.preparing = false;
                        status.total_entries = count as u32;
                        status.completed_entries = status.total_entries;
                        status.bytes_written = bytes;
                        status.transferring = false;
                        status.current_file = None;
                        if count == 0 {
                            status.output_dir = None;
                            status.phase = "Download closed. No saves were copied.".into();
                        } else {
                            status.phase = format!("Download finished. {count} save(s) copied.");
                        }
                    });
                }
                Err(err) => {
                    set_status(&worker, |status| {
                        status.active = false;
                        status.done = true;
                        status.transferring = false;
                        status.awaiting_selection = false;
                        status.awaiting_ready = false;
                        status.power_deadline_unix_ms = None;
                        status.power_window_ms = 0;
                        status.preparing = false;
                        status.error = Some(err.clone());
                        status.phase = if err == "Backup cancelled." {
                            "Backup cancelled.".into()
                        } else {
                            format!("Backup stopped. {err}")
                        };
                    });
                }
            }
        });
        *session.thread.lock().map_err(|_| CoreError::Lock)? = Some(handle);
        let status = session
            .status
            .lock()
            .map(|status| status.clone())
            .map_err(|_| CoreError::Lock)?;
        *self.session.lock().map_err(|_| CoreError::Lock)? = Some(session);
        Ok(status)
    }

    /// Copy the chosen catalogue ids on the open download session.
    pub fn choose(
        &self,
        generation: u64,
        entry_ids: Vec<u32>,
    ) -> Result<BackupStatus, CoreError> {
        if entry_ids.is_empty() {
            return Err(CoreError::InvalidConsole(
                "Select at least one save.".into(),
            ));
        }
        {
            let guard = self.session.lock().map_err(|_| CoreError::Lock)?;
            let session = guard.as_ref().ok_or_else(|| {
                CoreError::InvalidConsole("That download is no longer running.".into())
            })?;
            if session.generation != generation {
                return Err(CoreError::InvalidConsole(
                    "That download is no longer running.".into(),
                ));
            }
            let status = session.status.lock().map_err(|_| CoreError::Lock)?;
            if let Some(output) = status.output_dir.as_deref() {
                let needed = entry_ids
                    .iter()
                    .filter_map(|entry_id| {
                        status
                            .choices
                            .iter()
                            .find(|choice| choice.id == *entry_id && !choice.downloaded)
                    })
                    .map(|choice| choice.size)
                    .sum::<u64>();
                paths::require_download_space(Path::new(output), needed)?;
            }
        }
        self.submit_pick(generation, DownloadPick::Entries(entry_ids))
    }

    /// Disconnect the console without copying another save.
    pub fn finish(&self, generation: u64) -> Result<BackupStatus, CoreError> {
        self.submit_pick(generation, DownloadPick::Close)
    }

    /// The user is at the PS5 and can press the power button.
    pub fn confirm_ready(&self, generation: u64) -> Result<BackupStatus, CoreError> {
        let guard = self.session.lock().map_err(|_| CoreError::Lock)?;
        let session = guard.as_ref().ok_or_else(|| {
            CoreError::InvalidConsole("That download is no longer running.".into())
        })?;
        if session.generation != generation {
            return Err(CoreError::InvalidConsole(
                "That download is no longer running.".into(),
            ));
        }
        {
            let status = session.status.lock().map_err(|_| CoreError::Lock)?;
            if !status.awaiting_ready {
                return Err(CoreError::InvalidConsole(
                    "Velocity is not waiting for you to get ready.".into(),
                ));
            }
        }
        session.ready_tx.send(()).map_err(|_| {
            CoreError::InvalidConsole("That download is no longer running.".into())
        })?;
        session
            .status
            .lock()
            .map(|status| status.clone())
            .map_err(|_| CoreError::Lock)
    }

    fn submit_pick(&self, generation: u64, pick: DownloadPick) -> Result<BackupStatus, CoreError> {
        let guard = self.session.lock().map_err(|_| CoreError::Lock)?;
        let session = guard.as_ref().ok_or_else(|| {
            CoreError::InvalidConsole("That download is no longer running.".into())
        })?;
        if session.generation != generation {
            return Err(CoreError::InvalidConsole(
                "That download is no longer running.".into(),
            ));
        }
        {
            let status = session.status.lock().map_err(|_| CoreError::Lock)?;
            if !status.awaiting_selection {
                return Err(CoreError::InvalidConsole(
                    "Velocity is not waiting for a save selection.".into(),
                ));
            }
        }
        session.pick_tx.send(pick).map_err(|_| {
            CoreError::InvalidConsole("That download is no longer running.".into())
        })?;
        session
            .status
            .lock()
            .map(|status| status.clone())
            .map_err(|_| CoreError::Lock)
    }

    pub fn status(&self) -> Result<BackupStatus, CoreError> {
        let guard = self.session.lock().map_err(|_| CoreError::Lock)?;
        let mut status = match guard.as_ref() {
            Some(session) => session
                .status
                .lock()
                .map(|status| status.clone())
                .map_err(|_| CoreError::Lock)?,
            None => BackupStatus::default(),
        };
        if let Some(path) = status.output_dir.as_deref() {
            status.free_bytes = paths::available_bytes(Path::new(path)).ok();
        }
        Ok(status)
    }

    pub fn cancel(&self, generation: Option<u64>) -> Result<BackupStatus, CoreError> {
        let mut guard = self.session.lock().map_err(|_| CoreError::Lock)?;
        if let Some(generation) = generation {
            match guard.as_ref() {
                Some(session) if session.generation == generation => {}
                Some(session) => {
                    return session
                        .status
                        .lock()
                        .map(|status| status.clone())
                        .map_err(|_| CoreError::Lock);
                }
                None => return Ok(BackupStatus::default()),
            }
        }
        if let Some(session) = guard.take() {
            session.stop.store(true, Ordering::SeqCst);
            // Drop the join handle without waiting. Joining here freezes the UI
            // while the worker is stuck in connect, approval, or key derive.
            if let Ok(mut thread) = session.thread.lock() {
                drop(thread.take());
            }
        }
        Ok(BackupStatus {
            phase: "Backup cancelled.".into(),
            done: true,
            ..BackupStatus::default()
        })
    }
}

struct SessionProgress {
    session: Arc<BackupSession>,
    db_path: Option<PathBuf>,
    console_id: String,
}

impl DownloadProgress for SessionProgress {
    fn phase(&mut self, message: &str) {
        set_status(&self.session, |status| {
            status.phase = message.into();
        });
    }

    fn approved(&mut self, hardware_id: u32, variant: u32) {
        let Some(path) = self.db_path.as_ref() else {
            return;
        };
        if let Ok(conn) = db::open(path) {
            let _ = consoles::save_dt_profile(&conn, &self.console_id, hardware_id, variant);
        }
    }

    fn entry(&mut self, entry_id: u32, index: usize, total: usize) {
        set_status(&self.session, |status| {
            status.awaiting_selection = false;
            status.transferring = true;
            status.current_entry_id = Some(entry_id);
            status.completed_entries = index.saturating_sub(1) as u32;
            status.total_entries = total as u32;
        });
    }

    fn transfer(&mut self, update: &TransferProgress) {
        set_status(&self.session, |status| {
            status.transferring = true;
            status.current_file = Some(update.file_name.clone());
            status.bytes_received = update.bytes_received;
            status.bytes_total = update.bytes_total;
            status.bytes_written = update.bytes_received;
        });
    }

    fn confirm_ready(&mut self) -> Result<(), String> {
        set_status(&self.session, |status| {
            status.awaiting_ready = true;
            status.power_deadline_unix_ms = None;
            status.power_window_ms = 0;
            status.phase = "Stand at the PS5, then choose I'm ready.".into();
        });
        let rx = self
            .session
            .ready_rx
            .lock()
            .map_err(|_| "Desktop core database is busy.".to_string())?;
        loop {
            if self.session.stop.load(Ordering::SeqCst) {
                return Err("Backup cancelled.".into());
            }
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(()) => {
                    set_status(&self.session, |status| {
                        status.awaiting_ready = false;
                    });
                    return Ok(());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("Backup cancelled.".into());
                }
            }
        }
    }

    fn begin_power_window(&mut self, window: Duration) {
        let window_ms = u64::try_from(window.as_millis()).unwrap_or(0);
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let deadline = u64::try_from(now_ms).unwrap_or(0).saturating_add(window_ms);
        set_status(&self.session, |status| {
            status.awaiting_ready = false;
            status.power_window_ms = window_ms;
            status.power_deadline_unix_ms = Some(deadline);
            status.phase = "Press the power button until the PS5 beeps, then let go.".into();
        });
    }

    fn end_power_window(&mut self) {
        set_status(&self.session, |status| {
            status.power_deadline_unix_ms = None;
            status.power_window_ms = 0;
        });
    }

    fn begin_prepare(&mut self) {
        set_status(&self.session, |status| {
            status.preparing = true;
            status.awaiting_ready = false;
            status.power_deadline_unix_ms = None;
            status.power_window_ms = 0;
            status.phase = "Preparing to transfer".into();
        });
    }

    fn choose(&mut self, choices: &[SaveChoice]) -> Result<DownloadPick, String> {
        set_status(&self.session, |status| {
            status.preparing = false;
            status.awaiting_selection = true;
            status.transferring = false;
            status.current_file = None;
            status.choices = choices.to_vec();
            status.phase = if choices.is_empty() {
                "This console has no saves to copy. Finish to close the session.".into()
            } else {
                "Choose the saves to copy. The console stays connected until you finish.".into()
            };
        });
        let rx = self
            .session
            .pick_rx
            .lock()
            .map_err(|_| "Desktop core database is busy.".to_string())?;
        loop {
            if self.session.stop.load(Ordering::SeqCst) {
                return Err("Backup cancelled.".into());
            }
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(pick) => {
                    set_status(&self.session, |status| {
                        status.awaiting_selection = false;
                    });
                    return Ok(pick);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("Backup cancelled.".into());
                }
            }
        }
    }
}

fn set_status(session: &BackupSession, update: impl FnOnce(&mut BackupStatus)) {
    if let Ok(mut status) = session.status.lock() {
        update(&mut status);
    }
}

pub(crate) fn backup_root(conn: &Connection) -> Result<PathBuf, CoreError> {
    let settings = settings::load(conn)?;
    if let Some(path) = settings.backup_path.filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(path).join("Backups"));
    }
    if let Some(path) = settings.library_path.filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(path).join("Backups"));
    }
    Err(CoreError::InvalidSetting(
        "Choose a backup folder or library folder in Settings before backing up.".into(),
    ))
}

/// List recent backup folders under the configured backup root.
pub fn list_backup_runs(conn: &Connection) -> Result<Vec<BackupRun>, CoreError> {
    let root = match backup_root(conn) {
        Ok(path) => path,
        Err(_) => return Ok(Vec::new()),
    };
    if !root.is_dir() {
        return Ok(Vec::new());
    }
    let mut runs = Vec::new();
    let consoles = fs::read_dir(&root).map_err(CoreError::Io)?;
    for console_entry in consoles.flatten() {
        let console_path = console_entry.path();
        if !console_path.is_dir() {
            continue;
        }
        let console_id = console_entry.file_name().to_string_lossy().into_owned();
        let stamps = fs::read_dir(&console_path).map_err(CoreError::Io)?;
        for stamp_entry in stamps.flatten() {
            let stamp_path = stamp_entry.path();
            if !stamp_path.is_dir() {
                continue;
            }
            let stamp = stamp_entry.file_name().to_string_lossy().into_owned();
            let manifest_path = stamp_path.join("manifest.json");
            let metadata_path = stamp_path.join("metadata.db");
            let has_manifest = manifest_path.is_file() && metadata_path.is_file();
            let (mut saves, users) = if metadata_path.is_file() {
                (
                    dt_download::list_save_choices(&metadata_path).unwrap_or_default(),
                    dt_download::list_users(&metadata_path),
                )
            } else {
                (Vec::new(), Vec::new())
            };
            dt_download::fill_choice_names_with_conn(&mut saves, None);
            let titles = dt_download::list_titles(&saves);
            if has_manifest {
                if let Ok(bytes) = fs::read(&manifest_path) {
                    if let Ok(root) = serde_json::from_slice::<dt_download::RootManifest>(&bytes) {
                        saves.retain(|save| root.entry_ids.contains(&save.id));
                    }
                }
            }
            runs.push(BackupRun {
                console_id: console_id.clone(),
                stamp,
                path: path_to_string(&stamp_path),
                has_manifest,
                saves,
                users,
                titles,
            });
        }
    }
    runs.sort_by(|left, right| right.stamp.cmp(&left.stamp));
    Ok(runs)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupRun {
    pub console_id: String,
    pub stamp: String,
    pub path: String,
    pub has_manifest: bool,
    pub saves: Vec<SaveChoice>,
    pub users: Vec<dt_download::Ps5User>,
    pub titles: Vec<dt_download::Ps5Title>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::db;

    #[test]
    fn backup_folder_reports_free_space() {
        let dir = std::env::temp_dir().join(format!("velocity-backup-space-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let free = paths::available_bytes(&dir).unwrap();
        assert!(free > 0);
        let missing = dir.join("later").join("run");
        assert!(paths::available_bytes(&missing).unwrap() > 0);
        let message = paths::download_space_message(&dir, 5_000_000_000, 1_000_000_000);
        assert!(message.contains("Free up space"));
        assert!(message.contains("different backup folder"));
        let err = paths::require_download_space(&dir, u64::MAX).unwrap_err();
        assert!(format!("{err}").contains("Free up space"));
        assert!(format!("{err}").contains("different backup folder"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_unpaired_console() {
        let dir = std::env::temp_dir().join(format!("velocity-backup-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("velocity.db");
        let conn = db::open(&db_path).unwrap();
        db::migrate(&conn).unwrap();
        let runtime = BackupRuntime::new();
        let err = runtime.start(&conn, "missing").unwrap_err();
        assert!(format!("{err}").contains("not in the local registry") || format!("{err}").contains("console"));
        let _ = fs::remove_dir_all(&dir);
    }

    /// Live console backup. Requires Rock paired, on the home screen, and an
    /// enrolled velocity-engine worker for keys.
    #[test]
    #[ignore]
    fn live_backup_rock() {
        let db_path = PathBuf::from(std::env::var("HOME").unwrap())
            .join("Library/Application Support/com.inertinteractive.velocity.desktop/velocity.db");
        let conn = db::open(&db_path).expect("open live db");
        let runtime = BackupRuntime::new();
        let started = runtime
            .start(&conn, "ps5-78c881741992")
            .expect("start backup");
        println!("started {:?}", started);
        loop {
            let status = runtime.status().expect("status");
            println!(
                "phase={} done={} entries={}/{} bytes={} err={:?}",
                status.phase,
                status.done,
                status.completed_entries,
                status.total_entries,
                status.bytes_written,
                status.error
            );
            if status.done {
                if let Some(err) = status.error {
                    panic!("backup failed: {err}");
                }
                println!("output {:?}", status.output_dir);
                break;
            }
            thread::sleep(std::time::Duration::from_secs(2));
        }
    }
}
