//! B-1 / B-2 tests (build pack §9, §10.2, §10.4). Each names the pack test
//! it covers. Fixtures use neutral names.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::fence::{AgentFence, FenceSnapshot, FenceState, LiveSession, SessionKind};
use super::framework::{
    apply_self_reported, CheckDef, CheckResult, CollectCtx, CollectError, Collected, Collector, ErrorCode, EvalCtx,
    Platform, Subject,
};
use super::redact::{allow_fields, home_to_tilde, lint_sql};
use super::runner::{Engine, EngineError, RunEnv, RunLimits, RunRequest, RunScope, RunStart, NO_RESULT_REASON};
use super::schedule::Scheduler;
use super::store::{
    sha256_hex, EvidenceRow, PurgeError, PurgeReason, PurgeRequest, PurgeScope, PurgeState, Store, StoredResult,
    PURGED_REASON, PURGE_TTL_MS,
};
use super::view::{build_check_view, effective_status, stale_reason, NEVER_RUN_REASON, NO_ITEMS_REASON};
use super::{rollup, Area, ComplianceSettings, Outcome, OwnerLabel, OwnerMode, RunState, SourceKind, Status, SubjectKind, Trigger};
use crate::app_settings::AppSettings;

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
const T0: i64 = 1_795_000_000_000; // 2026-11-17

// ── helpers ──────────────────────────────────────────────────────────

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let p = crate::test_env::unique_temp_path(tag);
        std::fs::create_dir_all(&p).expect("temp dir");
        Self(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Every file under `dir` (recursively).
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Files under `dir` whose bytes contain `needle`.
fn files_containing(dir: &Path, needle: &str) -> Vec<PathBuf> {
    files_under(dir)
        .into_iter()
        .filter(|p| {
            let b = std::fs::read(p).expect("read file");
            b.windows(needle.len()).any(|w| w == needle.as_bytes())
        })
        .collect()
}

/// A canary in a real provider key's shape (C-h): `ghp_` + 36 characters.
fn canary() -> String {
    let a = uuid::Uuid::new_v4().simple().to_string();
    let b = uuid::Uuid::new_v4().simple().to_string();
    format!("ghp_{}{}", &a[..20], &b[..16])
}

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

fn defs(id: &'static str, area: Area, n: usize) -> &'static [CheckDef] {
    let v: Vec<CheckDef> = (0..n)
        .map(|i| CheckDef {
            id: leak(format!("{id}.check{i}")),
            area,
            group: None,
            title: "A test check",
            criteria: &["CC6.1"],
            owner_self: OwnerLabel::Platform,
            owner_hosted: OwnerLabel::Client,
            fix: "Do the thing in Settings.",
        })
        .collect();
    Box::leak(v.into_boxed_slice())
}

#[derive(Clone)]
enum Behaviour {
    /// Facts as given; raw is their JSON.
    Ok(Value),
    Panic(String),
    Sleep(Duration),
    Err(CollectError),
    Query(String),
    /// Read `<k2_home>/fake-source.json`, keep only `name` and `path`
    /// (allow-list), store `path` as `~/…`.
    Source,
}

struct Fake {
    id: &'static str,
    version: u32,
    area: Area,
    timeout: Duration,
    checks: &'static [CheckDef],
    behaviour: Behaviour,
    /// evaluate: status for every check (None: return nothing).
    status: Option<Status>,
    /// evaluate: mark results self-reported / emit an agent subject.
    agent_subject: Option<&'static str>,
}

impl Fake {
    fn new(id: &'static str, behaviour: Behaviour) -> Self {
        Self {
            id,
            version: 1,
            area: Area::Access,
            timeout: Duration::from_secs(5),
            checks: defs(id, Area::Access, 1),
            behaviour,
            status: Some(Status::Pass),
            agent_subject: None,
        }
    }
    fn with_timeout(mut self, d: Duration) -> Self {
        self.timeout = d;
        self
    }
    fn arc(self) -> Arc<dyn Collector> {
        Arc::new(self)
    }
}

impl Collector for Fake {
    fn id(&self) -> &'static str {
        self.id
    }
    fn version(&self) -> u32 {
        self.version
    }
    fn area(&self) -> Area {
        self.area
    }
    fn timeout(&self) -> Duration {
        self.timeout
    }
    fn checks(&self) -> &'static [CheckDef] {
        self.checks
    }
    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let ok = |facts: Value, query: String| Collected {
            raw: facts.to_string().into_bytes(),
            media_type: "application/json",
            query,
            source_kind: SourceKind::Constant,
            source_ref: "test".into(),
            facts,
            redactions: Vec::new(),
            window: None,
        };
        match &self.behaviour {
            Behaviour::Ok(v) => Ok(ok(v.clone(), "SELECT id FROM t".into())),
            Behaviour::Panic(msg) => panic!("{msg}"),
            Behaviour::Sleep(d) => {
                std::thread::sleep(*d);
                Ok(ok(json!({"slept": true}), "SELECT id FROM t".into()))
            }
            Behaviour::Err(e) => Err(*e),
            Behaviour::Query(q) => Ok(ok(json!({"x": 1}), q.clone())),
            Behaviour::Source => {
                let path = ctx.k2_home.join("fake-source.json");
                let bytes = std::fs::read(&path).map_err(|_| CollectError::unavailable("no source"))?;
                let src: Value =
                    serde_json::from_slice(&bytes).map_err(|_| CollectError::new(ErrorCode::ParseFailed, "bad json"))?;
                let (mut kept, dropped) = allow_fields(&src, &["name", "path"]);
                if let Some(p) = kept.get("path").and_then(Value::as_str).map(PathBuf::from) {
                    kept["path"] = json!(home_to_tilde(&p, Path::new("/home/fakeuser")));
                }
                Ok(Collected {
                    raw: kept.to_string().into_bytes(),
                    media_type: "application/json",
                    query: "file ~/.k2/fake-source.json".into(),
                    source_kind: SourceKind::File,
                    source_ref: "~/.k2/fake-source.json".into(),
                    facts: kept,
                    redactions: dropped,
                    window: None,
                })
            }
        }
    }
    fn evaluate(&self, _facts: &Value, ctx: &EvalCtx) -> Vec<CheckResult> {
        let Some(status) = self.status else { return Vec::new() };
        // Reading another collector's facts records related evidence.
        let _ = ctx.facts_of("test.ok");
        let mut out: Vec<CheckResult> = self
            .checks
            .iter()
            .map(|d| match self.agent_subject {
                Some(name) => CheckResult::item(
                    d.id,
                    Subject::new(SubjectKind::Agent, format!("ws_{name}"), name, Some("u_1".into())),
                    status,
                    "Rule holds.",
                )
                .with_self_reported(true),
                None => CheckResult::server(d.id, status, "Rule holds."),
            })
            .collect();
        // A result for a check this collector doesn't own is dropped.
        out.push(CheckResult::server("not.mine", Status::Gap, "stray"));
        out
    }
}

struct Rig {
    _dir: TempDir,
    home: PathBuf,
    root: PathBuf,
    enabled: Arc<AtomicBool>,
    clock: Arc<AtomicI64>,
}

impl Rig {
    fn new(enabled: bool) -> Self {
        let dir = TempDir::new("compliance");
        let home = dir.0.join(".k2");
        std::fs::create_dir_all(&home).expect("home");
        let root = home.join(super::DIR_NAME);
        Self { _dir: dir, home, root, enabled: Arc::new(AtomicBool::new(enabled)), clock: Arc::new(AtomicI64::new(T0)) }
    }

    fn env(&self) -> RunEnv {
        let mut env = RunEnv::new(self.home.clone());
        env.server_id = "0123456789abcdef".into();
        env.k2_version = "0.47.0-test".into();
        let enabled = Arc::clone(&self.enabled);
        let settings: Arc<dyn Fn() -> AppSettings + Send + Sync> = Arc::new(move || {
            let mut s = AppSettings::default();
            s.compliance.enabled = enabled.load(Ordering::SeqCst);
            s
        });
        env.settings = settings;
        let clock = Arc::clone(&self.clock);
        let now: Arc<dyn Fn() -> i64 + Send + Sync> = Arc::new(move || clock.load(Ordering::SeqCst));
        env.now = now;
        env
    }

    fn engine(&self, collectors: Vec<Arc<dyn Collector>>) -> Arc<Engine> {
        Arc::new(Engine::new(self.env(), collectors))
    }
}

fn evidence(id: &str, run: &str, collector: &str, at: i64, blob: Option<&str>) -> EvidenceRow {
    EvidenceRow {
        id: id.into(),
        run_id: run.into(),
        collector_id: collector.into(),
        collector_version: 1,
        area: Area::Access,
        query: "SELECT id FROM t".into(),
        source_kind: SourceKind::Table,
        source_ref: "k2.db:t".into(),
        collected_at: at,
        stale_after: at + 26 * HOUR,
        window_start: None,
        window_end: None,
        outcome: Outcome::Ok,
        error: None,
        raw_sha256: blob.map(str::to_string),
        raw_size: None,
        raw_media_type: Some("application/json".into()),
        facts: json!({}),
        redactions: Vec::new(),
        self_reported: false,
        label: super::LABEL_UNSIGNED.into(),
    }
}

fn result(run: &str, check: &str, ev: Option<&str>, at: i64, status: Status) -> StoredResult {
    StoredResult {
        run_id: run.into(),
        check_id: check.into(),
        subject_kind: SubjectKind::Server,
        subject_id: "-".into(),
        subject_name: "This server".into(),
        subject_owner: None,
        status,
        reason: "Rule holds.".into(),
        fix: None,
        evidence_id: ev.map(str::to_string),
        related_evidence: Vec::new(),
        self_reported: false,
        collected_at: at,
        stale_after: at + 26 * HOUR,
        collector_id: Some("test.ok".into()),
        collector_version: Some(1),
    }
}

fn run_row(store: &Store, run: &str, at: i64) {
    store
        .insert_run(&super::store::RunRow {
            run_id: run.into(),
            trigger: Trigger::Manual,
            triggered_by: "login:alex".into(),
            scope: "all".into(),
            started_at: at,
            finished_at: Some(at),
            state: RunState::Ok,
            collectors_ok: 1,
            collectors_failed: 0,
            k2_version: "0.47.0-test".into(),
            server_id: "0123456789abcdef".into(),
            note: None,
        })
        .expect("run row");
}

fn wait_idle(engine: &Engine) {
    let until = Instant::now() + Duration::from_secs(20);
    while engine.running_run_id().is_some() {
        assert!(Instant::now() < until, "run never finished");
        std::thread::sleep(Duration::from_millis(20));
    }
}

// ── B-1: the store ───────────────────────────────────────────────────

/// B-1: the blob's name is the SHA-256 of its bytes; identical content is
/// one blob; folder 0700, files 0600.
#[test]
fn blob_hash_matches_content_and_duplicates_are_one_blob() {
    let rig = Rig::new(true);
    let store = Store::open(&rig.root).expect("open");
    let bytes = br#"{"users":[{"id":"u_1","role":"owner"}]}"#;
    let h1 = store.put_blob(bytes).expect("put");
    let h2 = store.put_blob(bytes).expect("put again");
    assert_eq!(h1, h2);
    assert_eq!(h1, sha256_hex(bytes));
    let path = store.blob_path(&h1).expect("hash path");
    assert_eq!(path, rig.root.join("blobs").join("sha256").join(&h1[..2]).join(&h1));
    assert_eq!(std::fs::read(&path).expect("read"), bytes);
    assert_eq!(store.blob_hashes().expect("list"), vec![h1.clone()], "one blob for identical content");
    assert_eq!(store.read_blob(&h1).expect("read").as_deref(), Some(&bytes[..]));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode(&rig.root), 0o700);
        assert_eq!(mode(&rig.root.join("compliance.db")), 0o600);
        assert_eq!(mode(&path), 0o600);
    }
    // A blob whose bytes changed on disk is refused on read.
    std::fs::write(&path, b"tampered").expect("tamper");
    assert!(matches!(store.read_blob(&h1), Err(super::StoreError::CorruptBlob(_))));
}

/// B-1 bite target: a crash mid-write never leaves a partial file under the
/// blob's name; the temp file is swept by an open once it is over an hour
/// old (a younger one may be another open's live write).
#[test]
fn a_crash_mid_write_leaves_no_partial_blob() {
    let rig = Rig::new(true);
    let store = Store::open(&rig.root).expect("open");
    let bytes = vec![7u8; 64 * 1024];
    let hex = sha256_hex(&bytes);
    assert!(store.put_blob_crashing(&bytes, 1000).is_err(), "the simulated crash");
    let path = store.blob_path(&hex).expect("path");
    assert!(!path.exists(), "no partial file under the blob's name");
    assert_eq!(store.read_blob(&hex).expect("read"), None);
    assert!(store.blob_hashes().expect("list").is_empty());
    let leftovers = files_under(&rig.root.join("blobs"));
    assert_eq!(leftovers.len(), 1, "the crash left its temp file: {leftovers:?}");
    drop(store);
    drop(Store::open(&rig.root).expect("reopen"));
    assert_eq!(files_under(&rig.root.join("blobs")), leftovers, "a young temp file stays");
    let old = std::time::SystemTime::now() - super::store::TMP_SWEEP_AGE - Duration::from_secs(60);
    std::fs::File::options().write(true).open(&leftovers[0]).expect("open").set_modified(old).expect("mtime");
    let store = Store::open(&rig.root).expect("reopen");
    assert!(files_under(&rig.root.join("blobs")).is_empty(), "the old temp file swept on open");
    assert_eq!(store.put_blob(&bytes).expect("put"), hex);
    assert_eq!(store.read_blob(&hex).expect("read").as_deref(), Some(&bytes[..]));
}

#[test]
fn a_newer_schema_is_refused() {
    let rig = Rig::new(true);
    drop(Store::open(&rig.root).expect("open"));
    let conn = rusqlite::Connection::open(rig.root.join("compliance.db")).expect("raw open");
    conn.execute_batch("PRAGMA user_version = 99").expect("bump");
    drop(conn);
    assert!(matches!(Store::open(&rig.root), Err(super::StoreError::NewerSchema(99))));
}

/// B-1 / §2.6: prune removes only rows past `max(365, retentionDays)` and
/// blobs no row references; each collector's latest item stays whatever its
/// age; a `prune` run row records the counts.
#[test]
fn prune_removes_only_past_retention_and_unreferenced_blobs() {
    let rig = Rig::new(true);
    let store = Store::open(&rig.root).expect("open");
    let now = T0 + 800 * DAY;
    let old = now - 400 * DAY;
    let mid = now - 200 * DAY; // past a 30-day target, inside 365
    let bx = store.put_blob(b"x").expect("x");
    let by = store.put_blob(b"y").expect("y");
    let bb = store.put_blob(b"b").expect("b");
    let bz = store.put_blob(b"z").expect("z (unreferenced)");
    for (run, at) in [("cr_1", old), ("cr_2", old + 1), ("cr_3", mid), ("cr_4", now - DAY)] {
        run_row(&store, run, at);
    }
    // Collector A: two old items (blob x), one mid (blob y), one recent (blob y).
    store.write_collector(&evidence("ev_a1", "cr_1", "test.a", old, Some(bx.as_str())), &[result("cr_1", "a.c", Some("ev_a1"), old, Status::Pass)]).expect("a1");
    store.write_collector(&evidence("ev_a2", "cr_2", "test.a", old + 1, Some(bx.as_str())), &[result("cr_2", "a.c", Some("ev_a2"), old + 1, Status::Pass)]).expect("a2");
    store.write_collector(&evidence("ev_a3", "cr_3", "test.a", mid, Some(by.as_str())), &[result("cr_3", "a.c", Some("ev_a3"), mid, Status::Pass)]).expect("a3");
    store.write_collector(&evidence("ev_a4", "cr_4", "test.a", now - DAY, Some(by.as_str())), &[result("cr_4", "a.c", Some("ev_a4"), now - DAY, Status::Pass)]).expect("a4");
    // Collector B: one old item only: its latest, never pruned.
    store.write_collector(&evidence("ev_b1", "cr_1", "test.b", old, Some(bb.as_str())), &[result("cr_1", "b.c", Some("ev_b1"), old, Status::Gap)]).expect("b1");

    let report = store.prune(now, 30, "0.47.0-test", "0123456789abcdef").expect("prune");
    assert_eq!((report.evidence, report.results, report.blobs), (2, 2, 2), "{report:?}");
    for gone in ["ev_a1", "ev_a2"] {
        assert!(store.evidence(gone).expect("q").is_none(), "{gone} past retention");
    }
    for kept in ["ev_a3", "ev_a4", "ev_b1"] {
        assert!(store.evidence(kept).expect("q").is_some(), "{kept} kept");
    }
    let mut hashes = store.blob_hashes().expect("list");
    hashes.sort();
    let mut want = vec![by.clone(), bb.clone()];
    want.sort();
    assert_eq!(hashes, want, "x (only old rows) and z (no rows) removed");
    assert!(!hashes.contains(&bz));
    let run = store.run(&report.run_id).expect("q").expect("prune run row");
    assert_eq!(run.trigger, Trigger::Prune);
    assert_eq!(run.state, RunState::Ok);
    let note: Value = serde_json::from_str(run.note.as_deref().expect("note")).expect("json");
    assert_eq!(note["rows"], 4);
    assert_eq!(note["blobs"], 2);
    // B's latest result still reads.
    let latest = store.latest_results().expect("latest");
    assert!(latest.iter().any(|r| r.check_id == "b.c" && r.evidence_id.as_deref() == Some("ev_b1")));
}

/// T-RED-4 (store side): a canary in a stored blob; the Owner's purge of
/// that evidence id removes the blob, every same-content row and the results
/// citing them; the check reads unknown "removed by a purge"; no canary
/// bytes remain in compliance.db, its WAL or the blobs folder; the record
/// has ids, hashes, reason code and note, and no canary.
#[test]
fn purge_removes_the_evidence_and_leaves_no_canary_bytes() {
    let rig = Rig::new(true);
    let store = Store::open(&rig.root).expect("open");
    let canary = canary();
    let raw = json!({"user": "alex", "leaked": canary}).to_string();
    let h = store.put_blob(raw.as_bytes()).expect("blob");
    let other = store.put_blob(b"{\"clean\":true}").expect("clean blob");
    run_row(&store, "cr_1", T0);
    run_row(&store, "cr_2", T0 + HOUR);
    let mut e1 = evidence("ev_1", "cr_1", "test.ok", T0, Some(h.as_str()));
    e1.facts = json!({"leaked": canary});
    let mut e2 = evidence("ev_2", "cr_2", "test.ok", T0 + HOUR, Some(h.as_str())); // same content
    e2.facts = json!({"leaked": canary});
    let e3 = evidence("ev_3", "cr_2", "test.other", T0 + HOUR, Some(other.as_str()));
    store.write_collector(&e1, &[result("cr_1", "a.c", Some("ev_1"), T0, Status::Pass)]).expect("e1");
    store.write_collector(&e2, &[result("cr_2", "a.c", Some("ev_2"), T0 + HOUR, Status::Pass)]).expect("e2");
    store.write_collector(&e3, &[result("cr_2", "o.c", Some("ev_3"), T0 + HOUR, Status::Pass)]).expect("e3");
    assert!(!files_containing(&rig.root, &canary).is_empty(), "the canary is in the store before the purge");

    let req = PurgeRequest {
        scope: PurgeScope::EvidenceIds(vec!["ev_1".into()]),
        reason: PurgeReason::TypedPassword,
        note: Some("a typed password in the user box".into()),
        by: "login:alex".into(),
        via_owner_token: false,
    };
    let pending = store.request_purge(&req, T0 + 2 * HOUR).expect("request");
    assert_eq!(pending.state, PurgeState::AwaitingConfirmation);
    assert_eq!((pending.counts.evidence, pending.counts.blobs, pending.counts.results), (2, 1, 2));
    assert!(store.evidence("ev_1").expect("q").is_some(), "nothing deleted before the confirmation");

    let done = store.execute_purge(&pending.purge_id, T0 + 2 * HOUR + 1000, "0.47.0-test", "0123456789abcdef").expect("purge");
    assert_eq!(done.state, PurgeState::Done);
    assert_eq!((done.counts.evidence, done.counts.blobs, done.counts.results), (2, 1, 2));
    for gone in ["ev_1", "ev_2"] {
        assert!(store.evidence(gone).expect("q").is_none(), "{gone} purged");
    }
    assert!(store.evidence("ev_3").expect("q").is_some(), "other content kept");
    assert_eq!(store.read_blob(&h).expect("read"), None);
    assert!(store.read_blob(&other).expect("read").is_some());
    let latest = store.latest_results().expect("latest");
    let a = latest.iter().find(|r| r.check_id == "a.c").expect("a.c still on the card");
    assert_eq!(a.status, Status::Unknown);
    assert_eq!(a.reason, PURGED_REASON);
    assert_eq!(a.evidence_id, None);
    assert!(latest.iter().any(|r| r.check_id == "o.c" && r.status == Status::Pass));

    let hits = files_containing(&rig.root, &canary);
    assert!(hits.is_empty(), "canary bytes left in {hits:?}");
    let record = serde_json::to_string(&done).expect("record json");
    assert!(!record.contains(&canary));
    assert!(record.contains("ev_1") && record.contains("ev_2") && record.contains(&h) && record.contains("typed_password"));
    assert!(record.contains("a typed password in the user box"), "the note is stored by design");
    let run = store.run(done.run_id.as_deref().expect("run id")).expect("q").expect("purge run row");
    assert_eq!(run.trigger, Trigger::Purge);

    // A done purge can't run again.
    assert!(matches!(
        store.execute_purge(&pending.purge_id, T0 + 3 * HOUR, "v", "s"),
        Err(PurgeError::NotPending(PurgeState::Done))
    ));
}

/// §2.7: a purge not confirmed within 10 minutes ends `expired` and deletes
/// nothing; a scope is resolved at request time; bad requests are refused.
#[test]
fn an_unconfirmed_purge_expires_and_deletes_nothing() {
    let rig = Rig::new(true);
    let store = Store::open(&rig.root).expect("open");
    let h = store.put_blob(b"{}").expect("blob");
    run_row(&store, "cr_1", T0);
    store.write_collector(&evidence("ev_1", "cr_1", "test.ok", T0, Some(h.as_str())), &[]).expect("e1");
    let req = |scope| PurgeRequest { scope, reason: PurgeReason::Other, note: None, by: "owner-token".into(), via_owner_token: true };
    let p = store.request_purge(&req(PurgeScope::Collector("test.ok".into())), T0).expect("request");
    assert!(p.via_owner_token);
    assert_eq!(p.evidence_ids, vec!["ev_1".to_string()]);
    assert!(matches!(store.execute_purge(&p.purge_id, T0 + PURGE_TTL_MS + 1, "v", "s"), Err(PurgeError::Expired)));
    assert_eq!(store.purge(&p.purge_id).expect("q").expect("row").state, PurgeState::Expired);
    assert!(store.evidence("ev_1").expect("q").is_some(), "nothing deleted");
    assert!(matches!(
        store.execute_purge(&p.purge_id, T0 + PURGE_TTL_MS + 2, "v", "s"),
        Err(PurgeError::NotPending(PurgeState::Expired))
    ));
    assert!(matches!(store.request_purge(&req(PurgeScope::EvidenceIds(vec!["ev_nope".into()])), T0), Err(PurgeError::UnknownEvidence)));
    assert!(matches!(store.request_purge(&req(PurgeScope::Collector("test.none".into())), T0), Err(PurgeError::EmptyScope)));
    let long = PurgeRequest { note: Some("x".repeat(201)), ..req(PurgeScope::Collector("test.ok".into())) };
    assert!(matches!(store.request_purge(&long, T0), Err(PurgeError::NoteTooLong)));
}

// ── B-2: the framework ───────────────────────────────────────────────

/// T-FAIL-1, T-FAIL-2 and a missing source: a panicking, a timing-out and
/// a missing-source collector each give unknown with a reason, the run ends
/// `partial`, and the card renders.
#[test]
fn failing_collectors_read_unknown_and_the_run_is_partial() {
    let rig = Rig::new(true);
    let engine = rig.engine(vec![
        Fake::new("test.ok", Behaviour::Ok(json!({"n": 1}))).arc(),
        Fake::new("test.panic", Behaviour::Panic("boom".into())).arc(),
        Fake::new("test.slow", Behaviour::Sleep(Duration::from_secs(4))).with_timeout(Duration::from_secs(1)).arc(),
        Fake::new("test.missing", Behaviour::Err(CollectError::unavailable("the source isn't on this build"))).arc(),
    ]);
    let started = Instant::now();
    let out = engine.run_now(RunRequest::manual("login:alex", RunScope::All)).expect("run");
    assert!(started.elapsed() < Duration::from_secs(3), "the slow collector was abandoned at its timeout");
    assert_eq!(out.state, RunState::Partial);
    assert_eq!((out.collectors_ok, out.collectors_failed), (1, 3));

    let store = engine.existing_store().expect("q").expect("store");
    let run = store.run(&out.run_id).expect("q").expect("run row");
    assert_eq!(run.state, RunState::Partial);
    assert_eq!((run.collectors_ok, run.collectors_failed), (1, 3));
    let ev = store.run_evidence(&out.run_id).expect("evidence");
    let by = |id: &str| ev.iter().find(|e| e.collector_id == id).expect("evidence row").clone();
    assert_eq!(by("test.ok").outcome, Outcome::Ok);
    assert_eq!(by("test.panic").outcome, Outcome::Failed);
    assert_eq!(by("test.panic").error.as_deref(), Some("panic: collect panicked"));
    assert_eq!(by("test.slow").outcome, Outcome::Timeout);
    assert_eq!(by("test.missing").outcome, Outcome::Unavailable);
    assert_eq!(by("test.panic").raw_sha256, None);

    let card = engine.read_card().expect("card renders");
    let check = |prefix: &str| card.iter().find(|c| c.id.starts_with(prefix)).expect("check").clone();
    assert_eq!(check("test.ok.").status, Status::Pass);
    assert_eq!(check("test.panic.").status, Status::Unknown);
    assert_eq!(check("test.panic.").reason, "Collector `test.panic@1` stopped with an internal error.");
    assert_eq!(check("test.slow.").status, Status::Unknown);
    assert_eq!(check("test.slow.").reason, "Collector `test.slow@1` timed out after 1 s.");
    assert_eq!(check("test.missing.").status, Status::Unknown);
    assert!(check("test.missing.").reason.contains("can't read its source"), "{}", check("test.missing.").reason);
    // The stray result for a check the collector doesn't own was dropped.
    assert!(out.results.iter().all(|r| r.check_id != "not.mine"));
}

/// §3.2: collectors still running at the run cap read timeout.
#[test]
fn the_run_cap_stops_slow_collectors() {
    let rig = Rig::new(true);
    let engine = Arc::new(
        Engine::new(rig.env(), vec![Fake::new("test.slow", Behaviour::Sleep(Duration::from_secs(4))).with_timeout(Duration::from_secs(20)).arc()])
            .with_limits(RunLimits { max_parallel: 4, run_cap: Duration::from_millis(300) }),
    );
    let out = engine.run_now(RunRequest::ephemeral("login:alex", RunScope::All)).expect("run");
    assert_eq!(out.state, RunState::Failed);
    assert_eq!(out.evidence[0].outcome, Outcome::Timeout);
    assert_eq!(out.results[0].status, Status::Unknown);
    assert!(out.results[0].reason.contains("time limit"), "{}", out.results[0].reason);
}

/// T-FAIL-4: a second run while one is running returns the same run id.
#[test]
fn a_second_run_returns_the_running_id() {
    let rig = Rig::new(true);
    let engine = rig.engine(vec![Fake::new("test.slow", Behaviour::Sleep(Duration::from_millis(800))).arc()]);
    let RunStart::Started(id) = engine.start_run(RunRequest::manual("login:alex", RunScope::All)).expect("start") else {
        panic!("first run didn't start");
    };
    assert_eq!(engine.start_run(RunRequest::manual("login:alex", RunScope::All)).expect("second"), RunStart::AlreadyRunning(id.clone()));
    assert!(matches!(engine.run_now(RunRequest::manual("daemon", RunScope::All)), Err(EngineError::AlreadyRunning(r)) if r == id));
    wait_idle(&engine);
    let store = engine.existing_store().expect("q").expect("store");
    assert_eq!(store.run(&id).expect("q").expect("row").state, RunState::Ok);
    assert!(matches!(engine.start_run(RunRequest::manual("login:alex", RunScope::All)).expect("third"), RunStart::Started(n) if n != id));
    wait_idle(&engine);
}

/// T-REP-1: a collector run twice over unchanged sources gives the same
/// `raw_sha256` (and one blob).
#[test]
fn rerunning_over_unchanged_sources_gives_the_same_hash() {
    let rig = Rig::new(true);
    let engine = rig.engine(vec![Fake::new("test.ok", Behaviour::Ok(json!({"users": ["u_1", "u_2"]}))).arc()]);
    let a = engine.run_now(RunRequest::manual("daemon", RunScope::All)).expect("run 1");
    rig.clock.fetch_add(HOUR, Ordering::SeqCst);
    let b = engine.run_now(RunRequest::manual("daemon", RunScope::All)).expect("run 2");
    assert!(a.evidence[0].raw_sha256.is_some());
    assert_eq!(a.evidence[0].raw_sha256, b.evidence[0].raw_sha256);
    assert_ne!(a.evidence[0].id, b.evidence[0].id);
    assert_eq!(engine.existing_store().expect("q").expect("store").blob_hashes().expect("list").len(), 1);
}

fn stored(status: Status, collected_at: i64, version: u32) -> StoredResult {
    StoredResult { collector_version: Some(version), ..result("cr_1", "test.ok.check0", Some("ev_1"), collected_at, status) }
}

/// T-STALE-1..4: staleness is applied on read. Old evidence reads unknown,
/// never its last status; evidence from an older collector version reads
/// unknown; 25 h 59 min keeps its status.
#[test]
fn staleness_is_applied_on_read() {
    let now = T0;
    let (s, why) = effective_status(&stored(Status::Pass, now - 27 * HOUR, 1), now, Some(1));
    assert_eq!(s, Status::Unknown, "T-STALE-1");
    assert_eq!(why, "Evidence is 27 h old (limit 26 h). Run the checks again.");
    assert_eq!(why, stale_reason(27, 26));
    let (s, _) = effective_status(&stored(Status::Gap, now - 27 * HOUR, 1), now, Some(1));
    assert_eq!(s, Status::Unknown, "T-STALE-2: not the old gap either");
    let (s, why) = effective_status(&stored(Status::Pass, now - HOUR, 1), now, Some(2));
    assert_eq!(s, Status::Unknown, "T-STALE-3");
    assert!(why.starts_with("The check changed in this ") && why.ends_with(" version. Run the checks again."), "{why}");
    let (s, why) = effective_status(&stored(Status::Gap, now - (26 * HOUR - 60_000), 1), now, Some(1));
    assert_eq!((s, why.as_str()), (Status::Gap, "Rule holds."), "T-STALE-4");
}

/// T-STALE end to end: a stored pass reads unknown once the clock moves
/// past its window; a fresh run brings it back.
#[test]
fn the_card_goes_unknown_when_evidence_is_stale() {
    let rig = Rig::new(true);
    let engine = rig.engine(vec![Fake::new("test.ok", Behaviour::Ok(json!({}))).arc()]);
    engine.run_now(RunRequest::manual("daemon", RunScope::All)).expect("run");
    assert_eq!(engine.read_card().expect("card")[0].status, Status::Pass);
    rig.clock.fetch_add(27 * HOUR, Ordering::SeqCst);
    let card = engine.read_card().expect("card");
    assert_eq!(card[0].status, Status::Unknown);
    assert!(card[0].reason.starts_with("Evidence is 27 h old"), "{}", card[0].reason);
    engine.run_now(RunRequest::manual("daemon", RunScope::All)).expect("rerun");
    assert_eq!(engine.read_card().expect("card")[0].status, Status::Pass);
}

/// T-ROLL-1..3 and the §3.5 shape.
#[test]
fn roll_up_and_check_shape() {
    assert_eq!(rollup([Status::Pass, Status::Unknown, Status::Gap]), Status::Gap, "T-ROLL-1");
    assert_eq!(rollup([Status::Pass, Status::Unknown]), Status::Unknown, "T-ROLL-2");
    assert_eq!(rollup([]), Status::Pass);
    let def = &defs("test.shape", Area::Access, 1)[0];
    let empty = build_check_view(def, "test.shape", 1, &[], T0, OwnerMode::SelfHosted);
    assert_eq!((empty.status, empty.reason.as_str()), (Status::Pass, NO_ITEMS_REASON), "T-ROLL-3: pass with a reason");

    let mut a = result("cr_1", def.id, Some("ev_1"), T0 - HOUR, Status::Pass);
    a.subject_kind = SubjectKind::Grant;
    a.subject_id = "vg_1".into();
    a.subject_name = "sales: API_KEY (fetch)".into();
    let mut b = a.clone();
    b.subject_id = "vg_2".into();
    b.status = Status::Gap;
    b.reason = "No expiry. Granted 2026-08-14 by login:alex.".into();
    b.related_evidence = vec!["ev_0".into()];
    let mut a2 = a.clone();
    a2.collector_id = Some("test.shape".into());
    let mut b2 = b.clone();
    b2.collector_id = Some("test.shape".into());
    let v = build_check_view(def, "test.shape", 1, &[a2, b2], T0, OwnerMode::Hosted);
    assert_eq!(v.status, Status::Gap);
    assert_eq!(v.reason, "No expiry. Granted 2026-08-14 by login:alex.");
    assert_eq!(v.fix.as_deref(), Some("Do the thing in Settings."), "T-COPY-2: a gap has a fix");
    assert_eq!(v.owner_label, OwnerLabel::Client);
    let j = serde_json::to_value(&v).expect("json");
    for key in ["id", "area", "group", "title", "status", "reason", "fix", "ownerLabel", "criteria", "evidenceId", "relatedEvidenceIds", "collectedAt", "collector", "staleAfter", "selfReported", "label", "items"] {
        assert!(j.get(key).is_some(), "missing {key}: {j}");
    }
    assert_eq!(j["collector"], "test.shape@1");
    assert_eq!(j["label"], "unsigned snapshot");
    assert_eq!(j["status"], "gap");
    assert!(j["collectedAt"].as_str().expect("time").ends_with('Z'));
    assert_eq!(j["relatedEvidenceIds"], json!(["ev_0"]));
    assert_eq!(j["items"].as_array().expect("items").len(), 2);
    assert_eq!(j["items"][1]["subjectKind"], "grant");
    assert!(j["items"][1].get("subjectOwner").is_none(), "owner ids aren't in the item JSON");
}

/// §3.6: in the Agents area a self-reported pass reads unknown, a
/// self-reported gap stays gap; other areas keep the status. The fence state
/// comes from live sessions only.
#[test]
fn self_reported_rule_and_live_fence_state() {
    let agent = Subject::new(SubjectKind::Agent, "ws_sales", "sales", Some("u_1".into()));
    let mut r = CheckResult::item("agents.x", agent.clone(), Status::Pass, "ok").with_self_reported(true);
    apply_self_reported(Area::Agents, &mut r);
    assert_eq!(r.status, Status::Unknown);
    assert_eq!(r.reason, "Self-reported: `sales` isn't fenced, so it could have changed this record.");
    let mut g = CheckResult::item("agents.x", agent, Status::Gap, "bad").with_self_reported(true);
    apply_self_reported(Area::Agents, &mut g);
    assert_eq!(g.status, Status::Gap);
    let mut rec = CheckResult::server("agents.named_principal", Status::Pass, "ok").with_self_reported(true);
    apply_self_reported(Area::Agents, &mut rec);
    assert_eq!((rec.status, rec.reason.as_str()), (Status::Unknown, super::framework::SELF_REPORTED_RECORD));
    let mut change = CheckResult::server("change.binary_verified", Status::Pass, "ok").with_self_reported(true);
    apply_self_reported(Area::Change, &mut change);
    assert_eq!(change.status, Status::Pass, "the label shows but the status is kept");

    let roots = vec![("ws_sales".to_string(), PathBuf::from("/srv/sales")), ("ws_ops".to_string(), PathBuf::from("/srv/ops"))];
    let s = |kind, ws: Option<&str>, dir: Option<&str>, fence| LiveSession {
        kind,
        workspace_id: ws.map(str::to_string),
        start_dir: dir.map(PathBuf::from),
        fence,
    };
    let fenced = || FenceState::Fenced { mode: "block".into() };
    let snap = FenceSnapshot::from_sessions(
        Platform::Linux,
        vec![
            s(SessionKind::Agent, Some("ws_sales"), None, fenced()),
            s(SessionKind::Tab, None, Some("/srv/sales/sub"), fenced()),
            s(SessionKind::Agent, Some("ws_ops"), None, FenceState::NoRecord),
            s(SessionKind::Tab, None, Some("/srv/sales2"), fenced()),
        ],
    );
    assert_eq!(snap.agent("ws_sales", &roots), AgentFence::Fenced);
    assert_eq!(snap.agent("ws_ops", &roots), AgentFence::Unfenced { reason: "unfenced (no record)".into() });
    assert_eq!(snap.agent("ws_idle", &roots), AgentFence::NotRunning);
    assert!(AgentFence::NotRunning.counts_as_unfenced(), "not running counts as unfenced for the rule");
    assert!(snap.any_unfenced(["ws_sales", "ws_ops"], &roots));
    assert!(!snap.any_unfenced(["ws_sales"], &roots));
    assert_eq!(snap.unmapped(&roots).len(), 1, "/srv/sales2 is not under /srv/sales");
    // A tab in the workspace that runs unfenced makes the agent unfenced.
    let snap2 = FenceSnapshot::from_sessions(
        Platform::Linux,
        vec![
            s(SessionKind::Agent, Some("ws_sales"), None, fenced()),
            s(SessionKind::Worktree, None, Some("/srv/sales/wt"), FenceState::Unfenced { reason: "isolation is off".into() }),
        ],
    );
    assert_eq!(snap2.agent("ws_sales", &roots), AgentFence::Unfenced { reason: "isolation is off".into() });
    let mac = FenceSnapshot::from_sessions(Platform::MacOs, vec![s(SessionKind::Agent, Some("ws_sales"), None, fenced())]);
    assert!(matches!(mac.agent("ws_sales", &roots), AgentFence::Unfenced { .. }), "macOS sessions are unfenced");
    let unread = FenceSnapshot::unreadable(Platform::Linux);
    assert_eq!(unread.agent("ws_sales", &roots), AgentFence::Unknown, "a read error is unknown, never fenced");
    assert!(unread.any_unfenced(["ws_sales"], &roots));
}

/// The framework enforces the self-reported rule on what `evaluate`
/// returns.
#[test]
fn the_runner_applies_the_self_reported_rule() {
    let rig = Rig::new(false);
    let mut f = Fake::new("test.agents", Behaviour::Ok(json!({})));
    f.area = Area::Agents;
    f.checks = defs("test.agents", Area::Agents, 1);
    f.agent_subject = Some("sales");
    let engine = rig.engine(vec![f.arc()]);
    let out = engine.run_now(RunRequest::ephemeral("login:alex", RunScope::All)).expect("run");
    assert_eq!(out.results[0].status, Status::Unknown);
    assert!(out.results[0].self_reported);
    assert!(out.evidence[0].self_reported, "evidence is self-reported when a result is");
}

/// §3.7: owner labels follow the server's mode.
#[test]
fn owner_labels_follow_the_mode() {
    let d = defs("test.owner", Area::Access, 1)[0];
    assert_eq!(d.owner_label(OwnerMode::SelfHosted), OwnerLabel::Platform);
    assert_eq!(d.owner_label(OwnerMode::Hosted), OwnerLabel::Client);
}

/// A check `evaluate` leaves without a result reads unknown, never pass.
#[test]
fn a_check_with_no_result_reads_unknown() {
    let rig = Rig::new(false);
    let mut f = Fake::new("test.silent", Behaviour::Ok(json!({})));
    f.status = None;
    let out = rig.engine(vec![f.arc()]).run_now(RunRequest::ephemeral("daemon", RunScope::All)).expect("run");
    assert_eq!(out.results.len(), 1);
    assert_eq!((out.results[0].status, out.results[0].reason.as_str()), (Status::Unknown, NO_RESULT_REASON));
}

/// One check id runs only its collector; facts of others come from stored
/// evidence and are cited as related evidence.
#[test]
fn a_scoped_run_runs_one_collector() {
    let rig = Rig::new(true);
    let engine = rig.engine(vec![
        Fake::new("test.ok", Behaviour::Ok(json!({"n": 1}))).arc(),
        Fake::new("test.two", Behaviour::Ok(json!({"n": 2}))).arc(),
    ]);
    let full = engine.run_now(RunRequest::manual("daemon", RunScope::All)).expect("full");
    let ok_ev = full.evidence.iter().find(|e| e.collector_id == "test.ok").expect("ok ev").id.clone();
    let one = engine.run_now(RunRequest::manual("daemon", RunScope::Check("test.two.check0".into()))).expect("one");
    assert_eq!(one.evidence.len(), 1);
    assert_eq!(one.evidence[0].collector_id, "test.two");
    assert_eq!(one.results[0].related_evidence, vec![ok_ev]);
    assert!(matches!(engine.run_now(RunRequest::manual("daemon", RunScope::Check("nope".into()))), Err(EngineError::UnknownCheck)));
}

// ── redaction (§2.5) ─────────────────────────────────────────────────

/// T-RED-1 (framework part): a canary planted in a dropped source field,
/// in a panicking collector's message and around a failing one never
/// reaches `~/.k2/compliance/` (blobs, db, WAL), the run's results or any
/// `error` column; and the redactions are listed.
#[test]
fn a_planted_canary_never_reaches_the_store() {
    let rig = Rig::new(true);
    let canary = canary();
    std::fs::write(
        rig.home.join("fake-source.json"),
        json!({
            "name": "alex",
            "password_hash": canary,
            "path": "/home/fakeuser/project/.env",
            "nested": {"token": canary},
        })
        .to_string(),
    )
    .expect("source");
    let engine = rig.engine(vec![
        Fake::new("test.source", Behaviour::Source).arc(),
        Fake::new("test.panic", Behaviour::Panic(format!("failed reading {canary}"))).arc(),
        Fake::new("test.err", Behaviour::Err(CollectError::new(ErrorCode::ParseFailed, "bad output"))).arc(),
        Fake::new("test.slow", Behaviour::Sleep(Duration::from_secs(3))).with_timeout(Duration::from_secs(1)).arc(),
    ]);
    let out = engine.run_now(RunRequest::manual("daemon", RunScope::All)).expect("run");
    assert_eq!((out.collectors_ok, out.collectors_failed), (1, 3));
    let src = out.evidence.iter().find(|e| e.collector_id == "test.source").expect("source ev");
    assert_eq!(src.redactions, vec!["nested".to_string(), "password_hash".to_string()]);
    assert_eq!(src.facts["path"], "~/project/.env");
    for e in &out.evidence {
        assert!(!e.error.clone().unwrap_or_default().contains(&canary), "error column of {}", e.collector_id);
    }
    let all = format!("{:?}{:?}", out.evidence, out.results);
    assert!(!all.contains(&canary), "canary in the run's output");
    assert!(!all.contains("fakeuser"), "the OS user name in the run's output");
    let store = engine.existing_store().expect("q").expect("store");
    store.checkpoint_truncate().expect("checkpoint");
    drop(store);
    let hits = files_containing(&rig.root, &canary);
    assert!(hits.is_empty(), "canary found in {hits:?}");
    // The WAL is checked too while it holds frames.
    let store = engine.existing_store().expect("q").expect("store");
    engine.run_now(RunRequest::manual("daemon", RunScope::All)).expect("second run");
    assert!(files_containing(&rig.root, &canary).is_empty(), "canary in db, WAL or blobs after a second run");
    drop(store);
}

/// T-RED-2: no string literal in the compliance module selects `*`. New
/// collector files under `src/compliance/` are covered as they land.
#[test]
fn no_select_star_in_compliance_sources() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join("compliance");
    let mut checked = 0;
    let mut bad = Vec::new();
    for file in files_under(&dir).into_iter().filter(|p| p.extension().is_some_and(|e| e == "rs")) {
        let text = std::fs::read_to_string(&file).expect("read source");
        for lit in string_literals(&text) {
            if lit.to_ascii_lowercase().contains("select") {
                checked += 1;
                if lint_sql(&lit).is_err() {
                    bad.push(format!("{}: {lit}", file.display()));
                }
            }
        }
    }
    assert!(checked > 5, "the scan found the module's SQL ({checked} literals)");
    assert!(bad.is_empty(), "select-star queries in compliance sources: {bad:#?}");
}

/// String literal contents of Rust source (plain and raw strings), skipping
/// line comments and char literals.
fn string_literals(src: &str) -> Vec<String> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'\'' if b.get(i + 2) == Some(&b'\'') || (b.get(i + 1) == Some(&b'\\') && b.get(i + 3) == Some(&b'\'')) => {
                i += if b.get(i + 1) == Some(&b'\\') { 4 } else { 3 };
            }
            b'r' if matches!(b.get(i + 1), Some(b'#') | Some(b'"'))
                && (i == 0 || !b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'b') =>
            {
                let mut j = i + 1;
                let mut hashes = 0;
                while b.get(j) == Some(&b'#') {
                    hashes += 1;
                    j += 1;
                }
                if b.get(j) != Some(&b'"') {
                    i += 1;
                    continue;
                }
                let end = format!("\"{}", "#".repeat(hashes));
                let start = j + 1;
                match src[start..].find(&end) {
                    Some(k) => {
                        out.push(src[start..start + k].to_string());
                        i = start + k + end.len();
                    }
                    None => break,
                }
            }
            b'"' => {
                let mut s = Vec::new();
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    if b[i] == b'\\' {
                        i += 1;
                        if b.get(i) == Some(&b'\n') {
                            i += 1;
                            while i < b.len() && b[i].is_ascii_whitespace() {
                                i += 1;
                            }
                            continue;
                        }
                    }
                    if i < b.len() {
                        s.push(b[i]);
                    }
                    i += 1;
                }
                out.push(String::from_utf8_lossy(&s).to_string());
                i += 1;
            }
            _ => i += 1,
        }
    }
    out
}

/// R-6 at run time: a collector whose recorded query selects `*` is failed
/// and its raw bytes are not kept.
#[test]
fn a_select_star_query_is_refused_at_run_time() {
    let rig = Rig::new(true);
    let q = format!("SELECT {} FROM permission_requests", "*");
    let engine = rig.engine(vec![Fake::new("test.lazy", Behaviour::Query(q)).arc()]);
    let out = engine.run_now(RunRequest::manual("daemon", RunScope::All)).expect("run");
    assert_eq!(out.evidence[0].outcome, Outcome::Failed);
    assert_eq!(out.evidence[0].error.as_deref(), Some("lint: the recorded query selects every column"));
    assert_eq!(out.evidence[0].raw_sha256, None);
    assert_eq!(out.results[0].status, Status::Unknown);
    assert!(engine.existing_store().expect("q").expect("store").blob_hashes().expect("list").is_empty());
}

// ── off by default (11-25) ───────────────────────────────────

/// Compliance is off by default: after a full init (engine, scheduler,
/// settings applied, card read) no scheduler runs and no store folder
/// exists; persisted runs and prunes are refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn off_by_default_no_scheduler_and_no_store() {
    let rig = Rig::new(false);
    let mut env = rig.env();
    // The real default, not the rig's switch.
    let defaults: Arc<dyn Fn() -> AppSettings + Send + Sync> = Arc::new(AppSettings::default);
    env.settings = defaults;
    let engine = Arc::new(Engine::new(env, vec![Fake::new("test.ok", Behaviour::Ok(json!({}))).arc()]));
    let scheduler = Scheduler::new(Arc::clone(&engine), tokio::runtime::Handle::current()).with_startup_delay(Duration::from_millis(10));
    scheduler.apply(&AppSettings::default().compliance);
    assert!(!ComplianceSettings::default().enabled);
    assert!(!scheduler.is_running(), "no scheduler while off");
    assert!(!engine.enabled());
    let card = engine.read_card().expect("card");
    assert_eq!(card[0].status, Status::Unknown);
    assert_eq!(card[0].reason, NEVER_RUN_REASON);
    assert!(matches!(engine.run_now(RunRequest::manual("login:alex", RunScope::All)), Err(EngineError::Disabled)));
    assert!(matches!(engine.start_run(RunRequest::manual("login:alex", RunScope::All)), Err(EngineError::Disabled)));
    assert!(matches!(engine.prune_now(), Err(EngineError::Disabled)));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!rig.root.exists(), "no ~/.k2/compliance while off");
    assert!(engine.last_full_run_finished().expect("q").is_none());
    assert!(!rig.root.exists(), "reading never creates the store");
}

/// An on-demand run with `persist = false` returns results and writes
/// nothing to disk.
#[test]
fn an_ephemeral_run_writes_nothing() {
    let rig = Rig::new(false);
    std::fs::write(rig.home.join("fake-source.json"), json!({"name": "alex"}).to_string()).expect("source");
    let before = files_under(&rig._dir.0);
    let engine = rig.engine(vec![
        Fake::new("test.ok", Behaviour::Ok(json!({"n": 1}))).arc(),
        Fake::new("test.source", Behaviour::Source).arc(),
        Fake::new("test.panic", Behaviour::Panic("boom".into())).arc(),
    ]);
    let out = engine.run_now(RunRequest::ephemeral("login:alex", RunScope::All)).expect("ephemeral run");
    assert!(!out.persisted);
    assert_eq!((out.collectors_ok, out.collectors_failed), (2, 1));
    assert_eq!(out.state, RunState::Partial);
    assert!(out.evidence.iter().all(|e| e.collector_id == "test.panic" || e.raw_sha256.is_some()), "hashes are computed in memory");
    let card = out.card(engine.collectors(), T0, OwnerMode::SelfHosted);
    assert_eq!(card.iter().filter(|c| c.status == Status::Pass).count(), 2);
    assert_eq!(files_under(&rig._dir.0), before, "nothing written to disk");
    assert!(!rig.root.exists());
    // The same holds with compliance on: persist = false never writes.
    rig.enabled.store(true, Ordering::SeqCst);
    engine.run_now(RunRequest::ephemeral("login:alex", RunScope::All)).expect("ephemeral run while on");
    assert!(!rig.root.exists());
}

/// Turning compliance on starts the scheduler with no restart (the startup
/// run lands in the store); turning it off stops it and keeps the evidence.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turning_compliance_on_starts_the_scheduler() {
    let rig = Rig::new(false);
    let engine = rig.engine(vec![Fake::new("test.ok", Behaviour::Ok(json!({}))).arc()]);
    let scheduler = Scheduler::new(Arc::clone(&engine), tokio::runtime::Handle::current()).with_startup_delay(Duration::from_millis(20));
    let off = ComplianceSettings::default();
    let on = ComplianceSettings { enabled: true, ..ComplianceSettings::default() };
    scheduler.apply(&off);
    assert!(!scheduler.is_running());

    rig.enabled.store(true, Ordering::SeqCst);
    scheduler.apply(&on);
    assert!(scheduler.is_running(), "turning it on starts the scheduler");
    scheduler.apply(&on);
    assert!(scheduler.is_running(), "applying again keeps one task");
    let until = Instant::now() + Duration::from_secs(20);
    let run = loop {
        if let Some(s) = engine.existing_store().expect("q") {
            if let Some(r) = s.runs(10).expect("runs").into_iter().find(|r| r.trigger == Trigger::Startup && r.finished_at.is_some()) {
                break r;
            }
        }
        assert!(Instant::now() < until, "the startup run never landed");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(run.state, RunState::Ok);

    rig.enabled.store(false, Ordering::SeqCst);
    scheduler.apply(&off);
    assert!(!scheduler.is_running(), "turning it off stops the scheduler");
    let store = engine.existing_store().expect("q").expect("store kept");
    assert!(!store.latest_results().expect("results").is_empty(), "evidence kept when turned off");
    assert!(matches!(engine.run_now(RunRequest::manual("daemon", RunScope::All)), Err(EngineError::Disabled)), "nothing new is written");
}

#[path = "tests_blob_sweep.rs"]
mod blob_sweep;

// ── the owner split while it is unknown ─────────────────────────────────

/// A collector whose checks depend on the owner split, passing every line.
struct SplitDependent;

static SPLIT_CHECKS: [CheckDef; 1] = [CheckDef {
    id: "test.split",
    area: Area::Access,
    group: None,
    title: "Depends on the owner split",
    criteria: &[],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Client,
    fix: "Fix it.",
}];

impl Collector for SplitDependent {
    fn id(&self) -> &'static str {
        "test.split"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Access
    }
    fn checks(&self) -> &'static [CheckDef] {
        &SPLIT_CHECKS
    }
    fn collect(&self, _ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let facts = json!({"n": 1});
        Ok(Collected {
            raw: facts.to_string().into_bytes(),
            media_type: "application/json",
            query: "constant".into(),
            source_kind: SourceKind::Constant,
            source_ref: "test".into(),
            facts,
            redactions: Vec::new(),
            window: None,
        })
    }
    fn evaluate(&self, _facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        vec![
            CheckResult::server("test.split", Status::Pass, "Rule holds."),
            CheckResult::item("test.split", Subject::new(SubjectKind::Login, "u_1", "alex", None), Status::Pass, "Named."),
        ]
    }
    fn depends_on_owner_split(&self) -> bool {
        true
    }
}

/// While the owner split is unknown, a check that depends on it never
/// shows a pass, on the check or an item; once the split is known again it
/// does. Bite `unknownpass` (no hold on the card read) fails it.
#[test]
fn an_unknown_owner_split_never_shows_a_pass() {
    use super::runner::OwnerSplit;
    let rig = Rig::new(true);
    let unknown = Arc::new(AtomicBool::new(false));
    let mut env = rig.env();
    let flag = Arc::clone(&unknown);
    env.owner_split_now = Some(Arc::new(move || OwnerSplit {
        mode: OwnerMode::Hosted,
        unknown: flag.load(Ordering::SeqCst),
        note: None,
        store_seen: Some(false),
        claim_seen: Some(false),
    }));
    let engine = Arc::new(Engine::new(env, vec![Arc::new(SplitDependent) as Arc<dyn Collector>]));
    engine.run_now(RunRequest::manual("daemon", RunScope::All)).expect("run");
    let card = engine.read_card().expect("card");
    assert_eq!(card[0].status, Status::Pass, "known split: the check passes");
    unknown.store(true, Ordering::SeqCst);
    let card = engine.read_card().expect("card");
    assert_eq!(card[0].status, Status::Unknown, "unknown split: never a pass");
    assert_eq!(card[0].reason, super::view::SPLIT_UNKNOWN_REASON);
    assert!(card[0].items.iter().all(|i| i.status != Status::Pass), "{:?}", card[0].items);
    assert!(card.iter().all(|c| c.status != Status::Pass));
}

/// The run path (Steward S3, S5): a run reads the owner split once, at its
/// start, and its own card (`held_card`, the one an ephemeral run answers
/// with) holds every split-dependent pass when that read was unknown.
/// Bites `runhold` (no hold on the run's card) and `splitonce` (a second
/// read inside the run) fail it.
#[test]
fn a_run_reads_the_owner_split_once_and_its_card_never_shows_a_pass_while_unknown() {
    use super::runner::OwnerSplit;
    use std::sync::atomic::AtomicUsize;
    let rig = Rig::new(true);
    let reads = Arc::new(AtomicUsize::new(0));
    let unknown = Arc::new(AtomicBool::new(true));
    let mut env = rig.env();
    let (count, flag) = (Arc::clone(&reads), Arc::clone(&unknown));
    env.owner_split_now = Some(Arc::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
        OwnerSplit { mode: OwnerMode::Hosted, unknown: flag.load(Ordering::SeqCst), note: None, store_seen: Some(false), claim_seen: Some(false) }
    }));
    let engine = Arc::new(Engine::new(env, vec![Arc::new(SplitDependent) as Arc<dyn Collector>]));
    let out = engine.run_now(RunRequest::ephemeral("daemon", RunScope::All)).expect("run");
    assert_eq!(reads.load(Ordering::SeqCst), 1, "one read of the owner split per run");
    assert!(out.split.unknown);
    let card = out.held_card(engine.collectors(), T0);
    assert_eq!(card[0].status, Status::Unknown, "the run's own card: never a pass");
    assert_eq!(card[0].reason, super::view::SPLIT_UNKNOWN_REASON);
    assert!(card[0].items.iter().all(|i| i.status != Status::Pass), "{:?}", card[0].items);
    unknown.store(false, Ordering::SeqCst);
    let out = engine.run_now(RunRequest::ephemeral("daemon", RunScope::All)).expect("run");
    assert_eq!(out.held_card(engine.collectors(), T0)[0].status, Status::Pass, "known split: it passes");
}

/// Fail closed (Steward, 0.46.20): only nothing at compliance.db's path
/// reads as "no runs saw it". Anything else there that can't be read as a
/// store counts as seen: a corrupt file, an emptied file, a folder, a link.
#[test]
fn a_compliance_db_that_cant_be_read_counts_as_having_seen_the_login_store() {
    let dir = TempDir::new("compliance-unreadable");
    let root = dir.0.join("compliance");
    std::fs::create_dir_all(&root).expect("root");
    let db = root.join(super::store::DB_FILE);
    assert_eq!(super::store::runs_saw_login_store(&root), None, "nothing there");
    std::fs::write(&db, b"this is not a database, not even close to one").expect("corrupt");
    assert_eq!(super::store::runs_saw_login_store(&root), Some(super::store::RunsSaw::Unreadable), "a corrupt file");
    std::fs::write(&db, b"").expect("emptied");
    assert_eq!(super::store::runs_saw_login_store(&root), Some(super::store::RunsSaw::Unreadable), "an emptied file");
    std::fs::remove_file(&db).expect("rm");
    std::fs::create_dir(&db).expect("a folder in its place");
    assert_eq!(super::store::runs_saw_login_store(&root), Some(super::store::RunsSaw::Unreadable), "a folder");
    std::fs::remove_dir(&db).expect("rmdir");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("nowhere"), &db).expect("a dangling link");
        assert_eq!(super::store::runs_saw_login_store(&root), Some(super::store::RunsSaw::Unreadable), "a link");
    }
}

/// MUST (Steward, 0.46.20): a compliance.db this process can't open for
/// reading (its permissions) counts as unreadable, never as not seen. The
/// test can't take a file's read away from root, so as root it says so and
/// checks only the rest (the log shows which).
#[cfg(unix)]
#[test]
fn a_compliance_db_without_read_permission_reads_as_unreadable() {
    use std::os::unix::fs::PermissionsExt;
    let rig = Rig::new(true);
    drop(Store::open(&rig.root).expect("a real store"));
    let db = rig.root.join(super::store::DB_FILE);
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o000)).expect("chmod 000");
    let root_user = std::fs::File::open(&db).is_ok();
    let got = super::store::runs_saw_login_store(&rig.root);
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o600)).expect("chmod back");
    if root_user {
        eprintln!("running as a user who reads any file: the permission case can't be made here");
        return;
    }
    eprintln!("the permission case ran: compliance.db at 000");
    assert_eq!(got, Some(super::store::RunsSaw::Unreadable));
}

/// S6 (Steward, 0.46.20): compliance.db is never opened through a link,
/// for the store or for the read-only look; the link's target is untouched.
#[cfg(unix)]
#[test]
fn compliance_db_is_never_opened_through_a_link() {
    let dir = TempDir::new("compliance-link");
    let root = dir.0.join("compliance");
    std::fs::create_dir_all(&root).expect("root");
    let target = dir.0.join("elsewhere.db");
    std::fs::write(&target, b"").expect("target");
    std::os::unix::fs::symlink(&target, root.join(super::store::DB_FILE)).expect("link");
    assert!(Store::open(&root).is_err(), "the store refuses a link");
    assert_eq!(std::fs::metadata(&target).expect("target").len(), 0, "the target is untouched");
    assert_eq!(super::store::runs_saw_login_store(&root), Some(super::store::RunsSaw::Unreadable));
}

/// A home reached through a link opens its store: K5's `~/.k2` after a
/// switch is a link to `~/.k5`, a home folder may be one, and a Mac's temp
/// folders are under `/var` (a link to `/private/var`). SQLite's no-follow
/// refuses a link anywhere in the path, so the folders above the store's are
/// resolved first. A link at the store's own folder is still refused, and
/// no database is made through it.
#[cfg(unix)]
#[test]
fn a_store_under_a_linked_home_opens_and_a_linked_store_folder_does_not() {
    let dir = TempDir::new("compliance-linked-home");
    let real = dir.0.join("real-home");
    std::fs::create_dir_all(&real).expect("home");
    let home = dir.0.join("linked-home");
    std::os::unix::fs::symlink(&real, &home).expect("home link");
    let root = home.join("compliance");
    drop(Store::open(&root).expect("a store under a linked home opens"));
    assert!(real.join("compliance").join(super::store::DB_FILE).is_file(), "the database is in the real home");
    assert_eq!(super::store::runs_saw_login_store(&root), Some(super::store::RunsSaw::NotSeen), "and reads back through the home's link");
    let elsewhere = dir.0.join("elsewhere");
    let other = dir.0.join("other-home");
    std::fs::create_dir_all(&elsewhere).expect("elsewhere");
    std::fs::create_dir_all(&other).expect("other home");
    std::os::unix::fs::symlink(&elsewhere, other.join("compliance")).expect("store folder link");
    assert!(Store::open(&other.join("compliance")).is_err(), "a link at the store's own folder is refused");
    assert!(!elsewhere.join(super::store::DB_FILE).exists(), "no database is made through it");
}

/// The store's v2 records what each run saw of the login store; a v1 file
/// is upgraded once, and its old runs read as neither seen nor unseen.
#[test]
fn runs_record_what_they_saw_of_the_login_store() {
    let rig = Rig::new(true);
    assert_eq!(super::store::runs_saw_login_store(&rig.root), None, "no compliance.db");
    let store = Store::open(&rig.root).expect("open");
    store
        .insert_run(&super::store::RunRow {
            run_id: "cr_seen".into(),
            trigger: Trigger::Manual,
            triggered_by: "daemon".into(),
            scope: "all".into(),
            started_at: T0,
            finished_at: None,
            state: RunState::Running,
            collectors_ok: 0,
            collectors_failed: 0,
            k2_version: "t".into(),
            server_id: "s".into(),
            note: None,
        })
        .expect("run");
    assert_eq!(super::store::runs_saw_login_store(&rig.root), Some(super::store::RunsSaw::NotSeen));
    store.record_run_seen("cr_seen", Some(true), Some(false)).expect("seen");
    assert_eq!(super::store::runs_saw_login_store(&rig.root), Some(super::store::RunsSaw::Seen));
    drop(store);
    // A v1 file (from before 0.46.20) is upgraded in place.
    let dir = TempDir::new("compliance-v1");
    let root = dir.0.join("compliance");
    std::fs::create_dir_all(&root).expect("root");
    let conn = rusqlite::Connection::open(root.join(super::store::DB_FILE)).expect("db");
    conn.execute_batch(super::store::SCHEMA_V1_FOR_TESTS).expect("v1");
    conn.execute_batch("PRAGMA user_version = 1").expect("v1");
    drop(conn);
    assert_eq!(super::store::runs_saw_login_store(&root), Some(super::store::RunsSaw::NotSeen), "a v1 file has nothing seen");
    drop(Store::open(&root).expect("upgrade"));
    let conn = rusqlite::Connection::open(root.join(super::store::DB_FILE)).expect("db");
    let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).expect("v");
    assert_eq!(v, super::store::SCHEMA_VERSION);
    conn.prepare("SELECT store_seen, claim_seen FROM compliance_runs").expect("the v2 columns");
}

fn user_version(db: &Path) -> i64 {
    let conn = rusqlite::Connection::open(db).expect("db");
    conn.query_row("PRAGMA user_version", [], |r| r.get(0)).expect("user_version")
}

/// A v1 file plus `alters`, at `version`, holding one run that saw the store.
fn fixture_store(tag: &str, alters: &str, version: i64) -> (TempDir, PathBuf) {
    let dir = TempDir::new(tag);
    let root = dir.0.join("compliance");
    std::fs::create_dir_all(&root).expect("root");
    let conn = rusqlite::Connection::open(root.join(super::store::DB_FILE)).expect("db");
    conn.execute_batch(super::store::SCHEMA_V1_FOR_TESTS).expect("v1");
    conn.execute_batch(alters).expect("alters");
    conn.execute_batch(
        "INSERT INTO compliance_runs (run_id, \"trigger\", triggered_by, scope, started_at, state, k2_version, server_id) \
         VALUES ('cr_kept', 'startup', 'daemon', 'all', 1, 'ok', 't', 's')",
    )
    .expect("row");
    conn.execute_batch(&format!("PRAGMA user_version = {version}")).expect("version");
    drop(conn);
    (dir, root)
}

/// Turning compliance on opens a fresh store twice at once (the route and
/// the scheduler's first run). Every round ends at the latest version, with
/// no error and no repair: the ladder runs once, under one lock. Both go
/// through Store::open itself, on a folder that doesn't exist yet.
#[test]
fn two_first_opens_at_once_upgrade_the_file_once() {
    const ROUNDS: usize = 200;
    let dir = TempDir::new("compliance-race");
    for round in 0..ROUNDS {
        let root = dir.0.join(format!("r{round}")).join("compliance");
        let db = root.join(super::store::DB_FILE);
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let workers: Vec<_> = (0..2)
            .map(|_| {
                let root = root.clone();
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || -> Result<u32, String> {
                    barrier.wait();
                    // Debug: the stage and SQLite's extended code.
                    drop(Store::open(&root).map_err(|e| format!("{e:?}"))?);
                    Ok(super::store::REPAIRS.with(|c| c.get()))
                })
            })
            .collect();
        for w in workers {
            let repairs = w.join().expect("worker thread").unwrap_or_else(|e| panic!("round {round}: open failed: {e}"));
            assert_eq!(repairs, 0, "round {round}: an open had to repair a version the other open set back");
        }
        assert_eq!(user_version(&db), super::store::SCHEMA_VERSION, "round {round}");
        drop(Store::open(&root).unwrap_or_else(|e| panic!("round {round}: reopen: {e}")));
    }
}

/// A file an earlier 0.46.20 build left stuck (both v2 columns, version 1)
/// opens: the version is set to 2 and the data is untouched.
#[test]
fn a_stuck_v2_file_at_version_1_is_repaired() {
    let (_dir, root) = fixture_store(
        "compliance-stuck",
        "ALTER TABLE compliance_runs ADD COLUMN store_seen INTEGER; \
         ALTER TABLE compliance_runs ADD COLUMN claim_seen INTEGER",
        1,
    );
    let conn = rusqlite::Connection::open(root.join(super::store::DB_FILE)).expect("db");
    assert_eq!(conn.execute("UPDATE compliance_runs SET store_seen = 1", []).expect("mark seen"), 1);
    drop(conn);
    let store = Store::open(&root).expect("a stuck file opens");
    let runs = store.runs(10).expect("runs");
    assert_eq!(runs.iter().map(|r| r.run_id.as_str()).collect::<Vec<_>>(), ["cr_kept"], "the run is kept");
    drop(store);
    let db = root.join(super::store::DB_FILE);
    assert_eq!(user_version(&db), super::store::SCHEMA_VERSION);
    assert_eq!(super::store::runs_saw_login_store(&root), Some(super::store::RunsSaw::Seen), "store_seen kept");
    drop(Store::open(&root).expect("it opens again"));
}

/// Only one of the v2 columns at version 1 isn't the known stuck state: it
/// is refused with a clear error, and the file is left as it was.
#[test]
fn a_partial_v2_file_is_refused() {
    let (_dir, root) =
        fixture_store("compliance-partial", "ALTER TABLE compliance_runs ADD COLUMN store_seen INTEGER", 1);
    let err = match Store::open(&root) {
        Err(e) => e,
        Ok(_) => panic!("a file with one of the two v2 columns opened"),
    };
    assert!(matches!(err, super::StoreError::SchemaMismatch(_)), "{err:?}");
    let text = err.to_string();
    assert!(text.contains("store_seen INTEGER") && text.contains("version 1"), "{text}");
    let db = root.join(super::store::DB_FILE);
    assert_eq!(user_version(&db), 1, "the version is untouched");
    let conn = rusqlite::Connection::open(&db).expect("db");
    assert!(conn.prepare("SELECT claim_seen FROM compliance_runs").is_err(), "nothing was added");
}
