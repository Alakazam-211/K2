//! Per-frame login-floor check for client-driven desktop WebSockets
//! (security review L7). Mirrors `k2_daemon::socket_access::IncomingCheck`
//! using `k2_core::connect_users` and `k2_daemon_ctx::http::ct_eq_token`.

use k2_core::connect_users::Role;
use tokio_tungstenite::tungstenite::Message;

/// Matches `k2_daemon::presence::WS_CLOSE_ACCESS_LOST`.
pub const WS_CLOSE_ACCESS_LOST: u16 = 4013;

/// The owner token or a Connect login behind one open socket.
#[derive(Debug, Clone)]
pub struct LoginCheck {
    token: String,
    owner: String,
    seen: Option<u64>,
}

impl LoginCheck {
    pub fn new(token: &str, owner: &str) -> Self {
        Self { token: token.to_string(), owner: owner.to_string(), seen: None }
    }

    pub fn frame_ok(&mut self) -> bool {
        let now = k2_core::connect_users::auth_generation();
        if self.seen == Some(now) {
            return true;
        }
        let ok = self.valid_now();
        if ok {
            self.seen = Some(now);
        }
        ok
    }

    pub fn valid_now(&self) -> bool {
        if self.token.is_empty() {
            return false;
        }
        if k2_daemon_ctx::http::ct_eq_token(&self.token, &self.owner) {
            return true;
        }
        k2_core::connect_users::role_for_session(&self.token).is_some_and(|role| role >= Role::Member)
    }
}

/// Incoming-frame check for a client-driven socket at the Member floor.
#[derive(Debug)]
pub struct IncomingCheck(Option<LoginCheck>);

impl IncomingCheck {
    pub fn new(token: &str, owner: &str) -> Self {
        let login = !token.is_empty()
            && !k2_daemon_ctx::http::ct_eq_token(token, owner)
            && k2_core::connect_users::looks_like_session_token(token);
        Self(login.then(|| LoginCheck::new(token, owner)))
    }

    /// May this frame from the client be acted on? Control frames (ping,
    /// pong, close) always may.
    pub fn frame_ok<E>(&mut self, msg: &Option<Result<Message, E>>) -> bool {
        let acts = matches!(msg, Some(Ok(Message::Text(_))) | Some(Ok(Message::Binary(_))));
        match (&mut self.0, acts) {
            (Some(check), true) => check.frame_ok(),
            _ => true,
        }
    }
}
