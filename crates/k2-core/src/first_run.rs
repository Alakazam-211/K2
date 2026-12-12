//! The setup checklist (prd-setup-checklist-v1; the daemon–app contract is
//! `setup-checklist-contract.md`, which wins on names and shapes).
//!
//! A short list of the setup a person still has to do. **Every row's done
//! state comes from real daemon state, read when asked** ([`Facts`]); the
//! only things stored are per person: "hidden", the rows they skipped and
//! "finished" (`first_run_person`, migration 0290).
//!
//! **Rows, in order** (`meet_kessel` waits on Kessel, so it is never emitted yet):
//!
//! | id | done when | shown to |
//! |---|---|---|
//! | `dev_tools` | git runs (macOS: only while Apple's Command Line Tools are missing, or once an install started here finished; Linux: only while git is missing) | macOS: the owner token; Linux: owner token, Owner, Admin |
//! | `llm_sign_in` | a claude, codex or grok login is `signed_in`, or is an API key | owner token, Owner, Admin |
//! | `agent_reports` | a person answered whether agents may report problems (`agentsAsked` in `product_feedback::settings`); a skip leaves it unanswered, so off | owner token, Owner, Admin |
//! | `first_agent` | a workspace exists besides the audit sentinels (and Kessel's) | everyone |
//! | `chief_of_staff` | the seat names a live Chief of Staff | owner token, Owner, Admin; **in place of `first_agent` while `kesselFirstRun` is on** |
//! | `tunnel` | subdomain set, token held (file or vault), enabled ("running" is not asked) | owner token, Owner login; never in air-gap mode |
//! | `phone` | this person's login has a live paired phone (as `/cli/auth/devices` counts) | everyone |
//! | `own_sign_in` | never (the row goes once the owner links a login) | the owner token, while no login is linked |
//!
//! **Person.** `People::person_key`: the owner token and the logins the
//! owner linked are one person, `owner`, so they share hiding, skips and
//! finished; their phones are every linked login's. Any other login is its
//! own person.
//!
//! **Finished.** When every row shown to the caller is done or skipped, the
//! daemon writes `finished_at` once; it stays until `show`, even if a row
//! comes undone later (that surface handles it, not this list). `show`
//! clears hidden, finished and skips, so a skipped row is to do again.
//!
//! **Existing installs (K2 Q-A).** Migration 0290 sets `existing_cutoff`
//! only on a server already in use. A person with no row then counts as
//! finished when they are `owner` or a login made before the cutoff; a
//! fresh install has no cutoff, so everyone starts unfinished. Making a row
//! for such a person (hide, skip) keeps them finished.
//!
//! **Settings → Getting started** (plan-getting-started-settings-v1): every
//! status also carries `kesselFirstRun` (the owner's switch) and
//! `kesselSeat` (`{exists, workspaceId?, name?}`, whatever the switch), so
//! the tab draws its state from one read; and [`Action::Restart`] is
//! `show` plus the "Not now" on Meet Kessel cleared.
//!
//! **Agent reports** (plan-agent-reports-opt-in-app-v1). The row opens
//! `agent_reports` (the app's card). Every status also carries `offers`,
//! `["agent_reports"]` while nobody has answered, the caller is the owner
//! token, an Owner or an Admin, this person's list isn't in progress (the
//! server switch is off, or their list finished) and they haven't skipped
//! the row: the same card, once, on a server that was already in use. "Ask
//! me later" on it (`/cli/first-run/offer/dismiss {"offer":
//! "agent_reports"}`) is the row's skip, so `show` and `restart` ask again.
//! Absent when there is nothing to offer.
//!
//! **Kessel at first run** (prd-setup-checklist-v1 §10, `kessel-first-run-contract.md`),
//! all behind the owner's `kesselFirstRun` switch (off by default, on for a new server). On, the
//! status also carries `offer` ("meet_kessel" while a tool is signed in, there is
//! no live Kessel, the caller is the owner token, an Owner or an Admin, and this
//! person hasn't said "Not now"), `kessel` (the live Kessel or null) and
//! `kesselDefaults`; and `chief_of_staff` takes `first_agent`'s place. It opens
//! `kessel_thread_cos` once Kessel exists, else `kessel_sheet` with `note: needs_kessel`.
//! The seat is `crate::orchestrator`. Off, none of it is sent.
//!
//! **Developer tools** (`dev_tools`, K2 0.46.12). Workspaces need git. On a
//! Mac without Apple's Command Line Tools the row is first, so Apple's
//! long download can run while the person signs in; it opens `dev_tools`
//! (the app POSTs `/cli/git-tools/install`, `xcode-select --install`, which
//! opens Apple's installer on the daemon's own screen, so only the owner
//! token sees it) and carries `note: "installing"` while that installer is
//! up. Once git runs the row reads done, then goes at the next daemon start.
//! On Linux without git it shows the distro's install line as its note and
//! opens nothing (`opens: null`); a person with a shell runs it. Otherwise
//! (git runs, a git that is there but fails, Windows) there is no row.
//!
//! **Guided tours** (plan-guided-tours-v1, 0.47.1). Not rows: every status
//! carries `tours` ([`Tour`]), one entry per tour in [`TOUR_IDS`], with
//! this person's progress from `first_run_tour` (migration 0350). A tour
//! never counts toward `finished`, so it never holds the setup list (or
//! the sidebar) open. Available ([`tour_available`]) whatever the
//! setup list's switch (they replay from Settings → Getting started
//! on any server; the app shows them only to a person who turned them on
//! there, and inside Get started only while the list is shown), for the
//! owner token and every login at the Member floor: `tour_app` and
//! `tour_make_agent` always (the hire route is Member-level),
//! `tour_workspace` once there is a workspace (`has_agent`, or Kessel), and
//! `tour_hello` (write to your agent) then too, or while no AI tool is
//! signed in: its row then asks for one. The steps live in the app, each
//! with a number of its own that never changes; the daemon keeps that
//! number (0 to [`MAX_TOUR_STEP`]) and gives it no meaning.
//! [`Action::Restart`] also deletes the person's tours.
//!
//! The evaluators are pure ([`rows`], [`status_on`], [`dev_tools_from`]);
//! [`load_facts`] reads the existing readers (`llm_accounts::list`,
//! `projects_list_on`, `tunnel::config`, `connect_users::device_sessions`,
//! `owner_account_prompt::view`, `git_safe::availability`).

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::connect_users::Role;
use crate::notify_prefs::{People, OWNER};

/// Every row id, in the order shown. v1 emits only [`V1_ROWS`].
/// `k2_cli` ("Try the k2 command") was dropped 11-10; a skip of it stored
/// before then changes nothing.
/// `meet_kessel` became the offer (`offer: "meet_kessel"`), never a row.
pub const ROW_IDS: &[&str] = &[
    "dev_tools",
    "llm_sign_in",
    "agent_reports",
    "meet_kessel",
    "first_agent",
    "chief_of_staff",
    "tunnel",
    "phone",
    "own_sign_in",
];

/// The rows this version computes with `kesselFirstRun` off, when git runs.
/// While it doesn't, `dev_tools` comes before them ([`DevTools`]).
pub const V1_ROWS: &[&str] = &["llm_sign_in", "agent_reports", "first_agent", "tunnel", "phone", "own_sign_in"];

/// The rows with `kesselFirstRun` on: `chief_of_staff` in `first_agent`'s place
/// (and `dev_tools` first while git doesn't run).
pub const KESSEL_ROWS: &[&str] = &["llm_sign_in", "agent_reports", "chief_of_staff", "tunnel", "phone", "own_sign_in"];

/// `phone.note` when the tunnel isn't on yet.
pub const NOTE_NEEDS_TUNNEL: &str = "needs_tunnel";

/// `chief_of_staff.note` while there is no Kessel to hire it with.
pub const NOTE_NEEDS_KESSEL: &str = "needs_kessel";

/// `dev_tools.note` while Apple's installer is open.
pub const NOTE_INSTALLING: &str = "installing";

/// The offer the LLM sign-in sheet leads to.
pub const OFFER_MEET_KESSEL: &str = "meet_kessel";

/// The agent-reports row, and the offer of the same card (`offers`).
pub const AGENT_REPORTS: &str = "agent_reports";

/// The guided tours, in the order the app lists them.
pub const TOUR_HELLO: &str = "tour_hello";
pub const TOUR_APP: &str = "tour_app";
pub const TOUR_WORKSPACE: &str = "tour_workspace";
pub const TOUR_MAKE_AGENT: &str = "tour_make_agent";
pub const TOUR_IDS: &[&str] = &[TOUR_HELLO, TOUR_APP, TOUR_WORKSPACE, TOUR_MAKE_AGENT];

/// The highest step number a tour may record.
pub const MAX_TOUR_STEP: u32 = 64;

/// One row's state on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Done,
    Todo,
    Skipped,
}

impl State {
    fn complete(self) -> bool {
        matches!(self, State::Done | State::Skipped)
    }
}

/// One row as `GET /cli/first-run/status` sends it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Row {
    pub id: &'static str,
    pub state: State,
    /// What the row opens: `dev_tools` | `llm_sign_in` | `agent_reports` | `add_workspace` |
    /// `tunnel` | `phone` | `owner_account_prompt` | `kessel_sheet` |
    /// `kessel_thread_cos`. Null for a row with nothing to open (Linux's
    /// `dev_tools`, whose note is the command to run).
    pub opens: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<&'static str>,
}

/// The whole answer (`GET /cli/first-run/status` and every POST).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Status {
    /// The server switch (`setupChecklist`), off by default, on for a new server.
    pub enabled: bool,
    pub hidden: bool,
    pub finished: bool,
    pub rows: Vec<Row>,
    /// `offer`, `kessel` and `kesselDefaults`, present only while `kesselFirstRun` is on.
    #[serde(flatten)]
    pub kessel: Option<KesselStatus>,
    /// The owner's `kesselFirstRun` switch, sent either way (Settings →
    /// Getting started).
    #[serde(rename = "kesselFirstRun")]
    pub kessel_first_run: bool,
    /// The server's Kessel, sent either way (Settings → Getting started).
    #[serde(rename = "kesselSeat")]
    pub kessel_seat: KesselSeat,
    /// The cards to offer this person whatever the switches
    /// ([`AGENT_REPORTS`]); not sent when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub offers: Vec<&'static str>,
    /// The guided tours, each with this person's progress ([`tours`]).
    /// Never part of `rows` or of `finished`.
    pub tours: Vec<Tour>,
    /// This call wrote `finished_at` (the route sends `first_run_changed`).
    #[serde(skip)]
    pub newly_finished: bool,
}

/// One guided tour as the status sends it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tour {
    pub id: &'static str,
    /// This person may take it now ([`tour_available`]).
    pub available: bool,
    /// The step they reached (0 before the first start and after a finish).
    pub step: u32,
    /// They took it to the end at least once since their last restart.
    pub finished: bool,
    /// When they first started it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    /// When they last stopped it; cleared when it goes on or finishes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped_at: Option<i64>,
}

/// One person's stored progress on one tour (`first_run_tour`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TourRecord {
    pub step: u32,
    pub started_at: Option<i64>,
    pub stopped_at: Option<i64>,
    pub finished_at: Option<i64>,
}

/// The Kessel part of the status (`kesselFirstRun` on).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KesselStatus {
    /// `"meet_kessel"` or null.
    pub offer: Option<&'static str>,
    /// The live Kessel, or null.
    pub kessel: Option<KesselView>,
    pub kessel_defaults: KesselDefaults,
}

/// A live Kessel on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KesselView {
    pub workspace_id: String,
    pub name: String,
    pub path: String,
}

/// `kesselSeat` on the wire: whether the server has a live Kessel, and
/// which, whatever `kesselFirstRun` says. (`kessel` is the switch-on
/// contract's, absent while it's off.)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KesselSeat {
    pub exists: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl KesselSeat {
    pub fn of(live: Option<&crate::orchestrator::Live>) -> Self {
        match live {
            Some(l) => KesselSeat { exists: true, workspace_id: Some(l.workspace_id.clone()), name: Some(l.name.clone()) },
            None => KesselSeat::default(),
        }
    }
}

/// What the Kessel sheet starts from: "Kessel", `kessel`, `<hire root>/kessel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KesselDefaults {
    pub name: String,
    pub handle: String,
    pub path: String,
}

/// Who is asking, for row visibility. The route resolves it from the
/// credential, never the body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Viewer {
    /// The owner daemon token (the desktop app and the CLI on the server).
    OwnerToken,
    /// A Connect login with this role.
    Login(Role),
}

impl Viewer {
    fn at_least(self, role: Role) -> bool {
        match self {
            Viewer::OwnerToken => true,
            Viewer::Login(r) => r >= role,
        }
    }
}

/// The existing state the rows are computed from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// A claude, codex or grok login is `signed_in`, or is an API key.
    pub llm_signed_in: bool,
    /// A workspace exists besides the audit sentinels.
    pub has_agent: bool,
    /// The tunnel is configured: subdomain, token held, enabled.
    pub tunnel_done: bool,
    /// Air-gap mode: the tunnel row is never shown.
    pub airgap: bool,
    /// The owner linked a login (`owner_account_prompt::view` is `Linked`).
    pub owner_linked: bool,
    /// Live paired phones for this person.
    pub phones: usize,
    /// The owner's `kesselFirstRun` switch.
    pub kessel_first_run: bool,
    /// The seat's live Kessel.
    pub kessel: Option<crate::orchestrator::Live>,
    /// The seat names a live Chief of Staff.
    pub chief_of_staff: bool,
    /// Where a new Kessel (Kessel) goes by default (`<hire root>/kessel`).
    pub kessel_default_path: String,
    /// Git and Apple's installer ([`dev_tools_from`]).
    pub dev_tools: DevTools,
    /// A person answered whether agents may report problems.
    pub agents_asked: bool,
}

/// What the `dev_tools` row knows: git, and Apple's installer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DevTools {
    /// No row: git runs (and no install started here), a git that is there
    /// fails (installing won't fix it; `k2 git-tools` says how), or an OS
    /// with no step (Windows).
    #[default]
    NoRow,
    /// macOS without Apple's Command Line Tools. `installing`: Apple's
    /// installer is open (`git_tools::install_state` says `installing`).
    AppleMissing { installing: bool },
    /// macOS: an install started here (this daemon run) and git runs now.
    AppleDone,
    /// Linux without git: the distro's install line.
    LinuxMissing { command: &'static str },
}

/// Pure: the `dev_tools` fact from git's probe and what the daemon knows.
/// `os` is `std::env::consts::OS`; `started` is
/// `git_tools::install_started_at`; `installer_running`, Apple's installer
/// window is up; `os_release`, `/etc/os-release` (Linux).
pub fn dev_tools_from(
    probe: &crate::git_safe::GitProbe,
    os: &str,
    started: Option<std::time::SystemTime>,
    now: std::time::SystemTime,
    installer_running: bool,
    os_release: &str,
) -> DevTools {
    use crate::git_safe::GitProbe;
    match (os, probe) {
        ("macos", GitProbe::Ready { .. }) if started.is_some() => DevTools::AppleDone,
        ("macos", GitProbe::NeedsAppleClt) => DevTools::AppleMissing {
            installing: crate::git_tools::install_state(probe, true, started, now, installer_running)
                == crate::git_tools::InstallState::Installing,
        },
        ("linux", GitProbe::Missing) => {
            DevTools::LinuxMissing { command: crate::git_tools::linux_install_command(os_release) }
        }
        _ => DevTools::NoRow,
    }
}

#[cfg(any(test, feature = "test-util"))]
thread_local! {
    static DEV_TOOLS_FOR_TEST: std::cell::Cell<Option<DevTools>> = const { std::cell::Cell::new(None) };
}

/// Test-only: [`load_facts`] on this thread reports `d` instead of probing
/// this machine's git, until the guard drops.
#[cfg(any(test, feature = "test-util"))]
pub fn dev_tools_for_test(d: DevTools) -> DevToolsTestGuard {
    let prev = DEV_TOOLS_FOR_TEST.with(|c| c.replace(Some(d)));
    DevToolsTestGuard { prev }
}

/// Restores what [`load_facts`] reports for `dev_tools` on drop.
#[cfg(any(test, feature = "test-util"))]
pub struct DevToolsTestGuard {
    prev: Option<DevTools>,
}

#[cfg(any(test, feature = "test-util"))]
impl Drop for DevToolsTestGuard {
    fn drop(&mut self) {
        DEV_TOOLS_FOR_TEST.with(|c| c.set(self.prev));
    }
}

/// The `dev_tools` fact on this machine now. Apple's installer is looked
/// for (`pgrep`) only while an install started here and git doesn't run.
pub fn dev_tools_now() -> DevTools {
    #[cfg(any(test, feature = "test-util"))]
    if let Some(d) = DEV_TOOLS_FOR_TEST.with(|c| c.get()) {
        return d;
    }
    let os = std::env::consts::OS;
    let probe = crate::git_safe::availability();
    let started = crate::git_tools::install_started_at();
    let installer_running = os == "macos"
        && started.is_some()
        && matches!(probe, crate::git_safe::GitProbe::NeedsAppleClt)
        && crate::git_tools::apple_installer_running();
    let os_release = if os == "linux" && matches!(probe, crate::git_safe::GitProbe::Missing) {
        std::fs::read_to_string("/etc/os-release").unwrap_or_default()
    } else {
        String::new()
    };
    dev_tools_from(&probe, os, started, std::time::SystemTime::now(), installer_running, &os_release)
}

/// A person's stored record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PersonRecord {
    pub hidden_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub skipped: BTreeSet<String>,
    /// "Not now" on the "Meet Kessel" offer.
    pub offer_dismissed_at: Option<i64>,
}

/// A change a person asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Hide,
    /// Clears hidden, finished and skips: every row not done is to do
    /// again (otherwise the next read would finish the list at once).
    Show,
    Skip(String),
    /// "Not now" on the "Meet Kessel" offer: stored for this person, kept by `show`.
    DismissOffer,
    /// Settings → Getting started's "Start setup again": what `Show` does,
    /// and the "Not now" on Meet Kessel cleared too, and the person's tours.
    Restart,
    /// A guided tour started, or moved to `step`: clears its stop.
    TourStep { tour: String, step: u32 },
    /// "Stop tour" at `step`.
    TourStop { tour: String, step: u32 },
    /// The tour's last step was taken: finished, back to step 0.
    TourFinish { tour: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// `skip` named a row this caller doesn't see (or no row at all).
    UnknownRow(String),
    /// A tour action named no tour in [`TOUR_IDS`].
    UnknownTour(String),
    /// A step past [`MAX_TOUR_STEP`].
    BadTourStep(u32),
    /// The tour isn't available to this person ([`tour_available`]), and
    /// (stop, finish) they never started it.
    TourNotAvailable(&'static str),
    Store(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::UnknownRow(r) => write!(f, "{r:?} is not a row on your setup list"),
            Error::UnknownTour(t) => write!(f, "{t:?} is not a tour: {}", TOUR_IDS.join(", ")),
            Error::BadTourStep(n) => write!(f, "step {n} is past the last step a tour may record ({MAX_TOUR_STEP})"),
            Error::TourNotAvailable(t) => write!(f, "{t} is not open to you yet"),
            Error::Store(e) => write!(f, "{e}"),
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Store(e.to_string())
    }
}

/// True when a tunnel config counts as set up: a subdomain, a token held
/// in the file or the vault (never read here), and not disabled. Whether
/// frpc is running is not asked: it can drop and recover by itself.
pub fn tunnel_configured(cfg: &crate::tunnel::TunnelConfig) -> bool {
    let token_held = !cfg.token.trim().is_empty()
        || cfg.token_home.as_deref() == Some(crate::tunnel::config::TOKEN_HOME_VAULT);
    !cfg.subdomain.trim().is_empty() && token_held && cfg.enabled
}

/// True when any live claude, codex or grok login is signed in or is an
/// API key.
pub fn llm_signed_in(entries: &[crate::llm_accounts::Entry]) -> bool {
    use crate::llm_accounts::Tool;
    entries.iter().any(|e| {
        matches!(e.tool(), Some(Tool::Claude | Tool::Codex | Tool::Grok))
            && (e.state == crate::llm_accounts::state::SIGNED_IN || e.is_api_key())
    })
}

/// The rows `viewer` sees, in order, with `skipped` applied.
pub fn rows(viewer: Viewer, facts: &Facts, skipped: &BTreeSet<String>) -> Vec<Row> {
    // A Voice & Chat only login never gets the list (its gate replaces
    // the whole app, and the route refuses it at the Member floor).
    if viewer == Viewer::Login(Role::VoiceChat) {
        return Vec::new();
    }
    let state = |id: &str, done: bool| {
        if done {
            State::Done
        } else if skipped.contains(id) {
            State::Skipped
        } else {
            State::Todo
        }
    };
    let mut out = Vec::new();
    // Developer tools first: Apple's download runs while the person signs
    // in. Its installer opens on the daemon's own screen, so on a Mac only
    // the owner token can use it; Linux's line is for anyone with a shell.
    match facts.dev_tools {
        DevTools::NoRow => {}
        DevTools::AppleMissing { installing } => {
            if viewer == Viewer::OwnerToken {
                let note = installing.then_some(NOTE_INSTALLING);
                out.push(Row { id: "dev_tools", state: state("dev_tools", false), opens: Some("dev_tools"), note });
            }
        }
        DevTools::AppleDone => {
            if viewer == Viewer::OwnerToken {
                out.push(Row { id: "dev_tools", state: State::Done, opens: Some("dev_tools"), note: None });
            }
        }
        DevTools::LinuxMissing { command } => {
            if viewer.at_least(Role::Admin) {
                out.push(Row { id: "dev_tools", state: state("dev_tools", false), opens: None, note: Some(command) });
            }
        }
    }
    if viewer.at_least(Role::Admin) {
        out.push(Row { id: "llm_sign_in", state: state("llm_sign_in", facts.llm_signed_in), opens: Some("llm_sign_in"), note: None });
        // Only a person at the Admin floor may answer for the server.
        out.push(Row { id: AGENT_REPORTS, state: state(AGENT_REPORTS, facts.agents_asked), opens: Some(AGENT_REPORTS), note: None });
    }
    if facts.kessel_first_run {
        // Kessel at first run: the Chief of Staff in `first_agent`'s place, for
        // the people who can make Kessel.
        if viewer.at_least(Role::Admin) {
            let (opens, note) =
                if facts.kessel.is_some() { (Some("kessel_thread_cos"), None) } else { (Some("kessel_sheet"), Some(NOTE_NEEDS_KESSEL)) };
            out.push(Row { id: "chief_of_staff", state: state("chief_of_staff", facts.chief_of_staff), opens, note });
        }
    } else {
        out.push(Row { id: "first_agent", state: state("first_agent", facts.has_agent), opens: Some("add_workspace"), note: None });
    }
    let tunnel_visible = viewer.at_least(Role::Owner) && !facts.airgap;
    let tunnel_state = state("tunnel", facts.tunnel_done);
    if tunnel_visible {
        out.push(Row { id: "tunnel", state: tunnel_state, opens: Some("tunnel"), note: None });
    }
    let phone_state = state("phone", facts.phones > 0);
    // Q-C: the phone row stays open before the tunnel is on, with a note,
    // and takes the person to the tunnel step first when they can do it.
    // Air-gap has no tunnel to point at; a done row needs no note.
    let (opens, note) = if facts.tunnel_done || facts.airgap || phone_state == State::Done {
        ("phone", None)
    } else if tunnel_visible && tunnel_state == State::Todo {
        ("tunnel", Some(NOTE_NEEDS_TUNNEL))
    } else {
        ("phone", Some(NOTE_NEEDS_TUNNEL))
    };
    out.push(Row { id: "phone", state: phone_state, opens: Some(opens), note });
    if viewer == Viewer::OwnerToken && !facts.owner_linked {
        out.push(Row { id: "own_sign_in", state: state("own_sign_in", false), opens: Some("owner_account_prompt"), note: None });
    }
    out
}

/// The existing-install cutoff (unix seconds), when this server had one.
pub fn cutoff(conn: &Connection) -> Result<Option<i64>, Error> {
    Ok(conn
        .query_row("SELECT existing_cutoff FROM first_run_meta WHERE id = 1", [], |r| r.get::<_, Option<i64>>(0))
        .optional()?
        .flatten())
}

/// Whether this server is already in use, by migration 0290's rule: it has
/// an existing-install cutoff, or a project that isn't an audit sentinel,
/// or any LLM account (removed ones count, as in 0290). A brand-new
/// server's first boot answers false. Read by
/// `app_settings::apply_new_server_defaults` at daemon boot.
pub fn server_in_use(conn: &Connection) -> Result<bool, Error> {
    if cutoff(conn)?.is_some() {
        return Ok(true);
    }
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM projects WHERE id NOT IN ('_orphan', '_broadcast'))
             OR EXISTS (SELECT 1 FROM llm_accounts)",
        [],
        |r| r.get::<_, bool>(0),
    )?)
}

/// Whether a person with no record counts as finished: there is a cutoff,
/// and they are the owner or a login made before it.
pub fn treated_finished(cutoff: Option<i64>, people: &People, person: &str) -> bool {
    let Some(cut) = cutoff else { return false };
    person == OWNER || people.user(person).is_some_and(|u| u.created_at.timestamp() < cut)
}

/// A person's record, `None` when they have none.
pub fn load_record(conn: &Connection, person: &str) -> Result<Option<PersonRecord>, Error> {
    let row = conn
        .query_row(
            "SELECT hidden_at, finished_at, skipped_json, offer_dismissed_at FROM first_run_person WHERE person_key = ?1",
            params![person],
            |r| {
                Ok((
                    r.get::<_, Option<i64>>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                ))
            },
        )
        .optional()?;
    let Some((hidden_at, finished_at, skipped_json, offer_dismissed_at)) = row else { return Ok(None) };
    let skipped: BTreeSet<String> = serde_json::from_str(&skipped_json)
        .map_err(|e| Error::Store(format!("first_run_person {person}: skipped_json: {e}")))?;
    Ok(Some(PersonRecord { hidden_at, finished_at, skipped, offer_dismissed_at }))
}

/// Make the person's record if it doesn't exist, finished already when the
/// cutoff says they are.
fn ensure_record(conn: &Connection, people: &People, person: &str, now: i64) -> Result<(), Error> {
    let finished_at = treated_finished(cutoff(conn)?, people, person).then_some(now);
    conn.execute(
        "INSERT OR IGNORE INTO first_run_person (person_key, hidden_at, finished_at, skipped_json) VALUES (?1, NULL, ?2, '[]')",
        params![person, finished_at],
    )?;
    Ok(())
}

/// The status for `person` as `viewer`, writing `finished_at` once when
/// every visible row is complete. Pure apart from the database.
pub fn status_on(
    conn: &Connection,
    people: &People,
    person: &str,
    viewer: Viewer,
    facts: &Facts,
    enabled: bool,
    now: i64,
) -> Result<Status, Error> {
    let record = load_record(conn, person)?;
    let (hidden, mut finished, skipped) = match &record {
        Some(r) => (r.hidden_at.is_some(), r.finished_at.is_some(), r.skipped.clone()),
        None => (false, treated_finished(cutoff(conn)?, people, person), BTreeSet::new()),
    };
    let dismissed = record.as_ref().is_some_and(|r| r.offer_dismissed_at.is_some());
    let kessel = kessel_status(viewer, facts, dismissed);
    let rows = rows(viewer, facts, &skipped);
    let mut newly_finished = false;
    if !finished && !rows.is_empty() && rows.iter().all(|r| r.state.complete()) {
        ensure_record(conn, people, person, now)?;
        conn.execute(
            "UPDATE first_run_person SET finished_at = ?2 WHERE person_key = ?1 AND finished_at IS NULL",
            params![person, now],
        )?;
        finished = true;
        newly_finished = true;
    }
    let offers = offers(viewer, facts, &skipped, enabled, finished);
    let tours = tours(viewer, facts, &load_tours(conn, person)?);
    Ok(Status {
        enabled,
        hidden,
        finished,
        rows,
        kessel,
        kessel_first_run: facts.kessel_first_run,
        kessel_seat: KesselSeat::of(facts.kessel.as_ref()),
        offers,
        tours,
        newly_finished,
    })
}

/// Whether `viewer` may take `tour` now (module docs, Guided tours): at
/// the Member floor, whatever the setup list's switch; the workspace tour
/// once there is a workspace, and so does saying hello to your agent, which
/// is also open while no AI tool is signed in (its row asks for one first).
pub fn tour_available(tour: &str, viewer: Viewer, facts: &Facts) -> bool {
    if !viewer.at_least(Role::Member) {
        return false;
    }
    let has_agent = facts.has_agent || facts.kessel.is_some();
    match tour {
        TOUR_APP | TOUR_MAKE_AGENT => true,
        TOUR_WORKSPACE => has_agent,
        TOUR_HELLO => has_agent || !facts.llm_signed_in,
        _ => false,
    }
}

/// Every tour in [`TOUR_IDS`] order, with `stored` progress applied.
pub fn tours(viewer: Viewer, facts: &Facts, stored: &BTreeMap<String, TourRecord>) -> Vec<Tour> {
    TOUR_IDS
        .iter()
        .map(|&id| {
            let rec = stored.get(id).cloned().unwrap_or_default();
            Tour {
                id,
                available: tour_available(id, viewer, facts),
                step: rec.step,
                finished: rec.finished_at.is_some(),
                started_at: rec.started_at,
                stopped_at: rec.stopped_at,
            }
        })
        .collect()
}

/// `person`'s stored tours, by tour id (ids no longer in [`TOUR_IDS`] are
/// read and ignored by [`tours`]).
pub fn load_tours(conn: &Connection, person: &str) -> Result<BTreeMap<String, TourRecord>, Error> {
    let mut stmt = conn.prepare(
        "SELECT tour_id, step, started_at, stopped_at, finished_at FROM first_run_tour WHERE person_key = ?1",
    )?;
    let rows = stmt.query_map(params![person], |r| {
        Ok((
            r.get::<_, String>(0)?,
            TourRecord {
                step: u32::try_from(r.get::<_, i64>(1)?).unwrap_or(0).min(MAX_TOUR_STEP),
                started_at: r.get(2)?,
                stopped_at: r.get(3)?,
                finished_at: r.get(4)?,
            },
        ))
    })?;
    let out = rows.collect::<Result<BTreeMap<_, _>, _>>()?;
    Ok(out)
}

/// The tour id as [`TOUR_IDS`] spells it, or [`Error::UnknownTour`].
pub fn tour_id(tour: &str) -> Result<&'static str, Error> {
    let t = tour.trim();
    TOUR_IDS.iter().copied().find(|id| *id == t).ok_or_else(|| Error::UnknownTour(t.to_string()))
}

/// Apply a tour action for `person` (no other first-run state is touched).
/// Starting or moving on needs the tour available; stopping and finishing
/// also take a tour the person already started.
fn apply_tour(conn: &Connection, person: &str, viewer: Viewer, facts: &Facts, action: &Action, now: i64) -> Result<(), Error> {
    let (tour, step) = match action {
        Action::TourStep { tour, step } | Action::TourStop { tour, step } => (tour, *step),
        Action::TourFinish { tour } => (tour, 0),
        _ => return Ok(()),
    };
    let id = tour_id(tour)?;
    if step > MAX_TOUR_STEP {
        return Err(Error::BadTourStep(step));
    }
    let started = load_tours(conn, person)?.contains_key(id);
    let may = tour_available(id, viewer, facts) || (started && !matches!(action, Action::TourStep { .. }));
    if !may {
        return Err(Error::TourNotAvailable(id));
    }
    let sql = match action {
        Action::TourStep { .. } => {
            "INSERT INTO first_run_tour (person_key, tour_id, step, started_at) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT (person_key, tour_id) DO UPDATE SET step = excluded.step, stopped_at = NULL, \
             started_at = COALESCE(started_at, excluded.started_at)"
        }
        Action::TourStop { .. } => {
            "INSERT INTO first_run_tour (person_key, tour_id, step, started_at, stopped_at) VALUES (?1, ?2, ?3, ?4, ?4) \
             ON CONFLICT (person_key, tour_id) DO UPDATE SET step = excluded.step, stopped_at = excluded.stopped_at, \
             started_at = COALESCE(started_at, excluded.started_at)"
        }
        _ => {
            "INSERT INTO first_run_tour (person_key, tour_id, step, started_at, finished_at) VALUES (?1, ?2, ?3, ?4, ?4) \
             ON CONFLICT (person_key, tour_id) DO UPDATE SET step = 0, stopped_at = NULL, \
             finished_at = excluded.finished_at, started_at = COALESCE(started_at, excluded.started_at)"
        }
    };
    conn.execute(sql, params![person, id, step, now])?;
    Ok(())
}

/// The cards to offer (module docs, Agent reports): the agent-reports card
/// while nobody answered, for the Admin floor, while this person's list
/// isn't in progress (its row asks then) and they haven't skipped the row
/// or said "Ask me later".
pub fn offers(viewer: Viewer, facts: &Facts, skipped: &BTreeSet<String>, enabled: bool, finished: bool) -> Vec<&'static str> {
    let list_in_progress = enabled && !finished;
    let agent_reports =
        viewer.at_least(Role::Admin) && !facts.agents_asked && !skipped.contains(AGENT_REPORTS) && !list_in_progress;
    if agent_reports {
        vec![AGENT_REPORTS]
    } else {
        Vec::new()
    }
}

/// The `offer`, `kessel` and `kesselDefaults` part, `None` while `kesselFirstRun` is off.
pub fn kessel_status(viewer: Viewer, facts: &Facts, dismissed: bool) -> Option<KesselStatus> {
    if !facts.kessel_first_run {
        return None;
    }
    let offer = (facts.llm_signed_in && facts.kessel.is_none() && viewer.at_least(Role::Admin) && !dismissed)
        .then_some(OFFER_MEET_KESSEL);
    Some(KesselStatus {
        offer,
        kessel: facts.kessel.as_ref().map(|l| KesselView { workspace_id: l.workspace_id.clone(), name: l.name.clone(), path: l.path.clone() }),
        kessel_defaults: KesselDefaults {
            name: crate::orchestrator::DEFAULT_NAME.to_string(),
            // The folder's name: `kessel5` while another workspace holds `kessel`.
            handle: std::path::Path::new(&facts.kessel_default_path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| crate::orchestrator::DEFAULT_HANDLE.to_string()),
            path: facts.kessel_default_path.clone(),
        },
    })
}

/// Apply `action` for `person`, then answer the new status. `skip` must
/// name a row `viewer` sees today.
#[allow(clippy::too_many_arguments)]
pub fn apply_on(
    conn: &Connection,
    people: &People,
    person: &str,
    viewer: Viewer,
    facts: &Facts,
    enabled: bool,
    action: &Action,
    now: i64,
) -> Result<Status, Error> {
    if matches!(action, Action::TourStep { .. } | Action::TourStop { .. } | Action::TourFinish { .. }) {
        // Tours keep their own table: hidden, skips and finished stay as
        // they are.
        apply_tour(conn, person, viewer, facts, action, now)?;
        return status_on(conn, people, person, viewer, facts, enabled, now);
    }
    ensure_record(conn, people, person, now)?;
    match action {
        Action::Hide => {
            conn.execute(
                "UPDATE first_run_person SET hidden_at = ?2 WHERE person_key = ?1",
                params![person, now],
            )?;
        }
        Action::Show => {
            conn.execute(
                "UPDATE first_run_person SET hidden_at = NULL, finished_at = NULL, skipped_json = '[]' WHERE person_key = ?1",
                params![person],
            )?;
        }
        Action::Skip(row) => {
            let row = row.trim();
            let current = load_record(conn, person)?.unwrap_or_default();
            if !rows(viewer, facts, &current.skipped).iter().any(|r| r.id == row) {
                return Err(Error::UnknownRow(row.to_string()));
            }
            let mut skipped = current.skipped;
            skipped.insert(row.to_string());
            let json = serde_json::to_string(&skipped).map_err(|e| Error::Store(e.to_string()))?;
            conn.execute(
                "UPDATE first_run_person SET skipped_json = ?2 WHERE person_key = ?1",
                params![person, json],
            )?;
        }
        Action::DismissOffer => {
            conn.execute(
                "UPDATE first_run_person SET offer_dismissed_at = ?2 WHERE person_key = ?1",
                params![person, now],
            )?;
        }
        Action::Restart => restart_on(conn, people, person, now)?,
        Action::TourStep { .. } | Action::TourStop { .. } | Action::TourFinish { .. } => {}
    }
    status_on(conn, people, person, viewer, facts, enabled, now)
}

/// Start `person`'s setup again ([`Action::Restart`]): hidden, finished,
/// skips and the "Not now" on Meet Kessel cleared, and their tours
/// deleted (each is to take again). Also run for a Member whose ask the
/// owner or an admin said yes to (`first_run_routes`).
pub fn restart_on(conn: &Connection, people: &People, person: &str, now: i64) -> Result<(), Error> {
    ensure_record(conn, people, person, now)?;
    conn.execute(
        "UPDATE first_run_person SET hidden_at = NULL, finished_at = NULL, skipped_json = '[]', offer_dismissed_at = NULL \
         WHERE person_key = ?1",
        params![person],
    )?;
    conn.execute("DELETE FROM first_run_tour WHERE person_key = ?1", params![person])?;
    Ok(())
}

/// Live paired phones for `person`: the owner's are every linked login's
/// (none when nothing is linked); any other person's are their login's.
/// Counted the way `GET /cli/auth/devices` lists them.
pub fn phones_for(people: &People, person: &str) -> Result<usize, String> {
    let logins = if person == OWNER { people.owner_aliases() } else { vec![person.to_string()] };
    let mut n = 0;
    for login in logins {
        n += crate::connect_users::device_sessions(Some(&login))?.len();
    }
    Ok(n)
}

/// Read every row's existing state for `person` (the server-wide rows are
/// the same for everyone).
pub fn load_facts(conn: &Connection, people: &People, settings: &crate::app_settings::AppSettings, person: &str) -> Result<Facts, String> {
    let entries = crate::llm_accounts::list(conn).map_err(|e| e.to_string())?;
    let kessel = crate::orchestrator::live_kessel(conn).map_err(|e| e.to_string())?;
    let chief_of_staff = crate::orchestrator::live_chief_of_staff(conn).map_err(|e| e.to_string())?.is_some();
    // Kessel is K2's own agent, not the person's first: it doesn't count.
    let kessel_id = kessel.as_ref().map(|l| l.workspace_id.as_str());
    let has_agent = crate::projects_ops::projects_list_on(conn)?.iter().any(|p| Some(p.id.as_str()) != kessel_id);
    let kessel_default_path = kessel_default_path(conn);
    let tunnel = crate::tunnel::config::load_without_token()?;
    let prompt = crate::owner_account_prompt::view(
        people,
        &settings.owner_account_prompt,
        None,
        None,
        env!("CARGO_PKG_VERSION"),
    );
    Ok(Facts {
        llm_signed_in: llm_signed_in(&entries),
        has_agent,
        tunnel_done: tunnel_configured(&tunnel),
        airgap: crate::airgap::enabled(),
        owner_linked: prompt.reason == crate::owner_account_prompt::Reason::Linked,
        phones: phones_for(people, person)?,
        kessel_first_run: settings.kessel_first_run,
        kessel,
        chief_of_staff,
        kessel_default_path,
        dev_tools: dev_tools_now(),
        agents_asked: crate::product_feedback::settings::load().agents_asked(),
    })
}

/// `<hire root>/<handle>`, from the effective root (the stored one, else
/// `~/<cli>-agents` or an upgraded box's `~/k2-agents`:
/// [`crate::hire::root::effective_root`]), for
/// the handle a new Kessel would get ([`crate::orchestrator::default_handle`]:
/// `kessel`, or `kessel5` while another workspace holds `kessel`; `kessel`
/// again when both are held, and making it then says so).
pub fn kessel_default_path(conn: &Connection) -> String {
    let home = crate::paths::home_dir().unwrap_or_default();
    let root = crate::hire::root::effective_root(crate::hire::root::stored_root(conn), Some(&home))
        .unwrap_or_else(|| home.join(crate::hire::root::DEFAULT_ROOT_DIR));
    let handle = crate::orchestrator::default_handle(conn).unwrap_or(crate::orchestrator::DEFAULT_HANDLE);
    root.join(handle).to_string_lossy().into_owned()
}

/// The claude, codex and grok tools signed in (as [`llm_signed_in`] counts).
pub fn signed_in_tools(entries: &[crate::llm_accounts::Entry]) -> Vec<&'static str> {
    use crate::llm_accounts::Tool;
    let mut out = Vec::new();
    for t in [Tool::Claude, Tool::Codex, Tool::Grok] {
        if llm_signed_in(&entries.iter().filter(|e| e.tool() == Some(t)).cloned().collect::<Vec<_>>()) {
            out.push(t.as_str());
        }
    }
    out
}

#[cfg(test)]
#[path = "first_run_tests.rs"]
mod tests;
