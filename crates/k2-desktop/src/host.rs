//! Host callback seam implemented by `k2-daemon` and installed before desktop
//! routes or streams run.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock, RwLock};

use k2_core::cli_name;
use k2_daemon_ctx::CliResponse;
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;

/// Session passport principal (workspace + agent address) resolved by the daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPrincipal {
    pub workspace_uuid: String,
    pub agent_address: String,
}

/// Who a person's shell tab acts as (`session_origin::TabActsAs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellTabActsAs {
    /// The owner token opened it (the owner's own app).
    OwnerToken,
    /// A live login opened it; `role` is its role now.
    Login {
        username: String,
        role: k2_core::connect_users::Role,
    },
    /// The login that opened it is gone or disabled.
    LoginGone,
    /// No opener is recorded (open before a restart, or no session id).
    Unknown,
}

/// Refusal text for [`ShellTabActsAs::Unknown`].
pub const SHELL_OPENER_UNKNOWN: &str = concat!(
    k2_core::product_name!(),
    " can't tell who opened this shell tab (it was open before ",
    k2_core::product_name!(),
    " restarted): open a new tab and run it there"
);

/// Refusal text for [`ShellTabActsAs::LoginGone`].
pub const SHELL_OPENER_GONE: &str =
    "the login that opened this shell tab can't sign in any more: sign in and open a new tab";

/// Availability class of the server's root helper (`root_helper::Kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootHelperKind {
    /// Installed and runnable via passwordless sudo.
    Root,
    /// Not installed.
    Missing,
    /// Installed, but sudoers does not allow this user to run it.
    NotAllowed,
}

/// Snapshot of the server's root helper state needed by desktop checks
/// (`root_helper::RootHelperState`).
#[derive(Debug, Clone, PartialEq)]
pub struct RootHelperStatus {
    pub kind: RootHelperKind,
    pub protocol: u32,
    pub version_json: Option<Value>,
}

impl RootHelperStatus {
    pub fn missing() -> Self {
        Self {
            kind: RootHelperKind::Missing,
            protocol: 0,
            version_json: None,
        }
    }

    /// Usable as a door at `min` protocol or newer.
    pub fn usable(&self, min: u32) -> bool {
        self.kind == RootHelperKind::Root && self.protocol >= min
    }
}

/// Default refusal code for a phone paired without its own user check.
pub const DEFAULT_PAIR_AGAIN: &str = "device_session_ended";
pub const DEFAULT_PAIR_AGAIN_REASON: &str = "owner_keep_required";
pub const DEFAULT_PAIR_AGAIN_HINT: &str = concat!(
    "This phone needs one step before it can use chat, calls or remote desktop: ask the server's owner to keep it (Settings → Network → Companion → Paired phones), or pair it again. Pair it again from your own sign-in: sign in as yourself on the desktop app (or a browser), open Settings → Network → Companion → Pair a phone, and scan the new code (or run ",
    cli_name!(),
    " users pair-phone signed in as yourself). It can't be requested."
);

/// Host callbacks implemented by `k2-daemon` and installed at startup.
pub trait DesktopHost: Send + Sync + 'static {
    /// Friendly server name (`connect_device_routes::server_display_name(None)`).
    fn server_display_name(&self) -> String {
        k2_core::brand::PRODUCT_NAME.to_string()
    }

    /// Resolve a workspace token/id/handle/path to its workspace id.
    fn workspace_id_by_token(&self, _token: &str) -> Option<String> {
        None
    }

    /// Broadcast a `desktop_state` or `open_desktop` event.
    fn emit_desktop(&self, _kind: &str, _payload: Value) {}

    /// Send a phone push notice to owners.
    fn notify_desktop(&self, _kind_id: &str, _text: &str, _owners: Vec<String>) {}

    /// Owner login confirmation gate (`connect_users_routes::owner_login_gate`).
    fn owner_login_gate(&self, _kind: &str, _target: &str, _confirm_token: Option<&str>) -> Result<(), CliResponse> {
        Ok(())
    }

    /// Refusal answer for a phone paired without its own user check.
    fn pair_again(&self) -> CliResponse {
        CliResponse {
            status: "403 Forbidden",
            content_type: "application/json",
            body: json!({
                "ok": false,
                "code": self.pair_again_code(),
                "reason": DEFAULT_PAIR_AGAIN_REASON,
                "error": {
                    "code": self.pair_again_code(),
                    "hint": self.pair_again_hint(),
                    "details": self.pair_again_details(),
                },
            })
            .to_string(),
        }
    }

    fn pair_again_code(&self) -> &'static str {
        DEFAULT_PAIR_AGAIN
    }

    fn pair_again_hint(&self) -> &'static str {
        DEFAULT_PAIR_AGAIN_HINT
    }

    fn pair_again_details(&self) -> Value {
        json!({ "reason": DEFAULT_PAIR_AGAIN_REASON })
    }

    /// Sidecar thread address for a session (`cell_identity::sidecar_thread_addr`).
    fn sidecar_thread_addr(&self, _project_id: &str, _session_id: &str) -> Option<String> {
        None
    }

    /// Live session's spawn name (`v2_session_map::agent_name_for_session_id`).
    fn agent_name_for_session_id(&self, _id: &k2_core::session::SessionId) -> Option<String> {
        None
    }

    /// Live session's passport principal (`session_token::principal_for_session`).
    fn session_principal(&self, _session_id: &str) -> Option<SessionPrincipal> {
        None
    }

    /// Who a shell tab acts as (`session_origin::tab_acts_as`).
    fn shell_tab_acts_as(&self, _session_id: &str) -> ShellTabActsAs {
        ShellTabActsAs::Unknown
    }

    /// Root helper availability (`root_helper::state()`).
    fn root_helper_desktop_ok(&self) -> bool {
        false
    }

    /// Root helper availability snapshot (`root_helper::state()`).
    fn root_helper_status(&self) -> RootHelperStatus {
        RootHelperStatus::missing()
    }

    /// Whether this build disables system helpers (`root_helper::system_helpers_off().is_some()`).
    fn root_helper_system_helpers_off(&self) -> bool {
        !k2_core::brand::install::SYSTEM_HELPERS
    }

    /// Root helper `desktop packages install` call.
    fn root_helper_install_desktop_packages(&self) -> Result<String, String> {
        Err("root helper not installed".into())
    }

    /// Root helper `desktop x11-dir` call.
    fn root_helper_desktop_x11_dir(&self) -> Result<(), String> {
        Err("root helper not installed".into())
    }

    /// Linux user systemd manager environment (`publish_dev::user_manager_env`).
    #[cfg(unix)]
    fn user_manager_env(&self) -> Vec<(&'static str, String)> {
        Vec::new()
    }

    /// Linux user systemd services probe (`publish_dev::user_services().is_ok()`).
    #[cfg(target_os = "linux")]
    fn user_services_ok(&self) -> bool {
        false
    }

    /// Turn Nagle off on a viewer TCP stream (`tunnel_tls_listener::no_nagle`).
    fn no_nagle(&self, stream: &TcpStream) {
        let on = std::env::var("K2_TUNNEL_NODELAY")
            .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "off" | "no"))
            .unwrap_or(true);
        if on {
            if let Err(e) = stream.set_nodelay(true) {
                k2_core::log_debug!("[desktop] set TCP_NODELAY: {e}");
            }
        }
    }

    /// Send an HTTP refusal response on a TCP stream (`routes::http::send_response`).
    fn send_http_response<'a>(
        &'a self,
        stream: &'a mut TcpStream,
        status: &'a str,
        content_type: &'a str,
        body: &'a str,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let resp = format!(
                "HTTP/1.1 {status}\r\n\
                 Content-Type: {content_type}\r\n\
                 Content-Length: {}\r\n\
                 Access-Control-Allow-Origin: *\r\n\
                 Access-Control-Expose-Headers: *\r\n\
                 {}\r\n\
                 {body}",
                body.len(),
                k2_core::frame_policy::CONNECT_HEADER_LINES,
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        })
    }
}

struct DefaultHost;
impl DesktopHost for DefaultHost {}

static INSTALLED: OnceLock<Arc<dyn DesktopHost>> = OnceLock::new();
static TEST_HOST: RwLock<Option<Arc<dyn DesktopHost>>> = RwLock::new(None);

/// Install the process-wide daemon host (idempotent; first caller wins).
pub fn install_host(host: Arc<dyn DesktopHost>) {
    let _ = INSTALLED.set(host);
}

/// Active host: a test override if set, else the installed daemon host, else
/// the standalone default host.
pub fn current() -> Arc<dyn DesktopHost> {
    if let Some(h) = TEST_HOST.read().unwrap_or_else(|p| p.into_inner()).as_ref() {
        return h.clone();
    }
    INSTALLED.get().cloned().unwrap_or_else(|| Arc::new(DefaultHost))
}

/// Tests: install a fake host until the guard drops.
pub fn set_for_test(host: Arc<dyn DesktopHost>) -> TestHostGuard {
    *TEST_HOST.write().unwrap_or_else(|p| p.into_inner()) = Some(host);
    TestHostGuard
}

pub struct TestHostGuard;

impl Drop for TestHostGuard {
    fn drop(&mut self) {
        *TEST_HOST.write().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

#[cfg(test)]
pub(crate) mod test_host {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use serde_json::Value;
    use tokio::sync::broadcast;

    use super::{DesktopHost, SessionPrincipal, ShellTabActsAs};

    static TEST_SHELL_OPENERS: Mutex<Option<HashMap<k2_core::session::SessionId, String>>> = Mutex::new(None);
    static TEST_SESSION_FENCED: Mutex<Option<HashMap<k2_core::session::SessionId, bool>>> = Mutex::new(None);

    pub fn record_shell_opener(id: k2_core::session::SessionId, opener: &str) {
        let mut g = TEST_SHELL_OPENERS.lock().unwrap_or_else(|p| p.into_inner());
        g.get_or_insert_with(HashMap::new).entry(id).or_insert_with(|| opener.to_string());
    }

    pub fn record_session_fenced(id: k2_core::session::SessionId, fenced: bool) {
        let mut g = TEST_SESSION_FENCED.lock().unwrap_or_else(|p| p.into_inner());
        g.get_or_insert_with(HashMap::new).insert(id, fenced);
    }

    pub fn session_started_fenced(id: &k2_core::session::SessionId) -> bool {
        let g = TEST_SESSION_FENCED.lock().unwrap_or_else(|p| p.into_inner());
        g.as_ref().and_then(|m| m.get(id).copied()).unwrap_or(false)
    }

    #[derive(Debug, Clone)]
    pub struct DesktopEvent {
        pub kind: String,
        pub payload: Value,
    }

    pub struct RecordingHost {
        pub events: broadcast::Sender<DesktopEvent>,
        pub pushes: Mutex<Vec<k2_core::push::PushEvent>>,
        pub principals: Mutex<HashMap<String, SessionPrincipal>>,
    }

    impl RecordingHost {
        pub fn new() -> Arc<Self> {
            let (tx, _) = broadcast::channel(256);
            Arc::new(Self {
                events: tx,
                pushes: Mutex::new(Vec::new()),
                principals: Mutex::new(HashMap::new()),
            })
        }

        pub fn subscribe(&self) -> broadcast::Receiver<DesktopEvent> {
            self.events.subscribe()
        }

        pub fn push_mark(&self) -> usize {
            self.pushes.lock().unwrap_or_else(|p| p.into_inner()).len()
        }

        pub fn pushes_since(&self, mark: usize) -> Vec<k2_core::push::PushEvent> {
            self.pushes.lock().unwrap_or_else(|p| p.into_inner())[mark..].to_vec()
        }

        pub fn register_principal(&self, session_id: String, principal: SessionPrincipal) {
            self.principals.lock().unwrap_or_else(|p| p.into_inner()).insert(session_id, principal);
        }
    }

    impl DesktopHost for RecordingHost {
        fn workspace_id_by_token(&self, token: &str) -> Option<String> {
            let token = token.trim();
            if token.is_empty() {
                return None;
            }
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.query_row(
                "SELECT id FROM projects WHERE id = ?1 OR name = ?1 OR path = ?1 LIMIT 1",
                [token],
                |row| row.get::<_, String>(0),
            )
            .ok()
        }

        fn emit_desktop(&self, kind: &str, payload: Value) {
            let _ = self.events.send(DesktopEvent { kind: kind.to_string(), payload });
        }

        fn notify_desktop(&self, kind_id: &str, text: &str, owners: Vec<String>) {
            self.pushes.lock().unwrap_or_else(|p| p.into_inner()).push(
                k2_core::push::PushEvent::DesktopNotice {
                    kind_id: kind_id.to_string(),
                    line: text.to_string(),
                    owners,
                },
            );
        }

        fn session_principal(&self, session_id: &str) -> Option<SessionPrincipal> {
            self.principals.lock().unwrap_or_else(|p| p.into_inner()).get(session_id).cloned()
        }

        fn shell_tab_acts_as(&self, session_id: &str) -> ShellTabActsAs {
            let opener = k2_core::session::SessionId::parse(session_id.trim()).and_then(|id| {
                let g = TEST_SHELL_OPENERS.lock().unwrap_or_else(|p| p.into_inner());
                g.as_ref().and_then(|m| m.get(&id).cloned())
            });
            match opener.as_deref() {
                None => ShellTabActsAs::Unknown,
                Some("owner") => ShellTabActsAs::OwnerToken,
                Some(o) => match o.strip_prefix("login:").filter(|u| !u.is_empty()) {
                    Some(u) => match k2_core::connect_users::login_rights(u).ok().flatten().map(|r| r.role) {
                        Some(role) => ShellTabActsAs::Login { username: u.to_string(), role },
                        None => ShellTabActsAs::LoginGone,
                    },
                    None => ShellTabActsAs::Unknown,
                },
            }
        }
    }
}
