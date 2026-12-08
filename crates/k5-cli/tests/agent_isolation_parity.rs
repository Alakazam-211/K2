//! `k5-cli agent isolation|whois ...` against the shell CLI's `cli/k2
//! agent isolation|whois ...` (`cli/src/agent-isolation.sh`) on the parity
//! rig ([`common::parity`]): the same requests, stdout, stderr and exit
//! code.
//!
//! - Help (nothing sent) and every usage line.
//! - `isolation <ws> fence|off`: the line, `--json`, the daemon's errors
//!   (exit 2 or 3), an answer Python can't read.
//! - `isolation layout on|off|status`: each report line, `--json`, a
//!   refusal, an answer Python can't read, `on` asking this computer's
//!   owner check with no vault socket, and in a session (no check asked).
//!   The agents table's lines (`nft`) in `status` and a changed `on`, and
//!   the brand's words in them passed on as the daemon sent them.
//! - `whois <pid>`: the lines, `--json`, the errors.
//! - A session with a passport on its cell socket, and an isolated one
//!   (`AGENT_CGROUP`).
//! - On the vault rig ([`common::vault`]): `layout on`'s owner check over
//!   the vault socket, then `on` again with its token; a refused check; a
//!   K2 terminal, where no check is asked.

#![cfg(unix)]

mod common;

use common::parity::*;
use common::stub::Reply;
use common::vault::{VCase, VRig};

const VERB: &str = "agent";

fn check(rig: &Rig, cases: Vec<Case>) {
    for c in cases {
        rig.check(&c);
    }
}

fn traceback(c: Case) -> Case {
    Case {
        compare: Compare::Traceback,
        ..c
    }
}

fn leak(args: &[&str]) -> &'static [&'static str] {
    let owned: Vec<&'static str> = args
        .iter()
        .map(|a| &*Box::leak(a.to_string().into_boxed_str()))
        .collect();
    Box::leak(owned.into_boxed_slice())
}

const STATUS: &str = r#"{"ok":true,"placing":true,"setting":"on","whyOff":null,"busPolicy":"active","delegation":"pending-full-restart","fullRestart":{"needed":true,"endsSessions":3,"command":"sudo systemctl stop k2-daemon.service"},"boxKind":"server","openAgents":"open agents are not fenced; only fenced sessions are held","layout":{"ready":true,"p1":"refused","pidMax":4194304,"scopes":[{"kind":"fenced"},{"kind":"open"}],"survivors":[]}}"#;

const STATUS_OFF: &str = r#"{"ok":true,"placing":false,"setting":"off","whyOff":"the owner turned it off","layout":null,"layoutError":"helper_needed: protocol 19","delegation":"","sockblock":{"state":"on"},"fullRestart":{"needed":false},"oldLayout":[{"agent":"qa","why":"started before"},{"agent":"ops"}]}"#;

const STATUS_SURVIVORS: &str = r#"{"placing":1,"setting":null,"layout":{"ready":0,"p1":2.5,"scopes":[],"survivors":["a","b"]},"busPolicy":"","sockblock":{"state":""},"oldLayout":[]}"#;

/// 0.47.1 walls in record mode, with counts (the daemon's `walls`).
const STATUS_WALLS: &str = r#"{"ok":true,"placing":true,"setting":"not set","walls":{"mode":"record","whyOff":null,"means":"record: nothing is refused","refusesNothing":true,"wouldRefuse":{"total":12,"byKind":{"owner_token":9,"passport_tcp":3},"top":[{"ws":"ws-a","kind":"owner_token","what":"/cli/whoami","n":9,"lastHour":1796000400},{"ws":"ws-b","kind":"passport_tcp","what":"/cli/done","n":3,"lastHour":1796000400},"odd",{"n":null}],"unreadableLines":0}}}"#;

/// Walls off, and record mode with nothing counted.
const STATUS_WALLS_QUIET: &str = r#"{"ok":true,"placing":false,"setting":"not set","walls":{"mode":"off","means":"off: no scopes","wouldRefuse":{"total":0,"top":[]}}}"#;

/// The agents table stale, with why (the daemon's `nft`).
const STATUS_NFT: &str = r#"{"ok":true,"placing":true,"setting":"on","nft":{"state":"stale","mode":"log","why":["k2agents.slice/k2agents-open.slice was re-made since the table loaded (inode 7 then, 9 now)","a second line"],"table":"k2_agents","ports":["7777"],"dropsNothing":true},"oldLayout":[{"agent":"qa","why":"started before"}]}"#;

/// Odd values print as Python's; a `why` of null prints nothing more.
const STATUS_NFT_ODD: &str =
    r#"{"placing":true,"setting":"on","sockblock":{"state":"on"},"nft":{"state":1.5,"why":null}}"#;

const STATUS_NFT_NONE: &str =
    r#"{"placing":true,"setting":"on","nft":{"state":"","why":["not printed"]}}"#;

const STATUS_NFT_NOT_A_DICT: &str = r#"{"placing":true,"setting":"on","nft":"logging"}"#;

const ON_NFT: &str = r#"{"ok":true,"changed":true,"placing":true,"appliesTo":"new sessions get a scope at their next start","nft":{"state":"logging","mode":"log","why":[],"applied":true,"settled":true,"tries":1}}"#;

const PRESENCE: &str = r#"{"error":{"code":"vault_presence_required","hint":"run k2 agent isolation layout on yourself"},"confirm":{"action":"isolation-layout","secretId":"layout:on"}}"#;

const WHOIS: &str = r#"{"ok":true,"pid":4242,"who":"agent qa","workspace":"/srv/qa","fence":true,"cgroup":"/k2agents.slice/a-1.scope","identity":"on"}"#;

#[test]
fn help_and_the_words() {
    let rig = Rig::new(VERB, "iso-words");
    let mut v = Vec::new();
    // native: agent isolation --help
    // native: agent isolation layout --help
    // native: agent whois --help
    for args in [
        &["isolation", "--help"][..],
        &["isolation", "-h"],
        &["isolation", "layout", "--help"],
        &["isolation", "layout", "-h"],
        &["isolation", "qa", "fence", "--help"],
        &["isolation", "layout", "on", "-h"],
        &["whois", "--help"],
        &["whois", "-h"],
        &["whois", "4242", "--help"],
    ] {
        v.push(case(
            "help, nothing sent",
            leak(args),
            &[],
            vec![],
            owner_and_port,
            0,
            0,
        ));
    }
    for args in [
        &["isolation"][..],
        &["isolation", "qa"],
        &["isolation", "qa", "maybe"],
        &["isolation", "qa", "fence", "x"],
        &["isolation", "-x"],
        &["isolation", "qa", "--frob", "fence"],
        &["isolation", "", "qa"],
        &["isolation", "qa", "", "--json"],
        &["isolation", "--json"],
        &["isolation", "layout"],
        &["isolation", "layout", "maybe"],
        &["isolation", "layout", "on", "off"],
        &["isolation", "layout", "on", "--frob"],
        &["isolation", "layout", "-"],
        &["isolation", "layout", "--json"],
        &["isolation", "layout", "", "--json"],
        &["whois"],
        &["whois", "1x"],
        &["whois", "12", "13"],
        &["whois", "-p"],
        &["whois", "--json"],
        &["whois", "\u{663}"],
    ] {
        v.push(case(
            "a usage line",
            leak(args),
            &[],
            vec![],
            owner_and_port,
            2,
            0,
        ));
    }
    check(&rig, v);
}

#[test]
fn the_folder_fence() {
    let rig = Rig::new(VERB, "iso-fence");
    let v = vec![
        // native: agent isolation
        case(
            "fence",
            &["isolation", "qa", "fence"],
            &[],
            vec![ok(
                r#"{"ok":true,"workspace":"qa","fence":true,"appliesTo":"the agent's next terminals (restart it to apply)"}"#,
            )],
            owner_and_port,
            0,
            1,
        ),
        case(
            "on is fence; no appliesTo",
            &["isolation", "/srv/qa", "on"],
            &[],
            vec![ok(r#"{"ok":true,"workspace":"/srv/qa","fence":1}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "off; a null appliesTo; an empty word first",
            &["isolation", "", "qa", "off"],
            &[],
            vec![ok(
                r#"{"ok":true,"workspace":"qa","fence":false,"appliesTo":null}"#,
            )],
            owner_and_port,
            0,
            1,
        ),
        case(
            "a name that is not ASCII",
            &["isolation", "\u{e9}t\u{e9}", "fence"],
            &[],
            vec![ok(r#"{"workspace":"été","fence":true}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "--json",
            &["isolation", "--json", "qa", "off"],
            &[],
            vec![ok(r#"{"ok":true,"workspace":"qa","fence":false}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "refused",
            &["isolation", "qa", "fence"],
            &[],
            vec![Reply::Answer(
                403,
                r#"{"error":{"code":"fence_unavailable","hint":"this kernel has no Landlock"}}"#
                    .into(),
            )],
            owner_and_port,
            3,
            1,
        ),
        case(
            "a refusal with its permission card",
            &["isolation", "qa", "off"],
            &[],
            vec![Reply::Answer(403, PERMISSION_ASK.into())],
            owner_and_port,
            3,
            1,
        ),
        case(
            "a bad request",
            &["isolation", "qa", "fence"],
            &[],
            vec![Reply::Answer(
                400,
                r#"{"error":"unknown workspace qa"}"#.into(),
            )],
            owner_and_port,
            2,
            1,
        ),
        case(
            "not found",
            &["isolation", "qa", "fence"],
            &[],
            vec![Reply::Answer(
                404,
                r#"{"error":{"code":"not_found"}}"#.into(),
            )],
            owner_and_port,
            3,
            1,
        ),
        case(
            "no answer",
            &["isolation", "qa", "fence"],
            &[],
            vec![Reply::Close],
            owner_and_port,
            3,
            1,
        ),
        traceback(case(
            "an answer that is not JSON",
            &["isolation", "qa", "fence"],
            &[],
            vec![ok("nope")],
            owner_and_port,
            1,
            1,
        )),
        traceback(case(
            "an answer that is a list",
            &["isolation", "qa", "fence"],
            &[],
            vec![ok("[1]")],
            owner_and_port,
            1,
            1,
        )),
    ];
    check(&rig, v);
}

#[test]
fn the_layout() {
    let rig = Rig::new(VERB, "iso-layout");
    let v = vec![
        // native: agent isolation layout
        case(
            "status",
            &["isolation", "layout", "status"],
            &[],
            vec![ok(STATUS)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "status: off, why, the layout's error, the old layout",
            &["isolation", "layout", "status"],
            &[],
            vec![ok(STATUS_OFF)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "status: survivors, odd values",
            &["isolation", "layout", "status"],
            &[],
            vec![ok(STATUS_SURVIVORS)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "status: walls in record mode, with counts and odd rows",
            &["isolation", "layout", "status"],
            &[],
            vec![ok(STATUS_WALLS)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "status: walls off, nothing counted",
            &["isolation", "layout", "status"],
            &[],
            vec![ok(STATUS_WALLS_QUIET)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "status --json",
            &["isolation", "layout", "status", "--json"],
            &[],
            vec![ok(STATUS)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "on: changed",
            &["isolation", "layout", "on"],
            &[],
            vec![ok(
                r#"{"ok":true,"changed":true,"placing":true,"appliesTo":"new sessions get a scope at their next start"}"#,
            )],
            owner_and_port,
            0,
            1,
        ),
        case(
            "status: the agents table, stale, and why",
            &["isolation", "layout", "status"],
            &[],
            vec![ok(STATUS_NFT)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "status: the agents table's odd state, why null",
            &["isolation", "layout", "status"],
            &[],
            vec![ok(STATUS_NFT_ODD)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "status: the agents table with no state prints nothing",
            &["isolation", "layout", "status"],
            &[],
            vec![ok(STATUS_NFT_NONE)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "status: an agents table that is not a dict prints nothing",
            &["isolation", "layout", "status"],
            &[],
            vec![ok(STATUS_NFT_NOT_A_DICT)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "on: changed, the agents table logging",
            &["isolation", "layout", "on"],
            &[],
            vec![ok(ON_NFT)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "on: already on, the agents table not printed",
            &["isolation", "layout", "on"],
            &[],
            vec![ok(
                r#"{"ok":true,"changed":false,"nft":{"state":"logging","why":["x"]}}"#,
            )],
            owner_and_port,
            0,
            1,
        ),
        case(
            "on: already on",
            &["isolation", "layout", "--json", "on"],
            &[],
            vec![ok(r#"{"ok":true,"changed":false}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "on: already on, text",
            &["isolation", "layout", "on"],
            &[],
            vec![ok(r#"{"ok":true,"changed":false}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "off, with its message",
            &["isolation", "layout", "off"],
            &[],
            vec![ok(
                r#"{"ok":true,"appliesTo":"new sessions start without a scope","message":"the agent slices are removed..."}"#,
            )],
            owner_and_port,
            0,
            1,
        ),
        case(
            "off: refused while a fenced session runs",
            &["isolation", "layout", "off"],
            &[],
            vec![Reply::Answer(
                409,
                r#"{"error":{"code":"fenced_scopes_live","hint":"1 fenced agent session(s) run in a scope"}}"#.into(),
            )],
            owner_and_port,
            3,
            1,
        ),
        case(
            "status: a bad request",
            &["isolation", "layout", "status"],
            &[],
            vec![Reply::Answer(400, r#"{"error":"bad mode"}"#.into())],
            owner_and_port,
            2,
            1,
        ),
        case(
            "on: the owner check, and no vault socket",
            &["isolation", "layout", "on"],
            &[],
            vec![Reply::Answer(403, PRESENCE.into())],
            owner_and_port,
            3,
            1,
        ),
        case(
            "on: a refusal for another action asks nothing",
            &["isolation", "layout", "on"],
            &[],
            vec![Reply::Answer(
                403,
                r#"{"error":{"code":"vault_presence_required"},"confirm":{"action":"owner-login","secretId":"s1"}}"#.into(),
            )],
            owner_and_port,
            3,
            1,
        ),
        case(
            "on: a refusal that is not JSON",
            &["isolation", "layout", "on"],
            &[],
            vec![Reply::Answer(500, "oops".into())],
            owner_and_port,
            3,
            1,
        ),
        case(
            "on: no answer",
            &["isolation", "layout", "on"],
            &[],
            vec![Reply::Close],
            owner_and_port,
            3,
            1,
        ),
        traceback(case(
            "status: an answer that is not JSON",
            &["isolation", "layout", "status"],
            &[],
            vec![ok("nope")],
            owner_and_port,
            1,
            1,
        )),
        traceback(case(
            "status: a scope that is not a dict",
            &["isolation", "layout", "status"],
            &[],
            vec![ok(r#"{"placing":true,"layout":{"scopes":[1]}}"#)],
            owner_and_port,
            1,
            1,
        )),
        traceback(case(
            "status: survivors that have no length",
            &["isolation", "layout", "status"],
            &[],
            vec![ok(r#"{"layout":{"survivors":7}}"#)],
            owner_and_port,
            1,
            1,
        )),
        traceback(case(
            "status: the agents table's why that is not a list",
            &["isolation", "layout", "status"],
            &[],
            vec![ok(r#"{"nft":{"state":"logging","why":7}}"#)],
            owner_and_port,
            1,
            1,
        )),
        traceback(case(
            "on: the agents table's why that is not a list",
            &["isolation", "layout", "on"],
            &[],
            vec![ok(
                r#"{"changed":true,"appliesTo":"now","nft":{"state":"logging","why":true}}"#,
            )],
            owner_and_port,
            1,
            1,
        )),
        traceback(case(
            "off: a message that is not text",
            &["isolation", "layout", "off"],
            &[],
            vec![ok(r#"{"appliesTo":"x","message":5}"#)],
            owner_and_port,
            1,
            1,
        )),
    ];
    check(&rig, v);
}

/// The agents table's lines pass the daemon's words on as they are: a
/// `why` that names the brand's command is printed as sent (in a build
/// with `K2_BRAND_DIR=brand/xy` it says `xy`), and the summary's `what`
/// (it names the brand's product) is not printed, as in the shell; only
/// `--json` shows it. The binary alone, as the other brand rows: the
/// shell's side of the rig reads the default brand's home.
#[test]
fn the_agents_table_lines_pass_the_brand_s_words_on() {
    let rig = Rig::new(VERB, "iso-nft-brand");
    let cli = k2_client::brand::CLI_NAME;
    let product = k2_client::brand::PRODUCT_NAME;
    let why = format!(
        "the agents table is applied only while agent scopes are placed ({cli} agent isolation layout status says why they aren't)"
    );
    let what = format!("{product} logs these connections; it doesn't refuse any yet");
    let status = format!(
        r#"{{"ok":true,"placing":false,"setting":"off","nft":{{"state":"off","mode":"log","why":["{why}"],"dropsNothing":true,"what":"{what}"}}}}"#
    );
    let on = format!(
        r#"{{"ok":true,"changed":true,"appliesTo":"now","nft":{{"state":"off","mode":"log","why":["{why}"],"what":"{what}"}}}}"#
    );
    for (args, body, want) in [
        (
            &["isolation", "layout", "status"][..],
            &status,
            format!(
                "Agent scopes: off (the owner's setting: off)\n  agents table (log-only, drops nothing): off\n    {why}\n"
            ),
        ),
        (
            &["isolation", "layout", "on"],
            &on,
            format!(
                "Agent scopes are on: now.\n  agents table (log-only, drops nothing): off\n    {why}\n"
            ),
        ),
    ] {
        let c = case(
            "the agents table, the brand's words",
            leak(args),
            &[],
            vec![ok(body)],
            owner_and_port,
            0,
            1,
        );
        let (out, log) = rig.binary(&c, false);
        assert_eq!(out.stdout, want, "{args:?}");
        assert_eq!(out.stderr, "", "{args:?}");
        assert_eq!(out.code, Some(0), "{args:?}");
        assert_eq!(log.len(), 1, "{args:?}");
    }
}

#[test]
fn whois() {
    let rig = Rig::new(VERB, "whois");
    let v = vec![
        // native: agent whois
        case(
            "whois",
            &["whois", "4242"],
            &[],
            vec![ok(WHOIS)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "no workspace, no cgroup",
            &["whois", "1"],
            &[],
            vec![ok(
                r#"{"ok":true,"pid":1,"who":"not an agent","cgroup":null,"identity":false}"#,
            )],
            owner_and_port,
            0,
            1,
        ),
        case(
            "an empty answer object",
            &["whois", "0001"],
            &[],
            vec![ok("{}")],
            owner_and_port,
            0,
            1,
        ),
        case(
            "an empty word before the pid is passed over",
            &["whois", "", "12"],
            &[],
            vec![ok(r#"{"pid":12,"who":"agent qa"}"#)],
            owner_and_port,
            0,
            1,
        ),
        // native: agent whois --json
        case(
            "--json",
            &["whois", "--json", "4242"],
            &[],
            vec![ok(WHOIS)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "refused",
            &["whois", "4242"],
            &[],
            vec![Reply::Answer(
                403,
                r#"{"error":{"code":"owner_only","hint":"the owner, from a terminal outside K2"}}"#
                    .into(),
            )],
            owner_and_port,
            3,
            1,
        ),
        case(
            "no such process",
            &["whois", "99999999"],
            &[],
            vec![Reply::Answer(
                404,
                r#"{"error":{"code":"no_such_pid"}}"#.into(),
            )],
            owner_and_port,
            3,
            1,
        ),
        traceback(case(
            "an answer that is not JSON",
            &["whois", "4242"],
            &[],
            vec![ok("nope")],
            owner_and_port,
            1,
            1,
        )),
        traceback(case(
            "an answer that is a string",
            &["whois", "4242"],
            &[],
            vec![ok(r#""x""#)],
            owner_and_port,
            1,
            1,
        )),
    ];
    check(&rig, v);
}

#[test]
fn in_a_session() {
    let rig = Rig::new(VERB, "iso-session");
    let cgroup = ("K2_AGENT_CGROUP", "/k2agents.slice/a.scope");
    let v = vec![
        Case {
            env: with_passport(&[("K2_HOOK_SOCK", "{sock}")]),
            ..case(
                "whois on the cell socket, with the passport",
                &["whois", "4242"],
                &[],
                vec![ok(WHOIS)],
                owner_and_port,
                0,
                1,
            )
        },
        Case {
            env: with_passport(&[("K2_HOOK_SOCK", "{sock}"), cgroup]),
            ..case(
                "an isolated session: whois",
                &["whois", "4242"],
                &[],
                vec![ok(WHOIS)],
                owner_and_port,
                0,
                1,
            )
        },
        Case {
            env: with_passport(&[("K2_HOOK_SOCK", "{sock}"), cgroup]),
            ..case(
                "an isolated session: the fence, refused",
                &["isolation", "qa", "fence"],
                &[],
                vec![Reply::Answer(403, PERMISSION_ASK.into())],
                owner_and_port,
                3,
                1,
            )
        },
        Case {
            env: with_passport(&[("K2_HOOK_SOCK", "{sock}"), cgroup]),
            ..case(
                "an isolated session: layout on asks no owner check",
                &["isolation", "layout", "on"],
                &[],
                vec![Reply::Answer(403, PRESENCE.into())],
                owner_and_port,
                3,
                1,
            )
        },
    ];
    check(&rig, v);
}

fn layout_on(name: &'static str, daemon: Vec<Reply>, vault: Vec<Reply>, code: i32) -> VCase {
    let mut c = VCase::new(name, &["isolation", "layout", "on"]);
    c.noun = VERB;
    c.code = code;
    c.daemon_requests = daemon.len();
    c.daemon = daemon;
    c.vault_requests = vault.len();
    c.vault = Some(vault);
    c
}

#[test]
fn layout_on_asks_the_owner_check_over_the_vault_socket() {
    // 0.47.0: turning agent scopes on takes no check, the
    // owner's role decides. An older server that still answers
    // vault_presence_required gets the same request again with no token,
    // and nothing is asked on the vault socket. Bite: put the
    // isolation-layout check back and the vault socket is asked.
    let rig = VRig::new();
    let applied = ok(
        r#"{"ok":true,"changed":true,"placing":true,"appliesTo":"new sessions get a scope at their next start"}"#,
    );
    let direct = layout_on("on: the role decides, no check", vec![applied.clone()], vec![], 0);
    let old_server = layout_on(
        "an older server asks: on again, no check asked",
        vec![Reply::Answer(403, PRESENCE.into()), applied.clone()],
        vec![],
        0,
    );
    let mut json = layout_on(
        "--json from an older server",
        vec![Reply::Answer(403, PRESENCE.into()), applied.clone()],
        vec![],
        0,
    );
    json.args = vec!["isolation", "layout", "on", "--json"];
    let refused_again = layout_on(
        "refused again: the second answer's line",
        vec![
            Reply::Answer(403, PRESENCE.into()),
            Reply::Answer(
                403,
                r#"{"error":{"code":"confirm_invalid","hint":"try again"}}"#.into(),
            ),
        ],
        vec![],
        3,
    );
    let mut k2_terminal = layout_on(
        "a K2 terminal asks no check",
        vec![Reply::Answer(403, PRESENCE.into())],
        vec![],
        3,
    );
    k2_terminal.env = vec![
        ("K2_HOOK_SOCK", "{sock}".to_string()),
        ("K2_HOOK_TOKEN", PASSPORT.to_string()),
    ];
    for c in [direct, old_server, json, refused_again, k2_terminal] {
        rig.check(&c);
    }
}
