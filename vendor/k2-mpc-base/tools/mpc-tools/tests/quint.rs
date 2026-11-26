//! `quint lint` and `quint export-check` against the tools they replaced, from
//! tests/data/quint/quint.tsv: the same stdout, exit code and first line of stderr on every
//! case. Quint and Java are replayed from tests/data/quint/recorded
//! (replay.sh; recorded once on a node with Quint 0.33 and Apalache), so this test runs neither.
//! It needs sh, gzip and sha256sum (or shasum).

mod common;
use common::*;

const TABLE: &str = include_str!("data/quint/quint.tsv");
const JAR: &str = "/nonexistent/apalache.jar";

#[test]
fn every_case_runs_as_the_old_tools() {
    let dir = data("quint");
    let replay = dir.join("replay.sh");
    let replay = format!("'{}'", replay.display().to_string().replace('\'', r"'\''"));
    let quint = format!("sh {replay} quint");
    let java = format!("sh {replay} java");
    let recorded = dir.join("recorded").display().to_string();
    let env = [
        ("REPLAY_MODE", "replay"),
        ("REPLAY_DIR", recorded.as_str()),
        ("QUINT", quint.as_str()),
        ("JAVA", java.as_str()),
    ];
    let rows = rows(TABLE);
    let mut wrong = Vec::new();
    for r in &rows {
        let (case, tool, args, old_code, old_out, old_err) =
            (&r[0], &r[1], &r[2], &r[3], unescape(&r[4]), unescape(&r[5]));
        let mut argv: Vec<&str> = vec!["quint"];
        let sub = match tool.as_str() {
            "lint" => {
                argv.push("lint");
                "lint"
            }
            "export" => {
                argv.extend(["export-check", "--apalache-jar", JAR]);
                "export"
            }
            other => panic!("{case}: unknown tool {other}"),
        };
        argv.extend(args.split(' '));
        let out = run(&argv, b"", &env, &dir.join(sub));
        let want_code: i32 = old_code.parse().unwrap();
        let err = text(&out.stderr);
        let first = err.split('\n').next().unwrap_or("");
        if out.code != want_code || text(&out.stdout) != old_out || first != old_err {
            wrong.push(format!(
                "{case}: want exit {want_code} {old_out:?} / {old_err:?}, got exit {} {:?} / {:?}",
                out.code,
                text(&out.stdout),
                err
            ));
        }
    }
    report("quint.tsv", rows.len(), 20, wrong);
}

/// The lint's planted findings are there: a table that lost them would pass as clean.
#[test]
fn the_planted_cases_are_found() {
    let rows = rows(TABLE);
    let cases = rows
        .iter()
        .find(|r| r[0] == "l_cases")
        .expect("the l_cases row");
    let out = unescape(&cases[4]);
    for bad in ["bad_eq_and", "bad_plus_cmp", "bad_user_lambda", "bad_range"] {
        assert!(out.contains(bad), "l_cases: {bad} not found in {out:?}");
    }
    assert!(
        !out.contains("ok_"),
        "l_cases: an ok_ case is flagged: {out:?}"
    );
    let swallow = rows
        .iter()
        .find(|r| r[0] == "e_swallow")
        .expect("the e_swallow row");
    assert_eq!(swallow[3], "1", "e_swallow: the export check found nothing");
    assert!(unescape(&swallow[4]).contains("DIFFERS"));
    let clean = rows.iter().find(|r| r[0] == "e_clean").expect("e_clean");
    assert_eq!(clean[3], "0", "e_clean: {}", clean[4]);
}
