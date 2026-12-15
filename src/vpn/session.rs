//! One OpenVPN process, driven over its management socket.
//!
//! A session runs on its own thread: it optionally launches
//! `pkexec openvpn … --daemon`, attaches to the Unix management socket and
//! forwards every notification to the GTK main loop through an async channel.
//! Commands flow back through an `mpsc` channel.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use super::mgmt::{self, Notification};

/// How to start a new OpenVPN daemon.
#[derive(Debug, Clone)]
pub struct LaunchSpec {
    pub openvpn: PathBuf,
    pub config: PathBuf,
    pub working_dir: PathBuf,
    /// Add `--auth-user-pass` because the config doesn't ask for credentials itself.
    pub add_auth_user_pass: bool,
}

#[derive(Debug)]
pub enum SessionEvent {
    /// `pkexec` is running: the user is being asked for authorization.
    Authorizing,
    /// The management socket is connected.
    Attached,
    Notification(Notification),
    /// The session is over. `error` is set when it never got going.
    Ended {
        error: Option<String>,
    },
}

enum Cmd {
    Send(String),
    Disconnect,
    Shutdown,
}

pub struct SessionHandle {
    tx: mpsc::Sender<Cmd>,
    finished: Arc<AtomicBool>,
}

impl SessionHandle {
    pub fn send(&self, line: impl Into<String>) {
        let _ = self.tx.send(Cmd::Send(line.into()));
    }

    pub fn disconnect(&self) {
        let _ = self.tx.send(Cmd::Disconnect);
    }

    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::SeqCst)
    }
}

pub type EventSender = async_channel::Sender<(String, SessionEvent)>;

pub fn spawn(
    id: String,
    socket: PathBuf,
    launch: Option<LaunchSpec>,
    events: EventSender,
) -> SessionHandle {
    let (tx, rx) = mpsc::channel();
    let finished = Arc::new(AtomicBool::new(false));
    let handle = SessionHandle {
        tx: tx.clone(),
        finished: finished.clone(),
    };

    std::thread::Builder::new()
        .name(format!("vpn-session-{id}"))
        .spawn(move || {
            let ctx = Ctx {
                id,
                socket,
                events,
                finished,
            };
            ctx.run(launch, rx, tx);
        })
        .expect("failed to spawn session thread");

    handle
}

/// Path of the management socket for a profile.
pub fn socket_path(profile_id: &str) -> PathBuf {
    crate::config::runtime_dir().join(format!("{profile_id}.sock"))
}

/// Whether an OpenVPN daemon is still listening on this socket.
pub fn is_alive(socket: &std::path::Path) -> bool {
    socket.exists() && UnixStream::connect(socket).is_ok()
}

struct Ctx {
    id: String,
    socket: PathBuf,
    events: EventSender,
    finished: Arc<AtomicBool>,
}

impl Ctx {
    fn emit(&self, ev: SessionEvent) {
        let _ = self.events.send_blocking((self.id.clone(), ev));
    }

    fn end(&self, error: Option<String>) {
        self.finished.store(true, Ordering::SeqCst);
        self.emit(SessionEvent::Ended { error });
    }

    fn run(self, launch: Option<LaunchSpec>, rx: mpsc::Receiver<Cmd>, tx: mpsc::Sender<Cmd>) {
        let mut child: Option<(Child, Arc<Mutex<String>>)> = None;

        if let Some(spec) = launch {
            let _ = std::fs::remove_file(&self.socket);
            match self.launch(&spec) {
                Ok(c) => child = Some(c),
                Err(e) => return self.end(Some(e)),
            }
            self.emit(SessionEvent::Authorizing);
        }

        // Wait for the daemon to open its management socket.
        let mut exited_ok_at: Option<Instant> = None;
        let stream = loop {
            match rx.try_recv() {
                Ok(Cmd::Disconnect) | Err(mpsc::TryRecvError::Disconnected) => {
                    if let Some((mut c, _)) = child.take() {
                        let _ = c.kill();
                        let _ = c.wait();
                    }
                    return self.end(None);
                }
                _ => {}
            }

            if let Ok(s) = UnixStream::connect(&self.socket) {
                break s;
            }

            match child.as_mut() {
                Some((c, stderr)) => match c.try_wait() {
                    Ok(Some(status)) if !status.success() => {
                        let msg = describe_exit(status, &stderr.lock().unwrap());
                        return self.end(Some(msg));
                    }
                    Ok(Some(_)) => {
                        let t = *exited_ok_at.get_or_insert_with(Instant::now);
                        if t.elapsed() > Duration::from_secs(5) {
                            return self.end(Some(
                                "OpenVPN started but its control socket never appeared".into(),
                            ));
                        }
                    }
                    _ => {}
                },
                None => {
                    // Re-attaching to a daemon that is gone.
                    let _ = std::fs::remove_file(&self.socket);
                    return self.end(None);
                }
            }
            std::thread::sleep(Duration::from_millis(150));
        };

        // pkexec returns once OpenVPN daemonizes; reap it in the background.
        if let Some((mut c, _)) = child.take() {
            std::thread::spawn(move || {
                let _ = c.wait();
            });
        }

        self.emit(SessionEvent::Attached);

        let Ok(reader) = stream.try_clone() else {
            return self.end(Some("Failed to read the control socket".into()));
        };
        let mut writer = stream;

        let reader_ctx = Ctx {
            id: self.id.clone(),
            socket: self.socket.clone(),
            events: self.events.clone(),
            finished: self.finished.clone(),
        };
        let reader_tx = tx.clone();
        std::thread::Builder::new()
            .name(format!("vpn-reader-{}", self.id))
            .spawn(move || reader_ctx.read_loop(reader, reader_tx))
            .expect("failed to spawn reader thread");

        for line in ["log on all", "state on all", "bytecount 1"] {
            let _ = writeln!(writer, "{line}");
        }

        while let Ok(cmd) = rx.recv() {
            let line = match cmd {
                Cmd::Send(l) => l,
                Cmd::Disconnect => "signal SIGTERM".to_string(),
                Cmd::Shutdown => break,
            };
            if writeln!(writer, "{line}")
                .and_then(|_| writer.flush())
                .is_err()
            {
                break;
            }
        }
        let _ = writer.shutdown(std::net::Shutdown::Both);
    }

    fn launch(&self, spec: &LaunchSpec) -> Result<(Child, Arc<Mutex<String>>), String> {
        let user = glib::user_name().to_string_lossy().into_owned();
        let mut cmd = Command::new("pkexec");
        cmd.arg(&spec.openvpn)
            .arg("--cd")
            .arg(&spec.working_dir)
            .arg("--config")
            .arg(&spec.config)
            .args(["--daemon", "openvpn-gui"])
            .arg("--management")
            .arg(&self.socket)
            .arg("unix")
            .args(["--management-client-user", &user])
            .args(["--management-hold", "--management-query-passwords"])
            .args(["--management-log-cache", "500"])
            .args(["--auth-retry", "interact"])
            .args([
                "--setenv",
                "PATH",
                "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
            ]);
        if spec.add_auth_user_pass {
            cmd.arg("--auth-user-pass");
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        log::info!("Launching OpenVPN for profile {}", self.id);
        let mut child = cmd.spawn().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "pkexec (polkit) is not installed".to_string()
            } else {
                format!("Could not start OpenVPN: {e}")
            }
        })?;

        // Drain stderr so the child never blocks on a full pipe.
        let buf = Arc::new(Mutex::new(String::new()));
        if let Some(mut err) = child.stderr.take() {
            let buf = buf.clone();
            std::thread::spawn(move || {
                let mut chunk = [0u8; 4096];
                while let Ok(n) = err.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    let mut b = buf.lock().unwrap();
                    b.push_str(&String::from_utf8_lossy(&chunk[..n]));
                    if b.len() > 16 * 1024 {
                        let cut = b.len() - 8 * 1024;
                        let cut = (cut..b.len())
                            .find(|i| b.is_char_boundary(*i))
                            .unwrap_or(b.len());
                        b.drain(..cut);
                    }
                }
            });
        }
        Ok((child, buf))
    }

    fn read_loop(self, mut stream: UnixStream, tx: mpsc::Sender<Cmd>) {
        let mut buf = Vec::<u8>::with_capacity(8192);
        let mut chunk = [0u8; 8192];
        loop {
            let n = match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            buf.extend_from_slice(&chunk[..n]);
            while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
                let raw: Vec<u8> = buf.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&raw);
                let line = line.trim_end_matches(['\r', '\n']);
                self.handle_line(line, &tx);
            }
        }
        let _ = tx.send(Cmd::Shutdown);
        let _ = std::fs::remove_file(&self.socket);
        self.end(None);
    }

    fn handle_line(&self, line: &str, tx: &mpsc::Sender<Cmd>) {
        if line.is_empty() || line == "END" || line.starts_with("SUCCESS:") {
            return;
        }
        if line.starts_with("ERROR:") {
            log::debug!("management: {line}");
            return;
        }
        let note = if line.starts_with('>') {
            mgmt::parse_notification(line)
        } else {
            // History lines printed by `log on all` / `state on all`.
            history_line(line)
        };
        let Some(note) = note else { return };
        if note == Notification::Hold {
            let _ = tx.send(Cmd::Send("hold release".into()));
            return;
        }
        self.emit(SessionEvent::Notification(note));
    }
}

const STATE_NAMES: &[&str] = &[
    "CONNECTING",
    "WAIT",
    "AUTH",
    "GET_CONFIG",
    "ASSIGN_IP",
    "ADD_ROUTES",
    "CONNECTED",
    "RECONNECTING",
    "EXITING",
    "RESOLVE",
    "TCP_CONNECT",
    "AUTH_PENDING",
];

fn history_line(line: &str) -> Option<Notification> {
    let second = line.split(',').nth(1)?;
    if STATE_NAMES.contains(&second) {
        mgmt::parse_state(line).map(Notification::State)
    } else {
        mgmt::parse_log(line).map(Notification::Log)
    }
}

fn describe_exit(status: ExitStatus, stderr: &str) -> String {
    match status.code() {
        Some(126) => "Authorization was cancelled".into(),
        Some(127) => "Not authorized to start OpenVPN".into(),
        code => {
            let tail: Vec<&str> = stderr
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect();
            let tail = tail
                .iter()
                .rev()
                .take(3)
                .rev()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n");
            if tail.is_empty() {
                format!("OpenVPN exited with code {}", code.unwrap_or(-1))
            } else {
                tail
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_history_lines() {
        assert!(matches!(
            history_line("1797341386,CONNECTING,,,,,,"),
            Some(Notification::State(_))
        ));
        assert!(matches!(
            history_line("1797341386,I,OpenVPN 2.7.9"),
            Some(Notification::Log(_))
        ));
        assert!(matches!(
            history_line("1797341386,,MANAGEMENT: client_uid=1000"),
            Some(Notification::Log(_))
        ));
        assert!(history_line("garbage").is_none());
    }
}

/// End-to-end check of the management client against a real (unprivileged)
/// OpenVPN process. Run with `cargo test -- --ignored`.
#[cfg(test)]
pub(crate) mod integration {
    use super::*;
    use crate::vpn::mgmt::PasswordMsg;

    pub(crate) fn start_openvpn(sock: &std::path::Path) -> Child {
        let _ = std::fs::remove_file(sock);
        let user = glib::user_name().to_string_lossy().into_owned();
        let child = Command::new("openvpn")
            .args([
                "--client",
                "--dev",
                "null",
                "--remote",
                "127.0.0.1",
                "1194",
                "--proto",
                "udp",
                "--nobind",
            ])
            .arg("--management")
            .arg(sock)
            .args(["unix", "--management-client-user", &user])
            .args([
                "--management-hold",
                "--management-query-passwords",
                "--auth-user-pass",
            ])
            .args([
                "--auth-retry",
                "interact",
                "--ca",
                "/dev/null",
                "--verb",
                "3",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("openvpn installed");
        for _ in 0..50 {
            if sock.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        child
    }

    fn next(rx: &async_channel::Receiver<(String, SessionEvent)>) -> SessionEvent {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match rx.try_recv() {
                Ok((_, ev)) => return ev,
                Err(_) if Instant::now() > deadline => {
                    panic!("timed out waiting for session event")
                }
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    fn wait_for(
        rx: &async_channel::Receiver<(String, SessionEvent)>,
        pred: impl Fn(&SessionEvent) -> bool,
    ) -> SessionEvent {
        loop {
            let ev = next(rx);
            if pred(&ev) {
                return ev;
            }
        }
    }

    #[test]
    #[ignore = "needs the openvpn binary"]
    fn attaches_releases_hold_and_answers_password() {
        let dir = std::env::temp_dir().join(format!("ovpn-gui-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("a.sock");
        let mut child = start_openvpn(&sock);

        let (tx, rx) = async_channel::unbounded();
        let handle = spawn("t".into(), sock.clone(), None, tx);
        assert!(matches!(next(&rx), SessionEvent::Attached));

        // Hold is released by the session itself; OpenVPN then asks for credentials.
        wait_for(
            &rx,
            |e| matches!(e, SessionEvent::Notification(Notification::Password(PasswordMsg::Need { kind, .. })) if kind == "Auth"),
        );
        handle.send(format!("username \"Auth\" {}", mgmt::quote("alice")));
        handle.send(format!("password \"Auth\" {}", mgmt::quote("s3cr\"et")));

        // Bogus CA → OpenVPN gives up after reading the credentials.
        wait_for(&rx, |e| {
            matches!(e, SessionEvent::Notification(Notification::Fatal(_)))
        });
        assert!(matches!(
            wait_for(&rx, |e| matches!(e, SessionEvent::Ended { .. })),
            SessionEvent::Ended { error: None }
        ));
        assert!(handle.is_finished());
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "needs the openvpn binary"]
    fn disconnect_terminates_daemon() {
        let dir = std::env::temp_dir().join(format!("ovpn-gui-test-d-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("b.sock");
        let mut child = start_openvpn(&sock);

        let (tx, rx) = async_channel::unbounded();
        let handle = spawn("t".into(), sock.clone(), None, tx);
        wait_for(&rx, |e| {
            matches!(e, SessionEvent::Notification(Notification::Password(_)))
        });
        assert!(!handle.is_finished());

        handle.disconnect();
        wait_for(&rx, |e| matches!(e, SessionEvent::Ended { .. }));
        child.wait().unwrap();
        assert!(!sock.exists(), "socket cleaned up");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
