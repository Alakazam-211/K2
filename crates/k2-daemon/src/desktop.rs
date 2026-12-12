//! Thin daemon adapter over `k2_desktop::desktop`.
//!
//! Ensures the daemon's [`crate::desktop_host`] is installed before boot,
//! route dispatch, or WebSocket streaming runs, and converts
//! [`crate::caller_who::Who`] into [`k2_desktop::caller::Who`].

pub use k2_desktop::desktop::{
    deskd, deskd_link, env_routes, launch_agent, permission, virtual_desktop, virtual_routes, FEATURE,
};

pub mod managed {
    pub use k2_desktop::desktop::managed::*;

    pub fn boot() {
        crate::desktop_host::install();
        k2_desktop::desktop::managed::boot();
    }
}

pub mod routes {
    pub use k2_desktop::desktop::routes::{
        current_desktop, emit_state, emit_state_for, is_post_route, is_route, linux_here, notify,
        notify_new_viewer, platform_for_test, too_large, PlatformGuard, Req, MAX_BODY, PEOPLE_ONLY,
        POST_ROUTES, ROUTES,
    };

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
