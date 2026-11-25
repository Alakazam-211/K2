//! `k5-cli db import supabase` against the shell CLI's `cli/k2 db import
//! supabase`, on the parity rig ([`common::parity`]): the same request
//! (`_db_py`'s POST /cli/db/import/supabase, urllib), stdout, stderr and
//! exit code.
//!
//! - The report, plain and `--json`; a dry run; the flags in the body
//!   only when given.
//! - A refusal that carries the report: the report first, then the error
//!   line (exit 3), plain and `--json`.
//! - The daemon's other refusals: usage (2), a refusal code (3), not
//!   found, a body that is not JSON, the permission note; nothing
//!   listening.
//! - Answers `print_import` raises on, before and after a refusal.
//! - Usage errors before any request; a value flag at the end.
//! - One answer above 256 KiB: thousands of unresolved references.
//! - Help never acts: `-h` and `--help` anywhere on the line.

#![cfg(unix)]

mod common;

use common::parity::*;
use common::stub::Reply;

const VERB: &str = "db";

const REPORT: &str = r#"{"ok":true,"db":"supa","dryRun":true,
 "dropped":{"schemas":{"auth":12,"realtime":3,"é_schema":null},"extensions":["pg_graphql"]},
 "carried":{"extensions":["pgcrypto"],"tables":4,"functions":2,"policies":6,"onSupabaseTables":["trigger on auth.users on_auth_user_created (calls public.handle_new_user)"]},
 "grants":{"kept":9,"droppedSupabase":4,"droppedRoles":["app_reporter"]},
 "forceLifted":["public.notes"],"authUsers":3,"storage":{"buckets":1,"objects":2},
 "columnsNotCarried":["storage.objects.level"],
 "migrations":{"count":2,"mapFile":".k2/db/supabase-migrations.json","map":[{"supabase":"20240101120000","name":"init","renamed":"0001_init"},{"supabase":"20240102120000","renamed":"0002_more"}]},
 "unresolved":[],"notes":["publication supabase_realtime: Realtime isn't carried; dropped"],"next":["k2 app db connect shop --db supa"]}"#;

const UNRESOLVED: &str = r#"{"ok":false,"error":{"code":"import_unresolved","hint":"1 thing(s) in the dump refer to what K2 doesn't carry"},
 "report":{"db":"unres","unresolved":[{"object":"FUNCTION public.read_secret(text)","reference":"vault.decrypted_secrets"}],"carried":{"tables":1}}}"#;

const MANY_MIGRATIONS: &str = r#"{"ok":true,"db":"supa","migrations":{"count":7,"mapFile":"m.json","map":[
 {"supabase":"1","renamed":"0001_a"},{"supabase":"2","renamed":"0002_b"},{"supabase":"3","renamed":"0003_c"},
 {"supabase":"4","renamed":"0004_d"},{"supabase":"5","renamed":"0005_e"},{"supabase":"6","renamed":"0006_f"},{"supabase":"7"}]}}"#;

fn answer(status: u16, body: &str) -> Reply {
    Reply::Answer(status, body.to_string())
}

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

/// Thousands of unresolved references, above 256 KiB, in a refusal's
/// report.
fn many_unresolved(n: usize) -> String {
    let rows: Vec<String> = (0..n)
        .map(|i| {
            format!(
                r#"{{"object":"FUNCTION public.f_{i}(text) é","reference":"vault.secret_{}"}}"#,
                i % 97
            )
        })
        .collect();
    format!(
        r#"{{"ok":false,"error":{{"code":"import_unresolved","hint":"{n} thing(s)"}},"report":{{"db":"big","unresolved":[{}]}}}}"#,
        rows.join(",")
    )
}

#[test]
fn db_import_supabase_answers_as_the_shell_does() {
    let rig = Rig::new(VERB, "import");
    let big = many_unresolved(5000);
    assert!(
        big.len() > 256 * 1024,
        "the large answer is {} bytes",
        big.len()
    );
    let cases = vec![
        // covers: db import supabase
        case(
            "import supabase, a dry run",
            &[
                "import",
                "supabase",
                ".k2/db/dumps/s.dump",
                "--db",
                "supa",
                "--dry-run",
            ],
            &[],
            vec![ok(REPORT)],
            owner_and_port,
            0,
            1,
        ),
        // covers: db import supabase --json
        case(
            "import supabase --json",
            &[
                "import",
                "supabase",
                "s é.dump",
                "--db=supa",
                "--json",
                "--allow-unresolved",
            ],
            &[],
            vec![ok(REPORT)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "import supabase, imported",
            &["import", "supabase", "--db", "supa", "s.dump"],
            &[],
            vec![ok(
                r#"{"ok":true,"db":"supa","dryRun":false,"carried":{"extensions":[]}}"#,
            )],
            owner_and_port,
            0,
            1,
        ),
        case(
            "import supabase, more than five migrations",
            &["import", "supabase", "s.dump", "--db", "supa"],
            &[],
            vec![ok(MANY_MIGRATIONS)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "import supabase, an empty answer",
            &["import", "supabase", "s.dump", "--db", "supa"],
            &[],
            vec![ok("")],
            owner_and_port,
            0,
            1,
        ),
        case(
            "import supabase, unresolved: the report, then the error",
            &[
                "import",
                "supabase",
                "s.dump",
                "--db",
                "unres",
                "--allow-unresolved",
            ],
            &[],
            vec![answer(409, UNRESOLVED)],
            owner_and_port,
            3,
            1,
        ),
        case(
            "import supabase --json, unresolved",
            &["import", "supabase", "s.dump", "--db", "unres", "--json"],
            &[],
            vec![answer(409, UNRESOLVED)],
            owner_and_port,
            3,
            1,
        ),
        case(
            "import supabase, thousands of unresolved references",
            &["import", "supabase", "s.dump", "--db", "big"],
            &[],
            vec![answer(409, &big)],
            owner_and_port,
            3,
            1,
        ),
        case(
            "import supabase, a target that is not empty",
            &["import", "supabase", "s.dump", "--db", "supa"],
            &[],
            vec![answer(
                409,
                r#"{"ok":false,"error":{"code":"import_target_not_empty","hint":"supa holds tables é"}}"#,
            )],
            owner_and_port,
            3,
            1,
        ),
        case(
            "import supabase, refused as usage",
            &["import", "supabase", "../s.dump", "--db", "supa"],
            &[],
            vec![answer(
                400,
                r#"{"error":{"code":"usage","hint":"workspace-relative only"}}"#,
            )],
            owner_and_port,
            2,
            1,
        ),
        case(
            "import supabase, not found",
            &["import", "supabase", "s.dump", "--db", "nope"],
            &[],
            vec![answer(
                404,
                r#"{"error":{"code":"not_found","hint":"no such database"}}"#,
            )],
            owner_and_port,
            1,
            1,
        ),
        case(
            "import supabase, a refusal that is not JSON",
            &["import", "supabase", "s.dump", "--db", "supa"],
            &[],
            vec![answer(500, "oops")],
            owner_and_port,
            1,
            1,
        ),
        case(
            "import supabase, the permission note",
            &["import", "supabase", "s.dump", "--db", "supa"],
            &[],
            vec![answer(403, PERMISSION_ASK)],
            owner_and_port,
            3,
            1,
        ),
        case(
            "import supabase, nothing listening",
            &["import", "supabase", "s.dump", "--db", "supa"],
            &[("K2_PORT", &dead_port())],
            vec![],
            owner_only,
            1,
            0,
        ),
        Case {
            env: with_passport(&[]),
            ..case(
                "import supabase with a passport",
                &["import", "supabase", "s.dump", "--db", "supa"],
                &[],
                vec![ok(REPORT)],
                nothing,
                0,
                1,
            )
        },
        traceback(case(
            "import supabase, schemas that are a list",
            &["import", "supabase", "s.dump", "--db", "supa"],
            &[],
            vec![ok(r#"{"db":"supa","dropped":{"schemas":["auth"]}}"#)],
            owner_and_port,
            1,
            1,
        )),
        traceback(case(
            "import supabase, a count that is a word",
            &["import", "supabase", "s.dump", "--db", "supa"],
            &[],
            vec![ok(r#"{"db":"supa","migrations":{"count":"two","map":[]}}"#)],
            owner_and_port,
            1,
            1,
        )),
        traceback(case(
            "import supabase, a map that is a dict",
            &["import", "supabase", "s.dump", "--db", "supa"],
            &[],
            vec![ok(
                r#"{"db":"supa","migrations":{"count":1,"map":{"a":1}}}"#,
            )],
            owner_and_port,
            1,
            1,
        )),
        traceback(case(
            "import supabase, an answer that is a list",
            &["import", "supabase", "s.dump", "--db", "supa"],
            &[],
            vec![ok("[1]")],
            owner_and_port,
            1,
            1,
        )),
        traceback(case(
            "import supabase, a refusal's report with a number for a role",
            &["import", "supabase", "s.dump", "--db", "supa"],
            &[],
            vec![answer(
                409,
                r#"{"ok":false,"error":{"code":"import_unresolved","hint":"h"},"report":{"db":"supa","grants":{"droppedRoles":[1]}}}"#,
            )],
            owner_and_port,
            1,
            1,
        )),
        // Usage errors.
        case(
            "import, not supabase",
            &["import", "mysql", "x.dump", "--db", "supa"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        case(
            "import, no kind",
            &["import"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        case(
            "import supabase, no --db",
            &["import", "supabase", "x.dump"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        case(
            "import supabase, no dump",
            &["import", "supabase", "--db", "supa"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        case(
            "import supabase, two dumps",
            &["import", "supabase", "a.dump", "b.dump", "--db", "supa"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        case(
            "import supabase, an unknown flag",
            &["import", "supabase", "a.dump", "--db", "supa", "--force"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        case(
            "import supabase, --db at the end",
            &["import", "supabase", "a.dump", "--db"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        case(
            "import supabase, --db with a flag for a value",
            &["import", "supabase", "a.dump", "--db", "--dry-run"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        case(
            "import supabase, an empty --db=",
            &["import", "supabase", "a.dump", "--db="],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        // Help never acts.
        shell(case(
            "import supabase -h",
            &["import", "supabase", "a.dump", "--db", "supa", "-h"],
            &[],
            vec![],
            owner_and_port,
            0,
            0,
        )),
        shell(case(
            "import supabase --help",
            &["import", "--help", "supabase", "a.dump", "--db", "supa"],
            &[],
            vec![],
            owner_and_port,
            0,
            0,
        )),
    ];
    for c in &cases {
        rig.check(c);
    }
}
