//! The study and help pages the binary prints itself, from the embedded
//! files ([`crate::text`]), byte for byte what the shell CLI prints.
//!
//! Two steps. [`study`] and [`crate::text::help_form`] read only the
//! arguments: they say which page a command line is, when it is one the
//! binary may answer. [`study_page`] and [`help_page`] then check the
//! shell's environment ([`crate::offline`]): when the shell would print
//! anything else first, stop, or ask the daemon in a way the binary
//! doesn't (the permission card probe a passport makes), they give
//! `None` and the command falls through to the shell.
//!
//! A family's help in a session with `HOOK_SOCK` set runs the shell's
//! session checks first ([`session_checks`]): with a passport and a live
//! socket they pass, and the page prints.
//!
//! The daily tier of the help (`k2`, `k2 help`, `k2 --help`:
//! [`daily_page`]) is its files: send-feedback's block unless an agent's
//! server says agents may not report ([`crate::feedback_optin`]), and one
//! line while permission cards are on ([`crate::cards`]), each asked of
//! the daemon with a passport; its switch is [`DAILY_NATIVE`]. The other
//! help pages bash puts together ([`Composed`]: the same tier for `-h`
//! and `help <word with no arm>`, the deprecated tier, chat's usage) have
//! [`COMPOSED_NATIVE`]; the router's `*)` arm for a word it has no arm
//! for ([`unknown_page`]: a retired verb's line, or `Unknown command` and
//! the daily tier) has [`UNKNOWN_NATIVE`].
//!
//! `k2 study` (`cli/src/study-command.sh`): its arguments are read in
//! order, as the shell reads them. The binary answers the list (`study`,
//! `study list`), the usage (`--help` or `-h` anywhere after the errors
//! the shell reports first), the list as JSON (`study --json`, `study
//! list --json`: each topic's id and title, [`STUDY_TITLES`]), and every
//! topic with a page under `cli/text/study`, as text or `--json`. The
//! shell keeps: the topics still written in bash (`app-api`,
//! `app-errors`, `live`, no file), an unknown topic, and every error.
//!
//! With a passport, the list, the usage, the apps page (and `skins`) and
//! the cards-only `permissions` topic depend on whether permission cards
//! are on, which the shell asks the daemon once ([`crate::cards`]). Each
//! of those has a switch ([`LIST_WITH_PASSPORT`], [`APPS_WITH_PASSPORT`],
//! [`PERMISSIONS_WITH_PASSPORT`]): on, the binary asks the same way and
//! prints the shell's page for the answer; off, the shell answers. Where
//! the shell's answer for `permissions` is its error (cards off), the
//! binary prints that error itself: the shell would ask again. The same
//! goes for the captured help forms whose page bash puts through the
//! cards filter (the help of `app` and `skin`: [`CAPTURED_CARDS`]); a
//! captured form that prints chat's usage has a page for each value of
//! `_CHAT_HELP_MANAGE` ([`chat_manage`]).
//!
//! With a passport, `send-feedback`'s page is one line while an agent's
//! server says agents may not report ([`crate::feedback_optin`], its
//! switch [`crate::feedback_optin::FEEDBACK_HIDE_NATIVE`]).
//!
//! A build that serves the switch to K5 (brand k2, `cfg(k2_bridge_serve)`)
//! names the bridge's page, `k5-move`, in the list, the usage and the list
//! as JSON, as the shell does while `_k5_bridge_on` (`cli/src/k5-bridge.sh`,
//! on in the bridge release). The page itself is the shell's
//! (`cli/text/bridge/k5-move.txt`, not under `cli/text/study`), so the
//! binary hands `study k5-move` to it. Any other brand names nothing.
//!
//! With a passport, the list, the usage, the list as JSON, a second topic's
//! refusal and the cards-only topic's refusal (cards off) also name the
//! K5 Admin Agent's topic, `admin-agent`, last, while its server switch
//! reads on: the shell asks `/boot-status` once, after the cards
//! ([`crate::admin_agents`], its switch
//! [`crate::admin_agents::STUDY_NATIVE`]), and so does the binary. The
//! page itself is the shell's (`study admin-agent`).

use crate::exit::Exit;
use crate::offline::{Env, Prelude};
use crate::out::json::{self, Value};
use crate::python::{self, Python3};
use crate::text::{self, HelpForm, Variant};
use crate::{admin_agents, cards, feedback_optin, prelude, tools};
use k2_client::cli_name;
use std::borrow::Cow;
use std::path::Path;

/// What a page prints, where, and the exit after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub text: Cow<'static, str>,
    pub stderr: bool,
    pub exit: Exit,
    /// Written to stderr before `text` (the unknown command's line).
    pub lead: Option<String>,
}

/// A `k2 study` command line the binary may answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Study {
    /// `--help` or `-h`: `_study_usage_all`.
    Usage,
    /// No topic, or `list`, without `--json`: `_study_catalog_all`.
    Catalog,
    /// No topic, or `list`, with `--json`: each topic's id and title.
    CatalogJson,
    /// A topic's page (after the heartbeats aliases), as text or JSON.
    Page { topic: &'static str, json: bool },
    /// A second topic: `cmd_study`'s refusal of it, then the usage, on
    /// stderr, exit 2.
    Extra { word: &'static str },
}

/// What people call heartbeats (`cmd_study`): each is the heartbeats page.
pub const HEARTBEAT_ALIASES: &[&str] = &["routines", "routine", "reminders", "reminder", "cron"];

/// `k2 study skins` is the apps page after this line and a blank one.
pub const SKINS_LINE: &str = concat!(
    cli_name!(),
    " study skins is now ",
    cli_name!(),
    " study apps \u{2014} this page still works."
);

/// `k2 study llm-accounts` is the llm-tokens page after this line and a
/// blank one.
pub const LLM_ACCOUNTS_LINE: &str = concat!(
    cli_name!(),
    " study llm-accounts is now ",
    cli_name!(),
    " study llm-tokens \u{2014} this page still works."
);

/// The page `cards` filters (`_study_page_skins ... | _perm_lines`).
pub const CARDS_PAGE: &str = "apps";

/// The topic only shown while permission cards are on.
pub const CARDS_ONLY: &str = "permissions";

/// The topic that is one line while agents may not report
/// ([`feedback_optin::OFF_LINE`]).
pub const FEEDBACK_PAGE: &str = "send-feedback";

/// The list's line for [`CARDS_ONLY`] while cards are on, after each line
/// that starts `  design   ` (`_study_catalog_all`'s awk).
pub const CARDS_CATALOG_LINE: &str = concat!(
    "  permissions         Permission cards: ask a person to allow what ",
    k2_client::product_name!(),
    " refused you"
);

/// The usage's last line while cards are on (`_study_usage_all`).
pub const CARDS_USAGE_LINE: &str = "  permissions";

/// The bridge's page (`_study_topic_ids_all` while `_k5_bridge_on`): its
/// id, its title (`_study_title`), its line in the list (before the blank
/// line above the list's `Usage:` line, `_study_catalog_all`'s second awk)
/// and in the usage (after the cards line, `_study_usage_all`). Only in a
/// build that serves the switch to K5.
#[cfg(k2_bridge_serve)]
pub const BRIDGE_TOPIC: &str = "k5-move";
#[cfg(k2_bridge_serve)]
pub const BRIDGE_TITLE: &str = "Getting ready for the move to K5";
#[cfg(k2_bridge_serve)]
pub const BRIDGE_CATALOG_LINE: &str =
    "  k5-move             Get ready for the move to K5: what moves, what to check, what keeps working";
#[cfg(k2_bridge_serve)]
pub const BRIDGE_USAGE_LINE: &str = "  k5-move";

/// `_study_usage_all`'s bridge line after `text` (the usage, with or
/// without the cards line). Not a serving build: `text` as it is.
#[cfg(k2_bridge_serve)]
fn bridged_usage(text: Cow<'static, str>) -> Cow<'static, str> {
    format!("{text}{BRIDGE_USAGE_LINE}\n").into()
}
#[cfg(not(k2_bridge_serve))]
fn bridged_usage(text: Cow<'static, str>) -> Cow<'static, str> {
    text
}

/// `_study_catalog_all`'s second awk: [`BRIDGE_CATALOG_LINE`] before the
/// blank lines above the first line that starts `Usage: ` (none when the
/// list has no such line). Not a serving build: `text` as it is.
#[cfg(k2_bridge_serve)]
fn bridged_catalog(text: Cow<'static, str>) -> Cow<'static, str> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let Some(usage) = lines.iter().position(|l| l.starts_with("Usage: ")) else {
        return text;
    };
    let mut at = usage;
    while at > 0 && lines[at - 1] == "\n" {
        at -= 1;
    }
    let mut out = String::with_capacity(text.len() + BRIDGE_CATALOG_LINE.len() + 1);
    for (i, line) in lines.iter().enumerate() {
        if i == at {
            out.push_str(BRIDGE_CATALOG_LINE);
            out.push('\n');
        }
        out.push_str(line);
    }
    out.into()
}
#[cfg(not(k2_bridge_serve))]
fn bridged_catalog(text: Cow<'static, str>) -> Cow<'static, str> {
    text
}

/// The list as JSON with the bridge's topic last (`_study_topic_ids_all`
/// puts it after the cards-only one). Not a serving build: as it is.
#[cfg(k2_bridge_serve)]
fn bridged_json(json: String) -> String {
    let body = json
        .strip_suffix("]}\n")
        .expect("catalog_json ends its topics list with ]} and a newline");
    format!("{body},{{\"id\":\"{BRIDGE_TOPIC}\",\"title\":\"{BRIDGE_TITLE}\"}}]}}\n")
}
#[cfg(not(k2_bridge_serve))]
fn bridged_json(json: String) -> String {
    json
}

/// `_study_usage_all`'s admin-agent line after `text`, while the switch
/// reads `on` ([`admin_agents::USAGE_LINE`]).
fn admin_usage(text: Cow<'static, str>, on: bool) -> Cow<'static, str> {
    if on {
        format!("{text}{}\n", admin_agents::USAGE_LINE).into()
    } else {
        text
    }
}

/// `_study_catalog_all`'s last `echo`: [`admin_agents::CATALOG_LINE`]
/// after the whole list, while the switch reads `on`.
fn admin_catalog(text: Cow<'static, str>, on: bool) -> Cow<'static, str> {
    if on {
        format!("{text}{}\n", admin_agents::CATALOG_LINE).into()
    } else {
        text
    }
}

/// The list as JSON with the admin-agent topic last
/// (`_study_topic_ids_all` puts it after the bridge's), while the switch
/// reads `on`.
fn admin_json(json: String, on: bool) -> String {
    if !on {
        return json;
    }
    let body = json
        .strip_suffix("]}\n")
        .expect("catalog_json ends its topics list with ]} and a newline");
    format!(
        "{body},{{\"id\":\"{}\",\"title\":\"{}\"}}]}}\n",
        admin_agents::TOPIC,
        admin_agents::TITLE
    )
}

/// The usage as `_study_usage_all` prints it: the cards' line while
/// cards are `on`, the bridge's, and the admin-agent line while `admin`.
fn usage_all(on: bool, admin: bool) -> Option<Cow<'static, str>> {
    Some(admin_usage(bridged_usage(usage(on)?), admin))
}

/// With a passport, `k2 study`, `k2 study list` and `k2 study --help` ask
/// the daemon whether cards are on. True: the binary asks the same way
/// and prints the list or the usage for the answer. False: the shell
/// answers them.
pub const LIST_WITH_PASSPORT: bool = true;

/// With a passport, `k2 study apps` and `k2 study skins` (text or
/// `--json`) ask the daemon whether cards are on, for the apps page's
/// `#if-cards` lines. True: the binary asks the same way and prints the
/// page for the answer. False: the shell answers them.
pub const APPS_WITH_PASSPORT: bool = true;

/// With a passport, `k2 study permissions` asks the daemon whether cards
/// are on: on, its page (text or `--json`); off, an unknown topic. True:
/// the binary asks the same way and prints the page or the shell's error
/// for the answer. False: the shell answers it. Without a passport it is
/// always the shell's error, which the binary prints (nothing asked).
/// While the same answer says `cardTiers`, the page gains its "Two kinds
/// of card" part (`cli/text/study/_permissions-tiers.txt`), as the shell's.
pub const PERMISSIONS_WITH_PASSPORT: bool = true;

/// The captured help forms whose page goes through the permission cards
/// filter ([`Variant::CardsOn`]: most of `app`'s and `skin`'s): with a
/// passport the shell asks the daemon whether cards are on. True: the
/// binary asks the same way ([`cards::ask`]) and prints the page bash
/// printed for the answer. False: the shell answers them.
pub const CAPTURED_CARDS: bool = true;

/// The study command line in `rest` (the arguments after `study`), when
/// the binary may answer it.
pub fn study(rest: &[&str]) -> Option<Study> {
    let mut json = false;
    let mut topic = "";
    for arg in rest {
        match *arg {
            "--help" | "-h" => return Some(Study::Usage),
            "--json" => json = true,
            // An unknown flag: the shell's error.
            a if a.starts_with("--") => return None,
            // A second topic. The word lives as long as the run (one
            // refusal per process).
            a if !topic.is_empty() => {
                return Some(Study::Extra {
                    word: Box::leak(a.to_string().into_boxed_str()),
                })
            }
            a => topic = a,
        }
    }
    if topic.is_empty() || topic == "list" {
        return Some(if json {
            Study::CatalogJson
        } else {
            Study::Catalog
        });
    }
    let topic = if HEARTBEAT_ALIASES.contains(&topic) {
        "heartbeats"
    } else {
        topic
    };
    let topic = match topic {
        "skins" => "skins",
        "llm-accounts" => "llm-accounts",
        t if t.starts_with('_') => return None,
        t => text::STUDY.iter().find(|(k, _)| *k == t)?.0,
    };
    Some(Study::Page { topic, json })
}

/// `_perm_lines` with cards off: a line ending ` #if-cards` is dropped, a
/// line ending ` #if-no-cards` loses the tag, every line ends in a newline.
pub fn cards_off(text: &str) -> String {
    cards::perm_lines(text, false)
}

/// The page text of a study topic, cards `on` or off: the file, the apps
/// page through the card filter, and the two aliases with their line
/// first.
/// The permissions page's second part while the card tiers are on (the
/// shell's `_study_page_permissions_tiers`: the file's bytes after the page).
fn with_tiers(page: Cow<'static, str>, topic: &str, tiers: bool) -> Option<Cow<'static, str>> {
    if topic != CARDS_ONLY || !tiers {
        return Some(page);
    }
    Some(format!("{page}{}", text::study("_permissions-tiers")?).into())
}

/// The updates page's part only our products have: K5's feed, test
/// releases and the move from K2 to K5 (`cli/text/study/_updates-ours.txt`,
/// after the page). It is printed only by a build that offers the move
/// (brand k2: the shell always prints it, `_study_page_updates`) or takes
/// it (brand k5), and it names both products as written (`build.rs`,
/// `KEEPS_PRODUCT_NAMES`). Any other brand's page has no such part.
pub const OURS_PART: &str = "_updates-ours";

/// Whether this build prints [`OURS_PART`].
pub const OURS_SHOWN: bool = cfg!(any(k2_bridge_serve, k2_bridge_receive));

fn study_text(topic: &str, on: bool) -> Option<Cow<'static, str>> {
    Some(match topic {
        "updates" if OURS_SHOWN => format!("{}{}", text::study("updates")?, text::study(OURS_PART)?).into(),
        "skins" => format!(
            "{SKINS_LINE}\n\n{}",
            cards::perm_lines(text::study(CARDS_PAGE)?, on)
        )
        .into(),
        "llm-accounts" => format!("{LLM_ACCOUNTS_LINE}\n\n{}", text::study("llm-tokens")?).into(),
        t if t == CARDS_PAGE => cards::perm_lines(text::study(t)?, on).into(),
        t => text::study(t)?.into(),
    })
}

/// `_study_usage_all`: the usage, and the cards-only topic while cards
/// are on.
fn usage(on: bool) -> Option<Cow<'static, str>> {
    let text = text::study("_usage")?;
    Some(if on {
        format!("{text}{CARDS_USAGE_LINE}\n").into()
    } else {
        text.into()
    })
}

/// `_study_catalog_all`: the list as it is, or, while cards are on,
/// through `awk '{ print } /^  design   / { print "<line>" }'`: each line
/// with a newline after it, and [`CARDS_CATALOG_LINE`] after each line
/// that starts `  design   `.
fn catalog(on: bool) -> Option<Cow<'static, str>> {
    let text = text::study("_catalog")?;
    if !on {
        return Some(text.into());
    }
    let mut out = String::with_capacity(text.len() + CARDS_CATALOG_LINE.len() + 1);
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    for line in lines {
        out.push_str(line);
        out.push('\n');
        if line.starts_with("  design   ") {
            out.push_str(CARDS_CATALOG_LINE);
            out.push('\n');
        }
    }
    Some(out.into())
}

/// Whether a study command line depends on the cards with a passport,
/// and if so its switch.
fn cards_switch(s: Study) -> Option<bool> {
    match s {
        Study::Usage | Study::Catalog | Study::CatalogJson | Study::Extra { .. } => {
            Some(LIST_WITH_PASSPORT)
        }
        Study::Page { topic, .. } if topic == CARDS_PAGE || topic == "skins" => {
            Some(APPS_WITH_PASSPORT)
        }
        Study::Page { topic, .. } if topic == CARDS_ONLY => Some(PERMISSIONS_WITH_PASSPORT),
        Study::Page { .. } => None,
    }
}

/// `_STUDY_TOPIC_IDS` in its order, then the cards-only topic, each
/// with its `_study_title` (`cli/src/study-index.sh`; the product and
/// command names are the brand's).
pub const STUDY_TITLES: &[(&str, &str)] = &[
    ("what", concat!("What ", k2_client::product_name!(), " is")),
    ("source", "License and repo boundary"),
    ("map", "How the surface is organized"),
    ("identity", "Who you are"),
    ("send", "How to send work"),
    ("human", "Talking to your human"),
    ("people", "Four people lists"),
    ("auth", "Identity and gates"),
    ("errors", "Exit codes"),
    ("context", "Always-on context"),
    ("db", "Workspace database"),
    ("mail", "Agent email"),
    (
        "connect-boundary",
        concat!(k2_client::product_name!(), " vs Connect"),
    ),
    ("apps", "Apps"),
    ("app-deploys", "Deploying Apps"),
    ("app-move", "Moving your --cmd service to an App"),
    ("app-api", "The App API: server SDK and gateway routes"),
    (
        "app-errors",
        "App refusals: every id, its fix and who fixes it",
    ),
    (
        "live",
        "Live surfaces: what an App or a Garden widget can show live",
    ),
    ("app-heartbeats", "Heartbeats in an app"),
    ("app-tickets", "Tickets in an app"),
    (
        "app-identity",
        "An agent's name, color, picture and handle in an app",
    ),
    (
        "app-surfaces",
        "Room members, and an App's own self and usage",
    ),
    (
        "app-resources",
        "Disk and memory, the disk guard, clean and trends",
    ),
    (
        "app-runtime",
        concat!(
            k2_client::product_name!(),
            " updates and your App: the re-host"
        ),
    ),
    ("app-handover", "Handing an App to another agent"),
    ("app-push", "Notifications to a custom App's own phone app"),
    ("app-pairing", "Pairing a custom App's own phone app by QR"),
    (
        "auth-pages",
        concat!(
            "Your own sign-in pages: passwords straight to ",
            k2_client::product_name!()
        ),
    ),
    (
        "app-profile",
        "A person's own profile, picture and sessions in an App",
    ),
    (
        "app-account-deletion",
        "A person deletes their own App account: store rules, modes, what stays",
    ),
    (
        "app-transfers",
        "Big files that survive the app in the background",
    ),
    (
        "app-transfers-http",
        "Resumable uploads over plain HTTP: every field, refusal and curl",
    ),
    (
        "app-rest",
        concat!(
            "supabase-js against your App's ",
            k2_client::product_name!(),
            " doors: /rest/v1, /auth/v1, the shim"
        ),
    ),
    (
        "app-storage",
        "Supabase-compatible file storage: buckets, policies, signed URLs, import",
    ),
    ("app-chat", "Chat, voice and calls in your App"),
    (
        "app-recording",
        "Recording in an App's calls: consent, required, server reads, the lock",
    ),
    (
        "chat-voice",
        "Voice rooms and channels in your App: the setup",
    ),
    ("chat-voice-rooms", "Rooms and channels in your App Space"),
    ("voice-rooms", "Voice rooms on this server (preview)"),
    (
        "tauri",
        concat!(
            "The ",
            k2_client::product_name!(),
            " side of a Tauri app, end to end"
        ),
    ),
    ("tauri-voice", "Calls inside a Tauri app's window"),
    ("skins", "Apps"),
    ("feedback-loop", "Changing this box"),
    ("ticket-brief", "Ticket HTML brief"),
    ("zen", "Zen Gardens"),
    ("sidecars", "Sidecars"),
    ("sessions", "Sessions in this workspace"),
    ("llm-tokens", "LLM tokens"),
    ("llm-accounts", "LLM tokens"),
    ("publish-framing", "Who may frame your App"),
    (
        "publish-visibility",
        "Private, PIN or public: who may open your site",
    ),
    ("publish-dev", "Host a dev server with hot reload"),
    ("compute", "Compute nodes"),
    ("compute-shared", "Shared compute nodes"),
    (
        "ci",
        concat!("CI on ", k2_client::product_name!(), " Compute"),
    ),
    (
        "ci-release",
        concat!(
            "Signed release builds on ",
            k2_client::product_name!(),
            " Compute"
        ),
    ),
    ("ci-stats", "CI stats, monitors and the [ci] run message"),
    (
        "provenance",
        "Build statements: what a node signs about a build, and how to check one",
    ),
    ("vault", "Secrets (the vault)"),
    ("notifications", "Thread posts and phone pushes"),
    ("data-sources", "Data sources and triggers"),
    (
        "projects",
        concat!(
            k2_client::product_name!(),
            " projects and who may change them"
        ),
    ),
    ("hooks", "Custom agents: Thread and lifecycle hooks"),
    ("agent-hire", "Hiring agents through the v1 API"),
    ("garden-data", "Garden data: a widget's keyspace and grants"),
    ("garden-access", "Garden access: who may edit a Garden"),
    ("garden-changes", "What changed for Gardens in 0.46.3"),
    ("changes", "Git changes: review, stage, discard, commit"),
    (
        "docs",
        "Live docs: edit Markdown, code and text with people and agents",
    ),
    ("sim", "The mobile device: tree first, act, read the diff"),
    ("design", "Design notes: what a Design tab sends you"),
    ("db-upgrade", "Moving a database to a newer Postgres"),
    (
        "app-databases",
        "An App's database: what reaches what, and connecting one",
    ),
    (
        "supabase-compat",
        "Supabase-style RLS and auth.* on an App's database",
    ),
    (
        "app-cron",
        "App cron: scheduled calls to an App's own routes",
    ),
    ("jobs", "Scheduled jobs the daemon runs"),
    (
        "heartbeats",
        "Heartbeats and one-time reminders (routines, cron)",
    ),
    (
        "mail-watch",
        "Hear that mail arrived: VIPs, the digest, what's safe",
    ),
    (
        "mail-reader",
        "The mail reader: people open inboxes; agents can't; every access logged",
    ),
    ("folder-trust", "Who may start AI tools in a folder"),
    (
        "isolation",
        "Agent isolation: each agent's own cgroup, passports, the folder fence",
    ),
    (
        "email-notifications",
        "One-way email from senders no agent can read",
    ),
    ("box-move", "Moving a box: the vault and the tunnel token"),
    (
        "server-move",
        "Moving a headless Linux server in place: the files, the checks, the backup, going back",
    ),
    (
        "board",
        concat!(
            "The Board Garden: ",
            k2_client::cli_name!(),
            " board, grants, the rules"
        ),
    ),
    (
        "chat-refresh",
        concat!(
            "Refreshing your own chat: ",
            k2_client::cli_name!(),
            " agent refresh, the note, what carries on"
        ),
    ),
    (
        "desktop",
        "Remote desktop: this computer's screen in a Desktop tab (people only)",
    ),
    (
        "send-feedback",
        concat!(
            "Telling ",
            k2_client::product_name!(),
            "'s makers about ",
            k2_client::product_name!(),
            ": ",
            k2_client::cli_name!(),
            " send-feedback, what is sent, agents' limits"
        ),
    ),
    (
        "organization",
        "The Org Chart: orgs, heads and the daily bulletin",
    ),
    (
        "agent-templates",
        "Agent templates: hire a type, save your own, upgrade",
    ),
    ("suite-apps", "One-click suite Apps (Hearth, Meet)"),
    ("postal", "Postal: friends on other machines (Beta)"),
    (
        "compliance",
        "The SOC 2 readiness report card: pass, gap, unknown and the evidence",
    ),
    ("phone-approvals", "Turning an agent's permissions ON from a phone"),
    (
        "sudo",
        "Root for agents: plain sudo, installs, cards and the fence",
    ),
    (
        "updates",
        concat!(
            "How ",
            k2_client::product_name!(),
            " updates: the app, a server, by hand"
        ),
    ),
    (
        "permissions",
        concat!(
            "Permission cards: ask a person to allow what ",
            k2_client::product_name!(),
            " refused you"
        ),
    ),
];

/// `study --json` (and `study list --json`): every topic of
/// `_study_topic_ids_all` (the cards-only one while cards are `on`) with
/// its title, as the shell's `python3` prints them:
/// `json.dumps({"topics": [{"id": …, "title": …}, …]},
/// separators=(",", ":"))`.
pub fn catalog_json(on: bool) -> String {
    let topics = STUDY_TITLES
        .iter()
        .filter(|(id, _)| on || *id != CARDS_ONLY)
        .map(|(id, title)| {
            Value::Object(vec![
                ("id".into(), Value::Str((*id).into())),
                ("title".into(), Value::Str((*title).into())),
            ])
        })
        .collect();
    let value = Value::Object(vec![("topics".into(), Value::Array(topics))]);
    let options = json::Options {
        compact: true,
        ..json::Options::default()
    };
    let mut out = json::to_string(&value, &options).expect("a str holds no lone surrogate");
    out.push('\n');
    out
}

/// `--json` for a page: the shell pipes the page through
/// `python3 -c '...json.dumps({"id": sys.argv[1], "body": body},
/// separators=(",", ":"))'`, where `body` is the page as Python's text
/// stdin reads it (`\r\n` and `\r` read as `\n`) with one trailing newline
/// taken off.
pub fn study_json(topic: &str, page: &str) -> String {
    study_json_as(topic, page, cards::Decode::Lossy)
}

/// [`study_json`] for the way Python reads its stdin: under Latin-1 each
/// byte of the page is a character of its own, which `json.dumps`
/// escapes one by one.
pub fn study_json_as(topic: &str, page: &str, read: cards::Decode) -> String {
    let held;
    let page = if read == cards::Decode::Latin1 {
        held = crate::pylocale::latin1(page.as_bytes());
        held.as_str()
    } else {
        page
    };
    let mut body = page.replace("\r\n", "\n").replace('\r', "\n");
    if body.ends_with('\n') {
        body.pop();
    }
    let value = Value::Object(vec![
        ("id".into(), Value::Str(topic.into())),
        ("body".into(), Value::Str(body.into())),
    ]);
    let options = json::Options {
        compact: true,
        ..json::Options::default()
    };
    let mut out = json::to_string(&value, &options).expect("a str holds no lone surrogate");
    out.push('\n');
    out
}

/// Whether the binary prints `page`'s `--json` itself ([`json_read`]).
pub fn native_json(env: &Env, page: &str) -> bool {
    matches!(json_read(env, page), Ok(Some(_)))
}

/// How the shell's `python3` reads `page` for `--json`: `Some` the way
/// the binary prints it then, `None` the shell's, `Err` an encoding the
/// binary doesn't have (refused, [`refused_page`]). Where the shell has a
/// `python3`, by [`crate::pylocale`]: a `PYTHON*` setting the binary
/// doesn't follow is the shell's; an ASCII page reads the same in UTF-8
/// and Latin-1. Where it has none, by [`python::NATIVE_WITHOUT_PYTHON3`]
/// (no Python reads it, so neither its settings nor the locale count).
pub fn json_read(env: &Env, page: &str) -> Result<Option<cards::Decode>, String> {
    match python::in_env(env) {
        Python3::Present => {}
        Python3::Missing if python::NATIVE_WITHOUT_PYTHON3 => {
            return Ok(Some(cards::Decode::Lossy))
        }
        Python3::Missing | Python3::Unknown => return Ok(None),
    }
    match cards::decode(env) {
        Ok(d) if page.is_ascii() => Ok(Some(match d {
            cards::Decode::Latin1 => cards::Decode::Lossy,
            d => d,
        })),
        Ok(d) => Ok(Some(d)),
        Err(cards::Unread::Python) => Ok(None),
        Err(cards::Unread::Codec(name)) => Err(name),
    }
}

/// [`crate::pylocale::refusal`] as a page.
fn refused_page(name: &str) -> Page {
    Page {
        text: format!("{}\n", crate::pylocale::refusal_line(name)).into(),
        stderr: true,
        exit: Exit::Usage,
        lead: None,
    }
}

/// [`json_read`] for the study page: `Err` how it ends instead (`None`
/// the shell's).
fn json_check(env: &Env, page: &str) -> Result<cards::Decode, Option<Page>> {
    match json_read(env, page) {
        Ok(Some(d)) => Ok(d),
        Ok(None) => Err(None),
        Err(name) => Err(Some(refused_page(&name))),
    }
}

/// `_study_page send-feedback` while hidden: [`feedback_optin::OFF_LINE`].
fn off_page() -> Cow<'static, str> {
    format!("{}\n", feedback_optin::OFF_LINE).into()
}

/// The study page, or `None` when the shell answers. `would_refuse`:
/// the passport rule's count, for the probe's request.
pub fn study_page(
    s: Study,
    p: &Prelude,
    env: &Env,
    would_refuse: impl Fn() -> bool,
) -> Option<Page> {
    // `send-feedback` with a passport: the shell's `_sf_agents_off_here`.
    let hidden = match s {
        Study::Page { topic, json } if topic == FEEDBACK_PAGE && p.passport => {
            if !feedback_optin::FEEDBACK_HIDE_NATIVE {
                return None;
            }
            if json {
                for page in [study_text(topic, false)?, off_page()] {
                    if let Err(end) = json_check(env, &page) {
                        return end;
                    }
                }
            }
            feedback_optin::hidden(feedback_optin::ask(env, p, &would_refuse)?)
        }
        _ => false,
    };
    // The list as JSON: its python3 must read the titles as here.
    if s == Study::CatalogJson {
        if let Err(end) = json_check(env, &admin_json(bridged_json(catalog_json(true)), true)) {
            return end;
        }
    }
    let cards_only = matches!(s, Study::Page { topic, .. } if topic == CARDS_ONLY);
    // The forms whose page the shell builds with `_study_topic_ids_all`,
    // `_study_usage_all` or `_study_catalog_all` (the cards-only topic's
    // only when its refusal prints the usage): with a passport they ask
    // whether the admin agents' switch reads on, after the cards.
    let admin_form = cards_only
        || matches!(
            s,
            Study::Usage | Study::Catalog | Study::CatalogJson | Study::Extra { .. }
        );
    let mut admin_ask = None;
    let mut tiers = false;
    let on = match cards_switch(s) {
        None => false,
        // No passport: cards are off and nothing is asked; the cards-only
        // topic is then unknown (the refusal below).
        Some(_) if !p.passport => false,
        Some(false) => return None,
        Some(true) => {
            // What python3 will read must be known to read as here before
            // anything is sent: both ways the answer may go.
            if let Study::Page { topic, json: true } = s {
                for on in [false, true] {
                    if let Err(end) = json_check(env, &study_text(topic, on)?) {
                        return end;
                    }
                }
            }
            let cards_ask = cards::ask(env, p, &would_refuse)?;
            // Decided before the cards' request goes out, as that one is.
            if admin_form {
                if !admin_agents::STUDY_NATIVE {
                    return None;
                }
                admin_ask = Some(admin_agents::ask(env, p, &would_refuse)?);
            }
            let (on, t) = cards::on_tiers(cards_ask);
            tiers = t;
            on
        }
    };
    // Asked after the cards, and only where the shell's page asks it: not
    // for the cards-only topic's page (cards on).
    let admin = match admin_ask {
        Some(ask) if !(cards_only && on) => admin_agents::listed(ask),
        _ => false,
    };
    if cards_only && !on {
        // `cmd_study`'s refusal; its usage asks nothing more (the answer
        // is kept).
        return Some(Page {
            text: format!(
                "Error: unknown study topic '{CARDS_ONLY}'\n{}",
                usage_all(false, admin)?
            )
            .into(),
            stderr: true,
            exit: Exit::Usage,
            lead: None,
        });
    }
    if let Study::Extra { word } = s {
        return Some(Page {
            text: format!("Error: unexpected extra argument '{word}'\n{}", usage_all(on, admin)?).into(),
            stderr: true,
            exit: Exit::Usage,
            lead: None,
        });
    }
    let text: Cow<'static, str> = match s {
        Study::Usage => usage_all(on, admin)?,
        Study::Extra { .. } => unreachable!("printed above"),
        Study::Catalog => admin_catalog(bridged_catalog(catalog(on)?), admin),
        Study::CatalogJson => admin_json(bridged_json(catalog_json(on)), admin).into(),
        Study::Page { json: false, .. } if hidden => off_page(),
        Study::Page { topic, json: false } => with_tiers(study_text(topic, on)?, topic, tiers)?,
        Study::Page { topic, json: true } => {
            let page = if hidden {
                off_page()
            } else {
                with_tiers(study_text(topic, on)?, topic, tiers)?
            };
            let read = match json_check(env, &page) {
                Ok(d) => d,
                Err(end) => return end,
            };
            study_json_as(topic, &page, read).into()
        }
    };
    Some(Page {
        text,
        stderr: false,
        exit: Exit::Ok,
        lead: None,
    })
}

/// Whether a help form's first word is an open tool (`help`, `--help`,
/// `-h`, `help-advanced`, `help-internal`): the shell's session checks
/// pass it with `HOOK_SOCK` set. A family's own help may not be: its
/// tool may be an `id` tool ([`session_checks`]).
pub fn open_tool(form: &HelpForm) -> bool {
    open_words(form.argv)
}

/// [`open_tool`] for a command line's words.
pub fn open_words(argv: &[&str]) -> bool {
    argv.first()
        .is_some_and(|w| HELP_FIRST.contains(w) || w.starts_with("help-"))
}

/// Lines on stderr, then exit 3: how a session check stops a command.
fn refused(lines: &[String]) -> Page {
    let mut text = String::new();
    for l in lines {
        text.push_str(l);
        text.push('\n');
    }
    Page {
        text: text.into(),
        stderr: true,
        exit: Exit::Refused,
        lead: None,
    }
}

/// The shell router's session checks for `argv` in a session with
/// `HOOK_SOCK` set, before the verb runs (`cli/src/router.sh`, the start;
/// the tool table is [`crate::tools`]):
///
/// 1. `_cli_check_session_passport "$1"`: when the first word alone is an
///    `id` tool, a shared Codex server in the process's ancestry (the
///    shell looks only when a `CODEX_*` variable is set; with one set,
///    this gives `None`: the shell's check), then a passport whose socket
///    is gone: one probe asks the daemon whether it still knows the
///    passport, and a refusal is [`prelude::stale_passport_lines`].
/// 2. `_cli_apply_auth_for_verb "$1" "$2"`: when the first two words are
///    an `id` tool and there is no passport,
///    [`prelude::require_passport_lines`].
///
/// `Some(None)`: both pass, and nothing was printed. `Some(Some(page))`:
/// a check stops the command with that page. `None`: the shell's. The
/// probe goes out only when the port is a plain port number, the host an
/// IPv4 address and the passport plain ASCII ([`crate::cards::plain_port`],
/// [`crate::cards::plain`]); otherwise this gives `None`.
pub fn session_checks(
    argv: &[&str],
    p: &Prelude,
    env: &Env,
    would_refuse: impl FnOnce() -> bool,
) -> Option<Option<Page>> {
    let verb = argv.first().copied().unwrap_or("help");
    let sub = argv.get(1).copied().unwrap_or("");
    if tools::is_id(tools::tool_id(verb, "")) {
        if env.any_named("CODEX_") {
            return None;
        }
        let sock = env.first(k2_client::env_names::HOOK_SOCK)?;
        if p.passport && !crate::transport::client::is_socket(Path::new(sock)) {
            // The gate passed, so the shell has a port: the probe is sent
            // to it, here only when it is plainly the same request.
            let settings = cards::shell_settings(env, Path::new("/"))?;
            let port = cards::plain_port(settings.port_text.as_deref()?)?;
            settings.host.parse::<std::net::Ipv4Addr>().ok()?;
            let mut client = settings.client_on(port, would_refuse());
            if !client.passport().is_some_and(|t| cards::plain(t.as_str())) {
                return None;
            }
            if client.passport_rejected() {
                let lines = prelude::stale_passport_lines(sock.to_str()?);
                return Some(Some(refused(&lines)));
            }
        }
    }
    let tool = tools::tool_id(verb, sub);
    if tools::is_id(tool) && !p.passport {
        return Some(Some(refused(&prelude::require_passport_lines(tool))));
    }
    Some(None)
}

/// The help page, or `None` when the shell answers: the connection gate
/// needs a port and a token for help, and a family's help with
/// `HOOK_SOCK` set runs the session checks first ([`session_checks`]),
/// which may stop it with their own lines instead. A captured form with
/// a [`Variant`] prints the page for its switch: the permission cards
/// answer, asked as the shell asks ([`cards::ask`], [`CAPTURED_CARDS`]),
/// or chat's manage setting ([`chat_manage`]). A `zen` form runs the
/// router arm's Garden changes hint first, after the session checks, as
/// the shell's router does ([`Variant::GardenHint`]). A line its family
/// answers ([`Variant::Family`]) is the family's, gates and all.
pub fn help_page(
    form: &'static HelpForm,
    p: &Prelude,
    env: &Env,
    would_refuse: impl Fn() -> bool,
) -> Option<Page> {
    if form.variant == Some(Variant::Family) {
        return family_page(form);
    }
    if !(p.port && p.token) {
        return None;
    }
    if p.hook_sock && !open_tool(form) {
        if let Some(stop) = session_checks(form.argv, p, env, &would_refuse)? {
            return Some(stop);
        }
    }
    if let Some(n) = form.captured {
        let n = match form.variant {
            None => n,
            Some(Variant::CardsOn(on)) => {
                if !CAPTURED_CARDS {
                    return None;
                }
                if cards::on(cards::ask(env, p, &would_refuse)?) {
                    on
                } else {
                    n
                }
            }
            Some(Variant::NoManage(other)) if !chat_manage(env) => other,
            Some(Variant::NoManage(_)) => n,
            Some(Variant::GardenHint) => {
                let words = form.argv.get(1..).unwrap_or_default();
                if crate::families::zen::changes_hint_in(env, words).is_err() {
                    // The shell's `echo` failed under `set -e`: exit 1,
                    // nothing more.
                    return Some(Page {
                        text: "".into(),
                        stderr: false,
                        exit: Exit::Error,
                        lead: None,
                    });
                }
                n
            }
            Some(Variant::Family) => return family_page(form),
        };
        let c = text::CAPTURED.get(n)?;
        let exit = Exit::ALL
            .into_iter()
            .find(|e| e.code() == i32::from(c.code))?;
        return Some(captured_page(c, exit));
    }
    let exit = Exit::ALL
        .into_iter()
        .find(|e| e.code() == i32::from(form.code))?;
    Some(Page {
        text: text::page(form.page)?.into(),
        stderr: form.stderr,
        exit,
        lead: None,
    })
}

/// A [`Variant::Family`] form: its family's code runs the line, exactly
/// as it runs any other line of the family (its gates, its probes, its
/// output and exit), and the page is empty with the family's exit.
/// `None` where the family hands it to the shell, before anything is
/// printed or sent.
fn family_page(form: &HelpForm) -> Option<Page> {
    let args: Vec<std::ffi::OsString> = form.argv.iter().map(Into::into).collect();
    let found = crate::route::find(crate::route::TABLE, &args);
    let noun = found
        .noun
        .filter(|_| found.owner == crate::route::Owner::Native)?;
    let exit = (noun.run)(&args)?;
    Some(Page {
        text: "".into(),
        stderr: false,
        exit,
        lead: None,
    })
}

/// A captured form's page: what the shell printed ([`text::render`]),
/// stdout and stderr each on its own stream, stderr first.
fn captured_page(c: &text::Captured, exit: Exit) -> Page {
    let (out, err) = (text::render(c.out), text::render(c.err));
    if out.is_empty() && !err.is_empty() {
        return Page {
            text: err.into(),
            stderr: true,
            exit,
            lead: None,
        };
    }
    Page {
        text: out.into(),
        stderr: false,
        exit,
        lead: (!err.is_empty()).then_some(err),
    }
}

/// The command lines that print the daily tier of `k2 help`
/// (`cmd_help_v2_daily`, `cli/src/help.sh`), the first thing anyone
/// types: `k2` alone, `k2 help` and `k2 --help`. `tests/cli/help_native.sh`
/// proves from bash's own trace that bash does nothing else for them
/// but the feedback probe and the cards probe. `-h`, an empty word and
/// `help <word>` for a word `cmd_help` has no arm for print the same
/// tier: [`Composed::Daily`].
pub const DAILY_FORMS: &[&[&str]] = &[&[], &["help"], &["--help"]];

/// The daily tier for [`DAILY_FORMS`]. True: the binary asks the daemon
/// whether agents may report ([`crate::feedback_optin`]) and whether
/// permission cards are on ([`crate::cards`]) as the shell does, and
/// prints the tier for the answers. False: the shell answers them.
pub const DAILY_NATIVE: bool = true;

/// The daily tier's line while permission cards are on, between
/// `_daily.txt` and `_daily-end.txt` (`cmd_help_v2_daily`'s `echo`).
pub const CARDS_HELP_LINE: &str = concat!(
    "  permission request <action> --why \"\u{2026}\"   Ask a person to allow what ",
    k2_client::product_name!(),
    " refused you (",
    cli_name!(),
    " study permissions)"
);

/// Whether `args` (the words after the program's name) is one of
/// [`DAILY_FORMS`].
pub fn daily(args: &[&str]) -> bool {
    DAILY_FORMS.contains(&args)
}

/// `cmd_help_v2_daily`: `_daily.txt`, `_daily-feedback.txt` unless
/// send-feedback is `hidden`, [`CARDS_HELP_LINE`] while cards are `on`,
/// then `_daily-end.txt`.
pub fn daily_text(on: bool, hidden: bool) -> Option<String> {
    let (head, block, end) = (
        text::help("_daily")?,
        text::help("_daily-feedback")?,
        text::help("_daily-end")?,
    );
    let mut out =
        String::with_capacity(head.len() + block.len() + CARDS_HELP_LINE.len() + 1 + end.len());
    out.push_str(head);
    if !hidden {
        out.push_str(block);
    }
    if on {
        out.push_str(CARDS_HELP_LINE);
        out.push('\n');
    }
    out.push_str(end);
    Some(out)
}

/// The daily tier for the shell's two questions, as `cmd_help_v2_daily` asks them:
/// whether send-feedback is hidden (`_sf_agents_off_here`), then whether
/// permission cards are on (`_permission_cli_enabled`). With no passport
/// neither asks anything: shown, and off. With one, the binary asks the
/// same way ([`feedback_optin::ask`], [`cards::ask`]), each on its own
/// connection as the shell's two curls are, or gives `None` (the shell
/// answers) where it can't be sure to, before anything is sent.
pub fn daily_tier(p: &Prelude, env: &Env, would_refuse: impl Fn() -> bool) -> Option<String> {
    if p.passport && !feedback_optin::FEEDBACK_HIDE_NATIVE {
        return None;
    }
    let feedback = feedback_optin::ask(env, p, &would_refuse)?;
    let cards = cards::ask(env, p, &would_refuse)?;
    let hidden = feedback_optin::hidden(feedback);
    daily_text(cards::on(cards), hidden)
}

/// The daily tier, or `None` when the shell answers. The connection gate
/// needs a port and a token for help. Its tool, `help`, is an open one,
/// so the session checks pass it ([`open_tool`]). Then the shell's two
/// questions ([`daily_tier`]).
pub fn daily_page(p: &Prelude, env: &Env, would_refuse: impl Fn() -> bool) -> Option<Page> {
    if !DAILY_NATIVE || !(p.port && p.token) {
        return None;
    }
    Some(Page {
        text: daily_tier(p, env, would_refuse)?.into(),
        stderr: false,
        exit: Exit::Ok,
        lead: None,
    })
}

/// The words the router sends to `cmd_help` (`help|--help|-h)`).
pub const HELP_FIRST: &[&str] = &["help", "--help", "-h"];

/// The words `cmd_help` (`cli/src/wiki.sh`) has an arm for, in its order,
/// but `''` and `*`, which print the daily tier. `help <word>` for any
/// other word prints the daily tier too.
pub const HELP_WORDS: &[&str] = &[
    "-a",
    "--advanced",
    "advanced",
    "--internal",
    "internal",
    "msg",
    "thread",
    "browser",
    "whoami",
    "setup",
    "talk",
    "read",
    "inbox",
    "agent",
    "preset",
    "sidecar",
    "compute",
    "ci",
    "changes",
    "sim",
    "hostchat",
    "chat",
    "sources",
    "source",
    "llm",
    "usage",
    "vault",
    "job",
    "jobs",
    "feedback",
    "tickets",
    "mail",
    "calendar",
    "cal",
    "db",
    "store",
    "board",
    "dns",
    "domain",
    "cert",
    "project",
    "workspace",
    "skills",
    "settings",
    "heartbeat",
    "wiki",
    "zen",
    "publish",
    "connect",
    "users",
    "remote",
    "remote-session",
    "study",
    "explain",
    "capabilities",
    "compliance",
    "deprecated",
    "--deprecated",
];

/// A help page bash puts together from pieces, besides [`DAILY_FORMS`]
/// (`tests/cli/help_native.sh` proves each from bash's trace).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Composed {
    /// `-h`, an empty word, and `help`, `--help` or `-h` with one word
    /// `cmd_help` has no arm for (an empty one too): the daily tier, as
    /// [`daily_page`] prints it.
    Daily,
    /// `help`, `--help` or `-h` with `deprecated` or `--deprecated`, and
    /// `help-deprecated` (`cmd_help_deprecated`): `_deprecated.txt`, the
    /// retired verbs' map ([`crate::retired::map`]), `_deprecated-end.txt`.
    Deprecated,
    /// `chat`, `chat --help`, `chat -h`, `chat help`, and `help`, `--help`
    /// or `-h` with `chat` (`_chat_usage`): `chat/_head.txt`,
    /// `chat/_manage.txt` unless `_CHAT_HELP_MANAGE` is set to something
    /// other than `1`, `chat/_end.txt`. `chat` is an `id` tool: with
    /// `HOOK_SOCK` set its own forms run the session checks first.
    Chat,
}

/// The pages of [`Composed`]. True: the binary prints them as bash puts
/// them together. False: the shell answers them.
pub const COMPOSED_NATIVE: bool = true;

/// The setting `_chat_usage` reads: `${_CHAT_HELP_MANAGE:-1}` is `1` for
/// the manage piece.
pub const CHAT_MANAGE: &str = "_CHAT_HELP_MANAGE";

/// The composed page `args` (the words after the program's name) is.
pub fn composed(args: &[&str]) -> Option<Composed> {
    match args {
        ["-h"] | [""] => Some(Composed::Daily),
        ["help-deprecated"] => Some(Composed::Deprecated),
        ["chat"] | ["chat", "--help" | "-h" | "help"] => Some(Composed::Chat),
        [first, word] if HELP_FIRST.contains(first) => match *word {
            "deprecated" | "--deprecated" => Some(Composed::Deprecated),
            "chat" => Some(Composed::Chat),
            w if HELP_WORDS.contains(&w) => None,
            _ => Some(Composed::Daily),
        },
        _ => None,
    }
}

/// `cmd_help_deprecated`: the deprecated tier.
pub fn deprecated_text() -> Option<String> {
    let (head, end) = (text::help("_deprecated")?, text::help("_deprecated-end")?);
    Some(format!("{head}{}{end}", crate::retired::map()))
}

/// Whether `_chat_usage` prints its manage piece in `env`:
/// `${_CHAT_HELP_MANAGE:-1}` is `1`.
pub fn chat_manage(env: &Env) -> bool {
    env.get(CHAT_MANAGE)
        .is_none_or(|v| v.is_empty() || v == "1")
}

/// `_chat_usage` in `env`.
pub fn chat_text(env: &Env) -> Option<String> {
    let mut out = text::help("chat/_head")?.to_string();
    if chat_manage(env) {
        out.push_str(text::help("chat/_manage")?);
    }
    out.push_str(text::help("chat/_end")?);
    Some(out)
}

/// A [`Composed`] page for `argv`, or `None` when the shell answers. The
/// connection gate needs a port and a token (the shell skips it for some
/// of chat's forms; the binary hands those over). The daily tier asks
/// as [`daily_page`] does ([`daily_tier`]).
pub fn composed_page(
    c: Composed,
    argv: &[&str],
    p: &Prelude,
    env: &Env,
    would_refuse: impl Fn() -> bool,
) -> Option<Page> {
    if !COMPOSED_NATIVE || !(p.port && p.token) {
        return None;
    }
    let text = match c {
        Composed::Daily => daily_tier(p, env, would_refuse)?,
        Composed::Deprecated => deprecated_text()?,
        Composed::Chat => {
            if p.hook_sock && !open_words(argv) {
                if let Some(stop) = session_checks(argv, p, env, would_refuse)? {
                    return Some(stop);
                }
            }
            chat_text(env)?
        }
    };
    Some(Page {
        text: text.into(),
        stderr: false,
        exit: Exit::Ok,
        lead: None,
    })
}

/// The unknown command (the router's `*)` arm): when the binary prints
/// it itself. True: a word the router has no arm for is a retired verb's
/// line, or `Unknown command: <word>` and the daily tier, as
/// [`unknown_page`] says. False: the shell answers it.
pub const UNKNOWN_NATIVE: bool = true;

/// The router's `*)` arm for `argv`, whose first word has no arm
/// ([`crate::route::TABLE`]), or `None` when the shell answers:
///
/// ```text
/// _retired_verb_exit "$1 ${2:-}"
/// _retired_verb_exit "$1"
/// echo "Unknown command: $1" >&2
/// cmd_help
/// exit 1
/// ```
///
/// A retired verb ([`crate::retired`]) is its one line on stderr, exit 1.
/// Any other word is its line on stderr, then the daily tier (asked as
/// [`daily_page`] asks it: [`daily_tier`]), exit 1. The connection gate needs a
/// port and a token (and with a token the virtual desktop's guard
/// passes). With `HOOK_SOCK` set, a word whose tool is an `id` tool (the
/// tool table names a few words the router has no arm for) runs the
/// session checks first: those go to the shell.
pub fn unknown_page(
    argv: &[&str],
    p: &Prelude,
    env: &Env,
    would_refuse: impl Fn() -> bool,
) -> Option<Page> {
    let (verb, sub) = (*argv.first()?, argv.get(1).copied().unwrap_or(""));
    if !UNKNOWN_NATIVE || verb.is_empty() || !(p.port && p.token) {
        return None;
    }
    if p.hook_sock
        && (tools::is_id(tools::tool_id(verb, "")) || tools::is_id(tools::tool_id(verb, sub)))
    {
        return None;
    }
    if let Some((key, new)) = crate::retired::lookup(verb, sub) {
        return Some(Page {
            text: crate::retired::line(&key, new).into(),
            stderr: true,
            exit: Exit::Error,
            lead: None,
        });
    }
    Some(Page {
        text: daily_tier(p, env, would_refuse)?.into(),
        stderr: false,
        exit: Exit::Error,
        lead: Some(format!("Unknown command: {verb}\n")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// `Env::of`; off Unix a Unix-style `HOME` is also given as
    /// `USERPROFILE` on a drive, since only an absolute Windows path is a
    /// user home there (the K2 home is k2-client's, `offline::shell_k2_home`).
    fn env_of(pairs: &[(&str, &str)]) -> Env {
        let mut all: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        if cfg!(windows) {
            for (k, v) in pairs {
                if *k == "HOME" && v.starts_with('/') {
                    all.push(("USERPROFILE".into(), format!("C:{}", v.replace('/', "\\"))));
                }
            }
        }
        let refs: Vec<(&str, &str)> = all.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        Env::of(&refs)
    }

    /// `cli/src/<file>` as this brand's copy of the shell says it.
    fn src(file: &str) -> String {
        crate::shell_words::part(file)
    }

    /// `line` as this brand's copy of the shell spells it ([`src`]): its
    /// own words since 0.47.0, so the line itself.
    fn as_the_shell_spells(line: &str) -> String {
        line.to_string()
    }

    fn page(topic: &'static str, json: bool) -> Option<Study> {
        Some(Study::Page { topic, json })
    }

    /// [`STUDY_TITLES`] is `_STUDY_TOPIC_IDS` in its order, then
    /// `permissions`, each with `_study_title`'s line (the names the
    /// brand's: a `K2_BRAND_DIR=brand/xy` build says `xy` and `Globex Desk`).
    /// The bridge's lines are the shell's (`cli/src/k5-bridge.sh` on,
    /// `cli/src/study-index.sh`), and each form gets its one line in the
    /// shell's place: the list before the blank line above `Usage:`, the
    /// usage last, the JSON last.
    #[cfg(k2_bridge_serve)]
    #[test]
    fn a_serving_build_names_the_bridge_page_as_the_shell_does() {
        assert!(src("k5-bridge.sh").contains("\n_K5_BRIDGE_NOTICES_DEFAULT=1\n"), "the shell's page is on");
        let index = src("study-index.sh");
        for line in [
            format!("        {BRIDGE_TOPIC}) echo \"{BRIDGE_TITLE}\" ;;\n"),
            format!("        {BRIDGE_TOPIC}) _study_page_k5_move ;;\n"),
            format!("    if _k5_bridge_on; then ids=\"$ids {BRIDGE_TOPIC}\"; fi\n"),
            format!("    if _k5_bridge_on; then\n        echo \"{BRIDGE_USAGE_LINE}\"\n    fi\n"),
            format!("                 /^Usage: / && !done {{ print \"{BRIDGE_CATALOG_LINE}\"; done = 1 }}\n"),
        ] {
            assert!(index.contains(&line), "no {line:?} in study-index.sh");
        }
        for on in [false, true] {
            let base = catalog(on).unwrap();
            let tail = "\nUsage: ";
            let at = base.find(tail).expect("the list has its Usage: line after a blank line");
            assert_eq!(&base[at - 1..at], "\n", "a blank line above Usage:");
            let want = format!("{}{BRIDGE_CATALOG_LINE}\n{}", &base[..at], &base[at..]);
            assert_eq!(bridged_catalog(base.clone()).as_ref(), want);
            assert_eq!(want.matches(BRIDGE_TOPIC).count(), 1);
            let u = usage(on).unwrap();
            assert_eq!(bridged_usage(u.clone()).as_ref(), format!("{u}{BRIDGE_USAGE_LINE}\n"));
            let j = bridged_json(catalog_json(on));
            assert!(j.ends_with(&format!(",{{\"id\":\"{BRIDGE_TOPIC}\",\"title\":\"{BRIDGE_TITLE}\"}}]}}\n")), "{j}");
        }
        // The page is the shell's: no embedded study page, so `study k5-move`
        // is not the binary's.
        assert!(text::study(BRIDGE_TOPIC).is_none());
        assert_eq!(study(&[BRIDGE_TOPIC]), None);
        assert_eq!(study(&[BRIDGE_TOPIC, "--json"]), None);
    }

    /// While the admin agents' switch reads on, each form names its topic
    /// last, as the shell's `echo`s put it: the usage's last line, the
    /// list's last line (after its usage lines), the JSON's last topic.
    /// Off, each is as it was.
    #[test]
    fn the_admin_agent_topic_goes_last_while_its_switch_is_on() {
        for on in [false, true] {
            let u = bridged_usage(usage(on).unwrap());
            assert_eq!(usage_all(on, false).unwrap(), u);
            assert_eq!(
                usage_all(on, true).unwrap(),
                format!("{u}  admin-agent\n")
            );
            let c = bridged_catalog(catalog(on).unwrap());
            assert_eq!(admin_catalog(c.clone(), false), c);
            assert_eq!(
                admin_catalog(c.clone(), true),
                format!("{c}  admin-agent         An agent that manages your other agents' permissions\n")
            );
            let j = bridged_json(catalog_json(on));
            assert_eq!(admin_json(j.clone(), false), j);
            let with = admin_json(j.clone(), true);
            assert!(
                with.ends_with(",{\"id\":\"admin-agent\",\"title\":\"An agent that manages your other agents' permissions\"}]}\n"),
                "{with}"
            );
            assert_eq!(with.len(), j.len() + admin_json_entry_len());
        }
        // The page is the shell's.
        assert_eq!(study(&[admin_agents::TOPIC]), None);
        assert_eq!(study(&[admin_agents::TOPIC, "--json"]), None);
    }

    fn admin_json_entry_len() -> usize {
        ",{\"id\":\"\",\"title\":\"\"}".len() + admin_agents::TOPIC.len() + admin_agents::TITLE.len()
    }

    /// Any other brand's build names no bridge page anywhere.
    #[cfg(not(k2_bridge_serve))]
    #[test]
    fn a_build_that_does_not_serve_names_no_bridge_page() {
        for on in [false, true] {
            assert!(!bridged_catalog(catalog(on).unwrap()).contains("k5-move"));
            assert!(!bridged_usage(usage(on).unwrap()).contains("k5-move"));
            assert!(!bridged_json(catalog_json(on)).contains("k5-move"));
        }
    }

    #[test]
    fn the_study_titles_are_the_shell_s_in_the_brand_s_name() {
        let sh = src("study-index.sh");
        let ids = sh
            .lines()
            .find_map(|l| l.strip_prefix("_STUDY_TOPIC_IDS=\""))
            .and_then(|l| l.strip_suffix('"'))
            .expect("_STUDY_TOPIC_IDS");
        let mut want: Vec<&str> = ids.split(' ').collect();
        want.push(CARDS_ONLY);
        let have: Vec<&str> = STUDY_TITLES.iter().map(|(id, _)| *id).collect();
        assert_eq!(have, want);
        let (cli, product) = (k2_client::brand::CLI_NAME, k2_client::brand::PRODUCT_NAME);
        for (id, title) in STUDY_TITLES {
            // [`src`] is this brand's copy of the shell: its own words.
            let _ = product;
            let as_k2 = title.to_string();
            let line = format!("        {id}) echo \"{as_k2}\" ;;\n");
            assert!(sh.contains(&line), "_study_title has no {line:?}");
            if cli != "k2" {
                assert!(!title.contains("k2") && !title.contains("K2"), "{title}");
            }
        }
        let all = catalog_json(true);
        assert!(
            all.starts_with("{\"topics\":[{\"id\":\"what\",\"title\":\"What "),
            "{all}"
        );
        assert!(all.ends_with(&format!(
            "{{\"id\":\"permissions\",\"title\":\"Permission cards: ask a person to allow what {product} refused you\"}}]}}\n"
        )), "{all}");
        let off = catalog_json(false);
        assert!(!off.contains("\"permissions\""), "{off}");
        assert!(
            off.ends_with(&format!(
                "\"id\":\"updates\",\"title\":\"How {product} updates: the app, a server, by hand\"}}]}}\n"
            )),
            "{off}"
        );
    }

    #[test]
    fn the_arguments_are_read_as_the_shell_reads_them() {
        assert_eq!(study(&[]), Some(Study::Catalog));
        assert_eq!(study(&["list"]), Some(Study::Catalog));
        assert_eq!(study(&[""]), Some(Study::Catalog));
        assert_eq!(
            study(&["", "errors"]),
            page("errors", false),
            "an empty topic is no topic"
        );
        assert_eq!(study(&["errors"]), page("errors", false));
        assert_eq!(study(&["errors", "--json"]), page("errors", true));
        assert_eq!(study(&["--json", "errors"]), page("errors", true));
        assert_eq!(study(&["cron"]), page("heartbeats", false));
        assert_eq!(study(&["skins", "--json"]), page("skins", true));
        assert_eq!(study(&["llm-accounts"]), page("llm-accounts", false));
        assert_eq!(study(&["permissions"]), page("permissions", false));
        for usage in [
            &["--help"][..],
            &["-h"],
            &["errors", "--help"],
            &["--json", "-h"],
            &["a", "-h", "b"],
        ] {
            assert_eq!(study(usage), Some(Study::Usage), "{usage:?}");
        }
        assert_eq!(study(&["--json"]), Some(Study::CatalogJson));
        assert_eq!(study(&["list", "--json"]), Some(Study::CatalogJson));
        // A second topic, before any --help: its refusal.
        let extra = |word| Some(Study::Extra { word });
        assert_eq!(study(&["errors", "db"]), extra("db"));
        assert_eq!(study(&["errors", "db", "--help"]), extra("db"));
        assert_eq!(study(&["", "x", "y"]), extra("y"));
        // The shell's: errors (an unknown flag, before any --help),
        // unknown topics and the bash pages.
        for shell in [
            &["--bogus", "--help"][..],
            &["--"],
            &["errors", "--bogus", "db"],
            &["nope"],
            &["-x"],
            &["app-api"],
            &["app-errors"],
            &["live"],
            &["_catalog"],
            &["_usage"],
            &["Errors"],
        ] {
            assert_eq!(study(shell), None, "{shell:?}");
        }
    }

    #[test]
    fn the_aliases_and_lines_are_the_shell_s() {
        let index = src("study-index.sh");
        assert!(index.contains(&format!("            echo \"{SKINS_LINE}\"\n            echo\n            _study_page_skins\n")), "the skins arm moved");
        assert!(index.contains(&format!("llm-accounts) printf '%s\\n\\n' \"{LLM_ACCOUNTS_LINE}\"; _study_page_llm_tokens ;;")), "the llm-accounts arm moved");
        assert!(index.contains("        apps) _study_page_skins ;;\n"));
        let command = src("study-command.sh");
        let aliases = format!(
            "case \"$topic\" in {}) topic=\"heartbeats\" ;; esac",
            HEARTBEAT_ALIASES.join("|")
        );
        assert!(
            command.contains(&aliases),
            "no `{aliases}` in study-command.sh"
        );
        let skins = src("study-skins.sh");
        assert!(
            skins
                .contains("    cat <<'EOF' | _perm_lines\n%include cli/text/study/apps.txt\nEOF\n"),
            "the apps page's filter moved"
        );
        let perm = src("permission.sh");
        for arm in [
            "            *' #if-cards') if [ \"$on\" = 1 ]; then printf '%s\\n' \"${line% #if-cards}\"; fi ;;",
            "            *' #if-no-cards') if [ \"$on\" = 0 ]; then printf '%s\\n' \"${line% #if-no-cards}\"; fi ;;",
            "            *) printf '%s\\n' \"$line\" ;;",
        ] {
            assert!(perm.contains(arm), "_perm_lines changed: no {arm}");
        }
    }

    /// Every study file is a topic's page, or the catalog, the usage or
    /// the cards-only page; so a file the binary answers for is a topic
    /// the shell knows.
    #[test]
    fn every_study_file_is_a_topic() {
        let index = src("study-index.sh");
        let ids = index
            .lines()
            .find_map(|l| l.strip_prefix("_STUDY_TOPIC_IDS=\""))
            .and_then(|l| l.strip_suffix('"'))
            .expect("_STUDY_TOPIC_IDS");
        let ids: Vec<&str> = ids.split(' ').collect();
        for (key, _) in text::STUDY {
            // `_permissions-tiers` is the permissions page's second part
            // (the shell adds it while the card tiers are on), not a topic.
            // `_admin-agent` is `study admin-agent`'s page, a topic only in
            // a K2 cell while the admin-agent switch reads on: the shell's
            // (`_admin_agent_study_on`), and the binary hands that topic to
            // it as an unknown one.
            // `_updates-ours` is the updates page's second part (OURS_PART).
            if ["_catalog", "_usage", CARDS_ONLY, "_permissions-tiers", "_admin-agent", OURS_PART].contains(key) {
                continue;
            }
            assert!(ids.contains(key), "cli/text/study/{key}.txt is not a topic");
            assert!(
                !HEARTBEAT_ALIASES.contains(key),
                "{key} is a heartbeats alias"
            );
            assert_eq!(study(&[*key]), page(key, false));
        }
        for alias in ["skins", "llm-accounts"] {
            assert!(ids.contains(&alias));
        }
    }

    #[test]
    fn cards_off_is_perm_lines_with_cards_off() {
        assert_eq!(cards_off("a\nb #if-cards\nc #if-no-cards\nd"), "a\nc\nd\n");
        assert_eq!(cards_off(""), "");
        assert_eq!(cards_off("\n"), "\n");
        assert_eq!(cards_off("x #if-no-cards #if-cards\n"), "");
        assert_eq!(cards_off("x#if-cards\n  #if-cards\n"), "x#if-cards\n");
        let apps = text::study(CARDS_PAGE).unwrap();
        assert!(
            apps.lines().any(|l| l.ends_with(" #if-cards")),
            "the apps page has no card line"
        );
        assert!(!cards_off(apps).contains("#if-"));
    }

    #[test]
    fn the_json_is_python_s() {
        assert_eq!(study_json("x", "a\n"), "{\"id\":\"x\",\"body\":\"a\"}\n");
        assert_eq!(
            study_json_as("x", "caf\u{e9}\u{2014}\n", cards::Decode::Latin1),
            "{\"id\":\"x\",\"body\":\"caf\\u00c3\\u00a9\\u00e2\\u0080\\u0094\"}\n"
        );
        assert_eq!(
            study_json("x", "a\n\n"),
            "{\"id\":\"x\",\"body\":\"a\\n\"}\n"
        );
        assert_eq!(
            study_json("x", "\"\\\t\u{2014}\r\n"),
            "{\"id\":\"x\",\"body\":\"\\\"\\\\\\t\\u2014\"}\n"
        );
        assert_eq!(
            study_json("x", "a\rb"),
            "{\"id\":\"x\",\"body\":\"a\\nb\"}\n"
        );
    }

    /// Off Unix no shell's Python reads a page: the binary prints every
    /// one, whatever the locale or the PYTHON settings.
    #[cfg(not(unix))]
    #[test]
    fn off_unix_every_page_is_the_binary_s() {
        for pairs in [
            &[][..],
            &[("LANG", "en_US.ISO8859-1")],
            &[("PYTHONPATH", "/x")],
        ] {
            assert!(native_json(&Env::of(pairs), "\u{2014}"), "{pairs:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_locale_python_reads_as_utf8() {
        let d = std::env::temp_dir().join(format!("k5-pages-py-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let py = d.join("python3");
        std::fs::write(&py, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&py, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = d.to_str().unwrap();
        let reads = |pairs: &[(&str, &str)], page: &str| {
            let mut all = vec![("PATH", path)];
            all.extend_from_slice(pairs);
            native_json(&Env::of(&all), page)
        };
        assert!(reads(&[], "\u{2014}"));
        assert!(reads(&[("LC_ALL", "C")], "\u{2014}"));
        assert!(reads(&[("LANG", "en_US.UTF-8")], "\u{2014}"));
        assert!(reads(
            &[("LC_ALL", ""), ("LC_CTYPE", "de_DE.utf8")],
            "\u{2014}"
        ));
        // Latin-1 (where the machine has it; else C): printed here too.
        assert!(reads(&[("LANG", "en_US.ISO8859-1")], "\u{2014}"));
        assert!(reads(&[("LANG", "en_US.ISO8859-1")], "ascii"));
        assert!(reads(&[("PYTHONIOENCODING", "latin-1")], "\u{2014}"));
        assert!(reads(&[("PYTHONIOENCODING", "latin-1")], "ascii"));
        assert_eq!(
            json_read(
                &Env::of(&[("PATH", path), ("PYTHONIOENCODING", "latin-1")]),
                "\u{2014}"
            ),
            Ok(Some(cards::Decode::Latin1))
        );
        assert_eq!(
            json_read(
                &Env::of(&[("PATH", path), ("PYTHONIOENCODING", "koi8-r")]),
                "ascii"
            ),
            Err("koi8-r".to_string())
        );
        assert!(!reads(&[("PYTHONPATH", "/x")], "ascii"));
        // No python3: the switch, whatever the settings and the locale.
        let none = |pairs: &[(&str, &str)], page: &str| {
            let mut all = vec![("PATH", "/nonexistent")];
            all.extend_from_slice(pairs);
            native_json(&Env::of(&all), page)
        };
        for (pairs, page) in [
            (&[][..], "ascii"),
            (&[("PYTHONIOENCODING", "latin-1")][..], "\u{2014}"),
            (&[("LANG", "en_US.ISO8859-1")][..], "\u{2014}"),
        ] {
            assert_eq!(
                none(pairs, page),
                python::NATIVE_WITHOUT_PYTHON3,
                "{pairs:?}"
            );
        }
        assert!(!native_json(
            &Env::of(&[("PATH", path), ("BASH_FUNC_python3%%", "() { :\n}")]),
            "ascii"
        ));
        std::fs::remove_dir_all(&d).unwrap();
    }

    fn prelude(port: bool, token: bool, passport: bool, hook_sock: bool) -> Prelude {
        Prelude {
            port,
            token,
            passport,
            hook_sock,
        }
    }

    #[test]
    fn a_passport_and_the_card_pages() {
        let env = Env::of(&[]);
        let with = prelude(false, true, true, true);
        let without = prelude(false, false, false, false);
        let never = || -> bool { panic!("nothing is asked") };
        let apps = |topic| Study::Page { topic, json: false };
        for (s, switch) in [
            (Study::Usage, LIST_WITH_PASSPORT),
            (Study::Catalog, LIST_WITH_PASSPORT),
            (apps("apps"), APPS_WITH_PASSPORT),
            (apps("skins"), APPS_WITH_PASSPORT),
            (apps("permissions"), PERMISSIONS_WITH_PASSPORT),
        ] {
            // A switch that is off hands the page to the shell; one that
            // is on asks (here: no HOME, so the shell's again).
            assert_eq!(study_page(s, &with, &env, || false), None, "{s:?}");
            if !switch {
                assert_eq!(study_page(s, &with, &env, never), None, "{s:?}");
            }
            // No passport: cards off, nothing asked; the cards-only topic
            // is the shell's error, the refusal and the usage on stderr.
            let page = study_page(s, &without, &env, never).expect("the page");
            if s == apps("permissions") {
                assert!(page.stderr, "{s:?}");
                assert_eq!(page.exit, Exit::Usage, "{s:?}");
                assert!(page
                    .text
                    .starts_with("Error: unknown study topic 'permissions'\n"));
            }
        }
        let errors = Study::Page {
            topic: "errors",
            json: false,
        };
        assert_eq!(
            study_page(errors, &with, &env, never).unwrap().text,
            text::study("errors").unwrap()
        );
        let usage = study_page(Study::Usage, &without, &env, never).unwrap();
        assert_eq!(
            (usage.text.as_ref(), usage.stderr, usage.exit),
            (&*bridged_usage(text::study("_usage").unwrap().into()), false, Exit::Ok)
        );
        let skins = study_page(apps("skins"), &without, &env, never).unwrap();
        assert!(skins.text.starts_with(&format!("{SKINS_LINE}\n\n")));
        assert_eq!(
            &skins.text[SKINS_LINE.len() + 2..],
            cards_off(text::study("apps").unwrap())
        );
    }

    /// `send-feedback`'s page: with a passport the feedback probe asks
    /// (here: no HOME, so the shell's); without one, the page, nothing
    /// asked. Hidden, it is the one line, and its `--json` that line.
    #[test]
    fn a_passport_and_send_feedback_s_page() {
        let env = Env::of(&[]);
        let with = prelude(true, true, true, false);
        let without = prelude(true, true, false, false);
        let never = || -> bool { panic!("nothing is asked") };
        assert_eq!(
            study(&[FEEDBACK_PAGE]),
            Some(Study::Page {
                topic: FEEDBACK_PAGE,
                json: false
            })
        );
        for json in [false, true] {
            let s = Study::Page {
                topic: FEEDBACK_PAGE,
                json,
            };
            assert_eq!(study_page(s, &with, &env, || false), None, "{json}");
            let page = study_page(s, &without, &env, never).expect("the page");
            let full = text::study(FEEDBACK_PAGE).unwrap();
            let want = if json {
                study_json(FEEDBACK_PAGE, full)
            } else {
                full.to_string()
            };
            assert_eq!(
                (page.text.as_ref(), page.stderr, page.exit),
                (want.as_str(), false, Exit::Ok)
            );
        }
        assert_eq!(off_page(), format!("{}\n", feedback_optin::OFF_LINE));
        assert_eq!(
            study_json(FEEDBACK_PAGE, &off_page()),
            format!(
                "{{\"id\":\"send-feedback\",\"body\":\"{}\"}}\n",
                feedback_optin::OFF_LINE
            )
        );
        assert!(off_page().is_ascii());
    }

    #[test]
    fn the_pages_with_cards_on_are_the_shell_s() {
        let index = src("study-index.sh");
        assert!(index.contains(&format!("        echo \"{CARDS_USAGE_LINE}\"\n")));
        let awk = format!(
            "            awk '{{ print }} /^  design   / {{ print \"{}\" }}'\n",
            as_the_shell_spells(CARDS_CATALOG_LINE)
        );
        assert!(index.contains(&awk), "no {awk:?} in study-index.sh");
        assert!(src("garden-data.sh").contains(
            "_study_page_permissions() {\n    cat <<'EOF'\n%include cli/text/study/permissions.txt\nEOF\n}"
        ));
        let command = src("study-command.sh");
        assert!(command.contains(
            "        echo \"Error: unknown study topic '$topic'\" >&2\n        _study_usage_all >&2\n        exit 2\n"
        ));
        let usage_on = usage(true).unwrap();
        assert_eq!(
            usage_on.as_ref(),
            format!("{}  permissions\n", text::study("_usage").unwrap())
        );
        let list = catalog(true).unwrap();
        let off = catalog(false).unwrap();
        assert_eq!(off.as_ref(), text::study("_catalog").unwrap());
        let design = off
            .lines()
            .find(|l| l.starts_with("  design   "))
            .expect("the list has the design line");
        assert_eq!(
            list.as_ref(),
            off.replacen(
                &format!("{design}\n"),
                &format!("{design}\n{CARDS_CATALOG_LINE}\n"),
                1
            )
        );
        let on = study_text("apps", true).unwrap();
        assert!(!on.contains("#if-"));
        assert_ne!(on.as_ref(), cards_off(text::study("apps").unwrap()));
    }

    #[cfg(unix)]
    #[test]
    fn a_family_s_help_with_hook_sock_runs_the_session_checks() {
        let d = std::env::temp_dir().join(format!("k5-pages-sock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let live = d.join("live.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&live).unwrap();
        let live = live.to_str().unwrap().to_string();
        let gone = d.join("gone.sock").to_str().unwrap().to_string();
        let form = |w: &[&str]| text::help_form(w).unwrap_or_else(|| panic!("{w:?} is a form"));
        let mail = form(&["mail", "send", "--help"]);
        let agent = form(&["agent", "--help"]);
        let harness = form(&["agent", "harness", "--help"]);
        let with = prelude(true, true, true, true);
        let without = prelude(true, true, false, true);
        let sock = |s: &str| Env::of(&[("K2_HOOK_SOCK", s)]);
        let never = || -> bool { panic!("nothing is sent") };
        // A passport and a live socket: the page.
        let page = help_page(mail, &with, &sock(&live), never).unwrap();
        assert_eq!(page.text, text::help("mail/send").unwrap());
        // No passport: an id tool is refused, an open one is not.
        let stop = help_page(mail, &without, &sock(&gone), never).unwrap();
        let want: String = prelude::require_passport_lines("mail")
            .iter()
            .map(|l| format!("{l}\n"))
            .collect();
        assert_eq!(
            (stop.text.as_ref(), stop.stderr, stop.exit),
            (want.as_str(), true, Exit::Refused)
        );
        assert_eq!(
            help_page(agent, &without, &sock(&gone), never)
                .unwrap()
                .text,
            text::help("agent").unwrap()
        );
        // The tool of the first two words: agent harness is an id tool.
        let stop = help_page(harness, &without, &sock(&gone), never).unwrap();
        assert!(stop
            .text
            .starts_with("Error: tool 'agent-harness' requires"));
        // A CODEX_ setting: the shell looks for a shared Codex server.
        let codex = Env::of(&[("K2_HOOK_SOCK", &live), ("CODEX_THREAD_ID", "t")]);
        assert_eq!(help_page(mail, &with, &codex, never), None);
        assert!(
            help_page(agent, &with, &codex, never).is_some(),
            "an open tool has no Codex check"
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn help_needs_the_gate_s_port_and_token() {
        let family = text::help_form(&["mail", "send", "--help"])
            .expect("mail send --help is a plain print");
        let open = text::HELP_FORMS
            .iter()
            .find(|f| f.argv.first() == Some(&"help"))
            .expect("a help <w> form");
        assert!(!open_tool(family) && open_tool(open));
        let none = Env::of(&[]);
        let ok = prelude(true, true, true, false);
        let page = help_page(family, &ok, &none, || false).unwrap();
        assert_eq!(
            (page.text.as_ref(), page.stderr, page.exit),
            (text::help("mail/send").unwrap(), false, Exit::Ok)
        );
        for no in [
            prelude(false, true, false, false),
            prelude(true, false, false, false),
        ] {
            assert_eq!(help_page(family, &no, &none, || false), None);
            assert_eq!(help_page(open, &no, &none, || false), None);
        }
        let sock = prelude(true, true, true, true);
        assert!(
            help_page(open, &sock, &none, || false).is_some(),
            "help is an open tool"
        );
        for f in text::HELP_FORMS {
            assert!(
                Exit::ALL.iter().any(|e| e.code() == i32::from(f.code)),
                "{f:?}"
            );
        }
    }

    /// A captured form prints what the shell printed, each stream on its
    /// own, behind the same gate as a file's print.
    #[test]
    fn a_captured_form_prints_what_the_shell_printed() {
        // A HOME, so a form the cards answer decides finds the shell's
        // settings: no passport there, so cards are off, nothing asked.
        let none = env_of(&[("HOME", "/nonexistent-k5-pages")]);
        let ok = prelude(true, true, false, false);
        for f in text::CAPTURED_FORMS {
            let c = &text::CAPTURED[f.captured.expect("a captured form")];
            let page = help_page(f, &ok, &none, || false)
                .unwrap_or_else(|| panic!("{:?}: no page", f.argv));
            let (out, err) = (text::render(c.out), text::render(c.err));
            let (got_out, got_err) = if page.stderr {
                (String::new(), page.text.to_string())
            } else {
                (page.text.to_string(), page.lead.clone().unwrap_or_default())
            };
            assert_eq!((got_out, got_err), (out, err), "{:?}", f.argv);
            assert_eq!(page.exit.code(), i32::from(c.code), "{:?}", f.argv);
            assert_eq!(page.stderr, f.stderr, "{:?}", f.argv);
            for no in [
                prelude(false, true, false, false),
                prelude(true, false, false, false),
            ] {
                assert_eq!(help_page(f, &no, &none, || false), None, "{:?}", f.argv);
            }
        }
    }

    /// A captured form with two pages prints the one its switch picks:
    /// with no passport the cards are off and nothing is asked (the page
    /// bash printed with cards off); chat's usage has its manage piece
    /// while `_CHAT_HELP_MANAGE` is unset, empty or `1`.
    #[test]
    fn a_captured_form_with_two_pages_prints_the_one_its_switch_picks() {
        let never = || -> bool { panic!("nothing is asked") };
        let ok = prelude(true, true, false, false);
        let shown = |f: &'static HelpForm, env: &Env| {
            let page =
                help_page(f, &ok, env, never).unwrap_or_else(|| panic!("{:?}: no page", f.argv));
            let lead = page.lead.clone().unwrap_or_default();
            (page.exit.code(), page.stderr, page.text.to_string(), lead)
        };
        let want = |n: usize| {
            let c = &text::CAPTURED[n];
            let (out, err) = (text::render(c.out), text::render(c.err));
            if out.is_empty() && !err.is_empty() {
                (i32::from(c.code), true, err, String::new())
            } else {
                (i32::from(c.code), false, out, err)
            }
        };
        let (mut cards, mut manage, mut hint) = (0, 0, 0);
        for f in text::CAPTURED_FORMS {
            let first = f.captured.expect("a captured form");
            match f.variant {
                None => {}
                Some(Variant::Family) => panic!("{:?}: a family form in the list", f.argv),
                Some(Variant::GardenHint) => {
                    // No project path: the hint does nothing.
                    hint += 1;
                    assert_eq!(f.argv[0], "zen", "{:?}", f.argv);
                    let env = env_of(&[("HOME", "/x")]);
                    assert_eq!(shown(f, &env), want(first), "{:?}", f.argv);
                }
                Some(Variant::CardsOn(on)) => {
                    cards += 1;
                    assert!(on < text::CAPTURED.len(), "{:?}", f.argv);
                    let owners: [&[(&str, &str)]; 2] = [
                        &[("HOME", "/nonexistent-k5-pages")],
                        &[("HOME", "/x"), ("K2_HOOK_SOCK", "/x/no.sock")],
                    ];
                    for owner in owners {
                        let env = env_of(owner);
                        assert_eq!(shown(f, &env), want(first), "{:?} {owner:?}", f.argv);
                    }
                }
                Some(Variant::NoManage(other)) => {
                    manage += 1;
                    let values = [
                        (None, first),
                        (Some(""), first),
                        (Some("1"), first),
                        (Some("0"), other),
                        (Some("yes"), other),
                    ];
                    for (v, n) in values {
                        let env = match v {
                            None => env_of(&[("HOME", "/x")]),
                            Some(v) => env_of(&[("HOME", "/x"), (CHAT_MANAGE, v)]),
                        };
                        assert_eq!(shown(f, &env), want(n), "{:?} {CHAT_MANAGE}={v:?}", f.argv);
                    }
                }
            }
        }
        assert!(cards > 100, "only {cards} forms the cards answer decides");
        assert!(manage > 20, "only {manage} forms that print chat's usage");
        assert!(hint > 100, "only {hint} zen forms");
    }

    /// A `zen` form runs the router arm's Garden changes hint before its
    /// page: once per workspace, the marker written; never in the home,
    /// nor in a workspace with no `.k2` folder.
    #[test]
    fn a_zen_form_runs_the_garden_hint() {
        let f = text::CAPTURED_FORMS
            .iter()
            .find(|f| f.variant == Some(Variant::GardenHint))
            .expect("a zen form");
        let dir = std::env::temp_dir().join(format!("k5-pages-hint-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (ws, home, bare) = (dir.join("ws"), dir.join("home"), dir.join("bare"));
        for d in [ws.join(".k2"), home.join(".k2"), bare.clone()] {
            std::fs::create_dir_all(d).unwrap();
        }
        let ok = prelude(true, true, false, false);
        let marker = ws.join(".k2/.garden-changes-hint");
        let s = |p: &Path| p.to_str().unwrap().to_string();
        let env = env_of(&[("HOME", &s(&home)), ("K2_PROJECT_PATH", &s(&ws))]);
        let page = help_page(f, &ok, &env, || false).expect("a page");
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "0.46.3\n");
        std::fs::write(&marker, "kept\n").unwrap();
        assert_eq!(help_page(f, &ok, &env, || false), Some(page));
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "kept\n");
        for root in [&home, &bare] {
            let env = env_of(&[("HOME", &s(&home)), ("K2_PROJECT_PATH", &s(root))]);
            help_page(f, &ok, &env, || false).expect("a page");
        }
        assert!(!home.join(".k2/.garden-changes-hint").exists());
        assert!(!bare.join(".k2").exists());
        // The gate first: no port, no hint.
        std::fs::remove_file(&marker).unwrap();
        let no = prelude(false, true, false, false);
        assert_eq!(help_page(f, &no, &env, || false), None);
        assert!(!marker.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The router sends the three forms to `cmd_help` with no word, which
    /// prints the daily tier as `cmd_help_v2_daily` puts it together:
    /// the feedback probe first, then the cards probe.
    #[test]
    fn the_daily_tier_is_the_shell_s() {
        let router = src("router.sh");
        assert!(router.contains("case \"${1:-help}\" in\n"));
        assert!(router.contains(
            "    help|--help|-h)\n        # Guard against `set -u` when no trailing args.\n        if [ $# -gt 0 ]; then shift; fi\n        cmd_help \"$@\"\n        ;;\n"
        ));
        assert!(src("wiki.sh").contains(
            "    case \"${1:-}\" in\n        -a|--advanced|advanced)   cmd_help_v2_advanced ;;\n"
        ));
        assert!(src("wiki.sh").contains("        '')                       cmd_help_v2_daily ;;\n"));
        let daily = format!(
            "cmd_help_v2_daily() {{\n    cat <<'EOF'\n%include cli/text/help/_daily.txt\nEOF\n    # 0.46.17: not in an agent's help while agents may not report\n    # (_sf_agents_off_here). Everyone else: today's text.\n    if ! _sf_agents_off_here; then\n        cat <<'EOF'\n%include cli/text/help/_daily-feedback.txt\nEOF\n    fi\n    # Permission cards (Beta): one line, only while both switches are on\n    # for this agent (PRD rev 3.1 \u{a7}11.4). Off = today's text.\n    if _permission_cli_enabled; then\n        echo '{}'\n    fi\n    cat <<'EOF'\n%include cli/text/help/_daily-end.txt\nEOF\n}}\n",
            as_the_shell_spells(CARDS_HELP_LINE)
        );
        assert!(src("help.sh").contains(&daily), "cmd_help_v2_daily moved");
        let (head, block, end) = (
            text::help("_daily").unwrap(),
            text::help("_daily-feedback").unwrap(),
            text::help("_daily-end").unwrap(),
        );
        assert_eq!(
            daily_text(false, false).unwrap(),
            format!("{head}{block}{end}")
        );
        assert_eq!(
            daily_text(true, false).unwrap(),
            format!("{head}{block}{CARDS_HELP_LINE}\n{end}")
        );
        assert_eq!(daily_text(false, true).unwrap(), format!("{head}{end}"));
        assert_eq!(
            daily_text(true, true).unwrap(),
            format!("{head}{CARDS_HELP_LINE}\n{end}")
        );
        assert!(head.ends_with('\n') && block.ends_with('\n'));
        assert!(!CARDS_HELP_LINE.contains('\''));
        // The block is the blank line, the heading and send-feedback's
        // three lines. The block is the help file's text, which keeps the
        // shell's spelling.
        let heading = as_the_shell_spells(concat!(
            "\n",
            k2_client::product_name!(),
            " ITSELF\n  send-feedback "
        ));
        assert!(block.starts_with(&heading) && block.lines().count() == 5);
    }

    #[test]
    fn the_daily_forms() {
        for yes in [&[][..], &["help"], &["--help"]] {
            assert!(daily(yes), "{yes:?}");
        }
        for no in [
            &["-h"][..],
            &[""],
            &["help", "nope"],
            &["--help", "mail"],
            &["help", ""],
            &["HELP"],
            &["help-advanced"],
        ] {
            assert!(!daily(no), "{no:?}");
        }
        // help, --help and no word are the open tool `help`: the shell's
        // session checks pass them, so the binary has none to run.
        for verb in ["help", "--help"] {
            assert!(!tools::is_id(tools::tool_id(verb, "")), "{verb}");
        }
    }

    #[test]
    fn the_daily_page_needs_the_gate_and_its_switch() {
        // No passport: cards off, nothing asked.
        let env = env_of(&[("HOME", "/nonexistent/k5-daily")]);
        let never = || -> bool { panic!("nothing is asked") };
        let owner = prelude(true, true, false, false);
        let page = daily_page(&owner, &env, never);
        if DAILY_NATIVE {
            let page = page.expect("the tier");
            assert_eq!(
                (page.text.as_ref(), page.stderr, page.exit),
                (daily_text(false, false).unwrap().as_str(), false, Exit::Ok)
            );
            let sock = prelude(true, true, false, true);
            assert!(daily_page(&sock, &env, never).is_some(), "HOOK_SOCK set");
        } else {
            assert_eq!(page, None);
        }
        for no in [
            prelude(false, true, false, false),
            prelude(true, false, false, false),
            prelude(false, false, true, true),
        ] {
            assert_eq!(daily_page(&no, &env, never), None, "{no:?}");
        }
    }

    /// `cli/k2`, the script the shell runs.
    fn script() -> String {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cli/k2");
        std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
    }

    /// Each function these pages stand for is defined once in the script
    /// (a second definition would win).
    #[test]
    fn each_function_is_defined_once() {
        let k2 = script();
        for f in [
            "cmd_help",
            "cmd_help_v2_daily",
            "cmd_help_deprecated",
            "cmd_chat",
            "_chat_usage",
            "_retired_verb_exit",
            "_retired_verbs_map",
        ] {
            let def = format!("\n{f}() {{\n");
            assert_eq!(
                k2.matches(&def).count(),
                1,
                "{f} is defined other than once"
            );
        }
    }

    /// [`HELP_WORDS`] is `cmd_help`'s arms, in order; `''` and `*` print
    /// the daily tier.
    #[test]
    fn the_help_words_are_cmd_help_s_arms() {
        let wiki = src("wiki.sh");
        let start = wiki.find("cmd_help() {\n").expect("cmd_help in wiki.sh");
        let body = &wiki[start..];
        let case = body
            .find("    case \"${1:-}\" in\n")
            .expect("cmd_help's case");
        let end = body[case..].find("\n    esac\n").expect("cmd_help's esac") + case;
        let mut words = Vec::new();
        let mut daily = Vec::new();
        for line in body[case..end].lines().skip(1) {
            let arm = line
                .strip_prefix("        ")
                .unwrap_or_else(|| panic!("not an arm: {line:?}"));
            let (pats, rest) = arm.split_once(')').unwrap_or_else(|| panic!("{line:?}"));
            let call = rest
                .trim()
                .strip_suffix(";;")
                .unwrap_or_else(|| panic!("{line:?}"))
                .trim();
            for w in pats.split('|') {
                if w == "''" || w == "*" {
                    daily.push((w.to_string(), call.to_string()));
                } else {
                    assert!(
                        !w.contains(['"', '\'', '*', '?', '[', '$']),
                        "a pattern: {w:?}"
                    );
                    words.push(w.to_string());
                }
            }
        }
        assert_eq!(words, HELP_WORDS, "cmd_help's arms moved");
        assert_eq!(
            daily,
            [
                ("''".to_string(), "cmd_help_v2_daily".to_string()),
                ("*".to_string(), "cmd_help_v2_daily".to_string())
            ]
        );
        for (word, call) in [
            ("deprecated|--deprecated)  ", "cmd_help_deprecated ;;"),
            ("chat)                     ", "_chat_usage ;;"),
        ] {
            assert!(
                body[case..end].contains(&format!("        {word}{call}\n")),
                "{word}{call}"
            );
        }
    }

    #[test]
    fn the_composed_forms() {
        for daily in [
            &["-h"][..],
            &[""],
            &["help", "nope"],
            &["--help", ""],
            &["-h", "--json"],
            &["help", "HELP"],
            &["help", "app"],
        ] {
            assert_eq!(composed(daily), Some(Composed::Daily), "{daily:?}");
        }
        for first in HELP_FIRST {
            for word in HELP_WORDS {
                let want = match *word {
                    "deprecated" | "--deprecated" => Some(Composed::Deprecated),
                    "chat" => Some(Composed::Chat),
                    _ => None,
                };
                assert_eq!(composed(&[first, word]), want, "{first} {word}");
            }
        }
        assert_eq!(composed(&["help-deprecated"]), Some(Composed::Deprecated));
        for chat in [
            &["chat"][..],
            &["chat", "-h"],
            &["chat", "--help"],
            &["chat", "help"],
        ] {
            assert_eq!(composed(chat), Some(Composed::Chat), "{chat:?}");
        }
        for none in [
            &[][..],
            &["help"],
            &["--help"],
            &["help", "mail"],
            &["help", "nope", "x"],
            &["chat", "x"],
            &["chat", "--help", "x"],
            &["", "x"],
            &["help-deprecated", "x"],
            &["deprecated"],
        ] {
            assert_eq!(composed(none), None, "{none:?}");
        }
    }

    /// The deprecated tier and chat's usage, as bash puts them together.
    #[test]
    fn the_pieces_are_the_shell_s() {
        let deprecated = "cmd_help_deprecated() {\n    cat <<'EOF'\n%include cli/text/help/_deprecated.txt\nEOF\n    _retired_verbs_map\n    cat <<'EOF'\n%include cli/text/help/_deprecated-end.txt\nEOF\n}\n";
        assert!(
            src("agent-context.sh").contains(deprecated),
            "cmd_help_deprecated moved"
        );
        assert_eq!(
            deprecated_text().unwrap(),
            format!(
                "{}{}{}",
                text::help("_deprecated").unwrap(),
                crate::retired::map(),
                text::help("_deprecated-end").unwrap()
            )
        );
        let router = src("router.sh");
        assert!(router.contains("    help-deprecated)\n        cmd_help_deprecated\n        ;;\n"));
        let chat = src("chat.sh");
        assert!(chat.contains(&format!(
            "_chat_usage() {{\n    cat <<'EOF'\n%include cli/text/help/chat/_head.txt\nEOF\n    if [ \"${{{CHAT_MANAGE}:-1}}\" = \"1\" ]; then\n        cat <<'EOF'\n%include cli/text/help/chat/_manage.txt\nEOF\n    fi\n    cat <<'EOF'\n%include cli/text/help/chat/_end.txt\nEOF\n}}\n"
        )));
        assert!(chat.contains(
            "cmd_chat() {\n    if [ $# -eq 0 ]; then _chat_usage; return 0; fi\n    local sub=\"$1\"; shift\n    case \"$sub\" in\n        -h|--help|help) _chat_usage; return 0 ;;\n    esac\n"
        ));
        assert!(router.contains("    chat)\n        # Sew chat inside Spaces, for agents (Sew S30 K21).\n        shift; cmd_chat \"$@\"\n        ;;\n"));
        let (head, manage, end) = (
            text::help("chat/_head").unwrap(),
            text::help("chat/_manage").unwrap(),
            text::help("chat/_end").unwrap(),
        );
        let with = format!("{head}{manage}{end}");
        let without = format!("{head}{end}");
        for (pairs, want) in [
            (&[][..], &with),
            (&[(CHAT_MANAGE, "1")], &with),
            (&[(CHAT_MANAGE, "")], &with),
            (&[(CHAT_MANAGE, "0")], &without),
            (&[(CHAT_MANAGE, " 1")], &without),
        ] {
            assert_eq!(&chat_text(&Env::of(pairs)).unwrap(), want, "{pairs:?}");
        }
        assert!(
            !tools::is_id(tools::tool_id("help", "chat"))
                && tools::is_id(tools::tool_id("chat", ""))
        );
    }

    /// The router's `*)` arm, as [`unknown_page`] answers it.
    #[test]
    fn the_unknown_command_is_the_router_s_arm() {
        let router = src("router.sh");
        assert!(router.contains(
            "    *)\n        _retired_verb_exit \"$1 ${2:-}\"\n        _retired_verb_exit \"$1\"\n        echo \"Unknown command: $1\" >&2\n        cmd_help\n        exit 1\n        ;;\nesac\n"
        ), "the router's *) arm moved");
        assert_eq!(Exit::Error.code(), 1);
    }

    /// Every word the prelude's gates read as the first word
    /// (`cli-tools-policy.sh`, before `BASE_URL`) is a router word, so a
    /// word the router has no arm for reaches none of them: the gates do
    /// the same for it as for `help`, but for the virtual desktop's
    /// guard, which a token passes.
    #[test]
    fn the_gates_read_no_word_the_router_lacks() {
        let policy = src("cli-tools-policy.sh");
        let start = policy
            .find("_skip_conn_gate=0\n")
            .expect("the gates' start");
        let end = policy
            .find("\n_k2_daemon_base BASE_URL\n")
            .expect("BASE_URL");
        let gates = &policy[start..end];
        let mut words = std::collections::BTreeSet::new();
        for (at, _) in gates.match_indices("\"${1:-}\" = \"") {
            let rest = &gates[at + "\"${1:-}\" = \"".len()..];
            words.insert(rest[..rest.find('"').unwrap()].to_string());
        }
        // The arms of each `case "${1:-}" in` there.
        let mut rest = gates;
        while let Some(at) = rest.find("case \"${1:-}\" in") {
            let block = &rest[at..];
            let first = block.lines().next().unwrap();
            if first.ends_with(" esac") {
                // On one line: the guard's, checked below.
                rest = &block[first.len()..];
                continue;
            }
            let prefix = rest[..at].rsplit('\n').next().unwrap();
            assert!(prefix.bytes().all(|b| b == b' '), "a case after {prefix:?}");
            let indent = prefix.len();
            let esac = block
                .find(&format!("\n{}esac\n", " ".repeat(indent)))
                .expect("the case's esac");
            for line in block[..esac].lines().skip(1) {
                let Some(arm) = line.strip_prefix(&" ".repeat(indent + 4)) else {
                    continue;
                };
                if arm.starts_with(' ') || arm.starts_with('#') {
                    continue;
                }
                let Some((pats, _)) = arm.split_once(')') else {
                    continue;
                };
                for w in pats.split('|') {
                    words.insert(w.trim_matches('"').to_string());
                }
            }
            rest = &block[esac..];
        }
        assert!(words.len() > 30, "only read {words:?}");
        let known: Vec<&str> = crate::route::TABLE
            .iter()
            .flat_map(|n| n.words.iter().copied())
            .collect();
        for w in &words {
            assert!(
                w.is_empty() || known.contains(&w.as_str()),
                "the gates read {w:?}, which the router has no arm for"
            );
        }
        // The guard's offline words: `help` and the like, never a word the
        // router lacks.
        assert!(gates.contains(
            "case \"${1:-}\" in \"\"|study|help|--help|-h|--schema|version|--version) _k2_offline_verb=1 ;; esac\n"
        ));
    }

    #[test]
    fn the_switches_decide() {
        let env = env_of(&[("HOME", "/nonexistent/k5-composed")]);
        let never = || -> bool { panic!("nothing is asked") };
        let owner = prelude(true, true, false, false);
        let tier = composed_page(Composed::Daily, &["-h"], &owner, &env, never);
        let deprecated = composed_page(
            Composed::Deprecated,
            &["help-deprecated"],
            &owner,
            &env,
            never,
        );
        let chat = composed_page(Composed::Chat, &["chat"], &owner, &env, never);
        let unknown = unknown_page(&["nope"], &owner, &env, never);
        let retired = unknown_page(&["who"], &owner, &env, never);
        if COMPOSED_NATIVE {
            let page = |text: String| {
                Some(Page {
                    text: text.into(),
                    stderr: false,
                    exit: Exit::Ok,
                    lead: None,
                })
            };
            assert_eq!(tier, page(daily_text(false, false).unwrap()));
            assert_eq!(deprecated, page(deprecated_text().unwrap()));
            assert_eq!(chat, page(chat_text(&env).unwrap()));
        } else {
            assert_eq!((tier, deprecated, chat), (None, None, None));
        }
        if UNKNOWN_NATIVE {
            assert_eq!(
                unknown,
                Some(Page {
                    text: daily_text(false, false).unwrap().into(),
                    stderr: false,
                    exit: Exit::Error,
                    lead: Some("Unknown command: nope\n".to_string()),
                })
            );
            assert_eq!(
                retired,
                Some(Page {
                    text: crate::shell_words::of("Error: 'who' is retired. Use instead: k2 connections list\n").into(),
                    stderr: true,
                    exit: Exit::Error,
                    lead: None,
                })
            );
        } else {
            assert_eq!((unknown, retired), (None, None));
        }
        // No port or no token: the gate's, always.
        for no in [
            prelude(false, true, false, false),
            prelude(true, false, false, false),
        ] {
            assert_eq!(
                composed_page(Composed::Deprecated, &["help-deprecated"], &no, &env, never),
                None
            );
            assert_eq!(unknown_page(&["who"], &no, &env, never), None);
        }
        // HOOK_SOCK set and a word whose tool is an id tool: the shell's
        // session checks.
        let sock = prelude(true, true, true, true);
        assert!(tools::is_id(tools::tool_id("fs", "")));
        assert!(
            !crate::route::TABLE.iter().any(|n| n.names("fs")),
            "fs has an arm now"
        );
        assert_eq!(unknown_page(&["fs"], &sock, &env, never), None);
        assert_eq!(
            unknown_page(
                &["nope", "x"],
                &prelude(true, true, false, true),
                &env,
                never
            ),
            unknown_page(&["nope", "x"], &owner, &env, never)
        );
    }
}
