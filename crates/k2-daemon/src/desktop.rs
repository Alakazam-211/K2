//! Thin daemon adapter over `k2_desktop::desktop`.
//!
//! Ensures the daemon's [`crate::desktop_host`] is installed before boot,
//! route dispatch, or WebSocket streaming runs, and converts
//! [`crate::caller_who::Who`] into [`k2_desktop::caller::Who`].

pub use k2_desktop::desktop::{deskd, deskd_link, launch_agent, permission, FEATURE};

pub mod managed {
    pub use k2_desktop::desktop::managed::*;

    pub fn boot() {
        crate::desktop_host::install();
        k2_desktop::desktop::managed::boot();
    }
}

pub mod virtual_desktop {
    pub use k2_desktop::desktop::virtual_desktop::*;

    pub fn boot() {
        crate::desktop_host::install();
        k2_desktop::desktop::virtual_desktop::boot();
    }

    pub fn manager() -> std::sync::Arc<k2_desktop::desktop::virtual_desktop::Manager> {
        crate::desktop_host::install();
        k2_desktop::desktop::virtual_desktop::manager()
    }
}

pub mod env_routes {
    pub use k2_desktop::desktop::env_routes::*;

    pub fn handle(
        who: &k2_desktop::caller::Who,
        req: &super::routes::Req<'_>,
    ) -> crate::cli_response::CliResponse {
        crate::desktop_host::install();
        k2_desktop::desktop::env_routes::handle(who, req)
    }
}

pub mod virtual_routes {
    pub use k2_desktop::desktop::virtual_routes::*;

    pub fn list(
        p: &k2_core::desktop::policy::Principal,
        req: &super::routes::Req<'_>,
    ) -> crate::cli_response::CliResponse {
        crate::desktop_host::install();
        k2_desktop::desktop::virtual_routes::list(p, req)
    }

    pub fn fill_status(v: &mut serde_json::Value, id: &str, screen: &str) {
        crate::desktop_host::install();
        k2_desktop::desktop::virtual_routes::fill_status(v, id, screen);
    }

    pub fn start(
        p: &k2_core::desktop::policy::Principal,
        body: &serde_json::Value,
        req: &super::routes::Req<'_>,
        id: &str,
    ) -> crate::cli_response::CliResponse {
        crate::desktop_host::install();
        k2_desktop::desktop::virtual_routes::start(p, body, req, id)
    }

    pub fn stop(
        p: &k2_core::desktop::policy::Principal,
        req: &super::routes::Req<'_>,
        id: &str,
    ) -> crate::cli_response::CliResponse {
        crate::desktop_host::install();
        k2_desktop::desktop::virtual_routes::stop(p, req, id)
    }

    pub fn setup(
        p: &k2_core::desktop::policy::Principal,
        req: &super::routes::Req<'_>,
    ) -> crate::cli_response::CliResponse {
        crate::desktop_host::install();
        k2_desktop::desktop::virtual_routes::setup(p, req)
    }
}

pub mod routes {
    pub use k2_desktop::desktop::routes::{
        current_desktop, is_post_route, is_route, linux_here, platform_for_test, too_large,
        PlatformGuard, Req, MAX_BODY, PEOPLE_ONLY, POST_ROUTES, ROUTES,
    };

    pub fn emit_state_for(desktop: &str) {
        crate::desktop_host::install();
        k2_desktop::desktop::routes::emit_state_for(desktop);
    }

    pub fn emit_state() {
        crate::desktop_host::install();
        k2_desktop::desktop::routes::emit_state();
    }

    pub fn notify(kind_id: &str, text: String) {
        crate::desktop_host::install();
        k2_desktop::desktop::routes::notify(kind_id, text);
    }

    pub fn notify_new_viewer(user: &str, ingress: &str) {
        crate::desktop_host::install();
        k2_desktop::desktop::routes::notify_new_viewer(user, ingress);
    }

    pub fn handle(who: &crate::caller_who::Who, req: &Req<'_>) -> crate::cli_response::CliResponse {
        crate::desktop_host::install();
        let who = crate::desktop_host::caller(who);
        k2_desktop::desktop::routes::handle(&who, req)
    }
}

pub mod stream {
    pub use k2_desktop::desktop::stream::{
        tell_state, StreamDeskd, StreamEvent, StreamReq, ROUTE,
    };

    pub async fn serve(stream: &mut tokio::net::TcpStream, req: StreamReq) {
        crate::desktop_host::install();
        k2_desktop::desktop::stream::serve(stream, req).await;
    }
}
