//! The report card wired to the live daemon (`compliance_reads`): an
//! end-to-end run over a fixture home through `compliance_collectors()` and
//! `run_env()`, the vault readers (metadata, the snapshot chain check, a
//! locked vault), the planted-secret test over the live reads, and the
//! update read that never fetches. No real `sudo` ([`FAKE_SUDO`]) and no
//! real network (a counting fake manifest server).

use std::collections::{BTreeSet, HashMap};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use k2_core::compliance::{
    confirm_walk, r0_collectors, Confirmation, Engine, EvidenceRow, NoDaemonReads, Outcome, RunOutcome, RunRequest, RunScope,
};
use k2_core::connect_users::Role;
use k2_core::test_env::EnvVar;
use k2_vault::confirm::KdfCost;
use k2_vault::fsutil::TestDir;
use k2_vault::keystore::fake::FakeKeyStore;
use k2_vault::keystore::KeyStore;
use k2_vault::{Delivery, GrantRequest, Kind, Namespace, OpenOptions, PutRequest, Scope, SecretBytes};
use serde_json::json;

use super::*;
use crate::compliance_routes::{compliance_collectors, handle_with, run_env, Ctx, Viewer, ROUTE_CARD, ROUTE_CHECK, ROUTE_EVIDENCE};
use crate::test_support::TempHome;

const WS: &str = "ws-0000-sales";
const OWNER: &str = "owner-one";
/// K2's own root-helper line (Linux), as `sudo -l` prints it.
const ROOT_HELPER_LINE: &str = "(root) NOPASSWD: /usr/local/libexec/k2-root-helper";

fn far() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

/// A canary in a real provider key's shape (C-h): `ghp_` + 36 characters.
fn canary() -> String {
    let a = uuid::Uuid::new_v4().simple().to_string();
    let b = uuid::Uuid::new_v4().simple().to_string();
    format!("ghp_{}{}", &a[..20], &b[..16])
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
    std::fs::write(path, text).expect("write");
}

fn sudo_out(entries: &[&str]) -> SudoListOutput {
    let mut out = String::from(
        "Matching Defaults entries for svc on server-01:\n    env_reset, !requiretty\n\nUser svc may run the following commands on server-01:\n",
    );
    for e in entries {
        out.push_str("    ");
        out.push_str(e);
        out.push('\n');
    }
    SudoListOutput { exit_code: Some(0), stdout: out, ..SudoListOutput::default() }
}

fn set_sudo(o: SudoListOutput) {
    *FAKE_SUDO.lock().unwrap_or_else(|p| p.into_inner()) = Some(o);
}

/// A fixture home: one Owner login, one workspace (in `k2.db` on disk,
/// which collectors read, and in the daemon's database, which the vault
/// doctor reads), a cached update check for this version a minute old, the
/// test vault with one secret shared with the workspace, a clean fake
/// `sudo -l`, and compliance on.
struct Fixture {
    _air: EnvVar,
    vault: Arc<LocalVault>,
    work: PathBuf,
    k2: PathBuf,
    home: TempHome,
    /// The folder of a vault of the fixture's own ([`Fixture::with_own_vault`]);
    /// last, so it goes after the fixture's handle on that vault.
    own_dir: Option<TestDir>,
}

impl Fixture {
    fn new() -> Self {
        Self::build(false)
    }

    /// The same fixture on a vault of its own (a temp dir and a fake key
    /// store, as the shared test vault is made), never installed as the
    /// daemon's vault: the engine's readers are bound to it. For a test
    /// that changes the vault's rows by hand, so no other test sees that.
    fn with_own_vault() -> Self {
        Self::build(true)
    }

    fn build(own: bool) -> Self {
        let home = TempHome::new();
        let air = EnvVar::remove("K2_AIRGAP");
        let (own_dir, vault) = if own {
            let dir = TestDir::new("compliance-own-vault");
            let ks: Arc<dyn KeyStore> = Arc::new(FakeKeyStore::new());
            let v = LocalVault::open(dir.path().join("vault"), ks, OpenOptions { kdf: KdfCost::Floor }).expect("open own vault");
            (Some(dir), Arc::new(v))
        } else {
            (None, crate::vault::ensure_test_vault())
        };
        let k2 = k2_core::paths::k2_home();
        k2_core::connect_users::add_user(OWNER, "a password 12345").expect("a login");
        k2_core::connect_users::set_role(OWNER, Role::Owner).expect("its role");
        let work = home.path().join("work").join("sales");
        std::fs::create_dir_all(&work).expect("workspace folder");
        let db = rusqlite::Connection::open(k2_core::db::resolve_home_db_path(&k2)).expect("k2.db");
        db.execute_batch("CREATE TABLE IF NOT EXISTS projects (id TEXT PRIMARY KEY, name TEXT NOT NULL, path TEXT NOT NULL, handle TEXT)")
            .expect("projects");
        db.execute(
            "INSERT OR REPLACE INTO projects (id, name, path, handle) VALUES (?1, 'sales', ?2, 'sales')",
            rusqlite::params![WS, work.to_string_lossy()],
        )
        .expect("the workspace");
        drop(db);
        {
            let shared = k2_core::db::shared();
            let conn = shared.lock();
            conn.execute("INSERT OR REPLACE INTO projects (id, name, path) VALUES (?1, 'sales', ?2)", rusqlite::params![WS, work.to_string_lossy()])
                .expect("the workspace in the daemon's database");
        }
        let now_s = k2_core::compliance::now_ms() / 1000;
        write(
            &k2.join("update").join("latest-known.json"),
            &json!({"version": env!("CARGO_PKG_VERSION"), "checkedAt": now_s - 60}).to_string(),
        );
        set_sudo(sudo_out(&[ROOT_HELPER_LINE]));
        k2_core::app_settings::update(json!({ "compliance": { "enabled": true } })).expect("compliance on");
        let f = Fixture { _air: air, vault, work, k2, home, own_dir };
        f.shared_secret("fixture-value-0123456789");
        f
    }

    /// A server secret holding `value`, shared with the workspace (fetch).
    fn shared_secret(&self, value: &str) {
        let name = format!("SALES_API_{}", &uuid::Uuid::new_v4().simple().to_string()[..8].to_uppercase());
        let mut r = PutRequest::new(Namespace::User, Scope::server(), &name, Kind::ApiKey);
        r.hosts = vec!["api.example.com".into()];
        self.vault.put(r, SecretBytes::from_slice(value.as_bytes()), &Actor::Owner).expect("put");
        let g = GrantRequest {
            selector: Selector::user(Scope::server(), &name),
            consumer: Consumer::workspace(WS),
            delivery: Delivery::Fetch,
            env_name: None,
            file_name: None,
            hosts_narrowed: None,
            expires_at: None,
            version: None,
        };
        self.vault.grant(g, &Actor::Owner).expect("grant");
    }

    /// The daemon's own wiring: `run_env()` and `compliance_collectors()`.
    /// On a fixture's own vault, the same wiring with its three vault
    /// readers bound to that vault.
    fn engine(&self) -> Arc<Engine> {
        if self.own_dir.is_none() {
            return Arc::new(Engine::new(run_env(), compliance_collectors()));
        }
        let mut env = run_env();
        env.vault_meta = Arc::new(LiveVaultMeta::with_vault(Arc::clone(&self.vault)));
        env.vault_chain = Arc::new(LiveVaultChain::with_vault(Arc::clone(&self.vault)));
        let collectors = r0_collectors(Arc::new(LiveReads::with_vault(Arc::clone(&self.vault))));
        Arc::new(Engine::new(env, collectors))
    }

    fn run(&self, engine: &Engine) -> RunOutcome {
        let out = engine.run_now(RunRequest::manual("test", RunScope::All)).expect("a saved run");
        assert!(out.persisted, "compliance is on, so the run is saved");
        out
    }

    /// An Owner-token GET: (body as JSON, body text).
    fn get(&self, engine: &Arc<Engine>, path: &str, params: &[(&str, &str)]) -> (Value, String) {
        let ctx = Ctx { engine, scheduler: None, vault: Some(Arc::clone(&self.vault)) };
        let params: HashMap<String, String> = params.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let r = handle_with(&ctx, path, Viewer::OwnerToken, false, b"", &params, "test");
        assert!(r.status.starts_with("200"), "{path} {params:?}: {} {}", r.status, r.body);
        (serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)), r.body)
    }
}

/// The R0 catalogue, from the framework (not from the daemon's wiring).
fn r0_check_ids() -> BTreeSet<&'static str> {
    r0_collectors(Arc::new(NoDaemonReads)).iter().flat_map(|c| c.checks().iter().map(|d| d.id)).collect()
}

fn card_checks(card: &Value) -> Vec<&Value> {
    card["areas"].as_array().expect("areas").iter().flat_map(|a| a["checks"].as_array().expect("checks").iter()).collect()
}

fn card_check<'a>(card: &'a Value, id: &str) -> &'a Value {
    card_checks(card).into_iter().find(|c| c["id"] == id).unwrap_or_else(|| panic!("{id} isn't on the card"))
}

fn item<'a>(check: &'a Value, subject: &str) -> &'a Value {
    check["items"].as_array().expect("items").iter().find(|i| i["subjectId"] == subject).unwrap_or_else(|| panic!("no {subject} item: {check}"))
}

/// A collector's evidence from the run; it must have read its sources.
fn evidence<'a>(out: &'a RunOutcome, collector: &str) -> &'a EvidenceRow {
    let e = out.evidence.iter().find(|e| e.collector_id == collector).unwrap_or_else(|| panic!("no evidence from {collector}"));
    assert_eq!(e.outcome, Outcome::Ok, "{collector}: {:?}", e.error);
    e
}

fn files_containing(dir: &Path, needle: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if std::fs::read(&p).is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle.as_bytes())) {
                out.push(p);
            }
        }
    }
    out
}

// ── end to end ──────────────────────────────────────────────────────────

/// Compliance on, one run through the daemon's own wiring: the Owner's
/// card has every R0 check, and the live reads gave sensible results for
/// the fixture (the vault chain passes, the vault's key home and grants,
/// `/boot-status` and the cached update check, the fake `sudo -l` and the
/// doctor were all read in-process; backups still read unknown).
#[test]
fn compliance_live_run_card_has_every_r0_check() {
    let f = Fixture::new();
    let want = r0_check_ids();
    assert!(want.len() >= 25, "the R0 catalogue: {want:?}");
    let engine = f.engine();
    let out = f.run(&engine);

    let (card, _) = f.get(&engine, ROUTE_CARD, &[]);
    let ids: BTreeSet<&str> = card_checks(&card).into_iter().filter_map(|c| c["id"].as_str()).collect();
    assert_eq!(ids, want, "every R0 check is on the card, and nothing else");
    let s = &card["summary"];
    let counted = ["pass", "gap", "unknown"].iter().map(|k| s[*k].as_u64().expect("a count")).sum::<u64>();
    assert_eq!(counted, want.len() as u64, "{s}");
    assert_eq!(card["lastRun"]["collectorsTotal"], json!(r0_collectors(Arc::new(NoDaemonReads)).len()));
    assert_eq!(card["lastRun"]["persisted"], true);
    for c in card_checks(&card) {
        assert!(matches!(c["status"].as_str(), Some("pass" | "gap" | "unknown")), "{c}");
    }

    // The vault: the snapshot chain check passes on the fixture vault, and
    // waits for the vault's own check (S-1) before it is a pass.
    let chains = card_check(&card, "logging.chains_verify");
    assert_eq!(item(chains, "vault")["status"], "unknown", "{chains}");
    assert_eq!(item(chains, "vault")["reason"], k2_core::compliance::collectors::logging::CHECKING_REASON, "{chains}");
    assert_eq!(out.follow_ups.len(), 1, "one follow-up asked for");
    let ev = evidence(&out, "logging.chains");
    assert_eq!(ev.facts["vault"]["chain"]["result"], "ok", "{}", ev.facts);
    assert!(ev.facts["vault"]["chain"]["rows"].as_u64().is_some_and(|n| n >= 1), "{}", ev.facts);
    assert_eq!(ev.facts["vault"]["status"]["locked"], false);
    assert_eq!(ev.facts["vault"]["status"]["tamper"], false);
    assert_eq!(ev.facts["vault"]["doctorTamper"], false, "the doctor was read");
    let ev = evidence(&out, "vault.config");
    assert_eq!(ev.facts["keyHome"], "fake");
    assert_eq!(ev.facts["statusReadable"], true);
    assert!(ev.facts["keyIsAFile"].is_boolean(), "{}", ev.facts);
    // Grant metadata, with its time in unix ms.
    let ev = evidence(&out, "access.grants");
    assert_eq!(ev.facts["vaultReadable"], true);
    let grants = ev.facts["vaultGrants"].as_array().expect("vaultGrants");
    // The newest: on the shared test vault every fixture adds one for WS.
    let g = grants
        .iter()
        .filter(|g| g["consumer"] == WS)
        .max_by_key(|g| g["grantedAtMs"].as_i64())
        .unwrap_or_else(|| panic!("the workspace's grant: {grants:?}"));
    let at = g["grantedAtMs"].as_i64().expect("grantedAtMs");
    assert!((k2_core::compliance::now_ms() - at).abs() < 10 * 60_000, "{g}");
    // `/boot-status` and the cached update check: this version is the
    // latest known.
    let ev = evidence(&out, "patch.k2_version");
    assert_eq!(ev.facts["running"], env!("CARGO_PKG_VERSION"));
    assert_eq!(ev.facts["latestKnown"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(card_check(&card, "patching.k2_version")["status"], "pass");
    // The fake `sudo -l` and the doctor were read.
    assert_ne!(evidence(&out, "agents.privilege").facts["sudo"]["result"], "unknown");
    evidence(&out, "vault.plaintext_scan");
    // No source yet.
    for id in ["backups.snapshot_fresh", "backups.restore_drill"] {
        assert_eq!(card_check(&card, id)["status"], "unknown", "{id}");
    }
    // The live chain check itself, on the daemon's vault.
    assert!(matches!(LiveVaultChain::daemon().verify_audit_chain_at(far()), ChainCheck::Ok { .. }));

    // S-1: the vault's minute check runs after the walk; the follow-up
    // confirms the walk and the line passes.
    let _ = f.vault.tick();
    let out = engine.run_now(RunRequest::follow_up("logging.chains_verify", 1)).expect("the follow-up");
    let ev = evidence(&out, "logging.chains");
    assert_eq!(ev.facts["vault"]["confirm"]["state"], "clean", "{}", ev.facts);
    let (card, _) = f.get(&engine, ROUTE_CARD, &[]);
    let chains = card_check(&card, "logging.chains_verify");
    assert_eq!(item(chains, "vault")["status"], "pass", "{chains}");
}

// ── the vault readers ───────────────────────────────────────────────────

/// Status is key home, tamper yes / no and lock state; grants are metadata
/// with unix ms times and the workspace id as their consumer.
#[test]
fn compliance_vault_meta_is_metadata_in_unix_ms() {
    let f = Fixture::new();
    assert_eq!(
        LiveVaultMeta::daemon().status().expect("status"),
        VaultStatusMeta { key_home: Some("fake".into()), tamper: Some(false), locked: false }
    );
    let gs = LiveVaultMeta::daemon().grants().expect("grants");
    // The newest: on the shared test vault every fixture adds one for WS,
    // and in a run of every test in one process older ones are still there.
    let g = gs
        .iter()
        .filter(|g| g.consumer == WS)
        .max_by_key(|g| g.granted_at)
        .unwrap_or_else(|| panic!("the workspace's grant: {gs:?}"));
    assert_eq!(g.delivery, "fetch");
    assert!(!g.granted_by.is_empty() && !g.grant_id.is_empty() && !g.secret_id.is_empty(), "{g:?}");
    assert!((k2_core::compliance::now_ms() - g.granted_at).abs() < 10 * 60_000, "{g:?}");
    assert_eq!(g.expires_at, None);
    drop(f);

    assert_eq!(text_ts_ms("1970-01-01T00:00:01Z"), Some(1000));
    assert_eq!(text_ts_ms("1970-01-01 00:00:02"), Some(2000));
    assert_eq!(text_ts_ms("2026-11-26T10:00:00+01:00"), text_ts_ms("2026-11-26T09:00:00Z"));
    assert_eq!(text_ts_ms("yesterday"), None);
    assert_eq!(consumer_label(&Consumer::workspace(WS)), WS);
    assert_eq!(consumer_label(&Consumer::published_service("svc-1")), "published_service:svc-1");
}

/// The chain check's results as the framework's: ok, broken at seq N
/// (changed and gap), incomplete with no budget left (never pass), and a
/// snapshot that can't be read.
#[test]
fn compliance_vault_chain_ok_broken_incomplete() {
    let t = TestDir::new("compliance-chain");
    let ks: Arc<dyn KeyStore> = Arc::new(FakeKeyStore::new());
    let v = LocalVault::open(t.path().join("vault"), ks, OpenOptions { kdf: KdfCost::Floor }).expect("open vault");
    for i in 0..4 {
        v.audit_note("test-note", &Actor::Owner, &format!("consumer-{i}")).expect("note");
    }
    let db = || rusqlite::Connection::open(t.path().join("vault").join("vault.db")).expect("db");
    let n = db().query_row("SELECT COUNT(*) FROM audit", [], |r| r.get::<_, i64>(0)).expect("count") as u64;

    let ok = chain_check(v.verify_audit_chain_at(far()));
    assert_eq!(ok, ChainCheck::Ok { rows: n });
    assert_eq!(ok.status(), k2_core::compliance::Status::Pass);

    let inc = chain_check(v.verify_audit_chain_at(Instant::now()));
    assert_eq!(inc, ChainCheck::Incomplete { checked: 0, total: n });
    assert_eq!(inc.status(), k2_core::compliance::Status::Unknown, "an unfinished verify never reads pass");
    assert_eq!(inc.detail(), Some(format!("check incomplete (0 of {n} rows)")));

    db().execute("UPDATE audit SET outcome = 'denied' WHERE seq = 3", []).expect("edit");
    let broken = chain_check(v.verify_audit_chain_at(far()));
    assert_eq!(broken, ChainCheck::BrokenAt { seq: 3, kind: BreakKind::Changed });
    assert_eq!(broken.status(), k2_core::compliance::Status::Gap);
    db().execute("DELETE FROM audit WHERE seq = 2", []).expect("delete");
    assert_eq!(chain_check(v.verify_audit_chain_at(far())), ChainCheck::BrokenAt { seq: 2, kind: BreakKind::Gap });

    assert_eq!(chain_check(AuditChainCheck::ReadFailed), ChainCheck::Unknown { why: ChainUnknown::ReadFailed });
}

/// S-1 on a real vault: a row changed after the walk read it. The walk is
/// ok; the vault's next full check (it starts after the walk finished)
/// names the row, and the confirmation is a gap there. The vault's check
/// from before the walk (at open) never confirms it.
#[test]
fn compliance_vault_full_check_confirms_or_names_the_row() {
    let t = TestDir::new("compliance-full-check");
    let ks: Arc<dyn KeyStore> = Arc::new(FakeKeyStore::new());
    let v = LocalVault::open(t.path().join("vault"), ks, OpenOptions { kdf: KdfCost::Floor }).expect("open vault");
    for i in 0..4 {
        v.audit_note("test-note", &Actor::Owner, &format!("consumer-{i}")).expect("note");
    }
    assert!(matches!(chain_check(v.verify_audit_chain_at(far())), ChainCheck::Ok { .. }));
    let walk_finished = Instant::now();
    let at_open = v.last_full_audit_check().map(full_check);
    assert_eq!(confirm_walk(walk_finished, at_open), Confirmation::Waiting, "the open-time check started before the walk");

    let _ = v.tick();
    let clean = v.last_full_audit_check().map(full_check);
    assert_eq!(clean.map(|c| c.outcome), Some(FullCheckOutcome::Clean));
    assert_eq!(confirm_walk(walk_finished, clean), Confirmation::Clean);

    rusqlite::Connection::open(t.path().join("vault").join("vault.db"))
        .expect("db")
        .execute("UPDATE audit SET outcome = 'denied' WHERE seq = 3", [])
        .expect("edit after the walk");
    let _ = v.tick();
    let found = v.last_full_audit_check().map(full_check);
    assert_eq!(confirm_walk(walk_finished, found), Confirmation::Tamper { seq: 3 });
}

/// S-1 on a real vault, through the daemon's own wiring (Steward): a
/// middle row deleted after the walk read it. The walk reads the whole
/// chain clean, so the line is "checking" and waits. The row is then
/// deleted with plain SQL; the walk's end-of-chain read can't see that (it
/// already ran). The vault's own full check (`verify_audit_full`, run by
/// the minute tick), started after the walk, walks the whole chain against
/// the header and names the missing seq itself: it expects `mid` and finds
/// `mid + 1`, so the first bad row is `mid`, not the row after it. The
/// follow-up confirms the kept walk and the stored result is a gap at
/// `mid`, never a pass. On a vault of its own: the deleted row and the
/// failed full check never reach the shared test vault.
#[test]
fn compliance_vault_middle_row_deleted_after_the_walk_is_a_gap_at_its_seq() {
    let f = Fixture::with_own_vault();
    for i in 0..4 {
        f.vault.audit_note("test-note", &Actor::Owner, &format!("consumer-{i}")).expect("note");
    }
    let db = || rusqlite::Connection::open(f.vault.dir().join("vault.db")).expect("db");
    let n = db().query_row("SELECT MAX(seq) FROM audit", [], |r| r.get::<_, i64>(0)).expect("the newest seq");
    let mid = n / 2;
    assert!(mid > 1 && mid < n, "a middle row: {mid} of {n}");

    // The walk reads the whole chain clean; the line waits.
    let engine = f.engine();
    let out = f.run(&engine);
    let walk_done = Instant::now();
    let ev = evidence(&out, "logging.chains");
    assert_eq!(ev.facts["vault"]["chain"]["result"], "ok", "{}", ev.facts);
    assert!(ev.facts["vault"]["chain"]["rows"].as_i64().is_some_and(|r| r >= n), "every row, {mid} too: {}", ev.facts);
    assert_eq!(ev.facts["vault"]["confirm"]["state"], "waiting", "{}", ev.facts);
    assert_eq!(out.follow_ups.len(), 1, "one follow-up asked for");

    // After the walk: a middle row deleted.
    assert_eq!(db().execute("DELETE FROM audit WHERE seq = ?1", [mid]).expect("delete"), 1);

    // The vault's own full check, started after the walk, names that seq.
    let _ = f.vault.tick();
    let check = f.vault.last_full_audit_check().expect("the tick ran the full check");
    assert!(check.started > walk_done, "the full check started after the walk");
    assert_eq!(check.outcome, FullAuditOutcome::Tamper { seq: mid });

    // The follow-up confirms the kept walk: a gap at that seq.
    let out = engine.run_now(RunRequest::follow_up("logging.chains_verify", 1)).expect("the follow-up");
    let ev = evidence(&out, "logging.chains");
    assert_eq!(ev.facts["vault"]["confirm"]["state"], "tamper", "{}", ev.facts);
    assert_eq!(ev.facts["vault"]["confirm"]["seq"], mid, "{}", ev.facts);
    assert_eq!(ev.facts["vault"]["confirm"]["walkReused"], true, "{}", ev.facts);
    let stored = engine
        .existing_store()
        .expect("store")
        .expect("a store")
        .latest_results()
        .expect("results")
        .into_iter()
        .find(|r| r.check_id == "logging.chains_verify" && r.subject_id == "vault")
        .expect("the stored vault item");
    assert_ne!(stored.status, k2_core::compliance::Status::Pass, "never a pass");
    assert_eq!(stored.status, k2_core::compliance::Status::Gap, "{}", stored.reason);
    assert_eq!(stored.reason, format!("The vault's own full check found that row {mid} doesn't verify."));
    assert!(stored.fix.as_deref().is_some_and(|x| x.contains(&format!("from row {mid}"))), "{:?}", stored.fix);
    let (card, _) = f.get(&engine, ROUTE_CARD, &[]);
    let chains = card_check(&card, "logging.chains_verify");
    assert_eq!(item(chains, "vault")["status"], "gap", "{chains}");
}

/// A vault that isn't open reads unknown: status says locked, grants and
/// the doctor are refused, the chain is unknown (locked), and the card's
/// vault lines read unknown.
#[test]
fn compliance_locked_vault_reads_unknown() {
    let f = Fixture::new();
    crate::vault::close_for_test();
    assert_eq!(LiveVaultMeta::daemon().status().expect("status"), VaultStatusMeta { key_home: None, tamper: None, locked: true });
    assert_eq!(LiveVaultMeta::daemon().grants().err().map(|e| e.code), Some(ErrorCode::VaultLocked));
    assert_eq!(LiveVaultChain::daemon().verify_audit_chain_at(far()), ChainCheck::Unknown { why: ChainUnknown::Locked });
    assert!(LiveReads::daemon().vault_doctor().is_err());
    // The daemon's wiring binds no vault: its readers read locked too.
    let env = run_env();
    assert_eq!(env.vault_meta.status().expect("status"), VaultStatusMeta { key_home: None, tamper: None, locked: true });
    assert_eq!(env.vault_chain.verify_audit_chain_at(far()), ChainCheck::Unknown { why: ChainUnknown::Locked });
    assert_eq!(env.vault_chain.last_full_check(), None);

    let engine = f.engine();
    let out = f.run(&engine);
    let (card, _) = f.get(&engine, ROUTE_CARD, &[]);
    let vault = item(card_check(&card, "logging.chains_verify"), "vault");
    assert_eq!(vault["status"], "unknown", "{vault}");
    assert!(vault["reason"].as_str().is_some_and(|r| r.contains("locked")), "{vault}");
    assert_eq!(card_check(&card, "encryption.vault_kek")["status"], "unknown");
    let ev = evidence(&out, "logging.chains");
    assert_eq!(ev.facts["vault"]["chain"], json!({"result": "unknown", "why": "locked"}));
    crate::vault::ensure_test_vault();
}

/// The daemon's readers carry no vault of their own: they always read the
/// daemon's vault. Only a test can bind one (`with_vault` is test-only).
#[test]
fn compliance_daemon_readers_bind_no_vault() {
    assert!(LiveReads::daemon().vault.is_none());
    assert!(LiveVaultMeta::daemon().vault.is_none());
    assert!(LiveVaultChain::daemon().vault.is_none());
}

/// The last-run line's `-wal` warning: only over 256 MiB, only for the run
/// that saw it.
#[test]
fn compliance_vault_wal_warning_is_for_the_run_that_saw_it() {
    note_wal(WAL_WARN_BYTES + 1, 2_000);
    assert_eq!(wal_warning(1_000, Some(3_000)), Some(WAL_WARNING));
    assert_eq!(wal_warning(1_000, None), Some(WAL_WARNING), "a run still going");
    assert_eq!(wal_warning(2_500, Some(3_000)), None, "an earlier run's");
    assert_eq!(wal_warning(500, Some(1_500)), None, "a later run's");
    note_wal(WAL_WARN_BYTES, 2_000);
    assert_eq!(wal_warning(1_000, Some(3_000)), None, "at 256 MiB, not over");
}

// ── planted secrets (T-RED-1, the live reads) ───────────────────────────

/// A canary planted in every source the live reads touch or sit next to
/// (the `/boot-status` detail, the update cache, `tunnel.json`'s token, a
/// workspace `.env`, a CLI login file, a vault secret's value, the `sudo
/// -l` arguments, host name and Defaults line) never reaches
/// `~/.k2/compliance/` (blobs, db, WAL), the run's evidence and results, or
/// any compliance route's answer to the Owner, raw evidence included.
#[test]
fn compliance_live_reads_keep_planted_canaries_out() {
    let f = Fixture::new();
    let c = canary();
    crate::boot_status::set_detail(&format!("migrating {c}"));
    let now_s = k2_core::compliance::now_ms() / 1000;
    write(
        &f.k2.join("update").join("latest-known.json"),
        &json!({"version": env!("CARGO_PKG_VERSION"), "checkedAt": now_s - 60, "token": c}).to_string(),
    );
    write(&f.k2.join("tunnel.json"), &json!({"token": c, "server_addr": "relay.example", "enabled": true, "e2e": true}).to_string());
    write(&f.work.join(".env"), &format!("COLOR_THEME={c}\nAPI_TOKEN={c}\n"));
    write(&f.home.path().join(".config").join("gh").join("hosts.yml"), &format!("github.com:\n    oauth_token: {c}\n"));
    f.shared_secret(&c);
    let curl = format!("(root) NOPASSWD: /usr/bin/curl -H token:{c}");
    let mut sudo = sudo_out(&[ROOT_HELPER_LINE, curl.as_str()]);
    sudo.stdout = sudo.stdout.replace("server-01", &format!("{c}-host")).replace("env_reset", &format!("mailto=\"{c}@example.com\", env_reset"));
    sudo.stderr = c.clone();
    set_sudo(sudo);

    let engine = f.engine();
    let out = f.run(&engine);
    // The live bodies went through the allow-lists (R-7, R-10).
    let reds: Vec<String> = out.evidence.iter().flat_map(|e| e.redactions.clone()).collect();
    for want in ["boot-status:detail", "vault-doctor:findings[].message"] {
        assert!(reds.iter().any(|r| r == want), "{want} not listed in redactions: {reds:?}");
    }
    // The doctor saw the planted files.
    let scan = evidence(&out, "vault.plaintext_scan");
    assert!(scan.facts["findings"].as_array().is_some_and(|a| !a.is_empty()), "{}", scan.facts);

    let mut seen = format!("{:?}\n{:?}", out.evidence, out.results);
    let (card, body) = f.get(&engine, ROUTE_CARD, &[]);
    seen.push_str(&body);
    for check in card_checks(&card) {
        let id = check["id"].as_str().expect("id");
        seen.push_str(&f.get(&engine, ROUTE_CHECK, &[("id", id)]).1);
    }
    for e in &out.evidence {
        seen.push_str(&f.get(&engine, ROUTE_EVIDENCE, &[("id", e.id.as_str()), ("raw", "1")]).1);
    }
    assert!(!seen.contains(&c), "the canary reached the run's output or a route");
    assert!(!seen.contains("relay.example"), "the tunnel config reached the output");

    engine.existing_store().expect("store query").expect("the store").checkpoint_truncate().expect("checkpoint");
    let hits = files_containing(&f.k2.join(k2_core::compliance::DIR_NAME), &c);
    assert!(hits.is_empty(), "the canary is in {hits:?}");
}

// ── the update read never fetches ───────────────────────────────────────

/// A fake manifest server that counts connections and answers 500.
fn counting_server() -> (String, Arc<AtomicUsize>) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = l.local_addr().expect("addr");
    let hits = Arc::new(AtomicUsize::new(0));
    let h = Arc::clone(&hits);
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            h.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            let _ = s.write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    (format!("http://{addr}/daemon-latest.json"), hits)
}

/// The cached update read (and a whole run) never reaches the network: the
/// manifest URL points at a fake that counts, and it counts nothing until
/// a real fetch is made on purpose.
#[test]
fn compliance_update_read_never_fetches() {
    let f = Fixture::new();
    let (url, hits) = counting_server();
    let _u = ["K5_DAEMON_MANIFEST_URL", "K2_DAEMON_MANIFEST_URL", "K2SO_DAEMON_MANIFEST_URL"].map(|k| EnvVar::set(k, &url));

    let v = LiveReads::daemon().update_latest().expect("the cached check");
    assert_eq!(v["latestKnown"]["version"], env!("CARGO_PKG_VERSION"));
    let engine = f.engine();
    f.run(&engine);
    std::fs::remove_file(f.k2.join("update").join("latest-known.json")).expect("remove the cache file");
    let _ = LiveReads::daemon().update_latest();
    f.run(&engine);
    assert_eq!(hits.load(Ordering::SeqCst), 0, "the report card fetched the update manifest");

    // The fake is wired: a real fetch reaches it.
    let _ = crate::update_routes::manifest_cached(Duration::ZERO);
    assert_eq!(hits.load(Ordering::SeqCst), 1, "a real fetch reaches the fake");
}

// ── B-11 reads ──────────────────────────────────────────────────────────

/// The provider firewall record: who applies the list, K2 Web's apply note
/// in unix seconds, and the same public-view hash `GET
/// /cli/firewall/ports` answers. The helper read asks nothing of a helper
/// the probe didn't find as `Root` (the seam: missing), and no OS command
/// runs in a test.
#[test]
fn compliance_b11_reads_match_the_routes_and_run_nothing() {
    let f = Fixture::new();
    crate::apps::custom_domain_flow::set_test_box_ips(Some(Vec::new()));
    let v = LiveReads::daemon().firewall_view().expect("the firewall view");
    assert_eq!(v["managedBy"], "owner", "{v}");
    assert_eq!(v["upstream"], Value::Null, "{v}");
    let port = crate::apps::box_service_routes::daemon_ports().first().copied().unwrap_or(0);
    assert_eq!(v["viewHash"], json!(crate::firewall::view(port).expect("the route's view").hash));

    // With K2 Web's apply note: kept as unix seconds.
    let mut cfg = k2_core::firewall::load_checked().expect("firewall settings");
    cfg.upstream = Some(k2_core::firewall::UpstreamAck {
        hash: "sha256:feed".into(),
        provider: "hetzner".into(),
        applied_at: 1_790_000_000,
        recorded_at: 1_790_000_060,
        by: "login:owner-one".into(),
    });
    write(&f.k2.join("firewall.json"), &serde_json::to_string(&cfg).expect("json"));
    let v = LiveReads::daemon().firewall_view().expect("the firewall view");
    assert_eq!(v["managedBy"], "k2", "{v}");
    assert_eq!(
        v["upstream"],
        json!({"hash": "sha256:feed", "provider": "hetzner", "appliedAt": 1_790_000_000, "recordedAt": 1_790_000_060, "by": "login:owner-one"})
    );

    assert!(matches!(LiveReads::daemon().nft_input_policy(), NftRead::NoHelper), "no helper is probed in a test");
    for cmd in k2_core::compliance::collectors::os_reads::ALL_OS_COMMANDS {
        assert_eq!(LiveReads::daemon().os_command(cmd).err().map(|e| e.code), Some(ErrorCode::SourceMissing));
    }
    assert_eq!(LiveReads::daemon().system_root(), PathBuf::from("/"));
}
