use std::collections::BTreeMap;
use std::fs;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use if_addrs::{IfAddr, get_if_addrs};
use sha2::{Digest, Sha256};

use super::net::allowed_address;
use super::paths::require_existing_dir;
use crate::error::CoreError;

pub const DDP_PORT_REMOTE: u16 = 9302;
pub const DDP_PORT_TRANSFER: u16 = 1006;
pub const DDP_VERSION_PS5: &str = "00030010";
/// Data Transfer DDP version used for SRCH/LAUNCH4 on UDP 1006.
pub const DDP_VERSION_TRANSFER: &str = "00030000";

const SEARCH_WAIT: Duration = Duration::from_millis(1600);
const PROBE_WAIT: Duration = Duration::from_millis(900);
const TRANSFER_LAUNCH_WAIT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaystationSighting {
    pub address: Ipv4Addr,
    pub port: u16,
    pub host_id: Option<String>,
    pub host_name: Option<String>,
    pub host_type: Option<String>,
    pub firmware: Option<String>,
    pub firmware_label: Option<String>,
    pub host_request_port: Option<u16>,
    pub standby: bool,
}

/// Result of waking a PlayStation for a Data Transfer download session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferLaunch {
    pub request_port: u16,
    pub host_id: Option<String>,
    pub firmware: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountIdentity {
    pub decimal: String,
    pub hex: String,
}

pub fn search_payload() -> Vec<u8> {
    format!("SRCH * HTTP/1.1\ndevice-discovery-protocol-version:{DDP_VERSION_PS5}\n").into_bytes()
}

pub fn transfer_search_payload() -> Vec<u8> {
    format!("SRCH * HTTP/1.1\ndevice-discovery-protocol-version:{DDP_VERSION_TRANSFER}\n")
        .into_bytes()
}

pub fn transfer_launch_payload() -> Vec<u8> {
    format!("LAUNCH4 * HTTP/1.1\ndevice-discovery-protocol-version:{DDP_VERSION_TRANSFER}\n")
        .into_bytes()
}

pub fn transfer_wakeup_payload() -> Vec<u8> {
    b"WAKEUP * HTTP/1.1\n".to_vec()
}

/// Probe the console on UDP 1006 and send LAUNCH4 so it opens Data Transfer ports.
///
/// Download sessions connect as a client to the console on TCP 1004/1005. Without
/// this wake step the command port stays closed and TCP connect fails with
/// connection refused. SRCH may advertise a different host-request-port; download
/// still uses 1004 like the public Data Transfer client path.
pub fn launch_data_transfer(ip: Ipv4Addr) -> Result<TransferLaunch, CoreError> {
    if !allowed_address(ip) {
        return Err(CoreError::InvalidConsole(
            "Only loopback, private, or link-local addresses can be backed up.".into(),
        ));
    }
    let socket = bind_search_socket()?;
    socket.set_read_timeout(Some(Duration::from_millis(250)))?;
    let dest_transfer = SocketAddr::from((ip, DDP_PORT_TRANSFER));
    let dest_remote = SocketAddr::from((ip, DDP_PORT_REMOTE));

    // Rest-mode consoles answer SRCH but leave TCP 1004 closed until WAKEUP + LAUNCH4.
    send_wakeup(&socket, dest_remote, dest_transfer);

    let discovery = discover_awake(&socket, ip, dest_transfer)?;
    let _ = socket.send_to(&transfer_launch_payload(), dest_transfer);
    let launch_reply = wait_for_http_reply(&socket, ip, TRANSFER_LAUNCH_WAIT)?;
    if let Some(ref reply) = launch_reply {
        if reply.starts_with("HTTP/1.1 620") {
            // Rest-mode replies are common. WAKEUP can still open TCP 1004.
            send_wakeup(&socket, dest_remote, dest_transfer);
            std::thread::sleep(Duration::from_secs(2));
            let _ = socket.send_to(&transfer_launch_payload(), dest_transfer);
            let _ = wait_for_http_reply(&socket, ip, TRANSFER_LAUNCH_WAIT)?;
        } else if !(reply.starts_with("HTTP/1.1 200")) {
            return Err(CoreError::InvalidConsole(
                "The PlayStation rejected the Data Transfer launch.".into(),
            ));
        }
    }

    let sighting = parse_reply(discovery.as_bytes(), ip, DDP_PORT_TRANSFER);
    Ok(TransferLaunch {
        request_port: 1004,
        host_id: sighting.as_ref().and_then(|value| value.host_id.clone()),
        firmware: sighting.as_ref().and_then(|value| value.firmware.clone()),
    })
}

fn send_wakeup(socket: &UdpSocket, dest_remote: SocketAddr, dest_transfer: SocketAddr) {
    let payload = transfer_wakeup_payload();
    let _ = socket.send_to(&payload, dest_remote);
    let _ = socket.send_to(&payload, dest_transfer);
}

fn discover_awake(
    socket: &UdpSocket,
    ip: Ipv4Addr,
    dest_transfer: SocketAddr,
) -> Result<String, CoreError> {
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut last = None;
    while Instant::now() < deadline {
        let _ = socket.send_to(&transfer_search_payload(), dest_transfer);
        if let Some(discovery) = wait_for_http_reply(socket, ip, Duration::from_secs(2))? {
            last = Some(discovery.clone());
            if discovery.starts_with("HTTP/1.1 200") {
                return Ok(discovery);
            }
            if discovery.starts_with("HTTP/1.1 620") {
                send_wakeup(
                    socket,
                    SocketAddr::from((ip, DDP_PORT_REMOTE)),
                    dest_transfer,
                );
                std::thread::sleep(Duration::from_secs(2));
                continue;
            }
            return Err(CoreError::InvalidConsole(
                "The PlayStation rejected Data Transfer discovery.".into(),
            ));
        }
    }
    if last
        .as_deref()
        .is_some_and(|text| text.starts_with("HTTP/1.1 620"))
    {
        return Err(CoreError::InvalidConsole(
            "The PlayStation is in rest mode. Wake it to the home screen, then try backup again."
                .into(),
        ));
    }
    Err(CoreError::InvalidConsole(
        "The PlayStation did not answer Data Transfer discovery. Leave it awake on this network."
            .into(),
    ))
}

pub fn search_network() -> Result<Vec<PlaystationSighting>, CoreError> {
    let socket = bind_search_socket()?;
    let payload = search_payload();
    for dest in search_destinations() {
        let _ = socket.send_to(&payload, dest);
    }
    Ok(collect_replies(&socket, SEARCH_WAIT))
}

pub fn probe_address(ip: Ipv4Addr) -> Result<Option<PlaystationSighting>, CoreError> {
    if !allowed_address(ip) {
        return Err(CoreError::InvalidConsole(
            "Only loopback, private, or link-local addresses can be linked.".into(),
        ));
    }
    let socket = bind_search_socket()?;
    let payload = search_payload();
    let _ = socket.send_to(&payload, SocketAddr::from((ip, DDP_PORT_REMOTE)));
    let _ = socket.send_to(&payload, SocketAddr::from((ip, DDP_PORT_TRANSFER)));
    Ok(collect_replies(&socket, PROBE_WAIT)
        .into_iter()
        .find(|sighting| sighting.address == ip))
}

pub fn parse_reply(raw: &[u8], address: Ipv4Addr, port: u16) -> Option<PlaystationSighting> {
    let text = std::str::from_utf8(raw).ok()?;
    let mut lines = text.split(['\n', '\r']).filter(|line| !line.is_empty());
    let status = lines.next()?;
    if !status.starts_with("HTTP/1.1 ") {
        return None;
    }
    let code = status
        .split_whitespace()
        .nth(1)
        .and_then(|value| value.parse::<u16>().ok())?;
    if code != 200 && code != 620 {
        return None;
    }

    let mut host_id = None;
    let mut host_name = None;
    let mut host_type = None;
    let mut firmware = None;
    let mut host_request_port = None;
    for line in lines {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.as_str() {
            "host-id" => host_id = Some(value.to_ascii_uppercase()),
            "host-name" => host_name = Some(value.to_string()),
            "host-type" => host_type = Some(value.to_string()),
            "system-version" => firmware = Some(value.to_string()),
            "host-request-port" => host_request_port = value.parse::<u16>().ok(),
            _ => {}
        }
    }

    let host_type_ok = host_type
        .as_deref()
        .is_some_and(|value| value.eq_ignore_ascii_case("PS5"));
    if !host_type_ok {
        return None;
    }

    Some(PlaystationSighting {
        address,
        port,
        host_id,
        host_name,
        host_type,
        firmware_label: firmware.as_deref().and_then(format_firmware),
        firmware,
        host_request_port,
        standby: code == 620,
    })
}

pub fn parse_host_request_port(raw: &str) -> Option<u16> {
    for line in raw.split(['\n', '\r']).filter(|line| !line.is_empty()) {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("host-request-port") {
            return value.trim().parse::<u16>().ok();
        }
    }
    None
}

fn wait_for_http_reply(
    socket: &UdpSocket,
    expected: Ipv4Addr,
    wait: Duration,
) -> Result<Option<String>, CoreError> {
    let deadline = Instant::now() + wait;
    let mut buf = [0u8; 4096];
    while Instant::now() < deadline {
        match socket.recv_from(&mut buf) {
            Ok((len, from)) => {
                if from.ip() != std::net::IpAddr::V4(expected) {
                    continue;
                }
                if let Ok(text) = std::str::from_utf8(&buf[..len]) {
                    if text.starts_with("HTTP/1.1") {
                        return Ok(Some(text.to_string()));
                    }
                }
            }
            Err(err) if keep_waiting_on_udp(&err) => {}
            Err(err) => return Err(CoreError::Io(err)),
        }
    }
    Ok(None)
}

pub fn parse_account_id(input: &str) -> Result<AccountIdentity, CoreError> {
    let trimmed = input.trim().replace([' ', '-'], "");
    if trimmed.is_empty() {
        return Err(CoreError::InvalidConsole(
            "Enter the decimal PSN account ID for this console.".into(),
        ));
    }
    if trimmed.len() == 16 && trimmed.chars().all(|ch| ch.is_ascii_hexdigit()) {
        let value = u64::from_str_radix(&trimmed, 16).map_err(|_| {
            CoreError::InvalidConsole("That account ID is not a valid 16-digit hex value.".into())
        })?;
        return Ok(AccountIdentity {
            decimal: value.to_string(),
            hex: format!("{value:016x}"),
        });
    }
    if trimmed.chars().all(|ch| ch.is_ascii_digit()) && trimmed.len() <= 20 {
        let value = trimmed.parse::<u64>().map_err(|_| {
            CoreError::InvalidConsole(
                "That decimal account ID is too large. Keep it as a plain digit string.".into(),
            )
        })?;
        if value == 0 {
            return Err(CoreError::InvalidConsole(
                "Enter the decimal PSN account ID for this console.".into(),
            ));
        }
        return Ok(AccountIdentity {
            decimal: value.to_string(),
            hex: format!("{value:016x}"),
        });
    }
    Err(CoreError::InvalidConsole(
        "Use a decimal PSN account ID, or the 16-digit hex account folder from a PS4 USB backup."
            .into(),
    ))
}

pub fn approval_prefix(account: &AccountIdentity) -> Result<String, CoreError> {
    let value = u64::from_str_radix(&account.hex, 16).map_err(|_| {
        CoreError::InvalidConsole(
            "The saved account ID could not make a pairing identifier.".into(),
        )
    })?;
    let digest = Sha256::digest(value.to_be_bytes());
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub fn account_hint(decimal: &str) -> String {
    let digits: String = decimal.chars().filter(|ch| ch.is_ascii_digit()).collect();
    if digits.len() <= 4 {
        return "Account saved".into();
    }
    format!("Account ending {}", &digits[digits.len() - 4..])
}

pub fn find_usb_accounts(path: &str) -> Result<Vec<AccountIdentity>, CoreError> {
    let root = require_existing_dir(path)?;
    let mut found = BTreeMap::new();
    for candidate in usb_search_roots(&root) {
        collect_account_folders(&candidate, &mut found)?;
    }
    if found.is_empty() {
        return Err(CoreError::InvalidConsole(
            "No PS4 account folders were found. Choose the USB drive, PS4, or SAVEDATA folder."
                .into(),
        ));
    }
    Ok(found.into_values().collect())
}

pub fn playstation_id(host_id: Option<&str>, ip: Ipv4Addr) -> String {
    if let Some(host_id) = host_id.filter(|value| !value.is_empty()) {
        return format!("ps5-{}", host_id.to_ascii_lowercase());
    }
    format!("ps5-{}", ip.to_string().replace('.', "-"))
}

pub fn format_firmware(raw: &str) -> Option<String> {
    let digits: String = raw.chars().filter(|ch| ch.is_ascii_hexdigit()).collect();
    if digits.len() != 8 {
        return None;
    }
    Some(format!(
        "{}.{}.{}.{}",
        &digits[0..2],
        &digits[2..4],
        &digits[4..6],
        &digits[6..8]
    ))
}

fn bind_search_socket() -> Result<UdpSocket, CoreError> {
    let socket = UdpSocket::bind(("0.0.0.0", 0))?;
    socket.set_broadcast(true)?;
    socket.set_read_timeout(Some(Duration::from_millis(200)))?;
    disable_udp_connreset(&socket);
    Ok(socket)
}

/// Windows reports ICMP port unreachable as a UDP connection reset.
/// Keep the PlayStation wait going so a closed loopback probe does not drop LAN replies.
fn keep_waiting_on_udp(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::WouldBlock
            | std::io::ErrorKind::TimedOut
            | std::io::ErrorKind::ConnectionReset
    )
}

fn disable_udp_connreset(_socket: &UdpSocket) {
    #[cfg(windows)]
    {
        let _ = windows_disable_udp_connreset(_socket);
    }
}

#[cfg(windows)]
fn windows_disable_udp_connreset(socket: &UdpSocket) -> std::io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{SIO_UDP_CONNRESET, SOCKET, WSAIoctl};

    let mut returned = 0u32;
    let enabled = 0u32;
    let rc = unsafe {
        WSAIoctl(
            socket.as_raw_socket() as SOCKET,
            SIO_UDP_CONNRESET,
            (&enabled as *const u32).cast(),
            std::mem::size_of_val(&enabled) as u32,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
            None,
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn search_destinations() -> Vec<SocketAddr> {
    let mut dests = vec![
        SocketAddr::from((Ipv4Addr::BROADCAST, DDP_PORT_REMOTE)),
        SocketAddr::from((Ipv4Addr::BROADCAST, DDP_PORT_TRANSFER)),
        SocketAddr::from((Ipv4Addr::LOCALHOST, DDP_PORT_REMOTE)),
        SocketAddr::from((Ipv4Addr::LOCALHOST, DDP_PORT_TRANSFER)),
    ];
    if let Ok(ifaces) = get_if_addrs() {
        for iface in ifaces {
            if iface.is_loopback() {
                continue;
            }
            if let IfAddr::V4(v4) = iface.addr {
                if !allowed_address(v4.ip) {
                    continue;
                }
                let broadcast = v4.broadcast.unwrap_or_else(|| {
                    let octets = v4.ip.octets();
                    Ipv4Addr::new(octets[0], octets[1], octets[2], 255)
                });
                dests.push(SocketAddr::from((broadcast, DDP_PORT_REMOTE)));
                dests.push(SocketAddr::from((broadcast, DDP_PORT_TRANSFER)));
            }
        }
    }
    dests.sort();
    dests.dedup();
    dests
}

fn collect_replies(socket: &UdpSocket, wait: Duration) -> Vec<PlaystationSighting> {
    let deadline = Instant::now() + wait;
    let mut found = BTreeMap::new();
    let mut buf = [0u8; 2048];
    while Instant::now() < deadline {
        match socket.recv_from(&mut buf) {
            Ok((len, SocketAddr::V4(source))) => {
                let ip = *source.ip();
                if !allowed_address(ip) {
                    continue;
                }
                let stored_port = if source.port() == DDP_PORT_TRANSFER {
                    DDP_PORT_TRANSFER
                } else {
                    DDP_PORT_REMOTE
                };
                if let Some(sighting) = parse_reply(&buf[..len], ip, stored_port) {
                    let key = playstation_id(sighting.host_id.as_deref(), ip);
                    found
                        .entry(key)
                        .and_modify(|current: &mut PlaystationSighting| {
                            if current.port != DDP_PORT_REMOTE && sighting.port == DDP_PORT_REMOTE {
                                *current = sighting.clone();
                            }
                        })
                        .or_insert(sighting);
                }
            }
            Ok(_) => {}
            Err(err) if keep_waiting_on_udp(&err) => {}
            Err(_) => break,
        }
    }
    found.into_values().collect()
}

fn usb_search_roots(root: &Path) -> Vec<PathBuf> {
    let mut roots = vec![root.to_path_buf()];
    for name in ["SAVEDATA", "savedata", "PS4", "ps4"] {
        roots.push(root.join(name));
    }
    roots.push(root.join("PS4").join("SAVEDATA"));
    roots.push(root.join("ps4").join("savedata"));
    roots
}

fn collect_account_folders(
    dir: &Path,
    found: &mut BTreeMap<String, AccountIdentity>,
) -> Result<(), CoreError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return Ok(()),
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.len() == 16
            && name.chars().all(|ch| ch.is_ascii_hexdigit())
            && let Ok(account) = parse_account_id(name)
        {
            found.insert(account.hex.clone(), account);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn parses_ps5_discovery_reply() {
        let raw = b"HTTP/1.1 200 Ok\nhost-id:A1B2C3D4E5F6\nhost-type:PS5\nhost-name:Living Room\nhost-request-port:997\ndevice-discovery-protocol-version:00030010\nsystem-version:14400005\n";
        let sighting =
            parse_reply(raw, Ipv4Addr::new(192, 168, 1, 20), DDP_PORT_REMOTE).expect("ps5");
        assert_eq!(sighting.host_id.as_deref(), Some("A1B2C3D4E5F6"));
        assert_eq!(sighting.host_name.as_deref(), Some("Living Room"));
        assert_eq!(sighting.firmware_label.as_deref(), Some("14.40.00.05"));
        assert_eq!(sighting.host_request_port, Some(997));
        assert_eq!(parse_host_request_port(std::str::from_utf8(raw).unwrap()), Some(997));
        assert!(!sighting.standby);
        let launch = transfer_launch_payload();
        assert!(std::str::from_utf8(&launch).unwrap().starts_with("LAUNCH4 * HTTP/1.1"));
        let wakeup = transfer_wakeup_payload();
        assert_eq!(std::str::from_utf8(&wakeup).unwrap(), "WAKEUP * HTTP/1.1\n");
    }

    #[test]
    fn parses_standby_reply_and_rejects_other_hosts() {
        let standby =
            b"HTTP/1.1 620 Server Standby\nhost-id:FFEEDDCCBBAA\nhost-type:PS5\nhost-name:Shelf\n";
        let sighting = parse_reply(standby, Ipv4Addr::new(192, 168, 1, 21), DDP_PORT_TRANSFER)
            .expect("standby");
        assert!(sighting.standby);

        let other = b"HTTP/1.1 200 Ok\nhost-id:AABBCCDDEEFF\nhost-type:PS4\nhost-name:Old\n";
        assert!(parse_reply(other, Ipv4Addr::LOCALHOST, DDP_PORT_REMOTE).is_none());
    }

    #[test]
    fn account_id_accepts_decimal_and_hex() {
        let decimal = parse_account_id("123456789012345678").expect("decimal");
        assert_eq!(decimal.decimal, "123456789012345678");
        let hex = parse_account_id(&decimal.hex).expect("hex");
        assert_eq!(hex.decimal, decimal.decimal);
        assert!(parse_account_id("not-an-id").is_err());
        assert_eq!(account_hint(&decimal.decimal), "Account ending 5678");
        assert_eq!(
            approval_prefix(&decimal).expect("prefix"),
            "863fab840f7768ca6fc9ba1bf6444924e4907c18f57fea985e148a307471e984"
        );
        let one = parse_account_id("1").expect("one");
        assert_eq!(
            approval_prefix(&one).expect("one prefix"),
            "cd2662154e6d76b2b2b92e70c0cac3ccf534f9b74eb5b89819ec509083d00a50"
        );
    }

    #[test]
    fn udp_wait_continues_after_a_connection_reset() {
        assert!(keep_waiting_on_udp(&std::io::Error::from(
            std::io::ErrorKind::WouldBlock
        )));
        assert!(keep_waiting_on_udp(&std::io::Error::from(
            std::io::ErrorKind::TimedOut
        )));
        assert!(keep_waiting_on_udp(&std::io::Error::from(
            std::io::ErrorKind::ConnectionReset
        )));
        assert!(!keep_waiting_on_udp(&std::io::Error::from(
            std::io::ErrorKind::PermissionDenied
        )));
    }

    #[test]
    fn udp_wait_keeps_a_reply_after_a_closed_loopback_probe() {
        let collector = bind_search_socket().expect("collector");
        let dest = SocketAddr::from((
            Ipv4Addr::LOCALHOST,
            collector.local_addr().expect("collector address").port(),
        ));
        let _ = collector.send_to(
            &search_payload(),
            SocketAddr::from((Ipv4Addr::LOCALHOST, DDP_PORT_REMOTE)),
        );
        let sender = UdpSocket::bind(("127.0.0.1", 0)).expect("sender");
        let reply =
            b"HTTP/1.1 200 Ok\nhost-id:A1B2C3D4E5F6\nhost-type:PS5\nhost-name:Living Room\n";
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(40));
            let _ = sender.send_to(reply, dest);
        });
        let found = collect_replies(&collector, Duration::from_millis(900));
        assert!(
            found
                .iter()
                .any(|sighting| sighting.host_name.as_deref() == Some("Living Room")),
            "closed loopback probe dropped the later PlayStation reply"
        );
    }

    #[test]
    fn usb_scan_reads_account_folder_names_only() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("velocity-usb-{stamp}"));
        let savedata = root.join("PS4").join("SAVEDATA");
        fs::create_dir_all(savedata.join("0011223344556677")).expect("account folder");
        fs::write(
            savedata.join("0011223344556677").join("notes.txt"),
            b"ignore",
        )
        .expect("file");
        let found = find_usb_accounts(root.to_str().expect("utf8")).expect("scan");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].hex, "0011223344556677");
        let _ = fs::remove_dir_all(root);
    }
}
