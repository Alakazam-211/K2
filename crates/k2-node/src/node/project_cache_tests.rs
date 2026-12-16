//! Project caches (`cache/<key>/{sccache, cargo-home, bun-cache}`) are
//! evicted like warm slots when idle (0.47.6, module `project_cache`):
//! by the share pass, the disk guard and `gc`; never a busy project's,
//! never another server's.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use k2_node_proto::share::Slot;
use tokio::sync::watch;

use super::project_cache::{busy_of, is_busy, scan, IdleProject, USED_STAMP};
use super::{Node, RunningJob, Tenant};
use crate::paths::Layout;
use crate::wall::Wall;

const GIB: u64 = 1 << 30;
const MIB: usize = 1 << 20;

async fn node(tag: &str, policy: &str, free: Arc<AtomicU64>) -> (Arc<Node>, Layout) {
    let d = crate::util::temp_dir(tag);
    let layout = Layout::new(d.join("home"), d.join("cfg"));
    layout.ensure().unwrap();
    std::fs::create_dir_all(&layout.config).unwrap();
    std::fs::write(layout.policy(), format!("availability = \"always\"\nforeign_locks = []\nwrite_smoke_lock = \"\"\nmax_parallel = 4\n{policy}")).unwrap();
    crate::identity::write_pin(&layout.pin(), &crate::identity::Pin::for_test("n")).unwrap();
    let mut o = super::NodeOptions::new(layout.clone());
    o.dev = true;
    o.health = false;
    o.keep_awake = false;
    o.use_cgroups = false;
    o.cancel_grace = Duration::from_millis(200);
    o.wall = Some(Wall::None { why: "t".into() });
    o.disk_poll = Duration::from_millis(50);
    o.disk_free = Some(Arc::new(move || free.load(Ordering::SeqCst)));
    o.facts = Some(crate::config::MachineFacts { cores: 8, mem_bytes: 32 << 30, disk_total_bytes: 1 << 40, has_battery: false, is_macos: cfg!(target_os = "macos") });
    (Node::open(o).await.unwrap(), layout)
}

/// Servers in slots 1 and 2, each with a 1 GB disk share.
async fn tenants(n: &Arc<Node>, layout: &Layout) -> Vec<Arc<Tenant>> {
    use k2_node_proto::share::{Network, ServersFile, ShareLimits, Trust};
    let mut f = ServersFile::new(&"a".repeat(64), "o", ShareLimits::owner(2, 8, 16, 100, Network::On), 8, 1, "local:t");
    for slot in [1u8, 2] {
        let mut e = f.servers[0].clone();
        e.slot = slot;
        e.label = format!("s{slot}");
        e.fp_prefix = format!("{:016x}", slot);
        e.trust = Trust::Team;
        e.set_limits(&ShareLimits::new_server(Trust::Team, false));
        e.disk_gb = 1;
        f.servers.push(e);
    }
    std::fs::write(layout.config.join(k2_node_proto::share::SERVERS_FILE), toml::to_string(&f).unwrap()).unwrap();
    let mut tens = Vec::new();
    for slot in [1u8, 2] {
        layout.tenant(slot).ensure_state().unwrap();
        crate::identity::write_pin(&layout.tenant(slot).pin(), &crate::identity::Pin::for_test("n")).unwrap();
        tens.push(n.add_tenant(slot).await.unwrap());
    }
    tens
}

fn put(p: &Path, bytes: usize) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, vec![1u8; bytes]).unwrap();
}

/// A project folder holding bun and sccache caches (`bun` + `sc` MiB),
/// last used at `used_at`.
fn project(dir: &Path, bun: usize, sc: usize, used_at: i64) {
    put(&dir.join("bun-cache/pkg/x"), bun * MIB);
    put(&dir.join("sccache/a/y"), sc * MIB);
    std::fs::create_dir_all(dir.join("cargo-home")).unwrap();
    std::fs::write(dir.join(USED_STAMP), b"").unwrap();
    let t = std::time::UNIX_EPOCH + Duration::from_secs(used_at as u64);
    std::fs::File::options().write(true).open(dir.join(USED_STAMP)).unwrap().set_modified(t).unwrap();
}

fn gone(dir: &Path) -> bool {
    ["bun-cache", "sccache", "cargo-home"].iter().all(|c| !dir.join(c).exists())
}

#[test]
fn busy_is_a_slots_running_projects_or_all_of_its_own_when_a_row_is_unknown() {
    let b = busy_of(&[(1, Some(Some("ka".into()))), (1, Some(None)), (2, None), (2, Some(Some("kb".into())))]);
    assert!(is_busy(&b, 1, "ka"));
    assert!(!is_busy(&b, 1, "kb"), "another project of slot 1 is idle");
    assert!(is_busy(&b, 2, "anything"), "slot 2 has a job whose row couldn't be read: all of its own");
    assert!(!is_busy(&b, 3, "ka"), "a slot with nothing running");
    assert!(!is_busy(&b, 0, "ka"), "never another slot's");
}

#[test]
fn only_project_folders_with_caches_are_found() {
    let c = crate::util::temp_dir("pc-scan");
    std::fs::create_dir_all(c.join("aaaa/bun-cache")).unwrap();
    std::fs::create_dir_all(c.join("bbbb/target-1")).unwrap();
    std::fs::create_dir_all(c.join(crate::paths::JOB_CACHES_DIR).join("ws/sccache")).unwrap();
    std::fs::create_dir_all(c.join(".evicted-x/sccache")).unwrap();
    std::fs::create_dir_all(c.join("dddd")).unwrap();
    std::os::unix::fs::symlink(c.join("aaaa/bun-cache"), c.join("dddd/sccache")).unwrap();
    std::os::unix::fs::symlink(c.join("aaaa"), c.join("eeee")).unwrap();
    let found: Vec<String> = scan(&c).into_iter().map(|(k, _)| k).collect();
    assert_eq!(found, vec!["aaaa".to_string()], "warm slots alone, job caches, leftovers and links aren't project caches");
}

/// A server over its disk share loses its coldest idle project's build
/// caches (they count against the share): never a project a running job
/// builds or one whose warm slot a job holds, never another server's.
#[tokio::test]
async fn a_server_over_its_share_loses_an_idle_projects_caches_never_a_busy_ones() {
    let free = Arc::new(AtomicU64::new(500 * GIB));
    let (n, layout) = node("pc-share", "disk_floor_gb = 0\n", free).await;
    let tens = tenants(&n, &layout).await;
    let t1 = &tens[0];
    let (ka, kb, kc) = ("a".repeat(32), t1.folder_key("ws-b", "pkb"), "c".repeat(32));
    for slot in [1u8, 2] {
        let c = layout.tenant(slot).cache();
        project(&c.join(&ka), 2, 1, 100); // coldest, idle
        project(&c.join(&kb), 2, 1, 50); // colder still, but a running job builds it
        project(&c.join(&kc), 2, 1, 10); // coldest of all, its warm slot is held
    }
    // The running job's row names workspace `ws-b`, project `pkb`.
    running(&n, t1, "jb", "ws-b", "pkb");
    n.slots.lock().unwrap().mark_busy(&kc, 1);
    // Share 8 MiB ("1 GB" = 8 MiB): ~9 MiB held; one project's 3 MiB fits it.
    let budget = |gb: u32| u64::from(gb) << 23;
    assert!(!n.tenant_share_pass(t1, budget).await, "back under its share");
    let c1 = layout.tenant(1).cache();
    assert!(gone(&c1.join(&ka)), "the idle project's caches went");
    assert!(c1.join(&kb).join("bun-cache/pkg/x").exists() && c1.join(&kb).join("sccache/a/y").exists(), "a project a running job builds is never touched");
    assert!(c1.join(&kc).join("bun-cache/pkg/x").exists(), "a project whose warm slot is held is never touched");
    let c2 = layout.tenant(2).cache();
    assert!([&ka, &kb, &kc].iter().all(|k| c2.join(k).join("bun-cache/pkg/x").exists()), "another server's caches are never touched");
    let ev = n.evicted_since(1, 0);
    assert_eq!((ev.warm, ev.caches, ev.project_caches), (0, 0, 1), "{ev:?}");
    assert_eq!(ev.line().unwrap(), "evicted 1 project build cache, 0.0 GiB, to fit this server's disk share on the node");
    // The job ends: its project is idle now (a smaller share takes it).
    n.jobs.lock().unwrap().remove(&(1, "jb".to_string()));
    let tight = |gb: u32| u64::from(gb) << 22;
    n.slots.lock().unwrap().release(&c1.join(&kc), &crate::slots::Lease { project_key: kc.clone(), slot: Some(1), dir: c1.join(&kc).join("target-1"), warmth: "warm" }, None);
    assert!(!n.tenant_share_pass(t1, tight).await, "under the 4 MiB share");
    assert!(gone(&c1.join(&kc)), "coldest first, now that its slot is free");
}

/// A running job of `t` that builds project `pk` of workspace `ws` (its
/// ledger row says so), as the jobs map holds it from its assign on.
fn running(n: &Arc<Node>, t: &Arc<Tenant>, id: &str, ws: &str, pk: &str) {
    let mut a = crate::ledger::tests::assign(id, 1);
    a.plan.workspace_id = ws.into();
    a.plan.src = Some(k2_node_proto::frames::Src { project_key: pk.into(), remote_url: None, commit: "c".repeat(40), dirty: None, slots: 1, cold_slot: false });
    t.ledger.lock().unwrap().insert(&a, &*n.opts.clock).unwrap();
    n.jobs.lock().unwrap().insert(
        (t.slot, a.fence.job_id.clone()),
        RunningJob {
            generation: a.fence.generation,
            cpu_millis: None,
            mem_bytes: None,
            exclusive: false,
            stop: watch::channel(None).0,
            seq: 0,
            gate: false,
            workspace: a.plan.workspace_id.clone(),
            secret: false,
            uid: Default::default(),
            port_block: None,
            adoptable: false,
            rust: Vec::new(),
            gpus: 0,
            ends_by: None,
        },
    );
}

/// Under the disk floor, after warm slots and job caches, the guard
/// evicts idle projects' build caches (any server's, the owner's too),
/// least recently used first; a busy project's stay.
#[tokio::test]
async fn under_the_floor_idle_projects_caches_go_and_busy_ones_stay() {
    let free = Arc::new(AtomicU64::new(500 * GIB));
    let (n, layout) = node("pc-floor", "disk_floor_gb = 50\n", free.clone()).await;
    let owner = n.owner();
    let c = layout.project_cache("x").parent().unwrap().to_path_buf();
    let (kd, ke) = ("d".repeat(32), owner.folder_key("ws-e", "pke"));
    project(&c.join(&kd), 1, 1, 100);
    project(&c.join(&ke), 1, 1, 10);
    running(&n, &owner, "je", "ws-e", "pke");
    // Above the floor: nothing goes.
    assert!(n.disk_guard_pass().await.is_empty());
    assert!(c.join(&kd).join("bun-cache/pkg/x").exists(), "over the floor, nothing is evicted");
    free.store(40 * GIB, Ordering::SeqCst);
    n.disk_guard_pass().await;
    assert!(gone(&c.join(&kd)), "the idle project's caches went");
    assert!(c.join(&ke).join("bun-cache/pkg/x").exists(), "the busy one's stay");
    n.jobs.lock().unwrap().remove(&(0 as Slot, "je".to_string()));
    let idle: Vec<IdleProject> = n.idle_project_caches(None, false);
    assert_eq!(idle.iter().map(|p| p.key.clone()).collect::<Vec<_>>(), vec![ke.clone()], "idle once its job is gone (the evicted one has no caches left)");
}

/// A job takes its project's caches under the eviction lock: from then
/// until its end (`finish_job` gives them back) no eviction touches them,
/// even before anything else marks the project busy (no row, no slot).
/// And an eviction in progress holds the lock to its last delete: a job
/// taking the caches meanwhile waits, then makes them again, whole.
#[tokio::test]
async fn caches_a_job_took_are_never_evicted_and_a_take_waits_for_an_eviction() {
    let free = Arc::new(AtomicU64::new(500 * GIB));
    let (n, layout) = node("pc-take", "disk_floor_gb = 0\n", free).await;
    let dir = layout.project_cache(&"f".repeat(32));
    project(&dir, 1, 1, 100);
    n.project_cache_take(0, "jt", 1, &dir);
    let p = IdleProject { slot: 0, dir: dir.clone(), key: "f".repeat(32), bytes: 0, used_at: 100 };
    assert!(!n.evict_project_cache(&p), "a taken project's caches stay");
    assert!(dir.join("bun-cache/pkg/x").exists() && dir.join("sccache/a/y").exists());
    assert!(n.idle_project_caches(None, false).is_empty(), "and aren't offered as idle");
    n.project_cache_give_back(0, "jt", 1);
    assert!(n.evict_project_cache(&p), "given back: idle");
    assert!(gone(&dir));
    // An eviction holding the lock: a take waits for it, then finds the
    // folders made again, empty and whole.
    project(&dir, 1, 1, 100);
    let held = n.project_cache_users.lock().unwrap();
    let (n2, d2) = (n.clone(), dir.clone());
    let taker = std::thread::spawn(move || {
        n2.project_cache_take(0, "jw", 1, &d2);
        ["bun-cache", "sccache", "cargo-home"].iter().all(|c| d2.join(c).is_dir())
    });
    std::thread::sleep(Duration::from_millis(200));
    assert!(!taker.is_finished(), "the take waits for the eviction's lock");
    for c in ["bun-cache", "sccache", "cargo-home"] {
        std::fs::remove_dir_all(dir.join(c)).unwrap();
    }
    drop(held);
    assert!(taker.join().unwrap(), "made again after the eviction, whole");
}
