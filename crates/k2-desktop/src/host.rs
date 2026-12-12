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

    /// Root helper availability (`root_helper::state()`).
    fn root_helper_desktop_ok(&self) -> bool {
        false
    }

    /// Root helper `desktop packages install` call.
    fn root_helper_install_desktop_packages(&self) -> Result<String, String> {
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

    use super::{DesktopHost, SessionPrincipal};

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
    }
}
