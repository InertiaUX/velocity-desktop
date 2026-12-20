pub mod accounts;
pub mod activity;
pub mod backup;
pub mod community;
pub mod github_auth;
pub mod github_share;
pub mod issue_reports;
pub mod console_desk;
pub mod consoles;
pub mod db;
pub mod debug_log;
pub mod discover;
pub mod dt_download;
pub mod dt_session;
pub mod dt_upload;
pub mod library;
pub mod modules;
pub mod net;
pub mod payload_send;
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
pub mod title_catalog;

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
    pub community: community::CommunityRuntime,
    pub github_share: github_share::ShareRuntime,
    pub save_jobs: save_jobs::SaveJobRuntime,
    /// Last save count from a library listing. Status reads this and does not scan the folder.
    pub library_count: Mutex<u32>,
}

impl CoreState {
    pub fn open(paths: AppPaths) -> Result<Self, CoreError> {
        paths.ensure()?;
        debug_log::init(&paths.data_dir);
        debug_log::info(
            "core",
            &format!(
                "started version={} os={} arch={}",
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS,
                std::env::consts::ARCH
            ),
        );
        modules::ensure_folder(&paths.modules_dir)?;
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
            community: community::CommunityRuntime::new(),
            github_share: github_share::ShareRuntime::new(),
            save_jobs,
            library_count: Mutex::new(0),
        })
    }
}
