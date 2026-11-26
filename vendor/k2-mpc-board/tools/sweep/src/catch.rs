//! The written rule for what counts as a mutant's catch, used by the sweep.
//!
//! A failing line counts when it's in test code, under `crates/board/tests/` or `bridge/tests/`,
//! and it's one of:
//!  - an assert macro: `assert!`, `assert_eq!`, `assert_ne!`, or a `debug_assert` form
//!    (`[assert]`);
//!  - `.expect_err("...")` with a string literal: refusing is the check (`[expect_err]`);
//!  - `panic!("...", ...)` whose first argument is a literal, which may start on the next line
//!    (`[panic]`);
//!  - `.expect("check: ...")`: the test's own stated check that a call succeeds (`[check]`).
//!
//! A unit test in library source, inside its `#[cfg(test)]` module, is test code as a test file
//! is. In `tests/support/` (either crate's), helpers are mostly setup, so only an assert macro or
//! a message starting `check:` counts there. Nothing else counts: a plain `expect`, `unwrap`, an
//! index, arithmetic, a message that isn't a literal, or anything in library source outside a
//! test module.
//!
//! A script's or the JavaScript checker's own FAILED line is its catch, when it names the planted
//! case before a colon: `FAILED <case>: <what went wrong>`. A bare FAILED line doesn't count.
//!
//! Text is read as Python's `re` and slicing read it when the rule was first written: columns and
//! slices count characters, and a pattern matches from the start of its text.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use regex::Regex;

use crate::repr;

/// Test files, from the repo root.
pub const TESTS: &[&str] = &["crates/board/tests/", "bridge/tests/"];
/// Test helpers, mostly setup.
pub const SUPPORT: &[&str] = &["crates/board/tests/support/", "bridge/tests/support/"];
/// Library source, whose `#[cfg(test)]` module is test code. The bridge is its own workspace:
/// cargo prints its paths from `bridge/`, which [`locations`] adds back.
pub const SRC: &[&str] = &["crates/board/src/", "bridge/src/"];

/// One failure in a cargo test log: the test, and where it failed, from the repo root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub test: String,
    pub path: String,
    pub line: usize,
    pub col: usize,
}

fn pattern(cell: &'static OnceLock<Regex>, text: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(text).unwrap_or_else(|e| panic!("a fixed pattern: {e}")))
}

fn assert_macro() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    pattern(&CELL, r"^(debug_)?assert(_eq|_ne)?!\s*\(")
}

fn call() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    pattern(
        &CELL,
        r#"(?s)^(expect_err|expect|panic!)\s*\(\s*(r#*)?"(.*)"#,
    )
}

fn module() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    pattern(&CELL, r"^\s*(pub(\(\w+\))? )?mod \w+")
}

fn failed_line() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    pattern(&CELL, r"^FAILED ([^:\s][^:]*): \S")
}

fn panicked() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    pattern(
        &CELL,
        r"thread '([^']+)'[^\n]* panicked at ([^\s:]+):(\d+):(\d+):",
    )
}

fn under_any(path: &str, folders: &[&str]) -> bool {
    folders.iter().any(|f| path.starts_with(f))
}

/// `line` from its 1-based column on, in characters; a column of 0 is the last character, as a
/// slice from -1 is.
fn from_col(line: &str, col: usize) -> String {
    match col {
        0 => line.chars().last().map(String::from).unwrap_or_default(),
        _ => line.chars().skip(col - 1).collect(),
    }
}

/// The kind that counts for a failure at `path:line:col`, or none, with a word on why.
///
/// `lines` is the file's text as a list of lines, as the run read it.
pub fn classify(
    path: &str,
    line: usize,
    col: usize,
    lines: &[String],
) -> (Option<&'static str>, &'static str) {
    if line < 1 || line > lines.len() {
        return (None, "no such line");
    }
    if under_any(path, SRC) {
        let start = test_module(lines);
        if start.map_or(true, |s| line < s) {
            return (None, "library");
        }
    } else if !under_any(path, TESTS) {
        return (None, "not test code");
    }
    // The failing expression starts at the column, and a literal may follow on the next lines.
    let text = format!(
        "{}\n{}",
        from_col(&lines[line - 1], col),
        lines[line..lines.len().min(line + 3)].join("\n")
    );
    let text = text.trim_start_matches('.');
    if assert_macro().is_match(text) {
        return (Some("assert"), "");
    }
    let Some(m) = call().captures(text) else {
        return (None, "not a check");
    };
    let what = m.get(1).map_or("", |g| g.as_str());
    let rest = m.get(3).map_or("", |g| g.as_str());
    if rest.starts_with("check:") {
        return (Some("check"), "");
    }
    if under_any(path, SUPPORT) {
        return (None, "support");
    }
    if what == "expect_err" {
        return (Some("expect_err"), "");
    }
    if what == "panic!" {
        return (Some("panic"), "");
    }
    (None, "expect")
}

/// The line a file's `#[cfg(test)] mod` starts at, 1-based, or none. Unit tests sit at the end.
pub fn test_module(lines: &[String]) -> Option<usize> {
    for (i, pair) in lines.windows(2).enumerate() {
        if pair[0].trim() == "#[cfg(test)]" && module().is_match(&pair[1]) {
            return Some(i + 1);
        }
    }
    None
}

/// The planted case a script's FAILED line names, or none for a bare one.
pub fn script_case(line: &str) -> Option<String> {
    failed_line()
        .captures(line)
        .and_then(|m| m.get(1))
        .map(|g| g.as_str().to_string())
}

/// The lines a failure at `path` is read against: the run's own source. For the file a mutant
/// changed that's its mutated text, kept from before the restore (`mutated`, by path), so a mutant
/// that adds or removes lines can't move a catch; every other file is as `read` gives it.
pub fn run_lines(
    path: &str,
    mutated: &BTreeMap<String, String>,
    read: impl Fn(&str) -> Vec<String>,
) -> Vec<String> {
    if mutated.contains_key(path) {
        return mutated[path].split('\n').map(str::to_string).collect();
    }
    read(path)
}

/// Whether turning `old` into `new` changes the line count of a Rust file that holds test code:
/// a test file, or library source with a `#[cfg(test)]` module. A sweep refuses such a mutant,
/// as a backstop to [`run_lines`].
pub fn moves_test_lines(path: &str, text: &str, old: &str, new: &str) -> bool {
    if !path.ends_with(".rs") || old.matches('\n').count() == new.matches('\n').count() {
        return false;
    }
    if under_any(path, TESTS) {
        return true;
    }
    let lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    under_any(path, SRC) && test_module(&lines).is_some()
}

/// A sweep's last lines and its exit: 3 when no mutant ran, 4 when one needs a look (a survivor,
/// a stale pattern, a build that failed, a failure at no line that counts), 0 when every one
/// held. `mutants finished` is printed only then. A sweep exits with this code.
pub fn verdict(counts: &[(&str, u64)], problems: &[String]) -> (Vec<String>, i32) {
    let total: u64 = counts.iter().map(|(_, n)| n).sum();
    if total == 0 {
        return (vec!["mutants result: none ran".to_string()], 3);
    }
    let each: Vec<String> = counts.iter().map(|(k, n)| format!("{k}={n}")).collect();
    let mut lines = vec![
        format!("mutants result: total={total} {}", each.join(" ")),
        format!("needs a look: {}", repr::list(problems)),
    ];
    if !problems.is_empty() {
        return (lines, 4);
    }
    lines.push("mutants finished".to_string());
    (lines, 0)
}

/// Every failure in a cargo test log, in order. `under` is the folder of the workspace that ran,
/// from the repo root (`bridge/`): a relative path it printed is put back under it, so a path is
/// always from the repo root.
pub fn locations(out: &str, under: &str) -> Vec<Failure> {
    let mut found = Vec::new();
    for m in panicked().captures_iter(out) {
        let mut path = m[2].to_string();
        if !under.is_empty() && !path.starts_with('/') && !path.starts_with(under) {
            path = format!("{under}{path}");
        }
        found.push(Failure {
            test: m[1].to_string(),
            path,
            line: m[3].parse().unwrap_or(0),
            col: m[4].parse().unwrap_or(0),
        });
    }
    found
}
