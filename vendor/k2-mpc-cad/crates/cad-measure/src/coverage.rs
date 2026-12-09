//! `cad-measure dwg-coverage FILE...`: how much of each file's objects the DWG reader decodes,
//! test tooling only. Every object of the object map is read by its kind
//! (`dwg_format::object::object`) and counted, by kind, as one of:
//!
//! - `decoded`: read with its fields, to its data's end. Also counted as `tail` (its fields
//!   read, the rest kept whole): an extension record whose items end in a run kept whole, a
//!   page setup whose handles after the common ones are kept whole, a field or a table content
//!   whose read stopped at a value the specification doesn't lay out (or from 2007 a text
//!   value), a 2013 and later multileader style holding more than the specification's fields,
//!   and a 2010 and later table style (its other cell styles kept whole). The values kept
//!   whole are counted by data type, a field's and a table content's apart. A decoded kind
//!   no outside reader names (`TABLECONTENT`) is counted on its own line too
//!   (`unrefereed-decoded`);
//! - `raw`: a kind whose fields the specification doesn't give, its common data read and the
//!   rest kept whole;
//! - `common`: an entity read for its common data only;
//! - `head`: a kind the reader doesn't decode, its head only;
//! - `refused`: a typed refusal (counted by code too).
//!
//! Each file is named by its place in the arguments (`F1`, `F2`, ...), never by its name; only
//! kind names and counts are printed, then the totals over every file (`ALL`).

use std::collections::BTreeMap;
use std::path::Path;

use dwg_format::frame::Ver;
use dwg_format::object::{object, Object};
use dwg_format::{classes, objects, read_container, read_section, Limits};

#[derive(Default, Clone, Copy)]
struct Tally {
    n: usize,
    decoded: usize,
    raw: usize,
    common: usize,
    head: usize,
    refused: usize,
    tail: usize,
}

impl Tally {
    fn add(&mut self, o: &Tally) {
        self.n += o.n;
        self.decoded += o.decoded;
        self.raw += o.raw;
        self.common += o.common;
        self.head += o.head;
        self.refused += o.refused;
        self.tail += o.tail;
    }
}

fn line(file: &str, kind: &str, t: &Tally) -> String {
    format!(
        "coverage {file} {kind} n {} decoded {} raw {} common {} head {} refused {} tail {}",
        t.n, t.decoded, t.raw, t.common, t.head, t.refused, t.tail
    )
}

pub fn run(files: &[&str]) -> Result<(), String> {
    if files.is_empty() {
        return Err("usage: cad-measure dwg-coverage FILE...".into());
    }
    let limits = Limits::default();
    let mut all: BTreeMap<String, Tally> = BTreeMap::new();
    let mut codes_all: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut stops_all: BTreeMap<u32, usize> = BTreeMap::new();
    let mut table_stops_all: BTreeMap<u32, usize> = BTreeMap::new();
    let mut unrefereed_all = 0usize;
    for (i, f) in files.iter().enumerate() {
        let name = format!("F{}", i + 1);
        let bytes = std::fs::read(Path::new(f)).map_err(|e| format!("{name}: {e}"))?;
        let fail = |e: dwg_format::DwgError| format!("{name}: {}", crate::cad(e).summary());
        let c = read_container(&bytes, &limits).map_err(fail)?;
        let ver = Ver::of(&c.version).map_err(fail)?;
        let objs = read_section(&bytes, &c, "AcDb:AcDbObjects", &limits).map_err(fail)?;
        let cls = read_section(&bytes, &c, "AcDb:Classes", &limits)
            .and_then(|s| classes::classes(&s, &c.version, c.maintenance))
            .map_err(fail)?;
        let map = read_section(&bytes, &c, "AcDb:Handles", &limits)
            .and_then(|s| objects::object_map(&s, &limits))
            .map_err(fail)?;
        let mut by: BTreeMap<String, Tally> = BTreeMap::new();
        let mut codes: BTreeMap<&'static str, usize> = BTreeMap::new();
        let mut stops: BTreeMap<u32, usize> = BTreeMap::new();
        let mut table_stops: BTreeMap<u32, usize> = BTreeMap::new();
        let mut unrefereed = 0usize;
        for e in &map {
            match object(&objs, e.location, ver, &cls) {
                Ok(r) => {
                    let t = by.entry(r.kind).or_default();
                    t.n += 1;
                    match &r.object {
                        Object::Entity(x) if x.body == dwg_format::entities::Body::Other => {
                            t.common += 1
                        }
                        Object::Raw(_) | Object::ContextData(_) => t.raw += 1,
                        Object::Field(x) => {
                            t.decoded += 1;
                            t.tail += usize::from(x.tail.is_some());
                            if let Some(ty) = x.stopped_at {
                                *stops.entry(ty).or_default() += 1;
                            }
                        }
                        Object::MleaderStyle(x) => {
                            t.decoded += 1;
                            t.tail += usize::from(x.tail.is_some());
                        }
                        Object::TableStyle(x) => {
                            t.decoded += 1;
                            t.tail += usize::from(x.tail.is_some());
                        }
                        Object::TableContent(x) => {
                            t.decoded += 1;
                            unrefereed += 1;
                            t.tail += usize::from(x.tail.is_some());
                            if let Some(ty) = x.stopped_at {
                                *table_stops.entry(ty).or_default() += 1;
                            }
                        }
                        Object::Head => t.head += 1,
                        Object::Xrecord(x) => {
                            t.decoded += 1;
                            t.tail += usize::from(x.tail.len > 0);
                        }
                        Object::PageSetup(p) => {
                            t.decoded += 1;
                            t.tail += usize::from(p.handles.len >= 8);
                        }
                        _ => t.decoded += 1,
                    }
                }
                Err(err) => {
                    let id = crate::cad(err).code.id;
                    *codes.entry(id).or_default() += 1;
                    // the kind, when the head names it
                    let kind = dwg_format::frame::open(&objs, e.location, ver)
                        .ok()
                        .and_then(|o| dwg_format::entities::kind_of(o.kind, &cls))
                        .map_or("(unopened)".to_owned(), |k| k.0);
                    let t = by.entry(kind).or_default();
                    t.n += 1;
                    t.refused += 1;
                }
            }
        }
        let mut total = Tally::default();
        for (k, t) in &by {
            println!("{}", line(&name, k, t));
            total.add(t);
            all.entry(k.clone()).or_default().add(t);
        }
        println!("{}", line(&name, "TOTAL", &total));
        let cs: Vec<String> = codes.iter().map(|(k, v)| format!("{k}:{v}")).collect();
        println!(
            "coverage {name} refusals {}",
            if cs.is_empty() {
                "-".into()
            } else {
                cs.join(",")
            }
        );
        println!(
            "coverage {name} field-values-kept-whole {}",
            by_type(&stops)
        );
        println!(
            "coverage {name} table-values-kept-whole {}",
            by_type(&table_stops)
        );
        // decoded kinds no outside reader names, so no referee checks them: only this crate's
        // own strict read, walk and stream accounting do
        println!("coverage {name} unrefereed-decoded TABLECONTENT:{unrefereed}");
        unrefereed_all += unrefereed;
        for (k, v) in stops {
            *stops_all.entry(k).or_default() += v;
        }
        for (k, v) in table_stops {
            *table_stops_all.entry(k).or_default() += v;
        }
        for (k, v) in codes {
            *codes_all.entry(k).or_default() += v;
        }
    }
    let mut total = Tally::default();
    for (k, t) in &all {
        println!("{}", line("ALL", k, t));
        total.add(t);
    }
    println!("{}", line("ALL", "TOTAL", &total));
    let cs: Vec<String> = codes_all.iter().map(|(k, v)| format!("{k}:{v}")).collect();
    println!(
        "coverage ALL field-values-kept-whole {}",
        by_type(&stops_all)
    );
    println!(
        "coverage ALL table-values-kept-whole {}",
        by_type(&table_stops_all)
    );
    println!("coverage ALL unrefereed-decoded TABLECONTENT:{unrefereed_all}");
    println!(
        "coverage ALL refusals {}",
        if cs.is_empty() {
            "-".into()
        } else {
            cs.join(",")
        }
    );
    Ok(())
}

/// Counts by data type, as `type T:N,...` (`-` when none).
fn by_type(m: &BTreeMap<u32, usize>) -> String {
    if m.is_empty() {
        return "-".into();
    }
    let v: Vec<String> = m.iter().map(|(k, n)| format!("type {k}:{n}")).collect();
    v.join(",")
}

/// `cad-measure dwg-handles FILE KIND`: each object of kind `KIND` in one file, by handle: its
/// type number and the class-list entry its type resolves to (its number, names, application,
/// item class and instance count), or `fixed` for a fixed type. Test tooling: for a public
/// sample's per-handle look against another reader's output.
pub fn handles(file: &str, kind: &str) -> Result<(), String> {
    let limits = Limits::default();
    let bytes = std::fs::read(Path::new(file)).map_err(|e| format!("F1: {e}"))?;
    let fail = |e: dwg_format::DwgError| format!("F1: {}", crate::cad(e).summary());
    let c = read_container(&bytes, &limits).map_err(fail)?;
    let ver = Ver::of(&c.version).map_err(fail)?;
    let objs = read_section(&bytes, &c, "AcDb:AcDbObjects", &limits).map_err(fail)?;
    let cls = read_section(&bytes, &c, "AcDb:Classes", &limits)
        .and_then(|s| classes::classes(&s, &c.version, c.maintenance))
        .map_err(fail)?;
    let map = read_section(&bytes, &c, "AcDb:Handles", &limits)
        .and_then(|s| objects::object_map(&s, &limits))
        .map_err(fail)?;
    let mut n = 0usize;
    for e in &map {
        let Ok(o) = dwg_format::frame::open(&objs, e.location, ver) else {
            continue;
        };
        let Some((k, _)) = dwg_format::entities::kind_of(o.kind, &cls) else {
            continue;
        };
        if k != kind {
            continue;
        }
        n += 1;
        let class = match cls.iter().find(|x| x.number == o.kind) {
            Some(x) => format!(
                "class {} dxf {} cpp {} app {:?} item {:X} instances {}",
                x.number, x.dxf_name, x.cpp_name, x.app_name, x.item_class_id, x.instances
            ),
            None => "fixed".to_owned(),
        };
        // an extension record: its items, and where its run kept whole begins (its group code)
        let more = match object(&objs, e.location, ver, &cls).map(|r| r.object) {
            Ok(Object::Xrecord(x)) => format!(
                " items {} codes {} tail {} tail-code {}",
                x.items.len(),
                x.items
                    .iter()
                    .map(|(c, _)| c.to_string())
                    .collect::<Vec<_>>()
                    .join(","),
                x.tail.bytes.len(),
                x.tail
                    .bytes
                    .get(..2)
                    .map_or("-".into(), |b| i16::from_le_bytes([b[0], b[1]]).to_string())
            ),
            _ => String::new(),
        };
        println!(
            "handles F1 {kind} handle {:X} type {} {class}{more}",
            o.handle, o.kind
        );
    }
    println!("handles F1 {kind} objects {n}");
    Ok(())
}

/// How one extension record's items end against its declared byte count, under a reading of
/// a 2004 text's length (`len_bytes`: 1, the specification's byte; 2, a short).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    /// The last item ended exactly at the declared count.
    Exact,
    /// The walk stopped, inside the count, at a handle or binary group code.
    HandleOrBinary,
    /// The walk stopped, inside the count, at a group code no range names.
    Unnamed,
    /// A typed item (or a group code) ran past the declared count.
    Overran,
}

fn is_handle_or_binary(code: i16) -> bool {
    matches!(code, 5 | 105 | 310..=369 | 390..=399 | 480..=481 | 1004 | 1005)
}

/// This check's own walk over a record's item bytes, typed by the format reader's group-code
/// table (`dictionary::value_type`), with a text's length taken as `len_bytes` bytes before 2007.
fn walk(b: &[u8], wide: bool, len_bytes: usize) -> (End, usize) {
    use dwg_format::dictionary::{value_type, ValueType};
    let get = |i: usize, n: usize| b.get(i..i.checked_add(n)?);
    let mut i = 0usize;
    while i < b.len() {
        let Some(c) = get(i, 2) else {
            return (End::Overran, i);
        };
        let code = i16::from_le_bytes([c[0], c[1]]);
        let Some(t) = value_type(code) else {
            let e = if is_handle_or_binary(code) {
                End::HandleOrBinary
            } else {
                End::Unnamed
            };
            return (e, i);
        };
        let at = i + 2;
        let n = match t {
            ValueType::Text if wide => match get(at, 2) {
                Some(l) => 2 + 2 * usize::from(u16::from_le_bytes([l[0], l[1]])),
                None => return (End::Overran, i),
            },
            ValueType::Text => match get(at, len_bytes) {
                Some(l) => {
                    let len = if len_bytes == 1 {
                        usize::from(l[0])
                    } else {
                        usize::from(u16::from_le_bytes([l[0], l[1]]))
                    };
                    len_bytes + 1 + len
                }
                None => return (End::Overran, i),
            },
            ValueType::Point => 24,
            ValueType::Real | ValueType::I64 => 8,
            ValueType::I32 => 4,
            ValueType::I16 => 2,
            ValueType::I8 => 1,
            _ => return (End::Unnamed, i),
        };
        match at.checked_add(n) {
            Some(end) if end <= b.len() => i = end,
            _ => return (End::Overran, i),
        }
    }
    (End::Exact, i)
}

/// `cad-measure dwg-xrecord-ends FILE...`: every extension record's items against the byte
/// count the record declares, under both readings of a 2004 text's length (the specification's
/// byte, and a short): how many end exactly at the count, stop inside it at a handle or binary
/// group code, stop inside it at a group code no range names, or run past it. Counts only;
/// files by their place in the arguments. The short reading's walk is checked against the
/// format reader's own read of each record (its items and the bytes it keeps whole).
pub fn xrecord_ends(files: &[&str]) -> Result<(), String> {
    if files.is_empty() {
        return Err("usage: cad-measure dwg-xrecord-ends FILE...".into());
    }
    let limits = Limits::default();
    for (fi, f) in files.iter().enumerate() {
        let name = format!("F{}", fi + 1);
        let bytes = std::fs::read(Path::new(f)).map_err(|e| format!("{name}: {e}"))?;
        let fail = |e: dwg_format::DwgError| format!("{name}: {}", crate::cad(e).summary());
        let c = read_container(&bytes, &limits).map_err(fail)?;
        let ver = Ver::of(&c.version).map_err(fail)?;
        let objs = read_section(&bytes, &c, "AcDb:AcDbObjects", &limits).map_err(fail)?;
        let cls = read_section(&bytes, &c, "AcDb:Classes", &limits)
            .and_then(|s| classes::classes(&s, &c.version, c.maintenance))
            .map_err(fail)?;
        let map = read_section(&bytes, &c, "AcDb:Handles", &limits)
            .and_then(|s| objects::object_map(&s, &limits))
            .map_err(fail)?;
        let wide = ver.strings();
        let mut tally: BTreeMap<(usize, &'static str), usize> = BTreeMap::new();
        let (mut n, mut declared, mut agree, mut unread) = (0usize, 0usize, 0usize, 0usize);
        for e in &map {
            let Ok(mut o) = dwg_format::frame::open(&objs, e.location, ver) else {
                continue;
            };
            if dwg_format::entities::kind_of(o.kind, &cls)
                .map(|k| k.0)
                .as_deref()
                != Some("XRECORD")
            {
                continue;
            }
            n += 1;
            // the record's own declared byte count, then its bytes, read here
            let raw = record_bytes(&mut o);
            let Some(raw) = raw else {
                unread += 1;
                continue;
            };
            declared += raw.len();
            for len_bytes in [1usize, 2] {
                // after 2007 a text is wide whatever the 2004 reading: count it under both
                let (end, _) = walk(&raw, wide, len_bytes);
                let label = match end {
                    End::Exact => "exact",
                    End::HandleOrBinary => "stopped-at-handle-or-binary",
                    End::Unnamed => "stopped-at-unnamed-code",
                    End::Overran => "overran",
                };
                *tally.entry((len_bytes, label)).or_default() += 1;
            }
            // the short reading's walk against the format reader's own read of the record
            let (_, consumed) = walk(&raw, wide, 2);
            if let Ok(r) = object(&objs, e.location, ver, &cls) {
                if let Object::Xrecord(x) = r.object {
                    if x.tail.bytes.len() == raw.len() - consumed {
                        agree += 1;
                    }
                }
            }
        }
        println!(
            "xrecord-ends {name} version {} records {n} declared-bytes {declared} unread {unread} reader-agrees {agree}",
            c.version
        );
        for (len_bytes, reading) in [(1usize, "byte"), (2, "short")] {
            let get = |l: &str| tally.get(&(len_bytes, l)).copied().unwrap_or(0);
            println!(
                "xrecord-ends {name} reading {reading} exact {} stopped-at-handle-or-binary {} stopped-at-unnamed-code {} overran {}",
                get("exact"),
                get("stopped-at-handle-or-binary"),
                get("stopped-at-unnamed-code"),
                get("overran")
            );
        }
    }
    Ok(())
}

/// An extension record's item bytes, after its common data and its declared count (`BL`).
fn record_bytes(o: &mut dwg_format::frame::Obj<'_>) -> Option<Vec<u8>> {
    dwg_format::frame::object_common(o).ok()?;
    let k = o.d.bl().ok()? as usize;
    if k.saturating_mul(8) > o.d.left() {
        return None;
    }
    (0..k).map(|_| o.d.rc().ok()).collect()
}

/// `cad-measure dwg-ends KIND PLANT FILE...` (built with `--cfg dwg_format_mutants`): the
/// objects of kind `KIND`, read by their kind, counted by how the read ends: at the object's own
/// declared data end (read), or refused (by code); once as the reader reads them and once under
/// the planted bug `PLANT` (another reading of one field: the specification's, where the reader
/// follows the samples). Counts only; files by their place in the arguments.
pub fn ends(args: &[&str]) -> Result<(), String> {
    let [kind, plant, files @ ..] = args else {
        return Err("usage: cad-measure dwg-ends KIND PLANT FILE...".into());
    };
    if files.is_empty() {
        return Err("usage: cad-measure dwg-ends KIND PLANT FILE...".into());
    }
    let plant: &'static str = Box::leak(plant.to_string().into_boxed_str());
    let limits = Limits::default();
    for (fi, f) in files.iter().enumerate() {
        let name = format!("F{}", fi + 1);
        let bytes = std::fs::read(Path::new(f)).map_err(|e| format!("{name}: {e}"))?;
        let fail = |e: dwg_format::DwgError| format!("{name}: {}", crate::cad(e).summary());
        let c = read_container(&bytes, &limits).map_err(fail)?;
        let ver = Ver::of(&c.version).map_err(fail)?;
        let objs = read_section(&bytes, &c, "AcDb:AcDbObjects", &limits).map_err(fail)?;
        let cls = read_section(&bytes, &c, "AcDb:Classes", &limits)
            .and_then(|s| classes::classes(&s, &c.version, c.maintenance))
            .map_err(fail)?;
        let map = read_section(&bytes, &c, "AcDb:Handles", &limits)
            .and_then(|s| objects::object_map(&s, &limits))
            .map_err(fail)?;
        for reading in ["reader", "plant"] {
            let (mut n, mut ok) = (0usize, 0usize);
            let mut refused: BTreeMap<&'static str, usize> = BTreeMap::new();
            let mut shapes: BTreeMap<String, usize> = BTreeMap::new();
            for e in &map {
                let Ok(o) = dwg_format::frame::open(&objs, e.location, ver) else {
                    continue;
                };
                if dwg_format::entities::kind_of(o.kind, &cls)
                    .map(|k| k.0)
                    .as_deref()
                    != Some(kind)
                {
                    continue;
                }
                n += 1;
                let r = if reading == "plant" {
                    under(plant, || object(&objs, e.location, ver, &cls))?
                } else {
                    object(&objs, e.location, ver, &cls)
                };
                match r {
                    Ok(r) => {
                        ok += 1;
                        let kept = match &r.object {
                            Object::MleaderStyle(x) => x.tail.as_ref(),
                            Object::Field(x) => x.tail.as_ref(),
                            _ => None,
                        };
                        if let Some(t) = kept {
                            let shape = format!(
                                "kept whole: data {} bits, strings {} bits, handles {} bits",
                                t.data.len, t.strings.len, t.handles.len
                            );
                            *shapes.entry(shape).or_default() += 1;
                        }
                    }
                    Err(err) => {
                        *shapes.entry(refusal_shape(&err.why)).or_default() += 1;
                        *refused.entry(crate::cad(err).code.id).or_default() += 1;
                    }
                }
            }
            let rs: Vec<String> = refused.iter().map(|(k, v)| format!("{k}:{v}")).collect();
            let reading = if reading == "plant" { plant } else { "reader" };
            println!(
                "ends {name} version {} {kind} reading {reading} objects {n} read-to-data-end {ok} refused {}",
                c.version,
                if rs.is_empty() { "-".into() } else { rs.join(",") }
            );
            for (shape, count) in &shapes {
                println!(
                    "ends-shape {name} version {} {kind} reading {reading} {count} x {shape}",
                    c.version
                );
            }
        }
    }
    Ok(())
}

/// A refusal's reason as a shape to count: a read that stopped short of (or past) the object's
/// data end becomes `data end missed by N bits` (N = data end minus where the read stood, so a
/// positive N is that many bits left unread); any other reason keeps its words with each number
/// as `#`. A reason never quotes file content, so the shape is counts only.
fn refusal_shape(why: &str) -> String {
    let nums: Vec<i64> = why
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse().ok())
        .collect();
    if why.contains(" read to bit ") && why.contains(" of data ending at bit ") {
        if let [.., at, end] = nums[..] {
            return format!("data end missed by {} bits", end - at);
        }
    }
    let mut out = String::new();
    let mut in_num = false;
    for c in why.chars() {
        if c.is_ascii_digit() {
            if !in_num {
                out.push('#');
            }
            in_num = true;
        } else {
            out.push(c);
            in_num = false;
        }
    }
    out
}

#[cfg(dwg_format_mutants)]
fn under<R>(plant: &'static str, f: impl FnOnce() -> R) -> Result<R, String> {
    Ok(dwg_format::mutant::with(plant, f))
}

#[cfg(not(dwg_format_mutants))]
fn under<R>(_plant: &'static str, _f: impl FnOnce() -> R) -> Result<R, String> {
    Err(
        "dwg-ends: build cad-measure with RUSTFLAGS=\"--cfg dwg_format_mutants\" for the other \
         reading"
            .into(),
    )
}
