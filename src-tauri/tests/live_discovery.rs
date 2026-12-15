use std::io::Read;
use std::net::{Ipv4Addr, UdpSocket};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

fn manager_bin() -> Option<PathBuf> {
    let candidates = [
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../integrations/velocity-savemgr/build/velocity-savemgr"),
        dirs_home().join("Library/Caches/velocity-savemgr-build/velocity-savemgr"),
    ];
    candidates.into_iter().find(|path| path.is_file())
}

fn dirs_home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

struct Guard(Child);

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn host_manager_announces_and_answers_status() {
    let Some(bin) = manager_bin() else {
        eprintln!("skipping live discovery: manager binary is not built");
        return;
    };

    let listener = UdpSocket::bind(("0.0.0.0", 8798)).ok();
    if let Some(socket) = listener.as_ref() {
        socket
            .set_read_timeout(Some(Duration::from_secs(4)))
            .expect("timeout");
    }

    let child = Command::new(&bin)
        .args(["--bind", "127.0.0.1", "--port", "18788"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start manager");
    let _guard = Guard(child);

    let start = Instant::now();
    let mut status_ok = false;
    while start.elapsed() < Duration::from_secs(8) {
        if let Ok(mut stream) = std::net::TcpStream::connect_timeout(
            &"127.0.0.1:18788".parse().expect("addr"),
            Duration::from_millis(200),
        ) {
            use std::io::Write;
            let _ = stream.write_all(
                b"GET /v1/status HTTP/1.1\r\nHost: 127.0.0.1:18788\r\nConnection: close\r\n\r\n",
            );
            let mut body = String::new();
            let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
            let _ = stream.read_to_string(&mut body);
            if body.contains("\"product\":\"velocity-savemgr\"")
                && body.contains("\"discovery_port\":8798")
                && !body.contains("TESTCODE")
            {
                status_ok = true;
                break;
            }
        }
        thread::sleep(Duration::from_millis(150));
    }
    assert!(status_ok, "manager status should advertise discovery");

    if let Some(socket) = listener {
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut matched = false;
        while Instant::now() < deadline {
            let mut buf = [0u8; 1024];
            match socket.recv_from(&mut buf) {
                Ok((len, addr)) => {
                    let text = String::from_utf8_lossy(&buf[..len]);
                    if text.contains("\"http_port\":18788") {
                        assert!(text.contains("\"service\":\"velocity-savemgr\""));
                        assert!(!text.contains("TESTCODE"));
                        assert!(!text.to_lowercase().contains("pairing"));
                        assert_eq!(addr.ip(), std::net::IpAddr::V4(Ipv4Addr::LOCALHOST));
                        matched = true;
                        break;
                    }
                }
                Err(err)
                    if err.kind() == std::io::ErrorKind::WouldBlock
                        || err.kind() == std::io::ErrorKind::TimedOut => {}
                Err(err) => panic!("beacon listen failed: {err}"),
            }
        }
        assert!(matched, "manager should announce http_port 18788");
    }
}
