//! `--cold-slot` end to end (protocol 12, `Src.cold_slot`): the node
//! cleans the warm slot a job leases before the job starts
//! ([`super::Node::clean_leased_slot`]), says so in the job's log, and the
//! slot is warm again for the next job.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use k2_node_proto::frames::{JobState, Src};

use super::*;
use crate::paths::Layout;

const GIB: u64 = 1 << 30;
const MIB: usize = 1 << 20;

async fn node(tag: &str) -> (Arc<Node>, Layout) {
    let d = crate::util::temp_dir(tag);
    let layout = Layout::new(d.join("home"), d.join("cfg"));
    layout.ensure().unwrap();
    std::fs::create_dir_all(&layout.config).unwrap();
    std::fs::write(layout.policy(), "availability = \"always\"\nforeign_locks = []\nwrite_smoke_lock = \"\"\nmax_parallel = 4\ndisk_floor_gb = 0\n").unwrap();
    crate::identity::write_pin(&layout.pin(), &crate::identity::Pin::for_test("n")).unwrap();
    let mut o = super::NodeOptions::new(layout.clone());
    o.dev = true;
    o.health = false;
    o.keep_awake = false;
    o.use_cgroups = false;
    o.cancel_grace = Duration::from_millis(200);
    o.wall = Some(Wall::None { why: "t".into() });
    let free = Arc::new(AtomicU64::new(500 * GIB));
    o.disk_free = Some(Arc::new(move || free.load(Ordering::SeqCst)));
    o.facts = Some(crate::config::MachineFacts { cores: 8, mem_bytes: 32 << 30, disk_total_bytes: 1 << 40, has_battery: false, is_macos: cfg!(target_os = "macos") });
    (Node::open(o).await.unwrap(), layout)
}

async fn ended(n: &Arc<Node>, id: &str) -> crate::ledger::Row {
    let t0 = std::time::Instant::now();
    loop {
        let r = n.owner().ledger.lock().unwrap().get(id, 1).unwrap().unwrap();
        if r.state.is_terminal() && !n.running_ids().contains(&id.to_string()) {
            return r;
        }
        assert!(t0.elapsed() < Duration::from_secs(30), "{id} never ended: {:?}", r.state);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn log_has(layout: &Layout, id: &str, said: &str) -> bool {
    let log = std::fs::read(layout.job_dir(id, 1).join("log")).unwrap_or_default();
    log.windows(said.len()).any(|w| w == said.as_bytes())
}

fn no_evicted_left(pc: &Path) -> bool {
    std::fs::read_dir(pc).map(|rd| rd.flatten().all(|e| !e.file_name().to_string_lossy().starts_with(".evicted-"))).unwrap_or(true)
}

/// A cold-slot job finds its leased warm slot empty, its log says what was
/// cleaned and its receipt says `cold`; the slot is warm again after it.
/// A cold-slot job whose slot has nothing in it yet gets "a clean target".
/// The bite: drop the clean in `run.rs` and the cold job finds `old`.
#[tokio::test]
async fn a_cold_slot_job_cleans_its_warm_slot_first_and_says_so() {
    let (n, layout) = node("cold-slot").await;
    let (repo, _first, second) = crate::sync::tests::repo_with_commits("cold-slot-repo");
    let run = |id: &str, key: &str, cold_slot: bool, script: &str| {
        let mut a = crate::ledger::tests::assign(id, 1);
        a.plan.src = Some(Src { project_key: key.into(), remote_url: Some(repo.display().to_string()), commit: second.clone(), dirty: None, slots: 1, cold_slot });
        a.plan.argv = vec!["/bin/sh".into(), "-c".into(), script.into()];
        a.fence.plan_digest = a.plan.digest().unwrap();
        assert_eq!(n.on_assign(&n.owner(), a), Some((id.to_string(), 1)));
    };
    let pc = layout.project_cache(&super::warm::folder_key(&"c".repeat(64), "w", "pk1"));
    let slot = pc.join("target-1");
    // A plain job leaves 2 MiB in the warm slot.
    run("warm", "pk1", false, "head -c 2097152 /dev/zero > \"$CARGO_TARGET_DIR/old\"");
    let r = ended(&n, "warm").await;
    assert_eq!(r.state, JobState::Done, "{:?}", r.exit);
    assert!(slot.join("old").exists(), "the slot is warm");
    // The cold-slot job: an empty target, the line, a cold receipt.
    run("cold", "pk1", true, "test ! -e \"$CARGO_TARGET_DIR/old\" && echo built > \"$CARGO_TARGET_DIR/new\"");
    let r = ended(&n, "cold").await;
    assert_eq!(r.state, JobState::Done, "the job found its slot empty: {:?}", r.exit);
    assert_eq!(r.src.as_ref().and_then(|s| s.warmth.as_deref()), Some("cold"));
    assert_eq!(r.src.as_ref().and_then(|s| s.slot), Some(1), "it built in the warm slot itself");
    assert!(log_has(&layout, "cold", "warm slot 1 cleaned before this job (--cold-slot): "), "the job's log says what was cleaned");
    assert!(log_has(&layout, "cold", " \u{2192} 0, a cold build"));
    assert!(log_has(&layout, "cold", "target dir: slot 1 (cold)"));
    wait_until("the cleaned tree is deleted", || no_evicted_left(&pc)).await;
    // Warm again for later jobs: a plain job finds what the cold one built.
    run("next", "pk1", false, "test -e \"$CARGO_TARGET_DIR/new\" && test ! -e \"$CARGO_TARGET_DIR/old\"");
    let r = ended(&n, "next").await;
    assert_eq!(r.state, JobState::Done, "the slot kept the cold job's build: {:?}", r.exit);
    assert_eq!(r.src.as_ref().and_then(|s| s.warmth.as_deref()), Some("warm"));
    assert!(!log_has(&layout, "next", "--cold-slot"), "a plain job cleans nothing");
    // Nothing in the slot yet: a clean target as it is.
    run("fresh", "pk2", true, "test ! -e \"$CARGO_TARGET_DIR/old\"");
    let r = ended(&n, "fresh").await;
    assert_eq!(r.state, JobState::Done, "{:?}", r.exit);
    assert_eq!(r.src.as_ref().and_then(|s| s.warmth.as_deref()), Some("cold"));
    assert!(log_has(&layout, "fresh", "a clean target (--cold-slot)"));
    assert!(!log_has(&layout, "fresh", "cleaned before this job"));
}

/// The helper on its own: a leased slot with bytes in it goes (the job
/// gets an empty dir, its last sha forgotten, warmth `cold`); a
/// job-private lease is left as it is.
#[tokio::test]
async fn clean_leased_slot_empties_the_slot_and_leaves_a_private_lease() {
    let (n, layout) = node("cold-slot-helper").await;
    let owner = n.owner();
    let private = layout.job_dir("x", 1).join("target");
    let pc = layout.project_cache("pk1");
    let l = n.slots.lock().unwrap().lease(&pc, "pk1", 1, "c", private.clone());
    n.slots.lock().unwrap().release(&pc, &l, Some("c"));
    std::fs::create_dir_all(pc.join("target-1")).unwrap();
    std::fs::write(pc.join("target-1/old"), vec![1u8; 3 * MIB]).unwrap();
    let mut l = n.slots.lock().unwrap().lease(&pc, "pk1", 1, "c", private.clone());
    assert_eq!((l.slot, l.warmth), (Some(1), "warm"));
    let line = n.clean_leased_slot(&owner, &mut l, "j1").await;
    assert!(line.starts_with("warm slot 1 cleaned before this job (--cold-slot): ") && line.ends_with(" \u{2192} 0, a cold build"), "{line}");
    assert_eq!(l.warmth, "cold");
    assert!(!pc.join("target-1").exists(), "never handed to the job");
    assert!(!std::fs::read_to_string(pc.join("slots.json")).unwrap().contains("\"1\""), "its last sha is forgotten");
    wait_until("the cleaned tree is deleted", || no_evicted_left(&pc)).await;
    // All slots busy: the job-private target, nothing to clean.
    let mut p = n.slots.lock().unwrap().lease(&pc, "pk1", 1, "c", private.clone());
    assert_eq!((p.slot, p.dir.clone()), (None, private.clone()));
    assert_eq!(n.clean_leased_slot(&owner, &mut p, "j2").await, "a clean target (--cold-slot)");
    assert_eq!(p.warmth, "cold");
    n.slots.lock().unwrap().release(&pc, &l, None);
}

async fn wait_until(what: &str, f: impl Fn() -> bool) {
    let t0 = std::time::Instant::now();
    while !f() {
        assert!(t0.elapsed() < Duration::from_secs(20), "{what}: timed out");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
