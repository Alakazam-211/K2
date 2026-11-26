//! Tunnel-ingress listener (PRD `prd-connect-login-edge-only-v1.md` §2).
//!
//! A SECOND loopback-only cleartext HTTP listener (`127.0.0.1:0`,
//! ephemeral) that runs the unmodified route dispatcher tagged
//! [`Ingress::Tunnel`](crate::routes::dispatcher::Ingress). Every byte that
//! arrives from the public K2 Connect tunnel lands HERE, never on the
//! main listener (which is `Ingress::Loopback`):
//!
//!   * **E2E on** — `tunnel_tls_listener::serve_one` splices the decrypted
//!     stream to this port for `Route::Daemon` (I2).
//!   * **E2E off** — the connector renders frpc's cleartext `localPort` as
//!     this port via the `k2_core::tunnel::ingress` seam (I3).
//!
//! The dispatcher then applies the tunnel gate (G1–G6): no HTML account
//! page, and `POST /cli/auth/login` only with a K2 edge attestation.
//!
//! ## TLS origin
//!
//! Each connection is tagged `Ingress::Tunnel { tls }`: `TlsOrigin::Daemon`
//! when its peer is a live E2E splice the daemon itself marked
//! (`splice_guard::mark_e2e_daemon`), else `TlsOrigin::Upstream` (cleartext
//! frpc, the edge-terminated hosted web client, a local process). Decided
//! from the peer address after the first byte, never from request bytes.
//! A local process gains nothing: an unmarked peer is always `Upstream`.
//!
//! ## Privilege (I5)
//!
//! Tunnel is the MOST restricted ingress. A local process that connects to
//! this port instead of the main one only *lowers* its privileges — it
//! gets everything a remote client gets and nothing more. There is no
//! escalation path through this listener, so its port is not a secret.
//!
//! ## Port record (I1)
//!
//! Mirrors `HTTPS_PORT` in `tunnel_tls_listener.rs`: a re-bindable
//! `Mutex<Option<u16>>`, NOT a `OnceLock`, so a dead accept loop (panic,
//! FD exhaustion) clears the record and [`ensure_port`] re-binds instead of
//! returning a dead port forever (the customer-box silent-outage class).

use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use k2_core::log_debug;
use tokio::net::{TcpListener, TcpStream};

use crate::routes::dispatcher::{Ingress, TlsOrigin};

static PORT: OnceLock<Mutex<Option<u16>>> = OnceLock::new();
static STATE: OnceLock<Mutex<Option<crate::DaemonState>>> = OnceLock::new();
static SPAWN_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

fn port_slot() -> &'static Mutex<Option<u16>> {
    PORT.get_or_init(|| Mutex::new(None))
}

fn state_slot() -> &'static Mutex<Option<crate::DaemonState>> {
    STATE.get_or_init(|| Mutex::new(None))
}

fn spawn_lock() -> &'static tokio::sync::Mutex<()> {
    SPAWN_LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

/// The recorded live port, if the accept loop is (believed) up.
pub fn recorded_port() -> Option<u16> {
    *port_slot().lock().unwrap_or_else(|p| p.into_inner())
}

fn set_recorded_port(port: Option<u16>) {
    *port_slot().lock().unwrap_or_else(|p| p.into_inner()) = port;
}

/// Test-only: forget the recorded listener port so the next
/// [`ensure_port`] binds a fresh listener on the CALLER's runtime. Each
/// `#[tokio::test]` has its own runtime; a port recorded by an earlier test
/// belongs to a listener that dies with that test's runtime, and a liveness
/// probe that races the shutdown can still pass (empty TLS response under
/// load, quiet-gate run 5). Callers hold the env lock (`TempHome`), which
/// serializes every test that uses the process-wide listener.
#[cfg(test)]
pub(crate) fn forget_recorded_port_for_test() {
    set_recorded_port(None);
}

/// Install the daemon state the process-wide listener dispatches with.
/// Called once at boot (before the tunnel can start). Tests that need
/// their own state use [`spawn`] directly and never touch this.
pub fn install_state(state: crate::DaemonState) {
    *state_slot().lock().unwrap_or_else(|p| p.into_inner()) = Some(state);
}

fn installed_state() -> Option<crate::DaemonState> {
    state_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
}

/// Quick liveness probe of a recorded loopback port.
async fn port_live(port: u16) -> bool {
    if port == 0 {
        return false;
    }
    matches!(
        tokio::time::timeout(
            Duration::from_millis(200),
            TcpStream::connect(("127.0.0.1", port))
        )
        .await,
        Ok(Ok(_))
    )
}

/// Bind a fresh `127.0.0.1:0` listener and run the accept loop for
/// `state`, dispatching every connection as [`Ingress::Tunnel`]. Returns
/// the bound port. Does NOT touch the process-wide record — that is
/// [`ensure_port`]'s job (production) so tests can spawn per-harness
/// listeners with their own state. (Reached from the lib's test harness;
/// the binary itself only goes through `ensure_port`.)
#[allow(dead_code)]
pub async fn spawn(state: crate::DaemonState) -> Result<u16, String> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| format!("bind tunnel-ingress listener: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("read tunnel-ingress listener addr: {e}"))?
        .port();
    tokio::spawn(accept_loop(std::sync::Arc::new(listener), state));
    Ok(port)
}

/// The TLS origin of a connection this listener accepted (see the
/// [`Ingress`] doc): `Daemon` only when the peer is the local end of a live
/// E2E `Route::Daemon` splice ([`crate::splice_guard::mark_e2e_daemon`]),
/// else `Upstream`. Decided from the socket's peer address alone, never from
/// the request bytes.
pub(crate) fn tls_origin_for_peer(peer: Option<std::net::SocketAddr>) -> TlsOrigin {
    match peer {
        Some(p) if crate::splice_guard::is_e2e_daemon_splice(p) => TlsOrigin::Daemon,
        _ => TlsOrigin::Upstream,
    }
}

/// Wait for the first byte (the E2E splicer marks its socket before it
/// forwards one, so the lookup cannot race the mark), then classify with
/// [`tls_origin_for_peer`]. `None` when the peer closed or stayed idle for
/// `idle` before sending anything (a liveness probe: nothing to serve).
pub(crate) async fn tls_origin_of(stream: &TcpStream, idle: Duration) -> Option<TlsOrigin> {
    let mut first = [0u8; 1];
    match tokio::time::timeout(idle, stream.peek(&mut first)).await {
        Ok(Ok(n)) if n > 0 => {}
        _ => return None,
    }
    Some(tls_origin_for_peer(stream.peer_addr().ok()))
}

/// Test-only: `(listener port, origin)` for every connection the accept loop
/// dispatched, so tests can see the tag the dispatcher was handed.
#[cfg(test)]
static OBSERVED: Mutex<Vec<(u16, TlsOrigin)>> = Mutex::new(Vec::new());

#[cfg(test)]
fn note_observed(stream: &TcpStream, tls: TlsOrigin) {
    if let Ok(local) = stream.local_addr() {
        OBSERVED.lock().unwrap_or_else(|p| p.into_inner()).push((local.port(), tls));
    }
}

/// Test-only: drain the origins observed on listener `port`.
#[cfg(test)]
pub(crate) fn take_observed_for_test(port: u16) -> Vec<TlsOrigin> {
    let mut g = OBSERVED.lock().unwrap_or_else(|p| p.into_inner());
    let (mine, rest): (Vec<_>, Vec<_>) = g.drain(..).partition(|(p, _)| *p == port);
    *g = rest;
    mine.into_iter().map(|(_, t)| t).collect()
}

async fn accept_loop(listener: std::sync::Arc<TcpListener>, state: crate::DaemonState) {
    let mut backoff = k2_core::accept_backoff::AcceptBackoff::new("[daemon/tunnel-ingress]");
    loop {
        let accepted = tokio::select! {
            r = listener.accept() => r,
            // Runtime stage H: the successor owns the socket now.
            _ = crate::handoff::quiesced() => {
                log_debug!("[daemon/tunnel-ingress] accept loop stopped for the hand-off");
                return;
            }
        };
        match accepted {
            Ok((stream, _peer)) => {
                backoff.on_accept();
                // The far end of the E2E listener's splice: answers must
                // not wait on Nagle (see `tunnel_tls_listener::no_nagle`).
                crate::tunnel_tls_listener::no_nagle(&stream);
                let st = state.clone();
                tokio::spawn(async move {
                    // Closed or idle before a first byte: nothing to serve
                    // (the dispatcher's own idle wait would end it the same way).
                    let Some(tls) =
                        tls_origin_of(&stream, crate::routes::dispatcher::KEEP_ALIVE_IDLE_TIMEOUT).await
                    else {
                        return;
                    };
                    #[cfg(test)]
                    note_observed(&stream, tls);
                    crate::routes::dispatcher::dispatch(stream, st, Ingress::Tunnel { tls }).await;
                });
            }
            Err(e) => {
                if let Some(pause) = backoff.on_error(&e) {
                    tokio::time::sleep(pause).await;
                    continue;
                }
                let kind = e.kind();
                if matches!(
                    kind,
                    std::io::ErrorKind::ConnectionRefused
                        | std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::Interrupted
                        | std::io::ErrorKind::WouldBlock
                ) {
                    log_debug!("[daemon/tunnel-ingress] transient accept error: {e}");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
                log_debug!("[daemon/tunnel-ingress] accept loop ending: {e}");
                return;
            }
        }
    }
}

/// Ensure the process-wide tunnel-ingress listener is up and return its
/// port — re-binding when the recorded port no longer accepts. Loud `Err`
/// when no state was installed (a bug: the daemon installs it at boot) or
/// the bind fails; callers must NOT fall back to the main listener.
pub async fn ensure_port() -> Result<u16, String> {
    // A daemon that handed off never binds again (the successor owns the
    // sticky port; a bind here would land on a stray one).
    k2_core::handoff_state::guard()?;
    if let Some(p) = recorded_port() {
        if port_live(p).await {
            return Ok(p);
        }
        log_debug!(
            "[daemon/tunnel-ingress] recorded port {p} is not accepting — re-binding \
             (listener death / silent external outage class)"
        );
    }
    let _g = spawn_lock().lock().await;
    if let Some(p) = recorded_port() {
        if port_live(p).await {
            return Ok(p);
        }
        set_recorded_port(None);
    }
    let state = installed_state().ok_or_else(|| {
        "tunnel-ingress listener has no daemon state installed (install_state not \
         called at boot) — refusing to route tunnel traffic to the privileged main \
         listener"
            .to_string()
    })?;
    let port = spawn_recorded(state).await?;
    log_debug!("[daemon/tunnel-ingress] tunnel-ingress listener up on 127.0.0.1:{port}");
    Ok(port)
}

/// [`spawn`] + record the port, clearing the record when the accept loop
/// ends (so [`ensure_port`] re-binds on the next call).
async fn spawn_recorded(state: crate::DaemonState) -> Result<u16, String> {
    // Runtime stage H: the handed-over socket, else the sticky port (frpc's
    // cleartext `localPort` with E2E off must survive a daemon restart).
    let std_listener = match crate::handoff::take_inherited(crate::handoff::Role::TunnelIngress) {
        Some(l) => l,
        None => {
            k2_core::tunnel::tls::claim_sticky_loopback(
                &k2_core::tunnel::tls::ingress_sticky_port_path(),
            )
            .map_err(|e| format!("bind tunnel-ingress listener: {e}"))?
            .0
        }
    };
    std_listener
        .set_nonblocking(true)
        .map_err(|e| format!("tunnel-ingress set_nonblocking: {e}"))?;
    let listener = std::sync::Arc::new(
        TcpListener::from_std(std_listener)
            .map_err(|e| format!("adopt tunnel-ingress listener: {e}"))?,
    );
    crate::handoff::register(crate::handoff::Role::TunnelIngress, &listener);
    let port = listener
        .local_addr()
        .map_err(|e| format!("read tunnel-ingress listener addr: {e}"))?
        .port();
    set_recorded_port(Some(port));
    tokio::spawn(async move {
        struct ClearOnDrop(u16);
        impl Drop for ClearOnDrop {
            fn drop(&mut self) {
                if recorded_port() == Some(self.0) {
                    set_recorded_port(None);
                }
            }
        }
        let _guard = ClearOnDrop(port);
        accept_loop(listener, state).await;
    });
    Ok(port)
}

/// Blocking form of [`ensure_port`] for the k2-core connector seam (called
/// from a `spawn_blocking` worker at tunnel start, E2E off — I3).
fn ensure_port_blocking(handle: tokio::runtime::Handle) -> Result<u16, String> {
    handle.block_on(ensure_port())
}

/// Install the k2-core seam so the connector can resolve frpc's cleartext
/// `localPort` to this listener. Call once at boot inside the runtime.
pub fn register_ensure_hook() {
    let handle = tokio::runtime::Handle::current();
    k2_core::tunnel::ingress::register_ensure_tunnel_ingress(Box::new(move || {
        ensure_port_blocking(handle.clone())
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    /// The listener-side classification: only a peer the daemon's own E2E
    /// splice marked reads `Daemon`; an unmarked peer reads `Upstream`
    /// whatever it sends; a connect-and-close (liveness probe) is `None`.
    #[tokio::test]
    async fn only_a_marked_e2e_splice_reads_daemon() {
        let l = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
        let port = l.local_addr().unwrap().port();
        let idle = Duration::from_secs(5);

        // The E2E splice: marked before its first byte.
        let mut e2e = TcpStream::connect(("127.0.0.1", port)).await.expect("connect e2e");
        let mark = crate::splice_guard::mark_e2e_daemon(&e2e);
        e2e.write_all(b"GET /ping HTTP/1.1\r\nHost: x\r\n\r\n").await.expect("write");
        let (srv, _) = l.accept().await.expect("accept e2e");
        assert_eq!(tls_origin_of(&srv, idle).await, Some(TlsOrigin::Daemon));

        // Cleartext frpc / the edge-ended web client / a local process,
        // with headers that claim TLS and the E2E name.
        let mut clear = TcpStream::connect(("127.0.0.1", port)).await.expect("connect clear");
        clear
            .write_all(
                b"GET /ping HTTP/1.1\r\nHost: rosson.k2.dev\r\nX-Forwarded-Proto: https\r\n\
                  Forwarded: proto=https;host=rosson.k2.dev\r\nX-Forwarded-Ssl: on\r\n\r\n",
            )
            .await
            .expect("write");
        let (srv2, _) = l.accept().await.expect("accept clear");
        assert_eq!(tls_origin_of(&srv2, idle).await, Some(TlsOrigin::Upstream));

        // The mark ends with the splice: the same peer is no longer Daemon.
        drop(mark);
        assert_eq!(tls_origin_for_peer(srv.peer_addr().ok()), TlsOrigin::Upstream);
        assert_eq!(tls_origin_for_peer(None), TlsOrigin::Upstream, "unknown peer fails closed");

        // A liveness probe (connect, close, no byte) is not classified.
        drop(TcpStream::connect(("127.0.0.1", port)).await.expect("connect probe"));
        let (srv3, _) = l.accept().await.expect("accept probe");
        assert_eq!(tls_origin_of(&srv3, idle).await, None);
    }

    /// The helper's table, App included (Steward: App reads false), and
    /// every old `== Ingress::Tunnel` meaning kept for both origins.
    #[test]
    fn tls_ended_here_or_local_hop_table() {
        assert!(Ingress::Loopback.tls_ended_here_or_local_hop());
        assert!(Ingress::Lan.tls_ended_here_or_local_hop(), "local hop (may be a user's own proxy)");
        assert!(Ingress::Tunnel { tls: TlsOrigin::Daemon }.tls_ended_here_or_local_hop());
        assert!(!Ingress::Tunnel { tls: TlsOrigin::Upstream }.tls_ended_here_or_local_hop());
        assert!(!Ingress::App.tls_ended_here_or_local_hop(), "an App link is never vouched for");
        assert_eq!(Ingress::TUNNEL_DAEMON_TLS, Ingress::Tunnel { tls: TlsOrigin::Daemon });
        assert_eq!(Ingress::TUNNEL_UPSTREAM, Ingress::Tunnel { tls: TlsOrigin::Upstream });
        for t in [Ingress::TUNNEL_DAEMON_TLS, Ingress::TUNNEL_UPSTREAM] {
            assert!(t.is_tunnel());
            assert_eq!(t.as_str(), "tunnel", "audit token unchanged");
            assert_eq!(t.reclassify_proxied("GET / HTTP/1.1\r\nX-Forwarded-For: 1.2.3.4\r\n\r\n"), t);
        }
        for o in [Ingress::Loopback, Ingress::Lan, Ingress::App] {
            assert!(!o.is_tunnel());
            assert_eq!(o.tls_origin(), None);
        }
        assert_eq!(Ingress::TUNNEL_DAEMON_TLS.tls_origin(), Some(TlsOrigin::Daemon));
        // LM4: a proxied loopback request becomes Lan, never a tunnel origin.
        assert_eq!(
            Ingress::Loopback
                .reclassify_proxied("GET / HTTP/1.1\r\nX-Forwarded-Proto: https\r\nX-Forwarded-For: 1.2.3.4\r\n\r\n"),
            Ingress::Lan
        );
    }
}
