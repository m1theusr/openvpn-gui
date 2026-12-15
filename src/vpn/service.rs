//! Main-thread view of all VPN sessions.
//!
//! [`VpnService`] owns the [`session`](super::session) threads, folds their
//! notifications into per-profile [`Connection`] state and broadcasts
//! [`VpnEvent`]s to the UI.

use std::cell::{Ref, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use super::mgmt::{
    self, DynamicChallenge, LogLine, Notification, PasswordMsg, StateLine, StaticChallenge,
};
use super::session::{self, LaunchSpec, SessionEvent, SessionHandle};

pub const HISTORY_LEN: usize = 60;
const LOG_LEN: usize = 2000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Disconnected,
    /// Waiting for polkit authorization.
    Authorizing,
    Connecting(String),
    WaitingCredentials,
    /// Waiting for the user to finish signing in through the browser (SSO).
    WebAuth(String),
    Connected,
    Reconnecting(String),
    Disconnecting,
}

impl Status {
    pub fn is_active(&self) -> bool {
        !matches!(self, Status::Disconnected)
    }

    pub fn is_connected(&self) -> bool {
        matches!(self, Status::Connected)
    }

    pub fn is_busy(&self) -> bool {
        self.is_active() && !self.is_connected()
    }

    pub fn title(&self) -> &'static str {
        match self {
            Status::Disconnected => "Disconnected",
            Status::Authorizing => "Authorizing",
            Status::Connecting(_) | Status::WaitingCredentials | Status::WebAuth(_) => "Connecting",
            Status::Connected => "Connected",
            Status::Reconnecting(_) => "Reconnecting",
            Status::Disconnecting => "Disconnecting",
        }
    }

    pub fn detail(&self) -> String {
        match self {
            Status::Disconnected => "Not connected".into(),
            Status::Authorizing => "Waiting for administrator authorization…".into(),
            Status::Connecting(phase) => phase.clone(),
            Status::WaitingCredentials => "Waiting for credentials…".into(),
            Status::WebAuth(_) => "Finish signing in with your browser".into(),
            Status::Connected => "Secure tunnel established".into(),
            Status::Reconnecting(reason) if !reason.is_empty() => {
                format!("Reconnecting ({reason})…")
            }
            Status::Reconnecting(_) => "Reconnecting…".into(),
            Status::Disconnecting => "Disconnecting…".into(),
        }
    }
}

fn phase_label(state: &str) -> String {
    match state {
        "RESOLVE" => "Resolving server address…",
        "TCP_CONNECT" | "CONNECTING" => "Contacting server…",
        "WAIT" => "Waiting for server response…",
        "AUTH" => "Authenticating…",
        "AUTH_PENDING" => "Waiting for authentication…",
        "GET_CONFIG" => "Downloading configuration…",
        "ASSIGN_IP" => "Assigning IP address…",
        "ADD_ROUTES" => "Configuring routes…",
        _ => "Connecting…",
    }
    .into()
}

#[derive(Debug, Clone)]
pub struct Credentials {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Clone)]
pub enum CredentialKind {
    /// Username + password, optionally followed by a static challenge (OTP).
    UserPass {
        realm: String,
        static_challenge: Option<StaticChallenge>,
    },
    PrivateKey,
    /// A challenge that only needs a response.
    Challenge {
        text: String,
        echo: bool,
    },
}

#[derive(Debug, Clone)]
enum Reply {
    Password(String),
    Dynamic(DynamicChallenge),
    CrResponse,
}

#[derive(Debug, Clone)]
pub struct CredentialRequest {
    pub profile_id: String,
    pub kind: CredentialKind,
    /// The previous attempt was rejected.
    pub retry: bool,
    pub prefill: Option<Credentials>,
    reply: Reply,
}

#[derive(Debug, Clone)]
pub enum CredentialAnswer {
    UserPass {
        username: String,
        password: String,
        response: Option<String>,
    },
    Secret(String),
}

#[derive(Debug, Clone)]
pub enum VpnEvent {
    StatusChanged {
        id: String,
    },
    Traffic {
        id: String,
    },
    Log {
        id: String,
        line: LogLine,
    },
    CredentialsRequired(CredentialRequest),
    WebAuth {
        id: String,
        url: String,
    },
    Connected {
        id: String,
    },
    Disconnected {
        id: String,
        error: Option<String>,
        auth_rejected: bool,
    },
}

#[derive(Debug)]
pub struct Connection {
    pub status: Status,
    pub connected_since: Option<i64>,
    pub local_ip: String,
    pub remote_ip: String,
    pub remote_port: String,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub rate_in: f64,
    pub rate_out: f64,
    /// (download, upload) bytes/s samples, oldest first.
    pub history: VecDeque<(f64, f64)>,
    pub last_sample_at: Option<Instant>,
    pub log: VecDeque<LogLine>,
    pub last_error: Option<String>,
    pub web_auth_url: Option<String>,
    user_stop: bool,
    auth_failed: bool,
    exit_reason: Option<String>,
    pending_creds: Option<Credentials>,
    dynamic: Option<DynamicChallenge>,
    last_bytes: Option<(Instant, u64, u64)>,
}

impl Default for Connection {
    fn default() -> Self {
        Self {
            status: Status::Disconnected,
            connected_since: None,
            local_ip: String::new(),
            remote_ip: String::new(),
            remote_port: String::new(),
            bytes_in: 0,
            bytes_out: 0,
            rate_in: 0.0,
            rate_out: 0.0,
            history: VecDeque::with_capacity(HISTORY_LEN),
            last_sample_at: None,
            log: VecDeque::new(),
            last_error: None,
            web_auth_url: None,
            user_stop: false,
            auth_failed: false,
            exit_reason: None,
            pending_creds: None,
            dynamic: None,
            last_bytes: None,
        }
    }
}

impl Connection {
    fn reset_for_session(&mut self) {
        let log = std::mem::take(&mut self.log);
        *self = Connection {
            log,
            ..Default::default()
        };
    }

    fn push_log(&mut self, line: LogLine) {
        if self.log.len() >= LOG_LEN {
            self.log.pop_front();
        }
        self.log.push_back(line);
    }
}

type Listener = Box<dyn Fn(&VpnEvent) -> glib::ControlFlow>;

struct Inner {
    sessions: RefCell<HashMap<String, SessionHandle>>,
    conns: RefCell<HashMap<String, Connection>>,
    listeners: RefCell<Vec<Listener>>,
    primary: RefCell<Option<String>>,
    events_tx: session::EventSender,
}

#[derive(Clone)]
pub struct VpnService(Rc<Inner>);

impl VpnService {
    pub fn new() -> Self {
        let (tx, rx) = async_channel::unbounded::<(String, SessionEvent)>();
        let inner = Rc::new(Inner {
            sessions: RefCell::default(),
            conns: RefCell::default(),
            listeners: RefCell::default(),
            primary: RefCell::default(),
            events_tx: tx,
        });
        let weak: Weak<Inner> = Rc::downgrade(&inner);
        glib::spawn_future_local(async move {
            while let Ok((id, ev)) = rx.recv().await {
                let Some(inner) = weak.upgrade() else { break };
                VpnService(inner).handle(id, ev);
            }
        });
        Self(inner)
    }

    /// Register a listener; it is dropped once it returns `Break`.
    pub fn subscribe(&self, f: impl Fn(&VpnEvent) -> glib::ControlFlow + 'static) {
        self.0.listeners.borrow_mut().push(Box::new(f));
    }

    fn emit(&self, ev: VpnEvent) {
        // Listeners may subscribe re-entrantly; collect them first.
        let listeners = std::mem::take(&mut *self.0.listeners.borrow_mut());
        let mut kept: Vec<Listener> = listeners
            .into_iter()
            .filter(|l| l(&ev) == glib::ControlFlow::Continue)
            .collect();
        let mut current = self.0.listeners.borrow_mut();
        kept.append(&mut current);
        *current = kept;
    }

    pub fn status(&self, id: &str) -> Status {
        self.0
            .conns
            .borrow()
            .get(id)
            .map(|c| c.status.clone())
            .unwrap_or(Status::Disconnected)
    }

    pub fn connection(&self, id: &str) -> Option<Ref<'_, Connection>> {
        Ref::filter_map(self.0.conns.borrow(), |m| m.get(id)).ok()
    }

    pub fn active_ids(&self) -> Vec<String> {
        self.0
            .conns
            .borrow()
            .iter()
            .filter(|(_, c)| c.status.is_active())
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub fn any_active(&self) -> bool {
        self.0.conns.borrow().values().any(|c| c.status.is_active())
    }

    /// The connection the dashboard should focus on.
    pub fn primary(&self) -> Option<String> {
        let p = self.0.primary.borrow().clone();
        match p {
            Some(id) if self.status(&id).is_active() => Some(id),
            _ => {
                let conns = self.0.conns.borrow();
                conns
                    .iter()
                    .find(|(_, c)| c.status.is_connected())
                    .or_else(|| conns.iter().find(|(_, c)| c.status.is_active()))
                    .map(|(id, _)| id.clone())
            }
        }
    }

    fn has_session(&self, id: &str) -> bool {
        self.0
            .sessions
            .borrow()
            .get(id)
            .is_some_and(|s| !s.is_finished())
    }

    pub fn connect(&self, id: &str, spec: LaunchSpec, creds: Option<Credentials>) {
        if self.has_session(id) {
            return;
        }
        {
            let mut conns = self.0.conns.borrow_mut();
            let c = conns.entry(id.to_string()).or_default();
            c.reset_for_session();
            c.status = Status::Authorizing;
            c.pending_creds = creds;
        }
        *self.0.primary.borrow_mut() = Some(id.to_string());
        let handle = session::spawn(
            id.to_string(),
            session::socket_path(id),
            Some(spec),
            self.0.events_tx.clone(),
        );
        self.0.sessions.borrow_mut().insert(id.to_string(), handle);
        self.emit(VpnEvent::StatusChanged { id: id.to_string() });
    }

    /// Re-attach to daemons left running by a previous instance.
    pub fn restore(&self, ids: &[String]) {
        for id in ids {
            let sock = session::socket_path(id);
            if self.has_session(id) || !session::is_alive(&sock) {
                continue;
            }
            log::info!("Restoring running connection {id}");
            {
                let mut conns = self.0.conns.borrow_mut();
                let c = conns.entry(id.clone()).or_default();
                c.reset_for_session();
                c.status = Status::Connecting("Restoring connection…".into());
            }
            let handle = session::spawn(id.clone(), sock, None, self.0.events_tx.clone());
            self.0.sessions.borrow_mut().insert(id.clone(), handle);
            self.emit(VpnEvent::StatusChanged { id: id.clone() });
        }
    }

    pub fn disconnect(&self, id: &str) {
        if !self.0.sessions.borrow().contains_key(id) {
            return;
        }
        if let Some(c) = self.0.conns.borrow_mut().get_mut(id) {
            c.user_stop = true;
            c.status = Status::Disconnecting;
        }
        if let Some(handle) = self.0.sessions.borrow().get(id) {
            handle.disconnect();
        }
        self.emit(VpnEvent::StatusChanged { id: id.to_string() });
    }

    pub fn answer(&self, req: &CredentialRequest, answer: CredentialAnswer) {
        let sessions = self.0.sessions.borrow();
        let Some(session) = sessions.get(&req.profile_id) else {
            return;
        };

        match (&req.reply, answer) {
            (
                Reply::Password(realm),
                CredentialAnswer::UserPass {
                    username,
                    password,
                    response,
                },
            ) => {
                let password = match (&req.kind, response) {
                    (
                        CredentialKind::UserPass {
                            static_challenge: Some(sc),
                            ..
                        },
                        Some(resp),
                    ) => mgmt::static_challenge_password(sc, &password, &resp),
                    _ => password,
                };
                session.send(format!(
                    "username {} {}",
                    mgmt::quote(realm),
                    mgmt::quote(&username)
                ));
                session.send(format!(
                    "password {} {}",
                    mgmt::quote(realm),
                    mgmt::quote(&password)
                ));
            }
            (Reply::Password(realm), CredentialAnswer::Secret(secret)) => {
                session.send(format!(
                    "password {} {}",
                    mgmt::quote(realm),
                    mgmt::quote(&secret)
                ));
            }
            (Reply::Dynamic(dc), CredentialAnswer::Secret(resp)) => {
                session.send(format!("username \"Auth\" {}", mgmt::quote(&dc.username)));
                session.send(format!(
                    "password \"Auth\" {}",
                    mgmt::quote(&mgmt::dynamic_challenge_password(dc, &resp))
                ));
            }
            (Reply::CrResponse, CredentialAnswer::Secret(resp)) => {
                session.send(format!(
                    "cr-response {}",
                    mgmt::base64_encode(resp.as_bytes())
                ));
            }
            _ => log::warn!("Mismatched credential answer"),
        }
        drop(sessions);

        if let Some(c) = self.0.conns.borrow_mut().get_mut(&req.profile_id)
            && c.status == Status::WaitingCredentials
        {
            c.status = Status::Connecting("Authenticating…".into());
        }
        self.emit(VpnEvent::StatusChanged {
            id: req.profile_id.clone(),
        });
    }

    /// Stop every session; optionally wait (bounded) for them to exit.
    pub fn shutdown(&self, disconnect: bool) {
        if !disconnect {
            return;
        }
        let sessions = self.0.sessions.borrow();
        for s in sessions.values() {
            s.disconnect();
        }
        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline && sessions.values().any(|s| !s.is_finished()) {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn handle(&self, id: String, ev: SessionEvent) {
        match ev {
            SessionEvent::Authorizing => {}
            SessionEvent::Attached => {
                self.update(&id, |c| {
                    if c.status == Status::Authorizing {
                        c.status = Status::Connecting("Starting…".into());
                    }
                });
                self.emit(VpnEvent::StatusChanged { id });
            }
            SessionEvent::Notification(n) => self.handle_notification(id, n),
            SessionEvent::Ended { error } => self.handle_end(id, error),
        }
    }

    fn update<R>(&self, id: &str, f: impl FnOnce(&mut Connection) -> R) -> R {
        let mut conns = self.0.conns.borrow_mut();
        f(conns.entry(id.to_string()).or_default())
    }

    fn handle_notification(&self, id: String, n: Notification) {
        match n {
            Notification::State(s) => self.handle_state(id, s),
            Notification::ByteCount { rx, tx } => {
                self.update(&id, |c| {
                    let now = Instant::now();
                    if let Some((t, r0, t0)) = c.last_bytes {
                        let dt = now.duration_since(t).as_secs_f64().max(0.2);
                        c.rate_in = rx.saturating_sub(r0) as f64 / dt;
                        c.rate_out = tx.saturating_sub(t0) as f64 / dt;
                        if c.history.len() >= HISTORY_LEN {
                            c.history.pop_front();
                        }
                        c.history.push_back((c.rate_in, c.rate_out));
                        c.last_sample_at = Some(now);
                    }
                    c.last_bytes = Some((now, rx, tx));
                    c.bytes_in = rx;
                    c.bytes_out = tx;
                });
                self.emit(VpnEvent::Traffic { id });
            }
            Notification::Log(line) => {
                self.update(&id, |c| {
                    if line.message.contains("AUTH_FAILED") {
                        c.auth_failed = true;
                    }
                    if line.flags.contains('F') {
                        c.last_error = Some(line.message.clone());
                    }
                    c.push_log(line.clone());
                });
                self.emit(VpnEvent::Log { id, line });
            }
            Notification::Fatal(msg) => {
                self.update(&id, |c| c.last_error = Some(msg));
            }
            Notification::Password(PasswordMsg::Need {
                kind,
                static_challenge,
            }) => {
                self.handle_password_need(id, kind, static_challenge);
            }
            Notification::Password(PasswordMsg::Failed { dynamic, .. }) => {
                self.update(&id, |c| match dynamic {
                    Some(dc) => c.dynamic = Some(dc),
                    None => c.auth_failed = true,
                });
            }
            Notification::WebAuth(url) => {
                if !mgmt::is_safe_url(&url) {
                    log::warn!("Ignoring unsafe sign-in URL from server");
                    return;
                }
                self.update(&id, |c| {
                    c.web_auth_url = Some(url.clone());
                    c.status = Status::WebAuth(url.clone());
                });
                self.emit(VpnEvent::StatusChanged { id: id.clone() });
                self.emit(VpnEvent::WebAuth { id, url });
            }
            Notification::CrText { echo, text } => {
                self.update(&id, |c| c.status = Status::WaitingCredentials);
                self.emit(VpnEvent::StatusChanged { id: id.clone() });
                self.emit(VpnEvent::CredentialsRequired(CredentialRequest {
                    profile_id: id,
                    kind: CredentialKind::Challenge { text, echo },
                    retry: false,
                    prefill: None,
                    reply: Reply::CrResponse,
                }));
            }
            Notification::Password(PasswordMsg::Other(_))
            | Notification::Hold
            | Notification::Info(_)
            | Notification::Other(_) => {}
        }
    }

    fn handle_state(&self, id: String, s: StateLine) {
        let became_connected = self.update(&id, |c| {
            let was_connected = c.status.is_connected();
            match s.name.as_str() {
                "CONNECTED" => {
                    c.status = Status::Connected;
                    c.connected_since = Some(s.time);
                    c.local_ip = s.local_ip.clone();
                    c.remote_ip = s.remote_ip.clone();
                    c.remote_port = s.remote_port.clone();
                    c.auth_failed = false;
                    c.pending_creds = None;
                    c.web_auth_url = None;
                    c.last_error = None;
                }
                "RECONNECTING" => {
                    if s.desc.contains("auth") {
                        c.auth_failed = true;
                    }
                    c.status = Status::Reconnecting(s.desc.clone());
                    c.connected_since = None;
                    c.last_bytes = None;
                }
                "EXITING" => {
                    c.exit_reason = Some(s.desc.clone());
                    c.status = Status::Disconnecting;
                }
                "AUTH_PENDING" => {
                    c.status = match &c.web_auth_url {
                        Some(url) => Status::WebAuth(url.clone()),
                        None => Status::Connecting(phase_label("AUTH_PENDING")),
                    };
                }
                other => {
                    if !matches!(c.status, Status::WaitingCredentials | Status::WebAuth(_)) {
                        c.status = Status::Connecting(phase_label(other));
                    }
                }
            }
            !was_connected && c.status.is_connected()
        });
        self.emit(VpnEvent::StatusChanged { id: id.clone() });
        if became_connected {
            self.emit(VpnEvent::Connected { id });
        }
    }

    fn handle_password_need(&self, id: String, kind: String, sc: Option<StaticChallenge>) {
        enum Outcome {
            Auto(CredentialRequest, Credentials),
            Ask(CredentialRequest),
        }

        let outcome = self.update(&id, |c| {
            if kind == "Auth"
                && let Some(dc) = c.dynamic.take()
            {
                return Outcome::Ask(CredentialRequest {
                    profile_id: id.clone(),
                    kind: CredentialKind::Challenge {
                        text: dc.text.clone(),
                        echo: dc.echo,
                    },
                    retry: false,
                    prefill: None,
                    reply: Reply::Dynamic(dc),
                });
            }
            let retry = std::mem::take(&mut c.auth_failed);
            let creds = if retry { None } else { c.pending_creds.take() };
            let request = CredentialRequest {
                profile_id: id.clone(),
                kind: if kind == "Private Key" {
                    CredentialKind::PrivateKey
                } else {
                    CredentialKind::UserPass {
                        realm: kind.clone(),
                        static_challenge: sc.clone(),
                    }
                },
                retry,
                prefill: creds.clone(),
                reply: Reply::Password(kind.clone()),
            };
            match creds {
                // Saved credentials and nothing else to ask: answer silently.
                Some(creds) if kind == "Auth" && sc.is_none() => {
                    c.status = Status::Connecting("Authenticating…".into());
                    Outcome::Auto(request, creds)
                }
                _ => {
                    c.status = Status::WaitingCredentials;
                    Outcome::Ask(request)
                }
            }
        });

        match outcome {
            Outcome::Auto(request, creds) => self.answer(
                &request,
                CredentialAnswer::UserPass {
                    username: creds.username,
                    password: creds.password,
                    response: None,
                },
            ),
            Outcome::Ask(request) => {
                self.emit(VpnEvent::StatusChanged { id });
                self.emit(VpnEvent::CredentialsRequired(request));
            }
        }
    }

    fn handle_end(&self, id: String, error: Option<String>) {
        self.0.sessions.borrow_mut().remove(&id);
        let (error, auth_rejected) = self.update(&id, |c| {
            let was_connected = c.connected_since.is_some();
            let auth_rejected =
                c.auth_failed || c.exit_reason.as_deref().is_some_and(|r| r.contains("auth"));
            let error = if c.user_stop {
                None
            } else if let Some(e) = error {
                Some(e)
            } else if auth_rejected {
                Some("Authentication failed".to_string())
            } else if let Some(e) = c.last_error.clone() {
                Some(e)
            } else if was_connected {
                Some("The connection was closed".to_string())
            } else if c.status == Status::Disconnecting || c.status == Status::Disconnected {
                None
            } else {
                Some("Could not establish the connection".to_string())
            };
            c.status = Status::Disconnected;
            c.connected_since = None;
            c.rate_in = 0.0;
            c.rate_out = 0.0;
            c.pending_creds = None;
            c.last_error = error.clone();
            (error, auth_rejected && !c.user_stop)
        });
        if self.0.primary.borrow().as_deref() == Some(id.as_str()) {
            *self.0.primary.borrow_mut() = None;
        }
        self.emit(VpnEvent::StatusChanged { id: id.clone() });
        self.emit(VpnEvent::Disconnected {
            id,
            error,
            auth_rejected,
        });
    }
}

#[cfg(test)]
mod integration {
    use super::*;
    use std::cell::RefCell;

    /// Drive the service against a real unprivileged OpenVPN through the
    /// "restore" path (no pkexec): credentials are requested, answered, and
    /// the fatal CA error surfaces as the disconnect reason.
    #[test]
    #[ignore = "needs the openvpn binary"]
    fn service_requests_credentials_and_reports_failure() {
        let ctx = glib::MainContext::default();
        let _guard = ctx.acquire().unwrap();

        let id = format!("itest-{}", std::process::id());
        let sock = session::socket_path(&id);
        let mut child = session::integration::start_openvpn(&sock);

        let vpn = VpnService::new();
        let events: Rc<RefCell<Vec<VpnEvent>>> = Rc::default();
        let ev = events.clone();
        let v = vpn.clone();
        vpn.subscribe(move |e| {
            if let VpnEvent::CredentialsRequired(req) = e {
                assert!(matches!(req.kind, CredentialKind::UserPass { .. }));
                v.answer(
                    req,
                    CredentialAnswer::UserPass {
                        username: "alice".into(),
                        password: "pw".into(),
                        response: None,
                    },
                );
            }
            ev.borrow_mut().push(e.clone());
            glib::ControlFlow::Continue
        });
        vpn.restore(std::slice::from_ref(&id));
        assert!(vpn.status(&id).is_busy());

        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline
            && !events
                .borrow()
                .iter()
                .any(|e| matches!(e, VpnEvent::Disconnected { .. }))
        {
            ctx.iteration(false);
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = child.wait();

        let events = events.borrow();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, VpnEvent::CredentialsRequired(_)))
        );
        assert!(events.iter().any(|e| matches!(e, VpnEvent::Log { .. })));
        let Some(VpnEvent::Disconnected {
            error: Some(err),
            auth_rejected,
            ..
        }) = events
            .iter()
            .find(|e| matches!(e, VpnEvent::Disconnected { .. }))
        else {
            panic!("expected a failed disconnect, got {events:?}");
        };
        assert!(err.contains("CA"), "unexpected error: {err}");
        assert!(!auth_rejected);
        assert_eq!(vpn.status(&id), Status::Disconnected);
    }
}
