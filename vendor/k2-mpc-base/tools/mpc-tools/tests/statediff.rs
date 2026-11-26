//! `undo statediff` against the tool it replaced, from tests/data/statediff: seeded TLC dumps
//! of the undo model's states against seeded enumerator dumps, and hand-picked edge rows; the
//! same stdout and exit code on each.

mod common;
use common::*;

const TABLE: &str = include_str!("data/statediff/statediff.tsv");

#[test]
fn every_dump_pair_compares_as_the_old_tool() {
    let rows = rows(TABLE);
    let mut wrong = Vec::new();
    let mut differing = 0;
    for r in &rows {
        let (case, args, tlc, en, old_code, old_out) = (
            &r[0],
            &r[1],
            unescape(&r[2]),
            unescape(&r[3]),
            &r[4],
            unescape(&r[5]),
        );
        let t = Temp::new("statediff");
        std::fs::write(t.path().join("tlc.dump"), &tlc).unwrap();
        std::fs::write(t.path().join("enum.jsonl"), &en).unwrap();
        let mut argv = vec!["undo", "statediff", "tlc.dump", "enum.jsonl"];
        if !args.is_empty() {
            argv.extend(args.split(' '));
        }
        let out = run(&argv, b"", &[], t.path());
        let want_code: i32 = old_code.parse().unwrap();
        if old_out.contains("ONLY ") {
            differing += 1;
        }
        if out.code != want_code || text(&out.stdout) != old_out {
            wrong.push(format!(
                "{case}: want exit {want_code} {old_out:?}, got exit {} {:?} ({})",
                out.code,
                text(&out.stdout),
                text(&out.stderr).trim()
            ));
        }
    }
    assert!(
        differing >= 40,
        "statediff.tsv: only {differing} rows list states one side lacks"
    );
    report("statediff.tsv", rows.len(), 100, wrong);
}
