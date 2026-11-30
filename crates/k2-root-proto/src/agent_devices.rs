//! Agent Isolation: a fenced session's terminal devices, in its cgroup.
//!
//! A cgroup device program (`BPF_PROG_TYPE_CGROUP_DEVICE`) attached to a
//! fenced session's scope with `BPF_F_ALLOW_MULTI`: it refuses every
//! terminal device but the session's own pty, and allows every other device
//! as before (it runs beside any other device program on the scope or its
//! slices; an open must pass all of them). Refused, for reading and writing:
//! - Unix98 pty slaves (majors 136-143), except the session's own
//!   (`own`: its major and minor, set when the program is made);
//! - major 4 (virtual consoles, `ttyS*` serial ports);
//! - `/dev/console` (5:1);
//! - major 7 (`vcs*`, `vcsa*`: the consoles' screen memory);
//! - legacy BSD ptys (majors 2 and 3), where the kernel has them;
//! - major 204 (low-density serial ports: `ttyAMA*` and the like) and
//!   major 229 (`hvc*`, a VM's hypervisor consoles), where logins can run.
//!
//! `/dev/tty` (5:0) and `/dev/ptmx` (5:2) stay open: a session opens its own
//! terminal as `/dev/tty`, and makes terminals of its own through `/dev/ptmx`
//! (their slave comes back from the master by `TIOCGPTPEER`, which the
//! device check doesn't see; opening a new slave by its `/dev/pts` name is
//! refused like any other).
//!
//! The program is a handful of instructions built here ([`program`]), with
//! the own pty as constants: one program per scope, no map. The root helper
//! loads it and attaches it to the scope's cgroup ([`load`], [`attach`]);
//! the program's descriptor is closed after the attach, so the attachment
//! holds the only reference and the kernel frees the program when the
//! scope's cgroup is removed. [`run`] interprets it for the tests.

/// The first root-helper protocol that attaches the program to every
/// fenced scope (`agents scope … fenced`) and has `agents empty`.
pub const MIN_PROTOCOL: u32 = 22;
/// The `namespaces` flag a protocol-22 helper answers for it.
pub const NAMESPACE: &str = "agentttys";
/// How long `agents empty` waits for the scope's `cgroup.events` to say
/// `populated 0` after writing `cgroup.kill`.
pub const EMPTY_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// The own pty for the program: `rdev`'s major and minor when it is a
/// Unix98 pty slave, else `None` (the session opens no pty slave by name).
pub fn own_pty(major: u32, minor: u32) -> Option<(u32, u32)> {
    PTS_MAJORS.contains(&major).then_some((major, minor))
}

/// One eBPF instruction (`struct bpf_insn`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Insn {
    pub code: u8,
    /// `dst_reg` in the low four bits, `src_reg` in the high four.
    pub regs: u8,
    pub off: i16,
    pub imm: i32,
}

impl Insn {
    pub fn to_bytes(self) -> [u8; 8] {
        let o = self.off.to_le_bytes();
        let i = self.imm.to_le_bytes();
        [self.code, self.regs, o[0], o[1], i[0], i[1], i[2], i[3]]
    }
}

const LDX_W: u8 = 0x61; // BPF_LDX | BPF_MEM | BPF_W
const AND32_K: u8 = 0x54; // BPF_ALU | BPF_AND | BPF_K
const MOV64_K: u8 = 0xb7; // BPF_ALU64 | BPF_MOV | BPF_K
const JEQ_K: u8 = 0x15;
const JNE_K: u8 = 0x55;
const JLT_K: u8 = 0xa5;
const JGT_K: u8 = 0x25;
const JA: u8 = 0x05;
const EXIT: u8 = 0x95;

/// `bpf_cgroup_dev_ctx`: `access_type` (type in the low 16 bits), `major`, `minor`.
const OFF_ACCESS: i16 = 0;
const OFF_MAJOR: i16 = 4;
const OFF_MINOR: i16 = 8;
/// `BPF_DEVCG_DEV_CHAR`.
pub const DEV_CHAR: u32 = 2;
/// `BPF_DEVCG_DEV_BLOCK`.
pub const DEV_BLOCK: u32 = 1;
/// `BPF_DEVCG_ACC_*` (the high 16 bits of `access_type`).
pub const ACC_MKNOD: u32 = 1;
pub const ACC_READ: u32 = 2;
pub const ACC_WRITE: u32 = 4;

/// Unix98 pty slaves' majors.
pub const PTS_MAJORS: std::ops::RangeInclusive<u32> = 136..=143;
/// Majors refused whole.
pub const REFUSED_MAJORS: [u32; 6] = [2, 3, 4, 7, 204, 229];
/// `/dev/console`.
pub const CONSOLE: (u32, u32) = (5, 1);

/// The program's name (`bpf_prog_info.name`, at most 15 bytes).
pub const PROG_NAME: &str = "k2_agent_ttys";
/// Its license string (no helper calls, so no GPL-only helper is used).
pub const LICENSE: &str = "Dual MIT/GPL";

#[derive(Clone, Copy)]
enum To {
    Allow,
    Deny,
    Major5,
}

/// The device program for a session whose own pty is `own` (major, minor),
/// or none (a session without a terminal: a job run, a service).
pub fn program(own: Option<(u32, u32)>) -> Vec<Insn> {
    // Built with labels, then resolved: (code, dst, src, off-or-label, imm).
    enum I {
        Op(Insn),
        J(u8, u8, i32, To),
        Mark(To),
    }
    let r = |dst: u8, src: u8| dst | (src << 4);
    let mut p: Vec<I> = vec![
        I::Op(Insn { code: LDX_W, regs: r(2, 1), off: OFF_ACCESS, imm: 0 }),
        I::Op(Insn { code: AND32_K, regs: r(2, 0), off: 0, imm: 0xffff }),
        I::J(JNE_K, 2, DEV_CHAR as i32, To::Allow),
        I::Op(Insn { code: LDX_W, regs: r(3, 1), off: OFF_MAJOR, imm: 0 }),
        I::Op(Insn { code: LDX_W, regs: r(4, 1), off: OFF_MINOR, imm: 0 }),
        I::J(JEQ_K, 3, CONSOLE.0 as i32, To::Major5),
    ];
    for m in REFUSED_MAJORS {
        p.push(I::J(JEQ_K, 3, m as i32, To::Deny));
    }
    p.push(I::J(JLT_K, 3, *PTS_MAJORS.start() as i32, To::Allow));
    p.push(I::J(JGT_K, 3, *PTS_MAJORS.end() as i32, To::Allow));
    match own {
        Some((maj, min)) => {
            p.push(I::J(JNE_K, 3, maj as i32, To::Deny));
            p.push(I::J(JNE_K, 4, min as i32, To::Deny));
            p.push(I::J(JA, 0, 0, To::Allow));
        }
        None => p.push(I::J(JA, 0, 0, To::Deny)),
    }
    p.push(I::Mark(To::Major5));
    p.push(I::J(JEQ_K, 4, CONSOLE.1 as i32, To::Deny));
    p.push(I::Mark(To::Allow));
    p.push(I::Op(Insn { code: MOV64_K, regs: r(0, 0), off: 0, imm: 1 }));
    p.push(I::Op(Insn { code: EXIT, regs: 0, off: 0, imm: 0 }));
    p.push(I::Mark(To::Deny));
    p.push(I::Op(Insn { code: MOV64_K, regs: r(0, 0), off: 0, imm: 0 }));
    p.push(I::Op(Insn { code: EXIT, regs: 0, off: 0, imm: 0 }));
    // Resolve.
    let mut at = std::collections::HashMap::new();
    let mut n = 0usize;
    for i in &p {
        match i {
            I::Mark(t) => {
                at.insert(*t as u8, n);
            }
            _ => n += 1,
        }
    }
    let mut out = Vec::with_capacity(n);
    for i in &p {
        match i {
            I::Mark(_) => {}
            I::Op(x) => out.push(*x),
            I::J(code, dst, imm, t) => {
                let here = out.len();
                let target = *at.get(&(*t as u8)).expect("a label the program defines");
                assert!(target > here, "the program jumps only forward");
                let off = i16::try_from(target - here - 1).expect("a short jump");
                out.push(Insn { code: *code, regs: *dst, off, imm: *imm });
            }
        }
    }
    out
}

/// What the program answers for one device access (1 allow, 0 refuse): a
/// small interpreter for exactly the instructions [`program`] emits.
pub fn run(prog: &[Insn], dev_type: u32, access: u32, major: u32, minor: u32) -> u64 {
    let ctx = [(access << 16) | dev_type, major, minor];
    let mut reg = [0u64; 11];
    let mut pc = 0usize;
    loop {
        let i = prog.get(pc).unwrap_or_else(|| panic!("the program ran off its end at {pc}"));
        let dst = (i.regs & 0xf) as usize;
        let src = (i.regs >> 4) as usize;
        let jump = |c: bool| if c { pc + 1 + i.off as usize } else { pc + 1 };
        pc = match i.code {
            LDX_W => {
                assert_eq!(src, 1, "loads only from the context");
                reg[dst] = u64::from(ctx[(i.off / 4) as usize]);
                pc + 1
            }
            AND32_K => {
                reg[dst] = (reg[dst] as u32 & i.imm as u32) as u64;
                pc + 1
            }
            MOV64_K => {
                reg[dst] = i.imm as i64 as u64;
                pc + 1
            }
            JEQ_K => jump(reg[dst] == i.imm as u32 as u64),
            JNE_K => jump(reg[dst] != i.imm as u32 as u64),
            JLT_K => jump(reg[dst] < i.imm as u32 as u64),
            JGT_K => jump(reg[dst] > i.imm as u32 as u64),
            JA => pc + 1 + i.off as usize,
            EXIT => return reg[0],
            c => panic!("opcode {c:#x} at {pc} is not one this program uses"),
        };
    }
}

#[cfg(target_os = "linux")]
mod sys {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    const BPF_PROG_LOAD: libc::c_long = 5;
    const BPF_PROG_ATTACH: libc::c_long = 8;
    const BPF_PROG_TYPE_CGROUP_DEVICE: u32 = 15;
    const BPF_CGROUP_DEVICE: u32 = 6;
    /// `BPF_F_ALLOW_MULTI`.
    pub const ALLOW_MULTI: u32 = 2;

    fn bpf(cmd: libc::c_long, attr: &mut [u8; 128]) -> libc::c_long {
        // SAFETY: a zeroed, sized `union bpf_attr` the kernel reads (and for
        // a load, writes the verifier log through a pointer we set).
        unsafe { libc::syscall(libc::SYS_bpf, cmd, attr.as_mut_ptr(), attr.len() as u32) }
    }

    fn put32(a: &mut [u8; 128], off: usize, v: u32) {
        a[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn put64(a: &mut [u8; 128], off: usize, v: u64) {
        a[off..off + 8].copy_from_slice(&v.to_le_bytes());
    }

    /// Load the program (needs CAP_SYS_ADMIN, or CAP_BPF and the like). The
    /// verifier's log is in the error when it refuses.
    pub fn load(prog: &[Insn]) -> Result<OwnedFd, String> {
        let bytes: Vec<u8> = prog.iter().flat_map(|i| i.to_bytes()).collect();
        let license = std::ffi::CString::new(LICENSE).expect("a fixed string");
        let mut log = vec![0u8; 16 * 1024];
        let mut a = [0u8; 128];
        put32(&mut a, 0, BPF_PROG_TYPE_CGROUP_DEVICE);
        put32(&mut a, 4, prog.len() as u32);
        put64(&mut a, 8, bytes.as_ptr() as u64);
        put64(&mut a, 16, license.as_ptr() as u64);
        put32(&mut a, 24, 1); // log_level
        put32(&mut a, 28, log.len() as u32);
        put64(&mut a, 32, log.as_mut_ptr() as u64);
        let name = PROG_NAME.as_bytes();
        a[48..48 + name.len()].copy_from_slice(name);
        put32(&mut a, 68, BPF_CGROUP_DEVICE); // expected_attach_type
        let fd = bpf(BPF_PROG_LOAD, &mut a);
        if fd < 0 {
            let e = std::io::Error::last_os_error();
            let n = log.iter().position(|b| *b == 0).unwrap_or(0);
            return Err(format!("loading the device program: {e}{}", if n > 0 { format!(" ({})", String::from_utf8_lossy(&log[..n]).trim()) } else { String::new() }));
        }
        // SAFETY: the kernel just returned this descriptor.
        Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
    }

    /// Attach `prog` to the cgroup open at `cgroup` (a directory fd), beside
    /// any other device program there (`BPF_F_ALLOW_MULTI`).
    pub fn attach(cgroup: &OwnedFd, prog: &OwnedFd) -> Result<(), String> {
        let mut a = [0u8; 128];
        put32(&mut a, 0, cgroup.as_raw_fd() as u32);
        put32(&mut a, 4, prog.as_raw_fd() as u32);
        put32(&mut a, 8, BPF_CGROUP_DEVICE);
        put32(&mut a, 12, ALLOW_MULTI);
        if bpf(BPF_PROG_ATTACH, &mut a) < 0 {
            return Err(format!("attaching the device program: {}", std::io::Error::last_os_error()));
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub use sys::{attach, load, ALLOW_MULTI};

#[cfg(test)]
mod tests {
    use super::*;

    const RW: u32 = ACC_READ | ACC_WRITE;

    #[test]
    fn only_terminals_are_refused_and_the_own_pty_is_open() {
        let own = (136, 7);
        let p = program(Some(own));
        let open = |maj: u32, min: u32| run(&p, DEV_CHAR, RW, maj, min) == 1;
        // The own pty, /dev/tty, /dev/ptmx and everything not a terminal.
        assert!(open(136, 7), "the own pty");
        for (maj, min) in [(5, 0), (5, 2), (1, 3), (1, 5), (1, 8), (1, 9), (10, 229), (10, 200), (10, 232), (226, 128), (116, 0), (188, 0), (166, 0), (180, 0), (13, 64), (195, 0)] {
            assert!(open(maj, min), "{maj}:{min} stays open (null, zero, random, urandom, fuse, tun, kvm, dri, sound, ttyUSB, ttyACM, usb, input, nvidia)");
        }
        // Every other terminal, by read and by write.
        for (maj, min) in [(136, 8), (136, 0), (137, 7), (143, 255), (4, 0), (4, 1), (4, 64), (5, 1), (7, 0), (7, 128), (2, 0), (3, 0)] {
            for acc in [ACC_READ, ACC_WRITE, RW, ACC_MKNOD] {
                assert_eq!(run(&p, DEV_CHAR, acc, maj, min), 0, "{maj}:{min} access {acc} refused");
            }
        }
        // Block devices aren't terminals.
        assert_eq!(run(&p, DEV_BLOCK, RW, 136, 8), 1);
        assert_eq!(run(&p, DEV_BLOCK, RW, 4, 0), 1);
    }

    #[test]
    fn a_session_without_a_terminal_opens_no_pty_slave() {
        let p = program(None);
        for min in [0, 7, 255] {
            assert_eq!(run(&p, DEV_CHAR, ACC_READ | ACC_WRITE, 136, min), 0);
        }
        assert_eq!(run(&p, DEV_CHAR, ACC_READ | ACC_WRITE, 5, 2), 1, "/dev/ptmx");
        assert_eq!(run(&p, DEV_CHAR, ACC_READ | ACC_WRITE, 5, 0), 1, "/dev/tty");
        assert_eq!(run(&p, DEV_CHAR, ACC_READ | ACC_WRITE, 1, 3), 1, "/dev/null");
    }

    #[test]
    fn a_pty_numbered_past_255_keeps_major_136_and_its_whole_number() {
        // A pty slave is major 136 with its number as the minor (20 bits):
        // /dev/pts/300 is 136:300 and /dev/pts/1024 is 136:1024. The own
        // pty is matched by the whole number, never its low 8 bits.
        for n in [300u32, 1024] {
            let p = program(Some((136, n)));
            assert_eq!(run(&p, DEV_CHAR, ACC_READ, 136, n), 1, "/dev/pts/{n} itself");
            for other in [n & 0xff, n + 1, n - 1, n >> 8, 0, 1_048_575] {
                assert_eq!(run(&p, DEV_CHAR, ACC_READ, 136, other), 0, "own /dev/pts/{n}: /dev/pts/{other} refused");
            }
            for maj in 137..=143 {
                assert_eq!(run(&p, DEV_CHAR, ACC_READ, maj, n & 0xff), 0, "own /dev/pts/{n}: {maj}:{} refused", n & 0xff);
            }
        }
    }

    #[test]
    fn the_program_is_small_and_ends_in_exits() {
        let p = program(Some((136, 1)));
        assert!(p.len() < 32, "{} instructions", p.len());
        assert_eq!(p.iter().filter(|i| i.code == EXIT).count(), 2);
        assert!(PROG_NAME.len() < 16);
    }

    /// The hypervisor consoles (229, `hvc*`) and the low-density serial
    /// ports (204, `ttyAMA*`) are terminals too: refused, read and write.
    #[test]
    fn hvc_and_low_density_serial_consoles_are_refused() {
        let p = program(Some((136, 7)));
        for (maj, min) in [(229, 0), (229, 7), (204, 64), (204, 0)] {
            for acc in [ACC_READ, ACC_WRITE, ACC_READ | ACC_WRITE] {
                assert_eq!(run(&p, DEV_CHAR, acc, maj, min), 0, "{maj}:{min}");
            }
        }
        assert_eq!(run(&p, DEV_BLOCK, ACC_READ, 229, 0), 1, "block devices aren't terminals");
    }

    /// The program's exact bytes, for an own pty (136:7) and for none: any
    /// change to what the kernel runs shows up here, in review (the
    /// program is built per scope, so this stands in for a hash pin).
    #[test]
    fn the_programs_exact_bytes() {
        let bytes = |p: Vec<Insn>| p.iter().map(|i| i.to_bytes()).collect::<Vec<[u8; 8]>>();
        let own: Vec<[u8; 8]> = vec![
            [0x61, 0x12, 0, 0, 0, 0, 0, 0],       // r2 = access_type
            [0x54, 0x02, 0, 0, 0xff, 0xff, 0, 0], // r2 &= 0xffff (the type)
            [0x55, 0x02, 15, 0, 2, 0, 0, 0],      // not a char device: allow
            [0x61, 0x13, 4, 0, 0, 0, 0, 0],       // r3 = major
            [0x61, 0x14, 8, 0, 0, 0, 0, 0],       // r4 = minor (all 32 bits)
            [0x15, 0x03, 11, 0, 5, 0, 0, 0],      // major 5: /dev/console?
            [0x15, 0x03, 13, 0, 2, 0, 0, 0],      // majors 2, 3, 4, 7, 204, 229: refuse
            [0x15, 0x03, 12, 0, 3, 0, 0, 0],
            [0x15, 0x03, 11, 0, 4, 0, 0, 0],
            [0x15, 0x03, 10, 0, 7, 0, 0, 0],
            [0x15, 0x03, 9, 0, 204, 0, 0, 0],
            [0x15, 0x03, 8, 0, 229, 0, 0, 0],
            [0xa5, 0x03, 5, 0, 136, 0, 0, 0],     // below 136: allow
            [0x25, 0x03, 4, 0, 143, 0, 0, 0],     // above 143: allow
            [0x55, 0x03, 5, 0, 136, 0, 0, 0],     // not the own major: refuse
            [0x55, 0x04, 4, 0, 7, 0, 0, 0],       // not the own minor: refuse
            [0x05, 0x00, 1, 0, 0, 0, 0, 0],       // the own pty: allow
            [0x15, 0x04, 2, 0, 1, 0, 0, 0],       // 5:1 (console): refuse
            [0xb7, 0x00, 0, 0, 1, 0, 0, 0],       // allow: r0 = 1
            [0x95, 0, 0, 0, 0, 0, 0, 0],
            [0xb7, 0x00, 0, 0, 0, 0, 0, 0], // refuse: r0 = 0
            [0x95, 0, 0, 0, 0, 0, 0, 0],
        ];
        assert_eq!(bytes(program(Some((136, 7)))), own);
        let none: Vec<[u8; 8]> = vec![
            [0x61, 0x12, 0, 0, 0, 0, 0, 0],
            [0x54, 0x02, 0, 0, 0xff, 0xff, 0, 0],
            [0x55, 0x02, 13, 0, 2, 0, 0, 0],
            [0x61, 0x13, 4, 0, 0, 0, 0, 0],
            [0x61, 0x14, 8, 0, 0, 0, 0, 0],
            [0x15, 0x03, 9, 0, 5, 0, 0, 0],
            [0x15, 0x03, 11, 0, 2, 0, 0, 0],
            [0x15, 0x03, 10, 0, 3, 0, 0, 0],
            [0x15, 0x03, 9, 0, 4, 0, 0, 0],
            [0x15, 0x03, 8, 0, 7, 0, 0, 0],
            [0x15, 0x03, 7, 0, 204, 0, 0, 0],
            [0x15, 0x03, 6, 0, 229, 0, 0, 0],
            [0xa5, 0x03, 3, 0, 136, 0, 0, 0],
            [0x25, 0x03, 2, 0, 143, 0, 0, 0],
            [0x05, 0x00, 3, 0, 0, 0, 0, 0], // a pty slave, and no own pty: refuse
            [0x15, 0x04, 2, 0, 1, 0, 0, 0],
            [0xb7, 0x00, 0, 0, 1, 0, 0, 0],
            [0x95, 0, 0, 0, 0, 0, 0, 0],
            [0xb7, 0x00, 0, 0, 0, 0, 0, 0],
            [0x95, 0, 0, 0, 0, 0, 0, 0],
        ];
        assert_eq!(bytes(program(None)), none);
        assert_eq!((LICENSE, PROG_NAME), ("Dual MIT/GPL", "k2_agent_ttys"));
    }
}
