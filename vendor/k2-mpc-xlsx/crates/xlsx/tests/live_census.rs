//! A measurement over the rust_xlsxwriter test set: why worksheets can't shift rows and columns
//! live, by category, under the rules in force ([`k2_mpc_xlsx::shiftable::blockers`]). Sheets per blocker, sheets with that blocker alone, and the
//! live import's own count of sheets that can't shift. Runs when `XLSX_XLSXWRITER_CORPUS` is
//! set; counts and categories only.

use std::collections::BTreeMap;
use std::path::PathBuf;

use k2_mpc_xlsx::live::import;
use k2_mpc_xlsx::read::{open_package, read_package};
use k2_mpc_xlsx::shiftable::blockers;
use k2_mpc_xlsx::XlsxLimits;

#[derive(Default)]
struct Tally {
    blocked: u64,
    by: BTreeMap<String, u64>,
    alone: BTreeMap<String, u64>,
}

impl Tally {
    fn add(&mut self, set: &std::collections::BTreeSet<String>) {
        if set.is_empty() {
            return;
        }
        self.blocked += 1;
        for c in set {
            *self.by.entry(c.clone()).or_default() += 1;
        }
        if set.len() == 1 {
            *self
                .alone
                .entry(set.iter().next().unwrap().clone())
                .or_default() += 1;
        }
    }
    fn print(&self, what: &str) {
        println!("census {what}: blocked worksheets {}", self.blocked);
        let mut v: Vec<(&String, &u64)> = self.by.iter().collect();
        v.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        for (c, n) in v {
            println!(
                "census {what}: {c}: {n} sheets, {} with it alone",
                self.alone.get(c).copied().unwrap_or(0)
            );
        }
    }
}

#[test]
fn census_of_shift_blockers() {
    let Ok(dir) = std::env::var("XLSX_XLSXWRITER_CORPUS") else {
        println!("census: skipped (XLSX_XLSXWRITER_CORPUS isn't set)");
        return;
    };
    let man = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../corpus/xlsxwriter.tsv");
    let text = std::fs::read_to_string(man).expect("the manifest");
    let l = XlsxLimits::default();
    let mut now = Tally::default();
    let (mut sheets, mut live_blocked) = (0u64, 0u64);
    for line in text
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let name = line.split('\t').next().expect("a name");
        let bytes = std::fs::read(PathBuf::from(&dir).join(name)).expect("a fetched file");
        let Ok(i) = import(&bytes, &l) else { continue };
        live_blocked += i.stats.shift_blocked;
        sheets += i.stats.worksheets;
        let pkg = open_package(&bytes, &l).expect("it imported");
        let wb = read_package(&pkg, &l).expect("it imported");
        for (s, b) in wb.sheets.iter().zip(blockers(&pkg, &wb)) {
            if s.kind != k2_mpc_xlsx::model::SheetKind::Worksheet {
                continue;
            }
            now.add(&b);
        }
    }
    println!("census: worksheets {sheets}, the live import's shift = 0: {live_blocked}");
    now.print("now");
}
