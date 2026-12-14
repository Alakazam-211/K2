//! Daemon implementation of [`k2_desktop::host::DesktopHost`].
//!
//! Wires `k2-desktop` back into the daemon's event bus, push notices,
//! workspace lookup, session passport registry, root helper, systemd user
//! manager probe, TCP_NODELAY helper, and HTTP response framing.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};

use k2_daemon_ctx::CliResponse;
use k2_desktop::caller::Who as DesktopWho;
use k2_desktop::host::{
    DesktopHost, RootHelperKind, RootHelperStatus, SessionPrincipal, ShellTabActsAs,
};
use serde_json::Value;
use tokio::net::TcpStream;

use crate::caller_who::Who;

struct DaemonDesktopHost;

impl DesktopHost for DaemonDesktopHost {
    fn server_display_name(&self) -> String {
        crate::connect_device_routes::server_display_name(None)
    }

    fn workspace_id_by_token(&self, token: &str) -> Option<String> {
        crate::sidecar_routes::workspace_by_token(token).map(|w| w.id)
    }

    fn emit_desktop(&self, kind: &str, payload: Value) {
        crate::session_events::emit_desktop(kind, payload);
    }

    fn notify_desktop(&self, kind_id: &str, text: &str, owners: Vec<String>) {
        crate::push_routes::notify_desktop(kind_id, text, owners);
    }

    fn owner_login_gate(&self, kind: &str, target: &str, confirm_token: Option<&str>) -> Result<(), CliResponse> {
        crate::connect_users_routes::owner_login_gate(kind, target, confirm_token)
    }

    fn pair_again(&self) -> CliResponse {
        crate::connect_device_routes::pair_again()
    }

    fn pair_again_code(&self) -> &'static str {
        crate::connect_device_routes::PAIR_AGAIN
    }

    fn pair_again_hint(&self) -> &'static str {
        crate::connect_device_routes::PAIR_AGAIN_HINT
    }

    fn pair_again_details(&self) -> Value {
        crate::connect_device_routes::pair_again_details()
    }

    fn sidecar_thread_addr(&self, project_id: &str, session_id: &str) -> Option<String> {
        crate::cell_identity::sidecar_thread_addr(project_id, session_id)
    }

    fn agent_name_for_session_id(&self, id: &k2_core::session::SessionId) -> Option<String> {
        crate::v2_session_map::agent_name_for_session_id(id)
    }

    fn session_principal(&self, session_id: &str) -> Option<SessionPrincipal> {
        crate::session_token::principal_for_session(session_id).map(|p| SessionPrincipal {
            workspace_uuid: p.workspace_uuid,
            agent_address: p.agent_address,
        })
    }

    fn shell_tab_acts_as(&self, session_id: &str) -> ShellTabActsAs {
        match crate::session_origin::tab_acts_as(session_id) {
            crate::session_origin::TabActsAs::OwnerToken => ShellTabActsAs::OwnerToken,
            crate::session_origin::TabActsAs::Login { username, role } => ShellTabActsAs::Login { username, role },
            crate::session_origin::TabActsAs::LoginGone => ShellTabActsAs::LoginGone,
            crate::session_origin::TabActsAs::Unknown => ShellTabActsAs::Unknown,
        }
    }

    fn root_helper_desktop_ok(&self) -> bool {
        let st = crate::root_helper::state();
        let ns = st
            .version_json
            .as_ref()
            .and_then(|v| v.pointer("/namespaces/desktop"))
            .and_then(Value::as_bool)
            == Some(true);
        st.usable(k2_root_proto::version::DESKTOP_MIN_PROTOCOL) && ns
    }

    fn root_helper_status(&self) -> RootHelperStatus {
        let st = crate::root_helper::state();
        let kind = match st.kind {
            crate::root_helper::Kind::Root => RootHelperKind::Root,
            crate::root_helper::Kind::Missing => RootHelperKind::Missing,
            crate::root_helper::Kind::NotAllowed => RootHelperKind::NotAllowed,
        };
        RootHelperStatus {
            kind,
            protocol: st.protocol,
            version_json: st.version_json,
        }
    }

    fn root_helper_system_helpers_off(&self) -> bool {
        crate::root_helper::system_helpers_off().is_some()
    }

    fn root_helper_install_desktop_packages(&self) -> Result<String, String> {
        crate::root_helper::call_text(
            &["desktop".to_string(), "packages".to_string(), "install".to_string()],
            None,
        )
    }

    fn root_helper_desktop_x11_dir(&self) -> Result<(), String> {
        crate::root_helper::call_text(
            &["desktop".to_string(), "x11-dir".to_string()],
            None,
        )
        .map(drop)
    }

    #[cfg(unix)]
    fn user_manager_env(&self) -> Vec<(&'static str, String)> {
        crate::publish_dev::user_manager_env()
    }

    #[cfg(target_os = "linux")]
    fn user_services_ok(&self) -> bool {
        crate::publish_dev::user_services().is_ok()
    }

    fn no_nagle(&self, stream: &TcpStream) {
        crate::tunnel_tls_listener::no_nagle(stream);
    }

    fn send_http_response<'a>(
        &'a self,
        stream: &'a mut TcpStream,
        status: &'a str,
        content_type: &'a str,
        body: &'a str,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            crate::routes::http::send_response(stream, status, content_type, body).await;
        })
    }
}

/// Install the daemon's [`DesktopHost`] once per process.
pub fn install() {
    static DONE: OnceLock<()> = OnceLock::new();
    DONE.get_or_init(|| {
        k2_desktop::host::install_host(Arc::new(DaemonDesktopHost));
    });
}

/// Convert a daemon [`Who`] into [`k2_desktop::caller::Who`].
pub fn caller(who: &Who) -> DesktopWho {
    match who {
        Who::Owner => DesktopWho::Owner,
        Who::Login { username, role } => DesktopWho::Login { username: username.clone(), role: *role },
        Who::Agent { project_id, session_id } => DesktopWho::Agent {
            project_id: project_id.clone(),
            session_id: session_id.clone(),
        },
        Who::Shell { project_id, session_id } => DesktopWho::Shell {
            project_id: project_id.clone(),
            session_id: session_id.clone(),
        },
        Who::Wrong => DesktopWho::Wrong,
        Who::Invalid => DesktopWho::Invalid,
    }
}
