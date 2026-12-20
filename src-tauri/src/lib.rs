mod commands;
pub mod core;
mod error;

use std::sync::Mutex;
use tauri::{Emitter, Manager};

use core::CoreState;
use core::paths::AppPaths;

#[derive(Default)]
struct OpenedFiles(Mutex<Vec<String>>);

#[tauri::command]
fn take_opened_files(state: tauri::State<'_, OpenedFiles>) -> Vec<String> {
    std::mem::take(&mut *state.0.lock().unwrap_or_else(|error| error.into_inner()))
}

pub fn run_cli() -> bool {
    #[cfg(target_os = "linux")]
    {
        let mut args = std::env::args();
        let _ = args.next();
        if args.next().as_deref() == Some("--velocity-pair-bind") {
            std::process::exit(core::pairing_bind::run_helper(args));
        }
    }
    false
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            let paths = args.into_iter().skip(1).collect::<Vec<_>>();
            if !paths.is_empty() {
                let state = app.state::<OpenedFiles>();
                state.0.lock().unwrap_or_else(|error| error.into_inner()).extend(paths.clone());
                let _ = app.emit("velocity-open-files", paths);
            }
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_focus();
            }
        }))
        .manage(OpenedFiles::default())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let startup_paths = std::env::args().skip(1).filter(|arg| !arg.starts_with('-')).collect::<Vec<_>>();
            app.state::<OpenedFiles>()
                .0
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .extend(startup_paths);
            let paths = AppPaths::from_app(app.handle())?;
            let state = CoreState::open(paths)?;
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            take_opened_files,
            commands::core_status,
            commands::get_settings,
            commands::update_settings,
            commands::report_client_error,
            commands::export_debug_log,
            commands::list_activity,
            commands::list_library,
            commands::import_library_save,
            commands::list_consoles,
            commands::add_console,
            commands::discover_consoles,
            commands::refresh_consoles,
            commands::probe_console,
            commands::discover_playstations,
            commands::add_playstation,
            commands::list_accounts,
            commands::check_accounts,
            commands::add_psn_account,
            commands::remove_account,
            commands::find_usb_accounts,
            commands::link_console,
            commands::start_pairing,
            commands::pairing_status,
            commands::cancel_pairing,
            commands::unpair_console,
            commands::rename_console,
            commands::forget_console,
            commands::start_console_backup,
            commands::backup_folder_space,
            commands::backup_status,
            commands::cancel_backup,
            commands::choose_console_backup,
            commands::finish_console_backup,
            commands::confirm_console_backup,
            commands::list_backup_runs,
            commands::start_console_restore,
            commands::list_upload_folder_files,
            commands::start_single_save_restore,
            commands::restore_status,
            commands::cancel_restore,
            commands::start_save_job,
            commands::list_save_jobs,
            commands::cancel_save_job,
            commands::save_job_result,
            commands::inspect_community_save,
            commands::prepare_community_share,
            commands::github_account,
            commands::start_github_connect,
            commands::github_connect_status,
            commands::disconnect_github,
            commands::start_github_share,
            commands::github_share_status,
            commands::cancel_github_share,
            commands::fetch_title_cover,
            commands::list_community_saves,
            commands::verify_community_release,
            commands::start_community_download,
            commands::community_download_status,
            commands::cancel_community_download,
            commands::console_workspace,
            commands::stop_console_payload,
            commands::engine_payload_status,
            commands::fetch_latest_engine_payload,
            commands::send_engine_payload,
            commands::modules_folder,
            commands::community_module_source,
            commands::inspect_module_folder,
            commands::install_module_folder,
            commands::uninstall_module
        ])
        .build(tauri::generate_context!())
        .expect("error while building Velocity Desktop")
        .run(|app, event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Opened { urls } = event {
                let paths = urls.into_iter()
                    .filter_map(|url| url.to_file_path().ok())
                    .map(|path| path.to_string_lossy().into_owned())
                    .collect::<Vec<_>>();
                if !paths.is_empty() {
                    app.state::<OpenedFiles>()
                        .0
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .extend(paths.clone());
                    let _ = app.emit("velocity-open-files", paths);
                }
            }
        });
}
