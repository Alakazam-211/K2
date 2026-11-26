//! A test checker, never shipped: an independent count of what each public corpus file holds,
//! for `crates/timeline/tests/corpus.rs` to compare with the readers. It reads the raw files with
//! its own walk over a JSON or XML tree and shares no code with the readers.
//!
//! ```text
//! cargo run -q --locked --manifest-path tools/corpus-expected/Cargo.toml -- DIR > crates/timeline/tests/corpus/expected.tsv
//! cargo run -q --locked --manifest-path tools/corpus-expected/Cargo.toml -- --check DIR crates/timeline/tests/corpus/expected.tsv
//! ```
//!
//! DIR holds the files `scripts/fetch-corpus.sh` fetched. `--check` compares the output with the
//! file named, byte for byte, lists the lines that differ, and fails on any difference or on a
//! folder that yields no row.
//!
//! One row per timeline: file, timeline number (from 1, in the reader's order), then
//! - otio: tracks, clips (Clip objects on its tracks), transitions, clip markers;
//! - fcpxml: story elements on the primary storyline;
//! - prproj: tracks, clip items, transition items, sequence markers.
//!
//! A file it can't count gets one row, `file - unread: KIND`, KIND naming what failed: the JSON
//! or XML didn't parse (`JSONDecodeError`, `ParseError`), the text isn't UTF-8
//! (`UnicodeDecodeError`), the gzip stream is bad (`BadGzipFile`), a value the count needs isn't
//! there or has the wrong type (`AttributeError`, `KeyError`, `TypeError`), or a track holds no
//! clip track (`StopIteration`).

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

use roxmltree::Node;
use serde_json::Value;

/// The output's first line.
const HEADER: &str = "# file\ttimeline\tcounts (tools/corpus-expected; see its header)";

/// A count, or the kind of failure that leaves a file unread.
type Count<T> = Result<T, &'static str>;

type Row = Vec<String>;

// ---- OTIO ---------------------------------------------------------------------------------------

/// OTIO's writer emits `Inf` and `-Inf`, which JSON doesn't have: each `Inf` with no letter or
/// `"` before it and no lowercase letter after it becomes `Infinity` (inside strings too).
fn rewrite_inf(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len() + 64);
    let (mut i, mut last) = (0, 0);
    while i + 3 <= b.len() {
        if &b[i..i + 3] == b"Inf"
            && (i == 0 || !(b[i - 1].is_ascii_alphabetic() || b[i - 1] == b'"'))
            && (i + 3 == b.len() || !b[i + 3].is_ascii_lowercase())
        {
            out.push_str(&text[last..i]);
            out.push_str("Infinity");
            i += 3;
            last = i;
        } else {
            i += 1;
        }
    }
    out.push_str(&text[last..]);
    out
}

/// `NaN`, `Infinity` and `-Infinity` as values (outside strings, between JSON's own delimiters)
/// become numbers that are not zero: the count never reads them, only whether they are empty.
fn number_literals(text: &str) -> String {
    let b = text.as_bytes();
    let before =
        |i: usize| i == 0 || matches!(b[i - 1], b'[' | b',' | b':' | b' ' | b'\t' | b'\n' | b'\r');
    let after = |j: usize| {
        j == b.len() || matches!(b[j], b']' | b'}' | b',' | b' ' | b'\t' | b'\n' | b'\r')
    };
    let mut out = String::with_capacity(text.len());
    let (mut i, mut last, mut in_str) = (0, 0, false);
    while i < b.len() {
        let c = b[i];
        if in_str {
            match c {
                b'\\' => i += 2,
                b'"' => {
                    in_str = false;
                    i += 1;
                }
                _ => i += 1,
            }
            continue;
        }
        if c == b'"' {
            in_str = true;
            i += 1;
            continue;
        }
        let rest = &b[i..];
        let tok = [
            (&b"-Infinity"[..], "-1"),
            (&b"Infinity"[..], "1"),
            (&b"NaN"[..], "1"),
        ]
        .into_iter()
        .find(|(t, _)| rest.starts_with(t) && before(i) && after(i + t.len()));
        match tok {
            Some((t, rep)) => {
                out.push_str(&text[last..i]);
                out.push_str(rep);
                i += t.len();
                last = i;
            }
            None => i += 1,
        }
    }
    out.push_str(text.get(last..).unwrap_or(""));
    out
}

/// Whether a value counts as present: not null, false, zero, or an empty string, list or map.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
    }
}

/// A key of a map (`None` when absent); anything but a map has no keys.
fn get<'a>(o: &'a Value, k: &str) -> Count<Option<&'a Value>> {
    match o {
        Value::Object(m) => Ok(m.get(k)),
        _ => Err("AttributeError"),
    }
}

/// An object's schema name, `""` when it has none.
fn schema(o: &Value) -> Count<&str> {
    match get(o, "OTIO_SCHEMA")? {
        None => Ok(""),
        Some(Value::String(s)) => Ok(s),
        Some(_) => Err("AttributeError"),
    }
}

/// The objects a list holds: none for an absent or empty value. A string or a map holds no
/// objects (their items have no keys), and a number or `true` isn't a list.
fn objects(v: Option<&Value>) -> Count<&[Value]> {
    match v {
        None => Ok(&[]),
        Some(v) if !truthy(v) => Ok(&[]),
        Some(Value::Array(a)) => Ok(a),
        Some(Value::String(_) | Value::Object(_)) => Err("AttributeError"),
        Some(_) => Err("TypeError"),
    }
}

/// How many items a value holds: none when absent or empty; a string's characters, a map's keys.
fn length(v: Option<&Value>) -> Count<usize> {
    match v {
        None => Ok(0),
        Some(v) if !truthy(v) => Ok(0),
        Some(Value::Array(a)) => Ok(a.len()),
        Some(Value::Object(m)) => Ok(m.len()),
        Some(Value::String(s)) => Ok(s.chars().count()),
        Some(_) => Err("TypeError"),
    }
}

fn collect<'a>(o: &'a Value, timelines: &mut Vec<&'a Value>) -> Count<()> {
    let s = schema(o)?;
    if s.starts_with("Timeline.") {
        timelines.push(o);
    } else if s.starts_with("SerializableCollection.") {
        for c in objects(get(o, "children")?)? {
            collect(c, timelines)?;
        }
    }
    Ok(())
}

fn otio_rows(name: &str, text: &str) -> Count<Vec<Row>> {
    let text = number_literals(&rewrite_inf(text));
    let root: Value = serde_json::from_str(&text).map_err(|_| "JSONDecodeError")?;
    let mut timelines = Vec::new();
    collect(&root, &mut timelines)?;
    let mut rows = Vec::new();
    for (n, t) in timelines.iter().enumerate() {
        let stack = get(t, "tracks")?.ok_or("KeyError")?;
        let tracks = objects(get(stack, "children")?)?;
        let (mut clips, mut transitions, mut markers) = (0, 0, 0);
        for tr in tracks {
            for c in objects(get(tr, "children")?)? {
                let s = schema(c)?;
                if s.starts_with("Clip.") {
                    clips += 1;
                    markers += length(get(c, "markers")?)?;
                } else if s.starts_with("Transition.") {
                    transitions += 1;
                }
            }
        }
        rows.push(row(
            name,
            n + 1,
            &[tracks.len(), clips, transitions, markers],
        ));
    }
    Ok(rows)
}

// ---- XML ----------------------------------------------------------------------------------------

/// An XML tree as the count reads it: a DTD allowed (never fetched), entities expanded.
fn parse(text: &str) -> Count<roxmltree::Document<'_>> {
    let opt = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..roxmltree::ParsingOptions::default()
    };
    roxmltree::Document::parse_with_options(text, opt).map_err(|_| "ParseError")
}

/// An element with this tag and no namespace.
fn is(n: &Node, tag: &str) -> bool {
    n.is_element() && n.tag_name().namespace().is_none() && n.tag_name().name() == tag
}

/// The first child element with this tag.
fn find<'a, 'i>(n: Node<'a, 'i>, tag: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| is(c, tag))
}

/// Every child element with this tag, in order.
fn findall<'a, 'i>(n: Node<'a, 'i>, tag: &str) -> Vec<Node<'a, 'i>> {
    n.children().filter(|c| is(c, tag)).collect()
}

/// How many `tag` elements a part's `TrackItems` holds (none without the part or the list).
fn items(part: Option<Node>, tag: &str) -> usize {
    part.and_then(|p| find(p, "TrackItems"))
        .map_or(0, |i| findall(i, tag).len())
}

/// PRPROJ's top-level objects by their ids.
struct Objects<'a, 'i> {
    by_id: HashMap<&'a str, Node<'a, 'i>>,
    by_uid: HashMap<&'a str, Node<'a, 'i>>,
}

impl<'a, 'i> Objects<'a, 'i> {
    /// The object an element refers to: by ObjectRef when it has one, else by ObjectURef.
    fn refer(&self, e: Option<Node<'a, 'i>>) -> Count<Option<Node<'a, 'i>>> {
        let e = e.ok_or("AttributeError")?;
        Ok(match e.attribute("ObjectRef").filter(|r| !r.is_empty()) {
            Some(r) => self.by_id.get(r).copied(),
            None => e
                .attribute("ObjectURef")
                .and_then(|u| self.by_uid.get(u).copied()),
        })
    }
}

fn fcpxml_rows(name: &str, text: &str) -> Count<Vec<Row>> {
    let doc = parse(text)?;
    let root = doc.root_element();
    // projects in document order (root, library, events), then compound clips in resource order
    let mut seqs: Vec<Option<Node>> = root
        .descendants()
        .filter(|p| is(p, "project"))
        .map(|p| find(p, "sequence"))
        .collect();
    if let Some(res) = find(root, "resources") {
        for m in findall(res, "media") {
            if let Some(s) = find(m, "sequence") {
                seqs.push(Some(s));
            }
        }
    }
    let mut rows = Vec::new();
    for (n, s) in seqs.into_iter().enumerate() {
        let s = s.ok_or("AttributeError")?;
        let spine = find(s, "spine").ok_or("TypeError")?;
        let story = spine.children().filter(Node::is_element).count();
        rows.push(row(name, n + 1, &[story]));
    }
    Ok(rows)
}

fn prproj_rows(name: &str, data: &[u8]) -> Count<Vec<Row>> {
    let mut xml = Vec::new();
    flate2::read::MultiGzDecoder::new(data)
        .read_to_end(&mut xml)
        .map_err(|_| "BadGzipFile")?;
    let text = std::str::from_utf8(&xml).map_err(|_| "ParseError")?;
    let doc = parse(text)?;
    let root = doc.root_element();
    let top: Vec<Node> = root.children().filter(Node::is_element).collect();
    let mut objs = Objects {
        by_id: HashMap::new(),
        by_uid: HashMap::new(),
    };
    for o in &top {
        if let Some(k) = o.attribute("ObjectID").filter(|k| !k.is_empty()) {
            objs.by_id.insert(k, *o);
        }
        if let Some(k) = o.attribute("ObjectUID").filter(|k| !k.is_empty()) {
            objs.by_uid.insert(k, *o);
        }
    }
    let mut rows = Vec::new();
    let mut n = 0;
    for s in top.iter().filter(|s| is(s, "Sequence")) {
        n += 1;
        let (mut tracks, mut clips, mut transitions) = (0, 0, 0);
        let groups = find(*s, "TrackGroups").ok_or("AttributeError")?;
        for g in findall(groups, "TrackGroup") {
            let group = objs.refer(find(g, "Second"))?.ok_or("AttributeError")?;
            let inner = find(group, "TrackGroup").ok_or("AttributeError")?;
            let Some(ts) = find(inner, "Tracks") else {
                continue;
            };
            for t in findall(ts, "Track") {
                tracks += 1;
                let obj = objs.refer(Some(t))?.ok_or("AttributeError")?;
                let ct = obj
                    .descendants()
                    .find(|c| is(c, "ClipTrack"))
                    .ok_or("StopIteration")?;
                clips += items(find(ct, "ClipItems"), "TrackItem");
                transitions += items(find(ct, "TransitionItems"), "TrackItem");
            }
        }
        let mut markers = 0;
        if let Some(owner) = find(*s, "MarkerOwner") {
            let ms = objs
                .refer(find(owner, "Markers"))?
                .ok_or("AttributeError")?;
            markers = find(ms, "Markers").map_or(0, |i| findall(i, "Marker").len());
        }
        rows.push(row(name, n, &[tracks, clips, transitions, markers]));
    }
    Ok(rows)
}

// ---- the folder ---------------------------------------------------------------------------------

fn row(name: &str, n: usize, counts: &[usize]) -> Row {
    let mut r = vec![name.to_string(), n.to_string()];
    r.extend(counts.iter().map(usize::to_string));
    r
}

/// The header, then every OTIO, FCPXML and PRPROJ file in DIR, by name: the output, how many
/// files were read and how many timeline rows they gave.
fn rows(dir: &Path) -> Result<(String, usize, usize), String> {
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
    let mut out = format!("{HEADER}\n");
    let (mut files, mut timelines) = (0, 0);
    for name in &names {
        let p = dir.join(name);
        let utf8 = |d: &[u8]| String::from_utf8(d.to_vec()).map_err(|_| "UnicodeDecodeError");
        let kind = [".otio", ".fcpxml", ".prproj"]
            .into_iter()
            .find(|k| name.ends_with(k));
        let Some(kind) = kind else {
            continue;
        };
        let data = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        files += 1;
        let counted = match kind {
            ".otio" => utf8(&data).and_then(|t| otio_rows(name, &t)),
            ".fcpxml" => utf8(&data).and_then(|t| fcpxml_rows(name, &t)),
            _ => prproj_rows(name, &data),
        };
        match counted {
            Ok(rs) => {
                for r in rs {
                    out.push_str(&r.join("\t"));
                    out.push('\n');
                    timelines += 1;
                }
            }
            Err(kind) => out.push_str(&format!("{name}\t-\tunread: {kind}\n")),
        }
    }
    Ok((out, files, timelines))
}

fn check(dir: &Path, expected: &Path) -> Result<(), String> {
    let (got, files, timelines) = rows(dir)?;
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
    if files == 0 || timelines == 0 {
        return Err(format!("{}: no corpus file read, no row", dir.display()));
    }
    println!(
        "corpus-expected: ok ({files} files, {timelines} timeline rows, byte for byte as {})",
        expected.display()
    );
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let run = match args.as_slice() {
        [dir] => rows(dir.as_ref()).map(|(out, _, _)| print!("{out}")),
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
    fn inf_becomes_infinity_where_the_writer_emits_it() {
        assert_eq!(rewrite_inf("[Inf, -Inf]"), "[Infinity, -Infinity]");
        assert_eq!(rewrite_inf("{\"a\":Inf}"), "{\"a\":Infinity}");
        // a word, a quoted name, a longer word, a value already written in full
        assert_eq!(
            rewrite_inf("xInf \"Inf\" Info Infinity"),
            "xInf \"Inf\" Info Infinity"
        );
        assert_eq!(rewrite_inf("Inf"), "Infinity");
        assert_eq!(rewrite_inf("a-InfX"), "a-InfinityX");
    }

    #[test]
    fn number_literals_outside_strings_only() {
        assert_eq!(number_literals("[Infinity, -Infinity,NaN]"), "[1, -1,1]");
        assert_eq!(
            number_literals("{\"NaN\": \"Infinity\"}"),
            "{\"NaN\": \"Infinity\"}"
        );
        assert_eq!(number_literals("[\"a\\\"NaN\", NaN]"), "[\"a\\\"NaN\", 1]");
        // not between delimiters: left for the parser to refuse
        assert_eq!(
            number_literals("[1Infinity, -NaN, NaNx]"),
            "[1Infinity, -NaN, NaNx]"
        );
    }

    #[test]
    fn counts_follow_presence() {
        let v: Value = serde_json::from_str(
            r#"{"a": [1, 2], "b": {}, "c": "xyz", "d": 0, "e": 3, "f": null, "g": -0.0}"#,
        )
        .unwrap();
        assert_eq!(length(get(&v, "a").unwrap()), Ok(2));
        assert_eq!(length(get(&v, "b").unwrap()), Ok(0));
        assert_eq!(length(get(&v, "c").unwrap()), Ok(3));
        assert_eq!(length(get(&v, "d").unwrap()), Ok(0));
        assert_eq!(length(get(&v, "e").unwrap()), Err("TypeError"));
        assert_eq!(length(get(&v, "f").unwrap()), Ok(0));
        assert_eq!(length(get(&v, "g").unwrap()), Ok(0));
        assert_eq!(length(get(&v, "missing").unwrap()), Ok(0));
        assert_eq!(
            objects(get(&v, "c").unwrap()).map(<[Value]>::len),
            Err("AttributeError")
        );
        assert_eq!(get(&v["a"], "x"), Err("AttributeError"));
    }

    #[test]
    fn xml_counts_elements_without_a_namespace() {
        let doc = parse(
            "<!DOCTYPE r><r xmlns:n=\"u\"><spine><a/><!-- c --><?p?>t<n:b/></spine><n:spine/></r>",
        )
        .unwrap();
        let root = doc.root_element();
        let spine = find(root, "spine").unwrap();
        assert_eq!(spine.children().filter(Node::is_element).count(), 2);
        assert_eq!(findall(root, "spine").len(), 1);
    }
}
