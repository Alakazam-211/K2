//! `k5-cli home-group` (0.47.1) against the shell CLI's `cli/k2`, on the
//! parity rig ([`common::parity`]): the same requests, stdout, stderr and
//! exit code for every form.
//!
//! - The verbs: the bare noun, `list` (`ls`, and the `home-groups`
//!   alias), `add`, each with `--json`; `add --dry-run`; the workspace as
//!   typed, a path (`./x`, `~/x`, `.`) made absolute; already there.
//! - The words: `--` (a word after it is a name), an unknown flag (with
//!   and without `--json` before it), missing or extra words, `--dry-run`
//!   with list, an unknown verb, an empty first word.
//! - The answers: refused (403, with the card's closing line), not found
//!   (404), ambiguous and no Home groups (409: exit 4), a 5xx, not JSON,
//!   an error that is a string, groups that are no list, rows that are no
//!   dict, a group that is no dict.
//! - The owner from disk and a passport over TCP.
//! - No answer (an empty reply, a reset).
//! - Help never acts: `-h` and `--help` alone are the front's page, and
//!   anywhere else the shell's, each sending nothing.

#![cfg(unix)]

mod common;

use common::parity::*;
use common::stub::Reply;

const VERB: &str = "home-group";

const GROUPS: &str = r#"{"ok":true,"person":"owner","groups":[{"id":"h-work","name":"Work"},{"id":"h-labs","name":"Alakazam Labs"}],"focusGroupsOn":true}"#;

const ADDED: &str =
    r#"{"ok":true,"changed":true,"group":{"id":"h-work","name":"Work"},"workspace":"scout"}"#;

const ALREADY: &str =
    r#"{"ok":true,"changed":false,"group":{"id":"h-work","name":"Work"},"workspace":"scout"}"#;

const DRY: &str =
    r#"{"ok":true,"dryRun":true,"group":{"id":"h-work","name":"Work"},"workspace":"scout"}"#;

const REFUSED: &str = r#"{"ok":false,"error":{"code":"home_group_needs_person","hint":"Putting scout in a Home group is a person's step."},"permission":{"requestable":false,"hint":"A person does it on Home."}}"#;

/// An agent's refusal with cards on: the `home-groups.add` card to ask with.
const CARD: &str = r#"{"ok":false,"error":{"code":"home_group_needs_person","hint":"Putting scout in a Home group is a person's step.","target":"scout","group":"Work","person":"owner"},"permission":{"action":"home-groups.add","command":"k2 permission request home-groups.add target=scout group=Work person=owner --why \"<what you need it for>\"","approvers":"owner"}}"#;

fn usage(args: &'static [&'static str]) -> Case {
    case("a usage line", args, &[], vec![], owner_and_port, 2, 0)
}

fn with(env: Vec<(&'static str, String)>, c: Case) -> Case {
    Case { env, ..c }
}

fn compared(compare: Compare, c: Case) -> Case {
    Case { compare, ..c }
}

fn leak(args: &[&'static str]) -> &'static [&'static str] {
    Box::leak(args.to_vec().into_boxed_slice())
}

#[test]
fn home_group_lists_as_the_shell_does() {
    let rig = Rig::new(VERB, "list");
    let v = vec![
        // covers: home-group
        case(
            "the bare noun",
            &[],
            &[],
            vec![ok(GROUPS)],
            owner_and_port,
            0,
            1,
        ),
        // covers: home-group --json
        case(
            "--json alone",
            &["--json"],
            &[],
            vec![ok(GROUPS)],
            owner_and_port,
            0,
            1,
        ),
        // native: home-group list
        case(
            "list",
            &["list"],
            &[],
            vec![ok(GROUPS)],
            owner_and_port,
            0,
            1,
        ),
        // native: home-group ls
        case("ls", &["ls"], &[], vec![ok(GROUPS)], owner_and_port, 0, 1),
        // native: home-group list --json
        case(
            "list --json",
            &["list", "--json"],
            &[],
            vec![ok(GROUPS)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "none yet",
            &["list"],
            &[],
            vec![ok(r#"{"ok":true,"person":"owner","groups":[]}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "groups that are no list, rows that are no dict, odd names",
            &[],
            &[],
            vec![ok(
                r#"{"ok":true,"groups":[3,{"name":12.5,"id":7},{"name":"","id":null},{"name":"a very long Home group name indeed"}]}"#,
            )],
            owner_and_port,
            0,
            1,
        ),
        case(
            "groups that are a number",
            &[],
            &[],
            vec![ok(r#"{"ok":true,"groups":5}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "an answer that is a list",
            &["list"],
            &[],
            vec![ok("[1,2]")],
            owner_and_port,
            0,
            1,
        ),
    ];
    for c in v {
        rig.check(&c);
    }
    let rig = Rig::new("home-groups", "alias");
    // native: home-groups
    rig.check(&case(
        "the alias",
        &[],
        &[],
        vec![ok(GROUPS)],
        owner_and_port,
        0,
        1,
    ));
}

#[test]
fn home_group_adds_as_the_shell_does() {
    let rig = Rig::new(VERB, "add");
    let v = vec![
        // native: home-group add
        case(
            "add",
            &["add", "Work", "scout"],
            &[],
            vec![ok(ADDED)],
            owner_and_port,
            0,
            1,
        ),
        // native: home-group add --json
        case(
            "add --json",
            &["add", "Work", "scout", "--json"],
            &[],
            vec![ok(ADDED)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "already there",
            &["add", "work", "scout"],
            &[],
            vec![ok(ALREADY)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "--dry-run",
            &["add", "Work", "scout", "--dry-run"],
            &[],
            vec![ok(DRY)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "--dry-run --json",
            &["add", "Work", "scout", "--json", "--dry-run"],
            &[],
            vec![ok(DRY)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "a path from here",
            &["add", "Work", "./a/../scout"],
            &[],
            vec![ok(ADDED)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "the folder itself",
            &["add", "Work", "."],
            &[],
            vec![ok(ADDED)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "a path from HOME",
            &["add", "Work", "~/agents/scout/"],
            &[],
            vec![ok(ADDED)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "~ alone is a word",
            &["add", "Work", "~"],
            &[],
            vec![ok(ADDED)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "after --, a name",
            &["add", "--", "-odd", "--json"],
            &[],
            vec![ok(ADDED)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "an answer with no group",
            &["add", "Work", "scout"],
            &[],
            vec![ok(r#"{"ok":true,"group":"Work","workspace":null}"#)],
            owner_and_port,
            0,
            1,
        ),
    ];
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn home_group_stops_as_the_shell_does() {
    let rig = Rig::new(VERB, "stops");
    let v = vec![
        usage(&["add", "Work"]),
        usage(&["add"]),
        usage(&["add", "a", "b", "c"]),
        usage(&["list", "extra"]),
        usage(&["list", "--dry-run"]),
        usage(&["--dry-run"]),
        usage(&["ls", "--json", "x"]),
        usage(&["bogus"]),
        usage(&["bogus", "--json"]),
        usage(&["add", "X", "--bogus"]),
        usage(&["add", "X", "--bogus", "--json"]),
        usage(&["--json", "--bogus"]),
        usage(&["list", "-"]),
        usage(&[""]),
    ];
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn home_group_answers_as_the_shell_does() {
    let rig = Rig::new(VERB, "answers");
    let one = |name, args: &'static [&'static str], reply: Reply, code| {
        case(name, args, &[], vec![reply], owner_and_port, code, 1)
    };
    let v = vec![
        one("refused", &["add", "Work", "scout"], Reply::Answer(403, REFUSED.into()), 3),
        one("refused --json", &["add", "Work", "scout", "--json"], Reply::Answer(403, REFUSED.into()), 3),
        one("refused, the card to ask with", &["add", "Work", "scout"], Reply::Answer(403, CARD.into()), 3),
        one(
            "a 401",
            &["list"],
            Reply::Answer(401, r#"{"error":"Invalid or missing auth token"}"#.into()),
            3,
        ),
        one(
            "not found",
            &["add", "Nope", "scout"],
            Reply::Answer(404, r#"{"ok":false,"error":{"code":"not_found","hint":"no Home group matches 'Nope'"}}"#.into()),
            4,
        ),
        one(
            "ambiguous",
            &["add", "W", "scout"],
            Reply::Answer(409, r#"{"ok":false,"error":{"code":"ambiguous","hint":"'W' matches two"}}"#.into()),
            4,
        ),
        one(
            "no Home groups yet --json",
            &["add", "Work", "scout", "--json"],
            Reply::Answer(409, r#"{"ok":false,"error":{"code":"no_home_groups","hint":"none yet"}}"#.into()),
            4,
        ),
        one(
            "an error with a message",
            &["list"],
            Reply::Answer(500, r#"{"error":{"code":"store","message":"the database isn't open"}}"#.into()),
            1,
        ),
        one("a 5xx with no error", &["list"], Reply::Answer(503, r#"{"oops":1}"#.into()), 1),
        one("an error that is a string", &["add", "Work", "scout"], ok(r#"{"error":"nope"}"#), 1),
        one("not JSON", &["list"], Reply::Answer(200, "<html>nope</html>".into()), 1),
        one("not JSON --json", &["add", "Work", "s", "--json"], Reply::Answer(502, "bad gateway".into()), 1),
        one("an empty reply", &["list"], Reply::Close, 1),
        one("a reset", &["add", "Work", "scout"], Reply::Reset, 1),
    ];
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn home_group_with_a_passport() {
    let rig = Rig::new(VERB, "pass");
    let h = with_passport;
    let v = vec![
        with(
            h(&[]),
            case(
                "the list over TCP",
                &["list"],
                &[],
                vec![ok(GROUPS)],
                port_only,
                0,
                1,
            ),
        ),
        with(
            h(&[]),
            case(
                "an add over TCP",
                &["add", "Work", "scout"],
                &[],
                vec![ok(ADDED)],
                port_only,
                0,
                1,
            ),
        ),
        with(
            h(&[]),
            case(
                "an add refused",
                &["add", "Work", "scout"],
                &[],
                vec![Reply::Answer(403, REFUSED.into())],
                port_only,
                3,
                1,
            ),
        ),
    ];
    for c in v {
        rig.check(&c);
    }
}

/// Help never acts: `-h` and `--help` alone are the front's page; on any
/// other line the shell prints the help. Each sends nothing.
#[test]
fn home_group_help_never_acts() {
    let rig = Rig::new(VERB, "help");
    // native: home-group --help
    for args in [&["-h"][..], &["--help"]] {
        rig.check(&case(
            "the help page",
            leak(args),
            &[],
            vec![],
            owner_and_port,
            0,
            0,
        ));
    }
    // native: home-group list --help
    // native: home-group add --help
    for args in [
        &["list", "-h"][..],
        &["add", "Work", "scout", "--help"],
        &["add", "-h", "Work"],
        &["bogus", "-h"],
        &["--json", "-h"],
    ] {
        rig.check(&compared(
            Compare::Shell,
            case(
                "help on the line",
                leak(args),
                &[],
                vec![],
                owner_and_port,
                0,
                0,
            ),
        ));
    }
}
