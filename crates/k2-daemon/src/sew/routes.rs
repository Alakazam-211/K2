//! `/cli/sew/*` — the Sew server on this box (S29 §20, re-gated per
//! plan-sew-s30-s32 K19).
//!
//! Who may do what:
//! - **Reads** (`status`, `preflight`, `backups`, `job`): any credential
//!   except app passes / API keys (`Who::Wrong`).
//! - **Manage Sew** (enable, disable, uninstall, upgrade, rollback, backup
//!   run, restore, doctor, rotate-master start): the owner token, an
//!   Owner/Admin Connect login, or an agent passport whose workspace has
//!   "Manage Sew" (`chat_manage`) on. A K2 shell tab counts as agent-level
//!   here (plan S30 amend 1): it needs the switch too. Turning the switch on
//!   is `/cli/agent-access/set` (Owner/Admin), never an agent verb.
//! - **Person-only** (purge, the launch key `recovery-key`, `rotate-master
//!   drop-prev`): a person AND a fresh vault confirm bound to this install.
//!   Purge and the launch key are the owner's (token or Owner login; the
//!   launch key since 0.46.8, voice rooms PRD v1.9 §2.7); drop-prev also
//!   takes an Admin login (K2's lean, [`PersonFloor`]). The confirm is bound
//!   to this install (`confirmToken` from `/cli/vault/confirm/finish`, action
//!   `sew-purge` / `sew-recovery-key` / `sew-drop-prev`, `secretId` = the
//!   install id or `none`). Never a passport, even with Manage Sew on. On
//!   boxes where agents have root this is evidence, not prevention (KM13
//!   §19a).
//!
//! Voice (K13, `/cli/sew/media/*`) and Sew's own users on a standalone
//! install (`/cli/sew/users*`) sit behind the same Manage Sew gate. A
//! setup link is returned to the caller only, never logged.
//!
//! Route floors (Connect logins) live in `route_policy::ROUTES`; every
//! mutation is POST-only (405 on GET before auth).

use std::collections::HashMap;
use std::path::PathBuf;

use k2_core::connect_users::Role;
use serde_json::{json, Value};

use super::supervisor::{self as sup, no, Env, Fail, R};
use crate::cli_response::CliResponse;
use k2_core::{cli_name, product_name};
pub use crate::compute_routes::Who;

pub const MAX_BODY: usize = 64 * 1024;

pub const ROUTES: &[&str] = &[
    "/cli/sew/backups",
    "/cli/sew/job",
    "/cli/sew/media/install",
    "/cli/sew/meet/bind",
    "/cli/sew/meet/unbind",
    "/cli/sew/media/preflight",
    "/cli/sew/media/probe",
    "/cli/sew/media/rebind",
    "/cli/sew/media/renew",
    "/cli/sew/media/tier",
    "/cli/sew/media/uninstall",
    "/cli/sew/media/url",
    "/cli/sew/preflight",
    "/cli/sew/server/adopt",
    "/cli/sew/server/backup",
    "/cli/sew/server/config",
    "/cli/sew/server/disable",
    "/cli/sew/server/doctor",
    "/cli/sew/server/reconfigure",
    "/cli/sew/server/restart",
    "/cli/sew/server/enable",
    "/cli/sew/server/recovery-key",
    "/cli/sew/server/restore",
    "/cli/sew/server/rollback",
    "/cli/sew/server/rotate-master",
    "/cli/sew/server/uninstall",
    "/cli/sew/server/upgrade",
    "/cli/sew/status",
    "/cli/sew/users",
    "/cli/sew/users/invite",
    "/cli/sew/users/owner",
    "/cli/sew/users/reactivate",
    "/cli/sew/users/reset",
    "/cli/sew/users/revoke",
    "/cli/sew/users/role",
];

pub const POST_ROUTES: &[&str] = &[
    "/cli/sew/media/install",
    "/cli/sew/meet/bind",
    "/cli/sew/meet/unbind",
    "/cli/sew/media/probe",
    "/cli/sew/media/rebind",
    "/cli/sew/media/renew",
    "/cli/sew/media/tier",
    "/cli/sew/media/uninstall",
    "/cli/sew/media/url",
    "/cli/sew/server/adopt",
    "/cli/sew/server/backup",
    "/cli/sew/server/config",
    "/cli/sew/server/disable",
    "/cli/sew/server/doctor",
    "/cli/sew/server/reconfigure",
    "/cli/sew/server/restart",
    "/cli/sew/server/enable",
    "/cli/sew/server/recovery-key",
    "/cli/sew/server/restore",
    "/cli/sew/server/rollback",
    "/cli/sew/server/rotate-master",
    "/cli/sew/server/uninstall",
    "/cli/sew/server/upgrade",
    "/cli/sew/users/invite",
    "/cli/sew/users/owner",
    "/cli/sew/users/reactivate",
    "/cli/sew/users/reset",
    "/cli/sew/users/revoke",
    "/cli/sew/users/role",
];

/// Vault confirm actions (`vault_routes::CONFIRM_ACTIONS`).
pub const CONFIRM_PURGE: &str = "sew-purge";
pub const CONFIRM_RECOVERY: &str = "sew-recovery-key";
pub const CONFIRM_DROP_PREV: &str = "sew-drop-prev";
/// item 12 (0.46.5): upgrading FROM a binary K2 doesn't know, accepted by
/// its exact sha256 (`secretId` = `<install id>:<sha256>`).
pub const CONFIRM_ACCEPT_BINARY: &str = "sew-accept-binary";

/// The id an accept-binary confirm is bound to: this install and that sha.
pub fn accept_binary_secret_id(sha: &str) -> String {
    format!("{}:{sha}", confirm_secret_id())
}

pub fn is_route(p: &str) -> bool {
    ROUTES.contains(&p) || super::s32::is_route(p) || super::home::is_route(p) || super::recording::is_route(p) || super::recording_settings::is_route(p)
}

pub fn is_post_route(p: &str) -> bool {
    POST_ROUTES.contains(&p) || super::s32::is_post_route(p) || super::home::is_post_route(p) || super::recording::is_post_route(p) || super::recording_settings::is_post_route(p)
}

// ── responses ────────────────────────────────────────────────────────────

fn status_line(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        202 => "202 Accepted",
        400 => "400 Bad Request",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        409 => "409 Conflict",
        413 => "413 Payload Too Large",
        429 => "429 Too Many Requests",
        502 => "502 Bad Gateway",
        503 => "503 Service Unavailable",
        _ => "500 Internal Server Error",
    }
}

pub fn refusal(f: &Fail) -> CliResponse {
    let mut err = json!({"code": f.code, "hint": f.hint});
    if let Some(Value::Object(m)) = &f.extra {
        for (k, v) in m {
            err[k] = v.clone();
        }
    }
    CliResponse { status: status_line(f.status), content_type: "application/json", body: json!({"ok": false, "error": err}).to_string() }
}

fn ok(v: Value) -> CliResponse {
    CliResponse { status: "200 OK", content_type: "application/json", body: v.to_string() }
}

pub fn too_large() -> CliResponse {
    refusal(&no("bad_request", 413, format!("request bodies here are at most {} KiB", MAX_BODY / 1024)))
}

// ── gates ────────────────────────────────────────────────────────────────

fn need_credential(who: &Who) -> R<()> {
    match who {
        Who::Invalid => Err(no("forbidden", 403, "invalid or missing token")),
        Who::Wrong => Err(no("wrong_credential", 403, "App passes, API keys and API sessions can't manage chat and voice")),
        _ => Ok(()),
    }
}

fn owner_only() -> Fail {
    no(
        "owner_only",
        403,
        "only the server's owner or an admin can do this (or an agent whose workspace has \"Manage chat and voice\" on)",
    )
}

/// The Manage Sew gate (CM): owner / admin, or a passport whose workspace
/// has `chat_manage` on.
pub fn need_manage(who: &Who) -> R<()> {
    need_credential(who)?;
    match who {
        Who::Owner | Who::Login { role: Role::Owner | Role::Admin, .. } => Ok(()),
        Who::Login { .. } => Err(owner_only()),
        Who::Agent { project_id, .. } | Who::Shell { project_id, .. } => {
            if k2_core::workspace::settings::agents_can_manage_chat(project_id) {
                Ok(())
            } else {
                Err(no(
                    "chat_manage_off",
                    403,
                    concat!("\"Manage chat and voice\" is off for this workspace: ask your owner or an admin to run \
                     ", cli_name!(), " agent access set <workspace> chat_manage on"),
                ))
            }
        }
        _ => Err(owner_only()),
    }
}

/// Who may do a person-only step besides needing a confirm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonFloor {
    /// The owner token or an Owner Connect login (purge; the launch key
    /// since 0.46.8, voice rooms PRD v1.9 §2.7).
    Owner,
    /// The owner, or an Owner/Admin Connect login (`drop-prev`). K2's lean
    /// on Rosson's open question (2026-10-15): "Connect owners/admins manage
    /// the Sew install", and the confirm still proves a person; purge and
    /// the launch key stay the owner's.
    Admin,
}

/// How a step passed [`need_person_role`]: the person's role, no confirm.
pub const BY_ROLE: &str = "person-role";

/// Person-only by role (0.47.0, Rosson 12-05): `floor`, never an agent or a
/// terminal's passport, and no confirm. The recording settings, the
/// recorder and Space governance take only this. Returns [`BY_ROLE`].
pub fn need_person_role(who: &Who, floor: PersonFloor) -> R<String> {
    need_credential(who)?;
    if who.passport().is_some() {
        return Err(no(
            "person_only",
            403,
            concat!("a person does this, never an agent or a ", product_name!(), " terminal (Manage chat and voice does not cover it): Settings → Cores → Chat / Voice, or \
             ", cli_name!(), " hostchat from a terminal outside ", product_name!()),
        ));
    }
    match floor {
        PersonFloor::Owner if !who.is_owner() => Err(no("owner_only", 403, "only the server's owner does this")),
        PersonFloor::Admin if !who.is_admin() => Err(no("owner_only", 403, "only the server's owner or an admin does this")),
        _ => Ok(BY_ROLE.to_string()),
    }
}

/// Person-only: `floor` AND a fresh confirm for `action` on this install,
/// with the person's own sign-in password (or Touch ID / Windows Hello on
/// their own computer), never the vault password. Returns the confirm
/// method (audit).
pub fn need_person(who: &Who, body: &Value, action: &str, secret_id: &str, floor: PersonFloor) -> R<String> {
    need_credential(who)?;
    if who.passport().is_some() {
        return Err(no(
            "person_only",
            403,
            concat!("a person does this, never an agent or a ", product_name!(), " terminal (Manage chat and voice does not cover it): Settings → Cores → Chat / Voice, or \
             ", cli_name!(), " hostchat from a terminal outside ", product_name!()),
        ));
    }
    match floor {
        PersonFloor::Owner if !who.is_owner() => {
            return Err(no("owner_only", 403, "only the server's owner does this, with a confirm"));
        }
        PersonFloor::Admin if !who.is_admin() => {
            return Err(no("owner_only", 403, "only the server's owner or an admin does this, with a confirm"));
        }
        _ => {}
    }
    let token = body
        .get("confirmToken")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| no("owner_confirm_required", 403, "this needs a fresh confirm with your password (or Touch ID on your own computer)"))?;
    let stamp = match who {
        Who::Owner => "owner".to_string(),
        Who::Login { username, .. } => format!("connect:{username}"),
        _ => return Err(owner_only()),
    };
    let vault = vault().map_err(|e| no("vault_closed", 503, e))?;
    let proof = vault
        .confirm
        .take(token, action, Some(secret_id), &stamp)
        .map_err(|_| no("owner_confirm_required", 403, "confirm again: a confirm works once, for this install, within 60 seconds"))?;
    match proof {
        k2_vault::HumanProof::Confirmed { method } => Ok(method),
        k2_vault::HumanProof::None => Err(no("owner_confirm_required", 403, "no owner confirm")),
    }
}

/// An agent's refusal of the emergency rollback: the card's wall
/// (`sew.rollback-data-loss`), with where it would go.
pub const ROLLBACK_NEEDS_PERSON: &str = "rollback_needs_person";

/// The confirm a person's emergency rollback is bound to: this install and
/// that bundle.
pub fn rollback_secret_id(bundle: &str) -> String {
    format!("{}:{bundle}", confirm_secret_id())
}

/// `POST /cli/sew/server/rollback {acceptDataLoss: true, …}` (Rosson
/// 2026-10-28): the emergency rollback across a schema change.
/// - `plan: true`: where it would go (`{from, to, bundle, since}`), for
///   whoever may roll back (Manage Sew); nothing changes.
/// - an agent (or a K2 terminal): 403 [`ROLLBACK_NEEDS_PERSON`], whose
///   error ends with the card's Ask-with line; the owner answers there.
/// - the owner (token or Owner login) with `bundleId` (the plan's) and a
///   fresh vault confirm bound to `<install id>:<bundle>`: runs it.
fn rollback_accept_data_loss(env: &Env, who: &Who, v: &Value, req: &sup::RollbackRequest) -> R<Value> {
    if b(v, "plan") {
        need_manage(who)?;
        return sup::rollback_plan(env);
    }
    if who.passport().is_some() {
        need_manage(who)?;
        let plan = sup::rollback_plan(env).ok();
        let mut f = no(
            ROLLBACK_NEEDS_PERSON,
            403,
            concat!("nothing changed: only the owner can roll Sew back across a schema change (chat written since the upgrade \
             leaves the live chat; ", product_name!(), " backs it up first). Ask the owner on a permission card: ", cli_name!(), " permission request \
             sew.rollback-data-loss --why \"<why>\". The owner may instead run \
             ", cli_name!(), " hostchat rollback --accept-data-loss in a terminal outside ", product_name!()),
        );
        f.extra = plan.map(|p| json!({"to": p["to"], "since": p["since"], "bundle": p["bundle"]}));
        return Err(f);
    }
    let bundle = s(v, "bundleId")
        .filter(|x| k2_root_proto::sew::bundle_id_ok(x))
        .ok_or_else(|| no("bad_request", 400, "name the rollback point: bundleId from the plan (acceptDataLoss + plan: true)"))?;
    let audit = |outcome: &str| {
        crate::vault::auth_audit(sup::CONFIRM_ROLLBACK_DATA_LOSS, &who.label(), &format!("{outcome} bundle={bundle}"), "cli")
    };
    let method = match need_person(who, v, sup::CONFIRM_ROLLBACK_DATA_LOSS, &rollback_secret_id(bundle), PersonFloor::Owner) {
        Ok(m) => m,
        Err(f) => {
            audit(&format!("refused {}", f.code));
            return Err(f);
        }
    };
    audit(&format!("confirmed via {method}"));
    let mut r = sup::rollback_accept_data_loss(env, req, bundle)?;
    r["confirmedBy"] = json!(method);
    Ok(r)
}

fn vault() -> Result<std::sync::Arc<k2_vault::LocalVault>, String> {
    #[cfg(test)]
    return Ok(crate::vault::ensure_test_vault());
    #[cfg(not(test))]
    crate::vault::get().map_err(|e| format!("the vault isn't open ({}): {}", e.code, e.hint))
}

/// The audit event `k2 hostchat adopt` writes (adopted or refused).
pub const ADOPT_AUDIT: &str = "sew-adopt";

/// The id a person confirm is bound to.
pub fn confirm_secret_id() -> String {
    super::store::load().and_then(|r| r.install_id).unwrap_or_else(|| "none".into())
}

// ── bodies ───────────────────────────────────────────────────────────────

fn json_body(body: &[u8]) -> R<Value> {
    if body.is_empty() {
        return Ok(json!({}));
    }
    let v: Value = serde_json::from_slice(body).map_err(|e| no("bad_request", 400, format!("invalid JSON body: {e}")))?;
    if !v.is_object() {
        return Err(no("bad_request", 400, "expected a JSON object"));
    }
    Ok(v)
}

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str).map(str::trim).filter(|x| !x.is_empty())
}

fn b(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}

fn abs_path(v: &Value, k: &str) -> R<Option<PathBuf>> {
    match s(v, k) {
        None => Ok(None),
        Some(p) if p.starts_with('/') && !p.split('/').any(|seg| seg == "..") => Ok(Some(PathBuf::from(p))),
        Some(_) => Err(no("bad_request", 400, format!("{k} must be an absolute path"))),
    }
}

/// `{publicUrl?, nodeIp?, mediaTarballPath? | tarballPath?}`.
fn voice_request(v: &Value) -> R<super::voice::InstallRequest> {
    Ok(super::voice::InstallRequest {
        public_url: s(v, "publicUrl").map(str::to_string),
        node_ip: s(v, "nodeIp").map(str::to_string),
        tarball_path: match abs_path(v, "mediaTarballPath")? {
            Some(p) => Some(p),
            None => abs_path(v, "tarballPath")?,
        },
    })
}

/// Begin the voice install; run it on a thread (`background`) or inline.
fn voice_install(env: Env<'static>, req: &super::voice::InstallRequest, background: bool) -> R<Value> {
    let latch = match super::voice::install_begin(&env, req) {
        Ok(l) => l,
        Err(f) => {
            // Recorded, so `k2 hostchat enable --voice` (which polls
            // status) sees why voice did not start.
            super::voice::record_failure(&env, &f);
            return Err(f);
        }
    };
    if background {
        let req = req.clone();
        std::thread::Builder::new()
            .name("sew-voice".into())
            .spawn(move || {
                let _l = latch;
                if let Err(f) = super::voice::install_machine(&env, &req) {
                    k2_core::log_debug!("[sew] voice install: {}", f.code);
                }
                // front443: a passthrough install adds the TURN route.
                crate::front443::rebuild();
            })
            .map_err(|e| no("spawn", 500, e.to_string()))?;
        return Ok(json!({"ok": true, "voice": "installing", "hint": "poll GET /cli/sew/status (voice.progress)"}));
    }
    let r = super::voice::install_machine(&env, req);
    drop(latch);
    crate::front443::rebuild();
    r
}

// ── entry ────────────────────────────────────────────────────────────────

/// Route a Sew request (blocking). Machines run on a background thread.
pub fn handle(path: &str, who: Who, body: &[u8], params: &HashMap<String, String>) -> CliResponse {
    handle_env(sup::live(), path, &who, body, params, true)
}

/// [`handle`] over any environment. `background = false` runs the enable /
/// upgrade machines inline (tests).
pub fn handle_env(env: Env<'static>, path: &str, who: &Who, body: &[u8], params: &HashMap<String, String>, background: bool) -> CliResponse {
    match route(env, path, who, body, params, background) {
        Ok(v) => ok(v),
        Err(f) => refusal(&f),
    }
}

fn route(env: Env<'static>, path: &str, who: &Who, body: &[u8], params: &HashMap<String, String>, background: bool) -> R<Value> {
    match path {
        "/cli/sew/status" => {
            need_credential(who)?;
            let mut v = sup::status(&env, params.get("health").is_some_and(|h| h == "1" || h == "true"));
            // S32 (K26): `you`, owner, target, mirror, backup.ship.
            super::s32::decorate_status(&env, &mut v, who);
            // 0.46.11 K-a: the recorder (K2's record; no helper call).
            v["recording"] = super::recording::status_brief(&env);
            Ok(v)
        }
        "/cli/sew/preflight" => {
            need_credential(who)?;
            sup::need_released(&env)?;
            let req = sup::EnableRequest {
                tarball_path: params.get("tarballPath").filter(|p| p.starts_with('/')).map(PathBuf::from),
                recovery_key_file: None,
                ..Default::default()
            };
            let checks = sup::preflight(&env, &req);
            let ready = !checks.iter().any(|c| c["status"] == "fail");
            Ok(json!({"ok": true, "ready": ready, "checks": checks}))
        }
        "/cli/sew/backups" => {
            need_credential(who)?;
            sup::backups(&env)
        }
        "/cli/sew/job" => {
            need_credential(who)?;
            sup::job(&env, params.get("id").map(String::as_str).unwrap_or(""))
        }
        "/cli/sew/server/enable" => {
            need_manage(who)?;
            sup::need_released(&env)?;
            let v = json_body(body)?;
            let provider = match s(&v, "identity") {
                None | Some("k2") => None,
                Some("standalone") => Some(k2_root_proto::sew::PROVIDER_STANDALONE.to_string()),
                Some(_) => return Err(no("bad_request", 400, "identity is k2 or standalone")),
            };
            let voice = match v.get("voice") {
                None | Some(Value::Null) => None,
                Some(o) if o.is_object() => Some(voice_request(o)?),
                Some(_) => return Err(no("bad_request", 400, "voice is an object {publicUrl?, nodeIp?, mediaTarballPath?}")),
            };
            if let Some(vr) = &voice {
                super::voice::check_request(&env, vr)?;
            }
            let req = sup::EnableRequest {
                tarball_path: abs_path(&v, "tarballPath")?,
                recovery_key_file: abs_path(&v, "recoveryKeyFile")?,
                provider,
                voice,
                ..Default::default()
            };
            let with_voice = req.voice.is_some();
            match sup::enable_begin(&env, &req)? {
                Err(done) if with_voice => {
                    // Chat already runs: only the voice step is left.
                    let vr = req.voice.clone().unwrap_or_default();
                    let mut r = voice_install(env, &vr, background)?;
                    r["chat"] = done;
                    Ok(r)
                }
                Err(done) => Ok(done),
                Ok(latch) if background => {
                    std::thread::Builder::new()
                        .name("sew-enable".into())
                        .spawn(move || {
                            let r = sup::enable_machine(&env, &req);
                            drop(latch);
                            match r {
                                Err(e) => k2_core::log_debug!("[sew] enable: {e}"),
                                Ok(()) => {
                                    if let Some(vr) = &req.voice {
                                        if let Err(f) = voice_install(env, vr, false) {
                                            k2_core::log_debug!("[sew] voice: {}", f.code);
                                        }
                                    }
                                }
                            }
                        })
                        .map_err(|e| no("spawn", 500, e.to_string()))?;
                    Ok(json!({"ok": true, "state": "installing", "voice": with_voice, "hint": concat!("poll GET /cli/sew/status (", cli_name!(), " hostchat status)")}))
                }
                Ok(latch) => {
                    let r = sup::enable_machine(&env, &req);
                    drop(latch);
                    match r {
                        Ok(()) => match &req.voice {
                            Some(vr) => {
                                let mut out = voice_install(env, vr, false)?;
                                out["state"] = json!("running");
                                Ok(out)
                            }
                            None => Ok(json!({"ok": true, "state": "running"})),
                        },
                        Err(e) => Err(no("enable_failed", 500, e)),
                    }
                }
            }
        }
        "/cli/sew/server/config" => {
            need_manage(who)?;
            let v = json_body(body)?;
            if v.get("setupUrl").is_some() {
                return Err(no(
                    "bad_request",
                    400,
                    "Sew builds setup links as <publicUrl>/setup: set publicUrl (https://<host>) instead of setupUrl",
                ));
            }
            let u = s(&v, "publicUrl").ok_or_else(|| no("bad_request", 400, "name publicUrl (https://<host>)"))?;
            sup::server_config(&env, u)
        }
        "/cli/sew/media/preflight" => {
            need_credential(who)?;
            sup::need_released(&env)?;
            let checks = super::voice::preflight(&env);
            let ready = !checks.iter().any(|c| c["status"] == "fail");
            Ok(json!({"ok": true, "ready": ready, "checks": checks}))
        }
        "/cli/sew/media/install" => {
            need_manage(who)?;
            sup::need_released(&env)?;
            let v = json_body(body)?;
            let req = voice_request(&v)?;
            voice_install(env, &req, background)
        }
        "/cli/sew/media/url" => {
            need_manage(who)?;
            let v = json_body(body)?;
            let url = s(&v, "publicUrl").ok_or_else(|| no("bad_request", 400, "name the voice URL (publicUrl, wss://<host>)"))?;
            super::voice::set_url(&env, url)
        }
        "/cli/sew/media/renew" => {
            need_manage(who)?;
            super::voice::renew(&env, true)
        }
        "/cli/sew/media/tier" => {
            // 0.46.8 (voice rooms S9a): tunnel | direct. Moving restarts
            // sew-media (calls in progress drop).
            need_manage(who)?;
            let v = json_body(body)?;
            let t = s(&v, "tier").ok_or_else(|| no("bad_request", 400, "name the tier: tunnel or direct"))?;
            super::voice::set_tier_named(&env, t)
        }
        "/cli/sew/media/rebind" => {
            // Sew 11-05: a tunnel box installed before Sew 0.7.4 keeps its
            // engine on every IPv6 address until this reconfigure (the
            // upgrade runs it too). Restarts sew-media.
            need_manage(who)?;
            super::voice_tunnel::rebind(&env)
        }
        "/cli/sew/media/probe" => {
            need_manage(who)?;
            let v = json_body(body)?;
            let r = |k: &str| match s(&v, k) {
                Some("ok") => Ok(true),
                Some("fail") => Ok(false),
                _ => Err(no("bad_request", 400, format!("{k} is ok or fail"))),
            };
            super::voice::probe_record(&env, r("udp")?, r("tcp")?, r("turnTls")?)
        }
        "/cli/sew/media/uninstall" => {
            need_manage(who)?;
            // Sew's own question, asked by the client (0.46.3): live calls
            // end. Nothing runs without `confirm: true`.
            let v = json_body(body)?;
            if !b(&v, "confirm") {
                return Err(no(
                    "confirm_required",
                    409,
                    concat!("Uninstall voice? Live calls end. Send {\"confirm\": true} (", cli_name!(), " hostchat media uninstall --yes)"),
                ));
            }
            super::voice::uninstall(&env)
        }
        "/cli/sew/meet/bind" => {
            need_manage(who)?;
            let v = json_body(body)?;
            super::meet::bind(&env, s(&v, "app").unwrap_or(""))
        }
        "/cli/sew/meet/unbind" => {
            need_manage(who)?;
            super::meet::unbind(&env)
        }
        "/cli/sew/users" => {
            need_manage(who)?;
            super::users::list(&env)
        }
        "/cli/sew/users/owner" | "/cli/sew/users/invite" | "/cli/sew/users/reset" | "/cli/sew/users/revoke"
        | "/cli/sew/users/reactivate" | "/cli/sew/users/role" => {
            need_manage(who)?;
            let v = json_body(body)?;
            let user = s(&v, "user").ok_or_else(|| no("bad_request", 400, "name the user (user: a username, a name or an email)"))?;
            match path {
                "/cli/sew/users/owner" => super::users::owner(&env, user, s(&v, "displayName")),
                "/cli/sew/users/invite" => {
                    super::users::invite(&env, user, s(&v, "displayName"), s(&v, "role").unwrap_or("member"), s(&v, "email"))
                }
                "/cli/sew/users/reset" => super::users::reset(&env, user),
                "/cli/sew/users/revoke" => super::users::revoke(&env, user),
                "/cli/sew/users/reactivate" => super::users::reactivate(&env, user),
                _ => {
                    let role = s(&v, "role").ok_or_else(|| no("bad_request", 400, "name the role (admin or member)"))?;
                    super::users::role(&env, user, role)
                }
            }
        }
        "/cli/sew/server/disable" => {
            need_manage(who)?;
            sup::disable(&env)
        }
        "/cli/sew/server/uninstall" => {
            let v = json_body(body)?;
            if b(&v, "purge") {
                // Person-only, and the hostname typed back.
                let method = need_person(who, &v, CONFIRM_PURGE, &confirm_secret_id(), PersonFloor::Owner)?;
                let host = s(&v, "confirmHostname").ok_or_else(|| no("bad_request", 400, "purge needs confirmHostname"))?;
                let mut r = sup::purge(&env, host, b(&v, "keepBackups"))?;
                r["confirmedBy"] = json!(method);
                Ok(r)
            } else {
                need_manage(who)?;
                sup::uninstall(&env, b(&v, "dropGrants"))
            }
        }
        "/cli/sew/server/upgrade" => {
            let v = json_body(body)?;
            // item 12: accepting a binary K2 doesn't know is the owner's,
            // with a fresh vault confirm bound to that exact sha; never an
            // agent (Manage Sew does not cover it). Audited either way.
            let accept_binary = match v.get("acceptBinary") {
                None | Some(Value::Null) => None,
                Some(Value::String(sha)) if k2_root_proto::sew::accept_sha_ok(sha) => Some(sha.clone()),
                Some(_) => {
                    return Err(no("bad_request", 400, "acceptBinary is the binary's sha256: 64 lowercase hex characters"));
                }
            };
            match &accept_binary {
                Some(sha) => {
                    let audit = |outcome: &str| {
                        crate::vault::auth_audit(CONFIRM_ACCEPT_BINARY, &who.label(), &format!("{outcome} sha256={sha}"), "cli")
                    };
                    match need_person(who, &v, CONFIRM_ACCEPT_BINARY, &accept_binary_secret_id(sha), PersonFloor::Owner) {
                        Ok(method) => audit(&format!("confirmed via {method}")),
                        Err(f) => {
                            audit(&format!("refused {}", f.code));
                            return Err(f);
                        }
                    }
                }
                None => need_manage(who)?,
            }
            sup::need_released(&env)?;
            let req = sup::UpgradeRequest {
                tarball_path: abs_path(&v, "tarballPath")?,
                media_tarball_path: abs_path(&v, "mediaTarballPath")?,
                dry_run: b(&v, "dryRun"),
                accept_binary: accept_binary.clone(),
            };
            let begun = sup::upgrade_begin(&env, &req);
            if let (Some(sha), Err(f)) = (&accept_binary, &begun) {
                crate::vault::auth_audit(CONFIRM_ACCEPT_BINARY, &who.label(), &format!("refused {} sha256={sha}", f.code), "cli");
            }
            match begun? {
                Err(done) => Ok(done),
                Ok((latch, from)) if background => {
                    std::thread::Builder::new()
                        .name("sew-upgrade".into())
                        .spawn(move || {
                            let _l = latch;
                            let _ = sup::upgrade_machine(&env, &req, &from);
                        })
                        .map_err(|e| no("spawn", 500, e.to_string()))?;
                    Ok(json!({"ok": true, "state": "upgrading", "hint": "poll GET /cli/sew/status (upgradeProgress)"}))
                }
                Ok((latch, from)) => {
                    let p = sup::upgrade_machine(&env, &req, &from);
                    drop(latch);
                    Ok(json!({"ok": p["result"] == "done", "upgrade": p}))
                }
            }
        }
        "/cli/sew/server/rollback" => {
            let v = json_body(body)?;
            let req = sup::RollbackRequest { media_tarball_path: abs_path(&v, "mediaTarballPath")? };
            if !b(&v, "acceptDataLoss") {
                need_manage(who)?;
                return sup::rollback_with(&env, &req);
            }
            rollback_accept_data_loss(&env, who, &v, &req)
        }
        "/cli/sew/server/backup" => {
            need_manage(who)?;
            sup::backup_run(&env)
        }
        "/cli/sew/server/restore" => {
            need_manage(who)?;
            let v = json_body(body)?;
            if !b(&v, "confirm") {
                return Err(no(
                    "confirm_required",
                    400,
                    "restore replaces ALL Sew data with that backup (Sew takes a safety backup first): pass --confirm",
                ));
            }
            let id = s(&v, "bundleId").ok_or_else(|| no("bad_request", 400, "name the backup (bundleId)"))?;
            sup::restore(&env, id)
        }
        "/cli/sew/server/doctor" => {
            need_manage(who)?;
            sup::doctor(&env)
        }
        // Sew 2026-10-27 (protocol 11): `sew install --reconfigure` by hand,
        // when an upgrade from 0.3.0 could not run it (an older helper).
        "/cli/sew/server/reconfigure" => {
            need_manage(who)?;
            sup::reconfigure(&env)
        }
        "/cli/sew/server/restart" => {
            need_manage(who)?;
            sup::restart(&env)
        }
        // A healthy Sew back from an `error` record: the owner only (token
        // or Owner login), never an Admin or a passport. Audited either way.
        "/cli/sew/server/adopt" => {
            need_credential(who)?;
            let audit = |outcome: &str| crate::vault::auth_audit(ADOPT_AUDIT, &who.label(), outcome, "cli");
            if !who.is_owner() {
                audit("refused owner_only");
                return Err(no(
                    "owner_only",
                    403,
                    concat!("only the server's owner adopts a running Sew (", cli_name!(), " hostchat adopt from a terminal outside ", product_name!(), ", or an Owner login)"),
                ));
            }
            match super::adopt::adopt(&env) {
                Ok(v) => {
                    audit(&format!(
                        "adopted state={} installed={}",
                        v["state"].as_str().unwrap_or("?"),
                        v["installedVersion"]["to"].as_str().unwrap_or("?")
                    ));
                    Ok(v)
                }
                Err(f) => {
                    audit(&format!("refused {}", f.code));
                    Err(f)
                }
            }
        }
        "/cli/sew/server/rotate-master" => {
            let v = json_body(body)?;
            match s(&v, "phase").unwrap_or("start") {
                "start" => {
                    need_manage(who)?;
                    sup::rotate_start(&env)
                }
                "drop-prev" | "finish" => {
                    let method = need_person(who, &v, CONFIRM_DROP_PREV, &confirm_secret_id(), PersonFloor::Admin)?;
                    let mut r = sup::rotate_drop_prev(&env)?;
                    r["confirmedBy"] = json!(method);
                    Ok(r)
                }
                _ => Err(no("bad_request", 400, "phase is start or drop-prev")),
            }
        }
        "/cli/sew/server/recovery-key" => {
            let v = json_body(body)?;
            // 0.46.8 (voice rooms PRD v1.9 §2.7): the alias of `k2 vault
            // reveal sew-launch-key --scope engine:sew`, the owner's only
            // (the owner token or an Owner login); Admins and Members are
            // refused. The confirm action keeps its old name
            // (`sew-recovery-key`), so CLIs and cards from 0.46.7 still work.
            let method = need_person(who, &v, CONFIRM_RECOVERY, &confirm_secret_id(), PersonFloor::Owner)?;
            // The key lives in the vault (`sew-launch-key`): the vault's own
            // reveal checks this person and the proof again.
            let actor = match who {
                Who::Owner => k2_vault::Actor::Owner,
                Who::Login { username, role } => k2_vault::Actor::Login { username: username.clone(), role: crate::vault::actor::role_of(*role) },
                _ => return Err(no("owner_only", 403, "only the server's owner does this, with a confirm")),
            };
            let proof = k2_vault::HumanProof::Confirmed { method: method.clone() };
            let r = sup::recovery_key(&env, &actor, &proof)?;
            crate::vault::auth_audit(super::secrets::LAUNCH_NAME, &who.label(), &format!("shown via {method}"), "cli");
            Ok(r)
        }
        // 0.46.11 K-a: Sew's recorder (`k2 hostchat recording`).
        p if super::recording::is_route(p) => {
            let v = json_body(body)?;
            super::recording::route(env, p, who, &v, background)
        }
        // S32 (K27 routes, K31): app URL, off-box copies, App Spaces.
        // Decision 13: the owner's home-client settings.
        p if super::home::is_route(p) => super::home::route(p, who, body, params).unwrap_or_else(|| Err(no("not_found", 404, "no such Sew route"))),
        // Sew 0.9.0: Space recording overrides, the CUI/FCI lock, org policies.
        p if super::recording_settings::is_route(p) => {
            super::recording_settings::route(p, who, body, params).unwrap_or_else(|| Err(no("not_found", 404, "no such Sew route")))
        }
        _ => super::s32::route(&env, path, who, body, params).unwrap_or_else(|| Err(no("not_found", 404, "no such Sew route"))),
    }
}

// Server-only feature (Linux boxes): Sew is hosted on a box through the root
// helper (stage, units, media); not shipped on personal Windows machines.
#[cfg(all(test, unix))]
#[path = "routes_tests.rs"]
mod tests;
