//! `/cli/docs/*`: the live-doc verbs behind `k2 doc` (Markdown multiplayer
//! v1, K2). One handler for every transport: the TCP dispatcher (owner
//! token, Connect logins, agent passports on Loopback) and the agent's cell
//! socket both resolve a [`DocCaller`] first and call [`handle`].
//!
//! | Route | Method | Right | Kit call | Parity |
//! |---|---|---|---|---|
//! | `/cli/docs/status` | GET | read (no path: pool stats) | `status` (with `disk`) | P17, P25 |
//! | `/cli/docs/cores` | GET | any caller (read-only) | none: the per-core switches ([`super::cores`]) | Settings → Cores → Multiplayer |
//! | `/cli/docs/flush` | POST | read | `flush` (write back now) | P17 |
//! | `/cli/docs/tool` | POST | read or edit (per verb) | `run_tool`: cat head tail wc grep sed diff view, sed -i patch append insert replace delete | P3–P5, P9–P13 |
//! | `/cli/docs/read` | GET | read | `join_shared` + `read` (+ `set_view` with `lines`) | P3, P4, P24 |
//! | `/cli/docs/who` | GET | read | `roster` | P6, P7 |
//! | `/cli/docs/log` | GET | **history** | store versions (metadata) | P19 |
//! | `/cli/docs/open` | POST | read | `join_shared(Held)` | P1 |
//! | `/cli/docs/leave` | POST | read | `leave` | P2 |
//! | `/cli/docs/view` | POST | read | `set_view` | P4 |
//! | `/cli/docs/cursor` | POST | edit | `set_cursor` | P8 |
//! | `/cli/docs/edit` | POST | edit | `edit_with_options` (claim policy, `ifVersion`) | P9–P11, P15 |
//! | `/cli/docs/write` | POST | edit | `write_base` / `replace_text` (`base: "live"`) | P14 |
//! | `/cli/docs/undo`, `/cli/docs/redo` | POST | edit | `undo` / `redo` | P16 |
//! | `/cli/docs/approve` | POST | the named person | `set_approval` | P29 |
//! | `/cli/docs/approvals` | GET | read (others' records: history) | `approvals` | P30 |
//! | `/cli/docs/shares` | GET | a person | host table ([`super::shares`]) | MI25 |
//! | `/cli/docs/share`, `/cli/docs/unshare` | POST | a person (Admin floor for logins) | host table | MI25 |
//! | `/cli/docs/lease` | POST | edit (release: read; break: owner) | tier 0 only: `acquire_lease` … `break_lease` | K-T0-2 |
//! | `/cli/docs/export` | POST | read (+ history with `version`; edit where it lands) | `export` / `export --version`: `file_now_to` / `file_at_to`, `ExportRegistry::export` ([`super::export`]) | P24 |
//! | `/cli/docs/export/targets` | GET | read | `ExportRegistry::targets_for` + the worker's `describe` | P24 |
//! | `/cli/docs/export/status`, `/cli/docs/export/fetch` | GET | the job's caller | the job table | P24 |
//! | `/cli/docs/export/cancel` | POST | the job's caller | a kill | P24 |
//! | `/cli/docs/comments/purge` | POST | owner (box owner or Admin login) | tier 0: `purge_annotations` ([`super::annotations`]) | K-PURGE-3 |
//! | `/cli/docs/cad/draw`, `/cli/docs/cad/read` | GET | read | none: the CAD packs' reads of the current version, no join ([`super::cad`]) | CAD core |
//! | `/cli/docs/av/read` | GET | read (each drawing and the configuration) | none: the AV reading of a set ([`super::cad`]) | CAD core |
//! | `/cli/docs/erase` | POST | owner | tier 0: `erase_participant` | K-PURGE-7 |
//! | `/cli/docs/new`, `/cli/docs/open-for` | POST | edit / read (an agent: own workspace, own person) | `open_file` / `join_shared` ([`super::agent_live`]) | 0.47.2 |
//! | `/cli/docs/render` | GET | read (an agent: own workspace) | the core's `render` hook ([`super::core_hooks`]) | 0.47.2 |
//!
//! Comments and claims by layer ride `/cli/docs/tool` (POST): every verb
//! the file's registry runs through `BlobSession::run_tool` (`comment`,
//! `reply`, `resolve`, `comment --delete`, `comments`, `reanchor`; on
//! PSD/PSB files `layer list|show|diff|blame`, `outline`, `node`, `claim
//! --node|--renew|--release`), see [`super::tier0`].
//!
//! **Any other file** (not Markdown) is a tier-0 doc on the same routes
//! ([`super::tier0`]): presence, a lease, versions, restore, `write --base`
//! with bytes; a verb that needs a text doc refuses with `not_a_text_doc`
//! (exit 2). Byte payloads ride as base64 (`bytesB64`): `write` sends them,
//! `read` and `show` answer with them.
//!
//! Every param may come in the query string or the JSON body (the body
//! wins): `workspace` (handle, name, id or root; an agent's own when
//! absent) and `path` (workspace-relative, or absolute). An agent may add
//! `onBehalfOf` (a person) to any verb (K-ID-10): its edits then carry that
//! person and wait for their approval, without being held.
//!
//! **Multiplayer cores** ([`super::cores`]): every doc open of a file whose
//! core is off (Markdown, text and code, any other file) is refused with
//! `403 core_off` (exit 3), before the runtime, the rights or the kit are
//! asked. The switches are written only through `/cli/settings/update`
//! (Owner or Admin), never a docs route.
//!
//! Refusals use the comms shape `{"ok":false,"error":{"code","hint"}}` so
//! the permission-card wrapper can teach them (`not_connected` →
//! `k2 connections add`). Status codes, for the CLI's exit codes: 400 bad
//! input or path (exit 2), 403 refused (3), 404 no such file or doc (4),
//! 409 stale or conflicts (1), 422 declined (4), 423 a quarantined doc
//! (`doc_quarantined`, 3), 429 rate-limited (2), 500 disk error (1), 503
//! docs unavailable. A kit error also names its own exit (`error.exit`,
//! the kit's K-EXIT-1 table), which the CLI prefers: a store holding a
//! newer kit's data answers 409 `store_newer` with exit 6.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{json, Value};

use k2_mpc_base::session::position::{self, At, LineCol, LineRange};
use k2_mpc_base::session::{
    Approval, ApprovalState, ClaimId, ClaimInfo, ClaimPolicy, ConflictRegion, DiskState, EditOptions, EditResult, EditWithError,
    HistoryOptions, LogItem, LogQuery, Need, Notes, RosterEntry, Role, Session, SessionError, Stay, UndoMode, UndoOutcome,
    UndoRequest, VersionInfo, WriteOptions, WriteOutcome,
};
use k2_core::{cli_name, log_debug, product_name};
use k2_mpc_base::blob::BlobError;
use k2_mpc_base::session::LimitSource;
use k2_mpc_base::store::{DocKey, DocStore, StoreError};
use k2_mpc_base::text::merge::Conflict;
use k2_mpc_base::text::Hunk;
use k2_mpc_base::{DocError, ParticipantKind};

use super::caller::{refusal, DocCaller};
use super::host::{self, CrossRefusal, DocRights, Principal};
use super::shares::{self, Share};
use super::target::{self, Target};
use k2_daemon_ctx::CliResponse;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

pub const STATUS: &str = "/cli/docs/status";
pub const READ: &str = "/cli/docs/read";
pub const WHO: &str = "/cli/docs/who";
pub const LOG: &str = "/cli/docs/log";
pub const OPEN: &str = "/cli/docs/open";
pub const LEAVE: &str = "/cli/docs/leave";
pub const VIEW: &str = "/cli/docs/view";
pub const CURSOR: &str = "/cli/docs/cursor";
pub const EDIT: &str = "/cli/docs/edit";
pub const WRITE: &str = "/cli/docs/write";
pub const UNDO: &str = "/cli/docs/undo";
pub const REDO: &str = "/cli/docs/redo";
pub const APPROVE: &str = "/cli/docs/approve";
pub const APPROVALS: &str = "/cli/docs/approvals";
pub const SHARES: &str = "/cli/docs/shares";
pub const SHARE: &str = "/cli/docs/share";
pub const UNSHARE: &str = "/cli/docs/unshare";
pub const FLUSH: &str = "/cli/docs/flush";
pub const TOOL: &str = "/cli/docs/tool";
/// A batch of an any-file doc's edit verbs as one change (a `.dxf`'s: kit
/// `BlobSession::run_batch`), the calls on stdin one per line ([`super::tier0`]).
pub const BATCH: &str = "/cli/docs/batch";

/// The family's prefix (passport allowlist, cell arm, dispatcher arm).
pub const PREFIX: &str = "/cli/docs/";

/// Largest POST body: a 4 MiB doc as a JSON string, escaped, plus room.
pub const MAX_BODY: usize = 12 << 20;

/// Largest `write` body: a whole tier-0 file at the cap
/// ([`super::BLOB_MAX_BYTES`]) as base64, plus room.
pub const MAX_WRITE_BODY: usize = (super::BLOB_MAX_BYTES as usize).div_ceil(3) * 4 + (1 << 20);

/// The body cap for one request to `path` (query string allowed): `write`
/// carries a whole file, the rest at most a Markdown doc.
pub fn max_body(path: &str) -> usize {
    let route = path.split('?').next().unwrap_or(path);
    if route == WRITE {
        MAX_WRITE_BODY.max(MAX_BODY)
    } else {
        MAX_BODY
    }
}

/// Most undo/redo steps one call may ask for.
const MAX_STEPS: usize = 100;

const ROOT: &str = k2_mpc_markdown::ROOT;

/// Every route, for the dispatcher arm and the tests.
pub const ROUTES: &[&str] = &[
    STATUS, super::cores::CORES_ROUTE, READ, WHO, LOG, OPEN, LEAVE, VIEW, CURSOR, EDIT, WRITE, UNDO, REDO, APPROVE, APPROVALS, SHARES, SHARE,
    UNSHARE, FLUSH, TOOL, BATCH, VERSIONS, SHOW, DIFF, RESTORE, NAME, REVERT, MV, BLAME, LEASE, CLAIM, ACTIVITY,
    super::export::EXPORT, super::export::TARGETS, super::export::STATUS, super::export::CANCEL, super::export::FETCH,
    super::annotations::PURGE, super::annotations::ERASE, super::preview::route::PREVIEW, super::say::SAY, USE_THEIRS,
    super::cad::DRAW, super::cad::READ, super::cad::AV, super::cad::REVERT,
    super::agent_live::NEW, super::agent_live::OPEN_FOR, super::agent_live::RENDER,
];

/// Tier 0's lease (K-T0-2): acquire, renew, release, break.
pub const LEASE: &str = "/cli/docs/lease";
/// Agent presence (kit amendment 13): take, renew, release a claim.
pub const CLAIM: &str = "/cli/docs/claim";
/// Agent presence: the doc's recent reads, edits and claims.
pub const ACTIVITY: &str = "/cli/docs/activity";

pub const VERSIONS: &str = "/cli/docs/versions";
pub const SHOW: &str = "/cli/docs/show";
pub const DIFF: &str = "/cli/docs/diff";
pub const RESTORE: &str = "/cli/docs/restore";
pub const NAME: &str = "/cli/docs/name";
pub const REVERT: &str = "/cli/docs/revert";
pub const MV: &str = "/cli/docs/mv";
pub const BLAME: &str = "/cli/docs/blame";
/// "Use their version" after an outside save of a text doc: the doc becomes
/// the file as the other program saved it, as ONE change by the caller at
/// the current version, which their undo reverses ([`super::theirs`]).
pub const USE_THEIRS: &str = "/cli/docs/use-theirs";

fn is_post_route(path: &str) -> bool {
    matches!(
        path,
        "/cli/docs/open"
            | "/cli/docs/leave"
            | "/cli/docs/view"
            | "/cli/docs/cursor"
            | "/cli/docs/approve"
            | "/cli/docs/share"
            | "/cli/docs/unshare"
            | "/cli/docs/flush"
            | "/cli/docs/tool"
            | "/cli/docs/batch"
            | "/cli/docs/name"
            | "/cli/docs/mv"
            | "/cli/docs/lease"
            | "/cli/docs/claim"
            | "/cli/docs/export"
            | "/cli/docs/export/cancel"
            | "/cli/docs/comments/purge"
            | "/cli/docs/erase"
            | "/cli/docs/say"
            | "/cli/docs/use-theirs"
            | "/cli/docs/cad/revert"
    ) || is_edit_route(path)
        || super::agent_live::is_post(path)
}

fn is_edit_route(path: &str) -> bool {
    matches!(
        path,
        "/cli/docs/edit"
            | "/cli/docs/write"
            | "/cli/docs/undo"
            | "/cli/docs/redo"
            | "/cli/docs/restore"
            | "/cli/docs/revert"
    )
}

/// Request input: the JSON body over the query params.
pub(super) struct Input<'a> {
    pub(super) params: &'a HashMap<String, String>,
    pub(super) body: Value,
}

impl Input<'_> {
    pub(super) fn str(&self, k: &str) -> Option<String> {
        match self.body.get(k) {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Number(n)) => Some(n.to_string()),
            _ => self.params.get(k).cloned(),
        }
    }

    pub(super) fn u64(&self, k: &str) -> Result<Option<u64>, CliResponse> {
        match self.body.get(k) {
            Some(Value::Number(n)) => n.as_u64().map(Some).ok_or_else(|| bad(format!("{k} must be a whole number"))),
            Some(Value::Null) | None => match self.params.get(k) {
                Some(v) => v.trim().parse::<u64>().map(Some).map_err(|_| bad(format!("{k} must be a whole number"))),
                None => Ok(None),
            },
            Some(_) => Err(bad(format!("{k} must be a whole number"))),
        }
    }
}

pub(super) fn bad(msg: impl Into<String>) -> CliResponse {
    with_exit(refusal("400 Bad Request", "bad_request", msg), k2_mpc_base::tools::exit::USAGE)
}

impl Input<'_> {
    /// A boolean flag: JSON `true`, or `1` / `true` in the query.
    pub(super) fn flag(&self, k: &str) -> bool {
        match self.body.get(k) {
            Some(Value::Bool(b)) => *b,
            _ => self.str(k).is_some_and(|v| v == "1" || v == "true"),
        }
    }
}

/// A person on this box, by login (or `owner`, or `person:<key>`), as a pid.
fn person_pid(named: &str) -> Result<String, CliResponse> {
    let login = named.trim();
    let login = login.strip_prefix(host::PERSON_PREFIX).unwrap_or(login);
    let key = k2_core::notify_prefs::People::load()
        .map(|p| p.person_key(login))
        .unwrap_or_else(|_| login.to_ascii_lowercase());
    if host::person_exists(&key) {
        Ok(format!("{}{key}", host::PERSON_PREFIX))
    } else {
        Err(refusal("404 Not Found", "person_not_found", format!("no person '{named}' on this server")))
    }
}

/// Anyone a `log` filter names: `me`, a pid as is, a person by login, or an
/// agent by its workspace.
pub(super) fn any_pid(named: &str, caller: &DocCaller) -> Result<String, CliResponse> {
    let n = named.trim();
    if n.eq_ignore_ascii_case("me") {
        return Ok(caller.pid());
    }
    if Principal::parse(n).is_some() || n.starts_with("kit:") {
        return Ok(n.to_string());
    }
    if let Ok(p) = person_pid(n) {
        return Ok(p);
    }
    match target::workspace_root(n) {
        Ok((id, _)) => Ok(format!("{}{id}", host::AGENT_PREFIX)),
        Err(_) => Err(refusal("404 Not Found", "participant_not_found", format!("no person or agent '{named}' here"))),
    }
}

/// Whose records `approvals` lists: `forPerson` (the kit's `approvals
/// --on-behalf-of me|P`, its alias of `log --pending`, P30), else the
/// caller's with `mine`; `None` lists everyone's the caller may see.
pub(super) fn approvals_for(input: &Input<'_>, caller: &DocCaller) -> Result<Option<String>, CliResponse> {
    if let Some(p) = input.str("forPerson").filter(|p| !p.trim().is_empty()) {
        return any_pid(&p, caller).map(Some);
    }
    Ok(input.flag("mine").then(|| caller.pid()))
}

pub(super) fn ok(mut v: Value) -> CliResponse {
    if let Some(o) = v.as_object_mut() {
        o.insert("ok".into(), Value::Bool(true));
    }
    CliResponse::ok_json(v.to_string())
}

fn target_refusal(r: target::Refusal) -> CliResponse {
    refusal(r.status, r.code, r.message)
}

/// The entry for every transport. `caller` is resolved; `method` is the
/// HTTP method; `params` the query (or the cell's parsed params); `body`
/// the raw POST body (JSON object, may be empty).
pub fn handle(method: &str, path: &str, params: &HashMap<String, String>, body: &[u8], caller: &DocCaller) -> CliResponse {
    let is_post = method.eq_ignore_ascii_case("POST");
    if !ROUTES.contains(&path) {
        return CliResponse::not_found();
    }
    // POST guard (feedback_post_only_route_guards): mutating verbs are
    // POST-only on every transport; reads are GET.
    if is_post_route(path) && !is_post {
        return CliResponse::method_not_allowed();
    }
    if !is_post_route(path) && is_post {
        return refusal("405 Method Not Allowed", "method_not_allowed", "use GET for this route");
    }
    let body = if body.iter().all(u8::is_ascii_whitespace) {
        Value::Object(Default::default())
    } else {
        match serde_json::from_slice::<Value>(body) {
            Ok(v @ Value::Object(_)) => v,
            Ok(_) => return bad("body must be a JSON object"),
            Err(e) => return bad(format!("body is not JSON: {e}")),
        }
    };
    // Provenance (who put restored text back) is the kit's alone: it stamps
    // it in its own undo, redo and revert. A request naming it is refused
    // before anything reaches the kit.
    if let Some(k) = provenance_field(params, &body) {
        return with_exit(
            refusal(
                "400 Bad Request",
                "provenance_is_kit_only",
                format!("`{k}` can't be set: who restored text is recorded by the docs kit itself, in its own undo, redo and revert"),
            ),
            k2_mpc_base::tools::exit::USAGE,
        );
    }
    let input = Input { params, body };

    // Export jobs (`k2 doc export`): status, cancel, fetch name a job, not a doc.
    if super::export::JOB_ROUTES.contains(&path) {
        return super::export::job_route(path, caller, &input);
    }
    // Agent live docs (0.47.2): new, open --for, view --out. The agent's
    // workspace is pinned there from the query and the body each.
    if super::agent_live::ROUTES.contains(&path) {
        return super::agent_live::handle(path, caller, params, &input);
    }
        // Settings → Cores → Multiplayer: the switches (read-only, any caller).
    if path == super::cores::CORES_ROUTE {
        return super::cores::cores_route_for(caller, input.str("path").as_deref());
    }
    if path == STATUS && input.str("path").is_none_or(|p| p.trim().is_empty()) {
        return ok(json!({ "pool": super::pool_json() }));
    }
    if matches!(path, SHARES | SHARE | UNSHARE) {
        return shares_route(path, caller, &input);
    }
    // The AV reading of a set of drawings: each drawing (and the
    // configuration) is resolved, gated and rights-checked on its own.
    if path == super::cad::AV {
        return super::cad::av_route(caller, &input);
    }
    let on_behalf = match super::caller::on_behalf_pid(caller, input.str("onBehalfOf").as_deref()) {
        Ok(p) => p,
        Err(r) => return r,
    };
    // The target first, then its core, then the runtime (MC-5): with every
    // core off the runtime never starts, and a call says core_off, not
    // "still starting".
    let target = match target::resolve(input.str("workspace").as_deref(), &input.str("path").unwrap_or_default(), caller.default_workspace()) {
        Ok(t) => t,
        Err(r) => {
            let r = target_refusal(r);
            if path == super::export::EXPORT {
                super::export::audit_early_refusal(None, &caller.pid(), &input, &r);
            }
            return r;
        }
    };
    // The CAD reads take drawings only, and answer for the CAD core while
    // it is off (never the any-file core that serves a drawing then).
    if super::cad::on_a_drawing(path) {
        if let Some(r) = super::cad::precheck(&target) {
            return r;
        }
    }
    if let Err(r) = super::cores::gate(&target) {
        if path == super::export::EXPORT {
            super::export::audit_early_refusal(Some(&target), &caller.pid(), &input, &r);
        }
        return r;
    }
    let rt = match super::runtime() {
        Ok(rt) => rt,
        Err(u) => return refusal("503 Service Unavailable", "docs_unavailable", u.message()),
    };
    let store = rt.store();
    let rights = match rights_or_refusal(caller, &target, input.str("workspace").as_deref(), store.as_deref()) {
        Ok(r) => r,
        Err(resp) => {
            if path == super::export::EXPORT {
                super::export::audit_early_refusal(Some(&target), &caller.pid(), &input, &resp);
            }
            return resp;
        }
    };
    drop(store);
    // A `.blend` is read-only while the blend core is on: the calls that
    // would write one are refused with their own reason first
    // (`blend_read_only`; the kit refuses them too, by the edit right).
    {
        let argv: Option<Vec<String>> =
            input.body.get("argv").and_then(Value::as_array).map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect());
        if let Some(r) = super::blend_read_only::refused(path, &target.rel, is_edit_route(path) || path == USE_THEIRS, argv.as_deref()) {
            return r;
        }
    }
    // A drawing is read-only while the CAD core is on: the whole-file write
    // routes and the pack's edit verbs are refused with their own reason
    // (`cad_read_only`; the kit refuses them too, by the edit right).
    {
        let argv: Option<Vec<String>> =
            input.body.get("argv").and_then(Value::as_array).map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect());
        if let Some(r) = super::cad_read_only::refused(path, &target.rel, is_edit_route(path) || path == USE_THEIRS, argv.as_deref()) {
            return r;
        }
    }
    // History reads need the history right (K-PERM-9); the kit checks it
    // too, this gives the refusal its own code first.
    if matches!(path, LOG | VERSIONS | SHOW | DIFF | RESTORE | BLAME) && !rights.history {
        return with_exit(
            refusal("403 Forbidden", "history_forbidden", "you may read this doc but not its history"),
            k2_mpc_base::tools::exit::REFUSED,
        );
    }
    let call = Call { caller, on_behalf: on_behalf.as_deref(), target: &target, input: &input, rights, turn: super::turn::current(caller) };
    // Previews (contract Item 8): the doc's renderer, read right checked above
    // (history for a version, in the route).
    if path == super::preview::route::PREVIEW {
        return super::preview::route::handle(&rt, &call);
    }
    // A drawing's reads (the CAD core): the current version, no join.
    if super::cad::on_a_drawing(path) {
        return super::cad::handle(path, &rt, &call);
    }
    // Say something in the doc's live room (read right, POST only, rate-limited).
    if path == super::say::SAY {
        return super::say::handle(&rt, &call);
    }
    // `k2 doc export` (P24), on either tier: the kit's export verb decides
    // which right (read; history with a version).
    if path == super::export::EXPORT || path == super::export::TARGETS {
        return super::export::doc_route(path, &rt, &call);
    }
    if target.tier == target::Tier::Blob {
        return super::tier0::handle(path, &rt, &call, None);
    }
    // A batch is an any-file doc's (a drawing's edit verbs); a text doc's
    // edits are one call each.
    if path == BATCH {
        return bad(format!(
            "{CLI_NAME} doc batch takes an any-file doc's edit verbs (a .dxf drawing's); {} is a live doc, whose edits are one call each",
            target.rel
        ));
    }
    // A text file a pack refuses (too_large, not_utf8, binary,
    // mixed_line_endings) is a tier-0 doc instead, with the reason on every
    // answer; so is one already stored as a tier-0 doc (it stays one).
    let session = match open(&rt, &target) {
        Ok(s) => s,
        Err(OpenError::CoreOff(r)) => return r,
        Err(OpenError::Session(SessionError::Declined(d))) => {
            let why = super::tier0::Fallback { code: d.code.to_string(), message: d.message.clone() };
            return super::tier0::handle(path, &rt, &call, Some(&why));
        }
        Err(OpenError::Session(SessionError::PackMismatch { stored, .. })) if stored == k2_mpc_base::store::BLOB_DOC_PACK => {
            let message = match target.tier {
                target::Tier::Deck => "it was opened as an any-file doc earlier (before the Slides core was on), and stays one",
                target::Tier::Timeline => "it was opened as an any-file doc earlier (before the Timeline core was on), and stays one",
                target::Tier::Scene => "it was opened as an any-file doc earlier (before the 3D scene core was on), and stays one",
                _ => "it was opened as an any-file doc earlier (its text was refused then), and stays one",
            };
            let why = super::tier0::Fallback { code: "stored_as_any_file".into(), message: message.into() };
            return super::tier0::handle(path, &rt, &call, Some(&why));
        }
        Err(e) => return e.into_response(),
    };
    if path == super::annotations::PURGE || path == super::annotations::ERASE {
        return with_exit(
            refusal(
                "400 Bad Request",
                "comments_any_file_only",
                format!("{} is a live text doc: comments, their purge and participant erasure are on any-file docs", target.rel),
            ),
            k2_mpc_base::tools::exit::USAGE,
        );
    }
    if path == LEASE {
        return with_exit(
            refusal(
                "400 Bad Request",
                "no_lease_on_text",
                format!(
                    "{} is a live text doc: everyone's edits merge live, so it has no lease. Leases are for files that aren't text ({CLI_NAME} doc lease photo.png)",
                    target.rel
                ),
            ),
            k2_mpc_base::tools::exit::USAGE,
        );
    }
    if path == MV {
        let s = &session;
        return mv(
            &rt,
            &call,
            || {
                let j = join(s, &call, Stay::UntilIdle)?;
                s.flush(j.conn).map(|_| ())
            },
            |p: &std::path::Path| s.file_moved(p).map(|_| ()),
        );
    }
    let r = verb(path, &session, &call);
    let (r, s) = match r {
        // The pool unloaded the session between open and the call (it was
        // idle and nobody held it), or K2 closed it (kit v0.9.7.2's host
        // close: its core was switched off): open again, once. After a
        // close the gate answers `core_off`.
        Err(VerbError::Session(SessionError::Unloaded | SessionError::Closed { .. })) => match open(&rt, &target) {
            Ok(s) => (verb(path, &s, &call), s),
            Err(e) => return e.into_response(),
        },
        r => (r, session),
    };
    match r {
        Ok(resp) => resp,
        // An agent's edit (or claim) ran into someone's claim: it waits in
        // line, and the bounce reaches its terminal and Chatter.
        Err(VerbError::Session(e @ SessionError::Claimed { .. })) => super::claims::bounced(&s, &call, &e),
        Err(e) => e.into_response(),
    }
}

/// The claim policy for this caller's edits: agents respect each other's
/// claims (a bounce, exit 5); a person is never held back by one.
fn policy(c: &Call) -> ClaimPolicy {
    match c.caller {
        DocCaller::Agent { .. } => ClaimPolicy::Respect,
        DocCaller::Person { .. } => ClaimPolicy::Ignore,
    }
}

/// Heads-up notes for the CLI's stderr: one `note: …` line each.
fn notes_text(n: &Notes) -> Value {
    if n.is_empty() {
        Value::Null
    } else {
        Value::String(n.to_string())
    }
}

fn claim_json(c: &ClaimInfo) -> Value {
    // A claim by node on a blob doc (kit A5): its node keys; `lines` is then
    // the first and last node's #N (display only).
    let nodes = match &c.span {
        k2_mpc_base::session::ClaimSpan::Nodes { keys } => Value::from(keys.iter().map(|k| k.as_str().to_string()).collect::<Vec<_>>()),
        _ => Value::Null,
    };
    json!({
        "nodes": nodes,
        "id": c.id.to_string(),
        "pid": c.pid,
        "name": c.name,
        "label": pid_label(&c.pid),
        "lines": [c.lines.first, c.lines.last],
        "takenMs": c.taken_ms,
        "expiresMs": c.expires_ms,
        "remainingMs": c.remaining_ms,
        "note": c.note,
        "hold": c.hold,
        "forEdit": c.for_edit,
        "waiters": c.waiters,
    })
}

/// `claim`: `action` take (default: `lines` a,b, `ttlMs`, `note`, `hold`) |
/// renew (`id`, `ttlMs`, `hold`) | release (`id`; none: all yours). Needs
/// edit (release: read).
fn claim(s: &Session, c: &Call) -> Result<CliResponse, VerbError> {
    let input = c.input;
    let ttl = input.u64("ttlMs").map_err(VerbError::Response)?;
    let id = match input.str("id").filter(|i| !i.trim().is_empty()) {
        Some(i) => Some(
            ClaimId::parse(i.trim()).ok_or_else(|| VerbError::Response(bad(format!("{i:?} is not a claim id (claim-12 or 12)"))))?,
        ),
        None => None,
    };
    let hold = match input.body.get("hold") {
        Some(Value::Bool(b)) => Some(*b),
        _ => input.str("hold").map(|h| h == "1" || h == "true"),
    };
    let action = input.str("action").map(|a| a.trim().to_ascii_lowercase()).unwrap_or_else(|| "take".into());
    let j = join(s, c, Stay::UntilIdle)?;
    match action.as_str() {
        "take" | "" => {
            let lines = input.str("lines").ok_or_else(|| VerbError::Response(bad("lines is required (a,b)")))?;
            let (first, last) = parse_lines(&lines).map_err(|m| VerbError::Response(bad(m)))?;
            let note = input.str("note").map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
            let info = s.claim(j.conn, LineRange { root: ROOT.to_string(), first, last }, ttl, note, hold.unwrap_or(false))?;
            Ok(ok(json!({ "doc": doc_json(c.target), "action": "take", "claim": claim_json(&info) })))
        }
        "renew" => {
            let info = s.renew_claim(j.conn, id, ttl, hold)?;
            Ok(ok(json!({ "doc": doc_json(c.target), "action": "renew", "claim": claim_json(&info) })))
        }
        "release" => {
            let ids = s.release_claim(j.conn, id)?;
            let exit = if ids.is_empty() { k2_mpc_base::tools::exit::NO } else { k2_mpc_base::tools::exit::OK };
            Ok(ok(json!({
                "doc": doc_json(c.target),
                "action": "release",
                "released": ids.iter().map(ToString::to_string).collect::<Vec<_>>(),
                "exit": exit,
            })))
        }
        other => Err(VerbError::Response(bad(format!("action must be take, renew or release (got {other})")))),
    }
}

/// Fields that would name a restore's provenance (the kit's spec U23):
/// refused on every route, in the query or the JSON body, at any depth.
const PROVENANCE_FIELDS: &[&str] =
    &["restores", "restored", "restoredBy", "restoredIn", "restored_by", "restored_in", "provenance", "root", "roots"];

/// The first provenance field a request names, if any.
pub(super) fn provenance_field(params: &HashMap<String, String>, body: &Value) -> Option<String> {
    fn walk(v: &Value) -> Option<String> {
        match v {
            Value::Object(o) => o.iter().find_map(|(k, v)| {
                if PROVENANCE_FIELDS.iter().any(|f| f.eq_ignore_ascii_case(k)) {
                    Some(k.clone())
                } else {
                    walk(v)
                }
            }),
            Value::Array(a) => a.iter().find_map(walk),
            _ => None,
        }
    }
    params.keys().find(|k| PROVENANCE_FIELDS.iter().any(|f| f.eq_ignore_ascii_case(k))).cloned().or_else(|| walk(body))
}

/// One doc call, resolved.
pub(crate) struct Call<'a> {
    pub(super) caller: &'a DocCaller,
    /// `person:<key>` when an agent acts for that person.
    pub(super) on_behalf: Option<&'a str>,
    pub(super) target: &'a Target,
    pub(super) input: &'a Input<'a>,
    pub(super) rights: DocRights,
    /// The host turn of an agent's call ([`super::turn::current`]), on every
    /// write the call makes; `None` for people and shells. Never read from
    /// the request.
    pub(super) turn: Option<k2_mpc_base::Turn>,
}

impl Call<'_> {
    /// [`WriteOptions`] with this caller's claim policy and turn.
    fn write_options(&self) -> WriteOptions {
        let o = WriteOptions::new().policy(policy(self));
        match self.turn {
            Some(t) => o.turn(t),
            None => o,
        }
    }

    /// [`HistoryOptions`] (revert, restore) with this call's turn.
    fn history_options(&self) -> HistoryOptions {
        match self.turn {
            Some(t) => HistoryOptions::new().turn(t),
            None => HistoryOptions::new(),
        }
    }
}

/// K2's own rights check before the kit's (the kit re-asks on every call):
/// it gives the refusal its teaching code.
pub(crate) fn rights_or_refusal(
    caller: &DocCaller,
    t: &Target,
    workspace_param: Option<&str>,
    store: Option<&DocStore>,
) -> Result<DocRights, CliResponse> {
    rights_uncapped(caller, t, workspace_param, store).map(|r| super::cad_read_only::cap(&t.rel, super::blend_read_only::cap(&t.rel, r)))
}

fn rights_uncapped(
    caller: &DocCaller,
    t: &Target,
    workspace_param: Option<&str>,
    store: Option<&DocStore>,
) -> Result<DocRights, CliResponse> {
    let rights = match caller.principal() {
        Principal::Person(k) => host::cap_agent_folder(host::person_rights(&k), &t.rel),
        Principal::Agent(id) => match host::agent_rights(&id, &t.project_id, &t.rel, store) {
            Ok(r) => r,
            Err(CrossRefusal::NotConnected) => {
                let shown = workspace_param.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&t.project_id);
                let shown = if shown.is_empty() { "<workspace>" } else { shown };
                let hint = format!(
                    "'{shown}' is not a local connection — add it with \
                     `{CLI_NAME} connections add {shown}` (or ask your human: Settings → \
                     Workspaces / Agents → <workspace> → Connections). Same-workspace is always allowed."
                );
                return Err(refusal("403 Forbidden", "not_connected", hint));
            }
            Err(CrossRefusal::NotShared) => {
                // `workspace` + `path` let the permission wrapper fill in
                // `k2 permission request docs.share from= path=` (walls.rs).
                let ws = workspace_label(&t.project_id);
                return Err(CliResponse {
                    status: "403 Forbidden",
                    content_type: "application/json",
                    body: json!({
                        "ok": false,
                        "error": {
                            "code": "doc_not_shared",
                            "hint": format!(
                                "{} is in workspace {ws}, which hasn't shared it with yours. A person shares it ({CLI_NAME} doc share), or you ask with a permission card",
                                t.rel
                            ),
                            "workspace": ws,
                            "path": t.rel,
                        },
                    })
                    .to_string(),
                });
            }
        },
    };
    if !rights.read {
        return Err(refusal("403 Forbidden", "doc_forbidden", "you can't read this doc"));
    }
    Ok(rights)
}

/// Load the doc synced with its file (`open_file`): import a new one,
/// reconcile a stored one with edits made while it was closed. A loaded
/// session is returned as is (its file is kept true by the watcher and the
/// kit's stat backup, which also checks on every join).
///
/// The file's multiplayer core must be on ([`super::cores::gate`], MC-4):
/// checked first, so a loaded session of a core that was turned off is
/// never handed out, on any path (the `Unloaded` retry, export's fallback).
pub(crate) fn open(rt: &Arc<super::Runtime>, t: &Target) -> Result<Arc<Session>, OpenError> {
    super::cores::gate(t).map_err(OpenError::CoreOff)?;
    let key = t.key();
    if let Some(s) = rt.get(&key) {
        return Ok(s);
    }
    if rt.get_blob(&key).is_some() {
        return Err(OpenError::Session(SessionError::PackMismatch {
            stored: k2_mpc_base::store::BLOB_DOC_PACK.to_string(),
            pack: t.tier.pack().to_string(),
        }));
    }
    let pack: Arc<dyn k2_mpc_base::session::Pack> = match t.tier {
        target::Tier::Text(_) => Arc::new(k2_mpc_text::TextPack::for_path(&t.rel).unwrap_or(k2_mpc_text::PACK)),
        // A deck (the Slides core): a live keyed doc, written back by splicing
        // into its carrier. A deck the pack declines (or one over the kit's
        // keyed limit) is a tier-0 doc, as any declined file.
        target::Tier::Deck => Arc::new(k2_mpc_pptx::PptxLive::default()),
        // A timeline (the timeline core) and a scene (the blend core): live
        // keyed docs written back by splicing into their carrier, as a deck.
        // One the pack declines (another version, too large, more than one
        // timeline) is a tier-0 doc, indexed by its blob pack.
        target::Tier::Timeline => Arc::new(k2_mpc_timeline::live::TimelineLive::default()),
        target::Tier::Scene => super::blend_read_only::live_pack(),
        _ => Arc::new(k2_mpc_markdown::PACK),
    };
    let opened = rt.open(&key, &t.abs, &t.root, pack);
    if let Err(SessionError::Doc(DocError::Quarantined)) = &opened {
        log_debug!("[docs] WARN: {} is quarantined (kit v0.9.5): its stored history holds content the kit refuses; not loaded", host::key_label(&key));
    }
    opened.map_err(OpenError::Session)
}

/// Why [`open`] gave no session: the file's core is off (K2's own refusal,
/// never the kit's `Declined`, which would send the file to tier 0), or the
/// kit's error.
pub(crate) enum OpenError {
    CoreOff(CliResponse),
    Session(SessionError),
}

impl OpenError {
    pub(super) fn into_response(self) -> CliResponse {
        match self {
            OpenError::CoreOff(r) => r,
            OpenError::Session(e) => session_error(&e),
        }
    }
}

pub(super) enum VerbError {
    Session(SessionError),
    Response(CliResponse),
}

impl From<SessionError> for VerbError {
    fn from(e: SessionError) -> Self {
        VerbError::Session(e)
    }
}

impl VerbError {
    pub(super) fn into_response(self) -> CliResponse {
        match self {
            VerbError::Response(r) => r,
            VerbError::Session(e) => session_error(&e),
        }
    }
}

/// `r` with `error.exit` set: the CLI exits with it (the kit's K-EXIT-1
/// table, `tools::session_exit`, for every session error).
pub(super) fn with_exit(mut r: CliResponse, exit: u8) -> CliResponse {
    if let Ok(mut v) = serde_json::from_str::<Value>(&r.body) {
        if let Some(e) = v.get_mut("error").and_then(Value::as_object_mut) {
            e.insert("exit".into(), json!(exit));
            r.body = v.to_string();
        }
    }
    r
}

/// `r` (a JSON object answer) with `k` set to `v`.
fn with_field(mut r: CliResponse, k: &str, v: Value) -> CliResponse {
    if let Ok(mut body) = serde_json::from_str::<Value>(&r.body) {
        if let Some(o) = body.as_object_mut() {
            o.insert(k.into(), v);
            r.body = body.to_string();
        }
    }
    r
}

/// The kit's errors on the wire (SESSIONS.md "Errors"), each with its exit
/// code (`error.exit`).
pub fn session_error(e: &SessionError) -> CliResponse {
    with_exit(session_error_body(e), k2_mpc_base::tools::session_exit(e))
}

/// A quarantined doc (kit v0.9.5): what every verb on it answers.
pub const QUARANTINED_HINT: &str = concat!("quarantined: this doc's stored history holds content ", product_name!(), " doesn't accept, so it isn't \
     opened as a live doc. Nothing was changed, and the file itself is as it was: edit it outside ", cli_name!(), " doc for now, and \
     report it (the daemon log names the doc)");

/// A doc with a damaged record in the store (the kit's `MPC-E503`): what
/// every verb on it and its tab answer. Only that doc is refused. Which
/// record it is goes to the log, never to a person.
pub const DAMAGED_HINT: &str = "This document's saved history is damaged, so it can't be opened here. Your file is safe and unchanged. \
     You can go on in a copy of it. Its history stays here until somebody has looked at it.";

/// The kit's `MPC-E502` `store_newer` (v0.9.5): the store holds a newer
/// kit's data (`table`), so a purge or rewrite is refused before anything
/// changed. The hint is the kit's message word for word (it says which K2
/// to upgrade to); exit 6 comes from `session_exit`.
fn store_newer(err: &StoreError, table: &str) -> CliResponse {
    CliResponse {
        status: "409 Conflict",
        content_type: "application/json",
        body: json!({
            "ok": false,
            "error": { "code": "store_newer", "id": "MPC-E502", "hint": err.to_string(), "table": table },
        })
        .to_string(),
    }
}

/// A refusal the kit's registry names: 409, K2's code beside the kit's id.
/// `session_error` adds the exit from `session_exit`.
fn kit_refusal(code: &str, id: &str, hint: String) -> CliResponse {
    CliResponse {
        status: "409 Conflict",
        content_type: "application/json",
        body: json!({ "ok": false, "error": { "code": code, "id": id, "hint": hint } }).to_string(),
    }
}

/// What `MPC-E520` tells the caller: the kit's line (which engine wrote the
/// doc), then that nothing happened and what to do.
fn engine_mismatch_hint(e: &dyn std::fmt::Display) -> String {
    format!(
        "{e}. It isn't opened as a live doc: nothing was changed, and the file itself is as it was. \
         Edit it outside {CLI_NAME} doc for now, and report it"
    )
}

/// What `MPC-E527` tells the caller: the kit's line (which engine's entry
/// or stamp, for which doc), then that nothing was written and what to do.
fn entry_engine_refused_hint(e: &dyn std::fmt::Display) -> String {
    format!(
        "{e}. This is a bug in the writer, not in the doc: nothing was written, and the doc and the file are as they \
         were. Report it with the file's path"
    )
}

/// What `MPC-E169` tells the caller: the kit's line (the doc is on the
/// native engine, which this build doesn't have), then that only this doc
/// is refused, nothing changed, and what to do.
pub(super) fn native_engine_missing_hint(e: &dyn std::fmt::Display) -> String {
    format!(
        "{e}. Only this doc is refused: nothing of it was read or changed, the file itself is as it was, \
         and every other doc works as usual. A newer {PRODUCT_NAME} opened it live; update {PRODUCT_NAME} to open it live again"
    )
}

/// `4m 10s`, `35s`.
fn human_ms(ms: u64) -> String {
    let s = ms.div_ceil(1000);
    match s {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m {}s", s / 60, s % 60),
        s => format!("{}h {}m", s / 3600, s / 60 % 60),
    }
}

fn session_error_body(e: &SessionError) -> CliResponse {
    match e {
        // Tier 0 (kit amendment 3).
        SessionError::Leased { holder, name, expires_ms } => {
            let left = expires_ms.saturating_sub(host::now_ms());
            CliResponse {
                status: "409 Conflict",
                content_type: "application/json",
                body: json!({
                    "ok": false,
                    "error": {
                        "code": "leased",
                        // The kit's id (its registry is private to it): a client matches on it.
                        "id": "MPC-E701",
                        "hint": format!(
                            "leased by {} for another {}: nothing was written. Try again after it expires, or ask them to let go ({CLI_NAME} doc lease --release)",
                            pid_label(holder),
                            human_ms(left)
                        ),
                        "holder": holder,
                        "holderName": name,
                        "expiresMs": expires_ms,
                        "retryAfterMs": left,
                    },
                })
                .to_string(),
            }
        }
        // Agent presence (kit amendment 13). An agent's bounce is answered
        // by `claims::bounced` (it waits in line); this is everyone else's.
        SessionError::Claimed { id, by, lines, remaining_ms, note, .. } => CliResponse {
            status: "409 Conflict",
            content_type: "application/json",
            body: json!({
                "ok": false,
                "error": {
                    "code": "claimed",
                    "id": "MPC-E301",
                    "hint": format!(
                        "lines {}–{} are claimed by {}{} for another {}; nothing applied",
                        lines.0,
                        lines.1,
                        pid_label(by),
                        note.as_deref().map(|n| format!(" (\"{n}\")")).unwrap_or_default(),
                        human_ms(*remaining_ms)
                    ),
                    "claim": id.to_string(),
                    "by": by,
                    "lines": [lines.0, lines.1],
                    "remainingMs": remaining_ms,
                    "retryAfterMs": remaining_ms,
                },
            })
            .to_string(),
        },
        SessionError::NoClaim(id) => refusal(
            "404 Not Found",
            "no_claim",
            match id {
                Some(id) => format!("no live claim {id} here (it ended); {CLI_NAME} doc who lists the claims"),
                None => "you hold no claim here".to_string(),
            },
        ),
        SessionError::ClaimContended { id, waiters, remaining_ms } => refusal(
            "409 Conflict",
            "claim_contended",
            format!(
                "{waiters} waiting for {id}: you can't extend it or hold it now (it ends in {}); finish, or release it",
                human_ms(*remaining_ms)
            ),
        ),
        SessionError::BadClaim(m) => bad(m.clone()),
        SessionError::NoLease => refusal(
            "409 Conflict",
            "no_lease",
            concat!("nobody holds a lease on it (a daemon restart drops leases); take one with ", cli_name!(), " doc lease"),
        ),
        SessionError::NoBlobStore => refusal(
            "503 Service Unavailable",
            "any_file_off",
            "any-file docs are off on this server (their store didn't open; see the daemon log)",
        ),
        // Kit v0.9.5 (rollback onto a newer kit's store): a purge or rewrite
        // is refused before anything changes. The registry's MPC-E502
        // `store_newer`; the kit's message is the guidance, passed on as is.
        SessionError::Store(err @ StoreError::NewerData { table })
        | SessionError::Blob(BlobError::Store(err @ StoreError::NewerData { table })) => store_newer(err, table),
        // Kit v0.10.2 (MPC-E502): a store a newer build stamped, which this
        // build reads but won't rewrite or purge. Exit 6.
        SessionError::Store(err @ StoreError::RewriteNewer { .. })
        | SessionError::Blob(BlobError::Store(err @ StoreError::RewriteNewer { .. })) => {
            kit_refusal("store_newer", "MPC-E502", err.to_string())
        }
        // Kit v0.23.0, grouped saves (MPC-E526 `store_recovering`, exit 1): a
        // commit failed at the disk and the store is going back to what was on
        // disk; nothing was applied. The kit's id and exit, K2's words.
        // One doc's record is damaged (MPC-E503): that doc alone is refused.
        SessionError::Store(StoreError::Corrupt(what)) | SessionError::Blob(BlobError::Store(StoreError::Corrupt(what))) => {
            log_debug!("[docs] WARN: a call met a damaged record in the docs store ({what})");
            CliResponse { status: "500 Internal Server Error", ..kit_refusal("doc_damaged", "MPC-E503", DAMAGED_HINT.to_string()) }
        }
        SessionError::Store(StoreError::Recovering) | SessionError::Blob(BlobError::Store(StoreError::Recovering)) => {
            kit_report(e, Some(STORE_RECOVERING_HINT))
        }
        // Kit v0.10.2 (MPC-E520): a doc another engine or stored format wrote.
        // It is never read, on open or on delete and purge. Exit 6.
        SessionError::EngineMismatch { .. } => kit_refusal("engine_mismatch", "MPC-E520", engine_mismatch_hint(e)),
        SessionError::Store(err @ StoreError::ForeignEngine { .. })
        | SessionError::Blob(BlobError::Store(err @ StoreError::ForeignEngine { .. })) => {
            kit_refusal("engine_mismatch", "MPC-E520", engine_mismatch_hint(err))
        }
        // Kit v0.24.0 (MPC-E527 `entry_engine_refused`): a store write that
        // holds a log entry, or an engine stamp, of the other engine. Refused
        // before anything was written; no K2 path writes one (a writer's bug),
        // so it is named, never the 500 `store_error`. Exit 6.
        SessionError::Store(err @ (StoreError::EntryEngineRefused { .. } | StoreError::EngineStampRefused { .. }))
        | SessionError::Blob(BlobError::Store(
            err @ (StoreError::EntryEngineRefused { .. } | StoreError::EngineStampRefused { .. }),
        )) => kit_refusal("entry_engine_refused", "MPC-E527", entry_engine_refused_hint(err)),
        // Kit v0.20.0 (MPC-E169): a doc the native engine wrote (a newer
        // K2's Beta), on this build, which doesn't have it (K2 keeps the
        // native engine off). Only that doc is refused, on open and delete;
        // the store and every other doc work. The kit gives it as its own
        // variant; the store's form is matched too, in case one reaches K2
        // unconverted. Exit 6.
        SessionError::NativeEngineMissing { .. } => {
            kit_refusal("native_engine_missing", "MPC-E169", native_engine_missing_hint(e))
        }
        SessionError::Store(err @ StoreError::NativeEngineMissing { .. })
        | SessionError::Blob(BlobError::Store(err @ StoreError::NativeEngineMissing { .. })) => {
            kit_refusal("native_engine_missing", "MPC-E169", native_engine_missing_hint(err))
        }
        // Kit v0.10.2 (MPC-E112): a positional edit whose `--base` version
        // the kit no longer holds. Exit 8; the same request never works again.
        SessionError::BaseExpired { base } => kit_refusal(
            "base_expired",
            "MPC-E112",
            format!("version {base} is no longer kept as a base; read the doc again and retry"),
        ),
        SessionError::Blob(BlobError::TooLarge { limit }) => refusal(
            "422 Unprocessable Entity",
            "too_large",
            format!("that is over the {} limit for any-file docs", target::human_bytes(*limit)),
        ),
        SessionError::Blob(err) => refusal("500 Internal Server Error", "blob_error", format!("the stored file failed: {err}")),
        SessionError::Store(StoreError::NoVersion(_, v)) => {
            refusal("404 Not Found", "no_such_version", format!("no version {v} of this doc ({CLI_NAME} doc versions)"))
        }
        SessionError::Store(StoreError::PurgedVersion(_, v)) => {
            refusal("404 Not Found", "purged_version", format!("version {v} was purged; its content is gone"))
        }
        SessionError::Store(StoreError::CurrentVersion(_, v)) => {
            refusal("409 Conflict", "current_version", format!("version {v} is the current one; write or restore another first"))
        }
        SessionError::Held { reason } => refusal(
            "409 Conflict",
            "held",
            format!("held ({reason}): too many of your edits for this person wait for their approval; ask them to approve or decline some"),
        ),
        SessionError::RevertTooOld { seq } => refusal(
            "409 Conflict",
            "revert_too_old",
            format!("change {seq} is older than the revert window; restore an older version instead ({CLI_NAME} doc restore --version V)"),
        ),
        SessionError::NoSuchChange(seq) => refusal("404 Not Found", "no_such_change", format!("no change {seq} in this doc")),
        SessionError::Deleted => refusal("404 Not Found", "doc_deleted", "this doc was removed (its workspace is gone)"),
        SessionError::Store(err) => refusal("500 Internal Server Error", "store_error", format!("the docs store failed: {err}")),
        SessionError::Forbidden { need } => match need {
            Need::Read => refusal("403 Forbidden", "doc_forbidden", "you can't read this doc"),
            Need::Edit => refusal("403 Forbidden", "doc_forbidden", "you can't edit this doc (read-only)"),
            Need::History => refusal("403 Forbidden", "history_forbidden", "you may read this doc but not its history"),
            Need::Approver => refusal(
                "403 Forbidden",
                "not_the_approver",
                "only the person this change was made for can approve or decline it",
            ),
            Need::AuthorOrOwner => refusal(
                "403 Forbidden",
                "not_author_or_owner",
                "only the change's author, the person it was made for, or an owner can revert it",
            ),
            Need::Owner => refusal(
                "403 Forbidden",
                "not_the_owner",
                "only the doc's owner (the box owner or an Admin login) can do that, e.g. break someone else's lease",
            ),
            // Kit A4 (MPC-E116): a read-only share comments only when the
            // share grants it; edit implies it.
            Need::Comment => kit_report(e, Some(
                concat!("you can read this doc but not comment on it: commenting needs edit, or a share with the comment grant \
                 (a person runs ", cli_name!(), " doc share <file> --with <your workspace> --comment). Nothing changed. Read the threads: ", cli_name!(), " doc comments <file>"),
            )),
            _ => refusal("403 Forbidden", "doc_forbidden", "refused"),
        },
        SessionError::NotJoined { .. } => refusal("409 Conflict", "not_joined", "your connection to this doc closed; run the command again"),
        SessionError::Stale { expected, actual } => CliResponse {
            status: "409 Conflict",
            content_type: "application/json",
            body: json!({ "ok": false, "error": { "code": "stale", "hint": format!("doc changed since {expected} (now {actual}): nothing applied. Read it again ({CLI_NAME} doc cat) and redo the edit from what you see"), "expected": expected, "actual": actual } }).to_string(),
        },
        SessionError::RateLimited { retry_after_ms } => CliResponse {
            status: "429 Too Many Requests",
            content_type: "application/json",
            body: json!({ "ok": false, "error": { "code": "rate_limited", "hint": format!("too many edits; retry in {retry_after_ms} ms"), "retryAfterMs": retry_after_ms } }).to_string(),
        },
        SessionError::Declined(d) => CliResponse {
            status: "422 Unprocessable Entity",
            content_type: "application/json",
            body: json!({ "ok": false, "error": { "code": "declined", "reason": d.code, "hint": format!("live editing is off for this file: {}", d.message) } }).to_string(),
        },
        SessionError::NotFound(_) => refusal("404 Not Found", "doc_not_found", "no such doc"),
        SessionError::NoApproval { seq } => {
            refusal("404 Not Found", "no_approval", format!("change {seq} wasn't made on anyone's behalf"))
        }
        SessionError::BadApproval(m) => refusal("409 Conflict", "bad_approval", m.clone()),
        SessionError::BadPath(m) => refusal("400 Bad Request", "bad_path", m.clone()),
        SessionError::Disk(m) => refusal("500 Internal Server Error", "disk_error", format!("the file couldn't be read or written: {m}")),
        SessionError::PackMismatch { stored, pack } => {
            refusal("409 Conflict", "pack_mismatch", format!("this doc was stored as {stored}, not {pack}"))
        }
        // MPC-E115: an identity the kit refuses (K2's to fix, not the caller's).
        SessionError::BadParticipant(_) => kit_report(e, None),
        SessionError::BadPosition(m) | SessionError::BadEdit(m) => bad(m.clone()),
        // Kit v0.9.5 (hardening): an update with content the kit never uses
        // (subdocument updates are refused), unapplied; and a stored doc
        // holding such content, quarantined (never loaded as live). Both are
        // plain refusals (exit 3), never a 500.
        SessionError::Doc(DocError::Unaccepted) => refusal(
            "422 Unprocessable Entity",
            "update_unaccepted",
            concat!("that update holds content ", product_name!(), " doesn't accept: nothing was applied"),
        ),
        SessionError::Doc(DocError::Quarantined) => refusal("423 Locked", "doc_quarantined", QUARANTINED_HINT),
        // Kit v0.18.0 (MPC-E162 to MPC-E165): the native engine's refusals.
        // K2 runs the kit on Yrs (the native engine is off), so none is
        // reachable today; should one arrive, it answers with the kit's id,
        // name, exit and next step, never a bare `bad_request`.
        SessionError::Doc(
            DocError::RootKindNotNative { .. }
            | DocError::ReplicaLagging
            | DocError::VectorNeedsParts { .. }
            | DocError::NeedsStateTransfer,
        ) => kit_report(e, None),
        // `DocError` is `#[non_exhaustive]` (kit v0.9.5): any other engine
        // error, today's and a later kit's, is the caller's bad input.
        SessionError::Doc(d) => bad(d.to_string()),
        SessionError::Released | SessionError::Unloaded => {
            refusal("503 Service Unavailable", "docs_unavailable", "live docs are restarting; run the command again")
        }
        // K2 closed this doc's live session (a multiplayer core switched
        // off) and the one reopen met it again: the next call gets the
        // gate's `core_off`, or a fresh session if the core is back on.
        SessionError::Closed { .. } => {
            refusal("503 Service Unavailable", "docs_closed", "this file's live session was just closed; run the command again")
        }
        // Kit A1 (MPC-E715): the pack refuses agent writes (PSD/PSB files).
        SessionError::AgentWriteRefused => kit_report(e, Some(
            concat!("agents don't write this file type: nothing was written. Save your version as a new file beside it \
             (", cli_name!(), " doc cat can't help: make it with your own tools), then comment on this one naming it: \
             ", cli_name!(), " doc comment --doc --body \"what I changed and why\" --proposal <new file> <file>"),
        )),
        // MPC-E822: a live keyed doc that isn't a table (a deck, a board) is
        // at its size limit, and the change would grow it. Nothing was
        // applied. Plain words for whoever made the change, naming the limit
        // and whose it is (kit v0.18.0: `KeyedAtLimit`, with the limit's
        // source; the details carry `limit` and `limit_source`).
        SessionError::KeyedAtLimit { limit, from, .. } => kit_report(e, Some(&keyed_at_limit_hint(*limit, *from))),
        // Kit v0.21.0 (MPC-E180 to MPC-E182): noting the version an app
        // opened ([`super::opened`]) was refused. Nothing was noted, so that
        // app's next save merges as it always did; the kit's id, name and
        // exit, with K2's words and what to do next.
        SessionError::OpenedUnknown { version } => kit_report(e, Some(&opened_unknown_hint(*version))),
        SessionError::OpenedGone { version } => kit_report(e, Some(&opened_gone_hint(*version))),
        SessionError::OpenedNoFile => kit_report(e, Some(OPENED_NO_FILE_HINT)),
        // Every other kit refusal (the structure index, comments, claims by
        // node, annotation limits, and any a later kit adds): the kit's
        // report, its name as the code, with what to do next.
        other => kit_report(other, None),
    }
}

/// What `MPC-E526` (`store_recovering`) tells the caller.
pub(super) const STORE_RECOVERING_HINT: &str = "saving to disk failed a moment ago, so the docs are going back to what was last \
     saved: nothing was applied. Read the doc again (a change from the last fraction of a second may be missing), then retry";

/// What `MPC-E180` (`opened_version_unknown`) says: the doc never had that
/// version, so nothing was noted.
pub(super) fn opened_unknown_hint(version: u64) -> String {
    format!(
        "this doc has no version {version}, so nothing was noted: the app's next save merges from the doc's latest \
         version, as it always did. Name a version the doc has ({CLI_NAME} doc versions), or open the file as it is now"
    )
}

/// What `MPC-E181` (`opened_version_gone`) says: the version was purged or
/// not kept. The same version never works again; K2 notes the file as it is
/// now instead ([`super::opened::note`]).
pub(super) fn opened_gone_hint(version: u64) -> String {
    format!(
        "version {version} of this doc is gone (purged or not kept), so nothing was noted. Don't ask for that version \
         again: note the file as it is now (open it again)"
    )
}

/// What `MPC-E182` (`opened_no_file`) says.
pub(super) const OPENED_NO_FILE_HINT: &str = concat!("this doc has no file on disk (or its file is missing), so no other app \
     saves it: nothing was noted. Nothing to do; edit it with ", cli_name!(), " doc");

/// What `MPC-E822` (`keyed_at_limit`) tells the person or agent: the limit,
/// and which one applied (this server's for the file type, the file type's
/// own, or this server's for every file type).
pub(super) fn keyed_at_limit_hint(limit: usize, from: LimitSource) -> String {
    let whose = match from {
        LimitSource::HostPerPack => "the limit this server sets for this file type",
        LimitSource::PackDefault => "this file type's own limit",
        // `LimitSource` is `#[non_exhaustive]`: a later source reads as the
        // server-wide one until K2 names it.
        _ => "this server's limit for every file type",
    };
    format!(
        "this file is too big to change live: it is at its limit of {limit} parts ({whose}; its items and their \
         fields, counting deleted items until they are cleared away). Nothing was changed. Read it ({CLI_NAME} doc cat), \
         remove parts it no longer needs, then make the change again"
    )
}

/// HTTP status for a kit exit code (the CLI exits with `error.exit`).
pub(super) fn status_for_exit(exit: u8) -> &'static str {
    match exit {
        1 | 5 | 8 => "409 Conflict",
        2 => "400 Bad Request",
        3 => "403 Forbidden",
        4 => "404 Not Found",
        _ => "500 Internal Server Error",
    }
}

/// A kit refusal from its report (`docs/ERRORS.md`): `code` the registry's
/// name, `id`, the message and what to do next as `hint` (K2's own words
/// when `hint` is given), `next`, `nextStep` (the verb to run, as data),
/// `details` (an ambiguous address's candidates are listed in the hint
/// too, at most the kit's 20) and `retryAfterMs` when the kit says when.
pub(super) fn kit_report(e: &SessionError, hint: Option<&str>) -> CliResponse {
    let r = e.report();
    let v = super::tier0::report_value(&r);
    let mut text = match hint {
        Some(h) => h.to_string(),
        None => format!("{}. {}", r.message(), r.next()),
    };
    for c in v["details"]["candidates"].as_array().into_iter().flatten() {
        let addr = c["address"].as_str().or_else(|| c["key"].as_str()).unwrap_or("?");
        match c["position"].as_str().or_else(|| c["place"].as_str()) {
            Some(at) => text.push_str(&format!("\n  {addr} ({at})")),
            None => text.push_str(&format!("\n  {addr}")),
        }
    }
    let mut err = json!({
        "code": r.entry().name,
        "id": r.id(),
        "hint": text,
        "next": r.next(),
        "nextStep": v.get("next_step").cloned().unwrap_or(Value::Null),
        "details": v.get("details").cloned().unwrap_or_else(|| json!({})),
    });
    if let Some(ms) = v["details"]["retry_after_ms"].as_u64() {
        err["retryAfterMs"] = json!(ms);
    }
    CliResponse {
        status: status_for_exit(r.exit()),
        content_type: "application/json",
        body: json!({ "ok": false, "error": err }).to_string(),
    }
}

/// A one-shot verb's connection: the pid's shared CLI connection (one
/// writer across verbs; the kit keeps one per pid, via and
/// on-behalf-of), held when `stay` is `Held`. A person's writer is free
/// again when it ends ([`super::person_writer`]).
fn join(s: &Session, c: &Call, stay: Stay) -> Result<k2_mpc_base::session::Joined, SessionError> {
    super::person_writer::join_once(s, c.caller.participant(c.on_behalf), stay)
}

fn verb(path: &str, s: &Arc<Session>, c: &Call) -> Result<CliResponse, VerbError> {
    let (t, input, rights) = (c.target, c.input, c.rights);
    match path {
        STATUS => {
            // Any verb joins (as the kit's reference binding does): status
            // makes the caller present too.
            join(s, c, Stay::UntilIdle)?;
            let st = s.status()?;
            Ok(ok(json!({
                "doc": doc_json(t),
                "tier": 1,
                "pack": t.tier.pack(),
                "family": t.tier.family(),
                "version": st.version,
                "participants": st.participants,
                "connections": st.connections,
                "logEntries": st.log_entries,
                "estimatedBytes": st.estimated_bytes,
                "declined": st.declined,
                "disk": disk_json(st.disk.as_ref()),
                "rights": rights.json(),
                // Who to ask for more access (the read-only bar).
                "accessOwner": host::access_owner_json(),
            })))
        }
        TOOL => tool(s, c),
        CLAIM => claim(s, c),
        ACTIVITY => {
            let n = input.u64("n").map_err(VerbError::Response)?.unwrap_or(20).clamp(1, 256) as usize;
            let j = join(s, c, Stay::UntilIdle)?;
            let rows = s.activity(j.conn, n)?;
            let rendered: String = rows
                .iter()
                .map(|a| {
                    format!(
                        "{}  {:<28} {:<12} {:<16}{}\n",
                        super::tier0::utc(a.at_ms),
                        pid_label(&a.pid),
                        a.kind.as_str(),
                        a.verb,
                        a.lines.as_ref().map(|l| format!(" lines {}-{}", l.first, l.last)).unwrap_or_default()
                    )
                })
                .collect();
            Ok(ok(json!({
                "doc": doc_json(t),
                "activity": rows.iter().map(|a| json!({
                    "pid": a.pid,
                    "name": a.name,
                    "label": pid_label(&a.pid),
                    "kind": a.kind.as_str(),
                    "verb": a.verb,
                    "lines": a.lines.as_ref().map(|l| json!([l.first, l.last])),
                    "atMs": a.at_ms,
                    "claim": a.claim.map(|c| c.to_string()),
                })).collect::<Vec<_>>(),
                "rendered": rendered,
            })))
        }
        BLAME => {
            // P22, `blame [-L a,b]`: read + history (gated above and by the
            // kit). Each line's most recent author by change id.
            let range = match input.str("lines").filter(|l| !l.trim().is_empty()) {
                Some(l) => {
                    let (first, last) = parse_lines(&l).map_err(|m| VerbError::Response(bad(m)))?;
                    Some(LineRange { root: ROOT.to_string(), first, last })
                }
                None => None,
            };
            let j = join(s, c, Stay::UntilIdle)?;
            let b = s.blame(j.conn, ROOT, range)?;
            Ok(ok(json!({
                "doc": doc_json(t),
                "version": b.version,
                "lines": b.lines.iter().map(|l| json!({
                    "line": l.line,
                    "text": l.text,
                    "author": l.author,
                    "authorLabel": pid_label(&l.author),
                    "change": l.change,
                    "kind": l.kind.as_ref().map(lower),
                    "via": l.via,
                    "atMs": l.at_ms,
                    "onBehalfOf": l.on_behalf_of,
                    "approval": l.approval.as_ref().map(lower),
                    "erased": l.erased,
                    // Text an undo, redo or revert put back: blamed on its
                    // original author; who put it back, and in which change.
                    "restoredBy": l.restored_by,
                    "restoredByLabel": l.restored_by.as_deref().map(pid_label),
                    "restoredIn": l.restored_in,
                })).collect::<Vec<_>>(),
                "rendered": b.render(|pid| Some(pid_label(pid))),
                "porcelain": b.porcelain(),
            })))
        }
        FLUSH => {
            let j = join(s, c, Stay::UntilIdle)?;
            let f = s.flush(j.conn)?;
            // An explicit save: every change so far on disk too (grouped
            // commits, kit v0.23.0), not only written back to the file.
            let durable = super::runtime().is_ok_and(|rt| rt.flush_saves("save"));
            Ok(ok(json!({
                "durable": durable,
                "doc": doc_json(t),
                "written": f.written,
                "hash": f.hash,
                "disk": disk_json(f.disk.as_ref()),
            })))
        }
        READ => {
            let j = join(s, c, Stay::UntilIdle)?;
            if let Some(lines) = input.str("lines") {
                let (first, last) = parse_lines(&lines).map_err(|m| VerbError::Response(bad(m)))?;
                s.set_view(j.conn, LineRange { root: ROOT.to_string(), first, last })?;
            }
            let r = s.read(j.conn)?;
            super::claims::record_read(c.caller, &t.key(), r.version);
            let text = String::from_utf8(r.bytes.clone()).map_err(|_| VerbError::Response(bad("doc bytes are not UTF-8")))?;
            let disk_matches = std::fs::read(&t.abs).map(|b| b == r.bytes).unwrap_or(false);
            Ok(ok(json!({
                "doc": doc_json(t),
                "version": r.version,
                "text": text,
                "contributorsSinceLastRead": r.contributors_since_last_read,
                "diskMatches": disk_matches,
                "rights": rights.json(),
            })))
        }
        WHO => {
            let j = join(s, c, Stay::UntilIdle)?;
            let roster = s.roster(j.conn)?;
            Ok(ok(json!({ "doc": doc_json(t), "roster": roster.iter().map(roster_json).collect::<Vec<_>>() })))
        }
        OPEN => {
            let j = join(s, c, Stay::Held)?;
            Ok(ok(json!({
                "doc": doc_json(t),
                "tier": 1,
                "pack": t.tier.pack(),
                "family": t.tier.family(),
                "version": j.version,
                "client": j.client,
                "rights": rights.json(),
            })))
        }
        LEAVE => {
            let j = join(s, c, Stay::UntilIdle)?;
            let left = s.leave(j.conn)?;
            Ok(ok(json!({ "doc": doc_json(t), "left": left })))
        }
        VIEW => {
            let lines = input.str("lines").ok_or_else(|| VerbError::Response(bad("lines is required (a,b)")))?;
            let (first, last) = parse_lines(&lines).map_err(|m| VerbError::Response(bad(m)))?;
            let j = join(s, c, Stay::UntilIdle)?;
            let r = s.set_view(j.conn, LineRange { root: ROOT.to_string(), first, last })?;
            Ok(ok(json!({ "doc": doc_json(t), "view": { "first": r.first, "last": r.last } })))
        }
        CURSOR => {
            let at = input.str("at").ok_or_else(|| VerbError::Response(bad("at is required (L:C)")))?;
            let anchor = parse_line_col(&at).map_err(|m| VerbError::Response(bad(m)))?;
            let head = match input.str("to") {
                Some(to) => parse_line_col(&to).map_err(|m| VerbError::Response(bad(m)))?,
                None => anchor,
            };
            let j = join(s, c, Stay::UntilIdle)?;
            let cur = s.set_cursor(j.conn, ROOT, At::Line(anchor), At::Line(head))?;
            Ok(ok(json!({ "doc": doc_json(t), "cursor": { "anchor": cur.anchor, "head": cur.head } })))
        }
        EDIT => edit(s, c),
        WRITE => write(s, c),
        UNDO | REDO => {
            let steps = input.u64("steps").map_err(VerbError::Response)?.unwrap_or(1) as usize;
            if steps == 0 || steps > MAX_STEPS {
                return Err(VerbError::Response(bad(format!("steps must be 1..={MAX_STEPS}"))));
            }
            let mode = match input.str("mode").as_deref().map(str::trim) {
                None | Some("") | Some("all") => UndoMode::All,
                Some("partial") => UndoMode::Partial,
                Some("drop") => UndoMode::Drop,
                Some(other) => return Err(VerbError::Response(bad(format!("mode must be all, partial or drop (got {other})")))),
            };
            let mut req = UndoRequest::steps(steps).mode(mode);
            if let Some(t) = c.turn {
                req = req.turn(t);
            }
            if let Some(p) = input.str("forPerson").filter(|p| !p.trim().is_empty()) {
                req = req.for_person(person_pid(&p).map_err(VerbError::Response)?);
            }
            let j = join(s, c, Stay::UntilIdle)?;
            let out = if path == UNDO { s.undo_with(j.conn, &req)? } else { s.redo_with(j.conn, &req)? };
            own_change(c, &out);
            Ok(undo_response(c, out))
        }
        REVERT => {
            let change = input
                .u64("change")
                .map_err(VerbError::Response)?
                .ok_or_else(|| VerbError::Response(bad(concat!("change is required: the change number from ", cli_name!(), " doc log"))))?;
            let partial = input.flag("partial");
            let j = join(s, c, Stay::UntilIdle)?;
            let out = s.revert_with(j.conn, change, partial, &c.history_options())?;
            own_change(c, &out);
            Ok(undo_response(c, out))
        }
        RESTORE => {
            let v = input
                .u64("version")
                .map_err(VerbError::Response)?
                .ok_or_else(|| VerbError::Response(bad(concat!("version is required: a version id from ", cli_name!(), " doc versions"))))?;
            let j = join(s, c, Stay::UntilIdle)?;
            let r = s.restore_with(j.conn, v, &c.history_options())?;
            super::claims::record_read(c.caller, &t.key(), r.version);
            edit_reply(s, c, &r, Some(("restored", json!(v))))
        }
        USE_THEIRS => {
            if !matches!(t.tier, target::Tier::Markdown | target::Tier::Text(_)) {
                return Err(VerbError::Response(with_exit(
                    refusal("409 Conflict", "not_a_text_doc", "use their version is for a text doc; a keyed doc's outside save keeps a copy (outside_save's copy)"),
                    k2_mpc_base::tools::exit::REFUSED,
                )));
            }
            let rev = input.u64("rev").map_err(VerbError::Response)?;
            let theirs = super::theirs::get(&t.key()).filter(|th| rev.is_none_or(|r| r == th.rev)).ok_or_else(|| {
                VerbError::Response(with_exit(
                    refusal(
                        "409 Conflict",
                        "theirs_gone",
                        concat!(product_name!(), " no longer has that outside save's text (a newer save came, or ", product_name!(), " restarted): compare the versions, or undo their save"),
                    ),
                    k2_mpc_base::tools::exit::REFUSED,
                ))
            })?;
            // The kit's replace at the current version: one change by the
            // caller (it diffs: only what differs changes), one undo step.
            let j = join(s, c, Stay::UntilIdle)?;
            let r = s.replace_text_with_options(j.conn, ROOT, &theirs.text, &c.write_options())?;
            super::claims::record_read(c.caller, &t.key(), r.version);
            edit_reply(s, c, &r, Some(("theirs", json!(theirs.rev))))
        }
        NAME => {
            let name = input
                .str("name")
                .filter(|n| !n.trim().is_empty())
                .ok_or_else(|| VerbError::Response(bad("name is required")))?;
            let v = input.u64("version").map_err(VerbError::Response)?;
            let j = join(s, c, Stay::UntilIdle)?;
            let id = s.name_version(j.conn, name.trim(), v)?;
            Ok(ok(json!({ "doc": doc_json(t), "version": id, "name": name.trim() })))
        }
        VERSIONS => {
            let j = join(s, c, Stay::UntilIdle)?;
            let vs = s.versions(j.conn)?;
            Ok(ok(json!({ "doc": doc_json(t), "versions": vs.iter().map(version_json).collect::<Vec<_>>() })))
        }
        LOG => {
            let mut q = LogQuery::default();
            if let Some(by) = input.str("by").filter(|p| !p.trim().is_empty()) {
                q = q.by(any_pid(&by, c.caller).map_err(VerbError::Response)?);
            }
            if let Some(since) = input.u64("sinceMs").map_err(VerbError::Response)? {
                q = q.since_ms(since);
            }
            if let Some(n) = input.u64("n").map_err(VerbError::Response)? {
                q = q.limit(n as usize);
            }
            if let Some(p) = input.str("forPerson").filter(|p| !p.trim().is_empty()) {
                q = q.on_behalf_of(any_pid(&p, c.caller).map_err(VerbError::Response)?);
            }
            if input.flag("pending") {
                q = q.pending();
            }
            let j = join(s, c, Stay::UntilIdle)?;
            let items = s.log(j.conn, &q)?;
            Ok(ok(json!({ "doc": doc_json(t), "log": items.iter().map(log_item_json).collect::<Vec<_>>() })))
        }
        SHOW => {
            let v = input
                .u64("version")
                .map_err(VerbError::Response)?
                .ok_or_else(|| VerbError::Response(bad("version is required")))?;
            let j = join(s, c, Stay::UntilIdle)?;
            let roots = s.show(j.conn, v)?;
            let text = roots.into_iter().find(|(r, _)| r == ROOT).map(|(_, t)| t).unwrap_or_default();
            Ok(ok(json!({ "doc": doc_json(t), "version": v, "text": text })))
        }
        DIFF => {
            // `fromVersion`, not `from`: the cell socket stamps `from` (the
            // sender) on every call.
            let from = input
                .u64("fromVersion")
                .map_err(VerbError::Response)?
                .ok_or_else(|| VerbError::Response(bad("fromVersion is required: a version id")))?;
            let to = input.u64("toVersion").map_err(VerbError::Response)?;
            let context = input.u64("context").map_err(VerbError::Response)?.unwrap_or(3).min(1000) as usize;
            let j = join(s, c, Stay::UntilIdle)?;
            let d = s.diff_version(j.conn, ROOT, from, to, context)?;
            Ok(ok(json!({ "doc": doc_json(t), "from": from, "to": to, "text": d.text, "differs": d.differs, "exit": d.exit() })))
        }
        APPROVE => {
            let seq = input.u64("change").map_err(VerbError::Response)?.ok_or_else(|| {
                VerbError::Response(bad("change is required: the change number from approvals or the edit"))
            })?;
            let state = match input.str("state").as_deref().map(str::trim) {
                Some("approved") | Some("approve") => ApprovalState::Approved,
                Some("declined") | Some("decline") => ApprovalState::Declined,
                _ => return Err(VerbError::Response(bad("state must be approved or declined"))),
            };
            let j = join(s, c, Stay::UntilIdle)?;
            let a = s.set_approval(j.conn, seq, state)?;
            Ok(ok(json!({ "doc": doc_json(t), "change": seq, "approval": approval_json(&a) })))
        }
        APPROVALS => {
            let pending_only = input.flag("pending");
            let for_person = approvals_for(input, c.caller).map_err(VerbError::Response)?;
            let j = join(s, c, Stay::UntilIdle)?;
            let rows: Vec<Value> = s
                .approvals(j.conn)?
                .into_iter()
                .filter(|(_, a)| !pending_only || a.state == ApprovalState::Pending)
                .filter(|(_, a)| for_person.as_ref().is_none_or(|p| &a.on_behalf_of == p))
                .map(|(seq, a)| json!({ "change": seq, "approval": approval_json(&a) }))
                .collect();
            Ok(ok(json!({ "doc": doc_json(t), "approvals": rows })))
        }
        _ => Ok(CliResponse::not_found()),
    }
}

/// An agent's own undo, redo or revert: it knows that change, so its next
/// edit is checked from the version after it.
fn own_change(c: &Call, out: &UndoOutcome) {
    if let UndoOutcome::Applied { result, .. } = out {
        super::claims::record_read(c.caller, &c.target.key(), result.version);
    }
}

/// The edit's own approval, when an agent made it on someone's behalf (the
/// kit records `Pending` with the change; edits are never held).
fn edit_reply(s: &Session, c: &Call, r: &EditResult, extra: Option<(&str, Value)>) -> Result<CliResponse, VerbError> {
    let mut v = json!({ "doc": doc_json(c.target), "result": edit_json(r) });
    if let Some(person) = c.on_behalf {
        v["onBehalfOf"] = json!(person);
        if !r.changed.is_empty() || r.lines_added + r.lines_removed > 0 {
            let j = join(s, c, Stay::UntilIdle)?;
            if let Some(a) = s.approval(j.conn, r.version)? {
                v["approval"] = approval_json(&a);
            }
        }
    }
    if let Some((k, val)) = extra {
        v[k] = val;
    }
    Ok(ok(v))
}

fn edit(s: &Arc<Session>, c: &Call) -> Result<CliResponse, VerbError> {
    let ops = match c.input.body.get("edits") {
        Some(Value::Array(a)) if !a.is_empty() => a.clone(),
        _ => return Err(VerbError::Response(bad("edits is required: a non-empty list"))),
    };
    // `ifVersion`, else (an agent) the version it last read: positions are
    // from that version, and the edit applies only if the doc is still
    // there. The kit checks the version and the claim policy under the
    // session lock (`edit_with_options`); a doc no longer at V is `Stale`
    // (exit 1) with nothing applied.
    let key = c.target.key();
    let if_version = match c.input.u64("ifVersion").map_err(VerbError::Response)? {
        Some(v) => Some(v),
        None => super::claims::last_read(c.caller, &key),
    };
    let j = join(s, c, Stay::UntilIdle)?;
    let mut opts = EditOptions::new().policy(policy(c));
    if let Some(t) = c.turn {
        opts = opts.turn(t);
    }
    if let Some(v) = if_version {
        opts = opts.if_version(v);
    }
    // Positions against the live text, computed and applied under the
    // session lock.
    let result = match s.edit_with_options(j.conn, ROOT, &opts, |live| hunks_for(live, &ops).map(|h| splice(live, &h))) {
        Ok(Some(r)) => r,
        Ok(None) => {
            let mut r = EditResult::default();
            r.version = s.status()?.version;
            r
        }
        Err(EditWithError::Compute(m)) => return Err(VerbError::Response(bad(m))),
        Err(EditWithError::Session(e)) => return Err(VerbError::Session(e)),
    };
    super::claims::record_read(c.caller, &key, result.version);
    edit_reply(s, c, &result, None)
}

fn write(s: &Arc<Session>, c: &Call) -> Result<CliResponse, VerbError> {
    // `text`, or `bytesB64` (what `k2 doc write` sends for every doc: the
    // same bytes for any file) holding UTF-8.
    let text = match (c.input.body.get("text"), c.input.body.get("bytesB64")) {
        (Some(Value::String(s)), _) => s.clone(),
        (None, Some(Value::String(b))) => {
            use base64::Engine as _;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(b.as_bytes())
                .map_err(|e| VerbError::Response(bad(format!("bytesB64 is not base64: {e}"))))?;
            String::from_utf8(bytes).map_err(|_| VerbError::Response(bad("a Markdown doc's new text must be UTF-8")))?
        }
        _ => return Err(VerbError::Response(bad("text is required (a string in the JSON body)"))),
    };
    // A text file's `cat` gives its exact bytes, BOM included. The kit
    // (base v0.9.1) takes one leading U+FEFF off a write body when the file
    // has a BOM, for `--base V` and `--base live` alike, so the file never
    // gets a second one; without a BOM in the file a leading U+FEFF is text.
    let base = c
        .input
        .str("base")
        .ok_or_else(|| VerbError::Response(bad("base is required: a version you read, or \"live\"")))?;
    let j = join(s, c, Stay::UntilIdle)?;
    let key = c.target.key();
    if base.trim() == "live" {
        let r = s.replace_text_with_options(j.conn, ROOT, &text, &c.write_options())?;
        super::claims::record_read(c.caller, &key, r.version);
        let warning = matches!(c.caller, DocCaller::Agent { .. }).then(|| {
            json!("--base live replaced whatever was there, including other people's edits since you read it; use --base <version> to merge")
        });
        let mut reply = edit_reply(s, c, &r, warning.map(|w| ("warning", w)))?;
        // A replace returns no notes of its own: what's waiting for this
        // caller (kit v0.9.7.2: an outside save may have removed their text)
        // is delivered here (`take_notes`), and the CLI prints it.
        if let Ok(n) = s.take_notes(j.conn) {
            if !n.is_empty() {
                reply = with_field(reply, "notes", notes_text(&n));
            }
        }
        return Ok(reply);
    }
    let base: u64 = base.trim().parse().map_err(|_| VerbError::Response(bad("base must be a version number or \"live\"")))?;
    let report = s.write_base_with_options(j.conn, ROOT, base, &text, &c.write_options())?;
    let out = report.outcome;
    let exit = out.exit();
    match &out {
        WriteOutcome::Applied(r) => {
            super::claims::record_read(c.caller, &key, r.version);
            edit_reply(s, c, r, Some(("notes", notes_text(&report.notes))))
        }
        WriteOutcome::Conflicts(_) => {
            // Who claimed or last edited each conflicting region, then the
            // write's own heads-up notes (kit v0.9.7.2: an outside save that
            // may have removed this caller's text says so here too).
            let mut who: Vec<String> =
                report.conflict_notes.iter().map(|(i, n)| format!("conflict {}: {n}", i + 1)).collect();
            who.extend(report.notes.lines());
            let current = s.status()?.version;
            Ok(write_conflict_response(c.target, &out, base, current, &who))
        }
        WriteOutcome::BaseExpired => Ok(with_exit(
            refusal(
                "409 Conflict",
                "base_expired",
                format!("version {base} is no longer kept as a base; read the doc again and retry"),
            ),
            exit,
        )),
    }
}

/// `mv` (P21): rename the doc's file within its workspace, keeping the doc
/// (history, presence, undo). Needs edit on the doc and at the new name.
/// Unwritten edits are flushed to the old name first; the file is renamed;
/// the store record and session move (`rekey`, `file_moved`). A failed
/// rekey renames the file back. File shares of the old name follow it
/// (K-PERM-11); a folder share covers the new name only if it is inside.
///
/// `flush` writes the doc's unwritten changes to the old name (it joins);
/// `moved` tells the session its file's new path (text or tier 0).
pub(super) fn mv(
    rt: &Arc<super::Runtime>,
    c: &Call,
    flush: impl FnOnce() -> Result<(), SessionError>,
    moved: impl FnOnce(&std::path::Path) -> Result<(), SessionError>,
) -> CliResponse {
    let t = c.target;
    if !c.rights.edit {
        return session_error(&SessionError::Forbidden { need: Need::Edit });
    }
    let Some(to) = c.input.str("to") else {
        return bad("to is required: the new name (relative to the workspace)");
    };
    let (new_rel, new_abs) = match target::resolve_new(t, &to) {
        Ok(x) => x,
        Err(r) => return target_refusal(r),
    };
    let new_key = DocKey { space: t.project_id.clone(), path: new_rel.clone() };
    let store = rt.store();
    if !host::rights_for(&c.caller.pid(), &new_key, store.as_deref()).edit {
        return with_exit(
            refusal("403 Forbidden", "doc_forbidden", format!("you can't create {new_rel} there")),
            k2_mpc_base::tools::exit::REFUSED,
        );
    }
    if let Err(e) = flush() {
        return session_error(&e);
    }
    if let Err(e) = std::fs::rename(&t.abs, &new_abs) {
        return with_exit(
            refusal("500 Internal Server Error", "disk_error", format!("rename failed: {e}")),
            k2_mpc_base::tools::exit::NO,
        );
    }
    if let Err(e) = rt.rekey(&t.key(), &new_key, &new_abs) {
        let _ = std::fs::rename(&new_abs, &t.abs);
        return session_error(&e);
    }
    if let Err(e) = moved(&new_abs) {
        log_debug!("[docs] WARN: file_moved after mv to {new_rel}: {e}");
    }
    let mut moved_shares = 0usize;
    if let Some(store) = store.as_deref() {
        if let Ok(list) = shares::list(store, Some(&t.project_id), None) {
            for sh in list.into_iter().filter(|sh| !sh.folder && sh.path == t.rel) {
                if shares::remove(store, &sh.owner, &sh.sharee, &sh.path).is_ok() {
                    let moved = Share { path: new_rel.clone(), ..sh };
                    if shares::put(store, &moved).is_ok() {
                        moved_shares += 1;
                    }
                }
            }
        }
    }
    ok(json!({
        "doc": { "workspace": t.project_id, "path": new_rel },
        "from": t.rel,
        "sharesMoved": moved_shares,
    }))
}

/// Most argv words a tool call may carry.
const MAX_ARGV: usize = 64;

/// The prefix fence lines name (`┄┄ k2 doc <nonce> BEGIN …`).
pub const FENCE_PREFIX: &str = concat!(cli_name!(), " doc");

/// `tool`: one `k2 doc <verb>` on the kit's text tools (`Session::run_tool`).
/// Body: `{argv: ["grep", "-n", "x"], stdin?: "<text>"}` (the doc path is
/// `path`, never in argv). Answers 200 with the tool's own outcome
/// (`exit` 0, 1 = the tool's "no", 2 = refused usage, nothing applied);
/// K2 and session refusals keep their HTTP status, so the permission
/// wrapper can teach them.
/// The Markdown pack's verb registry (the kit's text verbs and the pack's).
pub(super) fn registry() -> &'static k2_mpc_base::parity::Registry {
    static R: std::sync::OnceLock<k2_mpc_base::parity::Registry> = std::sync::OnceLock::new();
    R.get_or_init(|| k2_mpc_base::parity::Registry::for_pack(&k2_mpc_markdown::PACK).expect("the Markdown pack's verb registry"))
}

/// True when `argv` is an edit verb that `run_tool` runs (the kit's or the
/// pack's, by the kit's own flag): the ones `--if-version` guards.
pub(super) fn is_tool_edit(argv: &[String]) -> bool {
    use k2_mpc_base::parity::VerbKind;
    registry()
        .get(&k2_mpc_base::parity::verb_form(argv))
        .is_some_and(|v| v.kind == VerbKind::Edit && v.runs_through_run_tool())
}

/// A tool verb's refusal: exit 2 (usage, so no permission line), nothing
/// applied. An address refusal (kit v0.10.2: `MPC-E170` ambiguous, `MPC-E171`
/// a position with no version) also says its id and, when it has them, the
/// matches to choose from, so the caller can name one on the next try.
fn tool_refused(t: &Target, verb: &str, e: &k2_mpc_base::tools::ToolError) -> Value {
    let mut stderr = format!("{CLI_NAME} doc {verb}: {e}");
    let mut v = json!({ "doc": doc_json(t), "exit": e.exit(), "stdout": "" });
    if let k2_mpc_base::tools::ToolError::Address(report) = e {
        stderr.push_str(&format!(" ({})", report.id()));
        let error: Value = serde_json::from_str(&report.to_json()).expect("the kit's report is JSON");
        for c in error["details"]["candidates"].as_array().into_iter().flatten() {
            if let Some(address) = c["address"].as_str() {
                match c["position"].as_str() {
                    Some(at) => stderr.push_str(&format!("\n  {address} ({at})")),
                    None => stderr.push_str(&format!("\n  {address}")),
                }
            }
        }
        v["error"] = error;
    }
    v["stderr"] = Value::String(stderr);
    v
}

/// `notes` of a tool reply: the call's own warnings (kit v0.10.2: an agent's
/// edit by position with no version), then the heads-up notes.
fn tool_notes(notes: &Notes, warnings: &k2_mpc_base::tools::Warnings) -> Value {
    if warnings.is_empty() {
        return notes_text(notes);
    }
    let mut lines = warnings.lines().to_vec();
    if !notes.is_empty() {
        lines.push(notes.to_string());
    }
    Value::String(lines.join("\n"))
}

/// A pack's own refusal (kit v0.21.0): an id the pack registered
/// (`<PACK>-Ennn`, `Pack::errors`), or the kit's `MPC-E823 pack_refused`
/// for one a pack gives in text. The kit's own refusals (`MPC-E…`) aren't.
pub(super) fn is_pack_refusal(id: &str) -> bool {
    id == "MPC-E823" || !id.starts_with("MPC-")
}

/// The kit's result object (`ToolOutput::result`, `mpc.result/1`) as the
/// reply's JSON, unchanged.
pub(super) fn result_value(r: &k2_mpc_base::errors::Value) -> Value {
    serde_json::from_str(&r.to_json()).expect("the kit's result is JSON")
}

fn tool(s: &Arc<Session>, c: &Call) -> Result<CliResponse, VerbError> {
    let mut argv: Vec<String> = match c.input.body.get("argv") {
        Some(Value::Array(a)) if !a.is_empty() && a.len() <= MAX_ARGV => a
            .iter()
            .map(|v| v.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| VerbError::Response(bad("argv must be a list of strings")))?,
        _ => return Err(VerbError::Response(bad(format!("argv is required: the verb and its flags (at most {MAX_ARGV} words)")))),
    };
    let stdin = match c.input.body.get("stdin") {
        Some(Value::String(s)) => s.clone().into_bytes(),
        None | Some(Value::Null) => Vec::new(),
        Some(_) => return Err(VerbError::Response(bad("stdin must be a string"))),
    };
    let key = c.target.key();
    let is_edit = is_tool_edit(&argv);
    // An agent's edit verb is guarded by the version it last read (unless
    // it named one): an edit from a stale read is refused, exit 1.
    let guarded = if is_edit { super::claims::guard_argv(c.caller, &key, &mut argv) } else { None };
    let j = join(s, c, Stay::UntilIdle)?;
    // Kit v0.21.0: `json: true` (the CLI's `--json`) asks for the call's
    // result as data (`mpc.result/1`): every outcome is one object, its exit
    // the text form's, and stdout is that object's JSON line.
    let mut opts = k2_mpc_base::tools::ToolOptions::new().policy(policy(c)).result_json(c.input.flag("json"));
    if let Some(t) = c.turn {
        opts = opts.turn(t);
    }
    let out = match s.run_tool_with(j.conn, ROOT, &argv, &stdin, &opts) {
        Ok(o) => o,
        Err(k2_mpc_base::tools::ToolRunError::Tool(e)) => return Ok(ok(tool_refused(c.target, &argv[0], &e))),
        Err(k2_mpc_base::tools::ToolRunError::Session(e)) => {
            if is_edit {
                text_verb_refused(c, j.wire_id, &argv[0], &e.report().id().to_string(), holder_of(&e));
            }
            return Err(VerbError::Session(e));
        }
    };
    if let (true, Some(r)) = (is_edit, out.refusal.as_ref()) {
        text_verb_refused(c, j.wire_id, &argv[0], &r.id().to_string(), None);
    }
    if !is_edit || out.changed.is_some() {
        super::claims::record_read(c.caller, &key, out.version);
    }
    let me = c.caller.participant(c.on_behalf);
    let mut stderr = if out.changed.is_some() {
        format!("{} as {}", out.stderr_summary, me.name)
    } else {
        out.stderr_summary.clone()
    };
    // A pack's own refusal (kit v0.21.0: its registered id, or MPC-E823
    // `pack_refused` for one the pack gives in text) says what it means and
    // what to do next, as the any-file docs' tool reports do.
    if let Some(r) = out.refusal.as_ref().filter(|r| is_pack_refusal(r.id())) {
        stderr.push_str(&format!("\n{} ({}). {}", r.message(), r.id(), r.next()));
    }
    // Kit v0.21.0: the call's result as data, when asked (`json: true`).
    // The kit's object as it is (`mpc.result/1`: typed data is
    // `data_schema: "typed"` with its shape in `data_spec`); the CLI prints
    // it as the one stdout line and exits with its `exit`.
    let result = out.result().map(result_value);
    let (stdout, stdout_b64) = match String::from_utf8(out.stdout) {
        Ok(text) => (Value::String(text), Value::Null),
        Err(e) => (Value::Null, Value::String(b64(e.as_bytes()))),
    };
    let fence = out.fence.as_ref().map(|f| {
        json!({
            "begin": f.begin(FENCE_PREFIX, pid_label),
            "end": f.end(FENCE_PREFIX),
            "nonce": f.nonce,
        })
    });
    let mut v = json!({
        "doc": doc_json(c.target),
        "exit": out.exit,
        "stdout": stdout,
        "stderr": stderr,
        "version": out.version,
        "changed": out.changed.as_ref().map(edit_json),
        "fence": fence,
        // Heads-up notes, the call's own warnings and `--for-edit`'s
        // outcome: stderr lines.
        "notes": tool_notes(&out.notes, &out.warnings),
        "forEdit": out.for_edit.as_ref().map(|f| f.to_string()),
        "ifVersion": guarded,
        // The refusal as `explain --json` has it (an edit's "no", a pack's
        // refusal by its id), or null.
        "refusal": out.refusal.as_ref().map(super::tier0::report_value),
    });
    if !stdout_b64.is_null() {
        v["stdoutB64"] = stdout_b64;
    }
    if let Some(r) = result {
        v["result"] = r;
    }
    if let (Some(person), Some(r)) = (c.on_behalf, out.changed.as_ref()) {
        v["onBehalfOf"] = json!(person);
        if let Some(a) = s.approval(j.conn, r.version)? {
            v["approval"] = approval_json(&a);
        }
    }
    Ok(ok(v))
}

/// Who holds what refused an edit (a claim on lines or elements: its id;
/// a lease: none), for `verb_refused`'s `holder` and `claim`.
pub(super) fn holder_of(e: &SessionError) -> Option<(String, Option<String>)> {
    match e {
        SessionError::Claimed { id, by, .. } => Some((by.clone(), Some(id.to_string()))),
        SessionError::ElemsClaimed(c) => Some((c.by.clone(), Some(c.id.to_string()))),
        SessionError::Leased { holder, .. } => Some((holder.clone(), None)),
        _ => None,
    }
}

/// An agent's edit verb on a **text** doc was refused: the doc's sockets
/// get it as the keyed watch's `verb_refused` (the kit sends that frame to
/// keyed watches only, which get their own). Nothing for any other doc.
pub(super) fn text_verb_refused(c: &Call<'_>, client: u64, verb: &str, code: &str, holder: Option<(String, Option<String>)>) {
    if !matches!(c.target.tier, target::Tier::Markdown | target::Tier::Text(_)) {
        return;
    }
    let (holder, claim) = holder.map_or((None, None), |(h, cl)| (Some(h), cl));
    super::host_events::publish(super::host_events::HostEvent::VerbRefused {
        key: c.target.key(),
        at_ms: host::now_ms(),
        actor: c.caller.pid(),
        client,
        turn: c.turn.as_ref().map(|t| t.to_string()),
        verb: verb.to_string(),
        code: code.to_string(),
        holder,
        claim,
    });
}

/// How a pid reads in a fence's contributors line: `Sam (person)`,
/// `Writer (agent)`, `an outside edit`.
pub(super) fn pid_label(pid: &str) -> String {
    if pid == k2_mpc_base::session::EXTERNAL_PID {
        return "an outside edit".to_string();
    }
    if pid == k2_mpc_base::session::IMPORT_PID {
        return "the original file".to_string();
    }
    match Principal::parse(pid) {
        Some(Principal::Person(k)) => {
            let people = k2_core::notify_prefs::People::load().unwrap_or_default();
            format!("{} (person)", k2_core::person_name::effective(&k, &people).display_name)
        }
        Some(p @ Principal::Agent(_)) => {
            format!("{} (agent)", DocCaller::Agent { project_id: pid_project(&p), session: None }.participant(None).name)
        }
        None => pid.to_string(),
    }
}

fn pid_project(p: &Principal) -> String {
    match p {
        Principal::Agent(id) | Principal::Person(id) => id.clone(),
    }
}

/// Standard base64 (non-UTF-8 tool output is rare: docs are UTF-8 text).
pub(super) fn b64(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// `{state: clean|dirty|missing|declined, sinceMs?, reason?}`, or null for
/// a session without a file.
pub(super) fn disk_json(d: Option<&DiskState>) -> Value {
    match d {
        None => Value::Null,
        Some(DiskState::Clean) => json!({ "state": "clean" }),
        Some(DiskState::Dirty { since_ms }) => json!({ "state": "dirty", "sinceMs": since_ms }),
        Some(DiskState::Missing) => json!({ "state": "missing" }),
        Some(DiskState::Declined(reason)) => json!({ "state": "declined", "reason": reason }),
        Some(other) => json!({ "state": format!("{other:?}").to_ascii_lowercase() }),
    }
}

pub(super) fn approval_json(a: &Approval) -> Value {
    json!({
        "state": match a.state {
            ApprovalState::Pending => "pending",
            ApprovalState::Approved => "approved",
            ApprovalState::Declined => "declined",
        },
        "by": a.by,
        "atMs": a.at_ms,
        "author": a.author,
        "onBehalfOf": a.on_behalf_of,
    })
}

// ── shares (MI25) ─────────────────────────────────────────────────────

/// `shares` / `share` / `unshare`: people only (the owner token, a login
/// at the Admin floor, a shell tab). An agent asks with a Permission Card
/// (`docs.share`); it never shares by itself.
fn shares_route(path: &str, caller: &DocCaller, input: &Input) -> CliResponse {
    let Principal::Person(by) = caller.principal() else {
        return refusal(
            "403 Forbidden",
            "person_only",
            "only a person shares files with another workspace; ask with a permission card",
        );
    };
    let rt = match super::runtime() {
        Ok(rt) => rt,
        Err(u) => return refusal("503 Service Unavailable", "docs_unavailable", u.message()),
    };
    let Some(store) = rt.store() else {
        return refusal("503 Service Unavailable", "docs_unavailable", "live docs are restarting; run the command again");
    };
    let ws = |k: &str| -> Result<Option<String>, CliResponse> {
        match input.str(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            None => Ok(None),
            Some(t) => target::workspace_root(&t).map(|(id, _)| Some(id)).map_err(target_refusal),
        }
    };
    if path == SHARES {
        let (owner, with) = match (ws("workspace"), ws("with")) {
            (Ok(o), Ok(w)) => (o, w),
            (Err(r), _) | (_, Err(r)) => return r,
        };
        return match shares::list(&store, owner.as_deref(), with.as_deref()) {
            Ok(list) => ok(json!({ "shares": list })),
            Err(e) => refusal("500 Internal Server Error", "docs_failed", e.to_string()),
        };
    }
    let owner_tok = match input.str("workspace").filter(|s| !s.trim().is_empty()) {
        Some(t) => t,
        None => return bad("workspace is required: the workspace whose file you share"),
    };
    let with_tok = match input.str("with").filter(|s| !s.trim().is_empty()) {
        Some(t) => t,
        None => return bad("with is required: the workspace you share it with"),
    };
    let (owner, root) = match target::workspace_root(&owner_tok) {
        Ok(x) => x,
        Err(r) => return target_refusal(r),
    };
    let (sharee, _) = match target::workspace_root(&with_tok) {
        Ok(x) => x,
        Err(r) => return target_refusal(r),
    };
    if owner == sharee {
        return bad("a workspace always has its own files; name another workspace");
    }
    let raw_path = input.str("path").unwrap_or_default();
    let pid = format!("{}{by}", host::PERSON_PREFIX);
    if path == UNSHARE {
        let rel = match target::share_rel(&root, &raw_path, false) {
            Ok((rel, _)) => rel,
            Err(r) => return target_refusal(r),
        };
        return match shares::remove(&store, &owner, &sharee, &rel) {
            Ok(Some(s)) => {
                host::audit("doc-unshare", &pid, format!("{owner}:{} with={sharee}", show_rel(&s.path)));
                ok(json!({ "removed": s }))
            }
            Ok(None) => refusal("404 Not Found", "share_not_found", "no such share"),
            Err(e) => refusal("500 Internal Server Error", "docs_failed", e.to_string()),
        };
    }
    let (rel, folder) = match target::share_rel(&root, &raw_path, true) {
        Ok(x) => x,
        Err(r) => return target_refusal(r),
    };
    let flag = |k: &str| match input.body.get(k) {
        Some(Value::Bool(b)) => *b,
        _ => input.str(k).is_some_and(|v| v == "1" || v == "true"),
    };
    let s = Share {
        owner: owner.clone(),
        sharee: sharee.clone(),
        path: rel,
        folder,
        write: flag("write"),
        history: flag("history"),
        comment: flag("comment"),
        by: pid.clone(),
        at_ms: host::now_ms(),
    };
    match shares::put(&store, &s) {
        Ok(prev) => {
            host::audit(
                "doc-share",
                &pid,
                format!(
                    "{owner}:{} with={sharee} folder={} write={} history={} comment={}",
                    show_rel(&s.path),
                    s.folder,
                    s.write,
                    s.history,
                    s.comment
                ),
            );
            ok(json!({ "share": s, "replaced": prev }))
        }
        Err(e) => refusal("500 Internal Server Error", "docs_failed", e.to_string()),
    }
}

/// The share route's entry for a permission card's apply (`docs.share`):
/// the same handler, as the answering person (the card checks the Admin
/// floor first).
pub fn share_entry(by: &DocCaller, from: &str, path: &str, with_project: &str, write: bool, history: bool) -> CliResponse {
    let params = HashMap::new();
    let input = Input {
        params: &params,
        body: json!({ "workspace": from, "path": path, "with": with_project, "write": write, "history": history }),
    };
    shares_route(SHARE, by, &input)
}

/// A workspace's handle, else its name, else its id (refusal words and the
/// card's `from=`, which the workspace resolver takes back).
fn workspace_label(project_id: &str) -> String {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::Project::get(&conn, project_id)
        .ok()
        .map(|p| if p.handle.trim().is_empty() { p.name } else { p.handle })
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| project_id.to_string())
}

fn show_rel(rel: &str) -> &str {
    if rel.is_empty() {
        "."
    } else {
        rel
    }
}

// ── shapes ────────────────────────────────────────────────────────────

pub(super) fn doc_json(t: &Target) -> Value {
    json!({ "workspace": t.project_id, "path": t.rel })
}

fn edit_json(r: &EditResult) -> Value {
    json!({
        "version": r.version,
        "changed": r.changed.iter().map(|l| json!({ "first": l.first, "last": l.last })).collect::<Vec<_>>(),
        "linesAdded": r.lines_added,
        "linesRemoved": r.lines_removed,
    })
}

pub(super) fn lower<T: std::fmt::Debug>(v: &T) -> String {
    let s = format!("{v:?}");
    let mut out = String::with_capacity(s.len() + 4);
    for (i, ch) in s.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn version_json(v: &VersionInfo) -> Value {
    json!({
        "id": v.id,
        "version": v.seq,
        "atMs": v.at_ms,
        "reason": lower(&v.reason),
        "name": v.name,
        "authors": v.authors,
        "bytes": v.bytes,
    })
}

fn log_item_json(i: &LogItem) -> Value {
    match i {
        LogItem::Change { info, approval } => json!({
            "type": "change",
            "change": info.seq,
            "kind": lower(&info.kind),
            "of": info.of,
            "author": info.author,
            "via": info.via,
            "atMs": info.at_ms,
            "onBehalfOf": info.on_behalf_of,
            "approval": approval.map(|a| lower(&a)),
            "linesAdded": info.lines_added,
            "linesRemoved": info.lines_removed,
        }),
        LogItem::Version(v) => {
            let mut j = version_json(v);
            j["type"] = json!("version");
            j
        }
        other => json!({ "type": "other", "item": format!("{other:?}") }),
    }
}

/// merge3 conflicts (`write --base`): `lines` in the base, `yourLines` in
/// the writer's text and `currentLines` in the current text (kit v0.9.7.1).
fn conflicts_json(c: &[Conflict]) -> Value {
    Value::Array(
        c.iter()
            .map(|c| {
                json!({
                    "lines": [c.lines.0, c.lines.1],
                    "yourLines": [c.ours_lines.0, c.ours_lines.1],
                    "currentLines": [c.theirs_lines.0, c.theirs_lines.1],
                    "base": c.base_text,
                    "ours": c.ours,
                    "theirs": c.theirs,
                })
            })
            .collect(),
    )
}

/// A `write --base` conflict (the kit's `MPC-E111 write_conflict`, v0.9.7.1):
/// 409, the kit's exit (1), and the kit's own refusal from
/// [`WriteOutcome::refusal_at`] passed through: its message as the hint
/// (the conflicting lines in the writer's text and in the current text,
/// the current version, and the retry), its `next`, and its `details`
/// verbatim (`base`, `current`, each conflict's `your_lines` and
/// `current_lines`, which `next` names). `conflicts` keeps K2's shape, with
/// `yourLines` and `currentLines`; `notes` says who claimed or last edited
/// each region.
fn write_conflict_response(t: &Target, out: &WriteOutcome, base: u64, current: u64, who: &[String]) -> CliResponse {
    let WriteOutcome::Conflicts(conf) = out else {
        unreachable!("write_conflict_response is for a conflict");
    };
    let report = out.refusal_at(base, current).expect("a conflict is a refusal");
    let details: Value = report
        .to_value()
        .get("details")
        .map(|d| serde_json::from_str(&d.to_json()).expect("the kit's details are JSON"))
        .expect("the kit's refusal has details");
    let mut body = json!({
        "ok": false,
        "doc": doc_json(t),
        "error": {
            "code": "conflicts",
            "id": report.id(),
            "hint": report.message(),
            "next": report.next(),
            "base": base,
            "current": current,
            "details": details,
            "step": Value::Null,
            "exit": report.exit(),
        },
        "conflicts": conflicts_json(conf),
    });
    if !who.is_empty() {
        body["notes"] = json!(who.join("\n"));
    }
    CliResponse { status: "409 Conflict", content_type: "application/json", body: body.to_string() }
}

/// Undo / redo / revert conflict regions (live coordinates, a kind).
fn regions_json(c: &[ConflictRegion]) -> Value {
    Value::Array(
        c.iter()
            .map(|c| {
                json!({
                    "lines": [c.lines.0, c.lines.1],
                    "kind": lower(&c.kind),
                    "base": c.base,
                    "ours": c.ours,
                    "theirs": c.theirs,
                })
            })
            .collect(),
    )
}

fn conflicts_response(t: &Target, step: Option<usize>, conflicts: Value, code: &str, hint: &str) -> CliResponse {
    CliResponse {
        status: "409 Conflict",
        content_type: "application/json",
        body: json!({
            "ok": false,
            "doc": doc_json(t),
            "error": { "code": code, "hint": hint, "step": step, "exit": k2_mpc_base::tools::exit::NO },
            "conflicts": conflicts,
        })
        .to_string(),
    }
}

/// Undo, redo and revert outcomes. Applied (all or the clean part) is 200
/// with `exit` (1 when regions were skipped or a later step blocked);
/// nothing applied because of conflicts is 409 (exit 1).
fn undo_response(c: &Call, out: UndoOutcome) -> CliResponse {
    let t = c.target;
    let exit = out.exit();
    match out {
        UndoOutcome::Applied { steps, result, skipped, blocked, .. } => ok(json!({
            "doc": doc_json(t),
            "steps": steps,
            "result": edit_json(&result),
            "skipped": regions_json(&skipped),
            "blocked": blocked.as_deref().map(regions_json),
            "exit": exit,
        })),
        UndoOutcome::Conflicts { step, conflicts, .. } => conflicts_response(
            t,
            Some(step),
            regions_json(&conflicts),
            "conflicts",
            "it overlaps edits made since; nothing was applied (--partial applies the clean parts)",
        ),
        UndoOutcome::Blocked { conflicts, .. } => conflicts_response(
            t,
            None,
            regions_json(&conflicts),
            "blocked",
            "every part of it overlaps edits made since; nothing was applied (--drop removes the step)",
        ),
        UndoOutcome::Dropped { change, .. } => ok(json!({ "doc": doc_json(t), "dropped": change, "exit": exit })),
        UndoOutcome::Nothing => ok(json!({ "doc": doc_json(t), "steps": 0, "nothing": true, "exit": exit })),
        UndoOutcome::HistoryLost => ok(json!({
            "doc": doc_json(t),
            "steps": 0,
            "historyLost": true,
            "hint": concat!("your undo history went with the last reload; use ", cli_name!(), " doc revert <change> (", cli_name!(), " doc log)"),
            "exit": exit,
        })),
        UndoOutcome::ClearedByPurge => ok(json!({
            "doc": doc_json(t),
            "steps": 0,
            "clearedByPurge": true,
            "hint": "your undo history was cleared by a purge",
            "exit": exit,
        })),
        other => ok(json!({ "doc": doc_json(t), "outcome": format!("{other:?}"), "exit": exit })),
    }
}


fn kind_str(k: ParticipantKind) -> &'static str {
    match k {
        ParticipantKind::Person => "person",
        ParticipantKind::Agent => "agent",
        ParticipantKind::App => "app",
        ParticipantKind::External => "external",
        ParticipantKind::Restore => "restore",
        ParticipantKind::Import => "import",
    }
}

pub(super) fn roster_json(e: &RosterEntry) -> Value {
    let p = &e.participant;
    json!({
        "pid": p.pid,
        "name": p.name,
        "colour": p.colour,
        "kind": kind_str(p.kind),
        "via": p.via,
        "home": p.home,
        "role": match e.role { Role::Editor => "editor", Role::Viewer => "viewer" },
        "away": e.away,
        "cursor": e.cursor.as_ref().map(|c| json!({
            "anchor": format!("{}:{}", c.anchor.line, c.anchor.col),
            "head": format!("{}:{}", c.head.line, c.head.col),
        })),
        "view": e.view.as_ref().map(|v| json!({ "first": v.first, "last": v.last })),
        "lastEditMs": e.last_edit_ms,
        "held": matches!(e.stay, Stay::Held),
        "connections": e.connections,
        // Tier 0: what they look at ("page 3") and whether they hold the lease.
        "region": e.region,
        "holdsLease": e.holds_lease,
        // Agent presence: live claims, and the lines of their latest edit.
        "claims": e.claims.iter().map(claim_json).collect::<Vec<_>>(),
        "lastEdit": e.last_edit.as_ref().map(|l| json!([l.first, l.last])),
    })
}

// ── positions and edit ops ────────────────────────────────────────────

/// `L:C`, 1-based.
pub fn parse_line_col(s: &str) -> Result<LineCol, String> {
    let (l, c) = s.trim().split_once(':').ok_or_else(|| format!("{s:?} is not L:C"))?;
    let line: usize = l.trim().parse().map_err(|_| format!("{s:?} is not L:C"))?;
    let col: usize = c.trim().parse().map_err(|_| format!("{s:?} is not L:C"))?;
    if line == 0 || col == 0 {
        return Err(format!("{s:?}: lines and columns start at 1"));
    }
    Ok(LineCol { line, col })
}

/// `a,b` (or a single `a`), 1-based inclusive.
pub fn parse_lines(s: &str) -> Result<(usize, usize), String> {
    let (a, b) = match s.trim().split_once(',') {
        Some((a, b)) => (a, b),
        None => (s.trim(), s.trim()),
    };
    let first: usize = a.trim().parse().map_err(|_| format!("{s:?} is not a,b"))?;
    let last: usize = b.trim().parse().map_err(|_| format!("{s:?} is not a,b"))?;
    if first == 0 || last < first {
        return Err(format!("{s:?}: lines start at 1 and a <= b"));
    }
    Ok((first, last))
}

fn at(text: &str, v: &Value, what: &str) -> Result<usize, String> {
    let lc = match v {
        Value::String(s) => parse_line_col(s)?,
        Value::Object(o) => LineCol {
            line: o.get("line").and_then(Value::as_u64).ok_or(format!("{what}.line is required"))? as usize,
            col: o.get("col").and_then(Value::as_u64).ok_or(format!("{what}.col is required"))? as usize,
        },
        _ => return Err(format!("{what} must be \"L:C\" or {{line, col}}")),
    };
    position::offset(text, lc).ok_or_else(|| format!("{what} {}:{} is past the end of the doc", lc.line, lc.col))
}

/// Byte offset where line `n + 1` starts, or the end (`after: n`).
fn after_line(text: &str, n: usize) -> Result<usize, String> {
    if n == 0 {
        return Ok(0);
    }
    let lines = position::line_count(text);
    if n > lines {
        return Err(format!("after {n}: the doc has {lines} lines"));
    }
    Ok(position::line_start(text, n + 1).unwrap_or(text.len()))
}

fn with_newline(t: &str) -> String {
    if t.is_empty() || t.ends_with('\n') {
        t.to_string()
    } else {
        format!("{t}\n")
    }
}

/// One op as a hunk on `text`:
/// - `{at: "L:C", text}`: insert;
/// - `{from: "L:C", to: "L:C", text}`: replace a range (empty text deletes);
/// - `{lines: "a,b", text}`: replace whole lines a..=b (empty text deletes them);
/// - `{after: n, text}`: insert lines after line n (0 = top).
fn hunk_for(text: &str, op: &Value) -> Result<Hunk, String> {
    let o = op.as_object().ok_or("each edit must be an object")?;
    let insert = match o.get("text") {
        Some(Value::String(s)) => s.clone(),
        None => String::new(),
        Some(_) => return Err("text must be a string".into()),
    };
    if let Some(v) = o.get("lines") {
        let s = v.as_str().ok_or("lines must be \"a,b\"")?;
        let (first, last) = parse_lines(s)?;
        let lines = position::line_count(text);
        if last > lines {
            return Err(format!("lines {first},{last}: the doc has {lines} lines"));
        }
        let start = position::line_start(text, first).ok_or("line out of range")?;
        let end = position::line_start(text, last + 1).unwrap_or(text.len());
        let insert = if end == text.len() && !text.ends_with('\n') { insert } else { with_newline(&insert) };
        return Ok(Hunk { start, end, insert });
    }
    if let Some(v) = o.get("after") {
        let n = v.as_u64().ok_or("after must be a line number")? as usize;
        let pos = after_line(text, n)?;
        let insert = if pos == text.len() && !text.is_empty() && !text.ends_with('\n') {
            format!("\n{}", insert.trim_end_matches('\n'))
        } else {
            with_newline(&insert)
        };
        return Ok(Hunk { start: pos, end: pos, insert });
    }
    if let Some(v) = o.get("at") {
        let pos = at(text, v, "at")?;
        return Ok(Hunk { start: pos, end: pos, insert });
    }
    if let (Some(f), Some(t)) = (o.get("from"), o.get("to")) {
        let start = at(text, f, "from")?;
        let end = at(text, t, "to")?;
        if end < start {
            return Err("to is before from".into());
        }
        return Ok(Hunk { start, end, insert });
    }
    Err("each edit needs one of: at, from+to, lines, after".into())
}

/// All ops as hunks, sorted; overlapping ops are refused.
pub fn hunks_for(text: &str, ops: &[Value]) -> Result<Vec<Hunk>, String> {
    let mut hunks = ops.iter().map(|op| hunk_for(text, op)).collect::<Result<Vec<_>, _>>()?;
    hunks.sort_by_key(|h| (h.start, h.end));
    for w in hunks.windows(2) {
        if w[1].start < w[0].end || (w[1].start == w[0].start && w[0].start == w[0].end && w[1].start == w[1].end) {
            return Err("edits overlap; send them as one edit".into());
        }
    }
    Ok(hunks)
}

/// `text` with sorted, non-overlapping `hunks` applied.
pub fn splice(text: &str, hunks: &[Hunk]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for h in hunks {
        out.push_str(&text[at..h.start]);
        out.push_str(&h.insert);
        at = h.end;
    }
    out.push_str(&text[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(text: &str, ops: Value) -> Result<String, String> {
        let ops = ops.as_array().expect("array").clone();
        hunks_for(text, &ops).map(|h| splice(text, &h))
    }

    #[test]
    fn line_ops_replace_insert_and_delete_whole_lines() {
        let t = "a\nb\nc\n";
        assert_eq!(apply(t, json!([{ "lines": "2,2", "text": "B" }])).expect("replace"), "a\nB\nc\n");
        assert_eq!(apply(t, json!([{ "lines": "1,2", "text": "" }])).expect("delete"), "c\n");
        assert_eq!(apply(t, json!([{ "after": 0, "text": "top" }])).expect("top"), "top\na\nb\nc\n");
        assert_eq!(apply(t, json!([{ "after": 3, "text": "end" }])).expect("end"), "a\nb\nc\nend\n");
        assert_eq!(apply("a\nb", json!([{ "after": 2, "text": "c" }])).expect("no final newline"), "a\nb\nc");
        assert_eq!(apply("a\nb", json!([{ "lines": "2,2", "text": "B" }])).expect("last line"), "a\nB");
    }

    #[test]
    fn positional_ops_use_line_col() {
        let t = "héllo\nworld\n";
        assert_eq!(apply(t, json!([{ "at": "1:3", "text": "X" }])).expect("insert"), "héXllo\nworld\n");
        assert_eq!(apply(t, json!([{ "from": "2:1", "to": "2:6", "text": "there" }])).expect("replace"), "héllo\nthere\n");
        assert_eq!(apply(t, json!([{ "at": { "line": 2, "col": 6 }, "text": "!" }])).expect("eol"), "héllo\nworld!\n");
    }

    #[test]
    fn bad_ops_are_refused_and_change_nothing() {
        let t = "a\nb\n";
        for ops in [
            json!([{ "at": "9:1", "text": "x" }]),
            json!([{ "lines": "2,5", "text": "x" }]),
            json!([{ "lines": "0,1", "text": "x" }]),
            json!([{ "from": "2:1", "to": "1:1", "text": "x" }]),
            json!([{ "text": "x" }]),
            json!([{ "lines": "1,2", "text": "x" }, { "at": "2:1", "text": "y" }]),
            json!([{ "at": "1:1", "text": "x" }, { "at": "1:1", "text": "y" }]),
            json!(["nope"]),
        ] {
            assert!(apply(t, ops.clone()).is_err(), "{ops}");
        }
    }

    #[test]
    fn several_ops_apply_together() {
        let t = "a\nb\nc\n";
        let got = apply(t, json!([{ "lines": "3,3", "text": "C" }, { "at": "1:1", "text": "> " }])).expect("two");
        assert_eq!(got, "> a\nb\nC\n");
    }

    #[test]
    fn line_and_col_parsers_are_strict() {
        assert_eq!(parse_line_col("2:3"), Ok(LineCol { line: 2, col: 3 }));
        assert!(parse_line_col("0:1").is_err());
        assert!(parse_line_col("2").is_err());
        assert_eq!(parse_lines("4"), Ok((4, 4)));
        assert_eq!(parse_lines("2,5"), Ok((2, 5)));
        assert!(parse_lines("5,2").is_err());
    }

    #[test]
    fn every_mutating_route_is_post_only_and_reads_are_get() {
        let caller = super::super::caller::owner();
        let params = HashMap::new();
        for r in ROUTES {
            let wrong = if is_post_route(r) { "GET" } else { "POST" };
            let resp = handle(wrong, r, &params, b"", &caller);
            assert!(resp.status.starts_with("405"), "{wrong} {r} answered {}", resp.status);
        }
        assert!(handle("GET", "/cli/docs/nope", &params, b"", &caller).status.starts_with("404"));
    }

    /// Undo after the kit's D1 (v0.9.7, undo spec v1.10): K2 Cores'
    /// post-fix sentence, the one hosts pin verbatim, is in `k2 doc --help`
    /// and `k2 study docs` word for word (line breaks aside); the interim
    /// wording and the old promise are in neither; and the sentence is the
    /// kit's own, from its v0.9.7 CHANGELOG.
    #[test]
    fn the_undo_promise_after_d1_is_in_the_help_and_the_study_page_verbatim() {
        const PROMISE: &str = "Undo only reverses your own changes and never alters a word someone else wrote: if someone has since changed one of your words, that word is theirs, and your undo leaves it as it is and tells you.";
        const INTERIM: &str = "One known exception, being fixed";
        const OLD_PROMISE: &str = "Your undo never removes text someone else wrote";
        let cli = include_str!("../../../../cli/k2");
        let page = |start: &str| {
            let s = cli.find(start).unwrap_or_else(|| panic!("{start} in cli/k2"));
            let body = &cli[s..s + cli[s..].find("\nEOF\n").expect("heredoc end")];
            body.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        for start in ["\n_doc_usage() {", "\n_study_page_docs() {"] {
            let p = page(start);
            assert!(p.contains(PROMISE), "the post-fix undo sentence isn't verbatim in {start}");
            assert!(!p.contains(INTERIM), "the interim undo wording is still in {start}");
            assert!(!p.contains(OLD_PROMISE), "the old undo promise is still in {start}");
        }
        let changelog = include_str!("../../../../vendor/k2-mpc-base/CHANGELOG.md");
        let from = changelog.find("\n## v0.9.7 (").expect("v0.9.7 in the kit's CHANGELOG");
        let to = changelog[from + 1..].find("\n## v").expect("the section after v0.9.7") + from + 1;
        let section = &changelog[from..to];
        let at = section.find("The\nsentence hosts pin verbatim").expect("the pinned sentence in v0.9.7's D1 notes");
        let quoted: Vec<&str> = section[at..]
            .lines()
            .skip_while(|l| !l.starts_with("> "))
            .take_while(|l| l.starts_with("> ") || *l == ">")
            .map(|l| l.trim_start_matches('>').trim())
            .collect();
        assert_eq!(quoted.join(" ").split_whitespace().collect::<Vec<_>>().join(" "), PROMISE, "not the kit's v0.9.7 sentence");
    }

    /// Provenance is kit-stamped only (spec U23, `sec.client_provenance_refused`):
    /// a caller naming it, on any route, in the body (at any depth) or the
    /// query, is refused before the docs runtime, a target or the kit is
    /// touched (this test has no runtime: reaching it would answer 503).
    #[test]
    fn a_provenance_field_is_refused_on_every_route_and_never_reaches_the_kit() {
        let agent = DocCaller::Agent { project_id: "p1".into(), session: None };
        let owner = super::super::caller::owner();
        for r in ROUTES {
            let m = if is_post_route(r) { "POST" } else { "GET" };
            for caller in [&agent, &owner] {
                for body in [
                    r#"{"path":"a.md","restores":"agent:x"}"#,
                    r#"{"path":"a.md","edits":[{"lines":"1,1","text":"x","provenance":{"root":"1:2"}}]}"#,
                    r#"{"path":"a.md","argv":["undo"],"restoredBy":"person:owner"}"#,
                ] {
                    let resp = handle(m, r, &HashMap::new(), if m == "POST" { body.as_bytes() } else { b"" }, caller);
                    if m == "GET" {
                        continue;
                    }
                    assert!(resp.status.starts_with("400"), "{m} {r} {body}: {} {}", resp.status, resp.body);
                    assert!(resp.body.contains("provenance_is_kit_only"), "{m} {r}: {}", resp.body);
                }
                let mut q = HashMap::new();
                q.insert("restored_in".to_string(), "7".to_string());
                let resp = handle(m, r, &q, b"", caller);
                assert!(resp.body.contains("provenance_is_kit_only"), "{m} {r} (query): {}", resp.body);
            }
        }
        assert_eq!(provenance_field(&HashMap::new(), &json!({"path": "a.md", "text": "restores"})), None, "a value is not a field");
    }

    #[test]
    fn an_agent_never_shares_and_a_person_never_acts_on_behalf() {
        let agent = DocCaller::Agent { project_id: "p1".into(), session: None };
        let params = HashMap::new();
        for (m, r) in [("GET", SHARES), ("POST", SHARE), ("POST", UNSHARE)] {
            let resp = handle(m, r, &params, br#"{"workspace":"x","path":"a.md","with":"y"}"#, &agent);
            assert!(resp.status.starts_with("403"), "{m} {r}: {}", resp.status);
            assert!(resp.body.contains("person_only"), "{}", resp.body);
        }
        let person = super::super::caller::owner();
        let resp = handle("GET", READ, &params, br#"{"path":"a.md","onBehalfOf":"owner"}"#, &person);
        assert!(resp.status.starts_with("400"), "{}", resp.status);
    }

    fn error_of(r: &CliResponse) -> serde_json::Map<String, Value> {
        let v: Value = serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", r.body));
        assert_eq!(v["ok"], json!(false), "{}", r.body);
        v["error"].as_object().unwrap_or_else(|| panic!("no error object: {}", r.body)).clone()
    }

    /// Kit v0.9.7.1: a `write --base` conflict (MPC-E111) reaches the agent
    /// with what the kit now says: the conflicting lines in the agent's text
    /// and in the current text, the current version and the retry (the
    /// kit's message, verbatim, as the hint the CLI prints), the kit's
    /// `next` and `details`, exit 1; `conflicts` carries both line ranges.
    #[test]
    fn a_write_conflict_names_the_lines_the_current_version_and_the_retry() {
        let t = Target {
            project_id: "p1".into(),
            root: "/w".into(),
            rel: "notes/plan.md".into(),
            abs: "/w/notes/plan.md".into(),
            tier: target::Tier::Markdown,
        };
        // Base "a\nb\nc\n": the agent rewrote line 2; meanwhile someone
        // added a line on top and rewrote the same line (now line 3).
        let conflict = Conflict {
            base: 2..4,
            lines: (2, 2),
            base_text: "b\n".into(),
            ours: "B1\n".into(),
            theirs: "B2\n".into(),
            ours_lines: (2, 2),
            theirs_lines: (3, 3),
        };
        let out = WriteOutcome::Conflicts(vec![conflict]);
        let who = vec!["conflict 1: line 3 was edited by Sam, 4 s ago".to_string()];
        let r = write_conflict_response(&t, &out, 4, 9, &who);
        assert_eq!(r.status, "409 Conflict");
        let e = error_of(&r);
        assert_eq!(e["code"], json!("conflicts"));
        assert_eq!(e["id"], json!("MPC-E111"));
        assert_eq!(e["exit"], json!(1));
        assert_eq!(
            e["hint"],
            json!(
                "your write touches lines someone else changed since version 4: 1 region(s), your line 2 \
                 (now line 3 of version 9); nothing applied. To retry: read the current text again (cat; it \
                 is version 9), redo your change on it, then write --base 9"
            )
        );
        let next = e["next"].as_str().expect("next is a string");
        assert!(next.starts_with("Someone else changed the same lines after the version you read"), "{next}");
        assert!(next.contains("write --base <that version>"), "{next}");
        assert_eq!(e["base"], json!(4));
        assert_eq!(e["current"], json!(9));
        assert_eq!(
            e["details"],
            json!({
                "base": 4,
                "current": 9,
                "conflicts": [{
                    "lines": [2, 2],
                    "your_lines": [2, 2],
                    "current_lines": [3, 3],
                    "base": "b\n",
                    "ours": "B1\n",
                    "theirs": "B2\n",
                }],
            })
        );
        let v: Value = serde_json::from_str(&r.body).expect("JSON");
        assert_eq!(
            v["conflicts"],
            json!([{
                "lines": [2, 2],
                "yourLines": [2, 2],
                "currentLines": [3, 3],
                "base": "b\n",
                "ours": "B1\n",
                "theirs": "B2\n",
            }])
        );
        assert_eq!(v["notes"], json!(who[0]));
        assert_eq!(v["doc"], json!({ "workspace": "p1", "path": "notes/plan.md" }));
    }

    /// A table this kit doesn't know (since v0.9.7 the kit owns `authored`,
    /// so the stand-in for a newer kit's table is another name, as in the
    /// kit's own test), and the kit's guidance for it, word for word.
    const NEWER_TABLE: &str = "later_kit";
    const STORE_NEWER_LATER: &str = "This store holds data from a newer kit (table \"later_kit\"). Upgrade K2 to a \
         version with a newer kit to purge or rewrite it; reading and editing still work.";

    /// Kit v0.9.5: the two new `DocError`s are plain refusals with their
    /// own codes and exit 3 (never a 500, never `bad_request`); any other
    /// engine error still answers `bad_request`; `store_newer` passes the
    /// kit's message on verbatim with exit 6, from either store.
    #[test]
    fn the_kits_v0_9_5_refusals_have_their_own_codes_and_exits() {
        let unaccepted = session_error(&SessionError::Doc(DocError::Unaccepted));
        assert_eq!(unaccepted.status, "422 Unprocessable Entity");
        let e = error_of(&unaccepted);
        assert_eq!(e["code"], json!("update_unaccepted"));
        assert_eq!(e["exit"], json!(3));
        assert_eq!(e["hint"], json!(format!("that update holds content {} doesn't accept: nothing was applied", k2_core::brand::PRODUCT_NAME)));

        let quarantined = session_error(&SessionError::Doc(DocError::Quarantined));
        assert_eq!(quarantined.status, "423 Locked");
        let e = error_of(&quarantined);
        assert_eq!(e["code"], json!("doc_quarantined"));
        assert_eq!(e["exit"], json!(3));
        assert_eq!(e["hint"], json!(QUARANTINED_HINT));

        let other = session_error(&SessionError::Doc(DocError::Pending));
        assert_eq!(other.status, "400 Bad Request");
        let e = error_of(&other);
        assert_eq!(e["code"], json!("bad_request"));
        assert_eq!(e["exit"], json!(2));

        let newer = StoreError::NewerData { table: NEWER_TABLE.into() };
        for err in [SessionError::Store(newer.clone()), SessionError::Blob(BlobError::Store(newer.clone()))] {
            let r = session_error(&err);
            assert_eq!(r.status, "409 Conflict", "{err:?}");
            let e = error_of(&r);
            assert_eq!(e["code"], json!("store_newer"), "{err:?}");
            assert_eq!(e["id"], json!("MPC-E502"), "{err:?}");
            assert_eq!(e["table"], json!(NEWER_TABLE), "{err:?}");
            assert_eq!(e["hint"], json!(STORE_NEWER_LATER), "{err:?}");
            assert_eq!(e["exit"], json!(6), "{err:?}");
        }
        // Another table a newer kit adds names no version.
        let e = error_of(&session_error(&SessionError::Store(StoreError::NewerData { table: "later".into() })));
        assert_eq!(
            e["hint"],
            json!("This store holds data from a newer kit (table \"later\"). Upgrade K2 to a version with a newer kit to purge or rewrite it; reading and editing still work.")
        );
    }

    /// Kit v0.23.0, grouped saves: `MPC-E526` while the store rolls back is
    /// the kit's id and exit 1 (retry), with K2's words, never a 500.
    #[test]
    fn a_store_recovering_refusal_is_the_kits_retry() {
        for err in [SessionError::Store(StoreError::Recovering), SessionError::Blob(BlobError::Store(StoreError::Recovering))] {
            let r = session_error(&err);
            assert_ne!(r.status, "500 Internal Server Error", "{err:?}");
            let e = error_of(&r);
            assert_eq!(e["id"], json!("MPC-E526"), "{err:?}: {e:?}");
            assert_eq!(e["code"], json!("store_recovering"), "{err:?}");
            assert_eq!(e["exit"], json!(1), "{err:?}");
            assert_eq!(e["hint"], json!(STORE_RECOVERING_HINT), "{err:?}");
        }
    }

    /// Kit v0.10.2: an address refusal keeps exit 2, and says its id and the
    /// matches to choose from.
    #[test]
    fn an_address_refusal_names_its_id_and_candidates() {
        use k2_mpc_base::addr::{ambiguous, Candidate};
        use k2_mpc_base::tools::ToolError;
        let t = Target {
            project_id: "p1".into(),
            root: "/w".into(),
            rel: "notes/plan.csv".into(),
            abs: "/w/notes/plan.csv".into(),
            tier: target::Tier::Markdown,
        };
        let report = ambiguous(
            "two columns are called city",
            "column",
            "city",
            &[Candidate::new("@k:c2").at("#2"), Candidate::new("@k:c5")],
        );
        let v = tool_refused(&t, "cell", &ToolError::address(report));
        assert_eq!(v["exit"], json!(2));
        assert_eq!(v["stdout"], json!(""));
        assert_eq!(
            v["stderr"],
            json!(format!("{} doc cell: two columns are called city (MPC-E170)\n  @k:c2 (#2)\n  @k:c5", k2_core::brand::CLI_NAME))
        );
        assert_eq!(v["error"]["id"], json!("MPC-E170"));
        assert_eq!(v["error"]["exit"], json!(2));

        // Any other tool refusal reads as before.
        let v = tool_refused(&t, "cell", &ToolError::usage("no such flag"));
        assert_eq!(v["exit"], json!(2));
        assert!(v["stderr"].as_str().expect("stderr").starts_with(&format!("{} doc cell: ", k2_core::brand::CLI_NAME)), "{v}");
        assert_eq!(v.get("error"), None);
    }

    /// Kit v0.10.2: an agent's edit by position with no version applies, and
    /// its note reaches stderr through `notes`. With a version (K2 adds the
    /// one the agent last read, `claims::guard_argv`) there is no note.
    #[test]
    fn a_positional_edit_with_no_version_carries_the_kits_note() {
        use k2_mpc_base::session::{AuditEvent, Config, Host, Participant, Rights, SessionManager};
        use k2_mpc_base::tools::{positional_note, ToolOptions};

        struct OwnerHost;
        impl Host for OwnerHost {
            fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
                Rights::full().with_owner(true)
            }
            fn now_ms(&self) -> u64 {
                1_000
            }
            fn on_event(&self, _: &AuditEvent) {}
        }
        let dir = std::env::temp_dir().join(format!("k2-positional-note-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let store = Arc::new(DocStore::open(dir.join("docs.redb")).expect("open a temp docs store"));
        let mgr = SessionManager::new(store, Arc::new(OwnerHost), Config::default());
        let key = DocKey { space: "ws".into(), path: "notes.md".into() };
        let s = mgr.open(Arc::new(k2_mpc_markdown::PACK), &key, Some(b"one\ntwo\n")).expect("import");
        let agent = Participant::new("agent:p1", "Agent", "#123456", ParticipantKind::Agent, "cli");
        let conn = s.join(agent, Stay::Held).expect("join").conn;
        let argv = |a: &[&str]| a.iter().map(|w| w.to_string()).collect::<Vec<_>>();

        let opts = ToolOptions::new();
        let out = s.run_tool_with(conn, ROOT, &argv(&["insert", "--line", "2"]), b"x\n", &opts).expect("applies");
        assert_eq!(out.exit, 0);
        assert!(out.changed.is_some(), "it applied");
        let note = positional_note("--line 2");
        assert_eq!(tool_notes(&out.notes, &out.warnings), json!(note));

        let at = out.version.to_string();
        let out = s
            .run_tool_with(conn, ROOT, &argv(&["insert", "--if-version", &at, "--line", "2"]), b"y\n", &opts)
            .expect("applies");
        assert!(out.changed.is_some(), "it applied");
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        assert_eq!(tool_notes(&out.notes, &out.warnings), notes_text(&out.notes));
        drop(s);
        mgr.release().expect("release");
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    /// Kit v0.21.0: `json: true` (the CLI's `--json`) asks for the call's
    /// result as data. The reply's `result` is the kit's `mpc.result/1`
    /// object unchanged and stdout is that object's one line; a verb's text
    /// is `data_schema: "text"` with no `data_spec`; a refusal is the
    /// object's `error` with its exit (a pack's own id, MARKDOWN-E001, for a
    /// heading address that names no heading). Text stays the default.
    #[test]
    fn a_tool_calls_result_is_the_kits_object_as_data() {
        use k2_mpc_base::session::{AuditEvent, Config, Host, Participant, Rights, SessionManager};
        use k2_mpc_base::tools::ToolOptions;

        struct OwnerHost;
        impl Host for OwnerHost {
            fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
                Rights::full().with_owner(true)
            }
            fn now_ms(&self) -> u64 {
                1_000
            }
            fn on_event(&self, _: &AuditEvent) {}
        }
        let dir = std::env::temp_dir().join(format!("k2-tool-result-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let store = Arc::new(DocStore::open(dir.join("docs.redb")).expect("open a temp docs store"));
        let mgr = SessionManager::new(store, Arc::new(OwnerHost), Config::default());
        let key = DocKey { space: "ws".into(), path: "notes.md".into() };
        let s = mgr.open(Arc::new(k2_mpc_markdown::PACK), &key, Some(b"# Goals\n\none\n")).expect("import");
        let agent = Participant::new("agent:p1", "Agent", "#123456", ParticipantKind::Agent, "cli");
        let conn = s.join(agent, Stay::Held).expect("join").conn;
        let argv = |a: &[&str]| a.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        let as_data = ToolOptions::new().result_json(true);

        let out = s.run_tool_with(conn, ROOT, &argv(&["cat"]), b"", &as_data).expect("a read");
        let r = result_value(out.result().expect("the result, asked for"));
        assert_eq!(r["schema"], json!("mpc.result/1"), "{r}");
        assert_eq!((&r["verb"], &r["kind"], &r["exit"]), (&json!("cat"), &json!("read"), &json!(0)), "{r}");
        assert_eq!((&r["data_schema"], &r["data_spec"]), (&json!("text"), &Value::Null), "{r}");
        let line: Value = serde_json::from_slice(&out.stdout).expect("stdout is the result's JSON");
        assert_eq!(line, r, "stdout is the result, one line");
        assert!(out.stdout.ends_with(b"}\n") && out.stdout.iter().filter(|b| **b == b'\n').count() == 1, "one line");

        let out = s
            .run_tool_with(conn, ROOT, &argv(&["replace-section", "--heading", "@h:nope"]), b"# Nope\n\nx\n", &as_data)
            .expect("with the result asked for, a refusal is one object too");
        let r = result_value(out.result().expect("the result"));
        assert_eq!((out.exit, &r["exit"]), (2, &json!(2)), "{r}");
        assert_eq!(r["error"]["id"], json!("MARKDOWN-E001"), "{r}");
        assert_eq!(r["changed"], Value::Null, "nothing applied: {r}");
        assert!(is_pack_refusal("MARKDOWN-E001") && is_pack_refusal("MPC-E823"), "a pack's ids");
        assert!(!is_pack_refusal("MPC-E125") && !is_pack_refusal("MPC-E180"), "the kit's own");

        let out = s.run_tool_with(conn, ROOT, &argv(&["cat"]), b"", &ToolOptions::new()).expect("text");
        assert!(out.result().is_none(), "text stays the default");
        assert_eq!(out.stdout, b"# Goals\n\none\n");
        drop(s);
        mgr.release().expect("release");
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    /// Kit v0.10.2's new refusals have their own codes, the kit's ids and the
    /// kit's exits: never the 500 `docs_failed` of the catch-all.
    #[test]
    fn the_kits_v0_10_2_refusals_have_their_own_codes_and_exits() {
        let mismatch = SessionError::EngineMismatch {
            stored: "other-1.0".into(),
            stored_format: 1,
            engine: "yrs-0.28".into(),
            engine_format: 2,
        };
        let foreign = StoreError::ForeignEngine { stored: "other-1.0".into(), stored_format: 1 };
        let cases: Vec<(SessionError, &str, &str, u8)> = vec![
            (SessionError::BaseExpired { base: 7 }, "base_expired", "MPC-E112", 8),
            (mismatch, "engine_mismatch", "MPC-E520", 6),
            (SessionError::Store(foreign.clone()), "engine_mismatch", "MPC-E520", 6),
            (SessionError::Blob(BlobError::Store(foreign)), "engine_mismatch", "MPC-E520", 6),
            (SessionError::Store(StoreError::RewriteNewer { found: 7 }), "store_newer", "MPC-E502", 6),
            (SessionError::Blob(BlobError::Store(StoreError::RewriteNewer { found: 7 })), "store_newer", "MPC-E502", 6),
        ];
        for (err, code, id, exit) in cases {
            let r = session_error(&err);
            assert_eq!(r.status, "409 Conflict", "{err:?}");
            let e = error_of(&r);
            assert_eq!(e["code"], json!(code), "{err:?}");
            assert_eq!(e["id"], json!(id), "{err:?}");
            assert_eq!(e["exit"], json!(exit), "{err:?}");
            assert!(e["hint"].as_str().expect("a hint").len() > 20, "{err:?}: {e:?}");
        }
    }

    /// Kit v0.24.0 (MPC-E527): a store write holding the other engine's log
    /// entry or engine stamp is named beside the other store refusals (K2's
    /// code, the kit's id, exit 6), never the catch-all's 500 `store_error`,
    /// in the session's form and the any-file store's.
    #[test]
    fn the_kits_v0_24_0_entry_engine_refusal_has_its_own_code_and_exit() {
        let entry = StoreError::EntryEngineRefused { doc: 3, entry: "Yrs", stored: "other-1.0".into(), stored_format: 1 };
        let stamp = StoreError::EngineStampRefused { doc: 3, entry: "Yrs", asked: "other-1.0".into(), asked_format: 1 };
        let r = SessionError::Store(entry.clone()).report();
        assert_eq!((r.id(), r.entry().name, r.exit()), ("MPC-E527", "entry_engine_refused", 6), "the kit's registry");
        for err in [
            SessionError::Store(entry.clone()),
            SessionError::Blob(BlobError::Store(entry)),
            SessionError::Store(stamp.clone()),
            SessionError::Blob(BlobError::Store(stamp)),
        ] {
            let r = session_error(&err);
            assert_eq!(r.status, "409 Conflict", "{err:?}");
            let e = error_of(&r);
            assert_eq!(e["code"], json!("entry_engine_refused"), "{err:?}");
            assert_eq!(e["id"], json!("MPC-E527"), "{err:?}");
            assert_eq!(e["exit"], json!(6), "{err:?}");
            let hint = e["hint"].as_str().expect("a hint");
            assert!(hint.contains("nothing was written, and the doc and the file are as they were"), "{err:?}: {hint}");
        }
    }

    /// Kit v0.20.0 (MPC-E169): a doc the native engine wrote is refused on
    /// its own, never as the catch-all's 500 or a `store_error`: K2's code
    /// beside the kit's id, exit 6, and the kit's line naming only the
    /// native engine and the format (the stamp stays in the error's field),
    /// then that nothing else is touched. The session's own variant and the
    /// store's form answer the same.
    #[test]
    fn a_native_doc_is_refused_on_its_own_with_the_kits_e169() {
        let native = SessionError::NativeEngineMissing { stored: "native-stamp-1".into(), stored_format: 1 };
        let store = StoreError::NativeEngineMissing { stored: "native-stamp-1".into(), stored_format: 1 };
        let r = native.report();
        assert_eq!((r.id(), r.entry().name, r.exit()), ("MPC-E169", "native_engine_missing", 6), "the kit's registry");
        for err in [native, SessionError::Store(store.clone()), SessionError::Blob(BlobError::Store(store))] {
            let r = session_error(&err);
            assert_eq!(r.status, "409 Conflict", "{err:?}");
            let e = error_of(&r);
            assert_eq!(e["code"], json!("native_engine_missing"), "{err:?}");
            assert_eq!(e["id"], json!("MPC-E169"), "{err:?}");
            assert_eq!(e["exit"], json!(6), "{err:?}");
            let hint = e["hint"].as_str().expect("a hint");
            assert!(
                hint.starts_with(
                    "this doc is on the native engine (format 1), which this build doesn't have. Only this doc is refused"
                ),
                "{err:?}: {hint}"
            );
            assert!(hint.contains("every other doc works as usual"), "{hint}");
            assert!(!hint.contains("native-stamp-1"), "the stamp stays out of the text: {hint}");
        }
    }

    /// Kit v0.21.0 (MPC-E180 to MPC-E182): a refused `note_opened` answers
    /// with the kit's id, name and exit, never the catch-all's words: K2's
    /// line says nothing was noted and what to do next. E181's next step is
    /// the file as it is now, never the same version again.
    #[test]
    fn the_opened_version_refusals_have_the_kits_ids_and_k2s_words() {
        let cases: Vec<(SessionError, &str, &str, u8, &str, &str)> = vec![
            (
                SessionError::OpenedUnknown { version: 41 },
                "opened_version_unknown",
                "MPC-E180",
                4,
                "404 Not Found",
                "this doc has no version 41, so nothing was noted",
            ),
            (
                SessionError::OpenedGone { version: 7 },
                "opened_version_gone",
                "MPC-E181",
                8,
                "409 Conflict",
                "version 7 of this doc is gone (purged or not kept), so nothing was noted. Don't ask for that version again",
            ),
            (SessionError::OpenedNoFile, "opened_no_file", "MPC-E182", 2, "400 Bad Request", "this doc has no file on disk"),
        ];
        for (err, code, id, exit, status, starts) in cases {
            let r = err.report();
            assert_eq!((r.id(), r.entry().name, r.exit()), (id, code, exit), "the kit's registry");
            let resp = session_error(&err);
            assert_eq!(resp.status, status, "{err:?}");
            let e = error_of(&resp);
            assert_eq!(e["code"], json!(code), "{err:?}");
            assert_eq!(e["id"], json!(id), "{err:?}");
            assert_eq!(e["exit"], json!(exit), "{err:?}");
            let hint = e["hint"].as_str().expect("a hint");
            assert!(hint.starts_with(starts), "{err:?}: {hint}");
            assert!(hint.contains("nothing was noted"), "{hint}");
        }
    }

    /// Kit v0.9.5, end to end through the kit: a docs store holding a newer
    /// kit's table (one this kit doesn't know, written with redb as that kit
    /// would) still opens, reads and edits; a purge is refused before
    /// anything changes, and K2 answers `store_newer` with the kit's
    /// guidance verbatim, exit 6.
    #[test]
    fn a_purge_on_a_newer_kits_store_answers_store_newer_verbatim() {
        use k2_mpc_base::session::{AuditEvent, Config, Host, Participant, PurgeRequest, PurgeScope, Rights, SessionManager};

        struct OwnerHost;
        impl Host for OwnerHost {
            fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
                Rights::full().with_owner(true)
            }
            fn now_ms(&self) -> u64 {
                1_000
            }
            fn on_event(&self, _: &AuditEvent) {}
        }
        let owner = || Participant::new("person:owner", "Owner", "#123456", ParticipantKind::Person, "cli");
        let dir = std::env::temp_dir().join(format!("k2-store-newer-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("docs.redb");
        let key = DocKey { space: "ws".into(), path: "notes.md".into() };
        {
            let store = Arc::new(DocStore::open(&path).expect("open a temp docs store"));
            let mgr = SessionManager::new(store, Arc::new(OwnerHost), Config::default());
            let s = mgr.open(Arc::new(k2_mpc_markdown::PACK), &key, Some(b"# notes\n\nkeep this line\n")).expect("import");
            drop(s);
            mgr.release().expect("release");
        }
        {
            let db = redb::Database::open(&path).expect("the store, through redb");
            let w = db.begin_write().expect("write txn");
            {
                let mut t = w.open_table(redb::TableDefinition::<u64, &[u8]>::new(NEWER_TABLE)).expect("a newer kit's table");
                t.insert(1, b"a newer kit's row".as_slice()).expect("row");
            }
            w.commit().expect("commit");
        }
        let store = Arc::new(DocStore::open(&path).expect("a newer kit's store still opens"));
        let mgr = SessionManager::new(store, Arc::new(OwnerHost), Config::default());
        let s = mgr.open(Arc::new(k2_mpc_markdown::PACK), &key, None).expect("and loads");
        let conn = s.join(owner(), Stay::Held).expect("join").conn;
        s.replace_text(conn, k2_mpc_markdown::ROOT, "# notes\n\nkeep this line\nand one more\n").expect("editing still works");
        // The store file's bytes; on Windows, where the open store holds a
        // byte-range lock no other handle may read through, its size and time.
        let fingerprint = || -> Vec<u8> {
            #[cfg(not(windows))]
            {
                std::fs::read(&path).expect("read the store file")
            }
            #[cfg(windows)]
            {
                let m = std::fs::metadata(&path).expect("the store file's metadata");
                format!("{} {:?}", m.len(), m.modified().expect("mtime")).into_bytes()
            }
        };
        let before = fingerprint();
        let err = s.purge(conn, PurgeRequest::new(PurgeScope::History)).expect_err("a purge is refused");
        assert_eq!(err, SessionError::Store(StoreError::NewerData { table: NEWER_TABLE.into() }));
        assert_eq!(fingerprint(), before, "nothing changed");
        let r = session_error(&err);
        assert_eq!(r.status, "409 Conflict");
        let e = error_of(&r);
        assert_eq!(e["code"], json!("store_newer"));
        assert_eq!(e["hint"], json!(STORE_NEWER_LATER));
        assert_eq!(e["exit"], json!(6));
        drop(s);
        mgr.release().expect("release");
        drop(mgr);
        std::fs::remove_dir_all(&dir).expect("remove the temp store");
    }

    /// K-PAR-5: every verb of the kit's registry for the Markdown pack is a
    /// `k2 doc` verb. The CLI either names it in `cmd_doc` or forwards it to
    /// the daemon's tools (kit tools and the pack's own verbs), and its help
    /// shows it. A new kit or pack verb fails here until the CLI has it.
    #[test]
    fn every_registry_verb_is_a_k2_doc_verb() {
        let cli = include_str!("../../../../cli/k2");
        let start = cli.find("\ncmd_doc() {").expect("cmd_doc in cli/k2");
        let end = cli[start..].find("# END_CLI_DOC").expect("END_CLI_DOC") + start;
        let body = &cli[start..end];
        let mut labels: Vec<String> = Vec::new();
        for line in body.lines() {
            let l = line.trim_start();
            if let Some((pat, _)) = l.split_once(')') {
                if !pat.is_empty() && pat.chars().all(|c| c.is_ascii_lowercase() || c == '|' || c == '-') {
                    labels.extend(pat.split('|').map(str::to_string));
                }
            }
        }
        let usage_start = cli.find("\n_doc_usage() {").expect("_doc_usage");
        let usage = &cli[usage_start..cli[usage_start..].find("\nEOF\n").expect("usage end") + usage_start];
        let md = k2_mpc_base::parity::Registry::for_pack(&k2_mpc_markdown::PACK).expect("registry");
        // The text pack (any other text): the same kit verbs, none of its own.
        let text = k2_mpc_base::parity::Registry::for_pack(&k2_mpc_text::PACK).expect("text registry");
        // Kit v0.25.0's engine switch (owner-only host calls, P::SwitchEngine):
        // K2 runs the kit on its standard engine with the native engine off, so
        // it offers no switch and `k2 doc` has none of these verbs yet. They are
        // named here, never skipped silently: each must still be in the
        // registry (asserted below), and wiring the switch removes this list.
        const NOT_OFFERED: [&str; 5] =
            ["engine_info", "switch_to_native", "switch_to_standard", "confirm_switch", "revert_switch"];
        let mut seen_not_offered: Vec<&str> = Vec::new();
        let mut missing = Vec::new();
        for v in md.verbs().iter().chain(text.verbs()) {
            let word = v.name.split_whitespace().next().unwrap_or(v.name);
            if let Some(w) = NOT_OFFERED.iter().find(|w| **w == word) {
                seen_not_offered.push(*w);
                continue;
            }
            let routed = labels.iter().any(|l| l == word)
                || k2_mpc_base::tools::is_kit_verb(word)
                || k2_mpc_base::session::Pack::verbs(&k2_mpc_markdown::PACK).iter().any(|p| p.name() == word);
            let documented = usage.contains(&format!("k2 doc {word}")) || usage.contains(&format!(" {word} ")) || usage.contains(&format!("|{word}")) || usage.contains(&format!("{word}|"));
            if !routed || !documented {
                missing.push(format!("{} (routed {routed}, in help {documented})", v.name));
            }
        }
        assert!(missing.is_empty(), "registry verbs k2 doc lacks: {missing:?}");
        for w in NOT_OFFERED {
            assert!(seen_not_offered.contains(&w), "{w} is no longer a registry verb: drop it from NOT_OFFERED");
        }
    }
}
