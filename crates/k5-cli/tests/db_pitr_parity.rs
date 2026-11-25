//! `k5-cli db cluster` point-in-time verbs against the shell CLI's
//! `cli/k2 db cluster`, on the parity rig ([`common::parity`]): the same
//! requests (`_db_named_post`'s POST /cli/db/clusters), stdout, stderr
//! and exit code.
//!
//! - `basebackup`, `backups`, `restore`, `restore-drill`, `switch` and
//!   `drop-drill`, plain and `--json`.
//! - Their usage errors, before any request; a value flag at the end.
//! - The daemon's refusals: 400 (exit 2), 404 (exit 1), a refusal code
//!   (exit 3), a held answer (202), the permission note, nothing at all.
//! - A drill that fails and a switch that fails (exit 1); a switch with
//!   no `--yes` (the moment, then `confirm_needed`, exit 2, with no
//!   terminal), with `--json`, with a line on stdin.
//! - Answers the reader raises on.
//! - One answer above 256 KiB: thousands of base backups.
//! - The cell socket; `K2_CP_MAX_TIME` in the environment (each verb's
//!   wait is its own).
//! - Help never acts: `-h` and `--help` anywhere on each verb's line.

#![cfg(unix)]

mod common;

use common::parity::*;
use common::stub::Reply;

const VERB: &str = "db";

const BASEBACKUP: &str = r#"{"ok":true,"cluster":"17/feedback","backup":{"stamp":"20261122T040000Z","dir":"/var/lib/postgresql/k2-wal/17-feedback.base/20261122T040000Z","startWal":"000000010000000000000003","endWal":"000000010000000000000004","pruned":["20261115T040000Z","20261108T040000Z"],"kept":7}}"#;

const BACKUPS: &str = r#"{"ok":true,"cluster":"17/feedback é","onBox":{"walArchive":true,
 "baseBackups":[{"stamp":"20261122T040000Z","complete":true,"endedAt":"2026-11-22T04:00:09Z","bytes":1024},{"stamp":"20261123T040000Z","complete":false}],
 "wal":{"count":9,"first":"000000010000000000000003","last":"00000001000000000000000B","newestAt":"2026-11-22T10:14:00Z","gap":"000000010000000000000007"},
 "restorableFrom":"2026-11-22T04:00:09Z","restorableTo":"2026-11-22T10:14:00Z"},
 "recorded":{"lastBasebackupAt":"2026-11-22T04:00:09Z","lastBasebackupOk":false,"lastBasebackupNote":"disk full","lastDrillAt":"2026-11-21T03:00:00Z","lastDrillOk":false,
  "drillWarning":"no good restore drill yet: run k2 db cluster restore-drill feedback"}}"#;

const RESTORED: &str = r#"{"ok":true,"cluster":"17/fb_old","port":5435,"restoredFrom":"17/feedback","target":"2026-11-22T10:00:00Z","baseBackup":"20261122T040000Z","next":"check it, then point the App at it; the old cluster 17/feedback is unchanged"}"#;

const DRILL_PASS: &str = r#"{"ok":true,"cluster":"17/feedback","target":"2026-11-22T10:15:01Z","markers":{"before":true,"after":false},
 "databases":[{"database":"app_db","tables":2,"rows":5,"rowsMatch":true,"diffs":[]},{"database":"other","tables":0,"rows":0}],
 "missingDatabases":[],"storageCheck":"not checked","drillCluster":"17/feedback_drill","dropped":true}"#;

const DRILL_FAIL: &str = r#"{"ok":false,"cluster":"17/bad","target":"2026-11-22T10:15:01Z","markers":{"before":false,"after":true},
 "databases":[{"database":"app_db","tables":2,"rows":5,"rowsMatch":false,"diffs":[{"table":"public.orders","atTheMoment":3,"restored":4}]}],
 "missingDatabases":["gone_db",["odd"]],"storageCheck":"3 objects differ","drillCluster":"17/bad_drill","dropped":false,"hint":"drop it with k2 db cluster drop-drill bad"}"#;

const SWITCH_PREVIEW: &str = r#"{"ok":false,"needsConfirm":true,"db":"app_db","from":"17/feedback","to":"17/fb_old","kind":"restore","moment":"2026-11-22T10:00:00Z",
 "lost":"app_db goes back to 2026-11-22T10:00:00Z UTC: every write after that moment is left behind","apps":[{"app":"shop","as":"DATABASE_URL"}]}"#;

const SWITCHED: &str = r#"{"ok":true,"switched":true,"db":"app_db","from":"17/feedback","to":"17/fb_old","kind":"restore","moment":"2026-11-22T10:00:00Z",
 "apps":[{"app":"shop","as":"DATABASE_URL","ok":true}],"loginsSet":["app_db_migrator"],"archive":null,"rollback":"k2 db cluster switch app_db --to feedback"}"#;

const SWITCH_FAILED: &str = r#"{"ok":false,"db":"app_db","from":"17/feedback","to":"17/fb_old","kind":"restore","moment":"2026-11-22T10:00:00Z",
 "apps":[{"app":"shop","as":"DATABASE_URL","ok":false,"error":"rehost_failed","hint":"see k2 app logs shop"},{"app":"blog","as":"DB","ok":true}],
 "loginsSet":[],"loginsNotSet":["app_db_reader","ü_role"],"archive":{"kept":"17/feedback","note":"résumé"},"rollback":"k2 db cluster switch app_db --to feedback"}"#;

const DROPPED: &str = r#"{"ok":true,"dropped":{"major":17,"name":"feedback_drill","dropped":true,"from":"17/feedback"}}"#;

const HELD: &str = r#"{"status":"held","error":{"code":"held","hint":"waits for the owner"},"permission":{"command":"k2 permission request --scope db.cluster --why \"...\"","requestable":true}}"#;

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

fn cell(c: Case) -> Case {
    Case {
        env: with_passport(&[("K2_HOOK_SOCK", "{sock}")]),
        ..c
    }
}

/// Thousands of base backups, above 256 KiB.
fn many_backups(n: usize) -> String {
    let rows: Vec<String> = (0..n)
        .map(|i| {
            if i % 7 == 6 {
                format!(r#"{{"stamp":"2026{i:06}T040000Z","complete":false}}"#)
            } else {
                format!(
                    r#"{{"stamp":"2026{i:06}T040000Z","complete":true,"endedAt":"2026-11-22T04:{:02}:09Z é","bytes":{}}}"#,
                    i % 60,
                    i * 1024
                )
            }
        })
        .collect();
    format!(
        r#"{{"ok":true,"cluster":"17/big","onBox":{{"walArchive":true,"baseBackups":[{}],"wal":{{"count":{n},"first":"a","last":"b","newestAt":"t"}},"restorableFrom":"f","restorableTo":"t"}},"recorded":{{"lastBasebackupAt":"t","lastBasebackupOk":true,"lastDrillOk":null}}}}"#,
        rows.join(",")
    )
}

#[test]
fn db_point_in_time_verbs_answer_as_the_shell_does() {
    let rig = Rig::new(VERB, "pitr");
    let big = many_backups(5000);
    assert!(
        big.len() > 256 * 1024,
        "the large answer is {} bytes",
        big.len()
    );
    let cases = vec![
        // basebackup.
        // covers: db cluster basebackup
        case(
            "cluster basebackup",
            &["cluster", "basebackup", "feedback"],
            &[],
            vec![ok(BASEBACKUP)],
            owner_and_port,
            0,
            1,
        ),
        // covers: db cluster basebackup --json
        case(
            "cluster basebackup --json",
            &["cluster", "basebackup", "feedback", "--json"],
            &[],
            vec![ok(BASEBACKUP)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "cluster basebackup, nothing pruned",
            &["cluster", "basebackup", "fb é"],
            &[],
            vec![ok(
                r#"{"cluster":"17/fb é","backup":{"stamp":"s","dir":"/d","startWal":null,"endWal":1.5,"pruned":[]}}"#,
            )],
            owner_and_port,
            0,
            1,
        ),
        case(
            "cluster basebackup, an empty answer",
            &["cluster", "basebackup", "fb"],
            &[],
            vec![ok("{}")],
            owner_and_port,
            0,
            1,
        ),
        traceback(case(
            "cluster basebackup, a pruned stamp that is a number",
            &["cluster", "basebackup", "fb"],
            &[],
            vec![ok(r#"{"cluster":"c","backup":{"pruned":[1]}}"#)],
            owner_and_port,
            1,
            1,
        )),
        traceback(case(
            "cluster basebackup, a backup that is a word",
            &["cluster", "basebackup", "fb"],
            &[],
            vec![ok(r#"{"cluster":"c","backup":"x"}"#)],
            owner_and_port,
            1,
            1,
        )),
        traceback(case(
            "cluster basebackup, an answer that is not JSON",
            &["cluster", "basebackup", "fb"],
            &[],
            vec![ok("oops")],
            owner_and_port,
            1,
            1,
        )),
        case(
            "cluster basebackup, no name",
            &["cluster", "basebackup"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        case(
            "cluster basebackup, a flag for a name",
            &["cluster", "basebackup", "--json"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        case(
            "cluster basebackup, a word after the name",
            &["cluster", "basebackup", "fb", "now"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        case(
            "cluster basebackup, a helper that is too old",
            &["cluster", "basebackup", "fb"],
            &[],
            vec![answer(
                409,
                r#"{"ok":false,"error":{"code":"helper_needed","hint":"update the root helper é"}}"#,
            )],
            owner_and_port,
            3,
            1,
        ),
        case(
            "cluster basebackup, refused as usage",
            &["cluster", "basebackup", "fb"],
            &[],
            vec![answer(400, r#"{"error":{"code":"usage","hint":"bad"}}"#)],
            owner_and_port,
            2,
            1,
        ),
        case(
            "cluster basebackup, not found",
            &["cluster", "basebackup", "fb"],
            &[],
            vec![answer(404, r#"{"error":"unknown_cluster","hint":"none"}"#)],
            owner_and_port,
            1,
            1,
        ),
        case(
            "cluster basebackup, held",
            &["cluster", "basebackup", "fb"],
            &[],
            vec![answer(202, HELD)],
            owner_and_port,
            3,
            1,
        ),
        case(
            "cluster basebackup, the permission note",
            &["cluster", "basebackup", "fb"],
            &[],
            vec![answer(403, PERMISSION_ASK)],
            owner_and_port,
            3,
            1,
        ),
        case(
            "cluster basebackup, closed with nothing",
            &["cluster", "basebackup", "fb"],
            &[],
            vec![Reply::Close],
            owner_and_port,
            3,
            1,
        ),
        cell(case(
            "cluster basebackup on the cell socket",
            &["cluster", "basebackup", "fb"],
            &[],
            vec![ok(BASEBACKUP)],
            nothing,
            0,
            1,
        )),
        case(
            "cluster basebackup with K2_CP_MAX_TIME set",
            &["cluster", "basebackup", "fb"],
            &[("K2_CP_MAX_TIME", "1")],
            vec![ok(BASEBACKUP)],
            owner_and_port,
            0,
            1,
        ),
        // backups.
        // covers: db cluster backups
        case(
            "cluster backups",
            &["cluster", "backups", "feedback"],
            &[],
            vec![ok(BACKUPS)],
            owner_and_port,
            0,
            1,
        ),
        // covers: db cluster backups --json
        case(
            "cluster backups --json",
            &["cluster", "backups", "feedback", "--json"],
            &[],
            vec![ok(BACKUPS)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "cluster backups, nothing yet",
            &["cluster", "backups", "fb"],
            &[],
            vec![ok(
                r#"{"cluster":"17/fb","onBox":{"walArchive":false},"recorded":{"lastBasebackupOk":1,"lastDrillOk":[true],"lastDrillAt":0}}"#,
            )],
            owner_and_port,
            0,
            1,
        ),
        case(
            "cluster backups, thousands of base backups",
            &["cluster", "backups", "big"],
            &[],
            vec![ok(&big)],
            owner_and_port,
            0,
            1,
        ),
        traceback(case(
            "cluster backups, base backups that are a number",
            &["cluster", "backups", "fb"],
            &[],
            vec![ok(r#"{"onBox":{"baseBackups":3}}"#)],
            owner_and_port,
            1,
            1,
        )),
        traceback(case(
            "cluster backups, an answer that is a list",
            &["cluster", "backups", "fb"],
            &[],
            vec![ok("[1]")],
            owner_and_port,
            1,
            1,
        )),
        case(
            "cluster backups, no name",
            &["cluster", "backups"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        // restore.
        // covers: db cluster restore
        case(
            "cluster restore",
            &[
                "cluster",
                "restore",
                "feedback",
                "--to",
                "2026-11-22 10:00",
                "--as",
                "fb_old",
            ],
            &[],
            vec![ok(RESTORED)],
            owner_and_port,
            0,
            1,
        ),
        // covers: db cluster restore --json
        case(
            "cluster restore --json",
            &[
                "cluster",
                "restore",
                "feedback",
                "--to=-15m",
                "--as=fb é",
                "--json",
            ],
            &[],
            vec![ok(RESTORED)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "cluster restore, a moment after the newest WAL",
            &[
                "cluster",
                "restore",
                "feedback",
                "--to",
                "2099-01-01T00:00:00Z",
                "--as",
                "fb_old",
            ],
            &[],
            vec![answer(
                409,
                r#"{"ok":false,"error":{"code":"cluster_refused","hint":"target_after_wal: the newest WAL in the spool was archived at 2026-11-22T10:14:00Z"}}"#,
            )],
            owner_and_port,
            3,
            1,
        ),
        case(
            "cluster restore, no --as",
            &["cluster", "restore", "feedback", "--to", "-15m"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        case(
            "cluster restore, no --to",
            &["cluster", "restore", "feedback", "--as", "fb_old"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        case(
            "cluster restore, --to at the end",
            &["cluster", "restore", "feedback", "--to"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        case(
            "cluster restore, an unknown flag",
            &["cluster", "restore", "feedback", "--at", "x"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        case(
            "cluster restore, no name",
            &["cluster", "restore", "--to", "t", "--as", "n"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        // restore-drill.
        // covers: db cluster restore-drill
        case(
            "cluster restore-drill, a pass",
            &["cluster", "restore-drill", "feedback"],
            &[],
            vec![ok(DRILL_PASS)],
            owner_and_port,
            0,
            1,
        ),
        // covers: db cluster restore-drill --json
        case(
            "cluster restore-drill --json",
            &["cluster", "restore-drill", "bad", "--to", "-1h", "--json"],
            &[],
            vec![ok(DRILL_FAIL)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "cluster restore-drill, a fail",
            &["cluster", "restore-drill", "bad", "--to=-1h"],
            &[],
            vec![ok(DRILL_FAIL)],
            owner_and_port,
            1,
            1,
        ),
        case(
            "cluster restore-drill, no markers",
            &["cluster", "restore-drill", "fb"],
            &[],
            vec![ok(
                r#"{"ok":true,"markers":null,"databases":[{"rowsMatch":null}]}"#,
            )],
            owner_and_port,
            0,
            1,
        ),
        traceback(case(
            "cluster restore-drill, markers that are false",
            &["cluster", "restore-drill", "fb"],
            &[],
            vec![ok(r#"{"ok":true,"markers":false}"#)],
            owner_and_port,
            1,
            1,
        )),
        case(
            "cluster restore-drill, with --as",
            &["cluster", "restore-drill", "feedback", "--as", "x"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        // switch.
        // covers: db cluster switch
        case(
            "cluster switch, no --yes and no terminal",
            &["cluster", "switch", "app_db", "--to", "fb_old"],
            &[],
            vec![ok(SWITCH_PREVIEW)],
            owner_and_port,
            2,
            1,
        ),
        Case {
            stdin: Some(b"app_db\n"),
            ..case(
                "cluster switch, the name on stdin but no terminal",
                &["cluster", "switch", "app_db", "--to", "fb_old"],
                &[],
                vec![ok(SWITCH_PREVIEW)],
                owner_and_port,
                2,
                1,
            )
        },
        case(
            "cluster switch --yes",
            &["cluster", "switch", "app_db", "--to=fb_old", "--yes"],
            &[],
            vec![ok(SWITCHED)],
            owner_and_port,
            0,
            1,
        ),
        // covers: db cluster switch --json
        case(
            "cluster switch --yes --json",
            &[
                "cluster", "switch", "app_db", "--yes", "--to", "fb_old", "--json",
            ],
            &[],
            vec![ok(SWITCHED)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "cluster switch --json, no --yes",
            &["cluster", "switch", "app_db", "--to", "fb_old", "--json"],
            &[],
            vec![ok(SWITCH_PREVIEW)],
            owner_and_port,
            2,
            1,
        ),
        case(
            "cluster switch --yes, an App that failed",
            &["cluster", "switch", "app_db", "--to", "fb_old", "--yes"],
            &[],
            vec![ok(SWITCH_FAILED)],
            owner_and_port,
            1,
            1,
        ),
        case(
            "cluster switch, a preview with no confirm asked",
            &["cluster", "switch", "app_db", "--to", "fb_old"],
            &[],
            vec![ok(SWITCHED)],
            owner_and_port,
            2,
            1,
        ),
        case(
            "cluster switch, the preview refused",
            &["cluster", "switch", "app_db", "--to", "fb_old"],
            &[],
            vec![answer(403, PERMISSION_ASK)],
            owner_and_port,
            3,
            1,
        ),
        case(
            "cluster switch --yes, refused as usage",
            &["cluster", "switch", "app_db", "--to", "fb_old", "--yes"],
            &[],
            vec![answer(
                400,
                r#"{"error":{"code":"usage","hint":"no such cluster"}}"#,
            )],
            owner_and_port,
            2,
            1,
        ),
        traceback(case(
            "cluster switch, apps that are a number",
            &["cluster", "switch", "app_db", "--to", "fb_old"],
            &[],
            vec![ok(r#"{"needsConfirm":true,"apps":5}"#)],
            owner_and_port,
            1,
            1,
        )),
        traceback(case(
            "cluster switch --yes, logins that are numbers",
            &["cluster", "switch", "app_db", "--to", "fb_old", "--yes"],
            &[],
            vec![ok(r#"{"ok":true,"loginsSet":[1]}"#)],
            owner_and_port,
            1,
            1,
        )),
        cell(case(
            "cluster switch --yes on the cell socket",
            &["cluster", "switch", "app_db", "--to", "fb_old", "--yes"],
            &[],
            vec![ok(SWITCHED)],
            nothing,
            0,
            1,
        )),
        case(
            "cluster switch, no --to",
            &["cluster", "switch", "app_db"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        case(
            "cluster switch, no database",
            &["cluster", "switch", "--to", "fb_old"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        case(
            "cluster switch, an unknown flag",
            &["cluster", "switch", "app_db", "--to", "fb_old", "--force"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        case(
            "cluster switch, --to at the end",
            &["cluster", "switch", "app_db", "--to"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        // drop-drill.
        // covers: db cluster drop-drill
        case(
            "cluster drop-drill",
            &["cluster", "drop-drill", "feedback_drill", "--major", "17"],
            &[],
            vec![ok(DROPPED)],
            owner_and_port,
            0,
            1,
        ),
        // covers: db cluster drop-drill --json
        case(
            "cluster drop-drill --json",
            &[
                "cluster",
                "drop-drill",
                "feedback_drill",
                "--json",
                "--major=16",
            ],
            &[],
            vec![ok(DROPPED)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "cluster drop-drill, nothing to remove",
            &["cluster", "drop-drill", "fb"],
            &[],
            vec![ok(r#"{"ok":true,"dropped":{"dropped":false}}"#)],
            owner_and_port,
            0,
            1,
        ),
        traceback(case(
            "cluster drop-drill, dropped that is a word",
            &["cluster", "drop-drill", "fb"],
            &[],
            vec![ok(r#"{"dropped":"yes"}"#)],
            owner_and_port,
            1,
            1,
        )),
        case(
            "cluster drop-drill, a major that is no number",
            &["cluster", "drop-drill", "feedback", "--major", "seventeen"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        case(
            "cluster drop-drill, --major at the end",
            &["cluster", "drop-drill", "feedback", "--major"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        case(
            "cluster drop-drill, no name",
            &["cluster", "drop-drill"],
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ),
        // Help never acts.
        shell(case(
            "cluster basebackup -h",
            &["cluster", "basebackup", "fb", "-h"],
            &[],
            vec![],
            owner_and_port,
            0,
            0,
        )),
        shell(case(
            "cluster basebackup --help",
            &["cluster", "--help", "basebackup", "fb"],
            &[],
            vec![],
            owner_and_port,
            0,
            0,
        )),
        shell(case(
            "cluster backups --help",
            &["cluster", "backups", "fb", "--help"],
            &[],
            vec![],
            owner_and_port,
            0,
            0,
        )),
        shell(case(
            "cluster restore -h",
            &["cluster", "restore", "fb", "--to", "t", "-h", "--as", "n"],
            &[],
            vec![],
            owner_and_port,
            0,
            0,
        )),
        shell(case(
            "cluster restore --help",
            &[
                "cluster", "restore", "fb", "--to", "t", "--as", "n", "--help",
            ],
            &[],
            vec![],
            owner_and_port,
            0,
            0,
        )),
        shell(case(
            "cluster restore-drill -h",
            &["cluster", "restore-drill", "-h", "fb"],
            &[],
            vec![],
            owner_and_port,
            0,
            0,
        )),
        shell(case(
            "cluster restore-drill --help",
            &["cluster", "restore-drill", "fb", "--help"],
            &[],
            vec![],
            owner_and_port,
            0,
            0,
        )),
        shell(case(
            "cluster switch --yes -h",
            &[
                "cluster", "switch", "app_db", "--to", "fb_old", "--yes", "-h",
            ],
            &[],
            vec![],
            owner_and_port,
            0,
            0,
        )),
        shell(case(
            "cluster switch --help",
            &[
                "--help", "cluster", "switch", "app_db", "--to", "fb_old", "--yes",
            ],
            &[],
            vec![],
            owner_and_port,
            0,
            0,
        )),
        shell(case(
            "cluster drop-drill -h",
            &["cluster", "drop-drill", "fb", "-h"],
            &[],
            vec![],
            owner_and_port,
            0,
            0,
        )),
        shell(case(
            "cluster drop-drill --help",
            &["cluster", "drop-drill", "fb", "--major", "17", "--help"],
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
