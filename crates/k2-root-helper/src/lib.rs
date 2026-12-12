//! `/usr/local/libexec/k2-root-helper` — K2's one root door on Linux
//! (`prd-k2-root-helper-v1`).
//!
//! `sudo -n /usr/local/libexec/k2-root-helper <namespace> <verb> [<token>…]`
//!
//! One call, in order (§5.3):
//! 1. argv must parse exactly against the verb catalog (`k2-root-proto`);
//! 2. euid 0 (except `helper version`);
//! 3. stdin only for verbs that declare it, up to the verb's cap;
//! 4. `daemon`-class verbs: the caller must be the daemon's main process
//!    (exit 77 otherwise, §6);
//! 5. mutating verbs take `flock(/run/k2-root-helper.lock)` (30 s);
//! 6. the verb runs; stdout is one JSON object (or the 32-byte KEK);
//! 7. one audit line (never stdin, never a key, never a password).
//!
//! A bug in any namespace is a root bug: changes here need two
//! independent reviewers, one of them a security pass (Q10).
// Server-only feature (Linux boxes); not shipped on personal Windows machines.
#![cfg(unix)]

pub mod agents;
pub mod agents_badge;
pub mod agents_nft;
pub mod agents_scope;
pub mod agents_scope_policy;
pub mod apps;
#[cfg(target_os = "linux")]
pub mod badge_selftest;
#[cfg(target_os = "linux")]
pub mod badge_sys;
pub mod caller;
pub mod compliance;
pub mod core;
pub mod creds;
pub mod ctx;
pub mod daemon_unit;
pub mod desktop;
pub mod front;
pub mod fsx;
pub mod hosted_claim;
pub mod keep;
pub mod login;
pub mod mail;
pub mod mail_data;
pub mod owner_reset;
pub mod pg;
pub mod pg_major;
pub mod pg_dual;
pub mod pg_restore;
pub mod server_home;
pub mod sew;
pub mod sew_teardown;
pub mod podman;
pub mod root_exec;
pub mod sys;

#[cfg(test)]
mod tests;

// The kernel checks on a real kernel: root only, `#[ignore]`, for the isolation box.
#[cfg(all(test, target_os = "linux"))]
mod badge_root_tests;
#[cfg(all(test, target_os = "linux"))]
mod x11_dir_root_tests;

use std::io::Read;

use k2_root_proto::verbs::{exit, Class, Verb};

use ctx::{Ctx, Fail, HResult};

/// The marker a signed build must carry exactly once (§9.1, §9.2 rule 4).
#[cfg(target_arch = "x86_64")]
#[used]
pub static BUILD_MARKER: &str = concat!(
    "K2_ROOT_HELPER_BUILD v=",
    env!("K2_PRODUCT_VERSION"),
    " proto=26 arch=x86_64;"
);
#[cfg(target_arch = "aarch64")]
#[used]
pub static BUILD_MARKER: &str = concat!(
    "K2_ROOT_HELPER_BUILD v=",
    env!("K2_PRODUCT_VERSION"),
    " proto=26 arch=aarch64;"
);

/// Present only in a `test-keys` build; release signing refuses it.
#[cfg(feature = "test-keys")]
#[used]
pub static TEST_KEYS_FLAG: &str = "K2_ROOT_HELPER_TEST_KEYS_ENABLED";

/// A kernel checks test build (`badge-test-bad-pin`): the signing script
/// refuses a binary that carries this string.
#[cfg(feature = "badge-test-bad-pin")]
#[used]
pub static BADGE_TEST_FLAG: &str = "K2_ROOT_HELPER_TEST_KEYS_ENABLED badge-test-bad-pin";

/// Referenced from `helper version` so the linker keeps the flag string.
pub fn test_keys_flag() -> Option<&'static str> {
    #[cfg(feature = "test-keys")]
    {
        Some(TEST_KEYS_FLAG)
    }
    #[cfg(not(feature = "test-keys"))]
    {
        None
    }
}

/// What one call produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub code: i32,
    pub stdout: Vec<u8>,
    /// One short line (empty on success).
    pub stderr: String,
}

/// Read stdin for a verb: nothing unless it declares a cap; refuse more
/// than the cap.
pub fn read_stdin(verb: &Verb, mut r: impl Read) -> HResult<Vec<u8>> {
    let Some(cap) = verb.stdin_cap() else {
        return Ok(Vec::new());
    };
    let mut buf = Vec::new();
    (&mut r)
        .take(cap as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|_| Fail::io("read stdin failed"))?;
    if buf.len() > cap {
        return Err(Fail::argv("stdin too large"));
    }
    Ok(buf)
}

/// The exclusive helper lock (held until drop).
pub struct Lock {
    _file: std::fs::File,
}

/// One lock per namespace (`/run/k2-root-helper.<ns>.lock`): a long mail
/// snapshot never makes a Postgres restart or a keep call "busy" (review).
pub fn take_lock(ctx: &Ctx, ns: &str) -> HResult<Lock> {
    use std::os::fd::AsRawFd;
    let d = ctx
        .dir(k2_root_proto::paths::LOCK_DIR)
        .map_err(|e| Fail::io_err("open /run", e))?;
    let name = format!("k2-root-helper.{ns}.lock");
    let name = std::ffi::OsStr::new(&name);
    let f = match d.kind(name).map_err(|e| Fail::io_err("stat lock", e))? {
        fsx::Kind::Missing => match d.create_excl(name) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => open_lock(&d, name)?,
            Err(e) => return Err(Fail::io_err("create lock", e)),
        },
        fsx::Kind::File => open_lock(&d, name)?,
        _ => return Err(Fail::state("lock path is not a regular file")),
    };
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_millis(ctx.lock_timeout_ms);
    loop {
        // SAFETY: fd owned by f.
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Lock { _file: f });
        }
        if std::time::Instant::now() >= deadline {
            return Err(Fail::state("busy: another helper call holds the lock"));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

fn open_lock(d: &fsx::Dir, name: &std::ffi::OsStr) -> HResult<std::fs::File> {
    use std::ffi::CString;
    use std::os::fd::FromRawFd;
    use std::os::unix::ffi::OsStrExt;
    let c = CString::new(name.as_bytes()).map_err(|_| Fail::io("lock name"))?;
    // SAFETY: valid dirfd and name; O_NOFOLLOW refuses a planted link.
    let fd = unsafe {
        libc::openat(
            d.raw(),
            c.as_ptr(),
            libc::O_RDWR | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(Fail::io_err("open lock", std::io::Error::last_os_error()));
    }
    // SAFETY: fresh fd.
    Ok(unsafe { std::fs::File::from_raw_fd(fd) })
}

fn dispatch(
    ctx: &Ctx,
    verb: &Verb,
    stdin: &[u8],
    who: &caller::Caller,
) -> HResult<Option<serde_json::Value>> {
    let user = || caller::require_daemon(who);
    Ok(match verb {
        Verb::HelperVersion => Some(core::version_json(ctx)),
        Verb::HelperSelfUpdate => Some(core::self_update(ctx, stdin)?),
        Verb::HelperSelfRollback => Some(core::self_rollback(ctx)?),
        Verb::HelperLegacyRetire(which) => Some(core::legacy_retire(ctx, *which)?),
        Verb::HelperAuditTail => Some(core::audit_tail(ctx)?),
        Verb::HelperCliRefresh => Some(core::cli_refresh(ctx, who)?),
        Verb::HelperHostedClaimRemove => Some(hosted_claim::remove(ctx)?),

        Verb::MailEnsureUser => mail::ensure_user(ctx).map(|_| None)?,
        Verb::MailMkdir(t) => mail::mkdir(ctx, *t).map(|_| None)?,
        Verb::MailChown(t) => mail::chown(ctx, *t).map(|_| None)?,
        Verb::MailTighten(t) => Some(mail::tighten(ctx, *t)?),
        Verb::MailStoreState => Some(mail::store_state(ctx)?),
        Verb::MailRenderUnit => mail::render_unit(ctx, stdin).map(|_| None)?,
        Verb::MailRenderDropin => mail::render_dropin(ctx).map(|_| None)?,
        Verb::MailInstallBin => Some(mail::install_bin(ctx, stdin)?),
        Verb::MailSystemctl(w) => mail::systemctl(ctx, *w).map(|_| None)?,
        Verb::MailRemove(t) => mail::remove(ctx, *t).map(|_| None)?,
        Verb::MailUsage => Some(mail::usage(ctx)?),
        Verb::MailSnapshotData => Some(mail::snapshot(ctx)?),
        Verb::MailRestoreData => Some(mail::restore(ctx)?),

        Verb::PgSystemctl { op, now, unit } => pg::systemctl(ctx, *op, *now, unit).map(|_| None)?,
        Verb::PgDaemonReload => pg::daemon_reload(ctx).map(|_| None)?,
        Verb::PgInstallRamFence => Some(pg::install_ram_fence(ctx)?),
        Verb::PgPsql { db, flags, cluster, name } => pg::psql(ctx, db, *flags, *cluster, name.as_ref(), stdin).map(|_| None)?,
        Verb::PgHbaApp { add, id } => Some(pg::hba_app(ctx, *add, id)?),
        Verb::PgClusters => Some(pg_major::clusters(ctx)?),
        Verb::PgAddMajor { major, dry_run } => Some(pg_major::add_major(ctx, *major, *dry_run)?),
        Verb::PgEnsureCluster { major, port } => Some(pg_major::ensure_cluster(ctx, *major, *port)?),
        Verb::PgEnsureNamed { major, name, port, wal_archive } => Some(pg_major::ensure_named(ctx, *major, name, *port, *wal_archive)?),
        Verb::PgNamedSystemctl { op, major, name } => Some(pg_major::systemctl_named(ctx, *op, *major, name)?),
        Verb::PgNamedArchive { major, name, on } => Some(pg_major::archive_named(ctx, *major, name, *on)?),
        Verb::PgBaseBackup { major, name } => Some(pg_restore::basebackup(ctx, *major, name)?),
        Verb::PgBackups { major, name } => Some(pg_restore::backups(ctx, *major, name)?),
        Verb::PgRestoreTo { major, name, new_name, target, drill } => {
            Some(pg_restore::restore_to(ctx, *major, name, new_name, *target, *drill)?)
        }
        Verb::PgDropDrill { major, name } => Some(pg_restore::drop_drill(ctx, *major, name)?),
        Verb::PgStartConf { major, auto } => Some(pg_major::start_conf(ctx, *major, *auto)?),
        Verb::PgInstallSlice => Some(pg_major::install_slice(ctx)?),
        Verb::PgCopyRoles { from, to, dry_run } => Some(pg_major::copy_roles(ctx, *from, *to, *dry_run, stdin)?),
        Verb::PgMoveDump { from, to, db, tag, schema_only } => Some(pg_major::move_dump(ctx, *from, *to, db, tag, *schema_only)?),
        Verb::PgMoveRestore { to, db, tag, keep_force_off } => {
            Some(pg_major::move_restore(ctx, *to, db, tag, *keep_force_off, stdin)?)
        }
        Verb::PgMoveFileRemove { db, tag } => Some(pg_major::move_file_remove(ctx, db, tag)?),
        Verb::PgAllowConn { major, db, mode } => Some(pg_major::allow_conn(ctx, *major, db, *mode)?),
        Verb::PgDropDb { major, db } => Some(pg_major::drop_db(ctx, *major, db)?),
        Verb::PgLogicalConf { major, wal_keep_mb, if_logical } => Some(pg_dual::logical_conf(ctx, *major, *wal_keep_mb, *if_logical)?),
        Verb::PgForceRls { major, db } => Some(pg_dual::force_rls(ctx, *major, db, stdin)?),
        Verb::PgDual { op, from, to, db, id } => Some(pg_dual::run(ctx, *op, *from, *to, db, id, stdin)?),

        Verb::KeepStatus => Some(keep::status(ctx, who.user.as_deref())?),
        Verb::KeepKekInit => keep::kek_init(ctx, &user()?).map(|_| None)?,
        Verb::KeepKekGet => keep::kek_get(ctx, &user()?).map(|_| None)?,
        Verb::KeepKekStage => keep::kek_stage(ctx, &user()?).map(|_| None)?,
        Verb::KeepKekCommit => keep::kek_commit(ctx, &user()?).map(|_| None)?,
        Verb::KeepKekAbort => keep::kek_abort(ctx, &user()?).map(|_| None)?,
        Verb::KeepGenGet => Some(keep::gen_get(ctx, who.user.as_deref())?),
        Verb::KeepGenBump => Some(keep::gen_bump(ctx, &user()?)?),

        Verb::DaemonHandoffDropinInstall => Some(daemon_unit::handoff_dropin_set(ctx, who, true)?),
        Verb::DaemonHandoffDropinRemove => Some(daemon_unit::handoff_dropin_set(ctx, who, false)?),

        Verb::AppsStatus => Some(apps::status(ctx)?),
        Verb::AppsEnsureUser => Some(apps::ensure_user(ctx)?),
        Verb::AppsEnsureProcessUser => Some(apps::ensure_process_user(ctx)?),
        Verb::AppsSubid => Some(apps::subid(ctx)?),
        Verb::AppsLinger(on) => Some(apps::linger(ctx, *on)?),
        Verb::AppsDelegate(on) => Some(apps::delegate(ctx, *on)?),
        Verb::AppsIoCost(on) => Some(apps::io_cost(ctx, *on)?),
        Verb::AppsReservePorts(on) => Some(apps::reserve_ports(ctx, *on)?),
        Verb::AppsNftApply { gw, px, db } => Some(apps::nft_apply(ctx, *gw, *px, *db)?),
        Verb::AppsNftRemove => Some(apps::nft_remove(ctx)?),
        Verb::AppsNftApp { id, gw, box_ports, db_ports } => Some(apps::nft_app(ctx, id, *gw, box_ports, db_ports.as_deref())?),
        Verb::AppsNftAppRemove(id) => Some(apps::nft_app_remove(ctx, id)?),
        Verb::AppsInstallEngine => Some(apps::install_engine(ctx, stdin)?),
        Verb::AppsLogs { id, deployment, lines } => Some(apps::logs(ctx, id, deployment, *lines)?),
        Verb::AppsPackagesInstall => Some(apps::packages_install(ctx)?),
        Verb::AppsPackagesInstallYouki => Some(apps::packages_install_youki(ctx)?),
        Verb::AppsRuntime(rt) => Some(apps::runtime(ctx, *rt)?),
        Verb::AppsProcessUnit(on) => Some(apps::process_unit_set(ctx, *on)?),
        Verb::AppsApparmor(on) => Some(apps::apparmor(ctx, *on)?),
        Verb::AppsProcessStart(id) => Some(apps::process_start(ctx, id)?),
        Verb::AppsProcessStop(id) => Some(apps::process_stop(ctx, id)?),
        Verb::AppsProcessPurge(id) => Some(apps::process_purge(ctx, id)?),
        Verb::AppsProcessCaps { id, mem_mib, io, devices } => {
            Some(apps::process_caps(ctx, id, *mem_mib, io, devices)?)
        }
        Verb::AppsCoresSlice(n) => Some(apps::cores_slice(ctx, who, *n)?),
        Verb::AppsBudget(b) => Some(apps::budget(ctx, *b)?),
        Verb::AppsUnprep => Some(apps::unprep(ctx, who)?),

        Verb::Sew(v) => Some(sew::run(ctx, v, stdin, who)?),
        Verb::AppsPodmanInstall => Some(podman::install(ctx, stdin)?),
        Verb::AppsPodmanUninstall => Some(podman::uninstall(ctx)?),

        Verb::DesktopPackagesInstall => Some(desktop::packages_install(ctx)?),
        Verb::DesktopX11Dir => Some(desktop::x11_dir(ctx)?),
        Verb::AgentsPlace { ws, pid, start } => Some(agents::place(ctx, who, ws, *pid, *start)?),
        Verb::AgentsCheck => Some(agents::check(ctx, who)?),
        Verb::AgentScope(v) => Some(agents_scope::run(ctx, v, who)?),
        Verb::AgentNft(v) => Some(agents_nft::run(ctx, v, who)?),
        Verb::AgentBadge(v) => Some(agents_badge::run(ctx, v, stdin, who)?),

        Verb::FrontStatus => Some(front::status(ctx)?),
        Verb::FrontInstall => Some(front::install(ctx, who)?),
        Verb::FrontRemove => Some(front::remove(ctx, who)?),
        Verb::FrontHttpStatus => Some(front::status_http(ctx)?),
        Verb::FrontHttpInstall => Some(front::install_http(ctx, who)?),
        Verb::FrontHttpRemove => Some(front::remove_http(ctx, who)?),

        Verb::CredsStatus => Some(creds::status(ctx, who)?),
        Verb::CredsPut(c) => Some(creds::put(ctx, who, c, stdin)?),
        Verb::CredsBind { unit, cred } => Some(creds::bind(ctx, who, unit, cred)?),
        Verb::CredsUnbind { unit, cred } => Some(creds::unbind(ctx, who, unit, cred)?),
        Verb::CredsRestart(u) => Some(creds::restart(ctx, who, u)?),
        Verb::CredsRemove(c) => Some(creds::remove(ctx, who, c)?),

        Verb::ComplianceNftInputPolicy => Some(compliance::nft_input_policy(ctx)?),

        // Protocol 25: an agent's root command, and the server login.
        Verb::Exec(v) => {
            user()?;
            Some(root_exec::run(ctx, v, stdin)?)
        }
        Verb::Login(v) => Some(login::run(ctx, v, stdin, who)?),
    })
}

fn audit(
    ctx: &Ctx,
    verb: Option<&Verb>,
    who: Option<&caller::Caller>,
    code: i32,
    extra: Option<&serde_json::Value>,
) {
    let (ns, name, class) = match verb {
        Some(v) => (v.namespace(), v.audit_name(), v.class().as_str()),
        None => ("?", "refused-argv".to_string(), "-"),
    };
    let caller = who.map(|c| {
        serde_json::json!({"pid": c.pid, "uid": c.uid, "isDaemon": c.is_daemon, "whyNot": c.why_not})
    });
    let mut line = serde_json::json!({
        "ns": ns,
        "verb": name,
        "class": class,
        "caller": caller,
        "result": if code == exit::OK { "ok" } else if code == exit::NOT_DAEMON { "caller_not_daemon" } else { "refused_or_failed" },
        "code": code,
    });
    // Self-update / rollback: from → to, sha, key id. Never stdin.
    if let (Some(Verb::HelperSelfUpdate | Verb::HelperSelfRollback), Some(x)) = (verb, extra) {
        for k in ["from", "to", "sha256", "keyId", "result"] {
            if let Some(v) = x.get(k) {
                line[if k == "result" { "update" } else { k }] = v.clone();
            }
        }
    }
    // The CLI refresh: what it did, from → to, and each retired alias it
    // tended.
    if let (Some(Verb::HelperCliRefresh), Some(x)) = (verb, extra) {
        for k in ["result", "from", "to", "reason", "aliases"] {
            if let Some(v) = x.get(k) {
                line[if k == "result" { "cli" } else { k }] = v.clone();
            }
        }
    }
    // The hosted-claim marker: removed, or already absent.
    if let (Some(Verb::HelperHostedClaimRemove), Some(x)) = (verb, extra) {
        if let Some(r) = x.get("result") {
            line["marker"] = r.clone();
        }
    }
    // Box prep added AppArmor's userspace: say which fixed package.
    if let (Some(Verb::AppsPackagesInstall), Some(x)) = (verb, extra) {
        let p = x.pointer("/apparmor/installed").filter(|p| p.as_array().is_some_and(|a| !a.is_empty()));
        if let Some(p) = p {
            line["apparmorInstalled"] = p.clone();
        }
    }
    // A Sew run answers helper code 0 whatever Sew did: the journal says
    // what Sew exited with, and why when it was not 0 (bounded, cleaned).
    if let (Some(Verb::Sew(_)), Some(x)) = (verb, extra) {
        if let Some(e) = x.get("sewExit") {
            line["sewExit"] = e.clone();
            if let Some(r) = x.get("reason") {
                line["sewReason"] = r.clone();
            }
        }
        // upgrade / rollback: what `systemctl reset-failed` did first.
        if let Some(r) = x.pointer("/resetFailed/result") {
            line["resetFailed"] = r.clone();
        }
    }
    // Stalwart's tree tightened: how many modes changed (0 = already so).
    if let (Some(Verb::MailTighten(_)), Some(x)) = (verb, extra) {
        if let Some(c) = x.get("changed") {
            line["changed"] = c.clone();
        }
    }
    // The virtual desktop's packages: which fixed names were asked for.
    if let (Some(Verb::DesktopPackagesInstall), Some(x)) = (verb, extra) {
        if let Some(p) = x.get("requested") {
            line["packages"] = p.clone();
        }
    }
    // The X socket folder: made, or already there.
    if let (Some(Verb::DesktopX11Dir), Some(x)) = (verb, extra) {
        if let Some(r) = x.get("result") {
            line["x11Dir"] = r.clone();
        }
    }
    // K2's Podman bundle: which build went in (or what came out).
    if let (Some(Verb::AppsPodmanInstall), Some(x)) = (verb, extra) {
        for k in ["installed", "sha256", "arch", "os"] {
            if let Some(v) = x.get(k) {
                line[if k == "installed" { "podman" } else { k }] = v.clone();
            }
        }
    }
    if let (Some(Verb::AppsPodmanUninstall), Some(x)) = (verb, extra) {
        if let Some(v) = x.get("removed") {
            line["removed"] = v.clone();
        }
    }
    // A credential written: how systemd-creds sealed it (--with-key=auto,
    // and whether the box has a TPM2). Never the value or its size class
    // beyond the ciphertext length.
    if let (Some(Verb::CredsPut(_)), Some(x)) = (verb, extra) {
        for k in ["withKey", "tpm2"] {
            if let Some(v) = x.get(k) {
                line[k] = v.clone();
            }
        }
    }
    // The report card's firewall read: how many bytes nft wrote, never
    // the output itself (build pack §4.12).
    if let (Some(Verb::ComplianceNftInputPolicy), Some(x)) = (verb, extra) {
        if let Some(b) = x.get("bytes") {
            line["bytes"] = b.clone();
        }
    }
    // An agent's root command (protocol 25): which run, for which
    // workspace, why (install or a card), the argv (sha256 and the line,
    // capped), and how it ended. Never stdin text, env values or output.
    if let Some(Verb::Exec(k2_root_proto::rootexec::ExecVerb::Run)) = verb {
        if let Some(x) = extra {
            for k in ["runId", "workspace", "approval", "ref", "argvSha256", "argv", "exit", "timed_out", "stopped"] {
                if let Some(v) = x.get(k) {
                    line[k] = v.clone();
                }
            }
        }
    }
    if let Some(Verb::Exec(k2_root_proto::rootexec::ExecVerb::Stop { id })) = verb {
        line["runId"] = serde_json::json!(id);
        if let Some(r) = extra.and_then(|x| x.get("running")) {
            line["running"] = r.clone();
        }
    }
    // The server login: which file changed. Never the password.
    if let (Some(Verb::Login(_)), Some(x)) = (verb, extra) {
        if let Some(c) = x.get("changed") {
            line["changed"] = c.clone();
        }
    }
    if let Some(Verb::PgPsql { db, .. }) = verb {
        line["db"] = serde_json::json!(db.as_str());
    }
    // A move's steps: which database (validated), which tag; what a copy
    // or an install did. Never a role's password.
    match verb {
        Some(
            Verb::PgMoveDump { db, tag, .. }
            | Verb::PgMoveRestore { db, tag, .. }
            | Verb::PgMoveFileRemove { db, tag },
        ) => {
            line["db"] = serde_json::json!(db.as_str());
            line["tag"] = serde_json::json!(tag);
        }
        Some(Verb::PgAllowConn { db, .. } | Verb::PgDropDb { db, .. } | Verb::PgForceRls { db, .. }) => {
            line["db"] = serde_json::json!(db.as_str());
        }
        // A dual-run step: the database and the run id (never the
        // replication password, which only ever arrives on stdin).
        Some(Verb::PgDual { db, id, .. }) => {
            line["db"] = serde_json::json!(db.as_str());
            line["dualId"] = serde_json::json!(id);
        }
        _ => {}
    }
    if let (Some(Verb::PgCopyRoles { .. }), Some(x)) = (verb, extra) {
        line["rolesCreated"] = x["created"].clone();
    }
    if let (Some(Verb::PgAddMajor { .. }), Some(x)) = (verb, extra) {
        for k in ["result", "source", "major"] {
            if let Some(v) = x.get(k) {
                line[k] = v.clone();
            }
        }
    }
    ctx.audit.line(&line.to_string());
}

/// One full call. `stdin` is read only when the verb takes it.
pub fn run(ctx: &Ctx, args: &[&str], stdin: impl Read) -> Outcome {
    let fail = |f: Fail| Outcome {
        code: f.code,
        stdout: Vec::new(),
        stderr: f.msg,
    };
    // The kernel checks' root-only unload (protocol 23): never a catalog
    // verb, so the daemon's sudo rule has no class that reaches it.
    if args == [k2_root_proto::agent_badge::ROOT_UNLOAD_ARG] {
        let out = agents_badge::root_unload(ctx);
        let line = serde_json::json!({ "ns": "agents", "verb": "badge-unload", "class": "root", "code": out.code });
        ctx.audit.line(&line.to_string());
        return out;
    }
    // The owner's off for the agent walls' record default (protocol 26):
    // never a catalog verb, so the daemon's sudo rule has no class that
    // reaches it.
    if args == [k2_root_proto::agent_badge::ROOT_RECORD_OFF_ARG] {
        let out = agents_badge::root_record_off(ctx);
        let line = serde_json::json!({ "ns": "agents", "verb": "agents-record-off", "class": "root", "code": out.code });
        ctx.audit.line(&line.to_string());
        return out;
    }
    // The root owner reset (protocol 24): never a catalog verb, so the
    // daemon's sudo rule has no class that reaches it; it reads stdin itself.
    if k2_root_proto::owner_reset::is_root_entry(args) {
        return owner_reset::run(ctx, args, stdin);
    }
    let verb = match Verb::parse(args) {
        Ok(v) => v,
        Err(e) => {
            audit(ctx, None, None, exit::ARGV, None);
            return fail(Fail::argv(e));
        }
    };
    if verb.needs_root() && ctx.euid != 0 {
        return fail(Fail::state("not running as root (use sudo -n)"));
    }
    // Open verbs record pid/uid (and the daemon user, for keep status);
    // daemon verbs run the full MainPID check. Both happen BEFORE stdin is
    // read, and the lock is taken before it too, so parallel callers can't
    // make root buffer 256 MiB each (security review #8).
    let needs_daemon = verb.class() == Class::Daemon;
    let who = if verb == Verb::HelperVersion {
        caller::Caller {
            pid: 0,
            uid: None,
            user: None,
            is_daemon: false,
            why_not: None,
        }
    } else {
        caller::identify(ctx, needs_daemon)
    };
    if needs_daemon && !who.is_daemon {
        audit(ctx, Some(&verb), Some(&who), exit::NOT_DAEMON, None);
        return fail(Fail::not_daemon());
    }
    let _lock = if verb.takes_lock() {
        match take_lock(ctx, verb.namespace()) {
            Ok(l) => Some(l),
            Err(f) => {
                audit(ctx, Some(&verb), Some(&who), f.code, None);
                return fail(f);
            }
        }
    } else {
        None
    };
    let mut input = match read_stdin(&verb, stdin) {
        Ok(b) => b,
        Err(f) => {
            audit(ctx, Some(&verb), Some(&who), f.code, None);
            return fail(f);
        }
    };
    // An agent's root command: what it was, read before it runs, so a
    // refused or failed run is on the audit line too (protocol 25).
    let exec_note = match &verb {
        Verb::Exec(k2_root_proto::rootexec::ExecVerb::Run) => root_exec::audit_note(&input),
        _ => None,
    };
    let res = dispatch(ctx, &verb, &input, &who);
    // A credential's plaintext (and any other stdin) is wiped once used.
    creds::wipe(&mut input);
    let (code, json, err) = match res {
        Ok(j) => (exit::OK, j, String::new()),
        Err(f) => (f.code, None, f.msg),
    };
    if verb != Verb::HelperVersion && verb != Verb::HelperAuditTail {
        let merged = exec_note.map(|mut n| {
            if let Some(j) = &json {
                for k in ["exit", "timed_out", "stopped"] {
                    if let Some(v) = j.get(k) {
                        n[k] = v.clone();
                    }
                }
            }
            n
        });
        audit(ctx, Some(&verb), Some(&who), code, merged.as_ref().or(json.as_ref()));
    }
    if let Some(j) = &json {
        ctx.print_json(j);
    }
    let stdout = std::mem::take(&mut *ctx.out.borrow_mut());
    Outcome {
        code,
        stdout,
        stderr: err,
    }
}

/// The binary's entry point.
pub fn main_entry() -> i32 {
    // SAFETY: umask has no preconditions.
    unsafe { libc::umask(0o022) };
    // No core dump and no ptrace by the caller's user: a crash during
    // `creds put` (or any stdin verb) must not leave plaintext in a core.
    #[cfg(target_os = "linux")]
    // SAFETY: plain syscalls with constant arguments.
    unsafe {
        libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0);
        let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        libc::setrlimit(libc::RLIMIT_CORE, &zero);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let ctx = Ctx::production();
    let out = run(&ctx, &refs, std::io::stdin().lock());
    use std::io::Write;
    let _ = std::io::stdout().write_all(&out.stdout);
    let _ = std::io::stdout().flush();
    if !out.stderr.is_empty() {
        eprintln!("k2-root-helper: {}", out.stderr);
    }
    out.code
}
