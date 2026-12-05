//! `k5-cli compliance` against the shell CLI's `cmd_compliance`
//! (`cli/src/compliance.sh`), on the parity rig ([`common::parity`]) and,
//! for `purge`'s confirm in person, the vault rig ([`common::vault`]): the
//! same requests, stdout, stderr and exit code.
//!
//! - Each verb's text: the summary (statuses as words, the last run, the
//!   off state), an area's checks with their fixes, one check and its
//!   lines, one evidence item and its raw bytes, a run (started, on
//!   demand and not saved), the run log, the settings.
//! - `--json`: the answer unchanged on every verb that takes it.
//! - Odd types in every field read as empty, never a traceback; an answer
//!   that is no JSON object is one line, exit 1.
//! - The words: each verb's usage line (exit 2, nothing sent); the help
//!   forms (the bare line, `help`, `-h`, a verb's `--help`).
//! - Refusals: a 403 (exit 3), a 404 on check and evidence (exit 4), a
//!   400 (exit 2), no daemon.
//! - The session: an agent's read on its cell socket and over TCP; no
//!   passport in a session is refused before anything is sent.
//! - `purge`: the request, the vault confirm for `compliance-purge` bound
//!   to the purge id, the confirm call with only the id and the token; a
//!   refused confirm sends no confirm call.

#![cfg(unix)]

mod common;

use common::parity::*;
use common::stub::Reply;
use common::vault::{VCase, VRig};

const VERB: &str = "compliance";

const CARD: &str = r#"{"server":"server-01","serverId":"3f9a","asOf":"2026-11-26T03:14:40Z","banner":"Readiness view. A SOC 2 report is issued only by an independent CPA firm.","enabled":true,"viewer":{"role":"admin","scope":"server"},"ownerSplit":"self","lastRun":{"runId":"cr_01","trigger":"schedule","state":"partial","startedAt":"2026-11-26T03:12:00Z","collectorsOk":23,"collectorsFailed":1,"warnings":["The evidence store is over 1 GiB."]},"summary":{"pass":9,"gap":7,"unknown":15},"areas":[{"area":"access","title":"Access","status":"gap","why":"5 standing grants have no expiry or review on record","checks":[{"id":"access.named_logins","status":"pass","reason":"Owner: alex.","label":"unsigned snapshot"},{"id":"access.standing_grants","status":"gap","reason":"5 standing grants.","fix":"Review each standing grant in Settings → Agents.","label":"unsigned snapshot"}]},{"area":"backups","title":"Backups","status":"unknown","why":"Backup status can’t be read","checks":[{"id":"backups.status","status":"unknown","reason":"No backup status é.","fix":"Set up backups."}]}]}"#;
const CARD_OFF: &str = r#"{"server":"server-01","asOf":"2026-11-26T03:14:40Z","banner":"B","enabled":false,"lastRun":null,"summary":{"pass":0,"gap":0,"unknown":0},"areas":[]}"#;
const ODD: &str = r#"{"server":7,"asOf":"2026-11-26 03:14","banner":["b"],"enabled":0,"lastRun":{"state":"running","collectorsFailed":5,"persisted":false,"startedAt":3,"warnings":"w"},"summary":{"pass":1.5,"gap":true,"unknown":-2},"areas":[{"area":"a","title":null,"status":"PASS","why":{"x":1},"checks":[7,{"id":3,"status":"gap","fix":"f"},{"id":"c","status":"gap","fix":5}]},"x",{"title":"T"}]}"#;
const CHECK: &str = r#"{"id":"agents.named_principal","area":"agents","group":"setup","title":"Every agent has a named person it acts for","status":"unknown","reason":"1 of 2 of your agents: self-reported.","fix":"Ask an Owner or Admin to turn on isolation for sales.","ownerLabel":"platform","criteria":["CC1.3",5,"CC6.2"],"evidenceId":"ev_01JDX6VA11","collector":"agents.register@1","collectedAt":"2026-11-26T03:12:09Z","staleAfter":"2026-11-27T05:12:09Z","selfReported":true,"label":"unsigned snapshot","items":[{"subjectKind":"agent","subjectId":"ws_sales","subjectName":"sales","status":"unknown","reason":"Principal alex.","fix":"Fence it."},{"subjectId":"ws_notes","status":"pass","reason":"Principal alex.","fix":"never shown"},3]}"#;
const EVIDENCE: &str = r#"{"id":"ev_01JDX6VA11","collector":"agents.register@1","runId":"cr_01","query":"SELECT 1","source":{"kind":"table","ref":"k2.db:agent_instances"},"collectedAt":"2026-11-26T03:12:09Z","staleAfter":"2026-11-27T05:12:09Z","outcome":"timeout","error":"collector_timeout: took over 30 s","label":"unsigned snapshot","selfReported":false,"rawSha256":"9f2ce41a","rawSize":2190,"redactions":["ip_prefix","username"],"facts":{"agents":[]},"raw":"[{\"a\":1}]\nno newline at the end"}"#;
const EVIDENCE_MEMBER: &str = r#"{"id":"ev_01JDX6VA11","collector":"agents.register@1","collectedAt":"2026-11-26T03:12:09Z","outcome":"ok","label":"unsigned snapshot","rawSha256":null,"facts":null,"raw":null,"rawNote":"Raw evidence covers the whole server and is for Owners and Admins."}"#;
const RUN_ON: &str = r#"{"runId":"cr_02","state":"running","scope":"all","persisted":true}"#;
const RUN_ONE: &str = r#"{"runId":"cr_03","state":"running","scope":"encryption.connect_tls","persisted":true}"#;
const RUNS: &str = r#"{"runs":[{"runId":"cr_02","trigger":"manual","scope":"all","startedAt":"2026-11-26T04:00:00Z","state":"ok","collectorsOk":24,"collectorsFailed":0},{"runId":"cr_01","trigger":"schedule","scope":"encryption.connect_tls","startedAt":"2026-11-26T03:12:00Z","state":"partial","collectorsOk":23,"collectorsFailed":1},"x"]}"#;
const SETTINGS: &str = r#"{"ok":true,"changed":false,"enabled":true,"retentionDays":400,"osPatchDays":14}"#;
const NOT_FOUND: &str = r#"{"error":{"code":"not_found","hint":"no such check"}}"#;
const PURGE_ASKED: &str = r#"{"purgeId":"cp_01","state":"awaiting_confirmation","expiresAt":"2026-11-26T09:11:40Z","viaOwnerToken":true,"counts":{"evidence":1,"blobs":1,"results":2},"confirmAction":"compliance-purge","confirmText":"Remove 1 evidence item (1 blob, 2 results) from the compliance store. Reason: typed_password. Asked with the owner token, which an agent may hold. Confirm only if you asked for it.","confirm":"Confirm in person with Touch ID, your login or the vault password. Nothing is removed until then."}"#;
const PURGE_DONE: &str = r#"{"purgeId":"cp_01","state":"done","by":"owner-token","viaOwnerToken":true,"reasonCode":"typed_password","note":"found in a login record","collector":null,"evidenceIds":["ev_01JDX6VA11"],"blobSha256":["9f2ce41a"],"counts":{"evidence":1,"blobs":1,"results":2},"notReached":["backups","daemon logs"]}"#;

fn with(env: Vec<(&'static str, String)>, c: Case) -> Case {
    Case { env, ..c }
}

fn one(name: &'static str, args: &'static [&'static str], body: &str) -> Case {
    case(name, args, &[], vec![ok(body)], owner_and_port, 0, 1)
}

fn answered(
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
        vec![Reply::Answer(status, body.into())],
        owner_and_port,
        code,
        1,
    )
}

fn stop(name: &'static str, args: &'static [&'static str], code: i32) -> Case {
    case(name, args, &[], vec![], owner_and_port, code, 0)
}

#[test]
fn the_report() {
    let rig = Rig::new(VERB, "report");
    let v = vec![
        // covers: compliance report
        one("the summary", &["report"], CARD),
        // covers: compliance report --json
        one("--json", &["report", "--json"], CARD),
        one("--area: the checks", &["report", "--area", "access"], CARD),
        one("--gaps and an escaped area", &["report", "--gaps", "--area", "a b&é"], CARD),
        one("--gaps --json", &["report", "--gaps", "--json"], CARD),
        one("--area empty: the summary, no query", &["report", "--area", ""], CARD),
        one("collection off, no run, no areas", &["report"], CARD_OFF),
        one("odd types read as empty", &["report"], ODD),
        one("odd types, the detail", &["report", "--gaps"], ODD),
        one("an empty object", &["report"], "{}"),
        answered("not JSON: one line", &["report"], 200, "not json", 1),
        answered("a list: one line", &["report", "--area", "x"], 200, "[1]", 1),
        answered("empty: one line", &["report"], 200, "", 1),
        one("not JSON with --json: as it came", &["report", "--json"], "not json"),
    ];
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn one_check_and_its_evidence() {
    let rig = Rig::new(VERB, "one");
    let v = vec![
        // covers: compliance check
        one("a check and its lines", &["check", "agents.named_principal"], CHECK),
        // covers: compliance check --json
        one("check --json", &["check", "agents.named_principal", "--json"], CHECK),
        one("check, odd types", &["check", "x y/é"], ODD),
        answered("check: not found is 4", &["check", "encryption.firewall"], 404, NOT_FOUND, 4),
        // covers: compliance evidence
        one("an evidence item", &["evidence", "ev_01JDX6VA11"], EVIDENCE),
        // covers: compliance evidence --json
        one("evidence --json", &["evidence", "ev_01JDX6VA11", "--json"], EVIDENCE),
        one("evidence --raw: the bytes as stored", &["evidence", "ev_01JDX6VA11", "--raw"], EVIDENCE),
        one("evidence --raw --json", &["evidence", "--raw", "ev_01JDX6VA11", "--json"], EVIDENCE),
        one("a member's evidence: the note", &["evidence", "ev_01JDX6VA11"], EVIDENCE_MEMBER),
        answered("a member's --raw: the note, exit 1", &["evidence", "ev_01JDX6VA11", "--raw"], 200, EVIDENCE_MEMBER, 1),
        answered("--raw with no note", &["evidence", "e", "--raw"], 200, "{}", 1),
        answered("evidence: not found is 4", &["evidence", "ev_nope"], 404, NOT_FOUND, 4),
    ];
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn runs_and_settings() {
    let rig = Rig::new(VERB, "run");
    let v = vec![
        // covers: compliance run
        answered("run: started", &["run"], 202, RUN_ON, 0),
        // covers: compliance run --json
        answered("run --json", &["run", "--json"], 202, RUN_ON, 0),
        answered("run <id>", &["run", "encryption.connect_tls"], 202, RUN_ONE, 0),
        one(
            "run while off: the card, not saved",
            &["run"],
            &format!(
                r#"{{"runId":"cr_04","state":"ok","scope":"all","persisted":false,"card":{}}}"#,
                CARD.replace(r#""enabled":true"#, r#""enabled":false"#)
            ),
        ),
        one("run: an odd answer", &["run"], r#"{"runId":1,"state":null,"card":[]}"#),
        answered("run: a member is refused", &["run"], 403, r#"{"error":{"code":"admin_only","hint":"x"}}"#, 3),
        answered("run: a 400", &["run", "nope"], 400, r#"{"error":{"code":"bad_request","hint":"x"}}"#, 2),
        // covers: compliance runs
        one("runs: the log", &["runs", "--limit", "5"], RUNS),
        // covers: compliance runs --json
        one("runs --json", &["runs", "--json"], RUNS),
        one("runs: none", &["runs"], r#"{"runs":[]}"#),
        // covers: compliance settings
        one(
            "settings: only the fields given",
            &["settings", "--enable", "--retention-days", "0400"],
            SETTINGS,
        ),
        // covers: compliance settings --json
        one("settings --json", &["settings", "--disable", "--json"], SETTINGS),
        one(
            "settings: the patch days",
            &["settings", "--os-patch-days", "30"],
            r#"{"enabled":false,"retentionDays":"x"}"#,
        ),
        answered(
            "settings: an Admin is refused",
            &["settings", "--enable"],
            403,
            r#"{"error":{"code":"owner_only","hint":"x"}}"#,
            3,
        ),
    ];
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn the_words() {
    let rig = Rig::new(VERB, "words");
    let mut v = vec![
        // native: compliance
        stop("the bare line: the page", &[], 0),
        // native: compliance help
        stop("help: the page", &["help"], 0),
        stop("--help: the page", &["--help"], 0),
        stop("-h: the page", &["-h"], 0),
        stop("a verb's --help: the page", &["report", "--help"], 0),
        stop("--help after flags: the page", &["purge", "--evidence", "x", "--help"], 0),
        case("the bare line with no daemon", &[], &[], vec![], nothing, 0, 0),
        case("--help with no daemon", &["check", "--help"], &[], vec![], nothing, 0, 0),
        case("a verb with no daemon: the gate", &["report"], &[], vec![], nothing, 1, 0),
        case("a verb with no token: the gate", &["runs"], &[], vec![], port_only, 1, 0),
        case(
            "the virtual desktop's guard",
            &["report"],
            &[("K2_NO_OWNER_FALLBACK", "1")],
            vec![],
            port_only,
            3,
            0,
        ),
        case(
            "the guard lets --help by",
            &["report", "--help"],
            &[("K2_NO_OWNER_FALLBACK", "1")],
            vec![],
            port_only,
            0,
            0,
        ),
        case(
            "the guard stops the bare line",
            &[],
            &[("K2_NO_OWNER_FALLBACK", "1")],
            vec![],
            port_only,
            3,
            0,
        ),
    ];
    for args in [
        &["nope"][..],
        &["report", "x"],
        &["report", "--area"],
        &["check"],
        &["check", "a", "b"],
        &["check", "--raw", "a"],
        &["evidence", "a", "--bogus"],
        &["run", "a", "b"],
        &["run", "-x"],
        &["runs", "--limit"],
        &["runs", "--limit", "2x"],
        &["settings"],
        &["settings", "--enable", "--disable"],
        &["settings", "--retention-days", "-1"],
        &["purge"],
        &["purge", "--evidence", "a", "--reason-code", "bogus"],
        &["purge", "--evidence", "a", "--collector", "c", "--reason-code", "other"],
        &["purge", "--note"],
    ] {
        let args: &'static [&'static str] = Box::leak(args.to_vec().into_boxed_slice());
        v.push(stop("a usage line", args, 2));
    }
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn refusals_and_the_session() {
    let rig = Rig::new(VERB, "session");
    let dead = dead_port();
    let v = vec![
        with(
            with_passport(&[("K2_HOOK_SOCK", "{sock}")]),
            case("an agent on its cell socket", &["report"], &[], vec![ok(CARD)], nothing, 0, 1),
        ),
        with(
            with_passport(&[]),
            case("an agent over TCP", &["check", "agents.named_principal"], &[], vec![ok(CHECK)], nothing, 0, 1),
        ),
        with(
            vec![("K2_HOOK_SOCK", "{nosock}".to_string())],
            case("a session with no passport: refused", &["report"], &[], vec![], owner_and_port, 3, 0),
        ),
        with(
            vec![("K2_HOOK_SOCK", "{nosock}".to_string())],
            case("a session with no passport: the page still prints", &[], &[], vec![], owner_and_port, 0, 0),
        ),
        with(
            with_passport(&[("K2_HOOK_SOCK", "{sock}")]),
            case(
                "an agent's run is refused",
                &["run"],
                &[],
                vec![Reply::Answer(403, PERMISSION_ASK.into())],
                nothing,
                3,
                1,
            ),
        ),
        case("no daemon", &["report"], &[("K2_PORT", dead.as_str())], vec![], owner_only, 3, 0),
        case("a reset", &["runs"], &[], vec![Reply::Reset], owner_and_port, 3, 1),
        case("a closed connection", &["report"], &[], vec![Reply::Close], owner_and_port, 3, 1),
    ];
    for c in v {
        rig.check(&c);
    }
}

fn confirming(
    name: &'static str,
    args: &[&'static str],
    daemon: Vec<Reply>,
    vault: Vec<Reply>,
    stdin: &[u8],
    code: i32,
) -> VCase {
    let mut c = VCase::new(name, args);
    c.noun = VERB;
    c.daemon_requests = daemon.len();
    c.daemon = daemon;
    c.vault_requests = vault.len();
    c.vault = Some(vault);
    c.stdin = stdin.to_vec();
    c.code = code;
    c
}

fn methods(m: &str) -> Reply {
    let (m, login) = match m.split_once(':') { Some((m, l)) => (m, format!(r#","login":"{l}""#)), None => (m, String::new()) };
    ok(&format!(
        r#"{{"methods":["{m}"]{login},"confirmText":"Remove 1 evidence item"}}"#
    ))
}

#[test]
fn purge_asks_for_the_owner_in_person() {
    let rig = VRig::new();
    let asked = || Reply::Answer(202, PURGE_ASKED.into());
    let mut done = confirming(
        "purge: the request, the confirm, the id and the token",
        &[
            "purge",
            "--evidence",
            "ev_01JDX6VA11",
            "--evidence",
            "ev é",
            "--reason-code",
            "typed_password",
            "--note",
            "found in a login record",
        ],
        vec![asked(), ok(PURGE_DONE)],
        vec![methods("owner-login-password:amy"), ok(r#"{"token":"tk-purge-1"}"#)],
        b"pw-purge-1\n",
        0,
    );
    done.secrets = vec!["pw-purge-1", "tk-purge-1"];
    let v = vec![
        // covers: compliance purge
        done,
        confirming(
            "purge --collector: this Mac's check",
            &["purge", "--collector", "access.user_events", "--reason-code", "other"],
            vec![asked(), ok(PURGE_DONE)],
            vec![methods("local-auth"), ok(r#"{"token":"tk-purge-2"}"#)],
            b"",
            0,
        ),
        confirming(
            "purge: a refused confirm sends no confirm call",
            &["purge", "--collector", "c", "--reason-code", "secret_value"],
            vec![asked()],
            vec![
                methods("owner-login-password:amy"),
                Reply::Answer(403, r#"{"error":{"code":"vault_confirm_failed","hint":"x"}}"#.into()),
            ],
            b"wrong\n",
            3,
        ),
        confirming(
            "purge: no purge id in the answer",
            &["purge", "--collector", "c", "--reason-code", "other"],
            vec![Reply::Answer(202, r#"{"state":"awaiting_confirmation"}"#.into())],
            vec![],
            b"",
            1,
        ),
        confirming(
            "purge: the Owner only",
            &["purge", "--collector", "c", "--reason-code", "other"],
            vec![Reply::Answer(403, r#"{"error":{"code":"owner_only","hint":"x"}}"#.into())],
            vec![],
            b"",
            3,
        ),
        confirming(
            "purge: the vault is closed",
            &["purge", "--collector", "c", "--reason-code", "other"],
            vec![Reply::Answer(503, r#"{"error":{"code":"vault_closed","hint":"x"}}"#.into())],
            vec![],
            b"",
            3,
        ),
        confirming(
            "purge: the confirm call refused",
            &["purge", "--collector", "c", "--reason-code", "other"],
            vec![asked(), Reply::Answer(410, r#"{"error":{"code":"expired","hint":"x"}}"#.into())],
            vec![methods("owner-login-password:amy"), ok(r#"{"token":"tk-purge-3"}"#)],
            b"pw\n",
            3,
        ),
    ];
    for c in v {
        rig.check(&c);
    }
}
