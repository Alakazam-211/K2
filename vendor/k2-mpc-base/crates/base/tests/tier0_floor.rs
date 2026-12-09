//! What a tier-0 verb asks of its context beyond the version it reads (`docs/SESSIONS.md`,
//! "Verbs on a blob doc" and "The mint floor"): the doc's **mint floor**
//! (`BlobVerbCtx::mint_floor`, the most of every floor the pack reported for a version of the
//! doc the kit indexed, kept in the store and never lowered) and whether the caller made a
//! node's last change (`BlobVerbCtx::last_changed_by_caller`, from the blame by node; an
//! unsettled row is never the caller's). The pack is the index test pack ([`index_pack`]) with
//! its floor on (the highest `@n:N` number in the file) and [`FLOOR_SET`]'s verbs, which log
//! what they asked ([`take_asked`]). Public API only.
//!
//! Each row names the plant (`MPC_T0V_MUTANT`, `k2_mpc_base::differential::Tier0VerbMutant`)
//! it catches; the plants part runs each one alone over this file. `floor_and_mine_cost` (ignored:
//! a measurement) prints what the two asks cost on a doc with many versions
//! (`FLOOR_COST_VERSIONS`, default 1,000; no bound on time), the `floor-mine` cell of
//! `tools/perf/measure.sh`.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

mod index_pack;
use index_pack::{set_hook, take_asked, Asked, IxPack, FLOOR_SET};

use k2_mpc_base::blob::{BlobConfig, BlobStore};
use k2_mpc_base::errors::Value;
use k2_mpc_base::index::{index_to_wire, IndexStatus};
use k2_mpc_base::session::{
    AuditEvent, BlobSession, Config, ConnId, Host, Participant, ParticipantKind, RevertWhat,
    Rights, SessionManager, Stay,
};
use k2_mpc_base::store::{DocKey, DocStore, VersionId};
use k2_mpc_base::tools::{ToolOptions, ToolOutput};

// ---------- the fixture ----------

struct TestHost {
    now: AtomicU64,
    rights: Mutex<HashMap<String, Rights>>,
}

impl Host for TestHost {
    fn rights(&self, who: &Participant, _key: &DocKey) -> Rights {
        self.rights
            .lock()
            .unwrap()
            .get(&who.pid)
            .copied()
            .unwrap_or(Rights::none())
    }
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn on_event(&self, _ev: &AuditEvent) {}
}

/// The store, the blob store and a manager over them, opened at `dir`.
type Stack = (Arc<DocStore>, Arc<BlobStore>, SessionManager);

struct Fx {
    dir: PathBuf,
    ws: PathBuf,
    host: Arc<TestHost>,
    stack: Option<Stack>,
}

impl Drop for Fx {
    fn drop(&mut self) {
        self.stack = None;
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn open_at(dir: &Path, host: &Arc<TestHost>) -> Stack {
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let h = host.clone();
    let blobs = Arc::new(
        BlobStore::open(
            store.clone(),
            dir.join("blobs"),
            BlobConfig::default(),
            Arc::new(move || h.now_ms()),
        )
        .unwrap(),
    );
    let mut c = Config::default();
    c.edit_rate_per_s = 1_000_000;
    c.edit_burst = 1_000_000;
    let mgr = SessionManager::new(store.clone(), host.clone(), c).with_blob_store(blobs.clone());
    (store, blobs, mgr)
}

fn fx(tag: &str) -> Fx {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2mb-t0f-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ws")).unwrap();
    let dir = fs::canonicalize(dir).unwrap();
    let ws = dir.join("ws");
    let host = Arc::new(TestHost {
        now: AtomicU64::new(1_000_000),
        rights: Mutex::new(HashMap::new()),
    });
    let stack = Some(open_at(&dir, &host));
    Fx {
        dir,
        ws,
        host,
        stack,
    }
}

fn key(p: &str) -> DocKey {
    DocKey {
        space: "ws".into(),
        path: p.into(),
    }
}

/// The index test pack with its floor and [`FLOOR_SET`]'s verbs, merging by line (its `part set`
/// merges by the pack, and a revert merges); `floor`: whether the pack reports a mint floor.
fn pack(floor: bool) -> IxPack {
    IxPack {
        verbs: FLOOR_SET,
        merge: true,
        line_merge: true,
        floor,
        ..IxPack::default()
    }
}

/// An `IDX` file of nodes `@n:1` to `@n:top`, each with `note` (its floor: `top`).
fn nodes(top: u64, note: &str) -> String {
    let mut s = String::from("IDX\n");
    for k in 1..=top {
        s.push_str(&format!("@n:{k}|line|L{k}|-|1|-|-|{note}\n"));
    }
    s
}

/// Index the current version.
fn index(s: &BlobSession) {
    if let Some(j) = s.index_job(None).unwrap() {
        j.run().unwrap();
    }
}

impl Fx {
    fn mgr(&self) -> &SessionManager {
        &self.stack.as_ref().unwrap().2
    }
    /// A doc with no file, indexed.
    fn open(&self, name: &str, bytes: &str, pack: IxPack) -> Arc<BlobSession> {
        let s = self
            .mgr()
            .open_blob(Arc::new(pack), &key(name), Some(&mut bytes.as_bytes()))
            .unwrap();
        index(&s);
        s
    }
    /// A doc of a file on disk, indexed.
    fn open_file(&self, name: &str, bytes: &str, pack: IxPack) -> Arc<BlobSession> {
        fs::write(self.ws.join(name), bytes).unwrap();
        let s = self
            .mgr()
            .open_blob_file(Arc::new(pack), &key(name), &self.ws.join(name), &self.ws)
            .unwrap();
        index(&s);
        s
    }
    fn join(&self, s: &BlobSession, pid: &str, kind: ParticipantKind) -> ConnId {
        self.host
            .rights
            .lock()
            .unwrap()
            .insert(pid.into(), Rights::full().with_owner(true));
        s.join(
            Participant::new(pid, pid, "#123456", kind, "cli"),
            Stay::Held,
        )
        .unwrap()
        .conn
    }
    /// Another program saves `name`; the host's watcher reports it. Not indexed.
    fn outside(&self, s: &BlobSession, name: &str, bytes: &str) {
        self.host.now.fetch_add(1_000, Ordering::SeqCst);
        fs::write(self.ws.join(name), bytes).unwrap();
        s.file_changed().unwrap();
    }
    /// The host restarts: every handle goes, and the store file and blob folder are opened
    /// again.
    fn restart(&mut self) {
        let (store, blobs, mgr) = self.stack.take().unwrap();
        mgr.release().unwrap();
        drop(mgr);
        drop(blobs);
        assert_eq!(Arc::strong_count(&store), 1, "nothing else holds the store");
        drop(store);
        self.stack = Some(open_at(&self.dir, &self.host));
    }
}

fn argv(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

/// A call with its result as data.
fn call(s: &BlobSession, c: ConnId, a: &[&str]) -> ToolOutput {
    s.run_tool(c, &argv(a), &ToolOptions::new().result_json(true))
        .expect("with the result asked for, every outcome is a result")
}

fn res(o: &ToolOutput) -> &Value {
    o.result().expect("a result")
}

/// A call that must land (exit 0).
fn ok(s: &BlobSession, c: ConnId, a: &[&str]) {
    let o = call(s, c, a);
    assert_eq!(o.exit, 0, "{a:?} lands: {}", res(&o).to_json());
}

fn head(s: &BlobSession) -> VersionId {
    s.status().unwrap().version
}

/// The bytes of version `v`.
fn at(s: &BlobSession, c: ConnId, v: VersionId) -> Vec<u8> {
    let mut b = Vec::new();
    s.read_version(c, v)
        .unwrap()
        .reader
        .read_to_end(&mut b)
        .unwrap();
    b
}

/// What `part floor` reads now.
fn floor(s: &BlobSession, c: ConnId) -> Option<u64> {
    take_asked();
    ok(s, c, &["part", "floor"]);
    match take_asked().as_slice() {
        [Asked::Floor { floor, .. }] => *floor,
        other => panic!("part floor asked {other:?}"),
    }
}

/// What `part mine KEY...` answers, per key.
fn mine(s: &BlobSession, c: ConnId, keys: &[&str]) -> Vec<Option<bool>> {
    take_asked();
    let mut a = vec!["part", "mine"];
    a.extend_from_slice(keys);
    ok(s, c, &a);
    take_asked()
        .into_iter()
        .map(|x| match x {
            Asked::Mine { mine, .. } => mine,
            other => panic!("part mine asked {other:?}"),
        })
        .collect()
}

// ---------- the mint floor ----------

/// floor_kept_over_a_lower_save (row 1): a verb's output whose floor is 10 is indexed at its
/// commit; another program's save then drops `@n:6` to `@n:10` (its own floor 5), indexed by a
/// sandboxed worker's job (the wire); a verb on that head still reads 10. Plant:
/// `floor-ignored`.
#[test]
fn floor_kept_over_a_lower_save() {
    let f = fx("lower");
    let s = f.open_file("f.idx", &nodes(9, "-"), pack(true));
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let at_import = floor(&s, bot);
    ok(&s, bot, &["part", "new", "line", "N10"]);
    let after_verb = floor(&s, bot);
    f.outside(&s, "f.idx", &nodes(5, "-"));
    // the save's index from a worker: the stream out, the result back over the wire
    let mut job = s
        .index_job(None)
        .unwrap()
        .expect("the save needs its index");
    let (mut input, limits) = job.open().unwrap();
    let wire = index_to_wire(&pack(true), &mut input, job.size(), &limits).unwrap();
    let st = job.commit_wire(input, &wire).unwrap();
    assert!(
        matches!(st, IndexStatus::Ready { nodes: 5, .. }),
        "control: the save is indexed, five nodes ({st:?})"
    );
    let after_save = floor(&s, bot);
    assert_eq!(
        (at_import, after_verb, after_save),
        (Some(9), Some(10), Some(10)),
        "row 1: the import's floor, the verb's output's, then a save whose own floor is 5 never \
         lowers it"
    );
}

/// floor_survives_a_reopen (row 2): the floor a verb's output raised is in the store: after
/// the host restarts (a new store handle, blob store and manager on the same folder), a verb
/// reads it back. Plant: `floor-not-persisted`.
#[test]
fn floor_survives_a_reopen() {
    let mut f = fx("reopen");
    let s = f.open("r.idx", &nodes(9, "-"), pack(true));
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    ok(&s, bot, &["part", "new", "line", "N10"]);
    let before = floor(&s, bot);
    drop(s);
    f.restart();
    let s = f
        .mgr()
        .open_blob(Arc::new(pack(true)), &key("r.idx"), None)
        .unwrap();
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let after = floor(&s, bot);
    assert_eq!(
        (before, after),
        (Some(10), Some(10)),
        "row 2: the floor the verb's output raised is read back after a restart"
    );
}

/// floor_never_lowered_by_history (row 3): a revert of the verb that added `@n:10` (a later change
/// to `@n:3` doesn't overlap it; the output is new bytes, indexed, own floor 9), a restore of the
/// import (bytes whose row exists) and a purge of the version that held `@n:10` (a store rewrite)
/// each leave the floor at 10. Plant: `floor-ignored`.
#[test]
fn floor_never_lowered_by_history() {
    let f = fx("history");
    let s = f.open("h.idx", &nodes(9, "-"), pack(true));
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    ok(&s, bot, &["part", "new", "line", "N10"]);
    let added = head(&s);
    ok(&s, bot, &["part", "set", "@n:3", "note", "x"]);
    let o = s
        .run_revert(
            bot,
            RevertWhat::Version(added),
            &[],
            &ToolOptions::new().result_json(true),
        )
        .unwrap();
    assert_eq!(
        o.exit,
        0,
        "control: the revert lands: {}",
        res(&o).to_json()
    );
    let bytes = at(&s, bot, head(&s));
    assert!(
        !String::from_utf8_lossy(&bytes).contains("@n:10|"),
        "control: the revert took @n:10 out"
    );
    index(&s);
    let after_revert = floor(&s, bot);
    s.restore(bot, 1).unwrap();
    index(&s);
    let after_restore = floor(&s, bot);
    s.purge(bot, Some(added)).unwrap();
    let after_purge = floor(&s, bot);
    assert_eq!(
        (after_revert, after_restore, after_purge),
        (Some(10), Some(10), Some(10)),
        "row 3: a revert, a restore and a purge never lower the floor"
    );
}

/// floor_none_without_one (row 4): a pack that reports no floor sees none, after an import, a
/// verb and an outside save; nothing else changes for it.
#[test]
fn floor_none_without_one() {
    let f = fx("none");
    let s = f.open_file("n.idx", &nodes(9, "-"), pack(false));
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let at_import = floor(&s, bot);
    ok(&s, bot, &["part", "new", "line", "N10"]);
    let after_verb = floor(&s, bot);
    f.outside(&s, "n.idx", &nodes(5, "-"));
    index(&s);
    let after_save = floor(&s, bot);
    assert_eq!(
        (at_import, after_verb, after_save),
        (None, None, None),
        "row 4: no floor from a pack that reports none"
    );
}

// ---------- last_changed_by_caller ----------

/// mine_settled_rows (row 5): a node the caller changed last is theirs; one another
/// participant changed, or one unchanged since the import (the walk reached the first
/// version: settled), is not; the other participant's node is theirs.
#[test]
fn mine_settled_rows() {
    let f = fx("settled");
    let s = f.open("m.idx", &nodes(3, "-"), pack(true));
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let eve = f.join(&s, "eve", ParticipantKind::Agent);
    ok(&s, bot, &["part", "set", "@n:2", "note", "a"]);
    ok(&s, eve, &["part", "set", "@n:3", "note", "b"]);
    let blame = s.index_blame(bot, None).unwrap();
    assert!(
        blame.rows.iter().all(|r| r.settled),
        "control: every row of the blame is settled"
    );
    let by_bot = mine(&s, bot, &["@n:2", "@n:3", "@n:1", "@n:99"]);
    let by_eve = mine(&s, eve, &["@n:3", "@n:2"]);
    assert_eq!(
        (by_bot, by_eve),
        (
            vec![Some(true), Some(false), Some(false), None],
            vec![Some(true), Some(false)]
        ),
        "row 5: settled rows: the caller's own true, another's false, no node none"
    );
}

/// mine_unsettled_is_never_yours (row 6): the version before head has no index (a person's
/// whole-file write, never indexed), so the walk stops there and every row is unsettled; the
/// caller wrote head itself, yet a node head didn't change is not counted theirs. Plant:
/// `mine-counts-unsettled`.
#[test]
fn mine_unsettled_is_never_yours() {
    let f = fx("unsettled");
    let s = f.open("u.idx", &nodes(3, "-"), pack(true));
    let ann = f.join(&s, "ann", ParticipantKind::Person);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let one = nodes(3, "-").replace("@n:3|line|L3|-|1|-|-|-", "@n:3|line|L3|-|1|-|-|ann");
    s.write_bytes(ann, one.as_bytes(), head(&s)).unwrap();
    let gap = head(&s);
    let two = one.replace("@n:1|line|L1|-|1|-|-|-", "@n:1|line|L1|-|1|-|-|bot");
    s.write_bytes(bot, two.as_bytes(), head(&s)).unwrap();
    index(&s);
    assert!(
        matches!(
            s.index_status(Some(gap)).unwrap(),
            IndexStatus::Pending { .. }
        ),
        "control: the version before head has no index"
    );
    let blame = s.index_blame(bot, None).unwrap();
    assert_eq!(
        (blame.stopped_at, blame.rows.iter().any(|r| r.settled)),
        (Some(gap), false),
        "control: the blame stops at that version, every row unsettled"
    );
    let got = mine(&s, bot, &["@n:2"]);
    assert_eq!(
        got,
        vec![Some(false)],
        "row 6: an unsettled row is never the caller's"
    );
}

/// mine_asked_again_on_a_moved_head (row 7): another participant changes the node while the
/// caller's verb plans; the plan on the moved head asks again and gets the new head's answer,
/// and the change lands once.
#[test]
fn mine_asked_again_on_a_moved_head() {
    let f = fx("moved");
    let s = f.open("v.idx", &nodes(3, "-"), pack(true));
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let eve = f.join(&s, "eve", ParticipantKind::Person);
    ok(&s, bot, &["part", "set", "@n:2", "note", "a"]);
    let fired = Arc::new(AtomicU64::new(0));
    let (s2, n) = (s.clone(), fired.clone());
    set_hook(Some(Box::new(move || {
        if n.fetch_add(1, Ordering::SeqCst) > 0 {
            return;
        }
        let v = s2.status().unwrap().version;
        let now = at(&s2, eve, v);
        let text = String::from_utf8(now).unwrap();
        let text = text.replace("|L2|-|1|-|-|a", "|L2|-|1|-|-|e");
        s2.write_bytes(eve, text.as_bytes(), v).unwrap();
        index(&s2);
    })));
    take_asked();
    let o = call(&s, bot, &["part", "mark", "@n:2", "x"]);
    set_hook(None);
    let asked: Vec<Option<bool>> = take_asked()
        .into_iter()
        .map(|x| match x {
            Asked::Mine { mine, .. } => mine,
            other => panic!("part mark asked {other:?}"),
        })
        .collect();
    assert_eq!(o.exit, 0, "control: the mark lands: {}", res(&o).to_json());
    assert_eq!(
        asked,
        vec![Some(true), Some(false)],
        "row 7: the first plan's answer, then the moved head's"
    );
}

// ---------- the cost ----------

/// floor_and_mine_cost: the two asks timed on one doc of `FLOOR_COST_VERSIONS` versions
/// (default 1,000; 60 nodes, each version an agent's verb on one node): `mint_floor` (its
/// first ask in a run reads the store; later asks in the run are free), and
/// `last_changed_by_caller` for a node the caller changed at head (the walk takes one version
/// back), for one unchanged for longer than the walk's bound (it walks to the bound and
/// stops), and for 20 nodes in one run (each older index read once for all of them). Prints
/// one `RESULT floor_and_mine_cost` line; no bound on time.
#[test]
#[ignore = "a measurement: run by tools/perf/measure.sh (release, on a node)"]
fn floor_and_mine_cost() {
    let versions: u64 = std::env::var("FLOOR_COST_VERSIONS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1_000);
    let f = fx("cost");
    let s = f.open("c.idx", &nodes(60, "-"), pack(true));
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    // nodes 2 to 60 take turns; @n:1 is never changed after the import
    let mut k = 0u64;
    while head(&s) < versions {
        let node = format!("@n:{}", 2 + k % 59);
        let note = format!("v{k}");
        ok(&s, bot, &["part", "set", &node, "note", &note]);
        k += 1;
    }
    let last = format!("@n:{}", 2 + (k - 1) % 59);
    let stats = |mut v: Vec<u64>| {
        v.sort_unstable();
        let mean = v.iter().sum::<u64>() / v.len().max(1) as u64;
        (v[v.len() / 2], mean, v[v.len() - 1])
    };
    // mint_floor: the first ask of each run
    let mut first = Vec::new();
    for _ in 0..200 {
        take_asked();
        ok(&s, bot, &["part", "floor"]);
        for a in take_asked() {
            if let Asked::Floor { floor, ns } = a {
                assert_eq!(floor, Some(60), "the floor is the top node's number");
                first.push(ns);
            }
        }
    }
    // last_changed_by_caller: near (head changed it), far (past the bound), 20 at once
    let time_mine = |keys: &[&str], want: Option<bool>| -> Vec<u64> {
        take_asked();
        let mut a = vec!["part", "mine"];
        a.extend_from_slice(keys);
        ok(&s, bot, &a);
        take_asked()
            .into_iter()
            .map(|x| match x {
                Asked::Mine { mine, ns, .. } => {
                    if want.is_some() {
                        assert_eq!(mine, want, "{keys:?}");
                    }
                    ns
                }
                other => panic!("{other:?}"),
            })
            .collect()
    };
    let near: Vec<u64> = (0..20)
        .flat_map(|_| time_mine(&[&last], Some(true)))
        .collect();
    let far: Vec<u64> = (0..5)
        .flat_map(|_| time_mine(&["@n:1"], Some(false)))
        .collect();
    let twenty_keys: Vec<String> = (2..22).map(|n| format!("@n:{n}")).collect();
    let twenty: Vec<&str> = twenty_keys.iter().map(String::as_str).collect();
    let mut runs = Vec::new();
    for _ in 0..5 {
        let ns = time_mine(&twenty, None);
        runs.push(ns.iter().sum::<u64>());
    }
    let (fp50, fmean, fmax) = stats(first);
    let (np50, _, nmax) = stats(near);
    let (rp50, _, rmax) = stats(far);
    let (tp50, _, tmax) = stats(runs);
    println!(
        "RESULT floor_and_mine_cost versions={} nodes=60 mint_floor_first_ask_ns p50={fp50} \
         mean={fmean} max={fmax} mine_near_ns p50={np50} max={nmax} mine_past_bound_ns \
         p50={rp50} max={rmax} mine_20_keys_ns p50={tp50} max={tmax} per_key_p50={}",
        head(&s),
        tp50 / 20
    );
}
