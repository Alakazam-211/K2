//! Tests only: runs a patched program against fake kernel memory, fake
//! maps and a fake "current cgroup at level L", for exactly the
//! instructions and helpers the builder emits. Every unknown opcode,
//! helper or address is a panic (a test failure), never a guess.

use std::collections::HashMap;

use super::asm::*;

const STACK_BASE: u64 = 0x7000_0000_0000;
const STACK_SIZE: usize = 512;
const CTX_BASE: u64 = 0x6000_0000_0000;
const VALUE_BASE: u64 = 0x5000_0000_0000;
/// The fake descriptor of map i of [`MapRef::ALL`].
pub const MAP_FD_BASE: i32 = 100;

#[derive(Clone, Debug)]
pub enum Map {
    Hash { key: usize, value: usize, entries: HashMap<Vec<u8>, usize> },
    Array { entries: Vec<usize> },
}

/// The world a program runs in.
pub struct World {
    pub ctx: Vec<u8>,
    /// Kernel memory `probe_read_kernel` may read: address → byte.
    pub kmem: HashMap<u64, u8>,
    /// `bpf_get_current_ancestor_cgroup_id(level)`.
    pub ancestors: Vec<u64>,
    maps: HashMap<MapRef, Map>,
    /// Map values, each its own region at `VALUE_BASE + i * 0x1000`.
    values: Vec<Vec<u8>>,
    pub helper_calls: Vec<i32>,
}

impl World {
    pub fn new(num_tags: usize) -> Self {
        let mut w = World { ctx: Vec::new(), kmem: HashMap::new(), ancestors: Vec::new(), maps: HashMap::new(), values: Vec::new(), helper_calls: Vec::new() };
        let tags: Vec<usize> = (0..num_tags).map(|_| w.region(4)).collect();
        w.maps.insert(MapRef::NumTags, Map::Array { entries: tags });
        let h = w.region(super::progs::HEALTH_VALUE_SIZE as usize);
        w.maps.insert(MapRef::Health, Map::Array { entries: vec![h] });
        w.maps.insert(MapRef::ScopeAgent, Map::Hash { key: 8, value: super::progs::SCOPE_AGENT_VALUE_SIZE as usize, entries: HashMap::new() });
        w.maps.insert(MapRef::AllowSock, Map::Hash { key: 16, value: 4, entries: HashMap::new() });
        w
    }

    fn region(&mut self, size: usize) -> usize {
        self.values.push(vec![0; size]);
        self.values.len() - 1
    }

    pub fn put_hash(&mut self, m: MapRef, key: &[u8], value: &[u8]) {
        let r = self.region(value.len());
        self.values[r].copy_from_slice(value);
        match self.maps.get_mut(&m).expect("a map") {
            Map::Hash { key: ks, value: vs, entries } => {
                assert_eq!((key.len(), value.len()), (*ks, *vs), "{m:?}'s key and value sizes");
                entries.insert(key.to_vec(), r);
            }
            Map::Array { .. } => panic!("{m:?} is an array"),
        }
    }

    /// An enforcing scope (flags 0).
    pub fn enrol(&mut self, scope: u64, agent: u32) {
        self.put_hash(MapRef::ScopeAgent, &scope.to_le_bytes(), &super::scope_value(agent, 0));
    }

    /// A record scope ([`super::progs::FLAG_RECORD`]).
    pub fn enrol_record(&mut self, scope: u64, agent: u32) {
        self.put_hash(MapRef::ScopeAgent, &scope.to_le_bytes(), &super::scope_value(agent, super::progs::FLAG_RECORD as u32));
    }

    pub fn allow_sock(&mut self, agent: u32, dev: u32, ino: u64) {
        self.put_hash(MapRef::AllowSock, &super::sock_key(agent, dev, ino), &1u32.to_le_bytes());
    }

    fn array_value(&self, m: MapRef, i: usize) -> &[u8] {
        match &self.maps[&m] {
            Map::Array { entries, .. } => &self.values[entries[i]],
            Map::Hash { .. } => panic!("{m:?} is a hash"),
        }
    }

    pub fn tag(&self, n: usize) -> u32 {
        u32::from_le_bytes(self.array_value(MapRef::NumTags, n).try_into().unwrap())
    }

    pub fn set_tag(&mut self, n: usize, agent: u32) {
        let r = match &self.maps[&MapRef::NumTags] {
            Map::Array { entries, .. } => entries[n],
            Map::Hash { .. } => unreachable!(),
        };
        self.values[r].copy_from_slice(&agent.to_le_bytes());
    }

    pub fn counter(&self, off: i16) -> u64 {
        let v = self.array_value(MapRef::Health, 0);
        u64::from_le_bytes(v[off as usize..off as usize + 8].try_into().unwrap())
    }

    /// Put `bytes` at kernel address `at`.
    pub fn kput(&mut self, at: u64, bytes: &[u8]) {
        for (n, b) in bytes.iter().enumerate() {
            self.kmem.insert(at + n as u64, *b);
        }
    }

    fn lookup(&mut self, fd: i64, key: &[u8]) -> u64 {
        let m = MapRef::ALL[(fd - MAP_FD_BASE as i64) as usize];
        match &self.maps[&m] {
            Map::Hash { entries, .. } => entries.get(key).map(|r| VALUE_BASE + *r as u64 * 0x1000).unwrap_or(0),
            Map::Array { entries, .. } => {
                let i = u32::from_le_bytes(key[..4].try_into().unwrap()) as usize;
                entries.get(i).map(|r| VALUE_BASE + *r as u64 * 0x1000).unwrap_or(0)
            }
        }
    }

    fn key_size(&self, fd: i64) -> usize {
        match &self.maps[&MapRef::ALL[(fd - MAP_FD_BASE as i64) as usize]] {
            Map::Hash { key, .. } => *key,
            Map::Array { .. } => 4,
        }
    }
}

/// Values for the patch step: fake map descriptors, the given offsets and
/// constants.
pub fn values(offsets: &[(Field, u32)], scope_level: u32, host_pts_dev: u32) -> super::objects::Values {
    let mut v = super::objects::Values::default();
    for (n, m) in MapRef::ALL.iter().enumerate() {
        v.maps.insert(*m, MAP_FD_BASE + n as i32);
    }
    for (f, o) in offsets {
        v.offsets.insert(*f, *o);
    }
    v.consts.insert(Const::ScopeLevel, scope_level);
    v.consts.insert(Const::HostPtsDev, host_pts_dev);
    v
}

enum Place {
    Stack(usize),
    Ctx(usize),
    Value(usize, usize),
}

fn place(w: &World, addr: u64, size: usize) -> Place {
    if (STACK_BASE..STACK_BASE + STACK_SIZE as u64).contains(&addr) {
        let o = (addr - STACK_BASE) as usize;
        assert!(o + size <= STACK_SIZE, "a stack access past the frame");
        return Place::Stack(o);
    }
    if (CTX_BASE..CTX_BASE + 0x1000).contains(&addr) {
        let o = (addr - CTX_BASE) as usize;
        assert!(o + size <= w.ctx.len(), "a context access past its end");
        return Place::Ctx(o);
    }
    if addr >= VALUE_BASE && addr < VALUE_BASE + (w.values.len() as u64) * 0x1000 {
        let r = ((addr - VALUE_BASE) / 0x1000) as usize;
        let o = ((addr - VALUE_BASE) % 0x1000) as usize;
        assert!(o + size <= w.values[r].len(), "a map value access past its end");
        return Place::Value(r, o);
    }
    panic!("an access to {addr:#x}, which is no program memory")
}

fn load(w: &World, stack: &[u8], addr: u64, size: usize) -> u64 {
    let bytes: Vec<u8> = match place(w, addr, size) {
        Place::Stack(o) => stack[o..o + size].to_vec(),
        Place::Ctx(o) => w.ctx[o..o + size].to_vec(),
        Place::Value(r, o) => w.values[r][o..o + size].to_vec(),
    };
    let mut b = [0u8; 8];
    b[..size].copy_from_slice(&bytes);
    u64::from_le_bytes(b)
}

fn store(w: &mut World, stack: &mut [u8], addr: u64, size: usize, v: u64) {
    let b = v.to_le_bytes();
    match place(w, addr, size) {
        Place::Stack(o) => stack[o..o + size].copy_from_slice(&b[..size]),
        Place::Ctx(_) => panic!("a store into the context"),
        Place::Value(r, o) => w.values[r][o..o + size].copy_from_slice(&b[..size]),
    }
}

/// Run `prog`; the return value (r0).
pub fn run(prog: &[Insn], w: &mut World) -> i64 {
    let mut stack = vec![0u8; STACK_SIZE];
    let mut r = [0u64; 11];
    r[1] = CTX_BASE;
    r[10] = STACK_BASE + STACK_SIZE as u64;
    let mut pc = 0usize;
    for _ in 0..10_000 {
        let i = *prog.get(pc).unwrap_or_else(|| panic!("ran off the end at {pc}"));
        let (d, s) = (i.dst() as usize, i.src() as usize);
        let jump = |c: bool| if c { (pc as i64 + 1 + i.off as i64) as usize } else { pc + 1 };
        pc = match i.code {
            LDX_W => {
                r[d] = load(w, &stack, r[s].wrapping_add(i.off as i64 as u64), 4);
                pc + 1
            }
            LDX_DW => {
                r[d] = load(w, &stack, r[s].wrapping_add(i.off as i64 as u64), 8);
                pc + 1
            }
            STX_W => {
                store(w, &mut stack, r[d].wrapping_add(i.off as i64 as u64), 4, r[s]);
                pc + 1
            }
            STX_DW => {
                store(w, &mut stack, r[d].wrapping_add(i.off as i64 as u64), 8, r[s]);
                pc + 1
            }
            ST_W => {
                store(w, &mut stack, r[d].wrapping_add(i.off as i64 as u64), 4, i.imm as u32 as u64);
                pc + 1
            }
            ATOMIC_DW => {
                assert_eq!(i.imm, ATOMIC_ADD);
                let a = r[d].wrapping_add(i.off as i64 as u64);
                let v = load(w, &stack, a, 8).wrapping_add(r[s]);
                store(w, &mut stack, a, 8, v);
                pc + 1
            }
            LD_IMM64 => {
                assert_eq!(i.src(), PSEUDO_MAP_FD, "only map loads");
                r[d] = i.imm as i64 as u64;
                pc + 2
            }
            MOV64_K => {
                r[d] = i.imm as i64 as u64;
                pc + 1
            }
            MOV64_X => {
                r[d] = r[s];
                pc + 1
            }
            ADD64_K => {
                r[d] = r[d].wrapping_add(i.imm as i64 as u64);
                pc + 1
            }
            AND32_K => {
                r[d] = (r[d] as u32 & i.imm as u32) as u64;
                pc + 1
            }
            JA => jump(true),
            JEQ_K => jump(r[d] == i.imm as i64 as u64),
            JNE_K => jump(r[d] != i.imm as i64 as u64),
            JGT_K => jump(r[d] > i.imm as i64 as u64),
            JLT_K => jump(r[d] < i.imm as i64 as u64),
            JEQ_X => jump(r[d] == r[s]),
            JNE_X => jump(r[d] != r[s]),
            JNE32_K => jump(r[d] as u32 != i.imm as u32),
            CALL => {
                w.helper_calls.push(i.imm);
                r[0] = match i.imm {
                    HELPER_MAP_LOOKUP => {
                        let ks = w.key_size(r[1] as i64);
                        let key: Vec<u8> = (0..ks).map(|n| load(w, &stack, r[2] + n as u64, 1) as u8).collect();
                        w.lookup(r[1] as i64, &key)
                    }
                    HELPER_CURRENT_ANCESTOR_CGROUP_ID => w.ancestors.get(r[1] as usize).copied().unwrap_or(0),
                    // bpf_get_current_cgroup_id: the caller's own (deepest) cgroup.
                    // The programs never call it; a bite that swaps it in must
                    // fail on what it does, not on the interpreter.
                    80 => w.ancestors.last().copied().unwrap_or(0),
                    HELPER_PROBE_READ_KERNEL => {
                        let (dst, size, src) = (r[1], r[2] as usize, r[3]);
                        let got: Option<Vec<u8>> = (0..size).map(|n| w.kmem.get(&(src + n as u64)).copied()).collect();
                        let ok = got.is_some();
                        let bytes = got.unwrap_or_else(|| vec![0; size]);
                        for (n, b) in bytes.iter().enumerate() {
                            store(w, &mut stack, dst + n as u64, 1, *b as u64);
                        }
                        if ok {
                            0
                        } else {
                            (-14i64) as u64
                        }
                    }
                    h => panic!("helper {h} is not one the programs use"),
                };
                // Calls clobber r1-r5.
                for x in r.iter_mut().take(6).skip(1) {
                    *x = 0xdead_beef;
                }
                pc + 1
            }
            EXIT => return r[0] as i64,
            c => panic!("opcode {c:#x} at {pc} is not one the builder emits"),
        };
    }
    panic!("the program ran 10,000 instructions")
}
