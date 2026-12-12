//! A measurement of formula identity through keys over the rust_xlsxwriter test set
//! (`corpus/xlsxwriter.tsv`, fetched with `scripts/fetch-corpus.sh`): for every cell formula of
//! every file the live import reads, its A1 text to keys and back to A1 must give the same
//! bytes, or the formula stays as text and its sheets can't shift live. It runs when
//! `XLSX_XLSXWRITER_CORPUS` names the folder the files were fetched to, and says it skipped
//! otherwise. Output names files and counts only, never their contents.

use std::collections::BTreeMap;
use std::path::PathBuf;

use k2_mpc_xlsx::live::{import, KeyStats};
use k2_mpc_xlsx::XlsxLimits;

#[test]
fn formula_identity_over_the_corpus() {
    let Ok(dir) = std::env::var("XLSX_XLSXWRITER_CORPUS") else {
        println!("identity: skipped (XLSX_XLSXWRITER_CORPUS isn't set)");
        return;
    };
    let man = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../corpus/xlsxwriter.tsv");
    let text = std::fs::read_to_string(man).expect("the manifest");
    let mut files = 0u64;
    let mut imported = 0u64;
    let mut declined: BTreeMap<&'static str, u64> = BTreeMap::new();
    let mut t = KeyStats::default();
    let mut odd: Vec<String> = Vec::new();
    for line in text
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let name = line.split('\t').next().expect("a name");
        let bytes = std::fs::read(PathBuf::from(&dir).join(name)).expect("a fetched file");
        files += 1;
        match import(&bytes, &XlsxLimits::default()) {
            Ok(i) => {
                imported += 1;
                let s = i.stats;
                if s.not_identical > 0 && odd.len() < 20 {
                    odd.push(name.to_owned());
                }
                t.formulas += s.formulas;
                t.keyed += s.keyed;
                t.no_refs += s.no_refs;
                t.kept_3d += s.kept_3d;
                t.not_identical += s.not_identical;
                t.array_unkeyed += s.array_unkeyed;
                t.worksheets += s.worksheets;
                t.shift_blocked += s.shift_blocked;
            }
            Err(d) => *declined.entry(d.code).or_default() += 1,
        }
    }
    println!("identity: files {files}, imported live {imported}, declined {declined:?}");
    println!(
        "identity: formulas {}, keyed and identical {}, no reference {}, kept as text: three-dimensional or external {}, not identical {}; array ranges unkeyed {}",
        t.formulas, t.keyed, t.no_refs, t.kept_3d, t.not_identical, t.array_unkeyed
    );
    println!(
        "identity: worksheets {}, whose rows and columns can't shift live {}",
        t.worksheets, t.shift_blocked
    );
    println!("identity: files with a formula not identical through keys (first 20): {odd:?}");
    assert_eq!(
        t.keyed + t.no_refs + t.kept_3d + t.not_identical,
        t.formulas,
        "every formula is counted once"
    );
}
