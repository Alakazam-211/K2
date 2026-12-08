// SPDX-License-Identifier: MIT OR GPL-2.0
//! The kernel checks' five programs, built instruction by instruction
//! ([`super::asm`]). The built bytes are committed under `objects/` and
//! the root helper loads only those (hash-pinned, [`super::objects`]);
//! this file is their source, and a test rebuilds them and compares.
//!
//! - `k2b_pty_new` (fentry on `devpts_pty_new`): writes the new pty
//!   number's tag: the maker's agent id when the maker runs in an enrolled
//!   scope, else 0. Host devpts only. Never refuses; returns 0.
//! - `k2b_pty_kill` (fentry on `devpts_kill_index`): clears the number's
//!   tag when the pty is freed. Host devpts only. Returns 0.
//! - `k2b_dev` (cgroup device, on each enrolled scope): answers 0 (refuse)
//!   or 1 (allow) for a device open, like the terminal device rule beside
//!   it. A pty slave (136:n) opens only when n's tag is the opener's agent.
//! - `k2b_unix_conn` / `k2b_unix_send` (fmod_ret on
//!   `security_unix_stream_connect` / `security_unix_may_send`): for a
//!   caller in an enrolled scope, a connect or send to a socket of its own
//!   scope, of its own agent, or listed for its agent by inode goes ahead
//!   (0); anything else gets -ECONNREFUSED and the disagreement counter
//!   grows. Every other caller gets 0; it counts connects into a fenced
//!   session from outside its agent.
//!
//! Record mode (protocol 26): a scope whose `SCOPE_AGENT` entry carries
//! [`FLAG_RECORD`] is never refused by `k2b_dev`, `k2b_unix_conn` or
//! `k2b_unix_send`. Where an enforcing scope's caller would be refused,
//! the program adds one to that reason's record counter (`HEALTH`, from
//! [`COUNT_REC_UNIX_CONN`]) and allows. The taggers read only the agent id
//! (the entry's first four bytes), so they tag for record scopes too. A
//! connect from outside into a record scope is not an inbound count (that
//! number stays about fenced sessions).
//!
//! Every "same agent" compare needs a map hit and a non-zero id: 0 is
//! "not an agent" and matches nothing. Callers and peers are taken at the
//! scope level of the cgroup tree, so a process in a child cgroup of a
//! scope counts as the scope's.

use super::asm::*;

/// `-ECONNREFUSED`: what a refused connect or send returns.
pub const ECONNREFUSED_NEG: i32 = -111;
/// Agent ids below this are the load-time test's; their refusals are not
/// counted as disagreements. 0 is never an id.
pub const FIRST_AGENT_ID: u32 = 16;

/// `HEALTH`'s counters (u64 each), by byte offset in its one value.
pub const COUNT_PAST_END: i16 = 0;
pub const COUNT_DISAGREE: i16 = 8;
pub const COUNT_INBOUND: i16 = 16;
/// Record mode's counters (protocol 26): would-refusals in record scopes,
/// by reason ([`super::Recorded`]).
pub const COUNT_REC_UNIX_CONN: i16 = 24;
pub const COUNT_REC_UNIX_SEND: i16 = 32;
pub const COUNT_REC_PTY_OPEN: i16 = 40;
pub const COUNT_REC_DEV: i16 = 48;
/// `HEALTH`'s value size.
pub const HEALTH_VALUE_SIZE: u32 = 56;
/// `SCOPE_AGENT`'s value: agent id (u32) at 0, flags (u32) at 4.
pub const SCOPE_AGENT_VALUE_SIZE: u32 = 8;
const SCOPE_FLAGS: i16 = 4;
/// The flag of a record scope ([`super::scope_value`]).
pub const FLAG_RECORD: i32 = 1;
/// The comment on each program's record split: the branch an enforcing
/// scope takes; a record scope falls through to the record path, from
/// which every exit allows (a test follows r0 from there).
pub const RECORD_SPLIT_COMMENT: &str = "an enforcing scope: refuse";

/// `bpf_cgroup_dev_ctx`: `access_type` (device type in the low 16 bits), `major`, `minor`.
const DEV_ACCESS: i16 = 0;
const DEV_MAJOR: i16 = 4;
const DEV_MINOR: i16 = 8;
/// `BPF_DEVCG_DEV_CHAR`.
pub const DEV_CHAR: i32 = 2;
/// Char majors refused whole (the terminal device rule's list): legacy
/// BSD ptys (2, 3), consoles and serial ports (4), console screen memory
/// (7), low-density serial ports (204), hypervisor consoles (229).
pub const REFUSED_MAJORS: [i32; 6] = [2, 3, 4, 7, 204, 229];
/// `/dev/console` (5:1).
pub const CONSOLE: (i32, i32) = (5, 1);
/// Unix98 pty slaves: major 136 carries the number; 137-143 are refused.
pub const PTS_MAJOR: i32 = 136;
pub const PTS_MAJOR_LAST: i32 = 143;

/// The scratch slot `probe_read` writes into.
const SCRATCH: i16 = -32;

/// `r1 = scratch; r2 = size; call probe_read_kernel(r1, r2, r3)`; jump to
/// `fail` on an error; then `dst = the value read`.
fn read(a: &mut Asm, dst: Reg, size: i32, fail: Label, what: &str) {
    a.mov_x(R1, R10, "r1 = the stack");
    a.add_k(R1, SCRATCH as i32, "r1 = the scratch slot");
    a.mov_k(R2, size, &format!("r2 = {size} bytes"));
    a.call(HELPER_PROBE_READ_KERNEL, &format!("read {what} (from r3)"));
    a.jmp_k(JNE_K, R0, 0, fail, "the read failed");
    if size == 8 {
        a.ldx_dw(dst, R10, SCRATCH, &format!("r{dst} = {what}"));
    } else {
        a.ldx_w(dst, R10, SCRATCH, &format!("r{dst} = {what}"));
    }
}

/// `r1 = map; r2 = &key on the stack; call map_lookup_elem`.
fn lookup(a: &mut Asm, m: MapRef, key: i16, what: &str) {
    a.ld_map(R1, m, &format!("r1 = {}", m.name()));
    a.mov_x(R2, R10, "r2 = the stack");
    a.add_k(R2, key as i32, "r2 = the key");
    a.call(HELPER_MAP_LOOKUP, &format!("look up {what}"));
}

/// The caller's scope id at the scope level: `r0`.
fn caller_scope(a: &mut Asm) {
    a.mov_value(R1, Const::ScopeLevel, "r1 = the scope level");
    a.call(HELPER_CURRENT_ANCESTOR_CGROUP_ID, "r0 = the caller's cgroup at the scope level (0 above it)");
}

/// `HEALTH[0].<counter> += 1`, atomically; `key` is a free u32 slot.
fn count(a: &mut Asm, key: i16, counter: i16, done: Label, what: &str) {
    a.st_w(R10, key, 0, "key 0");
    lookup(a, MapRef::Health, key, "the counters");
    a.jmp_k(JEQ_K, R0, 0, done, "no counters (never on a loaded map)");
    a.mov_k(R1, 1, "r1 = 1");
    a.atomic_add_dw(R0, counter, R1, &format!("count {what}"));
}

/// Is `fsi` (in r6) the host's devpts? Falls through when it is; jumps to
/// `not_host` otherwise (or when it can't be read).
fn host_devpts(a: &mut Asm, not_host: Label) {
    a.mov_x(R3, R6, "r3 = fsi");
    a.add_offset(R3, Field::PtsFsInfoSb, "r3 = &fsi->sb");
    read(a, R3, 8, not_host, "fsi->sb");
    a.jmp_k(JEQ_K, R3, 0, not_host, "no superblock");
    a.add_offset(R3, Field::SuperBlockDev, "r3 = &sb->s_dev");
    read(a, R1, 4, not_host, "sb->s_dev");
    a.jmp_value(JNE32_K, R1, Const::HostPtsDev, not_host, "not the host's devpts: leave its numbers alone");
}

/// `k2b_pty_new`: fentry on `devpts_pty_new(fsi, index, priv)`.
pub fn pty_new() -> Program {
    let mut a = Asm::new("k2b_pty_new");
    let out = a.label();
    let tag = a.label();
    let past_end = a.label();
    a.ldx_dw(R6, R1, 0, "r6 = fsi (1st argument)");
    a.ldx_dw(R7, R1, 8, "r7 = index, the new pty's number (2nd argument)");
    host_devpts(&mut a, out);
    a.mov_k(R8, 0, "r8 = 0: the maker is not an agent");
    caller_scope(&mut a);
    a.stx_dw(R10, -8, R0, "key = the maker's scope id");
    lookup(&mut a, MapRef::ScopeAgent, -8, "the maker's agent");
    a.jmp_k(JEQ_K, R0, 0, tag, "not an enrolled scope: tag 0");
    a.ldx_w(R8, R0, 0, "r8 = the maker's agent id");
    a.mark(tag);
    a.stx_w(R10, -12, R7, "key = the number");
    lookup(&mut a, MapRef::NumTags, -12, "the number's tag");
    a.jmp_k(JEQ_K, R0, 0, past_end, "a number past the end of the tags");
    a.stx_w(R0, 0, R8, "the number's tag = r8 (overwrites any earlier tag)");
    a.ja(out, "done");
    a.mark(past_end);
    count(&mut a, -16, COUNT_PAST_END, out, "a number past the end");
    a.mark(out);
    a.mov_k(R0, 0, "r0 = 0");
    a.exit("return 0");
    a.finish()
}

/// `k2b_pty_kill`: fentry on `devpts_kill_index(fsi, idx)`.
pub fn pty_kill() -> Program {
    let mut a = Asm::new("k2b_pty_kill");
    let out = a.label();
    a.ldx_dw(R6, R1, 0, "r6 = fsi (1st argument)");
    a.ldx_dw(R7, R1, 8, "r7 = idx, the freed pty's number (2nd argument)");
    host_devpts(&mut a, out);
    a.stx_w(R10, -12, R7, "key = the number");
    lookup(&mut a, MapRef::NumTags, -12, "the number's tag");
    a.jmp_k(JEQ_K, R0, 0, out, "a number past the end: nothing to clear");
    a.st_w(R0, 0, 0, "the number's tag = 0");
    a.mark(out);
    a.mov_k(R0, 0, "r0 = 0");
    a.exit("return 0");
    a.finish()
}

/// Where `k2b_dev` would refuse: the opener's scope a record scope → count
/// `counter` and allow; otherwise refuse. The opener's scope is looked up
/// again (a dev path may refuse before it was read). Uses r0-r3; `key` and
/// `count_key` are free stack slots.
fn dev_refuse_or_record(a: &mut Asm, counter: i16, what: &str, allow: Label, deny: Label) {
    let recorded = a.label();
    caller_scope(a);
    a.stx_dw(R10, -32, R0, "key = the opener's scope id");
    lookup(a, MapRef::ScopeAgent, -32, "the opener's scope entry");
    a.jmp_k(JEQ_K, R0, 0, deny, "the opener's scope is not enrolled: refuse");
    a.ldx_w(R1, R0, SCOPE_FLAGS, "r1 = the opener's scope flags");
    a.and32_k(R1, FLAG_RECORD, "r1 = the record flag");
    a.jmp_k(JEQ_K, R1, 0, deny, RECORD_SPLIT_COMMENT);
    a.ldx_w(R1, R0, 0, "r1 = the opener's agent id (a record scope)");
    a.jmp_k(JLT_K, R1, FIRST_AGENT_ID as i32, recorded, "a load-time test agent: not counted");
    count(a, -20, counter, recorded, what);
    a.mark(recorded);
    a.ja(allow, "record mode: allow, never refuse");
}

/// `k2b_dev`: the cgroup device program on each enrolled scope.
pub fn dev() -> Program {
    let mut a = Asm::new("k2b_dev");
    let allow = a.label();
    let deny = a.label();
    let deny_dev = a.label();
    let deny_pty = a.label();
    let major5 = a.label();
    a.ldx_w(R2, R1, DEV_ACCESS, "r2 = access_type");
    a.and32_k(R2, 0xffff, "r2 = the device type");
    a.jmp_k(JNE_K, R2, DEV_CHAR, allow, "a block device: allow");
    a.ldx_w(R6, R1, DEV_MAJOR, "r6 = major");
    a.ldx_w(R7, R1, DEV_MINOR, "r7 = minor (all 32 bits: a pty's whole number)");
    a.jmp_k(JEQ_K, R6, CONSOLE.0, major5, "major 5: /dev/console?");
    for m in REFUSED_MAJORS {
        a.jmp_k(JEQ_K, R6, m, deny_dev, &format!("char major {m}: refuse"));
    }
    a.jmp_k(JLT_K, R6, PTS_MAJOR, allow, "below 136: allow");
    a.jmp_k(JGT_K, R6, PTS_MAJOR_LAST, allow, "above 143: allow");
    a.jmp_k(JNE_K, R6, PTS_MAJOR, deny_dev, "137-143: refuse");
    a.stx_w(R10, -4, R7, "key = the pty's number");
    lookup(&mut a, MapRef::NumTags, -4, "the number's tag");
    a.jmp_k(JEQ_K, R0, 0, deny_pty, "past the end of the tags: refuse");
    a.ldx_w(R8, R0, 0, "r8 = the number's tag");
    a.jmp_k(JEQ_K, R8, 0, deny_pty, "tag 0 (nobody's): refuse");
    caller_scope(&mut a);
    a.stx_dw(R10, -16, R0, "key = the opener's scope id");
    lookup(&mut a, MapRef::ScopeAgent, -16, "the opener's agent");
    a.jmp_k(JEQ_K, R0, 0, deny_pty, "the opener's scope is not enrolled: refuse");
    a.ldx_w(R1, R0, 0, "r1 = the opener's agent id");
    a.jmp_k(JEQ_K, R1, 0, deny_pty, "agent id 0: refuse");
    a.jmp_x(JNE_X, R1, R8, deny_pty, "another agent's pty: refuse");
    a.ja(allow, "the opener's agent made it: allow");
    a.mark(major5);
    a.jmp_k(JEQ_K, R7, CONSOLE.1, deny_dev, "5:1, /dev/console: refuse");
    a.ja(allow, "5:n, not the console: allow");
    a.mark(deny_pty);
    dev_refuse_or_record(&mut a, COUNT_REC_PTY_OPEN, "a pty open a record scope would be refused", allow, deny);
    a.mark(deny_dev);
    dev_refuse_or_record(&mut a, COUNT_REC_DEV, "a device open a record scope would be refused", allow, deny);
    a.mark(allow);
    a.mov_k(R0, 1, "r0 = 1");
    a.exit("allow");
    a.mark(deny);
    a.mov_k(R0, 0, "r0 = 0");
    a.exit("refuse");
    a.finish()
}

/// The scope id (at the scope level) of the cgroup a socket was made in:
/// `sk->sk_cgrp_data.cgroup->ancestors[level]->kn->id` into `dst`; 0 when
/// `sk` is 0, a read fails or the cgroup sits above the scope level. Uses
/// r1-r3 and `tmp`; `sk` may be `dst`.
fn sock_scope_id(a: &mut Asm, sk: Reg, dst: Reg, tmp: Reg, done: Label) {
    a.mov_x(R3, sk, "r3 = the socket");
    a.mov_k(dst, 0, "0 until the socket's scope is read");
    a.jmp_k(JEQ_K, R3, 0, done, "no socket");
    a.add_offset(R3, Field::SockCgrpData, "r3 = &sk->sk_cgrp_data");
    a.add_offset(R3, Field::SockCgroupDataCgroup, "r3 = &sk->sk_cgrp_data.cgroup");
    read(a, tmp, 8, done, "the socket's cgroup");
    a.jmp_k(JEQ_K, tmp, 0, done, "no cgroup");
    a.mov_x(R3, tmp, "r3 = the cgroup");
    a.add_offset(R3, Field::CgroupLevel, "r3 = &cgroup->level");
    read(a, R1, 4, done, "cgroup->level");
    a.jmp_value(JLT_K, R1, Const::ScopeLevel, done, "above the scope level: no scope");
    a.mov_x(R3, tmp, "r3 = the cgroup");
    a.add_offset(R3, Field::CgroupAncestorAtScopeLevel, "r3 = &cgroup->ancestors[scope level]");
    read(a, R3, 8, done, "the ancestor at the scope level");
    a.jmp_k(JEQ_K, R3, 0, done, "no ancestor");
    a.add_offset(R3, Field::CgroupKn, "r3 = &ancestor->kn");
    read(a, R3, 8, done, "ancestor->kn");
    a.jmp_k(JEQ_K, R3, 0, done, "no kernfs node");
    a.add_offset(R3, Field::KernfsNodeId, "r3 = &kn->id");
    read(a, dst, 8, done, "the socket's scope id");
}

/// Which hook a Unix program is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnixHook {
    /// `security_unix_stream_connect(struct sock *sock, struct sock *other, struct sock *newsk)`.
    StreamConnect,
    /// `security_unix_may_send(struct socket *sock, struct socket *other)`.
    MaySend,
}

impl UnixHook {
    pub fn function(self) -> &'static str {
        match self {
            UnixHook::StreamConnect => "security_unix_stream_connect",
            UnixHook::MaySend => "security_unix_may_send",
        }
    }
}

/// The instruction index where `k2b_unix_*` splits: the branch taken for a
/// caller outside every enrolled scope. Found by [`unix_outside_entry`].
pub const OUTSIDE_COMMENT: &str = "the caller is not in an enrolled scope: count only";

/// `k2b_unix_conn` / `k2b_unix_send`: fmod_ret on the hook.
pub fn unix(hook: UnixHook) -> Program {
    let name = match hook {
        UnixHook::StreamConnect => "k2b_unix_conn",
        UnixHook::MaySend => "k2b_unix_send",
    };
    let rec_counter = match hook {
        UnixHook::StreamConnect => COUNT_REC_UNIX_CONN,
        UnixHook::MaySend => COUNT_REC_UNIX_SEND,
    };
    let mut a = Asm::new(name);
    let have_peer = a.label();
    let peer_done = a.label();
    let outside = a.label();
    let by_inode = a.label();
    let refuse = a.label();
    let refused = a.label();
    let allow = a.label();
    let outside_done = a.label();
    let enforce = a.label();
    let recorded = a.label();

    // The peer's struct sock in r6 (0 when unknown).
    match hook {
        UnixHook::StreamConnect => {
            a.ldx_dw(R6, R1, 8, "r6 = other, the listening socket (2nd argument)");
        }
        UnixHook::MaySend => {
            a.ldx_dw(R3, R1, 8, "r3 = other, the receiving socket (2nd argument)");
            a.mov_k(R6, 0, "r6 = 0 until other->sk is read");
            a.jmp_k(JEQ_K, R3, 0, have_peer, "no other socket");
            a.add_offset(R3, Field::SocketSk, "r3 = &other->sk");
            read(&mut a, R6, 8, have_peer, "other->sk");
        }
    }
    a.mark(have_peer);
    caller_scope(&mut a);
    a.mov_x(R9, R0, "r9 = the caller's scope id");

    // The peer's scope id in r8: the cgroup its socket was made in, at the
    // scope level (0 when unknown or above that level).
    sock_scope_id(&mut a, R6, R8, R7, peer_done);
    a.mark(peer_done);

    // Is the caller in an enrolled scope?
    a.stx_dw(R10, -8, R9, "key = the caller's scope id");
    lookup(&mut a, MapRef::ScopeAgent, -8, "the caller's agent");
    a.jmp_k(JEQ_K, R0, 0, outside, OUTSIDE_COMMENT);
    a.ldx_w(R7, R0, 0, "r7 = the caller's agent id");
    a.ldx_w(R1, R0, SCOPE_FLAGS, "r1 = the caller's scope flags");
    a.stx_w(R10, -40, R1, "kept on the stack until a refusal reads them");
    a.jmp_k(JEQ_K, R7, 0, outside, "agent id 0: count only");

    // The caller's agent (r7, non-zero) and scope (r9, non-zero).
    a.jmp_k(JEQ_K, R8, 0, by_inode, "the peer's scope is unknown");
    a.jmp_x(JEQ_X, R8, R9, allow, "the peer socket was made in the caller's own scope: allow");
    a.stx_dw(R10, -8, R8, "key = the peer's scope id");
    lookup(&mut a, MapRef::ScopeAgent, -8, "the peer's agent");
    a.jmp_k(JEQ_K, R0, 0, by_inode, "the peer's scope is not enrolled");
    a.ldx_w(R1, R0, 0, "r1 = the peer's agent id");
    a.jmp_k(JEQ_K, R1, 0, by_inode, "agent id 0 matches nothing");
    a.jmp_x(JEQ_X, R1, R7, allow, "the peer socket is the caller's agent's: allow");

    // The peer's bound path, by (dev, inode), listed for the caller's agent?
    a.mark(by_inode);
    a.jmp_k(JEQ_K, R6, 0, refuse, "no peer socket");
    a.mov_x(R3, R6, "r3 = the peer socket (a unix_sock)");
    a.add_offset(R3, Field::UnixSockPath, "r3 = &unix_sk->path");
    a.add_offset(R3, Field::PathDentry, "r3 = &unix_sk->path.dentry");
    read(&mut a, R3, 8, refuse, "the bound path's dentry");
    a.jmp_k(JEQ_K, R3, 0, refuse, "not bound to a path (unbound or abstract)");
    a.add_offset(R3, Field::DentryInode, "r3 = &dentry->d_inode");
    read(&mut a, R6, 8, refuse, "the path's inode");
    a.jmp_k(JEQ_K, R6, 0, refuse, "no inode");
    a.mov_x(R3, R6, "r3 = the inode");
    a.add_offset(R3, Field::InodeIno, "r3 = &inode->i_ino");
    read(&mut a, R1, 8, refuse, "the inode number");
    a.jmp_k(JEQ_K, R1, 0, refuse, "inode number 0");
    a.stx_dw(R10, -16, R1, "key.inode = the inode number");
    a.mov_x(R3, R6, "r3 = the inode");
    a.add_offset(R3, Field::InodeSb, "r3 = &inode->i_sb");
    read(&mut a, R3, 8, refuse, "the inode's superblock");
    a.jmp_k(JEQ_K, R3, 0, refuse, "no superblock");
    a.add_offset(R3, Field::SuperBlockDev, "r3 = &sb->s_dev");
    read(&mut a, R1, 4, refuse, "the superblock's s_dev");
    a.stx_w(R10, -20, R1, "key.dev = s_dev");
    a.stx_w(R10, -24, R7, "key.agent = the caller's agent id");
    lookup(&mut a, MapRef::AllowSock, -24, "(agent, dev, inode)");
    a.jmp_k(JNE_K, R0, 0, allow, "listed for the caller's agent: allow");

    a.mark(refuse);
    a.ldx_w(R1, R10, -40, "r1 = the caller's scope flags");
    a.and32_k(R1, FLAG_RECORD, "r1 = the record flag");
    a.jmp_k(JEQ_K, R1, 0, enforce, RECORD_SPLIT_COMMENT);
    a.jmp_k(JLT_K, R7, FIRST_AGENT_ID as i32, recorded, "a load-time test agent: not counted");
    count(&mut a, -36, rec_counter, recorded, "a would-refuse in a record scope");
    a.mark(recorded);
    a.ja(allow, "record mode: allow, never refuse");
    a.mark(enforce);
    a.jmp_k(JLT_K, R7, FIRST_AGENT_ID as i32, refused, "a load-time test agent: not counted");
    count(&mut a, -36, COUNT_DISAGREE, refused, "a disagreement");
    a.mark(refused);
    a.mov_k(R0, ECONNREFUSED_NEG, "r0 = -ECONNREFUSED");
    a.exit("refuse");
    a.mark(allow);
    a.mov_k(R0, 0, "r0 = 0");
    a.exit("allow: the kernel's own checks run");

    // Outside every enrolled scope: count a connect into one, return 0.
    a.mark(outside);
    a.jmp_k(JEQ_K, R8, 0, outside_done, "the peer's scope is unknown");
    a.stx_dw(R10, -8, R8, "key = the peer's scope id");
    lookup(&mut a, MapRef::ScopeAgent, -8, "the peer's agent");
    a.jmp_k(JEQ_K, R0, 0, outside_done, "the peer's scope is not enrolled");
    a.ldx_w(R1, R0, 0, "r1 = the peer's agent id");
    a.jmp_k(JEQ_K, R1, 0, outside_done, "agent id 0 matches nothing");
    a.ldx_w(R1, R0, SCOPE_FLAGS, "r1 = the peer's scope flags");
    a.and32_k(R1, FLAG_RECORD, "r1 = the record flag");
    a.jmp_k(JNE_K, R1, 0, outside_done, "into a record scope: not an inbound count");
    count(&mut a, -36, COUNT_INBOUND, outside_done, "a connect into a fenced session from outside its agent");
    a.mark(outside_done);
    a.mov_k(R0, 0, "r0 = 0");
    a.exit("return 0");
    a.finish()
}

/// The first instruction of `k2b_unix_*`'s outside path: the target of
/// the branch commented [`OUTSIDE_COMMENT`].
pub fn unix_outside_entry(p: &Program) -> usize {
    let at = p.comments.iter().position(|c| c == OUTSIDE_COMMENT).expect("the split");
    at + 1 + p.insns[at].off as usize
}

/// The first instruction of a program's record path: the instruction after
/// the branch commented [`RECORD_SPLIT_COMMENT`] (a record scope falls
/// through). One for each place the program would refuse.
pub fn record_entries(p: &Program) -> Vec<usize> {
    p.comments.iter().enumerate().filter(|(_, c)| c.as_str() == RECORD_SPLIT_COMMENT).map(|(n, _)| n + 1).collect()
}

/// Every program, in load order.
pub fn all() -> Vec<Program> {
    vec![pty_new(), pty_kill(), dev(), unix(UnixHook::StreamConnect), unix(UnixHook::MaySend)]
}
