use std::collections::BTreeSet;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use if_addrs::{IfAddr, get_if_addrs};
use rusqlite::Connection;
use serde::Deserialize;

use super::activity;
use super::consoles::{self, ConsoleRecord};
use super::db;
use super::net::{DEFAULT_HTTP_PORT, DISCOVERY_PORT, allowed_address};
use super::playstation;
use super::probe::probe_manager;
use crate::error::CoreError;

const SCAN_TIMEOUT: Duration = Duration::from_millis(220);
const SCAN_WORKERS: usize = 32;
const MAX_SCAN_TARGETS: usize = 1024;

#[derive(Debug, Deserialize)]
struct Beacon {
    #[serde(default)]
    product: Option<String>,
    #[serde(default)]
    service: Option<String>,
    #[serde(default)]
    payload: Option<String>,
    #[serde(default)]
    http_port: Option<u16>,
}

pub fn scan_targets() -> Vec<Ipv4Addr> {
    let mut targets = BTreeSet::new();
    targets.insert(Ipv4Addr::LOCALHOST);

    if let Ok(ifaces) = get_if_addrs() {
        for iface in ifaces {
            if iface.is_loopback() {
                continue;
            }
            if let IfAddr::V4(v4) = iface.addr {
                if !allowed_address(v4.ip) {
                    continue;
                }
                let octets = v4.ip.octets();
                for host in 1u8..=254 {
                    targets.insert(Ipv4Addr::new(octets[0], octets[1], octets[2], host));
                    if targets.len() >= MAX_SCAN_TARGETS {
                        return targets.into_iter().collect();
                    }
                }
            }
        }
    }

    targets.into_iter().collect()
}

pub fn scan_and_update(conn: &Connection) -> Result<Vec<ConsoleRecord>, CoreError> {
    let found = scan_network();
    for (ip, port, status) in found {
        consoles::apply_discovered(
            conn,
            consoles::DiscoveryUpdate {
                ip,
                port,
                source: "scan",
                payload: None,
                status: Some(&status),
                error: None,
                beacon: false,
            },
        )?;
    }
    let _ = apply_playstation_search(conn);
    consoles::refresh_registered(conn)
}

pub fn apply_playstation_search(conn: &Connection) -> Result<usize, CoreError> {
    let found = playstation::search_network()?;
    let count = found.len();
    for sighting in found {
        consoles::apply_playstation(conn, &sighting, "ddp")?;
    }
    Ok(count)
}

pub fn start_background(db_path: PathBuf) {
    start_listener(db_path.clone());
    start_playstation_watch(db_path.clone());
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(400));
        let Ok(conn) = db::open(&db_path) else {
            return;
        };
        let _ = probe_loopback(&conn);
        if let Ok(found) = scan_and_update(&conn) {
            let running = found
                .iter()
                .filter(|console| console.engine_running)
                .count();
            let playstations = found
                .iter()
                .filter(|console| console.kind == "playstation")
                .count();
            let _ = activity::record(
                &conn,
                "consoles",
                &format!(
                    "Startup discovery finished. {running} Velocity manager(s) answered. {playstations} PlayStation(s) saved."
                ),
            );
        }
    });
}

fn start_playstation_watch(db_path: PathBuf) {
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_secs(20));
            let Ok(conn) = db::open(&db_path) else {
                continue;
            };
            let Ok(current) = consoles::list_all(&conn) else {
                continue;
            };
            for console in current {
                if console.kind == "playstation" {
                    let _ = consoles::probe_id(&conn, &console.id);
                }
            }
        }
    });
}

fn start_listener(db_path: PathBuf) {
    thread::spawn(move || {
        let socket = match bind_listener() {
            Ok(socket) => socket,
            Err(_) => {
                if let Ok(conn) = db::open(&db_path) {
                    let _ = activity::record(
                        &conn,
                        "consoles",
                        "Console discovery listener could not bind UDP port 8798.",
                    );
                }
                return;
            }
        };
        let _ = socket.set_read_timeout(Some(Duration::from_secs(2)));
        let mut buf = [0u8; 1024];
        loop {
            match socket.recv_from(&mut buf) {
                Ok((len, addr)) => handle_beacon(&db_path, &buf[..len], addr),
                Err(err)
                    if err.kind() == std::io::ErrorKind::WouldBlock
                        || err.kind() == std::io::ErrorKind::TimedOut => {}
                Err(_) => thread::sleep(Duration::from_millis(250)),
            }
        }
    });
}

fn bind_listener() -> Result<UdpSocket, CoreError> {
    let socket = UdpSocket::bind(("0.0.0.0", DISCOVERY_PORT))?;
    socket.set_broadcast(true)?;
    Ok(socket)
}

fn handle_beacon(db_path: &Path, raw: &[u8], addr: SocketAddr) {
    let SocketAddr::V4(source) = addr else {
        return;
    };
    let ip = *source.ip();
    if !allowed_address(ip) {
        return;
    }
    let Ok(beacon) = serde_json::from_slice::<Beacon>(raw) else {
        return;
    };
    if !beacon_is_velocity(&beacon) {
        return;
    }
    let port = beacon.http_port.unwrap_or(DEFAULT_HTTP_PORT);
    if port == 0 {
        return;
    }
    let Ok(conn) = db::open(db_path) else {
        return;
    };
    match probe_manager(ip, port, Duration::from_millis(600)) {
        Ok(status) => {
            let _ = consoles::apply_discovered(
                &conn,
                consoles::DiscoveryUpdate {
                    ip,
                    port,
                    source: "beacon",
                    payload: beacon.payload.as_deref(),
                    status: Some(&status),
                    error: None,
                    beacon: true,
                },
            );
        }
        Err(err) => {
            let message = err.to_string();
            let _ = consoles::apply_discovered(
                &conn,
                consoles::DiscoveryUpdate {
                    ip,
                    port,
                    source: "beacon",
                    payload: beacon.payload.as_deref(),
                    status: None,
                    error: Some(&message),
                    beacon: true,
                },
            );
        }
    }
}

fn beacon_is_velocity(beacon: &Beacon) -> bool {
    matches!(beacon.service.as_deref(), Some("velocity-savemgr"))
        || matches!(
            beacon.product.as_deref(),
            Some("velocity-savemgr") | Some("velocity-engine")
        )
}

fn probe_loopback(conn: &Connection) -> Result<(), CoreError> {
    match probe_manager(
        Ipv4Addr::LOCALHOST,
        DEFAULT_HTTP_PORT,
        Duration::from_millis(400),
    ) {
        Ok(status) => consoles::apply_discovered(
            conn,
            consoles::DiscoveryUpdate {
                ip: Ipv4Addr::LOCALHOST,
                port: DEFAULT_HTTP_PORT,
                source: "scan",
                payload: None,
                status: Some(&status),
                error: None,
                beacon: false,
            },
        ),
        Err(_) => Ok(()),
    }
}

fn scan_network() -> Vec<(Ipv4Addr, u16, super::probe::ManagerStatus)> {
    let targets = scan_targets();
    let queue = Arc::new(Mutex::new(targets));
    let found = Arc::new(Mutex::new(Vec::new()));
    let mut workers = Vec::new();

    for _ in 0..SCAN_WORKERS {
        let queue = Arc::clone(&queue);
        let found = Arc::clone(&found);
        workers.push(thread::spawn(move || {
            loop {
                let next = {
                    let mut queue = queue.lock().expect("scan queue");
                    queue.pop()
                };
                let Some(ip) = next else {
                    break;
                };
                if let Ok(status) = probe_manager(ip, DEFAULT_HTTP_PORT, SCAN_TIMEOUT) {
                    found
                        .lock()
                        .expect("scan results")
                        .push((ip, DEFAULT_HTTP_PORT, status));
                }
            }
        }));
    }

    for worker in workers {
        let _ = worker.join();
    }

    found.lock().map(|guard| guard.clone()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_beacon_for_test(raw: &[u8]) -> bool {
        serde_json::from_slice::<Beacon>(raw)
            .ok()
            .is_some_and(|beacon| beacon_is_velocity(&beacon))
    }

    #[test]
    fn scan_targets_include_loopback() {
        let targets = scan_targets();
        assert!(targets.contains(&Ipv4Addr::LOCALHOST));
        assert!(targets.len() <= MAX_SCAN_TARGETS);
        assert!(targets.iter().all(|ip| allowed_address(*ip)));
    }

    #[test]
    fn beacon_parser_accepts_velocity_and_rejects_secrets() {
        let good = br#"{"product":"velocity-engine","service":"velocity-savemgr","payload":"velocity-engine","http_port":8888}"#;
        assert!(parse_beacon_for_test(good));
        let other = br#"{"product":"other","service":"other"}"#;
        assert!(!parse_beacon_for_test(other));
    }
}
