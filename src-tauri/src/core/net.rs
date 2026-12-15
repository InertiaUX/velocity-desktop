use std::net::Ipv4Addr;

use crate::error::CoreError;

pub const DEFAULT_HTTP_PORT: u16 = 8888;
pub const DISCOVERY_PORT: u16 = 8798;
pub const ENGINE_FRESH_SECS: i64 = 45;

pub fn allowed_address(ip: Ipv4Addr) -> bool {
    ip.is_loopback() || ip.is_private() || ip.is_link_local()
}

pub fn parse_console_target(input: &str, port: Option<u16>) -> Result<(Ipv4Addr, u16), CoreError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidConsole(
            "Enter a local IPv4 address for the console.".into(),
        ));
    }

    let (host, parsed_port) = if let Some((left, right)) = trimmed.rsplit_once(':') {
        if left.contains(':') {
            return Err(CoreError::InvalidConsole(
                "Console addresses use IPv4. IPv6 is not supported yet.".into(),
            ));
        }
        let parsed = right.parse::<u16>().map_err(|_| {
            CoreError::InvalidConsole("The port must be a number from 1 to 65535.".into())
        })?;
        (left, parsed)
    } else {
        (trimmed, port.unwrap_or(DEFAULT_HTTP_PORT))
    };

    if parsed_port == 0 {
        return Err(CoreError::InvalidConsole(
            "The port must be a number from 1 to 65535.".into(),
        ));
    }

    let ip = host.parse::<Ipv4Addr>().map_err(|_| {
        CoreError::InvalidConsole("Enter a local IPv4 address such as 192.168.1.20.".into())
    })?;

    if !allowed_address(ip) {
        return Err(CoreError::InvalidConsole(
            "Only loopback, private, or link-local addresses can be added.".into(),
        ));
    }

    Ok((ip, parsed_port))
}

pub fn console_id(ip: Ipv4Addr, port: u16) -> String {
    format!("con-{}-{port}", ip.to_string().replace('.', "-"))
}

pub fn default_name(environment: Option<&str>, ip: Ipv4Addr) -> String {
    match environment {
        Some("host-preview") => "Host preview".into(),
        Some("ps5-unverified") => ip.to_string(),
        Some(other) if !other.is_empty() => other.into(),
        _ => ip.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_local_addresses() {
        let (ip, port) = parse_console_target("127.0.0.1", None).expect("loopback");
        assert_eq!(ip, Ipv4Addr::LOCALHOST);
        assert_eq!(port, DEFAULT_HTTP_PORT);

        let (ip, port) = parse_console_target("192.168.1.20:8888", None).expect("lan");
        assert_eq!(ip, Ipv4Addr::new(192, 168, 1, 20));
        assert_eq!(port, 8888);
    }

    #[test]
    fn rejects_public_and_hostnames() {
        assert!(parse_console_target("8.8.8.8", None).is_err());
        assert!(parse_console_target("ps5.local", None).is_err());
        assert!(parse_console_target("192.168.1.20:0", None).is_err());
    }
}
