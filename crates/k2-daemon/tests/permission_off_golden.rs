//! Permission cards (prd-agent-settings-cards-v1 rev 3, §2.4 / §13.1; vs-live
//! C1, C3, C8): "off = today, byte for byte" — the daemon half of the
//! off-goldens.
//!
//! The fixtures under `tests/golden/permission_off/daemon/` were captured from
//! the branch base BEFORE any permission-cards code existed. While the global
//! "Permission cards" switch is off (the default) — and for an agent whose own
//! "Can ask for permission cards" switch is off — everything below must stay
//! identical:
//!
//! - **walls/**: the agent-facing refusal for owner/admin walls, over the
//!   TCP port (passport as `?token=`, as the CLI sends it) and over the
//!   agent's own cell socket (passport as a Bearer): status line,
//!   Content-Type and body, byte for byte (a held 2xx answer is masked
//!   JSON). Covered (PRD rev 3.1 §13.1): every v1 card-able row (§5.2,
//!   with fixtures: a linked inbox and a hosted address in approval mode
//!   for the mail rows, a held App request, a switch-1 agent owning an App
//!   for apps.manage-full / apps.core), the dropped / covered / later rows
//!   of §5.4 an agent can hit (label transfer and vault widen with
//!   fixtures), and never rows from every area (§9, Appendix A).
//! - **thread/**: a choice card on its own Thread — the agent's ask, the
//!   owner's WS frame and the push payload for the post; `/cli/thread` items
//!   for the owner token, a Member login and the passport (TCP and cell),
//!   `/cli/thread/latest` and the read-state totals while it waits; the
//!   answer, its frame, its (empty) pushes and the items and totals after.
//!   Pushes go to a loopback fake gateway; wakes hit an `exec cat` shim.
//! - **unknown/**: `/cli/permission/*` (request, enabled, list, approve, note
//!   and the bare prefix) for every transport × caller kind × method (vs-live
//!   C1; PRD rev 3.1 §13.1): no credential, a bad token, the owner token,
//!   Owner / Admin / Member logins, an
//!   App pass and an agent passport on the loopback port and on the Connect
//!   tunnel ingress; the same passport on the cell socket; GET, POST, PUT
//!   and DELETE. Today they answer exactly as any
//!   unknown `/cli` route does (the 405 guard, `route_unclassified`, the cell
//!   socket's codeless 403), and they must keep doing so while off.
//! - **teaching/**: the k2-cli `SKILL.md`, the `.k2/skills/` listing and the
//!   composed `.k2/AGENTS.md` for a fresh test workspace (the k2-cli skill must
//!   be byte-identical in every state, PRD §11.4).
//! - **boot_status.txt**: the `/boot-status` key names and the `features` list
//!   (no `permission-cards-v1` while off). `virtual-desktop-v1` is listed on
//!   Linux only: asserted per OS and left out of the capture.
//!
//! Normalizer (documented; it replaces values, never drops a field or line):
//! the temp `$HOME`, workspace ids and paths, session ids, passports, the
//! daemon's version string and ports, any other UUID-shaped string
//! (`<UUID>`), held-request ids (`w_…` → `<W_ID>`, `out_…` → `<OUT_ID>`),
//! the AGENTS.md `GENERATED at <ts>` stamp, and in structured (JSON)
//! captures the VALUES of [`VOLATILE_KEYS`] (clocks, counters, ports).
//!
//! Modes: plain `cargo test -p k2-daemon --test permission_off_golden`
//! compares and fails loudly on any difference or missing fixture.
//! `PERMISSION_GOLDEN_BLESS=1` (re)captures — only ever from a base WITHOUT
//! cards code (lane I re-captures at S10 when other lanes legitimately change
//! these surfaces).
//!
//! Named exceptions (PRD §2.4, vs-live C8), asserted elsewhere and NOT
//! covered here: the Thread card hygiene fixes (§6.10), the keep-as-mine
//! floor (§6.9), the people-facing `permissionCards` key in
//! `/cli/settings/get`, and the `handle_access` toggle-list error string.
//! One wall's hint was re-captured on purpose: `hire_off` (0.46.17) also says
//! how a person turns permission cards on, since with them off no card can
//! go up (`hire_routes::hire_off_hint`); still no `permission` object.
//! Re-captured on purpose too (0.46.17, the owner's standing rule that a
//! person who must change something gets a one-tap card): an agent's held
//! App answer (`walls/v1_apps_*`) now carries K2's own `apps.approve` card
//! in `card` (raised, on its Thread, who it went to) with the Beta off, and
//! its hints name the card. Still no `permission` object.
//! Re-captured on purpose (0.46.18, App role papercut 1, `acting_as`): an
//! `owner_only` / `app_users_off` refusal on `/cli/skin/…` or `/cli/app/…`
//! to a passport adds `error.actingAs` and ends its hint with "This terminal
//! acts as agent @<handle> …" (`a2_apps_approve`, `a3_app_role_caps`,
//! `dropped_app_remote_pass_rotate`, `dropped_apps_exception`,
//! `dropped_app_room_names`). Still no `permission` object.
//! One `/boot-status` key was added on purpose (0.46.17, Agent Isolation M1):
//! `agentIsolation` (the per-agent cgroup identity and the Landlock ABI;
//! nothing about permission cards), so `boot_status.txt` lists it.
//! One more `/boot-status` key was added on purpose (SOC 2 report card
//! B-8): `startedAt` (the daemon's start time on the full views; nothing
//! about permission cards), so `boot_status.txt` lists it.
//! Two `/boot-status` features were added on purpose (0.46.20, the Agent
//! tab's switches from a phone): `agent-access-write-v1` and
//! `agent-access-signed-on-v1` (nothing about permission cards).
//! One more `/boot-status` feature was added on purpose (0.47.0, the K5
//! Admin Agent's setup line in first-run, 3ea2d002a6):
//! `admin-agent-setup-v1` (nothing about permission cards).
//!
//! No vault, keychain, real `~/.k2` or running daemon is touched: `$HOME` is
//! a short temp dir under /tmp (Unix socket paths are length-capped).
// The table runs over the per-cell Unix socket (cell_server::serve_cell); on
// Windows cells reach the same gate over the TCP arm (cell_uds is a stub there).
#![cfg(unix)]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener as StdTcpListener, TcpStream as StdTcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Mutex as StdMutex, OnceLock};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use k2_core::db::schema::WorkspaceSession;
use k2_core::session::SessionId;
use k2_daemon::session_token::{CredMode, HookPrincipal, Provider};
use k2_daemon::test_harness;
use rusqlite::params;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

static TEST_LOCK: StdMutex<()> = StdMutex::new(());
const OWNER: &str = "owner-token-permission-off-golden";

// ── env ──────────────────────────────────────────────────────────────

struct Env {
    home: PathBuf,
    prev_home: Option<std::ffi::OsString>,
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl Drop for Env {
    fn drop(&mut self) {
        match self.prev_home.take() {
            Some(p) => std::env::set_var("HOME", p),
            None => std::env::remove_var("HOME"),
        }
        for k in ["K2_COMPUTE", "K2_APPS", k2_daemon::apps::guarded::TEST_ENGINE_ENV, k2_core::push::ENV_GATEWAY_URL, k2_core::push::ENV_GATEWAY_TOKEN] {
            std::env::remove_var(k);
        }
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn setup() -> Env {
    let guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Never inherit a real session's switches or identity.
    for (k, _) in std::env::vars() {
        if k.starts_with("K2_") || k.starts_with("K2SO_") {
            std::env::remove_var(k);
        }
    }
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let home = k2_core::test_env::short_tmp(format!("k2pog{:x}", nanos % 0xffff_ffff));
    std::fs::create_dir_all(&home).unwrap();
    let home = dunce::canonicalize(&home).unwrap();
    let env = Env { prev_home: std::env::var_os("HOME"), home: home.clone(), _guard: guard };
    std::env::set_var("HOME", &home);
    // These are the "permission cards OFF" goldens. The setting defaults on
    // from 0.46.11, so this harness turns it off explicitly: stored off (an
    // owner's choice, so no settings write here turns it back on) and the
    // process switch off.
    k2_core::app_settings::update(serde_json::json!({ "permissionCards": false })).expect("store permission cards off");
    k2_core::permission::gate::set_server_switch(false);
    assert!(!k2_core::app_settings::load().permission_cards, "the off-goldens run with the setting off");
    assert!(!k2_core::permission::gate::server_on(), "the off-goldens run with the gate off");
    env
}

// ── golden files ─────────────────────────────────────────────────────

fn golden_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/permission_off/daemon")
}

fn blessing() -> bool {
    std::env::var("PERMISSION_GOLDEN_BLESS").as_deref() == Ok("1")
}

/// Compare `got` with the golden at `rel` (or write it when blessing).
/// Differences are collected so one run reports every drifted case.
struct Goldens {
    failures: Vec<String>,
    seen: Vec<PathBuf>,
}

impl Goldens {
    fn new() -> Self {
        Goldens { failures: Vec::new(), seen: Vec::new() }
    }

    fn check(&mut self, rel: &str, got: &str) {
        self.check_words(rel, &in_k2_words(got));
    }

    /// [`check`] with `got` compared as it is, in this build's own words
    /// (a brand's own teaching goldens, [`teaching_dir`]).
    fn check_words(&mut self, rel: &str, got: &str) {
        // Golden names end in .txt or .golden: the repo's .gitignore ignores
        // names like AGENTS.md / SKILL.md / CLAUDE.md, and an ignored golden
        // passes locally but is never committed (the mini run then fails).
        assert!(
            rel.ends_with(".txt") || rel.ends_with(".golden"),
            "golden file {rel:?} must end in .txt or .golden so .gitignore can't drop it"
        );
        let path = golden_root().join(rel);
        self.seen.push(path.clone());
        if blessing() {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, got).unwrap();
            return;
        }
        match std::fs::read_to_string(&path) {
            Err(e) => self.failures.push(format!(
                "{rel}: no golden ({e}); capture it from a base without cards code with PERMISSION_GOLDEN_BLESS=1"
            )),
            Ok(want) if want == got => {}
            Ok(want) => self.failures.push(format!("{rel} differs from today's answer\n--- want\n{want}\n--- got\n{got}")),
        }
    }

    /// Every golden on disk under `dir` was compared: a dropped or renamed
    /// case fails instead of silently shrinking the net.
    fn assert_complete(&mut self, dir: &str) {
        if blessing() {
            return;
        }
        let root = golden_root().join(dir);
        let mut on_disk = Vec::new();
        collect_files(&root, &mut on_disk);
        for f in on_disk {
            if !self.seen.contains(&f) {
                self.failures.push(format!("{}: golden on disk but no case compared it", f.display()));
            }
        }
    }

    fn finish(self) {
        if blessing() {
            eprintln!("blessed {} golden files under {}", self.seen.len(), golden_root().display());
            return;
        }
        assert!(
            self.failures.is_empty(),
            "{} off-golden failure(s):\n\n{}",
            self.failures.len(),
            self.failures.join("\n\n")
        );
    }
}

/// The goldens are brand k2's words. Another brand's build says its own
/// product and command name there (`PRODUCT_NAME`, `CLI_NAME`); this puts
/// brand k2's back, as whole words only (never inside a longer word, a
/// path, a host or an identifier: `k5-cli`, `~/.k5`, `k5.dev`, `K5_…`), so
/// everything else still compares byte for byte. Brand k2: the text itself.
fn in_k2_words(text: &str) -> String {
    use k2_core::brand::brand_text::{SOURCE_NAME, SOURCE_PRODUCT};
    use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
    fn put_back(t: &str, from: &str, to: &str) -> String {
        let mut out = String::with_capacity(t.len());
        let mut last = 0;
        for (i, _) in t.match_indices(from) {
            let before = t[..i].chars().next_back();
            let mut after = t[i + from.len()..].chars();
            let ends = match after.next() {
                None => true,
                // A period ends it (`K5.`); a name goes on after one (`k5.dev`).
                Some('.') => !after.next().is_some_and(char::is_alphanumeric),
                Some(c) => !(c.is_alphanumeric() || "_-/~".contains(c)),
            };
            if ends && !before.is_some_and(|c| c.is_alphanumeric() || "_-./~$".contains(c)) {
                out.push_str(&t[last..i]);
                out.push_str(to);
                last = i + from.len();
            }
        }
        out.push_str(&t[last..]);
        out
    }
    if CLI_NAME == SOURCE_NAME && PRODUCT_NAME == SOURCE_PRODUCT {
        return text.to_string();
    }
    put_back(&put_back(text, PRODUCT_NAME, SOURCE_PRODUCT), CLI_NAME, SOURCE_NAME)
}

/// Where this build's teaching goldens are: `teaching/` (brand k2's), or a
/// brand's own `teaching-<brand id>/`. The teaching is the brand's own
/// text, not only its names (brand k5: the k5-cli skill beside k2-cli, the
/// old-name note, its checksum and brand lines), so another brand keeps
/// its own capture, compared as it is; within a brand it must still be
/// byte for byte the same in every state (PRD §11.4).
fn teaching_dir() -> String {
    match k2_core::brand::BRAND_ID {
        "k2" => "teaching".to_string(),
        id => format!("teaching-{id}"),
    }
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_files(&p, out);
        } else {
            out.push(p);
        }
    }
}

// ── normalizer ───────────────────────────────────────────────────────

struct Norm {
    subs: Vec<(String, String)>,
}

impl Norm {
    fn apply(&self, s: &str) -> String {
        let mut t = s.to_string();
        // Longest first so a path is replaced before its prefix.
        let mut subs = self.subs.clone();
        subs.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        for (from, to) in &subs {
            if !from.is_empty() {
                t = t.replace(from.as_str(), to);
            }
        }
        replace_prefixed_ids(&replace_uuids(&t))
    }
}

/// Any remaining 8-4-4-4-12 hex string → `<UUID>`. UUIDs are ASCII, so
/// the text is scanned in ASCII runs and other characters pass through.
fn replace_uuids(s: &str) -> String {
    let mut res = String::with_capacity(s.len());
    let mut rest = s;
    while !rest.is_empty() {
        let ascii_end = rest.find(|c: char| !c.is_ascii()).unwrap_or(rest.len());
        res.push_str(&replace_uuids_ascii(&rest[..ascii_end]));
        rest = &rest[ascii_end..];
        if let Some(c) = rest.chars().next() {
            res.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    res
}

fn replace_uuids_ascii(s: &str) -> String {
    debug_assert!(s.is_ascii());
    let b = s.as_bytes();
    let shape = [8usize, 4, 4, 4, 12];
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    'outer: while i < b.len() {
        let mut j = i;
        for (n, len) in shape.iter().enumerate() {
            for _ in 0..*len {
                if j >= b.len() || !b[j].is_ascii_hexdigit() {
                    out.push(b[i] as char);
                    i += 1;
                    continue 'outer;
                }
                j += 1;
            }
            if n < 4 {
                if j >= b.len() || b[j] != b'-' {
                    out.push(b[i] as char);
                    i += 1;
                    continue 'outer;
                }
                j += 1;
            }
        }
        let before_ok = i == 0 || !b[i - 1].is_ascii_hexdigit();
        let after_ok = j >= b.len() || !b[j].is_ascii_hexdigit();
        if before_ok && after_ok {
            out.push_str("<UUID>");
            i = j;
        } else {
            out.push(b[i] as char);
            i += 1;
        }
    }
    out
}

// ── transports ───────────────────────────────────────────────────────

struct Resp {
    status_line: String,
    content_type: String,
    body: String,
}

fn parse_resp(text: &str) -> Resp {
    let status_line = text.lines().next().unwrap_or_else(|| panic!("no status line: {text:?}")).trim_end().to_string();
    assert!(status_line.starts_with("HTTP/1."), "not an HTTP response: {text:?}");
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((text, ""));
    let content_type = head
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("content-type").then(|| v.trim().to_string())
        })
        .unwrap_or_default();
    Resp { status_line, content_type, body: body.to_string() }
}

fn tcp_blocking(port: u16, method: &str, pq: &str, body: Option<String>) -> Resp {
    let mut s = StdTcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let raw = match body {
        Some(b) => format!(
            "{method} {pq} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}",
            b.len()
        ),
        None => format!("{method} {pq} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"),
    };
    s.write_all(raw.as_bytes()).unwrap();
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => out.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => break,
            Err(e) => panic!("{method} {pq}: {e}"),
        }
    }
    parse_resp(&String::from_utf8_lossy(&out))
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// TCP with `token` as `?token=` (the CLI's form), or no credential.
async fn tcp(port: u16, method: &str, path_q: &str, token: Option<&str>, body: Option<&str>) -> Resp {
    let pq = match token {
        Some(t) => {
            let sep = if path_q.contains('?') { '&' } else { '?' };
            format!("{path_q}{sep}token={}", enc(t))
        }
        None => path_q.to_string(),
    };
    let method = method.to_string();
    let body = body.map(str::to_string);
    tokio::task::spawn_blocking(move || tcp_blocking(port, &method, &pq, body)).await.unwrap()
}

/// The agent's own cell socket, passport as a Bearer (the CLI's UDS form).
async fn cell(sock: &Path, method: &str, path_q: &str, bearer: &str, body: Option<&str>) -> Resp {
    let raw = match body {
        Some(b) => format!(
            "{method} {path_q} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {bearer}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}",
            b.len()
        ),
        None => format!("{method} {path_q} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {bearer}\r\n\r\n"),
    };
    let mut stream = UnixStream::connect(sock).await.expect("connect cell socket");
    stream.write_all(raw.as_bytes()).await.expect("write request");
    stream.flush().await.ok();
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match stream.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => break,
        }
    }
    parse_resp(&String::from_utf8_lossy(&buf))
}

fn render(label: &str, method: &str, path_q: &str, body: Option<&str>, r: &Resp) -> String {
    format!(
        "## {label}\n> {method} {path_q}\n> body: {}\n{}\ncontent-type: {}\n{}\n",
        body.unwrap_or(""),
        r.status_line,
        r.content_type,
        r.body
    )
}

// ── structured captures (Thread items, frames, pushes) ───────────────

/// Keys whose values are clocks, counters or per-run tokens. Their VALUES
/// become `"<key>"`; the key itself is kept, so a field that appears or
/// disappears still fails the golden.
const VOLATILE_KEYS: &[&str] = &[
    "created_at",
    "createdAt",
    "updated_at",
    "updatedAt",
    "expiresAt",
    "expires_at",
    "answeredAt",
    "requestedAt",
    "at",
    "rev",
    "instanceId",
    "badgeKey",
    "lastActivityAt",
    "ts",
    // An App's loopback front port (allocated per run).
    "frontPort",
];

fn mask_volatile(v: &mut Value) {
    match v {
        Value::Object(m) => {
            for (k, x) in m.iter_mut() {
                if VOLATILE_KEYS.contains(&k.as_str()) && !x.is_null() {
                    *x = Value::String(format!("<{k}>"));
                } else {
                    mask_volatile(x);
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(mask_volatile),
        _ => {}
    }
}

/// A JSON body, volatile values masked, pretty-printed (keys are already
/// sorted: serde_json has no preserve_order here).
fn json_text(body: &str) -> String {
    match serde_json::from_str::<Value>(body) {
        Ok(mut v) => {
            mask_volatile(&mut v);
            serde_json::to_string_pretty(&v).unwrap()
        }
        Err(_) => body.to_string(),
    }
}

fn render_json(label: &str, method: &str, path_q: &str, body: Option<&str>, r: &Resp) -> String {
    format!(
        "## {label}\n> {method} {path_q}\n> body: {}\n{}\ncontent-type: {}\n{}\n",
        body.unwrap_or(""),
        r.status_line,
        r.content_type,
        json_text(&r.body)
    )
}

/// A wall's answer: a refusal byte for byte; a held 2xx answer (it carries
/// request ids and clocks) as masked JSON.
fn render_wall(label: &str, method: &str, path_q: &str, body: Option<&str>, r: &Resp) -> String {
    if r.status_line.contains(" 20") {
        render_json(label, method, path_q, body, r)
    } else {
        render(label, method, path_q, body, r)
    }
}

/// One wall over TCP and the agent's cell socket, checked as `walls/<id>.txt`.
#[allow(clippy::too_many_arguments)]
async fn wall_case(
    g: &mut Goldens,
    norm: &Norm,
    port: u16,
    sock: &Path,
    passport: &str,
    id: &str,
    action: &str,
    method: &str,
    path_q: &str,
    body: Option<&str>,
) {
    let t = tcp(port, method, path_q, Some(passport), body).await;
    let c = cell(sock, method, path_q, passport, body).await;
    let text = format!(
        "# {id} — stands for catalog row `{action}`\n{}{}",
        render_wall("tcp (agent passport)", method, path_q, body, &t),
        render_wall("cell socket (same passport)", method, path_q, body, &c),
    );
    g.check(&format!("walls/{id}.txt"), &norm.apply(&text));
}

/// `w_<12 hex>` (held App requests) and `out_<hex>` (held mail sends) → a
/// placeholder; both are random per run.
fn replace_prefixed_ids(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    'scan: while !rest.is_empty() {
        for (prefix, tag) in [("w_", "<W_ID>"), ("out_", "<OUT_ID>")] {
            if let Some(after) = rest.strip_prefix(prefix) {
                let before_ok = out.chars().last().is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_');
                let n = after.bytes().take_while(|b| b.is_ascii_hexdigit()).count();
                if before_ok && n >= 8 {
                    out.push_str(tag);
                    rest = &after[n..];
                    continue 'scan;
                }
            }
        }
        let c = rest.chars().next().unwrap();
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

// The fake push gateway (loopback; nothing leaves the machine): every
// `/push/dispatch` body the daemon POSTs. Pattern from
// tests/thread_read_integration.rs.
fn gateway_calls() -> &'static StdMutex<Vec<Value>> {
    static CALLS: OnceLock<StdMutex<Vec<Value>>> = OnceLock::new();
    CALLS.get_or_init(|| StdMutex::new(Vec::new()))
}

fn ensure_fake_gateway() {
    static URL: OnceLock<String> = OnceLock::new();
    let url = URL.get_or_init(|| {
        let listener = StdTcpListener::bind("127.0.0.1:0").expect("bind fake gateway");
        let port = listener.local_addr().expect("addr").port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                std::thread::spawn(move || serve_gateway(stream));
            }
        });
        format!("http://127.0.0.1:{port}")
    });
    std::env::set_var(k2_core::push::ENV_GATEWAY_URL, url);
    std::env::set_var(k2_core::push::ENV_GATEWAY_TOKEN, "fake-gateway-token");
}

fn serve_gateway(stream: StdTcpStream) {
    let mut reader = BufReader::new(stream.try_clone().expect("clone"));
    let mut len = 0usize;
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let l = line.trim_end();
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                len = v.trim().parse().unwrap_or(0);
            }
        }
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).expect("gateway body");
    let v: Value = serde_json::from_slice(&body).expect("gateway got JSON");
    gateway_calls().lock().expect("calls").push(v);
    let reply = r#"{"results":[]}"#;
    let mut out = stream;
    let _ = out.write_all(
        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len())
            .as_bytes(),
    );
}

fn gateway_mark() -> usize {
    gateway_calls().lock().expect("calls").len()
}

/// Whole dispatch bodies since `mark` for conversation `conv`: waits up to
/// 8 s for `want` of them, then (want = 0) a fixed 1.5 s quiet window.
async fn pushes_since(mark: usize, conv: &str, want: usize) -> Vec<Value> {
    let deadline = Instant::now() + Duration::from_secs(if want == 0 { 2 } else { 8 });
    if want == 0 {
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
    loop {
        let got: Vec<Value> = gateway_calls().lock().expect("calls")[mark..]
            .iter()
            .filter(|c| c["payload"]["data"]["conversationId"] == conv)
            .cloned()
            .collect();
        if got.len() >= want || Instant::now() > deadline {
            return got;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

type WsSocket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn open_ws(port: u16, conv: &str, token: &str) -> WsSocket {
    let url = format!("ws://127.0.0.1:{port}/cli/overlay/events?conversation={conv}&token={}", enc(token));
    let (ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap_or_else(|e| panic!("overlay WS for {conv}: {e}"));
    ws
}

/// The Thread frame for doc `id` (activity frames and pings skipped).
async fn frame_for(ws: &mut WsSocket, id: &str, what: &str) -> Value {
    use tokio_tungstenite::tungstenite::Message;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let msg = tokio::time::timeout(left, ws.next())
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for the overlay frame: {what}"))
            .unwrap_or_else(|| panic!("overlay WS closed waiting for: {what}"))
            .unwrap_or_else(|e| panic!("overlay WS error waiting for {what}: {e}"));
        if let Message::Text(t) = msg {
            let f: Value = serde_json::from_str(&t).unwrap_or_else(|e| panic!("frame JSON ({e}): {t}"));
            if f["collection"] == "thread" && f["id"] == id {
                return f;
            }
        }
    }
}

// ── fixtures ─────────────────────────────────────────────────────────

struct Ws {
    id: String,
    path: PathBuf,
}

fn seed_ws(env: &Env, handle: &str) -> Ws {
    let path = env.home.join(format!("ws-{handle}"));
    std::fs::create_dir_all(&path).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", params![id, handle, path.to_string_lossy()])
        .unwrap();
    Ws { id, path }
}

// ── the cases ────────────────────────────────────────────────────────

/// One agent wall per Appendix A area (and a few areas twice). `id` names
/// the golden file; `action` is the catalog row it stands for.
struct Wall {
    id: &'static str,
    action: &'static str,
    method: &'static str,
    path_q: &'static str,
    body: Option<&'static str>,
}

const WALLS: &[Wall] = &[
    // A1 · agent switches and connections
    Wall { id: "a1_compute_use", action: "compute.use", method: "GET", path_q: "/cli/compute/nodes", body: None },
    Wall {
        id: "a1_connections_add",
        action: "connections.add to=",
        method: "POST",
        path_q: "/cli/connections?action=add&target=pog-sales",
        body: None,
    },
    Wall { id: "a1_projects_manage", action: "projects.manage", method: "POST", path_q: "/cli/project-group/create", body: Some(r#"{"name":"pog-demo"}"#) },
    Wall { id: "a1_agents_manage", action: "agents.manage", method: "POST", path_q: "/cli/sidecar/new", body: Some("{}") },
    // `k2 sessions open` (prd-workspace-sessions-cli-v1 WS-T8): the same
    // switch-off refusal as sidecar new, no `permission` object while off.
    Wall { id: "a1_agents_manage_open", action: "agents.manage", method: "POST", path_q: "/cli/sessions/open", body: Some("{}") },
    // 0.46.12: hiring is its own switch (`hire_off` before anything is written).
    Wall { id: "a1_agents_hire", action: "agents.hire", method: "POST", path_q: "/cli/agents/hire", body: Some("{}") },
    Wall { id: "a1_mail_manage", action: "mail.manage", method: "GET", path_q: "/cli/mail/doctor", body: None },
    Wall { id: "a1_dns_manage", action: "dns.manage", method: "GET", path_q: "/cli/dns/records", body: None },
    Wall { id: "a1_db_agent_access", action: "db.agent-access level=", method: "POST", path_q: "/cli/db/create", body: Some("{}") },
    Wall {
        id: "a1_agent_access_set",
        action: "(never: the switches themselves)",
        method: "POST",
        path_q: "/cli/agent-access/set",
        body: Some(r#"{"workspace":"{ws}","toggle":"compute","value":true}"#),
    },
    // A2 · held requests and proposals
    Wall { id: "a2_apps_approve", action: "apps.approve request=", method: "POST", path_q: "/cli/app/approve", body: None },
    Wall { id: "a2_sources_approve", action: "sources.approve source=", method: "POST", path_q: "/cli/sources/approve", body: Some("{}") },
    Wall { id: "a2_clone_approve", action: "clone.approve proposal=", method: "POST", path_q: "/cli/clone-proposal/approve", body: None },
    // A3 · Apps
    Wall { id: "a3_app_role_caps", action: "app.role-caps", method: "POST", path_q: "/cli/skin/roles/room", body: Some("{}") },
    // A4 · compute (0.46.20: remove is a card now, `compute.node.remove`;
    // its refusal with cards off is unchanged, byte for byte)
    Wall { id: "a4_compute_node_remove", action: "compute.node.remove node=", method: "POST", path_q: "/cli/compute/nodes/remove", body: Some("{}") },
    // A5 · vault
    Wall { id: "a5_vault_reveal", action: "(never: vault reveal)", method: "POST", path_q: "/cli/vault/reveal", body: None },
    // A6 · Sew
    Wall { id: "a6_sew_purge", action: "(never: Sew purge)", method: "POST", path_q: "/cli/sew/server/uninstall", body: Some(r#"{"purge":true}"#) },
    // A7 · mail
    Wall { id: "a7_mail_config_set", action: "mail.rules (manage gate first)", method: "POST", path_q: "/cli/mail/config/set", body: Some("{}") },
    // A8 · DNS, domains, certs
    Wall { id: "a8_dns_zone_create", action: "(later/never: dns zone create)", method: "POST", path_q: "/cli/dns/zones/create", body: Some("{}") },
    // A9 · teams and hire
    Wall { id: "a9_team_hire", action: "team.hire template=", method: "POST", path_q: "/cli/agent-instances/hire", body: Some("{}") },
    // A10 · clone
    Wall { id: "a10_users_set_can_clone", action: "(never: users/set-can-clone)", method: "POST", path_q: "/cli/users/set-can-clone", body: None },
    // A11 · Gardens and sources
    Wall { id: "a11_garden_keep_mine", action: "garden.keep-mine widget= version=", method: "POST", path_q: "/cli/zen/widget/claim", body: Some("{}") },
    // A12 · misc
    Wall { id: "a12_usage_limits_refresh", action: "usage.limits-refresh", method: "POST", path_q: "/cli/usage/limits/refresh", body: None },
    Wall { id: "a12_tickets_settings", action: "(never: tickets settings)", method: "POST", path_q: "/cli/tickets/settings", body: Some("{}") },
    // A13 · box-level (all never)
    Wall { id: "a13_tunnel_start", action: "(never: tunnel start)", method: "POST", path_q: "/cli/tunnel/start", body: None },
    Wall { id: "a13_users_add", action: "(never: users add)", method: "POST", path_q: "/cli/users/add", body: None },
    Wall { id: "a13_daemon_restart", action: "(never: daemon restart)", method: "POST", path_q: "/cli/daemon/restart", body: None },
    Wall {
        id: "a13_settings_owner_key",
        action: "(never: the global switch / owner-only settings keys)",
        method: "POST",
        path_q: "/cli/settings/update",
        body: Some(r#"{"computePreview":true}"#),
    },
    Wall { id: "a13_root_helper_update", action: "(never: root helper update)", method: "POST", path_q: "/cli/root-helper/update", body: None },
    // ── rev 3.1 §13.1: the rest of the v1 card-able rows (§5.2) ──
    Wall { id: "v1_compute_operate", action: "compute.operate", method: "POST", path_q: "/cli/compute/admin/propose", body: Some("{}") },
    Wall { id: "v1_compute_manage", action: "compute.manage", method: "POST", path_q: "/cli/compute/nodes/retire", body: Some("{}") },
    Wall { id: "v1_apps_build", action: "apps.build", method: "POST", path_q: "/cli/app/exception", body: Some(r#"{"on":false}"#) },
    Wall { id: "v1_chat_manage", action: "chat.manage", method: "POST", path_q: "/cli/sew/server/disable", body: Some("{}") },
    Wall {
        id: "v1_vault_manage",
        action: "vault.manage",
        method: "POST",
        path_q: "/cli/vault/set",
        body: Some(r#"{"name":"POG_SRV","scope":"server","valueB64":"eA=="}"#),
    },
    Wall { id: "v1_gardens_manage_zen", action: "gardens.manage", method: "POST", path_q: "/cli/zen/widget/preview", body: Some("{}") },
    Wall { id: "v1_gardens_manage_sources", action: "gardens.manage", method: "POST", path_q: "/cli/sources/pin", body: Some("{}") },
    Wall {
        id: "v1_connections_not_connected",
        action: "connections.add to=",
        method: "POST",
        path_q: "/cli/workspace/msg?workspace=pog-sales&text=hi",
        body: None,
    },
    Wall { id: "v1_mail_approvals_approve", action: "mail.approve (the approve route itself)", method: "POST", path_q: "/cli/mail/approvals/approve", body: Some("{}") },
    Wall { id: "v1_apps_approve_held", action: "apps.approve request=", method: "POST", path_q: "/cli/app/build", body: Some(r#"{"folder":"pog-app"}"#) },
    Wall { id: "v1_garden_proposal_approve", action: "garden.proposal.approve", method: "POST", path_q: "/cli/zen/proposals/approve", body: Some("{}") },
    Wall { id: "v1_compute_admin_approve", action: "compute.admin-approve", method: "POST", path_q: "/cli/compute/admin/approve", body: Some("{}") },
    // 0.46.18: `k2 compute node pinned-only <node> on` by an agent (the
    // refusal is the same `owner_only` as before; with cards on it names
    // `compute.node.pinned-only node= on=`).
    Wall {
        id: "v1_compute_node_pinned_only",
        action: "compute.node.pinned-only node= on=",
        method: "POST",
        path_q: "/cli/compute/nodes/pinned-only",
        body: Some(r#"{"node":"pog-n1","on":true}"#),
    },
    // ── dropped / covered / later rows (§5.4) ──
    Wall { id: "dropped_agent_rename", action: "(dropped: agent.rename)", method: "POST", path_q: "/cli/agent/identity", body: Some(r#"{"handle":"pog"}"#) },
    Wall { id: "dropped_publish_frame", action: "(dropped: publish.frame)", method: "POST", path_q: "/cli/publish/frame", body: Some("{}") },
    Wall { id: "dropped_app_resume", action: "(dropped: app.resume)", method: "POST", path_q: "/cli/app/resume", body: Some("{}") },
    Wall { id: "dropped_app_remote_pass_rotate", action: "(dropped: app.remote-pass.rotate)", method: "POST", path_q: "/cli/app/remote-pass/rotate", body: Some("{}") },
    Wall { id: "dropped_app_guest_rooms", action: "(dropped: app.guest-rooms)", method: "POST", path_q: "/cli/app/grant", body: Some(r#"{"kind":"guests-rooms"}"#) },
    Wall { id: "dropped_app_room_names", action: "(dropped: app.room-names)", method: "POST", path_q: "/cli/app/room-names", body: Some("{}") },
    Wall { id: "dropped_apps_exception", action: "(dropped: apps.exception)", method: "POST", path_q: "/cli/app/exception", body: Some(r#"{"on":true}"#) },
    Wall { id: "dropped_team_link", action: "(dropped: team.link)", method: "POST", path_q: "/cli/agent-teams/link", body: Some("{}") },
    Wall { id: "dropped_mail_inbox_access", action: "(dropped: mail.inbox-access)", method: "POST", path_q: "/cli/mail/access/grant", body: Some("{}") },
    Wall {
        id: "dropped_sources_field_limits",
        action: "(dropped: sources.field-limits)",
        method: "POST",
        path_q: "/cli/sources/edit",
        body: Some(r#"{"name":"x","set":{"viewers":[]}}"#),
    },
    Wall { id: "dropped_garden_widget_resume", action: "(later: garden.widget.resume)", method: "POST", path_q: "/cli/zen/widget/resume", body: Some("{}") },
    Wall { id: "dropped_compute_grant", action: "compute.grant node= max-time= (0.46.17)", method: "POST", path_q: "/cli/compute/grants/set", body: Some("{}") },
    Wall { id: "dropped_compute_node_pause", action: "(dropped: compute.node.pause)", method: "POST", path_q: "/cli/compute/nodes/pause", body: Some("{}") },
    Wall { id: "dropped_domain_apex_add", action: "(covered by dns.manage: domain.apex.add)", method: "POST", path_q: "/cli/domains", body: Some("{}") },
    // ── never rows (§9) ──
    Wall { id: "never_garden_lock", action: "(never: the Garden lock)", method: "POST", path_q: "/cli/zen/garden/lock", body: Some("{}") },
    Wall { id: "never_compute_local_enable", action: "(never: this Mac as a node)", method: "POST", path_q: "/cli/compute/local/enable", body: Some("{}") },
    Wall { id: "never_mail_server_uninstall", action: "(never: mail uninstall)", method: "POST", path_q: "/cli/mail/server/uninstall", body: Some("{}") },
    Wall { id: "never_certs_upload", action: "(never: certs upload)", method: "POST", path_q: "/cli/certs/upload", body: Some("{}") },
    Wall { id: "never_team_retire", action: "(never: team retire)", method: "POST", path_q: "/cli/agent-instances/retire", body: Some("{}") },
    Wall { id: "never_heartbeat_list_all", action: "(no: heartbeat list-all)", method: "GET", path_q: "/cli/heartbeat/list-all", body: None },
    Wall { id: "never_api_keys_create", action: "(never: API keys)", method: "POST", path_q: "/cli/api-keys/create", body: Some("{}") },
    Wall { id: "never_settings_reset", action: "(never: settings reset)", method: "POST", path_q: "/cli/settings/reset", body: Some("{}") },
    Wall { id: "never_hooks_install", action: "(never: hooks install)", method: "POST", path_q: "/cli/hooks/install", body: Some("{}") },
    Wall { id: "never_presence_kick", action: "(never: presence kick)", method: "POST", path_q: "/cli/presence/kick", body: Some("{}") },
    Wall { id: "never_federation_pair_confirm", action: "(never: federation pairing)", method: "POST", path_q: "/cli/federation/pair/confirm", body: Some("{}") },
];

/// `/cli/permission/*` paths: each must answer as an unknown route today.
const PERMISSION_PATHS: &[&str] = &[
    "/cli/permission",
    "/cli/permission/request",
    "/cli/permission/enabled",
    "/cli/permission/list",
    "/cli/permission/approve",
    "/cli/permission/note",
];
const METHODS: &[&str] = &["GET", "POST", "PUT", "DELETE"];

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn permission_cards_off_is_today_byte_for_byte() {
    let env = setup();
    // Compute and Apps must be on to reach their walls (else every compute
    // route is a 404 `compute_disabled` and every App route a 404
    // `apps_disabled`); everything else stays at today's defaults.
    std::env::set_var("K2_COMPUTE", "1");
    std::env::set_var("K2_APPS", "1");
    // The fixtures are a box with no App engine: `/boot-status` adds
    // `appEngine` and `appRehost` on one that has it (0.46.4), and a temp
    // HOME doesn't hide `/usr/local/libexec/k2-app-engine`.
    std::env::set_var(k2_daemon::apps::guarded::TEST_ENGINE_ENV, "absent");
    // Thread pushes go to a loopback fake gateway; a person's post or answer
    // wakes the agent, which is an `exec cat` shim (never a real CLI).
    ensure_fake_gateway();
    let _shim = k2_core::test_env::AgentShim::install();
    let d = test_harness::start(OWNER).await;
    let port = d.port;
    // The vault on a file key under the temp home (never the Keychain:
    // `select_key_store` keeps a non-account HOME off it), so vault walls
    // answer instead of `vault_not_open`.
    k2_daemon::vault::boot(&k2_core::paths::k2_home());
    let ws = seed_ws(&env, "pog-billing");
    let other = seed_ws(&env, "pog-sales");
    // Every agent switch stays at its default (off) except "Manage K2
    // projects", which defaults ON (0162): turn it off so its wall answers.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE projects SET agents_can_manage_projects = 0 WHERE id = ?1", params![ws.id]).unwrap();
    }

    // The agent: one passport, served on its own cell socket too.
    let sid = SessionId::new();
    let passport = k2_daemon::session_token::mint_session_token(
        &sid,
        "pane-pog",
        HookPrincipal { workspace_uuid: ws.id.clone(), agent_address: "pog-billing".into() },
        CredMode::ApiKey,
        Provider::Anthropic,
    );
    let listener = k2_daemon::cell_uds::bind_cell_socket(&sid).expect("bind cell socket");
    let sock = k2_daemon::cell_uds::cell_socket_path(&sid);
    k2_daemon::cell_server::serve_cell(sid, listener, None);
    tokio::time::sleep(Duration::from_millis(80)).await;

    // People and an App pass.
    let mut logins: BTreeMap<&str, String> = BTreeMap::new();
    for (user, role) in [
        ("pog-owner", k2_core::connect_users::Role::Owner),
        ("pog-admin", k2_core::connect_users::Role::Admin),
        ("pog-member", k2_core::connect_users::Role::Member),
    ] {
        k2_core::connect_users::add_user(user, "correct-horse-battery-staple-1").expect("add user");
        k2_core::connect_users::set_role(user, role).expect("set role");
        logins.insert(user, k2_core::connect_users::create_session(user));
    }
    let (_, app_pass) = k2_core::skin::create_token("pog-app", Some(&["thread:read".to_string()]), &[ws.id.clone()]).expect("app pass");

    let version = env!("CARGO_PKG_VERSION");
    let norm = Norm {
        subs: vec![
            (env.home.to_string_lossy().to_string(), "<HOME>".into()),
            (ws.id.clone(), "<WS_ID>".into()),
            (other.id.clone(), "<OTHER_WS_ID>".into()),
            (sid.to_string(), "<SESSION_ID>".into()),
            (passport.clone(), "<PASSPORT>".into()),
            (app_pass.clone(), "<APP_PASS>".into()),
            (OWNER.into(), "<OWNER_TOKEN>".into()),
            (format!("127.0.0.1:{port}"), "127.0.0.1:<PORT>".into()),
            (format!("127.0.0.1:{}", d.tunnel_port), "127.0.0.1:<TUNNEL_PORT>".into()),
            (format!("\"version\":\"{version}\""), "\"version\":\"<VERSION>\"".into()),
        ]
        .into_iter()
        .chain(logins.iter().map(|(u, t)| (t.clone(), format!("<LOGIN:{u}>"))))
        .collect(),
    };
    let mut g = Goldens::new();

    // ── walls: TCP and the cell socket ──────────────────────────────
    for w in WALLS {
        let path_q = w.path_q.replace("{ws}", &ws.id).replace("{other}", &other.id);
        let body = w.body.map(|b| b.replace("{ws}", &ws.id).replace("{other}", &other.id));
        let t = tcp(port, w.method, &path_q, Some(&passport), body.as_deref()).await;
        let c = cell(&sock, w.method, &path_q, &passport, body.as_deref()).await;
        let text = format!(
            "# {} — stands for catalog row `{}`\n{}{}",
            w.id,
            w.action,
            render_wall("tcp (agent passport)", w.method, &path_q, body.as_deref(), &t),
            render_wall("cell socket (same passport)", w.method, &path_q, body.as_deref(), &c),
        );
        g.check(&format!("walls/{}.txt", w.id), &norm.apply(&text));
    }

    // ── walls that need a fixture first ─────────────────────────────
    // mail.send-mode: a linked inbox the agent may not send from (its send
    // mode is the default "off") → `gated`.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO mail_external_inboxes (id, owner_project_id, email_address, host, port, username, created_at, primary_level) \
             VALUES ('pog-linked', ?1, 'me@linked.example', 'imap.example.com', 993, 'me@linked.example', 100, 'send')",
            params![ws.id],
        )
        .expect("linked inbox");
    }
    let send = r#"{"project":"pog-billing","to":"human@example.com","subject":"Digest","body":"All green.","from":"me@linked.example"}"#;
    wall_case(&mut g, &norm, port, &sock, &passport, "v1_mail_send_mode", "mail.send-mode mode=", "POST", "/cli/mail/send", Some(send)).await;
    // mail.approve: a hosted address and the workspace in approval mode → the
    // send is held (`pending_approval`); one held send per transport.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO mail_domains (id, domain, send_mode, status, created_at) VALUES ('pog-dom', 'pog.example', 'direct', 'verified', 100)",
            [],
        )
        .expect("mail domain");
        conn.execute(
            "INSERT INTO mail_addresses (id, address, domain_id, stalwart_account_id, owner_project_id, status, created_at) \
             VALUES ('pog-addr', 'bot@pog.example', 'pog-dom', 'acc-1', ?1, 'active', 100)",
            params![ws.id],
        )
        .expect("mail address");
        conn.execute("UPDATE projects SET mail_agent_send = 'approval' WHERE id = ?1", params![ws.id]).expect("approval mode");
    }
    let held_send = r#"{"project":"pog-billing","to":"human@example.com","subject":"Digest","body":"All green.","from":"bot@pog.example"}"#;
    wall_case(&mut g, &norm, port, &sock, &passport, "v1_mail_approve_held", "mail.approve message=", "POST", "/cli/mail/send", Some(held_send)).await;
    // label.transfer (dropped): a label another workspace owns.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::SubdomainWorkspace::self_stamp(&conn, "pogshop", &other.id, None).expect("label owned by pog-sales");
    }
    wall_case(
        &mut g,
        &norm,
        port,
        &sock,
        &passport,
        "dropped_label_transfer",
        "(dropped: label.transfer)",
        "POST",
        "/cli/publish/subdomain/claim?label=pogshop&transfer=1",
        None,
    )
    .await;
    // vault.widen (dropped): the owner keeps a workspace secret; the agent
    // tries to widen it to another workspace.
    let r = tcp(
        port,
        "POST",
        "/cli/vault/set",
        Some(OWNER),
        Some(r#"{"name":"POG_GIVEN","scope":"workspace","workspace":"pog-billing","valueB64":"eA=="}"#),
    )
    .await;
    assert!(r.status_line.contains(" 200 "), "the owner sets a workspace secret: {} {}", r.status_line, r.body);
    wall_case(
        &mut g,
        &norm,
        port,
        &sock,
        &passport,
        "dropped_vault_widen",
        "(dropped: vault.widen)",
        "POST",
        "/cli/vault/grant",
        Some(r#"{"name":"POG_GIVEN","to":"ws:pog-sales","as":"env"}"#),
    )
    .await;
    // apps.manage-full and apps.core: a second agent with "Build and run
    // Apps" on (switch 1), switch 2 off and no cores, owning one App.
    let aws = seed_ws(&env, "pog-apps");
    k2_core::workspace::settings::set_agents_can_manage_skin(&aws.path.to_string_lossy(), true).expect("switch 1 on");
    let asid = SessionId::new();
    let apass = k2_daemon::session_token::mint_session_token(
        &asid,
        "pane-pog-apps",
        HookPrincipal { workspace_uuid: aws.id.clone(), agent_address: "pog-apps".into() },
        CredMode::ApiKey,
        Provider::Anthropic,
    );
    let alistener = k2_daemon::cell_uds::bind_cell_socket(&asid).expect("bind apps cell socket");
    let asock = k2_daemon::cell_uds::cell_socket_path(&asid);
    k2_daemon::cell_server::serve_cell(asid, alistener, None);
    tokio::time::sleep(Duration::from_millis(80)).await;
    let anorm = Norm {
        subs: norm
            .subs
            .iter()
            .cloned()
            .chain([
                (aws.id.clone(), "<APPS_WS_ID>".to_string()),
                (asid.to_string(), "<APPS_SESSION_ID>".to_string()),
                (apass.clone(), "<APPS_PASSPORT>".to_string()),
            ])
            .collect(),
    };
    let r = tcp(port, "POST", "/cli/app/install", Some(&apass), Some(r#"{"app":"pogapp"}"#)).await;
    assert!(r.status_line.contains(" 200 "), "the switch-1 agent installs its App: {} {}", r.status_line, r.body);
    wall_case(
        &mut g,
        &anorm,
        port,
        &asock,
        &apass,
        "v1_apps_manage_full",
        "apps.manage-full",
        "POST",
        "/cli/app/config",
        Some(r#"{"app":"pogapp","memory":"none"}"#),
    )
    .await;
    let folder = aws.path.join("pogapp");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("manifest.json"),
        r#"{"schema":1,"kind":"app","id":"pogapp","name":"pogapp","version":"1.0.0","caps":["thread:read"],"host":{"mode":"cmd","start":["python3","server.py"],"health":{"path":"/healthz"},"drainSecs":2}}"#,
    )
    .unwrap();
    std::fs::write(folder.join("server.py"), "print('pogapp')\n").unwrap();
    let deploy = format!(r#"{{"app":"pogapp","folder":"{}"}}"#, folder.to_string_lossy());
    wall_case(&mut g, &anorm, port, &asock, &apass, "v1_apps_core", "apps.core core=", "POST", "/cli/app/deploy", Some(&deploy)).await;
    g.assert_complete("walls");

    // ── /cli/permission/*: transport × caller kind × method ─────────
    let mut callers: Vec<(&str, Option<String>)> = vec![
        ("none", None),
        ("bad-token", Some("k2-bad-token-permission-off-golden".to_string())),
        ("owner-token", Some(OWNER.to_string())),
        ("app-pass", Some(app_pass.clone())),
        ("passport", Some(passport.clone())),
    ];
    for (user, tok) in &logins {
        callers.push((user, Some(tok.clone())));
    }
    for path in PERMISSION_PATHS {
        let mut text = format!("# {path} — today an unknown /cli route on every transport\n");
        for method in METHODS {
            let body = (*method != "GET").then_some(r#"{"action":"compute.use","why":"x"}"#);
            for (kind, tok) in &callers {
                let r = tcp(port, method, path, tok.as_deref(), body).await;
                text.push_str(&render(&format!("tcp {kind}"), method, path, body, &r));
            }
            // The Connect tunnel ingress (the same dispatcher, tagged Tunnel).
            for (kind, tok) in &callers {
                let r = tcp(d.tunnel_port, method, path, tok.as_deref(), body).await;
                text.push_str(&render(&format!("tunnel {kind}"), method, path, body, &r));
            }
            let r = cell(&sock, method, path, &passport, body).await;
            text.push_str(&render("cell passport", method, path, body, &r));
        }
        let name = path.trim_start_matches("/cli/").replace('/', "_");
        g.check(&format!("unknown/{name}.txt"), &norm.apply(&text));
    }
    g.assert_complete("unknown");

    // ── /boot-status: key names and the features list ───────────────
    let r = tcp(port, "GET", "/boot-status", None, None).await;
    let v: Value = serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("/boot-status JSON ({e}): {}", r.body));
    let obj = v.as_object().unwrap_or_else(|| panic!("/boot-status is not an object: {}", r.body));
    let mut keys: Vec<&String> = obj.keys().collect();
    keys.sort();
    let features: Vec<&str> = v["features"]
        .as_array()
        .unwrap_or_else(|| panic!("/boot-status has no features array: {}", r.body))
        .iter()
        .map(|f| f.as_str().unwrap_or_else(|| panic!("feature not a string: {f}")))
        .collect();
    assert!(!features.contains(&"permission-cards-v1"), "the feature key is listed while off");
    // The one key that depends on the OS, not on cards: virtual desktops are
    // listed on Linux only (prd-linux-virtual-desktop-v1 LD-16). Asserted for
    // this OS here and left out of the capture, so one golden holds for the
    // Linux gate and the macOS lane alike.
    let virtual_key = k2_core::desktop::VIRTUAL_FEATURE_KEY;
    assert_eq!(features.contains(&virtual_key), cfg!(target_os = "linux"), "{virtual_key} is listed on Linux only");
    let features: Vec<&str> = features.into_iter().filter(|f| *f != virtual_key).collect();
    let text = format!(
        "{}\ncontent-type: {}\nkeys: {}\nfeatures:\n{}\n",
        r.status_line,
        r.content_type,
        keys.iter().map(|k| k.as_str()).collect::<Vec<_>>().join(", "),
        features.iter().map(|f| format!("  {f}")).collect::<Vec<_>>().join("\n")
    );
    g.check("boot_status.txt", &norm.apply(&text));

    // ── teaching: the k2-cli skill, the skills folder, AGENTS.md ─────
    let ws_path = ws.path.to_string_lossy().to_string();
    k2_core::workspace::skill_regen::write_workspace_skill_file(&ws_path);
    let dot = k2_core::workspace_dot_dir(&ws_path);
    let skill = std::fs::read_to_string(dot.join("skills/k2-cli/SKILL.md")).expect("k2-cli SKILL.md written");
    let teaching = teaching_dir();
    g.check_words(&format!("{teaching}/k2-cli-skill.golden"), &norm.apply(&skill));
    let mut listing = Vec::new();
    collect_files(&dot.join("skills"), &mut listing);
    let mut listing: Vec<String> =
        listing.iter().map(|p| p.strip_prefix(&dot).unwrap().to_string_lossy().to_string()).collect();
    listing.sort();
    assert!(!listing.iter().any(|p| p.contains("k2-permissions")), "a k2-permissions skill exists while off");
    g.check_words(&format!("{teaching}/skills_listing.txt"), &(listing.join("\n") + "\n"));
    let agents_md = std::fs::read_to_string(dot.join("AGENTS.md")).expect("AGENTS.md composed");
    let agents_md = normalize_generated_stamp(&agents_md);
    // Not named `AGENTS.md`: the repo's .gitignore ignores that name, so a
    // golden called that would never be committed (see `check`).
    g.check_words(&format!("{teaching}/agents-md.golden"), &norm.apply(&agents_md));
    g.assert_complete(&teaching);

    // ── Thread: items, latest, read-state totals, a choice card's frames
    // and pushes (rev 3.1 §13.1). Its own workspace with a pinned Chat, so
    // the walls workspace above stays untouched.
    let tws = seed_ws(&env, "pog-thread");
    let seeded_conv = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        WorkspaceSession::upsert(&conn, &format!("ws-{seeded_conv}"), &tws.id, None, Some(&seeded_conv), "claude", "system", "running")
            .expect("pin the Chat");
        k2_core::workspace::resume_chat::note_unstarted_pin(&tws.id, &seeded_conv);
    }
    let tsid = SessionId::new();
    let tpass = k2_daemon::session_token::mint_session_token(
        &tsid,
        "pane-pog-thread",
        HookPrincipal { workspace_uuid: tws.id.clone(), agent_address: "pog-thread".into() },
        CredMode::ApiKey,
        Provider::Anthropic,
    );
    let tlistener = k2_daemon::cell_uds::bind_cell_socket(&tsid).expect("bind thread cell socket");
    let tsock = k2_daemon::cell_uds::cell_socket_path(&tsid);
    k2_daemon::cell_server::serve_cell(tsid, tlistener, None);
    tokio::time::sleep(Duration::from_millis(80)).await;
    let member = logins["pog-member"].clone();
    let tnorm = Norm {
        subs: norm
            .subs
            .iter()
            .cloned()
            .chain([
                (tws.id.clone(), "<THREAD_WS_ID>".to_string()),
                (tsid.to_string(), "<THREAD_SESSION_ID>".to_string()),
                (tpass.clone(), "<THREAD_PASSPORT>".to_string()),
            ])
            .collect(),
    };

    // Read-state baselines: a person is "seen" on their first read-state
    // call, so call it for both people before anything is posted.
    for tok in [OWNER, member.as_str()] {
        let r = tcp(port, "GET", "/cli/thread/unread", Some(tok), None).await;
        assert!(r.status_line.contains(" 200 "), "read-state baseline: {} {}", r.status_line, r.body);
    }
    // Warm-up: wake the agent (`k2 msg`, which posts nothing to the
    // Thread) so the card answers below land on a live Chat. A wake used
    // to pin a NEW conversation (the shim writes no transcript); it keeps
    // the seeded pin now (0.46.3 smoke, as thread_read's warm-up), so every
    // capture below lands on the seeded conversation, still empty.
    let r = tcp(
        port,
        "POST",
        "/cli/workspace/msg?workspace=pog-thread&text=warm-up&from=tester&wake=true&wake_timeout=2",
        Some(OWNER),
        None,
    )
    .await;
    assert!(r.status_line.contains(" 200 "), "warm-up wake: {} {}", r.status_line, r.body);
    let v: Value = serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("warm-up wake JSON ({e}): {}", r.body));
    assert_eq!(v["success"].as_bool(), Some(true), "the warm-up wake: {v}");
    // Warmed up: the wake reached a live Chat session.
    assert!(
        v["target_session_id"].as_str().is_some_and(|s| !s.is_empty()),
        "the warm-up wake reached no live session: {v}"
    );
    // Empty: the capture conversation is the seeded pin with no items.
    for _ in 0..3 {
        let r = tcp(port, "GET", "/cli/thread?addr=pog-thread&limit=1", Some(OWNER), None).await;
        let v: Value = serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("thread JSON ({e}): {}", r.body));
        assert_eq!(v["conversation_id"].as_str(), Some(seeded_conv.as_str()), "a wake must keep the pinned Chat: {v}");
        assert_eq!(v["items"], serde_json::json!([]), "a k2 msg wake posts nothing to the Thread: {v}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let conv = seeded_conv.clone();
    let r = tcp(
        port,
        "POST",
        "/cli/push/register-device",
        Some(OWNER),
        Some(r#"{"deviceId":"dev-pog-owner","platform":"apns","token":"apns-pog-owner"}"#),
    )
    .await;
    assert!(r.status_line.contains(" 200 "), "register the owner's phone: {} {}", r.status_line, r.body);
    let mut ws_owner = open_ws(port, &conv, OWNER).await;

    let mut t = String::new();
    // The agent asks (a choice card).
    let mark = gateway_mark();
    let ask = r#"{"addr":"pog-thread","prompt":"Ship it?","options":"Ship;Wait"}"#;
    let r = tcp(port, "POST", "/cli/thread/ask", Some(&tpass), Some(ask)).await;
    t.push_str(&render_json("agent asks (tcp passport)", "POST", "/cli/thread/ask", Some(ask), &r));
    let card: Value = serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("ask JSON ({e}): {}", r.body));
    let card_id = card["id"].as_str().unwrap_or_else(|| panic!("ask gave no id: {card}")).to_string();
    let f = frame_for(&mut ws_owner, &card_id, "the choice card's post").await;
    t.push_str(&format!("## ws frame (owner token): the card's post\n{}\n", json_text(&f.to_string())));
    let pushes = pushes_since(mark, &conv, 1).await;
    t.push_str(&format!("## pushes for the card's post\n{}\n", json_text(&Value::Array(pushes).to_string())));
    g.check("thread/choice_card_post.txt", &tnorm.apply(&t));

    // What each reader sees while it waits.
    let mut t = String::new();
    let q = "/cli/thread?addr=pog-thread&limit=20";
    for (label, tok) in [("owner token", OWNER), ("member login", member.as_str()), ("agent passport", tpass.as_str())] {
        let r = tcp(port, "GET", q, Some(tok), None).await;
        t.push_str(&render_json(&format!("thread items, tcp {label}"), "GET", q, None, &r));
    }
    let r = cell(&tsock, "GET", q, &tpass, None).await;
    t.push_str(&render_json("thread items, cell passport", "GET", q, None, &r));
    let q = "/cli/thread/latest?addrs=pog-thread";
    for (label, tok) in [("owner token", OWNER), ("member login", member.as_str()), ("agent passport", tpass.as_str())] {
        let r = tcp(port, "GET", q, Some(tok), None).await;
        t.push_str(&render_json(&format!("latest, tcp {label}"), "GET", q, None, &r));
    }
    for (label, tok) in [("owner token", OWNER), ("member login", member.as_str()), ("agent passport", tpass.as_str())] {
        let r = tcp(port, "GET", "/cli/thread/unread", Some(tok), None).await;
        t.push_str(&render_json(&format!("read-state totals, tcp {label}"), "GET", "/cli/thread/unread", None, &r));
    }
    g.check("thread/pending_reads.txt", &tnorm.apply(&t));

    // The owner answers.
    let mut t = String::new();
    let mark = gateway_mark();
    let answer = format!(r#"{{"addr":"pog-thread","id":"{card_id}","answer":"Ship"}}"#);
    let r = tcp(port, "POST", "/cli/thread/answer", Some(OWNER), Some(&answer)).await;
    t.push_str(&render_json("owner answers (tcp owner token)", "POST", "/cli/thread/answer", Some(&answer), &r));
    let f = frame_for(&mut ws_owner, &card_id, "the choice card's answer").await;
    t.push_str(&format!("## ws frame (owner token): the card's answer\n{}\n", json_text(&f.to_string())));
    let pushes = pushes_since(mark, &conv, 0).await;
    t.push_str(&format!("## pushes for the answer (1.5 s window)\n{}\n", json_text(&Value::Array(pushes).to_string())));
    for (label, tok) in [("owner token", OWNER), ("agent passport", tpass.as_str())] {
        let q = "/cli/thread?addr=pog-thread&limit=20";
        let r = tcp(port, "GET", q, Some(tok), None).await;
        t.push_str(&render_json(&format!("thread items after, tcp {label}"), "GET", q, None, &r));
    }
    for (label, tok) in [("owner token", OWNER), ("member login", member.as_str())] {
        let r = tcp(port, "GET", "/cli/thread/unread", Some(tok), None).await;
        t.push_str(&render_json(&format!("read-state totals after, tcp {label}"), "GET", "/cli/thread/unread", None, &r));
    }
    g.check("thread/choice_card_answer.txt", &tnorm.apply(&t));
    g.assert_complete("thread");

    g.finish();
    drop(d);
}

/// `<!-- GENERATED at 2026-10-21T10:00:00Z from …` → `at <TS> from`.
fn normalize_generated_stamp(s: &str) -> String {
    let marker = "<!-- GENERATED at ";
    let Some(i) = s.find(marker) else { return s.to_string() };
    let start = i + marker.len();
    let end = s[start..].find(' ').map(|n| start + n).unwrap_or(s.len());
    format!("{}<TS>{}", &s[..start], &s[end..])
}
