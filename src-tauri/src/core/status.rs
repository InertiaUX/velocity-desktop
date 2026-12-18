use serde::Serialize;

use super::CoreState;
use super::consoles;
use super::settings::DesktopSettings;
use crate::error::CoreError;

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const CORE_API_VERSION: &str = "0.8.0";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreStatus {
    pub app_name: String,
    pub app_version: String,
    pub core_api_version: String,
    pub local_mode: bool,
    pub sqlite_ready: bool,
    pub data_dir: String,
    pub db_path: String,
    pub settings: DesktopSettings,
    pub console_count: u32,
    pub account_count: u32,
    pub library_count: u32,
    pub active_jobs: u32,
    pub backup_count: u32,
    pub worker_available: bool,
}

pub fn snapshot(state: &CoreState) -> Result<CoreStatus, CoreError> {
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    let settings = super::settings::load(&conn)?;
    Ok(CoreStatus {
        app_name: "Velocity Desktop".into(),
        app_version: APP_VERSION.into(),
        core_api_version: CORE_API_VERSION.into(),
        local_mode: true,
        sqlite_ready: true,
        data_dir: state.paths.data_dir.to_string_lossy().into_owned(),
        db_path: state.paths.db_path.to_string_lossy().into_owned(),
        settings,
        console_count: consoles::count(&conn)?,
        account_count: super::accounts::count(&conn)?,
        library_count: state.library_count.lock().map(|count| *count).unwrap_or(0),
        active_jobs: u32::from(state.backup.status()?.active)
            + u32::from(state.restore.status()?.active)
            + super::save_jobs::active_count(&conn)?,
        backup_count: super::backup::list_backup_runs(&conn)?.len() as u32,
        worker_available: consoles::any_engine_running(&conn)?,
    })
}
