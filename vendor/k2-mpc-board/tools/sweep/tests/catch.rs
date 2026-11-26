//! The catch rule's self-test. `tests/catch-cases.json` is its pin: the cases of the rule's first
//! self-test, each with the result that rule gave it (a failure's kind and why, the case a script
//! line names, a log's failures, a verdict's lines and exit, the lines a failure is read against,
//! the guard's answer). Every row must come out the same here: each kind that counts is named,
//! and each near miss is refused. A row that differs is printed as `FAILED <what>: ...`, the line
//! the sweep reads as this test's catch, and the test fails at its assert, listing every one.
//! `@@` in a case's source marks the column the failure reports.

use std::collections::BTreeMap;

use k2_mpc_board_sweep::catch;
use serde_json::Value;

/// The rows the table holds at least: a table cut short fails rather than passes.
const FLOOR: usize = 60;

fn table() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/catch-cases.json");
    let text = std::fs::read_to_string(path).expect("check: the table reads");
    serde_json::from_str(&text).expect("check: the table parses")
}

fn rows<'a>(t: &'a Value, section: &str) -> &'a [Value] {
    match t[section].as_array() {
        Some(a) => a,
        None => panic!("the table has no {section} rows"),
    }
}

fn text(v: &Value) -> &str {
    match v.as_str() {
        Some(s) => s,
        None => panic!("the table holds {v} where it wants text"),
    }
}

fn count(v: &Value) -> usize {
    match v.as_u64() {
        Some(n) => n as usize,
        None => panic!("the table holds {v} where it wants a count"),
    }
}

fn texts(v: &Value) -> Vec<String> {
    match v.as_array() {
        Some(a) => a.iter().map(|x| text(x).to_string()).collect(),
        None => panic!("the table holds {v} where it wants a list"),
    }
}

/// A case's source with its `@@` mark taken out: its lines, and the mark's line and column, both
/// 1-based, the column in characters.
fn marked(source: &str) -> (Vec<String>, usize, usize) {
    let mut lines: Vec<String> = source.split('\n').map(str::to_string).collect();
    let mark = match lines.iter().position(|l| l.contains("@@")) {
        Some(i) => i,
        None => panic!("a case's source marks no column: {source:?}"),
    };
    let at = lines[mark].find("@@").unwrap_or_default();
    let col = lines[mark][..at].chars().count() + 1;
    lines[mark] = lines[mark].replacen("@@", "", 1);
    (lines, mark + 1, col)
}

#[derive(Default)]
struct Rows {
    count: usize,
    differ: Vec<String>,
}

impl Rows {
    fn check(&mut self, what: &str, same: bool, detail: impl FnOnce() -> String) {
        self.count += 1;
        if !same {
            let line = format!("FAILED {what}: {}", detail());
            println!("{line}");
            self.differ.push(line);
        }
    }
}

#[test]
fn every_row_holds() {
    let t = table();
    let mut r = Rows::default();

    for row in rows(&t, "classify") {
        let path = text(&row["path"]);
        let got = match row["source"].as_str() {
            None => catch::classify(path, 9, 1, &["x".to_string()]),
            Some(source) => {
                let (lines, line, col) = marked(source);
                catch::classify(path, line, col, &lines)
            }
        };
        let want = (row["kind"].as_str(), text(&row["why"]));
        r.check(text(&row["what"]), (got.0, got.1) == want, || {
            format!(
                "wanted {:?} ({}), got {:?} ({})",
                want.0, want.1, got.0, got.1
            )
        });
    }

    for row in rows(&t, "script_case") {
        let got = catch::script_case(text(&row["line"]));
        let want = row["case"].as_str();
        r.check(text(&row["what"]), got.as_deref() == want, || {
            format!("wanted {want:?}, got {got:?}")
        });
    }

    for row in rows(&t, "locations") {
        let got: Vec<(String, String, usize, usize)> =
            catch::locations(text(&row["log"]), text(&row["under"]))
                .into_iter()
                .map(|f| (f.test, f.path, f.line, f.col))
                .collect();
        let want: Vec<(String, String, usize, usize)> = match row["found"].as_array() {
            Some(a) => a
                .iter()
                .map(|f| {
                    (
                        text(&f[0]).to_string(),
                        text(&f[1]).to_string(),
                        count(&f[2]),
                        count(&f[3]),
                    )
                })
                .collect(),
            None => panic!("a locations row lists no failures"),
        };
        r.check(text(&row["what"]), got == want, || {
            format!("wanted {want:?}, got {got:?}")
        });
    }

    for row in rows(&t, "verdict") {
        let counts: Vec<(String, u64)> = match row["counts"].as_array() {
            Some(a) => a
                .iter()
                .map(|c| (text(&c[0]).to_string(), count(&c[1]) as u64))
                .collect(),
            None => panic!("a verdict row has no counts"),
        };
        let counts: Vec<(&str, u64)> = counts.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        let (lines, code) = catch::verdict(&counts, &texts(&row["problems"]));
        let want = (texts(&row["lines"]), count(&row["code"]) as i32);
        let finished = lines.iter().any(|l| l == "mutants finished");
        r.check(
            text(&row["what"]),
            (lines.clone(), code) == want && finished == (code == 0),
            || {
                format!(
                    "wanted exit {} with {:?}, got {code} with {lines:?}",
                    want.1, want.0
                )
            },
        );
    }

    for row in rows(&t, "run_lines") {
        let path = text(&row["path"]);
        let mutated: BTreeMap<String, String> = match row["mutated"].as_object() {
            Some(m) => m
                .iter()
                .map(|(k, v)| (k.clone(), text(v).to_string()))
                .collect(),
            None => panic!("a run_lines row has no mutated files"),
        };
        let disk = texts(&row["disk"]);
        let lines = catch::run_lines(path, &mutated, |_| disk.clone());
        let want = texts(&row["lines"]);
        let mut same = lines == want;
        let mut kind = None;
        if !row["line"].is_null() {
            let got = catch::classify(path, count(&row["line"]), count(&row["col"]), &lines);
            same &= (got.0, got.1) == (row["kind"].as_str(), text(&row["why"]));
            kind = Some(got);
        }
        r.check(text(&row["what"]), same, || {
            format!(
                "wanted {want:?} (kind {:?}), got {lines:?} (kind {kind:?})",
                row["kind"]
            )
        });
    }

    for row in rows(&t, "guard") {
        let got = catch::moves_test_lines(
            text(&row["path"]),
            text(&row["text"]),
            text(&row["old"]),
            text(&row["new"]),
        );
        let want = row["moves"].as_bool();
        r.check(text(&row["what"]), Some(got) == want, || {
            format!("wanted {want:?}, got {got}")
        });
    }

    let (rows, differ) = (r.count, r.differ.len());
    println!("catch self-test: {rows} rows, {differ} differ");
    assert!(
        r.count >= FLOOR,
        "the table holds {} rows, under its floor of {FLOOR}",
        r.count
    );
    assert!(
        r.differ.is_empty(),
        "{} of {} rows differ:\n{}",
        r.differ.len(),
        r.count,
        r.differ.join("\n")
    );
}
