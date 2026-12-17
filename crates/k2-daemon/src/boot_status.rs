//! Daemon boot-phase state — the single source of truth behind the
//! `/boot-status` handshake and the dispatcher's readiness gate.
//!
//! ## Why this exists (0.39.5)
//!
//! Pre-0.39.5 the daemon ran every first-boot migration (the
//! 64-workspace unification + skills-consolidation + auto-pin sweep)
//! BEFORE it bound its port. During a 0.38.x → 0.39.x auto-update the
//! NEW daemon was therefore unreachable for the entire migration
//! window — while the OUTGOING old daemon was still bound to the stable
//! port and still answered `/ping` with 200. The renderer's
//! `ConnectionGate` took that false-positive "healthy" ping, mounted
//! the app, and its store fetches landed in the gap where the old
//! daemon had been killed and the new one was still migrating → blank
//! window ("appears to have crashed").
//!
//! The fix: bind the listener FIRST, advertise progress here, and have
//! the dispatcher 503 every real route until [`set_ready`] runs. The
//! renderer reads `phase` + `version` from `/boot-status` and only
//! mounts against a daemon whose version is paired with the app AND
//! whose phase is `ready` — so it can never bind to the outgoing old
//! daemon, and it can SHOW the user the migration is in progress.
//!
//! See `[[project_daemon_handshake_contract]]` and
//! `release-notes-0.39.5.md`.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{OnceLock, RwLock};

/// daemon↔client API compatibility version. Bump this ONLY when a
/// change breaks the routes/contract clients depend on — NOT on every
/// release. K2 Connect range-checks `protocol` to decide whether it can
/// talk to a remote daemon of a different marketing version; the local
/// auto-update path keys off the exact `version` string instead. The
/// two are intentionally decoupled. Starts at 1.
pub const PROTOCOL: u32 = 1;

/// PRD boot-status-ghost §2.2: the OLDEST client↔daemon contract this
/// daemon still serves. `[PROTOCOL_MIN, PROTOCOL]` is the "clients that can
/// talk to me" range, readable before sign-in. Integers, not versions, so
/// they never fingerprint a build.
pub const PROTOCOL_MIN: u32 = 1;

// ── Views (PRD boot-status-ghost §2) ───────────────────────────────────

/// Which body `/boot-status` answers a caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    /// No valid credential, non-loopback, `bootStatusPublic = ghost`:
    /// phase + protocol range + instanceId, and (0.47.1) `signInFeatures`
    /// ([`SIGN_IN_FEATURES`]); never `features`.
    Public,
    /// No valid credential, non-loopback, `bootStatusPublic = compat` (the
    /// 0.46.3 default): the public view plus the five fields old phones and
    /// desktops read without a token.
    Compat,
    /// Loopback, the owner token or an Owner / Admin login: today's body.
    Full,
    /// Any other valid credential (an agent passport, an API or status key,
    /// a Member login): the full body without the restart details that name
    /// other sessions (`passportsReminted`, `passportsUnusable`, 0.46.17).
    /// Its wire name is still `full`.
    FullNoRestartDetail,
}

impl View {
    pub fn as_wire(self) -> &'static str {
        match self {
            View::Public => "public",
            View::Compat => "compat",
            View::Full | View::FullNoRestartDetail => "full",
        }
    }
}

/// True when the token is 64 lowercase hex chars (a Connect-login session's
/// shape). The format gate keeps a junk token from costing the session
/// store's file reads.
fn is_session_shaped(tok: &str) -> bool {
    tok.len() == 64 && tok.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Does `tok` earn the full body? Cheapest check first, stop at the first
/// hit (PRD §2.1): owner token → agent passport (`<sid>.<secret>`, in
/// memory) → `k2sk_` owner/status key (one indexed SQLite query) → a live,
/// unflagged Connect-login session (64 hex). A must-change-password session,
/// an App/guest pass (`k2skn_`), an edge signature, a revoked/disabled key
/// and anything else are NOT credentials here. Never argon2.
pub(crate) fn credential_earns_full(tok: &str, owner_token: &str) -> bool {
    let tok = tok.trim();
    if tok.is_empty() {
        return false;
    }
    if crate::routes::http::ct_eq_token(tok, owner_token) {
        return true;
    }
    if tok.starts_with(k2_core::api_keys::API_KEY_PREFIX) {
        return k2_core::api_keys::resolve_status_key(tok).is_some();
    }
    if tok.contains('.') {
        return crate::session_token::validate_hook(tok).is_some();
    }
    if is_session_shaped(tok) {
        return match k2_core::connect_users::validate_session(tok) {
            Some(user) => !k2_core::connect_users::must_change_password(&user),
            None => false,
        };
    }
    false
}

/// Pick the view for one `/boot-status` (or `/ping`) request. `token` is
/// the already-folded effective credential (Bearer > `?token=` > cookie,
/// `routes::http::effective_auth_query`). Loopback (after
/// `reclassify_proxied`) is always full; elsewhere a valid credential is
/// full, and no / a bad credential gets the configured public view. Never
/// 401/403.
pub(crate) fn view_for(
    ingress: crate::routes::dispatcher::Ingress,
    token: Option<&str>,
    owner_token: &str,
    public: k2_core::app_settings::BootStatusPublic,
) -> View {
    if ingress == crate::routes::dispatcher::Ingress::Loopback {
        return View::Full;
    }
    if let Some(t) = token.filter(|t| credential_earns_full(t, owner_token)) {
        let query = format!("token={}", t.trim());
        return if crate::routes::http::token_is_owner_or_admin(&query, owner_token) {
            View::Full
        } else {
            View::FullNoRestartDetail
        };
    }
    match public {
        k2_core::app_settings::BootStatusPublic::Compat => View::Compat,
        k2_core::app_settings::BootStatusPublic::Ghost => View::Public,
    }
}

/// Response header lines on every view: nothing between a client and the
/// box may ever cache a full body and serve it to a public caller.
pub(crate) const VIEW_HEADERS: &str = "Cache-Control: no-store\r\nVary: Authorization, Cookie\r\n";

/// The ghost body, exact key order (§2.2). A struct (not `json!`) so the
/// order is fixed whatever serde_json's map features are.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct PublicBody<'a> {
    view: &'static str,
    phase: &'static str,
    protocol: u32,
    protocol_min: u32,
    instance_id: &'a str,
    /// 0.47.1: the sign-in keys a signed-out phone needs before its first
    /// login ([`SIGN_IN_FEATURES`]). Never `features`: a shipped phone keeps
    /// its previous feature list only when this view has no `features`, and
    /// would read two keys there as the server's whole list.
    sign_in_features: [&'static str; 2],
    /// 0.46.20: where another brand's app signs in, only while the Owner's
    /// "Let other brands' apps sign in" is on (`cross_brand_clients`);
    /// absent otherwise, so the body is byte for byte as before.
    #[serde(skip_serializing_if = "Option::is_none")]
    sign_in: Option<crate::cross_brand_clients::SignInAdvert>,
}

#[derive(serde::Serialize)]
struct AirgapEnabled {
    enabled: bool,
}

/// The compat body: the public view plus `version`, `features`,
/// `serverId`, `publicHost`, `airgap.enabled` (PRD Q9, B2).
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct CompatBody<'a> {
    view: &'static str,
    phase: &'static str,
    protocol: u32,
    protocol_min: u32,
    instance_id: &'a str,
    version: &'static str,
    features: Vec<&'static str>,
    server_id: Option<String>,
    public_host: Option<String>,
    airgap: AirgapEnabled,
    /// 0.47.1: as in [`PublicBody`]; `features` above is unchanged.
    sign_in_features: [&'static str; 2],
    /// 0.46.20: as in [`PublicBody`].
    #[serde(skip_serializing_if = "Option::is_none")]
    sign_in: Option<crate::cross_brand_clients::SignInAdvert>,
}

/// The `/boot-status` body for `view`. `settings` is the one settings read
/// for this request.
pub(crate) fn body_for(view: View, settings: &k2_core::app_settings::AppSettings) -> String {
    match view {
        View::Public => serde_json::to_string(&PublicBody {
            view: View::Public.as_wire(),
            phase: phase_str(),
            protocol: PROTOCOL,
            protocol_min: PROTOCOL_MIN,
            instance_id: instance_id(),
            sign_in_features: SIGN_IN_FEATURES,
            sign_in: crate::cross_brand_clients::advert(settings),
        })
        .expect("serialize public boot-status"),
        View::Compat => serde_json::to_string(&CompatBody {
            view: View::Compat.as_wire(),
            phase: phase_str(),
            protocol: PROTOCOL,
            protocol_min: PROTOCOL_MIN,
            instance_id: instance_id(),
            version: env!("CARGO_PKG_VERSION"),
            features: features(),
            server_id: server_id(),
            public_host: public_host(),
            airgap: AirgapEnabled { enabled: k2_core::airgap::enabled() },
            sign_in_features: SIGN_IN_FEATURES,
            sign_in: crate::cross_brand_clients::advert(settings),
        })
        .expect("serialize compat boot-status"),
        // k2-ptyd P27: `ptyd: on | off (<reason>)` rides the full view only,
        // and only with the dev switch on (default body byte-identical).
        // 0.46.4 (update continuity R7/R8): `appEngine` (installed vs
        // running vs this K2, linger) only when an App engine is installed.
        View::Full => full_view_value(settings).to_string(),
        View::FullNoRestartDetail => crate::apps::engine_heal::decorate_boot_status(crate::ptyd_status::without_restart_detail(
            crate::ptyd_status::decorate_boot_status(full_body(settings)),
        ))
        .to_string(),
    }
}

/// The `/ping` body: the version banner, except a caller that would get the
/// ghost `/boot-status` view gets `k2-daemon` with no version (§2.4).
pub(crate) fn ping_body(view: View) -> &'static str {
    match view {
        View::Public => PING_GHOST,
        View::Compat | View::Full | View::FullNoRestartDetail => crate::BANNER,
    }
}

/// The ghost `/ping` banner (no version).
pub const PING_GHOST: &str = "k2-daemon";

/// The [`View::Full`] body as JSON, exactly what `body_for(View::Full, …)`
/// sends. The SOC 2 report card reads it in-process
/// (`compliance_reads::LiveReads`), never over HTTP (R-10).
pub(crate) fn full_view_value(settings: &k2_core::app_settings::AppSettings) -> serde_json::Value {
    crate::apps::engine_heal::decorate_boot_status(crate::ptyd_status::decorate_boot_status(full_body(settings)))
}

/// Today's full body plus `view: "full"` and `protocolMin` (nothing
/// removed). Loopback and authed callers only.
fn full_body(settings: &k2_core::app_settings::AppSettings) -> serde_json::Value {
    let mut body = full_body_base(settings);
    // A3: where the vault's loopback proxy listens. The key is always here
    // (null until it listens), so the body's shape doesn't race its start.
    body["vaultProxy"] = match crate::vault::proxy::listening() {
        Some(l) => serde_json::json!({ "port": l.port, "moved": l.moved }),
        None => serde_json::Value::Null,
    };
    // A K2-run Postgres still running after its package was upgraded:
    // `{checkedAt, stale: […]}` from the health loop's last check; null
    // until the first one (and off Linux).
    body["pgStale"] = crate::pg_stale::boot_status_value();
    // R1 slice 10: how the k5 CLI is used (fallthrough nouns, would-refuse
    // and owner-from-disk totals), from memory. Full view only: never the
    // public or compat body apps and guests see.
    body["cliUsage"] = crate::cli_usage::boot_status_value();
    // 0.46.19 (connect-db-guard-v1): the K2 Connect account server this
    // daemon uses and where it came from (override | served | default),
    // so ops can see the fleet before the account database moves. Full
    // view only: an owner's override is not for strangers.
    body["connectDb"] = k2_core::connect_db::status_json();
    // K5 bridge (row I6): migrations a newer build ran on this database,
    // which this build does not know. Only when there are some, so the body
    // is unchanged otherwise.
    let unknown = k2_core::db::unknown_migrations();
    if !unknown.is_empty() {
        body["unknownMigrations"] = serde_json::json!(unknown);
    }
    // Threads refuse calls, or took no write since the disk failed: only
    // then. `phase` stays `ready`: everything else answers.
    if let Some(t) = crate::thread_store_watch::trouble_json() {
        body["threadStore"] = t;
    }
    // 0.46.20: the sign-in address for other brands' apps, only while the
    // Owner's switch is on (as on the public views).
    if let Some(a) = crate::cross_brand_clients::advert(settings) {
        body["signIn"] = serde_json::to_value(a).expect("serialize signIn");
    }
    // Voice rooms 0.46.8 (S9b): the voice lane and media path, only while
    // the voice tunnel preview is on (the body is unchanged otherwise).
    if k2_core::tunnel::voice_lane::preview_enabled() {
        let lane = k2_core::tunnel::voice_lane::status();
        body["voiceLane"] = serde_json::json!({
            "state": lane.state,
            "up": lane.up,
            "since": lane.since,
            "mediaPath": crate::sew::media_path::snapshot().json(),
        });
    }
    body
}

fn full_body_base(settings: &k2_core::app_settings::AppSettings) -> serde_json::Value {
    serde_json::json!({
        "view": View::Full.as_wire(),
        "version": env!("CARGO_PKG_VERSION"),
        // daemon↔client API range: `protocol` is the newest contract this
        // daemon speaks, `protocolMin` the oldest it still serves.
        "protocol": PROTOCOL,
        "protocolMin": PROTOCOL_MIN,
        // starting | migrating | ready (+ reserved error). Clients treat
        // anything but `ready` as not-ready.
        "phase": phase_str(),
        // Free text for the UI only; never parsed.
        "detail": detail(),
        // 0.40.48 connection resilience: per-PROCESS instance id. Comparing
        // it across polls is how a client detects a silent daemon restart
        // (e.g. a self-update) and forces a cold resync.
        "instanceId": instance_id(),
        // SOC 2 report card B-8: when this daemon process started (RFC 3339,
        // UTC, `Z`), set once at start. For clients and auditors; full
        // views only (never Public or Compat).
        "startedAt": started_at(),
        // homes-sync-v1 (0.46.1): this BOX's stable id; `publicHost` is the
        // tunnel host (`<sub>.k2.dev`) or null.
        "serverId": server_id(),
        "publicHost": public_host(),
        // Home M5: features the version string cannot tell apart. A client
        // reads an absent key as unsupported. See `features`.
        "features": features(),
        // 0.39.35: update SHAPE selector ("bundled-app" | "standalone").
        "installKind": install_kind(),
        // Hosted web client Layer 0 (PRD §6.7 / §9.4).
        "webClient": {
            "enabled": settings.web_client_enabled,
        },
        // COMPAT-58: the scoped-hook capability (feature-detect, no bump).
        "scopedHooks": {
            "supported": true,
            "enabled": crate::session_token::scoped_hooks_enabled(),
        },
        // Agent Isolation M1: per-agent cgroup identity on this box (on |
        // unavailable | off with the emergency switch, and why), the
        // switch's state, and the kernel's Landlock ABI for the fence.
        "agentIsolation": k2_core::agent_cgroup::status_json(),
        // Observability/Agent-Ops Phase E: read-only `/cli/ops/*`.
        "ops": {
            "supported": true,
            "version": "1",
        },
        // F3: the external `/v1` API capability.
        "api": crate::misc_routes::api_capability(),
        // Air-gap + LAN listen: hide-UI only (the daemon refuse is authority).
        "airgap": {
            "enabled": k2_core::airgap::enabled(),
            "baked": k2_core::airgap::baked(),
        },
        "listen": {
            "lan": k2_core::listen::lan_bound(),
        },
        // PRD connect-login-edge-only I6: the tunnel password-login mode.
        "connectLogin": {
            "ingress": settings.connect_login_ingress().as_wire(),
        },
        // prd-k2-db-rename-v1 DB-A4: what this boot's home database switch
        // did, `{file, outcome, reason, markerAt}` (null before the DB opens).
        "homeDb": k2_core::db::home_switch::status_json(),
        // 0.46.13 (fleet monitoring): the root helper, `{state, protocol,
        // version}` from the daemon's last probe and auto-heal (never a
        // root call per request); null off Linux.
        "rootHelper": crate::root_helper::boot_status_value(),
        // The product's names and the zones boxes are served under, from
        // one definition (`k2_core::brand`), so clients read them from the
        // server instead of carrying their own. Additive: a client reads an
        // absent key as "use your own default".
        "productName": k2_core::brand::PRODUCT_NAME,
        "cliName": k2_core::brand::CLI_NAME,
        "hostedZones": k2_core::brand::HOSTED_ZONES,
    })
}

/// homes-sync-v1: this box's stable `serverId` (the first 16 hex of the
/// SHA-256 of its federation identity public key,
/// `k2_core::federation::identity::server_id`). Unlike [`instance_id`] it
/// survives restarts. Cached per identity path (tests move `$HOME`); `None`
/// only when the identity key can't be read or made.
pub fn server_id() -> Option<String> {
    static CACHE: std::sync::Mutex<Option<(std::path::PathBuf, String)>> = std::sync::Mutex::new(None);
    let path = k2_core::federation::identity::identity_path();
    let mut cache = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((p, id)) = cache.as_ref() {
        if *p == path && path.exists() {
            return Some(id.clone());
        }
    }
    match k2_core::federation::identity::server_id() {
        Ok(id) => {
            *cache = Some((path, id.clone()));
            Some(id)
        }
        Err(e) => {
            eprintln!("[boot-status] serverId unavailable: {e}");
            None
        }
    }
}

/// homes-sync-v1: this box's public host key (`<sub>.k2.dev`, or the
/// names list's primary when the switch is on) when a tunnel is configured
/// with a token, else `None`.
pub fn public_host() -> Option<String> {
    let cfg = k2_core::tunnel::config::load().ok().filter(|c| !c.token.trim().is_empty())?;
    let url = cfg.public_url()?;
    url.strip_prefix("https://").map(|h| h.trim_end_matches('/').to_ascii_lowercase())
}

/// Per-process daemon instance id — 16 lowercase hex chars minted from the
/// OS CSPRNG the first time it's read, then stable for the life of the
/// process. NEVER persisted: a new id on every daemon start is the whole
/// point. Clients (0.40.48 connection resilience) compare the id across a
/// reconnect — `/boot-status` polls and the session-events `hello` frame
/// both carry it — to detect that the daemon RESTARTED underneath them
/// (h2-coalesced connections can look "alive" across a restart) and force
/// a full re-reconcile instead of trusting stale subscriptions.
pub fn instance_id() -> &'static str {
    static INSTANCE_ID: OnceLock<String> = OnceLock::new();
    INSTANCE_ID.get_or_init(|| {
        let mut bytes = [0u8; 8];
        // Same CSPRNG the hook-token secret uses (session_token.rs);
        // an unusable OS RNG is unrecoverable, so fail loudly like it does.
        getrandom::getrandom(&mut bytes).expect("getrandom for daemon instance id");
        let mut s = String::with_capacity(16);
        for b in bytes {
            s.push_str(&format!("{b:02x}"));
        }
        s
    })
}

/// SOC 2 report card B-8: the wall-clock time this daemon process started,
/// RFC 3339 in UTC with a `Z` (milliseconds). Captured once, at boot beside
/// `DaemonState::started_at` (an `Instant`, which has no wall-clock
/// meaning), then the same for the life of the process; a restart is a new
/// process and a new time. Never persisted. Rides the full `/boot-status`
/// views only: the Public and Compat bodies are exact shapes without it.
pub fn started_at() -> &'static str {
    static STARTED_AT: OnceLock<String> = OnceLock::new();
    STARTED_AT.get_or_init(|| chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

const STARTING: u8 = 0;
const MIGRATING: u8 = 1;
const READY: u8 = 2;
const ERROR: u8 = 3;

/// The phase machine behind `/boot-status`. The daemon has exactly one
/// ([`BOOT`], driven by the free functions below); tests build their own
/// so they never flip the process-wide readiness gate that every
/// in-process HTTP test depends on (the test daemon harness calls
/// [`set_ready`] once and expects it to stay set).
struct BootState {
    phase: AtomicU8,
    detail: RwLock<String>,
}

impl BootState {
    const fn new() -> Self {
        Self { phase: AtomicU8::new(STARTING), detail: RwLock::new(String::new()) }
    }

    fn set_migrating(&self, detail: &str) {
        self.set_detail(detail);
        self.phase.store(MIGRATING, Ordering::SeqCst);
    }

    fn set_detail(&self, detail: &str) {
        if let Ok(mut d) = self.detail.write() {
            *d = detail.to_string();
        }
    }

    fn set_ready(&self) {
        self.set_detail("");
        self.phase.store(READY, Ordering::SeqCst);
    }

    fn set_error(&self, detail: &str) {
        self.set_detail(detail);
        self.phase.store(ERROR, Ordering::SeqCst);
    }

    fn is_ready(&self) -> bool {
        self.phase.load(Ordering::SeqCst) == READY
    }

    fn phase_str(&self) -> &'static str {
        match self.phase.load(Ordering::SeqCst) {
            MIGRATING => "migrating",
            READY => "ready",
            ERROR => "error",
            _ => "starting",
        }
    }

    fn detail(&self) -> String {
        match self.detail.read() {
            Ok(d) => d.clone(),
            // Poisoned lock should never happen (no panics under the lock),
            // but degrade to an empty detail rather than taking the daemon
            // down over a status string.
            Err(_) => String::new(),
        }
    }
}

/// This daemon's boot phase.
static BOOT: BootState = BootState::new();

/// Enter the `migrating` phase with an initial human-readable detail.
pub fn set_migrating(detail: &str) {
    BOOT.set_migrating(detail);
}

/// Update the human-readable detail string. UI-only — clients MUST NOT
/// parse this for logic; it exists purely so the window can show
/// "Applying updates… (12/64 workspaces)" while we work.
pub fn set_detail(detail: &str) {
    BOOT.set_detail(detail);
}

/// Mark the daemon fully booted: migrations done, every provider/sink
/// registered, real routes safe to serve. Clears the detail. This is
/// the gate the dispatcher and the renderer both wait on.
pub fn set_ready() {
    BOOT.set_ready();
}

/// Mark a fatal boot/migration error with a human-readable detail.
/// Reserved for future wiring (e.g. a migration that hard-fails) so the
/// renderer can surface a real error instead of spinning forever.
#[allow(dead_code)]
pub fn set_error(detail: &str) {
    BOOT.set_error(detail);
}

/// True once [`set_ready`] has run. The dispatcher uses this to 503
/// every non-liveness route until first-boot migrations complete.
pub fn is_ready() -> bool {
    BOOT.is_ready()
}

/// k2-ptyd S5 (no refused window, PRD P45/P47): how long a real route
/// that arrives before ready waits for ready instead of answering the
/// migrating 503. A restart that keeps agents boots in a few seconds (B1
/// is bounded to 10 s), and the main listener ptyd held across it queues
/// the agents' `k2` calls meanwhile, so they complete instead of failing.
/// A long first-boot migration still answers 503 after this.
pub const READY_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

/// Wait (async, polling) up to `within` for [`set_ready`]. True when ready.
pub async fn wait_ready(within: std::time::Duration) -> bool {
    let until = tokio::time::Instant::now() + within;
    while !BOOT.is_ready() {
        if BOOT.phase.load(Ordering::SeqCst) == ERROR || tokio::time::Instant::now() >= until {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    true
}

/// Lowercase phase string for the `/boot-status` JSON. Unknown future
/// values never appear here, but clients should treat any phase other
/// than `ready` as "not ready" (forward-compatible).
pub fn phase_str() -> &'static str {
    BOOT.phase_str()
}

/// Current human-readable detail (cloned). UI-only.
pub fn detail() -> String {
    BOOT.detail()
}

// ─────────────────────────────────────────────────────────────────────
// Install-kind classification (0.39.35 — unified remote update)
// ─────────────────────────────────────────────────────────────────────

/// How THIS daemon binary was installed, which decides the update SHAPE:
///
///   - `"bundled-app"` — the daemon binary lives INSIDE a macOS `.app`
///     bundle (its path contains `.app/Contents/`). Updating means
///     replacing the whole signed/notarized bundle, which only the
///     co-located app's Tauri updater can do (Shape A). The daemon
///     remote-triggers that app rather than swapping its own binary.
///   - `"standalone"` — a bare `k2-daemon` binary under a supervisor
///     (launchd/systemd). Updating is the in-daemon download→verify→
///     stage→swap path (Shape B).
///   - `"package"` (0.46.3) — a package manager installed the binary
///     (`/usr/bin/k2-daemon` from the Arch package or a .deb, or a Nix
///     store path). The folder isn't the daemon's to write and the package
///     manager owns the file, so the daemon never updates itself: `check`
///     reports `available: false` (+ `newerViaPackage`), `start` / `apply`
///     refuse with a clear message. Was reported as `"standalone"` before,
///     and `apply` then failed with "Permission denied".
///   - `"unknown"` — the path couldn't be resolved; callers treat this
///     conservatively (no remote update shape is assumed).
///
/// This is reported on `/boot-status` and in the `update/check`
/// CheckResult so the renderer can vary copy, and `update/start` routes
/// on it to pick Shape A vs Shape B.
pub fn install_kind() -> &'static str {
    let exe = std::env::current_exe().ok();
    classify_install_kind(exe.as_deref())
}

/// Pure classifier behind [`install_kind`], split out so it's unit-
/// testable without depending on the test binary's own path. Returns one
/// of `"bundled-app" | "package" | "standalone" | "unknown"`.
pub fn classify_install_kind(exe: Option<&std::path::Path>) -> &'static str {
    let Some(exe) = exe else {
        return "unknown";
    };
    // A macOS app bundle nests the executable at
    // `…/K2.app/Contents/MacOS/<bin>` (or, for the daemon since 0.43.2,
    // `…/K2.app/Contents/Helpers/K2 Daemon.app/Contents/MacOS/k2-daemon`).
    // Detect the `.app/Contents/`
    // segment anywhere in the path — robust to the bundle name and to a
    // sidecar daemon binary placed elsewhere under Contents/.
    let s = exe.to_string_lossy();
    if s.contains(".app/Contents/") {
        return "bundled-app";
    }
    // Windows: the installer puts the daemon beside the app (`k2.exe`).
    // That install updates through the app's own updater (latest.json has
    // windows-x86_64); daemon-latest.json carries no Windows daemon.
    if cfg!(windows) && is_beside_windows_app(exe) {
        return "bundled-app";
    }
    if is_package_path(&s) {
        return INSTALL_KIND_PACKAGE;
    }
    "standalone"
}

/// The desktop app sits in the same folder as `exe`: K2's `k2.exe`, or any brand's
/// install, which Tauri's NSIS installer always gives an `uninstall.exe` there (the
/// app's program is named by the brand: K5's is `k5-app.exe`).
fn is_beside_windows_app(exe: &std::path::Path) -> bool {
    exe.parent().is_some_and(|dir| dir.join("k2.exe").is_file() || dir.join("uninstall.exe").is_file())
}

/// `installKind` of a package-manager install (0.46.3).
pub const INSTALL_KIND_PACKAGE: &str = "package";

/// True for a path a package manager owns: under `/usr/` but not
/// `/usr/local/` (FHS: `/usr` is the distribution's, `/usr/local` the
/// admin's — where the standalone installers put K2), or the Nix store.
fn is_package_path(s: &str) -> bool {
    (s.starts_with("/usr/") && !s.starts_with("/usr/local/")) || s.starts_with("/nix/store/")
}

/// Home M4/M5: `sessions/v2/spawn` honours `attach_only` (a live session
/// is returned as-is; anything else is `404 session_not_live`). Released
/// daemons up to 0.41.6 ignore unknown body fields and would SPAWN, and the
/// version string cannot tell this build from 0.41.6, so clients read this
/// key from `/boot-status` `features` instead of the version.
pub const FEATURE_SPAWN_ATTACH_ONLY: &str = "spawn-attach-only";

/// Test hook (debug builds only): `K2_TEST_SIMULATE_NO_ATTACH_ONLY=1` makes
/// this daemon behave like a released one up to 0.41.6 for the two-daemon
/// harness: it does not report [`FEATURE_SPAWN_ATTACH_ONLY`] and
/// `sessions/v2/spawn` ignores `attach_only`. A release build ignores it.
pub fn attach_only_supported() -> bool {
    !(cfg!(debug_assertions)
        && std::env::var("K2_TEST_SIMULATE_NO_ATTACH_ONLY").as_deref() == Ok("1"))
}

/// `GET /cli/feedback/list-all` exists and `waiting-count` counts only
/// tickets on a registered workspace (prd-tickets-badge-orphans TB14).
/// A client reads this key, not the version: main and the last release
/// share a version string until the next cut.
pub const FEATURE_TICKETS_LIST_ALL: &str = "tickets-list-all";

/// `GET /cli/feedback/waiting-count` counts `waiting` + `needs_discussion`
/// (the board's "Waiting on me" statuses) and honours `me=1`: only tickets
/// assigned to the calling login (owner token → `owner` + the owner's
/// display name; a Connect-user session → its username). A client without
/// the key keeps the host-wide count and never sends `me=1`.
pub const FEATURE_TICKETS_BADGE_ME: &str = "tickets-badge-me";

/// `GET /cli/feedback/list-all` honours `me=1`: only tickets assigned to
/// the calling login, its names worked out from the token (the badge's
/// `my_assignee_names`), never from the request (`scope: "me"`). Home
/// Tickets reads this key per server; without it the client filters
/// `list-all` itself by whoami's `ticketMe` with the same rule.
pub const FEATURE_TICKETS_LIST_ME: &str = "tickets-list-me";

/// Files on ticket messages (0.46.6, prd-ticket-attachments-v1 TK10):
/// `attachments` on `create` / `comment` / `answer` / `resolve` (answered),
/// comment `id`s and per-viewer `attachments` on `show`, and the read door
/// `GET /cli/feedback/attachment` (meta, preview, thumb, range, download).
/// One key, because they ship together. A client without it shows no ticket
/// files and sends none (an older daemon drops `attachments` silently).
pub const FEATURE_TICKET_ATTACHMENTS: &str = crate::ticket_attachments::FEATURE;

/// Zen Mode v1 (prd-zen-mode-v1 Z16): this daemon serves `/cli/zen/*`
/// for the person on this computer (owner token only).
pub const FEATURE_ZEN_V1: &str = "zen-v1";

/// Zen Gardens (prd-zen-gardens-v1 G19): `/cli/zen/setup`, `/cli/zen/gardens`,
/// `/cli/zen/garden/*` and `get?garden=` exist. The renderer requires it
/// from the LOCAL scope; without it Zen shows safe mode ("K2 on this
/// computer is older than this app").
pub const FEATURE_ZEN_GARDENS: &str = "zen-gardens-v1";

/// Zen freeform chrome (prd-zen-freeform-chrome FC29): `GET /cli/zen/get`
/// answers `page.chrome`, `page.bands`, `page.edges` and `page.menus`, and a
/// Garden file may place K2's controls (`slot` `bottom`/`menu`, `align`,
/// `edge`, `menu`). A client without it draws the template's chrome.
pub const FEATURE_ZEN_CHROME: &str = "zen-chrome-v1";

/// Zen v2 custom widgets (prd-zen-user-widgets-v2 UW36): `kind = "custom"`
/// placements in `GET /cli/zen/get`, widget folders and bundles
/// (`/cli/zen/widgets`, `widget/bundle`, `widget/new`), the runaway pause
/// (`widget/pause|resume`) and `GET /cli/zen/templates`. Widgets in your own
/// Garden need no grants (2026-10-08).
pub const FEATURE_ZEN_WIDGETS: &str = "zen-widgets-v1";

/// Zen v2 widget library downloads (UWB15): `/cli/zen/lib/fetch` and
/// `/cli/zen/lib/file` (`zen_lib_routes`, B3).
pub const FEATURE_ZEN_LIB: &str = crate::zen_lib_routes::FEATURE;

/// A Thread post from a Garden widget carries `origin: {widget, garden}`;
/// the daemon stores it and skips compose history (UWB12a, B3's
/// `overlay_routes`).
pub const FEATURE_THREAD_WIDGET_ORIGIN: &str = "thread-widget-origin";

/// Zen Garden sync (prd-zen-garden-sync-defaults-v1 GS31):
/// `/cli/zen/sync`, `/cli/zen/garden/sync`, `/cli/zen/news`,
/// `/cli/zen/news/seen`, `get?preview=`, and `sync` + `frame` in
/// `GET /cli/zen/get`. Without it the app shows no sync switches and no
/// Garden news card.
pub const FEATURE_ZEN_SYNC: &str = "zen-sync-v1";

/// Garden Lock (prd-garden-lock-and-sync-v1): `POST /cli/zen/garden/lock`,
/// `locked` on `/cli/zen/sync` and `/cli/zen/gardens` rows, 423
/// `garden_locked` for an agent's change to a locked Garden, and
/// `widget/bundle?garden=` serving a locked Garden's frozen widgets.
pub const FEATURE_ZEN_GARDEN_LOCK: &str = "zen-garden-lock-v1";

/// Zen Z41: `GET /cli/thread/latest?addrs=` answers on this server. A
/// client without it falls back to `GET /cli/thread?addr=&limit=1`.
pub const FEATURE_THREAD_LATEST: &str = "thread-latest";

/// prd-home-picker-and-remote-avatars-v1 S3: this daemon serves the
/// local-only Home avatar cache (`/cli/home/avatars*`).
pub const FEATURE_HOME_AVATARS: &str = "home-avatars-v1";

/// prd-daemon-activity-and-thread-working-v1 RL8 / A34: this daemon owns
/// agent activity (`activity_changed` + `GET /cli/activity/snapshot`). A
/// client renders its rows; a server without the key gets RL13.
pub const FEATURE_DAEMON_ACTIVITY: &str = "daemon-activity";

/// prd-thread-survives-tab-rename-v1 S3: a sidecar's old addresses keep
/// delivering after a rename (`movedFrom` on Thread routes), and the
/// daemon emits `session_address_changed` + the overlay `address` frame.
/// A client without it re-looks-up the address on a Thread 404.
pub const FEATURE_THREAD_ADDRESS_STABLE: &str = "thread-address-stable";

/// prd-thread-push-notifications-v1 §5.6: the `/cli/notify/*` routes, the
/// Thread push trigger and the §7 payload are live on this server. On only
/// when migration 0157's tables exist. It does NOT mean the relay is
/// reachable (`GET /cli/notify/prefs` `push` says that).
pub const FEATURE_THREAD_PUSH: &str = "thread-push-v1";

/// Garden v3 data sources (contract-sources-v1 §6): the `sources.*` widget
/// verbs' catalog feature. `k2.can('sources.read')` reads it from this
/// computer's daemon.
pub const FEATURE_SOURCES: &str = "sources-v1";

/// Local Grok Bots (0.45.7): this daemon serves `/cli/grokbots/*` and
/// emits `grokbots_changed`. A client hides Grok Bot rows on a server
/// without it.
pub const FEATURE_GROKBOTS: &str = "grokbots-v1";

/// Garden data (contract-garden-data-v1 §7): the `store.*`, `save.*` and
/// `viewer.get` garden-local verbs' catalog feature, served through
/// `POST /cli/zen/call` on this computer's daemon.
pub const FEATURE_GARDEN_DATA: &str = "garden-data-v1";

/// Garden blobs (prd-garden-board-needs-v1 §3): `blobs.*`, the widget
/// door's `/cli/zen/blob/*` and the agent door's `/cli/zen/data/blob/*`.
pub const FEATURE_GARDEN_BLOBS: &str = k2_core::garden_data::blobs::FEATURE;

/// `k2.download`, `k2.pick` and `k2.onDrop` (prd-garden-board-needs-v1 §4,
/// §5): frame rows the app answers; the daemon half is the blob routes.
pub const FEATURE_ZEN_FILES: &str = "zen-files-v1";

/// Full Garden data history, restore and snapshots (prd-garden-board-needs-v1
/// §6): `store.history|restore|snapshot` and `/cli/zen/data/history|restore|snapshot`.
pub const FEATURE_GARDEN_HISTORY: &str = k2_core::garden_data::history::FEATURE;

/// The App API (runtime S23, room-scope R1/R5/R6, 0.46.1): the App-facing
/// routes are catalogued (`contract/catalog.json` rows exposed to `app`;
/// the gateway table is generated from them), `GET /cli/skin/me` answers,
/// and a guest or App pass may read `GET /cli/thread/latest` for its rooms.
pub const FEATURE_APP_API: &str = "app-api-v1";

/// RS-A15 `guests:rooms` (0.46.1): an App with the owner's `guests-rooms`
/// grant reads and sets its own guests' rooms with its own pass
/// (`/cli/skin/guests/rooms`), and a Garden widget does the same for any
/// local App through `/cli/zen/call`, each write behind K2's confirm sheet.
pub const FEATURE_GUESTS_ROOMS: &str = "guests-rooms-v1";
/// Room-scope R9 (0.46.1): `room.members` on the App gateway
/// (`GET /cli/skin/members`, cap `room:members`) and the Garden bridge.
pub const FEATURE_ROOM_MEMBERS: &str = crate::apps::surfaces::FEATURE_ROOM_MEMBERS;

/// Room-scope R16 (0.46.1): `app.self` / `app.usage` on the App's link and
/// the Garden bridge, and the Garden's `widget.self`.
pub const FEATURE_APP_SELF: &str = crate::apps::surfaces::FEATURE_APP_SELF;
/// Folder path scope per room line (room-scope R3, RS-A1..A3, 0.46.1):
/// a role's room line may list read/write folders and an `uploadDir`
/// (`k2 app role paths`), every guest file door and `fs/events` honour it,
/// `skin/me` rooms carry `folders`, and `GET /cli/fs/stat` (`files.stat`)
/// answers.
pub const FEATURE_FILES_PATH_SCOPE: &str = "files-path-scope-v1";
/// Delta reads for an on-device chat cache (thread-delta-v1, 0.46.1):
/// `GET /cli/thread?after_seq=N` and `GET /cli/project-group/messages?
/// after_seq=N` return items with `seq > N` OLDEST first, `has_more` when
/// newer ones remain past `limit`; the Thread one also returns `changed`
/// (items at or below N rewritten in place since: card answers, voids,
/// expiries, handoffs) and `removed` (items that left the Thread).
pub const FEATURE_THREAD_DELTA: &str = "thread-delta-v1";
/// The Board context chip (thread-context-v1, 0.46.3 r10,
/// prd-garden-column-collapse-and-agent-list-v1 §4): `POST /cli/thread/post`
/// (unbound `via=compose`) takes `context: {text, origin}`, checks the
/// origin (the widget's `thread:post`, live hash) and the text (one line,
/// ≤ 120 characters, no stamp markers), stores it as the doc's own `context`
/// field and gives the agent K2's own quoted context line before the
/// `[from <user>]` stamp. A client sends a context only to a server with
/// this key; an older one gets the message without it.
pub const FEATURE_THREAD_CONTEXT: &str = "thread-context-v1";
/// 0.46.4 (prd-app-resources-disk-guard-v1 Slice B): the garden-local
/// `app.resources` verb (box usage's Garden card, `k2:box-disk@1`).
pub const FEATURE_APP_RESOURCES: &str = "app-resources-v1";
/// 0.46.4 (prd-app-caps-0464-v1 AC15–AC17): an App guest saves the files its
/// role line exposes (`download` entries) with `files:download`, through
/// `GET /cli/fs/downloads` (`files.downloads`) and `GET /cli/fs/download`
/// (`files.download`).
pub const FEATURE_FILES_DOWNLOAD: &str = "files-download-v1";
/// Older pages of a project chat (project-chat-paging-v1, 0.46.2):
/// `GET /cli/project-group/messages?before_seq=N&limit=L` returns the newest
/// `L` messages with `seq < N` OLDEST first, `has_more` when older ones
/// remain (the `/cli/thread` `before_seq` page). A bad `before_seq` or
/// `limit`, or `before_seq` with `after_seq` / `after`, is 400 `usage`.
/// K2 Companion pages a project chat back only on a server with this key.
pub const FEATURE_PROJECT_CHAT_PAGING: &str = "project-chat-paging-v1";
/// Project chat for Apps (0.46.3, App only, never the Garden bridge):
/// `project.list` / `project.read` / `project.post` / `project.markRead`
/// (`/cli/skin/projects*`) and `project.events` (`WS
/// /cli/skin/projects/events?group=`). A pass sees a project only when every
/// member agent is a room it holds with `thread:read`; posting also needs
/// `project:write` in every member room.
pub const FEATURE_APP_PROJECT_CHAT: &str = crate::apps::project_chat::FEATURE;
/// App users' personal wallets (0.46.3): the `wallet.*` verbs
/// (`/cli/skin/wallet/*`, a guest's own session pass, cap `wallet:self`)
/// and the owner's `/cli/app/wallet/*`.
pub const FEATURE_APP_WALLET: &str = "app-wallet-v1";

/// Push notifications for custom Apps (prd-custom-app-push-v1, 0.46.4):
/// `push.register|unregister|device|prefs` for a guest's own phone app,
/// `push.send|status|devices` on the App's link (cap `push:send`),
/// `/v1/apps/<id>/push/*` (App key scope `push`) and `/cli/app/push/*`.
/// skin.db tables only, no SQL migration.
pub const FEATURE_APP_PUSH: &str = "custom-app-push-v1";
/// `push.viewing` (prd-tauri-core-0467-v1 TC-24, 0.46.7): an App's server
/// says its signed-in person has a Thread open, so agent-reply pushes stay
/// quiet for 90 s; a guest's own overlay `viewing` frames count too (TA-23).
pub const FEATURE_APP_PUSH_VIEWING: &str = "app-push-viewing-v1";
/// DM and channel pushes for an App's users in its Sew Space
/// (prd-home-chat-pushes-v1 HC-25, 0.46.16): `k2Kind: chat`, `chatPushes`
/// on `/cli/app/push/set`, and `push.viewing` with `chat:<channel id>`.
/// Listed only while `K2_APP_CHAT_PUSH` is on (each App still turns its own
/// on).
pub const FEATURE_APP_CHAT_PUSH: &str = "app-chat-push-v1";
/// `k2 app status` (prd-tauri-core-0467-v1 TC-15, TC-16, TC-28):
/// `GET /cli/app/status`, and an App's `host.checks` run after each switch.
pub const FEATURE_APP_STATUS: &str = "app-status-v1";
/// `k2 capabilities` and the App refusal registry (TC-17, TC-18, TC-28):
/// `GET /cli/capabilities`.
pub const FEATURE_CAPABILITIES: &str = "capabilities-v1";
/// Phone pairing for custom Apps (prd-app-phone-pairing-v1, 0.46.5):
/// `pairing.start|status|cancel` (a guest's own web session pass),
/// `pairing.check|redeem` (Public), the link files on the App's own
/// labels, `/cli/app/pairing*`. skin.db tables only, no SQL migration.
pub const FEATURE_APP_PAIRING: &str = crate::app_pairing::FEATURE;
/// App user profile (prd-app-user-profile-v1, 0.46.5): `profile.get|update|
/// setImage|clearImage|sessions|revokeSession|signOutOthers` with a
/// person's own session pass, `password.change {stay}` on both doors, and
/// the owner's `/cli/skin/access/profile*`, `/cli/app/profile-settings`.
/// skin.db tables only, no SQL migration.
pub const FEATURE_APP_USER_PROFILE: &str = "app-user-profile-v1";
/// App account deletion (0.46.9): `profile.deleteAccount` with a person's
/// own session pass, `/cli/app/settings` and `/cli/app/account-deletion*`.
/// skin.db tables only, no SQL migration.
pub const FEATURE_APP_ACCOUNT_DELETION: &str = crate::app_account_deletion::FEATURE;
/// App client logs (0.46.9): `diagnostics.send` with a person's own session
/// pass, `/cli/app/client-logs`. k2.db migration 0269.
pub const FEATURE_APP_CLIENT_LOGS: &str = crate::app_client_logs::FEATURE;
/// Email Notifications (prd-email-notifications-core-v1, 0.46.5):
/// `email.send|status|log` on the App's link (cap `email:send`),
/// `/v1/apps/<id>/email/*` (App key scope `email`), `/cli/app/email/*` and
/// `/cli/notifications/email/*`. k2.db migration 0227.
pub const FEATURE_EMAIL_NOTIFICATIONS: &str = "email-notifications-v1";
/// Sew for Apps (0.46.6): App role chat caps on the chat pass (A1),
/// `guests.chat|setChat` under the owner's `guests-chat` grant (A2),
/// `chat.member|whois` (A6) and the home-client settings (decision 13).
/// skin.db tables only, no SQL migration.
pub const FEATURE_APP_CHAT: &str = "app-chat-v1";
/// `chat.space` (0.46.8): an App's server learns its own Sew Space id and
/// its manifest channels' ids. A stable shape: only additions under this key.
pub const FEATURE_APP_CHAT_SPACE: &str = "app-chat-space-v1";
/// Sew 0.9.0 recording in Apps (K-d): `recordings.list|get|transcript`
/// and `recordings.events` on an App's own pass. Each answers
/// `sew_feature_missing` until this box's Sew reports
/// `mgmt_recording_reads`, and `recording_server_read_off` until the owner
/// turns the App's `server_read` on.
pub const FEATURE_APP_RECORDINGS: &str = "app-recordings-v1";

/// The sign-in door (prd-app-hosted-sign-in-v1, 0.46.9): this daemon has
/// `/.k2/auth/*` on an App's hosts, `auth.exchange` on the link and
/// `/v1/apps/<id>/auth/exchange`. Whether the door is on for a box or an
/// App is `k2 app auth`; `GET /.k2/auth/ping` answers per host.
pub const FEATURE_APP_SIGN_IN_DOOR: &str = "app-hosted-sign-in-v1";
/// `auth.doorStatus` (0.46.11): an App's server reads on its gateway link
/// whether the sign-in door is on for its own App and on which hosts
/// (`GET /cli/skin/auth/door`, the App pass), instead of fetching its own
/// public `/.k2/auth/ping`.
pub const FEATURE_APP_SIGN_IN_DOOR_STATUS: &str = "app-sign-in-door-status-v1";
/// Thread push message previews (0.46.1): `POST /cli/push/register-device`
/// takes `previews` (absent = keep the stored value), its reply and
/// `GET /cli/push/device` carry `previews` + `previewsAllowed`, and a
/// Thread push body may be a message preview. K2 Companion sends
/// `previews` only to a server with this key.
pub const FEATURE_PUSH_PREVIEWS: &str = "push-previews-v1";
/// End-to-end encrypted pushes (prd-e2e-push-v1 rev 2, 0.46.3, migration
/// 0211): `POST /cli/push/register-device` takes `e2e` (the phone's P-256
/// public key + PSK; absent = keep, `null` = delete), and its reply and
/// `GET /cli/push/device` carry `e2e` (or `null`) and no vendor token.
/// K2 Companion sends `e2e` only to a server with this key.
pub const FEATURE_PUSH_E2E: &str = "push-e2e-v1";
/// Bigger sealed buckets (push-e2e-v2, 0.46.7, migration 0252): register
/// `e2e.v: 2` to say the phone opens format-2 blobs (byte 0 = `0x02`,
/// 2880-byte alert / 1024-byte nudge plaintext; relay `data.v: "2"`). The
/// reply's `e2e` gains `format` (1 or 2: what the phone is sent now) and
/// `alertBytes` / `nudgeBytes` follow it. A daemon without this key
/// answers `e2e.v: 2` with 400 `usage`: send 2 only when it is listed.
/// Format 2 goes out only once the relay also advertises `s2`.
pub const FEATURE_PUSH_E2E_V2: &str = "push-e2e-v2";
/// Stale hints on silent pushes (push-content-available-v1, 0.46.7): a
/// person's badge push (and, in format 2, the sealed nudge) may carry
/// `stale` = `"<conversationId>:<seq>,…"` (newest first, at most 8; `seq`
/// = that chat's newest seq when sent) and `staleMore: "1"`, naming the
/// chats that changed with no alert to that person (muted, viewed on the
/// desktop, over budget, a person's post, a closed card). Ids and seqs
/// only. No SQL migration.
pub const FEATURE_PUSH_CONTENT_AVAILABLE: &str = "push-content-available-v1";
/// A silent push names the chats a person just read, so their phone can clear
/// those notifications with the app closed. The phone doesn't gate on it.
pub const FEATURE_PUSH_READ_HINTS: &str = "push-read-hints-v1";

/// Unread counts (thread-read-v1, 0.46.1, migration 0190): per-person read
/// cursors and mutes for Threads and project chats — `GET
/// /cli/thread/unread`, `POST /cli/thread/read`, `POST
/// /cli/project-group/read`, `POST /cli/thread/mute`; `unread` /
/// `waiting` / `muted` on `/cli/thread/latest` rows and the project list;
/// person-scoped `thread_read` / `project_read` frames on
/// `/cli/sessions/events`; `unreadTotal` + `waitingTotal` in Thread and
/// project push data; silent `kind: "badge"` pushes. K2 Companion shows
/// no dots and leaves a server out of its badge without this key.
pub const FEATURE_THREAD_READ: &str = "thread-read-v1";

/// File objects on Thread messages (0.46.1, S1 + S2): `attachments` on
/// Thread docs (`GET /cli/thread`, overlay WS frames, the
/// `POST /cli/thread/post` reply), `attachmentCount` on
/// `/cli/thread/latest` rows, and `GET /cli/thread/attachment`
/// (meta / preview / range). K2 Companion shows no file chips without it.
/// Stored in the overlay redb docs: no SQL migration.
pub const FEATURE_THREAD_ATTACHMENTS: &str = crate::thread_attachments::FEATURE;

/// Thread images (0.46.3, S3): `mode=thumb&px=256|512` on
/// `GET /cli/thread/attachment` for PNG, JPEG, GIF, WebP, BMP, TIFF,
/// HEIC/HEIF (where the box has a converter; else 415 `no_thumbnail`) and
/// SVG (always the sanitized rewrite, also on `mode=preview`). Clients
/// show image attachments as images only with this key.
pub const FEATURE_THREAD_IMAGES: &str = crate::thread_attachments::FEATURE_IMAGES;

/// App gateway Thread parity (0.46.3): App guests and
/// App passes get `GET /cli/thread/attachment`, `POST /cli/thread/catchup`,
/// their own read cursors (`POST /cli/thread/read`, `GET
/// /cli/thread/unread`), `POST /cli/fs/resolve-links` under their file
/// rights, and attachments on `POST /cli/thread/post` for files their own
/// file rights cover. Catalog v16 rows.
pub const FEATURE_APP_THREAD_PARITY: &str = "app-thread-parity-v1";

/// App read state per person (0.46.3; read state
/// belongs to the signed-in person): an App guest's read state is keyed by
/// the person, `guest:<principalId>`, on every App, door, device and
/// session (`read_routes::PassReader`); `GET /cli/thread/unread` for a
/// guest carries its `badgeKey` and `muted`, totals count waiting cards
/// and only its own rooms (R3); `POST /cli/thread/mute` takes a guest's
/// pass (catalog `thread.mute`); and a guest's overlay and activity
/// sockets get a `read` frame when its own cursor or mute moves on any
/// surface. An App's own pass is a service account, not a person: no
/// badgeKey, no mute.
pub const FEATURE_APP_READ_STATE: &str = "app-read-state-v1";

/// The Garden bridge's person rows (0.46.3, research I): a Garden widget
/// on this computer calls `thread.catchup`, `thread.unread`,
/// `thread.mute`, `tickets.list/show/create/comment/resolve`,
/// `activity.snapshot` and `files.list/read/readBinary` through `POST
/// /cli/zen/call`, as the person (an agent-made widget: its maker's own
/// room for tickets, activity and files). The same catalog rows and
/// answers as the App's; no project chat on the bridge.
pub const FEATURE_GARDEN_PERSON_ROWS: &str = "garden-person-rows-v1";

/// True when the read-state tables exist in the daemon DB.
fn thread_read_ready() -> bool {
    k2_core::db::try_shared()
        .map(|db| k2_core::read_state::tables_exist(&db.lock()))
        .unwrap_or(false)
}

/// homes-sync-v1 (0.46.1): `/cli/me/homes*` (a person's Homes synced
/// between their devices), `homes_changed` / `homes_device_removed` frames
/// and `serverId` on `/boot-status`. On only when migration 0193's tables
/// exist.
pub const FEATURE_HOMES_SYNC: &str = k2_core::homes_sync::FEATURE;

/// homes-people-group-v1 (0.46.16): Home sync seeds each person's built-in
/// People group (id `people`, `builtin: "people"`), refuses its delete
/// (`builtin_group`) and adds arriving DMs and channels to it. Listed with
/// `homes-sync-v1` while the switch (`K2_HOMES_PEOPLE_GROUP`, default on)
/// is on; clients never make the group themselves on a server that lists it.
pub const FEATURE_HOMES_PEOPLE_GROUP: &str = k2_core::homes_sync::PEOPLE_FEATURE;

/// homes-projects-v1 (0.47.5, migration 0349): Home sync keeps `project`
/// items, the projects a person added to Home from their other servers
/// (addresses and labels only). Listed with `homes-sync-v1` (its tables
/// include 0349's). A client without it on its home server keeps those
/// items on the device.
pub const FEATURE_HOMES_PROJECTS: &str = k2_core::homes_sync::PROJECTS_FEATURE;

/// stash-sync-v1 (0.46.7): `/cli/me/stash*` (a person's prompt stash
/// synced between their devices) and the `stash_changed` frame. On only
/// when migration 0257's tables (and 0193's device registry) exist.
pub const FEATURE_STASH_SYNC: &str = k2_core::stash_sync::FEATURE;

/// post-idempotency-v1 (0.46.8): an optional `clientMsgId` on `POST
/// /cli/thread/post`, `POST /cli/project-group/msg` and an App guest's
/// project post; a repeat answers the stored item with `duplicate: true`
/// (`crate::client_msg_id`). Thread keys live in redb; on only when
/// migration 0258's project chat key table exists.
pub const FEATURE_POST_IDEMPOTENCY: &str = crate::client_msg_id::FEATURE;

fn post_idempotency_ready() -> bool {
    k2_core::db::try_shared()
        .map(|db| k2_core::project_groups::client_keys_ready(&db.lock()))
        .unwrap_or(false)
}

fn stash_sync_ready() -> bool {
    k2_core::db::try_shared()
        .map(|db| k2_core::stash_sync::tables_exist(&db.lock()))
        .unwrap_or(false)
}

/// The Home sync keys: `homes-sync-v1` once its tables exist, and with it
/// `homes-people-group-v1` while the People group's switch is on, then
/// `homes-projects-v1`.
fn homes_keys(ready: bool, people_on: bool) -> Vec<&'static str> {
    match (ready, people_on) {
        (false, _) => Vec::new(),
        (true, false) => vec![FEATURE_HOMES_SYNC, FEATURE_HOMES_PROJECTS],
        (true, true) => vec![FEATURE_HOMES_SYNC, FEATURE_HOMES_PEOPLE_GROUP, FEATURE_HOMES_PROJECTS],
    }
}

fn homes_sync_ready() -> bool {
    k2_core::db::try_shared()
        .map(|db| k2_core::homes_sync::tables_exist(&db.lock()))
        .unwrap_or(false)
}

/// Phone inbox catch-up (inbox-catchup-v1, 0.46.3): `POST
/// /cli/thread/catchup` (Thread deltas or newest pages for up to 200
/// chats plus up to 50 project chats in one call, each entry exactly the
/// plain read's body for the same caller), and top-level `rev` +
/// `instanceId` on every `GET /cli/thread` answer (and `rev` on overlay
/// WS frames). No SQL migration.
pub const FEATURE_INBOX_CATCHUP: &str = "inbox-catchup-v1";
/// `POST /cli/thread/catchup` takes optional `sinceRev` + `instanceId` and
/// answers `{ok, rev, instanceId, unchanged: true}` with no reads when no
/// Thread changed since (0.46.3). Threads only: project chats still need a
/// normal call.
pub const FEATURE_CATCHUP_UNCHANGED: &str = "catchup-unchanged-v1";
/// The phone inbox stream (inbox-stream-v1, 0.46.7;
/// `contract-phone-inbox-stream-0462.md` §2): on `/cli/sessions/events` a
/// login sends `{"t":"inbox","conversationIds":[…],"addrs":[…]}` (at most
/// 200, or `all:true`, or `off:true`) and gets `inbox_subscribed`, then
/// `thread_message` (the overlay doc, capped at 32 KiB), `thread_moved`,
/// `thread_address` and `inbox_reset` frames for that set. Logins only
/// (App guests use `/cli/thread/stream`). No SQL migration.
pub const FEATURE_INBOX_STREAM: &str = "inbox-stream-v1";
/// Viewing on the hub (hub-viewing-v1, 0.46.8;
/// `vslive-phone-speed-b1-b2-rev-v1.md` B1): on `/cli/sessions/events` a
/// login sends `{"t":"viewing","conversationId","visible"}` and gets
/// `viewing_ok` (`conversation_id`, `rev`, `convRev`, `instanceId`,
/// `turn`), then that chat's `thread_message` / `thread_moved` /
/// `thread_address` and its turn frames (`thread_activity`,
/// `thread_activity_reset`) while the view lasts; the view quiets that
/// person's Thread pushes like an open overlay socket. A removal
/// `activity_changed` with no workspace carries `workspaces` (every
/// rollup). Memory only, no SQL migration.
pub const FEATURE_HUB_VIEWING: &str = "hub-viewing-v1";

/// App mobile access (app-mobile-access-v1, 0.46.3): the agent access
/// list on `GET /cli/skin/me` (`agents`, `serverId`, `publicHost`,
/// `instanceId`), device sign-in (`device` on login, `POST
/// /cli/skin/refresh`, `/cli/skin/devices*`), per-App discovery (`GET
/// /cli/skin/app-info`) and the main-port catalog gate for App passes.
/// skin.db tables only, no SQL migration.
pub const FEATURE_APP_MOBILE_ACCESS: &str = "app-mobile-access-v1";

/// phone-web-off (2026-10-24): Companion phone pairing. `POST
/// /cli/auth/device/pair-code` (owner token or a login, never a browser),
/// `POST /cli/auth/device/pair {code, device}` (public, open while web
/// access is off) answering a device session that passes the web-access
/// wall, `POST /cli/auth/device/pair/check {code}` (public, never uses the
/// code), `GET /cli/auth/devices`, `POST /cli/auth/device/revoke`. No SQL
/// migration (the Connect session file carries the device binding).
pub const FEATURE_COMPANION_PAIRING: &str = "companion-pairing-v1";

/// 0.46.20: pairing a phone takes a person's own check. A phone paired from
/// the owner token without it gets 403 `device_session_ended` with
/// `error.details.reason` `owner_keep_required` from Home chat,
/// calls and remote desktop until the person pairs again or the owner keeps
/// it (`POST /cli/auth/device/keep`); `GET /cli/auth/devices` says
/// `pairedWithPresence`, `pairAgain`, `grandfathered` and `lastUsedAt`, and
/// `pairAs.needsConfirm` for the owner token.
pub const FEATURE_DEVICE_PAIR_CHECK: &str = "device-pair-check-v1";

/// K2 Companion (2026-11-17): a login that must change its password sets
/// its new one from a phone with web access off. `POST
/// /cli/auth/device/password-ticket {username, password}` (public) answers
/// a ticket good only for `POST /cli/auth/change-password` (Bearer); the
/// pairing 409 `password_change_required` names the login (`error.user`);
/// change-password answers `current_password_wrong` (401), `locked` (423,
/// `retryAfterSecs`) and `password_unchanged` (400). No SQL migration.
pub const FEATURE_COMPANION_PASSWORD_TICKET: &str = "companion-password-ticket-v1";

/// 0.47.1: a request with a Connect session token that ended (a password
/// login's or a paired phone's) keeps its status and error text and gains
/// `details: {reason, endedAt}` (also in `error.details` when `error` is an
/// object), `/cli/auth/whoami` included. Reasons: `expired`, `max_age`,
/// `unused`, `password_changed`, `role_changed`, `disabled`, `removed`,
/// `revoked`, `repaired`, `evicted`, `logged_out` (and the existing
/// `owner_keep_required` pair-again refusal). Kept 30 days; a token never
/// issued, or older, gets none. No SQL migration
/// (`~/.k2/connect-session-ends.json`).
pub const FEATURE_SESSION_END_REASON: &str = "session-end-reason-v1";

/// 0.47.1: `POST /cli/auth/login {username, password, device: {id, name}}`
/// mints a device session as a pairing code's redeem would (30 days from
/// last use, 180 at most, 20 per person, the same id replaces its earlier
/// one) and answers in the pair reply's shape. Without `device`, unchanged.
pub const FEATURE_LOGIN_AS_DEVICE: &str = "login-as-device-v1";

/// 0.47.1: `signInFeatures` on the public (ghost) and compat `/boot-status`
/// views, so a signed-out phone knows before its first sign-in that it may
/// ask for a device session and will be told why a session ended. A field
/// of its own: those views' `features` stays as before (absent on public,
/// the whole list on compat), and the full view lists both in `features`.
pub const SIGN_IN_FEATURES: [&str; 2] = [FEATURE_SESSION_END_REASON, FEATURE_LOGIN_AS_DEVICE];

/// One live Thread stream across rooms (app-room-stream, 0.46.3):
/// `WS /cli/thread/stream?rooms=all|<ids>` for an App pass (helper, link,
/// main port) or a login, frames in the inbox stream format
/// (`thread.stream` on the App surface and the Garden bridge). No SQL
/// migration.
pub const FEATURE_THREAD_STREAM: &str = "thread-stream-v1";

/// The counts-only activity ear for App guests (0.46.3):
/// with `thread:read` AND `activity:read` in a room, the
/// pinned-Chat Thread turn's guest projection on `WS /cli/overlay/events`
/// (`collection: "activity"`) and `WS /cli/thread/stream` (`kind:
/// "thread_activity"`), both opted in with `?ear=1`, and `GET
/// /cli/thread/activity` (`thread.activity`). `activity:read` still gives
/// the room-wide counts too, as before. No SQL migration.
pub const FEATURE_THREAD_ACTIVITY_EAR: &str = "thread-activity-ear-v1";

/// The batched catch-up for the ear (0.46.5 activity SDK, review D2):
/// `GET /cli/thread/activity/rooms?rooms=all|<id>,…` answers every room's
/// turn in one read and one rate-limit token (`thread.activityRooms`).
/// No SQL migration.
pub const FEATURE_THREAD_ACTIVITY_ROOMS: &str = "thread-activity-rooms-v1";

/// Who is typing in a Thread (thread-typing-v1, 0.46.15): on `WS
/// /cli/overlay/events` a person or App guest sends
/// `{"t":"typing","thread"}`; the Thread's other viewers get
/// `{collection:"typing", seq:0, id, member, name, kind, at}` (App guests
/// only with `?ear=1`), at most one per 8 s per connection, lossy, no stop
/// frame (Sew's rules). The hub (`/cli/sessions/events`, hub-viewing-v1)
/// takes `{"t":"typing","thread","conversationId"?}` and sends its viewers
/// `kind: "thread_typing"` frames. `member` is the posts' `author.login`.
/// See [`crate::thread_typing`]. No SQL migration.
pub const FEATURE_THREAD_TYPING: &str = crate::thread_typing::FEATURE;

/// The Garden's twin of the ear (0.46.5 activity SDK): a custom widget's
/// `k2.thread.onActivity` and the `k2-activity@1` library. The renderer
/// this daemon serves answers it; the frame's hello names it.
pub const FEATURE_WIDGET_ACTIVITY: &str = "widget-activity-v1";

/// plan-agent-status-unify-v1 D1/D2 (0.46.0): the activity rollup carries
/// `live` and `busy` (snapshot `workspaces[]` and every `activity_changed`
/// `workspace`), and `presence/summary` `agentActivity` entries carry
/// `heartbeat`, `live`, `busy` and `counts` (idle workspaces with a live
/// PTY or a heartbeat listed too). A client drops its own live-session
/// poll (`liveSessionCwds`) only on a server that reports this key.
pub const FEATURE_ACTIVITY_LIVE_BUSY: &str = "activity-live-busy";

/// Markdown multiplayer v1 (vs-live MI18): `/cli/docs/*` serves live
/// Markdown docs on the vendored multiplayer kit, and the kit writes them
/// back to their files. Listed only while the docs store is open AND the
/// kit has disk sync (`docs::live_ready`), so a client never switches a
/// tab to live editing that wouldn't save. No SQL migration (a redb
/// store, `~/.k2/docs.redb`).
pub const FEATURE_DOCS_MD: &str = "docs-md-v1";

/// Settings → Cores → Multiplayer (prd-multiplayer-cores-settings-v1):
/// `GET /cli/docs/cores`, the `multiplayerCores` settings key (Owner or
/// Admin), and the `core_off` refusal. Always listed by a build that has
/// it, so clients show the page and the CLI while every core is off (and
/// `docs-md-v1` is then absent: the runtime starts only once a core is on).
pub const FEATURE_DOCS_CORES: &str = "docs-cores-v1";

/// `k2 doc export` (prd-k2-core-exports-v1, vs-live R9): `/cli/docs/export*`
/// and the `k2-export` worker. Listed while live docs are up AND the worker
/// resolved and passed its hello; without it `as-is` still runs in the
/// daemon, but a client shouldn't offer other targets.
pub const FEATURE_DOCS_EXPORT: &str = "docs-export-v1";

/// The Live view's socket (plan L2): `WS /cli/docs/live` serves a person's
/// tab on a live text doc (`docs/live.rs`). Listed with `docs-md-v1`.
pub const FEATURE_DOCS_LIVE: &str = "docs-live-v1";

/// Board files in a tab (prd-board-tab-v1): `/cli/board/file/*`. Listed only
/// while `board_file_preview` is on.
pub const FEATURE_BOARD_FILE: &str = "board-file-v1";

/// This daemon can run a sandboxed session (a microVM cell): listed only
/// where [`crate::v2_spawn::can_sandbox`] holds. Clients offer "open in
/// sandbox" only then (0.46.17); everywhere else a sandbox request is 409.
pub const FEATURE_SANDBOX_MICROVM: &str = "sandbox-microvm-v1";

/// Per-agent unread and ticket counts (0.46.4):
/// `presence/summary` `agentActivity` entries carry the caller's `unread`,
/// `waiting`, `muted` on that agent's Threads and the agent's
/// `ticketsWaiting` / `ticketsWaitingMe` (workspaces with any of these
/// listed even when idle), and the App surface's agent rows
/// (`GET /cli/skin/agents` `roomAgents.list`, `GET /cli/skin/me`
/// `agents[]`) carry `unread` / `waiting` / `muted` where the pass holds
/// `thread:read` in the room and `ticketsWaiting` where it holds
/// `tickets:read`. Listed with the read-state tables (migration 0190). A
/// client without the key shows no remote row badges (never guesses).
pub const FEATURE_AGENT_UNREAD_TICKETS: &str = "agent-unread-tickets-v1";

/// Mark all as read (0.46.5): `POST /cli/thread/read-all
/// {agent | addr | projectId}` reads every Thread of one agent for the
/// caller's person (an agent row's badge sums them all, earlier chats'
/// Threads included); an App pass marks its room's Thread
/// (`thread.markAllRead`). Listed with the read-state tables. A client
/// shows "Mark all as read" only for a server reporting it.
pub const FEATURE_THREAD_READ_ALL: &str = "thread-read-all-v1";

/// `GET /cli/llm/accounts/for?addr=` answers the LLM token one chat (the
/// pinned chat or a sidecar `ws/N`) runs on, with that token's chip number
/// (`maxPercent`, the desktop top-bar chip's own calculation, also served
/// on each `/cli/usage/subscriptions` row), and `POST
/// /cli/llm/accounts/for/refresh` re-reads that one token (once a minute).
/// The phone shows it in a chat header and never probes an older server.
pub const FEATURE_LLM_ACCOUNT_FOR: &str = "llm-account-for-v1";

/// True when the notify prefs tables exist in the daemon DB.
fn thread_push_ready() -> bool {
    k2_core::db::try_shared()
        .map(|db| k2_core::notify_prefs::tables_exist(&db.lock()))
        .unwrap_or(false)
}

/// Migration 0211 ran: `push_device_keys` exists.
/// Migration 0252 ran: `push_device_keys.v` exists.
fn push_e2e_v2_ready() -> bool {
    k2_core::db::try_shared()
        .map(|db| {
            db.lock()
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('push_device_keys') WHERE name = 'v'",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .map(|n| n > 0)
                .unwrap_or(false)
        })
        .unwrap_or(false)
}

fn push_e2e_ready() -> bool {
    k2_core::db::try_shared()
        .map(|db| {
            db.lock()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'push_device_keys'",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .map(|n| n > 0)
                .unwrap_or(false)
        })
        .unwrap_or(false)
}

/// `/boot-status` key while the K5 Admin Agent server switch reads on.
pub const ADMIN_AGENTS_FEATURE: &str = "admin-agents-v1";
/// Card docs and notices may carry the admin agent's fields.
pub const ADMIN_AGENT_CARDS_FEATURE: &str = "admin-agent-cards-v1";
/// `POST /cli/first-run/kessel` takes `adminAgent` (C-16) with the
/// Owner's password up front (`adminAgentConfirmToken`): the Kessel
/// sheet's "Your other agents" line shows only with it.
pub const ADMIN_AGENT_SETUP_FEATURE: &str = "admin-agent-setup-v1";

/// Client-visible features this daemon has that its version string cannot
/// tell apart (`/boot-status` `features`). A client treats a key that is
/// absent — or a daemon with no `features` at all — as unsupported.
pub fn features() -> Vec<&'static str> {
    let mut out = Vec::new();
    if attach_only_supported() {
        out.push(FEATURE_SPAWN_ATTACH_ONLY);
    }
    // 0.47.5: a v2/spawn under a client's own label (`"1"`) makes a
    // sidecar and answers `agentName` (its `tab-*` key), `address` (its
    // Thread address) and `label` (`crate::client_label`). v1.
    out.push(crate::client_label::FEATURE);
    out.push(FEATURE_TICKETS_LIST_ALL);
    out.push(FEATURE_TICKETS_BADGE_ME);
    out.push(FEATURE_TICKETS_LIST_ME);
    out.push(FEATURE_TICKET_ATTACHMENTS);
    // ticket-thread-v1 (0.46.17): a ticket's discussion is the Thread
    // conversation `ticket:<id>` (the Thread routes take that address on
    // the ticket's rights); the ticket routes keep their shapes.
    out.push(k2_core::feedback_thread::FEATURE);
    // project-chat-thread-v1: a project's chat is the Thread conversation
    // `project:<group id>` (the Thread routes take `project:<id|name|prefix>`
    // on the project's rights); the project routes keep their shapes.
    out.push(k2_core::project_chat_thread::FEATURE);
    out.push(FEATURE_ZEN_V1);
    out.push(FEATURE_ZEN_GARDENS);
    out.push(FEATURE_ZEN_CHROME);
    out.push(FEATURE_ZEN_WIDGETS);
    out.push(FEATURE_ZEN_LIB);
    out.push(FEATURE_ZEN_SYNC);
    out.push(FEATURE_ZEN_GARDEN_LOCK);
    out.push(FEATURE_THREAD_LATEST);
    out.push(FEATURE_THREAD_WIDGET_ORIGIN);
    out.push(FEATURE_HOME_AVATARS);
    out.push(FEATURE_DAEMON_ACTIVITY);
    out.push(FEATURE_THREAD_ADDRESS_STABLE);
    out.push(FEATURE_SOURCES);
    out.push(FEATURE_GARDEN_DATA);
    out.push(FEATURE_GARDEN_BLOBS);
    out.push(FEATURE_ZEN_FILES);
    out.push(FEATURE_GARDEN_HISTORY);
    // 0.46.7 Workbench (catalog v40): work.list, git.*, compute.jobs,
    // git.note, the sheet-gated start / land / settle, and
    // GET /cli/workbench/agents (sidecars in a Garden's reach).
    out.push("workbench-v1");
    // Speed pass P4: `GET /cli/projects/list` carries an ETag and answers
    // 304 to a matching `If-None-Match` (crate::response_wire).
    out.push(crate::response_wire::FEATURE_PROJECTS_ETAG);
    out.push(crate::zen_remote_routes::FEATURE);
    // 0.46.10: the Voice & Chat only login role, its shares and
    // `/cli/shared*` (prd-voice-chat-only-members-v1 §8.1).
    out.push(crate::shared_routes::FEATURE);
    out.push(FEATURE_GROKBOTS);
    out.push(FEATURE_APP_API);
    out.push(FEATURE_GUESTS_ROOMS);
    out.push(FEATURE_ROOM_MEMBERS);
    out.push(FEATURE_APP_SELF);
    out.push(FEATURE_FILES_PATH_SCOPE);
    out.push(FEATURE_THREAD_ATTACHMENTS);
    out.push(FEATURE_THREAD_IMAGES);
    out.push(FEATURE_THREAD_DELTA);
    // thread-message-delete-v1 (0.46.11): `POST /cli/thread/message/delete`
    // and the `deleted` tombstone on Thread docs.
    out.push(crate::overlay_routes::message_delete::FEATURE);
    // thread-system-notice-v1 (0.46.15): K2's own Thread lines carry the
    // `system` author and `systemNotice`; `POST /cli/thread/resend`.
    out.push(crate::overlay_routes::FEATURE_THREAD_SYSTEM_NOTICE);
    // thread-delivery-state-v1 (0.47.5): a person's Thread message carries
    // `delivery {state, since}` while it waits for the agent, and after it
    // never got there.
    out.push(crate::overlay_routes::FEATURE_THREAD_DELIVERY_STATE);
    // thread-author-agent-v1 (0.46.13): every Thread post and card says who
    // sent it; an agent's carries `author {kind: "agent", login: <address>}`
    // (rows from before carry none), a person's is theirs whatever the `via`.
    out.push(crate::overlay_routes::FEATURE_THREAD_AUTHOR_AGENT);
    // thread-reply-to-v1 (0.46.18): `POST /cli/thread/post` takes `replyTo`
    // (a message's or card's seq in that Thread) and stores `replyTo {seq,
    // cardId?}` on the reply, beside its visible `↩ #N <from>:` header.
    out.push(crate::overlay_routes::reply_to::FEATURE);
    // link-preview-v1 (prd-link-previews-v1): Thread docs may carry
    // `linkPreview`, `POST /cli/link-preview/fetch` fetches one for a
    // person, and `GET /cli/thread/link-preview-image` serves its picture.
    // Additive: an older client ignores the field.
    out.push(k2_core::overlay::link_preview::FEATURE);
    out.push(FEATURE_PROJECT_CHAT_PAGING);
    out.push(FEATURE_APP_PROJECT_CHAT);
    out.push(FEATURE_APP_MOBILE_ACCESS);
    out.push(FEATURE_APP_WALLET);
    out.push(FEATURE_APP_PUSH);
    out.push(FEATURE_APP_PUSH_VIEWING);
    out.push(FEATURE_APP_STATUS);
    out.push(FEATURE_CAPABILITIES);
    out.push(FEATURE_APP_PAIRING);
    out.push(FEATURE_APP_USER_PROFILE);
    out.push(FEATURE_APP_ACCOUNT_DELETION);
    out.push(FEATURE_APP_CLIENT_LOGS);
    out.push(FEATURE_EMAIL_NOTIFICATIONS);
    out.push(FEATURE_APP_CHAT);
    out.push(FEATURE_APP_CHAT_SPACE);
    out.push(FEATURE_APP_RECORDINGS);
    out.push(FEATURE_APP_SIGN_IN_DOOR);
    out.push(FEATURE_APP_SIGN_IN_DOOR_STATUS);
    if crate::access_live::enabled() {
        out.push(FEATURE_LIVE_ACCESS);
    }
    out.push(FEATURE_ACTIVITY_LIVE_BUSY);
    out.push(FEATURE_PUBLISH_DEV);
    out.push(FEATURE_SITE_VISIBILITY);
    out.push(FEATURE_DOCS_CORES);
    if k2_core::board_preview::enabled() {
        out.push(FEATURE_BOARD_FILE);
    }
    if crate::v2_spawn::can_sandbox() {
        out.push(FEATURE_SANDBOX_MICROVM);
    }
    if crate::docs::live_ready() {
        out.push(FEATURE_DOCS_MD);
        out.push(FEATURE_DOCS_LIVE);
        if crate::docs::export_worker::ready() {
            out.push(FEATURE_DOCS_EXPORT);
        }
    }
    if thread_push_ready() {
        out.push(FEATURE_THREAD_PUSH);
        // Same DB as 0157: migration 0189 (push_devices.previews) ran with it.
        out.push(FEATURE_PUSH_PREVIEWS);
        if push_e2e_ready() {
            out.push(FEATURE_PUSH_E2E);
            if push_e2e_v2_ready() {
                out.push(FEATURE_PUSH_E2E_V2);
            }
        }
        out.push(FEATURE_PUSH_CONTENT_AVAILABLE);
        out.push(FEATURE_PUSH_READ_HINTS);
    }
    if thread_read_ready() {
        out.push(FEATURE_THREAD_READ);
    }
    out.extend(homes_keys(homes_sync_ready(), k2_core::homes_sync::people_group_on()));
    if stash_sync_ready() {
        out.push(FEATURE_STASH_SYNC);
    }
    if k2_core::db::try_shared().is_some() {
        out.push(FEATURE_INBOX_CATCHUP);
        out.push(FEATURE_CATCHUP_UNCHANGED);
        out.push(FEATURE_INBOX_STREAM);
        out.push(FEATURE_HUB_VIEWING);
    }
    if thread_read_ready() {
        out.push(FEATURE_APP_THREAD_PARITY);
        out.push(FEATURE_APP_READ_STATE);
        out.push(FEATURE_GARDEN_PERSON_ROWS);
        out.push(FEATURE_AGENT_UNREAD_TICKETS);
        out.push(FEATURE_THREAD_READ_ALL);
    }
    out.push(FEATURE_THREAD_STREAM);
    out.push(FEATURE_THREAD_ACTIVITY_EAR);
    out.push(FEATURE_THREAD_ACTIVITY_ROOMS);
    out.push(FEATURE_THREAD_TYPING);
    out.push(FEATURE_WIDGET_ACTIVITY);
    out.push(FEATURE_THREAD_CONTEXT);
    out.push(FEATURE_APP_RESOURCES);
    // The Compute Garden (catalog v49): the garden-local `compute.nodes`.
    out.push(crate::compute_garden::FEATURE);
    out.push(FEATURE_LLM_ACCOUNT_FOR);
    // Speed pass P5: the usage refresh POST answers the saved numbers at
    // once (`refreshing`, then `subscription_usage_changed`).
    out.push(crate::subscription_usage::FEATURE_REFRESH_ASYNC);
    out.push(FEATURE_COMPANION_PAIRING);
    out.push(FEATURE_DEVICE_PAIR_CHECK);
    out.push(FEATURE_COMPANION_PASSWORD_TICKET);
    // 0.47.1: why a session ended, and a password sign-in as a phone.
    out.push(FEATURE_SESSION_END_REASON);
    out.push(FEATURE_LOGIN_AS_DEVICE);
    out.push(FEATURE_FILES_DOWNLOAD);
    // 0.46.9: resumable uploads, download tokens and the transfer door.
    out.push(crate::transfer_routes::FEATURE);
    // 0.46.11: Send feedback to K2 (`/cli/product-feedback/*`, the
    // `product_feedback_status` event). Clients hide the button without it.
    // A build with no feedback service (the brand file's `links.feedback`
    // is none) leaves them all out.
    if k2_core::product_feedback::has_service() {
        out.push(k2_core::product_feedback::FEATURE);
        // prd-feedback-screenshot-v1: the screenshot draft routes and
        // `send`'s `screenshot`. Clients hide Add screenshot without it.
        out.push(k2_core::product_feedback::SCREENSHOT_FEATURE);
        // product-feedback-replies-v1 (0.46.20): replies and statuses from
        // the makers, answering them, and `send`'s `follows`. Clients hide
        // the replies, the reply box and "Still happening" without it.
        out.push(k2_core::product_feedback::REPLIES_FEATURE);
    }
    if post_idempotency_ready() {
        out.push(FEATURE_POST_IDEMPOTENCY);
    }
    // 0.46.15: `idempotency_key` on msg, tray, thread ask and federated
    // sends (crate::send_once). The CLI asks again after no answer only
    // when this is here; without it, it sends once and says so.
    out.push(crate::send_once::FEATURE);
    // 0.46.16 (prd-postal-in-k2-v1 S0): the `/v1` door writes the Postal
    // label itself, so p5 sends the raw body (an older K2 gets p5's label).
    out.push(k2_core::postal::FEATURE_LABEL);
    // 0.46.17: `?icons=rev` on the workspace and project lists, and
    // `iconRev` + ETag / 304 on the icon routes (crate::project_icons).
    out.push(crate::project_icons::FEATURE);
    // Remote desktop (prd-remote-desktop-tab-v1 §5): whenever the routes
    // exist, so clients show + → Desktop (Beta) and the off card.
    out.push(crate::desktop::FEATURE);
    // Virtual desktops (prd-linux-virtual-desktop-v1 LD-16): Linux daemons
    // start a desktop on a server with no screen; clients show Set up,
    // Start and the picker only with this key. Never on macOS.
    if cfg!(target_os = "linux") {
        out.push(k2_core::desktop::VIRTUAL_FEATURE_KEY);
    }
    // Sew 0.9.0: App roles take `voice:record` (the pin's const, on since
    // K2 0.46.11). Before the switch-gated keys, so they stay at the tail.
    if k2_core::recording::in_apps() {
        out.push(FEATURE_VOICE_RECORD);
    }
    // DM calls on the voice BFF's session, as room joins (0.46.18): the
    // phone offers DM calls only on a server that lists it.
    out.push(crate::voice::dm_call::FEATURE_SESSION);
    // 0.46.19: the account server check and the served base (clients
    // follow the daemon's account server and its check).
    out.push(k2_core::connect_db::FEATURE);
    // 0.46.19 Jobs UI (prd-heartbeat-when-v1 S6): Members read jobs,
    // `scheduleText` on jobs and heartbeats, `show?runs=`, `stoppedBy`,
    // `slotAt`, `pausedAt`, `capped`, `canManage`, and `jobs_changed`. The
    // drawer's Jobs section and Settings → Jobs show only with it.
    out.push(FEATURE_JOBS_UI);
    // 0.47.6 (R1): the grid socket takes `{"action":"resync"}`.
    out.push(FEATURE_GRID_RESYNC);
    // K5 Admin Agents (prd-k5-admin-agent-v3 §6.3): only while the server
    // switch reads on (fail closed). Never in this build: the rules the
    // switch needs aren't present, so it always reads off.
    if k2_core::admin_agent::server_on() {
        out.push(ADMIN_AGENTS_FEATURE);
        out.push(ADMIN_AGENT_CARDS_FEATURE);
    }
    // Kessel's setup line: whenever the feature can be turned on here
    // (nothing gates it in 0.47.0), the switch off or on.
    if k2_core::admin_agent::prereqs::met() {
        out.push(ADMIN_AGENT_SETUP_FEATURE);
    }
    // Card tiers: the `cards=3` view (cardTier, cardKind, shownSha256,
    // cardFor, canAnswer; the admin-card stub for App users), served
    // whatever the tier switch says.
    out.push(k2_core::permission::CARDS_V3_FEATURE_KEY);
    // 0.46.20: every Agent-tab switch on /cli/agent-access/set, ON refused
    // from a phone, masterAllows on the row; and ON from a phone by a
    // signed approval the daemon verifies itself.
    out.push(crate::agent_access::FEATURE_WRITE);
    out.push(crate::agent_access::FEATURE_SIGNED_ON);
    // Permission cards (Beta, prd-agent-settings-cards-v1 §2.1, §10):
    // listed only while the global switch is on (setting or env; the
    // setting defaults on from 0.46.11, `permission_default`). Its flip
    // publishes a settings frame (`settings_routes::permission_cards_flipped`)
    // so connected clients re-read this list.
    if k2_core::permission::gate::server_on() {
        out.push(k2_core::permission::FEATURE_KEY);
    }
    // Card tiers (prd-permission-card-tiers-v1 §8.3): `card-tiers-v1` and
    // `cards-general-v1` follow their switches (each flip publishes a
    // settings frame, `card_tiers::sync`); `card-answers-v1` always.
    out.extend(crate::card_tiers::feature_keys());
    // Mobile dev (prd-mobile-dev-v1 M-A13, 0.46.6): `mobile-sim-v1` only
    // while at least one device lane can run here (probes cached at boot;
    // `/cli/sim/status` lists the lanes). Clients hide + → Mobile and ⌘⇧M
    // without it.
    if let Some(k) = crate::sim_routes::boot_status_key() {
        out.push(k);
    }
    // Voice rooms (preview): only while this daemon hosts rooms.
    if crate::voice::occupancy::hosts_rooms() {
        out.push(FEATURE_VOICE_ROOMS);
    }
    // People and channels on Home: on, Linux, Sew set up, K5 Space ready.
    if let Some(k) = crate::home_chat::boot_status_key() {
        out.push(k);
    }
    // Files in Home DMs and channels: wherever Home chat runs.
    if let Some(k) = crate::home_chat::attachments_boot_status_key() {
        out.push(k);
    }
    // Home chat phone pushes (prd-home-chat-pushes-v1): the owner's switch.
    if let Some(k) = crate::home_chat::push_boot_status_key() {
        out.push(k);
    }
    // App chat pushes (HC-25): the box switch, off by default.
    if crate::app_push::chat::box_enabled() {
        out.push(FEATURE_APP_CHAT_PUSH);
    }
    // Postal (Beta, prd-postal-in-k2-v1 S3): only while the owner's switch
    // is on; clients show the workspace Postal tab only then.
    if k2_core::postal::enabled() {
        out.push(k2_core::postal::FEATURE);
    }
    // Last on purpose: boot_status_views_integration pins it as the tail.
    out.push(FEATURE_BOOT_STATUS_VIEWS);
    out
}

/// PRD boot-status-ghost: `/boot-status` answers `view` (public | compat |
/// full) and `protocolMin`, reads a token (Bearer, `?token=`, cookie) for
/// the full body, and accepts `scope: "status"` keys. A client that sent a
/// token and sees this key with `view != "full"` knows its token was not
/// accepted (stale session), not that the daemon is old.
pub const FEATURE_BOOT_STATUS_VIEWS: &str = "boot-status-views-v1";
/// The Jobs UI's data (prd-heartbeat-when-v1 S6, 0.46.19).
pub const FEATURE_JOBS_UI: &str = "jobs-ui-v1";
/// The terminal grid socket (`/cli/sessions/grid`) answers
/// `{"action":"resync"}` with a fresh full snapshot for that connection
/// (plan-kessel-polish-windows-redraw-v2 §B.1, R1). A client refreshes
/// a live viewer in place only on a server that lists it; elsewhere it
/// reopens the socket as before.
pub const FEATURE_GRID_RESYNC: &str = "grid-resync-v1";
/// Voice rooms (prd-k2-voice-rooms-v1 §9.1, preview): listed only while
/// this Linux daemon hosts rooms (the preview on, the K2 Admin Space
/// ready, Pro, at least one room; `voice::occupancy::hosts_rooms`). The
/// client shows its headset button only for servers that list it.
pub const FEATURE_VOICE_ROOMS: &str = "voice-rooms-v1";
/// Sew 0.9.0 (recording in Apps): this K2 accepts `voice:record` in App
/// manifests and role lines (`k2_core::recording::in_apps`, flipped by the
/// pin slice). Settings → User Access offers "Record" only for a server
/// that lists it.
pub const FEATURE_VOICE_RECORD: &str = "app-voice-record-v1";
/// `me.events` and `me.get.chat`: an open App screen hears when its person's
/// access changes (`K2_ACCESS_HUB`, default on).
pub const FEATURE_LIVE_ACCESS: &str = "live-access-v1";
/// `k2 publish run --dev` (prd-publish-visibility-and-dev-mode-v1).
pub const FEATURE_PUBLISH_DEV: &str = "publish-dev-v1";
/// Who may open a published site: private, PIN or public, with
/// `/cli/publish/visibility|open|sessions` (prd-publish-visibility-and-dev-mode-v1).
pub const FEATURE_SITE_VISIBILITY: &str = "site-visibility-v1";

#[cfg(test)]
mod tests {
    use super::*;

    /// A widget manifest's `requires.features` names keys K2 knows
    /// (k2-core `KNOWN_FEATURES`); each zen one this daemon reports is in it.
    #[test]
    fn zen_feature_keys_are_known_to_the_widget_validator() {
        for f in features().into_iter().filter(|f| f.starts_with("zen-") || f.starts_with("thread-")) {
            assert!(k2_core::zen::widgets::KNOWN_FEATURES.contains(&f), "{f} missing from KNOWN_FEATURES");
        }
    }

    /// homes-people-group-v1 rides with homes-sync-v1, and only while the
    /// People group's switch is on.
    #[test]
    fn the_people_group_key_is_listed_only_while_its_switch_is_on() {
        assert_eq!(FEATURE_HOMES_PEOPLE_GROUP, "homes-people-group-v1");
        assert_eq!(homes_keys(true, true), vec!["homes-sync-v1", "homes-people-group-v1", "homes-projects-v1"]);
        assert_eq!(homes_keys(true, false), vec!["homes-sync-v1", "homes-projects-v1"], "switch off: not listed");
        assert!(homes_keys(false, true).is_empty(), "no Home sync tables: neither");
        assert!(homes_keys(false, false).is_empty());
    }

    /// The sandbox key follows `can_sandbox()`: absent on every build that
    /// can't run a sandbox, so no client offers one there (0.46.17).
    /// Feedback's two keys are there exactly when the build has a feedback
    /// service: the brand file's `links.feedback`, or the override. A
    /// brand with none (brand/xy) leaves both out.
    #[test]
    fn feedback_features_follow_the_feedback_service() {
        let _env = k2_core::test_env::lock();
        let _off = k2_core::test_env::EnvVar::remove(k2_core::product_feedback::ENDPOINT_ENV);
        let have = k2_core::product_feedback::DEFAULT_ENDPOINT.is_some();
        let f = features();
        assert_eq!(f.contains(&k2_core::product_feedback::FEATURE), have, "{f:?}");
        assert_eq!(f.contains(&k2_core::product_feedback::SCREENSHOT_FEATURE), have, "{f:?}");
        if k2_core::brand::BRAND_ID == "xy" {
            assert!(!have, "brand/xy has no feedback service");
        }
        let _on = k2_core::test_env::EnvVar::set(k2_core::product_feedback::ENDPOINT_ENV, "http://127.0.0.1:9");
        assert!(features().contains(&k2_core::product_feedback::FEATURE), "the override is a service");
    }

    #[test]
    fn sandbox_feature_listed_only_where_a_sandbox_can_run() {
        assert_eq!(features().contains(&FEATURE_SANDBOX_MICROVM), crate::v2_spawn::can_sandbox());
        assert_eq!(FEATURE_SANDBOX_MICROVM, "sandbox-microvm-v1");
    }

    #[test]
    fn features_report_spawn_attach_only_and_tickets_list_all() {
        // The harness hook is never set in unit tests.
        assert!(attach_only_supported());
        // `thread-push-v1` is on only once the DB (with migration 0157) is
        // up: before init it is absent, after it present.
        let _ = k2_core::db::shared();
        // `mobile-sim-v1` follows the process-wide sim lane registry and the
        // manager's probe cache, which the sim tests fill with a fake lane:
        // hold their lock and start from no lanes (soak 2026-10-27, shuffled
        // seeds 3, 5 and 6), then check the key both ways.
        let _sim = crate::sim_routes::sim_test_lock();
        crate::sim_routes::clear_lanes_for_tests();
        // Permission cards and card tiers follow process-wide switches that
        // other tests (and the daemon's boot default) flip: read them with
        // the list, and expect exactly what they say.
        let cards_on = k2_core::permission::gate::server_on();
        let tier_keys = crate::card_tiers::feature_keys();
        // So do the keys after `docs-cores-v1`: the Board preview switch,
        // the microVM probe, and the live docs runtime, which the first
        // docs test in this binary starts and a hand-off test releases
        // (nightly soak, shuffled k2-daemon seed 2, 12-15: docs-md-v1 and
        // docs-live-v1 in the list). Read them on both sides of the lists;
        // a change between the reads is another test's, so look again.
        let after_cores = || {
            (
                k2_core::board_preview::enabled(),
                crate::v2_spawn::can_sandbox(),
                crate::docs::live_ready(),
                crate::docs::live_ready() && crate::docs::export_worker::ready(),
            )
        };
        let (gates, without_lanes, with_a_lane) = (0..50)
            .find_map(|_| {
                let gates = after_cores();
                let without_lanes = features();
                k2_core::sim::register_lane(std::sync::Arc::new(k2_core::sim::fake::FakeLane::new(k2_core::sim::LaneKind::Android)));
                k2_core::sim::manager::manager().refresh_probes();
                let with_a_lane = features();
                crate::sim_routes::clear_lanes_for_tests();
                (after_cores() == gates).then_some((gates, without_lanes, with_a_lane))
            })
            .expect("the docs runtime and the switches held still for one look in 50");
        let mut want_with_a_lane = without_lanes.clone();
        want_with_a_lane.insert(want_with_a_lane.len() - 1, k2_core::sim::BOOT_STATUS_KEY);
        assert_eq!(with_a_lane, want_with_a_lane, "a usable lane adds mobile-sim-v1 just before the tail");
        assert_eq!(k2_core::sim::BOOT_STATUS_KEY, "mobile-sim-v1");
        let mut want: Vec<&str> = vec![
                "spawn-attach-only",
                // 0.47.5: a client label's v2/spawn answers its sidecar's
                // `agentName`, `address` and `label` (the Companion's key).
                "sidecarSpawnAddress",
                "tickets-list-all",
                "tickets-badge-me",
                "tickets-list-me",
                "ticket-attachments-v1",
                "ticket-thread-v1",
                "project-chat-thread-v1",
                "zen-v1",
                "zen-gardens-v1",
                "zen-chrome-v1",
                "zen-widgets-v1",
                "zen-lib-v1",
                "zen-sync-v1",
                "zen-garden-lock-v1",
                "thread-latest",
                "thread-widget-origin",
                "home-avatars-v1",
                "daemon-activity",
                "thread-address-stable",
                "sources-v1",
                "garden-data-v1",
                "garden-blobs-v1",
                "zen-files-v1",
                "garden-history-v1",
                // 0.46.7 Workbench (catalog v40): work.list, git.*, compute.jobs,
                // git.note and the sheet-gated start / land / settle; GET
                // /cli/workbench/agents (sidecars in the Garden reach).
                "workbench-v1",
                "projects-etag",
                "gardens-remote-v1",
                "voice-chat-role-v1",
                "grokbots-v1",
                "app-api-v1",
                "guests-rooms-v1",
                "room-members-v1",
                "app-self-v1",
                "files-path-scope-v1",
                "thread-attachments-v1",
                "thread-images-v1",
                "thread-delta-v1",
                "thread-message-delete-v1",
                "thread-system-notice-v1",
                "thread-delivery-state-v1",
                "thread-author-agent-v1",
                "thread-reply-to-v1",
                "link-preview-v1",
                "project-chat-paging-v1",
                "app-project-chat-v1",
                "app-mobile-access-v1",
                "app-wallet-v1",
                "custom-app-push-v1",
                "app-push-viewing-v1",
                "app-status-v1",
                "capabilities-v1",
                "app-phone-pairing-v1",
                "app-user-profile-v1",
                "app-account-deletion-v1",
                "app-client-logs-v1",
                "email-notifications-v1",
                "app-chat-v1",
                "app-chat-space-v1",
                "app-recordings-v1",
                "app-hosted-sign-in-v1",
                "app-sign-in-door-status-v1",
                "live-access-v1",
                "activity-live-busy",
                "publish-dev-v1",
                "site-visibility-v1",
                "docs-cores-v1",
                "thread-push-v1",
                "push-previews-v1",
                "push-e2e-v1",
                "push-e2e-v2",
                "push-content-available-v1",
                "push-read-hints-v1",
                "thread-read-v1",
                "homes-sync-v1",
                // 0.46.16: the People group, while its switch is on (default).
                "homes-people-group-v1",
                // 0.47.5: projects added to Home (0349).
                "homes-projects-v1",
                "stash-sync-v1",
                "inbox-catchup-v1",
                "catchup-unchanged-v1",
                "inbox-stream-v1",
                "hub-viewing-v1",
                "app-thread-parity-v1",
                "app-read-state-v1",
                "garden-person-rows-v1",
                "agent-unread-tickets-v1",
                "thread-read-all-v1",
                "thread-stream-v1",
                "thread-activity-ear-v1",
                "thread-activity-rooms-v1",
                "thread-typing-v1",
                "widget-activity-v1",
                "thread-context-v1",
                "app-resources-v1",
                "compute-nodes-v1",
                "llm-account-for-v1",
                "usage-refresh-async",
                "companion-pairing-v1",
                // 0.46.20: a phone paired without the check, and Keep.
                "device-pair-check-v1",
                "companion-password-ticket-v1",
                // 0.47.1: why a session ended; a password sign-in as a phone.
                "session-end-reason-v1",
                "login-as-device-v1",
                "files-download-v1",
                "transfers-v1",
                "product-feedback-v1",
                "product-feedback-screenshot-v1",
                "product-feedback-replies-v1",
                "post-idempotency-v1",
                "send-once",
                "postal-label",
                "project-icons-rev-v1",
                "remote-desktop-v1",
                // Sew 0.9.0's pin: voice:record in App roles.
                "app-voice-record-v1",
                // 0.46.18: DM calls on the voice BFF's session.
                "dm-call-voice-session-v1",
                // 0.46.19: the account server check.
                "connect-db-guard-v1",
                // 0.46.19: the Jobs UI's data.
                "jobs-ui-v1",
                // 0.47.6: the grid socket's viewer refresh.
                "grid-resync-v1",
                // 0.47.0: Kessel's admin-agent setup line (nothing gates it).
                "admin-agent-setup-v1",
                // Card tiers: the cards=3 view, whatever the tier switch says.
                "cards-v3",
                // 0.46.20: the Agent tab's switches from every door, ON from a phone.
                "agent-access-write-v1",
                "agent-access-signed-on-v1",
                "boot-status-views-v1"
            ];
        // Virtual desktops (prd-linux-virtual-desktop-v1 LD-16): Linux only,
        // right after remote-desktop-v1.
        if cfg!(target_os = "linux") {
            let at = want.iter().position(|f| *f == "remote-desktop-v1").expect("remote-desktop-v1") + 1;
            want.insert(at, k2_core::desktop::VIRTUAL_FEATURE_KEY);
        }
        let mut at = want.iter().position(|f| *f == "docs-cores-v1").expect("docs-cores-v1") + 1;
        let (board, sandbox, docs_live, docs_export) = gates;
        for (on, key) in [
            (board, FEATURE_BOARD_FILE),
            (sandbox, FEATURE_SANDBOX_MICROVM),
            (docs_live, FEATURE_DOCS_MD),
            (docs_live, FEATURE_DOCS_LIVE),
            (docs_export, FEATURE_DOCS_EXPORT),
        ] {
            if on {
                want.insert(at, key);
                at += 1;
            }
        }
        // The cards keys, when their switches read on, right after the
        // Agent tab's two (before the tail).
        let mut at = want.iter().position(|f| *f == "agent-access-signed-on-v1").expect("agent-access-signed-on-v1") + 1;
        if cards_on {
            want.insert(at, k2_core::permission::FEATURE_KEY);
            at += 1;
        }
        for k in tier_keys {
            want.insert(at, k);
            at += 1;
        }
        assert_eq!(without_lanes, want);
    }

    // A private BootState, never the daemon's: the process-wide one is
    // shared with every in-process HTTP test (the test daemon harness sets
    // it ready, and the dispatcher 503s while it is not), so flipping it
    // here raced them in both directions.
    #[test]
    fn phase_transitions_and_detail_round_trip() {
        let boot = BootState::new();
        // Default before any boot call.
        assert_eq!(boot.phase_str(), "starting");
        assert!(!boot.is_ready());

        boot.set_migrating("Applying updates…");
        assert_eq!(boot.phase_str(), "migrating");
        assert!(!boot.is_ready());
        assert_eq!(boot.detail(), "Applying updates…");

        boot.set_detail("12/64 workspaces");
        assert_eq!(boot.detail(), "12/64 workspaces");
        assert!(!boot.is_ready(), "detail update must not flip readiness");

        boot.set_ready();
        assert_eq!(boot.phase_str(), "ready");
        assert!(boot.is_ready());
        assert_eq!(boot.detail(), "", "set_ready clears the detail");

        boot.set_error("migration 12 failed");
        assert_eq!(boot.phase_str(), "error");
        assert!(!boot.is_ready(), "an error is not ready");
        assert_eq!(boot.detail(), "migration 12 failed");
    }

    #[test]
    fn protocol_is_stable() {
        // Guards against an accidental bump — protocol changes are a
        // deliberate, breaking-contract decision.
        assert_eq!(PROTOCOL, 1);
        assert_eq!(PROTOCOL_MIN, 1);
        assert!(PROTOCOL_MIN <= PROTOCOL);
    }

    /// PRD boot-status-ghost §2.1: loopback is always full; elsewhere the
    /// owner token is full and no / an empty / a junk token gets the
    /// configured public view. (Sessions, passports and keys need the
    /// stores; `tests/it_sessions/boot_status_views_integration.rs` covers each.)
    #[test]
    fn view_for_table_without_stores() {
        use crate::routes::dispatcher::Ingress;
        use k2_core::app_settings::BootStatusPublic::{Compat, Ghost};
        const OWNER: &str = "owner-token-unit";
        for mode in [Compat, Ghost] {
            let stranger = if mode == Compat { View::Compat } else { View::Public };
            for tok in [None, Some(""), Some("junk"), Some("owner-token-unit-but-longer")] {
                assert_eq!(view_for(Ingress::Loopback, tok, OWNER, mode), View::Full, "loopback {tok:?}");
                for ing in [Ingress::Lan, Ingress::TUNNEL_UPSTREAM, Ingress::TUNNEL_DAEMON_TLS, Ingress::App] {
                    assert_eq!(view_for(ing, tok, OWNER, mode), stranger, "{ing:?} {tok:?} {mode:?}");
                }
            }
            for ing in [Ingress::Lan, Ingress::TUNNEL_UPSTREAM, Ingress::TUNNEL_DAEMON_TLS, Ingress::App] {
                assert_eq!(view_for(ing, Some(OWNER), OWNER, mode), View::Full, "{ing:?} owner");
                assert_eq!(view_for(ing, Some(" owner-token-unit "), OWNER, mode), View::Full, "trimmed");
            }
        }
        // An agent passport earns the full body without the restart details
        // that name other sessions (0.46.17); its wire name is still `full`.
        // (Minting writes the passport store: a temp home.)
        let _home = crate::test_support::TempHome::new();
        let pass = crate::session_token::mint_session_token(
            &k2_core::session::SessionId::new(),
            "pane",
            crate::session_token::HookPrincipal { workspace_uuid: "ws".into(), agent_address: "agent-a".into() },
            crate::session_token::CredMode::ApiKey,
            crate::session_token::Provider::Anthropic,
        );
        for ing in [Ingress::Lan, Ingress::TUNNEL_UPSTREAM, Ingress::TUNNEL_DAEMON_TLS, Ingress::App] {
            assert_eq!(view_for(ing, Some(&pass), OWNER, Compat), View::FullNoRestartDetail, "{ing:?} passport");
        }
        assert_eq!(View::FullNoRestartDetail.as_wire(), "full");
        assert!(is_session_shaped(&"0a".repeat(32)));
        assert!(!is_session_shaped(&"0A".repeat(32)), "uppercase is not a session");
        assert!(!is_session_shaped(&"0a".repeat(31)));
    }

    /// 0.47.1: a signed-out phone learns the two sign-in keys from
    /// `signInFeatures`, never `features`: a shipped phone (4.3.3, 5.0.0)
    /// keeps its previous list only when the public view has no `features`,
    /// and would take two keys there as the server's whole list. The compat
    /// view's `features` is unchanged (the whole list); the full view lists
    /// both keys in `features`. A reader of the old shape parses the new
    /// body, and a reader of the new shape parses an old server's body as
    /// "no sign-in features".
    #[test]
    fn the_public_view_lists_exactly_the_two_sign_in_features() {
        let s = k2_core::app_settings::AppSettings::default();
        let public: serde_json::Value = serde_json::from_str(&body_for(View::Public, &s)).expect("public json");
        assert!(public.get("features").is_none(), "no features on the public view: {public}");
        assert_eq!(public["signInFeatures"], serde_json::json!(["session-end-reason-v1", "login-as-device-v1"]), "{public}");
        let all = features();
        for k in SIGN_IN_FEATURES {
            assert!(all.contains(&k), "{k} is in the full list too");
        }
        let full: serde_json::Value = serde_json::from_str(&body_for(View::Full, &s)).expect("full json");
        let full_list: Vec<&str> = full["features"].as_array().expect("full features").iter().filter_map(|v| v.as_str()).collect();
        assert!(full_list.contains(&"session-end-reason-v1") && full_list.contains(&"login-as-device-v1"), "{full_list:?}");
        let compat: serde_json::Value = serde_json::from_str(&body_for(View::Compat, &s)).expect("compat json");
        let compat_list: Vec<&str> = compat["features"].as_array().expect("compat features").iter().filter_map(|v| v.as_str()).collect();
        assert_eq!(compat_list, all, "the compat view keeps the whole list");
        assert_eq!(compat["signInFeatures"], serde_json::json!(["session-end-reason-v1", "login-as-device-v1"]), "{compat}");

        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        #[allow(dead_code)]
        struct OldPhoneView {
            view: String,
            phase: String,
            protocol: u32,
            protocol_min: u32,
            instance_id: String,
        }
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        #[allow(dead_code)]
        struct NewPhoneView {
            view: String,
            phase: String,
            protocol: u32,
            protocol_min: u32,
            instance_id: String,
            #[serde(default)]
            sign_in_features: Vec<String>,
        }
        let new_body = body_for(View::Public, &s);
        let old: OldPhoneView = serde_json::from_str(&new_body).expect("an old reader parses the new public body");
        assert_eq!(old.view, "public");
        let old_body = r#"{"view":"public","phase":"ready","protocol":1,"protocolMin":1,"instanceId":"abc"}"#;
        let read: NewPhoneView = serde_json::from_str(old_body).expect("a new reader parses an old public body");
        assert!(read.sign_in_features.is_empty(), "an old server advertises nothing");
        let read: NewPhoneView = serde_json::from_str(&new_body).expect("new body");
        assert_eq!(read.sign_in_features, vec!["session-end-reason-v1", "login-as-device-v1"]);
    }

    /// The exact public bytes and the compat key order (§2.2), whatever
    /// serde_json's map features are.
    #[test]
    fn public_and_compat_bodies_have_the_exact_shape() {
        let s = k2_core::app_settings::AppSettings::default();
        let public = body_for(View::Public, &s);
        assert_eq!(
            public,
            format!(
                r#"{{"view":"public","phase":"{}","protocol":1,"protocolMin":1,"instanceId":"{}","signInFeatures":["session-end-reason-v1","login-as-device-v1"]}}"#,
                phase_str(),
                instance_id()
            )
        );
        let compat: serde_json::Value = serde_json::from_str(&body_for(View::Compat, &s)).unwrap();
        let raw = body_for(View::Compat, &s);
        let order: Vec<usize> = [
            "\"view\"", "\"phase\"", "\"protocol\"", "\"protocolMin\"", "\"instanceId\"", "\"version\"",
            "\"features\"", "\"serverId\"", "\"publicHost\"", "\"airgap\"", "\"signInFeatures\"",
        ]
        .iter()
        .map(|k| raw.find(k).unwrap_or_else(|| panic!("{k} missing from {raw}")))
        .collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "compat key order: {raw}");
        // 0.47.1: the ten keys before it, plus `signInFeatures`.
        assert_eq!(compat.as_object().unwrap().len(), 11, "{raw}");
        assert_eq!(compat["airgap"].as_object().unwrap().len(), 1, "only airgap.enabled: {raw}");
        assert_eq!(compat["version"], env!("CARGO_PKG_VERSION"));

        let full: serde_json::Value = serde_json::from_str(&body_for(View::Full, &s)).unwrap();
        assert_eq!(full["view"], "full");
        assert_eq!(full["protocolMin"], PROTOCOL_MIN);
        for k in [
            "version", "protocol", "phase", "detail", "instanceId", "serverId", "publicHost", "features",
            "installKind", "webClient", "scopedHooks", "agentIsolation", "ops", "api", "airgap", "listen", "connectLogin", "homeDb",
            "rootHelper", "productName", "cliName", "hostedZones",
        ] {
            assert!(full.get(k).is_some(), "full keeps {k}");
        }
        // Row I6: no unknown migrations, no key (the body is as before).
        assert!(full.get("unknownMigrations").is_none(), "{full}");
        // The names come from the brand module, on the full view only (the
        // public and compat shapes above are exact).
        assert_eq!(full["productName"], k2_core::brand::PRODUCT_NAME);
        assert_eq!(full["cliName"], k2_core::brand::CLI_NAME);
        assert_eq!(full["hostedZones"], serde_json::json!(k2_core::brand::HOSTED_ZONES));
        // Our two brands' zones, pinned (k2-client brand.rs holds the rule).
        match k2_core::brand::BRAND_ID {
            "k2" => assert_eq!(full["hostedZones"], serde_json::json!(["k2.dev"])),
            "k5" => assert_eq!(full["hostedZones"], serde_json::json!(["k5.dev"])),
            _ => {}
        }
        for k in ["productName", "cliName", "hostedZones"] {
            assert!(!raw.contains(k), "compat has no {k}: {raw}");
            assert!(!public.contains(k), "public has no {k}: {public}");
        }
        // The root helper rides the full view only: an object on Linux,
        // null elsewhere.
        assert_eq!(full["rootHelper"].is_object(), cfg!(target_os = "linux"), "{}", full["rootHelper"]);
        assert_eq!(full["rootHelper"].is_null(), !cfg!(target_os = "linux"), "{}", full["rootHelper"]);
        assert!(!raw.contains("rootHelper"), "compat has no rootHelper: {raw}");
        assert!(!public.contains("rootHelper"), "public has no rootHelper: {public}");
        // The k5 CLI's usage counts ride the full view only.
        for k in ["fallthrough", "wouldRefuse", "ownerFromDisk"] {
            assert!(full["cliUsage"].get(k).is_some(), "full cliUsage has {k}: {}", full["cliUsage"]);
        }
        assert!(!raw.contains("cliUsage"), "compat has no cliUsage: {raw}");
        assert!(!public.contains("cliUsage"), "public has no cliUsage: {public}");
        // 0.46.19: the account server and where it came from, full view
        // only (an owner's override is not for strangers).
        let db = &full["connectDb"];
        assert!(db["url"].as_str().is_some_and(|u| u.starts_with("http")), "{db}");
        assert!(matches!(db["source"].as_str(), Some("env" | "setting" | "served" | "default")), "{db}");
        assert!(matches!(db["kind"].as_str(), Some("override" | "served" | "default")), "{db}");
        assert!(db["guardRequired"].is_boolean(), "{db}");
        assert!(!raw.contains("connectDb"), "compat has no connectDb: {raw}");
        assert!(!public.contains("connectDb"), "public has no connectDb: {public}");
        assert_eq!(full["webClient"]["enabled"], s.web_client_enabled);
        assert_eq!(full["connectLogin"]["ingress"], "edge");
    }

    /// B-8: `startedAt` is on both full views (RFC 3339, UTC, `Z`), the
    /// same on every read in this process (set once at start), and never
    /// on the Public or Compat bodies.
    #[test]
    fn started_at_is_set_once_and_only_on_the_full_views() {
        let s = k2_core::app_settings::AppSettings::default();
        let first = started_at();
        assert!(first.ends_with('Z'), "UTC with Z: {first}");
        let parsed = chrono::DateTime::parse_from_rfc3339(first).unwrap_or_else(|e| panic!("{first}: {e}"));
        assert_eq!(parsed.offset().local_minus_utc(), 0, "{first}");
        assert!(parsed.timestamp_millis() <= chrono::Utc::now().timestamp_millis(), "not in the future: {first}");
        std::thread::sleep(std::time::Duration::from_millis(5));
        for view in [View::Full, View::FullNoRestartDetail] {
            let body: serde_json::Value = serde_json::from_str(&body_for(view, &s)).unwrap();
            assert_eq!(body["startedAt"].as_str(), Some(first), "{view:?} carries the start time, unchanged");
        }
        assert_eq!(started_at(), first, "set once: a later read is the same time");
        for view in [View::Public, View::Compat] {
            let raw = body_for(view, &s);
            assert!(!raw.contains("startedAt"), "{view:?} has no startedAt: {raw}");
        }
    }

    #[test]
    fn ping_hides_the_version_only_from_ghost_strangers() {
        assert_eq!(ping_body(View::Public), "k2-daemon");
        assert!(!ping_body(View::Public).contains(env!("CARGO_PKG_VERSION")));
        assert_eq!(ping_body(View::Compat), crate::BANNER);
        assert_eq!(ping_body(View::Full), crate::BANNER);
    }

    #[test]
    fn instance_id_is_16_lowercase_hex_and_stable_within_process() {
        let first = instance_id();
        // Shape contract (0.40.48): exactly 16 lowercase hex chars.
        // Clients compare it opaquely, but the shape is asserted so a
        // future format drift is a deliberate decision, not an accident.
        assert_eq!(
            first.len(),
            16,
            "instance id must be exactly 16 chars; got {first:?}"
        );
        assert!(
            first.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')),
            "instance id must be lowercase hex only; got {first:?}"
        );
        // Stable for the life of the process — repeated reads return the
        // SAME id (same pointer, even: it's a OnceLock'd &'static str).
        let second = instance_id();
        assert_eq!(first, second, "instance id must not change within a process");
        assert!(
            std::ptr::eq(first, second),
            "instance id must be minted exactly once per process"
        );
    }

    #[test]
    fn classify_install_kind_detects_bundled_app() {
        use std::path::Path;
        assert_eq!(
            classify_install_kind(Some(Path::new(
                "/Applications/K2SO.app/Contents/MacOS/k2so-daemon"
            ))),
            "bundled-app"
        );
        // Bundle name doesn't matter — any `.app/Contents/` nesting counts.
        assert_eq!(
            classify_install_kind(Some(Path::new(
                "/Users/x/Build/K2 by Alakazam Labs.app/Contents/Resources/k2so-daemon"
            ))),
            "bundled-app"
        );
        // 0.43.2: the daemon runs from the nested helper app. Still
        // bundled-app, so updates stay on the app updater (Shape A).
        assert_eq!(
            classify_install_kind(Some(Path::new(
                "/Applications/K2.app/Contents/Helpers/K2 Daemon.app/Contents/MacOS/k2-daemon"
            ))),
            "bundled-app"
        );
    }

    #[test]
    fn classify_install_kind_detects_standalone() {
        use std::path::Path;
        assert_eq!(
            classify_install_kind(Some(Path::new("/usr/local/bin/k2so-daemon"))),
            "standalone"
        );
        assert_eq!(
            classify_install_kind(Some(Path::new("/home/u/.k2so/bin/k2so-daemon"))),
            "standalone"
        );
    }

    /// Windows: the installer's daemon sits beside `k2.exe` and updates
    /// through the app (bundled-app); a daemon on its own stays standalone.
    #[cfg(windows)]
    #[test]
    fn classify_install_kind_reads_a_windows_app_install() {
        let dir = k2_core::test_env::unique_temp_path("install-kind");
        std::fs::create_dir_all(&dir).expect("dir");
        let daemon = dir.join("k2-daemon.exe");
        std::fs::write(&daemon, b"").expect("daemon");
        assert_eq!(classify_install_kind(Some(&daemon)), "standalone", "no app beside it");
        std::fs::write(dir.join("k2.exe"), b"").expect("app");
        assert_eq!(classify_install_kind(Some(&daemon)), "bundled-app", "beside the app");
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn classify_install_kind_detects_package_installs() {
        use std::path::Path;
        for p in [
            "/usr/bin/k2-daemon",
            "/usr/lib/k2/k2-daemon",
            "/usr/sbin/k2-daemon",
            "/nix/store/abc123-k2-0.46.3/bin/k2-daemon",
        ] {
            assert_eq!(classify_install_kind(Some(Path::new(p))), "package", "{p}");
        }
        // Standalone installs stay standalone.
        for p in [
            "/usr/local/bin/k2-daemon",
            "/home/k2/.local/bin/k2-daemon",
            "/opt/k2/k2-daemon",
            "/usrx/bin/k2-daemon",
        ] {
            assert_eq!(classify_install_kind(Some(Path::new(p))), "standalone", "{p}");
        }
    }

    #[test]
    fn classify_install_kind_unknown_when_unresolved() {
        assert_eq!(classify_install_kind(None), "unknown");
    }
}
