//! The rust_xlsxwriter test set (workbooks saved by a spreadsheet app, fetched by reference:
//! `corpus/xlsxwriter.tsv`, `scripts/fetch-corpus.sh`). It runs when `XLSX_XLSXWRITER_CORPUS`
//! names the folder the files were fetched to, and says it skipped otherwise. Output names
//! files and refusal codes only, never their contents.
//!
//! On every file: the manifest's outcome (`ok`, or `refuse:<code>`); for a file that reads,
//! the package written back through the shared layer is byte-exact, every reference into the
//! workbook resolves to keys, every row and every cell's column is keyed, a shared formula
//! group has one R1C1 form, and the index draft passes the kit's shape check.

use std::collections::HashMap;
use std::path::PathBuf;

use k2_mpc_base::index::{IndexLimits, IndexOutcome, INDEX_TEXT_MAX};
use k2_mpc_xlsx::model::FormulaKind;
use k2_mpc_xlsx::{index::draft_of, passthrough, read, XlsxLimits};

fn manifest() -> Vec<(String, String, String)> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../corpus/xlsxwriter.tsv");
    let text = std::fs::read_to_string(&p).expect("the manifest");
    text.lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            assert_eq!(f.len(), 3, "a manifest row has three fields");
            (f[0].to_owned(), f[1].to_owned(), f[2].to_owned())
        })
        .collect()
}

#[test]
fn the_manifest_names_each_file_once_with_a_hash_and_an_outcome() {
    let rows = manifest();
    assert_eq!(rows.len(), 1049);
    let mut seen = std::collections::BTreeSet::new();
    for (n, sum, expect) in &rows {
        assert!(seen.insert(n), "{n} twice");
        assert!(
            sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()),
            "{n}"
        );
        assert!(expect == "ok" || expect.starts_with("refuse:"), "{n}");
        assert_eq!(
            n.ends_with(".xlsm"),
            expect == "refuse:macros",
            "{n}: macro-enabled files, and only they, are refused for macros"
        );
    }
}

fn one_file(n: &str, bytes: &[u8], expect: &str) -> Result<&'static str, String> {
    let wb = match read(bytes) {
        Ok(wb) if expect == "ok" => wb,
        Ok(_) => return Err(format!("{n}: read, not {expect}")),
        Err(e) if expect == format!("refuse:{}", e.code()) => return Ok("refused"),
        Err(e) => return Err(format!("{n}: {} ({e}), not {expect}", e.code())),
    };
    let back = passthrough(bytes, &XlsxLimits::default()).map_err(|e| format!("{n}: {e}"))?;
    if back != bytes {
        return Err(format!("{n}: the package didn't write back byte for byte"));
    }
    for (i, s) in wb.sheets.iter().enumerate() {
        let mut groups: HashMap<u32, String> = HashMap::new();
        for r in &s.rows {
            if s.row_key(r.index) != Some(&r.key) {
                return Err(format!("{n}: a row without its key"));
            }
            for c in &r.cells {
                if s.col_key(c.col).is_none() {
                    return Err(format!("{n}: a cell's column without a key"));
                }
                let Some(f) = &c.formula else { continue };
                for x in &f.refs {
                    if wb.target_sheet(x, Some(i)).is_some() && wb.keyed(x, Some(i)).is_none() {
                        return Err(format!("{n}: a reference into the workbook without keys"));
                    }
                }
                if let FormulaKind::Shared { si, .. } = f.kind {
                    if f.text.contains("#REF!") {
                        continue;
                    }
                    let r1c1 = groups.entry(si).or_insert_with(|| f.r1c1.clone());
                    if *r1c1 != f.r1c1 {
                        return Err(format!("{n}: a shared group with two R1C1 forms"));
                    }
                }
            }
        }
    }
    let limits = IndexLimits::new(100_000, 64, 64 << 20, INDEX_TEXT_MAX);
    let d = draft_of(&wb, &limits).map_err(|e| format!("{n}: not indexed: {e}"))?;
    IndexOutcome::Draft(d)
        .to_wire(&limits)
        .map_err(|e| format!("{n}: the kit refused the draft: {e}"))?;
    Ok("read")
}

#[test]
fn every_file_reads_or_is_refused_as_the_manifest_says() {
    let Some(dir) = std::env::var_os("XLSX_XLSXWRITER_CORPUS") else {
        println!("corpus: skipped (XLSX_XLSXWRITER_CORPUS is not set)");
        return;
    };
    let dir = PathBuf::from(dir);
    let mut failures = Vec::new();
    let mut count: HashMap<&'static str, usize> = HashMap::new();
    let mut codes: HashMap<String, usize> = HashMap::new();
    let rows = manifest();
    for (n, _, expect) in &rows {
        let bytes = std::fs::read(dir.join(n)).unwrap_or_else(|_| panic!("{n}: not fetched"));
        match one_file(n, &bytes, expect) {
            Ok(k) => {
                *count.entry(k).or_default() += 1;
                if k == "refused" {
                    *codes.entry(expect.clone()).or_default() += 1;
                }
            }
            Err(e) => failures.push(e),
        }
    }
    let mut codes: Vec<_> = codes.into_iter().collect();
    codes.sort();
    println!(
        "corpus: {} files: {} read (byte-exact, keyed, indexed), {} refused as listed {codes:?}, {} failed",
        rows.len(),
        count.get("read").copied().unwrap_or(0),
        count.get("refused").copied().unwrap_or(0),
        failures.len()
    );
    for f in failures.iter().take(60) {
        println!("corpus: FAILED {f}");
    }
    assert!(failures.is_empty(), "{} files failed", failures.len());
}
