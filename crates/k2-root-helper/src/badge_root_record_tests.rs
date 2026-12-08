//! Record mode (protocol 26) on a real kernel, as root, on a no-tenant
//! isolation box (`bpf()` is refused in compute jobs). Same runner and
//! guards as the protocol-23 rows beside this file:
//!
//!   scripts/test/agent-kernel-checks-root.sh <ssh-host> --test badge_root_record
//!
//! A record scope reaches every socket and terminal an enforcing scope is
//! refused, and each would-refuse is counted under its reason; the
//! enforcing scope beside it is refused as before. The bite loads
//! `k2b_dev` with its record split made to fall through to refuse (never
//! from the pinned objects: built here, loaded under the same name so any
//! unload walk takes it off) and the never-refuse row goes red.

use super::*;
use k2_root_proto::agent_badge::asm::{Const, MapRef, JEQ_K, JNE_K};
use k2_root_proto::agent_badge::progs::{self, FLAG_RECORD, RECORD_SPLIT_COMMENT};

const REC: u32 = FLAG_RECORD as u32;

/// A device node of a refused terminal major whose driver is absent on a
/// server (204: low-density serial ports), made in /dev for this run and
/// removed on drop. The device programs decide before any driver open, so
/// a refusal is EPERM and an allowed open fails in the driver (not EPERM).
struct DevNode(String);

impl DevNode {
    fn new() -> DevNode {
        let p = format!("/dev/k2b-roottest-{}-204-250", std::process::id());
        let _ = std::fs::remove_file(&p);
        let c = CString::new(p.as_bytes()).unwrap();
        // SAFETY: mknod of a char device node at a fresh path (root).
        let r = unsafe { libc::mknod(c.as_ptr(), libc::S_IFCHR | 0o600, libc::makedev(204, 250)) };
        assert_eq!(r, 0, "mknod {p}: {}", std::io::Error::last_os_error());
        DevNode(p)
    }
}

impl Drop for DevNode {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn recorded(m: &Maps) -> [u64; 4] {
    m.recorded().expect("the record counters")
}

#[test]
#[ignore]
fn badge_root_record_a_record_scope_reaches_everything_and_each_would_refuse_is_counted() {
    let l = Loaded1::new();
    let maps = l.maps();
    let dev = badge_sys::dev_prog(&l.ctx).unwrap();
    let r = Scope::new(&l.ctx, "record");
    maps.enrol_with(r.id, A, REC).unwrap();
    prog_attach(r.dir.raw(), &dev).unwrap();
    let e = Scope::new(&l.ctx, "enforce");
    maps.enrol(e.id, B).unwrap();
    prog_attach(e.dir.raw(), &dev).unwrap();
    let (x, y) = (r.actor(), e.actor());
    let mut out = Held::default();
    let (os, od) = (tmp_sock("rec-os"), tmp_sock("rec-od"));
    exec(&mut out, &Step::Listen('s', os.clone())).unwrap();
    exec(&mut out, &Step::Listen('d', od.clone())).unwrap();
    let ys = tmp_sock("rec-ys");
    y.step(&Step::Listen('s', ys.clone())).unwrap();
    let n = exec(&mut out, &Step::MakePty).unwrap();
    let node = DevNode::new();
    let before = recorded(&maps);
    let disagree = maps.counters().unwrap().1;
    // The record scope: every call goes ahead.
    assert_eq!(x.step(&Step::Reach('s', os.clone())), Ok(0), "record: a stream connect to an outside socket");
    assert_eq!(x.step(&Step::Reach('d', od.clone())), Ok(0), "record: a datagram to an outside socket");
    assert_eq!(x.step(&Step::Reach('s', ys.clone())), Ok(0), "record: a connect to another agent's socket");
    assert_eq!(x.step(&Step::Open(pts(n))), Ok(0), "record: a pty made outside, by name");
    assert_ne!(x.step(&Step::Open(node.0.clone())), Err(EPERM), "record: a terminal major reaches its driver");
    let after = recorded(&maps);
    assert_eq!(
        [after[0] - before[0], after[1] - before[1], after[2] - before[2], after[3] - before[3]],
        [2, 1, 1, 1],
        "counted by reason (unix connect x2, unix send, pty open, device)"
    );
    assert_eq!(maps.counters().unwrap().1, disagree, "never a disagreement");
    // The enforcing scope beside it: refused as before, never recorded.
    let os2 = tmp_sock("rec-os2");
    exec(&mut out, &Step::Listen('s', os2.clone())).unwrap();
    assert_eq!(y.step(&Step::Reach('s', os2.clone())), Err(ECONNREFUSED), "enforce: refused");
    assert_eq!(y.step(&Step::Reach('d', od.clone())), Err(ECONNREFUSED), "enforce: refused");
    assert_eq!(y.step(&Step::Open(pts(n))), Err(EPERM), "enforce: refused");
    assert_eq!(y.step(&Step::Open(node.0.clone())), Err(EPERM), "enforce: refused");
    assert_eq!(recorded(&maps), after, "the enforcing scope's refusals are not records");
    assert_eq!(maps.counters().unwrap().1, disagree + 2, "two disagreements (the socket hooks)");
    x.end();
    y.end();
    maps.unenrol(r.id).unwrap();
    maps.unenrol(e.id).unwrap();
    drop((node, out, dev));
    for p in [os, od, ys, os2] {
        let _ = std::fs::remove_file(p);
    }
}

/// The bite on the kernel: `k2b_dev` with its record split made to fall
/// through to refuse, loaded and attached to a record scope: the record
/// scope's pty open is refused (the row goes red). The real program on
/// another record scope lets the same open through (green).
#[test]
#[ignore]
fn badge_root_record_bite_a_record_split_that_falls_through_refuses() {
    let l = Loaded1::new();
    let maps = l.maps();
    let mut p = progs::dev();
    let mut bitten = 0;
    for (i, c) in p.comments.iter().enumerate() {
        if c == RECORD_SPLIT_COMMENT {
            // Inverted, not made a plain jump: the verifier refuses a
            // program with unreachable instructions, and this way both
            // paths stay reachable (a record scope now takes the refusal).
            assert_eq!(p.insns[i].code, JEQ_K);
            p.insns[i].code = JNE_K;
            bitten += 1;
        }
    }
    assert_eq!(bitten, 2);
    let mut v = l.plan.values.clone();
    v.maps.insert(MapRef::ScopeAgent, maps.scope_agent.as_raw_fd());
    v.maps.insert(MapRef::NumTags, maps.num_tags.as_raw_fd());
    v.maps.insert(MapRef::AllowSock, maps.allow_sock.as_raw_fd());
    v.maps.insert(MapRef::Health, maps.health.as_raw_fd());
    assert_eq!(v.consts.get(&Const::ScopeLevel), Some(&l.plan.scope_level));
    let obj = objects::Object { name: p.name.to_string(), insns: p.insns.clone(), sites: p.sites.clone() };
    let bytes: Vec<u8> = objects::patch(&obj, &v).expect("the bitten program patches").iter().flat_map(|i| i.to_bytes()).collect();
    let bad = badge_sys::prog_load(15, 6, 0, &bytes, "k2b_dev", 0).map_err(|(e, log)| format!("{e} {log}")).unwrap().0;
    let rb = Scope::new(&l.ctx, "bitten");
    maps.enrol_with(rb.id, A, REC).unwrap();
    prog_attach(rb.dir.raw(), &bad).unwrap();
    let rg = Scope::new(&l.ctx, "good");
    maps.enrol_with(rg.id, A, REC).unwrap();
    prog_attach(rg.dir.raw(), &badge_sys::dev_prog(&l.ctx).unwrap()).unwrap();
    let mut out = Held::default();
    let n = exec(&mut out, &Step::MakePty).unwrap();
    let (xb, xg) = (rb.actor(), rg.actor());
    assert_eq!(xb.step(&Step::Open(pts(n))), Err(EPERM), "bitten: the record scope is refused (red)");
    assert_eq!(xg.step(&Step::Open(pts(n))), Ok(0), "the real program: the record scope goes ahead (green)");
    xb.end();
    xg.end();
    maps.unenrol(rb.id).unwrap();
    maps.unenrol(rg.id).unwrap();
    drop((bad, out));
}

/// An unload under a live record scope leaves nothing pinned and nothing
/// on the scope, and the session's calls go on unjudged.
#[test]
#[ignore]
fn badge_root_record_an_unload_under_a_live_record_scope_leaves_nothing() {
    let l = Loaded1::new();
    let maps = l.maps();
    let r = Scope::new(&l.ctx, "record-live");
    maps.enrol_with(r.id, A, REC).unwrap();
    prog_attach(r.dir.raw(), &badge_sys::dev_prog(&l.ctx).unwrap()).unwrap();
    let x = r.actor();
    let mut out = Held::default();
    let n = exec(&mut out, &Step::MakePty).unwrap();
    let os = tmp_sock("rec-live");
    exec(&mut out, &Step::Listen('s', os.clone())).unwrap();
    assert_eq!(x.step(&Step::Reach('s', os.clone())), Ok(0));
    drop(maps);
    let u = RealBadge.unload(&l.ctx, std::slice::from_ref(&l.rec.dev_tag));
    assert!(u.errors.is_empty() && u.left == 0, "{u:?}");
    assert!(!RealBadge.pinned(&l.ctx), "nothing pinned");
    assert!(prog_query(r.dir.raw()).unwrap().is_empty(), "nothing on the record scope");
    assert_eq!(x.step(&Step::Open(pts(n))), Ok(0), "the live session goes on");
    assert_eq!(x.step(&Step::Reach('s', os.clone())), Ok(0));
    x.end();
    drop(out);
    let _ = std::fs::remove_file(os);
    std::mem::forget(l); // already unloaded
}

/// The root off's work on the kernel: a record scope in the open slice
/// (its program and entry) taken out, its program before its entry; the
/// enforcing scope and the load stay; the owner's record off recorded.
#[test]
#[ignore]
fn badge_root_record_the_root_off_takes_record_scopes_out_and_leaves_the_rest() {
    let ctx = root_ctx();
    let _kept = RecordKept::new();
    assert!(!RealBadge.pinned(&ctx), "{PIN_DIR} is already there: unload first");
    let open_abs = format!("{}{}", crate::agents::CGROUP_FS, k2_root_proto::agent_scope::slice_cgroup(Kind::Open));
    assert!(std::path::Path::new(&open_abs).is_dir(), "the open slice is set up (agents setup or setup record) on this box");
    assert_eq!(badge_verb(&ctx, &["enable"])["on"], true);
    assert_eq!(badge_verb(&ctx, &["load"])["loaded"], true);
    let maps = Maps::open(&ctx).unwrap();
    let open = ctx.dir(&open_abs).unwrap();
    let mut rnd = [0u8; 4];
    ctx.rand.fill(&mut rnd).unwrap();
    let name = OsString::from(format!("k2b-roottest-open-{}.scope", rnd.iter().map(|b| format!("{b:02x}")).collect::<String>()));
    open.mkdir(&name, 0o755).unwrap();
    let rd = open.sub(&name).unwrap();
    let rid = rd.stat_self().unwrap().st_ino as u64;
    RealBadge.enrol(&ctx, &rd, rid, A, REC, None).expect("a record enrolment");
    let e = Scope::new(&ctx, "stays");
    RealBadge.enrol(&ctx, &e.dir, e.id, B, 0, None).expect("an enforcing enrolment");
    let mut s = crate::agents_badge::read_state(&ctx);
    s.record_scopes.insert("ws-root:0123456789abcdef".into(), rid);
    crate::agents_badge::write_state(&ctx, &s).unwrap();
    let (written, v) = crate::agents_badge::record_off_now(&ctx);
    assert!(written, "{v}");
    assert_eq!((v["ok"].clone(), v["ownerRecordOff"].clone(), v["recordEnrolled"].clone(), v["detached"].clone()), (true.into(), true.into(), 0.into(), 1.into()), "{v}");
    assert!(prog_query(rd.raw()).unwrap().is_empty(), "the record scope's program is off");
    let mut val = [0u8; 8];
    assert!(!badge_sys::map_lookup(&maps.scope_agent, &rid.to_le_bytes(), &mut val).unwrap(), "its entry is gone");
    assert!(badge_sys::map_lookup(&maps.scope_agent, &e.id.to_le_bytes(), &mut val).unwrap(), "the enforcing entry stays");
    assert_eq!(prog_query(e.dir.raw()).unwrap().len(), 1, "the enforcing scope keeps its program");
    assert!(RealBadge.pinned(&ctx), "the checks stay loaded");
    assert!(crate::agents_badge::read_state(&ctx).owner_record_off);
    drop(maps);
    drop(rd);
    let c = CString::new(name.as_bytes()).unwrap();
    // SAFETY: removing our empty test cgroup.
    unsafe { libc::unlinkat(open.raw(), c.as_ptr(), libc::AT_REMOVEDIR) };
    drop(e);
}

/// NIGHTLY, before the daemon half sends `record` (the scientist's round 2,
/// Q3): two sessions of one workspace through the helper's own enrolment
/// paths, one fenced (`agents_badge::enrol`, with its session-start rows and
/// own-terminal check) and one record (`agents_badge::enrol_record`), each a
/// real process on its own host pty in its own scope. Then the real maps:
/// two ids, the record entry flagged; the fenced session is refused a
/// socket made in the open session and a pty the open session made; the
/// open session reaches the fenced one's socket and it is counted.
/// Not run by the branch's checks; the nightly runs it with the record rows.
#[test]
#[ignore]
fn badge_root_record_nightly_one_workspace_fenced_and_record_get_two_ids_and_the_fenced_one_is_refused() {
    use std::os::unix::process::CommandExt;
    let ctx = root_ctx();
    let _kept = RecordKept::new();
    assert!(!RealBadge.pinned(&ctx), "{PIN_DIR} is already there: unload first");
    let open_abs = format!("{}{}", crate::agents::CGROUP_FS, k2_root_proto::agent_scope::slice_cgroup(Kind::Open));
    assert!(std::path::Path::new(&open_abs).is_dir(), "the open slice is set up on this box");
    assert_eq!(badge_verb(&ctx, &["enable"])["on"], true);
    assert_eq!(badge_verb(&ctx, &["load"])["loaded"], true);
    let ws = k2_root_proto::agent_cgroup::AgentWs::parse("ws-night").unwrap();
    let mut out = Held::default();
    // A session: `sleep` on its own host pty (stdin), moved into `dir`.
    let session = |dir: &Dir, out: &mut Held| -> (std::process::Child, u32, u64) {
        let n = exec(out, &Step::MakePty).expect("a host pty");
        let tty = std::fs::OpenOptions::new().read(true).write(true).open(pts(n)).expect("its slave");
        // SAFETY: setsid in the child only; no allocation.
        let child = unsafe {
            std::process::Command::new("sleep")
                .arg("300")
                .stdin(tty)
                .pre_exec(|| {
                    libc::setsid();
                    Ok(())
                })
                .spawn()
                .expect("a session process")
        };
        let pid = child.id();
        let c = CString::new("cgroup.procs").unwrap();
        // SAFETY: opening a file beneath an open directory.
        let fd = unsafe { libc::openat(dir.raw(), c.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC) };
        assert!(fd >= 0, "cgroup.procs: {}", std::io::Error::last_os_error());
        // SAFETY: a fresh descriptor.
        let procs = unsafe { OwnedFd::from_raw_fd(fd) };
        let s = pid.to_string();
        // SAFETY: writing a pid into the scope's cgroup.procs.
        assert_eq!(unsafe { libc::write(procs.as_raw_fd(), s.as_ptr().cast(), s.len()) }, s.len() as isize, "moved into its scope");
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
        (child, pid, k2_root_proto::agent_cgroup::start_of_stat(&stat).expect("a start time"))
    };
    let owner = crate::agents_badge::HookOwner { user: "root", uid: 0 };
    let start_now = |pid: u32| std::fs::read_to_string(format!("/proc/{pid}/stat")).ok().and_then(|s| k2_root_proto::agent_cgroup::start_of_stat(&s));
    // The fenced session.
    let f = Scope::new(&ctx, "night-fenced");
    let fid = k2_root_proto::agent_scope::ScopeId::parse("00000000000000f1").unwrap();
    let (mut fchild, fpid, fstart) = session(&f.dir, &mut out);
    let fheld = ctx.procs.hold(fpid as i32).expect("held");
    let e = crate::agents_badge::enrol(&ctx, &ws, &fid, fpid, fstart, fheld.as_ref(), &|| start_now(fpid), &f.dir, None, &owner);
    assert_eq!(e.badge, "added", "the fenced enrolment");
    // The record session, in a scope of the open slice.
    let open = ctx.dir(&open_abs).unwrap();
    let rname = OsString::from(format!("k2b-roottest-night-open-{}.scope", std::process::id()));
    open.mkdir(&rname, 0o755).unwrap();
    let rdir = open.sub(&rname).unwrap();
    let rid = k2_root_proto::agent_scope::ScopeId::parse("00000000000000e1").unwrap();
    let (mut rchild, rpid, rstart) = session(&rdir, &mut out);
    let rheld = ctx.procs.hold(rpid as i32).expect("held");
    let r = crate::agents_badge::enrol_record(&ctx, &ws, &rid, rpid, rstart, rheld.as_ref(), &|| start_now(rpid), &rdir, None, &owner);
    assert_eq!(r.badge, "added", "the record enrolment");
    // The real maps: two ids, the record one flagged.
    let maps = Maps::open(&ctx).unwrap();
    let entry = |dir: &Dir| {
        let id = dir.stat_self().unwrap().st_ino as u64;
        let mut v = [0u8; 8];
        assert!(badge_sys::map_lookup(&maps.scope_agent, &id.to_le_bytes(), &mut v).unwrap(), "enrolled");
        (u32::from_le_bytes(v[..4].try_into().unwrap()), u32::from_le_bytes(v[4..].try_into().unwrap()))
    };
    let (fa, fflags) = entry(&f.dir);
    let (ra, rflags) = entry(&rdir);
    assert_ne!(fa, ra, "one workspace, two ids");
    assert_eq!((fflags, rflags), (0, REC));
    // The fenced session to the open session's socket and pty: refused.
    let fact = f.actor();
    let ract = {
        let c = CString::new("cgroup.procs").unwrap();
        // SAFETY: opening a file beneath an open directory.
        let fd = unsafe { libc::openat(rdir.raw(), c.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC) };
        assert!(fd >= 0);
        // SAFETY: a fresh descriptor.
        Actor::spawn(&unsafe { OwnedFd::from_raw_fd(fd) }).expect("an actor in the open scope")
    };
    let rs = tmp_sock("night-open");
    ract.step(&Step::Listen('s', rs.clone())).unwrap();
    assert_eq!(fact.step(&Step::Reach('s', rs.clone())), Err(ECONNREFUSED), "the fenced session to its own agent's open session's socket");
    let m = ract.step(&Step::MakePty).expect("the open session makes a pty");
    assert_eq!(fact.step(&Step::Open(pts(m))), Err(EPERM), "the fenced session to the open session's pty");
    // The other way: the open session reaches the fenced one's socket, counted.
    let fs = tmp_sock("night-fenced");
    fact.step(&Step::Listen('s', fs.clone())).unwrap();
    let before = recorded(&maps)[0];
    assert_eq!(ract.step(&Step::Reach('s', fs.clone())), Ok(0), "record: reaches it");
    assert_eq!(recorded(&maps)[0], before + 1, "and it is counted");
    fact.end();
    ract.end();
    let _ = fchild.kill();
    let _ = rchild.kill();
    let _ = fchild.wait();
    let _ = rchild.wait();
    drop((maps, fheld, rheld, out));
    for p in [rs, fs] {
        let _ = std::fs::remove_file(p);
    }
    let _ = crate::badge_selftest::remove_scope(&ctx, &open, &rname);
    drop(f);
}
