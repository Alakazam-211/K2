//! `agents nft apply|remove|status`, protocol 20 (`namespaces.agentnft`;
//! Agent Isolation M2's nftables table, stage 1, `k2_root_proto::agent_nft`):
//! one `inet k2agents_<uid>` table per daemon user (two K2 daemons on one
//! box each have their own and never touch the other's), for that user's
//! sockets, that drops
//! nothing. Every connection the enforce stage would refuse is counted,
//! logged (`k2agents: …`) and accepted.
//!
//! - **Who:** all three are daemon class, with `agents setup`'s caller
//!   check: the caller is the main process of a `daemon.toml` entry's
//!   system unit ([`crate::agents::daemon_unit`]). Nothing on argv but the
//!   daemon's own port (and its heartbeat port), digits checked by the
//!   proto crate.
//! - **What the table names** comes from the box, never from argv: the K2
//!   user's uid (`daemon.toml`'s user), the daemon's unit (the caller's own
//!   main process's cgroup), the agent slices (must exist: `agents setup`
//!   first), each App's own cgroups and ports (`apps-nft.json`, re-checked),
//!   and `k2apps.slice`, the K2 user's manager and `user.slice` when they
//!   exist (nft refuses a path that isn't there).
//! - **Apply** is one `nft -f -`: the declarations, `flush table`, the rules
//!   (atomic: whole or nothing; the named counters keep counting). nft
//!   resolves each cgroup path to its inode at load, so the helper reads
//!   every named cgroup's inode before and after the load and loads again
//!   when one changed in between ([`APPLY_TRIES`]; stage 1 then answers
//!   `settled: false` and audits it, never fails). What it loaded (the
//!   ports, the inodes, the text) goes to that user's record,
//!   `agents-nft-<uid>.json` ([`state_file`]).
//! - **Status** (read-only, no lock): `logging` when the table is there in
//!   this stage's shape, every recorded inode is the live one, and the table
//!   the helper would load now is the one it loaded; `stale` with each
//!   reason otherwise (a slice or the daemon's unit re-made, an App's cgroup
//!   come or gone, a manager started); `missing` with no table (never
//!   loaded, removed, or flushed by another program) or no nft.
//! - **Remove**: `delete table` (behind a `table`, so it never fails on a
//!   box without one) and the state file.

use std::os::unix::fs::MetadataExt;

use k2_root_proto::agent_nft::{
    cgroup_path_ok, fenced_cgroup, listing_is_stage1, manager_cgroup, open_cgroup, remove_script, ruleset, state_file, table_name, AppLine, LogLine, Named,
    NftLayout, NftVerb, APPLY_TRIES, MODE,
};
use k2_root_proto::apps::{app_cgroups, proxy_port_for_gateway, AppId, APPS_SLICE, GATEWAY_PORTS, NFT};
use k2_root_proto::paths::STATE_DIR;
use serde_json::json;

use crate::agents::{daemon_unit, is_cgroup2, owner_of, CGROUP_FS};
use crate::apps::{ensure_subdir, put, read_cfg, split, unput};
use crate::caller::Caller;
use crate::ctx::{Ctx, Fail, HResult};

type J = serde_json::Value;

pub fn run(ctx: &Ctx, v: &NftVerb, who: &Caller) -> HResult<J> {
    match v {
        NftVerb::Apply { ports } => apply(ctx, who, ports),
        NftVerb::Remove => remove(ctx, who),
        NftVerb::Status => status(ctx, who),
    }
}

fn cg(rel: &str) -> String {
    format!("{CGROUP_FS}/{rel}")
}

/// The cgroup's inode (= its id, what nft resolved the path to); `None`
/// when it isn't a directory now.
fn inode(ctx: &Ctx, rel: &str) -> Option<u64> {
    std::fs::symlink_metadata(ctx.p(&cg(rel))).ok().filter(|m| m.is_dir()).map(|m| m.ino())
}

fn exists(ctx: &Ctx, rel: &str) -> bool {
    inode(ctx, rel).is_some()
}

fn nft_present(ctx: &Ctx) -> bool {
    std::fs::metadata(ctx.p(NFT)).is_ok_and(|m| m.is_file())
}

/// `nft list table inet k2agents`, or `None` (no table, or nft failed).
/// `nft list table inet k2agents_<uid>`: this daemon user's table only.
fn nft_list(ctx: &Ctx, uid: u32) -> Option<String> {
    let out = ctx.exec.run(NFT, &["list".into(), "table".into(), "inet".into(), table_name(uid)], None).ok()?;
    (out.status == 0).then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

const NO_NFT: &str = "nft is not installed on this box (/usr/sbin/nft): the agents table is off, nothing else changes";

/// The agent slices `agents setup` made: there, and root's cgroups.
fn require_slices(ctx: &Ctx) -> HResult<()> {
    for rel in [k2_root_proto::agent_scope::TOP_SLICE.to_string(), open_cgroup(), fenced_cgroup()] {
        let d = ctx.p(&cg(&rel));
        if !exists(ctx, &rel) {
            return Err(Fail::state("agents nft refused: the agent slices are not set up (agents setup first)"));
        }
        if ctx.real_owners && (!is_cgroup2(&d) || owner_of(&d)? != 0) {
            return Err(Fail::state("agents nft refused: an agent slice is not root's cgroup"));
        }
    }
    Ok(())
}

/// Each App's own line from `apps-nft.json` (ids and ports re-checked, as
/// `apps nft apply` does): its gateway port and its proxy port, on each of
/// its cgroups for the K2 user that exists now.
fn app_lines(ctx: &Ctx, uid: u32) -> HResult<Vec<AppLine>> {
    let s = crate::apps::load_nft_apps(ctx)?;
    let mut out = Vec::new();
    for (id, gw) in &s.apps {
        let Some(id) = AppId::parse(id) else { continue };
        if !(GATEWAY_PORTS.lo..=GATEWAY_PORTS.hi).contains(gw) {
            continue;
        }
        let mut ports = vec![*gw];
        ports.extend(proxy_port_for_gateway(*gw));
        for (path, _) in app_cgroups(uid, &id) {
            if cgroup_path_ok(&path) && exists(ctx, &path) {
                out.push(AppLine { path, ports: ports.clone() });
            }
        }
    }
    Ok(out)
}

/// The layout as the box has it now, for these daemon ports.
fn layout_now(ctx: &Ctx, who: &Caller, ports: &[u16]) -> HResult<NftLayout> {
    // `agents setup`'s caller check (the caller's own daemon.toml entry, a
    // system unit), and the unit from the caller's own main process.
    let (_, unit, uid) = daemon_unit(ctx, who)?;
    require_slices(ctx)?;
    let daemon_cgroup = unit.trim_start_matches('/').to_string();
    if !cgroup_path_ok(&daemon_cgroup) {
        return Err(Fail::state("agents nft refused: the daemon's unit has a cgroup path nft can't name"));
    }
    let manager = Some(manager_cgroup(uid)).filter(|m| exists(ctx, m));
    let manager_apps = manager.as_ref().map(|m| format!("{m}/{APPS_SLICE}")).filter(|m| exists(ctx, m));
    let layout = NftLayout {
        uid,
        daemon_ports: ports.to_vec(),
        daemon_cgroup,
        apps: app_lines(ctx, uid)?,
        apps_slice: exists(ctx, APPS_SLICE),
        manager,
        manager_apps,
        user_slice: exists(ctx, "user.slice"),
    };
    layout.check().map_err(|e| Fail::state(format!("agents nft refused: {e}")))?;
    Ok(layout)
}

/// What `apply` recorded.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Loaded {
    pub stage: u32,
    pub mode: String,
    pub uid: u32,
    pub ports: Vec<u16>,
    pub cgroups: Vec<LoadedCgroup>,
    /// The text `nft -f` loaded.
    pub text: String,
    pub settled: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LoadedCgroup {
    pub path: String,
    pub level: u32,
    pub line: String,
    pub ino: u64,
}

fn load_state(ctx: &Ctx, uid: u32) -> HResult<Option<Loaded>> {
    match read_cfg(ctx, &state_file(uid), 256 * 1024)? {
        None => Ok(None),
        Some(b) => serde_json::from_slice(&b).map(Some).map_err(|_| Fail::state("agents-nft.json unreadable")),
    }
}

fn save_state(ctx: &Ctx, s: &Loaded) -> HResult<()> {
    let d = ensure_subdir(ctx, split(STATE_DIR).0, split(STATE_DIR).1)?;
    let bytes = serde_json::to_vec_pretty(s).map_err(|_| Fail::io("encode agents-nft.json"))?;
    put(ctx, &d, split(&state_file(s.uid)).1, &bytes).map(|_| ())
}

fn inodes(ctx: &Ctx, named: &[Named]) -> Vec<Option<u64>> {
    named.iter().map(|n| inode(ctx, &n.path)).collect()
}

/// `agents nft apply <port> [<port>]`: stat, load, stat again.
fn apply(ctx: &Ctx, who: &Caller, ports: &[u16]) -> HResult<J> {
    if !nft_present(ctx) {
        // Checked after the caller: who asks comes first.
        daemon_unit(ctx, who)?;
        return Err(Fail::state(format!("agents nft apply refused: {NO_NFT}")));
    }
    let mut tries = 0;
    let mut loaded: Option<Loaded> = None;
    while tries < APPLY_TRIES {
        tries += 1;
        let layout = layout_now(ctx, who, ports)?;
        let text = ruleset(&layout).map_err(|e| Fail::state(format!("agents nft refused: {e}")))?;
        let named = layout.cgroups();
        let before = inodes(ctx, &named);
        if before.iter().any(Option::is_none) {
            // Gone between the layout and now: read the layout again.
            continue;
        }
        ctx.run_ok(NFT, &["-f", "-"], Some(text.as_bytes()))
            .map_err(|f| Fail::state(format!("agents nft apply: nft refused the table ({})", f.msg)))?;
        let after = inodes(ctx, &named);
        let settled = before == after;
        let cgroups = named
            .iter()
            .zip(&before)
            .map(|(n, ino)| LoadedCgroup { path: n.path.clone(), level: n.level, line: n.line.to_string(), ino: ino.unwrap_or(0) })
            .collect();
        loaded = Some(Loaded { stage: 1, mode: MODE.into(), uid: layout.uid, ports: ports.to_vec(), cgroups, text, settled });
        if settled {
            break;
        }
    }
    let Some(l) = loaded else {
        return Err(Fail::state("agents nft apply refused: a cgroup the table names kept vanishing; nothing loaded"));
    };
    if !l.settled {
        // Stage 1 logs it (stage 2 will refuse the start): `status` says stale.
        let line = json!({ "ns": "agents", "verb": "agents nft apply", "event": "cgroup_remade_during_load", "result": "loaded_unsettled", "tries": tries });
        ctx.audit.line(&line.to_string());
    }
    save_state(ctx, &l)?;
    let mut v = status(ctx, who)?;
    v["applied"] = json!(true);
    v["tries"] = json!(tries);
    v["settled"] = json!(l.settled);
    Ok(v)
}

/// What `status` found, and why it isn't `logging`.
fn status(ctx: &Ctx, who: &Caller) -> HResult<J> {
    // The caller check first, whatever the box has; the uid names the table.
    let (_, _, uid) = daemon_unit(ctx, who)?;
    let log_lines: Vec<J> = LogLine::ALL.iter().map(|l| json!({ "prefix": l.prefix(), "enforce": l.enforce() })).collect();
    if !nft_present(ctx) {
        return Ok(json!({ "ok": true, "nft": false, "table": false, "state": "missing", "mode": MODE, "why": [NO_NFT], "uid": uid, "tableName": table_name(uid), "logLines": log_lines }));
    }
    let listed = nft_list(ctx, uid);
    let recorded = load_state(ctx, uid)?;
    let mut why: Vec<String> = Vec::new();
    let mut cgroups: Vec<J> = Vec::new();
    let state = match (&listed, &recorded) {
        (None, Some(_)) => {
            why.push("no inet k2agents table is loaded, though this helper loaded one: removed, or flushed by another program".into());
            "missing"
        }
        (None, None) => {
            why.push("no inet k2agents table is loaded (never applied)".into());
            "missing"
        }
        (Some(t), _) if !listing_is_stage1(t) => {
            why.push("the inet k2agents table loaded is not this helper's stage-1 table".into());
            "stale"
        }
        (Some(_), None) => {
            why.push("an inet k2agents table is loaded, but this helper has no record of loading it".into());
            "stale"
        }
        (Some(_), Some(r)) => {
            if !r.settled {
                why.push("a cgroup was re-made while the table loaded".into());
            }
            for c in &r.cgroups {
                let live = inode(ctx, &c.path);
                let current = live == Some(c.ino);
                if !current {
                    why.push(match live {
                        Some(n) => format!("{} was re-made since the table loaded (inode {} then, {n} now)", c.path, c.ino),
                        None => format!("{} is gone since the table loaded", c.path),
                    });
                }
                cgroups.push(json!({ "path": c.path, "level": c.level, "line": c.line, "recordedIno": c.ino, "liveIno": live, "current": current }));
            }
            // The table the helper would load now, with the same ports.
            match layout_now(ctx, who, &r.ports).and_then(|l| {
                let t = ruleset(&l).map_err(|e| Fail::state(e.to_string()))?;
                Ok((l, t))
            }) {
                Ok((l, t)) if t != r.text => {
                    let now: Vec<String> = l.cgroups().into_iter().map(|n| n.path).collect();
                    let then: Vec<&String> = r.cgroups.iter().map(|c| &c.path).collect();
                    let came: Vec<&String> = now.iter().filter(|p| !then.contains(p)).collect();
                    let went: Vec<&&String> = then.iter().filter(|p| !now.contains(p)).collect();
                    why.push(format!(
                        "the table this helper would load now differs from the one loaded (cgroups since: {} came, {} went)",
                        if came.is_empty() { "none".to_string() } else { came.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ") },
                        if went.is_empty() { "none".to_string() } else { went.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ") },
                    ));
                }
                Ok(_) => {}
                Err(f) => why.push(format!("the table can't be rendered now: {}", f.msg)),
            }
            if why.is_empty() {
                "logging"
            } else {
                "stale"
            }
        }
    };
    Ok(json!({
        "ok": true,
        "nft": true,
        "table": listed.is_some(),
        "state": state,
        "mode": MODE,
        "why": why,
        "ports": recorded.as_ref().map(|r| r.ports.clone()),
        "uid": uid,
        "tableName": table_name(uid),
        "cgroups": cgroups,
        "logLines": log_lines,
    }))
}

/// `agents nft remove`: the table (if any) and the state file.
fn remove(ctx: &Ctx, who: &Caller) -> HResult<J> {
    // `apply`'s caller check (a system unit's main process), and only the
    // caller's own table and record: never another daemon's.
    let (_, _, uid) = daemon_unit(ctx, who)?;
    let had = nft_present(ctx) && nft_list(ctx, uid).is_some();
    if had {
        ctx.run_ok(NFT, &["-f", "-"], Some(remove_script(uid).as_bytes()))
            .map_err(|f| Fail::state(format!("agents nft remove: nft refused ({})", f.msg)))?;
    }
    let file = state_file(uid);
    let (dir, name) = split(&file);
    let (parent, dname) = split(dir);
    let record = unput(ctx, parent, Some(dname), name)?;
    Ok(json!({ "ok": true, "table": false, "changed": had || record, "removedTable": had, "removedRecord": record }))
}
