//! `pack-check engine-free` and `carrier-row` against the Python that scripts/pack-checks/*.sh
//! ran before, from tests/data/pack-check (its generator is in the table's git history). The
//! exit code and first line are the old script's exactly; the findings after it are the same
//! lines (the old script listed them in its folder walk's order, which the file system chose;
//! the new one walks in name order).
//!
//! `pack-check deps` and `credit` against a type pack's own checks as they were before the tools
//! binary, their constants set from each row's settings, from tests/data/pack-check-deps and
//! tests/data/pack-check-credit: the exit code and stdout are the old check's, with one
//! allowance for `credit`: the files it names as unlisted sources come last, and the old check
//! listed them in its folder walk's order (the table holds them sorted), so they compare as a
//! set.

mod common;
use common::*;

use std::path::Path;
use std::process::Command;

const TABLE: &str = include_str!("data/pack-check/pack-check.tsv");
const DEPS: &str = include_str!("data/pack-check-deps/pack-check-deps.tsv");
const CREDIT: &str = include_str!("data/pack-check-credit/pack-check-credit.tsv");
const DEPS_FLOOR: usize = 339;
const CREDIT_FLOOR: usize = 262;

fn lines_as_set(s: &str) -> (String, Vec<String>) {
    let mut it = s.lines();
    let first = it.next().unwrap_or("").to_string();
    let mut rest: Vec<String> = it.map(str::to_string).collect();
    rest.sort();
    (first, rest)
}

#[test]
fn every_stand_in_pack_judges_as_the_old_script() {
    let rows = rows(TABLE);
    let mut wrong = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        let (check, meta, old_code, old_out) = (&r[0], &r[1], &r[2], unescape(&r[3]));
        let t = Temp::new("pack");
        let pack = t.path().join("pack");
        std::fs::create_dir(&pack).unwrap();
        for f in &r[4..] {
            let (p, c) = f.split_once('=').expect("PATH=CONTENT");
            let full = pack.join(unescape(p));
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(&full, unescape(c)).unwrap();
        }
        let out = if check == "engine-free" {
            std::fs::write(t.path().join("meta.json"), meta).unwrap();
            run(
                &[
                    "pack-check",
                    "engine-free",
                    "pack",
                    "--metadata",
                    "meta.json",
                ],
                b"",
                &[],
                t.path(),
            )
        } else {
            run(&["pack-check", "carrier-row", "pack"], b"", &[], t.path())
        };
        let want_code: i32 = old_code.parse().unwrap();
        if out.code != want_code || lines_as_set(&text(&out.stdout)) != lines_as_set(&old_out) {
            wrong.push(format!(
                "row {i} {check} {:?}: want exit {want_code} {old_out:?}, got exit {} {:?} ({})",
                &r[4..],
                out.code,
                text(&out.stdout),
                text(&out.stderr).trim()
            ));
        }
    }
    report("pack-check.tsv", rows.len(), 260, wrong);
}

/// A table field as bytes: `\\`, `\n`, `\t`, `\r`, and `\xNN` as the byte NN (a file's bytes
/// need not be UTF-8).
fn unescape_bytes(field: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut chars = field.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            let mut b = [0; 4];
            out.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
            continue;
        }
        match chars.next() {
            Some('\\') => out.push(b'\\'),
            Some('n') => out.push(b'\n'),
            Some('t') => out.push(b'\t'),
            Some('r') => out.push(b'\r'),
            Some('x') => {
                let hex: String = chars.by_ref().take(2).collect();
                out.push(u8::from_str_radix(&hex, 16).expect("check: a \\x escape in the table"));
            }
            other => unreachable!("an escape the table doesn't write: {other:?}"),
        }
    }
    out
}

/// One setting of a row's settings text: the value of the first `KEY value` line.
fn setting(config: &str, key: &str) -> Option<String> {
    config
        .lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(' ').map(str::to_string))
}

#[test]
fn every_stand_in_crate_judges_its_dependencies_as_the_old_check() {
    let rows = rows(DEPS);
    let mut wrong = Vec::new();
    for r in &rows {
        let (case, config, meta, manifest, old_code, old_out) =
            (&r[0], unescape(&r[1]), &r[2], &r[3], &r[4], unescape(&r[5]));
        let t = Temp::new("deps");
        let pack = t.path().join("pack");
        std::fs::create_dir(&pack).unwrap();
        std::fs::write(t.path().join("deps.conf"), &config).unwrap();
        let mut args = vec!["pack-check", "deps", "pack", "--config", "deps.conf"];
        if meta != "-" {
            std::fs::write(t.path().join("meta.json"), unescape_bytes(meta)).unwrap();
            args.extend(["--metadata", "meta.json"]);
        }
        if manifest != "-" {
            let rel = setting(&config, "separate-manifest").expect("check: a manifest's path");
            let p = pack.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, unescape_bytes(manifest)).unwrap();
        }
        let out = run(&args, b"", &[], t.path());
        let want_code: i32 = old_code.parse().unwrap();
        if out.code != want_code || text(&out.stdout) != old_out {
            wrong.push(format!(
                "{case}: want exit {want_code} {old_out:?}, got exit {} {:?} ({})\n  config {config:?}",
                out.code,
                text(&out.stdout),
                text(&out.stderr).trim()
            ));
        }
    }
    report("pack-check-deps.tsv", rows.len(), DEPS_FLOOR, wrong);
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("check: git runs");
    assert!(out.status.success(), "git {args:?}: {}", text(&out.stderr));
}

/// The stdout of `credit` with its trailing lines that name unlisted sources sorted: the old
/// check listed them in its folder walk's order.
fn credit_lines(s: &str) -> Vec<String> {
    let mut lines: Vec<String> = s.lines().map(str::to_string).collect();
    let k = lines
        .iter()
        .rposition(|l| !l.ends_with(", and it is not on the list of ported files"))
        .map_or(0, |i| i + 1);
    lines[k..].sort();
    lines
}

#[test]
fn every_stand_in_tree_judges_its_credit_as_the_old_check() {
    let rows = rows(CREDIT);
    let mut wrong = Vec::new();
    for r in &rows {
        let (case, config, tracked, root, old_code, old_out) =
            (&r[0], unescape(&r[1]), &r[2], &r[3], &r[4], unescape(&r[5]));
        let t = Temp::new("credit");
        let pack = t.path().join("pack");
        if root == "dir" {
            std::fs::create_dir(&pack).unwrap();
            for f in &r[6..] {
                let (p, c) = f.split_once('=').expect("check: PATH=CONTENT");
                let p = unescape(p);
                if let Some(dir) = p.strip_suffix('/') {
                    std::fs::create_dir_all(pack.join(dir)).unwrap();
                    continue;
                }
                let full = pack.join(&p);
                std::fs::create_dir_all(full.parent().unwrap()).unwrap();
                std::fs::write(&full, unescape_bytes(c)).unwrap();
            }
            if tracked != "-" {
                git(&pack, &["init", "-q"]);
                if tracked == "*" {
                    git(&pack, &["add", "-A"]);
                } else if tracked != "none" {
                    let mut a = vec!["add", "--"];
                    a.extend(tracked.split(','));
                    git(&pack, &a);
                }
            }
        }
        std::fs::write(t.path().join("credit.conf"), &config).unwrap();
        let out = run(
            &["pack-check", "credit", "pack", "--config", "credit.conf"],
            b"",
            &[],
            t.path(),
        );
        let want_code: i32 = old_code.parse().unwrap();
        let got = text(&out.stdout);
        if out.code != want_code || credit_lines(&got) != credit_lines(&old_out) {
            wrong.push(format!(
                "{case}: want exit {want_code} {old_out:?}, got exit {} {got:?} ({})\n  config {config:?}",
                out.code,
                text(&out.stderr).trim()
            ));
        }
    }
    report("pack-check-credit.tsv", rows.len(), CREDIT_FLOOR, wrong);
}

#[test]
fn a_missing_pack_is_not_found() {
    let t = Temp::new("pack-missing");
    let out = run(&["pack-check", "carrier-row", "nope"], b"", &[], t.path());
    assert_eq!(out.code, 4, "{}", text(&out.stderr));
}
