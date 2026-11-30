//! Tests for whose warm folders are whose ([`super`]).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::paths::Layout;

const PK: &str = "0123456789abcdef";

fn fp(c: char) -> String {
    c.to_string().repeat(64)
}

async fn node(tag: &str) -> (Arc<Node>, Layout) {
    let d = crate::util::temp_dir(tag);
    let layout = Layout::new(d.join("home"), d.join("cfg"));
    layout.ensure().unwrap();
    std::fs::create_dir_all(&layout.config).unwrap();
    std::fs::write(layout.policy(), "availability = \"always\"\nforeign_locks = []\nwrite_smoke_lock = \"\"\nmax_parallel = 4\n").unwrap();
    crate::identity::write_pin(&layout.pin(), &crate::identity::Pin::for_test("n")).unwrap();
    let mut o = super::super::NodeOptions::new(layout.clone());
    o.dev = true;
    o.health = false;
    o.keep_awake = false;
    o.use_cgroups = false;
    o.cancel_grace = Duration::from_millis(200);
    o.wall = Some(Wall::None { why: "t".into() });
    o.facts = Some(crate::config::MachineFacts { cores: 8, mem_bytes: 32 << 30, disk_total_bytes: 1 << 40, has_battery: false, is_macos: cfg!(target_os = "macos") });
    (Node::open(o).await.unwrap(), layout)
}

/// Open tenant `slot` with a pin for the server `server_fp`.
async fn tenant(n: &Arc<Node>, layout: &Layout, slot: Slot, server_fp: &str) -> Arc<Tenant> {
    layout.tenant(slot).ensure_state().unwrap();
    let mut pin = crate::identity::Pin::for_test("n");
    pin.controller_fp = server_fp.to_string();
    crate::identity::write_pin(&layout.tenant(slot).pin(), &pin).unwrap();
    n.add_tenant(slot).await.unwrap()
}

fn put(p: &Path) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, b"x").unwrap();
}

/// Every entry under `root`'s top folders (the top folders themselves stay).
fn inside(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for top in std::fs::read_dir(root).map(|rd| rd.flatten().collect::<Vec<_>>()).unwrap_or_default() {
        match std::fs::read_dir(top.path()) {
            Ok(rd) => out.extend(rd.flatten().map(|e| format!("{}/{}", top.file_name().to_string_lossy(), e.file_name().to_string_lossy()))),
            Err(_) => out.push(top.file_name().to_string_lossy().into_owned()),
        }
    }
    out.sort();
    out
}

/// Two workspaces, and two servers, with the same project key never get
/// the same warm folder; the same three inputs always do. The bite:
/// leave the workspace or the server out of the hash and this goes red.
#[test]
fn the_same_project_key_gets_a_folder_per_server_and_workspace() {
    let a_w1 = folder_key(&fp('a'), "w1", PK);
    assert_eq!(a_w1, folder_key(&fp('a'), "w1", PK), "stable");
    assert!(is_folder_key(&a_w1) && !is_folder_key(PK), "32 hex, never a raw 16-hex key: {a_w1}");
    assert!(k2_node_proto::frames::valid_project_key(&a_w1), "a folder-safe name");
    assert_ne!(a_w1, folder_key(&fp('a'), "w2", PK), "another workspace of the same server");
    assert_ne!(a_w1, folder_key(&fp('b'), "w1", PK), "the same workspace id on another server");
    assert_ne!(a_w1, folder_key(&fp('a'), "w1", "fedcba9876543210"), "another project key");
    // No part can stand in for another (each is length-prefixed).
    assert_ne!(folder_key("ab", "c", PK), folder_key("a", "bc", PK));
}

/// The server part is the tenant's own pin (the server this node
/// authenticated for the session), never the plan: the same plan values
/// on two servers' slots land in two folders, and the owner's differs too.
#[tokio::test]
async fn the_server_part_comes_from_the_slots_pin() {
    let (n, layout) = node("warm-pin").await;
    let owner = n.owner();
    let t1 = tenant(&n, &layout, 1, &fp('a')).await;
    let t2 = tenant(&n, &layout, 2, &fp('b')).await;
    assert_eq!(t1.server_fp(), fp('a'));
    assert_eq!(t1.folder_key("w1", PK), folder_key(&fp('a'), "w1", PK));
    let keys = [owner.folder_key("w1", PK), t1.folder_key("w1", PK), t2.folder_key("w1", PK), t1.folder_key("w2", PK)];
    for (i, a) in keys.iter().enumerate() {
        for b in &keys[i + 1..] {
            assert_ne!(a, b, "{keys:?}");
        }
    }
}

/// A project key belongs to one workspace of each server: that server's
/// other workspace is refused. Another server with the same key (even one
/// whose plan copies the first server's key and workspace id) is never
/// refused: its folders are its own, so it can't keep the first out, nor
/// be kept out. A server that left the node gives its keys up.
#[test]
fn a_project_key_is_bound_to_one_workspace_per_server() {
    let d = crate::util::temp_dir("warm-bind");
    let live = [fp('a'), fp('b')];
    bind_project_key(&d, &live, &fp('a'), "w1", PK).expect("the first job binds it");
    bind_project_key(&d, &live, &fp('a'), "w1", PK).expect("the same owner again");
    let e = bind_project_key(&d, &live, &fp('a'), "w2", PK).expect_err("the same server's other workspace");
    assert!(e.contains("another workspace of this server") && e.contains("nothing ran"), "{e}");
    bind_project_key(&d, &live, &fp('b'), "w1", PK).expect("another server: its own folder, never refused");
    bind_project_key(&d, &live, &fp('b'), "w1", PK).expect("again");
    bind_project_key(&d, &live, &fp('b'), "w2", PK).expect_err("and b's own other workspace is refused in turn");
    bind_project_key(&d, &live, &fp('a'), "w1", PK).expect("b never took a's key from a");
    // Server a left the node (no pin here any more): its binding goes.
    bind_project_key(&d, &[fp('b')], &fp('b'), "w1", "fedcba9876543210").expect("a write");
    bind_project_key(&d, &[fp('a'), fp('b')], &fp('a'), "w2", PK).expect("a's old binding was dropped when it left");
    // A broken file refuses, never fails open.
    std::fs::write(d.join(BINDINGS_FILE), b"{not json").unwrap();
    bind_project_key(&d, &live, &fp('b'), "w1", PK).expect_err("unreadable bindings");
}

/// The node's own check on its slots: one server's other workspace is
/// refused, another server's job with the same key and workspace id is
/// not (and lands in another folder).
#[tokio::test]
async fn the_node_refuses_only_the_same_servers_other_workspace() {
    let (n, layout) = node("warm-bind-node").await;
    let t1 = tenant(&n, &layout, 1, &fp('a')).await;
    let t2 = tenant(&n, &layout, 2, &fp('b')).await;
    n.bind_job_project_key(&t1, "w1", PK).expect("server a's job binds it");
    n.bind_job_project_key(&t2, "w1", PK).expect("server b's plan with a's key and workspace id: its own folder");
    assert_ne!(t1.folder_key("w1", PK), t2.folder_key("w1", PK));
    n.bind_job_project_key(&t1, "w2", PK).expect_err("a's other workspace");
}

/// The 0.46.20 upgrade: folders named by a raw project key (caches,
/// mirrors, generation sets) go, once, never the job caches or folders
/// already named by a folder key.
#[tokio::test]
async fn raw_key_folders_are_removed_once() {
    let (n, _layout) = node("warm-raw").await;
    let t = n.owner();
    let root = t.paths.root();
    let fk = folder_key(&fp('c'), "w", PK);
    for p in [
        format!("cache/{PK}/target-1/x"),
        format!("cache/{fk}/target-1/x"),
        format!("cache/{}/w/c/x", crate::paths::JOB_CACHES_DIR),
        "cache/.evicted-1/x".to_string(),
        "cache/forks/k-g1/x".to_string(),
        format!("repos/{PK}.git/HEAD"),
        format!("repos/{fk}.git/HEAD"),
        format!("gens/{PK}/target/x"),
    ] {
        put(&root.join(p));
    }
    let mut raw: Vec<String> = raw_key_folders(&root).iter().map(|p| p.strip_prefix(&root).unwrap().display().to_string()).collect();
    raw.sort();
    assert_eq!(raw, vec![format!("cache/{PK}"), format!("gens/{PK}"), format!("repos/{PK}.git")]);
    assert!(n.drop_raw_key_folders(&t).await);
    assert!(raw_key_folders(&root).is_empty());
    assert!(root.join(format!("cache/{fk}/target-1/x")).exists() && root.join(format!("repos/{fk}.git/HEAD")).exists(), "folder-keyed ones stay");
    assert!(root.join(format!("cache/{}/w/c/x", crate::paths::JOB_CACHES_DIR)).exists() && root.join("cache/forks/k-g1/x").exists(), "job caches and forks stay");
    // Once: a raw-looking folder made later (an older node after a
    // rollback) is not touched again by this node.
    put(&root.join(format!("cache/{PK}/y")));
    assert!(n.drop_raw_key_folders(&t).await);
    assert!(root.join(format!("cache/{PK}/y")).exists());
}

/// A slot handed to another server starts empty; the same server keeps
/// its warm folders; an unrecorded slot of another line is emptied.
/// The bite: skip the owner check and the second server sees the first
/// one's files.
#[tokio::test]
async fn a_slot_reused_by_another_server_starts_empty() {
    let (n, layout) = node("warm-slot").await;
    let root = layout.tenant(3).root();
    put(&root.join("jobs/old-g1/home/secret"));
    put(&root.join(format!("cache/{PK}/target-1/x")));
    n.claim_slot_root(3, &fp('a'), false).await.expect("claim");
    assert_eq!(inside(&root), Vec::<String>::new(), "an unrecorded root is emptied");
    assert!(root.join("jobs").is_dir() && root.join("cache").is_dir(), "the top folders stay");
    put(&root.join("cache/k/target-1/x"));
    n.claim_slot_root(3, &fp('a'), false).await.expect("claim again");
    assert_eq!(inside(&root), vec!["cache/k".to_string()], "the same server keeps its warm folder");
    put(&root.join("cache/k2/target-1/x"));
    n.claim_slot_root(3, &fp('b'), true).await.expect("another server");
    assert_eq!(inside(&root), Vec::<String>::new(), "another server never sees the first one's files, whatever its line says");
    assert_eq!(std::fs::read_to_string(layout.state().join(SLOT_OWNERS_DIR).join("3")).unwrap().trim(), fp('b'));
    assert!(n.claim_slot_root(OWNER_SLOT, &fp('b'), false).await.is_ok() && n.empty_slot_root(OWNER_SLOT).await.is_err(), "never the owner's");
}

/// The upgrade to 0.46.20: a slot with no owner on record whose node
/// state was opened for this very server's line keeps its root (its
/// adopted jobs may still run there); it is recorded from then on.
#[tokio::test]
async fn an_unrecorded_slot_of_the_same_line_is_kept_and_recorded() {
    let (n, layout) = node("warm-slot-upgrade").await;
    let root = layout.tenant(5).root();
    put(&root.join("jobs/running-g1/src/x"));
    n.claim_slot_root(5, &fp('a'), true).await.expect("claim");
    assert_eq!(inside(&root), vec!["jobs/running-g1".to_string()]);
    assert_eq!(std::fs::read_to_string(layout.state().join(SLOT_OWNERS_DIR).join("5")).unwrap().trim(), fp('a'));
    n.claim_slot_root(5, &fp('b'), true).await.expect("another server");
    assert_eq!(inside(&root), Vec::<String>::new());
}

/// A released slot is emptied as soon as none of its jobs is open, so
/// nothing of its server waits on disk; the next server finds it empty.
#[tokio::test]
async fn a_released_slot_is_emptied_before_it_is_handed_out() {
    let (n, layout) = node("warm-release").await;
    let root = layout.tenant(4).root();
    n.claim_slot_root(4, &fp('a'), false).await.unwrap();
    put(&root.join("jobs/j-g1/home/notes"));
    put(&root.join("repos/x.git/HEAD"));
    assert!(n.clear_released_slot(4).await);
    assert_eq!(inside(&root), Vec::<String>::new(), "nothing of the released server stays on disk");
    assert!(!layout.state().join(SLOT_OWNERS_DIR).join("4").exists(), "no owner on record");
    n.claim_slot_root(4, &fp('b'), false).await.unwrap();
    assert_eq!(inside(&root), Vec::<String>::new(), "the next server sees nothing");
}
