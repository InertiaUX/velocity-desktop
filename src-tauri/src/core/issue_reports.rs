use std::path::Path;
use std::thread;
use std::time::Duration;

use rusqlite::Connection;
use serde::Serialize;

use super::{db, settings};

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Serialize)]
struct IssueReport {
    app_version: &'static str,
    os: &'static str,
    component: &'static str,
    operation: &'static str,
    error_code: &'static str,
}

fn os_name() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macos",
        "windows" => "windows",
        _ => "linux",
    }
}

fn error_code(message: &str) -> &'static str {
    let message = message.to_ascii_lowercase();
    if message.contains("timed out") || message.contains("did not finish") {
        "timeout"
    } else if message.contains("could not be reached")
        || message.contains("did not answer")
        || message.contains("could not take the save")
        || message.contains("did not return")
    {
        "network"
    } else if message.contains("not implemented") || message.contains("not available") {
        "unsupported"
    } else if message.contains("needs ")
        || message.contains("not found")
        || message.contains("not valid")
        || message.contains("does not contain")
    {
        "invalid_input"
    } else {
        "operation_failed"
    }
}

fn enabled_api(conn: &Connection) -> Option<String> {
    if !settings::error_reports_enabled(conn).ok()? {
        return None;
    }
    settings::pairing_api_url(conn).ok()
}

fn send_async(api_url: String, report: IssueReport) {
    thread::spawn(move || {
        let Ok(client) = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(4))
            .build()
        else {
            return;
        };
        let _ = client
            .post(format!("{}/v1/desktop/issues", api_url.trim_end_matches('/')))
            .json(&report)
            .send();
    });
}

pub fn report_client_error(db_path: &Path, error_code: &'static str) {
    if !matches!(error_code, "frontend_error" | "unhandled_promise") {
        return;
    }
    let Ok(conn) = db::open(db_path) else {
        return;
    };
    let Some(api_url) = enabled_api(&conn) else {
        return;
    };
    send_async(
        api_url,
        IssueReport {
            app_version: APP_VERSION,
            os: os_name(),
            component: "desktop_ui",
            operation: "app",
            error_code,
        },
    );
}

pub fn report_save_job_failure(db_path: &Path, id: i64, message: &str) {
    let Ok(conn) = db::open(db_path) else {
        return;
    };
    let Some(api_url) = enabled_api(&conn) else {
        return;
    };
    let operation = conn
        .query_row("SELECT operation FROM save_jobs WHERE id = ?1", [id], |row| {
            row.get::<_, String>(0)
        })
        .unwrap_or_default();
    let operation = match operation.as_str() {
        "inspect" => "inspect",
        "validate" => "validate",
        "decrypt" => "decrypt",
        "encrypt" => "encrypt",
        "resign" => "resign",
        "reregion" => "reregion",
        _ => return,
    };
    send_async(
        api_url,
        IssueReport {
            app_version: APP_VERSION,
            os: os_name(),
            component: "save_job",
            operation,
            error_code: error_code(message),
        },
    );
}
