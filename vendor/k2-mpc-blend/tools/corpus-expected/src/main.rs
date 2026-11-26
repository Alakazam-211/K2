//! A test checker, never shipped: reads each public corpus file with its own small reader (it
//! shares no code with the pack) and prints what `crates/blend/tests/corpus.rs` compares, as
//! `file<TAB>row...` lines for `crates/blend/tests/corpus/expected.tsv`.
//!
//! ```text
//! cargo run -q --locked --manifest-path tools/corpus-expected/Cargo.toml -- DIR > crates/blend/tests/corpus/expected.tsv
//! cargo run -q --locked --manifest-path tools/corpus-expected/Cargo.toml -- --check DIR crates/blend/tests/corpus/expected.tsv
//! ```
//!
//! DIR holds the files `scripts/fetch-corpus.sh` fetched. `--check` compares the rows with the
//! file named, byte for byte, lists the lines that differ, and fails on any difference or on a
//! folder that yields no row.
//!
//! Rows per file: its version, header form, storage and pointer size; one `id` row per data-block
//! (type code, name, library); one `object` row per object (data, parent, and its `loc` as the
//! float bits); one `holds` row per scene and collection (the objects and collections it holds).
//! Names are written as the pack's keys write them: whitespace, control characters, `%`, `/` and
//! bytes that aren't UTF-8 as %XX.
//!
//! The reader keeps the rules of the checker it replaces: a slice past the end is cut short (a
//! name, a block's body), while a number read past the end fails the run; a schema index below
//! zero counts from the end.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

type Res<T> = Result<T, String>;

/// Data-blocks of the program's own window and screen layout: no row.
const UI: [&str; 3] = ["wmWindowManager", "WorkSpace", "bScreen"];

/// A name as the pack's keys write it: each character that is whitespace, `%`, `/`, below 0x20
/// or in 0x7f..0xa0 as its UTF-8 bytes in %XX, and each byte that starts no UTF-8 character as
/// %XX.
fn esc(raw: &[u8]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < raw.len() {
        // one UTF-8 character (the shortest prefix of 1 to 4 bytes that decodes), or one byte
        let mut one = None;
        for n in 1..=4 {
            let end = (i + n).min(raw.len());
            if let Ok(s) = std::str::from_utf8(&raw[i..end]) {
                one = s.chars().next().map(|c| (c, end - i));
                break;
            }
        }
        match one {
            None => {
                out.push_str(&format!("%{:02X}", raw[i]));
                i += 1;
            }
            Some((c, n)) => {
                let o = c as u32;
                if c.is_whitespace()
                    || c == '%'
                    || c == '/'
                    || o < 0x20
                    || (0x7f..0xa0).contains(&o)
                {
                    for b in &raw[i..i + n] {
                        out.push_str(&format!("%{b:02X}"));
                    }
                } else {
                    out.push(c);
                }
                i += n;
            }
        }
    }
    out
}

/// `b[start:stop]`: an index below zero counts from the end, and the range is cut to the slice.
fn py_slice(b: &[u8], start: i64, stop: i64) -> &[u8] {
    let n = b.len() as i64;
    let norm = |x: i64| if x < 0 { (x + n).max(0) } else { x.min(n) };
    let (s, e) = (norm(start), norm(stop));
    if s >= e {
        &[]
    } else {
        &b[s as usize..e as usize]
    }
}

/// An unsigned number of `n` bytes at `at`; all `n` bytes must be there.
fn uint(b: &[u8], at: i64, n: usize, little: bool) -> Res<u64> {
    let s = py_slice(b, at, at + n as i64);
    if s.len() != n {
        return Err(format!("{n} bytes wanted at {at}, {} there", s.len()));
    }
    let mut v = 0u64;
    if little {
        for &x in s.iter().rev() {
            v = (v << 8) | u64::from(x);
        }
    } else {
        for &x in s {
            v = (v << 8) | u64::from(x);
        }
    }
    Ok(v)
}

fn int32(b: &[u8], at: i64, little: bool) -> Res<i64> {
    Ok(i64::from(uint(b, at, 4, little)? as u32 as i32))
}

/// A decimal number written in ASCII (surrounding whitespace allowed).
fn dec(b: &[u8]) -> Res<i64> {
    let s = std::str::from_utf8(b).map_err(|_| "a number that isn't text".to_string())?;
    s.trim()
        .parse::<i64>()
        .map_err(|_| format!("not a number: {s:?}"))
}

/// `version` text: the major, a dot, the minor as two digits.
fn version_text(v: i64) -> String {
    format!("{}.{:02}", v.div_euclid(100), v.rem_euclid(100))
}

/// A list index: one below zero counts from the end.
fn py_index(i: i64, len: usize) -> Option<usize> {
    let j = if i < 0 { i + len as i64 } else { i };
    (0..len as i64).contains(&j).then_some(j as usize)
}

fn decompress(data: Vec<u8>) -> Res<(&'static str, Vec<u8>)> {
    if data.starts_with(&[0x1f, 0x8b]) {
        let mut out = Vec::new();
        flate2::read::MultiGzDecoder::new(&data[..])
            .read_to_end(&mut out)
            .map_err(|e| format!("gzip: {e}"))?;
        return Ok(("gzip", out));
    }
    if data.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        return Ok(("zstd", unzstd(&data)?));
    }
    Ok(("none", data))
}

/// Every frame in turn, skippable frames skipped.
fn unzstd(data: &[u8]) -> Res<Vec<u8>> {
    use ruzstd::decoding::errors::{FrameDecoderError, ReadFrameHeaderError};
    use ruzstd::decoding::{BlockDecodingStrategy, FrameDecoder};
    let mut input = data;
    let mut out = Vec::new();
    let mut dec = FrameDecoder::new();
    while !input.is_empty() {
        match dec.init(&mut input) {
            Ok(()) => {}
            Err(FrameDecoderError::ReadFrameHeaderError(ReadFrameHeaderError::SkipFrame {
                length,
                ..
            })) => {
                input = input
                    .get(length as usize..)
                    .ok_or("zstd: a skippable frame runs past the end")?;
                continue;
            }
            Err(e) => return Err(format!("zstd: {e}")),
        }
        dec.decode_blocks(&mut input, BlockDecodingStrategy::All)
            .map_err(|e| format!("zstd: {e}"))?;
        if !dec.is_finished() {
            return Err("zstd: a frame cut short".into());
        }
        out.extend(dec.collect().unwrap_or_default());
    }
    Ok(out)
}

struct Block {
    code: [u8; 4],
    sdna: i64,
    old: u64,
    body: (usize, usize),
}

struct Field {
    off: i64,
    size: i64,
    depth: usize,
}

type Fields = HashMap<String, Field>;

struct Blend {
    data: Vec<u8>,
    little: bool,
    psize: usize,
    version: String,
    form: &'static str,
    blocks: Vec<Block>,
    structs: Vec<(String, Fields)>,
    by_name: HashMap<String, usize>,
    owner: Vec<Option<usize>>,
    multi: HashMap<u64, Vec<usize>>,
}

fn is_id(c: &[u8; 4]) -> bool {
    c[2..] == [0, 0] && c[0].is_ascii_uppercase() && c[1].is_ascii_uppercase()
}

/// The names (or the types) of the schema: a 4-byte tag, a count, that many NUL-ended strings,
/// then 4-byte alignment.
fn strs(body: &[u8], q: &mut i64, little: bool) -> Res<Vec<String>> {
    *q += 4;
    let n = uint(body, *q, 4, little)?;
    *q += 4;
    let mut out = Vec::new();
    for _ in 0..n {
        let start = usize::try_from(*q).map_err(|_| "schema: a negative offset")?;
        let z = body
            .get(start..)
            .and_then(|r| r.iter().position(|&b| b == 0))
            .map(|p| p + start)
            .ok_or("schema: a string with no end")?;
        out.push(
            String::from_utf8(body[start..z].to_vec())
                .map_err(|_| "schema: a string that isn't UTF-8")?,
        );
        *q = z as i64 + 1;
    }
    *q = (*q + 3) & !3;
    Ok(out)
}

impl Blend {
    fn new(data: Vec<u8>) -> Res<Blend> {
        let (psize, little, version, form, mut pos, large);
        let h = py_slice(&data, 7, 8);
        if h == b"-" || h == b"_" {
            psize = if h == b"-" { 8 } else { 4 };
            little = py_slice(&data, 8, 9) == b"v";
            version = version_text(dec(py_slice(&data, 9, 12))?);
            form = "classic";
            pos = 12;
            large = false;
        } else {
            let v = dec(py_slice(&data, 13, 17))?;
            psize = 8;
            little = true;
            pos = dec(py_slice(&data, 7, 9))?;
            version = version_text(v);
            form = "large";
            large = true;
        }
        let mut blocks = Vec::new();
        loop {
            let (sdna, old, ln, hl);
            if large {
                sdna = uint(&data, pos + 4, 4, little)? as i64;
                old = uint(&data, pos + 8, 8, little)?;
                ln = uint(&data, pos + 16, 8, little)? as i64;
                uint(&data, pos + 24, 8, little)?;
                hl = 32;
            } else {
                ln = int32(&data, pos + 4, little)?;
                old = uint(&data, pos + 8, psize, little)?;
                sdna = int32(&data, pos + 8 + psize as i64, little)?;
                int32(&data, pos + 12 + psize as i64, little)?;
                hl = 16 + psize as i64;
            }
            let c = py_slice(&data, pos, pos + 4);
            let code: [u8; 4] = c.try_into().map_err(|_| "a block code cut short")?;
            if ln < 0 {
                return Err(format!("a block of length {ln}"));
            }
            let body = py_slice(&data, pos + hl, pos + hl + ln);
            let start = (pos + hl).clamp(0, data.len() as i64) as usize;
            blocks.push(Block {
                code,
                sdna,
                old,
                body: (start, start + body.len()),
            });
            if &code == b"ENDB" {
                break;
            }
            pos += hl + ln;
        }
        let mut bl = Blend {
            data,
            little,
            psize,
            version,
            form,
            blocks,
            structs: Vec::new(),
            by_name: HashMap::new(),
            owner: Vec::new(),
            multi: HashMap::new(),
        };
        bl.schema()?;
        let mut cur = None;
        for (i, b) in bl.blocks.iter().enumerate() {
            if is_id(&b.code) {
                cur = Some(i);
            } else if &b.code != b"DATA" {
                cur = None;
            }
            bl.owner.push(cur);
            if b.old != 0 {
                bl.multi.entry(b.old).or_default().push(i);
            }
        }
        Ok(bl)
    }

    fn body(&self, i: usize) -> &[u8] {
        let (s, e) = self.blocks[i].body;
        &self.data[s..e]
    }

    fn schema(&mut self) -> Res<()> {
        let dna = self
            .blocks
            .iter()
            .position(|b| &b.code == b"DNA1")
            .ok_or("no schema block")?;
        let body = self.body(dna).to_vec();
        let little = self.little;
        let mut q = 4i64;
        let names = strs(&body, &mut q, little)?;
        let types = strs(&body, &mut q, little)?;
        q += 4;
        let mut tlen = Vec::with_capacity(types.len());
        for k in 0..types.len() {
            tlen.push(uint(&body, q + 2 * k as i64, 2, little)? as i64);
        }
        q = (q + 2 * types.len() as i64 + 3) & !3;
        q += 4;
        let ns = uint(&body, q, 4, little)?;
        q += 4;
        let mut structs = Vec::new();
        for _ in 0..ns {
            let t = uint(&body, q, 2, little)? as usize;
            let nf = uint(&body, q + 2, 2, little)? as i64;
            q += 4;
            let mut fs = Fields::new();
            let mut off = 0i64;
            for i in 0..nf {
                let ft = uint(&body, q + 4 * i, 2, little)? as usize;
                let fname = uint(&body, q + 4 * i + 2, 2, little)? as usize;
                let nm = names
                    .get(fname)
                    .ok_or("schema: a field name out of range")?;
                let ptr = nm.starts_with('*') || nm.starts_with("(*");
                let mut size = if ptr {
                    self.psize as i64
                } else {
                    *tlen.get(ft).ok_or("schema: a field type out of range")?
                };
                for part in nm.split('[').skip(1) {
                    size *= dec(part.split(']').next().unwrap_or("").as_bytes())?;
                }
                let s1 = nm.trim_start_matches('(');
                let s2 = s1.trim_start_matches('*');
                let bare = s2.split('[').next().unwrap_or("");
                let bare = bare.split(')').next().unwrap_or("");
                types.get(ft).ok_or("schema: a field type out of range")?;
                fs.insert(
                    bare.to_string(),
                    Field {
                        off,
                        size,
                        depth: s1.len() - s2.len(),
                    },
                );
                off += size;
            }
            q += 4 * nf;
            let tname = types.get(t).ok_or("schema: a struct type out of range")?;
            structs.push((tname.clone(), fs));
        }
        for (k, s) in structs.iter().enumerate() {
            self.by_name.insert(s.0.clone(), k);
        }
        self.structs = structs;
        Ok(())
    }

    fn strukt(&self, i: usize) -> Res<&(String, Fields)> {
        py_index(self.blocks[i].sdna, self.structs.len())
            .map(|k| &self.structs[k])
            .ok_or_else(|| format!("block {i}: its schema index is out of range"))
    }

    fn sname(&self, i: usize) -> Res<&str> {
        Ok(&self.strukt(i)?.0)
    }

    fn fields(&self, i: usize) -> Res<&Fields> {
        Ok(&self.strukt(i)?.1)
    }

    fn field(&self, i: usize, name: &str) -> Res<&Field> {
        self.fields(i)?
            .get(name)
            .ok_or_else(|| format!("block {i}: no field {name}"))
    }

    fn ptr_at(&self, i: usize, off: i64) -> Res<u64> {
        uint(self.body(i), off, self.psize, self.little)
    }

    /// A pointer field's value, or none when the struct has no such field or it isn't a plain
    /// pointer.
    fn ptr(&self, i: usize, name: &str) -> Res<Option<u64>> {
        match self.fields(i)?.get(name) {
            Some(f) if f.depth == 1 => Ok(Some(self.ptr_at(i, f.off)?)),
            _ => Ok(None),
        }
    }

    /// The block a pointer names, read from block `frm`: the one block with that address; else
    /// the one of them in `frm`'s data-block; else the one that is a data-block; else none.
    fn resolve(&self, p: Option<u64>, frm: usize) -> Option<usize> {
        let p = p.filter(|&p| p != 0)?;
        let v = self.multi.get(&p).map(Vec::as_slice).unwrap_or(&[]);
        if v.len() == 1 {
            return Some(v[0]);
        }
        let same: Vec<usize> = v
            .iter()
            .copied()
            .filter(|&j| self.owner[frm].is_some() && self.owner[j] == self.owner[frm])
            .collect();
        if same.len() == 1 {
            return Some(same[0]);
        }
        let ids: Vec<usize> = v
            .iter()
            .copied()
            .filter(|&j| is_id(&self.blocks[j].code))
            .collect();
        if ids.len() == 1 {
            return Some(ids[0]);
        }
        None
    }

    /// The name's bytes after the type code, and the library pointer.
    fn id_header(&self, i: usize) -> Res<(Vec<u8>, u64)> {
        let base = if self.sname(i)? == "ID" {
            0
        } else {
            self.field(i, "id")?.off
        };
        let k = *self.by_name.get("ID").ok_or("the schema has no ID")?;
        let idf = &self.structs[k].1;
        let name = idf.get("name").ok_or("ID has no name")?;
        let lib = idf.get("lib").ok_or("ID has no lib")?;
        let at = base + name.off;
        let raw = py_slice(self.body(i), at, at + name.size);
        let raw = raw.split(|&b| b == 0).next().unwrap_or(&[]);
        let raw = py_slice(raw, 2, raw.len() as i64).to_vec();
        Ok((raw, self.ptr_at(i, base + lib.off)?))
    }

    /// The items a list field holds, each by its `ob`, `object` or `collection` pointer.
    fn listbase(&self, i: usize, name: &str) -> Res<Vec<usize>> {
        let Some(f) = self.fields(i)?.get(name) else {
            return Ok(Vec::new());
        };
        let first = self.ptr_at(i, f.off)?;
        let (mut out, mut seen) = (Vec::new(), HashSet::new());
        let mut j = self.resolve(Some(first), i);
        while let Some(jj) = j {
            if !seen.insert(jj) {
                break;
            }
            let fs = self.fields(jj)?;
            let mut t = None;
            for n in ["ob", "object", "collection"] {
                if let Some(fl) = fs.get(n) {
                    t = self.resolve(Some(self.ptr_at(jj, fl.off)?), jj);
                    break;
                }
            }
            if let Some(t) = t {
                out.push(t);
            }
            let next = fs
                .get("next")
                .ok_or_else(|| format!("block {jj}: no field next"))?;
            j = self.resolve(Some(self.ptr_at(jj, next.off)?), jj);
        }
        Ok(out)
    }
}

/// One file's rows, each `name<TAB>...` and a newline.
fn file_rows(name: &str, raw: Vec<u8>, out: &mut String) -> Res<usize> {
    let (how, data) = decompress(raw)?;
    let bl = Blend::new(data)?;
    let mut rows: Vec<Vec<String>> = vec![
        vec!["version".into(), bl.version.clone()],
        vec!["form".into(), bl.form.into()],
        vec!["compression".into(), how.into()],
        vec!["pointer_size".into(), bl.psize.to_string()],
    ];
    let ids: Vec<usize> = (0..bl.blocks.len())
        .filter(|&i| is_id(&bl.blocks[i].code))
        .collect();
    let mut names: HashMap<usize, (String, Vec<u8>, u64)> = HashMap::new();
    for &i in &ids {
        let (raw, lib) = bl.id_header(i)?;
        let code = String::from_utf8_lossy(&bl.blocks[i].code[..2]).into_owned();
        names.insert(i, (code, raw, lib));
    }
    let key = |i: usize| -> String {
        let (code, raw, lib) = &names[&i];
        let k = format!("{}:{}", code.to_lowercase(), esc(raw));
        match bl.resolve(Some(*lib), i) {
            Some(lb) if names.contains_key(&lb) => format!("@li:{}/{k}", esc(&names[&lb].1)),
            _ => format!("@{k}"),
        }
    };
    let keys = |v: &[usize]| -> String {
        v.iter()
            .filter(|o| names.contains_key(o))
            .map(|&o| key(o))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let opt = |o: Option<usize>| match o {
        Some(o) if names.contains_key(&o) => key(o),
        _ => "-".to_string(),
    };
    for &i in &ids {
        let sn = bl.sname(i)?;
        if UI.contains(&sn) {
            continue;
        }
        rows.push(vec!["id".into(), key(i)]);
        if sn == "Object" {
            let data_ = bl.resolve(bl.ptr(i, "data")?, i);
            let parent = bl.resolve(bl.ptr(i, "parent")?, i);
            let lf = bl.field(i, "loc")?;
            let mut loc = Vec::new();
            for k in 0..3 {
                loc.push(format!(
                    "{:08x}",
                    uint(bl.body(i), lf.off + 4 * k, 4, bl.little)?
                ));
            }
            rows.push(vec![
                "object".into(),
                key(i),
                format!("data={}", opt(data_)),
                format!("parent={}", opt(parent)),
                format!("loc={}", loc.join(",")),
            ]);
        }
        let mut src = None;
        if sn == "Scene" {
            src = bl.resolve(bl.ptr(i, "master_collection")?, i);
            if src.is_none() {
                let objs = bl.listbase(i, "base")?;
                rows.push(vec![
                    "holds".into(),
                    key(i),
                    format!("objects={}", keys(&objs)),
                    "collections=".into(),
                ]);
                continue;
            }
        } else if sn == "Collection" || sn == "Group" {
            src = Some(i);
        }
        if let Some(src) = src {
            let objs = bl.listbase(src, "gobject")?;
            let cols = bl.listbase(src, "children")?;
            rows.push(vec![
                "holds".into(),
                key(i),
                format!("objects={}", keys(&objs)),
                format!("collections={}", keys(&cols)),
            ]);
        }
    }
    for r in &rows {
        out.push_str(name);
        for f in r {
            out.push('\t');
            out.push_str(f);
        }
        out.push('\n');
    }
    Ok(rows.len())
}

/// Every `.blend` file in DIR, by name: the rows, and how many files.
fn rows(dir: &Path) -> Res<(String, usize)> {
    let mut names = Vec::new();
    for e in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let e = e.map_err(|e| format!("{}: {e}", dir.display()))?;
        let n = e
            .file_name()
            .into_string()
            .map_err(|n| format!("{}: a name that isn't UTF-8: {n:?}", dir.display()))?;
        names.push(n);
    }
    names.sort();
    let (mut out, mut files) = (String::new(), 0);
    for name in names.iter().filter(|n| n.ends_with(".blend")) {
        let p = dir.join(name);
        let raw = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        file_rows(name, raw, &mut out).map_err(|e| format!("{name}: {e}"))?;
        files += 1;
    }
    Ok((out, files))
}

fn check(dir: &Path, expected: &Path) -> Res<()> {
    let (got, files) = rows(dir)?;
    let want = std::fs::read(expected).map_err(|e| format!("{}: {e}", expected.display()))?;
    let want = String::from_utf8(want).map_err(|_| format!("{}: not UTF-8", expected.display()))?;
    let (g, w): (Vec<&str>, Vec<&str>) = (got.lines().collect(), want.lines().collect());
    let mut differ = 0usize;
    for i in 0..g.len().max(w.len()) {
        let (a, b) = (w.get(i), g.get(i));
        if a != b {
            differ += 1;
            if differ <= 20 {
                println!("line {}:", i + 1);
                println!("  expected: {}", a.copied().unwrap_or("(none)"));
                println!("  got:      {}", b.copied().unwrap_or("(none)"));
            }
        }
    }
    if differ > 0 || got != want {
        return Err(format!(
            "{differ} line(s) differ from {} ({} expected, {} got)",
            expected.display(),
            w.len(),
            g.len()
        ));
    }
    if files == 0 || g.is_empty() {
        return Err(format!("{}: no corpus file read, no row", dir.display()));
    }
    println!(
        "corpus-expected: ok ({files} files, {} rows, byte for byte as {})",
        g.len(),
        expected.display()
    );
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let run = match args.as_slice() {
        [dir] => rows(dir.as_ref()).map(|(out, _)| print!("{out}")),
        [flag, dir, expected] if flag == "--check" => check(dir.as_ref(), expected.as_ref()),
        _ => {
            eprintln!("usage: corpus-expected DIR | corpus-expected --check DIR EXPECTED");
            return ExitCode::from(2);
        }
    };
    match run {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("corpus-expected: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_escape_as_the_keys_write_them() {
        assert_eq!(esc(b"Cube.001"), "Cube.001");
        assert_eq!(esc(b"a b\tc"), "a%20b%09c");
        assert_eq!(esc(b"50%/x"), "50%25%2Fx");
        assert_eq!(esc("caf\u{e9}".as_bytes()), "caf\u{e9}");
        // no-break space, a control character above 0x7f, an ideographic space
        assert_eq!(
            esc("\u{a0}\u{85}\u{3000}".as_bytes()),
            "%C2%A0%C2%85%E3%80%80"
        );
        // a byte that starts nothing, a character cut short, an encoded surrogate
        assert_eq!(esc(&[0xff, b'a']), "%FFa");
        assert_eq!(esc(&[b'a', 0xc3]), "a%C3");
        assert_eq!(esc(&[0xed, 0xa0, 0x80]), "%ED%A0%80");
        assert_eq!(esc(b"\x7f"), "%7F");
    }

    #[test]
    fn slices_and_indexes_count_from_the_end_below_zero() {
        let b = b"abcdef";
        assert_eq!(py_slice(b, 2, 4), b"cd");
        assert_eq!(py_slice(b, 4, 100), b"ef");
        assert_eq!(py_slice(b, 5, 2), b"");
        assert_eq!(py_slice(b, -2, 6), b"ef");
        assert_eq!(py_index(-1, 3), Some(2));
        assert_eq!(py_index(3, 3), None);
        assert_eq!(version_text(273), "2.73");
        assert_eq!(version_text(500), "5.00");
        assert_eq!(uint(b"\x01\x02", 0, 2, true), Ok(0x0201));
        assert_eq!(uint(b"\x01\x02", 0, 2, false), Ok(0x0102));
        assert!(uint(b"\x01", 0, 2, true).is_err());
    }
}
