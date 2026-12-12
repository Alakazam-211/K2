//! System effects for the Postgres sidecar supervisor, behind one trait.
//!
//! Unlike mail, this trait has **no download / extract_tar_gz**. Bake
//! installs distro packages; enable never apt-gets. Methods: unit
//! is-active, helper argv, file read/write for secrets, client argv
//! (`psql` / `pg_dump` / `pg_restore` as a non-superuser role).

use std::path::Path;

#[cfg(any(test, feature = "test-util"))]
use std::collections::{HashMap, HashSet};
#[cfg(any(test, feature = "test-util"))]
use std::sync::Mutex;

pub const HELPER_PATH: &str = "/usr/local/libexec/k2-pg-helper";
pub const PSQL_PATH: &str = "/usr/bin/psql";
pub const PG_DUMP_PATH: &str = "/usr/bin/pg_dump";
pub const PG_RESTORE_PATH: &str = "/usr/bin/pg_restore";
pub const PG_UNIT: &str = "postgresql";
pub const PG_UNIT_PATHS: &[&str] = &[
    "/lib/systemd/system/postgresql.service",
    "/usr/lib/systemd/system/postgresql.service",
];

/// Distro-owned unit — we DROP-IN, we never rewrite postgresql.service.
/// Template drop-in is load-bearing on Debian/Ubuntu: `postgresql.service`
/// is a oneshot wrapper; the postmaster lives in `postgresql@.service`.
pub const PG_RAM_DROPIN_PATH: &str = "/etc/systemd/system/postgresql.service.d/k2-ram.conf";
pub const PG_RAM_TEMPLATE_DROPIN_PATH: &str =
    "/etc/systemd/system/postgresql@.service.d/k2-ram.conf";

/// D29 OS fence — fraction of box RAM, never 100%. Leaves the daemon + ≥1 agent.
pub const RAM_MEMORY_HIGH: &str = "25%";
pub const RAM_MEMORY_MAX: &str = "40%";
pub const RAM_CPU_WEIGHT: &str = "50";

/// systemd drop-in body (D29). `OOMPolicy=kill` = this cgroup only.
/// Must match `scripts/k2-pg-helper` `install-ram-fence` byte-for-byte
/// (no indent — rust `\` continuations would keep leading spaces).
pub fn ram_dropin() -> &'static str {
    "[Service]\nMemoryAccounting=yes\nMemoryHigh=25%\nMemoryMax=40%\nCPUWeight=50\nOOMPolicy=kill\n"
}

/// Engine fence (D29). Modest shared_buffers — not 25% of RAM.
/// 15 GB→4 GB is usually `work_mem × connections × hash/sort`.
pub const GUC_PINNED: &[(&str, &str)] = &[
    ("shared_buffers", "128MB"),
    ("work_mem", "8MB"),
    ("max_connections", "50"),
    ("max_parallel_workers", "2"),
    ("statement_timeout", "60s"),
    ("idle_in_transaction_session_timeout", "60s"),
    ("temp_file_limit", "1GB"),
];

#[cfg(any(test, feature = "test-util"))]
pub fn guc_conf() -> &'static str {
    "# K2 D29 RAM fence — one query must not explode host RAM.\n\
     shared_buffers = 128MB\n\
     work_mem = 8MB\n\
     max_connections = 50\n\
     max_parallel_workers = 2\n\
     max_parallel_workers_per_gather = 1\n\
     statement_timeout = 60s\n\
     idle_in_transaction_session_timeout = 60s\n\
     temp_file_limit = 1GB\n"
}

/// ALTER SYSTEM block applied via helper `psql` (stdin, never `-c`).
pub fn pin_gucs_sql() -> String {
    let mut sql = String::new();
    for (name, value) in GUC_PINNED {
        sql.push_str("ALTER SYSTEM SET ");
        sql.push_str(name);
        sql.push_str(" = '");
        sql.push_str(value);
        sql.push_str("';\n");
    }
    sql.push_str("SELECT pg_reload_conf();\n");
    sql
}

/// `SELECT name, current_setting(name)` for the D29 GUC set.
pub fn guc_show_sql() -> String {
    let mut sql = String::from("SELECT name, current_setting(name) FROM (VALUES ");
    for (i, (name, _)) in GUC_PINNED.iter().enumerate() {
        if i > 0 {
            sql.push_str(", ");
        }
        sql.push('(');
        sql.push('\'');
        sql.push_str(name);
        sql.push_str("')");
    }
    sql.push_str(") AS t(name);\n");
    sql
}

#[allow(dead_code)]
pub trait SystemOps: Send + Sync {
    fn write_file(&self, path: &str, contents: &[u8], mode: u32) -> Result<(), String>;
    fn read_file(&self, path: &str) -> Result<Vec<u8>, String>;
    fn create_dir_all(&self, path: &str) -> Result<(), String>;
    fn remove_path(&self, path: &str) -> Result<(), String>;
    fn path_exists(&self, path: &str) -> bool;
    /// `systemctl <args…>` — mutating verbs. Fail on non-zero.
    fn systemctl(&self, args: &[&str]) -> Result<String, String>;
    /// `systemctl` where non-zero is an answer (`is-active` exits 3).
    fn systemctl_query(&self, args: &[&str]) -> String;
    /// Privileged helper (sudoers stub). `args[0]` is `systemctl`, `psql`,
    /// or `install-ram-fence`. Never pass agent SQL — callers construct
    /// CREATE DATABASE/ROLE / ALTER SYSTEM only.
    fn run_helper(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String>;
    /// Unprivileged client tool (`psql` / `pg_dump` / `pg_restore`) as a
    /// workspace role on loopback. Env is `KEY=VAL` pairs (PGPASSWORD).
    fn run_cmd(
        &self,
        cmd: &str,
        args: &[&str],
        env: &[(&str, &str)],
        stdin: Option<&[u8]>,
    ) -> Result<Vec<u8>, String>;
    fn sleep_ms(&self, ms: u64);
    /// SQL as a role, sent to Postgres as one query
    /// ([`super::ops::one_query`]); never psql.
    fn run_sql(&self, c: &super::ops::one_query::RoleSql<'_>, sql: &str) -> Result<Vec<u8>, String> {
        super::ops::one_query::run(c, sql)
    }
    /// Does the root helper speak named clusters (protocol 15,
    /// `namespaces.pgnamed`)? `Err` = the `helper_needed: …` message.
    fn helper_pgnamed(&self) -> Result<(), String> {
        pgnamed_gate()
    }
    /// Does the root helper turn archiving on or off on a named cluster
    /// (protocol 18, `namespaces.pgarchive`)? `Err` = `helper_needed: …`.
    fn helper_pgarchive(&self) -> Result<(), String> {
        pgarchive_gate()
    }
    /// Does the root helper do point-in-time restore of a named cluster
    /// (protocol 19, `namespaces.pgrestore`)? `Err` = `helper_needed: …`.
    fn helper_pgrestore(&self) -> Result<(), String> {
        pgrestore_gate()
    }
}

/// Production implementation.
pub struct RealSystemOps;

impl RealSystemOps {
    fn run(cmd: &str, args: &[&str]) -> Result<std::process::Output, String> {
        k2_core::bg_proc::command(cmd)
            .args(args)
            .output()
            .map_err(|e| format!("{cmd} {}: {e}", args.join(" ")))
    }

    #[allow(dead_code)]
    fn run_ok(cmd: &str, args: &[&str]) -> Result<String, String> {
        let out = Self::run(cmd, args)?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(format!(
                "{cmd} {}: exit {:?}: {}",
                args.join(" "),
                out.status.code(),
                err.trim()
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }
}

impl SystemOps for RealSystemOps {
    fn write_file(&self, path: &str, contents: &[u8], mode: u32) -> Result<(), String> {
        std::fs::write(path, contents).map_err(|e| format!("write {path}: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
                .map_err(|e| format!("chmod {path}: {e}"))?;
        }
        #[cfg(not(unix))]
        let _ = mode;
        Ok(())
    }

    fn read_file(&self, path: &str) -> Result<Vec<u8>, String> {
        std::fs::read(path).map_err(|e| format!("read {path}: {e}"))
    }

    fn create_dir_all(&self, path: &str) -> Result<(), String> {
        std::fs::create_dir_all(path).map_err(|e| format!("mkdir -p {path}: {e}"))
    }

    fn remove_path(&self, path: &str) -> Result<(), String> {
        let p = Path::new(path);
        if !p.exists() {
            return Ok(());
        }
        let res = if p.is_dir() {
            std::fs::remove_dir_all(p)
        } else {
            std::fs::remove_file(p)
        };
        res.map_err(|e| format!("remove {path}: {e}"))
    }

    fn path_exists(&self, path: &str) -> bool {
        Path::new(path).exists()
    }

    fn systemctl(&self, args: &[&str]) -> Result<String, String> {
        Self::run_ok("systemctl", args)
    }

    fn systemctl_query(&self, args: &[&str]) -> String {
        Self::run("systemctl", args)
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
            .unwrap_or_default()
    }

    /// The root helper's `pg` namespace (protocol ≥ 3), through the absolute
    /// `/usr/bin/sudo` (RH12: never a PATH lookup). Without it the database
    /// is refused with how to install it: the legacy `k2-pg-helper` (psql
    /// over stdin as the superuser, with none of the root helper's session
    /// settings) is never used.
    fn run_helper(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        // A second cluster (`--cluster <M>`) and the cluster verbs need the
        // `pgmajor` helper (protocol 9). Refused here, before any argv is
        // sent to an older helper or the legacy pg helper.
        if needs_pgmajor(args) {
            pgmajor_gate()?;
        }
        // A named cluster (`<M>-<name>`, protocol 15): refused here before
        // a 14 helper sees it (it would refuse the argv anyway).
        if needs_pgnamed(args) {
            pgnamed_gate()?;
        }
        // `wal-archive <M>-<name> on|off` (protocol 18): refused here before
        // a 17 helper sees it.
        if needs_pgarchive(args) {
            pgarchive_gate()?;
        }
        // Point-in-time restore (protocol 19): refused here before an 18
        // helper sees it.
        if needs_pgrestore(args) {
            pgrestore_gate()?;
        }
        let st = crate::host::get().root_helper_state();
        if st.usable(k2_root_proto::version::PG_MIN_PROTOCOL) {
            return crate::host::get().root_helper_pg_call(args, stdin);
        }
        Err(crate::host::get().root_helper_needed(
            "the database",
            k2_root_proto::version::PG_MIN_PROTOCOL,
            &st,
        ))
    }

    fn run_cmd(
        &self,
        cmd: &str,
        args: &[&str],
        env: &[(&str, &str)],
        stdin: Option<&[u8]>,
    ) -> Result<Vec<u8>, String> {
        let mut c = k2_core::bg_proc::command(cmd);
        c.args(args);
        for (k, v) in env {
            c.env(k, v);
        }
        let out = if let Some(bytes) = stdin {
            c.stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            let mut child = c.spawn().map_err(|e| format!("{cmd}: {e}"))?;
            if let Some(mut sin) = child.stdin.take() {
                use std::io::Write;
                sin.write_all(bytes)
                    .map_err(|e| format!("{cmd} stdin: {e}"))?;
            }
            child
                .wait_with_output()
                .map_err(|e| format!("{cmd}: {e}"))?
        } else {
            c.output().map_err(|e| format!("{cmd}: {e}"))?
        };
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(format!(
                "{cmd} {}: exit {:?}: {}",
                args.join(" "),
                out.status.code(),
                err.trim()
            ));
        }
        Ok(out.stdout)
    }

    fn sleep_ms(&self, ms: u64) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
}

/// Helper argv that only the `pgmajor` helper (protocol 9) understands:
/// `psql --cluster <M> …` and the cluster verbs.
pub fn needs_pgmajor(args: &[&str]) -> bool {
    matches!(
        args.first().copied(),
        Some("clusters" | "ensure-cluster" | "add-major")
    ) || (args.first().copied() == Some("psql") && args.contains(&"--cluster"))
}

/// Helper argv naming a named cluster (`<M>-<name>`, protocol 15):
/// `ensure-cluster <M>-<name>`, `psql --cluster <M>-<name>`, `systemctl
/// <op> <M>-<name>`.
pub fn needs_pgnamed(args: &[&str]) -> bool {
    let named = |t: Option<&&str>| t.is_some_and(|t| k2_root_proto::pg_named::parse_ref(t).is_some());
    match args.first().copied() {
        Some("ensure-cluster") => named(args.get(1)),
        Some("psql") => args.iter().position(|a| *a == "--cluster").is_some_and(|i| named(args.get(i + 1))),
        Some("systemctl") => named(args.last()),
        _ => false,
    }
}

/// Helper argv that turns a named cluster's WAL archiving on or off
/// (`wal-archive <M>-<name> on|off`, protocol 18).
pub fn needs_pgarchive(args: &[&str]) -> bool {
    args.first().copied() == Some("wal-archive")
}

/// Helper argv for point-in-time restore (protocol 19): `basebackup`,
/// `backups`, `restore-to`, `drop-drill`.
pub fn needs_pgrestore(args: &[&str]) -> bool {
    matches!(args.first().copied(), Some("basebackup" | "backups" | "restore-to" | "drop-drill"))
}

/// `Ok` when the root helper does point-in-time restore (protocol ≥ 19 and
/// `namespaces.pgrestore`), else the `helper_needed: …` message. The flag
/// decides, never the number alone: 19 is shared by three lanes.
pub fn pgrestore_gate() -> Result<(), String> {
    use k2_root_proto::version::PGRESTORE_MIN_PROTOCOL;
    let st = crate::host::get().root_helper_state();
    if pgrestore_ok(&st) {
        Ok(())
    } else {
        Err(crate::host::get().root_helper_needed(
            "point-in-time restore of a named Postgres cluster",
            PGRESTORE_MIN_PROTOCOL,
            &st,
        ))
    }
}

/// Pure: protocol >= 19 and `namespaces.pgrestore == true`.
pub fn pgrestore_ok(st: &crate::host::HelperStatus) -> bool {
    st.usable(k2_root_proto::version::PGRESTORE_MIN_PROTOCOL) && st.has_namespace("pgrestore")
}

/// `Ok` when the root helper speaks `pg wal-archive` (protocol >= 18 and
/// `namespaces.pgarchive`), else the `helper_needed: ...` message.
pub fn pgarchive_gate() -> Result<(), String> {
    use k2_root_proto::version::PGARCHIVE_MIN_PROTOCOL;
    let st = crate::host::get().root_helper_state();
    if pgarchive_ok(&st) {
        Ok(())
    } else {
        Err(crate::host::get().root_helper_needed(
            "turning WAL archiving on or off on a named Postgres cluster",
            PGARCHIVE_MIN_PROTOCOL,
            &st,
        ))
    }
}

/// Pure: protocol >= 18 and `namespaces.pgarchive == true`.
pub fn pgarchive_ok(st: &crate::host::HelperStatus) -> bool {
    st.usable(k2_root_proto::version::PGARCHIVE_MIN_PROTOCOL) && st.has_namespace("pgarchive")
}

/// `Ok` when the root helper speaks named clusters (protocol >= 15 and
/// `namespaces.pgnamed`, prd-named-pg-clusters-v1), else the
/// `helper_needed: ...` message.
pub fn pgnamed_gate() -> Result<(), String> {
    use k2_root_proto::version::PGNAMED_MIN_PROTOCOL;
    let st = crate::host::get().root_helper_state();
    if pgnamed_ok(&st) {
        Ok(())
    } else {
        Err(crate::host::get().root_helper_needed("a named Postgres cluster", PGNAMED_MIN_PROTOCOL, &st))
    }
}

/// Pure: protocol >= 15 and `namespaces.pgnamed == true`.
pub fn pgnamed_ok(st: &crate::host::HelperStatus) -> bool {
    st.usable(k2_root_proto::version::PGNAMED_MIN_PROTOCOL) && st.has_namespace("pgnamed")
}

/// `Ok` when the root helper speaks `pgmajor` (protocol >= 9 and
/// `namespaces.pgmajor`), else the `helper_needed: ...` message.
pub fn pgmajor_gate() -> Result<(), String> {
    use k2_root_proto::version::PGMAJOR_MIN_PROTOCOL;
    let st = crate::host::get().root_helper_state();
    if st.usable(PGMAJOR_MIN_PROTOCOL) && st.has_namespace("pgmajor") {
        Ok(())
    } else {
        Err(crate::host::get().root_helper_needed(
            "a second Postgres major",
            PGMAJOR_MIN_PROTOCOL,
            &st,
        ))
    }
}

/// `Ok` when the root helper speaks the live dual-run verbs (protocol >= 10
/// and `namespaces.pgdual`, prd-app-pg-choice-dualrun-v1 §9), else the
/// `helper_needed: ...` message (`--live` answers `helper_old`; the copy
/// path keeps working).
pub fn pgdual_gate() -> Result<(), String> {
    use k2_root_proto::version::PGDUAL_MIN_PROTOCOL;
    let st = crate::host::get().root_helper_state();
    if st.usable(PGDUAL_MIN_PROTOCOL) && st.has_namespace("pgdual") {
        Ok(())
    } else {
        Err(crate::host::get().root_helper_needed("a live Postgres move", PGDUAL_MIN_PROTOCOL, &st))
    }
}

/// Mirror of `scripts/k2-pg-helper`'s `psql` argv allowlist (after the
/// `psql` word): `-d <db>` exactly once, optional `-v ON_ERROR_STOP=1`
/// and `-tA`, nothing else; `<db>` is `[a-z0-9_]{1,63}` and not
/// template0/1. [`FakeSystemOps`] refuses anything else, so every daemon
/// call path exercised by the sql tests proves it stays inside what the
/// real helper accepts (tests/cli/k2_pg_helper.sh checks the script).
/// Protocol 9 (`pgmajor`) adds a leading `--cluster <M>` (M a layout
/// major), sent only for clusters other than the one on 5432.
#[cfg(any(test, feature = "test-util"))]
pub fn helper_psql_argv_ok(args: &[&str]) -> bool {
    let mut db: Option<&str> = None;
    let mut i = 0;
    if args.first().copied() == Some("--cluster") {
        let ok = args
            .get(1)
            .and_then(|m| k2_root_proto::pg_major::parse_major(m))
            .is_some_and(|m| k2_root_proto::pg_major::LAYOUT.contains(&m))
            || args.get(1).is_some_and(|t| k2_root_proto::pg_named::parse_ref(t).is_some());
        if !ok {
            return false;
        }
        i = 2;
    }
    while i < args.len() {
        match args[i] {
            "-d" => {
                let Some(name) = args.get(i + 1).copied() else {
                    return false;
                };
                if db.is_some()
                    || name.is_empty()
                    || name.len() > 63
                    || name == "template0"
                    || name == "template1"
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                {
                    return false;
                }
                db = Some(name);
                i += 2;
            }
            "-v" => {
                if args.get(i + 1).copied() != Some("ON_ERROR_STOP=1") {
                    return false;
                }
                i += 2;
            }
            "-tA" => i += 1,
            _ => return false,
        }
    }
    db.is_some()
}

/// In-memory Postgres stand-in used by [`FakeSystemOps`]. Unit tests
/// never talk to a live cluster.
#[cfg(any(test, feature = "test-util"))]
pub struct FakePg {
    pub dbs: Vec<String>,
    pub roles: Vec<String>,
    pub role_sql: Vec<String>,
    pub helper_sql: Vec<String>,
    /// Every helper (superuser) `psql` run as (`-d` database, stdin SQL),
    /// in order. The session-pin guard reads this.
    pub helper_psql: Vec<(String, String)>,
    /// Stdin SQL from unprivileged `psql` (`run_cmd`) — migrate files + P7.
    pub psql_sql: Vec<String>,
    /// (version, checksum) rows per database name.
    pub migrations: HashMap<String, Vec<(String, String)>>,
    /// Unaligned `psql -tA` field separator. Real psql defaults to `|`
    /// when `-F` is omitted; tests must not hide the tab-split bug.
    pub select_field_sep: &'static str,
    pub store: HashMap<(String, String), HashMap<String, serde_json::Value>>,
    /// Databases that have `CREATE TABLE _k2_store` (any helper/psql blob).
    pub tables: HashSet<(String, String)>,
    /// Dump-table rows keyed by (db, table) → id → row JSON.
    pub dump_rows: HashMap<(String, String), HashMap<String, serde_json::Value>>,
    /// Dump tables that exist but have no `id` column.
    pub missing_id: HashSet<(String, String)>,
    pub dump_marker: Vec<u8>,
    /// Live GUC map (`current_setting`). Defaults look like stock Postgres
    /// so doctor fails loudly until `install-ram-fence` / ALTER SYSTEM pins.
    pub gucs: HashMap<String, String>,
    /// Session-level `k2.skin_principal` (set_config is_local=false).
    pub skin_principal_session: Option<String>,
    /// Transaction-local `k2.skin_principal` (set_config is_local=true).
    pub skin_principal_local: Option<String>,
    pub in_txn: bool,
    pub schemas: HashSet<String>,
    /// Databases whose `_k2_*` guest seal ran (helper SQL).
    pub sealed: HashSet<String>,
    /// Principal locked by the current `-c` psql run (guest doors).
    pub guest_principal: Option<String>,
    /// `PREPARE k2_guest_query AS …` body for the current `-c` run.
    pub prepared: Option<String>,
}

#[cfg(any(test, feature = "test-util"))]
impl Default for FakePg {
    fn default() -> Self {
        let mut gucs = HashMap::new();
        gucs.insert("shared_buffers".into(), "128MB".into());
        gucs.insert("work_mem".into(), "4MB".into());
        gucs.insert("max_connections".into(), "100".into());
        gucs.insert("max_parallel_workers".into(), "8".into());
        gucs.insert("statement_timeout".into(), "0".into());
        gucs.insert("idle_in_transaction_session_timeout".into(), "0".into());
        gucs.insert("temp_file_limit".into(), "-1".into());
        Self {
            dbs: Vec::new(),
            roles: Vec::new(),
            role_sql: Vec::new(),
            helper_sql: Vec::new(),
            helper_psql: Vec::new(),
            psql_sql: Vec::new(),
            migrations: HashMap::new(),
            select_field_sep: "|",
            store: HashMap::new(),
            tables: HashSet::new(),
            dump_rows: HashMap::new(),
            missing_id: HashSet::new(),
            dump_marker: Vec::new(),
            gucs,
            skin_principal_session: None,
            skin_principal_local: None,
            in_txn: false,
            schemas: HashSet::new(),
            sealed: HashSet::new(),
            guest_principal: None,
            prepared: None,
        }
    }
}

#[cfg(any(test, feature = "test-util"))]
pub fn pin_k2_gucs(gucs: &mut HashMap<String, String>) {
    for (k, v) in GUC_PINNED {
        gucs.insert((*k).to_string(), (*v).to_string());
    }
}

#[cfg(any(test, feature = "test-util"))]
impl FakePg {
    fn skin_principal_now(&self) -> String {
        self.skin_principal_local
            .clone()
            .or_else(|| self.skin_principal_session.clone())
            .unwrap_or_default()
    }

    fn apply_set_config(&mut self, value: &str, is_local: bool) {
        if is_local {
            self.skin_principal_local = Some(value.to_string());
            if !self.in_txn {
                // implicit statement txn: keep for this script, drop after.
            }
        } else {
            self.skin_principal_session = Some(value.to_string());
            self.skin_principal_local = None;
        }
    }

    fn exec_k2_helpers(&mut self, sql: &str) -> Option<Result<String, String>> {
        let up = sql.to_ascii_uppercase();
        if up.contains("CREATE SCHEMA") {
            for ident in ["k2", "app", "public"] {
                let needle = format!("CREATE SCHEMA IF NOT EXISTS {ident}");
                if up.contains(&needle.to_ascii_uppercase())
                    || up.contains(&format!("CREATE SCHEMA {ident}").to_ascii_uppercase())
                {
                    self.schemas.insert(ident.to_string());
                }
            }
            if let Some(name) = extract_quoted_after(sql, "CREATE SCHEMA") {
                self.schemas.insert(name);
            }
        }
        if up.contains("BEGIN") && !up.contains("BEGIN\n") && up.trim() == "BEGIN" {
            self.in_txn = true;
            return Some(Ok(String::new()));
        }
        if up.trim() == "BEGIN;" || up.trim() == "BEGIN" {
            self.in_txn = true;
            return Some(Ok(String::new()));
        }
        if up.trim() == "COMMIT;" || up.trim() == "COMMIT" {
            self.skin_principal_local = None;
            self.in_txn = false;
            return Some(Ok(String::new()));
        }
        // The daemon's setup SQL (definitions, owners, grants on the helpers) names
        // the helpers without calling them.
        let calling = !up.contains("CREATE FUNCTION")
            && !up.contains("CREATE OR REPLACE")
            && !up.contains("ON FUNCTION K2.");
        if calling && up.contains("K2.SET_PRINCIPAL") {
            if let Some(arg) = nth_sql_string(sql, 0) {
                if uuid::Uuid::parse_str(&arg).is_err() {
                    return Some(Err(format!(
                        "invalid input syntax for type uuid: \"{arg}\""
                    )));
                }
                self.apply_set_config(&arg, true);
                return Some(Ok(String::new()));
            }
        }
        if calling && up.contains("K2.CLEAR_PRINCIPAL") {
            self.apply_set_config("", true);
            return Some(Ok(String::new()));
        }
        if calling && up.contains("K2.PRINCIPAL_HYGIENE") {
            let empty = self.skin_principal_now().is_empty();
            return Some(Ok(if empty { "t".into() } else { "f".into() }));
        }
        if calling && up.contains("K2.SKIN_UID()") {
            let now = self.skin_principal_now();
            if now.is_empty() {
                return Some(Ok(String::new()));
            }
            return Some(Ok(now));
        }
        if calling && up.contains("SET_CONFIG") && sql.contains("k2.skin_principal") {
            let val = nth_sql_string(sql, 1).unwrap_or_default();
            let is_local = if let Some(idx) = up.rfind(',') {
                up[idx..].contains("TRUE")
            } else {
                true
            };
            self.apply_set_config(&val, is_local);
            return Some(Ok(val));
        }
        None
    }

    /// One `psql -c` string, the way real psql prints it: command tags
    /// (`SET`, `CREATE TABLE`, `INSERT 0 1`, …) unless `-q`, rows from
    /// RETURNING / SELECT. Lock / PREPARE / EXECUTE are the guest doors.
    pub(crate) fn exec_psql_c(
        &mut self,
        db: Option<&str>,
        sql: &str,
        quiet: bool,
    ) -> Result<String, String> {
        let t = sql.trim();
        let up = t.to_ascii_uppercase();
        let tag = |s: &str| if quiet { String::new() } else { s.to_string() };
        if up.starts_with("SET ") {
            return Ok(tag("SET"));
        }
        if up.starts_with("CREATE TEMP TABLE PG_TEMP.K2_PRINCIPAL_LOCK") {
            self.guest_principal = nth_sql_string(t, 0);
            return Ok(tag("CREATE TABLE\nINSERT 0 1\nGRANT"));
        }
        if up.starts_with("PREPARE ") {
            self.prepared = up.find(" AS ").map(|i| t[i + 4..].to_string());
            return Ok(tag("PREPARE"));
        }
        // The App-session lane's definer wrapper: made after the PREPARE,
        // and its call runs the prepared statement (a write's command tag is
        // one of its rows, so it shows even with -q).
        if up.starts_with("DO $K2G") {
            return Ok(tag("DO"));
        }
        let wrapper = up.starts_with("SELECT * FROM PG_TEMP.K2_GUEST(");
        let stmt = if up.starts_with("EXECUTE ") || wrapper {
            self.prepared.clone().unwrap_or_default()
        } else {
            t.to_string()
        };
        let su = stmt.trim_start().to_ascii_uppercase();
        let write = ["INSERT", "UPDATE", "DELETE"]
            .into_iter()
            .find(|k| su.starts_with(k));
        let out = self.exec_sql(db, &stmt)?;
        let Some(kind) = write else {
            return Ok(out);
        };
        let returning = su.contains("RETURNING");
        let n = if returning {
            out.lines().filter(|l| !l.trim().is_empty()).count()
        } else {
            1
        };
        let mut parts = Vec::new();
        if returning && !out.is_empty() {
            parts.push(out);
        }
        if !quiet || (wrapper && !returning) {
            parts.push(if kind == "INSERT" {
                format!("INSERT 0 {n}")
            } else {
                format!("{kind} {n}")
            });
        }
        Ok(parts.join("\n"))
    }

    pub(crate) fn exec_sql(&mut self, db: Option<&str>, sql: &str) -> Result<String, String> {
        let trimmed = sql.trim();
        if trimmed.is_empty() {
            return Ok(String::new());
        }
        // Multi-statement scripts (tests 10–11): run each piece. Never
        // split CREATE FUNCTION bodies.
        {
            let up = trimmed.to_ascii_uppercase();
            let helper_call = !up.contains("CREATE FUNCTION")
                && !up.contains("CREATE OR REPLACE")
                && !up.contains("ON FUNCTION K2.")
                && (up.contains("K2.SET_PRINCIPAL")
                    || up.contains("K2.CLEAR_PRINCIPAL")
                    || up.contains("K2.PRINCIPAL_HYGIENE")
                    || up.contains("K2.SKIN_UID")
                    || (up.contains("SET_CONFIG") && trimmed.contains("k2.skin_principal")));
            if helper_call && trimmed.contains(';') {
                let mut last = String::new();
                for part in split_simple_sql(trimmed) {
                    last = self.exec_sql(db, &part)?;
                }
                return Ok(last);
            }
        }
        if let Some(r) = self.exec_k2_helpers(trimmed) {
            return r;
        }
        // `pg_role_exists` (role rotation, App handover).
        if let Some(rest) = trimmed.strip_prefix("SELECT rolname FROM pg_roles WHERE rolname = ") {
            let name = rest.trim_end_matches(';').trim().trim_matches('\'').replace("''", "'");
            return Ok(if self.roles.iter().any(|r| r == &name) { name } else { String::new() });
        }
        if trimmed.to_ascii_uppercase().starts_with("ALTER ROLE")
            && trimmed.to_ascii_uppercase().contains("PASSWORD")
            && !trimmed.trim_end_matches(';').contains(';')
        {
            self.role_sql.push(trimmed.to_string());
            return Ok(String::new());
        }
        if let Some(name) = extract_quoted_after(trimmed, "CREATE DATABASE") {
            if !self.dbs.iter().any(|d| d == &name) {
                self.dbs.push(name);
            }
            return Ok(String::new());
        }
        if let Some(name) = extract_quoted_after(trimmed, "CREATE ROLE") {
            if trimmed.to_ascii_uppercase().contains("SUPERUSER")
                && !trimmed.to_ascii_uppercase().contains("NOSUPERUSER")
            {
                return Err("refusing SUPERUSER in CREATE ROLE".into());
            }
            for name in extract_all_create_roles(trimmed) {
                if !self.roles.iter().any(|r| r == &name) {
                    self.roles.push(name);
                }
            }
            if !self.roles.iter().any(|r| r == &name) {
                self.roles.push(name);
            }
            self.role_sql.push(trimmed.to_string());
            return Ok(String::new());
        }
        let up = trimmed.to_ascii_uppercase();
        if trimmed.contains("_k2_store") && up.contains("CREATE TABLE") {
            self.tables
                .insert((db.unwrap_or("postgres").to_string(), "_k2_store".into()));
        }
        if up.contains("CREATE POLICY") {
            for role in extract_policy_to_roles(trimmed) {
                let skip = role.eq_ignore_ascii_case("public")
                    || role.eq_ignore_ascii_case("current_user")
                    || role.eq_ignore_ascii_case("session_user")
                    || role.eq_ignore_ascii_case("current_role");
                if skip {
                    continue;
                }
                if !self.roles.iter().any(|r| r == &role) {
                    return Err(format!("role \"{role}\" does not exist"));
                }
            }
            return Ok(String::new());
        }
        let db_name_early = db.unwrap_or("postgres");
        if trimmed.contains("_k2_store") && up.contains("CREATE TABLE") {
            self.tables
                .insert((db_name_early.to_string(), "_k2_store".into()));
        }
        if up.contains("PG_ROLES") {
            if let Some(name) = nth_sql_string(trimmed, 0) {
                if self.roles.iter().any(|r| r == &name) {
                    return Ok(name);
                }
            }
            return Ok(String::new());
        }
        if up.contains("ALTER SYSTEM SET") {
            for stmt in trimmed.split(';') {
                let s = stmt.trim();
                if s.is_empty() {
                    continue;
                }
                let su = s.to_ascii_uppercase();
                if !su.contains("ALTER SYSTEM SET") {
                    continue;
                }
                if let Some((name, value)) = parse_alter_system(s) {
                    self.gucs.insert(name, value);
                }
            }
            return Ok(String::new());
        }
        if up.contains("PG_SETTINGS")
            || (up.contains("CURRENT_SETTING")
                && !sql.contains("k2.skin_principal")
                && !up.contains("CREATE FUNCTION"))
        {
            let mut lines = Vec::new();
            for (name, _) in GUC_PINNED {
                if let Some(v) = self.gucs.get(*name) {
                    lines.push(format!("{name}|{v}"));
                }
            }
            return Ok(lines.join("\n"));
        }
        if up.contains("SHOW SERVER_VERSION_NUM") {
            return Ok("160003".into());
        }
        if up.contains("SELECT 1") {
            return Ok("1".into());
        }
        if trimmed.to_ascii_uppercase().contains("PG_DATABASE_SIZE") {
            return Ok("8192".into());
        }
        let db_name = db.unwrap_or("postgres");
        if trimmed.contains("_k2_migrations") {
            let up = trimmed.to_ascii_uppercase();
            if up.starts_with("SELECT") {
                let sep = self.select_field_sep;
                let vers = self.migrations.entry(db_name.to_string()).or_default();
                if up.contains("CHECKSUM") {
                    return Ok(vers
                        .iter()
                        .map(|(v, c)| {
                            if up.contains("APPLIED_AT") {
                                format!("{v}{sep}{c}{sep}2026-01-01 00:00:00+00")
                            } else {
                                format!("{v}{sep}{c}")
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n"));
                }
                return Ok(vers
                    .iter()
                    .map(|(v, _)| v.clone())
                    .collect::<Vec<_>>()
                    .join("\n"));
            }
            if up.starts_with("INSERT") {
                if let Some(ver) = nth_sql_string(trimmed, 0) {
                    let checksum = nth_sql_string(trimmed, 1).unwrap_or_default();
                    let vers = self.migrations.entry(db_name.to_string()).or_default();
                    if vers.iter().any(|(v, _)| v == &ver) {
                        return Err(format!(
                            "duplicate key value violates unique constraint \"_k2_migrations_pkey\""
                        ));
                    }
                    vers.push((ver, checksum));
                }
                return Ok(String::new());
            }
            return Ok(String::new());
        }
        if trimmed.contains("_k2_store") {
            return self.exec_store(db_name, trimmed);
        }
        self.exec_dump(db_name, trimmed)
    }

    fn exec_dump(&mut self, db: &str, sql: &str) -> Result<String, String> {
        let up = sql.to_ascii_uppercase();
        if up.contains("CREATE TABLE") {
            if let Some(name) = extract_create_table_name(sql) {
                self.tables
                    .insert((db.to_string(), name.to_ascii_lowercase()));
            }
            return Ok(String::new());
        }
        if up.contains("TO_REGCLASS") || up.contains("REGCLASS") {
            if let Some(reg) = nth_sql_string(sql, 0) {
                let name = reg
                    .rsplit('.')
                    .next()
                    .unwrap_or(&reg)
                    .trim()
                    .to_ascii_lowercase();
                if self.tables.contains(&(db.to_string(), name.clone())) {
                    return Ok(name);
                }
            }
            return Ok(String::new());
        }
        if up.contains("PG_ATTRIBUTE") {
            let name = nth_sql_string(sql, 0)
                .unwrap_or_default()
                .to_ascii_lowercase();
            if self.missing_id.contains(&(db.to_string(), name.clone())) {
                return Ok(String::new());
            }
            if self.tables.contains(&(db.to_string(), name)) {
                return Ok("id".into());
            }
            return Ok(String::new());
        }
        if up.contains("PG_CLASS") && up.contains("RELKIND") && !up.contains("PG_ATTRIBUTE") {
            let mut names: Vec<String> = self
                .tables
                .iter()
                .filter(|(d, n)| d == db && !n.starts_with("_k2_"))
                .map(|(_, n)| n.clone())
                .collect();
            names.sort();
            return Ok(names.join("\n"));
        }
        let table = extract_public_table(sql).unwrap_or_default();
        if table.is_empty() {
            return Ok(String::new());
        }
        if !self.tables.contains(&(db.to_string(), table.clone())) {
            return Err(format!("relation \"{table}\" does not exist"));
        }
        let id = extract_id_text(sql);
        if up.starts_with("INSERT") {
            // `("id", …) VALUES ('b', …)`: the first literal is the id.
            let rid = id
                .clone()
                .or_else(|| {
                    let at = up.find("VALUES")?;
                    if sql[..at].contains("\"id\"") {
                        nth_sql_string(&sql[at..], 0)
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| "new".into());
            let row = serde_json::json!({ "id": rid });
            self.dump_rows
                .entry((db.to_string(), table.clone()))
                .or_default()
                .insert(rid.clone(), row.clone());
            return Ok(row.to_string());
        }
        if up.starts_with("UPDATE") {
            let Some(rid) = id else {
                return Ok(String::new());
            };
            let map = self
                .dump_rows
                .entry((db.to_string(), table.clone()))
                .or_default();
            if let Some(existing) = map.get_mut(&rid) {
                if let Some(obj) = existing.as_object_mut() {
                    obj.insert("id".into(), serde_json::json!(rid));
                }
                return Ok(existing.to_string());
            }
            return Ok(String::new());
        }
        if up.starts_with("DELETE") {
            let Some(rid) = id else {
                return Ok(String::new());
            };
            if let Some(row) = self
                .dump_rows
                .entry((db.to_string(), table.clone()))
                .or_default()
                .remove(&rid)
            {
                return Ok(row.to_string());
            }
            return Ok(String::new());
        }
        if up.contains("ROW_TO_JSON") {
            if let Some(rid) = id {
                if let Some(row) = self
                    .dump_rows
                    .get(&(db.to_string(), table.clone()))
                    .and_then(|m| m.get(&rid))
                {
                    return Ok(row.to_string());
                }
                return Ok(String::new());
            }
            let map = self
                .dump_rows
                .get(&(db.to_string(), table))
                .cloned()
                .unwrap_or_default();
            let mut lines = Vec::new();
            for row in map.values() {
                lines.push(row.to_string());
            }
            return Ok(lines.join("\n"));
        }
        Ok(String::new())
    }

    fn exec_store(&mut self, db: &str, sql: &str) -> Result<String, String> {
        let up = sql.to_ascii_uppercase();
        if up.contains("TO_REGCLASS") || up.contains("REGCLASS") {
            if self.tables.contains(&(db.to_string(), "_k2_store".into())) {
                return Ok("_k2_store".into());
            }
            return Ok(String::new());
        }
        if up.contains("CREATE TABLE") {
            self.tables.insert((db.to_string(), "_k2_store".into()));
            return Ok(String::new());
        }
        if up.starts_with("INSERT")
            || up.starts_with("UPDATE")
            || (up.contains("ON CONFLICT") && up.contains("INSERT"))
        {
            let coll = extract_named(sql, "collection").or_else(|| nth_sql_string(sql, 0));
            let id = extract_named(sql, "id").or_else(|| nth_sql_string(sql, 1));
            let doc = extract_jsonb(sql);
            if let (Some(c), Some(i), Some(d)) = (coll, id, doc) {
                self.store
                    .entry((db.to_string(), c))
                    .or_default()
                    .insert(i, d);
            }
            return Ok(String::new());
        }
        if up.starts_with("SELECT") && up.contains("COLLECTION") {
            // First literal after `collection =` (the query form also has E'\t').
            let coll = up
                .find("COLLECTION =")
                .and_then(|i| nth_sql_string(&sql[i..], 0))
                .or_else(|| nth_sql_string(sql, 0))
                .unwrap_or_default();
            if up.contains(" AND ID") || up.contains(" ID =") {
                let id = nth_sql_string(sql, 1).unwrap_or_default();
                if let Some(doc) = self
                    .store
                    .get(&(db.to_string(), coll))
                    .and_then(|m| m.get(&id))
                {
                    return Ok(doc.to_string());
                }
                return Ok(String::new());
            }
            let map = self
                .store
                .get(&(db.to_string(), coll))
                .cloned()
                .unwrap_or_default();
            if up.contains("ID::TEXT ||") {
                return Ok(map
                    .iter()
                    .map(|(id, doc)| format!("{id}\t{doc}"))
                    .collect::<Vec<_>>()
                    .join("\n"));
            }
            let mut rows = Vec::new();
            for (id, doc) in map {
                rows.push(serde_json::json!({"id": id, "doc": doc}));
            }
            return Ok(serde_json::Value::Array(rows).to_string());
        }
        if up.starts_with("DELETE") {
            let coll = nth_sql_string(sql, 0).unwrap_or_default();
            if let Some(id) = nth_sql_string(sql, 1) {
                if let Some(m) = self.store.get_mut(&(db.to_string(), coll)) {
                    m.remove(&id);
                }
            } else {
                self.store.remove(&(db.to_string(), coll));
            }
            return Ok(String::new());
        }
        Ok(String::new())
    }
}

#[cfg(any(test, feature = "test-util"))]
fn extract_all_create_roles(sql: &str) -> Vec<String> {
    let up = sql.to_ascii_uppercase();
    let mut roles = Vec::new();
    let mut from = 0;
    while let Some(idx) = up[from..].find("CREATE ROLE") {
        let abs = from + idx;
        if let Some(name) = extract_quoted_after(&sql[abs..], "CREATE ROLE") {
            if !roles.iter().any(|r| r == &name) {
                roles.push(name);
            }
        }
        from = abs + 11;
    }
    roles
}

#[cfg(any(test, feature = "test-util"))]
fn extract_policy_to_roles(sql: &str) -> Vec<String> {
    let up = sql.to_ascii_uppercase();
    let mut roles = Vec::new();
    let mut from = 0;
    while let Some(idx) = up[from..].find("CREATE POLICY") {
        let abs = from + idx;
        let after = abs + "CREATE POLICY".len();
        if let Some(to_rel) = up[after..].find(" TO ") {
            let mut rest = sql[after + to_rel + 4..].trim_start();
            loop {
                rest = rest.trim_start();
                if rest.is_empty() {
                    break;
                }
                let ru = rest.to_ascii_uppercase();
                if ru.starts_with("USING") || ru.starts_with("WITH") || rest.starts_with(';') {
                    break;
                }
                if rest.starts_with(',') {
                    rest = &rest[1..];
                    continue;
                }
                if let Some(stripped) = rest.strip_prefix('"') {
                    if let Some(end) = stripped.find('"') {
                        let name = stripped[..end].to_string();
                        if !roles.iter().any(|r| r == &name) {
                            roles.push(name);
                        }
                        rest = &stripped[end + 1..];
                        continue;
                    }
                    break;
                }
                let ident: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                if ident.is_empty() {
                    break;
                }
                if !roles.iter().any(|r| r == &ident) {
                    roles.push(ident.clone());
                }
                rest = &rest[ident.len()..];
            }
        }
        from = after;
    }
    roles
}

#[cfg(any(test, feature = "test-util"))]
fn split_simple_sql(sql: &str) -> Vec<String> {
    sql.split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

#[cfg(any(test, feature = "test-util"))]
fn extract_quoted_after(sql: &str, keyword: &str) -> Option<String> {
    let idx = sql
        .to_ascii_uppercase()
        .find(&keyword.to_ascii_uppercase())?;
    let rest = sql[idx + keyword.len()..].trim_start();
    if let Some(stripped) = rest.strip_prefix('"') {
        let end = stripped.find('"')?;
        return Some(stripped[..end].to_string());
    }
    let ident = rest
        .split(|c: char| c.is_whitespace() || c == ';')
        .next()
        .unwrap_or("");
    if ident.is_empty() {
        None
    } else {
        Some(ident.to_string())
    }
}

#[cfg(any(test, feature = "test-util"))]
fn extract_public_table(sql: &str) -> Option<String> {
    let key = "\"public\".";
    if let Some(idx) = sql.find(key) {
        let rest = sql[idx + key.len()..].strip_prefix('"')?;
        let end = rest.find('"')?;
        return Some(rest[..end].to_ascii_lowercase());
    }
    let trimmed = sql.trim_start();
    let up = trimmed.to_ascii_uppercase();
    if !(up.starts_with("INSERT")
        || up.starts_with("UPDATE")
        || up.starts_with("DELETE")
        || up.starts_with("SELECT"))
    {
        return None;
    }
    for needle in ["INTO ", "UPDATE ", "FROM "] {
        if let Some(idx) = up.find(needle) {
            let rest = trimmed[idx + needle.len()..].trim_start();
            let ident: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.')
                .collect();
            if ident.is_empty() {
                continue;
            }
            let table = ident
                .rsplit_once('.')
                .map(|(_, t)| t)
                .unwrap_or(&ident)
                .to_ascii_lowercase();
            if table != "pg_stat_activity" && table != "pg_namespace" {
                return Some(table);
            }
        }
    }
    None
}

#[cfg(any(test, feature = "test-util"))]
fn extract_id_text(sql: &str) -> Option<String> {
    let up = sql.to_ascii_uppercase();
    let marker = "ID::TEXT";
    let idx = up.find(marker)?;
    nth_sql_string(&sql[idx..], 0)
}

#[cfg(any(test, feature = "test-util"))]
fn extract_create_table_name(sql: &str) -> Option<String> {
    let up = sql.to_ascii_uppercase();
    let idx = up.find("CREATE TABLE")?;
    let mut rest = sql[idx + "CREATE TABLE".len()..].trim_start();
    if rest.len() >= 15 && rest[..15].eq_ignore_ascii_case("IF NOT EXISTS ") {
        rest = rest[15..].trim_start();
    }
    if let Some(stripped) = rest.strip_prefix('"') {
        let end = stripped.find('"')?;
        let name = &stripped[..end];
        if name.eq_ignore_ascii_case("public") {
            let after = stripped[end + 1..].trim_start().strip_prefix('.')?;
            let after = after.strip_prefix('"')?;
            let end = after.find('"')?;
            return Some(after[..end].to_string());
        }
        return Some(name.to_string());
    }
    let ident: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.')
        .collect();
    if ident.is_empty() {
        None
    } else if let Some((_, table)) = ident.rsplit_once('.') {
        Some(table.to_string())
    } else {
        Some(ident)
    }
}

#[cfg(any(test, feature = "test-util"))]
fn nth_sql_string(sql: &str, n: usize) -> Option<String> {
    let mut out = Vec::new();
    let bytes = sql.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\'' {
            i += 1;
            let mut s = String::new();
            while i < bytes.len() {
                if bytes[i] == b'\'' {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                        s.push('\'');
                        i += 2;
                        continue;
                    }
                    break;
                }
                s.push(bytes[i] as char);
                i += 1;
            }
            out.push(s);
        }
        i += 1;
    }
    out.into_iter().nth(n)
}

#[cfg(any(test, feature = "test-util"))]
fn extract_named(_sql: &str, _key: &str) -> Option<String> {
    None
}

#[cfg(any(test, feature = "test-util"))]
fn extract_jsonb(sql: &str) -> Option<serde_json::Value> {
    let start = sql.find('{')?;
    let end = sql.rfind('}')?;
    serde_json::from_str(&sql[start..=end]).ok()
}

#[cfg(any(test, feature = "test-util"))]
fn parse_alter_system(stmt: &str) -> Option<(String, String)> {
    let s = stmt.trim();
    let up = s.to_ascii_uppercase();
    let idx = up.find("ALTER SYSTEM SET")?;
    let rest = s[idx + "ALTER SYSTEM SET".len()..].trim();
    let rest_up = rest.to_ascii_uppercase();
    let sep = rest_up.find(" TO ").or_else(|| rest.find('='))?;
    let name = rest[..sep].trim().to_ascii_lowercase();
    if name.is_empty() {
        return None;
    }
    let mut val = rest[sep..].trim();
    if let Some(stripped) = val.strip_prefix('=') {
        val = stripped.trim();
    } else if val.len() >= 2 && val[..2].eq_ignore_ascii_case("to") {
        val = val[2..].trim();
    }
    let value = val.trim_matches(|c: char| c == '\'' || c == '"' || c == ';');
    if name.is_empty() || value.is_empty() {
        None
    } else {
        Some((name, value.to_string()))
    }
}

/// Recording fake: every effect appends one line to `ops`. ZERO real
/// systemd / apt / network. Optional in-memory Postgres for create /
/// migrate / store unit tests.
#[cfg(any(test, feature = "test-util"))]
pub struct FakeSystemOps {
    pub ops: Mutex<Vec<String>>,
    pub existing_paths: Vec<String>,
    pub query_answers: HashMap<String, String>,
    pub files: Mutex<HashMap<String, Vec<u8>>>,
    pub pg: Mutex<FakePg>,
}

#[cfg(any(test, feature = "test-util"))]
impl Default for FakeSystemOps {
    fn default() -> Self {
        Self {
            ops: Mutex::new(Vec::new()),
            existing_paths: Vec::new(),
            query_answers: HashMap::new(),
            files: Mutex::new(HashMap::new()),
            pg: Mutex::new(FakePg {
                dump_marker: b"FAKE-PG-DUMP".to_vec(),
                ..FakePg::default()
            }),
        }
    }
}

#[cfg(any(test, feature = "test-util"))]
impl FakeSystemOps {
    pub fn record(&self, line: String) {
        self.ops
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(line);
    }
    pub fn recorded(&self) -> Vec<String> {
        self.ops.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
    pub fn baked() -> Self {
        let mut query_answers = HashMap::new();
        query_answers.insert("is-active postgresql".into(), "active".into());
        query_answers.insert(
            "list-units --type=service --state=active --no-legend --plain postgresql@*".into(),
            "postgresql@16-main.service loaded active running PostgreSQL Cluster 16-main".into(),
        );
        query_answers.insert(
            "show postgresql@16-main.service --property=MemoryCurrent,MemoryHigh,MemoryMax,MemoryAccounting".into(),
            "MemoryCurrent=268435456\nMemoryHigh=4294967296\nMemoryMax=6871947673\nMemoryAccounting=yes".into(),
        );
        query_answers.insert(
            "show postgresql --property=MemoryCurrent,MemoryHigh,MemoryMax,MemoryAccounting".into(),
            "MemoryCurrent=0\nMemoryHigh=4294967296\nMemoryMax=6871947673\nMemoryAccounting=yes"
                .into(),
        );
        Self {
            existing_paths: vec![
                PSQL_PATH.to_string(),
                PG_UNIT_PATHS[0].to_string(),
                HELPER_PATH.to_string(),
            ],
            query_answers,
            ..Self::default()
        }
    }
}

#[cfg(any(test, feature = "test-util"))]
impl SystemOps for FakeSystemOps {
    fn write_file(&self, path: &str, contents: &[u8], mode: u32) -> Result<(), String> {
        self.record(format!(
            "write {path} ({} bytes, mode {mode:o})",
            contents.len()
        ));
        self.files
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(path.to_string(), contents.to_vec());
        Ok(())
    }
    fn read_file(&self, path: &str) -> Result<Vec<u8>, String> {
        self.record(format!("read {path}"));
        self.files
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(path)
            .cloned()
            .ok_or_else(|| format!("read {path}: missing"))
    }
    fn create_dir_all(&self, path: &str) -> Result<(), String> {
        self.record(format!("mkdir {path}"));
        Ok(())
    }
    fn remove_path(&self, path: &str) -> Result<(), String> {
        self.record(format!("rm {path}"));
        Ok(())
    }
    fn path_exists(&self, path: &str) -> bool {
        self.existing_paths.iter().any(|p| p == path)
            || self
                .files
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .contains_key(path)
    }
    fn systemctl(&self, args: &[&str]) -> Result<String, String> {
        let line = format!("systemctl {}", args.join(" "));
        if line.contains("apt") {
            return Err("apt-get is forbidden on the sql sidecar".into());
        }
        self.record(line);
        Ok(String::new())
    }
    fn systemctl_query(&self, args: &[&str]) -> String {
        let key = args.join(" ");
        self.record(format!("systemctl? {key}"));
        self.query_answers.get(&key).cloned().unwrap_or_default()
    }
    fn helper_pgnamed(&self) -> Result<(), String> {
        if self.query_answers.contains_key("helper pgnamed") {
            Ok(())
        } else {
            Err("helper_needed: a named Postgres cluster needs k2-root-helper protocol 15 (this box: protocol 14). Run `k2 root-helper update`.".into())
        }
    }
    fn helper_pgrestore(&self) -> Result<(), String> {
        if self.query_answers.contains_key("helper pgrestore") {
            Ok(())
        } else {
            Err(concat!("helper_needed: point-in-time restore of a named Postgres cluster needs k2-root-helper protocol 19 (this box: protocol 18). Run `", k2_core::cli_name!(), " root-helper update`.").into())
        }
    }
    fn helper_pgarchive(&self) -> Result<(), String> {
        if self.query_answers.contains_key("helper pgarchive") {
            Ok(())
        } else {
            Err(concat!("helper_needed: turning WAL archiving on or off on a named Postgres cluster needs k2-root-helper protocol 18 (this box: protocol 17). Run `", k2_core::cli_name!(), " root-helper update`.").into())
        }
    }
    fn run_helper(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        let joined = args.join(" ");
        if joined.contains("apt") {
            return Err("apt-get is forbidden on the sql sidecar".into());
        }
        // A named cluster on a helper older than 15 (the default fake):
        // refused before anything is sent, like the real gate.
        if needs_pgnamed(args) {
            self.helper_pgnamed()?;
        }
        if needs_pgarchive(args) {
            self.helper_pgarchive()?;
        }
        if needs_pgrestore(args) {
            self.helper_pgrestore()?;
        }
        if args.first().copied() == Some("psql") && !helper_psql_argv_ok(&args[1..]) {
            return Err(format!("k2-pg-helper would refuse psql argv: {joined}"));
        }
        // The `pgmajor` verbs answer only what a test set up
        // (`query_answers["helper <argv>"]`); otherwise the box's helper is
        // too old, like a protocol-8 helper on the fleet.
        if matches!(
            args.first().copied(),
            Some("clusters" | "ensure-cluster" | "add-major" | "wal-archive" | "basebackup" | "backups" | "restore-to" | "drop-drill")
        ) {
            return match self.query_answers.get(&format!("helper {joined}")) {
                Some(a) => {
                    self.record(format!("helper {joined} stdin=0"));
                    Ok(a.clone())
                }
                None => Err(format!(
                    "helper_needed: a second Postgres major needs k2-root-helper protocol 9 (fake: no answer for {joined})"
                )),
            };
        }
        if args.contains(&"--cluster") && self.query_answers.contains_key("helper refuses --cluster") {
            return Err("helper_needed: a second Postgres major needs k2-root-helper protocol 9".into());
        }
        self.record(format!(
            "helper {joined} stdin={}",
            stdin.map(|s| s.len()).unwrap_or(0)
        ));
        if args.first().copied() == Some("install-ram-fence") {
            let body = ram_dropin().as_bytes();
            self.write_file(PG_RAM_DROPIN_PATH, body, 0o644)?;
            self.write_file(PG_RAM_TEMPLATE_DROPIN_PATH, body, 0o644)?;
            pin_k2_gucs(&mut self.pg.lock().unwrap_or_else(|p| p.into_inner()).gucs);
            return Ok(String::new());
        }
        if args.first().copied() == Some("systemctl") {
            if args.get(1) == Some(&"is-active") {
                let key = args[1..].join(" ");
                return Ok(self
                    .query_answers
                    .get(&key)
                    .cloned()
                    .unwrap_or_else(|| "active".into()));
            }
            return Ok(String::new());
        }
        let sql = stdin
            .map(|b| String::from_utf8_lossy(b).to_string())
            .unwrap_or_default();
        // Point-in-time restore tests: `psql --cluster <M>-<name>` answers
        // by `query_answers["psql <M>-<name> <db>|<needle>"]` when the SQL
        // holds the needle (the drill's queries).
        if let Some(i) = args.iter().position(|a| *a == "--cluster") {
            let (wire, db) = (args.get(i + 1).copied().unwrap_or(""), args.windows(2).find(|w| w[0] == "-d").map(|w| w[1]).unwrap_or(""));
            let prefix = format!("psql {wire} {db}|");
            let mut hits: Vec<(&String, &String)> =
                self.query_answers.iter().filter(|(k, _)| k.strip_prefix(&prefix).is_some_and(|n| sql.contains(n))).collect();
            hits.sort();
            if let Some((_, a)) = hits.first() {
                self.pg.lock().unwrap_or_else(|p| p.into_inner()).helper_sql.push(sql.clone());
                self.record(format!("psql {wire} {db} {}", sql.lines().next().unwrap_or("")));
                return Ok((*a).clone());
            }
        }
        // A cluster's health query (`k2 db clusters --health`): the answer a
        // test set up, as a running Postgres would give it.
        if sql == crate::cluster::HEALTH_SQL {
            if let Some(a) = self.query_answers.get("helper health") {
                return Ok(a.clone());
            }
        }
        let mut pg = self.pg.lock().unwrap_or_else(|p| p.into_inner());
        if !sql.is_empty() {
            pg.helper_sql.push(sql.clone());
        }
        let db = args
            .windows(2)
            .find(|w| w[0] == "-d")
            .map(|w| w[1].to_string());
        if args.first().copied() == Some("psql") {
            pg.helper_psql.push((db.clone().unwrap_or_default(), sql.clone()));
        }
        if sql.contains("k2_internal_no_guest") {
            pg.sealed.insert(db.clone().unwrap_or_default());
        }
        pg.exec_sql(db.as_deref(), &sql)
    }
    /// The test double keeps the psql argv the role runs had, so the tests
    /// that read the recorded calls read the same lines.
    fn run_sql(&self, c: &super::ops::one_query::RoleSql<'_>, sql: &str) -> Result<Vec<u8>, String> {
        self.record(format!("one-query {}@{}:{}", c.user, c.db, c.port));
        // The emulated Postgres has no pg_db_role_setting: the settings
        // check after a migration is the real-Postgres tests' to prove.
        if sql == super::ops::one_query::SETTINGS_SQL {
            return Ok(Vec::new());
        }
        let sql = sql.split("\n;\nSET CONSTRAINTS ALL IMMEDIATE;\nDO $k2settings$").next().unwrap_or(sql);
        let port = c.port.to_string();
        let set_sql = c.set_role.map(|r| format!("SET ROLE {}", super::ops::pg_quote_ident(r)));
        let (args, stdin) = super::ops::role_psql_args(&port, c.db, c.user, set_sql.as_deref(), sql);
        self.run_cmd(c.psql, &args, &[("PGPASSWORD", c.password)], stdin)
    }
    fn run_cmd(
        &self,
        cmd: &str,
        args: &[&str],
        _env: &[(&str, &str)],
        stdin: Option<&[u8]>,
    ) -> Result<Vec<u8>, String> {
        self.record(format!("cmd {cmd} {}", args.join(" ")));
        if cmd.ends_with("pg_dump") {
            let dest = args
                .windows(2)
                .find(|w| w[0] == "-f")
                .map(|w| w[1].to_string());
            let marker = self
                .pg
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .dump_marker
                .clone();
            if let Some(path) = dest {
                self.files
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(path, marker.clone());
            }
            return Ok(marker);
        }
        if cmd.ends_with("pg_restore") {
            let dump_path = args.last().copied().unwrap_or("");
            let bytes = self
                .files
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(dump_path)
                .cloned()
                .or_else(|| std::fs::read(dump_path).ok())
                .unwrap_or_default();
            let sql = String::from_utf8_lossy(&bytes).into_owned();
            if sql.trim().is_empty() {
                return Ok(Vec::new());
            }
            let db = args
                .windows(2)
                .find(|w| w[0] == "-d")
                .map(|w| w[1].to_string());
            let mut pg = self.pg.lock().unwrap_or_else(|p| p.into_inner());
            return pg.exec_sql(db.as_deref(), &sql).map(|s| s.into_bytes());
        }
        let db = args
            .windows(2)
            .find(|w| w[0] == "-d")
            .map(|w| w[1].to_string());
        let mut pg = self.pg.lock().unwrap_or_else(|p| p.into_inner());
        let cs: Vec<&str> = args
            .windows(2)
            .filter(|w| w[0] == "-c")
            .map(|w| w[1])
            .collect();
        if !cs.is_empty() {
            // Real psql: once any `-c` is given, stdin is never read. Each
            // `-c` prints its own output (tags unless `-q`); the first
            // failure stops the run (ON_ERROR_STOP) with psql's error shape.
            let quiet = args.contains(&"-q");
            pg.guest_principal = None;
            pg.prepared = None;
            let mut out: Vec<String> = Vec::new();
            for c in cs {
                pg.psql_sql.push(c.to_string());
                match pg.exec_psql_c(db.as_deref(), c, quiet) {
                    Ok(o) if o.is_empty() => {}
                    Ok(o) => out.push(o),
                    Err(e) => {
                        // `-v VERBOSITY=verbose`: psql puts the SQLSTATE first.
                        let state = if !args.contains(&"VERBOSITY=verbose") {
                            ""
                        } else if e.starts_with("relation ") {
                            "42P01: "
                        } else if e.starts_with("role ") {
                            "42704: "
                        } else {
                            "XX000: "
                        };
                        return Err(format!(
                            "{cmd} {}: exit Some(1): ERROR:  {state}{e}",
                            args.join(" ")
                        ))
                    }
                }
            }
            return Ok(out.join("\n").into_bytes());
        }
        let sql = stdin
            .map(|b| String::from_utf8_lossy(b).to_string())
            .unwrap_or_default();
        if !sql.is_empty() {
            pg.psql_sql.push(sql.clone());
        }
        pg.exec_sql(db.as_deref(), &sql).map(|s| s.into_bytes())
    }
    fn sleep_ms(&self, _ms: u64) {}
}

/// Distro packages + unit present (bake `--with-db`). Never apt-get.
pub fn is_baked(ops: &dyn SystemOps) -> bool {
    ops.path_exists(PSQL_PATH) && PG_UNIT_PATHS.iter().any(|p| ops.path_exists(p))
}

/// The single capability gate for the SQL sidecar (D4): V1 runs on
/// **Linux deployments only**. RUNTIME `cfg!`, not a compile-time
/// `#[cfg]` on the module — compiles + unit-tests on macOS.
pub fn sql_supported() -> bool {
    cfg!(target_os = "linux")
}

#[cfg(test)]
mod helper_absent_tests {
    use super::*;

    /// Without the root helper the database is refused, saying how to
    /// install it; the legacy pg helper is never tried.
    #[test]
    fn without_the_root_helper_the_database_is_refused_with_how_to_install_it() {
        // The test seam's helper state is "missing" unless a test sets one.
        let e = RealSystemOps.run_helper(&["psql", "-d", "postgres", "-tA"], Some(b"SELECT 1;")).unwrap_err();
        assert!(e.starts_with("helper_needed: the database needs k2-root-helper protocol"), "{e}");
        assert!(!e.contains("k2-pg-helper"), "{e}");
    }
}
