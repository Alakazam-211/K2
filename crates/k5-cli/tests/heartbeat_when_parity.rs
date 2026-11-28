//! Wake-when heartbeats (prd-heartbeat-when-v1): `k5-cli heartbeat add|edit`
//! with a check and `heartbeat signal check`, against the shell CLI's
//! `cli/src/heartbeat-when.sh`, on the parity rig: the same requests,
//! stdout, stderr and exit code. Also the list's and show's wake-when lines,
//! the edit reader's coded refusal, and `add <name>` (the name first) on a
//! clock heartbeat.

#![cfg(unix)]

mod common;

use common::parity::*;
use common::stub::Reply;

const VERB: &str = "heartbeat";

const ADDED: &str = r#"{"id":"h1","name":"new-mail","job":"new-mail.when","threadNote":true,"text":["Created wake-when heartbeat: new-mail","Check:      scripts/new-mail.sh, every 5m (time limit 1m), as job new-mail.when","Wakes:      when the check exits 0 and prints something; at most once per 30m","First check: 2026-11-27 15:05 MST"],"when":{"job":"new-mail.when"}}"#;

const CHECKED: &str = r#"{"ok":true,"name":"new-mail","result":"found","exitCode":0,"text":["Check new-mail: found something (exit 0, 31 bytes, 1.8s)","  3 new messages in INBOX · uid 8812","This was a try (--dry-run), so nobody was woken."]}"#;

const FAILED: &str = r#"{"ok":true,"name":"new-mail","result":"failed","exitCode":2,"text":["Check new-mail: the check failed (exit 2, 0.3s). Log: k2 job logs new-mail.when"]}"#;

const ROWS: &str = r#"[{"name":"new-mail","frequency":"when","specJson":"{}","enabled":true,"lastFired":null,"nextFireAt":"2026-11-27T22:10:00Z","waitReason":"waiting_for_check","zoneLabel":"America/Denver","when":{"schedule":"every 5m","lines":["    when: scripts/new-mail.sh finds something (cooldown 30m)","    last check 2m ago: nothing new"]}},{"name":"odd","frequency":"when","specJson":"{}","enabled":true,"when":{"schedule":"","lines":"not a list"}},{"name":"daily","frequency":"daily","specJson":"{\"time\":\"07:00\"}","enabled":true,"when":7}]"#;

const SHOWN: &str = r#"{"name":"new-mail","frequency":"when","enabled":true,"useWorkspaceSession":true,"specJson":"{}","wakeupPath":".k2/heartbeats/new-mail/WAKEUP.md","instructions":"Read the mail.","when":{"showLines":["When:          scripts/new-mail.sh finds something","Check job:     new-mail.when (every 5m, time limit 1m, folder .)",5]}}"#;

const USAGE: &str = r#"{"ok":false,"error":{"code":"usage","hint":"new-mail is a wake-when heartbeat and has no clock. Remove it and add it again to give it one."}}"#;

#[test]
fn wake_when_writes_answer_as_the_shell_does() {
    let rig = Rig::new(VERB, "when");
    let v = vec![
        // covers: heartbeat schedule
        case(
            "add <name> --when with every flag",
            &[
                "add",
                "new-mail",
                "--when",
                "grep -m5 'New mail' inbox.log",
                "--check-every",
                "5m",
                "--cooldown",
                "30m",
                "--timeout",
                "1m",
                "--fail-after",
                "4",
                "--cwd",
                "sub dir",
                "--tz",
                "America/Denver",
                "--instructions",
                "Read the new mail.",
            ],
            &[],
            vec![ok(ADDED)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "schedule add --name … --when-file --check-cron --json",
            &["schedule", "add", "--name", "new-mail", "--when-file", "scripts/new-mail.sh", "--check-cron", "*/5 * * * *", "--json"],
            &[],
            vec![ok(ADDED)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "add --when: an instructions file",
            &["add", "n", "--when", "true", "--instructions-file", "wake.md"],
            &[],
            vec![ok(ADDED)],
            instructions_file,
            0,
            1,
        ),
        case(
            "add --when: the daemon's usage refusal",
            &["add", "n", "--when", "true", "--cooldown", "8d"],
            &[],
            vec![Reply::Answer(400, r#"{"ok":false,"error":{"code":"usage","hint":"--cooldown takes a duration like 10m, 1h or 0 (none), at most 7d"}}"#.into())],
            owner_and_port,
            2,
            1,
        ),
        case(
            "add --when: a name clash",
            &["add", "n", "--when", "true"],
            &[],
            vec![Reply::Answer(409, r#"{"ok":false,"error":{"code":"job_exists","hint":"n.when is already a job here"}}"#.into())],
            owner_and_port,
            1,
            1,
        ),
        case(
            "add --when: a member is refused",
            &["add", "n", "--when", "true"],
            &[],
            vec![Reply::Answer(403, r#"{"ok":false,"error":{"code":"forbidden","hint":"wake-when heartbeats are for the owner, an admin or the workspace's own agent"}}"#.into())],
            owner_and_port,
            3,
            1,
        ),
        case(
            "add --when: an older daemon (no text)",
            &["add", "n", "--when", "true"],
            &[],
            vec![ok(r#"{"success":true,"name":"n"}"#)],
            owner_and_port,
            1,
            1,
        ),
        case("add --when with a clock", &["add", "n", "--when", "true", "--daily", "--time", "09:00"], &[], vec![], owner_and_port, 2, 0),
        case("add --when and --when-file", &["add", "n", "--when", "true", "--when-file", "x.sh"], &[], vec![], owner_and_port, 2, 0),
        case("add --when: an unknown flag", &["add", "n", "--when", "true", "--soon"], &[], vec![], owner_and_port, 2, 0),
        case("add --when: no name", &["add", "--when", "true"], &[], vec![], owner_and_port, 1, 0),
        case("add --when: a value flag last", &["add", "n", "--when", "true", "--cooldown"], &[], vec![], owner_and_port, 2, 0),
        case("add --when: --tz with no zone", &["add", "n", "--when", "true", "--tz"], &[], vec![], owner_and_port, 2, 0),
        case("add --when: no instructions file", &["add", "n", "--when", "true", "--instructions-file", "nope.md"], &[], vec![], owner_and_port, 1, 0),
        case("add <name> on a clock: the name first", &["add", "daily", "--daily", "--time", "07:00"], &[], vec![ok(r#"{"success":true,"name":"daily","wakeupAbs":"/srv/ws/.k2/heartbeats/daily/WAKEUP.md","instructionsWritten":false,"wakeupBodyBytes":0}"#), ok(r#"{"transportInstalled":true,"staleSecs":30,"enabledCount":2}"#)], owner_and_port, 0, 2),
        case("add a check's flag without --when", &["add", "n", "--cooldown", "5m"], &[], vec![], owner_and_port, 2, 0),
        case(
            "edit <name> --check-every",
            &["edit", "new-mail", "--check-every", "1h", "--fail-after", "5"],
            &[],
            vec![ok(r#"{"success":true,"text":["Updated wake-when heartbeat: new-mail (check, cooldown or fail-after)","When:          scripts/new-mail.sh finds something"]}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "edit --when-file: blank instructions",
            &["edit", "new-mail", "--when-file", "x.sh", "--instructions", "  "],
            &[],
            vec![],
            owner_and_port,
            1,
            0,
        ),
        case("edit --cooldown: no name", &["edit", "--cooldown", "5m"], &[], vec![], owner_and_port, 1, 0),
        case(
            "edit a clock spec on a wake-when heartbeat: the coded refusal",
            &["edit", "new-mail", "--daily", "--time", "09:00"],
            &[],
            vec![Reply::Answer(400, USAGE.into())],
            owner_and_port,
            2,
            1,
        ),
        case(
            "edit: a coded refusal that isn't usage",
            &["edit", "new-mail", "--instructions", "x"],
            &[],
            vec![Reply::Answer(409, r#"{"ok":false,"error":{"code":"check_missing"}}"#.into())],
            owner_and_port,
            1,
            1,
        ),
    ];
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn signal_check_answers_as_the_shell_does() {
    let rig = Rig::new(VERB, "check");
    let v = vec![
        // covers: heartbeat signal
        case("signal check --dry-run: found", &["signal", "check", "new-mail", "--dry-run"], &[], vec![ok(CHECKED)], owner_and_port, 0, 1),
        case("signal check: failed is exit 1", &["signal", "check", "new-mail"], &[], vec![ok(FAILED)], owner_and_port, 1, 1),
        // covers: heartbeat signal --json
        case("signal check --json", &["signal", "check", "new-mail", "--json"], &[], vec![ok(FAILED)], owner_and_port, 0, 1),
        case(
            "signal check: not a wake-when heartbeat",
            &["signal", "check", "daily"],
            &[],
            vec![Reply::Answer(400, r#"{"ok":false,"error":{"code":"usage","hint":"daily runs on a clock and has no check"}}"#.into())],
            owner_and_port,
            2,
            1,
        ),
        case(
            "signal check: no such heartbeat",
            &["signal", "check", "gone"],
            &[],
            vec![Reply::Answer(404, r#"{"error":"no_such_heartbeat: heartbeat 'gone' not found"}"#.into())],
            owner_and_port,
            1,
            1,
        ),
        case("signal check: not JSON", &["signal", "check", "new-mail"], &[], vec![ok("<html>")], owner_and_port, 1, 1),
        case("signal check: not an object", &["signal", "check", "new-mail"], &[], vec![ok("[1]")], owner_and_port, 1, 1),
        case("signal check: no name", &["signal", "check"], &[], vec![], owner_and_port, 1, 0),
        case("signal check: an unknown flag", &["signal", "check", "n", "--now"], &[], vec![], owner_and_port, 2, 0),
        case("signal: an unknown verb names check", &["signal", "probe", "n"], &[], vec![], owner_and_port, 2, 0),
    ];
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn the_list_and_show_carry_the_wake_when_lines() {
    let rig = Rig::new(VERB, "whenread");
    let v = vec![
        case("list with wake-when rows", &["list"], &[], vec![ok(ROWS)], owner_and_port, 0, 1),
        case("show a wake-when heartbeat", &["show", "new-mail"], &[], vec![ok(SHOWN)], owner_and_port, 0, 1),
    ];
    for c in v {
        rig.check(&c);
    }
}

fn instructions_file(r: &Rig) {
    owner_and_port(r);
    std::fs::write(r.proj.join("wake.md"), "Read the mail.\nReply.\n\n").unwrap();
}
