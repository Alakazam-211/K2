//! Agent live docs (0.47.2), headless: the real dispatcher (`test_harness`)
//! and the real docs runtime (temp `~/.k2`), an agent's passport over
//! loopback TCP and the owner's token. A core of this test's own (`.skp`,
//! an any-file doc by its name) is registered through the public hook point
//! (`docs::core_hooks::register`): its empty doc names its options, and its
//! render draws an image the size of the region it is given, so the test
//! sees which region reached it.
//!
//! What it pins:
//!   1. `GET` on the two posts (`/cli/docs/new`, `/cli/docs/open-for`) is 405.
//!   2. `doc new`: the file and its live doc together, from the core's
//!      `empty_doc` (`fromHook`); an existing file is 409; a bad option is the
//!      core's 400 and leaves no file; a type with no hook is an empty file.
//!   3. Another workspace is 403 `other_workspace`, named in the query OR the
//!      body (the body wins in the routes' input, so each is checked).
//!   4. `doc open --for owner`: one person-scoped `open_doc` event that never
//!      takes focus, and a Thread line with the file's link; another person
//!      is 403 `doc_open_for_other_person` (the `docs.open-for` card) and
//!      nothing is opened. That card is Admin tier: no card while the
//!      agent's Admin-permission-cards toggle is off; on, the refusal teaches
//!      it, the card shows `cardTier: admin`, the owner's Allow opens the tab
//!      for that person, and the answer's audit row is `tier: admin`. A type
//!      whose hooks belong to a core that is off is refused (`core_off`, with
//!      the `docs.core-on` card's Ask line), for `doc new` and `doc view`.
//!   5. `doc view --out`: PNG and SVG through the core's render; `--region`
//!      and `--as <person>` (the region that person's tab published with
//!      `/cli/docs/view`) reach the core; nobody viewing is 404; a type that
//!      draws SVG only (a core with no rasterizer yet) refuses a PNG with 422
//!      `render_format_unsupported` in plain words; a type with no renderer
//!      is 422 `no_renderer`.
//!
//! ISOLATION: one test (the docs runtime is process-wide), temp HOME.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use base64::Engine as _;
use k2_core::db::schema::WorkspaceSession;
use k2_core::session::SessionId;
use k2_daemon::docs::core_hooks::{self, CoreHooks, EmptyDocOpts, HookError, RenderFormat, RenderOpts, Rendered};
use k2_daemon::session_events::SessionEvent;
use k2_daemon::session_token::{CredMode, HookPrincipal, Provider};
use k2_daemon::test_harness;
use rusqlite::params;
use serde_json::{json, Value as J};
use tokio::sync::broadcast;

const OWNER: &str = "owner-token-docs-agent-live";

/// This test's core: `.skp` files (an any-file doc by name).
struct ItCore;
static IT_CORE: ItCore = ItCore;

fn size_of(region: Option<&str>) -> Result<(u32, u32), HookError> {
    let Some(r) = region else { return Ok((64, 32)) };
    let bad = || HookError::Bad { code: "bad_region".into(), message: format!("{r:?}: box:x0,y0,x1,y1") };
    let b = r.strip_prefix(core_hooks::VIEWPORT_BOX).ok_or_else(bad)?;
    let n: Vec<f64> = b.split(',').map(|x| x.trim().parse::<f64>()).collect::<Result<_, _>>().map_err(|_| bad())?;
    if n.len() != 4 {
        return Err(bad());
    }
    Ok(((n[2] - n[0]).abs().round() as u32, (n[3] - n[1]).abs().round() as u32))
}

impl CoreHooks for ItCore {
    fn core(&self) -> &'static str {
        k2_core::docs_cores::ANY_FILE
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["skp"]
    }
    fn empty_doc(&self, opts: &EmptyDocOpts) -> Result<Vec<u8>, HookError> {
        let mut out = format!("ITC 1 {}\n", opts.name);
        for (k, v) in &opts.options {
            if k != "units" {
                return Err(HookError::Bad { code: "unknown_option".into(), message: format!("units= only, not {k}=") });
            }
            out.push_str(&format!("{k}={v}\n"));
        }
        Ok(out.into_bytes())
    }
    fn render(&self, doc: &[u8], opts: &RenderOpts) -> Result<Rendered, HookError> {
        if !doc.starts_with(b"ITC 1") {
            return Err(HookError::Unreadable { message: "not an ITC 1 file".into() });
        }
        let (w, h) = size_of(opts.region.as_deref())?;
        match opts.format {
            RenderFormat::Svg => Ok(Rendered::Svg(format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" data-version=\"{}\" data-layers=\"{}\"></svg>",
                opts.version,
                opts.layers.join(",")
            ))),
            RenderFormat::Png => {
                let img = image::RgbaImage::from_pixel(w, h, image::Rgba([255, 255, 255, 255]));
                let mut out = std::io::Cursor::new(Vec::new());
                image::DynamicImage::ImageRgba8(img)
                    .write_to(&mut out, image::ImageFormat::Png)
                    .map_err(|e| HookError::Unreadable { message: e.to_string() })?;
                Ok(Rendered::Png(out.into_inner()))
            }
        }
    }
    fn renders(&self) -> bool {
        true
    }
}

/// An SVG-only core (`.sldprt`), a core with no rasterizer of its own yet:
/// a PNG is refused before the render with plain words.
struct SvgOnly;
static SVG_ONLY: SvgOnly = SvgOnly;

impl CoreHooks for SvgOnly {
    fn core(&self) -> &'static str {
        k2_core::docs_cores::ANY_FILE
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["sldprt"]
    }
    fn empty_doc(&self, opts: &EmptyDocOpts) -> Result<Vec<u8>, HookError> {
        IT_CORE.empty_doc(opts)
    }
    fn render(&self, doc: &[u8], opts: &RenderOpts) -> Result<Rendered, HookError> {
        match opts.format {
            RenderFormat::Png => Err(HookError::Unsupported),
            RenderFormat::Svg => IT_CORE.render(doc, opts),
        }
    }
    fn renders(&self) -> bool {
        true
    }
    fn render_formats(&self) -> &'static [RenderFormat] {
        &[RenderFormat::Svg]
    }
}

/// A core that is off in this test (`cad`), for `.dwg`: a type whose hooks
/// belong to it is refused while it is off (`core_off` and its card), never
/// made as a plain file.
struct OffCore;
static OFF_CORE: OffCore = OffCore;

impl CoreHooks for OffCore {
    fn core(&self) -> &'static str {
        k2_core::docs_cores::CAD
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["dwg"]
    }
    fn empty_doc(&self, opts: &EmptyDocOpts) -> Result<Vec<u8>, HookError> {
        IT_CORE.empty_doc(opts)
    }
    fn render(&self, doc: &[u8], opts: &RenderOpts) -> Result<Rendered, HookError> {
        IT_CORE.render(doc, opts)
    }
    fn renders(&self) -> bool {
        true
    }
}

fn http(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(60))).expect("timeout");
    let b = body.unwrap_or("");
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
        b.len()
    );
    s.write_all(req.as_bytes()).expect("write");
    let mut raw = Vec::new();
    match s.read_to_end(&mut raw) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
        Err(e) => panic!("read: {e:?}"),
    }
    let text = String::from_utf8_lossy(&raw).into_owned();
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("no status: {text:?}"));
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_else(|| panic!("no body: {text:?}"));
    (status, body)
}

fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn json_of(what: &str, body: &str) -> J {
    serde_json::from_str(body).unwrap_or_else(|e| panic!("{what}: not JSON ({e}): {body}"))
}

/// A call with `token` and an extra query (already encoded, may be empty).
fn call(port: u16, method: &str, route: &str, token: &str, q: &str, body: Option<J>) -> (u16, J) {
    let b = body.map(|b| b.to_string());
    let (st, text) = http(port, method, &format!("{route}?token={}{q}", enc(token)), b.as_deref());
    (st, json_of(route, &text))
}

fn code(v: &J) -> &str {
    v["error"]["code"].as_str().unwrap_or_else(|| panic!("no error code: {v}"))
}

fn b64(v: &J) -> Vec<u8> {
    let s = v["bytesB64"].as_str().unwrap_or_else(|| panic!("no bytesB64: {v}"));
    base64::engine::general_purpose::STANDARD.decode(s).unwrap_or_else(|e| panic!("bytesB64: {e}: {v}"))
}

/// The object with `"id": id` that carries `cardTier`, anywhere in `v`.
fn find_card<'a>(v: &'a J, id: &str) -> Option<&'a J> {
    match v {
        J::Object(o) if o.get("id").and_then(J::as_str) == Some(id) && o.contains_key("cardTier") => Some(v),
        J::Object(o) => o.values().find_map(|x| find_card(x, id)),
        J::Array(a) => a.iter().find_map(|x| find_card(x, id)),
        _ => None,
    }
}

/// A PNG's width and height from its IHDR.
fn png_size(b: &[u8]) -> (u32, u32) {
    assert!(b.starts_with(b"\x89PNG\r\n\x1a\n"), "a PNG: {:?}", &b[..b.len().min(8)]);
    assert_eq!(&b[12..16], b"IHDR", "IHDR first");
    (u32::from_be_bytes(b[16..20].try_into().expect("w")), u32::from_be_bytes(b[20..24].try_into().expect("h")))
}

/// Every `open_doc` on the bus within `ms`.
async fn open_docs(rx: &mut broadcast::Receiver<SessionEvent>, ms: u64) -> Vec<SessionEvent> {
    let mut out = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(ms);
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(left, rx.recv()).await {
            Err(_) => return out,
            Ok(Ok(ev @ SessionEvent::OpenDoc { .. })) => out.push(ev),
            Ok(Ok(_)) => {}
            Ok(Err(broadcast::error::RecvError::Lagged(n))) => panic!("the test's receiver lagged by {n}"),
            Ok(Err(broadcast::error::RecvError::Closed)) => panic!("the session bus closed"),
        }
    }
}

fn seed(home: &Path, handle: &str) -> (String, std::path::PathBuf, String) {
    let dir = home.join(handle);
    std::fs::create_dir_all(dir.join(".k2")).expect("ws");
    let dir = dir.canonicalize().expect("canonical ws");
    let id = uuid::Uuid::new_v4().to_string();
    let conv = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", params![id, handle, dir.to_string_lossy()])
        .expect("seed project");
    WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), &id, None, Some(&conv), "claude", "system", "running").expect("pin");
    k2_core::workspace::resume_chat::note_unstarted_pin(&id, &conv);
    (id, dir, conv)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_builds_a_live_doc_its_person_watches() {
    let tmp = std::env::temp_dir().join(format!("k2-docs-agent-live-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
    std::fs::create_dir_all(tmp.join(".k2")).expect("home");
    let tmp = tmp.canonicalize().expect("canonical home");
    std::env::set_var("HOME", &tmp);
    for (k, _) in std::env::vars() {
        if k.starts_with("K2_") || k.starts_with("K2SO_") {
            std::env::remove_var(k);
        }
    }

    let daemon = test_harness::start(OWNER).await;
    let port = daemon.port;
    tokio::task::spawn_blocking(k2_daemon::docs::start).await.expect("docs start");
    assert!(k2_daemon::docs::live_ready(), "the docs runtime is up: {}", k2_daemon::docs::pool_json());
    core_hooks::register(&IT_CORE);
    core_hooks::register(&SVG_ONLY);
    core_hooks::register(&OFF_CORE);
    let on = tokio::task::spawn_blocking(|| {
        let after: std::collections::BTreeMap<String, bool> = [("any-file".to_string(), true)].into_iter().collect();
        k2_daemon::docs::cores::sync_multiplayer_cores(&after, "owner-token")
    })
    .await
    .expect("flip");
    assert!(k2_daemon::docs::cores::is_on("any-file"), "{on:?}");

    let (ws_id, ws_dir, conv) = seed(&tmp, "agentws");
    let (_other_id, other_dir, _) = seed(&tmp, "otherws");
    k2_core::connect_users::add_user("alice", "password123").expect("add alice");
    let passport = k2_daemon::session_token::mint_session_token(
        &SessionId::new(),
        "pane-agentws",
        HookPrincipal { workspace_uuid: ws_id.clone(), agent_address: "agentws".into() },
        CredMode::ApiKey,
        Provider::Anthropic,
    );
    let agent = passport.as_str();

    // ── 1. The posts refuse GET ──
    for route in ["/cli/docs/new", "/cli/docs/open-for"] {
        let (st, text) = http(port, "GET", &format!("{route}?token={OWNER}&path=x.skp"), None);
        assert_eq!(st, 405, "GET {route}: {text}");
    }

    // ── 2. doc new ──
    let (st, made) = call(port, "POST", "/cli/docs/new", agent, "", Some(json!({"path": "drawing.skp", "options": {"units": "mm"}})));
    assert_eq!(st, 200, "new: {made}");
    assert_eq!((made["path"].as_str(), made["fromHook"].as_bool(), made["tier"].as_u64()), (Some("drawing.skp"), Some(true), Some(0)), "{made}");
    let on_disk = std::fs::read(ws_dir.join("drawing.skp")).expect("the new file");
    assert_eq!(on_disk, b"ITC 1 drawing.skp\nunits=mm\n", "the core's empty doc");
    assert_eq!(made["bytes"].as_u64(), Some(on_disk.len() as u64), "{made}");
    let v1 = made["version"].as_u64().unwrap_or_else(|| panic!("a version: {made}"));

    let (st, again) = call(port, "POST", "/cli/docs/new", agent, "", Some(json!({"path": "drawing.skp"})));
    assert_eq!((st, code(&again)), (409, "exists"), "{again}");
    assert_eq!(std::fs::read(ws_dir.join("drawing.skp")).expect("still there"), on_disk, "an existing file is untouched");

    let (st, bad) = call(port, "POST", "/cli/docs/new", agent, "", Some(json!({"path": "bad.skp", "options": {"colour": "red"}})));
    assert_eq!((st, code(&bad)), (400, "unknown_option"), "{bad}");
    assert!(!ws_dir.join("bad.skp").exists(), "a refused new leaves no file");

    let (st, typed) = call(port, "POST", "/cli/docs/new", agent, "", Some(json!({"path": "part", "type": "stl"})));
    assert_eq!(st, 200, "new --type: {typed}");
    assert_eq!((typed["path"].as_str(), typed["fromHook"].as_bool(), typed["bytes"].as_u64()), (Some("part.stl"), Some(false), Some(0)), "{typed}");
    assert_eq!(std::fs::read(ws_dir.join("part.stl")).expect("part.stl"), b"", "no hook: an empty file");

    // ── 3. Another workspace: the query or the body ──
    let other_q = format!("&workspace={}", enc("otherws"));
    let (st, r) = call(port, "POST", "/cli/docs/new", agent, &other_q, Some(json!({"path": "q.skp", "workspace": "agentws"})));
    assert_eq!((st, code(&r)), (403, "other_workspace"), "the query names another workspace (the body its own): {r}");
    let (st, r) = call(port, "POST", "/cli/docs/new", agent, "", Some(json!({"path": "b.skp", "workspace": "otherws"})));
    assert_eq!((st, code(&r)), (403, "other_workspace"), "the body names another workspace: {r}");
    let (st, r) = call(port, "POST", "/cli/docs/open-for", agent, &other_q, Some(json!({"path": "drawing.skp", "for": "owner", "workspace": "agentws"})));
    assert_eq!((st, code(&r)), (403, "other_workspace"), "open-for, the query: {r}");
    let (st, r) = call(port, "GET", "/cli/docs/render", agent, &format!("{other_q}&path=drawing.skp"), None);
    assert_eq!((st, code(&r)), (403, "other_workspace"), "render, the query: {r}");
    for f in ["q.skp", "b.skp"] {
        assert!(!ws_dir.join(f).exists() && !other_dir.join(f).exists(), "{f} was made");
    }

    // ── 4. doc open --for ──
    let mut rx = k2_daemon::session_events::subscribe();
    let (st, opened) = call(port, "POST", "/cli/docs/open-for", agent, "", Some(json!({"path": "drawing.skp", "for": "owner"})));
    assert_eq!(st, 200, "open --for owner: {opened}");
    assert_eq!((opened["focus"].as_bool(), opened["threadLine"].as_bool(), opened["for"].as_str()), (Some(false), Some(true), Some("owner")), "{opened}");
    let evs = open_docs(&mut rx, 1_500).await;
    assert_eq!(evs.len(), 1, "one open_doc: {evs:?}");
    match &evs[0] {
        SessionEvent::OpenDoc { person, project_id, workspace, rel, focus, .. } => {
            assert_eq!((person.as_str(), project_id.as_str(), rel.as_str(), *focus), ("owner", ws_id.as_str(), "drawing.skp", false));
            assert_eq!(Path::new(workspace), ws_dir.as_path(), "the workspace's root");
        }
        other => panic!("not an open_doc: {other:?}"),
    }
    let wire = serde_json::to_value(&evs[0]).expect("event JSON");
    assert_eq!((wire["kind"].as_str(), wire["focus"].as_bool()), (Some("open_doc"), Some(false)), "{wire}");
    assert!(wire.get("person").is_none(), "the person routes the event; it isn't on the wire: {wire}");
    let thread = k2_core::overlay::read_thread(&conv, 0).expect("the Thread");
    let lines: Vec<String> =
        thread.iter().map(|i| serde_json::to_value(&i.doc).expect("doc")["body"].as_str().unwrap_or_default().to_string()).collect();
    assert!(lines.iter().any(|l| l.contains("opened `drawing.skp` for you")), "the Thread line with the file's link: {lines:?}");

    let (st, refused) = call(port, "POST", "/cli/docs/open-for", agent, "", Some(json!({"path": "drawing.skp", "for": "alice"})));
    assert_eq!((st, code(&refused)), (403, "doc_open_for_other_person"), "another person is a card: {refused}");
    assert_eq!(refused["error"]["person"].as_str(), Some("alice"), "{refused}");
    assert!(open_docs(&mut rx, 800).await.is_empty(), "nothing opened for alice");
    assert!(refused.get("permission").is_none(), "cards off: no card taught: {refused}");

    // ── 4, the card: docs.open-for is an Admin-tier card (the owner, 12-04) ──
    // Gated by the agent's Admin-permission-cards toggle, shown with tier
    // admin, and its answer audited as admin.
    k2_core::permission::gate::set_tiers_switch(true);
    k2_core::permission::gate::set_server_switch(true);
    let ask = json!({"action": "docs.open-for", "params": {"person": "alice", "path": "drawing.skp"}, "why": "Show Alice the floor plan"});
    k2_core::workspace::settings::set_agents_can_request_permissions(&ws_id, false).expect("admin toggle off");
    let (st, off) = call(port, "POST", "/cli/permission/request", agent, "", Some(ask.clone()));
    assert!(matches!(st, 403 | 405) && off.get("card").is_none(), "the agent's Admin toggle off: no card: {st} {off}");
    let (_, still) = call(port, "POST", "/cli/docs/open-for", agent, "", Some(json!({"path": "drawing.skp", "for": "alice"})));
    assert!(still.get("permission").is_none(), "Admin toggle off: not taught: {still}");

    k2_core::workspace::settings::set_agents_can_request_permissions(&ws_id, true).expect("admin toggle on");
    let (st, taught) = call(port, "POST", "/cli/docs/open-for", agent, "", Some(json!({"path": "drawing.skp", "for": "alice"})));
    assert_eq!((st, code(&taught)), (403, "doc_open_for_other_person"), "{taught}");
    assert_eq!(taught["permission"]["action"].as_str(), Some("docs.open-for"), "the refusal teaches the card: {taught}");
    assert!(
        taught["permission"]["command"].as_str().is_some_and(|c| c.contains("permission request docs.open-for") && c.contains("person=alice") && c.contains("path=drawing.skp")),
        "{taught}"
    );
    let (st, asked) = call(port, "POST", "/cli/permission/request", agent, "", Some(ask));
    assert_eq!((st, asked["status"].as_str()), (200, Some("pending")), "{asked}");
    let card = asked["card"].as_str().unwrap_or_else(|| panic!("no card: {asked}")).to_string();

    let (st, page) = call(port, "GET", "/cli/thread", OWNER, "&addr=agentws&limit=50&cards=3", None);
    assert_eq!(st, 200, "{page}");
    let shown = find_card(&page, &card).unwrap_or_else(|| panic!("card {card} not on the Thread: {page}"));
    assert_eq!((shown["cardTier"].as_str(), shown["cardKind"].as_str()), (Some("admin"), Some("permission")), "an Admin-tier card: {shown}");
    assert_eq!(shown["choice"]["action"]["view"]["tier"].as_str(), Some("admin"), "{shown}");

    let (st, allowed) = call(port, "POST", "/cli/thread/answer", OWNER, "", Some(json!({"addr": "agentws", "id": card, "answer": "Allow"})));
    assert_eq!(st, 200, "the owner allows it: {allowed}");
    let evs = open_docs(&mut rx, 1_500).await;
    assert!(
        evs.iter().any(|e| matches!(e, SessionEvent::OpenDoc { person, rel, focus: false, .. } if person == "alice" && rel == "drawing.skp")),
        "Allow opened it for alice, in the background: {evs:?}"
    );
    let (st, audit) = call(port, "GET", "/cli/cards/answers", OWNER, "&tier=admin&limit=500", None);
    assert_eq!(st, 200, "{audit}");
    let rows = audit["rows"].as_array().unwrap_or_else(|| panic!("no rows: {audit}"));
    assert!(
        rows.iter().any(|r| r["action"].as_str() == Some("docs.open-for") && r["tier"].as_str() == Some("admin")),
        "the answer is audited as admin tier: {audit}"
    );

    // A type whose hooks belong to a core that is off (cad, here): refused,
    // nothing made, and the refusal teaches the card that turns it on.
    assert!(!k2_daemon::docs::cores::is_on("cad"), "the CAD core starts off");
    let (st, off) = call(port, "POST", "/cli/docs/new", agent, "", Some(json!({"path": "site.dwg"})));
    assert_eq!((st, code(&off), off["error"]["core"].as_str()), (403, "core_off", Some("cad")), "{off}");
    assert!(!ws_dir.join("site.dwg").exists(), "a refused new leaves no file");
    assert_eq!(off["permission"]["action"].as_str(), Some("docs.core-on"), "the Ask line: {off}");
    assert!(
        off["permission"]["command"].as_str().is_some_and(|c| c.contains("permission request docs.core-on core=cad")),
        "{off}"
    );
    std::fs::write(ws_dir.join("old.dwg"), b"ITC 1 old.dwg\n").expect("a .dwg made outside K2");
    let (st, off) = call(port, "GET", "/cli/docs/render", agent, "&path=old.dwg&format=svg", None);
    assert_eq!((st, code(&off), off["error"]["core"].as_str()), (403, "core_off", Some("cad")), "render of an off core's type: {off}");
    k2_core::permission::gate::set_server_switch(false);

    // ── 5. doc view --out ──
    let (st, svg) = call(port, "GET", "/cli/docs/render", agent, "&path=drawing.skp&format=svg&layers=walls,doors", None);
    assert_eq!(st, 200, "svg: {svg}");
    let svg_text = String::from_utf8(b64(&svg)).expect("svg text");
    assert!(svg_text.starts_with("<svg") && svg_text.contains("width=\"64\" height=\"32\""), "{svg_text}");
    assert!(svg_text.contains(&format!("data-version=\"{v1}\"")) && svg_text.contains("data-layers=\"walls,doors\""), "{svg_text}");
    assert_eq!(svg["format"].as_str(), Some("svg"), "{svg}");

    let (st, png) = call(port, "GET", "/cli/docs/render", agent, &format!("&path=drawing.skp&format=png&region={}", enc("box:0,0,200,100")), None);
    assert_eq!(st, 200, "png: {png}");
    assert_eq!(png_size(&b64(&png)), (200, 100), "--region reached the core");

    let (st, nobody) = call(port, "GET", "/cli/docs/render", agent, "&path=drawing.skp&as=owner", None);
    assert_eq!((st, code(&nobody)), (404, "not_viewing"), "the owner hasn't it open yet: {nobody}");

    // The owner's tab opens the doc and publishes its viewport.
    let abs = ws_dir.join("drawing.skp").to_string_lossy().to_string();
    let (st, o) = call(port, "POST", "/cli/docs/open", OWNER, "", Some(json!({"path": abs})));
    assert_eq!(st, 200, "owner open: {o}");
    let (st, view) = call(port, "POST", "/cli/docs/view", OWNER, "", Some(json!({"path": abs, "region": "box:10,20,130,65"})));
    assert_eq!((st, view["region"].as_str()), (200, Some("box:10,20,130,65")), "{view}");

    let (st, as_owner) = call(port, "GET", "/cli/docs/render", agent, "&path=drawing.skp&as=owner", None);
    assert_eq!(st, 200, "--as owner: {as_owner}");
    assert_eq!((as_owner["as"].as_str(), as_owner["region"].as_str()), (Some("owner"), Some("box:10,20,130,65")), "{as_owner}");
    assert_eq!(png_size(&b64(&as_owner)), (120, 45), "--as drew exactly the owner's region");

    let (st, both) = call(port, "GET", "/cli/docs/render", agent, &format!("&path=drawing.skp&as=owner&region={}", enc("box:0,0,1,1")), None);
    assert_eq!(st, 400, "--region and --as: {both}");

    // An SVG-only type: SVG draws; PNG is refused in plain words, no crash.
    let (st, made) = call(port, "POST", "/cli/docs/new", agent, "", Some(json!({"path": "bracket.sldprt"})));
    assert_eq!((st, made["fromHook"].as_bool()), (200, Some(true)), "{made}");
    let (st, svg) = call(port, "GET", "/cli/docs/render", agent, "&path=bracket.sldprt&format=svg", None);
    assert_eq!(st, 200, "svg-only, svg: {svg}");
    assert!(String::from_utf8(b64(&svg)).expect("svg").starts_with("<svg"), "{svg}");
    let (st, png) = call(port, "GET", "/cli/docs/render", agent, "&path=bracket.sldprt&format=png", None);
    assert_eq!((st, code(&png)), (422, "render_format_unsupported"), "svg-only, png: {png}");
    let hint = png["error"]["hint"].as_str().unwrap_or_default();
    assert!(hint.contains("renders as SVG for now") && hint.contains("--out view.svg"), "plain words: {hint}");
    assert_eq!((png["error"]["formats"].clone(), png["error"]["exit"].as_u64()), (json!(["svg"]), Some(4)), "{png}");

    let (st, none) = call(port, "GET", "/cli/docs/render", agent, "&path=part.stl", None);
    assert_eq!((st, code(&none)), (422, "no_renderer"), "{none}");
    assert!(none["error"]["rendered"].as_array().is_some_and(|a| a.contains(&json!(".skp"))), "it lists what renders: {none}");
}
