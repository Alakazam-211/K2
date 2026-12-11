//! How the node answers an assign for every share status, role and wall:
//! the frame it sends at once (state, code and message), or, when the job
//! queued, why the queue holds it (`blocked_by` in the server's own queue
//! view), plus the wall check a start makes. One `TABLE` line per case,
//! in a fixed order, so the same test on two commits can be diffed:
//!
//!   cargo test -p k2-node --test refusal_table -- --nocapture --test-threads=1 2>&1 | grep '^TABLE'
//!
//! Roles: the owner (slot 0) and another server (slot 1); slot 2 is a
//! filler, so the node is always shared. Statuses: no share, then each
//! `ServerStatus`. Wall on is `Wall::Seatbelt` on every platform, as
//! servers_e2e does: its start check reads only the line's trust and the
//! tenant root, so it needs no sandbox and no root (Linux's own wall needs
//! root's executor and real users). Wall off is `Wall::None` on a node
//! that isn't `--dev`.
//!
//! No job ever starts: every share here runs nothing (`max_running` 0),
//! and the owner's default share (no line) is held while it is in use.
//! The session's own wall gate (session.rs, before `on_assign`) isn't
//! reached this way; servers_e2e checks it on the wire.
// pending k2-node Windows port: k2-node (the compute node runtime) is Unix-only
// until its Windows port (Phase 3: Job Objects instead of uids and cgroups).
#![cfg(unix)]

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::*;
use k2_node::node::Tenant;
use k2_node::wall::Wall;
use k2_node_proto::frames::{Frame, JobState};
use k2_node_proto::share::{self, codes, Network, ServerStatus, ServersFile, ShareLimits, Slot, Trust};
use tokio::sync::mpsc;

const OWNER: Slot = 0;
const TENANT: Slot = 1;
const FILLER: Slot = 2;
/// The hold on the owner's default share (it has room to run jobs).
const HOLD: &str = "table_hold";
const WAIT: Duration = Duration::from_secs(20);

const STATUSES: [Option<ServerStatus>; 7] = [
    None,
    Some(ServerStatus::Pending),
    Some(ServerStatus::Active),
    Some(ServerStatus::Paused),
    Some(ServerStatus::Expired),
    Some(ServerStatus::Revoked),
    Some(ServerStatus::Refused),
];

struct Rig {
    n: TestNode,
    _fake: Fake,
    /// The owner's real session: what the node sends the owner.
    owner_conn: Conn,
    /// Slot 1's stand-in session.
    tenant_rx: mpsc::Receiver<Frame>,
    _filler_rx: mpsc::Receiver<Frame>,
}

/// `servers.toml`: the real owner and a line per stand-in server (its pin
/// names [`stand_in_fp`]), so the servers loop opens them.
fn write_servers(config: &Path, owner_fp: &str, slots: &[Slot]) {
    let mut f = ServersFile::new(owner_fp, "owner.test", ShareLimits::owner(2, 8, 16, 100, Network::On), 8, 1000, "local:test");
    for slot in slots {
        let mut e = f.servers[0].clone();
        e.slot = *slot;
        e.label = format!("server-{slot}.test");
        e.fp_prefix = stand_in_fp(*slot)[..16].to_string();
        e.trust = Trust::Own;
        e.set_limits(&ShareLimits::new_server(Trust::Own, false));
        e.network = Network::On;
        f.servers.push(e);
    }
    f.validate().unwrap();
    std::fs::write(config.join(share::SERVERS_FILE), toml::to_string(&f).unwrap()).unwrap();
}

async fn eventually<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let t0 = std::time::Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(t0.elapsed() < WAIT, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// The share every case starts from: nothing runs at once, room to queue.
fn share_of(slot: Slot, status: ServerStatus) -> k2_node::fairq::ShareInfo {
    let limits = ShareLimits { max_running: 0, max_queued: 1000, ..ShareLimits::new_server(Trust::Own, false) };
    k2_node::fairq::ShareInfo { label: format!("table-{slot}"), limits, status }
}

async fn rig(tag: &str, wall: Wall) -> Rig {
    let mut fake = Fake::start().await;
    let n = start_node(&fake, tag, "", move |o| {
        o.wall = Some(wall);
        o.dev = false;
        // A socket no executor listens on: this node never asks the
        // machine's executor anything.
        o.admin_socket = k2_node::util::temp_dir("no-executor").join("none.sock");
    })
    .await;
    let mut owner_conn = fake.next_conn().await;
    ready(&mut owner_conn).await;
    write_servers(&n.layout.config, &fake.key.fingerprint(), &[TENANT, FILLER]);
    for slot in [TENANT, FILLER] {
        let t = n.layout.tenant(slot);
        for d in [t.root(), t.jobs(), t.cache(), t.repos(), t.tmp()] {
            k2_node::util::mkdir_mode(&d, 0o700).unwrap();
        }
        k2_node::identity::write_pin(&t.pin(), &fake.stand_in_pin(slot, "node-1", "mini-1")).unwrap();
    }
    for slot in [TENANT, FILLER] {
        tenant_opened(&n, slot).await;
    }
    // The servers loop sets each share once from servers.toml, then only
    // when its own view changes: wait for that first, so it never
    // overwrites the shares this test sets.
    for (slot, label) in [(OWNER, "owner.test".to_string()), (TENANT, "server-1.test".into()), (FILLER, "server-2.test".into())] {
        eventually(&format!("the servers loop's share for slot {slot}"), || n.node.fairq.share(slot, &n.node).filter(|s| s.label == label)).await;
    }
    let mut rxs = Vec::new();
    for slot in [OWNER, TENANT, FILLER] {
        n.node.fairq.set_share(slot, Some(share_of(slot, ServerStatus::Active)));
        n.node.fairq.set_protocol(slot, Some(3));
        if slot != OWNER {
            let (tx, rx) = mpsc::channel(4096);
            n.node.tenant(slot).unwrap().hub.attach(tx);
            rxs.push(rx);
        }
    }
    // The wall watch's holds, now that every tenant is open (its own
    // 60 s pass would set the same).
    n.node.tenant_wall_pass().await;
    let _filler_rx = rxs.pop().unwrap();
    let tenant_rx = rxs.pop().unwrap();
    Rig { n, _fake: fake, owner_conn, tenant_rx, _filler_rx }
}

fn tenant(n: &TestNode, slot: Slot) -> Arc<Tenant> {
    if slot == OWNER {
        n.node.owner()
    } else {
        n.node.tenant(slot).unwrap()
    }
}

fn status_name(s: Option<ServerStatus>) -> String {
    s.map_or("none".to_string(), |s| format!("{s:?}").to_lowercase())
}

/// The state frame the node sent `role`'s server for `job`.
async fn answer(r: &mut Rig, role: Slot, job: &str) -> (JobState, Option<String>, Option<String>) {
    let mine = |f: &Frame| matches!(f, Frame::State(s) if s.job_id == job);
    let f = if role == OWNER {
        r.owner_conn.until(mine).await.pop().unwrap()
    } else {
        loop {
            let f = tokio::time::timeout(WAIT, r.tenant_rx.recv())
                .await
                .unwrap_or_else(|_| panic!("timed out waiting for the node's answer to {job}"))
                .expect("slot 1's stand-in session closed");
            if mine(&f) {
                break f;
            }
        }
    };
    match f {
        Frame::State(s) => (s.state, s.reason, s.detail),
        other => panic!("not a state frame: {other:?}"),
    }
}

/// One case: `role`'s share at `status` (the other two active), an assign,
/// and what came of it. Returns the TABLE line and its parts.
async fn case(r: &mut Rig, wall: &str, role: Slot, status: Option<ServerStatus>) -> (String, Option<String>, Option<String>, String) {
    for slot in [OWNER, TENANT, FILLER] {
        r.n.node.fairq.set_share(slot, Some(share_of(slot, ServerStatus::Active)));
    }
    // The owner with no line gets its policy-sized default share, which
    // has room: hold it so the job stays queued.
    let hold = role == OWNER && status.is_none();
    if hold {
        r.n.node.fairq.set_blocked(OWNER, Some(HOLD.into()));
    }
    r.n.node.fairq.set_share(role, status.map(|s| share_of(role, s)));
    let job = format!("{wall}-{}-{}", if role == OWNER { "owner" } else { "tenant" }, status_name(status));
    let t = tenant(&r.n, role);
    let (assign_col, refused, start) = match r.n.node.on_assign(&t, assign(plan(&job, &["/bin/true"]), 1)) {
        Some(_) => {
            let v = r.n.node.fairq.view(&r.n.node, &t, "table");
            let e = v
                .entries
                .iter()
                .find(|e| e.mine && e.job_id.as_deref() == Some(job.as_str()))
                .unwrap_or_else(|| panic!("{job} queued but isn't in its server's queue view: {v:?}"));
            let start = match e.state {
                JobState::Queued => e.blocked_by.clone().unwrap_or_else(|| "-".into()),
                other => format!("{other:?}"),
            };
            ("queued".to_string(), None, Some(start))
        }
        None => {
            let (state, reason, detail) = answer(r, role, &job).await;
            let col = format!("{state:?} {} {:?}", reason.as_deref().unwrap_or("-"), detail.as_deref().unwrap_or("-"));
            (col, Some(reason.unwrap_or_default()), None)
        }
    };
    if hold {
        r.n.node.fairq.set_share(OWNER, Some(share_of(OWNER, ServerStatus::Active)));
        r.n.node.fairq.set_blocked(OWNER, None);
    }
    let dir = r.n.dir.display().to_string();
    let wall_col = match r.n.node.tenant_wall_check(&t).await {
        Ok(()) => "ok".to_string(),
        Err((code, msg)) => format!("{code} {:?}", msg.replace(&dir, "<dir>")),
    };
    // Nothing else set these shares meanwhile (the servers loop, an attach).
    for slot in [OWNER, TENANT, FILLER].into_iter().filter(|s| *s != role || status.is_some()) {
        let label = r.n.node.fairq.share(slot, &r.n.node).map(|s| s.label);
        assert_eq!(label, Some(format!("table-{slot}")), "slot {slot}'s share was changed under the test");
    }
    let line = format!(
        "TABLE wall={wall} role={} status={} | assign={assign_col} | start={} | wall_check={wall_col}",
        if role == OWNER { "owner" } else { "tenant" },
        status_name(status),
        start.as_deref().unwrap_or("-"),
    );
    (line, refused, start, wall_col)
}

#[tokio::test(flavor = "multi_thread")]
async fn every_status_role_and_wall() {
    let mut lines = Vec::new();
    for (wall, w) in [("on", Wall::Seatbelt), ("off", Wall::None { why: "test".into() })] {
        let mut r = rig(&format!("refusal-table-{wall}"), w).await;
        for role in [OWNER, TENANT] {
            for status in STATUSES {
                let (line, refused, start, wall_col) = case(&mut r, wall, role, status).await;
                println!("{line}");
                // What may queue, and what the queue holds: the rules the
                // table pins, checked here too so the test stands alone.
                let want = match status {
                    None if role == OWNER => None,
                    None | Some(ServerStatus::Pending | ServerStatus::Refused) => Some(codes::SERVER_NOT_APPROVED),
                    Some(ServerStatus::Expired) => Some(codes::SHARE_EXPIRED),
                    Some(ServerStatus::Revoked) => Some(codes::SHARE_REVOKED),
                    Some(ServerStatus::Active | ServerStatus::Paused) => None,
                };
                assert_eq!(refused.as_deref(), want, "{line}");
                if status == Some(ServerStatus::Paused) {
                    assert_eq!(start.as_deref(), Some(codes::SHARE_PAUSED), "a paused share queues but never starts: {line}");
                }
                let wall_ok = role == OWNER || wall == "on";
                assert_eq!(wall_col == "ok", wall_ok, "{line}");
                if !wall_ok {
                    assert!(wall_col.starts_with(codes::TENANT_WALL_MISSING), "{line}");
                }
                lines.push(line);
            }
        }
    }
    assert_eq!(lines.len(), 2 * 2 * STATUSES.len());
}
