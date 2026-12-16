pub mod accounts;
pub mod activity;
pub mod backup;
pub mod consoles;
pub mod db;
pub mod discover;
pub mod dt_download;
pub mod dt_session;
pub mod dt_upload;
pub mod library;
pub mod net;
pub mod pairing;
pub mod pairing_api;
pub mod pairing_bind;
pub mod pairing_dt;
pub mod paths;
pub mod playstation;
pub mod probe;
pub mod restore;
pub mod save_jobs;
pub mod settings;
pub mod sfo;
pub mod status;

use std::sync::Mutex;

use rusqlite::Connection;

use crate::error::CoreError;
use paths::AppPaths;

pub struct CoreState {
    pub db: Mutex<Connection>,
    pub paths: AppPaths,
    pub pairing: pairing::PairingRuntime,
    pub backup: backup::BackupRuntime,
    pub restore: restore::RestoreRuntime,
    pub save_jobs: save_jobs::SaveJobRuntime,
    /// Last save count from a library listing. Status reads this and does not scan the folder.
    pub library_count: Mutex<u32>,
}

impl CoreState {
    pub fn open(paths: AppPaths) -> Result<Self, CoreError> {
        paths.ensure()?;
        let conn = db::open(&paths.db_path)?;
        db::migrate(&conn)?;
        consoles::prune_placeholders(&conn)?;
        activity::record(&conn, "core", "Desktop core started")?;
        discover::start_background(paths.db_path.clone());
        let save_jobs = save_jobs::SaveJobRuntime::new(paths.db_path.clone());
        Ok(Self {
            db: Mutex::new(conn),
            paths,
            pairing: pairing::PairingRuntime::new(),
            backup: backup::BackupRuntime::new(),
            restore: restore::RestoreRuntime::new(),
            save_jobs,
            library_count: Mutex::new(0),
        })
    }
}
