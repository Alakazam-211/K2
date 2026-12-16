//! The held foreign lock rides the offer (`host.foreign_lock`) apart from
//! the refusal order (prd-compute-care-0476 6a): a paused or draining
//! node still shows a release lock to its servers.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use k2_node_proto::frames::{Control, PROTOCOL};
use k2_node_proto::refusal::{FOREIGN_LOCK, LOCAL_DRAINING, LOCAL_PAUSED};

use super::*;
use crate::paths::Layout;

async fn node(tag: &str) -> Arc<Node> {
    let d = crate::util::temp_dir(tag);
    let layout = Layout::new(d.join("home"), d.join("cfg"));
    layout.ensure().unwrap();
    std::fs::create_dir_all(&layout.config).unwrap();
    std::fs::write(layout.policy(), "availability = \"always\"\nforeign_locks = []\nwrite_smoke_lock = \"\"\nmax_parallel = 4\ndisk_floor_gb = 0\n").unwrap();
    crate::identity::write_pin(&layout.pin(), &crate::identity::Pin::for_test("n")).unwrap();
    let mut o = super::NodeOptions::new(layout);
    o.dev = true;
    o.health = false;
    o.keep_awake = false;
    o.use_cgroups = false;
    o.wall = Some(Wall::None { why: "t".into() });
    Node::open(o).await.unwrap()
}

#[tokio::test]
async fn a_held_lock_shows_whatever_refusal_comes_first() {
    let n = node("offer-lock").await;
    *n.host.lock().unwrap() = k2_node_proto::host::HostFacts { os: "linux".into(), arch: "x86_64".into(), distro: "ubuntu".into(), ..Default::default() };
    let t = n.owner();
    t.protocol.store(PROTOCOL, Ordering::SeqCst);
    let lock = "/var/tmp/release.lock";
    n.local.lock().unwrap().locks.holding = Some(lock.into());
    let o = n.offer(&t);
    assert_eq!(o.refusal.as_ref().map(|r| r.code.as_str()), Some(FOREIGN_LOCK));
    assert_eq!(o.host.as_ref().and_then(|h| h.foreign_lock.as_deref()), Some(lock));
    for (c, code) in [(Control::Paused, LOCAL_PAUSED), (Control::Draining, LOCAL_DRAINING)] {
        n.local.lock().unwrap().control.control = c;
        let o = n.offer(&t);
        assert_eq!(o.refusal.as_ref().map(|r| r.code.as_str()), Some(code), "the pause comes first");
        assert_eq!(o.host.as_ref().and_then(|h| h.foreign_lock.as_deref()), Some(lock), "{code}: the lock still shows");
    }
    n.local.lock().unwrap().locks.holding = None;
    let o = n.offer(&t);
    assert_eq!(o.host.as_ref().map(|h| h.foreign_lock.clone()), Some(None), "no lock: nothing");
    let wire = serde_json::to_string(&o).unwrap();
    assert!(!wire.contains("foreign_lock\":null") && !wire.contains("\"foreign_lock\""), "absent from the wire when none is held: {wire}");
}
