use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use serde::Serialize;

use super::dt_upload;

const MAX_LOG_BYTES: u64 = 512 * 1024;
const MAX_REPORT_LOG_LINES: usize = 200;
const MAX_TRACE_LINES: usize = 200;

static LOG_DIR: OnceLock<PathBuf> = OnceLock::new();
static LOG_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugReport {
    pub report_path: String,
    pub logs_dir: String,
    pub text: String,
}

/// Initialize the rolling app log directory (`<data_dir>/logs`).
pub fn init(data_dir: &Path) {
    let dir = logs_dir(data_dir);
    let _ = fs::create_dir_all(&dir);
    let _ = LOG_DIR.set(dir);
}

pub fn logs_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("logs")
}

pub fn app_log_path(data_dir: &Path) -> PathBuf {
    logs_dir(data_dir).join("velocity.log")
}

pub fn report_file_path(data_dir: &Path) -> PathBuf {
    logs_dir(data_dir).join("velocity-debug-report.txt")
}

/// Append a single secret-free line to the rolling app log.
pub fn log(level: &str, scope: &str, message: &str) {
    let Some(dir) = LOG_DIR.get() else {
        return;
    };
    append_line(&dir.join("velocity.log"), level, scope, message);
}

pub fn info(scope: &str, message: &str) {
    log("INFO", scope, message);
}

pub fn warn(scope: &str, message: &str) {
    log("WARN", scope, message);
}

pub fn error(scope: &str, message: &str) {
    log("ERROR", scope, message);
}

fn append_line(path: &Path, level: &str, scope: &str, message: &str) {
    let _guard = LOG_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(meta) = fs::metadata(path) {
        if meta.len() >= MAX_LOG_BYTES {
            let rotated = path.with_extension("log.1");
            let _ = fs::remove_file(&rotated);
            let _ = fs::rename(path, rotated);
        }
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let clean: String = message
        .chars()
        .map(|ch| if ch == '\n' || ch == '\r' { ' ' } else { ch })
        .collect();
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{ts} [{level}] [{scope}] {clean}");
    }
}

/// Build a secret-free diagnostic report combining environment info,
/// recent app log lines, recent activity, and the latest Data Transfer restore trace.
pub fn build_debug_report(
    data_dir: &Path,
    conn: Option<&Connection>,
    app_version: &str,
) -> Result<DebugReport, String> {
    let dir = logs_dir(data_dir);
    fs::create_dir_all(&dir).map_err(|err| err.to_string())?;

    let mut out = String::new();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    out.push_str("=== Velocity Desktop Debug Report ===\n");
    out.push_str(&format!("Version: {app_version}\n"));
    out.push_str(&format!(
        "Platform: {} / {}\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    out.push_str(&format!("Timestamp (unix): {now}\n\n"));

    if let Some(conn) = conn {
        out.push_str("--- Consoles ---\n");
        let consoles = read_console_summary(conn);
        if consoles.is_empty() {
            out.push_str("(none)\n");
        } else {
            for line in consoles {
                out.push_str(&line);
                out.push('\n');
            }
        }
        out.push('\n');

        out.push_str("--- Recent Activity ---\n");
        let activity = read_recent_activity(conn, 25);
        if activity.is_empty() {
            out.push_str("(none)\n");
        } else {
            for line in activity {
                out.push_str(&line);
                out.push('\n');
            }
        }
        out.push('\n');
    }

    out.push_str("--- App Log (latest) ---\n");
    let app_log = tail_lines(&app_log_path(data_dir), MAX_REPORT_LOG_LINES);
    if app_log.is_empty() {
        out.push_str("(no app log entries yet)\n");
    } else {
        out.push_str(&app_log);
        if !app_log.ends_with('\n') {
            out.push('\n');
        }
    }
    out.push('\n');

    out.push_str("--- Last Data Transfer Restore Trace ---\n");
    let trace_file = dt_upload::trace_path();
    let trace = tail_lines(&trace_file, MAX_TRACE_LINES);
    if trace.is_empty() {
        out.push_str("(no restore trace recorded)\n");
    } else {
        out.push_str(&trace);
        if !trace.ends_with('\n') {
            out.push('\n');
        }
    }

    let report_path = report_file_path(data_dir);
    fs::write(&report_path, &out).map_err(|err| err.to_string())?;

    Ok(DebugReport {
        report_path: report_path.to_string_lossy().into_owned(),
        logs_dir: dir.to_string_lossy().into_owned(),
        text: out,
    })
}

fn read_console_summary(conn: &Connection) -> Vec<String> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, platform, COALESCE(firmware, ''), COALESCE(dt_paired, 0) FROM consoles ORDER BY id",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| {
        let id: String = row.get(0)?;
        let platform: String = row.get(1)?;
        let firmware: String = row.get(2)?;
        let paired: i64 = row.get(3)?;
        Ok(format!(
            "id={id} platform={platform} firmware={} paired={}",
            if firmware.is_empty() { "unknown" } else { &firmware },
            paired != 0
        ))
    }) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

fn read_recent_activity(conn: &Connection, limit: usize) -> Vec<String> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT created_at, kind, message FROM activity ORDER BY id DESC LIMIT ?1",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([limit as i64], |row| {
        let created_at: String = row.get(0)?;
        let kind: String = row.get(1)?;
        let message: String = row.get(2)?;
        Ok(format!("{created_at} [{kind}] {message}"))
    }) else {
        return Vec::new();
    };
    let mut items: Vec<String> = rows.flatten().collect();
    items.reverse();
    items
}

fn tail_lines(path: &Path, max_lines: usize) -> String {
    let Ok(text) = fs::read_to_string(path) else {
        return String::new();
    };
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_builds_debug_report() {
        let dir = std::env::temp_dir().join(format!("velocity-debug-log-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let log_file = app_log_path(&dir);
        append_line(&log_file, "INFO", "upload", "started backup restore\nwith newline");
        append_line(&log_file, "ERROR", "upload", "failed with error");

        let report = build_debug_report(&dir, None, "0.2.5").unwrap();
        assert!(report.text.contains("Version: 0.2.5"));
        assert!(report.text.contains("[INFO] [upload] started backup restore with newline"));
        assert!(report.text.contains("[ERROR] [upload] failed with error"));
        assert!(Path::new(&report.report_path).exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
