//! Thin daemon facade over [`k2_docs::docs`].
//!
//! Ensures the daemon's [`crate::docs_host`] bridge is installed before
//! entering runtime/route entry points, and adapts daemon-only caller and
//! socket-access types (`sidecar_routes::Caller`, `HookPrincipal`,
//! `socket_access::LoginCheck`).

pub use k2_docs::docs::{
    annotations, blend_read_only, blob_packs, cad, cad_origin, cad_read_only, carry, claims, conflicts,
    core_hooks, export, export_worker, home_move, host, host_events, indexer, live_deck,
    live_watch, live_wire, live_ready, opened, pool_json, preview, release, runtime, say, shares,
    sweep_orphans_now, target, theirs, tier0, versions, watch, Runtime, Unavailable,
    BLOB_MAX_BYTES, ENV_BLOB_MAX_MIB, ENV_MEMORY_MIB, KIT_DISK_SYNC,
};

pub mod agent_live {
    pub use k2_docs::docs::agent_live::{NEW, OPEN_FOR, OTHER_PERSON, OWN_PERSON, RENDER, ROUTES};

    use crate::cli_response::CliResponse;
    use crate::docs::caller::DocCaller;
    use crate::docs::target::Target;

    pub fn open_tab_for(caller: &DocCaller, t: &Target, person: &str) -> CliResponse {
        crate::docs_host::ensure_installed();
        k2_docs::docs::agent_live::open_tab_for(caller, t, person)
    }
}

pub fn start() {
    crate::docs_host::ensure_installed();
    k2_docs::docs::start();
}

pub mod caller {
    pub use k2_docs::docs::caller::{
        app_pass_refused, classify, login, on_behalf_pid, owner, refusal, DocCaller, SessionCaller,
        VIA_CLI, VIA_TERMINAL,
    };

    use crate::cli_response::CliResponse;
    use crate::session_token::HookPrincipal;

    /// An agent passport's session (cell socket, or Loopback TCP checked by
    /// the dispatcher first).
    pub fn from_passport(session_id: &str, principal: &HookPrincipal) -> Result<DocCaller, CliResponse> {
        let caller = crate::sidecar_routes::caller_from_session(session_id, principal);
        k2_docs::docs::caller::classify(crate::docs_host::into_session_caller(caller), session_id)
    }
}

pub mod cores {
    pub use k2_docs::docs::cores::{
        any_live_view_on, any_on, core_for, core_now, core_of, core_of_path, core_off,
        cores_route, cores_route_for, gate, is_on, saves_json, snapshot, swaps_packs,
        CloseSessions, Closed, LastChange, Report, AUDIT_CLOSE_FAILED, AUDIT_SWITCH, CLOSE_REASON,
        CORES_ROUTE,
    };
    #[cfg(test)]
    pub use k2_docs::docs::cores::set_for_test;

    use std::collections::BTreeMap;

    pub fn boot() {
        crate::docs_host::ensure_installed();
        k2_docs::docs::cores::boot();
    }

    pub fn sync_multiplayer_cores(after: &BTreeMap<String, bool>, by: &str) -> Report {
        crate::docs_host::ensure_installed();
        k2_docs::docs::cores::sync_multiplayer_cores(after, by)
    }

    pub fn turn_on(id: &str, by: &str) -> Result<Report, String> {
        crate::docs_host::ensure_installed();
        k2_docs::docs::cores::turn_on(id, by)
    }

    #[cfg(test)]
    pub(crate) mod tests {
        pub(crate) use k2_docs::docs::cores::test_helpers::{all_off, mirror_lock};
    }
}

pub mod live {
    pub use k2_docs::docs::live::{
        close_core, core_is_on, doc_demoted, doc_moved, open_sockets, ping_interval,
        set_core_gate, LiveLoginCheck, LIVE_CHECK_PATH, LIVE_WS_PATH, LOGIN_CHECK_TICK, ROOT,
        VIA_TAB, WS_CLOSE_SESSION_REVOKED,
    };

    use std::collections::HashMap;
    use tokio::net::TcpStream;

    use crate::cli_response::CliResponse;
    use crate::docs::caller::DocCaller;

    pub fn person_for(caller: crate::sidecar_routes::Caller, app_pass: bool) -> Result<DocCaller, CliResponse> {
        k2_docs::docs::live::person_for(crate::docs_host::into_session_caller(caller), app_pass)
    }

    pub async fn serve(
        stream: &mut TcpStream,
        params: HashMap<String, String>,
        caller: DocCaller,
        login: crate::socket_access::LoginCheck,
    ) {
        crate::docs_host::ensure_installed();
        k2_docs::docs::live::serve(stream, params, caller, Box::new(login)).await;
    }
}

pub mod routes {
    pub use k2_docs::docs::routes::{
        hunks_for, max_body, parse_line_col, parse_lines, session_error, splice, ACTIVITY,
        APPROVALS, APPROVE, BATCH, BLAME, CLAIM, CURSOR, DIFF, EDIT, FENCE_PREFIX, FLUSH, LEASE,
        LEAVE, LOG, MAX_BODY, MAX_WRITE_BODY, MV, NAME, OPEN, PREFIX, QUARANTINED_HINT, READ,
        REDO, RESTORE, REVERT, ROUTES, SHARE, SHARES, SHOW, STATUS, TOOL, UNDO, UNSHARE,
        USE_THEIRS, VERSIONS, VIEW, WHO, WRITE,
    };

    use std::collections::HashMap;
    use crate::cli_response::CliResponse;
    use crate::docs::caller::DocCaller;

    pub fn handle(
        method: &str,
        path: &str,
        params: &HashMap<String, String>,
        body: &[u8],
        caller: &DocCaller,
    ) -> CliResponse {
        crate::docs_host::ensure_installed();
        k2_docs::docs::routes::handle(method, path, params, body, caller)
    }

    pub fn share_entry(
        by: &DocCaller,
        from: &str,
        path: &str,
        with_project: &str,
        write: bool,
        history: bool,
    ) -> CliResponse {
        crate::docs_host::ensure_installed();
        k2_docs::docs::routes::share_entry(by, from, path, with_project, write, history)
    }
}

pub mod turn {
    pub use k2_docs::docs::turn::{ended, id, of_row, TURN_IDLE_MS};

    pub fn current(caller: &crate::docs::caller::DocCaller) -> Option<k2_docs::mpc_base::Turn> {
        crate::docs_host::ensure_installed();
        k2_docs::docs::turn::current(caller)
    }
}
