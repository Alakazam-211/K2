//! Shared pieces of the R0 collectors: what the daemon hands in
//! ([`DaemonReads`]), the tunnel's three booleans ([`TunnelFlags`]), and
//! small read helpers. Every helper here reads; none writes.

use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde_json::{json, Value};

pub use super::agents_common::{sudo_list_in_daemon, SudoListOutput, SudoRequest, SUDO_REQUEST};
pub use super::os_reads::{NftRead, OsCommand, OsOutput};
use crate::compliance::fence::FenceSnapshot;
use crate::compliance::framework::{CollectCtx, CollectError, Collected, ErrorCode};
use crate::compliance::redact::allow_fields;
use crate::compliance::SourceKind;

pub(super) const DAY_MS: i64 = 86_400_000;
/// No JSON source a collector reads is allowed to be bigger than this.
pub(super) const MAX_JSON_BYTES: u64 = 16 * 1024 * 1024;

/// The collector id of the Agents-area privilege check (B-3h,
/// [`super::agents::Privilege`]). `vault.config` reads its facts for the
/// sudo half of `encryption.vault_kek` (§4.6): `{"sudo": {"result": "ok" |
/// "other" | "unknown", "other": [{"runAs", "nopasswd", "command"}]}}`,
/// where `ok` means the daemon user has no NOPASSWD entry other than K2's
/// own helper lines (leftover K2 helper lines count as `other`). When the
/// sudo read fails, `result` is `unknown` and the sudo half reads unknown.
pub const PRIVILEGE_COLLECTOR: &str = "agents.privilege";

/// What only the daemon can read, in-process. The daemon wiring implements
/// it with the same functions its routes use; it never calls back over
/// HTTP and never presents the owner token (R-10, T-RED-7). Collectors put
/// every JSON body through a field allow-list, so an implementation may
/// hand over the whole body.
pub trait DaemonReads: Send + Sync {
    /// The full `/boot-status` body (`full_body_base`). Kept: `version`,
    /// `listen.lan`, `serverId`, `publicHost`, `airgap.enabled`,
    /// `instanceId`, `startedAt`.
    fn boot_status(&self) -> Result<Value, CollectError>;
    /// The cached update check, as `update_routes::handle_latest_known`
    /// builds it: `{current, installKind, latestKnown: {version, checkedAt
    /// (unix seconds), previous?} | null}`. Must never fetch.
    fn update_latest(&self) -> Result<Value, CollectError>;
    /// The vault doctor body, `{ok, findings: [{level, code, message,
    /// path?}]}`. Kept: `findings[].level`, `findings[].code`.
    fn vault_doctor(&self) -> Result<Value, CollectError>;
    /// Whether the tunnel is in use (§4.6, Q13). The default reads
    /// `~/.k2/tunnel.json` through `tunnel::config::load()` in this process
    /// and keeps only the booleans.
    fn tunnel(&self) -> Result<TunnelFlags, CollectError> {
        tunnel_flags_in_daemon()
    }
    /// The daemon user's own non-root `sudo -n -l` (§4.8, R-8). The daemon
    /// wiring calls [`sudo_list_in_daemon`] with `req` (always
    /// [`SUDO_REQUEST`]: `/usr/bin/sudo -n -l`, `LC_ALL=C`, 5 s, killed at
    /// the timeout). No default, so a test double never runs a real `sudo`.
    /// Its output is parsed here and only run-as, NOPASSWD and the command
    /// path are kept; stderr is only matched against fixed phrases.
    fn sudo_list(&self, req: &SudoRequest) -> Result<SudoListOutput, CollectError>;
    /// K2's card answers chain check (`k2_core::card_answers::verify`,
    /// contract `k2.cards.answers` schema 1, §7.2), as its `ChainCheck`
    /// JSON: `{kind, rows, total, broken_at, missing_writes,
    /// unanchored_rows, anchors, ...}`. Kept: those named fields. Default:
    /// unavailable (a build without the table); while the table is there
    /// but this can't be read, approvals traced through it read unknown.
    fn card_answers_verify(&self) -> Result<Value, CollectError> {
        Err(CollectError::unavailable("the card answers check isn't available"))
    }
    /// B-11 (§4.5, §4.6): one of the fixed OS read commands
    /// ([`super::os_reads::ALL_OS_COMMANDS`]), cache-only. The daemon
    /// wiring calls [`super::os_reads::os_command_in_daemon`] with `cmd` as
    /// it is: the daemon's own user, never root, `LC_ALL=C`, stdout capped,
    /// stderr thrown away, killed at the timeout. No default, so a test
    /// double never runs a real command. A missing program is
    /// `source_missing`; the check then reads unknown.
    fn os_command(&self, cmd: &OsCommand) -> Result<OsOutput, CollectError>;
    /// B-11: where the fixed system paths the OS reads look (apt lists,
    /// dnf and pacman caches, `/proc/self/mountinfo`, `/usr/bin/dnf`): `/`
    /// in the daemon; a temp folder in tests. Metadata and small files
    /// only; nothing is written.
    fn system_root(&self) -> PathBuf {
        PathBuf::from("/")
    }
    /// B-11 (§4.12): the root helper's `compliance nft-input-policy`. The
    /// daemon wiring calls [`super::os_reads::nft_input_policy_via_helper`]
    /// with the probed `helper version` JSON (`None` when there is no
    /// usable helper; never on macOS) and `root_helper::call(argv, None)`.
    /// No default.
    fn nft_input_policy(&self) -> NftRead;
    /// B-11 (§4.6, R-10, K2 Q31): the provider firewall record, read
    /// in-daemon as `GET /cli/firewall/ports` builds it: `{managedBy:
    /// FirewallConfig::managed_by(), upstream: {hash, provider, appliedAt,
    /// recordedAt, by} | null, viewHash: firewall::hash(<current public
    /// view>)}` (times in unix seconds). Kept: those fields only. No
    /// default.
    fn firewall_view(&self) -> Result<Value, CollectError>;
}

/// Nothing wired: every daemon read is `source_missing`, so the checks that
/// need one read unknown.
pub struct NoDaemonReads;

impl DaemonReads for NoDaemonReads {
    fn boot_status(&self) -> Result<Value, CollectError> {
        Err(CollectError::unavailable("the daemon's boot status isn't available"))
    }
    fn update_latest(&self) -> Result<Value, CollectError> {
        Err(CollectError::unavailable("the cached update check isn't available"))
    }
    fn vault_doctor(&self) -> Result<Value, CollectError> {
        Err(CollectError::unavailable("the vault doctor isn't available"))
    }
    fn tunnel(&self) -> Result<TunnelFlags, CollectError> {
        Err(CollectError::unavailable("the tunnel config isn't available"))
    }
    fn sudo_list(&self, _req: &SudoRequest) -> Result<SudoListOutput, CollectError> {
        Err(CollectError::unavailable("the sudo check isn't available"))
    }
    fn os_command(&self, _cmd: &OsCommand) -> Result<OsOutput, CollectError> {
        Err(CollectError::unavailable("the OS reads aren't available"))
    }
    fn nft_input_policy(&self) -> NftRead {
        NftRead::Unavailable
    }
    fn firewall_view(&self) -> Result<Value, CollectError> {
        Err(CollectError::unavailable("the firewall view isn't available"))
    }
}

/// The only tunnel facts a collector keeps (R-1, C-a). `TunnelConfig`
/// carries the tunnel token and derives `Debug` with it, so it is consumed
/// here field by field and dropped; it is never printed or logged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TunnelFlags {
    /// `is_connectable()`: a token and a relay address are set.
    pub connectable: bool,
    /// The pause flag (`enabled`).
    pub enabled: bool,
    /// `e2e_enabled(&cfg)`: end-to-end TLS through the relay.
    pub e2e: bool,
    /// `token_unreadable()`: the token is locked in the vault, so "in use"
    /// can't be told.
    pub token_unreadable: bool,
}

impl TunnelFlags {
    /// Copy the booleans out and drop the config (and its token).
    pub fn from_config(cfg: crate::tunnel::config::TunnelConfig) -> Self {
        let flags = Self {
            connectable: cfg.is_connectable(),
            enabled: cfg.enabled,
            e2e: crate::tunnel::config::e2e_enabled(&cfg),
            token_unreadable: cfg.token_unreadable(),
        };
        drop(cfg);
        flags
    }

    pub(super) fn facts(&self) -> Value {
        json!({
            "connectable": self.connectable,
            "enabled": self.enabled,
            "e2e": self.e2e,
            "tokenUnreadable": self.token_unreadable,
        })
    }
}

/// [`DaemonReads::tunnel`]'s default: `tunnel::config::load()` in this
/// process. The error text (which names the file) is never kept (R-9).
pub fn tunnel_flags_in_daemon() -> Result<TunnelFlags, CollectError> {
    crate::tunnel::config::load()
        .map(TunnelFlags::from_config)
        .map_err(|_| CollectError::new(ErrorCode::ReadFailed, "the tunnel config couldn't be read"))
}

/// A JSON evidence item: the raw bytes are the redacted facts themselves.
pub(super) fn collected(
    facts: Value,
    query: impl Into<String>,
    source_kind: SourceKind,
    source_ref: impl Into<String>,
    redactions: Vec<String>,
    window: Option<(i64, i64)>,
) -> Collected {
    let raw = serde_json::to_vec(&facts).unwrap_or_default();
    Collected {
        raw,
        media_type: "application/json",
        query: query.into(),
        source_kind,
        source_ref: source_ref.into(),
        facts,
        redactions,
        window,
    }
}

/// Read a JSON file. `Ok(None)` when it doesn't exist. Too big, unreadable
/// or not JSON is an error with a fixed message (R-9: never the content).
pub(super) fn read_json(path: &Path) -> Result<Option<Value>, CollectError> {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(CollectError::new(ErrorCode::ReadFailed, "the file couldn't be read")),
    };
    if meta.len() > MAX_JSON_BYTES {
        return Err(CollectError::new(ErrorCode::ReadFailed, "the file is too big to read"));
    }
    let bytes = std::fs::read(path).map_err(|_| CollectError::new(ErrorCode::ReadFailed, "the file couldn't be read"))?;
    let v = serde_json::from_slice(&bytes).map_err(|_| CollectError::new(ErrorCode::ParseFailed, "the file isn't valid JSON"))?;
    Ok(Some(v))
}

/// Keep only `allowed` of a daemon JSON body; the dropped paths are
/// prefixed with `source` for `redactions_json` (R-7, R-10).
pub(super) fn allow(source: &str, body: &Value, allowed: &[&str]) -> (Value, Vec<String>) {
    let (kept, dropped) = allow_fields(body, allowed);
    (kept, dropped.into_iter().map(|d| format!("{source}:{d}")).collect())
}

/// `/boot-status` through its allow-list (R-10).
pub(super) const BOOT_ALLOW: &[&str] =
    &["version", "listen.lan", "serverId", "publicHost", "airgap.enabled", "instanceId", "startedAt"];
/// The cached update check through its allow-list (R-10).
pub(super) const UPDATE_ALLOW: &[&str] =
    &["current", "installKind", "checkedAt", "latestKnown.version", "latestKnown.checkedAt", "latestKnown.previous"];
/// The vault doctor through its allow-list (R-4): codes and levels only.
pub(super) const DOCTOR_ALLOW: &[&str] = &["findings[].level", "findings[].code"];
/// The provider firewall record through its allow-list (R-10, Q31).
pub(super) const FIREWALL_ALLOW: &[&str] = &[
    "managedBy",
    "upstream.hash",
    "upstream.provider",
    "upstream.appliedAt",
    "upstream.recordedAt",
    "upstream.by",
    "viewHash",
];
/// The root helper's nft reply through its allow-list (R-8): family,
/// table, chain, hook and policy of input chains; legacy table names.
pub(super) const NFT_ALLOW: &[&str] = &[
    "chains[].family",
    "chains[].table",
    "chains[].chain",
    "chains[].hook",
    "chains[].policy",
    "legacy.ipv4",
    "legacy.ipv6",
    "bytes",
];

pub(super) fn db_err(_: rusqlite::Error) -> CollectError {
    CollectError::new(ErrorCode::QueryFailed, "the database query failed")
}

/// Whether `table` exists (`sqlite_master`, named columns only).
pub(super) fn table_exists(conn: &Connection, table: &str) -> Result<bool, CollectError> {
    conn.query_row("SELECT count(name) FROM sqlite_master WHERE type = 'table' AND name = ?1", [table], |r| {
        r.get::<_, i64>(0)
    })
    .map(|n| n > 0)
    .map_err(db_err)
}

/// The column names of `table` (an identifier this crate names, never
/// input).
pub(super) fn columns(conn: &Connection, table: &'static str) -> Result<Vec<String>, CollectError> {
    let mut st = conn.prepare(&format!("PRAGMA table_info({table})")).map_err(db_err)?;
    let rows = st.query_map([], |r| r.get::<_, String>(1)).map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

/// The 20 per-agent switches on `projects` (K2 Q9). Each one that is on is
/// a standing grant, except `agents_can_request_permissions` (Q8).
pub(super) const SWITCH_COLUMNS: &[&str] = &[
    "agents_can_create_connections",
    "agents_can_hire_agents",
    "agents_can_manage_agents",
    "agents_can_manage_app_users",
    "agents_can_manage_apps_full",
    "agents_can_manage_chat",
    "agents_can_manage_compute",
    "agents_can_manage_gardens",
    "agents_can_manage_org_chart",
    "agents_can_manage_projects",
    "agents_can_manage_skin",
    "agents_can_manage_vault",
    "agents_can_operate_compute",
    "agents_can_publish_open_apps",
    "agents_can_refresh_chat",
    "agents_can_request_permissions",
    "agents_can_upgrade_postgres",
    "agents_can_use_compute",
    "agents_can_use_desktop",
    "agents_can_use_sim",
];

/// One workspace (agent) row. `path` stays in memory: it is used to map
/// sessions to workspaces and is never put in facts (R-4).
#[derive(Clone, Debug)]
pub(super) struct Project {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub principal: Option<String>,
    /// `(column, on)` for the switch columns this build has.
    pub switches: Vec<(&'static str, bool)>,
    pub default_agent: Option<String>,
    pub default_model: Option<String>,
}

/// Read every workspace (audit sentinels left out). Returns the rows and
/// the exact query.
pub(super) fn read_projects(conn: &Connection) -> Result<(Vec<Project>, String), CollectError> {
    if !table_exists(conn, "projects")? {
        return Err(CollectError::unavailable("the workspace table isn't in the database"));
    }
    let have = columns(conn, "projects")?;
    let has = |c: &str| have.iter().any(|h| h == c);
    let name_expr = if has("handle") { "COALESCE(handle, name)" } else { "name" };
    let opt = |c: &'static str| if has(c) { c } else { "NULL" };
    let switches: Vec<&'static str> = SWITCH_COLUMNS.iter().copied().filter(|c| has(c)).collect();
    let mut cols = vec![
        "id".to_string(),
        name_expr.to_string(),
        "path".to_string(),
        opt("principal_login").to_string(),
        opt("default_agent").to_string(),
        opt("default_model").to_string(),
    ];
    cols.extend(switches.iter().map(|c| c.to_string()));
    let sql = format!("SELECT {} FROM projects ORDER BY id", cols.join(", "));
    let mut st = conn.prepare(&sql).map_err(db_err)?;
    let rows = st
        .query_map([], |r| {
            let mut sw = Vec::with_capacity(switches.len());
            for (i, c) in switches.iter().enumerate() {
                let v: Option<i64> = r.get(6 + i)?;
                sw.push((*c, v.unwrap_or(0) != 0));
            }
            Ok(Project {
                id: r.get(0)?,
                name: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                path: PathBuf::from(r.get::<_, Option<String>>(2)?.unwrap_or_default()),
                principal: r.get(3)?,
                default_agent: r.get(4)?,
                default_model: r.get(5)?,
                switches: sw,
            })
        })
        .map_err(db_err)?;
    let mut out = rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?;
    out.retain(|p| !crate::db::AUDIT_SENTINEL_IDS.contains(&p.id.as_str()));
    Ok((out, sql))
}

/// The B-6 / B-7 rule's input (§3.6): is any agent on this server
/// unfenced? An unreadable fence state counts as unfenced; never fenced.
pub(super) fn fence_facts(fence: &FenceSnapshot, projects: &[Project]) -> Value {
    let roots: Vec<(String, PathBuf)> = projects.iter().map(|p| (p.id.clone(), p.path.clone())).collect();
    let any = fence.any_unfenced(projects.iter().map(|p| p.id.as_str()), &roots);
    json!({"anyAgentUnfenced": any, "fenceReadable": fence.is_readable()})
}

/// The fence facts from `k2.db`'s workspaces, or (when `k2.db` can't be
/// read) "unfenced" so a record never loses its self-reported label.
pub(super) fn fence_facts_from_db(ctx: &CollectCtx) -> Value {
    match ctx.open_k2_db().and_then(|c| read_projects(&c).map(|(p, _)| p)) {
        Ok(projects) => fence_facts(&ctx.fence, &projects),
        Err(_) => json!({"anyAgentUnfenced": true, "fenceReadable": false}),
    }
}

/// RFC 3339 to unix ms.
pub(super) fn parse_ts_ms(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|t| t.timestamp_millis())
}

/// `YYYY-MM-DD` (UTC) of unix ms.
pub(super) fn day_of(ms: i64) -> String {
    crate::app_audit::day_of(ms)
}

/// Whole days in `ms` (floor, never negative).
pub(super) fn whole_days(ms: i64) -> i64 {
    ms.max(0) / DAY_MS
}

/// `major.minor.patch` of a version string (`v` prefix and any
/// `-pre` / `+build` suffix ignored).
pub(super) fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.trim().trim_start_matches('v');
    let core = s.split(['-', '+']).next()?;
    let mut it = core.split('.');
    let a = it.next()?.parse().ok()?;
    let b = it.next()?.parse().ok()?;
    let c = it.next().unwrap_or("0").parse().ok()?;
    if it.next().is_some() {
        return None;
    }
    Some((a, b, c))
}

/// A string field of a JSON object.
pub(super) fn s<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

/// The size in bytes of everything under `dir` (0 when it doesn't exist).
/// Reads metadata only and never follows links.
pub(super) fn dir_bytes(dir: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(m) = std::fs::symlink_metadata(e.path()) else { continue };
            if m.is_dir() {
                stack.push(e.path());
            } else if m.is_file() {
                total = total.saturating_add(m.len());
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_parse_with_and_without_suffixes() {
        assert_eq!(parse_version("0.47.3"), Some((0, 47, 3)));
        assert_eq!(parse_version("v0.47.3-beta.2"), Some((0, 47, 3)));
        assert_eq!(parse_version("0.48"), Some((0, 48, 0)));
        assert_eq!(parse_version("0.47.0-test"), Some((0, 47, 0)));
        assert_eq!(parse_version("garbage"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
    }
}
