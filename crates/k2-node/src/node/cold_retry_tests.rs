//! The cold retry after a `disk_budget` stop (0.47.5), node side: a job
//! stopped because its warm slot passed the node's whole disk budget, on
//! a slot that started big (left by earlier jobs) while its own growth
//! stayed under the budget, ends `failed / disk_budget` as before, plus
//! `Outputs.disk_budget_inherited` and a line saying K2 retries it once
//! on a clean slot. Only for a protocol-12 server; never for a job that
//! grew the slot past the budget itself, nor one that ran `--cold-slot`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use k2_brand::product_name;
use k2_node_proto::frames::{JobState, Src};

use super::disk::{cold_retry_due, inherited_detail, inherited_slot, BudgetStop, DISK_BUDGET};
use super::*;
use crate::paths::Layout;

const GIB: u64 = 1 << 30;
const MIB: u64 = 1 << 20;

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
    let n = Node::open(o).await.unwrap();
    // Tests write MiB, not GiB: an 8 MiB budget (the warm cap is 4 MiB).
    n.local.lock().unwrap().policy.disk_budget_bytes = 8 << 20;
    (n, layout)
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

async fn wait_until(what: &str, f: impl Fn() -> bool) {
    let t0 = std::time::Instant::now();
    while !f() {
        assert!(t0.elapsed() < Duration::from_secs(20), "{what}: timed out");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn log_has(layout: &Layout, id: &str, said: &str) -> bool {
    let log = std::fs::read(layout.job_dir(id, 1).join("log")).unwrap_or_default();
    log.windows(said.len()).any(|w| w == said.as_bytes())
}

fn inherited(r: &crate::ledger::Row) -> bool {
    r.outputs.as_ref().is_some_and(|o| o.disk_budget_inherited)
}

const RETRY_WORDS: &str = concat!(product_name!(), " retries it once on a clean slot (--cold-slot)");

/// The rule on its own: the slot started with bytes in it, and the job's
/// own growth (stop size less start size) stayed under the budget.
#[test]
fn a_stop_is_inherited_only_when_the_slot_started_big_and_the_job_grew_it_less_than_the_budget() {
    let b = 100 * GIB;
    assert!(inherited_slot(60 * GIB, 101 * GIB, b), "grew it by 41 GiB: a cold build fits");
    assert!(!inherited_slot(0, 101 * GIB, b), "started empty: its own growth");
    assert!(!inherited_slot(GIB, 101 * GIB, b), "grew it by 100 GiB, not under the budget");
    assert!(!inherited_slot(2 * GIB, 150 * GIB, b), "grew it by 148 GiB");
    assert!(!inherited_slot(60 * GIB, 90 * GIB, b), "never past the budget: no stop");
    let stop = |start: u64| BudgetStop { detail: "d".into(), start_bytes: start, bytes: 101 * GIB, budget: b };
    assert!(stop(60 * GIB).inherited());
    // The end says so only to a protocol-12 server, and never for a job
    // that already ran on a clean slot (one retry, never a loop).
    let p12 = k2_node_proto::coldslot::PROTOCOL_COLD_SLOT;
    assert!(cold_retry_due(&stop(60 * GIB), false, p12));
    assert!(!cold_retry_due(&stop(60 * GIB), true, p12), "a --cold-slot job is never retried for it");
    assert!(!cold_retry_due(&stop(60 * GIB), false, p12 - 1), "an older server gets the plain end");
    assert!(!cold_retry_due(&stop(0), false, p12));
    assert_eq!(
        inherited_detail(60 * GIB, 101 * GIB, b),
        format!("The slot started at 60 GiB (left by earlier jobs) and this job grew it by 41 GiB, under the budget of 100 GiB: {RETRY_WORDS}")
    );
}

/// End to end on a real warm slot: (a) inherited, to a protocol-12
/// server: the flag and the words; (b) the job's own growth past the
/// budget: plain; (c) a `--cold-slot` job: plain; (d) inherited, to an
/// older server: plain, no words about a retry. Every stop stays at the
/// budget, `failed / disk_budget`.
#[tokio::test]
async fn an_inherited_disk_budget_stop_says_so_only_when_k2_will_retry_it_cold() {
    let (n, layout) = node("cold-retry").await;
    let (repo, _first, second) = crate::sync::tests::repo_with_commits("cold-retry-repo");
    let run = |id: &str, key: &str, cold_slot: bool, script: &str| {
        let mut a = crate::ledger::tests::assign(id, 1);
        a.plan.src = Some(Src { project_key: key.into(), remote_url: Some(repo.display().to_string()), commit: second.clone(), dirty: None, slots: 1, cold_slot });
        a.plan.argv = vec!["/bin/sh".into(), "-c".into(), script.into()];
        a.fence.plan_digest = a.plan.digest().unwrap();
        assert_eq!(n.on_assign(&n.owner(), a), Some((id.to_string(), 1)));
    };
    let write = |mib: u64, name: &str| format!("head -c {} /dev/zero > \"$CARGO_TARGET_DIR/{name}\"", mib * MIB);
    // A job leaves `mib` in key's warm slot; then `id` writes `grow` more
    // and waits; the busy-slot pass stops it at the budget.
    let stopped = |id: &'static str, key: &'static str, start: u64, grow: u64, cold_slot: bool| {
        let (n, layout, run) = (n.clone(), layout.clone(), &run);
        async move {
            let warm = format!("{id}-warm");
            if start > 0 {
                run(&warm, key, false, &write(start, "old"));
                let r = ended(&n, &warm).await;
                assert_eq!(r.state, JobState::Done, "{:?}", r.exit);
            }
            let blob = layout.project_cache(&super::warm::folder_key(&"c".repeat(64), "w", key)).join("target-1/blob");
            run(id, key, cold_slot, &format!("{} && sleep 30", write(grow, "blob")));
            wait_until("the blob is written", || std::fs::metadata(&blob).is_ok_and(|m| m.len() == grow * MIB)).await;
            assert_eq!(n.busy_slot_pass().await, vec![(0u8, id.to_string())], "{id}: stopped at the budget");
            let r = ended(&n, id).await;
            assert_eq!((r.state, r.reason.as_deref()), (JobState::Failed, Some(DISK_BUDGET)), "{id}: {:?}", r.detail);
            assert!(r.detail.as_deref().is_some_and(|d| d.contains("more than the node's whole disk budget of")), "{id}: {:?}", r.detail);
            r
        }
    };
    n.owner().protocol.store(k2_node_proto::coldslot::PROTOCOL_COLD_SLOT, Ordering::SeqCst);
    // (a) 3 MiB left by an earlier job, this one adds 6: 9 > 8, grew 6 < 8.
    let r = stopped("inh", "pk1", 3, 6, false).await;
    assert!(inherited(&r), "{:?}", r.outputs);
    assert!(r.detail.as_deref().is_some_and(|d| d.contains("The slot started at ") && d.ends_with(RETRY_WORDS)), "{:?}", r.detail);
    assert!(log_has(&layout, "inh", RETRY_WORDS), "the job's log says it too");
    // (b) 1 MiB left, this one adds 9: grew 9, not under the budget.
    let r = stopped("own", "pk2", 1, 9, false).await;
    assert!(!inherited(&r), "{:?}", r.outputs);
    assert!(!r.detail.as_deref().unwrap_or_default().contains("retries"), "{:?}", r.detail);
    // (c) --cold-slot: the 3 MiB is cleaned first, so it started empty.
    let r = stopped("cold", "pk3", 3, 9, true).await;
    assert_eq!(r.src.as_ref().and_then(|s| s.warmth.as_deref()), Some("cold"));
    assert!(!inherited(&r), "{:?}", r.outputs);
    assert!(!log_has(&layout, "cold", RETRY_WORDS));
    // (d) As (a), but the server is older than protocol 12.
    n.owner().protocol.store(k2_node_proto::coldslot::PROTOCOL_COLD_SLOT - 1, Ordering::SeqCst);
    let r = stopped("old", "pk4", 3, 6, false).await;
    assert!(!inherited(&r), "an older server never sees the field: {:?}", r.outputs);
    assert!(!r.detail.as_deref().unwrap_or_default().contains("retries"), "{:?}", r.detail);
    assert!(!log_has(&layout, "old", RETRY_WORDS));
    n.stop_all(JobState::Cancelled, "test_over");
}
