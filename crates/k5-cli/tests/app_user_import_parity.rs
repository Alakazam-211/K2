//! `k5-cli app user import` against the shell CLI's (`_app_user_import`,
//! `cli/src/app-db.sh`), on the parity rig ([`common::parity`]): the same
//! requests, stdout, stderr and exit code.
//!
//! - A dry run and an apply (200), clashes (409, exit 1), `--json` (exit
//!   1 with clashes), more than 20 derived usernames, `users import`, and
//!   `--assign` on the POST.
//! - The file as the shell's Python reads it: a BOM and CRLF line ends
//!   (the body says `\n`, the BOM stays, non-ASCII as `\u` escapes), a
//!   large file (above 256 KiB, thousands of lines), a file that isn't
//!   UTF-8 (one plain line, exit 2, nothing sent), a folder (Python's
//!   traceback), a file that isn't there (the usage line, exit 1).
//! - A 400 (`_app_db_fail`'s line, exit 1), a 403 (3), a 202 (3), and
//!   Python's raise on an answer that isn't the shape.
//! - Usage sends nothing; help never acts.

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

const HASH: &str = "$2a$08$abcdefghijklmnopqrstuuABCDEFGHIJKLMNOPQRSTUVWXYZ012345";

/// The files every case may read, in the folder each side runs in.
fn files(rig: &Rig) {
    owner_and_port(rig);
    let p = &rig.proj;
    let user = |i: usize| {
        format!(
            "{{\"id\":\"0a1d0000-0000-4000-8000-{i:012}\",\"email\":\"user{i}@example.com\",\"encrypted_password\":\"{HASH}\",\"raw_user_meta_data\":{{\"name\":\"Zo\u{e9} {i}\"}}}}\n"
        )
    };
    std::fs::write(p.join("users.jsonl"), user(1)).unwrap();
    std::fs::write(
        p.join("crlf.jsonl"),
        b"\xef\xbb\xbf{\"id\":\"a\",\"email\":\"caf\xc3\xa9@example.com\"}\r\n{\"id\":\"b\",\"email\":\"bo@example.com\",\"note\":\"tab\\there \xf0\x9f\x98\x80\"}\r{\"id\":\"c\"}\r\n",
    )
    .unwrap();
    std::fs::write(
        p.join("latin1.jsonl"),
        b"{\"id\":\"a\",\"email\":\"caf\xe9@example.com\"}\n",
    )
    .unwrap();
    let big: String = (0..3000).map(user).collect();
    assert!(big.len() > 256 * 1024, "{}", big.len());
    std::fs::write(p.join("big.jsonl"), big).unwrap();
    let _ = std::fs::create_dir(p.join("folder.jsonl"));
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
        files,
        code,
        1,
    )
}

fn stop(name: &'static str, args: &'static [&'static str], code: i32) -> Case {
    case(name, args, &[], vec![], files, code, 0)
}

const DRY: &str = r#"{"app":"shop","apply":false,"written":false,"total":1,"new":1,"updated":0,"unchanged":0,"keptK2Password":0,"passwordless":0,"disabled":0,"derivedUsernames":[{"id":"0a1d0000-0000-4000-8000-000000000001","username":"user1"}],"clashes":[]}"#;

const APPLIED: &str = r#"{"app":"shop","apply":true,"written":true,"total":1,"new":1,"updated":0,"unchanged":0,"keptK2Password":0,"passwordless":0,"disabled":0,"derivedUsernames":[],"clashes":[]}"#;

const CLASH: &str = r#"{"app":"clash","apply":true,"written":false,"new":1,"updated":0,"unchanged":0,"keptK2Password":0,"passwordless":1,"disabled":0,"derivedUsernames":[],"clashes":[{"line":2,"id":"x","email":"dup@example.com","reason":"email_taken: another login on this box has this email"},{"line":3,"reason":"bad_id é"}],"error":{"code":"import_clashes","hint":"2 line(s) clash: nothing was written"}}"#;

#[test]
fn imports_answer_as_the_shell_does() {
    let rig = Rig::new(VERB, "uimport");
    let many: Vec<String> = (0..23)
        .map(|i| format!(r#"{{"id":"i{i}","username":"u{i}"}}"#))
        .collect();
    let many = format!(
        r#"{{"app":"shop","written":false,"derivedUsernames":[{}]}}"#,
        many.join(",")
    );
    let v = vec![
        // covers: app user import
        one(
            "a dry run",
            &["user", "import", "shop", "--file", "users.jsonl"],
            200,
            DRY,
            0,
        ),
        one(
            "an apply with a role",
            &[
                "user",
                "import",
                "--app=shop",
                "--file=users.jsonl",
                "--apply",
                "--role",
                "member",
            ],
            200,
            APPLIED,
            0,
        ),
        one(
            "clashes: refused, exit 1",
            &[
                "user",
                "import",
                "clash",
                "--file",
                "users.jsonl",
                "--apply",
            ],
            409,
            CLASH,
            1,
        ),
        // covers: app user import --json
        one(
            "--json: no clashes",
            &["user", "import", "shop", "--file", "users.jsonl", "--json"],
            200,
            DRY,
            0,
        ),
        one(
            "--json: clashes, exit 1",
            &["user", "import", "clash", "--json", "--file", "users.jsonl"],
            409,
            CLASH,
            1,
        ),
        one(
            "more than 20 derived usernames",
            &["user", "import", "shop", "--file", "users.jsonl"],
            200,
            &many,
            0,
        ),
        one(
            "users import",
            &["users", "import", "shop", "--file", "users.jsonl"],
            200,
            DRY,
            0,
        ),
        one(
            "--assign rides the POST",
            &[
                "user",
                "import",
                "shop",
                "--file",
                "users.jsonl",
                "--assign",
                "ada",
            ],
            200,
            DRY,
            0,
        ),
        one(
            "a BOM and CRLF line ends",
            &["user", "import", "shop", "--file", "crlf.jsonl"],
            200,
            DRY,
            0,
        ),
        one(
            "a large file",
            &["user", "import", "shop", "--file", "big.jsonl", "--apply"],
            200,
            APPLIED,
            0,
        ),
        one(
            "a 400",
            &["user", "import", "shop", "--file", "users.jsonl"],
            400,
            r#"{"error":{"code":"bad_line","hint":"line 1 is not JSON é"}}"#,
            1,
        ),
        one(
            "a refusal",
            &["user", "import", "shop", "--file", "users.jsonl"],
            403,
            r#"{"error":{"code":"owner_only","hint":"Only the owner."}}"#,
            3,
        ),
        one(
            "a 202 is no answer this verb takes",
            &["user", "import", "shop", "--file", "users.jsonl"],
            202,
            r#"{"status":"held"}"#,
            3,
        ),
        traceback(one(
            "an answer that is a list",
            &["user", "import", "shop", "--file", "users.jsonl"],
            200,
            "[]",
            1,
        )),
        traceback(one(
            "--json: an answer that is a list",
            &["user", "import", "shop", "--file", "users.jsonl", "--json"],
            200,
            "[1]",
            1,
        )),
        traceback(one(
            "a clash that is not a dict",
            &["user", "import", "shop", "--file", "users.jsonl"],
            409,
            r#"{"app":"shop","clashes":["x"]}"#,
            1,
        )),
    ];
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn files_and_usage_send_nothing() {
    let rig = Rig::new(VERB, "uiusage");
    let v = vec![
        stop(
            "a file that isn't UTF-8",
            &["user", "import", "shop", "--file", "latin1.jsonl"],
            2,
        ),
        traceback(stop(
            "a folder",
            &["user", "import", "shop", "--file", "folder.jsonl"],
            1,
        )),
        stop(
            "a file that isn't there",
            &["user", "import", "shop", "--file", "nope \"x\".jsonl"],
            1,
        ),
        stop("no words", &["user", "import"], 1),
        stop("no --file", &["user", "import", "shop", "--apply"], 1),
        stop("--file last", &["user", "import", "shop", "--file"], 1),
        stop(
            "an unknown flag",
            &["user", "import", "shop", "--file", "users.jsonl", "--frob"],
            1,
        ),
        stop(
            "--json: no App",
            &["user", "import", "--json", "--file", "users.jsonl"],
            1,
        ),
    ];
    for c in v {
        rig.check(&c);
    }
}

/// A help row: the front's page where it has one, else the shell's.
fn help_row(args: &'static [&'static str]) -> Case {
    let c = stop("help never acts", args, 0);
    let line: Vec<std::ffi::OsString> = std::iter::once("app")
        .chain(args.iter().copied())
        .map(std::ffi::OsString::from)
        .collect();
    match k5_cli::front::route(&line) {
        k5_cli::front::Route::Help(_) => c,
        _ => shell(c),
    }
}

#[test]
fn help_never_acts() {
    let rig = Rig::new(VERB, "uihelp");
    for args in [
        &["user", "import", "-h"][..],
        &["user", "import", "--help"],
        &[
            "user",
            "import",
            "shop",
            "--file",
            "users.jsonl",
            "--apply",
            "-h",
        ],
        &["user", "import", "shop", "--file", "--help"],
        &["user", "import", "shop", "--file", "users.jsonl", "help"],
    ] {
        rig.check(&help_row(args));
    }
}
