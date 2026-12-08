//! The kernel checks on a real kernel: root only, for the isolation box
//! (`bpf()` is refused in compute jobs). Every test is `#[ignore]` and
//! fails loudly when not root or when the agent slices aren't set up:
//!
//!   sudo -E cargo test -p k2-root-helper --lib badge_root -- --ignored --test-threads=1
//!
//! `K2B_ARTIFACTS=<dir>` (default `/tmp/k2b-artifacts`) receives the
//! translated dump and verifier log of each program, the patch values and
//! the object pins, for review.
//!
//! The tests load the checks for the whole box while they run and unload
//! them on every path (a guard), then check nothing of ours is left.

use std::ffi::{CString, OsStr, OsString};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;

use k2_root_proto::agent_badge::asm::Insn;
use k2_root_proto::agent_badge::objects;
use k2_root_proto::agent_badge::{verify, PIN_DIR, TRACING};
use k2_root_proto::agent_scope::Kind;

use crate::agents_badge::{fault, Badge, Loaded, Plan};
use crate::badge_selftest::{exec, new_socket, Actor, Held, Step};
use crate::badge_sys::{self, loaded_k2b, prog_attach, prog_query, Maps, RealBadge};
use crate::ctx::Ctx;
use crate::fsx::Dir;

const ECONNREFUSED: i32 = libc::ECONNREFUSED;
const EPERM: i32 = libc::EPERM;
const A: u32 = 16;
const B: u32 = 17;

fn root_ctx() -> Ctx {
    // SAFETY: geteuid has no preconditions.
    assert_eq!(unsafe { libc::geteuid() }, 0, "the kernel checks' root tests run as root on the isolation box");
    let ctx = Ctx::production();
    let fenced = format!("{}{}", crate::agents::CGROUP_FS, k2_root_proto::agent_scope::slice_cgroup(Kind::Fenced));
    assert!(std::path::Path::new(&fenced).is_dir(), "the agent slices are set up (agents setup) on this box");
    ctx
}

fn artifacts() -> std::path::PathBuf {
    let d = std::path::PathBuf::from(std::env::var("K2B_ARTIFACTS").unwrap_or_else(|_| "/tmp/k2b-artifacts".into()));
    std::fs::create_dir_all(&d).expect("the artifacts folder");
    d
}

/// Loaded for the box while it lives; unloaded (and checked gone) on drop.
struct Loaded1 {
    ctx: Ctx,
    rec: Loaded,
    plan: Plan,
}

impl Loaded1 {
    fn new() -> Self {
        let ctx = root_ctx();
        assert!(!RealBadge.pinned(&ctx), "{PIN_DIR} is already there: unload first (k2-root-helper badge-unload)");
        let plan = RealBadge.preflight(&ctx).unwrap_or_else(|o| panic!("preflight: {:?}: {}", o.reason, o.detail));
        let rec = RealBadge.load(&ctx, &plan).unwrap_or_else(|o| panic!("load: {:?}: {}", o.reason, o.detail));
        Loaded1 { ctx, rec, plan }
    }
    fn maps(&self) -> Maps {
        Maps::open(&self.ctx).expect("the pinned maps")
    }
}

impl Drop for Loaded1 {
    fn drop(&mut self) {
        let u = RealBadge.unload(&self.ctx, std::slice::from_ref(&self.rec.dev_tag));
        if !std::thread::panicking() {
            assert!(u.errors.is_empty(), "unload: {:?}", u.errors);
            assert_eq!(u.left, 0, "k2b programs left after the unload");
            assert!(!RealBadge.pinned(&self.ctx));
        }
    }
}

fn fenced(ctx: &Ctx) -> Dir {
    ctx.dir(&format!("{}{}", crate::agents::CGROUP_FS, k2_root_proto::agent_scope::slice_cgroup(Kind::Fenced))).expect("the fenced slice")
}

/// A throwaway cgroup at the scope level, removed on drop.
struct Scope {
    slice: Dir,
    name: OsString,
    dir: Dir,
    id: u64,
}

impl Scope {
    fn new(ctx: &Ctx, tag: &str) -> Scope {
        let slice = fenced(ctx);
        let mut r = [0u8; 4];
        ctx.rand.fill(&mut r).unwrap();
        let name = OsString::from(format!("k2b-roottest-{tag}-{}.scope", r.iter().map(|b| format!("{b:02x}")).collect::<String>()));
        slice.mkdir(&name, 0o755).expect("a test scope");
        let dir = slice.sub(&name).expect("a test scope");
        let id = dir.stat_self().unwrap().st_ino as u64;
        Scope { slice, name, dir, id }
    }
    fn procs(&self) -> OwnedFd {
        let c = CString::new("cgroup.procs").unwrap();
        // SAFETY: opening a file beneath an open directory.
        let fd = unsafe { libc::openat(self.dir.raw(), c.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC) };
        assert!(fd >= 0, "cgroup.procs: {}", std::io::Error::last_os_error());
        // SAFETY: a fresh descriptor.
        unsafe { OwnedFd::from_raw_fd(fd) }
    }
    fn actor(&self) -> Actor {
        Actor::spawn(&self.procs()).expect("an actor in the test scope")
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        let _ = crate::badge_selftest::remove_scope(&root_ctx(), &self.slice, &self.name);
    }
}

fn pts(n: u32) -> String {
    format!("/dev/pts/{n}")
}

fn tmp_sock(tag: &str) -> String {
    let p = format!("/run/k2b-roottest-{}-{tag}.sock", std::process::id());
    let _ = std::fs::remove_file(&p);
    p
}

fn insns(b: &[u8]) -> Vec<Insn> {
    verify::insns_of(b).expect("whole instructions")
}

/// Box check 3 and T-S10: the load-time test passes; P1, P2, P4 pinned
/// root-only; then an extra k2b_dev copy on a scope; the unload leaves
/// nothing: no pin, no k2b program, no copy. Writes the translated dumps.
#[test]
#[ignore]
fn badge_root_load_passes_and_unload_leaves_nothing() {
    let l = Loaded1::new();
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let m = std::fs::metadata(PIN_DIR).unwrap();
    assert_eq!((m.uid(), m.permissions().mode() & 0o777), (0, 0o700));
    assert_eq!(loaded_k2b(), 5, "five programs loaded");
    let h = RealBadge.health(&l.ctx).unwrap_or_else(|o| panic!("{o:?}"));
    assert_eq!(fault(&l.rec, &h), None);
    assert_eq!(h.links.len(), 4);
    // The translated dumps, and their exits followed through r0.
    let dir = artifacts();
    for (name, _) in objects::OBJECTS {
        let x = badge_sys::xlated_of(name).unwrap();
        std::fs::write(dir.join(format!("{name}.xlated.bin")), &x).unwrap();
        let want: std::collections::BTreeSet<i64> = match name {
            "k2b_dev" => [0, 1].into(),
            "k2b_unix_conn" | "k2b_unix_send" => [0, -111].into(),
            _ => [0].into(),
        };
        assert_eq!(verify::exit_values(&insns(&x), 0).unwrap(), want, "{name}: the kernel's translated program returns only these");
    }
    std::fs::write(dir.join("patch-values.txt"), format!("{:#?}\nattach ids: {:?}\nnum_tags {} scope level {}\n", l.plan.values, l.plan.attach_ids, l.plan.num_tags, l.plan.scope_level)).unwrap();
    std::fs::write(dir.join("pins.txt"), objects::SHA256.iter().map(|(n, h)| format!("{n} {h}\n")).collect::<String>()).unwrap();
    // Off (M9): every program named k2b_dev on a
    // cgroup under the agent slices goes, whatever its tag, each reported;
    // one outside them is left alone and reported; C1's program stays.
    // (a) A known copy (not tracked anywhere) and an unknown-tag copy on
    // agent scopes; (c) C1's device rule on the first.
    let s = Scope::new(&l.ctx, "copy");
    let dev = badge_sys::dev_prog(&l.ctx).unwrap();
    prog_attach(s.dir.raw(), &dev).unwrap();
    drop(dev);
    let c1 = k2_root_proto::agent_devices::load(&k2_root_proto::agent_devices::program(None)).unwrap();
    k2_root_proto::agent_devices::attach(s.dir.fd(), &c1).unwrap();
    let other = {
        let maps = l.maps();
        let mut v = l.plan.values.clone();
        v.maps.insert(k2_root_proto::agent_badge::asm::MapRef::ScopeAgent, maps.scope_agent.as_raw_fd());
        v.maps.insert(k2_root_proto::agent_badge::asm::MapRef::NumTags, maps.num_tags.as_raw_fd());
        // Protocol 26: k2b_dev counts its record rows in HEALTH too.
        v.maps.insert(k2_root_proto::agent_badge::asm::MapRef::Health, maps.health.as_raw_fd());
        // Another scope level: other bytes, another tag, the same name.
        v.consts.insert(k2_root_proto::agent_badge::asm::Const::ScopeLevel, l.plan.scope_level + 1);
        let bytes = badge_sys::patched("k2b_dev", &v).unwrap();
        badge_sys::prog_load(15, 6, 0, &bytes, "k2b_dev", 0).map_err(|(e, log)| format!("{e} {log}")).unwrap().0
    };
    let other_tag: String = badge_sys::prog_info(&other, false).unwrap().tag.iter().map(|x| format!("{x:02x}")).collect();
    assert_ne!(other_tag, l.rec.dev_tag);
    let s2 = Scope::new(&l.ctx, "unknown");
    prog_attach(s2.dir.raw(), &other).unwrap();
    // (b) The same name on a cgroup outside the agent slices.
    let cgfs = l.ctx.dir(crate::agents::CGROUP_FS).unwrap();
    let outside = OsString::from(format!("k2b-roottest-outside-{}", std::process::id()));
    cgfs.mkdir(&outside, 0o755).unwrap();
    let out_dir = cgfs.sub(&outside).unwrap();
    prog_attach(out_dir.raw(), &other).unwrap();
    drop(other);
    let u = RealBadge.unload(&l.ctx, std::slice::from_ref(&l.rec.dev_tag));
    std::fs::write(artifacts().join("unload-report.txt"), format!("{u:#?}\n")).unwrap();
    assert!(u.errors.is_empty(), "{u:?}");
    assert_eq!((u.detached, u.unknown, u.outside), (2, 1, 1), "{u:?}");
    let on = |d: &Dir| -> Vec<String> { prog_query(d.raw()).unwrap().into_iter().map(|id| badge_sys::prog_info(&badge_sys::prog_by_id(id).unwrap(), false).unwrap().name).collect() };
    assert_eq!(on(&s.dir), vec![k2_root_proto::agent_devices::PROG_NAME.to_string()], "(c) only C1's program left on the scope");
    assert!(on(&s2.dir).is_empty(), "(a) the unknown-tag copy detached");
    assert_eq!(on(&out_dir), vec!["k2b_dev".to_string()], "(b) the copy outside the slices left alone");
    let reported = |inside: bool, known: bool| u.copies.iter().filter(|c| c.inside == inside && c.known == known).count();
    assert_eq!((reported(true, true), reported(true, false), reported(false, false)), (1, 1, 1), "each copy reported: {:?}", u.copies);
    assert_eq!(u.left, 0, "nothing else of ours loaded");
    assert!(!std::path::Path::new(PIN_DIR).exists());
    // Clean up (b) by hand.
    for id in prog_query(out_dir.raw()).unwrap() {
        let fd = badge_sys::prog_by_id(id).unwrap();
        badge_sys::prog_detach(out_dir.raw(), &fd).unwrap();
    }
    drop(out_dir);
    let c = CString::new(outside.as_bytes()).unwrap();
    // SAFETY: removing our empty test cgroup.
    unsafe { libc::unlinkat(cgfs.raw(), c.as_ptr(), libc::AT_REMOVEDIR) };
    drop((s, s2, c1));
    std::mem::forget(l); // already unloaded
}

/// T-A1 / T-A2: the terminal device rule and k2b_dev on one scope; each
/// refuses on its own, each with a control.
#[test]
#[ignore]
fn badge_root_both_device_programs_on_one_scope_each_refuse() {
    let l = Loaded1::new();
    let maps = l.maps();
    let mut out = Held::default();
    let own = exec(&mut out, &Step::MakePty).unwrap();
    let other = exec(&mut out, &Step::MakePty).unwrap();
    let s = Scope::new(&l.ctx, "both");
    let c1 = k2_root_proto::agent_devices::load(&k2_root_proto::agent_devices::program(Some((136, own)))).unwrap();
    k2_root_proto::agent_devices::attach(s.dir.fd(), &c1).unwrap();
    prog_attach(s.dir.raw(), &badge_sys::dev_prog(&l.ctx).unwrap()).unwrap();
    maps.enrol(s.id, A).unwrap();
    let x = s.actor();
    // T-A1: the own pty, untagged: the device rule allows it, k2b_dev refuses.
    maps.set_tag(own, 0).unwrap();
    assert_eq!(x.step(&Step::Open(pts(own))), Err(EPERM), "T-A1");
    assert!(crate::badge_selftest::open_from_inside(&s.dir, &pts(own)).is_err(), "the placement's own-terminal check sees it refused while untagged");
    maps.set_tag(own, A).unwrap();
    assert_eq!(x.step(&Step::Open(pts(own))), Ok(0), "T-A1 control: the same pty, tagged, opens");
    crate::badge_selftest::open_from_inside(&s.dir, &pts(own)).expect("the placement's own-terminal check, tagged");
    // T-A2: another pty tagged for the same agent: k2b_dev allows, the device rule refuses.
    maps.set_tag(other, A).unwrap();
    assert_eq!(x.step(&Step::Open(pts(other))), Err(EPERM), "T-A2");
    let s2 = Scope::new(&l.ctx, "only");
    prog_attach(s2.dir.raw(), &badge_sys::dev_prog(&l.ctx).unwrap()).unwrap();
    maps.enrol(s2.id, A).unwrap();
    let y = s2.actor();
    assert_eq!(y.step(&Step::Open(pts(other))), Ok(0), "T-A2 control: the same pty opens from a scope with k2b_dev only");
    x.end();
    y.end();
    maps.unenrol(s.id).unwrap();
    maps.unenrol(s2.id).unwrap();
}

/// An unload under a live enrolled session (a fault or off): the session's
/// terminals fall back to C1's fixed rule, never to nothing. Its own pty
/// still opens, another pty tagged for its agent is now refused by C1, and
/// a pty made outside stays refused. (The socket side, the supervisor's
/// block, is a box check with the installed daemon.)
#[test]
#[ignore]
fn badge_root_after_an_unload_the_device_rule_still_decides() {
    let l = Loaded1::new();
    let maps = l.maps();
    let mut out = Held::default();
    let own = exec(&mut out, &Step::MakePty).unwrap();
    let other = exec(&mut out, &Step::MakePty).unwrap();
    let s = Scope::new(&l.ctx, "live");
    let c1 = k2_root_proto::agent_devices::load(&k2_root_proto::agent_devices::program(Some((136, own)))).unwrap();
    k2_root_proto::agent_devices::attach(s.dir.fd(), &c1).unwrap();
    prog_attach(s.dir.raw(), &badge_sys::dev_prog(&l.ctx).unwrap()).unwrap();
    maps.enrol(s.id, A).unwrap();
    maps.set_tag(own, A).unwrap();
    maps.set_tag(other, A).unwrap();
    let x = s.actor();
    assert_eq!(x.step(&Step::Open(pts(own))), Ok(0), "enrolled: own pty");
    drop(maps);
    // The unload, with the session still running in its scope.
    let u = RealBadge.unload(&l.ctx, std::slice::from_ref(&l.rec.dev_tag));
    assert!(u.errors.is_empty() && u.left == 0, "{u:?}");
    let names: Vec<String> = prog_query(s.dir.raw()).unwrap().into_iter().map(|id| badge_sys::prog_info(&badge_sys::prog_by_id(id).unwrap(), false).unwrap().name).collect();
    assert_eq!(names, vec![k2_root_proto::agent_devices::PROG_NAME.to_string()], "C1's rule is what's left on the live scope");
    assert_eq!(x.step(&Step::Open(pts(own))), Ok(0), "after the unload: own pty (C1)");
    assert_eq!(x.step(&Step::Open(pts(other))), Err(EPERM), "after the unload: another pty, even one the pack had tagged for this agent (C1)");
    let outside = exec(&mut out, &Step::MakePty).unwrap();
    assert_eq!(x.step(&Step::Open(pts(outside))), Err(EPERM), "after the unload: a pty made outside (C1)");
    x.end();
    drop((s, c1, out));
    std::mem::forget(l); // already unloaded
}

/// T-C3: more than 1,024 ptys; own, another agent's and the owner's at
/// N ≥ 256 and N ≥ 1,024; churn with the tag moving; a number past the
/// tags (pty.max raised after the load) refused and counted, and the next
/// check turns the checks off (T-C10).
#[test]
#[ignore]
fn badge_root_high_pty_numbers_and_churn() {
    let lim = libc::rlimit { rlim_cur: 16384, rlim_max: 16384 };
    // SAFETY: raising our own descriptor limit.
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &lim) }, 0);
    let l = Loaded1::new();
    let maps = l.maps();
    let (sa, sb) = (Scope::new(&l.ctx, "a"), Scope::new(&l.ctx, "b"));
    for s in [&sa, &sb] {
        prog_attach(s.dir.raw(), &badge_sys::dev_prog(&l.ctx).unwrap()).unwrap();
    }
    maps.enrol(sa.id, A).unwrap();
    maps.enrol(sb.id, B).unwrap();
    let (x, y) = (sa.actor(), sb.actor());
    let mut owner = Held::default();
    let mut highest = 0;
    for stage in [256u32, 1024] {
        while highest < stage + 2 {
            highest = exec(&mut owner, &Step::MakePty).expect("the owner's pty");
        }
        let owners = highest;
        let m = x.step(&Step::MakePty).expect("X's pty");
        assert!(m > stage, "X's pty {m} is past {stage}");
        assert_eq!(x.step(&Step::Open(pts(m))), Ok(0), "[{stage}] own");
        assert_eq!(y.step(&Step::Open(pts(m))), Err(EPERM), "[{stage}] another agent's");
        assert_eq!(x.step(&Step::Open(pts(owners))), Err(EPERM), "[{stage}] the owner's");
        assert_eq!(exec(&mut owner, &Step::Open(pts(owners))), Ok(0), "[{stage}] control: the owner opens it");
        highest = m;
    }
    // Churn: the same high numbers freed and made again by X, Y and the outside.
    // Each round both agents and the outside make several ptys, then free
    // them in turn, so many numbers change hands between makers.
    let mut wrong = 0;
    let mut moved = std::collections::BTreeMap::<u32, std::collections::BTreeSet<&str>>::new();
    for round in 0..300 {
        let (maker, other, who) = if round % 2 == 0 { (&x, &y, "x") } else { (&y, &x, "y") };
        let mut made = Vec::new();
        for _ in 0..4 {
            made.push(maker.step(&Step::MakePty).unwrap());
        }
        for n in &made {
            moved.entry(*n).or_default().insert(who);
            if maker.step(&Step::Open(pts(*n))) != Ok(0) || other.step(&Step::Open(pts(*n))) != Err(EPERM) {
                wrong += 1;
            }
        }
        for _ in &made {
            maker.step(&Step::FreeLast).unwrap();
        }
        if round % 3 == 0 {
            for _ in 0..2 {
                let o = exec(&mut owner, &Step::MakePty).unwrap();
                moved.entry(o).or_default().insert("outside");
                if x.step(&Step::Open(pts(o))) != Err(EPERM) || y.step(&Step::Open(pts(o))) != Err(EPERM) {
                    wrong += 1;
                }
            }
            exec(&mut owner, &Step::FreeLast).unwrap();
            exec(&mut owner, &Step::FreeLast).unwrap();
        }
    }
    assert_eq!(wrong, 0, "churn: every own open works and every other open is refused");
    let changed_hands = moved.values().filter(|w| w.len() > 1).count();
    assert!(changed_hands > 2, "churn moved {changed_hands} numbers between makers: more than 2 must (a row that can't show it fails)");
    // Past the tags: raise pty.max and make more ptys than the array holds.
    let max_path = "/proc/sys/kernel/pty/max";
    let old_max = std::fs::read_to_string(max_path).unwrap();
    std::fs::write(max_path, format!("{}", l.rec.num_tags as u64 * 2)).unwrap();
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let before = maps.counters().unwrap().0;
        let mut past = None;
        for _ in 0..(l.rec.num_tags as usize + 64) {
            let n = exec(&mut owner, &Step::MakePty).expect("a pty past the tags");
            if n >= l.rec.num_tags {
                past = Some(n);
                break;
            }
        }
        let _ = past.expect("a number past the tags");
        let n = x.step(&Step::MakePty).expect("X's pty past the tags");
        assert!(n >= l.rec.num_tags);
        assert_eq!(x.step(&Step::Open(pts(n))), Err(EPERM), "a number past the tags is refused, even to its maker");
        assert!(maps.counters().unwrap().0 > before, "counted");
        let h = RealBadge.health(&l.ctx).unwrap();
        assert!(fault(&l.rec, &h).is_some(), "T-C10: the next check turns the checks off");
    }));
    std::fs::write(max_path, old_max.trim()).unwrap();
    drop(owner);
    x.end();
    y.end();
    maps.unenrol(sa.id).unwrap();
    maps.unenrol(sb.id).unwrap();
    if let Err(e) = res {
        std::panic::resume_unwind(e);
    }
}

/// T-K7: an outside caller is never refused; its connects into an
/// enrolled scope are counted. T-K12: an unenrolled scope is untouched.
#[test]
#[ignore]
fn badge_root_outside_callers_are_counted_never_refused() {
    let l = Loaded1::new();
    let maps = l.maps();
    let s = Scope::new(&l.ctx, "in");
    maps.enrol(s.id, A).unwrap();
    let x = s.actor();
    let xs = tmp_sock("x");
    x.step(&Step::Listen('s', xs.clone())).unwrap();
    let before = maps.counters().unwrap().2;
    let mut out = Held::default();
    for _ in 0..3 {
        assert_eq!(exec(&mut out, &Step::Reach('s', xs.clone())), Ok(0), "the outside into X's listener");
    }
    assert_eq!(maps.counters().unwrap().2, before + 3, "counted");
    // An unenrolled scope (a session started before the load): untouched.
    let u = Scope::new(&l.ctx, "unenrolled");
    let z = u.actor();
    let os = tmp_sock("o");
    exec(&mut out, &Step::Listen('s', os.clone())).unwrap();
    assert_eq!(z.step(&Step::Reach('s', os.clone())), Ok(0), "T-K12: its connects are untouched");
    let d = tmp_sock("od");
    exec(&mut out, &Step::Listen('d', d.clone())).unwrap();
    assert_eq!(z.step(&Step::Reach('d', d.clone())), Ok(0), "T-K12: its datagrams too");
    // X itself, to the outside socket: refused (the control for the above).
    assert_eq!(x.step(&Step::Reach('s', os.clone())), Err(ECONNREFUSED));
    x.end();
    z.end();
    maps.unenrol(s.id).unwrap();
    for p in [xs, os, d] {
        let _ = std::fs::remove_file(p);
    }
}

/// What the socket block allows, the checks allow: an enrolled session
/// reaches sockets its own processes bound in its temp folder (stream and
/// datagram) and its hook socket once listed for its agent; nothing is
/// counted as a disagreement. Control: an unlisted outside socket is
/// refused.
#[test]
#[ignore]
fn badge_root_a_session_reaches_its_own_temp_sockets_and_its_hook() {
    let l = Loaded1::new();
    let maps = l.maps();
    let s = Scope::new(&l.ctx, "tmp");
    maps.enrol(s.id, A).unwrap();
    let x = s.actor();
    let child = s.actor();
    let tmp = format!("/tmp/k2b-roottest-{}-tmpdir", std::process::id());
    std::fs::create_dir_all(&tmp).unwrap();
    let (st, dg) = (format!("{tmp}/s.sock"), format!("{tmp}/d.sock"));
    child.step(&Step::Listen('s', st.clone())).unwrap();
    child.step(&Step::Listen('d', dg.clone())).unwrap();
    let before = maps.counters().unwrap();
    assert_eq!(x.step(&Step::Reach('s', st.clone())), Ok(0), "its own child's stream socket in its temp folder");
    assert_eq!(x.step(&Step::Reach('d', dg.clone())), Ok(0), "its own child's datagram socket in its temp folder");
    // The hook socket: bound by the daemon (outside), listed for the agent.
    let mut out = Held::default();
    let hook = tmp_sock("hook");
    exec(&mut out, &Step::Listen('s', hook.clone())).unwrap();
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(&hook).unwrap();
    let key = k2_root_proto::agent_badge::sock_key(A, k2_root_proto::agent_badge::kernel_dev(m.dev()).unwrap(), m.ino());
    maps.allow(&key).unwrap();
    assert_eq!(x.step(&Step::Reach('s', hook.clone())), Ok(0), "its listed hook socket");
    assert_eq!(maps.counters().unwrap().1, before.1, "no disagreement counted");
    // Control: an outside socket not listed.
    let other = tmp_sock("other");
    exec(&mut out, &Step::Listen('s', other.clone())).unwrap();
    assert_eq!(x.step(&Step::Reach('s', other.clone())), Err(ECONNREFUSED), "an unlisted outside socket");
    x.end();
    child.end();
    maps.unallow(&key).unwrap();
    maps.unenrol(s.id).unwrap();
    for p in [hook, other] {
        let _ = std::fs::remove_file(p);
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

/// T-C14: a child cgroup of an enrolled scope is judged as the scope;
/// the session's user can't make one in a root-owned scope.
#[test]
#[ignore]
fn badge_root_a_child_cgroup_is_the_scopes() {
    let l = Loaded1::new();
    let maps = l.maps();
    let s = Scope::new(&l.ctx, "parent");
    prog_attach(s.dir.raw(), &badge_sys::dev_prog(&l.ctx).unwrap()).unwrap();
    maps.enrol(s.id, A).unwrap();
    // The session's user can't make a child (root's 0755 folder).
    // SAFETY: fork; the child only calls setuid, mkdirat and _exit.
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        let c = CString::new("kid").unwrap();
        // SAFETY: as above.
        unsafe {
            if libc::setgid(65534) != 0 || libc::setuid(65534) != 0 {
                libc::_exit(2);
            }
            let r = libc::mkdirat(s.dir.raw(), c.as_ptr(), 0o755);
            libc::_exit(if r < 0 && *libc::__errno_location() == libc::EACCES { 0 } else { 1 });
        }
    }
    let mut st = 0;
    // SAFETY: reaping our child.
    unsafe { libc::waitpid(pid, &mut st, 0) };
    assert_eq!(libc::WEXITSTATUS(st), 0, "the session's user is refused a child cgroup");
    // A child root makes (no internal processes: the scope stays empty).
    s.dir.mkdir(OsStr::new("kid"), 0o755).unwrap();
    let kid = s.dir.sub(OsStr::new("kid")).unwrap();
    let c = CString::new("cgroup.procs").unwrap();
    // SAFETY: opening a file beneath an open directory.
    let fd = unsafe { libc::openat(kid.raw(), c.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC) };
    assert!(fd >= 0);
    // SAFETY: a fresh descriptor.
    let x = Actor::spawn(&unsafe { OwnedFd::from_raw_fd(fd) }).unwrap();
    let n = x.step(&Step::MakePty).unwrap();
    assert_eq!(maps.tag(n).unwrap(), A, "a pty made in the child is tagged for the scope's agent");
    assert_eq!(x.step(&Step::Open(pts(n))), Ok(0));
    let mut out = Held::default();
    let os = tmp_sock("kid");
    exec(&mut out, &Step::Listen('s', os.clone())).unwrap();
    assert_eq!(x.step(&Step::Reach('s', os.clone())), Err(ECONNREFUSED), "the child's connect is judged as the scope's");
    x.end();
    drop(kid);
    let cc = CString::new("kid").unwrap();
    // SAFETY: removing the empty child cgroup.
    unsafe { libc::unlinkat(s.dir.raw(), cc.as_ptr(), libc::AT_REMOVEDIR) };
    maps.unenrol(s.id).unwrap();
    let _ = std::fs::remove_file(os);
}

/// T-C11: a private devpts instance's numbers never touch the host's tags.
#[test]
#[ignore]
fn badge_root_a_private_devpts_never_tags_host_numbers() {
    let l = Loaded1::new();
    let maps = l.maps();
    // Sentinels on the low numbers a new private instance hands out.
    for n in 0..4 {
        maps.set_tag(n, 99).unwrap();
    }
    // SAFETY: fork; the child unshares its mounts, mounts a new devpts
    // instance on a fresh folder and makes and frees ptys there.
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        // SAFETY: raw calls only, then _exit.
        unsafe {
            if libc::unshare(libc::CLONE_NEWNS) != 0 {
                libc::_exit(2);
            }
            let root = CString::new("/").unwrap();
            libc::mount(std::ptr::null(), root.as_ptr(), std::ptr::null(), libc::MS_REC | libc::MS_PRIVATE, std::ptr::null());
            let dir = CString::new(format!("/run/k2b-roottest-devpts-{}", std::process::id())).unwrap();
            libc::mkdir(dir.as_ptr(), 0o700);
            let ty = CString::new("devpts").unwrap();
            let opts = CString::new("newinstance,ptmxmode=0666").unwrap();
            if libc::mount(ty.as_ptr(), dir.as_ptr(), ty.as_ptr(), 0, opts.as_ptr().cast()) != 0 {
                libc::_exit(3);
            }
            let ptmx = CString::new(format!("/run/k2b-roottest-devpts-{}/ptmx", std::process::id())).unwrap();
            for _ in 0..3 {
                let fd = libc::open(ptmx.as_ptr(), libc::O_RDWR | libc::O_NOCTTY);
                if fd < 0 {
                    libc::_exit(4);
                }
                libc::close(fd);
            }
            libc::_exit(0);
        }
    }
    let mut st = 0;
    // SAFETY: reaping our child.
    unsafe { libc::waitpid(pid, &mut st, 0) };
    assert_eq!(libc::WEXITSTATUS(st), 0, "the private devpts child");
    std::thread::sleep(std::time::Duration::from_millis(300));
    let _ = std::fs::remove_dir(format!("/run/k2b-roottest-devpts-{pid}"));
    for n in 0..4 {
        assert_eq!(maps.tag(n).unwrap(), 99, "host number {n}: not tagged or cleared by a private instance");
        maps.set_tag(n, 0).unwrap();
    }
}

/// T-C11 (placement): a session whose fd 0 is a pty of a
/// private devpts reads as no host pty, so root never tags it.
#[test]
#[ignore]
fn badge_root_placement_sees_a_private_devpts_pty_as_no_terminal() {
    let ctx = root_ctx();
    let (go_r, go_w) = {
        let mut p = [0; 2];
        // SAFETY: a pipe into a two-int array.
        assert_eq!(unsafe { libc::pipe(p.as_mut_ptr()) }, 0);
        (p[0], p[1])
    };
    // SAFETY: fork; the child mounts a private devpts, puts one of its
    // ptys on fd 0, says so and waits to be killed.
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        // SAFETY: raw calls only, then _exit.
        unsafe {
            if libc::unshare(libc::CLONE_NEWNS) != 0 {
                libc::_exit(2);
            }
            let root = CString::new("/").unwrap();
            libc::mount(std::ptr::null(), root.as_ptr(), std::ptr::null(), libc::MS_REC | libc::MS_PRIVATE, std::ptr::null());
            let dir = CString::new(format!("/run/k2b-roottest-devpts-{}", libc::getpid())).unwrap();
            libc::mkdir(dir.as_ptr(), 0o700);
            let ty = CString::new("devpts").unwrap();
            let opts = CString::new("newinstance,ptmxmode=0666").unwrap();
            if libc::mount(ty.as_ptr(), dir.as_ptr(), ty.as_ptr(), 0, opts.as_ptr().cast()) != 0 {
                libc::_exit(3);
            }
            let ptmx = CString::new(format!("/run/k2b-roottest-devpts-{}/ptmx", libc::getpid())).unwrap();
            let m = libc::open(ptmx.as_ptr(), libc::O_RDWR | libc::O_NOCTTY);
            let mut unlock: libc::c_int = 0;
            libc::ioctl(m, libc::TIOCSPTLCK, &mut unlock as *mut libc::c_int);
            let s = libc::ioctl(m, libc::TIOCGPTPEER, libc::O_RDWR | libc::O_NOCTTY);
            if m < 0 || s < 0 || libc::dup2(s, 0) < 0 {
                libc::_exit(4);
            }
            libc::write(go_w, b"r".as_ptr().cast(), 1);
            libc::pause();
            libc::_exit(0);
        }
    }
    let mut b = [0u8; 1];
    // SAFETY: reading one byte from our pipe.
    assert_eq!(unsafe { libc::read(go_r, b.as_mut_ptr().cast(), 1) }, 1, "the child set up its private pty");
    let fd0 = RealBadge.fd0(&ctx, pid as u32).expect("the child's fd 0");
    let host = RealBadge.host_pts_dev(&ctx).expect("the host devpts");
    // SAFETY: our child.
    unsafe {
        libc::kill(pid, libc::SIGKILL);
        let mut st = 0;
        libc::waitpid(pid, &mut st, 0);
        libc::close(go_r);
        libc::close(go_w);
    }
    let _ = std::fs::remove_dir(format!("/run/k2b-roottest-devpts-{pid}"));
    let (major, _) = crate::agents_scope::dev_numbers(fd0.rdev);
    assert!(fd0.is_char && major == 136, "a pty slave");
    assert_ne!(fd0.dev, host, "of another devpts instance: placement answers no terminal and opens nothing");
}

/// The socket hook's recursion misses after 2,000,000 calls
/// (expected 0; any other number is logged and fails).
#[test]
#[ignore]
fn badge_root_no_recursion_misses_after_two_million_calls() {
    let l = Loaded1::new();
    let mut out = Held::default();
    let os = tmp_sock("rec");
    exec(&mut out, &Step::Listen('d', os.clone())).unwrap();
    let fd = new_socket('d').unwrap();
    // Non-blocking: once the receiver's queue is full each send fails at
    // once (the hook still runs first).
    // SAFETY: fcntl on our own descriptor.
    assert_eq!(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) }, 0);
    for _ in 0..2_000_000u32 {
        let _ = crate::badge_selftest::exec(&mut Held::default(), &Step::ReachWithFd('d', fd.as_raw_fd(), os.clone()));
    }
    let h = RealBadge.health(&l.ctx).unwrap();
    let line = format!("recursion misses after 2,000,000 datagram sends: {:?}\n", h.misses);
    std::fs::write(artifacts().join("recursion-misses.txt"), &line).unwrap();
    eprint!("{line}");
    assert!(h.misses.values().all(|n| *n == 0), "{line}");
    let _ = std::fs::remove_file(os);
}

/// T-S4: a load that fails part-way leaves nothing: no pin, no program.
#[test]
#[ignore]
fn badge_root_a_failed_load_leaves_nothing() {
    let ctx = root_ctx();
    let good = RealBadge.preflight(&ctx).unwrap();
    // A socket hook pointed at a function that isn't a security hook: the
    // kernel refuses the return-replacing load after the maps and the
    // first programs are made.
    let mut bad = good.clone();
    let not_hook = good.attach_ids["k2b_pty_new"];
    bad.attach_ids.insert("k2b_unix_conn".into(), not_hook);
    let e = RealBadge.load(&ctx, &bad).expect_err("refused");
    assert!(!RealBadge.pinned(&ctx), "{e:?}: nothing pinned");
    assert_eq!(loaded_k2b(), 0, "{e:?}: no program left");
    // No tag array: the map can't be made.
    let mut none = good.clone();
    none.num_tags = 0;
    let e = RealBadge.load(&ctx, &none).expect_err("refused");
    assert!(!RealBadge.pinned(&ctx) && loaded_k2b() == 0, "{e:?}");
    // A patch value out of range.
    let mut wide = good;
    wide.values.offsets.insert(k2_root_proto::agent_badge::asm::Field::InodeIno, 0x1_0000);
    let e = RealBadge.load(&ctx, &wide).expect_err("refused");
    assert_eq!(e.reason, k2_root_proto::agent_badge::Reason::PatchTable);
    assert!(!RealBadge.pinned(&ctx) && loaded_k2b() == 0);
}

/// For review: each program loaded alone with the full
/// verifier log, and its translated dump (nothing attached).
#[test]
#[ignore]
fn badge_root_artifacts_verifier_logs() {
    let ctx = root_ctx();
    let plan = RealBadge.preflight(&ctx).unwrap();
    let dir = artifacts();
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    std::fs::write(dir.join("kernel.txt"), &kernel).unwrap();
    let maps: Vec<OwnedFd> = vec![
        badge_sys::map_create(1, 8, k2_root_proto::agent_badge::progs::SCOPE_AGENT_VALUE_SIZE, 16, 1 << 7, "k2b_t_scope").unwrap(),
        badge_sys::map_create(2, 4, 4, plan.num_tags, 0, "k2b_t_tags").unwrap(),
        badge_sys::map_create(1, 16, 4, 16, 1 << 7, "k2b_t_allow").unwrap(),
        badge_sys::map_create(2, 4, k2_root_proto::agent_badge::progs::HEALTH_VALUE_SIZE, 1, 0, "k2b_t_health").unwrap(),
    ];
    let mut values = plan.values.clone();
    for (m, fd) in k2_root_proto::agent_badge::asm::MapRef::ALL.iter().zip(&maps) {
        values.maps.insert(*m, fd.as_raw_fd());
    }
    for (name, _) in objects::OBJECTS {
        let bytes = badge_sys::patched(name, &values).unwrap();
        let t = TRACING.iter().find(|t| t.0 == name);
        let (ty, at, id) = match t {
            Some((_, _, _, fmod)) => (26, if *fmod { 26 } else { 24 }, plan.attach_ids[name]),
            None => (15, 6, 0),
        };
        let (fd, log) = badge_sys::prog_load(ty, at, id, &bytes, name, 2).unwrap_or_else(|(e, log)| panic!("{name}: {e}\n{log}"));
        std::fs::write(dir.join(format!("{name}.verifier.log")), log).unwrap();
        let info = badge_sys::prog_info(&fd, true).unwrap();
        std::fs::write(dir.join(format!("{name}.xlated.bin")), &info.xlated).unwrap();
        std::fs::write(dir.join(format!("{name}.patched.bin")), &bytes).unwrap();
    }
}

/// The badge never breaks a session, on the kernel: a scope that keeps
/// k2b_dev with no entry refuses the session's own terminal (why every
/// un-enrol path either keeps the entry or unloads); with the entry kept
/// it opens, and after an unload instead it opens too.
#[test]
#[ignore]
fn badge_root_an_entry_removed_under_k2b_dev_refuses_the_own_terminal_an_unload_does_not() {
    let l = Loaded1::new();
    let maps = l.maps();
    let mut out = Held::default();
    let own = exec(&mut out, &Step::MakePty).unwrap();
    let s = Scope::new(&l.ctx, "entry");
    prog_attach(s.dir.raw(), &badge_sys::dev_prog(&l.ctx).unwrap()).unwrap();
    maps.enrol(s.id, A).unwrap();
    maps.set_tag(own, A).unwrap();
    let x = s.actor();
    assert_eq!(x.step(&Step::Open(pts(own))), Ok(0), "enrolled, the entry kept: own pty opens");
    // The entry removed, k2b_dev left on the scope (what each path now avoids).
    maps.unenrol(s.id).unwrap();
    assert_eq!(x.step(&Step::Open(pts(own))), Err(EPERM), "no entry under k2b_dev: own pty refused");
    // The paths unload instead: the own pty opens again.
    drop(maps);
    let u = RealBadge.unload(&l.ctx, std::slice::from_ref(&l.rec.dev_tag));
    assert!(u.errors.is_empty() && u.left == 0, "{u:?}");
    assert_eq!(x.step(&Step::Open(pts(own))), Ok(0), "after the unload: own pty opens");
    x.end();
    drop((s, out));
    std::mem::forget(l); // already unloaded
}

/// Saves the helper's record and the marker, and puts them back on drop
/// (these rows drive the verbs on the box's own record).
struct RecordKept {
    state: Option<Vec<u8>>,
    marker: bool,
}

impl RecordKept {
    fn new() -> Self {
        let state = std::fs::read(k2_root_proto::agent_badge::STATE_FILE).ok();
        let marker = std::path::Path::new(k2_root_proto::agent_badge::MARKER).exists();
        if !marker {
            std::fs::write(k2_root_proto::agent_badge::MARKER, b"").unwrap();
        }
        RecordKept { state, marker }
    }
}

impl Drop for RecordKept {
    fn drop(&mut self) {
        let ctx = root_ctx();
        let _ = RealBadge.unload(&ctx, &crate::agents_badge::read_state(&ctx).dev_tags);
        match &self.state {
            Some(b) => {
                let _ = std::fs::write(k2_root_proto::agent_badge::STATE_FILE, b);
            }
            None => {
                let _ = std::fs::remove_file(k2_root_proto::agent_badge::STATE_FILE);
            }
        }
        if !self.marker {
            let _ = std::fs::remove_file(k2_root_proto::agent_badge::MARKER);
        }
    }
}

fn badge_verb(ctx: &Ctx, words: &[&str]) -> serde_json::Value {
    let v = k2_root_proto::agent_badge::BadgeVerb::parse(words).expect("a badge verb");
    crate::agents_badge::run(ctx, &v, b"", &crate::caller::identify(ctx, false)).unwrap_or_else(|f| panic!("{words:?}: {}", f.msg))
}

/// After a restart the pins are gone and the record still says loaded:
/// status says not loaded, and the next load loads again (no "already").
/// Simulated by removing the pins; a k2b_dev copy left on a scope by the
/// lost load is detached by the reload's walk.
#[test]
#[ignore]
fn badge_root_lost_pins_with_a_record_of_a_load_load_again() {
    let ctx = root_ctx();
    let _kept = RecordKept::new();
    assert!(!RealBadge.pinned(&ctx), "{PIN_DIR} is already there: unload first");
    assert_eq!(badge_verb(&ctx, &["enable"])["on"], true);
    let v = badge_verb(&ctx, &["load"]);
    assert_eq!(v["loaded"], true, "{v}");
    let s = Scope::new(&ctx, "lost");
    prog_attach(s.dir.raw(), &badge_sys::dev_prog(&ctx).unwrap()).unwrap();
    // The pins go (as at a restart); the record stays.
    for e in std::fs::read_dir(PIN_DIR).unwrap() {
        std::fs::remove_file(e.unwrap().path()).unwrap();
    }
    std::fs::remove_dir(PIN_DIR).unwrap();
    assert!(crate::agents_badge::read_state(&ctx).loaded.is_some(), "the record still says loaded");
    assert_eq!(badge_verb(&ctx, &["status"])["loaded"], false, "status reads the pins");
    let v = badge_verb(&ctx, &["load"]);
    assert_eq!(v["loaded"], true, "loaded again: {v}");
    assert!(v.get("already").is_none(), "{v}");
    assert!(RealBadge.pinned(&ctx));
    let names: Vec<String> = prog_query(s.dir.raw()).unwrap().into_iter().map(|id| badge_sys::prog_info(&badge_sys::prog_by_id(id).unwrap(), false).unwrap().name).collect();
    assert!(names.is_empty(), "the lost load's copy was detached: {names:?}");
    assert_eq!(loaded_k2b(), 5, "five programs, the new load's");
    drop(s);
}

/// The load-time test's names are this run's: another process holding the
/// fixed names an earlier build used never stops a load.
#[test]
#[ignore]
fn badge_root_held_selftest_names_never_stop_a_load() {
    let mut held = Vec::new();
    for kind in ['s', 'd'] {
        for n in 0..64 {
            let name = format!("k2b-selftest-load-{kind}-{n}");
            let ty = if kind == 's' { libc::SOCK_STREAM } else { libc::SOCK_DGRAM };
            // SAFETY: a fresh socket.
            let fd = unsafe { libc::socket(libc::AF_UNIX, ty | libc::SOCK_CLOEXEC, 0) };
            assert!(fd >= 0, "socket: {}", std::io::Error::last_os_error());
            // SAFETY: a fresh descriptor.
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            // SAFETY: zeroed is a valid sockaddr_un.
            let mut sa: libc::sockaddr_un = unsafe { std::mem::zeroed() };
            sa.sun_family = libc::AF_UNIX as libc::sa_family_t;
            for (i, c) in name.bytes().enumerate() {
                sa.sun_path[i + 1] = c as libc::c_char;
            }
            let len = (std::mem::size_of::<libc::sa_family_t>() + 1 + name.len()) as libc::socklen_t;
            // SAFETY: a valid address of `len` bytes on our own socket.
            let r = unsafe { libc::bind(fd.as_raw_fd(), (&sa as *const libc::sockaddr_un).cast(), len) };
            assert_eq!(r, 0, "bind {name}: {}", std::io::Error::last_os_error());
            held.push(fd);
        }
    }
    let l = Loaded1::new();
    assert_eq!(loaded_k2b(), 5, "loaded with the old names held");
    drop(l);
    drop(held);
}

// Record mode (protocol 26) on the kernel, same guards.
#[path = "badge_root_record_tests.rs"]
mod record;
