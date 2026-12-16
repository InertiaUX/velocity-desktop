use tauri::State;

use crate::core::CoreState;
use crate::core::accounts::{self, PsnAccount};
use crate::core::activity::{self, ActivityEvent};
use crate::core::consoles::{self, ConsoleRecord};
use crate::core::db;
use crate::core::discover;
use crate::core::library::{self, LibrarySave};
use crate::core::backup::{self, BackupRun, BackupStatus};
use crate::core::paths;
use crate::core::restore::RestoreStatus;
use crate::core::save_jobs::{self, SaveJob, SaveJobRequest};
use crate::core::pairing::{self, PairingStatus};
use crate::core::playstation;
use crate::core::settings::{self, DesktopSettings};
use crate::core::status::{self, CoreStatus};
use crate::error::CoreError;

#[tauri::command]
pub fn core_status(state: State<'_, CoreState>) -> Result<CoreStatus, String> {
    status::snapshot(&state).map_err(Into::into)
}

#[tauri::command]
pub fn get_settings(state: State<'_, CoreState>) -> Result<DesktopSettings, String> {
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    settings::load(&conn).map_err(Into::into)
}

#[tauri::command]
pub fn update_settings(
    state: State<'_, CoreState>,
    settings: DesktopSettings,
) -> Result<DesktopSettings, String> {
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    let saved = settings::update(&conn, settings).map_err(String::from)?;
    let library = saved.library_path.as_deref().unwrap_or("not set");
    let backups = saved.backup_path.as_deref().unwrap_or("not set");
    activity::record(
        &conn,
        "settings",
        &format!("Updated settings. Library: {library}. Backups: {backups}."),
    )
    .map_err(String::from)?;
    Ok(saved)
}

#[tauri::command]
pub fn list_activity(
    state: State<'_, CoreState>,
    limit: Option<u32>,
) -> Result<Vec<ActivityEvent>, String> {
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    activity::list(&conn, limit.unwrap_or(50).clamp(1, 200)).map_err(Into::into)
}

#[tauri::command]
pub async fn list_library(state: State<'_, CoreState>) -> Result<Vec<LibrarySave>, String> {
    let db_path = state.paths.db_path.clone();
    let saves = tauri::async_runtime::spawn_blocking(move || {
        let conn = db::open(&db_path).map_err(String::from)?;
        library::list(&conn).map_err(String::from)
    })
    .await
    .map_err(|err| err.to_string())??;
    if let Ok(mut count) = state.library_count.lock() {
        *count = saves.len() as u32;
    }
    Ok(saves)
}

#[tauri::command]
pub async fn import_library_save(state: State<'_, CoreState>, path: String) -> Result<String, String> {
    let db_path = state.paths.db_path.clone();
    let saved = tauri::async_runtime::spawn_blocking(move || {
        let conn = db::open(&db_path).map_err(String::from)?;
        let copied = library::import_save(&conn, &path).map_err(String::from)?;
        let already = std::path::Path::new(&path)
            .canonicalize()
            .ok()
            .is_some_and(|source| source == std::path::Path::new(&copied));
        if !already {
            activity::record(&conn, "library", "Added a save to the library.").map_err(String::from)?;
        }
        Ok::<String, String>(copied)
    })
    .await
    .map_err(|err| err.to_string())??;
    Ok(saved)
}

#[tauri::command]
pub fn list_consoles(state: State<'_, CoreState>) -> Result<Vec<ConsoleRecord>, String> {
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    consoles::list(&conn).map_err(Into::into)
}

#[tauri::command]
pub fn add_console(
    state: State<'_, CoreState>,
    address: String,
    port: Option<u16>,
) -> Result<ConsoleRecord, String> {
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    let saved = consoles::add_manual(&conn, &address, port).map_err(String::from)?;
    activity::record(
        &conn,
        "consoles",
        &format!("Added console {}:{}.", saved.address, saved.port),
    )
    .map_err(String::from)?;
    Ok(saved)
}

#[tauri::command]
pub async fn discover_consoles(state: State<'_, CoreState>) -> Result<Vec<ConsoleRecord>, String> {
    let db_path = state.paths.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = db::open(&db_path).map_err(String::from)?;
        let found = discover::scan_and_update(&conn).map_err(String::from)?;
        let running = found
            .iter()
            .filter(|console| console.engine_running)
            .count();
        activity::record(
            &conn,
            "consoles",
            &format!("Network scan finished. {running} Velocity manager(s) answered."),
        )
        .map_err(String::from)?;
        Ok(found)
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
pub async fn refresh_consoles(state: State<'_, CoreState>) -> Result<Vec<ConsoleRecord>, String> {
    let db_path = state.paths.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = db::open(&db_path).map_err(String::from)?;
        consoles::refresh_registered(&conn).map_err(String::from)
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
pub fn probe_console(state: State<'_, CoreState>, id: String) -> Result<ConsoleRecord, String> {
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    consoles::probe_id(&conn, &id).map_err(Into::into)
}

#[tauri::command]
pub fn rename_console(
    state: State<'_, CoreState>,
    id: String,
    name: String,
) -> Result<ConsoleRecord, String> {
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    let saved = consoles::rename(&conn, &id, &name).map_err(String::from)?;
    activity::record(&conn, "consoles", "Renamed a console.").map_err(String::from)?;
    Ok(saved)
}

#[tauri::command]
pub fn forget_console(state: State<'_, CoreState>, id: String) -> Result<(), String> {
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    let current = consoles::list(&conn)
        .map_err(String::from)?
        .into_iter()
        .find(|console| console.id == id)
        .or_else(|| {
            consoles::list_all(&conn)
                .ok()?
                .into_iter()
                .find(|console| console.id == id)
        });
    consoles::forget(&conn, &id).map_err(String::from)?;
    if let Some(console) = current {
        activity::record(
            &conn,
            "consoles",
            &format!("Removed console {}:{}.", console.address, console.port),
        )
        .map_err(String::from)?;
    }
    Ok(())
}

#[tauri::command]
pub async fn discover_playstations(
    state: State<'_, CoreState>,
) -> Result<Vec<ConsoleRecord>, String> {
    let db_path = state.paths.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = db::open(&db_path).map_err(String::from)?;
        let found = discover::apply_playstation_search(&conn).map_err(String::from)?;
        activity::record(
            &conn,
            "consoles",
            &format!("PlayStation search finished. {found} console(s) answered."),
        )
        .map_err(String::from)?;
        consoles::list(&conn).map_err(String::from)
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
pub async fn add_playstation(
    state: State<'_, CoreState>,
    address: String,
) -> Result<ConsoleRecord, String> {
    let db_path = state.paths.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = db::open(&db_path).map_err(String::from)?;
        let saved = consoles::add_playstation(&conn, &address).map_err(String::from)?;
        activity::record(
            &conn,
            "consoles",
            &format!("Saved PlayStation {}.", saved.address),
        )
        .map_err(String::from)?;
        Ok(saved)
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
pub fn list_accounts(state: State<'_, CoreState>) -> Result<Vec<PsnAccount>, String> {
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    accounts::list(&conn).map_err(Into::into)
}

#[tauri::command]
pub fn check_accounts(state: State<'_, CoreState>) -> Result<Vec<PsnAccount>, String> {
    let targets = {
        let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
        accounts::manager_targets(&conn).map_err(String::from)?
    };
    let found = accounts::fetch_manager_accounts(&targets);
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    let saved = accounts::check(&conn, &found).map_err(String::from)?;
    activity::record(&conn, "accounts", "Checked for accounts.").map_err(String::from)?;
    Ok(saved)
}

#[tauri::command]
pub fn add_psn_account(state: State<'_, CoreState>, psn: String) -> Result<Vec<PsnAccount>, String> {
    if let Some(account) = accounts::account_id_input(&psn) {
        let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
        accounts::remember(&conn, &account).map_err(String::from)?;
        activity::record(&conn, "accounts", "Saved an account ID.").map_err(String::from)?;
        return accounts::list(&conn).map_err(Into::into);
    }
    let name = accounts::require_psn(&psn).map_err(String::from)?;
    let (targets, api_url) = {
        let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
        let targets = accounts::manager_targets(&conn).map_err(String::from)?;
        let api_url = settings::pairing_api_url(&conn).map_err(String::from)?;
        (targets, api_url)
    };
    let found = if targets.is_empty() {
        None
    } else {
        accounts::lookup_psn(&targets, &name).ok().flatten()
    };
    let found = match found {
        Some(found) => Some(found),
        None => accounts::lookup_public(&api_url, &name).ok().flatten(),
    };
    let Some(found) = found else {
        return Err(accounts::LOOKUP_MISSED.into());
    };
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    accounts::remember(&conn, &found).map_err(String::from)?;
    activity::record(&conn, "accounts", "Saved a PSN account.").map_err(String::from)?;
    accounts::list(&conn).map_err(Into::into)
}

#[tauri::command]
pub fn remove_account(state: State<'_, CoreState>, account_hex: String) -> Result<Vec<PsnAccount>, String> {
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    accounts::remove(&conn, &account_hex).map_err(String::from)?;
    activity::record(&conn, "accounts", "Removed a PSN account.").map_err(String::from)?;
    accounts::list(&conn).map_err(Into::into)
}

#[tauri::command]
pub fn find_usb_accounts(path: String) -> Result<Vec<UsbAccount>, String> {
    playstation::find_usb_accounts(&path)
        .map(|accounts| {
            accounts
                .into_iter()
                .map(|account| UsbAccount {
                    hint: playstation::account_hint(&account.decimal),
                    hex: account.hex,
                })
                .collect()
        })
        .map_err(Into::into)
}

#[tauri::command]
pub fn link_console(
    state: State<'_, CoreState>,
    id: String,
    account_id: Option<String>,
    usb_path: Option<String>,
    usb_account: Option<String>,
) -> Result<ConsoleRecord, String> {
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    let saved = consoles::link_playstation(
        &conn,
        &id,
        account_id.as_deref(),
        usb_path.as_deref(),
        usb_account.as_deref(),
    )
    .map_err(String::from)?;
    activity::record(
        &conn,
        "consoles",
        &format!("Linked PlayStation {}.", saved.name),
    )
    .map_err(String::from)?;
    Ok(saved)
}

#[tauri::command]
pub fn start_pairing(state: State<'_, CoreState>, id: String) -> Result<PairingStatus, String> {
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    let status = state.pairing.start(&conn, &id).map_err(String::from)?;
    if let Some(name) = status.console_name.as_deref() {
        activity::record(
            &conn,
            "consoles",
            &format!("Started pairing network service for {name}."),
        )
        .map_err(String::from)?;
    }
    Ok(status)
}

#[tauri::command]
pub fn pairing_status(state: State<'_, CoreState>) -> Result<pairing::PairingStatus, String> {
    commit_captured_pairing(&state)?;
    state.pairing.status().map_err(Into::into)
}

/// Save an identifier the pairing listener read, and note it in the activity log.
fn commit_captured_pairing(state: &State<'_, CoreState>) -> Result<(), String> {
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    if let Some(saved) = state.pairing.commit_pending(&conn).map_err(String::from)? {
        activity::record(
            &conn,
            "consoles",
            &format!("Paired PlayStation {} from Data Transfer.", saved.name),
        )
        .map_err(String::from)?;
    }
    Ok(())
}

#[tauri::command]
pub fn cancel_pairing(
    state: State<'_, CoreState>,
    generation: Option<u64>,
) -> Result<pairing::PairingStatus, String> {
    // A capture that landed just before the cancel still gets saved.
    commit_captured_pairing(&state)?;
    state.pairing.cancel(generation).map_err(Into::into)
}

#[tauri::command]
pub fn unpair_console(state: State<'_, CoreState>, id: String) -> Result<ConsoleRecord, String> {
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    let saved = consoles::unpair_playstation(&conn, &id).map_err(String::from)?;
    activity::record(
        &conn,
        "consoles",
        &format!("Forgot pairing for PlayStation {}.", saved.name),
    )
    .map_err(String::from)?;
    Ok(saved)
}

#[tauri::command]
pub fn start_console_backup(
    state: State<'_, CoreState>,
    id: String,
) -> Result<BackupStatus, String> {
    if state.restore.status().map_err(String::from)?.active {
        return Err(
            "A restore is already running. Wait for it to finish before backing up.".into(),
        );
    }
    let status = {
        let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
        state.backup.start(&conn, &id).map_err(String::from)?
    };
    if let Some(name) = status.console_name.as_deref() {
        let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
        activity::record(
            &conn,
            "backups",
            &format!("Started Data Transfer backup for {name}."),
        )
        .map_err(String::from)?;
    }
    Ok(status)
}

#[tauri::command]
pub fn backup_status(state: State<'_, CoreState>) -> Result<BackupStatus, String> {
    state.backup.status().map_err(Into::into)
}

#[tauri::command]
pub fn cancel_backup(
    state: State<'_, CoreState>,
    generation: Option<u64>,
) -> Result<BackupStatus, String> {
    state.backup.cancel(generation).map_err(Into::into)
}

#[tauri::command]
pub fn choose_console_backup(
    state: State<'_, CoreState>,
    generation: u64,
    entry_ids: Vec<u32>,
) -> Result<BackupStatus, String> {
    state
        .backup
        .choose(generation, entry_ids)
        .map_err(Into::into)
}

#[tauri::command]
pub fn finish_console_backup(
    state: State<'_, CoreState>,
    generation: u64,
) -> Result<BackupStatus, String> {
    state.backup.finish(generation).map_err(Into::into)
}

#[tauri::command]
pub fn confirm_console_backup(
    state: State<'_, CoreState>,
    generation: u64,
) -> Result<BackupStatus, String> {
    state.backup.confirm_ready(generation).map_err(Into::into)
}

#[tauri::command]
pub fn backup_folder_space(state: State<'_, CoreState>) -> Result<u64, String> {
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    let root = backup::backup_root(&conn).map_err(String::from)?;
    paths::available_bytes(&root).map_err(Into::into)
}

#[tauri::command]
pub fn list_backup_runs(state: State<'_, CoreState>) -> Result<Vec<BackupRun>, String> {
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    backup::list_backup_runs(&conn).map_err(Into::into)
}

#[tauri::command]
pub fn start_console_restore(
    state: State<'_, CoreState>,
    id: String,
    path: String,
) -> Result<RestoreStatus, String> {
    let backup_active = state.backup.status().map_err(String::from)?.active;
    let status = {
        let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
        state
            .restore
            .start(&conn, &id, &path, backup_active)
            .map_err(String::from)?
    };
    if let Some(name) = status.console_name.as_deref() {
        let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
        activity::record(
            &conn,
            "backups",
            &format!("Started Data Transfer restore for {name}."),
        )
        .map_err(String::from)?;
    }
    Ok(status)
}

#[tauri::command]
pub fn restore_status(state: State<'_, CoreState>) -> Result<RestoreStatus, String> {
    state.restore.status().map_err(Into::into)
}

#[tauri::command]
pub fn cancel_restore(
    state: State<'_, CoreState>,
    generation: Option<u64>,
) -> Result<RestoreStatus, String> {
    state.restore.cancel(generation).map_err(Into::into)
}

#[tauri::command]
pub async fn start_save_job(
    state: State<'_, CoreState>,
    request: SaveJobRequest,
) -> Result<SaveJob, String> {
    let label = match request.operation.as_str() {
        "inspect" => "Inspect",
        "validate" => "Validate",
        "decrypt" => "Decrypt",
        "encrypt" => "Encrypt",
        "resign" => "Re-sign",
        "reregion" => "Change region",
        _ => "Save job",
    };
    let save_name = request.save_name.clone();
    let job = {
        let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
        state.save_jobs.start(&conn, request)?
    };
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    activity::record(
        &conn,
        "processing",
        &format!("Started {label} for {save_name}."),
    )
    .map_err(String::from)?;
    Ok(job)
}

#[tauri::command]
pub fn list_save_jobs(state: State<'_, CoreState>) -> Result<Vec<SaveJob>, String> {
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    save_jobs::list(&conn).map_err(Into::into)
}

#[tauri::command]
pub fn cancel_save_job(state: State<'_, CoreState>, id: i64) -> Result<(), String> {
    state.save_jobs.cancel(id)
}

#[tauri::command]
pub fn save_job_result(
    state: State<'_, CoreState>,
    id: i64,
    dest: String,
) -> Result<String, String> {
    let conn = state.db.lock().map_err(|_| CoreError::Lock)?;
    save_jobs::save_output_to(&conn, id, &dest)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsbAccount {
    pub hint: String,
    pub hex: String,
}
