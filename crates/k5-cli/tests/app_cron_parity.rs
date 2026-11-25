//! `k5-cli app cron` against the shell CLI's (`cli/src/app-cron.sh`), on
//! the parity rig ([`common::parity`]): the same requests, stdout, stderr
//! and exit code.
//!
//! - `add`: the secret made (re-hosted, not running, another re-host
//!   result) or already granted; every flag, with `=` too; `--json` (exit
//!   1 when `ok` is false).
//! - `list|ls`: crons with and without a last run, none, `--json`, a list
//!   above 256 KiB.
//! - `rm|remove`, `run-now` (a failed run is exit 1) and `logs` (`--id`
//!   and `--limit` on the query).
//! - The usage lines: one JSON line and exit 1, but a value flag as the
//!   last word (`_need_value`, exit 2). The page with no verb.
//! - A refusal (3), a 400 (`_app_db_fail`, 1), a 404 (3), a held 202 (the
//!   shell's refusal line, 3), no daemon (3).
//! - Python's raise on an answer that isn't the shape.
//! - Help never acts.

#![cfg(unix)]

mod common;

use common::parity::*;
use common::stub::Reply;

const VERB: &str = "app";

fn traceback(c: Case) -> Case {
    Case {
        compare: Compare::Traceback,
        ..c
    }
}

fn shell(c: Case) -> Case {
    Case {
        compare: Compare::Shell,
        ..c
    }
}

/// One answer with `status`, and the exit it ends with.
fn one(
    name: &'static str,
    args: &'static [&'static str],
    status: u16,
    body: &str,
    code: i32,
) -> Case {
    case(
        name,
        args,
        &[],
        vec![Reply::Answer(status, body.to_string())],
        owner_and_port,
        code,
        1,
    )
}

fn stop(name: &'static str, args: &'static [&'static str], code: i32) -> Case {
    case(name, args, &[], vec![], owner_and_port, code, 0)
}

const ADDED: &str = r#"{"ok":true,"app":"shop","id":"c0123456789","schedule":"*/15 * * * *","method":"POST","path":"/api/cron/sync é","next":"2026-11-25T10:15:00Z","secret":{"made":true,"rehost":{"result":"done"}}}"#;

const LIST: &str = r#"{"ok":true,"app":"shop","crons":[{"id":"c1","schedule":"*/15 * * * *","method":"GET","path":"/api/cron/a","next":"2026-11-25T10:15:00Z","running":true,"last":{"at":"2026-11-25T10:00:00Z","status":"failed","http":500},"failuresInARow":3},{"id":"c2","schedule":"0 4 * * *","method":"POST","path":"/api/cron/é","next":null,"last":{"at":"t","status":"ok"}},{"id":"c3","schedule":"@hourly","path":"/x","failuresInARow":0,"last":{}}]}"#;

const LOGS: &str = r#"{"ok":true,"app":"shop","logs":[{"id":"c1","path":"/api/cron/a","runs":[{"at":"2026-11-25T10:00:00Z","status":"failed","trigger":"schedule","http":500,"ms":120,"detail":"boom é"},{"at":"t2","status":"skipped_overlap","trigger":"schedule","ms":0},{"at":"t3","status":"ok","trigger":"run-now","ms":null}]},{"id":"c2","path":"/b"}]}"#;

const REFUSED: &str = r#"{"error":{"code":"owner_only","hint":"Only the owner."}}"#;

#[test]
fn add_answers_as_the_shell_does() {
    let rig = Rig::new(VERB, "cronadd");
    let v = vec![
        one(
            "add: made, re-hosted",
            &[
                "cron",
                "add",
                "shop",
                "*/15 * * * *",
                "--path",
                "/api/cron/sync é",
                "--method",
                "post",
                "--timeout",
                "2m",
            ],
            200,
            ADDED,
            0,
        ),
        one(
            "add: every flag with =, an empty word before the App",
            &[
                "cron",
                "add",
                "",
                "shop",
                "0 4 * * *",
                "--path=/api/x",
                "--method=GET",
                "--missed=once",
                "--timeout=5m",
                "--limit=9",
            ],
            200,
            r#"{"id":"c9","schedule":"0 4 * * *","method":"GET","path":"/api/x","secret":{"made":true,"rehost":{"result":"not_running"}}}"#,
            0,
        ),
        one(
            "add: made, another re-host result",
            &["cron", "add", "shop", "@daily", "--path", "/x"],
            200,
            r#"{"id":"c9","secret":{"made":true,"rehost":{"result":"failed"}}}"#,
            0,
        ),
        one(
            "add: made, no re-host",
            &["cron", "add", "shop", "@daily", "--path", "/x"],
            200,
            r#"{"id":"c9","secret":{"made":true}}"#,
            0,
        ),
        one(
            "add: the secret already granted",
            &[
                "cron", "add", "shop", "@daily", "--path", "/x", "--missed", "skip",
            ],
            200,
            r#"{"id":"c9","schedule":"@daily","method":"GET","path":"/x","secret":{"made":false}}"#,
            0,
        ),
        // covers: app cron add --json
        one(
            "add --json",
            &["cron", "add", "--json", "shop", "@daily", "--path", "/x"],
            200,
            ADDED,
            0,
        ),
        // covers: app cron add --json
        one(
            "add --json: ok is false",
            &["cron", "add", "shop", "@daily", "--path", "/x", "--json"],
            200,
            r#"{"ok":false,"note":"é"}"#,
            1,
        ),
        // covers: app cron add
        Case {
            env: with_passport(&[]),
            ..case(
                "add: in a session",
                &["cron", "add", "shop", "@daily", "--path", "/x"],
                &[],
                vec![ok(ADDED)],
                port_only,
                0,
                1,
            )
        },
        one(
            "add: a refusal",
            &["cron", "add", "shop", "@daily", "--path", "/x"],
            403,
            REFUSED,
            3,
        ),
        one(
            "add --json: a refusal",
            &["cron", "add", "shop", "@daily", "--path", "/x", "--json"],
            403,
            REFUSED,
            3,
        ),
        one(
            "add: a 400",
            &["cron", "add", "shop", "bad", "--path", "/x"],
            400,
            r#"{"error":{"code":"bad_schedule","hint":"five fields é"}}"#,
            1,
        ),
        one(
            "add: a 400 that isn't JSON",
            &["cron", "add", "shop", "bad", "--path", "/x"],
            400,
            "nope",
            1,
        ),
        one(
            "add: a 404",
            &["cron", "add", "nosuch", "@daily", "--path", "/x"],
            404,
            r#"{"error":{"code":"app_not_found","hint":"no App nosuch"}}"#,
            3,
        ),
        one(
            "add: held (the shell's refusal line)",
            &["cron", "add", "shop", "@daily", "--path", "/x"],
            202,
            r#"{"status":"held","request":{"id":"w1"},"hint":"held for the owner"}"#,
            3,
        ),
        traceback(one(
            "add: a re-host result that is a list",
            &["cron", "add", "shop", "@daily", "--path", "/x"],
            200,
            r#"{"id":"c9","secret":{"made":true,"rehost":{"result":["done"]}}}"#,
            1,
        )),
        traceback(one(
            "add: an answer that is a list",
            &["cron", "add", "shop", "@daily", "--path", "/x"],
            200,
            "[1]",
            1,
        )),
        traceback(one(
            "add: a last run that is a list",
            &["cron", "add", "shop", "@daily", "--path", "/x"],
            200,
            r#"{"id":"c9","last":[1]}"#,
            1,
        )),
        traceback(one(
            "add: a secret that is a string",
            &["cron", "add", "shop", "@daily", "--path", "/x"],
            200,
            r#"{"id":"c9","secret":"s"}"#,
            1,
        )),
        traceback(one(
            "add --json: an answer that is a list",
            &["cron", "add", "shop", "@daily", "--path", "/x", "--json"],
            200,
            "[1]",
            1,
        )),
        traceback(one(
            "add --json: not JSON",
            &["cron", "add", "shop", "@daily", "--path", "/x", "--json"],
            200,
            "nope",
            1,
        )),
    ];
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn list_rm_run_now_and_logs_answer_as_the_shell_does() {
    let rig = Rig::new(VERB, "cronread");
    let v = vec![
        one("list", &["cron", "list", "shop"], 200, LIST, 0),
        one(
            "ls: an App that needs escaping",
            &["cron", "ls", "shop é&x"],
            200,
            LIST,
            0,
        ),
        one(
            "list: none",
            &["cron", "list", "shop"],
            200,
            r#"{"app":"shop é","crons":[]}"#,
            0,
        ),
        one(
            "list: an id is taken and not sent",
            &["cron", "list", "shop", "c1"],
            200,
            r#"{"app":"shop"}"#,
            0,
        ),
        // covers: app cron list --json
        one(
            "list --json",
            &["cron", "list", "shop", "--json"],
            200,
            LIST,
            0,
        ),
        // covers: app cron list --json
        one(
            "list --json: ok is false",
            &["cron", "list", "--json", "shop"],
            200,
            r#"{"ok":false}"#,
            1,
        ),
        one(
            "list: a refusal",
            &["cron", "list", "shop"],
            403,
            REFUSED,
            3,
        ),
        traceback(one(
            "list: a cron that is a number",
            &["cron", "list", "shop"],
            200,
            r#"{"app":"shop","crons":[{"id":"c1"},1]}"#,
            1,
        )),
        traceback(one(
            "list: crons that are a number",
            &["cron", "list", "shop"],
            200,
            r#"{"app":"shop","crons":5}"#,
            1,
        )),
        one(
            "rm",
            &["cron", "rm", "shop", "c0123456789"],
            200,
            r#"{"ok":true,"removed":"c0123456789","app":"shop","note":"its runs are kept é"}"#,
            0,
        ),
        one(
            "remove: an answer with nothing",
            &["cron", "remove", "shop", "c1"],
            200,
            "{}",
            0,
        ),
        // covers: app cron rm --json
        one(
            "rm --json",
            &["cron", "rm", "shop", "c1", "--json"],
            200,
            r#"{"ok":true,"removed":"c1"}"#,
            0,
        ),
        one(
            "rm: a 404",
            &["cron", "rm", "shop", "c1"],
            404,
            r#"{"error":{"code":"not_found","hint":"no cron c1"}}"#,
            3,
        ),
        one(
            "run-now: ok",
            &["cron", "run-now", "shop", "c1"],
            200,
            r#"{"ok":true,"app":"shop","id":"c1","status":"ok","http":200}"#,
            0,
        ),
        one(
            "run-now: failed",
            &["cron", "run-now", "shop", "c1"],
            200,
            r#"{"ok":false,"app":"shop","id":"c1","status":"failed","http":502,"detail":"bad gateway é"}"#,
            1,
        ),
        one(
            "run-now: no ok at all",
            &["cron", "run-now", "shop", "c1"],
            200,
            r#"{"app":"shop","id":"c1","status":"running","http":0,"detail":""}"#,
            1,
        ),
        // covers: app cron run-now --json
        one(
            "run-now --json",
            &["cron", "run-now", "shop", "c1", "--json"],
            200,
            r#"{"ok":true,"status":"ok"}"#,
            0,
        ),
        // covers: app cron run-now --json
        one(
            "run-now --json: failed",
            &["cron", "run-now", "shop", "c1", "--json"],
            200,
            r#"{"ok":false,"status":"failed"}"#,
            1,
        ),
        traceback(one(
            "run-now: an answer that is a string",
            &["cron", "run-now", "shop", "c1"],
            200,
            r#""ok""#,
            1,
        )),
        one(
            "logs: an id and a limit",
            &["cron", "logs", "shop", "c1", "--limit", "5"],
            200,
            LOGS,
            0,
        ),
        one(
            "logs: the App only, --limit=",
            &["cron", "logs", "shop", "--limit="],
            200,
            LOGS,
            0,
        ),
        one(
            "logs: none",
            &["cron", "logs", "shop", "--limit=3"],
            200,
            r#"{"logs":null}"#,
            0,
        ),
        // covers: app cron logs --json
        one(
            "logs --json",
            &["cron", "logs", "shop", "--json"],
            200,
            LOGS,
            0,
        ),
        traceback(one(
            "logs: a run that is a list",
            &["cron", "logs", "shop"],
            200,
            r#"{"logs":[{"id":"c1","runs":[[1]]}]}"#,
            1,
        )),
    ];
    for c in v {
        rig.check(&c);
    }
}

/// One answer above 256 KiB: thousands of crons.
#[test]
fn list_a_large_list() {
    let rig = Rig::new(VERB, "cronbig");
    let rows: Vec<String> = (0..3000)
        .map(|n| {
            format!(
                r#"{{"id":"c{n:010}","schedule":"*/15 * * * *","method":"POST","path":"/api/cron/job-{n} é","next":"2026-11-25T10:15:00Z","last":{{"at":"2026-11-25T10:00:00Z","status":"ok","http":200}},"failuresInARow":{}}}"#,
                n % 3
            )
        })
        .collect();
    let body = format!(r#"{{"ok":true,"app":"shop","crons":[{}]}}"#, rows.join(","));
    assert!(body.len() > 256 * 1024, "{}", body.len());
    for args in [
        &["cron", "list", "shop"][..],
        &["cron", "list", "shop", "--json"],
    ] {
        rig.check(&case(
            "a large list",
            args,
            &[],
            vec![ok(&body)],
            owner_and_port,
            0,
            1,
        ));
    }
}

#[test]
fn usage_answers_as_the_shell_does() {
    let rig = Rig::new(VERB, "cronuse");
    let v = vec![
        stop("the page, no verb", &["cron"], 0),
        stop("the page, an empty verb", &["cron", ""], 0),
        stop("an unknown verb", &["cron", "bogus", "shop"], 1),
        stop("--json for a verb", &["cron", "--json"], 1),
        stop("add: no App", &["cron", "add"], 1),
        stop("add --json: no App", &["cron", "add", "--json"], 1),
        stop("add: no path", &["cron", "add", "shop", "@daily"], 1),
        stop(
            "add: an empty --path=",
            &["cron", "add", "shop", "@daily", "--path="],
            1,
        ),
        stop(
            "add: no schedule",
            &["cron", "add", "shop", "--path", "/x"],
            1,
        ),
        stop(
            "add: one word too many",
            &["cron", "add", "shop", "@daily", "more é", "--path", "/x"],
            1,
        ),
        stop(
            "add: --path as the last word",
            &["cron", "add", "shop", "@daily", "--path"],
            2,
        ),
        stop(
            "list: --limit as the last word",
            &["cron", "list", "shop", "--limit"],
            2,
        ),
        stop(
            "add: an unknown flag first",
            &["cron", "add", "--bogus", "shop", "@daily", "--path"],
            1,
        ),
        stop("add: --json=1", &["cron", "add", "shop", "--json=1"], 1),
        stop("rm: no id", &["cron", "rm", "shop"], 1),
        stop("remove: no App", &["cron", "remove"], 1),
        stop("run-now: no id", &["cron", "run-now", "shop", ""], 1),
        stop("ls: no App", &["cron", "ls"], 1),
        stop(
            "logs: one word too many",
            &["cron", "logs", "shop", "c1", "c2"],
            1,
        ),
        stop("logs: a lone dash", &["cron", "logs", "shop", "-"], 1),
    ];
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn help_never_acts() {
    let rig = Rig::new(VERB, "cronhelp");
    for args in [
        &["cron", "add", "shop", "@daily", "--path", "/x", "-h"][..],
        &["cron", "add", "--help", "shop", "@daily", "--path", "/x"],
        &["cron", "rm", "shop", "c1", "--help"],
        &["cron", "remove", "-h", "shop", "c1"],
        &["cron", "run-now", "shop", "c1", "-h"],
        &["cron", "list", "shop", "--help"],
        &["cron", "logs", "shop", "-h"],
    ] {
        rig.check(&shell(stop("help never acts", args, 0)));
    }
    // A bash bug, copied: the shell's loop takes `-h` as a value flag's
    // value (`_need_value` only counts the words), so this line is sent.
    // The binary hands every line with -h or --help to the shell, so both
    // sides send it. Flips once the shell reads help there first.
    rig.check(&shell(one(
        "help as --path's value: the shell sends it",
        &["cron", "add", "shop", "@daily", "--path", "-h"],
        200,
        ADDED,
        0,
    )));
}

#[test]
fn no_daemon() {
    let rig = Rig::new(VERB, "crondead");
    let dead = dead_port();
    for args in [
        &["cron", "add", "shop", "@daily", "--path", "/x"][..],
        &["cron", "list", "shop"],
        &["cron", "run-now", "shop", "c1"],
    ] {
        rig.check(&case(
            "no daemon",
            args,
            &[("K2_PORT", dead.as_str())],
            vec![],
            owner_only,
            3,
            0,
        ));
    }
}
