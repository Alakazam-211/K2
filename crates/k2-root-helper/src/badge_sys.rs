//! The kernel checks on a real kernel (Linux): the `bpf()` calls behind
//! [`crate::agents_badge::Badge`]. Raw syscalls, as for the terminal
//! device rule; no library.
//!
//! Load order: check the kernel, check each object's pin, patch, make the
//! maps, load the five programs, attach the two pty taggers and the two
//! socket hooks, pin everything under `/sys/fs/bpf/k2`, run the load-time
//! test. Unload order: every `k2b_dev` copy under the agent slices, the
//! socket hooks, the taggers, the program and map pins, the folder. Any
//! failure during a load runs the unload, so nothing is left.

use std::collections::BTreeMap;
use std::ffi::{CString, OsStr};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;

use k2_root_proto::agent_badge::asm::{Field, MapRef};
use k2_root_proto::agent_badge::btf::Btf;
use k2_root_proto::agent_badge::objects::{self, decode, patch, Values};
use k2_root_proto::agent_badge::{self as badge, kernel_dev, progs, Reason, BPFFS, BPFFS_MAGIC, CGROUP2_MAGIC, PIN_DEV_PROG, PIN_DIR, PIN_LINKS, PIN_MAPS, TRACING};
use k2_root_proto::agent_scope::Kind;

use crate::agents_badge::{Badge, Fd0, Health, HeldTty, Loaded, Off, Plan, Unloaded};
use crate::ctx::Ctx;
use crate::fsx::Dir;

// ── bpf() ───────────────────────────────────────────────────────────────

const MAP_CREATE: libc::c_long = 0;
const MAP_LOOKUP_ELEM: libc::c_long = 1;
const MAP_UPDATE_ELEM: libc::c_long = 2;
const MAP_DELETE_ELEM: libc::c_long = 3;
const MAP_GET_NEXT_KEY: libc::c_long = 4;
const PROG_LOAD: libc::c_long = 5;
const OBJ_PIN: libc::c_long = 6;
const OBJ_GET: libc::c_long = 7;
const PROG_ATTACH: libc::c_long = 8;
const PROG_DETACH: libc::c_long = 9;
const PROG_GET_NEXT_ID: libc::c_long = 11;
const PROG_GET_FD_BY_ID: libc::c_long = 13;
const OBJ_GET_INFO_BY_FD: libc::c_long = 15;
const PROG_QUERY: libc::c_long = 16;
const RAW_TRACEPOINT_OPEN: libc::c_long = 17;

const MAP_TYPE_HASH: u32 = 1;
const MAP_TYPE_ARRAY: u32 = 2;
const F_RDONLY_PROG: u32 = 1 << 7;
const PROG_TYPE_CGROUP_DEVICE: u32 = 15;
const PROG_TYPE_TRACING: u32 = 26;
const ATTACH_CGROUP_DEVICE: u32 = 6;
const ATTACH_TRACE_FENTRY: u32 = 24;
const ATTACH_MODIFY_RETURN: u32 = 26;
const F_ALLOW_MULTI: u32 = 2;
/// `ENOTSUPP` (kernel-internal, seen by user space as 524): no trampolines.
const ENOTSUPP: i32 = 524;
const DEVPTS_MAGIC: i64 = 0x1cd1;

type Attr = [u8; 160];

fn put32(a: &mut Attr, off: usize, v: u32) {
    a[off..off + 4].copy_from_slice(&v.to_le_bytes());
}
fn put64(a: &mut Attr, off: usize, v: u64) {
    a[off..off + 8].copy_from_slice(&v.to_le_bytes());
}
fn get32(a: &Attr, off: usize) -> u32 {
    u32::from_le_bytes(a[off..off + 4].try_into().expect("4 bytes"))
}

fn bpf(cmd: libc::c_long, a: &mut Attr) -> Result<libc::c_long, std::io::Error> {
    // SAFETY: a zeroed, sized `union bpf_attr` the kernel reads (and writes
    // back for queries); every pointer in it outlives the call.
    let r = unsafe { libc::syscall(libc::SYS_bpf, cmd, a.as_mut_ptr(), a.len() as u32) };
    if r < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(r)
    }
}

fn fd_of(r: libc::c_long) -> OwnedFd {
    // SAFETY: the kernel just returned this descriptor.
    unsafe { OwnedFd::from_raw_fd(r as RawFd) }
}

fn name16(a: &mut Attr, off: usize, name: &str) {
    let b = name.as_bytes();
    let n = b.len().min(15);
    a[off..off + n].copy_from_slice(&b[..n]);
}

pub fn map_create(ty: u32, key: u32, value: u32, max: u32, flags: u32, name: &str) -> Result<OwnedFd, String> {
    let mut a = [0u8; 160];
    put32(&mut a, 0, ty);
    put32(&mut a, 4, key);
    put32(&mut a, 8, value);
    put32(&mut a, 12, max);
    put32(&mut a, 16, flags);
    name16(&mut a, 28, name);
    bpf(MAP_CREATE, &mut a).map(fd_of).map_err(|e| format!("map {name}: {e}"))
}

pub fn map_update(map: &OwnedFd, key: &[u8], value: &[u8]) -> Result<(), std::io::Error> {
    let mut a = [0u8; 160];
    put32(&mut a, 0, map.as_raw_fd() as u32);
    put64(&mut a, 8, key.as_ptr() as u64);
    put64(&mut a, 16, value.as_ptr() as u64);
    bpf(MAP_UPDATE_ELEM, &mut a).map(drop)
}

pub fn map_lookup(map: &OwnedFd, key: &[u8], value: &mut [u8]) -> Result<bool, std::io::Error> {
    let mut a = [0u8; 160];
    put32(&mut a, 0, map.as_raw_fd() as u32);
    put64(&mut a, 8, key.as_ptr() as u64);
    put64(&mut a, 16, value.as_mut_ptr() as u64);
    match bpf(MAP_LOOKUP_ELEM, &mut a) {
        Ok(_) => Ok(true),
        Err(e) if e.raw_os_error() == Some(libc::ENOENT) => Ok(false),
        Err(e) => Err(e),
    }
}

pub fn map_delete(map: &OwnedFd, key: &[u8]) -> Result<(), std::io::Error> {
    let mut a = [0u8; 160];
    put32(&mut a, 0, map.as_raw_fd() as u32);
    put64(&mut a, 8, key.as_ptr() as u64);
    match bpf(MAP_DELETE_ELEM, &mut a) {
        Ok(_) => Ok(()),
        Err(e) if e.raw_os_error() == Some(libc::ENOENT) => Ok(()),
        Err(e) => Err(e),
    }
}

/// Every key of a hash map (bounded by `max`).
fn map_keys(map: &OwnedFd, key_size: usize, max: usize) -> Result<Vec<Vec<u8>>, std::io::Error> {
    let mut out = Vec::new();
    let mut cur: Option<Vec<u8>> = None;
    let mut next = vec![0u8; key_size];
    while out.len() < max {
        let mut a = [0u8; 160];
        put32(&mut a, 0, map.as_raw_fd() as u32);
        put64(&mut a, 8, cur.as_ref().map_or(0, |k| k.as_ptr() as u64));
        put64(&mut a, 16, next.as_mut_ptr() as u64);
        match bpf(MAP_GET_NEXT_KEY, &mut a) {
            Ok(_) => {
                out.push(next.clone());
                cur = Some(next.clone());
            }
            Err(e) if e.raw_os_error() == Some(libc::ENOENT) => break,
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

/// Load a program; the verifier's log comes back on a refusal.
pub fn prog_load(ty: u32, attach: u32, btf_id: u32, insns: &[u8], name: &str, log_level: u32) -> Result<(OwnedFd, String), (std::io::Error, String)> {
    let license = CString::new(badge::LICENSE).expect("a fixed string");
    let mut log = vec![0u8; 1 << 20];
    let mut a = [0u8; 160];
    put32(&mut a, 0, ty);
    put32(&mut a, 4, (insns.len() / 8) as u32);
    put64(&mut a, 8, insns.as_ptr() as u64);
    put64(&mut a, 16, license.as_ptr() as u64);
    // A log buffer only with a log level (the kernel refuses one without).
    if log_level > 0 {
        put32(&mut a, 24, log_level);
        put32(&mut a, 28, log.len() as u32);
        put64(&mut a, 32, log.as_mut_ptr() as u64);
    }
    name16(&mut a, 48, name);
    put32(&mut a, 68, attach);
    put32(&mut a, 108, btf_id);
    let r = bpf(PROG_LOAD, &mut a);
    let n = log.iter().position(|b| *b == 0).unwrap_or(log.len());
    let text = String::from_utf8_lossy(&log[..n]).into_owned();
    match r {
        Ok(fd) => Ok((fd_of(fd), text)),
        Err(e) => Err((e, text)),
    }
}

fn raw_tp_open(prog: &OwnedFd) -> Result<OwnedFd, std::io::Error> {
    let mut a = [0u8; 160];
    put32(&mut a, 8, prog.as_raw_fd() as u32);
    bpf(RAW_TRACEPOINT_OPEN, &mut a).map(fd_of)
}

fn cpath(p: &std::path::Path) -> Result<CString, String> {
    CString::new(p.as_os_str().as_bytes()).map_err(|_| "a path with a NUL".to_string())
}

fn obj_pin(fd: &OwnedFd, p: &std::path::Path) -> Result<(), String> {
    let c = cpath(p)?;
    let mut a = [0u8; 160];
    put64(&mut a, 0, c.as_ptr() as u64);
    put32(&mut a, 8, fd.as_raw_fd() as u32);
    bpf(OBJ_PIN, &mut a).map(drop).map_err(|e| format!("pin {}: {e}", p.display()))
}

fn obj_get(p: &std::path::Path) -> Result<OwnedFd, std::io::Error> {
    let c = cpath(p).map_err(std::io::Error::other)?;
    let mut a = [0u8; 160];
    put64(&mut a, 0, c.as_ptr() as u64);
    bpf(OBJ_GET, &mut a).map(fd_of)
}

pub fn prog_attach(cgroup: RawFd, prog: &OwnedFd) -> Result<(), std::io::Error> {
    let mut a = [0u8; 160];
    put32(&mut a, 0, cgroup as u32);
    put32(&mut a, 4, prog.as_raw_fd() as u32);
    put32(&mut a, 8, ATTACH_CGROUP_DEVICE);
    put32(&mut a, 12, F_ALLOW_MULTI);
    bpf(PROG_ATTACH, &mut a).map(drop)
}

pub fn prog_detach(cgroup: RawFd, prog: &OwnedFd) -> Result<(), std::io::Error> {
    let mut a = [0u8; 160];
    put32(&mut a, 0, cgroup as u32);
    put32(&mut a, 4, prog.as_raw_fd() as u32);
    put32(&mut a, 8, ATTACH_CGROUP_DEVICE);
    bpf(PROG_DETACH, &mut a).map(drop)
}

/// The device programs attached to this cgroup itself (not inherited).
pub fn prog_query(cgroup: RawFd) -> Result<Vec<u32>, std::io::Error> {
    let mut ids = vec![0u32; 64];
    let mut a = [0u8; 160];
    put32(&mut a, 0, cgroup as u32);
    put32(&mut a, 4, ATTACH_CGROUP_DEVICE);
    put64(&mut a, 16, ids.as_mut_ptr() as u64);
    put32(&mut a, 24, ids.len() as u32);
    bpf(PROG_QUERY, &mut a)?;
    let n = get32(&a, 24) as usize;
    ids.truncate(n.min(64));
    Ok(ids)
}

pub fn prog_by_id(id: u32) -> Result<OwnedFd, std::io::Error> {
    let mut a = [0u8; 160];
    put32(&mut a, 0, id);
    bpf(PROG_GET_FD_BY_ID, &mut a).map(fd_of)
}

fn next_prog_id(after: u32) -> Option<u32> {
    let mut a = [0u8; 160];
    put32(&mut a, 0, after);
    bpf(PROG_GET_NEXT_ID, &mut a).ok().map(|_| get32(&a, 4))
}

/// `struct bpf_prog_info`, the parts used here.
#[derive(Clone, Debug, Default)]
pub struct ProgInfo {
    pub id: u32,
    pub tag: [u8; 8],
    pub name: String,
    pub recursion_misses: u64,
    /// The kernel's translated instructions, when asked for.
    pub xlated: Vec<u8>,
}

pub fn prog_info(fd: &OwnedFd, want_xlated: bool) -> Result<ProgInfo, std::io::Error> {
    let mut info = [0u8; 232];
    let mut xl = vec![0u8; if want_xlated { 1 << 16 } else { 0 }];
    if want_xlated {
        info[20..24].copy_from_slice(&(xl.len() as u32).to_le_bytes());
        info[32..40].copy_from_slice(&(xl.as_mut_ptr() as u64).to_le_bytes());
    }
    let mut a = [0u8; 160];
    put32(&mut a, 0, fd.as_raw_fd() as u32);
    put32(&mut a, 4, info.len() as u32);
    put64(&mut a, 8, info.as_mut_ptr() as u64);
    bpf(OBJ_GET_INFO_BY_FD, &mut a)?;
    let name_raw = &info[64..80];
    let end = name_raw.iter().position(|b| *b == 0).unwrap_or(16);
    let xlen = u32::from_le_bytes(info[20..24].try_into().expect("4")) as usize;
    xl.truncate(xlen.min(xl.len()));
    Ok(ProgInfo {
        id: u32::from_le_bytes(info[4..8].try_into().expect("4")),
        tag: info[8..16].try_into().expect("8"),
        name: String::from_utf8_lossy(&name_raw[..end]).into_owned(),
        recursion_misses: u64::from_le_bytes(info[208..216].try_into().expect("8")),
        xlated: xl,
    })
}

/// (link id, program id) of a link.
fn link_info(fd: &OwnedFd) -> Result<(u32, u32), std::io::Error> {
    let mut info = [0u8; 64];
    let mut a = [0u8; 160];
    put32(&mut a, 0, fd.as_raw_fd() as u32);
    put32(&mut a, 4, info.len() as u32);
    put64(&mut a, 8, info.as_mut_ptr() as u64);
    bpf(OBJ_GET_INFO_BY_FD, &mut a)?;
    Ok((u32::from_le_bytes(info[4..8].try_into().expect("4")), u32::from_le_bytes(info[8..12].try_into().expect("4"))))
}

fn statfs_magic(p: &std::path::Path) -> Option<i64> {
    let c = cpath(p).ok()?;
    // SAFETY: statfs into a zeroed struct for a NUL-terminated path.
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statfs(c.as_ptr(), &mut st) } == 0).then_some(st.f_type as i64)
}

fn stat_follow(p: &std::path::Path) -> Option<libc::stat> {
    let c = cpath(p).ok()?;
    // SAFETY: stat into a zeroed struct for a NUL-terminated path.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    (unsafe { libc::stat(c.as_ptr(), &mut st) } == 0).then_some(st)
}

fn read_u64(ctx: &Ctx, abs: &str) -> Option<u64> {
    std::fs::read_to_string(ctx.p(abs)).ok()?.trim().parse().ok()
}

// ── the pins ────────────────────────────────────────────────────────────

fn pin(ctx: &Ctx, name: &str) -> std::path::PathBuf {
    ctx.p(&format!("{PIN_DIR}/{name}"))
}

fn open_map(ctx: &Ctx, m: MapRef) -> Result<OwnedFd, String> {
    let name = PIN_MAPS.iter().find(|(x, _)| *x == m).expect("a pinned map").1;
    obj_get(&pin(ctx, name)).map_err(|e| format!("{name}: {e}"))
}

/// The open maps of a load (for the load-time test and the root tests).
pub struct Maps {
    pub scope_agent: OwnedFd,
    pub num_tags: OwnedFd,
    pub allow_sock: OwnedFd,
    pub health: OwnedFd,
}

impl Maps {
    pub fn open(ctx: &Ctx) -> Result<Maps, String> {
        Ok(Maps {
            scope_agent: open_map(ctx, MapRef::ScopeAgent)?,
            num_tags: open_map(ctx, MapRef::NumTags)?,
            allow_sock: open_map(ctx, MapRef::AllowSock)?,
            health: open_map(ctx, MapRef::Health)?,
        })
    }

    /// (past end, disagreements, inbound).
    pub fn counters(&self) -> Result<(u64, u64, u64), std::io::Error> {
        let mut v = [0u8; progs::HEALTH_VALUE_SIZE as usize];
        if !map_lookup(&self.health, &0u32.to_le_bytes(), &mut v)? {
            return Err(std::io::Error::other("no counters"));
        }
        let at = |o: i16| u64::from_le_bytes(v[o as usize..o as usize + 8].try_into().expect("8"));
        Ok((at(progs::COUNT_PAST_END), at(progs::COUNT_DISAGREE), at(progs::COUNT_INBOUND)))
    }

    /// Protocol 26: the record counters (unix connect, unix send, pty open,
    /// device).
    pub fn recorded(&self) -> Result<[u64; 4], std::io::Error> {
        let mut v = [0u8; progs::HEALTH_VALUE_SIZE as usize];
        if !map_lookup(&self.health, &0u32.to_le_bytes(), &mut v)? {
            return Err(std::io::Error::other("no counters"));
        }
        let at = |o: i16| u64::from_le_bytes(v[o as usize..o as usize + 8].try_into().expect("8"));
        Ok([at(progs::COUNT_REC_UNIX_CONN), at(progs::COUNT_REC_UNIX_SEND), at(progs::COUNT_REC_PTY_OPEN), at(progs::COUNT_REC_DEV)])
    }

    pub fn set_tag(&self, n: u32, agent: u32) -> Result<(), std::io::Error> {
        map_update(&self.num_tags, &n.to_le_bytes(), &agent.to_le_bytes())
    }

    pub fn tag(&self, n: u32) -> Result<u32, std::io::Error> {
        let mut v = [0u8; 4];
        map_lookup(&self.num_tags, &n.to_le_bytes(), &mut v)?;
        Ok(u32::from_le_bytes(v))
    }

    /// An enforcing scope (flags 0).
    pub fn enrol(&self, scope: u64, agent: u32) -> Result<(), std::io::Error> {
        self.enrol_with(scope, agent, 0)
    }

    /// `SCOPE_AGENT[scope] = (agent, flags)` (protocol 26: the record flag).
    pub fn enrol_with(&self, scope: u64, agent: u32, flags: u32) -> Result<(), std::io::Error> {
        map_update(&self.scope_agent, &scope.to_le_bytes(), &badge::scope_value(agent, flags))
    }

    pub fn unenrol(&self, scope: u64) -> Result<(), std::io::Error> {
        map_delete(&self.scope_agent, &scope.to_le_bytes())
    }

    pub fn allow(&self, key: &[u8; 16]) -> Result<(), std::io::Error> {
        map_update(&self.allow_sock, key, &1u32.to_le_bytes())
    }

    pub fn unallow(&self, key: &[u8; 16]) -> Result<(), std::io::Error> {
        map_delete(&self.allow_sock, key)
    }
}

/// The pinned `k2b_dev` program.
pub fn dev_prog(ctx: &Ctx) -> Result<OwnedFd, String> {
    obj_get(&pin(ctx, PIN_DEV_PROG)).map_err(|e| format!("{PIN_DEV_PROG}: {e}"))
}

// ── the real kernel ─────────────────────────────────────────────────────

pub struct RealBadge;

/// The scope level: the fenced slice's depth below the cgroup root, plus one.
pub fn scope_level() -> u32 {
    k2_root_proto::agent_scope::slice_cgroup(Kind::Fenced).trim_matches('/').split('/').count() as u32 + 1
}

/// A kernel function that exists only as a compiler copy (`name.isra.0`,
/// `name.constprop.0`, …) in `/proc/kallsyms`.
fn only_clone(ctx: &Ctx, func: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(ctx.p("/proc/kallsyms")) else { return false };
    let mut exact = false;
    let mut clone = false;
    for l in text.lines() {
        let Some(sym) = l.split_whitespace().nth(2) else { continue };
        if sym == func {
            exact = true;
        } else if sym.strip_prefix(func).is_some_and(|rest| rest.starts_with('.')) {
            clone = true;
        }
    }
    clone && !exact
}

/// Check and resolve everything a load needs.
pub fn plan(ctx: &Ctx, btf_bytes: Option<Vec<u8>>) -> Result<Plan, Off> {
    if !matches!(std::env::consts::ARCH, "x86_64" | "aarch64") {
        return Err(Off::new(Reason::NoTrampolines, std::env::consts::ARCH));
    }
    match read_u64(ctx, "/proc/sys/kernel/unprivileged_bpf_disabled") {
        Some(1) | Some(2) => {}
        other => return Err(Off::new(Reason::UnprivilegedBpfAllowed, format!("{other:?}"))),
    }
    if statfs_magic(&ctx.p(crate::agents::CGROUP_FS)) != Some(CGROUP2_MAGIC) {
        return Err(Off::new(Reason::CgroupNotV2, ""));
    }
    if statfs_magic(&ctx.p(BPFFS)) != Some(BPFFS_MAGIC) {
        return Err(Off::new(Reason::BpffsMissing, ""));
    }
    if std::fs::read_to_string(ctx.p("/sys/kernel/security/lockdown")).is_ok_and(|l| l.contains("[confidentiality]")) {
        return Err(Off::new(Reason::Lockdown, "confidentiality"));
    }
    let bytes = match btf_bytes {
        Some(b) => b,
        None => std::fs::read(ctx.p("/sys/kernel/btf/vmlinux")).map_err(|e| Off::new(Reason::NoBtf, e.kind().to_string()))?,
    };
    let btf = Btf::parse(&bytes).map_err(|e| Off::new(Reason::NoBtf, e))?;
    let level = scope_level();
    let mut values = Values::default();
    for f in Field::ALL {
        let (s, m) = f.btf_name();
        let off = btf.member(s, m, f.shape()).map_err(|e| Off::new(Reason::FieldMissing, e))?;
        let off = if f == Field::CgroupAncestorAtScopeLevel { off + 8 * level } else { off };
        values.offsets.insert(f, off);
    }
    let mut attach_ids = BTreeMap::new();
    for (obj, func, params, _) in TRACING {
        match btf.func(func) {
            Ok((id, n)) if n == params => {
                attach_ids.insert(obj.to_string(), id);
            }
            Ok((_, n)) => return Err(Off::new(Reason::AttachPointMissing, format!("{func} takes {n} arguments here, not {params}"))),
            Err(e) if only_clone(ctx, func) => return Err(Off::new(Reason::AttachPointOnlyClone, e)),
            Err(e) => return Err(Off::new(Reason::AttachPointMissing, e)),
        }
    }
    let pts = ctx.p("/dev/pts");
    if statfs_magic(&pts) != Some(DEVPTS_MAGIC) {
        return Err(Off::new(Reason::FieldMissing, "/dev/pts is not a devpts"));
    }
    let host = stat_follow(&pts).and_then(|st| kernel_dev(st.st_dev as u64)).ok_or_else(|| Off::new(Reason::FieldMissing, "/dev/pts can't be read"))?;
    values.consts.insert(k2_root_proto::agent_badge::asm::Const::ScopeLevel, level);
    values.consts.insert(k2_root_proto::agent_badge::asm::Const::HostPtsDev, host);
    let max = read_u64(ctx, "/proc/sys/kernel/pty/max").unwrap_or(4096);
    let reserve = read_u64(ctx, "/proc/sys/kernel/pty/reserve").unwrap_or(1024);
    let num_tags = max.saturating_add(reserve);
    if num_tags > badge::MAX_NUM_TAGS as u64 {
        return Err(Off::new(Reason::PtyMaxTooLarge, num_tags.to_string()));
    }
    Ok(Plan { values, attach_ids, num_tags: num_tags as u32, scope_level: level })
}

/// An object, checked against its pin and patched for this kernel.
pub fn patched(name: &str, v: &Values) -> Result<Vec<u8>, Off> {
    use sha2::Digest;
    let bytes = objects::object_bytes(name).ok_or_else(|| Off::new(Reason::HashMismatch, format!("{name} isn't embedded")))?;
    let got: String = sha2::Sha256::digest(bytes).iter().map(|x| format!("{x:02x}")).collect();
    // A test build for the fallback row: no pin ever matches.
    let got = if cfg!(feature = "badge-test-bad-pin") { format!("{got}-test-build") } else { got };
    if objects::sha256_of(name) != Some(got.as_str()) {
        return Err(Off::new(Reason::HashMismatch, name.to_string()));
    }
    let o = decode(bytes).map_err(|e| Off::new(Reason::HashMismatch, e))?;
    if o.name != name {
        return Err(Off::new(Reason::HashMismatch, format!("{name} holds {}", o.name)));
    }
    let insns = patch(&o, v).map_err(|e| Off::new(Reason::PatchTable, format!("{name}: {e}")))?;
    Ok(insns.iter().flat_map(|i| i.to_bytes()).collect())
}

/// The maps, loaded programs and links of a load in progress.
struct Building {
    maps: Vec<(MapRef, OwnedFd)>,
    progs: Vec<(String, OwnedFd)>,
    links: Vec<(String, OwnedFd)>,
}

fn create_maps(num_tags: u32) -> Result<Vec<(MapRef, OwnedFd)>, Off> {
    let f = |r: Result<OwnedFd, String>| r.map_err(|e| Off::new(Reason::VerifierRefused, e));
    Ok(vec![
        (MapRef::ScopeAgent, f(map_create(MAP_TYPE_HASH, 8, progs::SCOPE_AGENT_VALUE_SIZE, badge::SCOPE_AGENT_MAX, F_RDONLY_PROG, "k2b_scope"))?),
        (MapRef::NumTags, f(map_create(MAP_TYPE_ARRAY, 4, 4, num_tags, 0, "k2b_tags"))?),
        (MapRef::AllowSock, f(map_create(MAP_TYPE_HASH, 16, 4, badge::ALLOW_SOCK_MAX, F_RDONLY_PROG, "k2b_allow"))?),
        (MapRef::Health, f(map_create(MAP_TYPE_ARRAY, 4, progs::HEALTH_VALUE_SIZE, 1, 0, "k2b_health"))?),
    ])
}

/// Steps 1-4 of a load: maps, programs, links, pins (no test yet).
fn build(ctx: &Ctx, plan: &Plan) -> Result<Building, Off> {
    let maps = create_maps(plan.num_tags)?;
    let mut values = plan.values.clone();
    for (m, fd) in &maps {
        values.maps.insert(*m, fd.as_raw_fd());
    }
    let mut b = Building { maps, progs: Vec::new(), links: Vec::new() };
    for (name, _) in objects::OBJECTS {
        let insns = patched(name, &values)?;
        let tracing = TRACING.iter().find(|t| t.0 == name);
        let (ty, attach, btf_id) = match tracing {
            Some((_, _, _, fmod)) => (PROG_TYPE_TRACING, if *fmod { ATTACH_MODIFY_RETURN } else { ATTACH_TRACE_FENTRY }, plan.attach_ids[name]),
            None => (PROG_TYPE_CGROUP_DEVICE, ATTACH_CGROUP_DEVICE, 0),
        };
        let fd = match prog_load(ty, attach, btf_id, &insns, name, 1) {
            Ok((fd, _)) => fd,
            Err((e, log)) => {
                let tail: String = log.lines().rev().take(8).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" | ");
                let r = match (tracing, e.raw_os_error()) {
                    (Some((_, _, _, true)), Some(libc::EINVAL)) if log.contains("modify return") || log.is_empty() => Reason::FmodRetRefused,
                    (Some(_), Some(ENOTSUPP)) => Reason::NoTrampolines,
                    (_, Some(libc::EPERM)) if tracing.is_some() => Reason::Lockdown,
                    _ => Reason::VerifierRefused,
                };
                return Err(Off::new(r, format!("{name}: {e}: {tail}")));
            }
        };
        b.progs.push((name.to_string(), fd));
    }
    // Pin the maps and k2b_dev before anything runs: the folder made
    // beneath the BPF filesystem without following a link, root's 0700.
    let bpffs = ctx.dir(BPFFS).map_err(|e| Off::new(Reason::BpffsMissing, format!("{BPFFS}: {e}")))?;
    bpffs.mkdir(OsStr::new("k2"), 0o700).map_err(|e| Off::new(Reason::BpffsMissing, format!("{PIN_DIR}: {e}")))?;
    bpffs.sub(OsStr::new("k2")).and_then(|d| d.fchmod(0o700)).map_err(|e| Off::new(Reason::BpffsMissing, format!("{PIN_DIR}: {e}")))?;
    for (m, fd) in &b.maps {
        let name = PIN_MAPS.iter().find(|(x, _)| x == m).expect("a pinned map").1;
        obj_pin(fd, &pin(ctx, name)).map_err(|e| Off::new(Reason::BpffsMissing, e))?;
    }
    let dev = &b.progs.iter().find(|(n, _)| n.as_str() == "k2b_dev").expect("k2b_dev").1;
    obj_pin(dev, &pin(ctx, PIN_DEV_PROG)).map_err(|e| Off::new(Reason::BpffsMissing, e))?;
    // Attach the taggers, then the socket hooks; pin each link.
    for (obj, pin_name) in PIN_LINKS {
        let prog = &b.progs.iter().find(|(n, _)| n.as_str() == obj).expect("a tracing program").1;
        let link = raw_tp_open(prog).map_err(|e| {
            let r = if e.raw_os_error() == Some(ENOTSUPP) { Reason::NoTrampolines } else { Reason::AttachFailed };
            Off::new(r, format!("{obj}: {e}"))
        })?;
        obj_pin(&link, &pin(ctx, pin_name)).map_err(|e| Off::new(Reason::BpffsMissing, e))?;
        b.links.push((obj.to_string(), link));
    }
    Ok(b)
}

fn record(b: &Building, num_tags: u32) -> Result<Loaded, Off> {
    let mut l = Loaded { num_tags, ..Loaded::default() };
    for (name, link) in &b.links {
        let (lid, pid) = link_info(link).map_err(|e| Off::new(Reason::TaggerFault, format!("{name}: {e}")))?;
        l.links.insert(name.clone(), (lid, pid));
    }
    for (name, fd) in &b.progs {
        let info = prog_info(fd, false).map_err(|e| Off::new(Reason::TaggerFault, format!("{name}: {e}")))?;
        if name.as_str() == "k2b_dev" {
            l.dev_tag = info.tag.iter().map(|x| format!("{x:02x}")).collect();
        } else {
            l.misses.insert(name.clone(), info.recursion_misses);
        }
    }
    Ok(l)
}

impl Badge for RealBadge {
    fn preflight(&self, ctx: &Ctx) -> Result<Plan, Off> {
        plan(ctx, None)
    }

    fn load(&self, ctx: &Ctx, plan: &Plan) -> Result<Loaded, Off> {
        // A leftover folder (an earlier load that never unloaded) goes first.
        if self.pinned(ctx) {
            let _ = self.unload(ctx, &[]);
        }
        let res = (|| {
            let b = build(ctx, plan)?;
            let mut l = record(&b, plan.num_tags)?;
            let maps = Maps::open(ctx).map_err(|e| Off::new(Reason::BpffsMissing, e))?;
            let dev = dev_prog(ctx).map_err(|e| Off::new(Reason::BpffsMissing, e))?;
            crate::badge_selftest::run(ctx, &maps, &dev).map_err(|e| Off::new(Reason::LoadTimeTestFailed, e))?;
            l.baseline = maps.counters().map_err(|e| Off::new(Reason::TaggerFault, e.to_string()))?;
            l.test_passed_at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            // `b` (every descriptor) closes here; the pins hold the objects.
            drop(b);
            Ok(l)
        })();
        if res.is_err() {
            // While k2b_dev is still pinned, the unload reads its tag from the pin.
            let _ = self.unload(ctx, &[]);
        }
        res
    }

    fn unload(&self, ctx: &Ctx, tags: &[String]) -> Unloaded {
        let mut u = Unloaded::default();
        let mut tags: Vec<String> = tags.to_vec();
        if let Ok(fd) = dev_prog(ctx) {
            if let Ok(i) = prog_info(&fd, false) {
                let t: String = i.tag.iter().map(|x| format!("{x:02x}")).collect();
                if !tags.contains(&t) {
                    tags.push(t);
                }
            }
        }
        // 1. Every program named k2b_dev on a cgroup under the agent slices,
        // whatever its tag (each reported); load-time test scopes.
        let top_rel = format!("/{}", k2_root_proto::agent_scope::TOP_SLICE);
        if let Ok(d) = ctx.dir(&format!("{}{top_rel}", crate::agents::CGROUP_FS)) {
            walk_detach(&d, &top_rel, 0, &tags, &mut u);
        }
        let fenced = format!("{}{}", crate::agents::CGROUP_FS, k2_root_proto::agent_scope::slice_cgroup(Kind::Fenced));
        if let Ok(d) = ctx.dir(&fenced) {
            for name in d.entries().unwrap_or_default() {
                if name.as_bytes().starts_with(badge::SELFTEST_PREFIX.as_bytes()) {
                    match crate::badge_selftest::remove_scope(ctx, &d, &name) {
                        Ok(()) => u.test_scopes += 1,
                        Err(e) => u.errors.push(e),
                    }
                }
            }
        }
        // 2-4. Socket hooks, taggers, then the program and map pins.
        let order = ["link_unix_conn", "link_unix_send", "link_pty_new", "link_pty_kill", PIN_DEV_PROG, "scope_agent", "num_tags", "allow_sock", "health"];
        for name in order {
            let p = pin(ctx, name);
            match std::fs::remove_file(&p) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => u.errors.push(format!("unpin {name}: {e}")),
            }
        }
        // 5. The folder (with anything else left in it).
        if let Ok(bpffs) = ctx.dir(BPFFS) {
            if let Err(e) = bpffs.remove_tree(OsStr::new("k2")) {
                u.errors.push(format!("remove {PIN_DIR}: {e}"));
            }
        }
        // The kernel frees the programs once nothing holds them. Any still
        // loaded after that: look (read only) for k2b_dev on cgroups outside
        // the agent slices, which are never touched, and report them.
        for i in 0..20 {
            u.left = loaded_k2b();
            if u.left == 0 {
                break;
            }
            if i < 19 {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
        if u.left > 0 {
            if let Ok(root) = ctx.dir(crate::agents::CGROUP_FS) {
                let mut seen = 0usize;
                walk_report_outside(&root, "", 0, &tags, &top_rel, &mut seen, &mut u);
            }
            u.left = u.left.saturating_sub(u.outside);
        }
        u
    }

    fn pinned(&self, ctx: &Ctx) -> bool {
        std::fs::symlink_metadata(ctx.p(PIN_DIR)).is_ok()
    }

    fn health(&self, ctx: &Ctx) -> Result<Health, Off> {
        let maps = Maps::open(ctx).map_err(|e| Off::new(Reason::TaggerFault, e))?;
        let mut h = Health {
            counters: maps.counters().map_err(|e| Off::new(Reason::TaggerFault, e.to_string()))?,
            recorded: maps.recorded().map_err(|e| Off::new(Reason::TaggerFault, e.to_string()))?,
            ..Health::default()
        };
        for (obj, pin_name) in PIN_LINKS {
            let Ok(link) = obj_get(&pin(ctx, pin_name)) else { continue };
            let (lid, pid) = link_info(&link).map_err(|e| Off::new(Reason::TaggerFault, format!("{obj}: {e}")))?;
            h.links.insert(obj.to_string(), (lid, pid));
            let prog = prog_by_id(pid).map_err(|e| Off::new(Reason::TaggerFault, format!("{obj}: {e}")))?;
            let info = prog_info(&prog, false).map_err(|e| Off::new(Reason::TaggerFault, format!("{obj}: {e}")))?;
            h.misses.insert(obj.to_string(), info.recursion_misses);
        }
        let keys = map_keys(&maps.scope_agent, 8, badge::SCOPE_AGENT_MAX as usize).map_err(|e| Off::new(Reason::TaggerFault, e.to_string()))?;
        h.scopes = keys.iter().map(|k| u64::from_le_bytes(k[..8].try_into().expect("8"))).collect();
        Ok(h)
    }

    fn fd0(&self, ctx: &Ctx, pid: u32) -> Option<Fd0> {
        let st = stat_follow(&ctx.p(&format!("/proc/{pid}/fd/0")))?;
        Some(Fd0 { is_char: st.st_mode & libc::S_IFMT == libc::S_IFCHR, rdev: st.st_rdev, dev: st.st_dev, ino: st.st_ino })
    }

    fn host_pts_dev(&self, ctx: &Ctx) -> Option<u64> {
        let pts = ctx.p("/dev/pts");
        (statfs_magic(&pts) == Some(DEVPTS_MAGIC)).then_some(())?;
        stat_follow(&pts).map(|st| st.st_dev)
    }

    fn open_fd0(&self, ctx: &Ctx, pid: u32) -> Result<Box<dyn HeldTty>, String> {
        let c = cpath(&ctx.p(&format!("/proc/{pid}/fd/0")))?;
        // SAFETY: a NUL-terminated path; no O_CREAT, so no mode.
        let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        // SAFETY: a fresh descriptor.
        Ok(Box::new(Tty(unsafe { OwnedFd::from_raw_fd(fd) })))
    }

    fn enrol(&self, ctx: &Ctx, cgroup: &Dir, scope: u64, agent: u32, flags: u32, pty: Option<u32>) -> Result<(), String> {
        let maps = Maps::open(ctx)?;
        let full = |e: std::io::Error| if matches!(e.raw_os_error(), Some(libc::E2BIG) | Some(libc::ENOMEM)) { format!("scope_agent full: {e}") } else { e.to_string() };
        maps.enrol_with(scope, agent, flags).map_err(full)?;
        if let Some(n) = pty {
            maps.set_tag(n, agent).map_err(|e| format!("the pty's tag: {e}"))?;
        }
        let dev = dev_prog(ctx)?;
        prog_attach(cgroup.raw(), &dev).map_err(|e| format!("attaching k2b_dev: {e}"))
    }

    fn detach_dev(&self, _ctx: &Ctx, cgroup: &Dir) -> Result<u64, String> {
        // Unlike the unload's walk, a listing that fails is an error: the
        // caller drops the scope's entry only once its program is off.
        let ids = prog_query(cgroup.raw()).map_err(|e| format!("listing the scope's device programs: {e}"))?;
        let mut n = 0;
        for id in ids {
            // One that can't be opened can't be told apart or detached: an
            // error, so the caller keeps the scope's entry.
            let fd = match prog_by_id(id) {
                Ok(fd) => fd,
                // Freed between the listing and the open: already off.
                Err(e) if e.raw_os_error() == Some(libc::ENOENT) => continue,
                Err(e) => return Err(format!("device program {id}: {e}")),
            };
            let info = prog_info(&fd, false).map_err(|e| format!("device program {id}: {e}"))?;
            if info.name == "k2b_dev" {
                prog_detach(cgroup.raw(), &fd).map_err(|e| format!("detach k2b_dev {id}: {e}"))?;
                n += 1;
            }
        }
        Ok(n)
    }

    fn unenrol(&self, ctx: &Ctx, scope: u64, pty: Option<u32>) {
        if let Ok(maps) = Maps::open(ctx) {
            let _ = maps.unenrol(scope);
            if let Some(n) = pty {
                let _ = maps.set_tag(n, 0);
            }
        }
    }

    fn set_allow(&self, ctx: &Ctx, remove: &[[u8; 16]], add: &[[u8; 16]]) -> Result<(), String> {
        let m = open_map(ctx, MapRef::AllowSock)?;
        // Add first, then remove: a failed add leaves the old keys listed.
        // A key already gone counts as removed (map_delete).
        for k in add {
            map_update(&m, k, &1u32.to_le_bytes()).map_err(|e| if matches!(e.raw_os_error(), Some(libc::E2BIG) | Some(libc::ENOMEM)) { format!("allow_sock full: {e}") } else { e.to_string() })?;
        }
        for k in remove {
            map_delete(&m, k).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn home_of(&self, user: &str) -> Option<String> {
        let c = CString::new(user).ok()?;
        let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
        let mut buf = vec![0 as libc::c_char; 16 * 1024];
        let mut out: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: valid buffers; `out` points at `pw` on success.
        let r = unsafe { libc::getpwnam_r(c.as_ptr(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) };
        if r != 0 || out.is_null() || pw.pw_dir.is_null() {
            return None;
        }
        // SAFETY: pw_dir points into `buf`, NUL-terminated.
        Some(unsafe { std::ffi::CStr::from_ptr(pw.pw_dir) }.to_string_lossy().into_owned())
    }

    fn own_terminal_check(&self, _ctx: &Ctx, cgroup: &Dir, pty: u32) -> Result<(), Off> {
        crate::badge_selftest::open_from_inside(cgroup, &format!("/dev/pts/{pty}")).map_err(|e| Off::new(Reason::SessionCheckFailed, format!("the session's own terminal: {e}")))
    }

    fn session_check(&self, ctx: &Ctx) -> Result<(), Off> {
        let maps = Maps::open(ctx).map_err(|e| Off::new(Reason::SessionCheckFailed, e))?;
        crate::badge_selftest::session(ctx, &maps).map_err(|e| Off::new(Reason::SessionCheckFailed, e))
    }

    fn fs_magic(&self, dir: &Dir) -> Option<i64> {
        // SAFETY: fstatfs into a zeroed struct on an open descriptor.
        let mut st: libc::statfs = unsafe { std::mem::zeroed() };
        (unsafe { libc::fstatfs(dir.raw(), &mut st) } == 0).then_some(st.f_type as i64)
    }
}

struct Tty(OwnedFd);

impl HeldTty for Tty {
    fn fstat(&self) -> Fd0 {
        // SAFETY: fstat into a zeroed struct on an open descriptor.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(self.0.as_raw_fd(), &mut st) } != 0 {
            return Fd0 { is_char: false, rdev: 0, dev: 0, ino: 0 };
        }
        Fd0 { is_char: st.st_mode & libc::S_IFMT == libc::S_IFCHR, rdev: st.st_rdev, dev: st.st_dev, ino: st.st_ino }
    }
}

/// `k2b_*` programs loaded now (by name).
pub fn loaded_k2b() -> u64 {
    let mut n = 0;
    let mut id = 0u32;
    for _ in 0..100_000 {
        let Some(next) = next_prog_id(id) else { break };
        id = next;
        if let Ok(fd) = prog_by_id(id) {
            if prog_info(&fd, false).is_ok_and(|i| i.name.starts_with("k2b_")) {
                n += 1;
            }
        }
    }
    n
}

/// Programs named `k2b_dev` attached to the cgroup open at `d` itself:
/// (descriptor, id, tag).
fn dev_copies(d: &Dir) -> Vec<(OwnedFd, u32, String)> {
    let mut out = Vec::new();
    for id in prog_query(d.raw()).unwrap_or_default() {
        let Ok(fd) = prog_by_id(id) else { continue };
        let Ok(info) = prog_info(&fd, false) else { continue };
        if info.name == "k2b_dev" {
            out.push((fd, id, info.tag.iter().map(|x| format!("{x:02x}")).collect()));
        }
    }
    out
}

/// Under the agent slices only: detach every program named `k2b_dev` from
/// `d` and every cgroup below it (no link followed; four levels at most),
/// whatever its tag, and report each. Nothing else is detached.
fn walk_detach(d: &Dir, path: &str, depth: usize, tags: &[String], u: &mut Unloaded) {
    for (fd, id, tag) in dev_copies(d) {
        let known = tags.contains(&tag);
        let res = prog_detach(d.raw(), &fd);
        if let Err(e) = &res {
            u.errors.push(format!("detach k2b_dev {id} from {path}: {e}"));
        } else {
            u.detached += 1;
            if !known {
                u.unknown += 1;
            }
        }
        u.copies.push(crate::agents_badge::DevCopy { prog_id: id, tag, cgroup: path.to_string(), known, inside: true, detached: res.is_ok() });
    }
    if depth >= 4 {
        return;
    }
    for name in d.entries().unwrap_or_default() {
        if let Ok(sub) = d.sub(&name) {
            walk_detach(&sub, &format!("{path}/{}", name.to_string_lossy()), depth + 1, tags, u);
        }
    }
}

/// Read only, outside the agent slices: report programs named `k2b_dev`
/// on any other cgroup (bounded: 8 levels, 20,000 cgroups). Never detaches.
fn walk_report_outside(d: &Dir, path: &str, depth: usize, tags: &[String], skip: &str, seen: &mut usize, u: &mut Unloaded) {
    *seen += 1;
    if *seen > 20_000 || path == skip {
        return;
    }
    for (_, id, tag) in dev_copies(d) {
        u.outside += 1;
        let known = tags.contains(&tag);
        u.copies.push(crate::agents_badge::DevCopy { prog_id: id, tag, cgroup: if path.is_empty() { "/".into() } else { path.to_string() }, known, inside: false, detached: false });
    }
    if depth >= 8 {
        return;
    }
    for name in d.entries().unwrap_or_default() {
        if let Ok(sub) = d.sub(&name) {
            walk_report_outside(&sub, &format!("{path}/{}", name.to_string_lossy()), depth + 1, tags, skip, seen, u);
        }
    }
}

/// For the root tests: a loaded program's translated instructions by name.
pub fn xlated_of(name: &str) -> Result<Vec<u8>, String> {
    let mut id = 0u32;
    while let Some(next) = next_prog_id(id) {
        id = next;
        if let Ok(fd) = prog_by_id(id) {
            if let Ok(i) = prog_info(&fd, true) {
                if i.name == name {
                    return Ok(i.xlated);
                }
            }
        }
    }
    Err(format!("{name} is not loaded"))
}
