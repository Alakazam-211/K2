//! Agent Isolation kernel checks (root helper protocol 23,
//! `namespaces.agentbadge`).
//!
//! On a server where our provisioning placed [`MARKER`], they are on by
//! default once the folder fence is on for an agent in the agent scopes
//! (the daemon enables them unless the owner turned them off, which
//! [`Status::owner_off`] records), and the owner turns them on or off. The
//! root helper loads five small kernel programs
//! ([`progs`]) that add two checks for agent sessions in enrolled fenced
//! scopes, beside the terminal device rule ([`crate::agent_devices`]) and
//! the Unix-socket block, which keep running:
//!
//! - terminals: a pty belongs to the agent that made it. Two tracing
//!   programs tag each new host pty number with its maker's agent and
//!   clear the tag when it is freed; a cgroup device program on each
//!   enrolled scope lets a pty slave open by name only for that agent.
//! - Unix sockets: a caller in an enrolled scope connects or sends only to
//!   sockets made in its own scope or by its own agent, or listed for its
//!   agent by (device, inode). Other callers are never refused.
//!
//! A scope is enrolled only when root places it with the `badge` flag
//! while the programs are loaded and healthy. Turning the checks off
//! (`agents badge disable`) detaches and unpins everything; any failure
//! does the same. The `badge` flag never refuses a scope.
//!
//! Record mode (protocol 26, [`RECORD_NAMESPACE`]): an **open** scope placed
//! with the `record` flag is enrolled with [`progs::FLAG_RECORD`] in its
//! `SCOPE_AGENT` entry. For a caller in such a scope the socket programs
//! and `k2b_dev` never refuse: where an enforcing scope would be refused,
//! they add one to a per-reason counter ([`Recorded`]) and allow. Fenced
//! scopes are never enrolled in record mode (root refuses the argv), and
//! enforcing scopes behave exactly as before. A record enrolment that fails
//! answers `off: <reason>` for that scope only: it never unloads the checks.
//! The owner's off for the record default from a root shell is
//! [`ROOT_RECORD_OFF_ARG`].

pub mod asm;
pub mod btf;
#[cfg(test)]
mod interp;
pub mod objects;
pub mod progs;
pub mod verify;

/// The first root-helper protocol with the kernel checks.
pub const MIN_PROTOCOL: u32 = 23;
/// The `namespaces` flag a protocol-23 helper answers for them.
pub const NAMESPACE: &str = "agentbadge";
/// The first protocol with record mode (`record` and `sid=` on `agents
/// scope`, `agents badge record-on`, [`ROOT_RECORD_OFF_ARG`], the record
/// counters in status). A 23-25 helper refuses the argv, so the daemon
/// sends none of it there.
pub const RECORD_MIN_PROTOCOL: u32 = 26;
/// The `namespaces` flag a protocol-26 helper answers for record mode
/// (gated on it AND [`RECORD_MIN_PROTOCOL`], never the number alone).
pub const RECORD_NAMESPACE: &str = "agentbadge-record";
/// Placed by our provisioning only (root, 0644, a regular file, in a
/// root-only directory). No helper verb or installer flag writes it.
pub const MARKER: &str = "/etc/k2-root-helper/kernel-checks-available";
/// The helper's record: on or off, what is loaded, agent ids, what each
/// session's `allow` wrote, the counter baseline. JSON, written by rename;
/// unreadable means off.
pub const STATE_FILE: &str = "/var/lib/k2-root-helper/agentbadge";
/// Where the programs, links and maps are pinned (root, 0700).
pub const BPFFS: &str = "/sys/fs/bpf";
pub const PIN_DIR: &str = "/sys/fs/bpf/k2";
/// `BPF_FS_MAGIC`.
pub const BPFFS_MAGIC: i64 = 0xcafe_4a11;
/// `CGROUP2_SUPER_MAGIC`.
pub const CGROUP2_MAGIC: i64 = 0x6367_7270;
/// The load-time test's scopes: `k2b-selftest-<id>.scope` (no agent scope
/// name: the classifier never takes them).
pub const SELFTEST_PREFIX: &str = "k2b-selftest-";
/// The load-time test's two agents (below [`progs::FIRST_AGENT_ID`]).
pub const SELFTEST_X: u32 = 1;
pub const SELFTEST_Y: u32 = 2;
/// The load-time test's record-mode agent (protocol 26).
pub const SELFTEST_Z: u32 = 3;
/// How often the daemon asks for `agents badge check`.
pub const TICK: std::time::Duration = std::time::Duration::from_secs(60);
/// The largest tag array (pty numbers) the helper makes.
pub const MAX_NUM_TAGS: u32 = 1 << 20;
/// `SCOPE_AGENT`'s slots, shared by enforcing and record scopes (protocol
/// 26): a full map is a fault that unloads the checks for everyone.
pub const SCOPE_AGENT_MAX: u32 = 65_536;
pub const ALLOW_SOCK_MAX: u32 = 16_384;
/// How many extra socket paths one `allow` takes (on its stdin, one a line).
pub const ALLOW_PATHS_MAX: usize = 16;
/// `allow`'s stdin cap.
pub const ALLOW_STDIN_CAP: usize = ALLOW_PATHS_MAX * 4097;
/// The kernel's license string for every program.
pub const LICENSE: &str = "Dual MIT/GPL";
/// Pin names under [`PIN_DIR`].
pub const PIN_MAPS: [(asm::MapRef, &str); 4] =
    [(asm::MapRef::ScopeAgent, "scope_agent"), (asm::MapRef::NumTags, "num_tags"), (asm::MapRef::AllowSock, "allow_sock"), (asm::MapRef::Health, "health")];
pub const PIN_DEV_PROG: &str = "dev";
pub const PIN_LINKS: [(&str, &str); 4] =
    [("k2b_pty_new", "link_pty_new"), ("k2b_pty_kill", "link_pty_kill"), ("k2b_unix_conn", "link_unix_conn"), ("k2b_unix_send", "link_unix_send")];
/// The tracing programs: (object, kernel function, its parameter count,
/// `fmod_ret`).
pub const TRACING: [(&str, &str, u32, bool); 4] = [
    ("k2b_pty_new", "devpts_pty_new", 3, false),
    ("k2b_pty_kill", "devpts_kill_index", 2, false),
    ("k2b_unix_conn", "security_unix_stream_connect", 3, true),
    ("k2b_unix_send", "security_unix_may_send", 2, true),
];
/// Filesystems an allowed socket path may live on (their `statfs`
/// magic): ext4, xfs, tmpfs. Others (btrfs subvolumes, overlayfs) can
/// report a device that isn't the superblock's.
pub const ALLOW_FS: [(i64, &str); 3] = [(0xef53, "ext4"), (0x5846_5342, "xfs"), (0x0102_1994, "tmpfs")];

/// `st_dev` (glibc's encoding) → the kernel's `dev_t` (`MKDEV`: major in
/// the high 12 bits of 32, minor in the low 20).
pub fn kernel_dev(st_dev: u64) -> Option<u32> {
    let major = ((st_dev >> 8) & 0xfff) | ((st_dev >> 32) & 0xffff_f000);
    let minor = (st_dev & 0xff) | ((st_dev >> 12) & 0xffff_ff00);
    if major >= 1 << 12 || minor >= 1 << 20 {
        return None;
    }
    Some(((major as u32) << 20) | minor as u32)
}

/// `ALLOW_SOCK`'s key: agent (u32), device (u32, the kernel's encoding),
/// inode (u64); 16 bytes, no padding, as the program builds it on its stack.
pub fn sock_key(agent: u32, dev: u32, ino: u64) -> [u8; 16] {
    let mut k = [0u8; 16];
    k[..4].copy_from_slice(&agent.to_le_bytes());
    k[4..8].copy_from_slice(&dev.to_le_bytes());
    k[8..].copy_from_slice(&ino.to_le_bytes());
    k
}

/// A `SCOPE_AGENT` value: agent id (u32), then flags (u32,
/// [`progs::FLAG_RECORD`]); 8 bytes, as the programs read it.
pub fn scope_value(agent: u32, flags: u32) -> [u8; 8] {
    let mut v = [0u8; 8];
    v[..4].copy_from_slice(&agent.to_le_bytes());
    v[4..].copy_from_slice(&flags.to_le_bytes());
    v
}

/// A session id as the hook socket's file name uses it (`<sid>.sock`).
pub fn session_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// An extra socket path for `allow`: absolute, no `.`/`..` or empty
/// components, at most 4096 bytes.
pub fn allow_path_ok(p: &str) -> bool {
    p.starts_with('/') && p.len() <= 4096 && !p.contains('\0') && p[1..].split('/').all(|c| !c.is_empty() && c != "." && c != "..")
}

/// `agents badge …` (protocol 23).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BadgeVerb {
    /// Mark the checks on (needs the marker). Loads nothing.
    Enable,
    /// Unload everything, then mark off. Never refused.
    Disable,
    /// What is on, loaded, counted. Always answers.
    Status,
    /// Load, run the load-time test, pin (needs the marker and the state on).
    Load,
    /// The health checks; any fault unloads (needs the state on).
    Check,
    /// List the session's hook socket (`<cells>/<sid>.sock`) and any extra
    /// socket paths (stdin, [`allow_paths`]) for the workspace's agent by
    /// (device, inode), replacing what an earlier `allow` for the session
    /// wrote.
    Allow { ws: crate::agent_cgroup::AgentWs, sid: String },
    /// The session ended: drop what `allow` listed for it. Never refused
    /// for the checks' state (nothing listed: nothing to do).
    Release { ws: crate::agent_cgroup::AgentWs, sid: String },
    /// Protocol 26: clear the owner's off for the record default (written
    /// by [`ROOT_RECORD_OFF_ARG`] from a root shell). The daemon sends it
    /// only on the owner's own action; it loads and enrols nothing.
    RecordOn,
}

impl BadgeVerb {
    /// The argv after `agents badge`.
    pub fn parse(rest: &[&str]) -> Option<Self> {
        Some(match rest {
            ["enable"] => BadgeVerb::Enable,
            ["disable"] => BadgeVerb::Disable,
            ["status"] => BadgeVerb::Status,
            ["load"] => BadgeVerb::Load,
            ["check"] => BadgeVerb::Check,
            ["allow", ws, sid] if session_ok(sid) => BadgeVerb::Allow { ws: crate::agent_cgroup::AgentWs::parse(ws)?, sid: sid.to_string() },
            ["release", ws, sid] if session_ok(sid) => BadgeVerb::Release { ws: crate::agent_cgroup::AgentWs::parse(ws)?, sid: sid.to_string() },
            ["record-on"] => BadgeVerb::RecordOn,
            _ => return None,
        })
    }

    /// The argv after `agents badge` (`parse(tail())` round-trips).
    pub fn tail(&self) -> Vec<String> {
        match self {
            BadgeVerb::Enable => vec!["enable".into()],
            BadgeVerb::Disable => vec!["disable".into()],
            BadgeVerb::Status => vec!["status".into()],
            BadgeVerb::Load => vec!["load".into()],
            BadgeVerb::Check => vec!["check".into()],
            BadgeVerb::Allow { ws, sid } => vec!["allow".to_string(), ws.as_str().to_string(), sid.clone()],
            BadgeVerb::Release { ws, sid } => vec!["release".to_string(), ws.as_str().to_string(), sid.clone()],
            BadgeVerb::RecordOn => vec!["record-on".into()],
        }
    }

    /// All the daemon's (the daemon unit's main process through sudo).
    pub fn class(&self) -> crate::verbs::Class {
        crate::verbs::Class::Daemon
    }

    /// `status` changes nothing.
    pub fn reads_only(&self) -> bool {
        matches!(self, BadgeVerb::Status)
    }

    /// One of each (tests, docs).
    pub fn catalog() -> Vec<Self> {
        let ws = crate::agent_cgroup::AgentWs::parse("ws-1").expect("ws");
        vec![
            BadgeVerb::Enable,
            BadgeVerb::Disable,
            BadgeVerb::Status,
            BadgeVerb::Load,
            BadgeVerb::Check,
            BadgeVerb::Allow { ws: ws.clone(), sid: "0f0e0d0c-0b0a-4900-8000-000000000001".into() },
            BadgeVerb::Allow { ws: ws.clone(), sid: "s1".into() },
            BadgeVerb::Release { ws, sid: "s1".into() },
            BadgeVerb::RecordOn,
        ]
    }
}

/// `allow`'s stdin: extra socket paths, one a line (empty: none). Each
/// must pass [`allow_path_ok`]; at most [`ALLOW_PATHS_MAX`].
pub fn allow_paths(stdin: &[u8]) -> Result<Vec<String>, String> {
    let text = std::str::from_utf8(stdin).map_err(|_| "the socket paths are not text")?;
    let paths: Vec<String> = text.lines().filter(|l| !l.is_empty()).map(str::to_string).collect();
    if paths.len() > ALLOW_PATHS_MAX {
        return Err(format!("more than {ALLOW_PATHS_MAX} socket paths"));
    }
    if let Some(bad) = paths.iter().find(|p| !allow_path_ok(p)) {
        return Err(format!("not an absolute socket path: {:?}", bad.chars().take(80).collect::<String>()));
    }
    Ok(paths)
}

/// The root-only unload entry (`k2-root-helper badge-unload`): accepted
/// only from real uid 0, never the daemon's sudo rule. It only unloads.
pub const ROOT_UNLOAD_ARG: &str = "badge-unload";

/// The root-only off for the record default (`k2-root-helper
/// agents-record-off`, protocol 26): accepted only from real uid 0, never
/// the daemon's sudo rule. It records the owner's off ([`Status::owner_record_off`]),
/// takes every record scope out of the checks (its entry and its `k2b_dev`)
/// and refuses record enrolments until the owner's `agents badge record-on`.
/// Enforcing scopes and the checks themselves are left as they are.
pub const ROOT_RECORD_OFF_ARG: &str = "agents-record-off";

/// Why the checks are not in use, as the helper answers it (`reason`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    NoMarker,
    MarkerDirNotRootOnly,
    MarkerRemoved,
    ScopesOff,
    UnprivilegedBpfAllowed,
    NoBtf,
    NoTrampolines,
    AttachPointMissing,
    AttachPointOnlyClone,
    FieldMissing,
    FmodRetRefused,
    Lockdown,
    CgroupNotV2,
    BpffsMissing,
    PtyMaxTooLarge,
    HashMismatch,
    PatchTable,
    VerifierRefused,
    AttachFailed,
    LoadTimeTestFailed,
    SessionCheckFailed,
    TaggerFault,
    RecursionMiss,
    MapFull,
    AllowFailed,
    Unloaded,
}

impl Reason {
    pub const ALL: [Reason; 26] = [
        Reason::NoMarker,
        Reason::MarkerDirNotRootOnly,
        Reason::MarkerRemoved,
        Reason::ScopesOff,
        Reason::UnprivilegedBpfAllowed,
        Reason::NoBtf,
        Reason::NoTrampolines,
        Reason::AttachPointMissing,
        Reason::AttachPointOnlyClone,
        Reason::FieldMissing,
        Reason::FmodRetRefused,
        Reason::Lockdown,
        Reason::CgroupNotV2,
        Reason::BpffsMissing,
        Reason::PtyMaxTooLarge,
        Reason::HashMismatch,
        Reason::PatchTable,
        Reason::VerifierRefused,
        Reason::AttachFailed,
        Reason::LoadTimeTestFailed,
        Reason::SessionCheckFailed,
        Reason::TaggerFault,
        Reason::RecursionMiss,
        Reason::MapFull,
        Reason::AllowFailed,
        Reason::Unloaded,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Reason::NoMarker => "no_marker",
            Reason::MarkerDirNotRootOnly => "marker_dir_not_root_only",
            Reason::MarkerRemoved => "marker_removed",
            Reason::ScopesOff => "scopes_off",
            Reason::UnprivilegedBpfAllowed => "unprivileged_bpf_allowed",
            Reason::NoBtf => "no_btf",
            Reason::NoTrampolines => "no_trampolines",
            Reason::AttachPointMissing => "attach_point_missing",
            Reason::AttachPointOnlyClone => "attach_point_only_clone",
            Reason::FieldMissing => "field_missing",
            Reason::FmodRetRefused => "fmod_ret_refused",
            Reason::Lockdown => "lockdown",
            Reason::CgroupNotV2 => "cgroup_not_v2",
            Reason::BpffsMissing => "bpffs_missing",
            Reason::PtyMaxTooLarge => "pty_max_too_large",
            Reason::HashMismatch => "hash_mismatch",
            Reason::PatchTable => "patch_table",
            Reason::VerifierRefused => "verifier_refused",
            Reason::AttachFailed => "attach_failed",
            Reason::LoadTimeTestFailed => "load_time_test_failed",
            Reason::SessionCheckFailed => "session_check_failed",
            Reason::TaggerFault => "tagger_fault",
            Reason::RecursionMiss => "recursion_miss",
            Reason::MapFull => "map_full",
            Reason::AllowFailed => "allow_failed",
            Reason::Unloaded => "unloaded",
        }
    }

    pub fn text(self) -> &'static str {
        match self {
            Reason::NoMarker => "not available on this server",
            Reason::MarkerDirNotRootOnly => "not available on this server (/etc/k2-root-helper is not root's alone)",
            Reason::MarkerRemoved => "not available on this server (the availability marker was removed)",
            Reason::ScopesOff => "agent scopes are off",
            Reason::UnprivilegedBpfAllowed => "kernel.unprivileged_bpf_disabled is 0",
            Reason::NoBtf => "this kernel has no BTF",
            Reason::NoTrampolines => "this kernel can't attach tracing programs on this architecture",
            Reason::AttachPointMissing => "a kernel function the checks attach to is missing",
            Reason::AttachPointOnlyClone => "a kernel function the checks attach to exists only as a compiler copy",
            Reason::FieldMissing => "a kernel struct member the checks read is missing or changed",
            Reason::FmodRetRefused => "this kernel refuses return-replacing programs on the socket hooks",
            Reason::Lockdown => "kernel lockdown refuses tracing programs",
            Reason::CgroupNotV2 => "this box doesn't run cgroup v2 alone",
            Reason::BpffsMissing => "/sys/fs/bpf is missing or not a BPF filesystem",
            Reason::PtyMaxTooLarge => "kernel.pty.max is larger than the checks allow",
            Reason::HashMismatch => "a program object doesn't match its pinned hash",
            Reason::PatchTable => "a program's patch table doesn't match its bytes",
            Reason::VerifierRefused => "the kernel's verifier refused a program",
            Reason::AttachFailed => "a program could not be attached",
            Reason::LoadTimeTestFailed => "a load-time test row failed",
            Reason::SessionCheckFailed => "a session's own terminal or session-start check failed",
            Reason::TaggerFault => "the pty tagger is not attached as recorded",
            Reason::RecursionMiss => "a program was skipped by the kernel's recursion guard",
            Reason::MapFull => "a map is full",
            Reason::AllowFailed => "a hook socket could not be listed",
            Reason::Unloaded => "unloaded",
        }
    }

    pub fn from_key(k: &str) -> Option<Self> {
        Reason::ALL.iter().copied().find(|r| r.key() == k)
    }
}

/// The answer to `agents badge status` (and the tail of every badge verb's
/// answer): numbers and fixed words only, no paths, pids or names.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// The marker is in place (and its directory root's alone).
    pub available: bool,
    /// The helper's state says on.
    pub on: bool,
    /// The programs are loaded and pinned.
    pub loaded: bool,
    /// Why not in use, when on and not loaded (a [`Reason`] key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Unix seconds of the last change of `loaded` or `reason`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    /// Unix seconds the load-time test last passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_passed_at: Option<u64>,
    /// Enrolled scopes now.
    pub enrolled: u64,
    /// Counts since the baseline taken after the load-time test.
    pub disagreements: u64,
    /// Connects into an enforcing (fenced) scope from outside its agent, by
    /// callers in no enrolled scope. From protocol 26 a caller in a record
    /// (open) scope is an enrolled caller: its connect into a fenced session
    /// is counted under `recorded.unix_conn` (or `unix_send`), not here, and
    /// a connect into a record scope is counted nowhere.
    pub inbound: u64,
    pub past_end: u64,
    /// At the last unload: `k2b_dev` copies on agent scopes with a tag this
    /// box never recorded (detached like the rest, and reported).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unknown_copies: u64,
    /// At the last unload: programs named `k2b_dev` on cgroups outside the
    /// agent slices (never touched; reported).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub outside_copies: u64,
    /// Enrolments since the load whose checks passed in the helper (the
    /// session-start rows, and the session's own pty opened by name from
    /// inside its scope). Reset at an unload.
    #[serde(default)]
    pub session_checks_passed: u64,
    /// Calls the four tracing programs missed since the load because the
    /// kernel's recursion guard skipped them (a socket hook skipped is a
    /// call not judged). Any growth is a fault at the next check.
    #[serde(default)]
    pub recursion_misses: u64,
    /// The owner turned the checks off (`disable`, or `badge-unload` from a
    /// root shell) and hasn't turned them on since. Always written by a
    /// helper that records it; an answer without it reads false, and the
    /// daemon's default enables only when an answer says false.
    #[serde(default)]
    pub owner_off: bool,
    /// Protocol 26: would-refusals counted in record scopes since the load
    /// (numbers only; the load-time test's agents are never counted).
    #[serde(default)]
    pub recorded: Recorded,
    /// Protocol 26: record scopes enrolled now (`enrolled` counts the
    /// enforcing ones only, as before).
    #[serde(default)]
    pub record_enrolled: u64,
    /// Protocol 26: the owner's off for the record default
    /// ([`ROOT_RECORD_OFF_ARG`]); cleared only by `record-on`. Always
    /// written by a helper that records it; an answer without it reads false.
    #[serde(default)]
    pub owner_record_off: bool,
    /// Protocol 26: enrolments given a session id (`sid=`) whose hook socket
    /// was listed for the scope's agent at its current inode (its own
    /// connect would go ahead), and those where it wasn't (in an enforcing
    /// scope the session's first hook call would be refused and counted).
    /// Reset at an unload.
    #[serde(default)]
    pub hook_checks_passed: u64,
    #[serde(default)]
    pub hook_checks_missing: u64,
}

/// Record mode's counters by reason (the walls plan's interface: the
/// inner keys are snake_case; the camelCase spellings read too). A record
/// scope has its own id, so its calls into a fenced session of the same
/// agent count here too (two fenced sessions of one agent would be
/// allowed): the numbers read slightly high for that.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Recorded {
    /// `k2b_unix_conn`: a stream connect an enforcing scope would refuse.
    #[serde(default, alias = "unixConn")]
    pub unix_conn: u64,
    /// `k2b_unix_send`: a datagram send an enforcing scope would refuse.
    #[serde(default, alias = "unixSend")]
    pub unix_send: u64,
    /// `k2b_dev`: a pty slave opened by name that its agent didn't make.
    #[serde(default, alias = "ptyOpen")]
    pub pty_open: u64,
    /// `k2b_dev`: another refused terminal device (the terminal majors,
    /// `/dev/console`, majors 137-143).
    #[serde(default)]
    pub dev: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[cfg(test)]
mod tests;
