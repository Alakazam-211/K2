// SPDX-License-Identifier: MIT OR GPL-2.0
//! A small eBPF assembler for the kernel checks' programs
//! ([`super::progs`]): instructions with a comment each, forward labels,
//! and patch sites the loader fills in on the box ([`Site`]).
//!
//! Only the instructions the programs use are here. The output is the
//! instruction bytes (what gets committed and hashed), a listing (one line
//! per instruction with its comment), and the patch table.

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
    pub fn from_bytes(b: &[u8]) -> Insn {
        Insn { code: b[0], regs: b[1], off: i16::from_le_bytes([b[2], b[3]]), imm: i32::from_le_bytes([b[4], b[5], b[6], b[7]]) }
    }
    pub fn dst(self) -> u8 {
        self.regs & 0xf
    }
    pub fn src(self) -> u8 {
        self.regs >> 4
    }
}

// Opcodes (class | size/op | mode/source).
pub const LDX_W: u8 = 0x61;
pub const LDX_DW: u8 = 0x79;
pub const STX_W: u8 = 0x63;
pub const STX_DW: u8 = 0x7b;
pub const ST_W: u8 = 0x62;
pub const ST_DW: u8 = 0x7a;
/// `BPF_STX | BPF_ATOMIC | BPF_DW` with `imm = BPF_ADD`: `lock *(u64 *)(dst + off) += src`.
pub const ATOMIC_DW: u8 = 0xdb;
pub const LD_IMM64: u8 = 0x18;
pub const MOV64_K: u8 = 0xb7;
pub const MOV64_X: u8 = 0xbf;
pub const ADD64_K: u8 = 0x07;
pub const AND32_K: u8 = 0x54;
pub const JA: u8 = 0x05;
pub const JEQ_K: u8 = 0x15;
pub const JNE_K: u8 = 0x55;
pub const JGT_K: u8 = 0x25;
pub const JLT_K: u8 = 0xa5;
pub const JEQ_X: u8 = 0x1d;
pub const JNE_X: u8 = 0x5d;
/// `BPF_JMP32 | BPF_JNE | BPF_K`: compares the low 32 bits.
pub const JNE32_K: u8 = 0x56;
pub const CALL: u8 = 0x85;
pub const EXIT: u8 = 0x95;

/// `BPF_PSEUDO_MAP_FD`: a 64-bit load whose `imm` is a map descriptor.
pub const PSEUDO_MAP_FD: u8 = 1;
/// `BPF_ADD` in an atomic instruction's `imm`.
pub const ATOMIC_ADD: i32 = 0x00;

/// Kernel helpers the programs call (`enum bpf_func_id`).
pub const HELPER_MAP_LOOKUP: i32 = 1;
pub const HELPER_PROBE_READ_KERNEL: i32 = 113;
pub const HELPER_CURRENT_ANCESTOR_CGROUP_ID: i32 = 123;

/// The maps a program refers to; the loader puts each one's descriptor in
/// at its sites.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MapRef {
    /// `SCOPE_AGENT`: scope cgroup id (u64) → agent id (u32).
    ScopeAgent,
    /// `NUM_TAGS`: pty number (u32) → agent id (u32), an array.
    NumTags,
    /// `ALLOW_SOCK`: (agent u32, dev u32, inode u64) → 1 (u32).
    AllowSock,
    /// `HEALTH`: one entry, three u64 counters.
    Health,
}

impl MapRef {
    pub const ALL: [MapRef; 4] = [MapRef::ScopeAgent, MapRef::NumTags, MapRef::AllowSock, MapRef::Health];
    pub fn name(self) -> &'static str {
        match self {
            MapRef::ScopeAgent => "scope_agent",
            MapRef::NumTags => "num_tags",
            MapRef::AllowSock => "allow_sock",
            MapRef::Health => "health",
        }
    }
}

/// A kernel struct member whose byte offset the loader reads from the
/// running kernel's BTF and writes into an `r += <offset>` site.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Field {
    /// `struct pts_fs_info.sb` (a pointer).
    PtsFsInfoSb,
    /// `struct super_block.s_dev` (`dev_t`, 4 bytes).
    SuperBlockDev,
    /// `struct sock.sk_cgrp_data` (a struct; the next field is inside it).
    SockCgrpData,
    /// `struct sock_cgroup_data.cgroup` (a pointer).
    SockCgroupDataCgroup,
    /// `struct cgroup.level` (an int).
    CgroupLevel,
    /// `struct cgroup.ancestors[L]`: the flexible array of pointers, at
    /// the scope level L (the loader adds `8 * L`).
    CgroupAncestorAtScopeLevel,
    /// `struct cgroup.kn` (a pointer).
    CgroupKn,
    /// `struct kernfs_node.id` (u64).
    KernfsNodeId,
    /// `struct unix_sock.path` (a struct; the next field is inside it).
    UnixSockPath,
    /// `struct path.dentry` (a pointer).
    PathDentry,
    /// `struct dentry.d_inode` (a pointer).
    DentryInode,
    /// `struct inode.i_ino` (unsigned long, 8 bytes).
    InodeIno,
    /// `struct inode.i_sb` (a pointer).
    InodeSb,
    /// `struct socket.sk` (a pointer).
    SocketSk,
}

impl Field {
    pub const ALL: [Field; 14] = [
        Field::PtsFsInfoSb,
        Field::SuperBlockDev,
        Field::SockCgrpData,
        Field::SockCgroupDataCgroup,
        Field::CgroupLevel,
        Field::CgroupAncestorAtScopeLevel,
        Field::CgroupKn,
        Field::KernfsNodeId,
        Field::UnixSockPath,
        Field::PathDentry,
        Field::DentryInode,
        Field::InodeIno,
        Field::InodeSb,
        Field::SocketSk,
    ];
    /// (struct, member) in the kernel's BTF.
    pub fn btf_name(self) -> (&'static str, &'static str) {
        match self {
            Field::PtsFsInfoSb => ("pts_fs_info", "sb"),
            Field::SuperBlockDev => ("super_block", "s_dev"),
            Field::SockCgrpData => ("sock", "sk_cgrp_data"),
            Field::SockCgroupDataCgroup => ("sock_cgroup_data", "cgroup"),
            Field::CgroupLevel => ("cgroup", "level"),
            Field::CgroupAncestorAtScopeLevel => ("cgroup", "ancestors"),
            Field::CgroupKn => ("cgroup", "kn"),
            Field::KernfsNodeId => ("kernfs_node", "id"),
            Field::UnixSockPath => ("unix_sock", "path"),
            Field::PathDentry => ("path", "dentry"),
            Field::DentryInode => ("dentry", "d_inode"),
            Field::InodeIno => ("inode", "i_ino"),
            Field::InodeSb => ("inode", "i_sb"),
            Field::SocketSk => ("socket", "sk"),
        }
    }
    /// What the member must be in BTF for the program's read to be right.
    pub fn shape(self) -> Shape {
        match self {
            Field::PtsFsInfoSb
            | Field::SockCgroupDataCgroup
            | Field::CgroupKn
            | Field::PathDentry
            | Field::DentryInode
            | Field::InodeSb
            | Field::SocketSk => Shape::Pointer,
            Field::SuperBlockDev | Field::CgroupLevel => Shape::Int(4),
            Field::KernfsNodeId | Field::InodeIno => Shape::Int(8),
            Field::SockCgrpData | Field::UnixSockPath => Shape::Struct,
            Field::CgroupAncestorAtScopeLevel => Shape::FlexPointerArray,
        }
    }
}

/// The BTF shape a [`Field`] must have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Pointer,
    /// An integer (or enum) of this many bytes.
    Int(u32),
    /// A struct member (only its offset is used).
    Struct,
    /// A flexible array (no elements declared) of pointers, the struct's last member.
    FlexPointerArray,
}

/// A value the loader writes at load time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Const {
    /// The scope level in the cgroup tree (the root is 0; an agent's scope is 3).
    ScopeLevel,
    /// The host devpts instance's `s_dev`, in the kernel's encoding.
    HostPtsDev,
}

/// What the loader writes at a site.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Patch {
    /// A 64-bit load (two instructions): `imm` = the map's descriptor.
    Map(MapRef),
    /// `rX += imm` (`ADD64_K`): `imm` = the member's offset (0..=65535).
    Offset(Field),
    /// `MOV64_K`, `JNE32_K` or `JLT_K`: `imm` = the value.
    Value(Const),
}

/// One row of a program's patch table: the instruction index, the opcode
/// the loader must find there before it writes anything, and what it writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Site {
    pub at: u16,
    pub code: u8,
    pub patch: Patch,
}

/// A jump target, made by [`Asm::label`] and placed by [`Asm::mark`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Label(usize);

/// A register.
pub type Reg = u8;
pub const R0: Reg = 0;
pub const R1: Reg = 1;
pub const R2: Reg = 2;
pub const R3: Reg = 3;
pub const R6: Reg = 6;
pub const R7: Reg = 7;
pub const R8: Reg = 8;
pub const R9: Reg = 9;
pub const R10: Reg = 10;

/// An assembled program: its instructions, one comment per instruction
/// (the second slot of a 64-bit load says so), and its patch table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub name: &'static str,
    pub insns: Vec<Insn>,
    pub comments: Vec<String>,
    pub sites: Vec<Site>,
}

impl Program {
    pub fn bytes(&self) -> Vec<u8> {
        self.insns.iter().flat_map(|i| i.to_bytes()).collect()
    }

    /// One line per instruction: index, bytes, comment; then the patch table.
    pub fn listing(&self) -> String {
        let mut s = format!("# {} ({} instructions)\n", self.name, self.insns.len());
        for (n, (i, c)) in self.insns.iter().zip(&self.comments).enumerate() {
            let b = i.to_bytes();
            s.push_str(&format!(
                "{n:4}: {:02x} {:02x} {:02x} {:02x} {:02x} {:02x} {:02x} {:02x}  {c}\n",
                b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]
            ));
        }
        s.push_str("# patch table: instruction, opcode found there, what the loader writes\n");
        for site in &self.sites {
            s.push_str(&format!("{:4}: {:02x}  {:?}\n", site.at, site.code, site.patch));
        }
        s
    }
}

enum Item {
    Op(Insn, String),
    Jump { code: u8, dst: Reg, src: Reg, imm: i32, to: Label, comment: String },
    Mark(Label),
}

/// Builds a [`Program`]. Jumps go forward only (no loops).
pub struct Asm {
    name: &'static str,
    items: Vec<Item>,
    labels: usize,
    /// (item index, patch): resolved to instruction indexes at the end.
    sites: Vec<(usize, Patch)>,
}

fn regs(dst: Reg, src: Reg) -> u8 {
    dst | (src << 4)
}

impl Asm {
    pub fn new(name: &'static str) -> Self {
        Asm { name, items: Vec::new(), labels: 0, sites: Vec::new() }
    }

    pub fn label(&mut self) -> Label {
        self.labels += 1;
        Label(self.labels - 1)
    }

    pub fn mark(&mut self, l: Label) {
        self.items.push(Item::Mark(l));
    }

    fn op(&mut self, code: u8, dst: Reg, src: Reg, off: i16, imm: i32, c: &str) {
        self.items.push(Item::Op(Insn { code, regs: regs(dst, src), off, imm }, c.to_string()));
    }

    fn site(&mut self, p: Patch) {
        self.sites.push((self.items.len(), p));
    }

    pub fn ldx_w(&mut self, dst: Reg, src: Reg, off: i16, c: &str) {
        self.op(LDX_W, dst, src, off, 0, c);
    }
    pub fn ldx_dw(&mut self, dst: Reg, src: Reg, off: i16, c: &str) {
        self.op(LDX_DW, dst, src, off, 0, c);
    }
    pub fn stx_w(&mut self, dst: Reg, off: i16, src: Reg, c: &str) {
        self.op(STX_W, dst, src, off, 0, c);
    }
    pub fn stx_dw(&mut self, dst: Reg, off: i16, src: Reg, c: &str) {
        self.op(STX_DW, dst, src, off, 0, c);
    }
    pub fn st_w(&mut self, dst: Reg, off: i16, imm: i32, c: &str) {
        self.op(ST_W, dst, 0, off, imm, c);
    }
    pub fn st_dw(&mut self, dst: Reg, off: i16, imm: i32, c: &str) {
        self.op(ST_DW, dst, 0, off, imm, c);
    }
    pub fn atomic_add_dw(&mut self, dst: Reg, off: i16, src: Reg, c: &str) {
        self.op(ATOMIC_DW, dst, src, off, ATOMIC_ADD, c);
    }
    pub fn mov_k(&mut self, dst: Reg, imm: i32, c: &str) {
        self.op(MOV64_K, dst, 0, 0, imm, c);
    }
    pub fn mov_x(&mut self, dst: Reg, src: Reg, c: &str) {
        self.op(MOV64_X, dst, src, 0, 0, c);
    }
    pub fn add_k(&mut self, dst: Reg, imm: i32, c: &str) {
        self.op(ADD64_K, dst, 0, 0, imm, c);
    }
    pub fn and32_k(&mut self, dst: Reg, imm: i32, c: &str) {
        self.op(AND32_K, dst, 0, 0, imm, c);
    }
    pub fn call(&mut self, helper: i32, c: &str) {
        self.op(CALL, 0, 0, 0, helper, c);
    }
    pub fn exit(&mut self, c: &str) {
        self.op(EXIT, 0, 0, 0, 0, c);
    }

    /// `rX += <offset of field>` (a patch site).
    pub fn add_offset(&mut self, dst: Reg, f: Field, c: &str) {
        self.site(Patch::Offset(f));
        self.op(ADD64_K, dst, 0, 0, 0, c);
    }
    /// `rX = <value>` (a patch site).
    pub fn mov_value(&mut self, dst: Reg, v: Const, c: &str) {
        self.site(Patch::Value(v));
        self.op(MOV64_K, dst, 0, 0, 0, c);
    }
    /// `rX = <map>` (a 64-bit load, two instructions, a patch site).
    pub fn ld_map(&mut self, dst: Reg, m: MapRef, c: &str) {
        self.site(Patch::Map(m));
        self.op(LD_IMM64, dst, PSEUDO_MAP_FD, 0, 0, c);
        self.op(0, 0, 0, 0, 0, "(second half of the 64-bit load)");
    }

    pub fn jmp_k(&mut self, code: u8, dst: Reg, imm: i32, to: Label, c: &str) {
        self.items.push(Item::Jump { code, dst, src: 0, imm, to, comment: c.to_string() });
    }
    pub fn jmp_x(&mut self, code: u8, dst: Reg, src: Reg, to: Label, c: &str) {
        self.items.push(Item::Jump { code, dst, src, imm: 0, to, comment: c.to_string() });
    }
    /// A compare against a load-time value (a patch site).
    pub fn jmp_value(&mut self, code: u8, dst: Reg, v: Const, to: Label, c: &str) {
        self.site(Patch::Value(v));
        self.jmp_k(code, dst, 0, to, c);
    }
    pub fn ja(&mut self, to: Label, c: &str) {
        self.jmp_k(JA, 0, 0, to, c);
    }

    pub fn finish(self) -> Program {
        // Instruction index of every item, and of every label.
        let mut at_item = Vec::with_capacity(self.items.len());
        let mut at_label = vec![usize::MAX; self.labels];
        let mut n = 0usize;
        for it in &self.items {
            at_item.push(n);
            match it {
                Item::Mark(l) => at_label[l.0] = n,
                _ => n += 1,
            }
        }
        let mut insns = Vec::with_capacity(n);
        let mut comments = Vec::with_capacity(n);
        for it in self.items {
            match it {
                Item::Mark(_) => {}
                Item::Op(i, c) => {
                    insns.push(i);
                    comments.push(c);
                }
                Item::Jump { code, dst, src, imm, to, comment } => {
                    let here = insns.len();
                    let target = at_label[to.0];
                    assert!(target != usize::MAX, "{}: a jump to a label never placed", self.name);
                    assert!(target > here, "{}: jumps go forward only", self.name);
                    let off = i16::try_from(target - here - 1).expect("a short jump");
                    insns.push(Insn { code, regs: regs(dst, src), off, imm });
                    comments.push(comment);
                }
            }
        }
        let sites = self
            .sites
            .iter()
            .map(|(item, patch)| {
                let at = at_item[*item];
                Site { at: u16::try_from(at).expect("a small program"), code: insns[at].code, patch: *patch }
            })
            .collect();
        Program { name: self.name, insns, comments, sites }
    }
}
