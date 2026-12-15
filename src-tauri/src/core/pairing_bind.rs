use std::io;
use std::net::{TcpListener, UdpSocket};
use std::time::Duration;

use crate::error::CoreError;

#[cfg(target_os = "linux")]
use super::pairing::PAIRING_COMMAND_PORT;
#[cfg(any(test, target_os = "linux"))]
use super::pairing::PAIRING_DISCOVERY_PORT;

pub fn bind_pairing_ports(
    discovery_port: u16,
    command_port: u16,
) -> Result<(UdpSocket, TcpListener), CoreError> {
    match try_bind_pairing_ports(discovery_port, command_port) {
        Ok(sockets) => Ok(sockets),
        Err(err) => {
            #[cfg(target_os = "linux")]
            if err.kind() == io::ErrorKind::PermissionDenied {
                return bind_pairing_ports_with_linux_helper(discovery_port, command_port);
            }
            Err(map_bind_error(discovery_port, command_port, err))
        }
    }
}

fn try_bind_pairing_ports(
    discovery_port: u16,
    command_port: u16,
) -> io::Result<(UdpSocket, TcpListener)> {
    let discovery = bind_discovery_socket(discovery_port)?;
    let command = bind_command_socket(command_port)?;
    Ok((discovery, command))
}

#[cfg(test)]
pub(super) fn bind_command(port: u16) -> Result<TcpListener, CoreError> {
    bind_command_socket(port).map_err(|err| map_bind_error(PAIRING_DISCOVERY_PORT, port, err))
}

fn bind_discovery_socket(port: u16) -> io::Result<UdpSocket> {
    let socket = UdpSocket::bind(("0.0.0.0", port))?;
    socket.set_read_timeout(Some(Duration::from_millis(120)))?;
    Ok(socket)
}

fn bind_command_socket(port: u16) -> io::Result<TcpListener> {
    TcpListener::bind(("0.0.0.0", port))
}

fn map_bind_error(discovery_port: u16, command_port: u16, err: io::Error) -> CoreError {
    let ports = format!("UDP {discovery_port} and TCP {command_port}");
    if err.kind() == io::ErrorKind::PermissionDenied {
        return CoreError::InvalidConsole(format!(
            "Velocity could not open the pairing ports ({ports}). This computer refused those ports."
        ));
    }
    if err.kind() == io::ErrorKind::AddrInUse {
        return CoreError::InvalidConsole(format!(
            "Velocity could not open the pairing ports ({ports}). Another app is already using them."
        ));
    }
    CoreError::InvalidConsole(format!(
        "Velocity could not open the pairing ports ({ports}). {err}"
    ))
}

#[cfg(target_os = "linux")]
fn bind_pairing_ports_with_linux_helper(
    discovery_port: u16,
    command_port: u16,
) -> Result<(UdpSocket, TcpListener), CoreError> {
    linux::bind_with_helper(discovery_port, command_port).map_err(|err| {
        CoreError::InvalidConsole(format!(
            "Velocity could not open the pairing ports (UDP {discovery_port} and TCP {command_port}). This Linux computer needs permission to use those ports. {err}"
        ))
    })
}

#[cfg(target_os = "linux")]
pub fn run_helper(mut args: impl Iterator<Item = String>) -> i32 {
    linux::run_helper(&mut args)
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::fs;
    use std::os::unix::io::{AsRawFd, FromRawFd, RawFd};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    const HELPER_WAIT: Duration = Duration::from_secs(120);

    pub fn bind_with_helper(
        discovery_port: u16,
        command_port: u16,
    ) -> io::Result<(UdpSocket, TcpListener)> {
        let dir = helper_dir()?;
        let socket_path = dir.join("bind.sock");
        let listener = UnixListener::bind(&socket_path)?;
        listener.set_nonblocking(true)?;
        let exe = std::env::current_exe()?;
        let mut child = Command::new("pkexec")
            .arg(&exe)
            .arg("--velocity-pair-bind")
            .arg(&socket_path)
            .arg(discovery_port.to_string())
            .arg(command_port.to_string())
            .spawn()
            .map_err(|err| {
                io::Error::new(
                    err.kind(),
                    format!("the permission prompt could not start ({err})"),
                )
            })?;

        let started = std::time::Instant::now();
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    if let Some(status) = child.try_wait()? {
                        let _ = fs::remove_dir_all(&dir);
                        return Err(io::Error::other(format!(
                            "the permission prompt ended before pairing ports opened ({status})"
                        )));
                    }
                    if started.elapsed() > HELPER_WAIT {
                        let _ = child.kill();
                        let _ = fs::remove_dir_all(&dir);
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "the permission prompt timed out",
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(err) => {
                    let _ = child.kill();
                    let _ = fs::remove_dir_all(&dir);
                    return Err(err);
                }
            }
        };
        stream.set_nonblocking(false)?;

        let result = recv_pairing_sockets(&stream);
        let _ = child.wait();
        let _ = fs::remove_dir_all(&dir);
        result
    }

    pub fn run_helper(args: &mut impl Iterator<Item = String>) -> i32 {
        let Some(socket_path) = args.next() else {
            return 2;
        };
        let discovery_port = args
            .next()
            .and_then(|value| value.parse::<u16>().ok())
            .unwrap_or(PAIRING_DISCOVERY_PORT);
        let command_port = args
            .next()
            .and_then(|value| value.parse::<u16>().ok())
            .unwrap_or(PAIRING_COMMAND_PORT);
        if !allowed_helper_port(discovery_port) || !allowed_helper_port(command_port) {
            return 2;
        }
        let path = Path::new(&socket_path);
        if !path.is_absolute() {
            return 2;
        }
        let Ok(stream) = UnixStream::connect(path) else {
            return 1;
        };
        match try_bind_pairing_ports(discovery_port, command_port) {
            Ok((discovery, command)) => {
                if send_pairing_sockets(&stream, &discovery, &command).is_err() {
                    return 1;
                }
                0
            }
            Err(_) => {
                let _ = send_status(&stream, 1);
                1
            }
        }
    }

    fn allowed_helper_port(port: u16) -> bool {
        port == 0 || port == PAIRING_DISCOVERY_PORT || port == PAIRING_COMMAND_PORT
    }

    fn helper_dir() -> io::Result<PathBuf> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("velocity-pair-{}-{stamp}", std::process::id()));
        fs::create_dir(&dir)?;
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        Ok(dir)
    }

    fn send_status(stream: &UnixStream, status: u8) -> io::Result<()> {
        send_with_fds(stream, status, &[])
    }

    fn send_pairing_sockets(
        stream: &UnixStream,
        discovery: &UdpSocket,
        command: &TcpListener,
    ) -> io::Result<()> {
        send_with_fds(stream, 0, &[discovery.as_raw_fd(), command.as_raw_fd()])
    }

    fn recv_pairing_sockets(stream: &UnixStream) -> io::Result<(UdpSocket, TcpListener)> {
        let (status, fds) = recv_with_fds(stream)?;
        if status != 0 || fds.len() != 2 {
            for fd in fds {
                unsafe {
                    libc::close(fd);
                }
            }
            return Err(io::Error::other(
                "the pairing port helper did not return the sockets",
            ));
        }
        let discovery = unsafe { UdpSocket::from_raw_fd(fds[0]) };
        let command = unsafe { TcpListener::from_raw_fd(fds[1]) };
        discovery.set_read_timeout(Some(Duration::from_millis(120)))?;
        Ok((discovery, command))
    }

    fn send_with_fds(stream: &UnixStream, status: u8, fds: &[RawFd]) -> io::Result<()> {
        let mut dummy = [status];
        let mut iov = libc::iovec {
            iov_base: dummy.as_mut_ptr().cast(),
            iov_len: 1,
        };
        let fd_bytes = std::mem::size_of_val(fds);
        let space = unsafe { libc::CMSG_SPACE(fd_bytes as u32) } as usize;
        let mut control = vec![0u8; space.max(1)];
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        if !fds.is_empty() {
            msg.msg_control = control.as_mut_ptr().cast();
            msg.msg_controllen = control.len();
            unsafe {
                let header = libc::CMSG_FIRSTHDR(&msg);
                if header.is_null() {
                    return Err(io::Error::other("pairing helper control header missing"));
                }
                (*header).cmsg_level = libc::SOL_SOCKET;
                (*header).cmsg_type = libc::SCM_RIGHTS;
                (*header).cmsg_len = libc::CMSG_LEN(fd_bytes as u32) as _;
                std::ptr::copy_nonoverlapping(
                    fds.as_ptr(),
                    libc::CMSG_DATA(header).cast::<RawFd>(),
                    fds.len(),
                );
            }
        }
        let sent = unsafe { libc::sendmsg(stream.as_raw_fd(), &msg, 0) };
        if sent < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn recv_with_fds(stream: &UnixStream) -> io::Result<(u8, Vec<RawFd>)> {
        let mut dummy = [0u8; 1];
        let mut iov = libc::iovec {
            iov_base: dummy.as_mut_ptr().cast(),
            iov_len: 1,
        };
        let space = unsafe { libc::CMSG_SPACE((2 * std::mem::size_of::<RawFd>()) as u32) } as usize;
        let mut control = vec![0u8; space];
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = control.as_mut_ptr().cast();
        msg.msg_controllen = control.len();
        let received = unsafe { libc::recvmsg(stream.as_raw_fd(), &mut msg, 0) };
        if received < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut fds = Vec::new();
        unsafe {
            let mut header = libc::CMSG_FIRSTHDR(&msg);
            while !header.is_null() {
                if (*header).cmsg_level == libc::SOL_SOCKET
                    && (*header).cmsg_type == libc::SCM_RIGHTS
                {
                    let data_len = (*header).cmsg_len as usize - libc::CMSG_LEN(0) as usize;
                    let count = data_len / std::mem::size_of::<RawFd>();
                    let ptr = libc::CMSG_DATA(header).cast::<RawFd>();
                    for index in 0..count {
                        fds.push(*ptr.add(index));
                    }
                }
                header = libc::CMSG_NXTHDR(&msg, header);
            }
        }
        Ok((dummy[0], fds))
    }
}
