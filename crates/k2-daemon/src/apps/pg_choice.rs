//! Per-App Postgres major choice (prd-app-pg-choice-dualrun-v1 Part A,
//! 0.46.4).
//!
//! - **The App's database (PA1, Q1)** is the K2 database its
//!   `DATABASE_URL` names, read from the sources a clean start reads (its
//!   live Seed's `.env.k2` references, then its granted env secrets;
//!   `publish_env::database_url`). With none, it is the owner workspace's
//!   default database (the oldest active one, what `k2 db dsn --ref`
//!   vaults). Resolved live: no column. When the App runtime's own
//!   `app_<id>` databases land (S21), the same resolution names them.
//! - **`requires.postgres` (PA4–PA6)**: whole-major ranges. Install,
//!   deploy and re-host refuse an App whose database is on a major outside
//!   its range (`requires_unmet`, 409); a range no supported major meets is
//!   `major_unsupported` (R4: 18 stays off). Rollbacks and restarts don't
//!   check (as `requires.sew`).
//! - **One database, several Apps (PA3)**: [`apps_using`] is every App of
//!   the database's owner workspace and grantee workspaces whose database
//!   resolves to it; `k2 db upgrade` needs every one of their ranges to
//!   hold.
//! - **Install (PA7, Q2)**: [`install_plan`] decides: nothing, create the
//!   database on a major (then its `DATABASE_URL` reference), or refuse.
//!   Install never moves a database.

use k2_core::deploy::manifest::{Manifest, PgClusterRequire, PgRequire};
use k2_core::deploy::store::{self, AppRow};
use k2_core::deploy::validate::pg_range_ok;
use k2_root_proto::pg_major::SUPPORTED;
use serde::Serialize;
use serde_json::{json, Value as J};
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::{cli_name, product_name};

/// Where [`db_of`] found the App's database.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    /// Its `DATABASE_URL` names it.
    Ref,
    /// No `DATABASE_URL`: the owner workspace's default database.
    Default,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DbRef {
    pub name: String,
    /// The workspace that owns the database.
    pub project_id: String,
    pub major: u32,
    pub source: Source,
}

/// The answer of [`db_of`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DbOf {
    /// No database at all (no `DATABASE_URL`, no workspace database, or
    /// no Postgres on this OS).
    None,
    Known(DbRef),
    /// A `DATABASE_URL` K2 can't map to one of its databases (unreadable,
    /// or naming a database K2 doesn't manage).
    Unknown(String),
}

/// What the App's `DATABASE_URL` sources say (the pure input of [`resolve`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UrlLookup {
    Absent,
    Value(String),
    Unreadable,
}

/// The database name in a Postgres URL (`postgres[ql]://…/<db>[?…]`).
pub fn dbname_from_dsn(dsn: &str) -> Option<String> {
    let rest = dsn.strip_prefix("postgres://").or_else(|| dsn.strip_prefix("postgresql://"))?;
    let after_host = rest.split_once('/')?.1;
    let name = after_host.split(['?', '#']).next()?.trim();
    k2_root_proto::verbs::DbName::parse(name).map(|_| name.to_string())
}

/// Pure: the App's database from its URL lookup, K2's records
/// (`known(name) → (owner project, major)`) and the owner workspace's
/// default database.
pub fn resolve(url: &UrlLookup, known: &dyn Fn(&str) -> Option<(String, u32)>, default: Option<(String, String, u32)>) -> DbOf {
    match url {
        UrlLookup::Value(dsn) => match dbname_from_dsn(dsn) {
            Some(name) => match known(&name) {
                Some((project_id, major)) => DbOf::Known(DbRef { name, project_id, major, source: Source::Ref }),
                None => DbOf::Unknown(format!("its DATABASE_URL names {name}, which isn't a {PRODUCT_NAME} database on this server")),
            },
            None => DbOf::Unknown(concat!("its DATABASE_URL isn't a Postgres URL ", product_name!(), " can read").into()),
        },
        UrlLookup::Unreadable => DbOf::Unknown(concat!("its DATABASE_URL reference doesn't resolve now (", cli_name!(), " vault doctor)").into()),
        UrlLookup::Absent => match default {
            Some((name, project_id, major)) => DbOf::Known(DbRef { name, project_id, major, source: Source::Default }),
            None => DbOf::None,
        },
    }
}

/// K2's record of an active database: (owner project, major). A NULL
/// major is the 5432 cluster's.
pub fn known_db_in(conn: &rusqlite::Connection, name: &str) -> Option<(String, u32)> {
    let (project, major): (String, Option<i64>) = conn
        .query_row(
            "SELECT project_id, cluster_major FROM sql_databases WHERE name = ?1 AND status = 'active' ORDER BY created_at DESC LIMIT 1",
            rusqlite::params![name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok()?;
    let major = match major {
        Some(m) if m > 0 => m as u32,
        _ => crate::sql::cluster::primary_in(conn).major,
    };
    Some((project, major))
}

/// The owner workspace's default database: (name, project, major).
pub fn default_db_in(conn: &rusqlite::Connection, project_id: &str) -> Option<(String, String, u32)> {
    let name = crate::sql::ops::active_default_name_in(conn, project_id)?;
    let (project, major) = known_db_in(conn, &name)?;
    Some((name, project, major))
}

/// What the App's `DATABASE_URL` will be at its next start.
fn url_lookup(app: &AppRow) -> UrlLookup {
    let Some(seed) = app.live_seed.as_deref() else { return UrlLookup::Absent };
    let cwd = k2_core::deploy::seed::seed_path(seed);
    match crate::vault::publish_env::database_url(&app.service_id, &app.owner_workspace, &cwd) {
        crate::vault::publish_env::DbUrl::Absent => UrlLookup::Absent,
        crate::vault::publish_env::DbUrl::Value(v) => UrlLookup::Value(v),
        crate::vault::publish_env::DbUrl::Unreadable => UrlLookup::Unreadable,
    }
}

/// PA1: the App's database, live.
pub fn db_of(app: &AppRow) -> DbOf {
    if !crate::sql::sql_supported() && !cfg!(test) {
        return DbOf::None;
    }
    let url = url_lookup(app);
    let k2db = k2_core::db::shared();
    let conn = k2db.lock();
    resolve(&url, &|n| known_db_in(&conn, n), default_db_in(&conn, &app.owner_workspace))
}

/// The live Seed's `requires.postgres`, either form.
pub fn requires_of(app: &AppRow) -> Option<PgRequire> {
    let seed = app.live_seed.as_deref()?;
    let row = {
        let k2db = k2_core::db::shared();
        let conn = k2db.lock();
        store::get_seed(&conn, seed).ok().flatten()?
    };
    serde_json::from_value::<Manifest>(row.manifest).ok()?.requires?.postgres
}

/// The live Seed's `requires.postgres` major range (the 0.46.4 form).
pub fn range_of(app: &AppRow) -> Option<String> {
    requires_of(app)?.range().map(str::to_string)
}

fn grantee_projects_in(conn: &rusqlite::Connection, db: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(mut st) = conn.prepare(
        "SELECT g.project_id FROM sql_grants g JOIN sql_databases d ON d.id = g.database_id \
         WHERE d.name = ?1 AND d.status = 'active' ORDER BY g.project_id",
    ) {
        if let Ok(rows) = st.query_map(rusqlite::params![db], |r| r.get::<_, String>(0)) {
            out.extend(rows.flatten());
        }
    }
    out
}

/// One App that uses a database, with its live Seed's range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub app: String,
    pub requires: Option<String>,
}

/// PA3: every App (any state) of the database's owner workspace and of
/// its grantee workspaces whose database resolves to `db`.
pub fn apps_using(db: &str) -> Vec<User> {
    let candidates: Vec<AppRow> = {
        let k2db = k2_core::db::shared();
        let conn = k2db.lock();
        let Some((owner, _)) = known_db_in(&conn, db) else { return Vec::new() };
        let mut projects = vec![owner];
        projects.extend(grantee_projects_in(&conn, db));
        let mut v = Vec::new();
        for p in projects {
            v.extend(store::list_apps(&conn, Some(&p)).unwrap_or_default());
        }
        v
    };
    let mut out: Vec<User> = candidates
        .iter()
        .filter(|a| matches!(db_of(a), DbOf::Known(r) if r.name == db))
        .map(|a| User { app: a.app_id.clone(), requires: range_of(a) })
        .collect();
    out.sort_by(|a, b| a.app.cmp(&b.app));
    out.dedup();
    out
}

/// Supported majors a range admits, lowest first.
pub fn supported_in(range: &str) -> Vec<u32> {
    SUPPORTED.iter().copied().filter(|m| pg_range_ok(range, *m) == Ok(true)).collect()
}

/// PA6: the highest supported major every range admits.
pub fn best_major<'a>(ranges: impl IntoIterator<Item = &'a str> + Clone) -> Option<u32> {
    SUPPORTED
        .iter()
        .rev()
        .copied()
        .find(|m| ranges.clone().into_iter().all(|r| pg_range_ok(r, *m) == Ok(true)))
}

/// A refusal of this module: `(code, status, hint, extra)`.
#[derive(Debug, Clone, PartialEq)]
pub struct Unmet {
    pub code: &'static str,
    pub status: u16,
    pub hint: String,
    pub extra: J,
}

pub const MAJOR_UNSUPPORTED: &str = "major_unsupported";

fn unsupported(range: &str) -> Unmet {
    let sup = SUPPORTED.iter().map(u32::to_string).collect::<Vec<_>>().join(", ");
    Unmet {
        code: MAJOR_UNSUPPORTED,
        status: 409,
        hint: format!(
            "requires.postgres \"{range}\" is met by no Postgres major {PRODUCT_NAME} runs ({sup}); 18 stays off until {PRODUCT_NAME} supports it. Widen the range"
        ),
        extra: json!({ "requires": range, "supported": SUPPORTED }),
    }
}

/// The move that would satisfy `range` for a database on `major`.
fn fix_for(db: &str, major: u32, range: &str) -> String {
    match supported_in(range).into_iter().rev().find(|m| *m > major) {
        Some(to) => format!("move the database: {CLI_NAME} db upgrade {db} --to {to} (add --live to keep it serving while it copies)"),
        None => format!(
            "{PRODUCT_NAME} moves databases only to a newer major, and no supported major above {major} meets \"{range}\": widen the App's range, or give it a database on an older major"
        ),
    }
}

/// PA5, pure: the App's database against its range.
pub fn check(app: &str, range: &str, db: &DbOf) -> Result<(), Unmet> {
    if let Err(e) = pg_range_ok(range, 0) {
        return Err(Unmet {
            code: k2_core::deploy::codes::REQUIRES_UNMET,
            status: 409,
            hint: format!("{app}'s requires.postgres is not a range ({e}); fix the manifest ({CLI_NAME} app validate)"),
            extra: json!({ "requires": range }),
        });
    }
    if supported_in(range).is_empty() {
        return Err(unsupported(range));
    }
    match db {
        // A database K2 doesn't manage: K2 can't see its major.
        DbOf::Unknown(_) => Ok(()),
        DbOf::None => Err(Unmet {
            code: k2_core::deploy::codes::REQUIRES_UNMET,
            status: 409,
            hint: format!(
                "{app} needs a Postgres {range} database and its workspace has none. Create one: {CLI_NAME} db create --major {m}, then {CLI_NAME} db dsn --ref (or install with --pg-major {m})",
                m = best_major([range]).unwrap_or(k2_root_proto::pg_major::NEW_INSTALL)
            ),
            extra: json!({ "requires": range, "database": J::Null }),
        }),
        DbOf::Known(r) if pg_range_ok(range, r.major) == Ok(true) => Ok(()),
        DbOf::Known(r) => Err(Unmet {
            code: k2_core::deploy::codes::REQUIRES_UNMET,
            status: 409,
            hint: format!(
                "{app} needs Postgres {range}, and its database {} is on Postgres {}: {}",
                r.name,
                r.major,
                fix_for(&r.name, r.major, range)
            ),
            extra: json!({ "requires": range, "database": { "name": r.name, "major": r.major } }),
        }),
    }
}

/// PA5, live: an App's Seed `requires.postgres` against its database.
pub fn check_live(app: &AppRow, range: Option<&str>) -> Result<(), Unmet> {
    let Some(range) = range else { return Ok(()) };
    if !crate::sql::sql_supported() && !cfg!(test) {
        return Err(Unmet {
            code: k2_core::deploy::codes::REQUIRES_UNMET,
            status: 409,
            hint: format!("{} needs Postgres {range}; {PRODUCT_NAME} runs Postgres on Linux boxes only", app.app_id),
            extra: json!({ "requires": range }),
        });
    }
    check(&app.app_id, range, &db_of(app))
}

// ── named clusters (0.46.11, prd-named-pg-clusters-v1 §9) ──────────────

fn unmet(hint: String, extra: J) -> Unmet {
    Unmet { code: k2_core::deploy::codes::REQUIRES_UNMET, status: 409, hint, extra }
}

fn create_hint(cluster: &str) -> String {
    format!("create it there: {CLI_NAME} db create --cluster {cluster} --name <db>, then connect the App to it: {CLI_NAME} app db connect <app> --db <db> (its own login and DATABASE_URL, checked from inside)")
}

/// Pure: the App's database against `requires.postgres: {cluster, major?}`.
/// `cluster_of(db)` = the named cluster (name, major) a K2 database lives
/// in, `None` for `<M>/main`. A database K2 doesn't manage never passes
/// (a hand-made cluster is never offered to an App).
pub fn check_cluster(app: &str, req: &PgClusterRequire, db: &DbOf, cluster_of: &dyn Fn(&str) -> Option<(String, u32)>) -> Result<(), Unmet> {
    let c = req.cluster.as_str();
    let extra = json!({ "requires": { "cluster": c, "major": req.major } });
    match db {
        DbOf::Unknown(why) => Err(unmet(
            format!("{app} needs its database in the named cluster {c}, and {why}: a {PRODUCT_NAME} database in {c} is the only one it may use; {}", create_hint(c)),
            extra,
        )),
        DbOf::None => Err(unmet(format!("{app} needs a database in the named cluster {c} and its workspace has none; {}", create_hint(c)), extra)),
        DbOf::Known(r) => match cluster_of(&r.name) {
            Some((n, m)) if n == c && req.major.is_none_or(|want| want == m) => Ok(()),
            Some((n, m)) if n == c => Err(unmet(
                format!("{app} needs the named cluster {c} on Postgres {}, and {c} is Postgres {m}", req.major.unwrap_or_default()),
                extra,
            )),
            other => {
                let where_ = other.map(|(n, m)| format!("{m}/{n}")).unwrap_or_else(|| format!("{}/main", r.major));
                Err(unmet(
                    format!(
                        "{app} needs its database in the named cluster {c}, and its database {} lives in {where_}. {PRODUCT_NAME} doesn't move databases between clusters: {}",
                        r.name,
                        create_hint(c)
                    ),
                    extra,
                ))
            }
        },
    }
}

/// The named cluster a K2 database lives in: (name, major); `None` for
/// `<M>/main` or no record.
pub fn named_cluster_of_db(name: &str) -> Option<(String, u32)> {
    let k2db = k2_core::db::shared();
    let conn = k2db.lock();
    let n = crate::sql::cluster::db_cluster_name_in(&conn, name)?;
    let m = crate::sql::cluster::db_major_in(&conn, name).unwrap_or(0);
    Some((n, m))
}

/// Live: the App's database against its cluster requirement.
pub fn check_cluster_live(app: &AppRow, req: &PgClusterRequire) -> Result<(), Unmet> {
    if !crate::sql::sql_supported() && !cfg!(test) {
        return Err(unmet(format!("{} needs a Postgres database; {PRODUCT_NAME} runs Postgres on Linux boxes only", app.app_id), json!({})));
    }
    let db = db_of(app);
    check_cluster(&app.app_id, req, &db, &named_cluster_of_db)
}

/// Install with a cluster requirement: the cluster must be K2's (never a
/// hand-made one), and the workspace must have exactly one database in it
/// (install never creates in a named cluster: the person picks the name
/// and points the App's DATABASE_URL at it).
pub fn install_plan_cluster_live(app: &str, workspace: &str, req: &PgClusterRequire) -> Result<InstallDb, Unmet> {
    let c = req.cluster.as_str();
    let extra = json!({ "requires": { "cluster": c, "major": req.major } });
    if !crate::sql::sql_supported() && !cfg!(test) {
        return Err(unmet(format!("{app} needs a Postgres database; {PRODUCT_NAME} runs Postgres on Linux boxes only"), extra));
    }
    let k2db = k2_core::db::shared();
    let conn = k2db.lock();
    let Some(cl) = crate::sql::cluster::for_name_in(&conn, c) else {
        return Err(unmet(
            format!("{app} needs the named cluster {c}, and this box has none by that name: make it with {CLI_NAME} db cluster create <major> --name {c}"),
            extra,
        ));
    };
    if cl.role != "k2" || cl.origin != "created" {
        return Err(unmet(format!("{app} needs the named cluster {c}, and {} isn't one {PRODUCT_NAME} made: {PRODUCT_NAME} never offers it to an App", cl.label()), extra));
    }
    if req.major.is_some_and(|m| m != cl.major) {
        return Err(unmet(format!("{app} needs {c} on Postgres {}, and {} is Postgres {}", req.major.unwrap_or_default(), cl.label(), cl.major), extra));
    }
    let names: Vec<String> = conn
        .prepare("SELECT name FROM sql_databases WHERE project_id = ?1 AND status = 'active' AND cluster_name = ?2 ORDER BY created_at")
        .and_then(|mut st| st.query_map(rusqlite::params![workspace, cl.name], |r| r.get::<_, String>(0)).map(|it| it.flatten().collect()))
        .unwrap_or_default();
    match names.as_slice() {
        [one] => Ok(InstallDb::Fits(one.clone(), cl.major)),
        [] => Err(unmet(format!("{app} needs a database in {} and its workspace has none there; {}", cl.label(), create_hint(c)), extra)),
        many => Err(unmet(
            format!("{app} needs a database in {}, and the workspace has {} there ({}): install with one", cl.label(), many.len(), many.join(", ")),
            extra,
        )),
    }
}

/// prd-named-pg-clusters-v1 §9a: the database ports the `k2app` per-App
/// table admits this App to: the ports of the K2 clusters (never a foreign
/// one) holding a database its workspace owns or is granted, plus its own
/// database's. Band ports only, at most `MAX_DB_PORTS`.
pub fn door_ports(app_id: &str) -> Vec<u16> {
    if !crate::sql::sql_supported() && !cfg!(test) {
        return Vec::new();
    }
    let row = {
        let k2db = k2_core::db::shared();
        let conn = k2db.lock();
        store::get_app(&conn, app_id).ok().flatten()
    };
    let Some(row) = row else { return Vec::new() };
    let own = match db_of(&row) {
        DbOf::Known(r) => Some(r.name),
        _ => None,
    };
    let k2db = k2_core::db::shared();
    let conn = k2db.lock();
    let mut names: Vec<String> = conn
        .prepare(
            "SELECT name FROM sql_databases WHERE project_id = ?1 AND status IN ('active', 'test') \
             UNION SELECT d.name FROM sql_grants g JOIN sql_databases d ON d.id = g.database_id \
             WHERE g.project_id = ?1 AND d.status = 'active'",
        )
        .and_then(|mut st| st.query_map(rusqlite::params![row.owner_workspace], |r| r.get::<_, String>(0)).map(|it| it.flatten().collect()))
        .unwrap_or_default();
    names.extend(own);
    let mut ports: Vec<u16> = names
        .iter()
        .filter_map(|n| crate::sql::cluster::for_db_in(&conn, n).ok())
        .filter(|c| c.holds_k2_databases() && c.major > 0)
        .map(|c| c.port)
        .filter(|p| k2_root_proto::pg_major::in_band(*p))
        .collect();
    ports.sort_unstable();
    ports.dedup();
    ports.truncate(k2_root_proto::apps::MAX_DB_PORTS);
    ports
}

// ── install (PA7) ─────────────────────────────────────────────────────

/// What install does about the App's database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallDb {
    Nothing,
    /// The owner workspace has one that fits: `(name, major)`.
    Fits(String, u32),
    /// Create the workspace's database on this major.
    Create(u32),
}

/// PA7, pure: `range` = the Seed's `requires.postgres`, `pick` = the
/// install's `pgMajor`, `existing` = the owner workspace's database.
pub fn install_plan(app: &str, range: Option<&str>, pick: Option<u32>, existing: Option<(&str, u32)>) -> Result<InstallDb, Unmet> {
    if let Some(m) = pick {
        if !SUPPORTED.contains(&m) {
            let sup = SUPPORTED.iter().map(u32::to_string).collect::<Vec<_>>().join(", ");
            return Err(Unmet {
                code: MAJOR_UNSUPPORTED,
                status: 400,
                hint: format!("--pg-major {m}: {PRODUCT_NAME} creates databases on Postgres {sup}"),
                extra: json!({ "pgMajor": m, "supported": SUPPORTED }),
            });
        }
    }
    if let Some(r) = range {
        if let Err(e) = pg_range_ok(r, 0) {
            return Err(Unmet {
                code: k2_core::deploy::codes::REQUIRES_UNMET,
                status: 409,
                hint: format!("{app}'s requires.postgres is not a range ({e}); fix the manifest ({CLI_NAME} app validate)"),
                extra: json!({ "requires": r }),
            });
        }
        if supported_in(r).is_empty() {
            return Err(unsupported(r));
        }
        if let Some(m) = pick {
            if pg_range_ok(r, m) != Ok(true) {
                return Err(Unmet {
                    code: k2_core::deploy::codes::REQUIRES_UNMET,
                    status: 409,
                    hint: format!("--pg-major {m} is outside {app}'s requires.postgres \"{r}\": leave it out, or pick {}", supported_in(r).iter().map(u32::to_string).collect::<Vec<_>>().join(" or ")),
                    extra: json!({ "requires": r, "pgMajor": m }),
                });
            }
        }
    }
    if range.is_none() && pick.is_none() {
        return Ok(InstallDb::Nothing);
    }
    match existing {
        Some((name, major)) => {
            let range_ok = range.is_none_or(|r| pg_range_ok(r, major) == Ok(true));
            let pick_ok = pick.is_none_or(|m| m == major);
            if range_ok && pick_ok {
                return Ok(InstallDb::Fits(name.to_string(), major));
            }
            let want = pick.or_else(|| range.and_then(|r| best_major([r]))).unwrap_or(major);
            let fix = if want > major {
                format!("move it first: {CLI_NAME} db upgrade {name} --to {want} (add --live to keep it serving), then install again")
            } else {
                format!("{PRODUCT_NAME} moves databases only to a newer major: install with --pg-major {major}{}", range.map(|r| format!(" if \"{r}\" allows it")).unwrap_or_default())
            };
            Err(Unmet {
                code: k2_core::deploy::codes::REQUIRES_UNMET,
                status: 409,
                hint: format!(
                    "the workspace's database {name} is on Postgres {major}, and {app} needs {}. Install never moves a database: {fix}",
                    match (pick, range) {
                        (Some(m), _) => format!("Postgres {m}"),
                        (None, Some(r)) => format!("Postgres {r}"),
                        (None, None) => unreachable!("handled above"),
                    }
                ),
                extra: json!({ "database": { "name": name, "major": major }, "requires": range, "pgMajor": pick }),
            })
        }
        None => {
            let m = match (pick, range) {
                (Some(m), _) => m,
                (None, Some(r)) => best_major([r]).ok_or_else(|| unsupported(r))?,
                (None, None) => unreachable!("handled above"),
            };
            Ok(InstallDb::Create(m))
        }
    }
}

/// PA7, live: the owner workspace's database from K2's records.
pub fn install_plan_live(app: &str, workspace: &str, range: Option<&str>, pick: Option<u32>) -> Result<InstallDb, Unmet> {
    if range.is_none() && pick.is_none() {
        return Ok(InstallDb::Nothing);
    }
    if !crate::sql::sql_supported() && !cfg!(test) {
        return Err(Unmet {
            code: k2_core::deploy::codes::REQUIRES_UNMET,
            status: 409,
            hint: format!("{app} needs a Postgres database; {PRODUCT_NAME} runs Postgres on Linux boxes only"),
            extra: json!({ "requires": range, "pgMajor": pick }),
        });
    }
    let existing = {
        let k2db = k2_core::db::shared();
        let conn = k2db.lock();
        default_db_in(&conn, workspace).map(|(n, _, m)| (n, m))
    };
    install_plan(app, range, pick, existing.as_ref().map(|(n, m)| (n.as_str(), *m)))
}

// ── walled Apps (PA15) ────────────────────────────────────────────────

/// PA15 with the door built (S21, `db_door`): a walled App always dials
/// `127.0.0.1:5432` inside its wall, and the door picks the cluster by the
/// database's name (K2's records), so a database on another major or a
/// named cluster changes nothing in the App's URL. This is the in-wall
/// form of a box-Postgres URL: host `127.0.0.1:5432`, `sslmode=disable`
/// (no TLS inside the wall; `sslnegotiation` dropped). `None` for anything
/// that isn't one: not Postgres, a host that isn't this box's loopback, a
/// port outside K2's band, several hosts or a socket path. The user,
/// password, database and other parameters stay as they are.
pub fn in_wall_dsn(dsn: &str) -> Option<String> {
    let (scheme, rest) = dsn.split_once("://").filter(|(s, _)| *s == "postgres" || *s == "postgresql")?;
    let rest = rest.split('#').next().unwrap_or("");
    let (pre, query) = rest.split_once('?').unwrap_or((rest, ""));
    // The userinfo ends at the last `@` before the query; the host at the
    // first `/` after it.
    let at = pre.rfind('@').map(|i| i + 1).unwrap_or(0);
    let end = pre[at..].find('/').map(|i| at + i).unwrap_or(pre.len());
    let (userinfo, hostport, path) = (&pre[..at], &pre[at..end], &pre[end..]);
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(':') && (h.starts_with('[') || !h.contains(':')) => (h, p.parse::<u16>().ok()?),
        _ => (hostport, 5432),
    };
    if !matches!(host, "127.0.0.1" | "localhost" | "[::1]") || !k2_root_proto::pg_major::in_band(port) {
        return None;
    }
    let mut params: Vec<&str> = Vec::new();
    for kv in query.split('&').filter(|s| !s.is_empty()) {
        let k = kv.split('=').next().unwrap_or("");
        match k {
            // libpq may take the host from the query: not a URL K2 rewrites.
            "host" | "hostaddr" | "port" => return None,
            "sslmode" | "sslnegotiation" => {}
            _ => params.push(kv),
        }
    }
    params.push("sslmode=disable");
    Some(format!("{scheme}://{userinfo}127.0.0.1:{}{path}?{}", k2_root_proto::engine::IN_WALL_DB_PORT, params.join("&")))
}

// ── status (PA17) ─────────────────────────────────────────────────────

/// `database: {name, major, source, sharedWith[], requires, available[]}`
/// for `k2 app list|inspect` and the Settings chip; `null` with no
/// database, `{unknown: why}` when K2 can't tell.
pub fn database_json(app: &AppRow) -> J {
    let range = range_of(app);
    match db_of(app) {
        DbOf::None => J::Null,
        DbOf::Unknown(why) => json!({ "unknown": why, "requires": range }),
        DbOf::Known(r) => {
            let shared: Vec<String> = apps_using(&r.name).into_iter().map(|u| u.app).filter(|a| *a != app.app_id).collect();
            let available: Vec<u32> = SUPPORTED
                .iter()
                .copied()
                .filter(|m| *m > r.major && range.as_deref().is_none_or(|rg| pg_range_ok(rg, *m) == Ok(true)))
                .collect();
            let named = named_cluster_of_db(&r.name);
            let mut v = json!({
                "name": r.name,
                "major": r.major,
                "source": r.source,
                "sharedWith": shared,
                "requires": range,
                // A named cluster keeps its major (prd-named-pg-clusters-v1).
                "available": if named.is_some() { vec![] } else { available },
            });
            if let Some((n, m)) = named {
                v["cluster"] = json!(k2_root_proto::pg_named::label(m, &n));
            }
            v
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(n: &str) -> Option<(String, u32)> {
        match n {
            "ws_jobs" => Some(("w1".into(), 16)),
            "ws_other" => Some(("w2".into(), 17)),
            _ => None,
        }
    }

    #[test]
    fn dsn_names() {
        assert_eq!(dbname_from_dsn("postgres://a:b@127.0.0.1:5433/ws_jobs?sslmode=disable").as_deref(), Some("ws_jobs"));
        assert_eq!(dbname_from_dsn("postgresql://a@localhost/ws_jobs").as_deref(), Some("ws_jobs"));
        assert_eq!(dbname_from_dsn("postgres://a@localhost/ws_jobs#x").as_deref(), Some("ws_jobs"));
        assert_eq!(dbname_from_dsn("mysql://a@localhost/ws_jobs"), None);
        assert_eq!(dbname_from_dsn("postgres://a@localhost"), None);
        assert_eq!(dbname_from_dsn("postgres://a@localhost/Bad;Name"), None);
    }

    /// PA1: the reference wins, else the workspace default, else nothing;
    /// a reference K2 can't map is unknown, never the default.
    #[test]
    fn resolution_ref_default_unknown() {
        let default = Some(("ws_jobs".to_string(), "w1".to_string(), 16));
        let r = resolve(&UrlLookup::Value("postgres://x:y@127.0.0.1:5433/ws_other".into()), &known, default.clone());
        assert_eq!(r, DbOf::Known(DbRef { name: "ws_other".into(), project_id: "w2".into(), major: 17, source: Source::Ref }));
        let r = resolve(&UrlLookup::Absent, &known, default.clone());
        assert_eq!(r, DbOf::Known(DbRef { name: "ws_jobs".into(), project_id: "w1".into(), major: 16, source: Source::Default }));
        assert_eq!(resolve(&UrlLookup::Absent, &known, None), DbOf::None);
        match resolve(&UrlLookup::Value("postgres://x@db.example.com/theirs".into()), &known, default.clone()) {
            DbOf::Unknown(why) => assert!(why.contains("theirs"), "{why}"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(resolve(&UrlLookup::Unreadable, &known, default.clone()), DbOf::Unknown(_)));
        assert!(matches!(resolve(&UrlLookup::Value("not a url".into()), &known, default), DbOf::Unknown(_)));
    }

    #[test]
    fn best_major_meets_every_range() {
        assert_eq!(best_major([">=16"]), Some(17));
        assert_eq!(best_major(["16"]), Some(16));
        assert_eq!(best_major([">=16", "<17"]), Some(16));
        assert_eq!(best_major(["16", "17"]), None);
        assert_eq!(best_major(Vec::<&str>::new()), Some(17));
        assert_eq!(best_major(["18"]), None, "18 stays off (R4)");
    }

    fn known_db(major: u32) -> DbOf {
        DbOf::Known(DbRef { name: "ws_jobs".into(), project_id: "w1".into(), major, source: Source::Default })
    }

    /// PA5: met, unmet with the move, unsupported, no database, unknown.
    #[test]
    fn the_range_against_the_database() {
        assert_eq!(check("jobs", ">=16", &known_db(16)), Ok(()));
        let u = check("jobs", ">=17", &known_db(16)).unwrap_err();
        assert_eq!((u.code, u.status), ("requires_unmet", 409));
        assert!(u.hint.contains("ws_jobs") && u.hint.contains("Postgres 16") && u.hint.contains(&format!("{CLI_NAME} db upgrade ws_jobs --to 17")), "{}", u.hint);
        assert_eq!(u.extra["database"]["major"], 16);
        // Too new: no move down.
        let u = check("jobs", "16", &known_db(17)).unwrap_err();
        assert!(u.hint.contains("only to a newer major"), "{}", u.hint);
        // R4: only 18 → major_unsupported, whatever the database.
        let u = check("jobs", "18", &known_db(16)).unwrap_err();
        assert_eq!(u.code, MAJOR_UNSUPPORTED);
        let u = check("jobs", ">=17", &DbOf::None).unwrap_err();
        assert!(u.hint.contains(&format!("{CLI_NAME} db create --major 17")), "{}", u.hint);
        assert_eq!(check("jobs", ">=17", &DbOf::Unknown("external".into())), Ok(()));
        assert_eq!(check("jobs", "x", &known_db(16)).unwrap_err().code, "requires_unmet");
    }

    /// PA15 with the door (S21): a walled App keeps dialling 127.0.0.1:5432
    /// in its wall across a database switch (16 on 5432 → 17 on 5433); the
    /// door picks the cluster by name. Only box-Postgres URLs move.
    #[test]
    fn a_walled_app_keeps_the_in_wall_address_across_a_switch() {
        let on16 = "postgres://ws_jobs_agent:pw@127.0.0.1:5432/ws_jobs";
        let on17 = "postgres://ws_jobs_agent:pw@127.0.0.1:5433/ws_jobs?sslmode=require&application_name=jobs";
        let a = in_wall_dsn(on16).unwrap();
        assert_eq!(a, "postgres://ws_jobs_agent:pw@127.0.0.1:5432/ws_jobs?sslmode=disable");
        assert_eq!(in_wall_dsn(on17).unwrap(), "postgres://ws_jobs_agent:pw@127.0.0.1:5432/ws_jobs?application_name=jobs&sslmode=disable");
        assert_eq!(in_wall_dsn(&a).unwrap(), a, "already in-wall: unchanged");
        assert_eq!(
            in_wall_dsn("postgresql://u:p@localhost:5449/x?sslnegotiation=direct").unwrap(),
            "postgresql://u:p@127.0.0.1:5432/x?sslmode=disable"
        );
        assert_eq!(in_wall_dsn("postgres://u:p@[::1]/x").unwrap(), "postgres://u:p@127.0.0.1:5432/x?sslmode=disable");
        assert_eq!(in_wall_dsn("postgres://u@127.0.0.1").unwrap(), "postgres://u@127.0.0.1:5432?sslmode=disable");
        // Not a box database: left alone (an outside host is S4's).
        for keep in [
            "postgres://u:p@db.example.com:6543/x",
            "postgres://u:p@10.0.0.5:5432/x",
            "postgres://u:p@127.0.0.1:6000/x",
            "postgres://u:p@127.0.0.1:5432,127.0.0.1:5433/x",
            "postgres://u@/x?host=/run/postgresql",
            "postgres://u@127.0.0.1/x?port=5433",
            "mysql://u@127.0.0.1:5432/x",
            "not a url",
        ] {
            assert!(in_wall_dsn(keep).is_none(), "{keep}");
        }
    }

    /// PA7: the install table.
    #[test]
    fn install_table() {
        // Nothing asked: nothing done, whatever exists.
        assert_eq!(install_plan("jobs", None, None, None), Ok(InstallDb::Nothing));
        assert_eq!(install_plan("jobs", None, None, Some(("ws_a", 16))), Ok(InstallDb::Nothing));
        // No database: created on the pick, else the highest the range admits.
        assert_eq!(install_plan("jobs", Some(">=16"), None, None), Ok(InstallDb::Create(17)));
        assert_eq!(install_plan("jobs", Some("16"), None, None), Ok(InstallDb::Create(16)));
        assert_eq!(install_plan("jobs", None, Some(16), None), Ok(InstallDb::Create(16)));
        assert_eq!(install_plan("jobs", Some(">=16"), Some(16), None), Ok(InstallDb::Create(16)));
        // Exists and fits: nothing to create.
        assert_eq!(install_plan("jobs", Some(">=16"), None, Some(("ws_a", 16))), Ok(InstallDb::Fits("ws_a".into(), 16)));
        assert_eq!(install_plan("jobs", None, Some(17), Some(("ws_a", 17))), Ok(InstallDb::Fits("ws_a".into(), 17)));
        // Exists on another major: refused with the move; never moved.
        let u = install_plan("jobs", Some(">=17"), None, Some(("ws_a", 16))).unwrap_err();
        assert_eq!((u.code, u.status), ("requires_unmet", 409));
        assert!(u.hint.contains(&format!("{CLI_NAME} db upgrade ws_a --to 17")) && u.hint.contains("never moves"), "{}", u.hint);
        let u = install_plan("jobs", None, Some(16), Some(("ws_a", 17))).unwrap_err();
        assert!(u.hint.contains("only to a newer major"), "{}", u.hint);
        // The pick outside the range, an unsupported pick, an 18-only range.
        assert_eq!(install_plan("jobs", Some("17"), Some(16), None).unwrap_err().code, "requires_unmet");
        let u = install_plan("jobs", None, Some(18), None).unwrap_err();
        assert_eq!((u.code, u.status), (MAJOR_UNSUPPORTED, 400));
        assert_eq!(install_plan("jobs", Some("18"), None, None).unwrap_err().code, MAJOR_UNSUPPORTED);
    }

    /// prd-named-pg-clusters-v1 §9: a cluster requirement passes only for a
    /// K2 database in that named cluster; a database K2 doesn't manage (a
    /// DATABASE_URL into a hand-made cluster) never does.
    #[test]
    fn cluster_requirement() {
        let req = PgClusterRequire { cluster: "feedback".into(), major: Some(17) };
        let of = |n: &str| match n {
            "feedback" => Some(("feedback".to_string(), 17)),
            "audit" => Some(("audit".to_string(), 17)),
            _ => None,
        };
        let db = |name: &str, major: u32| DbOf::Known(DbRef { name: name.into(), project_id: "w1".into(), major, source: Source::Ref });
        assert!(check_cluster("fb", &req, &db("feedback", 17), &of).is_ok());
        let e = check_cluster("fb", &req, &db("ws_jobs", 16), &of).unwrap_err();
        assert_eq!(e.code, k2_core::deploy::codes::REQUIRES_UNMET);
        assert!(e.hint.contains("lives in 16/main") && e.hint.contains(&format!("{CLI_NAME} db create --cluster feedback")), "{}", e.hint);
        assert!(check_cluster("fb", &req, &db("audit", 17), &of).unwrap_err().hint.contains("lives in 17/audit"));
        let e = check_cluster("fb", &req, &DbOf::Unknown("its DATABASE_URL names k2x_mirror, which isn't a K2 database on this server".into()), &of).unwrap_err();
        assert!(e.hint.contains("k2x_mirror") && e.hint.contains("the only one it may use"), "{}", e.hint);
        assert!(check_cluster("fb", &req, &DbOf::None, &of).is_err());
        let wrong_major = PgClusterRequire { cluster: "feedback".into(), major: Some(16) };
        assert!(check_cluster("fb", &wrong_major, &db("feedback", 17), &of).unwrap_err().hint.contains("is Postgres 17"));
        let any_major = PgClusterRequire { cluster: "feedback".into(), major: None };
        assert!(check_cluster("fb", &any_major, &db("feedback", 17), &of).is_ok());
    }

    /// k2-core's manifest check and the root helper's token agree on what
    /// a cluster name is.
    #[test]
    fn cluster_name_rules_agree() {
        for n in ["feedback", "fb", "k2db", "a_1", "main", "Main", "f", "fb-x", "1fb", "_x", "", "x".repeat(24).as_str(), "x".repeat(25).as_str(), "fé"] {
            assert_eq!(
                k2_core::deploy::validate::cluster_name_ok(n),
                k2_root_proto::pg_named::ClusterName::parse(n).is_some(),
                "{n:?}"
            );
        }
    }
}

