//! `gnu-parity` against the tool it replaced, from tests/data/gnu-parity: the golden corpus
//! (frozen in its row) and planted corpora, with the GNU tools stood in for by
//! tests/data/gnu-parity/fake (shell builtins only, so the rows read the same on every machine); the same stdout and exit code on each. The live comparison with the real
//! GNU tools is tools/tests/gnu-parity.sh, on a Linux node.

mod common;
use common::*;

const TABLE: &str = include_str!("data/gnu-parity/gnu-parity.tsv");

#[test]
fn every_corpus_compares_as_the_old_tool() {
    let fake = data("gnu-parity").join("fake").join("bin");
    let path = format!(
        "{}:{}",
        fake.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let env = [("PATH", path.as_str()), ("LC_ALL", "C.UTF-8")];
    let rows = rows(TABLE);
    let mut wrong = Vec::new();
    for r in &rows {
        let (case, corpus, old_code, old_out) = (&r[0], unescape(&r[1]), &r[2], unescape(&r[3]));
        let t = Temp::new("gnuparity");
        std::fs::write(t.path().join("corpus.golden"), &corpus).unwrap();
        let out = run(&["gnu-parity", "corpus.golden"], b"", &env, t.path());
        let want_code: i32 = old_code.parse().unwrap();
        if out.code != want_code || text(&out.stdout) != old_out {
            wrong.push(format!(
                "{case}: want exit {want_code} {old_out:?}, got exit {} {:?} ({})",
                out.code,
                text(&out.stdout),
                text(&out.stderr).trim()
            ));
        }
    }
    let golden = rows
        .iter()
        .find(|r| r[0] == "golden")
        .expect("the golden row");
    assert!(
        unescape(&golden[3]).starts_with("gnu-parity: 314 cases compared"),
        "the golden row lost cases: {}",
        &golden[3][..80.min(golden[3].len())]
    );
    report("gnu-parity.tsv", rows.len(), 18, wrong);
}
