//! `k5-cli app user meta` against the shell CLI's (`cmd_app_user_meta`,
//! `cli/src/app-compat.sh`, through `cmd_skin`), on the parity rig
//! ([`common::parity`]): the same requests, stdout, stderr and exit code.
//!
//! - A read (no metadata given), a write of either or both (Python's
//!   reading of the JSON: floats, a key given twice, any JSON value),
//!   `--json`, `users meta`.
//! - The usage lines (one JSON line, exit 1): no user, a third word, an
//!   unknown flag, a value missing at the end, a value that isn't JSON;
//!   `cmd_skin`'s `--role` line (exit 2).
//! - A refusal (3), a 400 (1), a 404 (3), a held 202 (3), no daemon (3).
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

const META: &str = r#"{"ok":true,"user":"zoe","id":"u-1","appMetadata":{"plan":"pro","seats":3.0,"tags":["a","é"]},"userMetadata":{"name":"Zoë","n":1e16,"x":null}}"#;

const REFUSED: &str = r#"{"error":{"code":"owner_only","hint":"Only the owner."}}"#;

#[test]
fn meta_answers_as_the_shell_does() {
    let rig = Rig::new(VERB, "umeta");
    let v = vec![
        // covers: app user meta
        one("a read", &["user", "meta", "acme", "zoe"], 200, META, 0),
        // covers: app user meta
        one(
            "a write of both, Python's reading of the JSON",
            &[
                "user",
                "meta",
                "acme",
                "zoe",
                "--app-metadata",
                r#"{"plan": "pro", "seats": 3.0, "big": 1E400, "n": 12345678901234567890, "a": 1, "a": 2}"#,
                "--user-metadata",
                r#" {"name":"Zoë é","nested":{"x":[1,2,{"y":NaN}]}} "#,
            ],
            200,
            META,
            0,
        ),
        // covers: app user meta
        one(
            "any JSON value, an empty one left out",
            &[
                "users",
                "meta",
                "",
                "acme",
                "zoe",
                "--user-metadata",
                "[1, \"two\"]",
                "--app-metadata",
                "",
            ],
            200,
            r#"{"user":"zoe","id":"u-1","appMetadata":{},"userMetadata":[1,"two"]}"#,
            0,
        ),
        // covers: app user meta --json
        one(
            "--json",
            &["user", "meta", "acme", "zoe", "--json"],
            200,
            META,
            0,
        ),
        // covers: app user meta --json
        one(
            "--json first",
            &[
                "user",
                "meta",
                "--json",
                "acme",
                "zoe",
                "--app-metadata",
                "{}",
            ],
            200,
            r#"{"ok":false}"#,
            0,
        ),
        stop(
            "--role with --app goes on to the verb's loop",
            &["user", "meta", "acme", "zoe", "--app=acme", "--role", "x"],
            1,
        ),
        one(
            "a refusal",
            &["user", "meta", "acme", "zoe"],
            403,
            REFUSED,
            3,
        ),
        one(
            "--json: a refusal",
            &["user", "meta", "acme", "zoe", "--json"],
            403,
            REFUSED,
            3,
        ),
        one(
            "a 400",
            &["user", "meta", "acme", "zoe", "--app-metadata", "{}"],
            400,
            r#"{"error":{"code":"too_big","hint":"16 KiB each é"}}"#,
            1,
        ),
        one(
            "a 404",
            &["user", "meta", "acme", "nobody"],
            404,
            r#"{"error":{"code":"user_not_found","hint":"no user"}}"#,
            3,
        ),
        one(
            "held (the shell's refusal line)",
            &["user", "meta", "acme", "zoe", "--app-metadata", "{}"],
            202,
            r#"{"status":"held","request":{"id":"w1"},"hint":"held for the owner"}"#,
            3,
        ),
        // covers: app user meta
        Case {
            env: with_passport(&[]),
            ..case(
                "in a session",
                &["user", "meta", "acme", "zoe"],
                &[],
                vec![ok(META)],
                port_only,
                0,
                1,
            )
        },
        traceback(one(
            "an answer that is a list",
            &["user", "meta", "acme", "zoe"],
            200,
            "[1]",
            1,
        )),
        traceback(one(
            "not JSON",
            &["user", "meta", "acme", "zoe"],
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
fn usage_answers_as_the_shell_does() {
    let rig = Rig::new(VERB, "umetause");
    let v = vec![
        stop("no App", &["user", "meta"], 1),
        stop("--json, no App", &["user", "meta", "--json"], 1),
        stop("no user", &["user", "meta", "acme"], 1),
        stop("an empty user", &["user", "meta", "acme", ""], 1),
        stop(
            "a third word",
            &["user", "meta", "acme", "zoe", "more é"],
            1,
        ),
        stop(
            "an unknown flag",
            &["user", "meta", "acme", "zoe", "--bogus"],
            1,
        ),
        stop(
            "--app-metadata as the last word",
            &["user", "meta", "acme", "zoe", "--app-metadata"],
            1,
        ),
        stop(
            "a value that isn't JSON",
            &["user", "meta", "acme", "zoe", "--user-metadata", "{nope"],
            1,
        ),
        stop(
            "a value that isn't JSON, and a good one",
            &[
                "user",
                "meta",
                "acme",
                "zoe",
                "--app-metadata",
                "{}",
                "--user-metadata",
                "'x'",
            ],
            1,
        ),
        stop(
            "a flag taken as the value",
            &["user", "meta", "acme", "zoe", "--app-metadata", "--json"],
            1,
        ),
        stop(
            "--role with no --app",
            &["user", "meta", "acme", "zoe", "--role", "x"],
            2,
        ),
        stop(
            "users meta: --role with no --app",
            &["users", "meta", "--role"],
            2,
        ),
    ];
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn help_never_acts() {
    let rig = Rig::new(VERB, "umetahelp");
    for args in [
        &["user", "meta", "acme", "zoe", "--app-metadata", "{}", "-h"][..],
        &["user", "meta", "--help", "acme", "zoe"],
        &["user", "meta", "acme", "zoe", "--user-metadata", "-h"],
        &["users", "meta", "acme", "zoe", "--help"],
    ] {
        rig.check(&shell(stop("help never acts", args, 0)));
    }
}

#[test]
fn no_daemon() {
    let rig = Rig::new(VERB, "umetadead");
    let dead = dead_port();
    rig.check(&case(
        "no daemon",
        &["user", "meta", "acme", "zoe"],
        &[("K2_PORT", dead.as_str())],
        vec![],
        owner_only,
        3,
        0,
    ));
}
