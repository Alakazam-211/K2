//! The kernel checks on a real kernel: root only, for the isolation box
//! (`bpf()` is refused in compute jobs). Every test is `#[ignore]` and
//! fails loudly when not root or when the agent slices aren't set up:
//!
//!   sudo -E cargo test -p k2-root-helper --lib badge_root -- --ignored --test-threads=1
//!
//! `K2B_ARTIFACTS=<dir>` (default `/tmp/k2b-artifacts`) receives the
//! translated dump and verifier log of each program, the patch values and
//! the object pins, for the second reviewer.
//!
//! The tests load the checks for the whole box while they run and unload
//! them on every path (a guard), then check nothing of ours is left.

use std::ffi::{CString, OsStr, OsString};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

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
    // An extra copy on a scope, not tracked anywhere: the walk finds it.
    let s = Scope::new(&l.ctx, "copy");
    let dev = badge_sys::dev_prog(&l.ctx).unwrap();
    prog_attach(s.dir.raw(), &dev).unwrap();
    drop(dev);
    let u = RealBadge.unload(&l.ctx, std::slice::from_ref(&l.rec.dev_tag));
    assert!(u.detached >= 1 && u.errors.is_empty() && u.left == 0, "{u:?}");
    assert!(prog_query(s.dir.raw()).unwrap().is_empty(), "no copy left on the scope");
    assert!(!std::path::Path::new(PIN_DIR).exists());
    drop(s);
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
    maps.set_tag(own, A).unwrap();
    assert_eq!(x.step(&Step::Open(pts(own))), Ok(0), "T-A1 control: the same pty, tagged, opens");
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
    let mut wrong = 0;
    for round in 0..300 {
        let (maker, other) = if round % 2 == 0 { (&x, &y) } else { (&y, &x) };
        let n = maker.step(&Step::MakePty).unwrap();
        if maker.step(&Step::Open(pts(n))) != Ok(0) || other.step(&Step::Open(pts(n))) != Err(EPERM) {
            wrong += 1;
        }
        maker.step(&Step::FreeLast).unwrap();
        if round % 3 == 0 {
            let o = exec(&mut owner, &Step::MakePty).unwrap();
            if x.step(&Step::Open(pts(o))) != Err(EPERM) {
                wrong += 1;
            }
            exec(&mut owner, &Step::FreeLast).unwrap();
        }
    }
    assert_eq!(wrong, 0, "churn: every own open works and every other open is refused");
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

/// For the second reviewer: each program loaded alone with the full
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
        badge_sys::map_create(1, 8, 4, 16, 1 << 7, "k2b_t_scope").unwrap(),
        badge_sys::map_create(2, 4, 4, plan.num_tags, 0, "k2b_t_tags").unwrap(),
        badge_sys::map_create(1, 16, 4, 16, 1 << 7, "k2b_t_allow").unwrap(),
        badge_sys::map_create(2, 4, 24, 1, 0, "k2b_t_health").unwrap(),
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
