//! `docs.share`: share a file or folder of another workspace with the
//! asking agent's workspace, as live docs (Markdown multiplayer v1, MI25).
//!
//! An agent in workspace B that opens a doc in workspace A gets
//! `403 doc_not_shared` when the two are connected but nobody shared it;
//! the refusal carries `error.workspace` (A) and `error.path`, and this card
//! asks a person (Admin floor) to share it. Read-only by default;
//! `access=write` and `history=yes` are separate grants on the same card.
//! It applies through the share route's own entry
//! (`docs::routes::share_entry`) as the answerer. People revoke with
//! `k2 doc unshare` (or `POST /cli/docs/unshare`).

use k2_core::permission::catalog::{
    ActionSpec, Area, Direction, Expiry, Floor, Grant, NotCardableSpec, ParamKind, ParamSpec, Proof, Undo, Wall,
    WallCoverage, WallMatch, WallMethod, Words,
};

use super::switches::{applied, param, PERMISSIONS_TAB};
use super::{Answerer, Applied, Check, Ctx, Registered};
use k2_core::cli_name;

pub(crate) static SHARE: ActionSpec = ActionSpec {
    id: "docs.share",
    area: Area::Misc,
    params: &[
        ParamSpec { key: "from", kind: ParamKind::Workspace, required: true, list: false, choices: &[] },
        ParamSpec { key: "path", kind: ParamKind::Path, required: true, list: false, choices: &[] },
        ParamSpec { key: "access", kind: ParamKind::Choice, required: false, list: false, choices: &["read", "write"] },
        ParamSpec { key: "history", kind: ParamKind::Choice, required: false, list: false, choices: &["yes", "no"] },
    ],
    floor: Floor::Admin,
    direction: Direction::Loosen,
    grant: Grant::Standing,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: "Share files with another workspace",
        what_changes: "Let {ws} open {path} in {from} as a live doc",
        consequences: "Read-only unless access=write; its history only with history=yes. The two workspaces must stay connected.",
        scope: "{from}: {path}",
        duration: concat!("until someone unshares it (", cli_name!(), " doc unshare)"),
        retry: "run your command again",
    },
    undo: Undo::None,
    settings: PERMISSIONS_TAB,
    walls: &[Wall {
        matches: WallMatch::Code { status: 403, code: "doc_not_shared" },
        route_prefix: "/cli/docs/",
        method: WallMethod::Any,
        params: &[],
    }],
    coverage: WallCoverage::Code,
    form: None,
    machine_hints: &[],
};

fn wants(ctx: &Ctx) -> (bool, bool) {
    (param(ctx, "access") == Some("write"), param(ctx, "history") == Some("yes"))
}

fn check_share(ctx: &Ctx) -> Check {
    let (Some(from), Some(path)) = (param(ctx, "from"), param(ctx, "path")) else {
        return Check::Moved("name the workspace and the file: from=<workspace> path=<file or folder>".into());
    };
    let (owner, root) = match crate::docs::target::workspace_root(from) {
        Ok(x) => x,
        Err(r) => return Check::Moved(r.message),
    };
    if owner == ctx.workspace_id {
        return Check::Moved(format!("{from} is {} itself", ctx.workspace_handle));
    }
    // No share reaches a secret path, so there is nothing to ask;
    // said from the path as asked, before the disk is read (whether it
    // exists isn't the asker's to learn), and again for the resolved path.
    let hidden = || Check::Moved(format!("{path} holds secrets or private files; a share never reaches it"));
    if crate::docs::shares::never_shared(path) {
        return hidden();
    }
    let (rel, _) = match crate::docs::target::share_rel(&root, path, true) {
        Ok(x) => x,
        Err(r) => return Check::Moved(r.message),
    };
    if crate::docs::shares::never_shared(&rel) {
        return hidden();
    }
    let Some(store) = crate::docs::runtime().ok().and_then(|rt| rt.store()) else {
        return Check::Moved("live docs are restarting".into());
    };
    let (write, history) = wants(ctx);
    match crate::docs::shares::grant(&store, &owner, &ctx.workspace_id, &rel) {
        Ok(Some((w, h))) if (w || !write) && (h || !history) => Check::AlreadyDone,
        Ok(_) => Check::Needed,
        Err(e) => Check::Moved(e.to_string()),
    }
}

fn apply_share(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    let (Some(from), Some(path)) = (param(ctx, "from"), param(ctx, "path")) else {
        return Applied::Refused { code: "bad_params".into(), message: "from and path are required".into() };
    };
    // The share route's floor (Admin for logins) runs again at the click.
    let by = match who {
        Answerer::AdminAgent(_) => return crate::admin_agent::person_only_applied(),
        Answerer::OwnerToken => crate::docs::caller::owner(),
        Answerer::Login { user, .. } => {
            let admin = k2_core::connect_users::role_for_user(user).is_some_and(k2_core::connect_users::can_manage_users);
            if !admin {
                return Applied::Refused {
                    code: "role_required".into(),
                    message: "sharing files with another workspace needs an Admin or Owner".into(),
                };
            }
            crate::docs::caller::login(user)
        }
    };
    let (write, history) = wants(ctx);
    let r = crate::docs::routes::share_entry(&by, from, path, &ctx.workspace_id, write, history);
    applied(&r, format!("Shared {path} in {from} with {}.", ctx.workspace_handle))
}

/// `docs.open-for` (0.47.2, agent live docs): open one of the agent's own
/// docs as a background tab in another person's app, with a Thread line.
/// An agent opens docs for its own person (v1: the server's owner) without
/// asking; anyone else's app takes this card.
pub(crate) static OPEN_FOR: ActionSpec = ActionSpec {
    id: "docs.open-for",
    area: Area::Misc,
    params: &[
        ParamSpec { key: "person", kind: ParamKind::Text, required: true, list: false, choices: &[] },
        ParamSpec { key: "path", kind: ParamKind::Path, required: true, list: false, choices: &[] },
    ],
    floor: Floor::Admin,
    direction: Direction::Loosen,
    grant: Grant::OneTime,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: "Open a live doc in someone's app",
        what_changes: "Let {ws} open {path} as a tab in {person}'s app",
        consequences: "The tab opens in the background (it never takes focus), and their Thread gets a line with the file's link.",
        scope: "{person}: {path}",
        duration: "once",
        retry: "nothing: the tab opens when you allow it",
    },
    undo: Undo::None,
    settings: PERMISSIONS_TAB,
    walls: &[Wall {
        matches: WallMatch::Code { status: 403, code: "doc_open_for_other_person" },
        route_prefix: "/cli/docs/open-for",
        method: WallMethod::Post,
        params: &[],
    }],
    coverage: WallCoverage::Code,
    form: None,
    machine_hints: &[],
};

fn open_for_target(ctx: &Ctx) -> Result<(String, crate::docs::target::Target), String> {
    let (Some(person), Some(path)) = (param(ctx, "person"), param(ctx, "path")) else {
        return Err("name the person and the file: person=<login> path=<file>".into());
    };
    let key = k2_core::notify_prefs::People::load().map(|p| p.person_key(person.trim())).unwrap_or_else(|_| person.trim().to_ascii_lowercase());
    if !crate::docs::host::person_exists(&key) {
        return Err(format!("no person '{person}' on this server"));
    }
    let t = crate::docs::target::resolve(None, path, Some(&ctx.workspace_id)).map_err(|r| r.message)?;
    if t.project_id != ctx.workspace_id {
        return Err(format!("{path} isn't in {}", ctx.workspace_handle));
    }
    Ok((key, t))
}

fn check_open_for(ctx: &Ctx) -> Check {
    match open_for_target(ctx) {
        Ok(_) => Check::Needed,
        Err(why) => Check::Moved(why),
    }
}

fn apply_open_for(ctx: &Ctx, _who: &Answerer, _confirm: Option<&str>) -> Applied {
    let (key, t) = match open_for_target(ctx) {
        Ok(x) => x,
        Err(message) => return Applied::Refused { code: "stale".into(), message },
    };
    let agent = crate::docs::caller::DocCaller::Agent { project_id: ctx.workspace_id.clone(), session: None };
    let r = crate::docs::agent_live::open_tab_for(&agent, &t, &key);
    applied(&r, format!("Opened {} in {key}'s app.", t.rel))
}

/// `docs.core-on` (0.47.2, agent live docs): turn one multiplayer core on
/// for the whole server. A file whose core is off is refused
/// (`403 core_off`): its reads and edits, and `doc new` / `doc view` when the
/// type's hooks belong to a core that is off (a `.dxf` with the CAD core
/// off). Agents can't switch cores themselves; this card asks an Owner or
/// Admin, and Allow takes the same path as Settings → Cores → Multiplayer.
pub(crate) static CORE_ON: ActionSpec = ActionSpec {
    id: "docs.core-on",
    area: Area::Misc,
    params: &[ParamSpec { key: "core", kind: ParamKind::Text, required: true, list: false, choices: &[] }],
    floor: Floor::Admin,
    direction: Direction::Loosen,
    grant: Grant::Standing,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: "Turn on a multiplayer core",
        what_changes: "Turn on the {core} core on this server, so {ws} can work on those files as live docs",
        consequences: "Every workspace's files of that kind open as live docs, where people and agents edit together. Settings → Cores → Multiplayer turns it off again.",
        scope: "this server: {core}",
        duration: "until someone turns it off in Settings → Cores → Multiplayer",
        retry: "run your command again",
    },
    undo: Undo::None,
    settings: PERMISSIONS_TAB,
    walls: &[Wall {
        matches: WallMatch::Code { status: 403, code: "core_off" },
        route_prefix: "/cli/docs/",
        method: WallMethod::Any,
        params: &[],
    }],
    coverage: WallCoverage::Code,
    form: None,
    machine_hints: &[],
};

fn check_core_on(ctx: &Ctx) -> Check {
    let Some(core) = param(ctx, "core") else {
        return Check::Moved("name the core: core=<id>".into());
    };
    if k2_core::docs_cores::by_id(core).is_none() {
        return Check::Moved(format!("no such core: {core} ({})", k2_core::docs_cores::ids_list()));
    }
    if crate::docs::cores::is_on(core) {
        Check::AlreadyDone
    } else {
        Check::Needed
    }
}

fn apply_core_on(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    let Some(core) = param(ctx, "core") else {
        return Applied::Refused { code: "bad_params".into(), message: "core is required".into() };
    };
    // The cores switch is the owner's or an Admin's (Settings → Cores).
    let by = match who {
        Answerer::AdminAgent(_) => return crate::admin_agent::person_only_applied(),
        Answerer::OwnerToken => "owner-token".to_string(),
        Answerer::Login { user, .. } => {
            let admin = k2_core::connect_users::role_for_user(user).is_some_and(k2_core::connect_users::can_manage_users);
            if !admin {
                return Applied::Refused { code: "role_required".into(), message: "turning a core on needs an Admin or Owner".into() };
            }
            format!("user:{user}")
        }
    };
    match crate::docs::cores::turn_on(core, &by) {
        Ok(_) => Applied::Done { message: format!("Turned the {core} core on for this server.") },
        Err(message) => Applied::Refused { code: "core_on_failed".into(), message },
    }
}

pub(crate) fn actions() -> Vec<Registered> {
    vec![
        Registered { spec: &SHARE, check: check_share, apply: apply_share },
        Registered { spec: &OPEN_FOR, check: check_open_for, apply: apply_open_for },
        Registered { spec: &CORE_ON, check: check_core_on, apply: apply_core_on },
    ]
}

/// None: every docs row is a card.
pub(crate) fn not_cardable() -> Vec<&'static NotCardableSpec> {
    Vec::new()
}
