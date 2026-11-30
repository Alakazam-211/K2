//! A small reader for the kernel's BTF (`/sys/kernel/btf/vmlinux`): enough
//! to find a function's type id (a tracing program's attach point) with its
//! argument count, and a struct member's byte offset with its shape (the
//! kernel checks' patch sites, [`super::asm::Field`]).
//!
//! Every offset and length is checked; bad input is an error, never a
//! panic or a large allocation. A struct or function name found twice is an
//! error (never "the first one wins"). Members inside anonymous structs and
//! unions are found; bitfields are refused.

use std::collections::HashMap;

use super::asm::Shape;

const BTF_MAGIC: u16 = 0xeb9f;
/// The largest BTF this reader takes (vmlinux BTF is ~6 MB).
pub const MAX_BTF: usize = 64 << 20;

const KIND_INT: u8 = 1;
const KIND_PTR: u8 = 2;
const KIND_ARRAY: u8 = 3;
const KIND_STRUCT: u8 = 4;
const KIND_UNION: u8 = 5;
const KIND_ENUM: u8 = 6;
const KIND_FWD: u8 = 7;
const KIND_TYPEDEF: u8 = 8;
const KIND_VOLATILE: u8 = 9;
const KIND_CONST: u8 = 10;
const KIND_RESTRICT: u8 = 11;
const KIND_FUNC: u8 = 12;
const KIND_FUNC_PROTO: u8 = 13;
const KIND_VAR: u8 = 14;
const KIND_DATASEC: u8 = 15;
const KIND_FLOAT: u8 = 16;
const KIND_DECL_TAG: u8 = 17;
const KIND_TYPE_TAG: u8 = 18;
const KIND_ENUM64: u8 = 19;

/// How deep typedef chains and nested anonymous members may go.
const MAX_DEPTH: usize = 32;

#[derive(Debug, Clone)]
struct Member {
    name_off: u32,
    ty: u32,
    bit_off: u32,
    bitfield_size: u32,
}

#[derive(Debug, Clone)]
struct Type {
    kind: u8,
    name_off: u32,
    size_or_type: u32,
    members: Vec<Member>,
    /// ARRAY: (element type, number of elements).
    array: Option<(u32, u32)>,
    /// FUNC_PROTO: number of parameters.
    params: u32,
}

pub struct Btf {
    /// Index = type id; id 0 is void.
    types: Vec<Type>,
    strings: Vec<u8>,
    /// Name → every struct (with a body) of that name.
    structs: HashMap<String, Vec<u32>>,
    /// Name → every FUNC of that name.
    funcs: HashMap<String, Vec<u32>>,
}

fn u16_at(d: &[u8], at: usize) -> Result<u16, String> {
    let end = at.checked_add(2).ok_or("BTF offset overflow")?;
    d.get(at..end).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or_else(|| format!("BTF truncated at {at}"))
}

fn u32_at(d: &[u8], at: usize) -> Result<u32, String> {
    let end = at.checked_add(4).ok_or("BTF offset overflow")?;
    d.get(at..end).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).ok_or_else(|| format!("BTF truncated at {at}"))
}

fn span(start: usize, len: usize, total: usize, what: &str) -> Result<(usize, usize), String> {
    let end = start.checked_add(len).ok_or_else(|| format!("BTF {what} overflows"))?;
    if end > total {
        return Err(format!("BTF {what} out of range"));
    }
    Ok((start, end))
}

impl Btf {
    pub fn parse(d: &[u8]) -> Result<Self, String> {
        if d.len() > MAX_BTF {
            return Err("BTF too large".into());
        }
        if u16_at(d, 0)? != BTF_MAGIC {
            return Err("not little-endian BTF (bad magic)".into());
        }
        if d.get(2) != Some(&1) {
            return Err(format!("BTF version {:?}, expected 1", d.get(2)));
        }
        let hdr_len = u32_at(d, 4)? as usize;
        if hdr_len < 24 {
            return Err("BTF header too short".into());
        }
        let type_off = u32_at(d, 8)? as usize;
        let type_len = u32_at(d, 12)? as usize;
        let str_off = u32_at(d, 16)? as usize;
        let str_len = u32_at(d, 20)? as usize;
        let tbase = hdr_len.checked_add(type_off).ok_or("BTF type offset overflows")?;
        let (tstart, tend) = span(tbase, type_len, d.len(), "type section")?;
        let sbase = hdr_len.checked_add(str_off).ok_or("BTF string offset overflows")?;
        let (sstart, send) = span(sbase, str_len, d.len(), "string section")?;
        let strings = d[sstart..send].to_vec();
        if strings.first().is_some_and(|b| *b != 0) {
            return Err("BTF strings don't start with an empty string".into());
        }

        let mut types = vec![Type { kind: 0, name_off: 0, size_or_type: 0, members: Vec::new(), array: None, params: 0 }];
        let mut at = tstart;
        while at < tend {
            if tend - at < 12 {
                return Err(format!("BTF type truncated at {at}"));
            }
            let name_off = u32_at(d, at)?;
            let info = u32_at(d, at + 4)?;
            let size_or_type = u32_at(d, at + 8)?;
            at += 12;
            let vlen = (info & 0xffff) as usize;
            let kind = ((info >> 24) & 0x1f) as u8;
            let kind_flag = info >> 31 == 1;
            let mut t = Type { kind, name_off, size_or_type, members: Vec::new(), array: None, params: 0 };
            let need = |n: usize| -> Result<usize, String> {
                let len = n.checked_mul(vlen).ok_or("BTF vlen overflows")?;
                span(at, len, tend, "type body").map(|(_, e)| e)
            };
            match kind {
                KIND_INT => at = span(at, 4, tend, "int")?.1,
                KIND_PTR | KIND_FWD | KIND_TYPEDEF | KIND_VOLATILE | KIND_CONST | KIND_RESTRICT | KIND_FUNC | KIND_FLOAT | KIND_TYPE_TAG => {}
                KIND_ARRAY => {
                    span(at, 12, tend, "array")?;
                    t.array = Some((u32_at(d, at)?, u32_at(d, at + 8)?));
                    at += 12;
                }
                KIND_STRUCT | KIND_UNION => {
                    let end = need(12)?;
                    t.members.reserve(vlen);
                    while at < end {
                        let m_off = u32_at(d, at + 8)?;
                        let (bit_off, bitfield_size) = if kind_flag { (m_off & 0x00ff_ffff, m_off >> 24) } else { (m_off, 0) };
                        t.members.push(Member { name_off: u32_at(d, at)?, ty: u32_at(d, at + 4)?, bit_off, bitfield_size });
                        at += 12;
                    }
                }
                KIND_ENUM => at = need(8)?,
                KIND_FUNC_PROTO => {
                    at = need(8)?;
                    t.params = vlen as u32;
                }
                KIND_VAR => at = span(at, 4, tend, "var")?.1,
                KIND_DATASEC => at = need(12)?,
                KIND_DECL_TAG => at = span(at, 4, tend, "decl tag")?.1,
                KIND_ENUM64 => at = need(12)?,
                other => return Err(format!("unknown BTF kind {other} at byte {at}")),
            }
            types.push(t);
        }
        if at != tend {
            return Err("BTF type section has trailing bytes".into());
        }

        let mut btf = Btf { types, strings, structs: HashMap::new(), funcs: HashMap::new() };
        for id in 1..btf.types.len() {
            let t = &btf.types[id];
            let name = btf.name(t.name_off)?.to_string();
            if name.is_empty() {
                continue;
            }
            if t.kind == KIND_STRUCT && t.size_or_type > 0 {
                btf.structs.entry(name).or_default().push(id as u32);
            } else if t.kind == KIND_FUNC {
                btf.funcs.entry(name).or_default().push(id as u32);
            }
        }
        Ok(btf)
    }

    fn name(&self, off: u32) -> Result<&str, String> {
        let s = self.strings.get(off as usize..).ok_or("BTF name offset out of range")?;
        let end = s.iter().position(|&b| b == 0).ok_or("BTF name not terminated")?;
        std::str::from_utf8(&s[..end]).map_err(|_| "BTF name not UTF-8".into())
    }

    fn ty(&self, id: u32) -> Result<&Type, String> {
        self.types.get(id as usize).ok_or_else(|| format!("BTF type id {id} out of range"))
    }

    /// Strip typedefs and qualifiers.
    fn resolve(&self, mut id: u32) -> Result<u32, String> {
        for _ in 0..MAX_DEPTH {
            let t = self.ty(id)?;
            if matches!(t.kind, KIND_TYPEDEF | KIND_VOLATILE | KIND_CONST | KIND_RESTRICT | KIND_TYPE_TAG) {
                id = t.size_or_type;
            } else {
                return Ok(id);
            }
        }
        Err("BTF typedef chain too deep".into())
    }

    fn one(list: Option<&Vec<u32>>, what: &str, name: &str) -> Result<u32, String> {
        match list.map(Vec::as_slice) {
            None | Some([]) => Err(format!("{what} {name} not in the kernel's BTF")),
            Some([id]) => Ok(*id),
            Some(_) => Err(format!("{what} {name} found more than once in the kernel's BTF")),
        }
    }

    /// A kernel function's type id (kind FUNC) and its number of
    /// parameters, for a tracing program's `attach_btf_id`.
    pub fn func(&self, name: &str) -> Result<(u32, u32), String> {
        let id = Self::one(self.funcs.get(name), "function", name)?;
        let proto = self.ty(self.ty(id)?.size_or_type)?;
        if proto.kind != KIND_FUNC_PROTO {
            return Err(format!("function {name} has no prototype"));
        }
        Ok((id, proto.params))
    }

    /// Every member named `member` reachable from `struct_id` without a
    /// name in between (direct, or inside anonymous structs and unions).
    fn find(&self, struct_id: u32, member: &str, base_bits: u32, depth: usize, out: &mut Vec<(u32, u32, u32, bool)>) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err("BTF anonymous members nest too deep".into());
        }
        let t = self.ty(struct_id)?;
        let last = t.members.len().saturating_sub(1);
        for (n, m) in t.members.iter().enumerate() {
            let bits = base_bits.checked_add(m.bit_off).ok_or("BTF member offset overflows")?;
            if m.name_off == 0 {
                let inner = self.resolve(m.ty)?;
                if matches!(self.ty(inner)?.kind, KIND_STRUCT | KIND_UNION) {
                    self.find(inner, member, bits, depth + 1, out)?;
                }
            } else if self.name(m.name_off)? == member {
                out.push((bits, m.ty, m.bitfield_size, depth == 0 && n == last));
            }
        }
        Ok(())
    }

    /// `struct <name>`'s member `<member>`: its byte offset, checked to
    /// have `shape`.
    pub fn member(&self, strukt: &str, member: &str, shape: Shape) -> Result<u32, String> {
        let id = Self::one(self.structs.get(strukt), "struct", strukt)?;
        let mut found = Vec::new();
        self.find(id, member, 0, 0, &mut found)?;
        let (bits, ty, bitfield, is_last) = match found.as_slice() {
            [] => return Err(format!("struct {strukt} has no member {member}")),
            [one] => *one,
            _ => return Err(format!("struct {strukt} has member {member} more than once")),
        };
        if bitfield != 0 || bits % 8 != 0 {
            return Err(format!("{strukt}.{member} is a bitfield"));
        }
        let t = self.ty(self.resolve(ty)?)?;
        let ok = match shape {
            Shape::Pointer => t.kind == KIND_PTR,
            Shape::Int(n) => matches!(t.kind, KIND_INT | KIND_ENUM | KIND_ENUM64) && t.size_or_type == n,
            Shape::Struct => matches!(t.kind, KIND_STRUCT | KIND_UNION),
            Shape::FlexPointerArray => match t.array {
                Some((elem, 0)) if t.kind == KIND_ARRAY && is_last => self.ty(self.resolve(elem)?)?.kind == KIND_PTR,
                _ => false,
            },
        };
        if !ok {
            return Err(format!("{strukt}.{member} is not {shape:?} in this kernel"));
        }
        Ok(bits / 8)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A BTF blob made by hand, for tests.
    pub(crate) struct Blob {
        strs: Vec<u8>,
        ty: Vec<u8>,
        next: u32,
    }

    impl Blob {
        pub(crate) fn new() -> Self {
            Blob { strs: vec![0], ty: Vec::new(), next: 1 }
        }
        fn s(&mut self, name: &str) -> u32 {
            if name.is_empty() {
                return 0;
            }
            let at = self.strs.len() as u32;
            self.strs.extend_from_slice(name.as_bytes());
            self.strs.push(0);
            at
        }
        fn w(&mut self, v: u32) {
            self.ty.extend_from_slice(&v.to_le_bytes());
        }
        fn head(&mut self, name: &str, kind: u8, vlen: u32, flag: bool, sot: u32) -> u32 {
            let n = self.s(name);
            self.w(n);
            self.w(((kind as u32) << 24) | vlen | if flag { 1 << 31 } else { 0 });
            self.w(sot);
            self.next += 1;
            self.next - 1
        }
        pub(crate) fn int(&mut self, name: &str, size: u32) -> u32 {
            let id = self.head(name, KIND_INT, 0, false, size);
            self.w(size * 8);
            id
        }
        pub(crate) fn ptr(&mut self, to: u32) -> u32 {
            self.head("", KIND_PTR, 0, false, to)
        }
        pub(crate) fn typedef(&mut self, name: &str, to: u32) -> u32 {
            self.head(name, KIND_TYPEDEF, 0, false, to)
        }
        pub(crate) fn array(&mut self, elem: u32, n: u32, index_ty: u32) -> u32 {
            let id = self.head("", KIND_ARRAY, 0, false, 0);
            self.w(elem);
            self.w(index_ty);
            self.w(n);
            id
        }
        /// Members: (name, type, bit offset, bitfield size).
        pub(crate) fn strukt(&mut self, name: &str, union: bool, size: u32, members: &[(&str, u32, u32, u32)]) -> u32 {
            let flag = members.iter().any(|m| m.3 != 0);
            let id = self.head(name, if union { KIND_UNION } else { KIND_STRUCT }, members.len() as u32, flag, size);
            for (n, t, off, bf) in members {
                let s = self.s(n);
                self.w(s);
                self.w(*t);
                self.w(if flag { (bf << 24) | off } else { *off });
            }
            id
        }
        pub(crate) fn func(&mut self, name: &str, params: &[u32]) -> u32 {
            let proto = self.head("", KIND_FUNC_PROTO, params.len() as u32, false, 0);
            for p in params {
                self.w(0);
                self.w(*p);
            }
            self.head(name, KIND_FUNC, 0, false, proto)
        }
        pub(crate) fn bytes(&self) -> Vec<u8> {
            let mut d = Vec::new();
            d.extend_from_slice(&BTF_MAGIC.to_le_bytes());
            d.push(1);
            d.push(0);
            d.extend_from_slice(&24u32.to_le_bytes());
            d.extend_from_slice(&0u32.to_le_bytes());
            d.extend_from_slice(&(self.ty.len() as u32).to_le_bytes());
            d.extend_from_slice(&(self.ty.len() as u32).to_le_bytes());
            d.extend_from_slice(&(self.strs.len() as u32).to_le_bytes());
            d.extend_from_slice(&self.ty);
            d.extend_from_slice(&self.strs);
            d
        }
    }

    fn sample() -> Vec<u8> {
        let mut b = Blob::new();
        let int = b.int("int", 4);
        let u32_ = b.int("unsigned int", 4);
        let dev_t = b.typedef("dev_t", u32_);
        let u64_ = b.int("long long unsigned int", 8);
        let p = b.ptr(int);
        let inner = b.strukt("inner", false, 16, &[("a", int, 0, 0), ("b", p, 64, 0)]);
        let anon = b.strukt("", true, 16, &[("in", inner, 0, 0), ("alt", u64_, 0, 0)]);
        let flex = b.array(p, 0, int);
        let fixed = b.array(p, 4, int);
        b.strukt("outer", false, 64, &[("x", dev_t, 0, 0), ("", anon, 64, 0), ("y", int, 192, 0), ("bits", int, 224, 3), ("fixed", fixed, 256, 0), ("tail", flex, 512, 0)]);
        b.strukt("dup", false, 4, &[("x", int, 0, 0)]);
        b.strukt("dup", false, 8, &[("x", int, 0, 0)]);
        b.func("f2", &[int, p]);
        b.func("twice", &[int]);
        b.func("twice", &[int]);
        b.bytes()
    }

    #[test]
    fn finds_direct_and_anonymous_members_with_their_shapes() {
        let btf = Btf::parse(&sample()).expect("parse");
        assert_eq!(btf.member("outer", "x", Shape::Int(4)), Ok(0), "a typedef'd u32");
        assert_eq!(btf.member("outer", "in", Shape::Struct), Ok(8), "inside an anonymous union");
        assert_eq!(btf.member("outer", "alt", Shape::Int(8)), Ok(8));
        assert_eq!(btf.member("inner", "b", Shape::Pointer), Ok(8));
        assert_eq!(btf.member("outer", "y", Shape::Int(4)), Ok(24));
        assert_eq!(btf.member("outer", "tail", Shape::FlexPointerArray), Ok(64));
        assert_eq!(btf.func("f2"), Ok((btf.funcs["f2"][0], 2)));
    }

    #[test]
    fn wrong_shapes_bitfields_duplicates_and_missing_names_are_errors() {
        let btf = Btf::parse(&sample()).expect("parse");
        assert!(btf.member("outer", "x", Shape::Int(8)).unwrap_err().contains("is not"));
        assert!(btf.member("outer", "x", Shape::Pointer).unwrap_err().contains("is not"));
        assert!(btf.member("outer", "fixed", Shape::FlexPointerArray).unwrap_err().contains("is not"), "an array with elements is not flexible");
        assert!(btf.member("outer", "bits", Shape::Int(4)).unwrap_err().contains("bitfield"));
        assert!(btf.member("dup", "x", Shape::Int(4)).unwrap_err().contains("more than once"));
        assert!(btf.func("twice").unwrap_err().contains("more than once"));
        assert!(btf.member("nope", "x", Shape::Int(4)).unwrap_err().contains("not in the kernel's BTF"));
        assert!(btf.member("outer", "nope", Shape::Int(4)).unwrap_err().contains("no member"));
        assert!(btf.func("nope").unwrap_err().contains("not in the kernel's BTF"));
    }

    #[test]
    fn bad_input_is_an_error_never_a_panic() {
        let good = sample();
        let mut bad_magic = good.clone();
        bad_magic[0] = 0;
        assert!(Btf::parse(&bad_magic).is_err());
        // Every truncation, and every single-byte change in the header.
        for n in 0..good.len() {
            let _ = Btf::parse(&good[..n]);
        }
        for at in 0..24 {
            for v in [0u8, 1, 0x7f, 0xff] {
                let mut d = good.clone();
                d[at] = v;
                let _ = Btf::parse(&d);
            }
        }
        // Huge lengths in the header.
        let mut d = good.clone();
        d[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Btf::parse(&d).is_err());
        let mut d = good.clone();
        d[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Btf::parse(&d).is_err());
        // A vlen that runs past the section.
        let mut b = Blob::new();
        let int = b.int("int", 4);
        b.strukt("s", false, 4, &[("x", int, 0, 0)]);
        let mut d = b.bytes();
        let info_at = 24 + 16 + 4; // the struct's info word
        d[info_at] = 0xff;
        d[info_at + 1] = 0xff;
        assert!(Btf::parse(&d).is_err());
    }
}
