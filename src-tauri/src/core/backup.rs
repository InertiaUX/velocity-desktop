//! Desktop backup-all job for a paired PlayStation over Data Transfer.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use rusqlite::Connection;
use serde::Serialize;

use super::consoles;
use super::db;
use super::dt_download::{self, DownloadProgress, DownloadTarget, backup_stamp};
use super::pairing;
use super::paths::path_to_string;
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
    pub output_dir: Option<String>,
    pub error: Option<String>,
    pub done: bool,
    pub generation: u64,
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
            output_dir: None,
            error: None,
            done: false,
            generation: 0,
        }
    }
}

struct BackupSession {
    status: Mutex<BackupStatus>,
    stop: AtomicBool,
    thread: Mutex<Option<JoinHandle<()>>>,
    generation: u64,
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
        let session = Arc::new(BackupSession {
            generation,
            stop: AtomicBool::new(false),
            status: Mutex::new(BackupStatus {
                active: true,
                console_id: Some(console.id.clone()),
                console_name: Some(console.name.clone()),
                phase: "Starting backup…".into(),
                current_entry_id: None,
                completed_entries: 0,
                total_entries: 0,
                bytes_written: 0,
                output_dir: Some(path_to_string(&output)),
                error: None,
                done: false,
                generation,
            }),
            thread: Mutex::new(None),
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
            );
            match result {
                Ok(manifest) => {
                    let bytes: u64 = manifest
                        .entries
                        .iter()
                        .flat_map(|entry| entry.files.iter().map(|file| file.size))
                        .sum();
                    set_status(&worker, |status| {
                        status.active = false;
                        status.done = true;
                        status.total_entries = manifest.entry_ids.len() as u32;
                        status.completed_entries = status.total_entries;
                        status.bytes_written = bytes;
                        status.phase = format!(
                            "Backup finished. {} save(s) written.",
                            manifest.entry_ids.len()
                        );
                    });
                }
                Err(err) => {
                    set_status(&worker, |status| {
                        status.active = false;
                        status.done = true;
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

    pub fn status(&self) -> Result<BackupStatus, CoreError> {
        let guard = self.session.lock().map_err(|_| CoreError::Lock)?;
        Ok(match guard.as_ref() {
            Some(session) => session
                .status
                .lock()
                .map(|status| status.clone())
                .map_err(|_| CoreError::Lock)?,
            None => BackupStatus::default(),
        })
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
            status.current_entry_id = Some(entry_id);
            status.completed_entries = index.saturating_sub(1) as u32;
            status.total_entries = total as u32;
            status.phase = format!("Downloading save {entry_id} ({index} of {total})");
        });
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
            let has_manifest = stamp_path.join("manifest.json").is_file();
            runs.push(BackupRun {
                console_id: console_id.clone(),
                stamp,
                path: path_to_string(&stamp_path),
                has_manifest,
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::db;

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
