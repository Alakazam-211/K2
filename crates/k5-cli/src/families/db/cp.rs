//! The `db` verbs that go through the shell's compute library
//! (`cli/src/compute-lib.sh`, `_compute_send`) rather than `_db_py`:
//! `versions-access`, `cluster create`, `cluster restart`, `cluster
//! archive`, the point-in-time verbs (`cluster basebackup`, `backups`,
//! `restore`, `restore-drill`, `switch`, `drop-drill`), `create --cluster`
//! (all `_db_named_post`) and `upgrade`, as `cmd_db` answers them
//! (`cli/src/db-store.sh`).
//!
//! - The requests are [`Client::compute_send`]'s: the cell socket first
//!   when there is a passport with a live one, then TCP. `versions-access`
//!   goes over TCP only (`_compute_call … tcp`). The POSTs to
//!   `/cli/db/clusters`, `/cli/db/clusters/archive` and `/cli/db/upgrade`
//!   may take 900 s (`K2_CP_MAX_TIME=900`); a base backup, the backups
//!   list, a restore and a drill 21900 s, and a confirmed switch 3600 s
//!   (`_db_named_post`'s fifth word). Every answer's `permission` object
//!   is noted for the EXIT trap (`_compute_split`).
//! - `cluster switch` without `--yes` shows the moment and what is lost,
//!   then asks a person at a terminal (stdin and stdout, no `--json`) to
//!   type the database's name, and otherwise stops with `confirm_needed`,
//!   exit 2. Only a confirmed switch sends `yes`.
//! - The bodies are `_compute_json`'s ([`Body`]): the keys in the order
//!   given, an empty value left out, printed as `json.dumps` prints.
//! - `_compute_fail` (`versions-access`, `upgrade --status`) is
//!   [`crate::spec::run::fail_line`]: one JSON line on stderr, exit 2 for
//!   400 and 413, else 3. `_db_named_post` and the upgrade POST print
//!   their own refusal lines.
//! - The Python readers on the right of `printf '%s' "$_CP_BODY" |` are
//!   copied line for line; where one raises, its traceback (`python3 -c`)
//!   is printed and the command ends with 1 (`set -e`).
//! - `upgrade` (not `--no-wait`, not a check) watches the move as the
//!   shell does: every 3 s a `GET /cli/db/upgrade?db=<name>`, a step line
//!   on stderr each time it changes, until the move ends (0 when it
//!   succeeded, 3 when it was aborted or rolled back, else 1). An answer
//!   that is not 200 is asked again, as the shell's `continue` does.
//!
//! The binary leaves these to the shell ([`shells`]): `_K2_REFUSAL_AREA`
//! or `_K2_NOANSWER_SOFT` set (the shell's internals),
//! and `K2_CP_MAX_TIME` set for `versions-access` (the one call here that
//! reads it). `_CP_404_EXIT` is not one: nothing in the shell reads it.

use super::py::{dumps_ascii, obj};
use super::{is_major, usage, Form, Words};
use crate::exit::Exit;
use crate::families::{py_get, py_iter, raised, s, Raise, Shown};
use crate::out::json::{self, Options, Text, Value};
use crate::out::pylib::json::loads;
use crate::out::pylib::ops::{contains, index, join, py_eq};
use crate::out::{self, py};
use crate::prelude::Closing;
use crate::prompt;
use crate::spec::run as spec_run;
use crate::transport::client::Auth;
use crate::transport::encode::quote;
use crate::transport::{permission, Channel, Client, Error, Response};
use k2_client::{cli_name, product_name};
use std::time::Duration;

/// `K2_CP_MAX_TIME=900` before `_compute_send POST`.
const LONG_POST: Duration = Duration::from_secs(900);

/// `_db_named_post … 21900`: a base backup, the backups list, a restore
/// and a drill wait for the whole replay (the daemon caps it at 6 h).
const REPLAY_POST: Duration = Duration::from_secs(21900);

/// `_db_named_post … 3600`: a confirmed switch.
const SWITCH_POST: Duration = Duration::from_secs(3600);

/// `sleep 3` between the watch's asks.
pub const WATCH_PAUSE: Duration = Duration::from_secs(3);

/// The hint a reader prints for an empty answer.
const NO_ANSWER: &str = concat!("no answer from the ", product_name!(), " daemon");

const VA_USAGE: &str = concat!(
    cli_name!(),
    " db versions-access on|off [--workspace WS] [--json]"
);
const CC_UNEXPECTED: &str = concat!(
    " — ",
    cli_name!(),
    " db cluster create <major> --name <name> [--port <port>] [--wal-archive]"
);
const CC_MAJOR: &str = concat!(
    cli_name!(),
    " db cluster create <major> --name <name> (e.g. ",
    cli_name!(),
    " db cluster create 17 --name feedback)"
);
const CC_NAME: &str = concat!(cli_name!(), " db cluster create <major> --name <name>");
const CR_NAME: &str = concat!(cli_name!(), " db cluster restart <name>");
const CA_USAGE: &str = concat!(cli_name!(), " db cluster archive <name> on|off");
const CLUSTER_USAGE: &str = concat!(
    cli_name!(),
    " db cluster create <major> --name <name> [--port <port>] [--wal-archive] | ",
    cli_name!(),
    " db cluster restart <name> | ",
    cli_name!(),
    " db cluster archive <name> on|off | ",
    cli_name!(),
    " db cluster basebackup|backups <name> | ",
    cli_name!(),
    " db cluster restore <name> --to <time> --as <new> | ",
    cli_name!(),
    " db cluster restore-drill <name> [--to <time>] | ",
    cli_name!(),
    " db cluster drop-drill <name> | ",
    cli_name!(),
    " db cluster switch <db> --to <cluster> [--yes]"
);
const RESTORE_UNEXPECTED: &str = concat!(
    " — ",
    cli_name!(),
    " db cluster restore <name> --to <time> --as <new-name> | ",
    cli_name!(),
    " db cluster restore-drill <name> [--to <time>]"
);
const RESTORE_NEEDS: &str = concat!(
    cli_name!(),
    " db cluster restore <name> --to <time> --as <new-name> (a new cluster beside the old one; never in place)"
);
const DRILL_NO_AS: &str =
    "restore-drill takes no --as (the drill cluster is <name>_drill, removed after)";
const SWITCH_USAGE: &str = concat!(
    cli_name!(),
    " db cluster switch <db> --to <cluster> [--yes]"
);
const DROP_USAGE: &str = concat!(cli_name!(), " db cluster drop-drill <name> [--major <M>]");
const SWITCH_CONFIRM: &str =
    "nothing changed: read the moment and what is lost above, then run it again with --yes";
const CREATE_CLUSTER_USAGE: &str = concat!(
    cli_name!(),
    " db create --cluster takes --name, --id and --major only (no --test, no --db-access)"
);
const STATUS_USAGE: &str = concat!(cli_name!(), " db upgrade <db> --status");

/// What a compute verb asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// `versions-access on|off`.
    VersionsAccess { on: bool, json: bool },
    /// `_db_named_post`.
    Named(Named),
    /// `upgrade`.
    Upgrade(Upgrade),
    /// `browse`, `list --all`, `request-read` and `requests`
    /// ([`super::read`]).
    Read(super::read::Ask),
}

/// `_db_named_post`'s `what`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    /// `cluster create`.
    Cluster,
    /// `cluster restart`.
    Restart,
    /// `cluster archive` (`POST /cli/db/clusters/archive`).
    Archive,
    /// `create --cluster`.
    CreateDb,
    /// `cluster basebackup` (`pitr-basebackup`).
    Basebackup,
    /// `cluster backups` (`pitr-backups`).
    Backups,
    /// `cluster restore` (`pitr-restore`).
    Restore,
    /// `cluster restore-drill` (`pitr-drill`).
    Drill,
    /// `cluster switch` (`pitr-switch`).
    Switch,
    /// `cluster drop-drill` (`pitr-drop`).
    DropDrill,
}

/// A `POST /cli/db/clusters`: the words, as the shell holds them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub what: What,
    pub json: bool,
    pub cluster: String,
    pub name: String,
    pub id: String,
    pub major: String,
    pub port: String,
    pub wal: bool,
    /// `cluster archive`'s `on` or `off`.
    pub archive: String,
    /// `cluster switch`'s database.
    pub db: String,
    /// `--to`: a restore's moment, or the cluster a switch goes to.
    pub to: String,
    /// `cluster restore`'s `--as`.
    pub as_name: String,
    /// `cluster switch --yes`.
    pub yes: bool,
}

impl Named {
    fn new(what: What) -> Named {
        Named {
            what,
            json: false,
            cluster: String::new(),
            name: String::new(),
            id: String::new(),
            major: String::new(),
            port: String::new(),
            wal: false,
            archive: String::new(),
            db: String::new(),
            to: String::new(),
            as_name: String::new(),
            yes: false,
        }
    }
}

/// `upgrade`'s words.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Upgrade {
    pub json: bool,
    pub db: String,
    pub app: String,
    pub all: bool,
    pub all_ws: bool,
    pub to: String,
    pub check: bool,
    pub rollback: bool,
    pub yes: bool,
    pub forget: bool,
    pub force_now: bool,
    pub now: bool,
    pub adopted: bool,
    pub ack: bool,
    pub no_wait: bool,
    pub live: bool,
    pub switch: bool,
    pub abort: bool,
    pub prep: String,
    pub rif: bool,
    pub status: bool,
}

fn cp(ask: Ask) -> Form {
    Form::Cp(Box::new(ask))
}

/// `versions-access`: its words after the verb.
pub fn versions_access(a: &mut Words) -> Result<Form, Form> {
    let action = a.at(0);
    a.shift(1);
    let mut json = false;
    while let Some(w) = a.first() {
        match w {
            "--json" => json = true,
            _ => return Err(usage(VA_USAGE)),
        }
        a.shift(1);
    }
    match action {
        "on" | "off" => Ok(cp(Ask::VersionsAccess {
            on: action == "on",
            json,
        })),
        _ => Err(usage(VA_USAGE)),
    }
}

/// `cluster <op>`: its words after the verb.
pub fn cluster(a: &mut Words) -> Result<Form, Form> {
    let op = a.at(0);
    a.shift(1);
    match op {
        "create" => {
            let mut k = Named::new(What::Cluster);
            k.major = a.at(0).to_string();
            a.shift(1);
            while let Some(w) = a.first() {
                match w {
                    "--json" => {
                        k.json = true;
                        a.shift(1);
                    }
                    "--name" => k.name = a.value()?.to_string(),
                    "--port" => k.port = a.value()?.to_string(),
                    "--wal-archive" => {
                        k.wal = true;
                        a.shift(1);
                    }
                    _ if w.starts_with("--name=") => {
                        k.name = w["--name=".len()..].to_string();
                        a.shift(1);
                    }
                    _ if w.starts_with("--port=") => {
                        k.port = w["--port=".len()..].to_string();
                        a.shift(1);
                    }
                    _ => return Err(usage(format!("unexpected '{w}'{CC_UNEXPECTED}"))),
                }
            }
            if !is_major(&k.major) {
                return Err(usage(CC_MAJOR));
            }
            if k.name.is_empty() {
                return Err(usage(CC_NAME));
            }
            if !k.port.is_empty() && !is_named_port(&k.port) {
                return Err(usage("--port takes a port in 5433-5449"));
            }
            Ok(cp(Ask::Named(k)))
        }
        "restart" => {
            let mut k = Named::new(What::Restart);
            k.name = a.at(0).to_string();
            a.shift(1);
            while let Some(w) = a.first() {
                match w {
                    "--json" => k.json = true,
                    _ => return Err(usage(format!("unexpected '{w}'"))),
                }
                a.shift(1);
            }
            if k.name.is_empty() {
                return Err(usage(CR_NAME));
            }
            Ok(cp(Ask::Named(k)))
        }
        "archive" => {
            // The name, then the state, each `"${1:-}"; shift`; then the
            // loop; then the name's check and the state's.
            let mut k = Named::new(What::Archive);
            k.name = a.at(0).to_string();
            a.shift(1);
            k.archive = a.at(0).to_string();
            a.shift(1);
            while let Some(w) = a.first() {
                match w {
                    "--json" => k.json = true,
                    _ => return Err(usage(format!("unexpected '{w}' — {CA_USAGE}"))),
                }
                a.shift(1);
            }
            if k.name.is_empty() || k.name.starts_with('-') {
                return Err(usage(CA_USAGE));
            }
            if !matches!(k.archive.as_str(), "on" | "off") {
                return Err(usage(format!("{CA_USAGE} (got '{}')", k.archive)));
            }
            Ok(cp(Ask::Named(k)))
        }
        "basebackup" | "backups" => {
            let mut k = Named::new(if op == "basebackup" {
                What::Basebackup
            } else {
                What::Backups
            });
            k.name = a.at(0).to_string();
            a.shift(1);
            let words = format!("{} db cluster {op} <name>", cli_name!());
            while let Some(w) = a.first() {
                match w {
                    "--json" => k.json = true,
                    _ => return Err(usage(format!("unexpected '{w}' — {words}"))),
                }
                a.shift(1);
            }
            if k.name.is_empty() || k.name.starts_with('-') {
                return Err(usage(words));
            }
            Ok(cp(Ask::Named(k)))
        }
        "restore" | "restore-drill" => {
            let mut k = Named::new(if op == "restore" {
                What::Restore
            } else {
                What::Drill
            });
            k.name = a.at(0).to_string();
            a.shift(1);
            while let Some(w) = a.first() {
                match w {
                    "--json" => {
                        k.json = true;
                        a.shift(1);
                    }
                    "--to" => k.to = a.value()?.to_string(),
                    "--as" => k.as_name = a.value()?.to_string(),
                    _ if w.starts_with("--to=") => {
                        k.to = w["--to=".len()..].to_string();
                        a.shift(1);
                    }
                    _ if w.starts_with("--as=") => {
                        k.as_name = w["--as=".len()..].to_string();
                        a.shift(1);
                    }
                    _ => return Err(usage(format!("unexpected '{w}'{RESTORE_UNEXPECTED}"))),
                }
            }
            if k.name.is_empty() || k.name.starts_with('-') {
                return Err(usage(format!("{} db cluster {op} <name>", cli_name!())));
            }
            if k.what == What::Restore {
                if k.to.is_empty() || k.as_name.is_empty() {
                    return Err(usage(RESTORE_NEEDS));
                }
            } else if !k.as_name.is_empty() {
                return Err(usage(DRILL_NO_AS));
            }
            Ok(cp(Ask::Named(k)))
        }
        "switch" => {
            let mut k = Named::new(What::Switch);
            k.db = a.at(0).to_string();
            a.shift(1);
            while let Some(w) = a.first() {
                match w {
                    "--json" => {
                        k.json = true;
                        a.shift(1);
                    }
                    "--to" => k.to = a.value()?.to_string(),
                    _ if w.starts_with("--to=") => {
                        k.to = w["--to=".len()..].to_string();
                        a.shift(1);
                    }
                    "--yes" => {
                        k.yes = true;
                        a.shift(1);
                    }
                    _ => return Err(usage(format!("unexpected '{w}' — {SWITCH_USAGE}"))),
                }
            }
            if k.db.is_empty() || k.db.starts_with('-') || k.to.is_empty() {
                return Err(usage(SWITCH_USAGE));
            }
            Ok(cp(Ask::Named(k)))
        }
        "drop-drill" => {
            let mut k = Named::new(What::DropDrill);
            k.name = a.at(0).to_string();
            a.shift(1);
            while let Some(w) = a.first() {
                match w {
                    "--json" => {
                        k.json = true;
                        a.shift(1);
                    }
                    "--major" => k.major = a.value()?.to_string(),
                    _ if w.starts_with("--major=") => {
                        k.major = w["--major=".len()..].to_string();
                        a.shift(1);
                    }
                    _ => return Err(usage(format!("unexpected '{w}' — {DROP_USAGE}"))),
                }
            }
            if k.name.is_empty() || k.name.starts_with('-') {
                return Err(usage(DROP_USAGE));
            }
            if !k.major.is_empty() && !is_major(&k.major) {
                return Err(usage("--major takes a Postgres major (e.g. 17)"));
            }
            Ok(cp(Ask::Named(k)))
        }
        _ => Err(usage(CLUSTER_USAGE)),
    }
}

/// `case "$c_port" in 54[3-4][0-9])`.
fn is_named_port(p: &str) -> bool {
    let b = p.as_bytes();
    b.len() == 4
        && b[0] == b'5'
        && b[1] == b'4'
        && matches!(b[2], b'3' | b'4')
        && b[3].is_ascii_digit()
}

/// `create --cluster <c>`: the loop's values, after it.
pub fn create_db(
    json: bool,
    cluster: &str,
    name: &str,
    id: &str,
    major: &str,
    test: bool,
    access: &str,
) -> Result<Form, Form> {
    if test || !access.is_empty() {
        return Err(usage(CREATE_CLUSTER_USAGE));
    }
    if !major.is_empty() && !is_major(major) {
        return Err(usage("--major takes a Postgres major, e.g. 16 or 17"));
    }
    let mut k = Named::new(What::CreateDb);
    k.json = json;
    k.cluster = cluster.to_string();
    k.name = name.to_string();
    k.id = id.to_string();
    k.major = major.to_string();
    Ok(cp(Ask::Named(k)))
}

/// `upgrade`: its words after the verb.
pub fn upgrade(a: &mut Words) -> Result<Form, Form> {
    let mut u = Upgrade::default();
    while let Some(w) = a.first() {
        let flag = |u: &mut Upgrade| -> bool {
            let slot = match w {
                "--json" => &mut u.json,
                "--all" => &mut u.all,
                "--all-workspace-dbs" => &mut u.all_ws,
                "--check" => &mut u.check,
                "--rollback" => &mut u.rollback,
                "--yes" => &mut u.yes,
                "--forget-old" => &mut u.forget,
                "--force-now" => &mut u.force_now,
                "--now" => &mut u.now,
                "--allow-adopted" => &mut u.adopted,
                "--acknowledge-failed" => &mut u.ack,
                "--no-wait" => &mut u.no_wait,
                "--live" => &mut u.live,
                "--switch" => &mut u.switch,
                "--abort" => &mut u.abort,
                "--replica-identity-full" => &mut u.rif,
                "--status" => &mut u.status,
                _ => return false,
            };
            *slot = true;
            true
        };
        if flag(&mut u) {
            a.shift(1);
            continue;
        }
        match w {
            "--app" => u.app = a.value()?.to_string(),
            "--to" => u.to = a.value()?.to_string(),
            "--prepare-live" => u.prep = a.value()?.to_string(),
            _ if w.starts_with("--to=") => {
                u.to = w["--to=".len()..].to_string();
                a.shift(1);
            }
            _ if w.starts_with("--prepare-live=") => {
                u.prep = w["--prepare-live=".len()..].to_string();
                a.shift(1);
            }
            _ if w.starts_with('-') => return Err(usage(format!("unexpected '{w}'"))),
            _ => {
                if !u.db.is_empty() {
                    return Err(usage("one database"));
                }
                u.db = w.to_string();
                a.shift(1);
            }
        }
    }
    if !u.to.is_empty() && !is_major(&u.to) {
        return Err(usage("--to takes a Postgres major, e.g. 17"));
    }
    if !u.prep.is_empty() && !is_major(&u.prep) {
        return Err(usage("--prepare-live takes a Postgres major, e.g. 16"));
    }
    if u.status && u.db.is_empty() {
        return Err(usage(STATUS_USAGE));
    }
    Ok(cp(Ask::Upgrade(u)))
}

/// Whether the shell answers `ask`, from the environment's names and
/// values: its compute library's internals, `K2_CP_MAX_TIME` for
/// `versions-access`, or a `K2_CP_MAX_TIME` the binary can't read as curl
/// does for `request-read`'s POST.
pub fn shells(
    ask: &Ask,
    vars: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> bool {
    let posts = matches!(ask, Ask::Read(super::read::Ask::RequestRead(_)));
    vars.into_iter().any(|(name, value)| {
        let odd_max =
            || crate::families::compute::writes::post_max_time(Some(value.clone())).is_none();
        let name = name.to_string_lossy();
        !value.is_empty()
            && (matches!(name.as_ref(), "_K2_REFUSAL_AREA" | "_K2_NOANSWER_SOFT")
                || (name == "K2_CP_MAX_TIME" && matches!(ask, Ask::VersionsAccess { .. }))
                || (name == "K2_CP_MAX_TIME" && posts && odd_max()))
    })
}

/// `_compute_json K2_CJ_<key>=<value> …`: the pairs in order, an empty
/// value left out.
#[derive(Debug, Default)]
pub struct Body {
    pairs: Vec<(Text, Value)>,
}

impl Body {
    /// `K2_CJ_<key>=<value>`.
    pub fn s(mut self, key: &str, v: &str) -> Body {
        if !v.is_empty() {
            self.pairs.push((Text::from(key), s(v)));
        }
        self
    }

    /// `K2_CJ_<key>_b=1` (`true`) or `=0` (`false`); left out when empty.
    pub fn b(mut self, key: &str, v: &str) -> Body {
        if !v.is_empty() {
            self.pairs.push((Text::from(key), Value::Bool(v == "1")));
        }
        self
    }

    /// `K2_CJ_<key>_b="$($flag && echo 1)"`: `true`, or nothing.
    pub fn flag(self, key: &str, on: bool) -> Body {
        self.b(key, if on { "1" } else { "" })
    }

    /// `K2_CJ_<key>_n=<digits>`: the callers' checks let only plain digits
    /// with no leading zero through.
    pub fn n(mut self, key: &str, v: &str) -> Body {
        if !v.is_empty() {
            self.pairs
                .push((Text::from(key), Value::Int(v.to_string())));
        }
        self
    }

    /// `print(json.dumps(out))`.
    pub fn text(self) -> String {
        dumps_ascii(&Value::Object(self.pairs))
    }
}

/// `_compute_ws ""`: this workspace, outside a session.
fn ws(client: &Client, project: &str) -> String {
    if matches!(client.auth, Auth::Passport { .. }) {
        String::new()
    } else {
        project.to_string()
    }
}

/// One verb's requests: the client and the EXIT trap's lines.
pub struct Cp<'a> {
    pub client: &'a mut Client,
    pub closing: &'a mut Closing,
}

impl Cp<'_> {
    /// `_compute_split "$(_compute_send …)"`: the status and the body.
    /// `Err`: a POST that may have been applied, or a session's TCP call
    /// that would carry the owner token: its line, exit 1.
    pub(super) fn send(
        &mut self,
        post: bool,
        path: &str,
        payload: &str,
        tcp: bool,
    ) -> Result<(String, Vec<u8>), Exit> {
        let r = self.client.compute_send(post, path, payload, tcp);
        if let Err(e @ (Error::MaybeApplied { .. } | Error::NoOwnerInSession { .. })) = &r {
            out::stderr_line(&e.to_string());
            return Err(Exit::Error);
        }
        let (status, body) =
            spec_run::split(&spec_run::raw(&r, self.client.refused_before_answer()));
        let noted = Response {
            status: 0,
            permission: permission::note(&body),
            body: body.clone(),
            channel: r.as_ref().map_or(Channel::Tcp, |x| x.channel),
            server_version: None,
        };
        let passport = self.client.passport().is_some();
        self.closing.answer(&noted, passport);
        Ok((status, body))
    }

    /// A POST with `K2_CP_MAX_TIME=900`.
    fn long_post(&mut self, path: &str, payload: &str) -> Result<(String, Vec<u8>), Exit> {
        self.post_waiting(path, payload, LONG_POST)
    }

    /// A POST with `K2_CP_MAX_TIME=<wait>`.
    fn post_waiting(
        &mut self,
        path: &str,
        payload: &str,
        wait: Duration,
    ) -> Result<(String, Vec<u8>), Exit> {
        let before = self.client.compute_post_max_time.replace(wait);
        let r = self.send(true, path, payload, false);
        self.client.compute_post_max_time = before;
        r
    }
}

/// Runs `ask` with `project` as `$PROJECT`: the exit.
pub fn run(cp: &mut Cp, project: &str, ask: &Ask) -> Exit {
    let r = match ask {
        Ask::VersionsAccess { on, json } => versions_access_send(cp, project, *on, *json),
        Ask::Named(k) => named_send(cp, project, k),
        Ask::Upgrade(u) => upgrade_send(cp, u),
        Ask::Read(r) => super::read::run(cp, r),
    };
    r.unwrap_or_else(|e| e)
}

/// `printf '%s\n' "$_CP_BODY"`.
pub(super) fn print_body(body: &[u8]) -> Exit {
    let mut text = body.to_vec();
    text.push(b'\n');
    match out::write_flushed(&mut std::io::stdout().lock(), &text) {
        Ok(()) => Exit::Ok,
        Err(e) => out::after_stdout_error(&e),
    }
}

/// `_compute_fail` (no refusal rows): its line, and its exit.
fn compute_fail(status: &str, body: &[u8]) -> Exit {
    out::stderr_line(&spec_run::fail_line(status, body));
    match status {
        "400" | "413" => Exit::Usage,
        _ => Exit::Refused,
    }
}

fn versions_access_send(cp: &mut Cp, project: &str, on: bool, json: bool) -> Result<Exit, Exit> {
    let body = Body::default()
        .s("workspace", &ws(cp.client, project))
        .s("toggle", "db_upgrade")
        .b("value", if on { "1" } else { "0" })
        .text();
    let (status, answer) = cp.send(true, "/cli/agent-access/set", &body, true)?;
    if status != "200" {
        return Ok(compute_fail(&status, &answer));
    }
    if json {
        return Ok(print_body(&answer));
    }
    Ok(va_show(&answer).print())
}

fn named_send(cp: &mut Cp, project: &str, k: &Named) -> Result<Exit, Exit> {
    let ws = ws(cp.client, project);
    let body = match k.what {
        What::CreateDb => Body::default()
            .s("op", "create-db")
            .s("project", &ws)
            .s("cluster", &k.cluster)
            .s("name", &k.name)
            .s("id", &k.id)
            .n("major", &k.major),
        What::Cluster => Body::default()
            .s("op", "create")
            .s("project", &ws)
            .n("major", &k.major)
            .s("name", &k.name)
            .n("port", &k.port)
            .flag("walArchive", k.wal),
        What::Restart => Body::default()
            .s("op", "restart")
            .s("project", &ws)
            .s("name", &k.name),
        What::Archive => Body::default()
            .s("project", &ws)
            .s("name", &k.name)
            .s("archive", &k.archive),
        What::Basebackup | What::Backups => Body::default()
            .s(
                "op",
                if k.what == What::Basebackup {
                    "basebackup"
                } else {
                    "backups"
                },
            )
            .s("project", &ws)
            .s("name", &k.name),
        What::Restore => Body::default()
            .s("op", "restore")
            .s("project", &ws)
            .s("name", &k.name)
            .s("to", &k.to)
            .s("as", &k.as_name),
        What::Drill => Body::default()
            .s("op", "restore-drill")
            .s("project", &ws)
            .s("name", &k.name)
            .s("to", &k.to),
        What::Switch => {
            return switch_send(cp, &ws, k);
        }
        What::DropDrill => Body::default()
            .s("op", "drop-drill")
            .s("project", &ws)
            .s("name", &k.name)
            .n("major", &k.major),
    }
    .text();
    let path = match k.what {
        What::Archive => "/cli/db/clusters/archive",
        _ => "/cli/db/clusters",
    };
    named_post(cp, path, &body, named_wait(k.what), k.what, k.json)
}

/// `_db_named_post`'s fifth word for `what` (a confirmed switch waits
/// [`SWITCH_POST`]).
fn named_wait(what: What) -> Duration {
    match what {
        What::Basebackup | What::Backups | What::Restore | What::Drill => REPLAY_POST,
        _ => LONG_POST,
    }
}

/// `_db_named_post <body> <as_json> <what> <path> <wait>`: the refusal
/// (exit 2 for 400, 1 for 404, else 3), the answer as it came
/// (`--json`), or the reader's lines and exit.
fn named_post(
    cp: &mut Cp,
    path: &str,
    body: &str,
    wait: Duration,
    what: What,
    json: bool,
) -> Result<Exit, Exit> {
    let (status, answer) = cp.post_waiting(path, body, wait)?;
    if status != "200" {
        let shown = named_fail(&answer);
        let exit = shown.print();
        if exit != Exit::Ok {
            return Ok(exit);
        }
        return Ok(match status.as_str() {
            "400" => Exit::Usage,
            "404" => Exit::Error,
            _ => Exit::Refused,
        });
    }
    if json {
        return Ok(print_body(&answer));
    }
    Ok(named_show(what, &answer).print())
}

/// `cluster switch`: the moment and what is lost first (no `yes`); with
/// no `--yes`, a person at a terminal types the database's name, or the
/// command stops there; then the switch itself.
fn switch_send(cp: &mut Cp, ws: &str, k: &Named) -> Result<Exit, Exit> {
    let base = || {
        Body::default()
            .s("op", "switch")
            .s("project", ws)
            .s("db", &k.db)
            .s("to", &k.to)
    };
    if !k.yes {
        let shown = named_post(
            cp,
            "/cli/db/clusters",
            &base().text(),
            named_wait(What::Switch),
            What::Switch,
            k.json,
        )?;
        if shown != Exit::Ok {
            return Ok(shown);
        }
        if prompt::stdin_is_tty() && prompt::stdout_is_tty() && !k.json {
            prompt::prompt(&format!("Type the database name ({}) to switch it: ", k.db));
            let typed = prompt::read_line(prompt::Echo::Shown, prompt::AtEof::Keep);
            if ifs_trim(typed.expose()) != k.db.as_bytes() {
                out::stderr_line(&super::py::err_line("not_confirmed", "nothing changed"));
                return Ok(Exit::Usage);
            }
        } else {
            out::stderr_line(&super::py::err_line("confirm_needed", SWITCH_CONFIRM));
            return Ok(Exit::Usage);
        }
    }
    let body = base().flag("yes", true).text();
    named_post(
        cp,
        "/cli/db/clusters",
        &body,
        SWITCH_POST,
        What::Switch,
        k.json,
    )
}

/// What `read -r v` (the default `IFS`) keeps of a line: the spaces,
/// tabs and newlines at either end taken off.
fn ifs_trim(line: &[u8]) -> &[u8] {
    let ws = |b: &u8| matches!(b, b' ' | b'\t' | b'\n');
    let start = line.iter().position(|b| !ws(b)).unwrap_or(line.len());
    let end = line.iter().rposition(|b| !ws(b)).map_or(start, |e| e + 1);
    &line[start..end]
}

fn upgrade_send(cp: &mut Cp, u: &Upgrade) -> Result<Exit, Exit> {
    if u.status {
        let path = format!("/cli/db/upgrade?db={}", quote(&u.db));
        let (status, answer) = cp.send(false, &path, "", false)?;
        if status != "200" {
            return Ok(compute_fail(&status, &answer));
        }
        if u.json {
            return Ok(print_body(&answer));
        }
        return Ok(status_show(&answer).print());
    }
    let body = Body::default()
        .s("db", &u.db)
        .s("app", &u.app)
        .flag("all", u.all)
        .n("to", &u.to)
        .flag("check", u.check)
        .flag("rollback", u.rollback)
        .flag("yes", u.yes)
        .flag("forgetOld", u.forget)
        .flag("forceNow", u.force_now)
        .flag("now", u.now)
        .flag("allowAdopted", u.adopted)
        .flag("acknowledgeFailed", u.ack)
        .flag("allWorkspaceDbs", u.all_ws)
        .flag("live", u.live)
        .flag("switch", u.switch)
        .flag("abort", u.abort)
        .n("prepareLive", &u.prep)
        .flag("replicaIdentityFull", u.rif)
        .text();
    let (status, answer) = cp.long_post("/cli/db/upgrade", &body)?;
    if status != "200" {
        let exit = upgrade_fail(&answer).print();
        if exit != Exit::Ok {
            return Ok(exit);
        }
        return Ok(if status == "400" {
            Exit::Usage
        } else {
            Exit::Refused
        });
    }
    let live_only = u.live && !u.check;
    if u.json
        && (u.no_wait
            || u.check
            || u.rollback
            || u.forget
            || u.ack
            || u.abort
            || !u.prep.is_empty()
            || live_only)
    {
        return Ok(print_body(&answer));
    }
    if live_only || u.abort || !u.prep.is_empty() {
        return Ok(live_show(&answer).print());
    }
    if u.check || u.rollback || u.forget || u.ack {
        return Ok(check_show(&answer).print());
    }
    let name = if u.db.is_empty() {
        match started(&answer) {
            Ok(n) => n,
            Err(r) => return Ok(raised(String::new(), String::new(), &r).print()),
        }
    } else {
        u.db.clone()
    };
    if u.no_wait {
        return Ok(print_body(&answer));
    }
    if u.switch {
        out::stderr_line(&format!(
            "switching {name} (writes pause a few seconds; the old copy stays 14 days)"
        ));
    } else {
        out::stderr_line(&format!(
            "moving {name} (the old copy stays 14 days; {} db upgrade {name} --rollback --yes)",
            cli_name!()
        ));
    }
    let path = format!("/cli/db/upgrade?db={}", quote(&name));
    let mut seen = String::new();
    loop {
        std::thread::sleep(WATCH_PAUSE);
        let (status, answer) = cp.send(false, &path, "", false)?;
        if status != "200" {
            continue;
        }
        let (stdout, shown) = poll(&answer, &seen, u.json);
        if !shown.stderr.is_empty() {
            let _ = out::write_flushed(&mut std::io::stderr().lock(), shown.stderr.as_bytes());
        }
        if shown.exit != Exit::Ok {
            return Ok(shown.exit);
        }
        let got = stdout.trim_end_matches('\n');
        match got {
            "end:succeeded" => return Ok(Exit::Ok),
            "end:aborted" | "end:rolled_back" => return Ok(Exit::Refused),
            _ if got.starts_with("end:") => return Ok(Exit::Error),
            _ if got.starts_with("seen:") => seen = got["seen:".len()..].to_string(),
            _ => {}
        }
    }
}

// The readers. Each is the shell's `python3 -c '…'`, line 1 its first.

/// A reader's output so far.
#[derive(Default)]
struct P {
    out: String,
    err: String,
}

impl P {
    fn print(&mut self, line: impl AsRef<str>) {
        self.out.push_str(line.as_ref());
        self.out.push('\n');
    }

    fn eprint(&mut self, line: impl AsRef<str>) {
        self.err.push_str(line.as_ref());
        self.err.push('\n');
    }

    fn done(self, r: Result<Exit, Raise>) -> Shown {
        match r {
            Ok(exit) => Shown {
                stdout: self.out,
                stderr: self.err,
                exit,
            },
            Err(e) => raised(self.out, self.err, &e),
        }
    }
}

/// `json.load(sys.stdin)` at `line`.
fn load(body: &[u8], line: u32) -> Result<Value, Raise> {
    loads(&String::from_utf8_lossy(body)).map_err(|f| Raise::at(line, f.last_line()))
}

/// `"%s" % x` for what `d.get(k)` gave.
fn st(x: Option<&Value>) -> String {
    x.map_or_else(|| "None".to_string(), py::str_of)
}

/// `d.get(k, default)` on a dict.
fn get_or(v: &Value, key: &str, default: Value, line: u32) -> Result<Value, Raise> {
    Ok(py_get(v, key, line)?.cloned().unwrap_or(default))
}

/// `x or default`.
fn or(x: Option<&Value>, default: Value) -> Value {
    x.filter(|v| py::truthy(v)).cloned().unwrap_or(default)
}

/// `text + v`, where `v` must be a string.
fn cat(text: &str, v: &Value, line: u32) -> Result<String, Raise> {
    match v {
        Value::Str(_) => Ok(format!("{text}{}", py::str_of(v))),
        other => Err(Raise::at(
            line,
            format!(
                "TypeError: can only concatenate str (not \"{}\") to str",
                py::type_name(other)
            ),
        )),
    }
}

fn not_subscriptable(v: &Value, line: u32) -> Raise {
    Raise::at(
        line,
        format!(
            "TypeError: '{}' object is not subscriptable",
            py::type_name(v)
        ),
    )
}

/// `v[n]` for an integer `n`.
fn nth(v: &Value, n: usize, line: u32) -> Result<Value, Raise> {
    match v {
        Value::Array(items) => items
            .get(n)
            .cloned()
            .ok_or_else(|| Raise::at(line, "IndexError: list index out of range")),
        Value::Str(t) => t
            .code_points()
            .get(n)
            .map(|cp| Value::Str(crate::families::code_point(*cp)))
            .ok_or_else(|| Raise::at(line, "IndexError: string index out of range")),
        Value::Object(_) => Err(Raise::at(line, format!("KeyError: {n}"))),
        other => Err(not_subscriptable(other, line)),
    }
}

/// `v[:n]`, walked by a `for`.
pub(super) fn head(v: &Value, n: usize, line: u32) -> Result<Vec<Value>, Raise> {
    match v {
        Value::Array(items) => Ok(items.iter().take(n).cloned().collect()),
        Value::Str(_) => Ok(py_iter(v, line)?.into_iter().take(n).collect()),
        // Python 3.12: a slice is hashable, so a dict looks it up as a key.
        Value::Object(_) => Err(Raise::at(line, format!("KeyError: slice(None, {n}, None)"))),
        other => Err(not_subscriptable(other, line)),
    }
}

/// `"%d" % (v >> 20)`.
fn mib(v: &Value, line: u32) -> Result<String, Raise> {
    match v {
        Value::Bool(_) => Ok("0".to_string()),
        Value::Int(d) => Ok(shr20(d)),
        other => Err(Raise::at(
            line,
            format!(
                "TypeError: unsupported operand type(s) for >>: '{}' and 'int'",
                py::type_name(other)
            ),
        )),
    }
}

/// An integer's digits shifted right by 20 bits (floor division by
/// 1048576, as Python's `>>`).
fn shr20(digits: &str) -> String {
    const D: u64 = 1 << 20;
    let (neg, mag) = match digits.strip_prefix('-') {
        Some(m) => (true, m),
        None => (false, digits),
    };
    let mut q = String::new();
    let mut rem: u64 = 0;
    for b in mag.bytes() {
        rem = rem * 10 + u64::from(b - b'0');
        let d = rem / D;
        rem %= D;
        if !(q.is_empty() && d == 0) {
            q.push(char::from(b'0' + d as u8));
        }
    }
    if q.is_empty() {
        q.push('0');
    }
    if neg && rem != 0 {
        // Toward minus infinity: one more in magnitude.
        let mut bytes = q.into_bytes();
        let mut i = bytes.len();
        loop {
            if i == 0 {
                bytes.insert(0, b'1');
                break;
            }
            i -= 1;
            if bytes[i] == b'9' {
                bytes[i] = b'0';
            } else {
                bytes[i] += 1;
                break;
            }
        }
        q = String::from_utf8(bytes).unwrap_or_default();
    }
    if neg && q != "0" {
        format!("-{q}")
    } else {
        q
    }
}

/// `print(json.dumps(...))`, on stderr.
fn refusal(p: &mut P, v: &Value) {
    p.eprint(dumps_ascii(v));
}

/// `_db_named_post`'s reader of a refusal (all on stderr).
fn named_fail(body: &[u8]) -> Shown {
    let mut p = P::default();
    let r = (|| -> Result<Exit, Raise> {
        let raw = String::from_utf8_lossy(body);
        let v = loads(&raw).unwrap_or_else(|_| {
            obj(vec![(
                "error",
                obj(vec![
                    ("code", s("daemon_unreachable")),
                    ("hint", hint_of(&raw)),
                ]),
            )])
        });
        let e = py_get(&v, "error", 5)?.cloned();
        let e = match e {
            Some(e @ Value::Object(_)) => e,
            other => {
                let code = or(other.as_ref(), s("error"));
                obj(vec![
                    ("code", code),
                    ("hint", get_or(&v, "hint", s(""), 6)?),
                ])
            }
        };
        let code = py_get(&e, "code", 7)?.cloned().unwrap_or(Value::Null);
        let hint = get_or(&e, "hint", s(""), 7)?;
        refusal(
            &mut p,
            &obj(vec![("error", obj(vec![("code", code), ("hint", hint)]))]),
        );
        Ok(Exit::Ok)
    })();
    p.done(r)
}

/// `raw[:200] or "no answer from the K2 daemon"`.
pub(super) fn hint_of(raw: &str) -> Value {
    let head: String = raw.chars().take(200).collect();
    s(if head.is_empty() { NO_ANSWER } else { &head })
}

/// `_db_named_post`'s reader of an answer.
fn named_show(what: What, body: &[u8]) -> Shown {
    let mut p = P::default();
    let r = (|| -> Result<Exit, Raise> {
        let v = load(body, 2)?;
        match what {
            What::Cluster => {
                let c = or(py_get(&v, "cluster", 5)?, Value::Object(Vec::new()));
                let f = |k: &str| -> Result<String, Raise> { Ok(st(py_get(&c, k, 6)?)) };
                let line = format!(
                    "cluster {} on port {} ({}, {})",
                    f("label")?,
                    f("port")?,
                    f("unit")?,
                    f("state")?
                );
                p.print(line);
                if py_get(&c, "walSpool", 7)?.is_some_and(py::truthy) {
                    let w = index(&c, "walSpool", 8)?;
                    p.print(format!(
                        "WAL archive: {} (a backup ships and prunes it)",
                        py::str_of(w)
                    ));
                }
                p.print(format!(
                    "next: {} db create --cluster {} --name <db>",
                    cli_name!(),
                    st(py_get(&c, "name", 9)?)
                ));
            }
            What::Restart => {
                p.print(format!("restarted {}", st(py_get(&v, "cluster", 11)?)));
            }
            What::Archive => {
                // Each `.get` at its line; only line 90's can raise (a `v`
                // that is no dict).
                let on = |k: &str, n: u32| -> Result<bool, Raise> {
                    Ok(py_get(&v, k, n)?.is_some_and(py::truthy))
                };
                let wal = on("walArchive", 90)?;
                let state = if wal { "on" } else { "off" };
                if !on("changed", 91)? {
                    let c = st(py_get(&v, "cluster", 92)?);
                    p.print(format!(
                        "WAL archiving on {c} is already {state} (nothing changed)"
                    ));
                } else {
                    let c = st(py_get(&v, "cluster", 94)?);
                    let when = if on("restarted", 94)? {
                        " (restarted)"
                    } else {
                        " (applies when it next starts)"
                    };
                    p.print(format!("WAL archiving on {c} is now {state}{when}"));
                }
                if on("walArchive", 95)? {
                    let spool = st(py_get(&v, "walSpool", 96)?);
                    p.print(format!("spool: {spool} (a backup ships and prunes it)"));
                } else if on("walSpoolKept", 97)? {
                    let spool = st(py_get(&v, "walSpool", 98)?);
                    p.print(format!("spool kept: {spool} (nothing in it was removed)"));
                }
            }
            What::Basebackup => basebackup_lines(&mut p, &v)?,
            What::Backups => backups_lines(&mut p, &v)?,
            What::Restore => {
                let f = |k: &str| -> Result<String, Raise> { Ok(st(py_get(&v, k, 41)?)) };
                let line = format!(
                    "restored {} to {} UTC as {} (port {}), from base backup {}",
                    f("restoredFrom")?,
                    f("target")?,
                    f("cluster")?,
                    f("port")?,
                    f("baseBackup")?
                );
                p.print(line);
                p.print(format!("next: {}", st(py_get(&v, "next", 42)?)));
            }
            What::Drill => return drill_lines(&mut p, &v),
            What::Switch => return switch_lines(&mut p, &v),
            What::DropDrill => {
                let d = or(py_get(&v, "dropped", 87)?, Value::Object(Vec::new()));
                if py_get(&d, "dropped", 88)?.is_some_and(py::truthy) {
                    let f = |k: &str| -> Result<String, Raise> { Ok(st(py_get(&d, k, 88)?)) };
                    let line = format!(
                        "removed {}/{} (restored from {})",
                        f("major")?,
                        f("name")?,
                        f("from")?
                    );
                    p.print(line);
                } else {
                    p.print("nothing to remove");
                }
            }
            What::CreateDb => {
                let name = st(py_get(&v, "name", 100)?);
                let cluster = or(py_get(&v, "cluster", 100)?, s("?"));
                p.print(format!("created {name} in {}", py::str_of(&cluster)));
                if py_get(&v, "existing", 101)?.is_some_and(py::truthy) {
                    p.print("(already there: same --id or name)");
                }
                if let Some(d) = py_get(&v, "dsn", 103)?.filter(|x| py::truthy(x)) {
                    p.print(format!("dsn: {}", py::str_of(d)));
                }
                if py_get(&v, "dsnHint", 105)?.is_some_and(py::truthy) {
                    let h = index(&v, "dsnHint", 106)?;
                    p.print(format!("no password shown; {}", py::str_of(h)));
                }
            }
        }
        Ok(Exit::Ok)
    })();
    p.done(r)
}

/// `x.get(k)` at `line`, true or not.
fn on(x: &Value, k: &str, line: u32) -> Result<bool, Raise> {
    Ok(py_get(x, k, line)?.is_some_and(py::truthy))
}

fn empty_dict() -> Value {
    Value::Object(Vec::new())
}

fn empty_list() -> Value {
    Value::Array(Vec::new())
}

/// `x in (None, True)`: missing, null, or equal to `True` (1 and 1.0 are).
fn none_or_true(x: Option<&Value>) -> bool {
    match x {
        None | Some(Value::Null) => true,
        Some(v) => py_eq(v, &Value::Bool(true)),
    }
}

/// `pitr-basebackup`'s lines (13 to 16).
fn basebackup_lines(p: &mut P, v: &Value) -> Result<(), Raise> {
    let b = or(py_get(v, "backup", 13)?, empty_dict());
    let stamp = st(py_get(&b, "stamp", 14)?);
    let cluster = st(py_get(v, "cluster", 14)?);
    let f = |k: &str| -> Result<String, Raise> { Ok(st(py_get(&b, k, 14)?)) };
    let line = format!(
        "base backup {stamp} of {cluster}: {} (WAL {}..{})",
        f("dir")?,
        f("startWal")?,
        f("endWal")?
    );
    p.print(line);
    if on(&b, "pruned", 15)? {
        let kept = st(py_get(&b, "kept", 16)?);
        let pruned = join(index(&b, "pruned", 16)?, ", ", 16)?;
        p.print(format!("removed (older than the newest {kept}): {pruned}"));
    }
    Ok(())
}

/// `pitr-backups`'s lines (18 to 39).
fn backups_lines(p: &mut P, v: &Value) -> Result<(), Raise> {
    let o = or(py_get(v, "onBox", 18)?, empty_dict());
    let r = or(py_get(v, "recorded", 19)?, empty_dict());
    let wal = or(py_get(&o, "wal", 20)?, empty_dict());
    let cluster = st(py_get(v, "cluster", 21)?);
    let archive = if on(&o, "walArchive", 21)? {
        "on"
    } else {
        "off"
    };
    p.print(format!("{cluster}  WAL archive {archive}"));
    let bases = or(py_get(&o, "baseBackups", 22)?, empty_list());
    for b in py_iter(&bases, 22)? {
        if on(&b, "complete", 23)? {
            let f = |k: &str| -> Result<String, Raise> { Ok(st(py_get(&b, k, 24)?)) };
            let line = format!(
                "  base {}  ended {}  {} bytes",
                f("stamp")?,
                f("endedAt")?,
                f("bytes")?
            );
            p.print(line);
        } else {
            let stamp = st(py_get(&b, "stamp", 26)?);
            p.print(format!(
                "  base {stamp}  unfinished (removed at the next backup)"
            ));
        }
    }
    if !on(&o, "baseBackups", 27)? {
        p.print("  no base backups yet");
    }
    let f = |k: &str| -> Result<String, Raise> { Ok(st(py_get(&wal, k, 29)?)) };
    let line = format!(
        "  WAL      {} files, {}..{}, newest archived {}",
        f("count")?,
        f("first")?,
        f("last")?,
        f("newestAt")?
    );
    p.print(line);
    if on(&wal, "gap", 30)? {
        let gap = py::str_of(index(&wal, "gap", 31)?);
        p.print(format!(
            "  GAP      segment {gap} is missing: a restore cannot pass it"
        ));
    }
    if on(&o, "restorableFrom", 32)? {
        let from = st(py_get(&o, "restorableFrom", 33)?);
        let to = st(py_get(&o, "restorableTo", 33)?);
        p.print(format!("restorable from {from} to {to} (UTC)"));
    } else {
        p.print("not restorable yet (a base backup and the WAL after it are needed)");
    }
    let at = or(py_get(&r, "lastBasebackupAt", 36)?, s("never"));
    let tail = if none_or_true(py_get(&r, "lastBasebackupOk", 36)?) {
        String::new()
    } else {
        format!(" (FAILED: {})", st(py_get(&r, "lastBasebackupNote", 36)?))
    };
    p.print(format!("last base backup: {}{tail}", py::str_of(&at)));
    let at = or(py_get(&r, "lastDrillAt", 37)?, s("never"));
    let tail = if none_or_true(py_get(&r, "lastDrillOk", 37)?) {
        ""
    } else {
        " (FAILED)"
    };
    p.print(format!("last drill: {}{tail}", py::str_of(&at)));
    if on(&r, "drillWarning", 38)? {
        let w = py::str_of(index(&r, "drillWarning", 39)?);
        p.print(format!("warning: {w}"));
    }
    Ok(())
}

/// `pitr-drill`'s lines (44 to 62): exit 1 when the drill failed.
fn drill_lines(p: &mut P, v: &Value) -> Result<Exit, Raise> {
    let cluster = st(py_get(v, "cluster", 44)?);
    let target = st(py_get(v, "target", 44)?);
    let verdict = if on(v, "ok", 44)? { "PASS" } else { "FAIL" };
    p.print(format!("drill of {cluster} to {target} UTC: {verdict}"));
    match py_get(v, "markers", 45)? {
        None | Some(Value::Null) => {}
        Some(m) => {
            let before = if on(m, "before", 47)? {
                "present"
            } else {
                "MISSING"
            };
            let after = if on(m, "after", 47)? {
                "PRESENT"
            } else {
                "absent"
            };
            p.print(format!(
                "  markers  before the moment: {before}, after it: {after}"
            ));
        }
    }
    let dbs = or(py_get(v, "databases", 48)?, empty_list());
    for d in py_iter(&dbs, 48)? {
        let f = |k: &str| -> Result<String, Raise> { Ok(st(py_get(&d, k, 49)?)) };
        let mut line = format!(
            "  {}  {} tables, {} rows",
            f("database")?,
            f("tables")?,
            f("rows")?
        );
        if let Some(m) = py_get(&d, "rowsMatch", 50)? {
            line.push_str(if py::truthy(m) {
                ", rows match the moment"
            } else {
                ", ROWS DIFFER"
            });
        }
        p.print(line);
        let diffs = or(py_get(&d, "diffs", 53)?, empty_list());
        for x in py_iter(&diffs, 53)? {
            let f = |k: &str| -> Result<String, Raise> { Ok(st(py_get(&x, k, 54)?)) };
            let line = format!(
                "    {}: {} at the moment, {} restored",
                f("table")?,
                f("atTheMoment")?,
                f("restored")?
            );
            p.print(line);
        }
    }
    let missing = or(py_get(v, "missingDatabases", 55)?, empty_list());
    for d in py_iter(&missing, 55)? {
        p.print(format!("  MISSING database {}", py::str_of(&d)));
    }
    p.print(format!("  storage  {}", st(py_get(v, "storageCheck", 57)?)));
    let drill = st(py_get(v, "drillCluster", 58)?);
    let gone = if on(v, "dropped", 58)? {
        "removed"
    } else {
        "NOT removed"
    };
    p.print(format!("  drill cluster {drill} {gone}"));
    if on(v, "hint", 59)? {
        p.print(format!("hint: {}", py::str_of(index(v, "hint", 60)?)));
    }
    if !on(v, "ok", 61)? {
        return Ok(Exit::Error);
    }
    Ok(Exit::Ok)
}

/// `pitr-switch`'s lines (64 to 85): the moment and what is lost when the
/// daemon asks for a confirm, else the switch (exit 1 when it failed).
fn switch_lines(p: &mut P, v: &Value) -> Result<Exit, Raise> {
    let apps = |line: u32| -> Result<Vec<Value>, Raise> {
        py_iter(&or(py_get(v, "apps", line)?, empty_list()), line)
    };
    if on(v, "needsConfirm", 64)? {
        let f = |k: &str, n: u32| -> Result<String, Raise> { Ok(st(py_get(v, k, n)?)) };
        let line = format!(
            "switch {}: {} -> {} ({})",
            f("db", 65)?,
            f("from", 65)?,
            f("to", 65)?,
            f("kind", 65)?
        );
        p.print(line);
        p.print(format!("moment: {} UTC", f("moment", 66)?));
        p.print(format!("lost: {}", f("lost", 67)?));
        for a in apps(68)? {
            let app = st(py_get(&a, "app", 69)?);
            let as_ = st(py_get(&a, "as", 69)?);
            p.print(format!(
                "App {app} ({}) is connected again on {} and re-hosted",
                as_,
                f("to", 69)?
            ));
        }
        return Ok(Exit::Ok);
    }
    let f = |k: &str| -> Result<String, Raise> { Ok(st(py_get(v, k, 71)?)) };
    let line = format!(
        "switched {}: {} -> {} ({}; data as at {} UTC)",
        f("db")?,
        f("from")?,
        f("to")?,
        f("kind")?,
        f("moment")?
    );
    p.print(line);
    for a in apps(72)? {
        if on(&a, "ok", 73)? {
            let app = st(py_get(&a, "app", 74)?);
            let as_ = st(py_get(&a, "as", 74)?);
            p.print(format!(
                "  App {app} ({}): connected on the new cluster",
                as_
            ));
        } else {
            let g = |k: &str| -> Result<String, Raise> { Ok(st(py_get(&a, k, 76)?)) };
            let line = format!(
                "  App {} ({}): FAILED {}: {}",
                g("app")?,
                g("as")?,
                g("error")?,
                g("hint")?
            );
            p.print(line);
        }
    }
    let set = join(&or(py_get(v, "loginsSet", 77)?, empty_list()), ", ", 77)?;
    p.print(format!("  logins set: {set}"));
    if on(v, "loginsNotSet", 78)? {
        let not_set = join(index(v, "loginsNotSet", 79)?, ", ", 79)?;
        p.print(format!(
            "  logins NOT set (no secret {} holds): {not_set}",
            product_name!()
        ));
    }
    if let Some(arc) = py_get(v, "archive", 80)?.filter(|x| py::truthy(x)) {
        p.print(format!("  archive: {}", dumps_ascii(arc)));
    }
    p.print(format!("rollback: {}", st(py_get(v, "rollback", 83)?)));
    if !on(v, "ok", 84)? {
        return Ok(Exit::Error);
    }
    Ok(Exit::Ok)
}

/// `versions-access`'s reader.
fn va_show(body: &[u8]) -> Shown {
    let mut p = P::default();
    let r = (|| -> Result<Exit, Raise> {
        let v = load(body, 2)?;
        let on = py::truthy(index(&v, "agentsCanUpgradePostgres", 3)?);
        let ws = py::str_of(index(&v, "workspace", 4)?);
        p.print(format!(
            "Let this agent manage Postgres versions: {} for {ws}{}",
            if on { "on" } else { "off" },
            if on {
                " (check, move, roll back and create --major on its own and its Apps databases; each act is in Access Audit; deleting the old copy stays yours)"
            } else {
                ""
            }
        ));
        Ok(Exit::Ok)
    })();
    p.done(r)
}

/// The upgrade POST's reader of a refusal (on stderr).
fn upgrade_fail(body: &[u8]) -> Shown {
    let mut p = P::default();
    let r = (|| -> Result<Exit, Raise> {
        let raw = String::from_utf8_lossy(body);
        let v = loads(&raw).unwrap_or_else(|_| {
            obj(vec![
                ("error", s("daemon_unreachable")),
                ("hint", hint_of(&raw)),
            ])
        });
        let error = py_get(&v, "error", 5)?.cloned().unwrap_or(Value::Null);
        let hint = get_or(&v, "hint", s(""), 5)?;
        refusal(&mut p, &obj(vec![("error", error), ("hint", hint)]));
        Ok(Exit::Ok)
    })();
    p.done(r)
}

/// `upgrade --status`'s reader.
fn status_show(body: &[u8]) -> Shown {
    let mut p = P::default();
    let r = (|| -> Result<Exit, Raise> {
        let v = load(body, 2)?;
        let live = or(py_get(&v, "live", 3)?, Value::Array(Vec::new()));
        for r in py_iter(&live, 3)? {
            let t = or(py_get(&r, "tables", 4)?, Value::Object(Vec::new()));
            let lag = py_get(&r, "lagBytes", 5)?.cloned().unwrap_or(Value::Null);
            let db = py::str_of(index(&r, "db", 6)?);
            let from = py::str_of(index(&r, "from", 6)?);
            let to = py::str_of(index(&r, "to", 6)?);
            let state = index(&r, "state", 6)?.clone();
            let ready = st(py_get(&t, "ready", 6)?);
            let total = st(py_get(&t, "total", 6)?);
            let lag = if lag == Value::Null {
                "-".to_string()
            } else {
                format!("{} MiB", mib(&lag, 7)?)
            };
            let wal = or(py_get(&r, "walStatus", 7)?, s("-"));
            p.print(format!(
                "live {db}: Postgres {from} → {to}, {}; tables {ready}/{total}; lag {lag}; WAL {}",
                py::str_of(&state),
                py::str_of(&wal)
            ));
            if py_get(&r, "lastError", 8)?.is_some_and(py::truthy) {
                p.print(cat("  ", index(&r, "lastError", 8)?, 8)?);
            }
            if py_eq(index(&r, "state", 9)?, &s("streaming")) {
                p.print(format!(
                    "  ready: {} db upgrade {} --switch (or --abort)",
                    cli_name!(),
                    py::str_of(index(&r, "db", 9)?)
                ));
            }
        }
        let moves = or(py_get(&v, "moves", 10)?, Value::Array(Vec::new()));
        for m in head(&moves, 3, 10)? {
            let kind = get_or(&m, "kind", s("move"), 11)?;
            let method = get_or(&m, "method", s("copy"), 11)?;
            let f = |k: &str| -> Result<String, Raise> { Ok(st(py_get(&m, k, 11)?)) };
            let (from, to, state, step) = (f("from")?, f("to")?, f("state")?, f("step")?);
            let tail = if py_get(&m, "lastError", 12)?.is_some_and(py::truthy) {
                cat("  ", index(&m, "lastError", 12)?, 12)?
            } else {
                String::new()
            };
            p.print(format!(
                "{} {} {from} → {to}: {state} ({step}){tail}",
                py::str_of(&kind),
                py::str_of(&method)
            ));
        }
        let any = py_get(&v, "live", 13)?.is_some_and(py::truthy)
            || py_get(&v, "moves", 13)?.is_some_and(py::truthy);
        if !any {
            p.print("no moves and no live move for this database");
        }
        Ok(Exit::Ok)
    })();
    p.done(r)
}

/// The reader of a live move started, aborted, or a cluster prepared.
fn live_show(body: &[u8]) -> Shown {
    let mut p = P::default();
    let r = (|| -> Result<Exit, Raise> {
        let v = load(body, 2)?;
        let r = py_get(&v, "live", 3)?.cloned();
        match r.filter(py::truthy) {
            Some(r) => {
                let f = |k: &str| -> Result<String, Raise> { Ok(py::str_of(index(&r, k, 5)?)) };
                let line = format!(
                    "live move of {}: Postgres {} → {}, {}",
                    f("db")?,
                    f("from")?,
                    f("to")?,
                    f("state")?
                );
                p.print(line);
                let state = index(&r, "state", 6)?;
                if py_eq(state, &s("syncing")) || py_eq(state, &s("streaming")) {
                    p.print("copying while it serves; schema changes wait until the switch (at most 7 days)");
                    let db = py::str_of(index(&r, "db", 8)?);
                    p.print(format!(
                        "watch: {c} db upgrade {db} --status; then {c} db upgrade {db} --switch (or --abort)",
                        c = cli_name!()
                    ));
                } else if py_get(&r, "lastError", 9)?.is_some_and(py::truthy) {
                    p.print(cat("  ", index(&r, "lastError", 10)?, 10)?);
                }
            }
            None => {
                let major = st(py_get(&v, "major", 12)?);
                let wal = st(py_get(&v, "walLevel", 12)?);
                let restarted = py_get(&v, "restarted", 12)?.is_some_and(py::truthy);
                p.print(format!(
                    "Postgres {major}: wal_level {wal}{}",
                    if restarted {
                        " (restarted once)"
                    } else {
                        " (nothing restarted)"
                    }
                ));
            }
        }
        Ok(Exit::Ok)
    })();
    p.done(r)
}

/// `mark.get(level, level)`.
fn mark(level: &Value, line: u32) -> Result<String, Raise> {
    match level {
        Value::Array(_) | Value::Object(_) => Err(Raise::at(
            line,
            format!("TypeError: unhashable type: '{}'", py::type_name(level)),
        )),
        Value::Str(t) => Ok(match t.as_str() {
            Some("ok") => "ok    ".to_string(),
            Some("warn") => "warn  ".to_string(),
            Some("refuse") => "REFUSE".to_string(),
            _ => py::str_of(level),
        }),
        other => Ok(py::str_of(other)),
    }
}

/// The reader of a check, a rollback, a forget or an acknowledge.
fn check_show(body: &[u8]) -> Shown {
    let mut p = P::default();
    let r = (|| -> Result<Exit, Raise> {
        let v = load(body, 2)?;
        let mut refused = false;
        let checks = get_or(&v, "check", Value::Array(Vec::new()), 5)?;
        for r in py_iter(&checks, 5)? {
            if contains(&r, "error", 6)? {
                let db = st(py_get(&r, "db", 7)?);
                let e = py::str_of(index(&r, "error", 7)?);
                p.print(format!("{db}: {e}"));
                refused = true;
                continue;
            }
            let f = |k: &str| -> Result<String, Raise> { Ok(py::str_of(index(&r, k, 8)?)) };
            let (db, from, to) = (f("db")?, f("from")?, f("to")?);
            let secs = index(&r, "pauseSecs", 8)?;
            let lo = py::str_of(&nth(secs, 0, 8)?);
            let hi = py::str_of(&nth(index(&r, "pauseSecs", 8)?, 1, 8)?);
            p.print(format!(
                "{db}: Postgres {from} → {to} (about {lo}–{hi} s pause)"
            ));
            for l in py_iter(index(&r, "lines", 9)?, 9)? {
                let level = index(&l, "level", 10)?;
                let m = mark(level, 10)?;
                let id = crate::families::ljust(&py::str_of(index(&l, "id", 10)?), 10);
                let text = py::str_of(index(&l, "text", 10)?);
                let tail = if py_get(&l, "hint", 10)?.is_some_and(py::truthy) {
                    cat("  — ", index(&l, "hint", 10)?, 10)?
                } else {
                    String::new()
                };
                p.print(format!("  {m} {id} {text}{tail}"));
                refused = refused || py_eq(index(&l, "level", 11)?, &s("refuse"));
            }
        }
        if !contains(&v, "check", 12)? {
            let opts = Options {
                compact: false,
                indent: Some(2),
                ensure_ascii: true,
                sort_keys: false,
            };
            p.print(json::to_string(&v, &opts).unwrap_or_default());
        }
        Ok(if refused { Exit::Refused } else { Exit::Ok })
    })();
    p.done(r)
}

/// `print(v.get("switching") or v["started"][0])` held in `$(…)`.
fn started(body: &[u8]) -> Result<String, Raise> {
    let v = load(body, 1)?;
    let name = match py_get(&v, "switching", 1)?.filter(|x| py::truthy(x)) {
        Some(x) => x.clone(),
        None => nth(index(&v, "started", 1)?, 0, 1)?,
    };
    Ok(py::str_of(&name).trim_end_matches('\n').to_string())
}

/// One ask of the watch: what its reader printed on stdout (for
/// `u_out`), and the rest (stderr and its exit).
fn poll(body: &[u8], seen: &str, json_out: bool) -> (String, Shown) {
    let mut p = P::default();
    let r = (|| -> Result<Exit, Raise> {
        let v = load(body, 2)?;
        let moves = or(py_get(&v, "moves", 3)?, Value::Array(vec![Value::Null]));
        let m = nth(&moves, 0, 3)?;
        if !py::truthy(&m) {
            p.print("wait");
            return Ok(Exit::Ok);
        }
        let step = format!(
            "{}/{}",
            py::str_of(index(&m, "step", 5)?),
            py::str_of(index(&m, "state", 5)?)
        );
        if step != seen && !json_out {
            p.eprint(format!("  {step}"));
        }
        let state = index(&m, "state", 8)?;
        let end = ["succeeded", "aborted", "rolled_back", "failed"]
            .iter()
            .any(|e| py_eq(state, &s(e)));
        if end {
            if json_out {
                p.eprint(dumps_ascii(&m));
            } else {
                if py_get(&m, "lastError", 12)?.is_some_and(py::truthy) {
                    p.eprint(cat("  ", index(&m, "lastError", 12)?, 12)?);
                }
                for w in py_iter(&get_or(&m, "warnings", Value::Array(Vec::new()), 13)?, 13)? {
                    p.eprint(cat("  warn: ", &w, 13)?);
                }
                for d in head(&get_or(&m, "diff", Value::Array(Vec::new()), 14)?, 20, 14)? {
                    p.eprint(cat("  diff: ", &d, 14)?);
                }
            }
            p.print(cat("end:", index(&m, "state", 15)?, 15)?);
        } else {
            p.print(format!("seen:{step}"));
        }
        Ok(Exit::Ok)
    })();
    let mut shown = p.done(r);
    let stdout = std::mem::take(&mut shown.stdout);
    (stdout, shown)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> String {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cli/src/db-store.sh");
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    /// `_db_named_post`'s reader: the lines [`named_show`] names are the
    /// shell's (line 1 is `import json,os,sys`).
    #[test]
    fn the_named_reader_s_lines_are_the_shell_s() {
        let text = source();
        let body = text
            .split_once("K2_DN_WHAT=\"$what\" python3 -c 'import json,os,sys\n")
            .expect("_db_named_post's reader")
            .1;
        let lines: Vec<&str> = body.split('\n').collect();
        let at = |n: usize| lines[n - 2].trim_start();
        for (n, want) in [
            (2, "v=json.load(sys.stdin)"),
            (5, "c=v.get(\"cluster\") or {}"),
            (11, "print(\"restarted %s\" % v.get(\"cluster\"))"),
            (13, "b = v.get(\"backup\") or {}"),
            (14, "print(\"base backup %s of %s: %s (WAL %s..%s)\" % (b.get(\"stamp\"), v.get(\"cluster\"), b.get(\"dir\"), b.get(\"startWal\"), b.get(\"endWal\")))"),
            (15, "if b.get(\"pruned\"):"),
            (16, "print(\"removed (older than the newest %s): %s\" % (b.get(\"kept\"), \", \".join(b[\"pruned\"])))"),
            (18, "o = v.get(\"onBox\") or {}"),
            (19, "r = v.get(\"recorded\") or {}"),
            (20, "wal = o.get(\"wal\") or {}"),
            (21, "print(\"%s  WAL archive %s\" % (v.get(\"cluster\"), \"on\" if o.get(\"walArchive\") else \"off\"))"),
            (22, "for b in o.get(\"baseBackups\") or []:"),
            (23, "if b.get(\"complete\"):"),
            (24, "print(\"  base %s  ended %s  %s bytes\" % (b.get(\"stamp\"), b.get(\"endedAt\"), b.get(\"bytes\")))"),
            (26, "print(\"  base %s  unfinished (removed at the next backup)\" % b.get(\"stamp\"))"),
            (27, "if not o.get(\"baseBackups\"):"),
            (29, "print(\"  WAL      %s files, %s..%s, newest archived %s\" % (wal.get(\"count\"), wal.get(\"first\"), wal.get(\"last\"), wal.get(\"newestAt\")))"),
            (30, "if wal.get(\"gap\"):"),
            (31, "print(\"  GAP      segment %s is missing: a restore cannot pass it\" % wal[\"gap\"])"),
            (32, "if o.get(\"restorableFrom\"):"),
            (33, "print(\"restorable from %s to %s (UTC)\" % (o.get(\"restorableFrom\"), o.get(\"restorableTo\")))"),
            (36, "print(\"last base backup: %s%s\" % (r.get(\"lastBasebackupAt\") or \"never\", \"\" if r.get(\"lastBasebackupOk\") in (None, True) else \" (FAILED: %s)\" % r.get(\"lastBasebackupNote\")))"),
            (37, "print(\"last drill: %s%s\" % (r.get(\"lastDrillAt\") or \"never\", \"\" if r.get(\"lastDrillOk\") in (None, True) else \" (FAILED)\"))"),
            (38, "if r.get(\"drillWarning\"):"),
            (39, "print(\"warning: %s\" % r[\"drillWarning\"])"),
            (41, "print(\"restored %s to %s UTC as %s (port %s), from base backup %s\" % (v.get(\"restoredFrom\"), v.get(\"target\"), v.get(\"cluster\"), v.get(\"port\"), v.get(\"baseBackup\")))"),
            (42, "print(\"next: %s\" % v.get(\"next\"))"),
            (44, "print(\"drill of %s to %s UTC: %s\" % (v.get(\"cluster\"), v.get(\"target\"), \"PASS\" if v.get(\"ok\") else \"FAIL\"))"),
            (45, "m = v.get(\"markers\")"),
            (46, "if m is not None:"),
            (47, "print(\"  markers  before the moment: %s, after it: %s\" % (\"present\" if m.get(\"before\") else \"MISSING\", \"PRESENT\" if m.get(\"after\") else \"absent\"))"),
            (48, "for d in v.get(\"databases\") or []:"),
            (49, "line = \"  %s  %s tables, %s rows\" % (d.get(\"database\"), d.get(\"tables\"), d.get(\"rows\"))"),
            (50, "if \"rowsMatch\" in d:"),
            (51, "line += \", rows match the moment\" if d[\"rowsMatch\"] else \", ROWS DIFFER\""),
            (53, "for x in d.get(\"diffs\") or []:"),
            (54, "print(\"    %s: %s at the moment, %s restored\" % (x.get(\"table\"), x.get(\"atTheMoment\"), x.get(\"restored\")))"),
            (55, "for d in v.get(\"missingDatabases\") or []:"),
            (56, "print(\"  MISSING database %s\" % d)"),
            (57, "print(\"  storage  %s\" % v.get(\"storageCheck\"))"),
            (58, "print(\"  drill cluster %s %s\" % (v.get(\"drillCluster\"), \"removed\" if v.get(\"dropped\") else \"NOT removed\"))"),
            (59, "if v.get(\"hint\"):"),
            (60, "print(\"hint: %s\" % v[\"hint\"])"),
            (61, "if not v.get(\"ok\"):"),
            (62, "sys.exit(1)"),
            (64, "if v.get(\"needsConfirm\"):"),
            (65, "print(\"switch %s: %s -> %s (%s)\" % (v.get(\"db\"), v.get(\"from\"), v.get(\"to\"), v.get(\"kind\")))"),
            (66, "print(\"moment: %s UTC\" % v.get(\"moment\"))"),
            (67, "print(\"lost: %s\" % v.get(\"lost\"))"),
            (68, "for a in v.get(\"apps\") or []:"),
            (69, "print(\"App %s (%s) is connected again on %s and re-hosted\" % (a.get(\"app\"), a.get(\"as\"), v.get(\"to\")))"),
            (70, "sys.exit(0)"),
            (71, "print(\"switched %s: %s -> %s (%s; data as at %s UTC)\" % (v.get(\"db\"), v.get(\"from\"), v.get(\"to\"), v.get(\"kind\"), v.get(\"moment\")))"),
            (72, "for a in v.get(\"apps\") or []:"),
            (73, "if a.get(\"ok\"):"),
            (74, "print(\"  App %s (%s): connected on the new cluster\" % (a.get(\"app\"), a.get(\"as\")))"),
            (76, "print(\"  App %s (%s): FAILED %s: %s\" % (a.get(\"app\"), a.get(\"as\"), a.get(\"error\"), a.get(\"hint\")))"),
            (77, "print(\"  logins set: %s\" % \", \".join(v.get(\"loginsSet\") or []))"),
            (78, "if v.get(\"loginsNotSet\"):"),
            (79, "print(\"  logins NOT set (no secret K2 holds): %s\" % \", \".join(v[\"loginsNotSet\"]))"),
            (80, "arc = v.get(\"archive\")"),
            (81, "if arc:"),
            (82, "print(\"  archive: %s\" % json.dumps(arc))"),
            (83, "print(\"rollback: %s\" % v.get(\"rollback\"))"),
            (84, "if not v.get(\"ok\"):"),
            (85, "sys.exit(1)"),
            (87, "d = v.get(\"dropped\") or {}"),
            (88, "print(\"removed %s/%s (restored from %s)\" % (d.get(\"major\"), d.get(\"name\"), d.get(\"from\")) if d.get(\"dropped\") else \"nothing to remove\")"),
            (89, "elif w == \"archive\":"),
            (90, "state = \"on\" if v.get(\"walArchive\") else \"off\""),
            (91, "if not v.get(\"changed\"):"),
            (92, "print(\"WAL archiving on %s is already %s (nothing changed)\" % (v.get(\"cluster\"), state))"),
            (94, "print(\"WAL archiving on %s is now %s%s\" % (v.get(\"cluster\"), state, \" (restarted)\" if v.get(\"restarted\") else \" (applies when it next starts)\"))"),
            (95, "if v.get(\"walArchive\"):"),
            (96, "print(\"spool: %s (a backup ships and prunes it)\" % v.get(\"walSpool\"))"),
            (97, "elif v.get(\"walSpoolKept\"):"),
            (98, "print(\"spool kept: %s (nothing in it was removed)\" % v.get(\"walSpool\"))"),
            (100, "print(\"created %s in %s\" % (v.get(\"name\"), v.get(\"cluster\") or \"?\"))"),
            (101, "if v.get(\"existing\"):"),
            (103, "if v.get(\"dsn\"):"),
            (105, "if v.get(\"dsnHint\"):"),
            (106, "print(\"no password shown; %s\" % v[\"dsnHint\"])'"),
        ] {
            assert_eq!(at(n), want, "line {n}");
        }
    }

    /// `cluster archive`'s words, lines and request, as the shell's arm
    /// has them.
    #[test]
    fn cluster_archive_is_the_shell_s() {
        let text = source();
        for shell in [
            r#"while [ $# -gt 0 ]; do case "$1" in --json) as_json=true; shift ;; *) _db_err "usage" "unexpected '$1' — k2 db cluster archive <name> on|off"; exit 2 ;; esac; done"#,
            r#"case "$c_name" in ""|-*) _db_err "usage" "k2 db cluster archive <name> on|off"; exit 2 ;; esac"#,
            r#"case "$c_state" in on|off) ;; *) _db_err "usage" "k2 db cluster archive <name> on|off (got '${c_state}')"; exit 2 ;; esac"#,
            r#"_db_named_post "$(_compute_json K2_CJ_project="$(_compute_ws "")" K2_CJ_name="$c_name" K2_CJ_archive="$c_state")" "$as_json" archive /cli/db/clusters/archive ;;"#,
            r#"*) _db_err "usage" "k2 db cluster create <major> --name <name> [--port <port>] [--wal-archive] | k2 db cluster restart <name> | k2 db cluster archive <name> on|off | k2 db cluster basebackup|backups <name> | k2 db cluster restore <name> --to <time> --as <new> | k2 db cluster restore-drill <name> [--to <time>] | k2 db cluster drop-drill <name> | k2 db cluster switch <db> --to <cluster> [--yes]"; exit 2 ;;"#,
            r#"local body="$1" as_json="$2" what="$3" path="${4:-/cli/db/clusters}""#,
        ] {
            assert!(text.contains(shell), "db-store.sh no longer has {shell:?}");
        }
        use super::super::{parse, Form};
        let named = |w: &[&str]| match parse(w).form {
            Form::Cp(a) => match *a {
                Ask::Named(k) => k,
                other => panic!("{w:?}: {other:?}"),
            },
            other => panic!("{w:?}: {other:?}"),
        };
        let hint = |w: &[&str]| match parse(w).form {
            Form::Usage(h) => h,
            other => panic!("{w:?}: {other:?}"),
        };
        let k = named(&["cluster", "archive", "fb", "on", "--json"]);
        assert_eq!(
            (k.what, k.name.as_str(), k.archive.as_str(), k.json),
            (What::Archive, "fb", "on", true)
        );
        let k = named(&["cluster", "archive", "fb", "off"]);
        assert_eq!((k.archive.as_str(), k.json), ("off", false));
        assert_eq!(hint(&["cluster", "archive"]), CA_USAGE);
        assert_eq!(hint(&["cluster", "archive", "--json"]), CA_USAGE);
        assert_eq!(hint(&["cluster", "archive", "-x", "on"]), CA_USAGE);
        assert_eq!(
            hint(&["cluster", "archive", "fb", "--json"]),
            format!("{CA_USAGE} (got '--json')")
        );
        assert_eq!(
            hint(&["cluster", "archive", "fb", "yes"]),
            format!("{CA_USAGE} (got 'yes')")
        );
        // The loop's line comes before the name's and the state's.
        assert_eq!(
            hint(&["cluster", "archive", "-x", "maybe", "more"]),
            format!("unexpected 'more' — {CA_USAGE}")
        );
    }

    /// Every name a line prints is the brand's: an xy build says `xy`
    /// and `Globex Desk`, and no line says k2, k5 or K2.
    #[test]
    fn the_lines_name_the_brand() {
        use super::super::{parse, Form};
        use k2_client::brand::{CLI_NAME, PRODUCT_NAME};
        let hint = |w: &[&str]| match parse(w).form {
            Form::Usage(h) => h,
            other => panic!("{w:?}: {other:?}"),
        };
        let mut lines = vec![
            hint(&["versions-access", "x"]),
            hint(&["cluster", "x"]),
            hint(&["cluster", "create", "x"]),
            hint(&["cluster", "create", "17"]),
            hint(&["cluster", "create", "17", "--x"]),
            hint(&["cluster", "restart"]),
            hint(&["cluster", "archive"]),
            hint(&["cluster", "archive", "c"]),
            hint(&["cluster", "archive", "c", "on", "x"]),
            hint(&["create", "--cluster", "c", "--test"]),
            hint(&["upgrade", "--status"]),
            hint(&["run"]),
            hint(&["run", "x"]),
            NO_ANSWER.to_string(),
        ];
        let cluster = named_show(What::Cluster, br#"{"cluster":{"name":"n"}}"#).stdout;
        lines.push(cluster.lines().last().unwrap_or_default().to_string());
        let live = live_show(br#"{"live":{"db":"d","from":1,"to":2,"state":"syncing"}}"#).stdout;
        lines.push(live.lines().last().unwrap_or_default().to_string());
        let status =
            status_show(br#"{"live":[{"db":"d","from":1,"to":2,"state":"streaming"}]}"#).stdout;
        lines.push(status.lines().last().unwrap_or_default().to_string());
        for l in &lines {
            assert!(
                l.contains(&format!("{CLI_NAME} db ")) || l.contains(PRODUCT_NAME),
                "{l:?}"
            );
        }
        if CLI_NAME != "k2" {
            for l in &lines {
                for name in crate::shell_words::other_names(&["k2 ", "k5 ", "'k2", "K2", "K5"]) {
                    assert!(!l.contains(name), "{name:?} in {l:?}");
                }
            }
        }
    }

    /// The point-in-time verbs' words, lines and bodies, as the shell's
    /// arm has them.
    #[test]
    fn the_point_in_time_words_are_the_shell_s() {
        let text = source();
        for shell in [
            r#"*) _db_err "usage" "unexpected '$1' — k2 db cluster $c_op <name>"; exit 2 ;; esac; done"#,
            r#"case "$c_name" in ""|-*) _db_err "usage" "k2 db cluster $c_op <name>"; exit 2 ;; esac"#,
            r#"_db_named_post "$(_compute_json K2_CJ_op="$c_op" K2_CJ_project="$(_compute_ws "")" K2_CJ_name="$c_name")" "$as_json" "pitr-$c_op" /cli/db/clusters 21900 ;;"#,
            r#"*) _db_err "usage" "unexpected '$1' — k2 db cluster restore <name> --to <time> --as <new-name> | k2 db cluster restore-drill <name> [--to <time>]"; exit 2 ;;"#,
            r#"[ -n "$c_to" ] && [ -n "$c_as" ] || { _db_err "usage" "k2 db cluster restore <name> --to <time> --as <new-name> (a new cluster beside the old one; never in place)"; exit 2; }"#,
            r#"_db_named_post "$(_compute_json K2_CJ_op=restore K2_CJ_project="$(_compute_ws "")" K2_CJ_name="$c_name" K2_CJ_to="$c_to" K2_CJ_as="$c_as")" "$as_json" pitr-restore /cli/db/clusters 21900"#,
            r#"[ -z "$c_as" ] || { _db_err "usage" "restore-drill takes no --as (the drill cluster is <name>_drill, removed after)"; exit 2; }"#,
            r#"_db_named_post "$(_compute_json K2_CJ_op=restore-drill K2_CJ_project="$(_compute_ws "")" K2_CJ_name="$c_name" K2_CJ_to="$c_to")" "$as_json" pitr-drill /cli/db/clusters 21900"#,
            r#"*) _db_err "usage" "unexpected '$1' — k2 db cluster switch <db> --to <cluster> [--yes]"; exit 2 ;;"#,
            r#"_db_named_post "$(_compute_json K2_CJ_op=switch K2_CJ_project="$(_compute_ws "")" K2_CJ_db="$s_db" K2_CJ_to="$s_to")" "$as_json" pitr-switch"#,
            r#"if [ -t 0 ] && [ -t 1 ] && [ "$as_json" != true ]; then"#,
            r#"printf 'Type the database name (%s) to switch it: ' "$s_db" >&2"#,
            r#"[ "$s_typed" = "$s_db" ] || { _db_err "not_confirmed" "nothing changed"; exit 2; }"#,
            r#"_db_err "confirm_needed" "nothing changed: read the moment and what is lost above, then run it again with --yes"; exit 2"#,
            r#"_db_named_post "$(_compute_json K2_CJ_op=switch K2_CJ_project="$(_compute_ws "")" K2_CJ_db="$s_db" K2_CJ_to="$s_to" K2_CJ_yes_b=1)" "$as_json" pitr-switch /cli/db/clusters 3600 ;;"#,
            r#"*) _db_err "usage" "unexpected '$1' — k2 db cluster drop-drill <name> [--major <M>]"; exit 2 ;;"#,
            r#"case "$c_name" in ""|-*) _db_err "usage" "k2 db cluster drop-drill <name> [--major <M>]"; exit 2 ;; esac"#,
            r#"if [ -n "$c_major" ]; then case "$c_major" in [1-9][0-9]) ;; *) _db_err "usage" "--major takes a Postgres major (e.g. 17)"; exit 2 ;; esac; fi"#,
            r#"_db_named_post "$(_compute_json K2_CJ_op=drop-drill K2_CJ_project="$(_compute_ws "")" K2_CJ_name="$c_name" K2_CJ_major_n="$c_major")" "$as_json" pitr-drop ;;"#,
        ] {
            assert!(text.contains(shell), "db-store.sh no longer has {shell:?}");
        }
        use super::super::{parse, Form};
        let named = |w: &[&str]| match parse(w).form {
            Form::Cp(a) => match *a {
                Ask::Named(k) => k,
                other => panic!("{w:?}: {other:?}"),
            },
            other => panic!("{w:?}: {other:?}"),
        };
        let hint = |w: &[&str]| match parse(w).form {
            Form::Usage(h) => h,
            other => panic!("{w:?}: {other:?}"),
        };
        let cli = cli_name!();
        let k = named(&["cluster", "basebackup", "fb", "--json"]);
        assert_eq!(
            (k.what, k.name.as_str(), k.json),
            (What::Basebackup, "fb", true)
        );
        assert_eq!(named(&["cluster", "backups", "fb"]).what, What::Backups);
        assert_eq!(
            hint(&["cluster", "backups"]),
            format!("{cli} db cluster backups <name>")
        );
        assert_eq!(
            hint(&["cluster", "basebackup", "fb", "x"]),
            format!("unexpected 'x' — {cli} db cluster basebackup <name>")
        );
        let k = named(&["cluster", "restore", "fb", "--to=t", "--as", "n"]);
        assert_eq!(
            (k.what, k.to.as_str(), k.as_name.as_str()),
            (What::Restore, "t", "n")
        );
        assert_eq!(
            hint(&["cluster", "restore", "fb", "--to", "t"]),
            RESTORE_NEEDS
        );
        assert_eq!(
            hint(&["cluster", "restore-drill", "fb", "--as", "x"]),
            DRILL_NO_AS
        );
        assert_eq!(
            parse(&["cluster", "restore", "fb", "--to"]).form,
            Form::Shift("--to".into())
        );
        let k = named(&["cluster", "restore-drill", "fb"]);
        assert_eq!((k.what, k.to.as_str()), (What::Drill, ""));
        let k = named(&["cluster", "switch", "app", "--to", "c", "--yes"]);
        assert_eq!(
            (k.what, k.db.as_str(), k.to.as_str(), k.yes),
            (What::Switch, "app", "c", true)
        );
        assert_eq!(hint(&["cluster", "switch", "app"]), SWITCH_USAGE);
        assert_eq!(
            hint(&["cluster", "switch", "--yes", "--to", "c"]),
            SWITCH_USAGE
        );
        let k = named(&["cluster", "drop-drill", "fb_drill", "--major=17"]);
        assert_eq!((k.what, k.major.as_str()), (What::DropDrill, "17"));
        assert_eq!(
            hint(&["cluster", "drop-drill", "fb", "--major", "seventeen"]),
            "--major takes a Postgres major (e.g. 17)"
        );
        for (what, secs) in [
            (What::Basebackup, 21900),
            (What::Backups, 21900),
            (What::Restore, 21900),
            (What::Drill, 21900),
            (What::Switch, 900),
            (What::DropDrill, 900),
            (What::Restart, 900),
        ] {
            assert_eq!(named_wait(what), Duration::from_secs(secs), "{what:?}");
        }
        assert_eq!(SWITCH_POST, Duration::from_secs(3600));
        assert_eq!(ifs_trim(b" \tapp db \n"), b"app db");
        assert_eq!(ifs_trim(b" \n "), b"");
    }

    #[test]
    fn a_failed_drill_or_switch_ends_with_1() {
        let drill = named_show(
            What::Drill,
            br#"{"ok":false,"cluster":"17/x","markers":null,"databases":[{"database":"d","rowsMatch":null}]}"#,
        );
        assert_eq!(drill.exit, Exit::Error);
        assert!(
            drill
                .stdout
                .contains("  d  None tables, None rows, ROWS DIFFER\n"),
            "{}",
            drill.stdout
        );
        assert!(!drill.stdout.contains("markers"), "{}", drill.stdout);
        let preview = named_show(What::Switch, br#"{"ok":false,"needsConfirm":true}"#);
        assert_eq!(preview.exit, Exit::Ok);
        let failed = named_show(What::Switch, br#"{"ok":false,"loginsNotSet":["a"]}"#);
        assert_eq!(failed.exit, Exit::Error);
        assert!(
            failed
                .stdout
                .contains(&format!("(no secret {} holds): a", product_name!())),
            "{}",
            failed.stdout
        );
        let backups = named_show(
            What::Backups,
            br#"{"recorded":{"lastBasebackupOk":1,"lastDrillOk":0}}"#,
        );
        assert!(
            backups.stdout.contains("last base backup: never\n"),
            "{}",
            backups.stdout
        );
        assert!(
            backups.stdout.contains("last drill: never (FAILED)\n"),
            "{}",
            backups.stdout
        );
    }

    #[test]
    fn a_dict_sliced_is_a_key_error() {
        let e = head(&Value::Object(Vec::new()), 5, 83).unwrap_err();
        assert_eq!(e.exception, "KeyError: slice(None, 5, None)");
    }

    #[test]
    fn shr20_is_python_s() {
        for (d, want) in [
            ("0", "0"),
            ("1048575", "0"),
            ("1048576", "1"),
            ("3145728", "3"),
            ("-1", "-1"),
            ("-1048576", "-1"),
            ("-1048577", "-2"),
            ("1180591620717411303424", "1125899906842624"),
        ] {
            assert_eq!(shr20(d), want, "{d}");
        }
    }

    #[test]
    fn the_bodies_are_compute_json_s() {
        let b = Body::default()
            .s("op", "create")
            .s("project", "")
            .n("major", "17")
            .s("name", "é")
            .flag("walArchive", false)
            .b("value", "0")
            .text();
        assert_eq!(
            b,
            "{\"op\": \"create\", \"major\": 17, \"name\": \"\\u00e9\", \"value\": false}"
        );
    }

    #[test]
    fn the_ports_are_the_shell_s_pattern() {
        for p in ["5430", "5433", "5449"] {
            assert!(is_named_port(p), "{p}");
        }
        for p in ["5450", "543", "54333", "5429", "x433"] {
            assert!(!is_named_port(p), "{p}");
        }
    }

    #[test]
    fn a_poll_says_what_the_shell_s_reader_says() {
        let (out, shown) = poll(
            br#"{"moves":[{"step":"copy","state":"running"}]}"#,
            "",
            false,
        );
        assert_eq!(out, "seen:copy/running\n");
        assert_eq!(shown.stderr, "  copy/running\n");
        let (out, shown) = poll(
            br#"{"moves":[{"step":"done","state":"failed","lastError":"x","warnings":["w"],"diff":["d"]}]}"#,
            "done/failed",
            false,
        );
        assert_eq!(out, "end:failed\n");
        assert_eq!(shown.stderr, "  x\n  warn: w\n  diff: d\n");
        let (out, _) = poll(br#"{"moves":[]}"#, "", false);
        assert_eq!(out, "wait\n");
        let (_, shown) = poll(br#"{"moves":{"a":1}}"#, "", false);
        assert_eq!(shown.exit, Exit::Error);
        assert!(shown.stderr.ends_with("KeyError: 0\n"), "{}", shown.stderr);
    }
}
