//! The carrier row over the rust_xlsxwriter test set (`corpus/xlsxwriter.tsv`, fetched with
//! `scripts/fetch-corpus.sh`): every file the live pack takes writes back byte for byte, through
//! the paired hook, through the kit and after a restart
//! (`k2_mpc_base::session::test_support::carrier_judge`). Runs when `XLSX_XLSXWRITER_CORPUS`
//! names the folder; files and counts only.

use std::path::PathBuf;
use std::sync::Arc;

use k2_mpc_base::session::test_support::{carrier_judge, CarrierVerdict};
use k2_mpc_xlsx::live::{import, XlsxLive};
use k2_mpc_xlsx::XlsxLimits;

#[test]
fn every_corpus_file_writes_back_byte_for_byte() {
    let Ok(dir) = std::env::var("XLSX_XLSXWRITER_CORPUS") else {
        println!("carrier corpus: skipped (XLSX_XLSXWRITER_CORPUS isn't set)");
        return;
    };
    let man = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../corpus/xlsxwriter.tsv");
    let text = std::fs::read_to_string(man).expect("the manifest");
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut declined = 0;
    for line in text
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let name = line.split('\t').next().expect("a name");
        let bytes = std::fs::read(PathBuf::from(&dir).join(name)).expect("a fetched file");
        if import(&bytes, &XlsxLimits::default()).is_ok() {
            files.push((name.to_owned(), bytes));
        } else {
            declined += 1;
        }
    }
    let corpus: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice()))
        .collect();
    let verdict = carrier_judge(Arc::new(XlsxLive::default()), &corpus);
    match &verdict {
        Ok(CarrierVerdict::ByteExact { files }) => {
            println!("carrier corpus: {files} files byte for byte, all three legs; {declined} declined by the live import")
        }
        Err(fails) => {
            for f in fails.iter().take(20) {
                println!("carrier corpus: FAIL {f}");
            }
            println!("carrier corpus: {} failures", fails.len());
        }
        Ok(other) => println!("carrier corpus: {other:?}"),
    }
    assert!(
        matches!(verdict, Ok(CarrierVerdict::ByteExact { files: n }) if n == files.len()),
        "the carrier row over the corpus"
    );
}
