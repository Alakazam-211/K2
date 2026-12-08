use std::collections::BTreeSet;

use super::asm::*;
use super::interp::{run, values, World};
use super::objects::{self, decode, encode, patch, PatchError};
use super::progs::{self, UnixHook, COUNT_DISAGREE, COUNT_INBOUND, COUNT_PAST_END, ECONNREFUSED_NEG};
use super::*;

fn objects_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/agent_badge/objects")
}

fn sha256_hex(b: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

/// Not a check: writes the objects and listings from the builder and
/// prints their pins (`cargo test -p k2-root-proto
/// agent_badge::tests::write_committed_objects -- --ignored`), for when a
/// program changes on purpose.
#[test]
#[ignore]
fn write_committed_objects() {
    std::fs::create_dir_all(objects_dir()).unwrap();
    for p in progs::all() {
        let obj = encode(p.name, &p.insns, &p.sites);
        std::fs::write(objects_dir().join(format!("{}.k2bprog", p.name)), &obj).unwrap();
        std::fs::write(objects_dir().join(format!("{}.lst", p.name)), p.listing()).unwrap();
        println!("(\"{}\", \"{}\"),", p.name, sha256_hex(&obj));
    }
}

/// The committed objects are exactly what the builder makes, byte for
/// byte, and hash to the pins the helper checks. (The rebuild-and-compare
/// that CI runs on each architecture.)
#[test]
fn the_committed_objects_are_the_builders_output_and_match_their_pins() {
    let built = progs::all();
    assert_eq!(built.len(), objects::OBJECTS.len());
    for p in &built {
        let want = encode(p.name, &p.insns, &p.sites);
        let got = objects::object_bytes(p.name).unwrap_or_else(|| panic!("{} is embedded", p.name));
        assert!(got == want.as_slice(), "{}: the committed object differs from the builder's output (rebuild with write_committed_objects)", p.name);
        assert_eq!(objects::sha256_of(p.name), Some(sha256_hex(got).as_str()), "{}: the pin", p.name);
        let lst = std::fs::read_to_string(objects_dir().join(format!("{}.lst", p.name))).expect("the committed listing");
        assert_eq!(lst, p.listing(), "{}: the committed listing", p.name);
        assert_eq!(decode(got).expect("decodes"), objects::Object { name: p.name.to_string(), insns: p.insns.clone(), sites: p.sites.clone() });
    }
}

#[test]
fn every_program_is_small_with_a_comment_per_instruction_and_only_the_listed_helpers() {
    let allowed: BTreeSet<i32> = [HELPER_MAP_LOOKUP, HELPER_PROBE_READ_KERNEL, HELPER_CURRENT_ANCESTOR_CGROUP_ID].into();
    for p in progs::all() {
        assert!(p.insns.len() < 200, "{}: {} instructions", p.name, p.insns.len());
        assert!(p.name.len() < 16 && p.name.starts_with("k2b_"));
        assert_eq!(p.comments.len(), p.insns.len());
        assert!(p.comments.iter().all(|c| !c.is_empty()), "{}: every instruction says what it does", p.name);
        for (n, i) in p.insns.iter().enumerate() {
            if i.code == CALL {
                assert!(allowed.contains(&i.imm), "{} at {n}: helper {}", p.name, i.imm);
            }
            let class = i.code & 7;
            if (class == 5 || class == 6) && !matches!(i.code, CALL | EXIT) {
                assert!(i.off >= 0, "{} at {n}: a backward jump", p.name);
            }
        }
    }
    assert_eq!(LICENSE.as_bytes(), b"Dual MIT/GPL");
}

#[test]
fn every_exit_returns_a_value_set_on_its_path() {
    let at0 = |p: &Program| verify::exit_values(&p.insns, 0).unwrap_or_else(|e| panic!("{}: {e}", p.name));
    assert_eq!(at0(&progs::pty_new()), [0].into());
    assert_eq!(at0(&progs::pty_kill()), [0].into());
    assert_eq!(at0(&progs::dev()), [0, 1].into());
    for hook in [UnixHook::StreamConnect, UnixHook::MaySend] {
        let p = progs::unix(hook);
        assert_eq!(at0(&p), [ECONNREFUSED_NEG as i64, 0].into(), "{}", p.name);
    }
}

/// M10 / T-K7's static half: from the branch a caller outside every
/// enrolled scope takes, every reachable exit returns 0, following r0
/// through every path (not a text search).
#[test]
fn the_outside_path_returns_0_on_every_exit() {
    for hook in [UnixHook::StreamConnect, UnixHook::MaySend] {
        let p = progs::unix(hook);
        let entry = progs::unix_outside_entry(&p);
        assert_eq!(verify::exit_values(&p.insns, entry).unwrap(), [0].into(), "{}", p.name);
    }
}

#[test]
fn the_exit_check_catches_a_refusal_and_an_unset_return() {
    let mut a = Asm::new("t");
    let l = a.label();
    a.jmp_k(JEQ_K, R1, 0, l, "x");
    a.mov_k(R0, -111, "refuse");
    a.exit("e");
    a.mark(l);
    a.call(HELPER_MAP_LOOKUP, "r0 = a pointer");
    a.exit("e");
    let p = a.finish();
    assert!(verify::exit_values(&p.insns, 0).unwrap_err().contains("not set on its path"));
    assert_eq!(verify::exit_values(&p.insns, 1).unwrap(), [-111].into());
}

// ── the patch table ─────────────────────────────────────────────────────

/// Offsets for a made-up kernel (each distinct, so a wrong site shows).
const OFFS: [(Field, u32); 14] = [
    (Field::PtsFsInfoSb, 0x40),
    (Field::SuperBlockDev, 0x10),
    (Field::SockCgrpData, 0x2a0),
    (Field::SockCgroupDataCgroup, 0x8),
    (Field::CgroupLevel, 0xc4),
    (Field::CgroupAncestorAtScopeLevel, 0x700 + 8 * 3),
    (Field::CgroupKn, 0x100),
    (Field::KernfsNodeId, 0x60),
    (Field::UnixSockPath, 0x3c0),
    (Field::PathDentry, 0x8),
    (Field::DentryInode, 0x30),
    (Field::InodeIno, 0x40),
    (Field::InodeSb, 0x28),
    (Field::SocketSk, 0x18),
];
const LEVEL: u32 = 3;
const HOST_PTS: u32 = 25; // 0:25

fn patched(p: &Program) -> Vec<Insn> {
    patch(&decode(&encode(p.name, &p.insns, &p.sites)).unwrap(), &values(&OFFS, LEVEL, HOST_PTS)).unwrap_or_else(|e| panic!("{}: {e}", p.name))
}

#[test]
fn every_site_is_checked_before_anything_is_written() {
    let p = progs::unix(UnixHook::StreamConnect);
    let good = decode(&encode(p.name, &p.insns, &p.sites)).unwrap();
    let v = values(&OFFS, LEVEL, HOST_PTS);
    assert!(patch(&good, &v).is_ok());
    // A site's opcode differs from the table.
    let off_site = good.sites.iter().position(|s| matches!(s.patch, Patch::Offset(_))).unwrap();
    let mut o = good.clone();
    o.sites[off_site].code = MOV64_K;
    assert!(matches!(patch(&o, &v), Err(PatchError::Site { .. })));
    // The table points at another instruction.
    let mut o = good.clone();
    o.sites[off_site].at += 1;
    assert!(matches!(patch(&o, &v), Err(PatchError::Site { .. })));
    // An immediate already filled in.
    let mut o = good.clone();
    o.insns[o.sites[off_site].at as usize].imm = 4;
    assert!(matches!(patch(&o, &v), Err(PatchError::Site { .. })));
    // An offset past 16 bits.
    let mut v2 = v.clone();
    v2.offsets.insert(Field::InodeIno, 0x1_0000);
    assert!(matches!(patch(&good, &v2), Err(PatchError::OffsetRange { .. })));
    // Nothing resolved for a site.
    let mut v3 = v.clone();
    v3.offsets.remove(&Field::KernfsNodeId);
    assert!(matches!(patch(&good, &v3), Err(PatchError::Missing(_))));
    // A map load the table doesn't list.
    let map_site = good.sites.iter().position(|s| matches!(s.patch, Patch::Map(_))).unwrap();
    let mut o = good.clone();
    o.sites.remove(map_site);
    assert!(matches!(patch(&o, &v), Err(PatchError::Unlisted { .. })));
    // A value too large for a sign-extended compare.
    let mut v4 = v.clone();
    v4.consts.insert(Const::ScopeLevel, 0x8000_0000);
    assert!(matches!(patch(&good, &v4), Err(PatchError::Site { .. })));
}

#[test]
fn decode_refuses_bad_objects() {
    let p = progs::dev();
    let good = encode(p.name, &p.insns, &p.sites);
    assert!(decode(&good).is_ok());
    for n in 0..good.len() {
        assert!(decode(&good[..n]).is_err(), "truncated at {n}");
    }
    let mut b = good.clone();
    b[0] = b'X';
    assert!(decode(&b).is_err());
    let mut b = good.clone();
    b.push(0);
    assert!(decode(&b).is_err());
    let mut b = good.clone();
    let last = b.len() - 1;
    b[last] = 0xff;
    assert!(decode(&b).is_err(), "an unknown patch kind");
}

// ── what the programs do (on the interpreter) ─────────────────────────

const SLICE1: u64 = 0x11;
const SLICE2: u64 = 0x22;
const SCOPE_A1: u64 = 0xa1;
const SCOPE_A2: u64 = 0xa2;
const SCOPE_B: u64 = 0xb1;
const SCOPE_OUT: u64 = 0xf1;
const AGENT_A: u32 = 16;
const AGENT_B: u32 = 17;

fn world(n_tags: usize) -> World {
    let mut w = World::new(n_tags);
    w.enrol(SCOPE_A1, AGENT_A);
    w.enrol(SCOPE_A2, AGENT_A);
    w.enrol(SCOPE_B, AGENT_B);
    w
}

/// The caller's cgroup path as ids by level: root, the two slices, its
/// scope, then any children.
fn caller(w: &mut World, scope: u64, children: &[u64]) {
    w.ancestors = vec![1, SLICE1, SLICE2, scope];
    w.ancestors.extend_from_slice(children);
}

fn off(f: Field) -> u64 {
    OFFS.iter().find(|(x, _)| *x == f).unwrap().1 as u64
}

/// fentry context for devpts_pty_new / devpts_kill_index on `fsi` with
/// superblock dev `dev`.
fn pty_ctx(w: &mut World, dev: u32, index: u64) {
    let (fsi, sb) = (0x10_000u64, 0x20_000u64);
    w.kput(fsi + off(Field::PtsFsInfoSb), &sb.to_le_bytes());
    w.kput(sb + off(Field::SuperBlockDev), &dev.to_le_bytes());
    w.ctx = [fsi.to_le_bytes(), index.to_le_bytes(), 0u64.to_le_bytes()].concat();
}

#[test]
fn pty_new_tags_the_makers_agent_and_overwrites() {
    let p = patched(&progs::pty_new());
    let mut w = world(2048);
    caller(&mut w, SCOPE_A1, &[]);
    pty_ctx(&mut w, HOST_PTS, 5);
    assert_eq!(run(&p, &mut w), 0);
    assert_eq!(w.tag(5), AGENT_A);
    // The number freed (the clear was missed) and made again by someone
    // outside: overwritten with 0, never left as A's.
    caller(&mut w, SCOPE_OUT, &[]);
    assert_eq!(run(&p, &mut w), 0);
    assert_eq!(w.tag(5), 0);
    // A high number (T-C3): the whole number is the key.
    caller(&mut w, SCOPE_B, &[]);
    for n in [255u64, 256, 1024, 1025, 2047] {
        pty_ctx(&mut w, HOST_PTS, n);
        run(&p, &mut w);
        assert_eq!(w.tag(n as usize), AGENT_B, "/dev/pts/{n}");
    }
    assert_eq!(w.tag(0), 0, "1024 never lands on 0");
}

/// T-C14: a process in a child cgroup of an enrolled scope is the scope's.
#[test]
fn a_child_cgroup_of_a_scope_tags_for_the_scopes_agent() {
    let p = patched(&progs::pty_new());
    let mut w = world(64);
    caller(&mut w, SCOPE_A1, &[0xc1, 0xc2]);
    pty_ctx(&mut w, HOST_PTS, 9);
    run(&p, &mut w);
    assert_eq!(w.tag(9), AGENT_A);
}

/// T-C11 (unit): a private devpts instance never tags or clears the host's
/// number.
#[test]
fn a_private_devpts_never_tags_or_clears_host_numbers() {
    let new = patched(&progs::pty_new());
    let kill = patched(&progs::pty_kill());
    let mut w = world(64);
    w.set_tag(3, AGENT_B);
    caller(&mut w, SCOPE_A1, &[]);
    pty_ctx(&mut w, HOST_PTS + 1, 3);
    assert_eq!(run(&new, &mut w), 0);
    assert_eq!(w.tag(3), AGENT_B, "pty_new on a private instance");
    assert_eq!(run(&kill, &mut w), 0);
    assert_eq!(w.tag(3), AGENT_B, "pty_kill on a private instance");
    // The superblock can't be read: as not the host's.
    w.kmem.clear();
    assert_eq!(run(&kill, &mut w), 0);
    assert_eq!(w.tag(3), AGENT_B);
    // The host's: cleared.
    pty_ctx(&mut w, HOST_PTS, 3);
    assert_eq!(run(&kill, &mut w), 0);
    assert_eq!(w.tag(3), 0);
}

#[test]
fn a_number_past_the_tags_is_counted_and_not_written() {
    let p = patched(&progs::pty_new());
    let mut w = world(16);
    caller(&mut w, SCOPE_A1, &[]);
    pty_ctx(&mut w, HOST_PTS, 16);
    assert_eq!(run(&p, &mut w), 0);
    assert_eq!(w.counter(COUNT_PAST_END), 1);
    let kill = patched(&progs::pty_kill());
    assert_eq!(run(&kill, &mut w), 0, "pty_kill past the end: nothing to clear");
}

fn dev_ctx(w: &mut World, ty: u32, major: u32, minor: u32) {
    let access = 2 | 4; // read | write
    w.ctx = [((access << 16) | ty).to_le_bytes(), major.to_le_bytes(), minor.to_le_bytes()].concat();
}

fn open(p: &[Insn], w: &mut World, major: u32, minor: u32) -> bool {
    dev_ctx(w, 2, major, minor);
    match run(p, w) {
        1 => true,
        0 => false,
        r => panic!("k2b_dev returned {r}"),
    }
}

#[test]
fn dev_opens_a_pty_only_for_the_agent_that_made_it() {
    let p = patched(&progs::dev());
    let mut w = world(1 << 20);
    for (n, a) in [(7u32, AGENT_A), (8, AGENT_B), (300, AGENT_A), (1024, AGENT_A), (1_048_575, AGENT_A)] {
        w.set_tag(n as usize, a);
    }
    // A's opener in its first scope, in its second, and in a child cgroup.
    for (scope, kids) in [(SCOPE_A1, vec![]), (SCOPE_A2, vec![]), (SCOPE_A1, vec![0xc1])] {
        caller(&mut w, scope, &kids);
        assert!(open(&p, &mut w, 136, 7), "own pty");
        assert!(!open(&p, &mut w, 136, 8), "B's pty");
        assert!(!open(&p, &mut w, 136, 9), "an untagged pty (tag 0)");
        assert!(open(&p, &mut w, 136, 300) && open(&p, &mut w, 136, 1024) && open(&p, &mut w, 136, 1_048_575), "own high numbers");
    }
    caller(&mut w, SCOPE_B, &[]);
    assert!(open(&p, &mut w, 136, 8) && !open(&p, &mut w, 136, 7) && !open(&p, &mut w, 136, 300));
}

/// T-C3 with its bites in unit form: numbers at and past 256 and 1,024,
/// where a number read as its low 8 or 10 bits would land on another
/// agent's tag.
#[test]
fn dev_matches_the_whole_pty_number_past_256_and_1024() {
    let p = patched(&progs::dev());
    let mut w = world(4096);
    caller(&mut w, SCOPE_A1, &[]);
    for n in [256u32, 300, 1024, 1300, 2048, 4095] {
        let low: Vec<u32> = [n & 0xff, n & 0x3ff].into_iter().filter(|m| *m != n).collect();
        for (own, other) in [(AGENT_A, AGENT_B), (AGENT_B, AGENT_A)] {
            for m in &low {
                w.set_tag(*m as usize, other);
            }
            w.set_tag(n as usize, own);
            assert_eq!(open(&p, &mut w, 136, n), own == AGENT_A, "/dev/pts/{n} made by {own}");
            for m in &low {
                assert_eq!(open(&p, &mut w, 136, *m), other == AGENT_A, "/dev/pts/{m} made by {other}");
            }
        }
        for m in low.iter().chain([n].iter()) {
            w.set_tag(*m as usize, 0);
        }
    }
    assert!(!open(&p, &mut w, 136, 4096), "past the end of the tags: refused");
    assert!(!open(&p, &mut w, 136, u32::MAX));
}

/// T-C13: 0 never matches; a scope with no entry opens no pty.
#[test]
fn dev_never_matches_tag_0_or_an_unenrolled_scope() {
    let p = patched(&progs::dev());
    let mut w = world(64);
    // Not enrolled: its "agent" would read as 0 if a miss were taken as 0.
    caller(&mut w, SCOPE_OUT, &[]);
    assert!(!open(&p, &mut w, 136, 1), "untagged pty, unenrolled opener");
    w.set_tag(2, AGENT_A);
    assert!(!open(&p, &mut w, 136, 2));
    // An entry of 0 (root never writes one) matches nothing either.
    w.enrol(SCOPE_OUT, 0);
    assert!(!open(&p, &mut w, 136, 1));
    // Above the scope level (the slice itself).
    w.ancestors = vec![1, SLICE1, SLICE2];
    assert!(!open(&p, &mut w, 136, 1) && !open(&p, &mut w, 136, 2));
}

#[test]
fn dev_refuses_the_terminal_majors_and_allows_the_rest() {
    let p = patched(&progs::dev());
    let mut w = world(64);
    caller(&mut w, SCOPE_A1, &[]);
    for (maj, min) in [(4, 0), (4, 64), (5, 1), (7, 0), (2, 0), (3, 0), (204, 64), (229, 0), (137, 0), (143, 255)] {
        assert!(!open(&p, &mut w, maj, min), "char {maj}:{min}");
    }
    for (maj, min) in [(5, 0), (5, 2), (1, 3), (1, 8), (10, 200), (226, 128), (188, 0), (135, 0), (144, 0)] {
        assert!(open(&p, &mut w, maj, min), "char {maj}:{min}");
    }
    // Block devices aren't terminals: major 7 block is loop.
    for maj in [7u32, 4, 136, 229] {
        dev_ctx(&mut w, 1, maj, 0);
        assert_eq!(run(&p, &mut w), 1, "block {maj}:0");
    }
}

/// A Unix peer: its struct sock at `sk`, made in cgroup `scope` (by level
/// 0..=3 ids, ancestors pointers), bound to (dev, ino) or abstract.
struct Peer {
    sk: u64,
}

fn peer(w: &mut World, n: u64, scope_path: &[u64], bound: Option<(u32, u64)>) -> Peer {
    let base = 0x100_0000 * (n + 1);
    let sk = base;
    let cg = base + 0x10_000;
    w.kput(sk + off(Field::SockCgrpData) + off(Field::SockCgroupDataCgroup), &cg.to_le_bytes());
    let level = (scope_path.len() - 1) as u32;
    w.kput(cg + off(Field::CgroupLevel), &level.to_le_bytes());
    // ancestors[i] → a cgroup whose kn->id is scope_path[i].
    let anc_base = off(Field::CgroupAncestorAtScopeLevel) - 8 * LEVEL as u64;
    for (i, id) in scope_path.iter().enumerate() {
        let acg = base + 0x20_000 + 0x1000 * i as u64;
        let kn = base + 0x40_000 + 0x100 * i as u64;
        w.kput(cg + anc_base + 8 * i as u64, &acg.to_le_bytes());
        w.kput(acg + off(Field::CgroupKn), &kn.to_le_bytes());
        w.kput(kn + off(Field::KernfsNodeId), &id.to_le_bytes());
    }
    let dentry = base + 0x60_000;
    let inode = base + 0x61_000;
    let sb = base + 0x62_000;
    match bound {
        Some((dev, ino)) => {
            w.kput(sk + off(Field::UnixSockPath) + off(Field::PathDentry), &dentry.to_le_bytes());
            w.kput(dentry + off(Field::DentryInode), &inode.to_le_bytes());
            w.kput(inode + off(Field::InodeIno), &ino.to_le_bytes());
            w.kput(inode + off(Field::InodeSb), &sb.to_le_bytes());
            w.kput(sb + off(Field::SuperBlockDev), &dev.to_le_bytes());
        }
        None => w.kput(sk + off(Field::UnixSockPath) + off(Field::PathDentry), &0u64.to_le_bytes()),
    }
    Peer { sk }
}

fn connect(p: &[Insn], hook: UnixHook, w: &mut World, peer: &Peer) -> i64 {
    match hook {
        UnixHook::StreamConnect => w.ctx = [0x9000u64.to_le_bytes(), peer.sk.to_le_bytes(), 0u64.to_le_bytes(), 0u64.to_le_bytes()].concat(),
        UnixHook::MaySend => {
            let socket = 0x8000u64 + peer.sk % 0x1000;
            w.kput(socket + off(Field::SocketSk), &peer.sk.to_le_bytes());
            w.ctx = [0x9000u64.to_le_bytes(), socket.to_le_bytes(), 0u64.to_le_bytes()].concat();
        }
    }
    run(p, w)
}

const HOOK_DEV: u32 = (259 << 20) | 3;

#[test]
fn unix_allows_own_scope_own_agent_and_listed_inodes_and_refuses_the_rest() {
    for hook in [UnixHook::StreamConnect, UnixHook::MaySend] {
        let p = patched(&progs::unix(hook));
        let mut w = world(4);
        w.allow_sock(AGENT_A, HOOK_DEV, 777);
        w.allow_sock(AGENT_B, HOOK_DEV, 888);
        let own_scope = peer(&mut w, 0, &[1, SLICE1, SLICE2, SCOPE_A1], None);
        let own_agent = peer(&mut w, 1, &[1, SLICE1, SLICE2, SCOPE_A2, 0xc9], None);
        let other_agent = peer(&mut w, 2, &[1, SLICE1, SLICE2, SCOPE_B], Some((HOOK_DEV, 888)));
        let hook_sock = peer(&mut w, 3, &[1, 0x77], Some((HOOK_DEV, 777)));
        let outside = peer(&mut w, 4, &[1, 0x77], Some((HOOK_DEV, 999)));
        let abstract_out = peer(&mut w, 5, &[1, 0x77], None);
        let same_ino_other_dev = peer(&mut w, 6, &[1, 0x77], Some((HOOK_DEV + 1, 777)));
        caller(&mut w, SCOPE_A1, &[]);
        assert_eq!(connect(&p, hook, &mut w, &own_scope), 0, "{hook:?}: own scope");
        assert_eq!(connect(&p, hook, &mut w, &own_agent), 0, "{hook:?}: own agent (another scope, a child cgroup)");
        assert_eq!(connect(&p, hook, &mut w, &hook_sock), 0, "{hook:?}: listed for A");
        assert_eq!(w.counter(COUNT_DISAGREE), 0);
        for (what, pe) in [("B's socket", &other_agent), ("outside", &outside), ("abstract", &abstract_out), ("another device", &same_ino_other_dev)] {
            assert_eq!(connect(&p, hook, &mut w, pe), ECONNREFUSED_NEG as i64, "{hook:?}: {what}");
        }
        assert_eq!(w.counter(COUNT_DISAGREE), 4, "{hook:?}: each refusal counted");
        assert_eq!(w.counter(COUNT_INBOUND), 0);
        // From a child cgroup of A's scope (T-C14): the same answers.
        caller(&mut w, SCOPE_A1, &[0xc1]);
        assert_eq!(connect(&p, hook, &mut w, &own_scope), 0);
        assert_eq!(connect(&p, hook, &mut w, &outside), ECONNREFUSED_NEG as i64);
    }
}

/// Round 4's caller-keyed rows (unit): the calling task is judged, never
/// the cgroup its own socket was made in. A socket made outside and used
/// from A's scope is refused to an outside peer; a socket made in A and
/// used from outside goes ahead.
#[test]
fn the_caller_is_judged_by_its_task_not_where_its_socket_was_made() {
    let p = patched(&progs::unix(UnixHook::StreamConnect));
    let mut w = world(4);
    let made_outside = peer(&mut w, 0, &[1, 0x77], None);
    let made_in_a = peer(&mut w, 1, &[1, SLICE1, SLICE2, SCOPE_A1], None);
    let outside_peer = peer(&mut w, 2, &[1, 0x77], None);
    let call = |w: &mut World, own: &Peer| {
        w.ctx = [own.sk.to_le_bytes(), outside_peer.sk.to_le_bytes(), 0u64.to_le_bytes(), 0u64.to_le_bytes()].concat();
        run(&p, w)
    };
    caller(&mut w, SCOPE_A1, &[]);
    assert_eq!(call(&mut w, &made_outside), ECONNREFUSED_NEG as i64, "made outside, called from A");
    assert_eq!(call(&mut w, &made_in_a), ECONNREFUSED_NEG as i64, "made in A, called from A");
    caller(&mut w, SCOPE_OUT, &[]);
    assert_eq!(call(&mut w, &made_in_a), 0, "made in A, called from outside");
    assert_eq!(call(&mut w, &made_outside), 0, "all outside");
}

/// T-S17 (unit): the load-time test's agents (ids below 16) are refused
/// like any other but never counted.
#[test]
fn a_load_time_test_agents_refusals_are_not_counted() {
    let p = patched(&progs::unix(UnixHook::StreamConnect));
    let mut w = world(4);
    w.enrol(0x51, SELFTEST_X);
    w.enrol(0x52, SELFTEST_Y);
    let y = peer(&mut w, 0, &[1, SLICE1, SLICE2, 0x52], None);
    caller(&mut w, 0x51, &[]);
    assert_eq!(connect(&p, UnixHook::StreamConnect, &mut w, &y), ECONNREFUSED_NEG as i64);
    assert_eq!(w.counter(COUNT_DISAGREE), 0);
}

/// T-K7 (unit): a caller outside every enrolled scope always gets 0; a
/// connect into an enrolled scope is counted.
#[test]
fn an_outside_caller_is_never_refused_and_connects_into_a_scope_are_counted() {
    for hook in [UnixHook::StreamConnect, UnixHook::MaySend] {
        let p = patched(&progs::unix(hook));
        let mut w = world(4);
        let into_a = peer(&mut w, 0, &[1, SLICE1, SLICE2, SCOPE_A1], None);
        let out = peer(&mut w, 1, &[1, 0x77], None);
        for scope in [SCOPE_OUT, 0] {
            caller(&mut w, scope, &[]);
            assert_eq!(connect(&p, hook, &mut w, &into_a), 0);
            assert_eq!(connect(&p, hook, &mut w, &out), 0);
        }
        // A login process above the scope level.
        w.ancestors = vec![1, 0x30];
        assert_eq!(connect(&p, hook, &mut w, &into_a), 0);
        assert_eq!(w.counter(COUNT_INBOUND), 3, "{hook:?}");
        assert_eq!(w.counter(COUNT_DISAGREE), 0);
    }
}

/// T-C13 (unit) for sockets: an enrolled caller to an unenrolled peer with
/// no entry is refused; an entry of 0 or a missing one never matches.
#[test]
fn unix_never_matches_agent_0() {
    let p = patched(&progs::unix(UnixHook::StreamConnect));
    let mut w = world(4);
    w.enrol(0x61, 0);
    let zero_scope = peer(&mut w, 0, &[1, SLICE1, SLICE2, 0x61], None);
    let unenrolled = peer(&mut w, 1, &[1, SLICE1, SLICE2, 0x62], None);
    caller(&mut w, SCOPE_A1, &[]);
    assert_eq!(connect(&p, UnixHook::StreamConnect, &mut w, &zero_scope), ECONNREFUSED_NEG as i64);
    assert_eq!(connect(&p, UnixHook::StreamConnect, &mut w, &unenrolled), ECONNREFUSED_NEG as i64);
    // A caller whose own entry is 0 is not enrolled: count only.
    caller(&mut w, 0x61, &[]);
    assert_eq!(connect(&p, UnixHook::StreamConnect, &mut w, &unenrolled), 0);
}

/// A peer whose memory can't be read (every read fails): an enrolled
/// caller is refused, an outside one isn't.
#[test]
fn unreadable_peers_are_refused_inside_and_ignored_outside() {
    let p = patched(&progs::unix(UnixHook::StreamConnect));
    let mut w = world(4);
    let ghost = Peer { sk: 0xdead_0000 };
    caller(&mut w, SCOPE_A1, &[]);
    assert_eq!(connect(&p, UnixHook::StreamConnect, &mut w, &ghost), ECONNREFUSED_NEG as i64);
    caller(&mut w, SCOPE_OUT, &[]);
    assert_eq!(connect(&p, UnixHook::StreamConnect, &mut w, &ghost), 0);
    let null = Peer { sk: 0 };
    caller(&mut w, SCOPE_A1, &[]);
    assert_eq!(connect(&p, UnixHook::StreamConnect, &mut w, &null), ECONNREFUSED_NEG as i64);
}

// ── layouts, verbs, reasons ──────────────────────────────────────────

/// glibc's `makedev`.
fn makedev(major: u64, minor: u64) -> u64 {
    ((major & 0xfff) << 8) | (minor & 0xff) | ((minor & !0xff) << 12) | ((major & !0xfff) << 32)
}

/// T-K15 (unit): `st_dev` → the kernel's `dev_t`, on device numbers whose
/// major and minor are both above 255.
#[test]
fn st_dev_converts_to_the_kernels_encoding() {
    assert_eq!(kernel_dev(makedev(259, 3)), Some((259 << 20) | 3));
    assert_eq!(kernel_dev(makedev(300, 70_000)), Some((300 << 20) | 70_000));
    assert_eq!(kernel_dev(makedev(0, 25)), Some(25));
    assert_eq!(kernel_dev(makedev(8, 1)), Some((8 << 20) | 1));
    assert_eq!(kernel_dev(makedev(4096, 0)), None, "a major past 12 bits");
    assert_eq!(kernel_dev(makedev(1, 1 << 20)), None, "a minor past 20 bits");
    assert_ne!(kernel_dev(makedev(300, 70_000)), Some(makedev(300, 70_000) as u32), "the two encodings differ");
}

#[test]
fn the_socket_key_is_16_bytes_fully_written() {
    let k = sock_key(0x0102_0304, 0x0a0b_0c0d, 0x1122_3344_5566_7788);
    assert_eq!(k, [4, 3, 2, 1, 0x0d, 0x0c, 0x0b, 0x0a, 0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11]);
}

#[test]
fn badge_verbs_round_trip_and_refuse_bad_arguments() {
    for v in BadgeVerb::catalog() {
        let t = v.tail();
        let refs: Vec<&str> = t.iter().map(String::as_str).collect();
        assert_eq!(BadgeVerb::parse(&refs), Some(v.clone()), "{t:?}");
        assert_eq!(v.class(), crate::verbs::Class::Daemon);
    }
    for bad in [
        vec!["allow", "ws-1"],
        vec!["allow", "ws-1", "../x"],
        vec!["allow", "ws-1", "a/b"],
        vec!["allow", "ws-1", "s", "/x.sock"],
        vec!["allow", "WS 1", "s"],
        vec!["load", "now"],
        vec!["unload"],
        vec![],
    ] {
        assert_eq!(BadgeVerb::parse(&bad), None, "{bad:?}");
    }
    assert_eq!(allow_paths(b""), Ok(vec![]));
    assert_eq!(allow_paths(b"/srv/a.sock\n/run/b.sock\n"), Ok(vec!["/srv/a.sock".to_string(), "/run/b.sock".to_string()]));
    for bad in [&b"relative.sock\n"[..], b"/a/../b.sock", b"/a//b.sock", b"/a/./b.sock", b"\xff"] {
        assert!(allow_paths(bad).is_err(), "{bad:?}");
    }
    let many: String = (0..=ALLOW_PATHS_MAX).map(|n| format!("/s/{n}.sock\n")).collect();
    assert!(allow_paths(many.as_bytes()).is_err(), "too many paths");
    // Through the verb catalog: stdin is read only for allow.
    use crate::verbs::Verb;
    assert_eq!(Verb::parse(&["agents", "badge", "allow", "ws-1", "s1"]), Ok(Verb::AgentBadge(BadgeVerb::Allow { ws: crate::agent_cgroup::AgentWs::parse("ws-1").unwrap(), sid: "s1".into() })));
    assert_eq!(Verb::AgentBadge(BadgeVerb::Status).stdin_cap(), None);
    assert!(Verb::AgentBadge(BadgeVerb::Allow { ws: crate::agent_cgroup::AgentWs::parse("ws-1").unwrap(), sid: "s1".into() }).stdin_cap().is_some());
    assert_eq!(Verb::AgentBadge(BadgeVerb::Load).namespace(), "agents");
    assert!(!Verb::AgentBadge(BadgeVerb::Status).takes_lock() && Verb::AgentBadge(BadgeVerb::Load).takes_lock());
    assert!(BadgeVerb::Status.reads_only() && !BadgeVerb::Disable.reads_only());
}

#[test]
fn reasons_have_distinct_keys_and_round_trip() {
    let keys: BTreeSet<&str> = Reason::ALL.iter().map(|r| r.key()).collect();
    assert_eq!(keys.len(), Reason::ALL.len());
    for r in Reason::ALL {
        assert_eq!(Reason::from_key(r.key()), Some(r));
        assert!(!r.text().is_empty());
    }
}

#[test]
fn status_serializes_numbers_and_keys_only() {
    let s = Status { available: true, on: true, loaded: false, reason: Some(Reason::NoBtf.key().into()), at: Some(5), ..Status::default() };
    let j = serde_json::to_value(&s).unwrap();
    assert_eq!(j["reason"], "no_btf");
    assert_eq!(j["disagreements"], 0);
    assert!(j.get("unknownCopies").is_none());
    assert_eq!(serde_json::from_value::<Status>(j).unwrap(), s);
}

/// The owner's off is always written (`ownerOff`, so the daemon can tell a
/// helper that records it), and an older answer without it still reads.
#[test]
fn status_always_says_the_owners_off_and_older_answers_still_read() {
    let j = serde_json::to_value(Status::default()).unwrap();
    assert_eq!(j["ownerOff"], false, "{j}");
    let j = serde_json::to_value(Status { owner_off: true, ..Status::default() }).unwrap();
    assert_eq!(j["ownerOff"], true, "{j}");
    let older = serde_json::json!({ "available": true, "on": false, "loaded": false, "enrolled": 0, "disagreements": 0, "inbound": 0, "pastEnd": 0 });
    let s: Status = serde_json::from_value(older).unwrap();
    assert!(!s.owner_off && s.available);
}

/// The scope level the programs take is the agent scopes' depth.
#[test]
fn agent_scopes_sit_at_level_3() {
    use crate::agent_scope::{slice_cgroup, Kind};
    for k in [Kind::Open, Kind::Fenced] {
        let depth = slice_cgroup(k).trim_matches('/').split('/').count() as u32;
        assert_eq!(depth + 1, LEVEL, "{k:?}");
    }
}

#[path = "record_tests.rs"]
mod record;
