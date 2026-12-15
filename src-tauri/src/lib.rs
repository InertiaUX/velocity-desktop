mod commands;
pub mod core;
mod error;

use tauri::Manager;

use core::CoreState;
use core::paths::AppPaths;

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
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let paths = AppPaths::from_app(app.handle())?;
            let state = CoreState::open(paths)?;
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::core_status,
            commands::get_settings,
            commands::update_settings,
            commands::list_activity,
            commands::list_library,
            commands::list_consoles,
            commands::add_console,
            commands::discover_consoles,
            commands::refresh_consoles,
            commands::probe_console,
            commands::discover_playstations,
            commands::add_playstation,
            commands::find_usb_accounts,
            commands::link_console,
            commands::start_pairing,
            commands::pairing_status,
            commands::cancel_pairing,
            commands::unpair_console,
            commands::forget_console,
            commands::start_console_backup,
            commands::backup_status,
            commands::cancel_backup,
            commands::list_backup_runs
        ])
        .run(tauri::generate_context!())
        .expect("error while running Velocity Desktop");
}
