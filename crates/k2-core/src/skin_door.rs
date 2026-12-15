//! Skin front door — Caddy path-filter (Vein 2) + nested `skin.<sub>`.
//!
//! Pure Caddyfile renderer plus apply orchestration (write config, supervise
//! Caddy, register the reserved nested label). The daemon HTTP listener stays
//! on loopback; this never sets `K2_LISTEN=lan`.
//!
//! One Caddy child. Box :443 is a Host table (Skin Direct + mail), never a
//! catch-all skin allowlist. Connect nested stays HTTP on 127.0.0.1:38472
//! (TLS at the edge / frpc). Caddy is the daemon child — not user `stalwart`,
//! no Stalwart CAP_NET_BIND.

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::frame_policy::FramePolicy;
use crate::skin::{self, SkinFrontDoor};
use crate::brand::CLI_NAME;

/// Loopback listen for nested Internal + localhost. Not 38471 (air-gap), not 443.
/// 38472 plus the brand's `machine.port_offset` (0 in brand/k2), so a
/// side-by-side build's Caddy never takes the installed app's port.
pub const LOOPBACK_PORT: u16 = 38472 + crate::brand::machine::PORT_OFFSET;

/// Nested label reserved for the Skin door (`https://skin.<sub>.k2.dev`).
///
/// This is the door's OWN label: `register_nested` creates/points it on
/// the control plane directly with the box's tunnel token, so the user
/// publish/subdomain refusal (`skin::RESERVED_NESTED_LABELS`) never applies
/// to it. A future Sew door registers `skin::MEET_NESTED_LABEL` /
/// `skin::CHAT_NESTED_LABEL` the same box-level way, never through the
/// user publish routes.
pub const NESTED_LABEL: &str = skin::RESERVED_NESTED_LABEL;

/// Shown when Connect has no public URL yet.
pub const CONNECT_URL_STUB: &str = "https://skin.<sub>.k2.dev";

pub const PATH_FILTER_ERROR: &str = "skin front door does not proxy this path";

pub const CADDY_MISSING: &str = "caddy_missing: the Skin front door needs Caddy on PATH. \
Install: brew install caddy (macOS) or sudo apt install caddy (Debian/Ubuntu). \
Do not bind k2-daemon to the world (never K2_LISTEN=lan).";

const DIRECT_443_FALLBACK_HINT: &str = "Could not bind :443 (need root/CAP_NET_BIND_SERVICE). \
Skin Direct is listening on 0.0.0.0:38472. DNS has no port; production Direct wants 443. \
Mail stays on 127.0.0.1:8443 — never on 38472. Do not bind k2-daemon to the world.";

const DIRECT_80_HINT: &str = "Could not bind :80 (need root/CAP_NET_BIND_SERVICE). \
HTTP-01 ACME needs :80; Caddy is still claiming :443. Direct Host is :443 only until :80 is free.";

const MAIL_TLS_ALPN_BLOCKS_DIRECT: &str = "mail already binds :443 via tls-alpn. \
Disable mail tls-alpn / re-enable mail after Caddy owns 443. Direct apply will not silent-steal :443.";

const NO_PUBLIC_NESTED_HINT: &str = "No public nested URL (air-gap or no Connect token). \
Loopback Caddy is up at 127.0.0.1:38472. Operator <sub>.k2.dev stays the kingdom door.";

pub const UNKNOWN_HOST_ERROR: &str = "unknown host";

/// Stalwart HTTPS upstream for the mail Host (http-01 / dns-01). Not SMTP.
pub const MAIL_HTTPS_UPSTREAM: &str = "127.0.0.1:8443";

// ── Types ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CaddyStatus {
    pub running: bool,
    pub pid: Option<u32>,
    pub binary: Option<String>,
    pub config_path: String,
    pub missing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NestedStatus {
    pub label: String,
    pub host: Option<String>,
    pub target: Option<String>,
    pub registered: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkinFrontDoorStatus {
    pub mode: String,
    pub url: Option<String>,
    pub hint: Option<String>,
    pub connect_url: String,
    pub listen: String,
    pub ui_port: Option<u16>,
    pub applied: bool,
    pub caddy: CaddyStatus,
    pub nested: NestedStatus,
    pub error: Option<String>,
}

/// Inputs for the pure Caddyfile renderer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CaddyfileSpec {
    pub daemon_port: u16,
    pub loopback_port: u16,
    /// Extra bind. `None` = connect (loopback only). `:443` = Host table.
    /// `0.0.0.0:38472` = Direct fallback (no mail Host on that bind).
    pub extra_listen: Option<String>,
    pub ui_port: Option<u16>,
    /// Skin Direct Host (hostname only). Box Caddy, not Connect `*.k2.dev`.
    pub skin_host: Option<String>,
    /// Mail Host from `mail_server.hostname`. Reverse-proxied to :8443.
    pub mail_host: Option<String>,
    /// Also bind :80 on Host sites so Caddy HTTP-01 can work.
    pub bind_http80: bool,
    /// front443 (0.46.1): the box's :443 is the daemon's SNI front, so the
    /// Host sites serve HTTPS on `127.0.0.1:<port>` behind it
    /// ([`crate::front443::CADDY_FRONT_PORT`]); TLS-ALPN-01 passes through
    /// the front untouched. `None` = Caddy claims :443 itself (or not at all).
    pub front_port: Option<u16>,
    /// With `front_port`: read the front's PROXY v2 header (Caddy ≥ 2.7's
    /// `proxy_protocol` listener wrapper, loopback only), so Caddy sees the
    /// real client address. Ubuntu/Debian's Caddy 2.6.2 has no wrapper:
    /// then the front sends none and Caddy sees 127.0.0.1.
    pub proxy_protocol: bool,
}

struct LiveCaddy {
    child: Child,
    pid: u32,
    binary: PathBuf,
    listen: String,
    nested: NestedStatus,
    /// front443: the Host names this Caddy serves behind the front, and
    /// whether it reads the front's PROXY header.
    front: Option<FrontCaddy>,
}

/// What the front routes to this Caddy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontCaddy {
    pub port: u16,
    pub hosts: Vec<String>,
    pub proxy_protocol: bool,
}

fn live() -> &'static Mutex<Option<LiveCaddy>> {
    static LIVE: OnceLock<Mutex<Option<LiveCaddy>>> = OnceLock::new();
    LIVE.get_or_init(|| Mutex::new(None))
}

// ── Paths ────────────────────────────────────────────────────────────

pub fn skin_dir() -> PathBuf {
    crate::paths::k2_home().join("skin")
}

pub fn caddyfile_path() -> PathBuf {
    skin_dir().join("Caddyfile")
}

pub fn caddy_pid_path() -> PathBuf {
    skin_dir().join("caddy.pid")
}

pub fn caddy_log_path() -> PathBuf {
    skin_dir().join("caddy.log")
}

fn ensure_skin_dir() -> Result<PathBuf, String> {
    let dir = skin_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

// ── Pure renderer ────────────────────────────────────────────────────

/// Render a Caddyfile that reverse-proxies Thread + overlay + boot-status
/// to the daemon on loopback (and, when `ui_port` is set, `/` + SPA prefixes
/// `/assets*` `/_next*` `/app*` to that port — never `/*`), and **403s
/// everything else** (especially grid, PTY, login, `/v1`). Never copies the
/// air-gap whole-daemon proxy.
///
/// Loopback `http://127.0.0.1:{loopback}` is always HTTP (`http://` prefix;
/// `auto_https off` globally when there are no :443 Host sites). Direct Host
/// and mail Host are named sites on :443 — unknown Host 403s, never the
/// skin allowlist. Mail is never attached to the 38472 fallback bind.
pub fn render_caddyfile(spec: &CaddyfileSpec) -> String {
    let daemon = format!("127.0.0.1:{}", spec.daemon_port);
    let claiming_443 = extra_is_443(spec.extra_listen.as_deref());
    let fallback = extra_is_all_ifaces(spec.extra_listen.as_deref());
    let skin_host = spec.skin_host.as_deref().and_then(host_from_front_door_url);
    let mail_host = spec
        .mail_host
        .as_deref()
        .and_then(host_from_front_door_url)
        .filter(|h| skin_host.as_ref() != Some(h));
    let behind_front = spec.front_port.filter(|_| !claiming_443);
    let https_hosts = (claiming_443 || behind_front.is_some()) && (skin_host.is_some() || mail_host.is_some());

    let mut out = String::new();
    out.push_str("{\n");
    out.push_str("\tadmin off\n");
    if !https_hosts {
        out.push_str("\tauto_https off\n");
    }
    if let (Some(port), true) = (behind_front, https_hosts) {
        // HTTPS (and TLS-ALPN-01 answers) on the loopback port the front
        // splices to; no :80 redirect server unless :80 can be bound.
        out.push_str(&format!("\thttps_port {port}\n"));
        if !spec.bind_http80 {
            out.push_str("\tauto_https disable_redirects\n");
        }
        if spec.proxy_protocol {
            // Scoped to the front's server: the 38472 path filter (frpc,
            // the daemon) never takes a PROXY header.
            out.push_str(&format!("\tservers 127.0.0.1:{port} {{\n"));
            out.push_str("\t\tlistener_wrappers {\n");
            out.push_str("\t\t\tproxy_protocol {\n");
            out.push_str("\t\t\t\ttimeout 5s\n");
            out.push_str("\t\t\t\tallow 127.0.0.1/32 ::1/128\n");
            out.push_str("\t\t\t}\n");
            out.push_str("\t\t\ttls\n");
            out.push_str("\t\t}\n");
            out.push_str("\t}\n");
        }
    }
    out.push_str("}\n\n");

    if fallback {
        out.push_str("http://0.0.0.0:");
        out.push_str(&spec.loopback_port.to_string());
        push_path_filter_site(&mut out, &daemon, spec.ui_port);
    } else {
        out.push_str("http://127.0.0.1:");
        out.push_str(&spec.loopback_port.to_string());
        push_path_filter_site(&mut out, &daemon, spec.ui_port);
    }

    if claiming_443 {
        if let Some(host) = skin_host.as_deref() {
            out.push('\n');
            out.push_str(&host_site_address(host, spec.bind_http80));
            push_path_filter_site(&mut out, &daemon, spec.ui_port);
        }
        if let Some(host) = mail_host.as_deref() {
            out.push('\n');
            out.push_str(&host_site_address(host, spec.bind_http80));
            push_mail_site(&mut out);
        }
        // Unknown Host on :443 → 403. Not `http://:443` skin allowlist.
        out.push_str("\n:443 {\n");
        push_unknown_host_handle(&mut out);
        out.push_str("}\n");
    } else if let Some(port) = behind_front {
        // Behind the front: the front only splices names it routes here,
        // so there is no catch-all; every site binds loopback only.
        if let Some(host) = skin_host.as_deref() {
            out.push('\n');
            out.push_str(&format!("https://{host}:{port}"));
            let mut site = String::new();
            push_path_filter_site(&mut site, &daemon, spec.ui_port);
            push_bound_site(&mut out, &site);
            push_http80_redirect(&mut out, host, spec.bind_http80);
        }
        if let Some(host) = mail_host.as_deref() {
            out.push('\n');
            out.push_str(&format!("https://{host}:{port}"));
            let mut site = String::new();
            push_mail_site(&mut site);
            push_bound_site(&mut out, &site);
            push_http80_redirect(&mut out, host, spec.bind_http80);
        }
    }
    out
}

/// `site` starts with ` {\n`: insert `bind 127.0.0.1` as its first line.
fn push_bound_site(out: &mut String, site: &str) {
    out.push_str(" {\n\tbind 127.0.0.1\n");
    out.push_str(site.strip_prefix(" {\n").unwrap_or(site));
}

/// HTTP-01 behind the front: a plain-HTTP site on :80 (Caddy answers ACME
/// HTTP challenges there before any handler) that sends people to https.
fn push_http80_redirect(out: &mut String, host: &str, bind_http80: bool) {
    if !bind_http80 {
        return;
    }
    out.push_str(&format!("\nhttp://{host}:80 {{\n\tredir https://{host}{{uri}} 308\n}}\n"));
}

/// The mail Host site body (` {` … `}`): every path to Stalwart's HTTPS.
fn push_mail_site(out: &mut String) {
    out.push_str(" {\n");
    out.push_str("\treverse_proxy ");
    out.push_str(MAIL_HTTPS_UPSTREAM);
    out.push_str(" {\n");
    out.push_str("\t\ttransport http {\n");
    out.push_str("\t\t\ttls\n");
    out.push_str("\t\t\ttls_insecure_skip_verify\n");
    out.push_str("\t\t}\n");
    out.push_str("\t}\n");
    // Stalwart's web admin has no reason to be framed. After the
    // reverse_proxy line: `caddyfile_has_mail_site` reads that one first.
    // `?` keeps any header Stalwart sets itself.
    push_frame_headers(out, "\t", &FramePolicy::deny_all());
    out.push_str("}\n");
}

/// True when `caddyfile` (as [`render_caddyfile`] writes it) carries the
/// mail Host site for `host`: a named `host:443` site whose first line
/// reverse-proxies to Stalwart's [`MAIL_HTTPS_UPSTREAM`] (every path,
/// so CalDAV/CardDAV ride it). The Skin Direct site on the same host is
/// a path filter, not this. Pure.
pub fn caddyfile_has_mail_site(caddyfile: &str, host: &str) -> bool {
    let want = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if want.is_empty() {
        return false;
    }
    let lines: Vec<&str> = caddyfile.lines().map(str::trim).collect();
    for (i, line) in lines.iter().enumerate() {
        let Some(addrs) = line.strip_suffix('{') else {
            continue;
        };
        let front = format!("https://{want}:{}", crate::front443::CADDY_FRONT_PORT);
        let names_host = addrs
            .split(',')
            .map(|a| a.trim().to_ascii_lowercase())
            .any(|a| a == format!("{want}:443") || a == front);
        if !names_host {
            continue;
        }
        let next = lines[i + 1..].iter().find(|l| !l.is_empty() && !l.starts_with("bind "));
        if next.is_some_and(|l| {
            l.starts_with("reverse_proxy ") && l.contains(MAIL_HTTPS_UPSTREAM)
        }) {
            return true;
        }
    }
    false
}

/// Calendars S2 reach: the rendered Caddyfile has the mail Host site for
/// `host` AND Caddy is running. Reads the file on disk (a box gets the
/// site only on its next render).
pub fn mail_site_live(host: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(caddyfile_path()) else {
        return false;
    };
    caddyfile_has_mail_site(&text, host) && caddy_snapshot().running
}

fn push_path_filter_site(out: &mut String, daemon: &str, ui_port: Option<u16>) {
    out.push_str(" {\n");
    push_handle(out, "/boot-status*", daemon);
    push_handle(out, "/cli/skin/login", daemon);
    push_handle(out, "/cli/skin/logout", daemon);
    push_handle(out, "/cli/skin/password/reset", daemon);
    // K2's own set-password page (agent-app-users): always the daemon,
    // never the UI port, so an owner's reset link never lands on an App.
    push_handle(out, "/cli/skin/password/set", daemon);
    // Email Notifications' confirm and stop pages (public; the link's
    // token is the credential): a mailed link on a stored front door must
    // reach the daemon, not this filter's 403. Exact matchers only.
    push_handle(out, "/cli/email/verify", daemon);
    push_handle(out, "/cli/email/stop", daemon);
    push_handle(out, "/cli/thread", daemon);
    push_handle(out, "/cli/thread/*", daemon);
    push_handle(out, "/cli/overlay/events*", daemon);
    push_handle(out, "/cli/skin/agents", daemon);
    // Live access: a page on this door reads who it is and hears when that changes.
    push_handle(out, "/cli/skin/me", daemon);
    push_handle(out, "/cli/skin/me/events*", daemon);
    // Files cut: exact matchers only. Never `/cli/fs/*` (would punch
    // open-finder / delete / info through Direct).
    push_handle(out, "/cli/fs/events*", daemon);
    push_handle(out, "/cli/fs/read-dir*", daemon);
    push_handle(out, "/cli/fs/read-file*", daemon);
    push_handle(out, "/cli/fs/read-binary*", daemon);
    push_handle(out, "/cli/fs/read-range*", daemon);
    push_handle(out, "/cli/fs/write-file*", daemon);
    push_handle(out, "/cli/fs/upload-binary*", daemon);
    // Guest form is jailed + bound to the guest; daemon caps each body.
    push_handle(out, "/cli/fs/upload-chunk*", daemon);
    push_handle(out, "/cli/fs/create*", daemon);
    push_handle(out, "/cli/fs/copy*", daemon);
    push_handle(out, "/cli/fs/move*", daemon);
    push_handle(out, "/cli/workspace/ensure-pinned-chat*", daemon);
    if let Some(ui) = ui_port {
        // Exact `/` plus SPA prefixes. Never `/*` — catch-all stays 403.
        // Grid / login / `/v1` are not in this matcher.
        // `/login*` is the skin SPA (not a daemon HTML page).
        out.push_str("\t@skinUi path / /login* /reset* /assets* /_next* /app*\n");
        out.push_str("\thandle @skinUi {\n");
        out.push_str("\t\treverse_proxy 127.0.0.1:");
        out.push_str(&ui.to_string());
        out.push('\n');
        out.push_str("\t}\n\n");
    }
    out.push_str("\thandle {\n");
    out.push_str("\t\theader Content-Type application/json\n");
    push_frame_headers(out, "\t\t", &FramePolicy::app_default());
    out.push_str("\t\trespond `{\"error\":\"");
    out.push_str(PATH_FILTER_ERROR);
    out.push_str("\"}` 403\n");
    out.push_str("\t}\n");
    out.push_str("}\n");
}

fn push_unknown_host_handle(out: &mut String) {
    out.push_str("\thandle {\n");
    out.push_str("\t\theader Content-Type application/json\n");
    push_frame_headers(out, "\t\t", &FramePolicy::app_default());
    out.push_str("\t\trespond `{\"error\":\"");
    out.push_str(UNKNOWN_HOST_ERROR);
    out.push_str("\"}` 403\n");
    out.push_str("\t}\n");
}

/// Framing headers (prd-app-frame-ancestors-v1 §4, FA7). `?` sets each
/// only when the upstream did not, so the daemon's own lines win. Never
/// used in front of `@skinUi`: an upstream CSP without `frame-ancestors`
/// would leave a Caddy `X-Frame-Options: SAMEORIGIN` alone in force, and
/// that refuses K2's windows. The helper there sets its own per-App policy.
fn push_frame_headers(out: &mut String, indent: &str, policy: &FramePolicy) {
    out.push_str(indent);
    out.push_str("header ?Content-Security-Policy \"");
    out.push_str(&policy.csp_value());
    out.push_str("\"\n");
    if let Some(xfo) = policy.xfo_value() {
        out.push_str(indent);
        out.push_str("header ?X-Frame-Options ");
        out.push_str(xfo);
        out.push('\n');
    }
}

fn push_handle(out: &mut String, matcher: &str, daemon: &str) {
    out.push_str("\thandle ");
    out.push_str(matcher);
    out.push_str(" {\n");
    push_frame_headers(out, "\t\t", &FramePolicy::app_default());
    out.push_str("\t\treverse_proxy ");
    out.push_str(daemon);
    out.push('\n');
    out.push_str("\t}\n\n");
}

fn extra_is_443(extra: Option<&str>) -> bool {
    matches!(
        extra.map(str::trim).filter(|s| !s.is_empty()),
        Some(":443") | Some("http://:443")
    )
}

fn extra_is_all_ifaces(extra: Option<&str>) -> bool {
    let Some(extra) = extra.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    if extra_is_443(Some(extra)) {
        return false;
    }
    let hostport = extra.strip_prefix("http://").unwrap_or(extra);
    hostport.starts_with("0.0.0.0:")
}

/// Named Host site. `:443` only when we could not bind :80.
/// With `bind_http80`, include `:80` so Caddy HTTP-01 ACME can answer.
fn host_site_address(host: &str, bind_http80: bool) -> String {
    if bind_http80 {
        format!("{host}:443, http://{host}:80")
    } else {
        format!("{host}:443")
    }
}

/// Host label for a Direct-mode URL. None for empty, loopback, or Connect
/// edge hosts (`*.k2.dev`) — those stay on frpc, not box Caddy.
pub fn host_from_front_door_url(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let parsed = url::Url::parse(raw)
        .ok()
        .or_else(|| url::Url::parse(&format!("https://{raw}")).ok())?;
    let host = parsed.host_str()?.trim().to_ascii_lowercase();
    if host.is_empty() || host == "localhost" || host == "127.0.0.1" || host == "::1" {
        return None;
    }
    if crate::hosts::in_zone(&host) {
        return None;
    }
    Some(host)
}

// ── Bind probe ───────────────────────────────────────────────────────

pub fn can_bind(addr: &str) -> bool {
    TcpListener::bind(addr).is_ok()
}

pub fn can_bind_443() -> bool {
    can_bind("0.0.0.0:443") || can_bind("[::]:443")
}

pub fn can_bind_80() -> bool {
    can_bind("0.0.0.0:80") || can_bind("[::]:80")
}

/// Direct extra bind: claim :443 when possible; still claim :443 if :80
/// fails (HTTP-01 needs :80 — documented in the hint). Fallback is
/// 0.0.0.0:38472 — mail never rides that bind.
fn direct_listen_plan() -> (String, bool, Option<String>) {
    if crate::front443::caddy_behind_front() {
        // The daemon's front owns :443 (systemd socket) and splices the
        // Skin Direct host here.
        return (
            format!("127.0.0.1:{}", crate::front443::CADDY_FRONT_PORT),
            can_bind_80(),
            None,
        );
    }
    if can_bind_443() {
        if can_bind_80() {
            (":443".to_string(), true, None)
        } else {
            (":443".to_string(), false, Some(DIRECT_80_HINT.to_string()))
        }
    } else {
        (
            format!("0.0.0.0:{LOOPBACK_PORT}"),
            false,
            Some(DIRECT_443_FALLBACK_HINT.to_string()),
        )
    }
}

fn mail_server_row() -> Option<(String, String, String)> {
    let db = crate::db::try_shared()?;
    let conn = db.lock();
    conn.query_row(
        "SELECT hostname, status, COALESCE(port_plan, '') FROM mail_server WHERE id = 1",
        [],
        |r| {
            let hostname: Option<String> = r.get(0)?;
            let status: String = r.get(1)?;
            let plan: String = r.get(2)?;
            Ok((hostname.unwrap_or_default(), status, plan))
        },
    )
    .ok()
}

fn mail_hostname_if_enabled() -> Option<String> {
    let (hostname, status, _) = mail_server_row()?;
    if status == "disabled" {
        return None;
    }
    host_from_front_door_url(&hostname)
}

fn mail_tls_alpn_holds_443() -> bool {
    match mail_server_row() {
        Some((_, status, plan)) => mail_tls_alpn_blocks_direct(&status, &plan),
        None => false,
    }
}

fn mail_tls_alpn_blocks_direct(status: &str, plan: &str) -> bool {
    plan == "tls-alpn" && matches!(status, "running" | "installing" | "degraded")
}

// ── Caddy binary ─────────────────────────────────────────────────────

fn which_in_path(name: &str) -> Option<PathBuf> {
    let path = crate::terminal::path_env::lookup_path()?;
    for dir in std::env::split_paths(&path) {
        let cand = dir.join(name);
        if is_executable(&cand) {
            return Some(cand);
        }
        #[cfg(windows)]
        {
            let exe = dir.join(format!("{name}.exe"));
            if is_executable(&exe) {
                return Some(exe);
            }
        }
    }
    None
}

#[cfg(unix)]
fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(p: &Path) -> bool {
    p.is_file()
}

/// `caddy version` → `(major, minor, patch)`. Accepts `v2.7.6 h1:…`
/// (upstream builds) and `2.6.2` (Debian/Ubuntu packaging).
pub fn parse_caddy_version(out: &str) -> Option<(u32, u32, u32)> {
    let tok = out.split_whitespace().next()?;
    let tok = tok.strip_prefix('v').unwrap_or(tok);
    let core = tok.split(['-', '+']).next()?;
    let mut it = core.split('.');
    let a = it.next()?.parse().ok()?;
    let b = it.next()?.parse().ok()?;
    let c = it.next().unwrap_or("0").parse().ok()?;
    Some((a, b, c))
}

/// Caddy grew the `proxy_protocol` listener wrapper in 2.7.0.
pub fn caddy_has_proxy_protocol(version: Option<(u32, u32, u32)>) -> bool {
    version.is_some_and(|v| v >= (2, 7, 0))
}

/// The installed Caddy's version (`caddy version`), `None` when it won't say.
pub fn caddy_version(bin: &Path) -> Option<(u32, u32, u32)> {
    let out = crate::bg_proc::command(bin).arg("version").stdin(Stdio::null()).output().ok()?;
    parse_caddy_version(&String::from_utf8_lossy(&out.stdout))
}

/// front443: the Host names Caddy serves behind the front right now, its
/// loopback port and whether it reads PROXY v2 (`None` when Caddy is not
/// running behind the front).
pub fn front_routes() -> Option<FrontCaddy> {
    let g = live().lock();
    let st = g.as_ref()?;
    if !pid_alive(st.pid) {
        return None;
    }
    st.front.clone()
}

/// Where the live Skin Caddy listens beside its loopback door (`:443`,
/// `0.0.0.0:38472` for Direct's fallback, `127.0.0.1:38473` behind the
/// front, `127.0.0.1:38472` for connect mode); `None` when no Caddy of ours
/// runs. Read by the public-ports view (0.46.6).
pub fn live_listen() -> Option<String> {
    let g = live().lock();
    let st = g.as_ref()?;
    pid_alive(st.pid).then(|| st.listen.clone())
}

/// PATH-only. Do not bundle Caddy; do not search brew prefixes off PATH.
pub fn resolve_caddy() -> Result<PathBuf, String> {
    which_in_path("caddy").ok_or_else(|| CADDY_MISSING.to_string())
}

fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        crate::bg_proc::command("kill")
            .args(["-0", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

fn kill_pid(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(unix)]
    {
        let _ = crate::bg_proc::command("kill")
            .arg(pid.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        std::thread::sleep(Duration::from_millis(80));
        if pid_alive(pid) {
            let _ = crate::bg_proc::command("kill")
                .args(["-9", &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
    #[cfg(not(unix))]
    {
        let _ = crate::bg_proc::command("taskkill")
            .args(["/PID", &pid.to_string(), "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

#[cfg(unix)]
fn stray_caddy_pattern(cfg: &Path) -> String {
    format!("caddy run --config {}", cfg.display())
}

#[cfg(unix)]
fn reap_stray_caddy(cfg: &Path) {
    let _ = crate::bg_proc::command("pkill")
        .arg("-f")
        .arg(stray_caddy_pattern(cfg))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(unix))]
fn reap_stray_caddy(_cfg: &Path) {}

fn read_pid_file() -> Option<u32> {
    let raw = std::fs::read_to_string(caddy_pid_path()).ok()?;
    raw.trim().parse().ok()
}

fn write_pid_file(pid: u32) {
    let path = caddy_pid_path();
    let _ = std::fs::write(&path, format!("{pid}\n"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
}

fn spawn_caddy(bin: &Path, cfg: &Path) -> Result<Child, String> {
    // Daemon child, same uid as k2-daemon. Do not run as user stalwart
    // and do not inherit Stalwart CAP_NET_BIND.
    let log_path = caddy_log_path();
    let mut cmd = crate::bg_proc::command(bin);
    cmd.arg("run")
        .arg("--config")
        .arg(cfg)
        .arg("--adapter")
        .arg("caddyfile")
        .stdin(Stdio::null());
    match std::fs::File::create(&log_path) {
        Ok(out) => match out.try_clone() {
            Ok(err) => {
                cmd.stdout(Stdio::from(out));
                cmd.stderr(Stdio::from(err));
            }
            Err(_) => {
                cmd.stdout(Stdio::from(out));
                cmd.stderr(Stdio::null());
            }
        },
        Err(_) => {
            cmd.stdout(Stdio::null());
            cmd.stderr(Stdio::null());
        }
    }
    cmd.spawn()
        .map_err(|e| format!("bind_failed: spawn caddy: {e}"))
}

/// Stop the supervised Caddy (pid file + live child + pattern reap).
pub fn stop_caddy() {
    if let Some(mut live_proc) = live().lock().take() {
        let _ = live_proc.child.kill();
        let _ = live_proc.child.wait();
        kill_pid(live_proc.pid);
    }
    if let Some(pid) = read_pid_file() {
        kill_pid(pid);
    }
    reap_stray_caddy(&caddyfile_path());
    let _ = std::fs::remove_file(caddy_pid_path());
}

fn restart_caddy(
    bin: &Path,
    cfg: &Path,
    listen: String,
    nested: NestedStatus,
    front: Option<FrontCaddy>,
) -> Result<(), String> {
    stop_caddy();
    let mut child = spawn_caddy(bin, cfg)?;
    let pid = child.id();
    write_pid_file(pid);
    std::thread::sleep(Duration::from_millis(150));
    match child.try_wait() {
        Ok(Some(status)) => {
            let log = std::fs::read_to_string(caddy_log_path()).unwrap_or_default();
            let tail: String = log
                .lines()
                .rev()
                .take(8)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join(" | ");
            return Err(format!(
                "bind_failed: caddy exited immediately ({status}). {tail}"
            ));
        }
        Ok(None) => {}
        Err(e) => {
            return Err(format!("bind_failed: caddy wait: {e}"));
        }
    }
    *live().lock() = Some(LiveCaddy {
        child,
        pid,
        binary: bin.to_path_buf(),
        listen,
        nested,
        front,
    });
    Ok(())
}

// ── Nested hostname ──────────────────────────────────────────────────

fn nested_target(loopback_port: u16) -> String {
    format!("127.0.0.1:{loopback_port}")
}

/// True when `host` (no scheme; port optional) is the Caddy front door:
/// reserved `skin.*` **or** a nested Connect label whose target is this
/// box's Caddy loopback (`127.0.0.1:38472`). A nested label pointed at
/// an SPA port (Initech `globex` → `:3847`) is **not** the front door.
pub fn is_front_door_host(host: &str) -> bool {
    let host = host.trim().to_ascii_lowercase();
    let host = host.split(':').next().unwrap_or("").trim_end_matches('.');
    if host.is_empty() {
        return false;
    }
    if host == "skin" || host.starts_with("skin.") {
        return true;
    }
    match crate::tunnel::subdomains::current().route_for_host(host) {
        crate::tunnel::subdomains::Route::Internal(target) => target_is_caddy_loopback(&target),
        _ => false,
    }
}

fn target_is_caddy_loopback(target: &str) -> bool {
    let t = target.trim().to_ascii_lowercase();
    let t = t
        .strip_prefix("http://")
        .or_else(|| t.strip_prefix("https://"))
        .unwrap_or(&t);
    let t = t.split('/').next().unwrap_or(t);
    let want = LOOPBACK_PORT.to_string();
    matches!(
        t.split_once(':'),
        Some((h, p))
            if p == want
                && (h == "127.0.0.1" || h == "localhost" || h == "[::1]" || h == "::1")
    )
}

/// `skin.<box name>`: under the box's primary name, in the zone it is
/// served in (`<label>.k2.dev` on a K5 box that kept it). `None` with no
/// subdomain.
fn nested_host_from_cfg(cfg: &crate::tunnel::config::TunnelConfig) -> Option<String> {
    crate::tunnel::own_names::OwnNames::of(&cfg.subdomain).nested(NESTED_LABEL)
}

fn skip_cp_register() -> bool {
    crate::airgap::enabled()
}

/// The front-door label is box-level and reserved, so no workspace may
/// hold it. If a workspace attribution row exists anyway, refuse to
/// repoint it rather than silently taking the URL over.
fn refuse_if_workspace_owned(label: &str) -> Result<(), String> {
    let owner = {
        let db = crate::db::shared();
        let conn = db.lock();
        crate::db::schema::SubdomainWorkspace::owner_of(&conn, label).map_err(|e| e.to_string())?
    };
    match owner {
        None => Ok(()),
        Some(_) => Err(format!(
            "label_owned_by_other_workspace: '{label}' is attributed to a workspace on this \
             server, so the front door will not take it over. The server owner can release it \
             with `{CLI_NAME} publish subdomain unclaim {label}` from that workspace."
        )),
    }
}

fn register_nested(loopback_port: u16) -> Result<NestedStatus, String> {
    let target = nested_target(loopback_port);
    let cfg = crate::tunnel::config::load().unwrap_or_default();
    let host = nested_host_from_cfg(&cfg);
    if skip_cp_register() || cfg.token.trim().is_empty() {
        return Ok(NestedStatus {
            label: NESTED_LABEL.to_string(),
            host,
            target: Some(target),
            registered: false,
        });
    }
    refuse_if_workspace_owned(NESTED_LABEL)?;
    match crate::tunnel::subdomains::create_subdomain(&cfg.token, NESTED_LABEL, &target) {
        Ok(()) => {}
        Err(e) if e.contains("label_taken") => {
            crate::tunnel::subdomains::point_subdomain(&cfg.token, NESTED_LABEL, &target)?;
        }
        Err(e) => return Err(e),
    }
    Ok(NestedStatus {
        label: NESTED_LABEL.to_string(),
        host,
        target: Some(target),
        registered: true,
    })
}

fn empty_nested() -> NestedStatus {
    NestedStatus {
        label: NESTED_LABEL.to_string(),
        host: None,
        target: None,
        registered: false,
    }
}

// ── Status / apply ───────────────────────────────────────────────────

fn connect_url_of(door: &SkinFrontDoor) -> String {
    if let Some(u) = door.url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return u.to_string();
    }
    CONNECT_URL_STUB.to_string()
}

fn default_listen(mode: &str) -> String {
    if mode == "direct" {
        format!("0.0.0.0:{LOOPBACK_PORT}")
    } else {
        format!("127.0.0.1:{LOOPBACK_PORT}")
    }
}

fn caddy_snapshot() -> CaddyStatus {
    let bin = resolve_caddy().ok();
    let missing = bin.is_none();
    let live_g = live().lock();
    if let Some(st) = live_g.as_ref() {
        let running = pid_alive(st.pid);
        return CaddyStatus {
            running,
            pid: running.then_some(st.pid),
            binary: Some(st.binary.display().to_string()),
            config_path: caddyfile_path().display().to_string(),
            missing: false,
        };
    }
    drop(live_g);
    if let Some(pid) = read_pid_file() {
        let running = pid_alive(pid);
        return CaddyStatus {
            running,
            pid: running.then_some(pid),
            binary: bin.map(|p| p.display().to_string()),
            config_path: caddyfile_path().display().to_string(),
            missing,
        };
    }
    CaddyStatus {
        running: false,
        pid: None,
        binary: bin.map(|p| p.display().to_string()),
        config_path: caddyfile_path().display().to_string(),
        missing,
    }
}

/// Snapshot for GET `/cli/skin/front-door`. Does not spawn Caddy.
pub fn status() -> Result<SkinFrontDoorStatus, String> {
    let door = skin::effective_front_door()?;
    let caddy = caddy_snapshot();
    let live_g = live().lock();
    let (applied, nested, listen) = if let Some(st) = live_g.as_ref() {
        (pid_alive(st.pid), st.nested.clone(), st.listen.clone())
    } else {
        (
            caddy.running,
            empty_nested_with_cfg(),
            default_listen(&door.mode),
        )
    };
    drop(live_g);
    let mut hint = door.hint.clone();
    let error = None;
    if door.mode == "direct" && listen.starts_with("0.0.0.0:") {
        hint = Some(DIRECT_443_FALLBACK_HINT.to_string());
    }
    if door.mode == "connect" && !nested.registered {
        let cfg = crate::tunnel::config::load().unwrap_or_default();
        if skip_cp_register() || cfg.token.trim().is_empty() {
            hint = Some(NO_PUBLIC_NESTED_HINT.to_string());
        }
    }
    Ok(SkinFrontDoorStatus {
        connect_url: connect_url_of(&door),
        mode: door.mode,
        url: door.url,
        hint,
        listen,
        ui_port: door.ui_port,
        applied,
        caddy,
        nested,
        error,
    })
}

fn empty_nested_with_cfg() -> NestedStatus {
    let cfg = crate::tunnel::config::load().unwrap_or_default();
    NestedStatus {
        label: NESTED_LABEL.to_string(),
        host: nested_host_from_cfg(&cfg),
        target: Some(nested_target(LOOPBACK_PORT)),
        registered: false,
    }
}

fn write_caddyfile(contents: &str) -> Result<PathBuf, String> {
    ensure_skin_dir()?;
    let path = caddyfile_path();
    std::fs::write(&path, contents).map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(path)
}

/// Persist is the caller's job. This writes the Caddyfile, (re)starts Caddy,
/// and registers nested `skin` when mode is connect and a tunnel token exists.
/// Caddy is spawned as this process's child (the daemon user) — never as
/// `stalwart`, never with Stalwart's CAP_NET_BIND.
pub fn apply(daemon_port: u16) -> Result<SkinFrontDoorStatus, String> {
    if daemon_port == 0 {
        return Err("bind_failed: daemon port is 0".into());
    }
    if daemon_port == LOOPBACK_PORT {
        return Err("bind_failed: daemon port must not be the Caddy loopback (38472)".into());
    }
    let door = skin::effective_front_door()?;
    let behind_front = crate::front443::caddy_behind_front();
    if door.mode == "direct" && !behind_front && mail_tls_alpn_holds_443() {
        return Err(MAIL_TLS_ALPN_BLOCKS_DIRECT.to_string());
    }
    let bin = resolve_caddy()?;
    let skin_host = if door.mode == "direct" {
        door.url.as_deref().and_then(host_from_front_door_url)
    } else {
        None
    };
    let (extra, bind_http80, direct_hint) = if door.mode == "direct" {
        let (listen, bind80, hint) = direct_listen_plan();
        (Some(listen), bind80, hint)
    } else {
        (None, false, None)
    };
    let claiming_443 = extra_is_443(extra.as_deref());
    let front_port = (door.mode == "direct" && behind_front).then_some(crate::front443::CADDY_FRONT_PORT);
    // Stalwart behind the front gets the mail name straight from the front
    // (pass-through): Caddy then carries no mail site.
    let mail_host = if (claiming_443 || front_port.is_some()) && !crate::front443::mail_behind_front() {
        mail_hostname_if_enabled()
    } else {
        None
    };
    let proxy_protocol = front_port.is_some() && caddy_has_proxy_protocol(caddy_version(&bin));
    let front = front_port.map(|port| FrontCaddy {
        port,
        hosts: [skin_host.clone(), mail_host.clone()].into_iter().flatten().collect(),
        proxy_protocol,
    });
    let spec = CaddyfileSpec {
        daemon_port,
        loopback_port: LOOPBACK_PORT,
        extra_listen: extra.clone(),
        ui_port: door.ui_port,
        skin_host,
        mail_host,
        bind_http80,
        front_port,
        proxy_protocol,
    };
    let rendered = render_caddyfile(&spec);
    let cfg_path = write_caddyfile(&rendered)?;
    let listen = match extra.as_deref() {
        None => format!("127.0.0.1:{LOOPBACK_PORT}"),
        Some(":443") => ":443".to_string(),
        Some(other) => other.to_string(),
    };
    // Caddy first (loopback door), then nested CP register — a Pro/token
    // failure still leaves the filtered loopback listener up.
    let nested_placeholder = if door.mode == "connect" {
        NestedStatus {
            label: NESTED_LABEL.to_string(),
            host: nested_host_from_cfg(&crate::tunnel::config::load().unwrap_or_default()),
            target: Some(nested_target(LOOPBACK_PORT)),
            registered: false,
        }
    } else {
        empty_nested()
    };
    restart_caddy(&bin, &cfg_path, listen.clone(), nested_placeholder.clone(), front)?;
    let nested = if door.mode == "connect" {
        match register_nested(LOOPBACK_PORT) {
            Ok(n) => {
                if let Some(st) = live().lock().as_mut() {
                    st.nested = n.clone();
                }
                n
            }
            Err(e) => return Err(e),
        }
    } else {
        nested_placeholder
    };

    let mut st = status()?;
    st.applied = true;
    st.listen = listen;
    st.nested = nested;
    st.error = None;
    if let Some(h) = direct_hint {
        st.hint = Some(h);
    } else if door.mode == "connect" && !st.nested.registered {
        st.hint = Some(NO_PUBLIC_NESTED_HINT.to_string());
    }
    Ok(st)
}

/// True when the operator has persisted a front-door row (boot apply).
pub fn has_stored_front_door() -> bool {
    skin::front_door_is_stored()
}

/// Best-effort boot apply. Never panics; missing Caddy is logged.
pub fn maybe_apply_on_boot(daemon_port: u16) {
    if !has_stored_front_door() {
        return;
    }
    match apply(daemon_port) {
        Ok(st) => crate::log_debug!(
            "[skin-door] applied mode={} listen={} caddy.running={}",
            st.mode,
            st.listen,
            st.caddy.running
        ),
        Err(e) => crate::log_debug!("[skin-door] boot apply skipped: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_temp_home<F: FnOnce()>(f: F) {
        // Holds the ONE env lock; restores HOME and removes the dir on drop.
        let _home = crate::test_env::TempHome::new();
        f();
    }

    fn spec(ui: Option<u16>, extra: Option<&str>) -> CaddyfileSpec {
        CaddyfileSpec {
            daemon_port: 60710,
            loopback_port: LOOPBACK_PORT,
            extra_listen: extra.map(|s| s.to_string()),
            ui_port: ui,
            skin_host: None,
            mail_host: None,
            bind_http80: extra == Some(":443"),
            ..Default::default()
        }
    }

    fn spec_hosts(
        skin: Option<&str>,
        mail: Option<&str>,
        extra: &str,
        bind80: bool,
    ) -> CaddyfileSpec {
        CaddyfileSpec {
            daemon_port: 60710,
            loopback_port: LOOPBACK_PORT,
            extra_listen: Some(extra.to_string()),
            ui_port: None,
            skin_host: skin.map(|s| s.to_string()),
            mail_host: mail.map(|s| s.to_string()),
            bind_http80: bind80,
            ..Default::default()
        }
    }

    fn spec_front(skin: Option<&str>, mail: Option<&str>, bind80: bool, proxy: bool) -> CaddyfileSpec {
        CaddyfileSpec {
            front_port: Some(crate::front443::CADDY_FRONT_PORT),
            proxy_protocol: proxy,
            ..spec_hosts(skin, mail, "127.0.0.1:38473", bind80)
        }
    }

    /// front443 S4: behind the daemon's :443 front, Skin Direct's Host
    /// sites serve HTTPS on loopback 38473 only — never :443, never a
    /// catch-all — and read PROXY v2 only on Caddy >= 2.7, scoped to that
    /// one server (the 38472 path filter never parses a PROXY header).
    #[test]
    fn behind_the_front_host_sites_are_loopback_and_proxy_is_scoped() {
        let f = render_caddyfile(&spec_front(Some("https://skin.acme.dev"), None, false, true));
        assert!(f.contains("\thttps_port 38473\n"), "{f}");
        assert!(f.contains("\tauto_https disable_redirects\n"), "no :80 → no redirect server: {f}");
        assert!(f.contains("https://skin.acme.dev:38473 {\n\tbind 127.0.0.1\n"), "{f}");
        assert!(!f.contains(":443"), "the front owns :443: {f}");
        assert!(f.contains("\tservers 127.0.0.1:38473 {\n\t\tlistener_wrappers {\n\t\t\tproxy_protocol {\n"), "{f}");
        assert!(f.contains("\t\t\t\tallow 127.0.0.1/32 ::1/128\n"), "{f}");
        assert!(f.contains("\t\t\ttls\n\t\t}\n"), "tls after proxy_protocol: {f}");
        // The skin site is still the path filter (403 catch-all inside).
        assert!(f.contains(PATH_FILTER_ERROR), "{f}");
        assert!(f.contains("http://127.0.0.1:38472 {"), "the loopback door is untouched: {f}");
        assert_eq!(f.matches("proxy_protocol").count(), 1);
        assert_no_daemon_loop_via_38472(&f);

        // Caddy 2.6 (distro): no wrapper at all; :80 bindable → HTTP-01 site.
        let f = render_caddyfile(&spec_front(Some("skin.acme.dev"), Some("mail.acme.dev"), true, false));
        assert!(!f.contains("proxy_protocol") && !f.contains("servers "), "{f}");
        assert!(!f.contains("disable_redirects"), "{f}");
        assert!(f.contains("\nhttp://skin.acme.dev:80 {\n\tredir https://skin.acme.dev{uri} 308\n}\n"), "{f}");
        assert!(f.contains("https://mail.acme.dev:38473 {\n\tbind 127.0.0.1\n\treverse_proxy 127.0.0.1:8443 {"), "{f}");
        assert!(caddyfile_has_mail_site(&f, "mail.acme.dev"), "{f}");
        assert!(!f.contains(":443"), "{f}");

        // Acceptance tooling: `K2_FRONT443_CADDYFILE_DIR=<dir>` writes the
        // two rendered files for `caddy adapt` / `caddy run` on a Linux box
        // (tests/linux/front443_caddy.sh).
        if let Some(dir) = std::env::var_os("K2_FRONT443_CADDYFILE_DIR") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::write(
                dir.join("front-proxy.Caddyfile"),
                render_caddyfile(&spec_front(Some("skin.acme.dev"), None, false, true)),
            )
            .unwrap();
            std::fs::write(
                dir.join("front-noproxy.Caddyfile"),
                render_caddyfile(&spec_front(Some("skin.acme.dev"), Some("mail.acme.dev"), false, false)),
            )
            .unwrap();
        }

        // Not behind the front: byte-identical to before (front_port unset).
        let before = render_caddyfile(&spec_hosts(Some("skin.acme.dev"), None, ":443", true));
        assert!(before.contains("skin.acme.dev:443, http://skin.acme.dev:80 {"), "{before}");
        assert!(!before.contains("https_port") && !before.contains("bind 127.0.0.1"), "{before}");
    }

    #[test]
    fn caddy_versions_parse_and_gate_proxy_protocol() {
        assert_eq!(parse_caddy_version("v2.7.6 h1:w0NymbG2m9PcvKWsrXO6EEkY9Ru4FJK8uQbYcev1p3A="), Some((2, 7, 6)));
        assert_eq!(parse_caddy_version("2.6.2\n"), Some((2, 6, 2)));
        assert_eq!(parse_caddy_version("v2.10.0-beta.3 h1:x"), Some((2, 10, 0)));
        assert_eq!(parse_caddy_version(""), None);
        assert_eq!(parse_caddy_version("caddy: command not found"), None);
        assert!(!caddy_has_proxy_protocol(Some((2, 6, 2))), "Ubuntu 24.04 / Debian 12");
        assert!(caddy_has_proxy_protocol(Some((2, 7, 0))));
        assert!(caddy_has_proxy_protocol(Some((2, 10, 0))));
        assert!(!caddy_has_proxy_protocol(None), "unknown version: never send PROXY");
    }

    fn assert_no_daemon_loop_via_38472(file: &str) {
        for line in file.lines() {
            if line.contains("reverse_proxy") {
                assert!(
                    !line.contains(":38472"),
                    "must not reverse_proxy to 38472 as daemon: {line}"
                );
            }
        }
    }

    #[test]
    fn render_allows_thread_and_overlay_not_grid() {
        let file = render_caddyfile(&spec(None, None));
        assert!(file.contains("/cli/thread"), "{file}");
        assert!(file.contains("/cli/overlay/events"), "{file}");
        assert!(file.contains("/cli/skin/agents"), "{file}");
        assert!(file.contains("/cli/skin/me/events*"), "live access: a page on this door hears: {file}");
        assert!(file.contains("/cli/fs/events"), "{file}");
        assert!(file.contains("/cli/fs/read-dir"), "{file}");
        assert!(file.contains("/cli/fs/read-file"), "{file}");
        assert!(file.contains("/cli/fs/read-binary"), "{file}");
        assert!(file.contains("/cli/fs/read-range"), "{file}");
        assert!(file.contains("/cli/fs/write-file"), "{file}");
        assert!(file.contains("/cli/fs/upload-binary"), "{file}");
        assert!(file.contains("/cli/fs/create"), "{file}");
        assert!(file.contains("/cli/fs/copy"), "{file}");
        assert!(file.contains("/cli/fs/move"), "{file}");
        assert!(file.contains("/cli/workspace/ensure-pinned-chat"), "{file}");
        assert!(
            !file.contains("handle /cli/fs/*"),
            "must not glob all fs: {file}"
        );
        assert!(
            !file.contains("/cli/fs/info"),
            "info stays closed at the door: {file}"
        );
        assert!(file.contains("/cli/fs/upload-chunk"), "{file}");
        assert!(
            !file.contains("/cli/fs/delete"),
            "delete stays closed at the door: {file}"
        );
        assert!(file.contains("/boot-status"), "{file}");
        assert!(
            !file.contains("handle /login\n") && !file.contains("handle /login {"),
            "{file}"
        );
        assert!(file.contains("handle /cli/skin/login"), "{file}");
        assert!(file.contains("handle /cli/skin/logout"), "{file}");
        assert!(file.contains("handle /cli/skin/password/reset"), "{file}");
        assert!(
            !file.contains("/cli/skin/password/forgot"),
            "forgot stays off the leftover door: {file}"
        );
        // Mailed confirm / stop links on a stored front door reach the
        // daemon (exact paths, never a `/cli/email/*` glob).
        assert!(file.contains("handle /cli/email/verify {"), "{file}");
        assert!(file.contains("handle /cli/email/stop {"), "{file}");
        assert!(!file.contains("handle /cli/email/*"), "{file}");
        assert!(!file.contains("/cli/email/events"), "the delivery webhook stays loopback-only: {file}");
        assert!(
            file.contains(PATH_FILTER_ERROR),
            "catch-all 403 JSON missing: {file}"
        );
        assert!(file.contains("403"), "{file}");
        assert!(file.contains("admin off"), "{file}");
        assert!(file.contains("auto_https off"), "{file}");
        assert!(
            file.contains(&format!("127.0.0.1:{LOOPBACK_PORT}")),
            "{file}"
        );
        assert_no_daemon_loop_via_38472(&file);
        assert!(
            !file.contains(":38471"),
            "must not use air-gap port: {file}"
        );
        let lowered = file.to_ascii_lowercase();
        assert!(
            !lowered.contains("reverse_proxy") || !file.contains("/cli/sessions/grid"),
            "must not reverse_proxy grid: {file}"
        );
        assert!(!file.contains("/cli/sessions/grid"), "{file}");
        assert!(!file.contains("/cli/auth/login"), "{file}");
        assert!(!file.contains("/v1"), "{file}");
        assert!(!file.contains("/cli/sessions/bytes"), "{file}");
        assert!(!file.contains("/cli/terminal/"), "{file}");
        for line in file.lines() {
            if line.contains("reverse_proxy") {
                assert!(
                    !line.contains("/cli/sessions/grid")
                        && !line.contains("/cli/auth/login")
                        && !line.contains("/v1"),
                    "forbidden reverse_proxy line: {line}"
                );
            }
        }
    }

    #[test]
    fn render_ui_port_is_exact_root_not_whole_daemon() {
        let file = render_caddyfile(&spec(Some(5173), None));
        assert!(file.contains("127.0.0.1:5173"), "{file}");
        assert!(file.contains("@skinUi"), "{file}");
        assert!(
            file.contains("path / /login* /reset* /assets* /_next* /app*"),
            "{file}"
        );
        assert!(file.contains("handle /cli/skin/login"), "{file}");
        assert!(file.contains("handle /cli/skin/password/reset"), "{file}");
        assert!(file.contains("/reset*"), "{file}");
        assert!(!file.contains("handle /login\n"), "{file}");
        assert!(file.contains("/assets*"), "{file}");
        assert!(file.contains("/_next*"), "{file}");
        assert!(file.contains("/app*"), "{file}");
        assert!(file.contains(PATH_FILTER_ERROR), "{file}");
        assert!(!file.contains("/cli/sessions/grid"), "{file}");
        assert!(!file.contains("/v1"), "{file}");
        assert!(
            !file.contains("handle /*"),
            "must not catch-all proxy to UI or daemon: {file}"
        );
        let lowered = file.to_ascii_lowercase();
        assert!(
            !lowered.contains("reverse_proxy") || !file.contains("/cli/sessions/grid"),
            "must not reverse_proxy grid: {file}"
        );
        for line in file.lines() {
            if line.contains("reverse_proxy") {
                assert!(
                    !line.contains("/cli/sessions/grid")
                        && !line.contains("/cli/auth/login")
                        && !line.contains("/v1"),
                    "forbidden reverse_proxy line: {line}"
                );
            }
        }
    }

    #[test]
    fn render_without_ui_port_spa_prefixes_are_403_not_proxied() {
        let file = render_caddyfile(&spec(None, None));
        assert!(!file.contains("@skinUi"), "{file}");
        assert!(!file.contains("/assets*"), "{file}");
        assert!(!file.contains("/_next*"), "{file}");
        assert!(!file.contains("/app*"), "{file}");
        assert!(file.contains(PATH_FILTER_ERROR), "{file}");
        assert!(file.contains("403"), "{file}");
        assert!(
            !file.contains("handle /*"),
            "must not catch-all proxy without ui_port: {file}"
        );
        for line in file.lines() {
            if line.contains("reverse_proxy") {
                assert!(
                    !line.contains("/assets")
                        && !line.contains("/_next")
                        && !line.contains("/app")
                        && !line.contains("/cli/sessions/grid")
                        && !line.contains("/v1"),
                    "SPA/grid prefixes must not reverse_proxy without ui_port: {line}"
                );
            }
        }
    }

    #[test]
    fn render_direct_443_and_fallback_listen() {
        let with_443 = render_caddyfile(&spec(None, Some(":443")));
        assert!(
            !with_443.contains("http://:443"),
            "catch-all http://:443 is not the skin allowlist: {with_443}"
        );
        assert!(
            with_443.contains(&format!("http://127.0.0.1:{LOOPBACK_PORT}")),
            "{with_443}"
        );
        assert!(
            with_443.contains(":443 {"),
            "unknown Host 403 site: {with_443}"
        );
        assert!(with_443.contains(UNKNOWN_HOST_ERROR), "{with_443}");
        assert_no_daemon_loop_via_38472(&with_443);
        let fallback = render_caddyfile(&spec(None, Some("0.0.0.0:38472")));
        assert!(fallback.contains("http://0.0.0.0:38472"), "{fallback}");
        assert!(
            !fallback.contains("http://127.0.0.1:38472, http://0.0.0.0:38472"),
            "same port twice would fail to bind: {fallback}"
        );
        assert_no_daemon_loop_via_38472(&fallback);
    }

    #[test]
    fn render_host_table_direct_and_mail() {
        let file = render_caddyfile(&spec_hosts(
            Some("https://box.example.com"),
            Some("mail.acme.dev"),
            ":443",
            true,
        ));
        assert!(file.contains("box.example.com"), "{file}");
        assert!(file.contains("mail.acme.dev"), "{file}");
        assert!(
            file.contains("http://box.example.com:80"),
            "HTTP-01 needs :80 on the skin Host: {file}"
        );
        assert!(
            file.contains("http://mail.acme.dev:80"),
            "HTTP-01 needs :80 on the mail Host: {file}"
        );
        assert!(
            file.contains("127.0.0.1:60710"),
            "skin handles → daemon: {file}"
        );
        assert!(file.contains(MAIL_HTTPS_UPSTREAM), "mail → 8443: {file}");
        assert!(file.contains("tls_insecure_skip_verify"), "{file}");
        assert!(
            !file.contains("http://:443"),
            "must not use catch-all http://:443 as the only :443 site: {file}"
        );
        assert!(
            file.contains(&format!("http://127.0.0.1:{LOOPBACK_PORT}")),
            "loopback site remains: {file}"
        );
        assert!(
            !file.contains("auto_https off"),
            "Host TLS is at box Caddy: {file}"
        );
        assert_no_daemon_loop_via_38472(&file);
        assert!(!file.contains(":38471"), "{file}");
        assert!(
            !file.contains("skin.rosita.k2.dev"),
            "no Connect nested on box: {file}"
        );
        let mut saw_skin_proxy = false;
        let mut saw_mail_proxy = false;
        for line in file.lines() {
            if line.contains("reverse_proxy") && line.contains("127.0.0.1:60710") {
                saw_skin_proxy = true;
            }
            if line.contains("reverse_proxy") && line.contains("8443") {
                saw_mail_proxy = true;
            }
        }
        assert!(saw_skin_proxy, "{file}");
        assert!(saw_mail_proxy, "{file}");
    }

    /// Calendars S2 reach: the mail Host site (every path → :8443) is
    /// what makes CalDAV reachable on Caddy plans; the skin path filter
    /// on the same host is not.
    #[test]
    fn caddyfile_mail_site_detected_on_both_bind_shapes_only() {
        for bind80 in [false, true] {
            let file = render_caddyfile(&spec_hosts(
                Some("box.example.com"),
                Some("mail.example.com"),
                ":443",
                bind80,
            ));
            assert!(caddyfile_has_mail_site(&file, "mail.example.com"), "{file}");
            assert!(caddyfile_has_mail_site(&file, "Mail.Example.com."), "{file}");
            assert!(!caddyfile_has_mail_site(&file, "box.example.com"), "skin site is a filter: {file}");
            assert!(!caddyfile_has_mail_site(&file, "other.example.com"), "{file}");
        }
        let fallback = render_caddyfile(&spec_hosts(
            Some("box.example.com"),
            Some("mail.example.com"),
            "0.0.0.0:38472",
            false,
        ));
        assert!(!caddyfile_has_mail_site(&fallback, "mail.example.com"), "{fallback}");
        // Same host for skin and mail: the mail site is filtered out.
        let same = render_caddyfile(&spec_hosts(
            Some("mail.example.com"),
            Some("mail.example.com"),
            ":443",
            false,
        ));
        assert!(!caddyfile_has_mail_site(&same, "mail.example.com"), "{same}");
        assert!(!caddyfile_has_mail_site("", "mail.example.com"));
        assert!(!caddyfile_has_mail_site(&same, ""));
    }

    #[test]
    fn render_fallback_38472_has_no_mail_host() {
        let file = render_caddyfile(&spec_hosts(
            Some("box.example.com"),
            Some("mail.acme.dev"),
            "0.0.0.0:38472",
            false,
        ));
        assert!(file.contains("http://0.0.0.0:38472"), "{file}");
        assert!(
            !file.contains("mail.acme.dev"),
            "mail never on 38472: {file}"
        );
        assert!(!file.contains("8443"), "mail never on 38472: {file}");
        assert!(file.contains("auto_https off"), "{file}");
        assert_no_daemon_loop_via_38472(&file);
    }

    #[test]
    fn render_skips_connect_edge_hosts_on_box_caddy() {
        let file = render_caddyfile(&spec_hosts(
            Some("https://skin.rosita.k2.dev"),
            Some("mail.k2.dev"),
            ":443",
            true,
        ));
        assert!(!file.contains("skin.rosita.k2.dev"), "{file}");
        assert!(!file.contains("mail.k2.dev {\n"), "{file}");
        assert!(
            file.contains(&format!("http://127.0.0.1:{LOOPBACK_PORT}")),
            "{file}"
        );
    }

    #[test]
    fn host_from_url_strips_scheme_and_rejects_edge() {
        assert_eq!(
            host_from_front_door_url("https://Box.Example.com/path"),
            Some("box.example.com".into())
        );
        assert_eq!(
            host_from_front_door_url("box.example.com"),
            Some("box.example.com".into())
        );
        assert_eq!(host_from_front_door_url("https://skin.rosita.k2.dev"), None);
        assert_eq!(host_from_front_door_url("https://skin.rosita.k5.dev"), None, "k5.dev is ours too");
        assert_eq!(host_from_front_door_url("Skin.Rosita.K5.DEV"), None);
        assert_eq!(host_from_front_door_url("https://127.0.0.1"), None);
        assert_eq!(host_from_front_door_url(""), None);
    }

    #[test]
    fn mail_tls_alpn_blocks_direct_loud() {
        assert!(mail_tls_alpn_blocks_direct("running", "tls-alpn"));
        assert!(mail_tls_alpn_blocks_direct("installing", "tls-alpn"));
        assert!(mail_tls_alpn_blocks_direct("degraded", "tls-alpn"));
        assert!(!mail_tls_alpn_blocks_direct("running", "http-01"));
        assert!(!mail_tls_alpn_blocks_direct("disabled", "tls-alpn"));
        assert!(MAIL_TLS_ALPN_BLOCKS_DIRECT.contains("silent-steal"));
        assert!(MAIL_TLS_ALPN_BLOCKS_DIRECT.contains("re-enable mail"));
    }

    #[test]
    fn render_host_sites_without_port_80_use_host_443() {
        let file = render_caddyfile(&spec_hosts(
            Some("box.example.com"),
            Some("mail.acme.dev"),
            ":443",
            false,
        ));
        assert!(file.contains("box.example.com:443"), "{file}");
        assert!(file.contains("mail.acme.dev:443"), "{file}");
        assert!(!file.contains("http://box.example.com:80"), "{file}");
        assert!(!file.contains("http://mail.acme.dev:80"), "{file}");
        assert!(!file.contains("http://:443"), "{file}");
        assert_no_daemon_loop_via_38472(&file);
    }

    #[test]
    fn render_claiming_443_with_bind80_includes_acme_port_80() {
        let file = render_caddyfile(&spec_hosts(
            Some("box.example.com"),
            Some("mail.acme.dev"),
            ":443",
            true,
        ));
        assert!(file.contains("box.example.com:443"), "{file}");
        assert!(file.contains("mail.acme.dev:443"), "{file}");
        assert!(file.contains("http://box.example.com:80"), "{file}");
        assert!(file.contains("http://mail.acme.dev:80"), "{file}");
        assert!(!file.contains("http://:443"), "{file}");
        assert_no_daemon_loop_via_38472(&file);
    }

    /// prd-app-frame-ancestors-v1 §5 test 5 + FA7: every daemon route and
    /// every 403 carries the `?` framing lines; `@skinUi` (the helper sets
    /// its own per-App policy) does not; the mail site refuses all frames
    /// and stays recognisable as the mail site.
    #[test]
    fn render_frame_headers_on_daemon_routes_and_403s_not_skin_ui() {
        let csp = "\t\theader ?Content-Security-Policy \"frame-ancestors 'self' tauri://localhost http://tauri.localhost\"";
        let xfo = "\t\theader ?X-Frame-Options SAMEORIGIN";
        let mut ui_spec = spec_hosts(
            Some("box.example.com"),
            Some("mail.acme.dev"),
            ":443",
            true,
        );
        ui_spec.ui_port = Some(5173);
        for file in [
            render_caddyfile(&spec(None, None)),
            render_caddyfile(&spec(Some(5173), None)),
            render_caddyfile(&ui_spec),
        ] {
            let lines: Vec<&str> = file.lines().collect();
            let mut handles = 0;
            for (i, l) in lines.iter().enumerate() {
                if !l.starts_with("\thandle") {
                    continue;
                }
                // The block body: up to the matching `\t}`.
                let body: Vec<&str> = lines[i + 1..]
                    .iter()
                    .take_while(|b| **b != "\t}")
                    .copied()
                    .collect();
                if l.starts_with("\thandle @skinUi") {
                    assert!(
                        !body.iter().any(|b| b.contains("Frame-Options") || b.contains("frame-ancestors")),
                        "@skinUi must not get Caddy framing headers (FA7): {file}"
                    );
                    continue;
                }
                handles += 1;
                assert!(body.contains(&csp), "handle without CSP line: {l}\n{file}");
                assert!(body.contains(&xfo), "handle without XFO line: {l}\n{file}");
                assert_eq!(
                    body.iter().filter(|b| b.contains("Content-Security-Policy")).count(),
                    1,
                    "{l}\n{file}"
                );
            }
            assert!(handles >= 20, "too few handles checked ({handles}): {file}");
        }
        let file = render_caddyfile(&ui_spec);
        assert!(caddyfile_has_mail_site(&file, "mail.acme.dev"), "{file}");
        assert!(
            file.contains("\theader ?Content-Security-Policy \"frame-ancestors 'none'\"\n\theader ?X-Frame-Options DENY\n}"),
            "mail site refuses all frames: {file}"
        );
        // The unknown-Host :443 site has its own lines (FA7).
        let tail = file.split("\n:443 {\n").nth(1).expect(":443 site");
        assert!(tail.contains(csp) && tail.contains(xfo), "{tail}");
    }

    #[test]
    fn apply_without_caddy_is_caddy_missing() {
        with_temp_home(|| {
            // Per-thread lookup PATH: the process PATH is never changed.
            let err = crate::terminal::path_env::with_lookup_path("", || apply(60710).unwrap_err());
            assert!(err.contains("caddy_missing"), "{err}");
            assert!(
                err.contains("brew install caddy") || err.contains("apt install"),
                "{err}"
            );
        });
    }

    #[test]
    fn status_default_is_connect_not_applied() {
        with_temp_home(|| {
            let st = status().expect("status");
            assert_eq!(st.mode, "connect");
            assert_eq!(st.connect_url, CONNECT_URL_STUB);
            assert_eq!(st.listen, format!("127.0.0.1:{LOOPBACK_PORT}"));
            assert!(!st.applied);
            assert_eq!(st.nested.label, "skin");
            assert!(!st.nested.registered);
            assert!(st.ui_port.is_none());
        });
    }

    #[test]
    fn is_front_door_host_skin_prefix_and_nested_caddy_target() {
        // Hosts under this build's box zone (k2.dev in brand k2).
        let h = |s: &str| s.replace(".k2.dev", crate::hosts::ZONE_SUFFIX);
        assert!(is_front_door_host(&h("skin.dharma.k2.dev")));
        assert!(is_front_door_host(&h("Skin.DHARMA.k2.dev:443")));
        assert!(!is_front_door_host(&h("dharma.k2.dev")));
        assert!(!is_front_door_host(&h("agents.dharma.k2.dev")));

        let prev = crate::tunnel::subdomains::current();
        let mut targets = std::collections::HashMap::new();
        targets.insert("agents".into(), "127.0.0.1:38472".into());
        crate::tunnel::subdomains::store(crate::tunnel::subdomains::SubdomainMap {
            primary: "dharma".into(),
            targets,
        });
        assert!(
            is_front_door_host(&h("agents.dharma.k2.dev")),
            "nested label targeting Caddy loopback is the front door"
        );
        assert!(!is_front_door_host(&h("dharma.k2.dev")), "kingdom host is not");

        let mut spa = std::collections::HashMap::new();
        spa.insert("globex".into(), "127.0.0.1:3847".into());
        crate::tunnel::subdomains::store(crate::tunnel::subdomains::SubdomainMap {
            primary: "initech".into(),
            targets: spa,
        });
        assert!(
            !is_front_door_host(&h("globex.initech.k2.dev")),
            "nested label targeting the SPA is not the Caddy front door"
        );
        crate::tunnel::subdomains::store((*prev).clone());
    }

    /// A K5 server that kept `<label>.k2.dev` (blocker 3): the front door's
    /// nested host is under the zone the box is served in; with no list,
    /// the build's zone as before.
    #[test]
    fn brand_rule_the_front_door_host_follows_the_zone_the_box_is_served_in() {
        with_temp_home(|| {
            crate::tunnel::names::reset_for_test();
            let cfg = crate::tunnel::config::TunnelConfig { token: "k2c_front_door".into(), subdomain: "dharma".into(), ..Default::default() };
            crate::tunnel::config::save(&cfg).expect("save tunnel.json");
            assert_eq!(empty_nested_with_cfg().host, Some(format!("skin.{}", crate::hosts::box_host("dharma"))));
            if crate::brand::IS_OURS {
                let kept = crate::hosts::ZONES[..2].iter().copied().find(|z| *z != crate::hosts::ZONE).expect("our other zone");
                let body = format!(
                    r#"{{"names":[{{"zone":"{kept}","fqdn":"dharma.{kept}"}}],"primaryZone":"{kept}","namesVersion":1,"namesStatus":"ok"}}"#
                );
                assert_eq!(crate::tunnel::names::apply_json_for_test(&body, &cfg), crate::tunnel::names::ApplyOutcome::Replaced);
                assert_eq!(empty_nested_with_cfg().host, Some(format!("skin.dharma.{kept}")));
            }
            crate::tunnel::names::reset_for_test();
        });
    }
}
