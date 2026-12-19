//! Restore a local Data Transfer backup onto a paired PlayStation.

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use rusqlite::Connection;
use serde::Serialize;

use super::backup;
use super::consoles;
use super::dt_download;
use super::dt_upload::{self, UploadProgress, UploadSource, UploadTarget};
use super::pairing;
use super::paths::path_to_string;
use super::settings;
use crate::error::CoreError;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreStatus {
    pub active: bool,
    pub console_id: Option<String>,
    pub console_name: Option<String>,
    pub phase: String,
    pub current_entry_id: Option<u32>,
    pub completed_entries: u32,
    pub total_entries: u32,
    pub bytes_sent: u64,
    pub backup_path: Option<String>,
    pub error: Option<String>,
    pub done: bool,
    pub generation: u64,
}

impl Default for RestoreStatus {
    fn default() -> Self {
        Self {
            active: false,
            console_id: None,
            console_name: None,
            phase: "Restore is not running.".into(),
            current_entry_id: None,
            completed_entries: 0,
            total_entries: 0,
            bytes_sent: 0,
            backup_path: None,
            error: None,
            done: false,
            generation: 0,
        }
    }
}

struct RestoreSession {
    status: Mutex<RestoreStatus>,
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
    generation: u64,
}

pub struct RestoreRuntime {
    session: Mutex<Option<Arc<RestoreSession>>>,
    generation: AtomicU64,
}

impl RestoreRuntime {
    pub fn new() -> Self {
        Self {
            session: Mutex::new(None),
            generation: AtomicU64::new(0),
        }
    }

    pub fn start(
        &self,
        conn: &Connection,
        console_id: &str,
        backup_path: &str,
        backup_active: bool,
        selected_entry_ids: Vec<u32>,
    ) -> Result<RestoreStatus, CoreError> {
        if selected_entry_ids.is_empty() {
            return Err(CoreError::InvalidSetting("Choose at least one save to upload.".into()));
        }
        let console = require_paired_console(conn, console_id, backup_active)?;
        let backup_dir = require_backup_dir(conn, backup_path)?;
        let display_path = path_to_string(&backup_dir);
        self.start_with_source(
            conn,
            console,
            display_path,
            UploadSource::Backup {
                backup_dir,
                selected_entry_ids,
            },
        )
    }

    pub fn start_single_file(
        &self,
        conn: &Connection,
        console_id: &str,
        file_paths: &[String],
        title_id: &str,
        user_id: &str,
        backup_active: bool,
    ) -> Result<RestoreStatus, CoreError> {
        let console = require_paired_console(conn, console_id, backup_active)?;
        if file_paths.is_empty() {
            return Err(CoreError::InvalidPath(
                "Choose at least one save file or folder from this computer.".into(),
            ));
        }
        let mut files = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut first_canonical: Option<PathBuf> = None;
        for file_path in file_paths {
            let candidate = PathBuf::from(file_path);
            if !candidate.is_absolute() {
                return Err(CoreError::InvalidPath(
                    "Choose a save file from this computer.".into(),
                ));
            }
            let canonical = candidate.canonicalize().map_err(|_| {
                CoreError::InvalidPath("That save is not on this computer.".into())
            })?;
            if first_canonical.is_none() {
                first_canonical = Some(canonical.clone());
            }
            for item in dt_upload::collect_save_files(&canonical).map_err(CoreError::InvalidPath)? {
                if seen.insert(item.clone()) {
                    files.push(item);
                }
            }
        }
        let title = title_id.trim().to_ascii_uppercase();
        if title.len() != 9
            || !(title.starts_with("PPSA") || title.starts_with("CUSA"))
            || !title[4..].chars().all(|c| c.is_ascii_digit())
        {
            return Err(CoreError::InvalidSetting(
                "Enter a valid PlayStation Title ID (for example PPSA01234 or CUSA00000).".into(),
            ));
        }
        let uid = user_id.trim().to_ascii_lowercase();
        if uid.len() != 8 || !uid.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(CoreError::InvalidSetting(
                "Choose the PS5 user this save belongs to. Download from this PS5 first if the list is empty.".into(),
            ));
        }
        let template = catalogue_for_user(conn, &console.id, &uid)?;
        let display_path = match first_canonical {
            Some(first) if files.len() == 1 => path_to_string(&first),
            Some(first) => format!("{} (+{} more)", path_to_string(&first), files.len() - 1),
            None => String::new(),
        };
        self.start_with_source(
            conn,
            console,
            display_path,
            UploadSource::SingleFile {
                files,
                title_id: title,
                user_id: uid,
                template,
            },
        )
    }

    fn start_with_source(
        &self,
        conn: &Connection,
        console: consoles::ConsoleRecord,
        display_path: String,
        source: UploadSource,
    ) -> Result<RestoreStatus, CoreError> {
        let key_source = pairing::key_source_for_console(conn, &console)?.ok_or_else(|| {
            CoreError::InvalidConsole("Velocity could not find a key source for this restore.".into())
        })?;
        let ps5_ip: Ipv4Addr = console.address.parse().map_err(|_| {
            CoreError::InvalidConsole("The saved PlayStation address is not valid.".into())
        })?;
        let bind_ip = pairing::local_ipv4_for(ps5_ip)?;
        let host_id = pairing::local_host_id(conn)?;
        let sockets = dt_upload::bind_upload_ports(bind_ip)?;

        self.cancel(None)?;
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let session = Arc::new(RestoreSession {
            generation,
            stop: Arc::new(AtomicBool::new(false)),
            status: Mutex::new(RestoreStatus {
                active: true,
                console_id: Some(console.id.clone()),
                console_name: Some(console.name.clone()),
                phase: "Starting restore…".into(),
                current_entry_id: None,
                completed_entries: 0,
                total_entries: 0,
                bytes_sent: 0,
                backup_path: Some(display_path),
                error: None,
                done: false,
                generation,
            }),
            thread: Mutex::new(None),
        });
        let worker = Arc::clone(&session);
        let firmware = console
            .firmware
            .clone()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "00000000".into());
        let host_name = settings::pairing_host_name(conn)?;
        let target = UploadTarget {
            ps5_ip,
            bind_ip,
            host_id,
            firmware,
            source,
            host_name,
        };
        let stop = Arc::clone(&session.stop);
        let handle = thread::spawn(move || {
            let mut progress = SessionProgress {
                session: Arc::clone(&worker),
            };
            let result = dt_upload::serve_upload(sockets, target, key_source, stop, &mut progress);
            match result {
                Ok(()) => set_status(&worker, |status| {
                    status.active = false;
                    status.done = true;
                    status.current_entry_id = None;
                }),
                Err(err) => set_status(&worker, |status| {
                    status.active = false;
                    status.done = true;
                    status.error = Some(err.clone());
                    status.phase = if err == "Restore cancelled." {
                        "Restore cancelled.".into()
                    } else {
                        format!("Restore stopped. {err}")
                    };
                }),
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

    pub fn status(&self) -> Result<RestoreStatus, CoreError> {
        let guard = self.session.lock().map_err(|_| CoreError::Lock)?;
        Ok(match guard.as_ref() {
            Some(session) => session
                .status
                .lock()
                .map(|status| status.clone())
                .map_err(|_| CoreError::Lock)?,
            None => RestoreStatus::default(),
        })
    }

    pub fn cancel(&self, generation: Option<u64>) -> Result<RestoreStatus, CoreError> {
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
                None => return Ok(RestoreStatus::default()),
            }
        }
        if let Some(session) = guard.take() {
            session.stop.store(true, Ordering::SeqCst);
            if let Ok(mut thread) = session.thread.lock() {
                drop(thread.take());
            }
        }
        Ok(RestoreStatus {
            phase: "Restore cancelled.".into(),
            done: true,
            ..RestoreStatus::default()
        })
    }
}

struct SessionProgress {
    session: Arc<RestoreSession>,
}

impl UploadProgress for SessionProgress {
    fn phase(&mut self, message: &str) {
        set_status(&self.session, |status| {
            status.phase = message.into();
        });
    }

    fn entry(&mut self, entry_id: u32, completed: usize, total: usize) {
        set_status(&self.session, |status| {
            status.current_entry_id = Some(entry_id);
            status.completed_entries = completed as u32;
            status.total_entries = total as u32;
        });
    }
}

fn set_status(session: &RestoreSession, update: impl FnOnce(&mut RestoreStatus)) {
    if let Ok(mut status) = session.status.lock() {
        update(&mut status);
    }
}

/// Newest downloaded catalogue that lists `user_id`, preferring downloads from
/// the target console. The upload reuses its schema and the user's real row.
fn catalogue_for_user(
    conn: &Connection,
    console_id: &str,
    user_id: &str,
) -> Result<PathBuf, CoreError> {
    let root = backup::backup_root(conn)?;
    let mut candidates: Vec<(bool, String, PathBuf)> = Vec::new();
    if let Ok(consoles) = std::fs::read_dir(&root) {
        for console_entry in consoles.flatten() {
            let console_path = console_entry.path();
            if !console_path.is_dir() {
                continue;
            }
            let same_console = console_entry.file_name().to_string_lossy() == console_id;
            let Ok(stamps) = std::fs::read_dir(&console_path) else {
                continue;
            };
            for stamp_entry in stamps.flatten() {
                let metadata = stamp_entry.path().join("metadata.db");
                if metadata.is_file() {
                    let stamp = stamp_entry.file_name().to_string_lossy().into_owned();
                    candidates.push((same_console, stamp, metadata));
                }
            }
        }
    }
    candidates.sort_by(|left, right| right.0.cmp(&left.0).then(right.1.cmp(&left.1)));
    for (_, _, metadata) in candidates {
        if dt_download::list_users(&metadata)
            .iter()
            .any(|user| user.user_id == user_id)
        {
            return Ok(metadata);
        }
    }
    Err(CoreError::InvalidSetting(format!(
        "Velocity has no download that lists PS5 user {user_id}. Download from this PS5 first so Velocity can use its save catalogue."
    )))
}

fn require_paired_console(
    conn: &Connection,
    console_id: &str,
    backup_active: bool,
) -> Result<consoles::ConsoleRecord, CoreError> {
    if backup_active {
        return Err(CoreError::InvalidConsole(
            "A backup is already running. Wait for it to finish before restoring.".into(),
        ));
    }
    let console = consoles::get(conn, console_id)?.ok_or_else(|| {
        CoreError::InvalidConsole("That console is not in the local registry.".into())
    })?;
    if console.kind != "playstation" || console.link_state != "linked" {
        return Err(CoreError::InvalidConsole(
            "Pair this PlayStation before restoring saves.".into(),
        ));
    }
    let _prefix = consoles::approval_prefix(conn, console_id)?.ok_or_else(|| {
        CoreError::InvalidConsole(
            "This PlayStation has no saved pairing prefix for Data Transfer.".into(),
        )
    })?;
    Ok(console)
}

fn require_backup_dir(conn: &Connection, backup_path: &str) -> Result<PathBuf, CoreError> {
    let root = backup::backup_root(conn)?;
    let candidate = PathBuf::from(backup_path);
    if !candidate.is_absolute() {
        return Err(CoreError::InvalidPath(
            "Choose a backup folder from this computer.".into(),
        ));
    }
    let root = root.canonicalize().map_err(CoreError::Io)?;
    let dir = candidate.canonicalize().map_err(|_| {
        CoreError::InvalidPath("That backup folder is not on this computer.".into())
    })?;
    if !dir.starts_with(&root) {
        return Err(CoreError::InvalidPath(
            "Restore only uses backups in the backup folder.".into(),
        ));
    }
    let has_manifest = dir.join("manifest.json").is_file();
    let has_catalogue = dir.join("metadata.db").is_file();
    if !has_manifest || !has_catalogue {
        return Err(CoreError::InvalidPath(
            "This backup is incomplete (missing the save catalogue). Use a finished Ready backup, or run Backup again and let it finish before uploading.".into(),
        ));
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::db;
    use std::fs;

    #[test]
    fn refuses_a_missing_console() {
        let dir = std::env::temp_dir().join(format!("velocity-restore-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let conn = db::open(&dir.join("velocity.db")).unwrap();
        db::migrate(&conn).unwrap();
        let runtime = RestoreRuntime::new();
        let err = runtime
            .start(&conn, "missing", "/tmp", false, vec![1])
            .unwrap_err();
        assert!(format!("{err}").contains("registry") || format!("{err}").contains("Pair"));
        let _ = fs::remove_dir_all(&dir);
    }
}
