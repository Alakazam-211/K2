//! Tier 0 on `/cli/docs/*`: a file that isn't text (or text its pack refused) is a blob doc
//! (kit amendments 3, 10, 11: `BlobSession`), with the same caller, target,
//! rights and shares as Markdown (PRD K-T0-1…9).
//!
//! | Route | Right | Kit call |
//! |---|---|---|
//! | `status` | read (+ history for the conflict copies) | `status` (`conflict_copies`) |
//! | `flush` | read | `flush` |
//! | `read`, `tool` `cat` | read | `read` (the current bytes, verified; `cat` takes no flags) |
//! | `who` | read | `roster` (the lease holder is an editor; `region`) |
//! | `open` / `leave` | read | `join_shared(Held)` / `leave` |
//! | `view` | read | `set_region` (`region`: "page 3") |
//! | `lease` | edit (release: read; break: owner) | `acquire_lease`, `renew_lease`, `release_lease`, `break_lease` |
//! | `write` | edit | `write_bytes` from `base` (a version; `live` is refused: never last-writer-wins) |
//! | `versions` | history | `versions` |
//! | `log` | history | `log` (`--pending`: pending approvals) |
//! | `show` | history | `read_version` (bytes, base64) |
//! | `restore` | edit + history | `restore` |
//! | `name` | edit | `name_version` (the current one by default) |
//! | `blame` | history | `blame` (the whole blob) |
//! | `approve` | the named person | `set_approval` (a decline says how to restore) |
//! | `approvals` | read | `approvals` |
//! | `mv` | edit | `rekey` + `file_moved` (not under someone else's lease) |
//! | `tool` (any verb but `cat`) | the verb's (comment: edit or the comment grant) | `run_tool`: comments on any file; on PSD/PSB files also `layer list\|show\|diff\|blame`, `outline`, `node`, `claim --node` |
//! | `batch` | each verb's (edit) | `run_batch`: the doc's edit verbs as one change (a `.dxf`'s), the calls on stdin one per line, each through the `tool` route's verb gate first ([`blob_batch`]) |
//! | `comments/purge`, `erase` | owner | `purge_annotations`, `erase_participant` ([`super::annotations`]) |
//!
//! **Which verbs.** The kit's registry for the file's pack says which verbs
//! work on it ([`registry_for`] = `Registry::for_blob_pack(&pack)`,
//! [`super::blob_packs`]); a route whose verb isn't there refuses with
//! `not_a_text_doc` (exit 2), naming what the file has. Every verb the
//! registry runs through `run_tool` goes to `BlobSession::run_tool` from
//! `/cli/docs/tool` (POST): the comment verbs on any file, and on PSD/PSB
//! files the layer index's reads and claims by layer. K2 adds `lock` /
//! `unlock` (the CLI's names for `lease` / `lease --release`) and `view
//! --region`.
//!
//! **Index reads** page by the kit's read budget (`readBudget`, at least
//! 16,384 bytes) and print JSON with `json: true` (`--json`). A version
//! whose index isn't recorded yet (`MPC-E713`) asks the indexer for it and
//! waits up to [`super::indexer::VERB_WAIT`] before answering
//! `index_pending`.
//!
//! **On someone's behalf** (K-T0-9, kit amendment 11): an agent's write or
//! restore `--on-behalf-of` a person applies at once and waits for that
//! person's approval (`approve` / `decline <version>`); a decline names the
//! version to restore, nothing is restored for them. Purge stays off
//! `k2 doc`.

use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use serde_json::{json, Value};

use k2_mpc_base::index::{IndexStatus, NodeKey};
use k2_mpc_base::parity::Registry;
use k2_mpc_base::session::{
    ApprovalState, BatchCall, BlobLogEntry, BlobSession, BlobWriteResult, ClaimSpan, ConflictCopy, ConnId, Joined, LeaseInfo,
    SessionError, Stay,
};
use k2_mpc_base::store::{BlobVersion, DocKey, VersionId};
use k2_mpc_base::tools::{ToolOptions, ToolOutput, ToolRunError};

use super::caller::refusal;
use super::routes::{self, Call, VerbError};
use super::target::{Target, Tier};
use crate::cli_response::CliResponse;
use k2_mpc_base::tools::exit;
use k2_core::cli_name;

/// The verbs that work on any tier-0 doc: the kit's registry for a blob
/// doc with no index (`for_blob_pack(&AnyFile)`: tier 0 and comments).
pub fn registry() -> &'static Registry {
    super::blob_packs::registry_of(super::blob_packs::BlobKind::Any)
}

/// The verbs of the tier-0 doc `t`: its pack's registry.
pub fn registry_for(t: &Target) -> &'static Registry {
    super::blob_packs::registry_for(&t.rel)
}

/// K2's own names on top of the registry (CLI aliases and K2's verbs).
pub const K2_VERBS: &[&str] = &["lock", "unlock", "view --region", "versions", "watch"];

/// Kit v0.23.0 lists `undo`, `redo` and `revert` on tier 0 (they run
/// through `BlobSession::run_revert`, not `run_tool`). K2's any-file docs
/// keep answering them as before (`not_a_text_doc`, and not offered) until
/// K2 routes them there.
pub const KIT_VERBS_NOT_ROUTED: &[&str] = &["undo", "redo", "revert"];

/// Whether `verb` (a registry form) is one of [`KIT_VERBS_NOT_ROUTED`].
fn not_routed(verb: &str) -> bool {
    KIT_VERBS_NOT_ROUTED.iter().any(|v| verb == *v || verb.strip_prefix(v).is_some_and(|rest| rest.starts_with(' ')))
}

/// What a tier-0 doc offers, for the teaching refusal.
pub fn offered_for(reg: &Registry) -> String {
    let mut v: Vec<&str> = reg.verbs().iter().map(|v| v.name).filter(|n| !not_routed(n)).collect();
    v.extend(K2_VERBS.iter().copied());
    v.join(", ")
}

/// What any tier-0 doc offers.
pub fn offered() -> String {
    offered_for(registry())
}

/// A verb that needs a text doc, on a tier-0 doc (exit 2).
pub fn not_a_text_doc(t: &Target, verb: &str) -> CliResponse {
    let body = json!({
        "ok": false,
        "error": {
            "code": "not_a_text_doc",
            "hint": format!(
                "`{verb}` works on text docs; {} is an any-file doc (tier 0), which has: {}. {CLI_NAME} doc cat prints its bytes",
                t.rel,
                offered_for(registry_for(t))
            ),
            "verb": verb,
            "tier": 0,
            "exit": exit::USAGE,
        },
    });
    CliResponse { status: "400 Bad Request", content_type: "application/json", body: body.to_string() }
}

/// The registry verb a route runs (its CLI form), for the routes that map
/// to one; `None` for K2's own routes (status, read, versions, view
/// --region...), which tier 0 serves.
fn route_verb(path: &str, c: &Call) -> Option<String> {
    let v = match path {
        routes::TOOL => {
            let argv: Vec<String> = c
                .input
                .body
                .get("argv")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            // `origin ...` on a .dxf K2 writes is K2's own words ([`origin_route`]).
            if is_origin_call(c) && super::cad_read_only::writer(&c.target.rel) {
                return None;
            }
            return Some(if argv.is_empty() { "tool".to_string() } else { registry_for(c.target).form_of(&argv) });
        }
        routes::EDIT => "edit",
        routes::CURSOR => "cursor",
        routes::UNDO => "undo",
        routes::REDO => "redo",
        routes::REVERT => "revert",
        routes::DIFF => "diff --version",
        routes::CLAIM => "claim",
        routes::ACTIVITY => "activity",
        // The kit's alias of `log --pending` (P30), on both tiers.
        routes::APPROVALS => "approvals",
        routes::VIEW if c.input.str("lines").is_some() => "view",
        routes::BLAME if c.input.str("lines").is_some_and(|l| !l.trim().is_empty()) => "blame -L",
        _ => return None,
    };
    Some(v.to_string())
}

/// Why a text file is a tier-0 doc instead: its pack's refusal (`too_large`,
/// `not_utf8`, `binary`, `mixed_line_endings`, with the pack's message), or
/// `stored_as_any_file`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fallback {
    pub code: String,
    pub message: String,
}

/// The tier-0 entry, after the caller, target and rights checks.
/// `fallback`: a text file served at tier 0, and why; every answer then
/// carries it (`fallback: {code, message}`), and a text verb's refusal says
/// it.
pub(super) fn handle(path: &str, rt: &Arc<super::Runtime>, c: &Call, fallback: Option<&Fallback>) -> CliResponse {
    let r = handle_inner(path, rt, c);
    match fallback {
        Some(f) => with_fallback(r, f),
        None => r,
    }
}

fn handle_inner(path: &str, rt: &Arc<super::Runtime>, c: &Call) -> CliResponse {
    if let Some(verb) = route_verb(path, c) {
        if not_routed(&verb) || registry_for(c.target).get(&verb).is_none() {
            return not_a_text_doc(c.target, &verb);
        }
    }
    let s = match open(rt, c.target) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match verb(path, rt, &s, c) {
        // The pool unloaded the doc between open and the call, or K2 closed
        // it (kit v0.9.7.2: its core was switched off): once more. After a
        // close the gate answers `core_off`.
        Err(VerbError::Session(SessionError::Unloaded | SessionError::Closed { .. })) => match open(rt, c.target) {
            Ok(s) => verb(path, rt, &s, c).unwrap_or_else(VerbError::into_response),
            Err(r) => r,
        },
        Ok(r) => r,
        Err(e) => e.into_response(),
    }
}

/// `r` with the fallback named: at the top of an answer, and in an error
/// (whose hint then says the file isn't live text, and why).
pub fn with_fallback(mut r: CliResponse, f: &Fallback) -> CliResponse {
    let Ok(mut v) = serde_json::from_str::<Value>(&r.body) else { return r };
    let fb = json!({ "code": f.code, "message": f.message });
    if let Some(e) = v.get_mut("error").and_then(Value::as_object_mut) {
        if let Some(Value::String(h)) = e.get_mut("hint") {
            h.push_str(&format!(" (It isn't live text: {} ({}); it opened as an any-file doc.)", f.message, f.code));
        }
        e.insert("fallback".into(), fb.clone());
    }
    if let Some(o) = v.as_object_mut() {
        o.insert("fallback".into(), fb);
    }
    r.body = v.to_string();
    r
}

/// Load the blob doc synced with its file (`open_blob_file`).
/// The file's multiplayer core must be on (MC-4), checked first: keyed on
/// the file's name, so a refused Markdown file served here still needs the
/// Markdown core.
pub(super) fn open(rt: &Arc<super::Runtime>, t: &Target) -> Result<Arc<BlobSession>, CliResponse> {
    super::cores::gate(t)?;
    let key = t.key();
    if let Some(s) = rt.get_blob(&key) {
        return Ok(s);
    }
    rt.open_blob(&key, &t.abs, &t.root).map_err(|e| match &e {
        SessionError::PackMismatch { stored, .. } if super::target::is_deck_file(&t.rel) && stored.as_str() == Tier::Deck.pack() => {
            stored_as_live_deck(&t.rel)
        }
        SessionError::PackMismatch { stored, .. } if matches!(Tier::of(&t.rel), Tier::Timeline | Tier::Scene) && stored.as_str() == Tier::of(&t.rel).pack() => {
            stored_as_live_keyed(&t.rel, Tier::of(&t.rel))
        }
        _ => routes::session_error(&e),
    })
}

/// A deck opened live while the Slides core was on, asked for with it off.
/// Its live doc (history, versions, comments) is kept, never turned into an
/// any-file doc behind the owner's back: turning the core back on serves it
/// again. The file on disk was written back when the core went off and is
/// the deck as it was, so it still opens in a presentation app.
pub(super) fn stored_as_live_deck(rel: &str) -> CliResponse {
    routes::with_exit(
        refusal(
            "409 Conflict",
            "stored_as_live_deck",
            format!(
                "{rel} was opened live by the Slides core, which is off now. Turn it on to use this deck in {PRODUCT_NAME} again \
                 ({CLI_NAME} doc cores on slides): its history is kept. The file itself is up to date and opens in your presentation app"
            ),
        ),
        k2_mpc_base::tools::exit::REFUSED,
    )
}

/// A timeline or scene opened live while its core was on, asked for with it
/// off: as [`stored_as_live_deck`], its live doc is kept and the file on
/// disk is up to date.
pub(super) fn stored_as_live_keyed(rel: &str, tier: Tier) -> CliResponse {
    let (what, core, app) = match tier {
        Tier::Timeline => ("timeline", k2_core::docs_cores::TIMELINE, "your editing app"),
        _ => ("scene", k2_core::docs_cores::BLEND, "your 3D app"),
    };
    let name = k2_core::docs_cores::by_id(core).map_or(core, |c| c.name);
    routes::with_exit(
        refusal(
            "409 Conflict",
            "stored_as_live_doc",
            format!(
                "{rel} was opened live by the {name}, which is off now. Turn it on to use this {what} in {PRODUCT_NAME} again \
                 ({CLI_NAME} doc cores on {core}): its history is kept. The file itself is up to date and opens in {app}"
            ),
        ),
        k2_mpc_base::tools::exit::REFUSED,
    )
}

/// A tier-0 write's options: the call's host turn ([`super::turn`]).
fn blob_write_options(c: &Call) -> k2_mpc_base::session::BlobWriteOptions {
    match c.turn {
        Some(t) => k2_mpc_base::session::BlobWriteOptions::new().turn(t),
        None => k2_mpc_base::session::BlobWriteOptions::new(),
    }
}

pub(super) fn join(s: &BlobSession, c: &Call, stay: Stay) -> Result<Joined, SessionError> {
    s.join_shared(c.caller.participant(c.on_behalf), stay)
}

/// `{ok, tier: 0, pack: blob, family: none, doc, ...}`.
fn ok0(t: &Target, mut v: Value) -> CliResponse {
    v["tier"] = json!(0);
    v["pack"] = json!("blob");
    v["family"] = json!("none");
    v["doc"] = routes::doc_json(t);
    routes::ok(v)
}

/// Every byte a reader yields, verified by the kit as it streams (only a
/// clean end means they are good: a damaged blob is never served).
fn read_all(mut r: impl Read) -> Result<Vec<u8>, VerbError> {
    let mut out = Vec::new();
    r.read_to_end(&mut out).map_err(|e| {
        VerbError::Response(routes::with_exit(
            refusal("500 Internal Server Error", "blob_unreadable", format!("the stored bytes couldn't be read: {e}")),
            exit::NO,
        ))
    })?;
    Ok(out)
}

/// Bytes a write sends: `bytesB64` (base64, any bytes), or `text` (UTF-8).
fn body_bytes(c: &Call) -> Result<Vec<u8>, VerbError> {
    use base64::Engine as _;
    match (c.input.body.get("bytesB64"), c.input.body.get("text")) {
        (Some(Value::String(b)), _) => base64::engine::general_purpose::STANDARD
            .decode(b.as_bytes())
            .map_err(|e| VerbError::Response(routes::bad(format!("bytesB64 is not base64: {e}")))),
        (None, Some(Value::String(t))) => Ok(t.clone().into_bytes()),
        _ => Err(VerbError::Response(routes::bad("the new content is required: bytesB64 (base64) or text"))),
    }
}

/// A version number param (`what` names it in the refusal).
fn version_param(c: &Call, key: &str, what: &str) -> Result<VersionId, VerbError> {
    c.input.u64(key).map_err(VerbError::Response)?.ok_or_else(|| VerbError::Response(routes::bad(format!("{key} is required: {what}"))))
}

fn verb(path: &str, rt: &Arc<super::Runtime>, s: &Arc<BlobSession>, c: &Call) -> Result<CliResponse, VerbError> {
    let t = c.target;
    let input = c.input;
    match path {
        routes::STATUS => {
            let j = join(s, c, Stay::UntilIdle)?;
            let st = s.status()?;
            let declined = match &st.disk {
                Some(k2_mpc_base::session::DiskState::Declined(reason)) => Some(reason.clone()),
                _ => None,
            };
            // Conflict copies hold earlier content: history only.
            let copies = c.rights.history.then(|| st.conflict_copies.iter().map(|cc| copy_json(t, cc)).collect::<Vec<_>>());
            let index = index_status_json(st.index.as_ref());
            let approval = s.approval(j.conn, st.version).ok().flatten();
            Ok(ok0(
                t,
                json!({
                    "version": st.version,
                    "current": version_json(st.version, &st.current, st.version),
                    "approval": approval.as_ref().map(|a| routes::lower(&a.state)),
                    "participants": st.participants,
                    "connections": st.connections,
                    "lease": st.lease.as_ref().map(|l| lease_json(l, c)),
                    "disk": routes::disk_json(st.disk.as_ref()),
                    "declined": declined,
                    "conflictCopies": copies,
                    // The structure index of the current version (PSD/PSB
                    // files): null for a type with none.
                    "index": index,
                    "rights": c.rights.json(),
                    "owner": c.rights.owner,
                    // Who to ask for more access (the read-only bar).
                    "accessOwner": super::host::access_owner_json(),
                }),
            ))
        }
        routes::FLUSH => {
            let j = join(s, c, Stay::UntilIdle)?;
            let f = s.flush(j.conn)?;
            // An explicit save: every change on disk too (grouped commits).
            let durable = rt.flush_saves("save");
            Ok(ok0(t, json!({ "written": f.written, "hash": f.hash, "durable": durable, "disk": routes::disk_json(f.disk.as_ref()) })))
        }
        routes::READ => {
            let j = join(s, c, Stay::UntilIdle)?;
            let r = s.read(j.conn)?;
            let (version, info) = (r.version, r.info.clone());
            let bytes = read_all(r.reader)?;
            Ok(ok0(
                t,
                json!({
                    "version": version,
                    "current": version_json(version, &info, version),
                    "size": bytes.len(),
                    "bytesB64": routes::b64(&bytes),
                    "rights": c.rights.json(),
                }),
            ))
        }
        // A batch of the doc's edit verbs as one change ([`blob_batch`]).
        routes::BATCH => blob_batch(s, c),
        // `cat` on any file (the registry's tier-0 form): the bytes, as a
        // text tool answers (stdout, or stdoutB64 when not UTF-8). Every
        // other registry verb that runs through `run_tool` (comments; on
        // PSD/PSB files the index reads and node claims) goes there.
        routes::TOOL => {
            let argv: Vec<&str> = input.body.get("argv").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            // The session's origin on a drawing ([`super::cad_origin`]).
            if is_origin_call(c) && super::cad_read_only::writer(&t.rel) {
                return origin_route(s, c);
            }
            if argv.first().is_some_and(|v| *v != "cat") {
                return blob_tool(s, c);
            }
            if argv.len() > 1 {
                return Ok(ok0(
                    t,
                    json!({
                        "exit": exit::USAGE,
                        "stdout": "",
                        "stderr": format!("{CLI_NAME} doc cat: {} is an any-file doc: cat prints its bytes and takes no flags", t.rel),
                    }),
                ));
            }
            let j = join(s, c, Stay::UntilIdle)?;
            let r = s.read(j.conn)?;
            let version = r.version;
            let bytes = read_all(r.reader)?;
            let mut v = json!({ "exit": exit::OK, "version": version, "stderr": "" });
            match String::from_utf8(bytes) {
                Ok(text) => v["stdout"] = json!(text),
                Err(e) => {
                    v["stdout"] = Value::Null;
                    v["stdoutB64"] = json!(routes::b64(e.as_bytes()));
                }
            }
            Ok(ok0(t, v))
        }
        routes::WHO => {
            let j = join(s, c, Stay::UntilIdle)?;
            let roster = s.roster(j.conn)?;
            // A layer panel's roster: the node keys people look at (their
            // region, when it is a key) and claim, with each node's name,
            // kind and whether it is shown now (`node_labels`).
            let labels = if super::blob_packs::indexes(&t.rel) { node_labels_json(s, j.conn, &roster) } else { Value::Null };
            Ok(ok0(
                t,
                json!({ "roster": roster.iter().map(routes::roster_json).collect::<Vec<_>>(), "nodeLabels": labels }),
            ))
        }
        // Claims on a blob doc name nodes of its index, through `run_tool`
        // (`k2 doc claim --node`); the text claim route has no lines here.
        routes::CLAIM => Err(VerbError::Response(routes::bad(format!(
            "{} is an any-file doc: a claim names its layers, not lines: {CLI_NAME} doc claim --node <layer> {} ({CLI_NAME} doc outline lists them)",
            t.rel, t.rel
        )))),
        super::annotations::PURGE | super::annotations::ERASE => Ok(ok0(t, super::annotations::route(path, s, c)?)),
        routes::OPEN => {
            let j = join(s, c, Stay::Held)?;
            Ok(ok0(t, json!({ "version": j.version, "client": j.client, "rights": c.rights.json() })))
        }
        routes::LEAVE => {
            let j = join(s, c, Stay::UntilIdle)?;
            let left = s.leave(j.conn)?;
            // Leaving ends this session's origin here; another session's on
            // the connection the leave closed waits for its next call.
            super::cad_origin::left(&super::cad_origin::session_of(c), &t.key(), j.conn);
            Ok(ok0(t, json!({ "left": left })))
        }
        routes::VIEW => {
            let region = input
                .str("region")
                .ok_or_else(|| VerbError::Response(routes::bad("region is required (what you are looking at: \"page 3\"; empty clears it)")))?;
            let region = Some(region.trim().to_string()).filter(|r| !r.is_empty());
            let j = join(s, c, Stay::UntilIdle)?;
            s.set_region(j.conn, region.clone())?;
            Ok(ok0(t, json!({ "region": region })))
        }
        routes::LEASE => lease(s, c),
        routes::WRITE => {
            let base = input
                .str("base")
                .ok_or_else(|| VerbError::Response(routes::bad(concat!("base is required: the version you are replacing (", cli_name!(), " doc status)"))))?;
            if base.trim() == "live" {
                return Err(VerbError::Response(routes::bad(
                    concat!("any-file docs never take --base live (a write never overwrites someone else's version unseen); give the version you are replacing (", cli_name!(), " doc status)"),
                )));
            }
            let base: VersionId =
                base.trim().parse().map_err(|_| VerbError::Response(routes::bad(concat!("base must be a version number (", cli_name!(), " doc status)"))))?;
            let bytes = body_bytes(c)?;
            let j = join(s, c, Stay::UntilIdle)?;
            let w = s.write_bytes_with(j.conn, &bytes, base, &blob_write_options(c))?;
            if w.changed {
                super::versions::announce(&t.key(), w.version);
            }
            on_behalf_reply(s, c, j.conn, json!({ "result": write_json(&w) }), w.changed.then_some(w.version))
        }
        routes::VERSIONS => {
            let j = join(s, c, Stay::UntilIdle)?;
            let cur = s.status()?.version;
            let vs = s.versions(j.conn)?;
            Ok(ok0(t, json!({ "versions": vs.iter().map(|(id, v)| version_json(*id, v, cur)).collect::<Vec<_>>() })))
        }
        routes::LOG => {
            let any = |k: &str| -> Result<Option<String>, VerbError> {
                match input.str(k).filter(|p| !p.trim().is_empty()) {
                    Some(b) => Ok(Some(routes::any_pid(&b, c.caller).map_err(VerbError::Response)?)),
                    None => Ok(None),
                }
            };
            let (by, for_person) = (any("by")?, any("forPerson")?);
            let since = input.u64("sinceMs").map_err(VerbError::Response)?;
            let n = input.u64("n").map_err(VerbError::Response)?;
            let pending = input.flag("pending");
            let j = join(s, c, Stay::UntilIdle)?;
            let f = LogFilter { by: by.as_deref(), for_person: for_person.as_deref(), since_ms: since, pending };
            let rows = log_rows(s.log(j.conn)?, &f, n);
            Ok(ok0(t, json!({ "log": rows.iter().map(|e| log_json(t, e)).collect::<Vec<_>>() })))
        }
        routes::SHOW => {
            let v = version_param(c, "version", concat!("a version id (", cli_name!(), " doc versions)"))?;
            let j = join(s, c, Stay::UntilIdle)?;
            let r = s.read_version(j.conn, v)?;
            let info = r.info.clone();
            let bytes = read_all(r.reader)?;
            let cur = s.status()?.version;
            Ok(ok0(
                t,
                json!({
                    "version": v,
                    "info": version_json(v, &info, cur),
                    "size": bytes.len(),
                    "bytesB64": routes::b64(&bytes),
                }),
            ))
        }
        routes::RESTORE => {
            let v = version_param(c, "version", concat!("a version id from ", cli_name!(), " doc versions"))?;
            let j = join(s, c, Stay::UntilIdle)?;
            let w = s.restore_with(j.conn, v, &blob_write_options(c))?;
            if w.changed {
                super::versions::announce(&t.key(), w.version);
            }
            on_behalf_reply(s, c, j.conn, json!({ "restored": v, "result": write_json(&w) }), w.changed.then_some(w.version))
        }
        routes::NAME => {
            let name = input
                .str("name")
                .map(|n| n.trim().to_string())
                .filter(|n| !n.is_empty())
                .ok_or_else(|| VerbError::Response(routes::bad("name is required")))?;
            let j = join(s, c, Stay::UntilIdle)?;
            let v = match input.u64("version").map_err(VerbError::Response)? {
                Some(v) => v,
                None => s.status()?.version,
            };
            s.name_version(j.conn, v, &name)?;
            Ok(ok0(t, json!({ "version": v, "name": name })))
        }
        routes::BLAME => {
            let j = join(s, c, Stay::UntilIdle)?;
            let b = s.blame(j.conn)?;
            let authors: Vec<Value> = b
                .authors
                .iter()
                .map(|a| json!({ "pid": a.pid, "label": routes::pid_label(&a.pid), "versions": a.versions, "lastMs": a.last_ms }))
                .collect();
            Ok(ok0(
                t,
                json!({
                    "version": b.version,
                    "current": version_json(b.version, &b.current, b.version),
                    "approval": b.approval.as_ref().map(routes::lower),
                    "versions": b.versions,
                    "authors": authors,
                    "rendered": render_blame(&t.rel, b.version, &b.current, b.versions, &b.authors),
                }),
            ))
        }
        // `approve` / `decline <version>`: only the person it was made for.
        routes::APPROVE => {
            let v = version_param(c, "change", concat!("the version (", cli_name!(), " doc log --pending)"))?;
            let state = match input.str("state").as_deref().map(str::trim) {
                Some("approved") | Some("approve") => ApprovalState::Approved,
                Some("declined") | Some("decline") => ApprovalState::Declined,
                _ => return Err(VerbError::Response(routes::bad("state must be approved or declined"))),
            };
            let j = join(s, c, Stay::UntilIdle)?;
            let a = s.set_approval(j.conn, v, state)?;
            Ok(ok0(t, approval_reply(v, routes::approval_json(&a.approval), a.approval.state, a.restore_to, &a.later)))
        }
        routes::APPROVALS => {
            let pending_only = input.flag("pending");
            let for_person = routes::approvals_for(input, c.caller).map_err(VerbError::Response)?;
            let j = join(s, c, Stay::UntilIdle)?;
            let rows: Vec<Value> = s
                .approvals(j.conn)?
                .into_iter()
                .filter(|(_, a)| !pending_only || a.state == ApprovalState::Pending)
                .filter(|(_, a)| for_person.as_ref().is_none_or(|p| &a.on_behalf_of == p))
                .map(|(v, a)| json!({ "change": v, "approval": routes::approval_json(&a) }))
                .collect();
            Ok(ok0(t, json!({ "approvals": rows })))
        }
        routes::MV => {
            // A rename moves the file under its lease holder: theirs only.
            if let Some(l) = s.lease()?.filter(|l| l.pid != c.caller.pid()) {
                return Err(VerbError::Session(SessionError::Leased { holder: l.pid, name: l.name, expires_ms: l.expires_ms }));
            }
            Ok(routes::mv(
                rt,
                c,
                || {
                    let j = join(s, c, Stay::UntilIdle)?;
                    s.flush(j.conn).map(|_| ())
                },
                |p: &Path| s.file_moved(p).map(|_| ()),
            ))
        }
        _ => Ok(CliResponse::not_found()),
    }
}

/// `/cli/docs/tool` with a verb that runs through `BlobSession::run_tool`:
/// a comment verb, an index read or a node claim. `--mention` names a
/// person or agent the way `log --by` does (`me`, a login, a workspace) and
/// reaches the kit as a pid. On a drawing K2 writes, the session's origin
/// goes on its geometry calls, and a find by area under one is refused
/// ([`super::cad_origin`]).
pub(super) fn blob_tool(s: &Arc<BlobSession>, c: &Call) -> Result<CliResponse, VerbError> {
    let argv = tool_argv(c)?;
    let mut argv = mention_pids(argv, c)?;
    let writer = super::cad_read_only::writer(&c.target.rel);
    let j = join(s, c, Stay::UntilIdle)?;
    if writer {
        let origin = super::cad_origin::get(&super::cad_origin::session_of(c), &c.target.key(), j.conn);
        if let Some(r) = super::cad_origin::find_window_refusal(&argv, origin.as_deref(), &c.target.rel) {
            return Ok(r);
        }
    }
    let note = with_origin(c, std::slice::from_mut(&mut argv), j.conn);
    // A drawing's verbs (the CAD core's edit side) answer the kit's
    // `mpc.result/1` as data under `result` when the caller asks for JSON.
    let mut opts = ToolOptions::new().json(c.input.flag("json")).result_json(c.input.flag("json") && writer);
    if let Some(t) = c.turn {
        opts = opts.turn(t);
    }
    if let Some(b) = c.input.u64("readBudget").map_err(VerbError::Response)? {
        opts = opts.read_budget(usize::try_from(b).unwrap_or(usize::MAX));
    }
    let line = in_text(c, &argv) && writer;
    let mut v = run_and_tell(s, &c.target.key(), &argv, Some(&c.caller.pid()), line, || s.run_tool(j.conn, &argv, &opts))?;
    if let Some(n) = note {
        add_note(&mut v, &n);
    }
    Ok(ok0(c.target, v))
}

/// `origin [set X,Y | clear]` on a .dxf K2 writes: the session's origin there
/// ([`super::cad_origin::route`]), through its connection to the drawing.
pub(super) fn origin_route(s: &Arc<BlobSession>, c: &Call) -> Result<CliResponse, VerbError> {
    let argv = tool_argv(c)?;
    let j = join(s, c, Stay::UntilIdle)?;
    Ok(match super::cad_origin::route(c, &argv, &super::cad_origin::session_of(c), j.conn) {
        Ok(v) => ok0(c.target, v),
        Err(r) => r,
    })
}

/// Whether a tool call is `origin ...` (K2's own words on a drawing).
fn is_origin_call(c: &Call) -> bool {
    c.input.body.get("argv").and_then(Value::as_array).and_then(|a| a.first()).and_then(Value::as_str) == Some("origin")
}

/// The session's origin on this drawing ([`super::cad_origin`]), for a call
/// through `conn`, added to each call that takes one and gives none; the
/// note to print when it was.
pub(super) fn with_origin(c: &Call, calls: &mut [Vec<String>], conn: ConnId) -> Option<String> {
    if !super::cad_read_only::writer(&c.target.rel) {
        return None;
    }
    let origin = super::cad_origin::get(&super::cad_origin::session_of(c), &c.target.key(), conn)?;
    let mut added = false;
    for call in calls.iter_mut() {
        added |= super::cad_origin::apply(call, &origin);
    }
    added.then(|| super::cad_origin::note(&origin, &c.target.rel))
}

/// `note` as one more line of the answer's notes (stderr).
fn add_note(v: &mut Value, note: &str) {
    match v.get_mut("notes") {
        Some(Value::String(s)) if !s.is_empty() => {
            s.push('\n');
            s.push_str(note);
        }
        _ => v["notes"] = Value::from(note),
    }
}

/// Whether the call answers in text: no `json` in the body and no `--json`
/// among the verb's own flags (before `--`).
fn in_text(c: &Call, argv: &[String]) -> bool {
    !c.input.flag("json") && !argv.iter().take_while(|a| *a != "--").any(|a| a == "--json")
}

/// The one-line result of a drawing's edit in text, `@h:30 @h:31 · v124`:
/// the entities the change added (else those it removed, else those it
/// changed), by address as the result's `changed.units` names them, and the
/// version it made. `None` for a read, a dry run, a refusal, no change, or a
/// change that names no entity.
pub(super) fn made_line(out: &ToolOutput) -> Option<String> {
    let made = out.version_made()?;
    let units = out.changed_units();
    let of = |op: Option<&str>| {
        let mut seen: Vec<&str> = Vec::new();
        for u in units.iter().filter(|u| op.is_none_or(|op| u.op == op)) {
            if let Some(a) = u.address.as_deref().filter(|a| a.starts_with("@h:")) {
                if !seen.contains(&a) {
                    seen.push(a);
                }
            }
        }
        seen
    };
    let addrs = [Some("insert"), Some("delete"), None].into_iter().map(of).find(|a| !a.is_empty())?;
    Some(format!("{} · v{made}", addrs.join(" ")))
}

/// `/cli/docs/batch`: the doc's edit verbs as one change, through
/// `BlobSession::run_batch` (one version, one undo step, all or nothing).
/// `argv` is `["batch", <the batch's own flags>]` (`--base V` or
/// `--if-version V`, `--dry-run`, `--expect DIGEST`, `--json`) and `stdin`
/// the calls, one JSON object per line (`{"argv": ["entity", "add", ...]}`;
/// blank lines skipped).
///
/// In order, before anything runs: the cap ([`super::BATCH_MAX_CALLS`] lines
/// that aren't blank, counted before any line is read: the kit's `MPC-E728`),
/// the edit right, each line read, and each call through the tool route's
/// verb gate (the doc's registry, a drawing's or a scene's writer switch).
///
/// **One shape for every refusal:** a 4xx whose `error` carries `failedAt`,
/// the 1-based call that refused (K2's gate or the kit's, a pack refusal
/// included), or null when the batch as a whole was (the cap, the edit right,
/// a line that isn't a call, a stale `--base`); the hint starts `batch call
/// k:` when a call did. Nothing ran and nothing changed. The kit's result is
/// asked for on every call, so its `batch.failed_at` is always known; in
/// text the answer is the calls' own lines.
pub(super) fn blob_batch(s: &Arc<BlobSession>, c: &Call) -> Result<CliResponse, VerbError> {
    match batch_inner(s, c) {
        // The pool unloaded or closed the doc: the caller opens it again.
        Err(VerbError::Session(e @ (SessionError::Unloaded | SessionError::Closed { .. }))) => Err(VerbError::Session(e)),
        Ok(r) => Ok(with_failed_at(r)),
        Err(e) => Ok(with_failed_at(e.into_response())),
    }
}

fn batch_inner(s: &Arc<BlobSession>, c: &Call) -> Result<CliResponse, VerbError> {
    let argv = tool_argv(c)?;
    if argv[0] != "batch" {
        return Err(VerbError::Response(routes::bad("argv starts with batch: [\"batch\", the batch's own flags]")));
    }
    let text = match c.input.body.get("stdin") {
        Some(Value::String(t)) => t.as_str(),
        _ => {
            return Err(VerbError::Response(routes::bad(
                "the calls are required, on stdin: one JSON object per line, {\"argv\": [\"entity\", \"add\", ...]}",
            )))
        }
    };
    // The cap first: lines counted, none read.
    let n = text.lines().filter(|l| !l.trim().is_empty()).count() as u64;
    if n > super::BATCH_MAX_CALLS {
        return Err(VerbError::Session(SessionError::VerbTooLarge {
            what: "the number of calls in a batch",
            size: n,
            limit: super::BATCH_MAX_CALLS,
        }));
    }
    if !c.rights.edit {
        return Err(VerbError::Response(routes::with_exit(
            refusal("403 Forbidden", "doc_forbidden", format!("a batch edits {}: it needs edit there", c.target.rel)),
            exit::REFUSED,
        )));
    }
    let mut calls = batch_calls(text)?;
    let reg = registry_for(c.target);
    for (j, call) in calls.iter().enumerate() {
        let form = reg.form_of(call);
        let refused = if not_routed(&form) || reg.get(&form).is_none() {
            Some(not_a_text_doc(c.target, &form))
        } else {
            super::blend_read_only::refused(routes::TOOL, &c.target.rel, false, Some(call))
                .or_else(|| super::cad_read_only::refused(routes::TOOL, &c.target.rel, false, Some(call)))
        };
        if let Some(r) = refused {
            return Ok(failed_at(r, j + 1));
        }
    }
    let text_mode = in_text(c, &argv);
    let mut opts = ToolOptions::new().json(c.input.flag("json")).result_json(true);
    if let Some(t) = c.turn {
        opts = opts.turn(t);
    }
    let key = c.target.key();
    let j = join(s, c, Stay::UntilIdle)?;
    let note = with_origin(c, &mut calls, j.conn);
    let calls: Vec<BatchCall> = calls.into_iter().map(BatchCall::new).collect();
    let args = argv[1..].to_vec();
    // The result is asked for (its failed_at), so the kit folds every
    // refusal into the output: an index not recorded yet is waited for once.
    let mut waited = false;
    let out = loop {
        let out = match s.run_batch(j.conn, &args, &calls, &opts) {
            Ok(o) => o,
            Err(ToolRunError::Tool(e)) => return Ok(batch_refusal(&e.report(), None)),
            Err(ToolRunError::Session(e)) => return Err(VerbError::Session(e)),
        };
        if !waited && out.refusal.as_ref().is_some_and(|r| r.id() == "MPC-E713") {
            waited = true;
            let at = s.status()?.version;
            super::indexer::wait_ready(s, &key, at, super::indexer::VERB_WAIT);
            continue;
        }
        break out;
    };
    if let Some(v) = out.version_made() {
        super::versions::announce_by(&key, v, &c.caller.pid());
    }
    let result: Value = out.result().and_then(|r| serde_json::from_str(&r.to_json()).ok()).unwrap_or(Value::Null);
    if out.exit != exit::OK {
        let at = result["batch"]["failed_at"].as_u64();
        return Ok(match &out.refusal {
            Some(r) => batch_refusal(r, at),
            None => CliResponse {
                status: routes::status_for_exit(out.exit),
                content_type: "application/json",
                body: json!({ "ok": false, "error": { "code": "batch_refused", "hint": out.stderr_summary, "exit": out.exit, "failedAt": at } })
                    .to_string(),
            },
        });
    }
    let made = if text_mode && super::cad_read_only::writer(&c.target.rel) { made_line(&out) } else { None };
    let mut v = tool_json(out);
    if text_mode {
        // In text: the calls' own lines (the result's text), then the one line.
        let mut lines = result["data"]["text"].as_str().unwrap_or_default().to_string();
        if let Some(made) = made {
            if !lines.is_empty() && !lines.ends_with('\n') {
                lines.push('\n');
            }
            lines.push_str(&made);
            lines.push('\n');
        }
        v["stdout"] = Value::String(lines);
        if let Some(o) = v.as_object_mut() {
            o.remove("result");
        }
    }
    if let Some(n) = note {
        add_note(&mut v, &n);
    }
    Ok(ok0(c.target, v))
}

/// A batch refused by the kit (a call's refusal, or the batch's as a whole):
/// the report's name, id, words and exit, a 4xx by the exit, and `failedAt`
/// (`at`, the 1-based call; null for the batch as a whole).
fn batch_refusal(r: &k2_mpc_base::errors::ErrorReport, at: Option<u64>) -> CliResponse {
    let v = report_value(r);
    let call = at.map(|k| format!("batch call {k}: ")).unwrap_or_default();
    let message = r.message();
    let message = if message.starts_with(&call) { message.to_string() } else { format!("{call}{message}") };
    let err = json!({
        "code": r.entry().name,
        "id": r.id(),
        "hint": format!("{message}. {}", r.next()),
        "next": r.next(),
        "nextStep": v.get("next_step").cloned().unwrap_or(Value::Null),
        "details": v.get("details").cloned().unwrap_or_else(|| json!({})),
        "exit": r.exit(),
        "failedAt": at,
    });
    CliResponse {
        status: routes::status_for_exit(r.exit()),
        content_type: "application/json",
        body: json!({ "ok": false, "error": err }).to_string(),
    }
}

/// A batch's refusal with `error.failedAt`: null unless a call was named.
fn with_failed_at(mut r: CliResponse) -> CliResponse {
    if r.status.starts_with('2') {
        return r;
    }
    if let Ok(mut v) = serde_json::from_str::<Value>(&r.body) {
        if let Some(e) = v.get_mut("error").and_then(Value::as_object_mut) {
            e.entry("failedAt").or_insert(Value::Null);
            r.body = v.to_string();
        }
    }
    r
}

/// A batch's calls from its stdin: one JSON object per line, `{"argv":
/// [words]}`, each with 1 to [`MAX_TOOL_ARGV`] strings; blank lines are
/// skipped. A line that isn't one is refused by its number (exit 2).
fn batch_calls(text: &str) -> Result<Vec<Vec<String>>, VerbError> {
    let mut calls = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let n = i + 1;
        let words = serde_json::from_str::<Value>(line).ok().and_then(|v| match v.get("argv") {
            Some(Value::Array(a)) if !a.is_empty() && a.len() <= MAX_TOOL_ARGV => {
                a.iter().map(|w| w.as_str().map(str::to_string)).collect::<Option<Vec<_>>>()
            }
            _ => None,
        });
        match words {
            Some(w) => calls.push(w),
            None => {
                return Err(VerbError::Response(routes::bad(format!(
                    "batch: line {n} isn't a call: each line is one JSON object, {{\"argv\": [\"entity\", \"add\", ...]}}, with 1 to {MAX_TOOL_ARGV} words"
                ))))
            }
        }
    }
    if calls.is_empty() {
        return Err(VerbError::Response(routes::bad(
            "batch: no calls on stdin: one JSON object per line, {\"argv\": [\"entity\", \"add\", ...]}",
        )));
    }
    Ok(calls)
}

/// A refusal of the batch's call `k` (1-based) by K2's own gate: the hint
/// names the call and `error.failedAt` is `k`, as the kit's
/// `batch.failed_at`. Nothing ran.
fn failed_at(mut r: CliResponse, k: usize) -> CliResponse {
    if let Ok(mut v) = serde_json::from_str::<Value>(&r.body) {
        if let Some(e) = v.get_mut("error").and_then(Value::as_object_mut) {
            if let Some(Value::String(h)) = e.get_mut("hint") {
                *h = format!("batch call {k}: {h}");
            }
            e.insert("failedAt".into(), json!(k));
            r.body = v.to_string();
        }
    }
    r
}

/// Most argv words a blob tool call may carry.
const MAX_TOOL_ARGV: usize = 300;

fn tool_argv(c: &Call) -> Result<Vec<String>, VerbError> {
    match c.input.body.get("argv") {
        Some(Value::Array(a)) if !a.is_empty() && a.len() <= MAX_TOOL_ARGV => a
            .iter()
            .map(|v| v.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| VerbError::Response(routes::bad("argv must be a list of strings"))),
        _ => Err(VerbError::Response(routes::bad(format!("argv is required: the verb and its flags (at most {MAX_TOOL_ARGV} words)")))),
    }
}

/// `--mention X` / `--mention=X` → the pid `X` names (`routes::any_pid`).
pub(super) fn mention_pids(argv: Vec<String>, c: &Call) -> Result<Vec<String>, VerbError> {
    let mut out = Vec::with_capacity(argv.len());
    let mut it = argv.into_iter();
    while let Some(a) = it.next() {
        if a == "--" {
            out.push(a);
            out.extend(it);
            break;
        }
        if a == "--mention" {
            out.push(a);
            if let Some(v) = it.next() {
                out.push(routes::any_pid(&v, c.caller).map_err(VerbError::Response)?);
            }
        } else if let Some(v) = a.strip_prefix("--mention=") {
            out.push(format!("--mention={}", routes::any_pid(v, c.caller).map_err(VerbError::Response)?));
        } else {
            out.push(a);
        }
    }
    Ok(out)
}

/// Run one `run_tool` verb and shape its answer. A version whose index
/// isn't recorded yet is waited for once ([`super::indexer::wait_ready`]).
#[cfg(test)]
pub(super) fn run_blob_tool(
    s: &BlobSession,
    conn: ConnId,
    key: &DocKey,
    argv: &[String],
    opts: &ToolOptions,
) -> Result<Value, VerbError> {
    run_and_tell(s, key, argv, None, false, || s.run_tool(conn, argv, opts))
}

/// Run a verb (`run`: one call, or a batch) and shape its answer: a version
/// whose index isn't recorded yet is waited for once, and a version it made
/// is told to every client with who made it (`by`, their pid). With `line`
/// (a drawing's edit in text), the change's one line ([`made_line`]) ends
/// stdout.
fn run_and_tell(
    s: &BlobSession,
    key: &DocKey,
    argv: &[String],
    by: Option<&str>,
    line: bool,
    mut run: impl FnMut() -> Result<ToolOutput, ToolRunError>,
) -> Result<Value, VerbError> {
    let mut waited = false;
    loop {
        match run() {
            Ok(out) => {
                // A verb that made a version (a drawing's edit): every
                // client is told, as for a write (the kit has no event),
                // with who made it.
                if let Some(v) = out.version_made() {
                    match by {
                        Some(by) => super::versions::announce_by(key, v, by),
                        None => super::versions::announce(key, v),
                    }
                }
                let made = if line { made_line(&out) } else { None };
                let mut v = tool_json(out);
                if let (Some(made), Some(Value::String(text))) = (made, v.get_mut("stdout")) {
                    if !text.is_empty() && !text.ends_with('\n') {
                        text.push('\n');
                    }
                    text.push_str(&made);
                    text.push('\n');
                }
                return Ok(v);
            }
            Err(ToolRunError::Tool(e)) => return Ok(tool_refusal_json(argv, &e.report())),
            Err(ToolRunError::Session(SessionError::IndexPending { version, .. })) if !waited => {
                waited = true;
                super::indexer::wait_ready(s, key, version, super::indexer::VERB_WAIT);
            }
            Err(ToolRunError::Session(e)) => return Err(VerbError::Session(e)),
        }
    }
}

/// A kit report as JSON (`id, exit, message, next, rule, details, step`).
pub(super) fn report_value(r: &k2_mpc_base::errors::ErrorReport) -> Value {
    serde_json::from_str(&r.to_json()).unwrap_or_else(|_| json!({ "id": r.id(), "message": r.message() }))
}

/// A tool's answer: stdout (its JSON with `--json`), the summary line,
/// the fence and warnings for stderr, and the refusal of an exit-4 read
/// (`MPC-E172`: some addresses named nothing; the rest are still listed).
pub(super) fn tool_json(out: ToolOutput) -> Value {
    let mut stderr = out.stderr_summary.clone();
    let refusal = out.refusal.as_ref().map(|r| {
        stderr.push_str(&format!("\n{} ({}). {}", r.message(), r.id(), r.next()));
        report_value(r)
    });
    let fence = out.fence.as_ref().map(|f| {
        json!({ "begin": f.begin(routes::FENCE_PREFIX, routes::pid_label), "end": f.end(routes::FENCE_PREFIX), "nonce": f.nonce })
    });
    let notes = if out.warnings.is_empty() { Value::Null } else { Value::String(out.warnings.lines().join("\n")) };
    let mut v = json!({
        "exit": out.exit,
        "stderr": stderr,
        "version": out.version,
        "fence": fence,
        "notes": notes,
        "refusal": refusal,
    });
    // The call's result as data (`mpc.result/1`), when it was asked for.
    if let Some(r) = out.result() {
        v["result"] = serde_json::from_str(&r.to_json()).unwrap_or(Value::Null);
    }
    match String::from_utf8(out.stdout) {
        Ok(text) => v["stdout"] = Value::String(text),
        Err(e) => {
            v["stdout"] = Value::Null;
            v["stdoutB64"] = json!(routes::b64(e.as_bytes()));
        }
    }
    v
}

/// A verb the kit refused as given (a usage error, an address): its exit,
/// the report, and a stderr line with the id and what to do next.
pub(super) fn tool_refusal_json(argv: &[String], r: &k2_mpc_base::errors::ErrorReport) -> Value {
    let verb = argv.first().map(String::as_str).unwrap_or("tool");
    json!({
        "exit": r.exit(),
        "stdout": "",
        "stderr": format!("{CLI_NAME} doc {verb}: {} ({}). {}", r.message(), r.id(), r.next()),
        "error": report_value(r),
    })
}

/// Where the current version's index stands, for `status`.
pub(super) fn index_status_json(st: Option<&IndexStatus>) -> Value {
    match st {
        None => Value::Null,
        Some(IndexStatus::NoIndexer) => json!({ "state": "none" }),
        Some(IndexStatus::Ready { version, nodes }) => json!({ "state": "ready", "version": version, "nodes": nodes }),
        Some(IndexStatus::Pending { version, running }) => json!({ "state": "pending", "version": version, "running": running }),
        Some(IndexStatus::NotIndexed { version, why }) => json!({ "state": "not_indexed", "version": version, "why": why.to_string() }),
        Some(other) => json!({ "state": "other", "detail": format!("{other:?}") }),
    }
}

/// `{key: {name, kind, visible}}` for the node keys a roster names (its
/// regions that are keys, its node claims), from `node_labels`; `null`
/// when the index can't be read now (pending, none).
fn node_labels_json(s: &BlobSession, conn: ConnId, roster: &[k2_mpc_base::session::RosterEntry]) -> Value {
    let mut keys: Vec<NodeKey> = Vec::new();
    for e in roster {
        if let Some(k) = e.region.as_deref().and_then(NodeKey::parse) {
            keys.push(k);
        }
        for c in &e.claims {
            if let ClaimSpan::Nodes { keys: ks } = &c.span {
                keys.extend(ks.iter().cloned());
            }
        }
    }
    keys.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    keys.dedup();
    if keys.is_empty() {
        return json!({});
    }
    match s.node_labels(conn, &keys) {
        Ok(labels) => {
            let mut m = serde_json::Map::new();
            for (k, l) in keys.iter().zip(labels) {
                m.insert(
                    k.as_str().to_string(),
                    l.map_or(Value::Null, |l| json!({ "name": l.name, "kind": l.kind, "visible": l.visible })),
                );
            }
            Value::Object(m)
        }
        Err(_) => Value::Null,
    }
}

/// A write's or restore's answer, with the pending approval when an agent
/// made it on a person's behalf.
fn on_behalf_reply(
    s: &BlobSession,
    c: &Call,
    conn: k2_mpc_base::session::ConnId,
    mut v: Value,
    new_version: Option<VersionId>,
) -> Result<CliResponse, VerbError> {
    if let Some(person) = c.on_behalf {
        v["onBehalfOf"] = json!(person);
        if let Some(a) = new_version.map(|nv| s.approval(conn, nv)).transpose()?.flatten() {
            v["approval"] = routes::approval_json(&a);
        }
    }
    Ok(ok0(c.target, v))
}

/// `approve` / `decline`: the record, and on a decline the way back
/// (nothing is restored for the person: blobs don't merge).
fn approval_reply(v: VersionId, approval: Value, state: ApprovalState, restore_to: Option<VersionId>, later: &[VersionId]) -> Value {
    let mut out = json!({ "change": v, "approval": approval });
    if state == ApprovalState::Declined {
        out["restoreTo"] = json!(restore_to);
        out["later"] = json!(later);
        out["hint"] = json!(match (restore_to, later.is_empty()) {
            (Some(r), true) => format!("declined; to undo it: {CLI_NAME} doc restore --version {r}"),
            (Some(r), false) => format!(
                "declined; to undo it: {CLI_NAME} doc restore --version {r} (versions {} came after it and would be replaced too)",
                later.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")
            ),
            (None, _) => "declined; there is no earlier version to restore".to_string(),
        });
    }
    out
}

/// `lease`: `action` acquire (default) | renew | release | break, `ttlSecs`.
/// Release without holding it and break with nobody holding it exit 1 (the
/// kit's registry).
fn lease(s: &Arc<BlobSession>, c: &Call) -> Result<CliResponse, VerbError> {
    let t = c.target;
    let ttl_ms = match c.input.u64("ttlSecs").map_err(VerbError::Response)? {
        Some(0) => return Err(VerbError::Response(routes::bad("ttlSecs must be at least 1"))),
        Some(secs) => Some(secs.saturating_mul(1000)),
        None => None,
    };
    let action = c.input.str("action").map(|a| a.trim().to_ascii_lowercase()).unwrap_or_else(|| "acquire".into());
    let j = join(s, c, Stay::UntilIdle)?;
    match action.as_str() {
        "acquire" | "" => {
            let l = s.acquire_lease(j.conn, ttl_ms)?;
            Ok(ok0(t, json!({ "action": "acquire", "lease": lease_json(&l, c), "exit": exit::OK })))
        }
        "renew" => {
            let l = s.renew_lease(j.conn, ttl_ms)?;
            Ok(ok0(t, json!({ "action": "renew", "lease": lease_json(&l, c), "exit": exit::OK })))
        }
        "release" => {
            let released = s.release_lease(j.conn)?;
            Ok(ok0(t, json!({ "action": "release", "released": released, "exit": if released { exit::OK } else { exit::NO } })))
        }
        "break" => {
            let broken = s.break_lease(j.conn)?;
            Ok(ok0(
                t,
                json!({
                    "action": "break",
                    "broken": broken.as_ref().map(|l| lease_json(l, c)),
                    "exit": if broken.is_some() { exit::OK } else { exit::NO },
                }),
            ))
        }
        other => Err(VerbError::Response(routes::bad(format!("action must be acquire, renew, release or break (got {other})")))),
    }
}

/// What a `log` keeps: who set the version, for whom, since when, pending
/// approvals only.
struct LogFilter<'a> {
    by: Option<&'a str>,
    for_person: Option<&'a str>,
    since_ms: Option<u64>,
    pending: bool,
}

impl LogFilter<'_> {
    fn keeps(&self, author: &str, on_behalf_of: Option<&str>, at_ms: u64, approval: Option<ApprovalState>) -> bool {
        self.by.is_none_or(|b| author == b)
            && self.for_person.is_none_or(|p| on_behalf_of == Some(p))
            && self.since_ms.is_none_or(|s| at_ms >= s)
            && (!self.pending || approval == Some(ApprovalState::Pending))
    }
}

/// The entries a `log` shows: newest first, filtered, at most `n`.
fn log_rows(all: Vec<BlobLogEntry>, f: &LogFilter, n: Option<u64>) -> Vec<BlobLogEntry> {
    all.into_iter()
        .rev()
        .filter(|e| f.keeps(&e.author, e.on_behalf_of.as_deref(), e.at_ms, e.approval))
        .take(n.map_or(usize::MAX, |n| n as usize))
        .collect()
}

/// A path as the doc's workspace names it (else its file name).
fn copy_rel(t: &Target, p: &Path) -> String {
    p.strip_prefix(&t.root)
        .ok()
        .map(|r| r.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect::<Vec<_>>().join("/"))
        .or_else(|| p.file_name().map(|n| n.to_string_lossy().to_string()))
        .unwrap_or_default()
}

fn copy_json(t: &Target, c: &ConflictCopy) -> Value {
    json!({ "path": copy_rel(t, &c.path), "version": c.version, "kept": c.kept, "atMs": c.at_ms })
}

/// One log entry (metadata only).
fn log_json(t: &Target, e: &BlobLogEntry) -> Value {
    json!({
        "type": "version",
        "id": e.id,
        "kind": routes::lower(&e.kind),
        "reason": routes::lower(&e.kind),
        "of": e.of,
        "author": e.author,
        "authorLabel": routes::pid_label(&e.author),
        "via": e.via,
        "atMs": e.at_ms,
        "onBehalfOf": e.on_behalf_of,
        "approval": e.approval.as_ref().map(routes::lower),
        "name": e.name,
        "redacted": e.redacted,
        "size": e.size,
        "conflictCopy": e.conflict_copy.as_deref().map(|p| copy_rel(t, p)),
    })
}

fn lease_json(l: &LeaseInfo, c: &Call) -> Value {
    json!({
        "pid": l.pid,
        "name": l.name,
        "label": routes::pid_label(&l.pid),
        "acquiredMs": l.acquired_ms,
        "expiresMs": l.expires_ms,
        "auto": l.auto,
        "mine": l.pid == c.caller.pid(),
    })
}

fn write_json(w: &BlobWriteResult) -> Value {
    json!({ "version": w.version, "size": w.size, "changed": w.changed, "written": w.written })
}

/// One version (metadata only: never the bytes or the blob id).
pub fn version_json(id: VersionId, v: &BlobVersion, current: VersionId) -> Value {
    json!({
        "id": id,
        "atMs": v.at_ms,
        "reason": routes::lower(&v.reason),
        "name": v.name,
        "author": v.author,
        "authorLabel": routes::pid_label(&v.author),
        "via": v.via,
        "onBehalfOf": v.on_behalf_of,
        "size": v.size,
        "mtimeMs": v.mtime_ms,
        "restoredFrom": v.restored_from,
        "conflictCopy": v.conflict_copy,
        "redacted": v.redacted,
        "current": id == current,
    })
}

/// `blame` for a whole blob, as a person reads it.
pub fn render_blame(
    rel: &str,
    version: VersionId,
    cur: &BlobVersion,
    count: usize,
    authors: &[k2_mpc_base::session::BlobAuthor],
) -> String {
    let mut out = format!(
        "{rel} · version {version} set by {} at {} via {} ({}){}\n",
        routes::pid_label(&cur.author),
        utc(cur.at_ms),
        cur.via,
        routes::lower(&cur.reason),
        cur.restored_from.map(|v| format!(", restored from version {v}")).unwrap_or_default(),
    );
    out.push_str(&format!("{count} version{} in its history; set by:\n", if count == 1 { "" } else { "s" }));
    for a in authors {
        out.push_str(&format!(
            "  {:<32} {} version{}, last {}\n",
            routes::pid_label(&a.pid),
            a.versions,
            if a.versions == 1 { "" } else { "s" },
            utc(a.last_ms)
        ));
    }
    out
}

/// `YYYY-MM-DD HH:MM:SS` UTC.
pub(super) fn utc(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // H. Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", rem / 3600, rem / 60 % 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kit decides which verbs work on any file (`VerbSpec::tiers`):
    /// the leases are there, the text tools aren't, and K2's own names
    /// aren't the kit's.
    /// K-PAR-5 for every blob pack: each verb of `Registry::for_blob_pack`
    /// (any file, and PSD/PSB files: comments, the layer verbs, `outline`,
    /// `node`, claims by node) is a `k2 doc` verb the CLI routes, and its
    /// help names it; a drawing's own read verbs are `k2 doc cad <verb>`,
    /// in `k2 doc cad --help`.
    #[test]
    fn every_registry_verb_is_a_k2_doc_verb() {
        let cli = include_str!("../../../../cli/k2");
        let start = cli.find("\ncmd_doc() {").expect("cmd_doc in cli/k2");
        let end = cli[start..].find("# END_CLI_DOC").expect("END_CLI_DOC") + start;
        let body = &cli[start..end];
        let labels: Vec<&str> = body
            .lines()
            .filter_map(|l| l.trim_start().split_once(')').map(|(p, _)| p))
            .filter(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_lowercase() || c == '|' || c == '-'))
            .flat_map(|p| p.split('|'))
            .collect();
        let usage_start = cli.find("\n_doc_usage() {").expect("_doc_usage");
        let usage = &cli[usage_start..cli[usage_start..].find("\nEOF\n").expect("usage end") + usage_start];
        // A drawing's reads (the CAD pack's own read verbs, in the registry
        // since kit v0.22.0) are `k2 doc cad <verb>`, each a line of its help.
        let cad_start = cli.find("\n_doc_cad_usage() {").expect("_doc_cad_usage");
        let cad_usage = &cli[cad_start..cli[cad_start..].find("\nEOF\n").expect("cad usage end") + cad_start];
        let mut missing = Vec::new();
        for kind in super::super::blob_packs::BlobKind::ALL {
            let drawing = matches!(kind, super::super::blob_packs::BlobKind::Dxf | super::super::blob_packs::BlobKind::Dwg);
            for spec in super::super::blob_packs::registry_of(kind).verbs() {
                // Kit v0.23.0's tier-0 undo, redo and revert: K2 doesn't route them on
                // any-file docs yet (`KIT_VERBS_NOT_ROUTED`).
                if not_routed(spec.name) {
                    continue;
                }
                let word = spec.name.split_whitespace().next().unwrap_or(spec.name);
                let a_cad_read = drawing && labels.contains(&"cad") && cad_usage.contains(&format!("\n  {} ", spec.name));
                let routed = labels.contains(&word) || a_cad_read;
                let documented = usage.contains(&format!("k2 doc {}", spec.name))
                    || usage.contains(&format!("k2 doc {word}"))
                    || usage.contains(&format!("|{word}"))
                    || usage.contains(&format!("{word}|"))
                    || a_cad_read;
                if !routed || !documented {
                    missing.push(format!("{} ({kind:?}: routed {routed}, in help {documented})", spec.name));
                }
            }
        }
        assert!(missing.is_empty(), "registry verbs k2 doc lacks: {missing:?}");
        assert!(usage.contains("PSD/PSB files"), "help lacks the PSD/PSB section");
    }

    #[test]
    fn the_tier_0_verbs_come_from_the_kits_registry() {
        let names: Vec<&str> = registry().verbs().iter().map(|v| v.name).collect();
        for v in ["open", "leave", "cat", "who", "write", "status", "flush", "log", "show --version", "restore",
            "version --name", "mv", "blame", "lease", "lease --renew", "lease --release", "lease --break", "approve",
            "decline", "log --pending"]
        {
            assert!(names.contains(&v), "{v} is not a tier-0 verb in the kit's registry: {names:?}");
        }
        for v in ["grep", "sed -i", "claim", "replace", "diff --version", "cursor"] {
            assert!(!names.contains(&v), "{v} is a tier-0 verb now: route it in tier0.rs");
        }
        // Kit v0.23.0: undo, redo and revert are tier-0 verbs (`run_revert`);
        // K2 doesn't route them on any-file docs yet, so they stay refused.
        for v in KIT_VERBS_NOT_ROUTED {
            assert!(names.contains(v), "{v} is no longer a tier-0 verb in the kit's registry: drop it from KIT_VERBS_NOT_ROUTED");
            assert!(!offered().split(", ").any(|o| o == *v), "{v} is offered on an any-file doc: {}", offered());
        }
        for v in K2_VERBS {
            assert!(registry().get(v).is_none(), "{v} is a kit verb now: drop it from K2_VERBS");
        }
    }

    /// `k2 doc approvals` is the kit's verb since base v0.9.1: its alias of
    /// `log --pending` (P30) on any file too, so the approvals route on a
    /// tier-0 doc goes through the registry like the kit's other verbs.
    #[test]
    fn approvals_is_the_kits_alias_of_log_pending_on_tier_0() {
        let a = registry().get("approvals").expect("approvals in the kit's tier-0 registry");
        assert_eq!(a.alias_of(), Some("log --pending"));
    }

    /// K-PAR-5 for tier 0: every verb of the kit's tier-0 registry is a
    /// `k2 doc` verb the CLI routes, and its help shows it; K2's lease
    /// aliases too.
    #[test]
    fn every_tier_0_verb_is_a_k2_doc_verb() {
        let cli = include_str!("../../../../cli/k2");
        let start = cli.find("\ncmd_doc() {").expect("cmd_doc in cli/k2");
        let end = cli[start..].find("# END_CLI_DOC").expect("END_CLI_DOC") + start;
        let body = &cli[start..end];
        let labels: Vec<&str> = body
            .lines()
            .filter_map(|l| l.trim_start().split_once(')').map(|(p, _)| p))
            .filter(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_lowercase() || c == '|' || c == '-'))
            .flat_map(|p| p.split('|'))
            .collect();
        let usage_start = cli.find("\n_doc_usage() {").expect("_doc_usage");
        let usage = &cli[usage_start..cli[usage_start..].find("\nEOF\n").expect("usage end") + usage_start];
        let mut missing = Vec::new();
        for name in registry().verbs().iter().map(|v| v.name).chain(["lock", "unlock"]) {
            let word = name.split_whitespace().next().unwrap_or(name);
            let routed = labels.contains(&word);
            let documented = usage.contains(&format!("k2 doc {word}")) || usage.contains(&format!("|{word}")) || usage.contains(&format!("{word}|")) || usage.contains(&format!(" {word} "));
            if !routed || !documented {
                missing.push(format!("{name} (routed {routed}, in help {documented})"));
            }
        }
        assert!(missing.is_empty(), "tier-0 verbs k2 doc lacks: {missing:?}");
        assert!(usage.contains("Any-file docs (tier 0"), "help lacks the tier-0 section");
    }

    #[test]
    fn log_filters_by_author_person_time_and_pending() {
        let all = LogFilter { by: None, for_person: None, since_ms: None, pending: false };
        assert!(all.keeps("kit:import", None, 10, None));
        let by = LogFilter { by: Some("agent:a"), ..all };
        assert!(by.keeps("agent:a", None, 1, None) && !by.keeps("person:owner", None, 1, None));
        let behalf = LogFilter { for_person: Some("person:owner"), ..all };
        assert!(behalf.keeps("agent:a", Some("person:owner"), 1, None) && !behalf.keeps("agent:a", None, 1, None));
        let since = LogFilter { since_ms: Some(25), ..all };
        assert!(since.keeps("x", None, 25, None) && !since.keeps("x", None, 24, None));
        let pending = LogFilter { pending: true, ..all };
        assert!(pending.keeps("agent:a", Some("person:owner"), 1, Some(ApprovalState::Pending)));
        assert!(!pending.keeps("agent:a", Some("person:owner"), 1, Some(ApprovalState::Approved)));
        assert!(!pending.keeps("person:owner", None, 1, None));
    }

    #[test]
    fn utc_dates_are_civil() {
        assert_eq!(utc(0), "1970-01-01 00:00:00");
        assert_eq!(utc(1_793_093_400_000), "2026-10-27 09:30:00");
    }

    #[test]
    fn a_version_carries_metadata_never_the_blob_id() {
        let v = BlobVersion::new(
            k2_mpc_base::blob::BlobId::from_slice(&[7u8; 32]).expect("id"),
            3,
            1,
            "person:owner",
            "Owner",
            "cli",
            k2_mpc_base::store::BlobReason::Write,
        );
        let j = version_json(5, &v, 5);
        assert_eq!(j["current"], true);
        assert_eq!(j["reason"], "write");
        assert!(j.get("blob").is_none(), "{j}");
        assert!(!j.to_string().contains(&"07".repeat(32)), "the keyed id leaked: {j}");
    }

    #[test]
    fn a_decline_says_how_to_restore_and_what_else_it_replaces() {
        let r = approval_reply(7, json!({}), ApprovalState::Declined, Some(6), &[8, 9]);
        assert_eq!(r["restoreTo"], 6);
        assert!(r["hint"].as_str().expect("hint").contains("restore --version 6 (versions 8, 9 came after it"), "{r}");
        assert_eq!(
            approval_reply(7, json!({}), ApprovalState::Declined, Some(6), &[])["hint"],
            format!("declined; to undo it: {} doc restore --version 6", k2_core::brand::CLI_NAME)
        );
        assert!(approval_reply(7, json!({}), ApprovalState::Approved, Some(6), &[]).get("hint").is_none());
    }
}
