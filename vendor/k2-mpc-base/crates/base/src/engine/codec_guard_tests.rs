//! The kit's product code never builds an engine update body: no codec `Body` or `EventRun`
//! literal or constructor (`Body::new`, `EventRun::new`), no `Body::default()`, and no call of
//! the codec's update encoder, the one encoder that turns a body into update bytes. Product
//! code decodes what it is given and passes on the bytes the engine made (its parts encoders,
//! its records); a body is built only in tests (hand-made hostile updates). A source row: every
//! file under `src/` with its test code left out (a file whose name holds `test`, and every
//! `#[cfg(test)]` item), and a planted file the scan must flag, so the row shows it can fail.

use std::path::{Path, PathBuf};

/// What product code may not hold, each a token (no identifier character before it, and for
/// `encode::update` none after it).
const NEEDLES: &[&str] = &[
    "Body {",
    "Body{",
    "Body::default",
    "Body::new",
    "EventRun {",
    "EventRun{",
    "EventRun::new",
    "encode::update",
];

fn ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `src` with its `//` comment lines and every `#[cfg(test)]` item left out (the attribute's
/// item through its closing brace, or through its `;` when it has no body).
fn product_code(src: &str) -> String {
    let mut out = Vec::new();
    let mut lines = src.lines();
    while let Some(line) = lines.next() {
        let t = line.trim_start();
        if t.starts_with("//") {
            continue;
        }
        if t == "#[cfg(test)]" || t.starts_with("#[cfg(all(test") {
            // skip the item: its lines until its braces balance (or its `;` with none open)
            let mut depth: i64 = 0;
            let mut opened = false;
            for item in lines.by_ref() {
                let it = item.trim_start();
                if it.starts_with("//") || (it.starts_with("#[") && !opened) {
                    continue;
                }
                for c in item.chars() {
                    match c {
                        '{' => {
                            depth += 1;
                            opened = true;
                        }
                        '}' => depth -= 1,
                        _ => {}
                    }
                }
                if depth < 0
                    || (opened && depth == 0)
                    || (!opened && item.trim_end().ends_with(';'))
                {
                    break;
                }
            }
            continue;
        }
        out.push(line);
    }
    out.join("\n")
}

/// Each needle `code` holds as a token, with its line.
fn findings(code: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (n, line) in code.lines().enumerate() {
        for needle in NEEDLES {
            let mut from = 0;
            while let Some(i) = line[from..].find(needle) {
                let at = from + i;
                let before = line[..at].chars().next_back().is_some_and(ident);
                let after_at = at + needle.len();
                let after = *needle == "encode::update"
                    && line[after_at..].chars().next().is_some_and(ident);
                if !before && !after {
                    found.push(format!("line {}: {needle}: {}", n + 1, line.trim()));
                }
                from = after_at;
            }
        }
    }
    found
}

/// Every `.rs` file under `dir`, but those whose name holds `test` (test-only modules) and those
/// under a directory named `*_tests` (a test module's own modules).
fn product_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(d) = dirs.pop() {
        for entry in std::fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                if !name.ends_with("_tests") {
                    dirs.push(path);
                }
                continue;
            }
            if name.ends_with(".rs") && !name.contains("test") {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

#[test]
fn product_code_never_builds_a_codec_body() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    let mut scanned = 0usize;
    let mut control = false;
    for path in product_files(&src) {
        let code = product_code(&std::fs::read_to_string(&path).unwrap());
        scanned += 1;
        // the positive control: the native adapter is scanned whole (its state vector, late in
        // the file, answers the wire magic: an engine constant, no body), so neither the cut nor
        // the comment and test stripping dropped it
        if path.ends_with("engine/native.rs") {
            control = code.contains("kessel_crdt::codec::format::WIRE_MAGIC.to_vec()");
        }
        for f in findings(&code) {
            found.push(format!("{}: {f}", path.display()));
        }
    }
    assert!(
        scanned > 50,
        "only {scanned} product files under {}",
        src.display()
    );
    assert!(
        control,
        "engine/native.rs's product code wasn't scanned whole (its state vector's wire magic \
         missing)"
    );
    assert!(
        found.is_empty(),
        "product code builds a codec body:\n{}",
        found.join("\n")
    );
}

/// The plant: a product file that builds a body each way is flagged once per way, the same
/// lines inside a `#[cfg(test)]` module and a `#[cfg(test)]` function are not, and neither is
/// a name that merely ends in `Body` (its literal or its `new`) or an encoder that only starts
/// with `encode::update`.
#[test]
fn planted_body_builds_are_flagged() {
    let planted = r#"
use kessel_crdt::codec::{Body, EventRun};
pub fn a(limits: &Limits) -> Vec<u8> {
    let mut b = Body::default();
    b.runs.push(EventRun { agent, seq, lamport, parents, segments, meta });
    kessel_crdt::codec::encode::update(&b, limits).unwrap().into()
}
pub fn b() { let x = kessel_crdt::codec::Body { roots, runs }; let y = Body{ roots, runs }; }
pub fn c() { let r = EventRun{ agent, seq, lamport, parents, segments, meta }; }
pub fn d() { let x = Body::new(roots, runs); let r = EventRun::new(agent, seq, lamport, parents, segments, meta); }
pub fn fine(e: &EntryBody) { let z = EntryBody { a }; let w = EntryBody::new(a); let p = encode::update_parts(&x); }
#[cfg(test)]
fn helper() {
    let b = Body { roots: vec![], runs: vec![] };
}
pub fn after_helper() {}
#[cfg(test)]
mod tests {
    fn t() {
        let b = Body::default();
        let u = kessel_crdt::codec::encode::update(&b, &l);
    }
}
"#;
    let code = product_code(planted);
    assert!(
        code.contains("pub fn after_helper"),
        "the cut ate product code:\n{code}"
    );
    let found = findings(&code);
    let count = |needle: &str| {
        found
            .iter()
            .filter(|f| f.contains(&format!(": {needle}:")))
            .count()
    };
    assert_eq!(count("Body::default"), 1, "{found:#?}");
    assert_eq!(count("EventRun {"), 1, "{found:#?}");
    assert_eq!(count("EventRun{"), 1, "{found:#?}");
    assert_eq!(count("encode::update"), 1, "{found:#?}");
    assert_eq!(count("Body {"), 1, "{found:#?}");
    assert_eq!(count("Body{"), 1, "{found:#?}");
    assert_eq!(count("Body::new"), 1, "{found:#?}");
    assert_eq!(count("EventRun::new"), 1, "{found:#?}");
    assert_eq!(found.len(), 8, "{found:#?}");
}

/// The plant for the file list: in a planted tree, a product file is listed, and a test file
/// and a test module's own module (under a `*_tests` directory) are not.
#[test]
fn planted_test_modules_are_not_product_files() {
    let id = std::process::id();
    let root = std::env::temp_dir().join(format!("k2mb-codec-guard-plant-{id}"));
    let _ = std::fs::remove_dir_all(&root);
    for p in [
        "store/product.rs",
        "store/thing_tests.rs",
        "store/thing_tests/child.rs",
    ] {
        let path = root.join(p);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "pub fn f() {}\n").unwrap();
    }
    let listed: Vec<PathBuf> = product_files(&root)
        .into_iter()
        .map(|p| p.strip_prefix(&root).unwrap().to_path_buf())
        .collect();
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(
        listed,
        [PathBuf::from("store/product.rs")],
        "row: only the product file is listed"
    );
}
