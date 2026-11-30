// SPDX-License-Identifier: MIT OR GPL-2.0
//! Checks on program bytes that follow the return register (r0) along
//! every path: which values a program can return from a given instruction.
//! Used on the committed objects (tests) and on the kernel's translated
//! dump of a loaded program (the root box tests), which is why it reads
//! raw instructions of any kind, not only the ones the builder emits.

use std::collections::{BTreeSet, HashSet};

use super::asm::Insn;

const CLASS_LD: u8 = 0;
const CLASS_LDX: u8 = 1;
const CLASS_JMP: u8 = 5;
const CLASS_JMP32: u8 = 6;
const CLASS_ALU: u8 = 4;
const CLASS_ALU64: u8 = 7;
const OP_JA: u8 = 0x00;
const OP_CALL: u8 = 0x80;
const OP_EXIT: u8 = 0x90;
const OP_MOV: u8 = 0xb0;
const SRC_X: u8 = 0x08;
/// `BPF_ATOMIC` mode, `BPF_FETCH` flag.
const MODE_ATOMIC: u8 = 0xc0;
const ATOMIC_FETCH: i32 = 0x01;

/// What r0 holds: a known constant, or unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum R0 {
    Known(i64),
    Unknown,
}

/// Every value r0 holds at an exit reachable from `from`, following both
/// sides of every branch. An exit where r0 isn't a constant set on that
/// path is an error naming the exit.
pub fn exit_values(insns: &[Insn], from: usize) -> Result<BTreeSet<i64>, String> {
    let mut out = BTreeSet::new();
    let mut seen: HashSet<(usize, R0)> = HashSet::new();
    let mut todo = vec![(from, R0::Unknown)];
    while let Some((pc, r0)) = todo.pop() {
        if !seen.insert((pc, r0)) {
            continue;
        }
        let i = *insns.get(pc).ok_or_else(|| format!("a path runs off the end at {pc}"))?;
        let class = i.code & 7;
        let op = i.code & 0xf0;
        let writes_r0 = i.dst() == 0;
        match class {
            CLASS_JMP | CLASS_JMP32 => {
                if class == CLASS_JMP && op == OP_EXIT {
                    match r0 {
                        R0::Known(v) => {
                            out.insert(v);
                        }
                        R0::Unknown => return Err(format!("the exit at {pc} returns a value not set on its path")),
                    }
                    continue;
                }
                if class == CLASS_JMP && op == OP_CALL {
                    todo.push((pc + 1, R0::Unknown));
                    continue;
                }
                let off = if class == CLASS_JMP32 && op == OP_JA { i.imm as i64 } else { i.off as i64 };
                let target = pc as i64 + 1 + off;
                if target < 0 {
                    return Err(format!("a jump at {pc} before the start"));
                }
                todo.push((target as usize, r0));
                if op != OP_JA {
                    todo.push((pc + 1, r0));
                }
            }
            CLASS_ALU | CLASS_ALU64 => {
                let next = if !writes_r0 {
                    r0
                } else if op == OP_MOV && i.code & SRC_X == 0 && i.off == 0 {
                    R0::Known(if class == CLASS_ALU64 { i.imm as i64 } else { i.imm as u32 as i64 })
                } else {
                    R0::Unknown
                };
                todo.push((pc + 1, next));
            }
            CLASS_LD => {
                // A 64-bit load takes two slots.
                let next = if writes_r0 { R0::Unknown } else { r0 };
                todo.push((pc + 2, next));
            }
            CLASS_LDX => todo.push((pc + 1, if writes_r0 { R0::Unknown } else { r0 })),
            _ => {
                // ST / STX write memory; an atomic with FETCH writes its src.
                let fetch_into_r0 = i.code & 0xe0 == MODE_ATOMIC && i.imm & ATOMIC_FETCH != 0 && i.src() == 0;
                todo.push((pc + 1, if fetch_into_r0 { R0::Unknown } else { r0 }));
            }
        }
    }
    Ok(out)
}

/// Instructions from raw bytes (a translated dump).
pub fn insns_of(bytes: &[u8]) -> Result<Vec<Insn>, String> {
    if !bytes.len().is_multiple_of(8) {
        return Err("not whole instructions".into());
    }
    Ok(bytes.chunks(8).map(Insn::from_bytes).collect())
}
