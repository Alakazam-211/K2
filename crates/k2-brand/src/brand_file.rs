//! Reads one brand file and writes the Rust that `lib.rs` includes.
//!
//! The build script uses this module (`#[path]` in `build.rs`), and so do
//! this crate's tests, on small brand files of their own. Every refusal
//! names the file and the field.
//!
//! What it reads: `id`, `schema`, `[names]`, the `[cli]` table, and the
//! tables a hosted box of the brand needs (`[zones]`, `[control]`,
//! `[feeds]`, `[machine]`, `[look]`, `[links]`, `[mail]`,
//! `[phone]`, `[sew]`, `[install]`), and from `[package]` the bundle id,
//! the update feed and the URL scheme (the app's identity). `[package]`'s
//! packaging values and `[update]` are read by their own readers too
//! (`scripts/brand-values.mjs`, `crates/k2-release-keys`); a table or key
//! it does not know stops the build.
//!
//! A field the brand leaves out takes the default brand's value
//! (`brand/k2`, which spells every field: [`load`]), or is made from the
//! brand's own names where the field says so (`names.short` is the
//! product's name). So brand/k2's file is today's values, and no value is
//! spelled in this code. The machine names (`[machine]`) are read from
//! the generated consts everywhere (K5 preview build, lane L1), so a brand
//! may name its own; one with its own home must have its own app id too
//! (two brands that share ids would share launchd labels and keychain
//! items while keeping separate homes).
//!
//! The app's identity (`ids`: the bundle id and its helpers' ids, the
//! launchd labels, the keychain services, the power helper's paths, the
//! URL scheme) is made from `[package] bundle_id` here and nowhere else
//! ([`Ids::from_bundle`]). For brand/k2 every one of them is today's
//! value byte for byte (the tests spell them).
//!
//! The few fields that have no name in them, only a setting (the URL
//! scheme, `machine.port_offset`, the `[install]` switches), have a fixed
//! default when the brand leaves them out: none, 0 and on. Those are what the code does today, so brand/k2's
//! file does not spell them.
//!
//! A brand that isn't ours ([`ours::is_ours`]: not k2 or k5 in this
//! repo's own `brand/<id>`) may not leave out a field whose default names
//! us or reaches us: it sets each one in [`SETS_ITS_OWN`] to a value that
//! is not the default brand's (a link may be `""`, none), and each one in
//! [`SETS_ON_PURPOSE`] to any value. Left out, a partner's build would say
//! our company, our sign-in name, our site, our support or contact
//! address or our repo, look for our updates, or join our mail and phone
//! app without anyone choosing it. `[machine]` (the code's own names)
//! stays ours when left out. `[control]` is set on purpose too
//! (`control.connect` is in [`SETS_ON_PURPOSE`], and the table is all six
//! or none), so a partner never reaches our k2.dev endpoints by leaving
//! the table out; its six may be our shared services' k5.dev twins.
//!
//! Such a brand also keeps its names apart from ours and from its own
//! boxes ([`check_not_ours`], [`check_no_k2_dev`]): its sign-in edge's zone
//! is under its own domain, never k2.dev or k5.dev (a password is typed
//! there); its box zone is too; its site and mail never share a name with
//! its boxes; no value in its file names k2.dev (only its `[control]` and
//! its nameservers may name k5.dev, our shared services); and its edge keys
//! are its own ([`EDGE_KEYS_RULE`]).
//!
//! The tokens an install writes (the PATH block's two marker lines, the
//! fish file's name, the system-wide path) are made here, by
//! [`path_markers`], [`install_tokens`] and [`system_cli_path`], and nowhere
//! else: other crates take them as generated constants.
//!
//! The product's name and the command's name are two values a brand sets
//! apart; neither is made from the other. The PATH block's markers carry
//! the product's name (`# >>> <product> CLI >>>`, K2's ruling); the file
//! names and paths carry the command's. Builds before that ruling wrote the
//! markers with the command in upper case; when that form differs from
//! the product's, it is listed as an earlier form ([`earlier_markers`]),
//! so an install or an undo still finds and replaces such a block.

use std::path::Path;

#[path = "ours.rs"]
pub mod ours;

#[path = "brand_file_hosts.rs"]
pub mod hosts;
use hosts::{
    check_account_db_not_ours, check_app_zone, check_box_zones, check_claim_keys, check_control_whole, check_no_k2_dev,
    check_ours_hold_none, get_account_db, get_claim_keys, get_edge_keys, get_nameservers, get_reserved, key_list_literal,
    render_zones, url_host, CONTROL_TABLE_KEYS,
};
#[cfg(test)]
use hosts::CONTROL_KEYS;

#[cfg(test)]
#[path = "brand_file_hosts_tests.rs"]
mod hosts_tests;

pub mod agent_file {
//! `[agent]`: the server's own agent, the one that runs a server's setup
//! and hires a person's Chief of Staff (Kessel in ours). Its default name
//! and the handle (and folder name) a new one gets: our brands spell
//! Kessel and kessel (brand/k2; k5 inherits them); a brand that isn't ours
//! names its own, or gets [`NEUTRAL_SERVER_AGENT`] and
//! [`NEUTRAL_SERVER_HANDLE`], and never ours. Only a new agent takes the
//! handle: one already made keeps its own (the seat names its workspace
//! by id). scripts/brand/lint.py checks the same.

use super::*;

/// The keys `[agent]` may hold.
pub const TABLE_KEYS: &[&str] = &["server_name", "server_handle"];

/// What a brand that isn't ours calls the server's own agent when its file
/// leaves `agent.server_name` out: a plain description, never our agent's
/// name (Kessel).
pub const NEUTRAL_SERVER_AGENT: &str = "Server Assistant";

/// Its handle when the file leaves `agent.server_handle` out: never ours
/// (kessel).
pub const NEUTRAL_SERVER_HANDLE: &str = "assistant";

/// `[agent]`, resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    /// `agent.server_name`: the agent's default name.
    pub server_name: String,
    /// `agent.server_handle`: a new one's handle and folder name, its
    /// address in messages.
    pub server_handle: String,
}

/// The brand file's `[agent]`, each key the default brand's (`base`) when
/// the file leaves it out.
pub(super) fn get_agent(doc: &toml::Table, base: Option<&Agent>) -> Result<Agent, String> {
    Ok(Agent {
        server_name: inherit(
            get_str(doc, "agent", "server_name", check_name)?,
            base.map(|a| &a.server_name),
            "agent.server_name",
        )?,
        server_handle: inherit(
            get_str(doc, "agent", "server_handle", check_prefix)?,
            base.map(|a| &a.server_handle),
            "agent.server_handle",
        )?,
    })
}

/// A brand that isn't ours and leaves a key out gets the neutral value,
/// never ours (which it would otherwise take from the default brand).
pub(super) fn neutral_for_partner(doc: &toml::Table, ours: bool, has_base: bool, agent: &mut Agent) {
    if ours || !has_base {
        return;
    }
    if !is_set(doc, "agent.server_name") {
        agent.server_name = NEUTRAL_SERVER_AGENT.to_string();
    }
    if !is_set(doc, "agent.server_handle") {
        agent.server_handle = NEUTRAL_SERVER_HANDLE.to_string();
    }
}

/// A brand that isn't ours names neither the default brand's agent nor its
/// handle.
pub(super) fn check_not_ours(mine: &Agent, theirs: &Agent) -> Result<(), String> {
    for (field, m, t) in [
        ("agent.server_name", &mine.server_name, &theirs.server_name),
        ("agent.server_handle", &mine.server_handle, &theirs.server_handle),
    ] {
        if m == t {
            return Err(format!(
                "{field} is the default brand's own value {m:?}: a brand that isn't ours sets its own"
            ));
        }
    }
    Ok(())
}

/// The `agent` module of the rendered brand: the name, the handle and the
/// handle a new one gets while another workspace holds that one.
pub(super) fn render(a: &Agent) -> String {
    format!(
        "
/// `[agent]`: the server's own agent.
pub mod agent {{
    /// Its default name (Kessel in ours).
    pub const SERVER_NAME: &str = {name:?};
    /// A new one's handle and folder name (kessel in ours).
    pub const SERVER_HANDLE: &str = {handle:?};
    /// The handle it gets while another workspace holds that one.
    pub const SERVER_FALLBACK_HANDLE: &str = {fallback:?};
}}
",
        name = a.server_name,
        handle = a.server_handle,
        fallback = format!("{}5", a.server_handle),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> toml::Table {
        toml::from_str(text).expect("TOML")
    }

    fn ours() -> Agent {
        Agent { server_name: "Kessel".into(), server_handle: "kessel".into() }
    }

    #[test]
    fn a_partner_that_leaves_the_agent_out_gets_the_neutral_one_never_ours() {
        let empty = doc("");
        let mut a = get_agent(&empty, Some(&ours())).expect("inherits");
        assert_eq!(a, ours(), "read alone, a left-out key is the default brand's");
        neutral_for_partner(&empty, false, true, &mut a);
        assert_eq!((a.server_name.as_str(), a.server_handle.as_str()), (NEUTRAL_SERVER_AGENT, NEUTRAL_SERVER_HANDLE));
        let mut kept = ours();
        neutral_for_partner(&empty, true, true, &mut kept);
        assert_eq!(kept, ours(), "our brands keep Kessel");
        let named = doc("[agent]\nserver_name = \"Hub Helper\"\n");
        let mut b = get_agent(&named, Some(&ours())).expect("reads");
        neutral_for_partner(&named, false, true, &mut b);
        assert_eq!((b.server_name.as_str(), b.server_handle.as_str()), ("Hub Helper", NEUTRAL_SERVER_HANDLE));
    }

    #[test]
    fn ours_is_refused_for_a_partner_and_a_bad_handle_is_refused() {
        let e = check_not_ours(&Agent { server_name: "Hub".into(), server_handle: "kessel".into() }, &ours()).unwrap_err();
        assert!(e.starts_with("agent.server_handle is the default brand's own value \"kessel\""), "{e}");
        let e = check_not_ours(&ours(), &ours()).unwrap_err();
        assert!(e.starts_with("agent.server_name is the default brand's own value \"Kessel\""), "{e}");
        assert!(check_not_ours(&Agent { server_name: "Hub".into(), server_handle: "hub".into() }, &ours()).is_ok());
        let bad = doc("[agent]\nserver_handle = \"Hub Helper\"\n");
        assert!(get_agent(&bad, Some(&ours())).unwrap_err().contains("agent.server_handle"));
        assert!(get_agent(&doc(""), None).unwrap_err().contains("agent.server_name is missing"));
    }

    #[test]
    fn the_rendered_module_names_the_agent_its_handle_and_the_fallback() {
        let out = render(&Agent { server_name: "Hub Helper".into(), server_handle: "hubhelper".into() });
        for line in [
            "pub mod agent {\n",
            "    pub const SERVER_NAME: &str = \"Hub Helper\";\n",
            "    pub const SERVER_HANDLE: &str = \"hubhelper\";\n",
            "    pub const SERVER_FALLBACK_HANDLE: &str = \"hubhelper5\";\n",
        ] {
            assert!(out.contains(line), "{line:?} in:\n{out}");
        }
    }
}
}
use agent_file::Agent;

/// Why this brand can't be built for `target_os` (cargo's
/// `CARGO_CFG_TARGET_OS`), if it can't: a brand with `cli.no_bash` true has
/// no command on Windows, which has only the shell CLI until the k5
/// program ships there, so no Windows build of it is made.
pub fn target_refusal(b: &Brand, target_os: &str) -> Option<String> {
    (b.no_bash && target_os == "windows").then(|| {
        "cli.no_bash is true and the target is Windows: a build with no shell CLI has no \
         command on Windows until the k5 program ships there; no Windows build \
         of this brand"
            .to_string()
    })
}

/// The one schema this reader knows.
const SCHEMA: i64 = 1;

/// The keys `[cli]` may hold.
const CLI_KEYS: &[&str] = &["name", "aliases", "no_bash"];

/// The keys one alias may hold.
const ALIAS_KEYS: &[&str] = &["name", "mode"];

/// The top-level keys and tables a brand file may hold.
const TOP_KEYS: &[&str] = &[
    "id", "schema", "names", "cli", "package", "update", "zones", "control", "feeds", "machine",
    "look", "links", "mail", "phone", "sew", "agent", "install",
];

/// The keys each table this reader checks may hold (`[cli]` has its own).
const TABLE_KEYS: &[(&str, &[&str])] = &[
    (
        "names",
        &["product", "short", "company", "lockup", "server", "login"],
    ),
    ("zones", &["label", "app", "nameservers", "edge_keys", "reserved"]),
    ("control", CONTROL_TABLE_KEYS),
    ("feeds", &["daemon", "downloads", "app_updates"]),
    ("update", &["keys"]),
    ("machine", &["home", "binary_prefix", "unit_prefix", "port_offset", "env_prefix"]),
    (
        "package",
        &[
            "bundle_id",
            "update_feed",
            "desktop_id",
            "gui_binary",
            "url_scheme",
        ],
    ),
    ("install", INSTALL_KEYS),
    ("look", &["icons", "accent"]),
    (
        "links",
        &[
            "site",
            "support_email",
            "contact_email",
            "repo",
            "support_url",
            "terms",
            "privacy",
            "dashboard",
            "feedback",
        ],
    ),
    ("mail", &["system_from", "system_from_name", "postal"]),
    ("phone", &["bundle_id", "team_id", "push_topic"]),
    ("sew", &["call_name"]),
    ("agent", agent_file::TABLE_KEYS),
];

/// Why a brand file may name no root-helper key (K2's ruling): every
/// brand's build ships our signed root helper.
const ROOT_HELPER_REFUSED: &str = "the root helper runs as root and is signed only by K5's release keys; partner builds ship ours (a new owner decision is needed if a partner runs its own servers)";

/// A table or key about the root helper's keys: `root_helper`, `root_helper_keys`, ...
fn names_root_helper(key: &str) -> bool {
    key.starts_with("root_helper")
}

/// `[install]`: what a build may set up on the machine beside itself. A
/// side-by-side build (brand/k5-preview) turns them off. (The table names
/// no `root_helper` key: such keys are refused, so the root helper and the
/// power helper are `system_helpers`.)
const INSTALL_KEYS: &[&str] = &["agent_hooks", "system_helpers", "takeover", "path_links"];

/// The fixed ports `machine.port_offset` moves (the air-gap LAN front
/// 38471, the loopback Caddy 38472, the :443 front's Caddy 38473 and App
/// door 38474): an offset keeps all four clear of the default's own and
/// below K2's App ports (38600 and up).
pub const PORT_OFFSET_MAX: u16 = 120;

/// The keys one signing key (`[update] keys`) may hold.
const KEY_KEYS: &[&str] = &["role", "key_id", "pubkey"];

/// The keys one sign-in edge key (`[zones] edge_keys`) may hold.
const EDGE_KEY_KEYS: &[&str] = &["kid", "pubkey"];

/// The rule for `zones.edge_keys`, in the refusals that name it and in
/// scripts/brand/lint.py (the same text).
pub const EDGE_KEYS_RULE: &str = "zones.edge_keys is the trust root for password logins: a box takes a password login only when the sign-in edge signed it with one of these keys. Each private half is generated on the machine where the edge runs (our relays, for a brand that isn't ours), one key per app zone; it is never put in a repo, a CI log, a command's arguments or a message, and only the edge proxy's user can read it. Its custody is recorded: who generated it, where, and how it rotates. A rotation adds the new kid first and removes the old one after. Each key is the brand's own: never one of ours, never another brand's";

/// The fields a brand that isn't ours must set to a value of its own: each
/// one's default names us or reaches us (our company, our sign-in name,
/// our zone, our sign-in edge's zone and its keys, our site, our support
/// and contact addresses, our source repo, our account page, our feedback
/// form, our update feeds, our update keys), and the app's identity: its
/// bundle id (the ids made from it: helpers, launchd labels, keychain
/// services) and its home folder. A link here may be `""` (none), which is
/// not ours.
pub const SETS_ITS_OWN: &[&str] = &[
    "package.bundle_id",
    "machine.home",
    "names.company",
    "names.login",
    "zones.label",
    "zones.app",
    "zones.edge_keys",
    "links.site",
    "links.support_email",
    "links.contact_email",
    "links.repo",
    "links.dashboard",
    "links.feedback",
    "feeds.daemon",
    "feeds.downloads",
    "package.update_feed",
    "update.keys",
];

/// The fields a brand that isn't ours must set, to any value (ours too,
/// when it means it): whether its boxes join Postal, the phone app they
/// pair with, the nameservers that serve its zones (ours serve partner
/// zones), where its Apps' updates are hosted (`""`: none), and its control
/// endpoints (`control.connect`; `[control]` is all six or none, so this
/// brings the other five). `look.icons` is asked for only by the hosted
/// lint (scripts/brand/lint.py --hosted) until something reads it; it
/// joins this list then.
pub const SETS_ON_PURPOSE: &[&str] = &[
    "mail.postal",
    "phone.bundle_id",
    "phone.team_id",
    "phone.push_topic",
    "zones.nameservers",
    "feeds.app_updates",
    "control.connect",
];

/// A brand file, checked.
#[derive(Debug)]
pub struct Brand {
    pub id: String,
    pub product: String,
    pub cli_name: String,
    pub aliases: Vec<Alias>,
    /// The brand is ours ([`ours::is_ours`]); the build writes it as
    /// `IS_OURS`.
    pub ours: bool,
    /// `package.update_feed`, when set: the desktop app's update manifest
    /// (scripts/brand-values.mjs reads `[package]`; this reader checks it
    /// only for its shape and that a brand not ours has its own).
    pub update_feed: Option<String>,
    /// `update.keys`, when set, as (key id, key line) (crates/k2-release-keys
    /// compiles them; this reader checks their shape and that a brand not
    /// ours carries none of the default brand's).
    pub update_keys: Vec<(String, String)>,
    /// `cli.no_bash`: the build carries no shell CLI (`cli/k2`) at all, no
    /// copy and no fallback. Not taken from the default brand: a file that
    /// leaves it out gets `true`, so only a brand that says `false` ships
    /// the shell (brand/k2 and brand/k5 do).
    pub no_bash: bool,
    /// Every other field, each the brand's own, the default brand's, or
    /// made from the brand's names.
    pub fields: Fields,
}

/// The fields a hosted box of the brand needs, resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fields {
    /// `names.short`: the name where space is short. Default: the product's.
    pub short: String,
    /// `names.company`: who makes it.
    pub company: String,
    /// `names.lockup`: the product with its maker. Default: `<product> by <company>`.
    pub lockup: String,
    /// `names.server`: what a box is called. Default: `<product> Server`.
    pub server: String,
    /// `names.login`: the account people sign in with.
    pub login: String,
    /// `zones.label`: the zone boxes are named under, `<label>.<zone>`.
    pub label_zone: String,
    /// `zones.app`: the sign-in edge's zone, `<label>.<app>`: where a
    /// password is typed. A zone of its own, never `zones.label`.
    pub app_zone: String,
    /// `zones.nameservers`: the nameservers that serve the brand's zones,
    /// two or more.
    pub nameservers: Vec<String>,
    /// `zones.edge_keys`: the sign-in edge's public keys, as (kid, Ed25519
    /// public key in standard base64). [`EDGE_KEYS_RULE`] says what they
    /// are and how their private halves are kept.
    pub edge_keys: Vec<(String, String)>,
    /// `control.claim_keys` as (kid, pubkey): the brand's own or none,
    /// never inherited ([`hosts::CLAIM_KEYS_RULE`]).
    pub claim_keys: Vec<(String, String)>,
    /// `zones.reserved`: the brand's own extra reserved labels, never
    /// inherited; none in ours ([`hosts::get_reserved`]).
    pub reserved: Vec<String>,
    /// `control.account_db`: the account database bases, the first the
    /// default account server ([`hosts::get_account_db`]).
    pub account_db: Vec<String>,
    /// `control.account_db_anon_key`: their public anon key, or none.
    pub account_db_anon_key: Option<String>,
    /// `control.connect`: the Connect control plane.
    pub connect: String,
    /// `control.cert`: the certificate broker's endpoint.
    pub cert: String,
    /// `control.push`: the push gateway.
    pub push: String,
    /// `control.relay`: the default relay's host.
    pub relay: String,
    /// `control.relay_list`: the list of relays.
    pub relay_list: String,
    /// `control.web_api`: the website's API base.
    pub web_api: String,
    /// `feeds.daemon`: the headless daemon's update manifest.
    pub daemon_feed: String,
    /// `feeds.downloads`: where a release's files are downloaded from.
    pub downloads: String,
    /// `feeds.app_updates`: where Apps' updates are hosted. None (`""`):
    /// App update hosting is off.
    pub app_updates: Option<String>,
    /// `machine.home`: the home folder's name.
    pub home: String,
    /// `machine.binary_prefix`: what the programs' file names start with.
    pub binary_prefix: String,
    /// `machine.unit_prefix`: what the systemd units' names start with.
    pub unit_prefix: String,
    /// `machine.port_offset`: added to the fixed ports (0, or 4 to
    /// [`PORT_OFFSET_MAX`]). Default 0.
    pub port_offset: u16,
    /// `machine.env_prefix`: the prefix of the names a session hands its
    /// programs (`<PREFIX>_PORT`, `<PREFIX>_HOOK_TOKEN`, ...). None (the
    /// default): the registry's own names, `K5_`, `K2_` and `K2SO_`. A
    /// build beside another sets its own, so neither app's command finds
    /// the other's daemon through a terminal's environment.
    pub env_prefix: Option<String>,
    /// `package.bundle_id`: the app's bundle id; every other id is made
    /// from it ([`Ids::from_bundle`]).
    pub bundle_id: String,
    /// `package.update_feed`: the app's update manifest. None (`""`): the
    /// build never updates itself (no app updater, no daemon self-update).
    pub update_feed: Option<String>,
    /// `package.url_scheme`: the URL scheme the app registers. Default none
    /// (today's app registers none).
    pub url_scheme: Option<String>,
    /// `install.agent_hooks`: the daemon installs agent hooks (it writes
    /// `~/.claude/settings.json` and friends). Default on.
    pub agent_hooks: bool,
    /// `install.system_helpers`: the build installs or calls the root
    /// helper and the macOS power helper. Default on.
    pub system_helpers: bool,
    /// `install.takeover`: the build may take another app's place on first
    /// launch and move the home (C3, I3). Default on.
    pub takeover: bool,
    /// `install.path_links`: the app puts the command on PATH (the links in
    /// `~/.local/bin` and `/usr/local/bin`, and the PATH block). Default
    /// on. Off, the command runs only in the app's own terminals, and the
    /// app makes, changes and removes no link of any other build's.
    pub path_links: bool,
    /// `look.icons`: the icons folder, from the brand folder. None: the
    /// app's own icons.
    pub icons: Option<String>,
    /// `look.accent`: the accent colour. None: the style's own.
    pub accent: Option<String>,
    /// `links.site`: the public website.
    pub site: String,
    /// `links.support_email`: where people write for help.
    pub support_email: String,
    /// `links.contact_email`: where people write when their server can't
    /// send feedback (the CLI's send-feedback pages print it).
    pub contact_email: String,
    /// `links.repo`: the public source repo's page (a page that names the
    /// brand's repo fills its `{repo}` slot from it). Ours is the release
    /// repo's page; the release URLs are built from `release_repo!()` in
    /// k2-client, held equal to it.
    pub repo: String,
    /// `links.support_url`: the support page. None: no link.
    pub support_url: Option<String>,
    /// `links.terms`: the terms of service. None: no link.
    pub terms: Option<String>,
    /// `links.privacy`: the privacy policy. None: no link.
    pub privacy: Option<String>,
    /// `links.dashboard`: where a person manages their account. None: no link.
    pub dashboard: Option<String>,
    /// `links.feedback`: where Send feedback goes. None: the button is off.
    pub feedback: Option<String>,
    /// `mail.system_from`: the address system mail comes from, with
    /// [`SERVER_SLOT`] for the box's own server name (`noreply@{server}`).
    pub system_from: String,
    /// `mail.system_from_name`: the name on it. Default: the product's.
    pub system_from_name: String,
    /// `mail.postal`: the brand's boxes may join Postal.
    pub postal: bool,
    /// `phone.bundle_id`: the phone app's bundle id.
    pub phone_bundle_id: String,
    /// `phone.team_id`: the phone app's Apple team id.
    pub phone_team_id: String,
    /// `phone.push_topic`: the phone app's push topic.
    pub push_topic: String,
    /// `sew.call_name`: what calls and chat name the service. Default: the
    /// product's.
    pub sew_call_name: String,
    /// `[agent]`: the server's own agent ([`agent_file`]).
    pub agent: Agent,
}

/// Another name the command answers to.
#[derive(Debug)]
pub struct Alias {
    pub name: String,
    pub mode: Mode,
}

/// What an alias does. The same three as `AliasMode` in `lib.rs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Silent,
    Notice,
    Tombstone,
}

impl Mode {
    fn from_word(word: &str) -> Option<Mode> {
        match word {
            "silent" => Some(Mode::Silent),
            "notice" => Some(Mode::Notice),
            "tombstone" => Some(Mode::Tombstone),
            _ => None,
        }
    }

    /// The brand is retiring this name: its installs left a PATH block and
    /// a fish file, which this brand's build takes over. A `silent` alias
    /// is a second name for the command and never had an install of its
    /// own.
    pub fn retires(self) -> bool {
        matches!(self, Mode::Notice | Mode::Tombstone)
    }

    fn variant(self) -> &'static str {
        match self {
            Mode::Silent => "Silent",
            Mode::Notice => "Notice",
            Mode::Tombstone => "Tombstone",
        }
    }
}

/// A command name or an alias: `^[a-z][a-z0-9]{1,11}$`.
pub fn is_command_name(s: &str) -> bool {
    let b = s.as_bytes();
    (2..=12).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// The folder the command is installed in system-wide.
pub const SYSTEM_BIN: &str = "/usr/local/bin";

/// What an install by one command name wrote before the PATH markers
/// carried the product's name: its PATH block's first and last lines, and
/// its fish startup file's name. A retired alias's old install, and this
/// command's own earlier form, are found by these.
#[derive(Debug, PartialEq, Eq)]
pub struct InstallTokens {
    pub block_begin: String,
    pub block_end: String,
    pub fish_conf: String,
}

/// The PATH block's first and last lines for the product called
/// `product`: `# >>> <product> CLI >>>` and `# <<< <product> CLI <<<`,
/// the product's name as the brand file spells it.
pub fn path_markers(product: &str) -> (String, String) {
    (
        format!("# >>> {product} CLI >>>"),
        format!("# <<< {product} CLI <<<"),
    )
}

/// The earlier marker pairs of a brand with product `product` and command
/// `name`: the command-form pair ([`install_tokens`]) when it is not the
/// product-form pair, else none. For K2 and K5 the two forms are the same
/// text, so there is none.
pub fn earlier_markers(product: &str, name: &str) -> Vec<(String, String)> {
    let old = install_tokens(name);
    let (begin, end) = path_markers(product);
    if (old.block_begin.as_str(), old.block_end.as_str()) == (begin.as_str(), end.as_str()) {
        Vec::new()
    } else {
        vec![(old.block_begin, old.block_end)]
    }
}

/// The install tokens a build by the command `name` wrote before the
/// markers carried the product's name: `# >>> <NAME> CLI >>>`,
/// `# <<< <NAME> CLI <<<` (the name in upper case) and `<name>-cli.fish`
/// (the fish file's name is still this). A name is ASCII
/// (`is_command_name`), so upper case is one byte each.
pub fn install_tokens(name: &str) -> InstallTokens {
    let upper = name.to_ascii_uppercase();
    InstallTokens {
        block_begin: format!("# >>> {upper} CLI >>>"),
        block_end: format!("# <<< {upper} CLI <<<"),
        fish_conf: format!("{name}-cli.fish"),
    }
}

/// `/usr/local/bin/<name>`.
pub fn system_cli_path(name: &str) -> String {
    format!("{SYSTEM_BIN}/{name}")
}

/// Reads and checks the brand file at `path`. `default` is the default
/// brand's file (`<root>/brand/k2/brand.toml`, which also says where the
/// repo's root is): a field `path` leaves out takes its value, so it must
/// spell every field. When `path` is the default brand's file itself, it
/// is read once and must be whole. A brand that isn't ours must set the
/// fields in [`SETS_ITS_OWN`] and [`SETS_ON_PURPOSE`] itself.
pub fn load(path: &Path, default: &Path) -> Result<Brand, String> {
    let same = match (path.canonicalize(), default.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    let root = default
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent);
    if same {
        return read_one(path, None, root);
    }
    let base =
        read_one(default, None, root).map_err(|e| format!("{e} (the default brand file)"))?;
    read_one(path, Some(&base), root)
}

fn read_one(path: &Path, base: Option<&Brand>, root: Option<&Path>) -> Result<Brand, String> {
    let shown = path.display();
    let text = std::fs::read_to_string(path).map_err(|e| {
        format!("brand file {shown}: can't read it ({e}); K2_BRAND_DIR names the folder that holds brand.toml")
    })?;
    let ours_by_id = |id: &str| match (path.parent(), root) {
        (Some(folder), Some(root)) => ours::is_ours(id, folder, root),
        _ => false,
    };
    parse(&text, base, &ours_by_id).map_err(|e| format!("brand file {shown}: {e}"))
}

fn parse(
    text: &str,
    base: Option<&Brand>,
    ours_by_id: &dyn Fn(&str) -> bool,
) -> Result<Brand, String> {
    let doc: toml::Table = toml::from_str(text).map_err(|e| format!("not valid TOML: {e}"))?;
    match doc.get("schema") {
        Some(toml::Value::Integer(SCHEMA)) => {}
        Some(v) => return Err(format!("schema must be {SCHEMA}, not {v}")),
        None => return Err(format!("schema is missing; it must be {SCHEMA}")),
    }
    for (key, value) in &doc {
        if names_root_helper(key) {
            return Err(format!("{key}: {ROOT_HELPER_REFUSED}"));
        }
        if let toml::Value::Table(t) = value {
            if let Some(inner) = t.keys().find(|k| names_root_helper(k)) {
                return Err(format!("{key}.{inner}: {ROOT_HELPER_REFUSED}"));
            }
        }
    }
    if let Some(key) = doc.keys().find(|k| !TOP_KEYS.contains(&k.as_str())) {
        return Err(format!(
            "a top-level key or table this build does not know: {key} (it knows {})",
            TOP_KEYS.join(", ")
        ));
    }
    for (name, known) in TABLE_KEYS {
        if let Some(t) = opt_table(&doc, name)? {
            if let Some(key) = t.keys().find(|k| !known.contains(&k.as_str())) {
                return Err(format!(
                    "[{name}] holds a key it does not know: {key} (it knows {})",
                    known.join(", ")
                ));
            }
        }
    }
    let id = text_field(&doc, "id", "id")?;
    let product = text_field(table(&doc, "names")?, "product", "names.product")?;
    if product.chars().any(char::is_control) {
        return Err(format!(
            "names.product {product:?} must be one line with no control characters (it is in the PATH block's marker lines)"
        ));
    }
    let cli = table(&doc, "cli")?;
    if let Some(key) = cli.keys().find(|k| !CLI_KEYS.contains(&k.as_str())) {
        return Err(format!(
            "[cli] holds a key it does not know: {key} (it knows name, aliases and no_bash)"
        ));
    }
    let cli_name = text_field(cli, "name", "cli.name")?;
    if !is_command_name(&cli_name) {
        return Err(format!(
            "cli.name {cli_name:?} must match ^[a-z][a-z0-9]{{1,11}}$"
        ));
    }
    let items = match cli.get("aliases") {
        None => &[][..],
        Some(toml::Value::Array(items)) => &items[..],
        Some(_) => return Err("cli.aliases must be a list of { name, mode } tables".into()),
    };
    let mut aliases: Vec<Alias> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let field = format!("cli.aliases[{i}]");
        let toml::Value::Table(t) = item else {
            return Err(format!(
                "{field} must be a table: {{ name = \"...\", mode = \"silent\" }}"
            ));
        };
        if let Some(key) = t.keys().find(|k| !ALIAS_KEYS.contains(&k.as_str())) {
            return Err(format!(
                "{field} holds a key it does not know: {key} (it knows name and mode)"
            ));
        }
        let name = text_field(t, "name", &format!("{field}.name"))?;
        if !is_command_name(&name) {
            return Err(format!(
                "{field}.name {name:?} must match ^[a-z][a-z0-9]{{1,11}}$"
            ));
        }
        if name == cli_name {
            return Err(format!("{field}.name {name:?} is cli.name itself"));
        }
        if aliases.iter().any(|a| a.name == name) {
            return Err(format!("{field}.name {name:?} is listed twice"));
        }
        let word = text_field(t, "mode", &format!("{field}.mode"))?;
        let mode = Mode::from_word(&word)
            .ok_or_else(|| format!("{field}.mode {word:?} must be silent, notice or tombstone"))?;
        aliases.push(Alias { name, mode });
    }
    let no_bash = match cli.get("no_bash") {
        None => true,
        Some(toml::Value::Boolean(b)) => *b,
        Some(_) => return Err("cli.no_bash must be true or false".into()),
    };
    let ours = ours_by_id(&id);
    check_control_whole(&doc)?;
    // A brand that isn't ours names every field it must set before any
    // value is read: a field left out would otherwise take ours and be
    // refused for that, not for being missing.
    if let (Some(_), false) = (base, ours) {
        check_not_ours_sets(&doc)?;
    }
    let mut fields = parse_fields(&doc, &product, base.map(|b| &b.fields))?;
    (fields.account_db, fields.account_db_anon_key) = get_account_db(&doc, ours, base.map(|b| &b.fields))?;
    agent_file::neutral_for_partner(&doc, ours, base.is_some(), &mut fields.agent);
    check_ours_hold_none(ours, &fields)?;
    // [package] and [update] are read by their own readers
    // (scripts/brand-values.mjs, crates/k2-release-keys; the update keys
    // are also the trust root of the Sew pins a build carries). Here they
    // are only checked for their shape, and that a brand not ours has its
    // own.
    // `""` is no feed (a build that never updates itself): None here too.
    let update_feed = get_opt(&doc, "package", "update_feed", check_https)?.flatten();
    let update_keys = check_key_list(&doc, "update", "keys")?;
    let brand = Brand {
        id,
        product,
        cli_name,
        aliases,
        ours,
        update_feed,
        update_keys,
        no_bash,
        fields,
    };
    if let (Some(base), false) = (base, ours) {
        check_not_ours(&brand, base)?;
        check_account_db_not_ours(&brand.fields, &base.fields)?;
        check_no_k2_dev(&doc)?;
    }
    Ok(brand)
}

/// `[table] key` is in the file.
fn is_set(doc: &toml::Table, field: &str) -> bool {
    let (table, key) = field.split_once('.').unwrap_or((field, ""));
    matches!(doc.get(table), Some(toml::Value::Table(t)) if t.contains_key(key))
}

/// A brand that isn't ours sets every field in [`SETS_ITS_OWN`] and
/// [`SETS_ON_PURPOSE`]. The first one it leaves out is named.
fn check_not_ours_sets(doc: &toml::Table) -> Result<(), String> {
    for field in SETS_ITS_OWN {
        if !is_set(doc, field) {
            return Err(format!(
                "{field} is missing: a brand that isn't ours sets its own (the default brand's would show ours)"
            ));
        }
    }
    for field in SETS_ON_PURPOSE {
        if !is_set(doc, field) {
            return Err(format!(
                "{field} is missing: a brand that isn't ours sets it on purpose (the default brand's is ours)"
            ));
        }
    }
    Ok(())
}

/// A brand that isn't ours sets every field in [`SETS_ITS_OWN`] to a value
/// that is not the default brand's (`base`), keeps its sign-in edge, its
/// boxes, its site and its mail off our zones and apart from each other,
/// and carries none of the default brand's edge keys. The first rule it
/// breaks is named; the password rule comes first.
fn check_not_ours(b: &Brand, base: &Brand) -> Result<(), String> {
    let (f, o) = (&b.fields, &base.fields);
    check_app_zone(&f.app_zone)?;
    let same = |mine: &str, theirs: &str| (mine == theirs).then(|| mine.to_string());
    let same_link = |mine: &Option<String>, theirs: &Option<String>| match (mine, theirs) {
        (Some(m), Some(t)) if m == t => Some(m.clone()),
        _ => None,
    };
    for (field, theirs) in [
        ("package.bundle_id", same(&f.bundle_id, &o.bundle_id)),
        ("machine.home", same(&f.home, &o.home)),
        ("names.company", same(&f.company, &o.company)),
        ("names.login", same(&f.login, &o.login)),
        ("zones.label", same(&f.label_zone, &o.label_zone)),
        ("zones.app", same(&f.app_zone, &o.app_zone)),
        ("links.site", same(&f.site, &o.site)),
        (
            "links.support_email",
            same(&f.support_email, &o.support_email),
        ),
        (
            "links.contact_email",
            same(&f.contact_email, &o.contact_email),
        ),
        ("links.repo", same(&f.repo, &o.repo)),
        ("links.dashboard", same_link(&f.dashboard, &o.dashboard)),
        ("links.feedback", same_link(&f.feedback, &o.feedback)),
        ("feeds.daemon", same(&f.daemon_feed, &o.daemon_feed)),
        ("feeds.downloads", same(&f.downloads, &o.downloads)),
        (
            "package.update_feed",
            same_link(&b.update_feed, &base.update_feed),
        ),
    ] {
        if let Some(v) = theirs {
            return Err(format!(
                "{field} is the default brand's own value {v:?}: a brand that isn't ours sets its own"
            ));
        }
    }
    for (key_id, pubkey) in &b.update_keys {
        if let Some((id, _)) = base
            .update_keys
            .iter()
            .find(|(i, p)| i == key_id || p == pubkey)
        {
            return Err(format!(
                "update.keys holds the default brand's own update key {id}: a brand that isn't ours sets its own"
            ));
        }
    }
    agent_file::check_not_ours(&f.agent, &o.agent)?;
    check_box_zones(f)?;
    for (kid, pubkey) in &f.edge_keys {
        if let Some((id, _)) = o.edge_keys.iter().find(|(k, p)| k == kid || p == pubkey) {
            return Err(format!(
                "zones.edge_keys holds the default brand's own edge key {id} (by its kid or its key): a brand that isn't ours sets its own. {EDGE_KEYS_RULE}"
            ));
        }
    }
    Ok(())
}

/// One field's value: the brand's own when it sets it, else the default
/// brand's (`base`), else (reading the default brand itself) it is missing.
fn inherit<T: Clone>(own: Option<T>, base: Option<&T>, field: &str) -> Result<T, String> {
    match (own, base) {
        (Some(v), _) => Ok(v),
        (None, Some(b)) => Ok(b.clone()),
        (None, None) => Err(format!(
            "{field} is missing; the default brand file spells every field"
        )),
    }
}

/// The value of `[table] key`, checked by `check` when it is set.
fn get_str(
    doc: &toml::Table,
    table: &str,
    key: &str,
    check: fn(&str, &str) -> Result<(), String>,
) -> Result<Option<String>, String> {
    let field = format!("{table}.{key}");
    let Some(t) = opt_table(doc, table)? else {
        return Ok(None);
    };
    if t.get(key).is_none() {
        return Ok(None);
    }
    let v = text_field(t, key, &field)?;
    check(&v, &field)?;
    Ok(Some(v))
}

/// Like [`get_str`] for a field that may be `""`: none (no link, off).
fn get_opt(
    doc: &toml::Table,
    table: &str,
    key: &str,
    check: fn(&str, &str) -> Result<(), String>,
) -> Result<Option<Option<String>>, String> {
    let field = format!("{table}.{key}");
    let Some(t) = opt_table(doc, table)? else {
        return Ok(None);
    };
    match t.get(key) {
        None => Ok(None),
        Some(toml::Value::String(s)) if s.is_empty() => Ok(Some(None)),
        Some(toml::Value::String(s)) => {
            check(s, &field)?;
            Ok(Some(Some(s.clone())))
        }
        Some(_) => Err(format!("{field} must be a string (\"\" for none)")),
    }
}

fn get_bool(doc: &toml::Table, table: &str, key: &str) -> Result<Option<bool>, String> {
    let Some(t) = opt_table(doc, table)? else {
        return Ok(None);
    };
    match t.get(key) {
        None => Ok(None),
        Some(toml::Value::Boolean(b)) => Ok(Some(*b)),
        Some(_) => Err(format!("{table}.{key} must be true or false")),
    }
}

fn get_int(doc: &toml::Table, table: &str, key: &str) -> Result<Option<i64>, String> {
    let Some(t) = opt_table(doc, table)? else {
        return Ok(None);
    };
    match t.get(key) {
        None => Ok(None),
        Some(toml::Value::Integer(n)) => Ok(Some(*n)),
        Some(_) => Err(format!("{table}.{key} must be a whole number")),
    }
}

/// A URL scheme: lower-case letters and digits, a letter first, 2 to 32
/// (`k5preview`). No `+`, `-` or `.`: the same word is a file-name part.
fn check_scheme(v: &str, field: &str) -> Result<(), String> {
    let b = v.as_bytes();
    let ok = (2..=32).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    if !ok {
        return Err(format!(
            "{field} {v:?} must be a URL scheme: ^[a-z][a-z0-9]{{1,31}}$ (\"\" for none)"
        ));
    }
    Ok(())
}

/// Every field but the names and the command, resolved against `base`.
fn parse_fields(doc: &toml::Table, product: &str, base: Option<&Fields>) -> Result<Fields, String> {
    let b = |f: fn(&Fields) -> &String| base.map(f);
    let o = |f: fn(&Fields) -> &Option<String>| base.map(f);
    let company = inherit(
        get_str(doc, "names", "company", check_name)?,
        b(|f| &f.company),
        "names.company",
    )?;
    let short = get_str(doc, "names", "short", check_name)?.unwrap_or_else(|| product.to_string());
    let lockup = get_str(doc, "names", "lockup", check_name)?
        .unwrap_or_else(|| format!("{product} by {company}"));
    let server =
        get_str(doc, "names", "server", check_name)?.unwrap_or_else(|| format!("{product} Server"));
    let login = inherit(
        get_str(doc, "names", "login", check_name)?,
        b(|f| &f.login),
        "names.login",
    )?;
    let label_zone = inherit(
        get_str(doc, "zones", "label", check_domain)?,
        b(|f| &f.label_zone),
        "zones.label",
    )?;
    let app_zone = inherit(
        get_str(doc, "zones", "app", check_domain)?,
        b(|f| &f.app_zone),
        "zones.app",
    )?;
    if app_zone == label_zone {
        return Err(format!(
            "zones.app {app_zone:?} is zones.label: the sign-in edge's zone is a zone of its own, beside the box zone"
        ));
    }
    let nameservers = inherit(
        get_nameservers(doc)?,
        base.map(|f| &f.nameservers),
        "zones.nameservers",
    )?;
    let edge_keys = inherit(
        get_edge_keys(doc)?,
        base.map(|f| &f.edge_keys),
        "zones.edge_keys",
    )?;
    let claim_keys = get_claim_keys(doc)?.unwrap_or_default(); // never inherited
    check_claim_keys(&claim_keys, &edge_keys, base.map_or(&[][..], |f| &f.edge_keys[..]))?;
    let reserved = get_reserved(doc)?; // never inherited
    let url = |key: &str, f: fn(&Fields) -> &String| -> Result<String, String> {
        inherit(
            get_str(doc, "control", key, check_https)?,
            b(f),
            &format!("control.{key}"),
        )
    };
    let connect = url("connect", |f| &f.connect)?;
    let cert = url("cert", |f| &f.cert)?;
    let push = url("push", |f| &f.push)?;
    let relay = inherit(
        get_str(doc, "control", "relay", check_domain)?,
        b(|f| &f.relay),
        "control.relay",
    )?;
    let relay_list = url("relay_list", |f| &f.relay_list)?;
    let web_api = url("web_api", |f| &f.web_api)?;
    let daemon_feed = inherit(
        get_str(doc, "feeds", "daemon", check_https)?,
        b(|f| &f.daemon_feed),
        "feeds.daemon",
    )?;
    let downloads = inherit(
        get_str(doc, "feeds", "downloads", check_https)?,
        b(|f| &f.downloads),
        "feeds.downloads",
    )?;
    let app_updates = inherit(
        get_opt(doc, "feeds", "app_updates", check_https)?,
        o(|f| &f.app_updates),
        "feeds.app_updates",
    )?;
    let machine = |key: &str, f: fn(&Fields) -> &String| -> Result<String, String> {
        let field = format!("machine.{key}");
        let check: fn(&str, &str) -> Result<(), String> = if key == "home" {
            check_home
        } else {
            check_prefix
        };
        inherit(get_str(doc, "machine", key, check)?, b(f), &field)
    };
    let home = machine("home", |f| &f.home)?;
    let binary_prefix = machine("binary_prefix", |f| &f.binary_prefix)?;
    let unit_prefix = machine("unit_prefix", |f| &f.unit_prefix)?;
    let port_offset = get_int(doc, "machine", "port_offset")?.unwrap_or(0);
    if port_offset != 0 && !(4..=i64::from(PORT_OFFSET_MAX)).contains(&port_offset) {
        return Err(format!(
            "machine.port_offset {port_offset} must be 0 or 4 to {PORT_OFFSET_MAX}: the fixed ports 38471-38474 move by it, clear of the default's own and below the App ports (38600 and up)"
        ));
    }
    let port_offset = port_offset as u16;
    let env_prefix = get_opt(doc, "machine", "env_prefix", check_env_prefix)?.flatten();
    let bundle_id = inherit(
        get_str(doc, "package", "bundle_id", check_reverse_dns)?,
        b(|f| &f.bundle_id),
        "package.bundle_id",
    )?;
    let update_feed = inherit(
        get_opt(doc, "package", "update_feed", check_https)?,
        o(|f| &f.update_feed),
        "package.update_feed",
    )?;
    let url_scheme = get_opt(doc, "package", "url_scheme", check_scheme)?.flatten();
    if let Some(base) = base {
        // Two homes on one Mac must never share a launchd label or a
        // keychain item: a brand with its own home has its own ids.
        if home != base.home && Ids::from_bundle(&bundle_id).prefix == Ids::from_bundle(&base.bundle_id).prefix {
            return Err(format!(
                "package.bundle_id {bundle_id:?} makes the default brand's ids ({}.*) while machine.home {home:?} is its own: a brand with its own home needs its own bundle id, or the two would share launchd labels and keychain items",
                Ids::from_bundle(&base.bundle_id).prefix
            ));
        }
    }
    let agent_hooks = get_bool(doc, "install", "agent_hooks")?.unwrap_or(true);
    let system_helpers = get_bool(doc, "install", "system_helpers")?.unwrap_or(true);
    let takeover = get_bool(doc, "install", "takeover")?.unwrap_or(true);
    let path_links = get_bool(doc, "install", "path_links")?.unwrap_or(true);
    let icons = get_str(doc, "look", "icons", check_rel_path)?;
    let accent = get_str(doc, "look", "accent", check_colour)?;
    let site = inherit(
        get_str(doc, "links", "site", check_https)?,
        b(|f| &f.site),
        "links.site",
    )?;
    let support_email = inherit(
        get_str(doc, "links", "support_email", check_email)?,
        b(|f| &f.support_email),
        "links.support_email",
    )?;
    let contact_email = inherit(
        get_str(doc, "links", "contact_email", check_email)?,
        b(|f| &f.contact_email),
        "links.contact_email",
    )?;
    let repo = inherit(
        get_str(doc, "links", "repo", check_https)?,
        b(|f| &f.repo),
        "links.repo",
    )?;
    let link = |key: &str, f: fn(&Fields) -> &Option<String>| -> Result<Option<String>, String> {
        inherit(
            get_opt(doc, "links", key, check_https)?,
            o(f),
            &format!("links.{key}"),
        )
    };
    let support_url = link("support_url", |f| &f.support_url)?;
    let terms = link("terms", |f| &f.terms)?;
    let privacy = link("privacy", |f| &f.privacy)?;
    let dashboard = link("dashboard", |f| &f.dashboard)?;
    let feedback = link("feedback", |f| &f.feedback)?;
    let system_from = inherit(
        get_str(doc, "mail", "system_from", check_system_from)?,
        b(|f| &f.system_from),
        "mail.system_from",
    )?;
    let system_from_name = get_str(doc, "mail", "system_from_name", check_name)?
        .unwrap_or_else(|| product.to_string());
    let postal = inherit(
        get_bool(doc, "mail", "postal")?,
        base.map(|f| &f.postal),
        "mail.postal",
    )?;
    let phone_bundle_id = inherit(
        get_str(doc, "phone", "bundle_id", check_reverse_dns)?,
        b(|f| &f.phone_bundle_id),
        "phone.bundle_id",
    )?;
    let phone_team_id = inherit(
        get_str(doc, "phone", "team_id", check_team_id)?,
        b(|f| &f.phone_team_id),
        "phone.team_id",
    )?;
    let push_topic = inherit(
        get_str(doc, "phone", "push_topic", check_reverse_dns)?,
        b(|f| &f.push_topic),
        "phone.push_topic",
    )?;
    let sew_call_name =
        get_str(doc, "sew", "call_name", check_name)?.unwrap_or_else(|| product.to_string());
    let agent = agent_file::get_agent(doc, base.map(|f| &f.agent))?;
    Ok(Fields {
        short,
        company,
        lockup,
        server,
        login,
        label_zone,
        app_zone,
        nameservers,
        edge_keys,
        claim_keys,
        reserved,
        account_db: Vec::new(), // set by parse, which knows whether the brand is ours
        account_db_anon_key: None,
        connect,
        cert,
        push,
        relay,
        relay_list,
        web_api,
        daemon_feed,
        downloads,
        app_updates,
        home,
        binary_prefix,
        unit_prefix,
        port_offset,
        env_prefix,
        bundle_id,
        update_feed,
        url_scheme,
        agent_hooks,
        system_helpers,
        takeover,
        path_links,
        icons,
        accent,
        site,
        support_email,
        contact_email,
        repo,
        support_url,
        terms,
        privacy,
        dashboard,
        feedback,
        system_from,
        system_from_name,
        postal,
        phone_bundle_id,
        phone_team_id,
        push_topic,
        sew_call_name,
        agent,
    })
}

/// `[<table>] <key>`, when set: a list of `{ role, key_id, pubkey }`,
/// each a minisign public key line whose id is its `key_id`, a primary
/// first, no key twice. Its keys as (key id, key line); none when unset.
fn check_key_list(
    doc: &toml::Table,
    table: &str,
    key: &str,
) -> Result<Vec<(String, String)>, String> {
    let list = format!("{table}.{key}");
    let Some(t) = opt_table(doc, table)? else {
        return Ok(Vec::new());
    };
    let items = match t.get(key) {
        None => return Ok(Vec::new()),
        Some(toml::Value::Array(a)) if !a.is_empty() => a,
        Some(_) => {
            return Err(format!(
                "{list} must be a list of {{ role, key_id, pubkey }} tables, at least one"
            ))
        }
    };
    let mut seen: Vec<(String, String)> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let f = format!("{list}[{i}]");
        let toml::Value::Table(k) = item else {
            return Err(format!("{f} must be a table: {{ role, key_id, pubkey }}"));
        };
        if let Some(bad) = k.keys().find(|x| !KEY_KEYS.contains(&x.as_str())) {
            return Err(format!(
                "{f} holds a key it does not know: {bad} (it knows role, key_id and pubkey)"
            ));
        }
        let role = text_field(k, "role", &format!("{f}.role"))?;
        let key_id = text_field(k, "key_id", &format!("{f}.key_id"))?;
        let pubkey = text_field(k, "pubkey", &format!("{f}.pubkey"))?;
        if role != "primary" && role != "backup" {
            return Err(format!("{f}.role {role:?} must be primary or backup"));
        }
        if i == 0 && role != "primary" {
            return Err(format!("{list} must start with a primary key"));
        }
        let Some(id) = minisign_key_id(&pubkey) else {
            return Err(format!("{f}.pubkey is not a minisign public key line"));
        };
        if id != key_id {
            return Err(format!(
                "{f}.key_id {key_id:?} is not the pubkey's key id ({id})"
            ));
        }
        if seen.iter().any(|(id, _)| *id == key_id) {
            return Err(format!("{list} lists {key_id} twice"));
        }
        seen.push((key_id, pubkey));
    }
    Ok(seen)
}

/// minisign's key id of a public key line ("Ed", the 8 id bytes as a
/// little-endian u64 in 16 upper hex, the 32 key bytes). None when the
/// line is not one.
pub fn minisign_key_id(line: &str) -> Option<String> {
    let raw = base64_decode(line)?;
    if raw.len() != 42 || &raw[0..2] != b"Ed" {
        return None;
    }
    let mut id = [0u8; 8];
    id.copy_from_slice(&raw[2..10]);
    Some(format!("{:016X}", u64::from_le_bytes(id)))
}

/// Standard base64 with padding (no dependency at build time).
fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    if b.is_empty() || !b.len().is_multiple_of(4) {
        return None;
    }
    let pad = b.iter().rev().take_while(|c| **c == b'=').count();
    if pad > 2 {
        return None;
    }
    let mut out = Vec::with_capacity(b.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for &c in &b[..b.len() - pad] {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

// ── The shapes ──────────────────────────────────────────────────────
// Each check takes the value and the field's name, and says what is
// wrong with it. scripts/brand/lint.py checks the same shapes.

/// A name people read: one line, 1 to 40 characters, no space at an end.
fn check_name(v: &str, field: &str) -> Result<(), String> {
    if v.chars().count() > 40 || v.trim() != v || v.chars().any(char::is_control) {
        return Err(format!(
            "{field} {v:?} must be one line of 1 to 40 characters with no space at either end"
        ));
    }
    Ok(())
}

/// A domain name in lower case: two or more labels of letters, digits and
/// inner dashes, the last one letters only.
pub fn is_domain(v: &str) -> bool {
    let labels: Vec<&str> = v.split('.').collect();
    v.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(|l| {
            (1..=63).contains(&l.len())
                && l.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                && !l.starts_with('-')
                && !l.ends_with('-')
        })
        && labels
            .last()
            .is_some_and(|l| l.bytes().all(|c| c.is_ascii_lowercase()))
}

fn check_domain(v: &str, field: &str) -> Result<(), String> {
    if !is_domain(v) {
        return Err(format!(
            "{field} {v:?} must be a domain name in lower case (example.invalid)"
        ));
    }
    Ok(())
}

/// `https://<domain>`, then nothing or a path: printable ASCII, no space,
/// quote, backslash, angle bracket or backtick.
pub fn is_https_url(v: &str) -> bool {
    let Some(rest) = v.strip_prefix("https://") else {
        return false;
    };
    let (host, path) = match rest.find('/') {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    is_domain(host)
        && path.bytes().all(|c| {
            c.is_ascii_graphic() && !matches!(c, b'"' | b'\'' | b'\\' | b'<' | b'>' | b'`')
        })
}

fn check_https(v: &str, field: &str) -> Result<(), String> {
    if !is_https_url(v) {
        return Err(format!(
            "{field} {v:?} must be an https URL: https://<domain>[/<path>]"
        ));
    }
    Ok(())
}

fn check_email(v: &str, field: &str) -> Result<(), String> {
    let ok = v.split_once('@').is_some_and(|(local, domain)| {
        !local.is_empty()
            && local
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'+' | b'-'))
            && is_domain(domain)
    });
    if !ok {
        return Err(format!(
            "{field} {v:?} must be an email address: <name>@<domain>"
        ));
    }
    Ok(())
}

/// Where `mail.system_from` puts the box's own server name
/// (`<label>.<zone>`): each box sends from its own name, with SPF, DKIM
/// and DMARC on it.
pub const SERVER_SLOT: &str = "{server}";

/// An email address whose domain is a domain or [`SERVER_SLOT`].
fn check_system_from(v: &str, field: &str) -> Result<(), String> {
    match v.split_once('@') {
        Some((local, SERVER_SLOT)) => check_email(&format!("{local}@server.invalid"), field)
            .map_err(|_| format!("{field} {v:?} must be an email address: <name>@{SERVER_SLOT} or <name>@<domain>")),
        _ => check_email(v, field),
    }
}

fn check_colour(v: &str, field: &str) -> Result<(), String> {
    let ok = v.len() == 7 && v.starts_with('#') && v[1..].bytes().all(|c| c.is_ascii_hexdigit());
    if !ok {
        return Err(format!("{field} {v:?} must be a colour in hex: #RRGGBB"));
    }
    Ok(())
}

/// A folder from the brand folder: relative, `/` between parts, no empty part.
fn check_rel_path(v: &str, field: &str) -> Result<(), String> {
    let ok = !v.starts_with('/')
        && !v.contains('\\')
        && !v.chars().any(char::is_control)
        && v.split('/').all(|p| !p.is_empty());
    if !ok {
        return Err(format!(
            "{field} {v:?} must be a folder from the brand folder: relative, parts split by /"
        ));
    }
    Ok(())
}

/// A reverse-DNS id: `com.example.app`.
fn check_reverse_dns(v: &str, field: &str) -> Result<(), String> {
    let parts: Vec<&str> = v.split('.').collect();
    let ok = parts.len() >= 2
        && parts.iter().all(|p| {
            p.bytes().next().is_some_and(|c| c.is_ascii_lowercase())
                && p.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        });
    if !ok {
        return Err(format!(
            "{field} {v:?} must be a reverse-DNS id in lower case (com.example.app)"
        ));
    }
    Ok(())
}

/// An Apple team id: 10 capital letters and digits.
fn check_team_id(v: &str, field: &str) -> Result<(), String> {
    if v.len() != 10
        || !v
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    {
        return Err(format!(
            "{field} {v:?} must be an Apple team id: 10 capital letters and digits"
        ));
    }
    Ok(())
}

/// The home folder's name: a dot, then a command name's shape, or two
/// such words joined by one dash (`.k5-preview`).
pub fn is_home_name(v: &str) -> bool {
    let Some(rest) = v.strip_prefix('.') else {
        return false;
    };
    let mut words = rest.split('-');
    let first = words.next().unwrap_or("");
    let second = words.next();
    words.next().is_none()
        && is_command_name(first)
        && second.is_none_or(|w| {
            !w.is_empty() && w.len() <= 12 && w.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

fn check_home(v: &str, field: &str) -> Result<(), String> {
    if !is_home_name(v) {
        return Err(format!(
            "{field} {v:?} must be a dot and a name: ^\\.[a-z][a-z0-9]{{1,11}}(-[a-z0-9]{{1,12}})?$"
        ));
    }
    Ok(())
}

/// An environment prefix of a brand's own: `^[A-Z][A-Z0-9]{1,11}$`, and
/// not one of the registry's (K5, K2, K2SO), which every K2 build reads.
fn check_env_prefix(v: &str, field: &str) -> Result<(), String> {
    let shape = (2..=12).contains(&v.len())
        && v.starts_with(|c: char| c.is_ascii_uppercase())
        && v.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    if !shape {
        return Err(format!("{field} {v:?} must match ^[A-Z][A-Z0-9]{{1,11}}$"));
    }
    if ["K5", "K2", "K2SO"].contains(&v) {
        return Err(format!(
            "{field} {v:?} is one of the registry's own prefixes (K5, K2, K2SO): leave it out to read those"
        ));
    }
    Ok(())
}

fn check_prefix(v: &str, field: &str) -> Result<(), String> {
    if !is_command_name(v) {
        return Err(format!("{field} {v:?} must match ^[a-z][a-z0-9]{{1,11}}$"));
    }
    Ok(())
}

fn opt_table<'a>(doc: &'a toml::Table, key: &str) -> Result<Option<&'a toml::Table>, String> {
    match doc.get(key) {
        Some(toml::Value::Table(t)) => Ok(Some(t)),
        Some(_) => Err(format!("[{key}] must be a table")),
        None => Ok(None),
    }
}

fn table<'a>(doc: &'a toml::Table, key: &str) -> Result<&'a toml::Table, String> {
    match doc.get(key) {
        Some(toml::Value::Table(t)) => Ok(t),
        Some(_) => Err(format!("[{key}] must be a table")),
        None => Err(format!("[{key}] is missing")),
    }
}

fn text_field(t: &toml::Table, key: &str, field: &str) -> Result<String, String> {
    match t.get(key) {
        Some(toml::Value::String(s)) if !s.is_empty() => Ok(s.clone()),
        Some(toml::Value::String(_)) => Err(format!("{field} is empty")),
        Some(_) => Err(format!("{field} must be a string")),
        None => Err(format!("{field} is missing")),
    }
}

/// The helpers nested in the app, by the part their id ends with
/// (`<bundle id>.<part>`): the daemon's helper app, the screen helper, the
/// PTY host, the exporters and the command's program (`cli`, see
/// [`cli_id`]).
pub const HELPER_PARTS: &[&str] = &[
    "daemon",
    "screen",
    "ptyd",
    "export",
    "deckrender",
    "scenerender",
    "cli",
];

/// The command's program's code identifier: `<bundle id>.cli`
/// (prd-k5-cli-rust-v1 §6.7: `dev.k5.app.cli`), except under K2's own
/// bundle id, where it stays `dev.k2.app.k5-cli` (what K2 has shipped
/// since 0.46.15). The same rule as scripts/lib/release-names.sh's
/// `K2RN_ID_CLI` (lane L8).
pub fn cli_id(bundle_id: &str) -> String {
    if bundle_id == "dev.k2.app" {
        "dev.k2.app.k5-cli".to_string()
    } else {
        format!("{bundle_id}.cli")
    }
}

/// The launchd jobs, by the part their label ends with (`<prefix>.<part>`).
pub const LAUNCHD_PARTS: &[&str] = &["daemon", "menubar", "heartbeat", "deskd", "claude-auth"];

/// The keychain services, by the part their name ends with
/// (`<prefix>.<part>`).
pub const KEYCHAIN_PARTS: &[&str] = &[
    "vault",
    "connect.account",
    "connect.host-token",
    "connect.host-password",
    "voice.device",
];

/// The ids made from one bundle id. The prefix is the bundle id without a
/// last `.app` (`dev.k2.app` gives `dev.k2`, `dev.k5.preview.app` gives
/// `dev.k5.preview`), else the whole bundle id, so a preview's labels
/// (`dev.k5.preview.daemon`) are never another brand's (`dev.k5.daemon`).
/// A bundle id that ends in `.app` keeps its helper ids (`<bundle id>.daemon`)
/// apart from its launchd labels (`<prefix>.daemon`), as K2's are.
/// Every label and service is a whole name: a sweep matches names
/// exactly, never by prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ids {
    pub app: String,
    pub prefix: String,
    /// `(part, id)` in [`HELPER_PARTS`]' order.
    pub helpers: Vec<(String, String)>,
    /// `(part, label)` in [`LAUNCHD_PARTS`]' order.
    pub launchd: Vec<(String, String)>,
    /// `(part, service)` in [`KEYCHAIN_PARTS`]' order.
    pub keychain: Vec<(String, String)>,
    /// The macOS power helper's id, `<prefix>.power-helper`.
    pub power_helper: String,
    /// Its binary, under /Library/PrivilegedHelperTools.
    pub power_helper_path: String,
    /// Its awake-hold state file, under /var/run.
    pub power_hold_state_path: String,
    /// Its sudoers file (no dots: sudo skips a sudoers.d file with one).
    pub power_sudoers_path: String,
}

impl Ids {
    pub fn from_bundle(bundle_id: &str) -> Ids {
        let prefix = bundle_id
            .strip_suffix(".app")
            .unwrap_or(bundle_id)
            .to_string();
        let each = |parts: &[&str], base: &str| -> Vec<(String, String)> {
            parts
                .iter()
                .map(|p| (p.to_string(), format!("{base}.{p}")))
                .collect()
        };
        let power_helper = format!("{prefix}.power-helper");
        let helpers = each(HELPER_PARTS, bundle_id)
            .into_iter()
            .map(|(p, id)| if p == "cli" { (p, cli_id(bundle_id)) } else { (p, id) })
            .collect();
        Ids {
            app: bundle_id.to_string(),
            helpers,
            launchd: each(LAUNCHD_PARTS, &prefix),
            keychain: each(KEYCHAIN_PARTS, &prefix),
            power_helper_path: format!("/Library/PrivilegedHelperTools/{power_helper}"),
            power_hold_state_path: format!("/var/run/{power_helper}.hold"),
            power_sudoers_path: format!("/etc/sudoers.d/{}-power", prefix.replace('.', "-")),
            power_helper,
            prefix,
        }
    }

    /// Every id, label, service and path, for the never-equal checks (the
    /// tests'; the build script has no use for it).
    #[allow(dead_code)]
    pub fn all(&self) -> Vec<&str> {
        let mut v = vec![self.app.as_str(), self.prefix.as_str()];
        for (_, x) in self.helpers.iter().chain(&self.launchd).chain(&self.keychain) {
            v.push(x);
        }
        v.extend([
            self.power_helper.as_str(),
            self.power_helper_path.as_str(),
            self.power_hold_state_path.as_str(),
            self.power_sudoers_path.as_str(),
        ]);
        v
    }
}

/// A part as a const name: `claude-auth` is `CLAUDE_AUTH`, `connect.account`
/// is `CONNECT_ACCOUNT`.
fn const_name(part: &str) -> String {
    part.replace(['-', '.'], "_").to_ascii_uppercase()
}

/// The Rust `lib.rs` includes: the names, then the other fields, then the
/// ids. Strings are written as Rust literals (`{:?}` escapes quotes,
/// backslashes and control characters).
pub fn render(b: &Brand) -> String {
    format!(
        "{}\n{}\n{}",
        render_names(b),
        render_fields(&b.fields),
        render_ids(b)
    )
}

/// `ids` (made from `[package] bundle_id`), `package` and `install`.
fn render_ids(b: &Brand) -> String {
    let f = &b.fields;
    let ids = Ids::from_bundle(&f.bundle_id);
    let opt = |v: &Option<String>| match v {
        Some(s) => format!("Some({s:?})"),
        None => "None".to_string(),
    };
    let group = |what: &str, pre: &str, list: &[(String, String)]| -> String {
        let mut out = String::new();
        for (part, v) in list {
            out += &format!(
                "    /// The {what} `{part}`.\n    pub const {pre}{}: &str = {v:?};\n",
                const_name(part)
            );
        }
        out
    };
    let names = |pre: &str, list: &[(String, String)]| -> String {
        list.iter()
            .map(|(p, _)| format!("{pre}{}", const_name(p)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "/// The app's identity, made from `[package] bundle_id` (k2-brand's
/// `Ids::from_bundle`): the bundle id and its helpers' ids, the launchd
/// labels, the keychain services, the power helper's paths and the URL
/// scheme. Two brands with different bundle ids share none of them.
pub mod ids {{
    /// The app's bundle id (and the Tauri identifier).
    pub const APP: &str = {app:?};
    /// What the launchd labels and keychain services start with.
    pub const PREFIX: &str = {prefix:?};
{helpers}    /// Every helper id, in order.
    pub const HELPERS: &[&str] = &[{helper_names}];
{launchd}    /// Every launchd label, in order.
    pub const LAUNCHD_LABELS: &[&str] = &[{launchd_names}];
{keychain}    /// Every keychain service, in order.
    pub const KEYCHAIN_SERVICES: &[&str] = &[{keychain_names}];
    /// The macOS power helper's id.
    pub const POWER_HELPER: &str = {power_helper:?};
    /// Its binary.
    pub const POWER_HELPER_PATH: &str = {power_helper_path:?};
    /// Its awake-hold state file.
    pub const POWER_HOLD_STATE_PATH: &str = {power_hold:?};
    /// Its sudoers file.
    pub const POWER_SUDOERS_PATH: &str = {power_sudoers:?};
    /// The URL scheme the app registers; None: none.
    pub const URL_SCHEME: Option<&str> = {scheme};
    /// The daemon's helper app inside the app: `<product> Daemon.app`.
    pub const DAEMON_APP: &str = {daemon_app:?};
    /// The screen helper app inside the app: `<product> Screen.app`.
    pub const SCREEN_APP: &str = {screen_app:?};
    /// The Windows autostart Run value's name: `<product> Daemon`.
    pub const WIN_RUN_VALUE: &str = {win_run:?};
    /// This brand owns the K2SO-era names (`com.k2so.*` launchd labels and
    /// keychain services): only the brand whose ids are `dev.k2`. Another
    /// brand never reads, sweeps or deletes them.
    pub const K2SO_LEGACY: bool = {k2so_legacy};
}}

/// `[package]`: what the app updates from.
pub mod package {{
    /// The app's update manifest; None: the build never updates itself.
    pub const UPDATE_FEED: Option<&str> = {update_feed};
    /// The build updates itself (the app's updater and the daemon's
    /// self-update). False when `update_feed` is `\"\"`.
    pub const AUTO_UPDATE: bool = {auto_update};
}}

/// `[install]`: what the build may set up on the machine beside itself.
pub mod install {{
    /// The daemon installs agent hooks.
    pub const AGENT_HOOKS: bool = {agent_hooks};
    /// The build installs or calls the root helper and the power helper.
    pub const SYSTEM_HELPERS: bool = {system_helpers};
    /// The build may take another app's place on first launch and move the
    /// home.
    pub const TAKEOVER: bool = {takeover};
    /// The app puts the command on PATH (links and the PATH block).
    pub const PATH_LINKS: bool = {path_links};
}}
",
        app = ids.app,
        prefix = ids.prefix,
        helpers = group("helper", "", &ids.helpers),
        helper_names = names("", &ids.helpers),
        launchd = group("launchd job", "LAUNCHD_", &ids.launchd),
        launchd_names = names("LAUNCHD_", &ids.launchd),
        keychain = group("keychain service", "KEYCHAIN_", &ids.keychain),
        keychain_names = names("KEYCHAIN_", &ids.keychain),
        power_helper = ids.power_helper,
        power_helper_path = ids.power_helper_path,
        power_hold = ids.power_hold_state_path,
        power_sudoers = ids.power_sudoers_path,
        scheme = opt(&f.url_scheme),
        win_run = format!("{} Daemon", b.product),
        daemon_app = format!("{} Daemon.app", b.product),
        screen_app = format!("{} Screen.app", b.product),
        k2so_legacy = ids.prefix == "dev.k2",
        update_feed = opt(&f.update_feed),
        auto_update = f.update_feed.is_some(),
        agent_hooks = f.agent_hooks,
        system_helpers = f.system_helpers,
        takeover = f.takeover,
        path_links = f.path_links,
    )
}

/// The other fields, one module per table.
fn render_fields(f: &Fields) -> String {
    let opt = |v: &Option<String>| match v {
        Some(s) => format!("Some({s:?})"),
        None => "None".to_string(),
    };
    format!(
        "/// `[names]`: the brand's other names.
pub mod names {{
    /// The name where space is short.
    pub const SHORT: &str = {short:?};
    /// Who makes it.
    pub const COMPANY: &str = {company:?};
    /// The product with its maker.
    pub const LOCKUP: &str = {lockup:?};
    /// What a box is called.
    pub const SERVER: &str = {server:?};
    /// The account people sign in with.
    pub const LOGIN: &str = {login:?};
}}

/// The box zone (`zones.label`) as a literal, for `concat!` in a `const`.
#[macro_export]
macro_rules! box_zone {{
    () => {{
        {label:?}
    }};
}}

/// The sign-in edge's zone (`zones.app`) as a literal, for `concat!` in a
/// `const`.
#[macro_export]
macro_rules! app_zone {{
    () => {{
        {app:?}
    }};
}}

/// The host of the public site (`links.site`) as a literal, for `concat!`
/// in a `const`.
#[macro_export]
macro_rules! site_host {{
    () => {{
        {site_host:?}
    }};
}}

{zones}
/// `[control]`: our control endpoints, unless the brand sets its own.
pub mod control {{
    /// The Connect control plane.
    pub const CONNECT: &str = {connect:?};
    /// The certificate broker's endpoint.
    pub const CERT: &str = {cert:?};
    /// The push gateway.
    pub const PUSH: &str = {push:?};
    /// The default relay's host.
    pub const RELAY_HOST: &str = {relay:?};
    /// The list of relays.
    pub const RELAY_LIST: &str = {relay_list:?};
    /// The website's API base.
    pub const WEB_API: &str = {web_api:?};
    /// The keys a first-owner claim is signed with (none in ours; none: no
    /// claim door). Each private half is sealed (a TPM2 or a KMS) where the
    /// control plane signs, never in an env var or a file the service user
    /// can read; never one of our keys or the brand's sign-in edge key.
    pub const CLAIM_KEYS: &[crate::EdgeKey] = &[{claim_keys}];
    /// The account database bases, exact origins: the first is the default
    /// account server, and a relay list may serve only these. None: no
    /// account server (a brand that isn't ours lists its own or none).
    pub const ACCOUNT_DB: &[&str] = &[{account_db}];
    /// Their public anon key, sent as `apikey`. None: no apikey is sent.
    pub const ACCOUNT_DB_ANON_KEY: Option<&str> = {account_db_anon_key};
}}

/// `[feeds]`: where updates come from (the app's feed is
/// `[package] update_feed`, read by scripts/brand-values.mjs).
pub mod feeds {{
    /// The headless daemon's update manifest.
    pub const DAEMON: &str = {daemon:?};
    /// Where a release's files are downloaded from.
    pub const DOWNLOADS: &str = {downloads:?};
    /// Where Apps' updates are hosted; None: App update hosting is off.
    pub const APP_UPDATES: Option<&str> = {app_updates};
}}

/// `[machine]`: the names ops scripts find on a box.
pub mod machine {{
    /// The home folder's name.
    pub const HOME_DIR_NAME: &str = {home:?};
    /// What the programs' file names start with (`<prefix>-daemon`).
    pub const BINARY_PREFIX: &str = {binary_prefix:?};
    /// What the systemd units' names start with (`<prefix>-daemon.service`).
    pub const UNIT_PREFIX: &str = {unit_prefix:?};
    /// Added to the fixed ports (38471-38474); 0 in the default brand.
    pub const PORT_OFFSET: u16 = {port_offset};
    /// The prefix of the names a session hands its programs; empty, it
    /// reads and hands the registry's own (K5_, K2_, K2SO_), as the default
    /// brand does.
    pub const ENV_PREFIX: &str = {env_prefix:?};
}}

/// `[look]`: icons and colours.
pub mod look {{
    /// The icons folder, from the brand folder; None: the app's own.
    pub const ICONS: Option<&str> = {icons};
    /// The accent colour, #RRGGBB; None: the style's own.
    pub const ACCENT: Option<&str> = {accent};
}}

/// `[links]`: where people are sent. None: no link (feedback: off).
pub mod links {{
    /// The public website.
    pub const SITE: &str = {site:?};
    /// The public website's host.
    pub const SITE_HOST: &str = {site_host:?};
    /// Where people write for help.
    pub const SUPPORT_EMAIL: &str = {support_email:?};
    /// Where people write when their server can't send feedback.
    pub const CONTACT_EMAIL: &str = {contact_email:?};
    /// The public source repo's page.
    pub const REPO: &str = {repo:?};
    /// The support page.
    pub const SUPPORT_URL: Option<&str> = {support_url};
    /// The terms of service.
    pub const TERMS: Option<&str> = {terms};
    /// The privacy policy.
    pub const PRIVACY: Option<&str> = {privacy};
    /// Where a person manages their account.
    pub const DASHBOARD: Option<&str> = {dashboard};
    /// Where Send feedback goes.
    pub const FEEDBACK: Option<&str> = {feedback};
}}

/// `[mail]`: system mail and Postal.
pub mod mail {{
    /// The address system mail comes from; `{{server}}` is the box's own
    /// server name (SPF, DKIM and DMARC go on that name).
    pub const SYSTEM_FROM: &str = {system_from:?};
    /// The name on it.
    pub const SYSTEM_FROM_NAME: &str = {system_from_name:?};
    /// The brand's boxes may join Postal.
    pub const POSTAL: bool = {postal};
}}

/// `[phone]`: the phone app the brand's boxes pair with.
pub mod phone {{
    /// Its bundle id.
    pub const BUNDLE_ID: &str = {bundle_id:?};
    /// Its Apple team id.
    pub const TEAM_ID: &str = {team_id:?};
    /// Its push topic.
    pub const PUSH_TOPIC: &str = {push_topic:?};
}}

/// `[sew]`: the brand in calls and chat.
pub mod sew {{
    /// What calls and chat name the service.
    pub const CALL_NAME: &str = {call_name:?};
}}
{agent}",
        short = f.short,
        company = f.company,
        lockup = f.lockup,
        server = f.server,
        login = f.login,
        label = f.label_zone,
        app = f.app_zone,
        zones = render_zones(f),
        claim_keys = key_list_literal(&f.claim_keys),
        account_db = f.account_db.iter().map(|v| format!("{v:?}")).collect::<Vec<_>>().join(", "),
        account_db_anon_key = opt(&f.account_db_anon_key),
        site_host = url_host(&f.site),
        app_updates = opt(&f.app_updates),
        connect = f.connect,
        cert = f.cert,
        push = f.push,
        relay = f.relay,
        relay_list = f.relay_list,
        web_api = f.web_api,
        daemon = f.daemon_feed,
        downloads = f.downloads,
        home = f.home,
        binary_prefix = f.binary_prefix,
        unit_prefix = f.unit_prefix,
        port_offset = f.port_offset,
        env_prefix = f.env_prefix.clone().unwrap_or_default(),
        icons = opt(&f.icons),
        accent = opt(&f.accent),
        site = f.site,
        support_email = f.support_email,
        contact_email = f.contact_email,
        repo = f.repo,
        support_url = opt(&f.support_url),
        terms = opt(&f.terms),
        privacy = opt(&f.privacy),
        dashboard = opt(&f.dashboard),
        feedback = opt(&f.feedback),
        system_from = f.system_from,
        system_from_name = f.system_from_name,
        postal = f.postal,
        bundle_id = f.phone_bundle_id,
        team_id = f.phone_team_id,
        push_topic = f.push_topic,
        call_name = f.sew_call_name,
        agent = agent_file::render(&f.agent),
    )
}

/// The names part of [`render`].
fn render_names(b: &Brand) -> String {
    let names: Vec<String> = b.aliases.iter().map(|a| format!("{:?}", a.name)).collect();
    let own = install_tokens(&b.cli_name);
    let (begin, end) = path_markers(&b.product);
    let earlier: Vec<String> = earlier_markers(&b.product, &b.cli_name)
        .iter()
        .map(|(begin, end)| format!("({begin:?}, {end:?})"))
        .collect();
    let retired: Vec<String> = b
        .aliases
        .iter()
        .filter(|a| a.mode.retires())
        .map(|a| {
            let t = install_tokens(&a.name);
            format!(
                "RetiredName {{ name: {:?}, block_begin: {:?}, block_end: {:?}, fish_conf: {:?} }}",
                a.name, t.block_begin, t.block_end, t.fish_conf
            )
        })
        .collect();
    let modes: Vec<String> = b
        .aliases
        .iter()
        .map(|a| format!("({:?}, AliasMode::{})", a.name, a.mode.variant()))
        .collect();
    format!(
        "// Written by k2-brand's build script from the brand file. Do not edit.

/// The product's name as a literal, for `concat!` in a `const`.
#[macro_export]
macro_rules! product_name {{
    () => {{
        {product:?}
    }};
}}

/// The command's name as a literal, for `concat!` in a `const`.
#[macro_export]
macro_rules! cli_name {{
    () => {{
        {cli:?}
    }};
}}

/// The name of the account people sign in with (`names.login`), as a
/// literal, for `concat!` in a `const`.
#[macro_export]
macro_rules! login_name {{
    () => {{
        {login:?}
    }};
}}

/// A helper program's file name, `<command>-<part>`, as a literal, for
/// `concat!` in a `const`: `helper_name!(\"agent\")`.
#[macro_export]
macro_rules! helper_name {{
    ($part:literal) => {{
        concat!({cli:?}, \"-\", $part)
    }};
}}

/// The product's name, as people read it.
pub const PRODUCT_NAME: &str = product_name!();

/// The command people and agents type.
pub const CLI_NAME: &str = cli_name!();

/// The account people sign in with, as people read it.
pub const LOGIN_NAME: &str = login_name!();

/// The brand's id: its folder under `brand/`.
pub const BRAND_ID: &str = {id:?};

/// The brand is ours: k2 or k5, built from this repo's own `brand/<id>`
/// (crates/k2-brand/src/ours.rs). A brand that isn't ours set its own
/// value for every field that names us or reaches us.
pub const IS_OURS: bool = {ours};

/// Other names the command answers to.
pub const CLI_ALIASES: &[&str] = &[{names}];

/// The same names, in the same order, each with what it does.
pub const CLI_ALIAS_MODES: &[(&str, AliasMode)] = &[{modes}];

/// The brand file's `cli.no_bash`: this build carries no shell CLI
/// (`cli/k2`), no copy and no fallback; the k5 binary is the command.
pub const CLI_NO_BASH: bool = {no_bash};

/// First line of the PATH block an install writes into a shell startup
/// file: the product's name.
pub const PATH_BLOCK_BEGIN: &str = {begin:?};

/// Last line of the PATH block.
pub const PATH_BLOCK_END: &str = {end:?};

/// Earlier forms of this build's own PATH block markers (begin, end): the
/// command in upper case, when that is not the product's form. An install
/// replaces such a block in place, and the undo removes it.
pub const PATH_BLOCK_EARLIER: &[(&str, &str)] = &[{earlier}];

/// The fish startup file an install owns (the whole file is its block).
pub const FISH_CONF: &str = {fish:?};

/// The command's system-wide path: the Linux copy and the root helper's.
pub const SYSTEM_CLI_PATH: &str = {system:?};

/// The aliases this brand is retiring (mode notice or tombstone), with the
/// PATH block and fish file their installs left.
pub const RETIRED: &[RetiredName] = &[{retired}];
",
        product = b.product,
        cli = b.cli_name,
        login = b.fields.login,
        id = b.id,
        ours = b.ours,
        names = names.join(", "),
        modes = modes.join(", "),
        no_bash = b.no_bash,
        begin = begin,
        end = end,
        earlier = earlier.join(", "),
        fish = own.fish_conf,
        system = system_cli_path(&b.cli_name),
        retired = retired.join(", "),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A file of the repo, from its root.
    pub(super) fn repo(rel: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(rel)
    }

    /// The default brand's file, which every other brand's left-out
    /// fields come from.
    pub(super) fn default_file() -> PathBuf {
        repo("brand/k2/brand.toml")
    }

    /// A brand file in a folder of its own under the temp dir, removed
    /// when dropped.
    struct TempBrand {
        dir: PathBuf,
    }

    impl TempBrand {
        fn new(tag: &str, text: Option<&str>) -> TempBrand {
            let dir =
                std::env::temp_dir().join(format!("k2-brand-test-{}-{tag}", std::process::id()));
            if dir.exists() {
                std::fs::remove_dir_all(&dir).expect("clear an old test folder");
            }
            std::fs::create_dir_all(&dir).expect("make the test folder");
            if let Some(text) = text {
                std::fs::write(dir.join("brand.toml"), text).expect("write the test brand file");
            }
            TempBrand { dir }
        }

        fn file(&self) -> PathBuf {
            self.dir.join("brand.toml")
        }
    }

    impl Drop for TempBrand {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// The names a brand that isn't ours sets itself ([`SETS_ITS_OWN`]):
    /// neutral values, for the test files.
    macro_rules! own_names {
        () => {
            "company = \"Initech\"\nlogin = \"Initech Account\"\n"
        };
    }

    /// The other fields a brand that isn't ours sets itself
    /// ([`SETS_ITS_OWN`], [`SETS_ON_PURPOSE`]), as whole tables: neutral
    /// values, for the test files.
    macro_rules! own_tables {
        () => {
            r#"[zones]
label = "box.ab.example.invalid"
app = "app.ab.example.invalid"
nameservers = ["ns1.example.invalid", "ns2.example.invalid"]
edge_keys = [{ kid = "ab-edge-app-test", pubkey = "Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y=" }]
[control]
connect = "https://connect.example.invalid"
cert = "https://cert.example.invalid/cert"
push = "https://push.example.invalid"
relay = "relay.example.invalid"
relay_list = "https://example.invalid/api/tunnel/relays"
web_api = "https://api.example.invalid"
[feeds]
daemon = "https://updates.example.invalid/ab/daemon-latest.json"
downloads = "https://updates.example.invalid/ab/download"
app_updates = ""
[package]
bundle_id = "invalid.example.ab.app"
update_feed = "https://updates.example.invalid/ab/latest.json"
[machine]
home = ".ab"
[update]
keys = [{ role = "primary", key_id = "25B77D84DA3C24B8", pubkey = "RWS4JDzahH23JaLG/sJZ6ECPc58g2hi5jkdAVvOH/XPJXUPnFf/6A99m" }]
[links]
site = "https://ab.example.invalid"
support_email = "help@ab.example.invalid"
contact_email = "hello@ab.example.invalid"
repo = "https://ab.example.invalid/source"
dashboard = ""
feedback = ""
[mail]
postal = false
[phone]
bundle_id = "invalid.example.ab"
team_id = "ABCDE12345"
push_topic = "invalid.example.ab"
"#
        };
    }

    /// GOOD's aliases line.
    macro_rules! good_aliases {
        () => {
            "aliases = [{ name = \"abc\", mode = \"notice\" }, { name = \"ab1\", mode = \"silent\" }, { name = \"ab2\", mode = \"tombstone\" }]\n"
        };
    }

    /// A brand file that isn't ours: its names, its command, and the
    /// fields such a brand must set; the rest left out.
    const GOOD: &str = concat!(
        "\nid = \"ab\"\nschema = 1\n[names]\nproduct = \"AB\"\n",
        own_names!(),
        "[cli]\nname = \"ab\"\n",
        good_aliases!(),
        own_tables!(),
    );

    /// `text`, a brand file with `names.product` and `[cli]`, given the
    /// fields a brand that isn't ours sets itself (`own_names!` after the
    /// product, `own_tables!` at the end).
    fn partner(text: &str) -> String {
        let at = text
            .find("\nproduct = ")
            .expect("the file has names.product")
            + 1;
        let end = at + text[at..].find('\n').expect("the product's line ends") + 1;
        format!(
            "{}{}{}{}",
            &text[..end],
            own_names!(),
            &text[end..],
            own_tables!()
        )
    }

    /// `GOOD` with `from` replaced by `to` (once; it must be there).
    fn good_with(from: &str, to: &str) -> String {
        assert!(GOOD.contains(from), "the good file holds {from:?}");
        GOOD.replacen(from, to, 1)
    }

    /// Loading `text` fails, and the message names the file and holds `want`.
    pub(super) fn refused(tag: &str, text: &str, want: &str) {
        let t = TempBrand::new(tag, Some(text));
        let err = load(&t.file(), &default_file()).expect_err("the brand file is refused");
        assert!(
            err.starts_with(&format!("brand file {}: ", t.file().display())),
            "names the file: {err}"
        );
        assert!(err.contains(want), "{want:?} in: {err}");
    }

    #[test]
    fn a_good_file_gives_the_expected_text() {
        let t = TempBrand::new("good", Some(GOOD));
        let text = render_names(&load(&t.file(), &default_file()).expect("the good file loads"));
        let want = r##"// Written by k2-brand's build script from the brand file. Do not edit.

/// The product's name as a literal, for `concat!` in a `const`.
#[macro_export]
macro_rules! product_name {
    () => {
        "AB"
    };
}

/// The command's name as a literal, for `concat!` in a `const`.
#[macro_export]
macro_rules! cli_name {
    () => {
        "ab"
    };
}

/// The name of the account people sign in with (`names.login`), as a
/// literal, for `concat!` in a `const`.
#[macro_export]
macro_rules! login_name {
    () => {
        "Initech Account"
    };
}

/// A helper program's file name, `<command>-<part>`, as a literal, for
/// `concat!` in a `const`: `helper_name!("agent")`.
#[macro_export]
macro_rules! helper_name {
    ($part:literal) => {
        concat!("ab", "-", $part)
    };
}

/// The product's name, as people read it.
pub const PRODUCT_NAME: &str = product_name!();

/// The command people and agents type.
pub const CLI_NAME: &str = cli_name!();

/// The account people sign in with, as people read it.
pub const LOGIN_NAME: &str = login_name!();

/// The brand's id: its folder under `brand/`.
pub const BRAND_ID: &str = "ab";

/// The brand is ours: k2 or k5, built from this repo's own `brand/<id>`
/// (crates/k2-brand/src/ours.rs). A brand that isn't ours set its own
/// value for every field that names us or reaches us.
pub const IS_OURS: bool = false;

/// Other names the command answers to.
pub const CLI_ALIASES: &[&str] = &["abc", "ab1", "ab2"];

/// The same names, in the same order, each with what it does.
pub const CLI_ALIAS_MODES: &[(&str, AliasMode)] = &[("abc", AliasMode::Notice), ("ab1", AliasMode::Silent), ("ab2", AliasMode::Tombstone)];

/// The brand file's `cli.no_bash`: this build carries no shell CLI
/// (`cli/k2`), no copy and no fallback; the k5 binary is the command.
pub const CLI_NO_BASH: bool = true;

/// First line of the PATH block an install writes into a shell startup
/// file: the product's name.
pub const PATH_BLOCK_BEGIN: &str = "# >>> AB CLI >>>";

/// Last line of the PATH block.
pub const PATH_BLOCK_END: &str = "# <<< AB CLI <<<";

/// Earlier forms of this build's own PATH block markers (begin, end): the
/// command in upper case, when that is not the product's form. An install
/// replaces such a block in place, and the undo removes it.
pub const PATH_BLOCK_EARLIER: &[(&str, &str)] = &[];

/// The fish startup file an install owns (the whole file is its block).
pub const FISH_CONF: &str = "ab-cli.fish";

/// The command's system-wide path: the Linux copy and the root helper's.
pub const SYSTEM_CLI_PATH: &str = "/usr/local/bin/ab";

/// The aliases this brand is retiring (mode notice or tombstone), with the
/// PATH block and fish file their installs left.
pub const RETIRED: &[RetiredName] = &[RetiredName { name: "abc", block_begin: "# >>> ABC CLI >>>", block_end: "# <<< ABC CLI <<<", fish_conf: "abc-cli.fish" }, RetiredName { name: "ab2", block_begin: "# >>> AB2 CLI >>>", block_end: "# <<< AB2 CLI <<<", fish_conf: "ab2-cli.fish" }];
"##;
        assert_eq!(text, want);
    }

    #[test]
    fn no_aliases_gives_empty_lists() {
        for (tag, aliases) in [("empty", "aliases = []\n"), ("absent", "")] {
            let text = good_with(good_aliases!(), aliases);
            let t = TempBrand::new(tag, Some(&text));
            let out = render(&load(&t.file(), &default_file()).expect("loads"));
            assert!(
                out.contains("pub const CLI_ALIASES: &[&str] = &[];\n"),
                "{tag}: {out}"
            );
            assert!(
                out.contains("pub const CLI_ALIAS_MODES: &[(&str, AliasMode)] = &[];\n"),
                "{tag}: {out}"
            );
            assert!(
                out.contains("pub const RETIRED: &[RetiredName] = &[];\n"),
                "{tag}: {out}"
            );
        }
    }

    /// The default brand's install tokens are today's bytes: the lines in
    /// people's shell startup files, the fish file's name, the system path
    /// and the helper programs' names. A change to the generator that moves
    /// one fails here.
    #[test]
    fn the_default_brand_gives_todays_install_tokens() {
        let file = default_file();
        let out = render(&load(&file, &file).expect("the default brand file loads"));
        for line in [
            "pub const PATH_BLOCK_BEGIN: &str = \"# >>> K2 CLI >>>\";\n",
            "pub const PATH_BLOCK_END: &str = \"# <<< K2 CLI <<<\";\n",
            "pub const FISH_CONF: &str = \"k2-cli.fish\";\n",
            "pub const SYSTEM_CLI_PATH: &str = \"/usr/local/bin/k2\";\n",
            // Its one alias is silent: nothing to take over.
            "pub const RETIRED: &[RetiredName] = &[];\n",
            // The product's form and the command's form are one text.
            "pub const PATH_BLOCK_EARLIER: &[(&str, &str)] = &[];\n",
            // Helper programs keep today's names (k2-ptyd, k2-daemon, ...).
            "        concat!(\"k2\", \"-\", $part)\n",
        ] {
            assert!(out.contains(line), "{line:?} in:\n{out}");
        }
        assert_eq!(
            install_tokens("k2"),
            InstallTokens {
                block_begin: "# >>> K2 CLI >>>".into(),
                block_end: "# <<< K2 CLI <<<".into(),
                fish_conf: "k2-cli.fish".into(),
            }
        );
        assert_eq!(system_cli_path("k2"), "/usr/local/bin/k2");
    }

    /// A `notice` or `tombstone` alias is listed under RETIRED with its
    /// own tokens; a `silent` one is not.
    #[test]
    fn a_retiring_alias_is_listed_and_a_silent_one_is_not() {
        let text = "id = \"xy\"\nschema = 1\n[names]\nproduct = \"XY\"\n[cli]\nname = \"xy\"\n\
            aliases = [{ name = \"xyold\", mode = \"notice\" }, { name = \"xy2\", mode = \"silent\" }]\n";
        let text = &partner(text);
        let t = TempBrand::new("retired", Some(text));
        let out = render(&load(&t.file(), &default_file()).expect("loads"));
        let want = "pub const RETIRED: &[RetiredName] = &[RetiredName { name: \"xyold\", \
            block_begin: \"# >>> XYOLD CLI >>>\", block_end: \"# <<< XYOLD CLI <<<\", \
            fish_conf: \"xyold-cli.fish\" }];\n";
        assert!(out.contains(want), "{want:?} in:\n{out}");
        assert!(
            out.contains("pub const PATH_BLOCK_BEGIN: &str = \"# >>> XY CLI >>>\";\n"),
            "{out}"
        );
        assert!(
            out.contains("pub const FISH_CONF: &str = \"xy-cli.fish\";\n"),
            "{out}"
        );
        assert!(
            out.contains("pub const SYSTEM_CLI_PATH: &str = \"/usr/local/bin/xy\";\n"),
            "{out}"
        );
        let retired = out
            .lines()
            .find(|l| l.starts_with("pub const RETIRED"))
            .expect("a RETIRED line");
        assert!(
            !retired.contains("xy2"),
            "a silent alias is not retired: {retired}"
        );

        let tomb = TempBrand::new(
            "tombstone",
            Some(&text.replace("\"notice\"", "\"tombstone\"")),
        );
        let out = render(&load(&tomb.file(), &default_file()).expect("loads"));
        assert!(
            out.contains(want),
            "a tombstone alias is retired too:\n{out}"
        );
    }

    /// With a product and a command that are unrelated words, the PATH
    /// markers carry the product, the files and paths the command, and the
    /// command's upper-case form is listed as an earlier marker. A retired
    /// alias keeps the form its old install wrote.
    #[test]
    fn the_markers_carry_the_product_and_the_old_form_is_earlier() {
        let text =
            "id = \"gd\"\nschema = 1\n[names]\nproduct = \"Globex Desk\"\n[cli]\nname = \"gd\"\n\
            aliases = [{ name = \"gdold\", mode = \"notice\" }]\n";
        let t = TempBrand::new("markers-apart", Some(&partner(text)));
        let out = render(&load(&t.file(), &default_file()).expect("loads"));
        for line in [
            "pub const PATH_BLOCK_BEGIN: &str = \"# >>> Globex Desk CLI >>>\";\n",
            "pub const PATH_BLOCK_END: &str = \"# <<< Globex Desk CLI <<<\";\n",
            "pub const PATH_BLOCK_EARLIER: &[(&str, &str)] = &[(\"# >>> GD CLI >>>\", \"# <<< GD CLI <<<\")];\n",
            "pub const FISH_CONF: &str = \"gd-cli.fish\";\n",
            "pub const SYSTEM_CLI_PATH: &str = \"/usr/local/bin/gd\";\n",
            "block_begin: \"# >>> GDOLD CLI >>>\", block_end: \"# <<< GDOLD CLI <<<\"",
        ] {
            assert!(out.contains(line), "{line:?} in:\n{out}");
        }
    }

    /// The forms, one by one: the product's markers as spelled; an earlier
    /// form only when the command's upper case is other text.
    #[test]
    fn markers_and_earlier_forms() {
        assert_eq!(
            path_markers("Globex Desk"),
            (
                "# >>> Globex Desk CLI >>>".to_string(),
                "# <<< Globex Desk CLI <<<".to_string()
            )
        );
        assert_eq!(
            earlier_markers("Globex Desk", "gd"),
            vec![(
                "# >>> GD CLI >>>".to_string(),
                "# <<< GD CLI <<<".to_string()
            )]
        );
        for (product, name) in [("K2", "k2"), ("K5", "k5"), ("XY", "xy")] {
            assert_eq!(earlier_markers(product, name), Vec::new(), "{product}");
            assert_eq!(
                path_markers(product).0,
                install_tokens(name).block_begin,
                "{product}"
            );
        }
        // Case matters: a product spelled other than the upper-case
        // command is another marker.
        assert_eq!(earlier_markers("Xy", "xy").len(), 1);
    }

    /// The k5 brand's markers are the text a K5 install writes today.
    #[test]
    fn the_k5_brand_keeps_its_markers() {
        let file = repo("brand/k5/brand.toml");
        let out = render(&load(&file, &default_file()).expect("the k5 brand file loads"));
        for line in [
            "pub const PATH_BLOCK_BEGIN: &str = \"# >>> K5 CLI >>>\";\n",
            "pub const PATH_BLOCK_END: &str = \"# <<< K5 CLI <<<\";\n",
            "pub const PATH_BLOCK_EARLIER: &[(&str, &str)] = &[];\n",
        ] {
            assert!(out.contains(line), "{line:?} in:\n{out}");
        }
    }

    /// `cli.no_bash` is not taken from the default brand: left out it is
    /// true (no shell CLI), and only an explicit `false` carries the shell.
    #[test]
    fn no_bash_left_out_is_true_and_false_must_be_said() {
        let out = |tag: &str, text: &str| {
            let t = TempBrand::new(tag, Some(text));
            render(&load(&t.file(), &default_file()).expect("loads"))
        };
        assert!(out("nb-absent", GOOD).contains("pub const CLI_NO_BASH: bool = true;\n"));
        let off = good_with("name = \"ab\"\n", "name = \"ab\"\nno_bash = false\n");
        assert!(out("nb-false", &off).contains("pub const CLI_NO_BASH: bool = false;\n"));
        let on = good_with("name = \"ab\"\n", "name = \"ab\"\nno_bash = true\n");
        assert!(out("nb-true", &on).contains("pub const CLI_NO_BASH: bool = true;\n"));
        for (tag, value) in [("nb-text", "\"false\""), ("nb-int", "0")] {
            refused(
                tag,
                &good_with(
                    "name = \"ab\"\n",
                    &format!("name = \"ab\"\nno_bash = {value}\n"),
                ),
                "cli.no_bash must be true or false",
            );
        }
    }

    /// A no-bash brand is never built for Windows; one that carries the
    /// shell is, and no other target is refused.
    #[test]
    fn a_no_bash_brand_has_no_windows_build() {
        let xy = load(&repo("brand/xy/brand.toml"), &default_file()).expect("brand/xy loads");
        let k2 = load(&default_file(), &default_file()).expect("brand/k2 loads");
        let why = target_refusal(&xy, "windows").expect("xy on Windows is refused");
        assert!(why.contains("no Windows build of this brand"), "{why}");
        for os in ["linux", "macos"] {
            assert_eq!(target_refusal(&xy, os), None, "{os}");
        }
        for os in ["windows", "linux", "macos"] {
            assert_eq!(target_refusal(&k2, os), None, "{os}");
        }
    }

    /// Our two brands carry the shell CLI (until 0.48.0); the xy stand-in
    /// for a partner carries none.
    #[test]
    fn our_brands_carry_the_shell_and_xy_does_not() {
        for (dir, want) in [("brand/k2", false), ("brand/k5", false), ("brand/xy", true)] {
            let file = repo(&format!("{dir}/brand.toml"));
            let b = load(&file, &default_file()).unwrap_or_else(|e| panic!("{dir}: {e}"));
            assert_eq!(b.no_bash, want, "{dir}");
            let text = std::fs::read_to_string(&file).expect("read the brand file");
            let doc: toml::Table = toml::from_str(&text).expect("TOML");
            assert!(
                doc["cli"].get("no_bash").is_some(),
                "{dir} spells cli.no_bash (it is not inherited)"
            );
        }
    }

    /// The product is in the marker lines, so it must be one line.
    #[test]
    fn a_product_with_a_control_character_is_refused() {
        for (tag, product) in [("nl", "A\\nB"), ("tab", "A\\tB")] {
            refused(
                &format!("product-{tag}"),
                &good_with(r#"product = "AB""#, &format!("product = \"{product}\"")),
                "must be one line with no control characters",
            );
        }
    }

    /// The software's name and the command's name are two values a brand
    /// sets apart: neither is made from the other. A helper's name comes
    /// from the command, never from the product.
    #[test]
    fn the_product_and_the_command_stay_apart() {
        let text =
            "id = \"gd\"\nschema = 1\n[names]\nproduct = \"Globex Desk\"\n[cli]\nname = \"gd\"\n";
        let t = TempBrand::new("apart", Some(&partner(text)));
        let out = render(&load(&t.file(), &default_file()).expect("loads"));
        for line in [
            "        \"Globex Desk\"\n",
            "        \"gd\"\n",
            "        concat!(\"gd\", \"-\", $part)\n",
        ] {
            assert!(out.contains(line), "{line:?} in:\n{out}");
        }
        let helper = out
            .lines()
            .find(|l| l.contains("concat!("))
            .expect("the helper_name line");
        assert!(!helper.contains("Globex"), "{helper}");
    }

    #[test]
    fn strings_are_written_escaped_for_rust() {
        let t = TempBrand::new(
            "escape",
            Some(&good_with(
                r#"product = "AB""#,
                r#"product = "A \"B\" \\ C""#,
            )),
        );
        let out = render(&load(&t.file(), &default_file()).expect("loads"));
        assert!(
            out.contains(
                r#"        "A \"B\" \\ C"
"#
            ),
            "{out}"
        );
    }

    #[test]
    fn a_missing_file_is_refused() {
        let t = TempBrand::new("missing", None);
        let err = load(&t.file(), &default_file()).expect_err("no file");
        assert!(
            err.starts_with(&format!("brand file {}: can't read it", t.file().display())),
            "{err}"
        );
        assert!(err.contains("K2_BRAND_DIR"), "{err}");
    }

    #[test]
    fn a_schema_other_than_1_is_refused() {
        refused(
            "schema2",
            &good_with("schema = 1", "schema = 2"),
            "schema must be 1, not 2",
        );
        refused(
            "schema-text",
            &good_with("schema = 1", "schema = \"1\""),
            "schema must be 1, not \"1\"",
        );
        refused(
            "schema-none",
            &good_with("schema = 1", ""),
            "schema is missing; it must be 1",
        );
    }

    #[test]
    fn a_name_of_the_wrong_shape_is_refused() {
        for (i, bad) in ["a", "Ab", "1ab", "a-b", "a_b", "abcdefghijklm", "ab "]
            .iter()
            .enumerate()
        {
            let want = format!("cli.name {bad:?} must match ^[a-z][a-z0-9]{{1,11}}$");
            refused(
                &format!("name-{i}"),
                &good_with(r#"name = "ab""#, &format!("name = {bad:?}")),
                &want,
            );
        }
        refused(
            "name-empty",
            &good_with(r#"name = "ab""#, r#"name = """#),
            "cli.name is empty",
        );
        refused(
            "name-int",
            &good_with(r#"name = "ab""#, "name = 7"),
            "cli.name must be a string",
        );
        refused(
            "name-none",
            &good_with("name = \"ab\"\n", ""),
            "cli.name is missing",
        );
    }

    #[test]
    fn an_alias_of_the_wrong_shape_is_refused() {
        refused(
            "alias-shape",
            &good_with(r#"name = "abc""#, r#"name = "A-B""#),
            "cli.aliases[0].name \"A-B\" must match",
        );
        refused(
            "alias-long",
            &good_with(r#"name = "ab2""#, r#"name = "abcdefghijklm""#),
            "cli.aliases[2].name",
        );
        refused(
            "alias-none",
            &good_with(r#"name = "abc", "#, ""),
            "cli.aliases[0].name is missing",
        );
        refused(
            "alias-text",
            &good_with(r#"{ name = "ab1", mode = "silent" }"#, r#""ab1""#),
            "cli.aliases[1] must be a table",
        );
    }

    #[test]
    fn an_alias_that_is_the_name_is_refused() {
        refused(
            "alias-is-name",
            &good_with(r#"name = "ab1""#, r#"name = "ab""#),
            "cli.aliases[1].name \"ab\" is cli.name itself",
        );
    }

    #[test]
    fn an_alias_listed_twice_is_refused() {
        refused(
            "alias-twice",
            &good_with(r#"name = "ab2""#, r#"name = "abc""#),
            "cli.aliases[2].name \"abc\" is listed twice",
        );
    }

    #[test]
    fn a_mode_other_than_the_three_is_refused() {
        refused(
            "mode-loud",
            &good_with(r#"mode = "silent""#, r#"mode = "loud""#),
            "cli.aliases[1].mode \"loud\" must be silent, notice or tombstone",
        );
        refused(
            "mode-case",
            &good_with(r#"mode = "notice""#, r#"mode = "Notice""#),
            "cli.aliases[0].mode \"Notice\"",
        );
        refused(
            "mode-none",
            &good_with(r#", mode = "tombstone""#, ""),
            "cli.aliases[2].mode is missing",
        );
    }

    #[test]
    fn an_unknown_key_is_refused() {
        refused(
            "cli-key",
            &good_with("[cli]\n", "[cli]\nnmae = \"ab\"\n"),
            "[cli] holds a key it does not know: nmae",
        );
        refused(
            "alias-key",
            &good_with(r#"mode = "notice""#, r#"mode = "notice", why = "x""#),
            "cli.aliases[0] holds a key it does not know: why",
        );
    }

    #[test]
    fn missing_tables_and_fields_are_refused() {
        refused(
            "no-cli",
            "id = \"ab\"\nschema = 1\n[names]\nproduct = \"AB\"\n",
            "[cli] is missing",
        );
        refused(
            "no-names",
            &good_with(concat!("[names]\nproduct = \"AB\"\n", own_names!()), ""),
            "[names] is missing",
        );
        refused(
            "no-product",
            &good_with("product = \"AB\"\n", ""),
            "names.product is missing",
        );
        refused("no-id", &good_with("id = \"ab\"\n", ""), "id is missing");
        refused("aliases-text", "id = \"ab\"\nschema = 1\n[names]\nproduct = \"AB\"\n[cli]\nname = \"ab\"\naliases = \"abc\"\n", "cli.aliases must be a list");
        refused("not-toml", "id = ", "not valid TOML");
    }

    #[test]
    fn command_name_shape() {
        for good in ["ab", "k9", "a1b2", "abcdefghijkl"] {
            assert!(is_command_name(good), "{good}");
        }
        for bad in [
            "",
            "a",
            "1a",
            "Ab",
            "a-b",
            "a_b",
            "a b",
            "abcdefghijklm",
            "\u{e9}a",
        ] {
            assert!(!is_command_name(bad), "{bad}");
        }
    }

    /// Every brand folder in the repo holds a file this build can use, and
    /// its id is its folder's name.
    #[test]
    fn every_brand_folder_in_the_repo_loads() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../brand");
        let mut seen = 0;
        for entry in std::fs::read_dir(&root).expect("the repo has a brand folder") {
            let dir = entry.expect("read a brand folder entry").path();
            if !dir.is_dir() {
                continue;
            }
            let brand =
                load(&dir.join("brand.toml"), &default_file()).unwrap_or_else(|e| panic!("{e}"));
            let folder = dir
                .file_name()
                .and_then(|n| n.to_str())
                .expect("a folder name");
            assert_eq!(brand.id, folder, "the id in {}", dir.display());
            seen += 1;
        }
        assert!(seen >= 1, "no brand folder under {}", root.display());
    }

    /// A brand file that sets every field, with neutral values.
    const FULL: &str = r##"
id = "ab"
schema = 1
agent = { server_name = "Hub Helper", server_handle = "hubhelper" }
[names]
product = "Initech Hub"
short = "Hub"
company = "Initech"
lockup = "Hub, by Initech"
server = "Hub Box"
login = "Initech Account"
[cli]
name = "ab"
no_bash = true
[package]
bundle_id = "com.example.hub.desk"
update_feed = ""
url_scheme = "hubdesk"
[install]
agent_hooks = false
system_helpers = false
takeover = false
path_links = false
[machine]
home = ".hub"
binary_prefix = "hub"
unit_prefix = "hubd"
port_offset = 100
env_prefix = "HUB"
[zones]
label = "boxes.example.invalid"
app = "signin.example.invalid"
nameservers = ["ns1.example.invalid", "ns2.example.invalid", "ns3.example.invalid"]
edge_keys = [{ kid = "hub-edge-app-test", pubkey = "Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y=" }]
[control]
connect = "https://connect.example.invalid"
cert = "https://cert.example.invalid/cert"
push = "https://push.example.invalid"
relay = "relay.example.invalid"
relay_list = "https://example.invalid/api/tunnel/relays"
web_api = "https://api.example.invalid"
[feeds]
daemon = "https://updates.example.invalid/daemon-latest.json"
downloads = "https://updates.example.invalid/download"
app_updates = "https://apps.example.invalid"
[update]
keys = [
    { role = "primary", key_id = "25B77D84DA3C24B8", pubkey = "RWS4JDzahH23JaLG/sJZ6ECPc58g2hi5jkdAVvOH/XPJXUPnFf/6A99m" },
    { role = "backup", key_id = "437A6680B65F314B", pubkey = "RWRLMV+2gGZ6Q8yHeWW6I/DeKsDpzmn/FdSN6+8WfGpqDP+vMI0Slieq" },
]
[look]
icons = "assets/icons"
accent = "#3A6FF7"
[links]
site = "https://example.invalid"
support_email = "help@example.invalid"
contact_email = "hello@example.invalid"
repo = "https://example.invalid/source"
support_url = "https://example.invalid/support"
terms = "https://example.invalid/terms"
privacy = "https://example.invalid/privacy"
dashboard = ""
feedback = ""
[mail]
system_from = "noreply@example.invalid"
system_from_name = "Hub mail"
postal = false
[phone]
bundle_id = "com.example.hub"
team_id = "ABCDE12345"
push_topic = "com.example.hub.push"
[sew]
call_name = "Hub Calls"
"##;

    /// `FULL` with `from` replaced by `to` (once; it must be there).
    fn full_with(from: &str, to: &str) -> String {
        assert!(FULL.contains(from), "the full file holds {from:?}");
        FULL.replacen(from, to, 1)
    }

    /// The default brand's fields, read alone.
    pub(super) fn default_fields() -> Fields {
        let file = default_file();
        load(&file, &file)
            .expect("the default brand file loads")
            .fields
    }

    /// Every field a brand may set is read as set, the machine names and
    /// the app's ids included.
    #[test]
    fn the_reader_takes_every_field() {
        let t = TempBrand::new("full", Some(FULL));
        let b = load(&t.file(), &default_file()).expect("the full file loads");
        let s = |v: &str| v.to_string();
        let want = Fields {
            short: s("Hub"),
            company: s("Initech"),
            lockup: s("Hub, by Initech"),
            server: s("Hub Box"),
            login: s("Initech Account"),
            label_zone: s("boxes.example.invalid"),
            app_zone: s("signin.example.invalid"),
            nameservers: vec![s("ns1.example.invalid"), s("ns2.example.invalid"), s("ns3.example.invalid")],
            edge_keys: vec![(s("hub-edge-app-test"), s("Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y="))],
            claim_keys: Vec::new(),
            reserved: Vec::new(),
            account_db: Vec::new(),
            account_db_anon_key: None,
            connect: s("https://connect.example.invalid"),
            cert: s("https://cert.example.invalid/cert"),
            push: s("https://push.example.invalid"),
            relay: s("relay.example.invalid"),
            relay_list: s("https://example.invalid/api/tunnel/relays"),
            web_api: s("https://api.example.invalid"),
            daemon_feed: s("https://updates.example.invalid/daemon-latest.json"),
            downloads: s("https://updates.example.invalid/download"),
            app_updates: Some(s("https://apps.example.invalid")),
            home: s(".hub"),
            binary_prefix: s("hub"),
            unit_prefix: s("hubd"),
            port_offset: 100,
            env_prefix: Some(s("HUB")),
            bundle_id: s("com.example.hub.desk"),
            update_feed: None,
            url_scheme: Some(s("hubdesk")),
            agent_hooks: false,
            system_helpers: false,
            takeover: false,
            path_links: false,
            icons: Some(s("assets/icons")),
            accent: Some(s("#3A6FF7")),
            site: s("https://example.invalid"),
            support_email: s("help@example.invalid"),
            contact_email: s("hello@example.invalid"),
            repo: s("https://example.invalid/source"),
            support_url: Some(s("https://example.invalid/support")),
            terms: Some(s("https://example.invalid/terms")),
            privacy: Some(s("https://example.invalid/privacy")),
            dashboard: None,
            feedback: None,
            system_from: s("noreply@example.invalid"),
            system_from_name: s("Hub mail"),
            postal: false,
            phone_bundle_id: s("com.example.hub"),
            phone_team_id: s("ABCDE12345"),
            push_topic: s("com.example.hub.push"),
            sew_call_name: s("Hub Calls"),
            agent: Agent { server_name: s("Hub Helper"), server_handle: s("hubhelper") },
        };
        assert_eq!(b.fields, want);
        let out = render(&b);
        for line in [
            "    pub const SHORT: &str = \"Hub\";\n",
            "    pub const LABEL: &str = \"boxes.example.invalid\";\n",
            "    pub const APP: &str = \"signin.example.invalid\";\n",
            "    pub const NAMESERVERS: &[&str] = &[\"ns1.example.invalid\", \"ns2.example.invalid\", \"ns3.example.invalid\"];\n",
            "    pub const EDGE_KEYS: &[crate::EdgeKey] = &[crate::EdgeKey { kid: \"hub-edge-app-test\", pubkey: \"Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y=\" }];\n",
            "    pub const APP_UPDATES: Option<&str> = Some(\"https://apps.example.invalid\");\n",
            "    pub const SITE_HOST: &str = \"example.invalid\";\n",
            "macro_rules! box_zone {\n    () => {\n        \"boxes.example.invalid\"\n    };\n}\n",
            "macro_rules! app_zone {\n    () => {\n        \"signin.example.invalid\"\n    };\n}\n",
            "macro_rules! site_host {\n    () => {\n        \"example.invalid\"\n    };\n}\n",
            "    pub const CONNECT: &str = \"https://connect.example.invalid\";\n",
            "    pub const RELAY_HOST: &str = \"relay.example.invalid\";\n",
            "    pub const DAEMON: &str = \"https://updates.example.invalid/daemon-latest.json\";\n",
            "    pub const ICONS: Option<&str> = Some(\"assets/icons\");\n",
            "    pub const ACCENT: Option<&str> = Some(\"#3A6FF7\");\n",
            "    pub const CONTACT_EMAIL: &str = \"hello@example.invalid\";\n",
            "    pub const REPO: &str = \"https://example.invalid/source\";\n",
            "    pub const SUPPORT_URL: Option<&str> = Some(\"https://example.invalid/support\");\n",
            "    pub const DASHBOARD: Option<&str> = None;\n",
            "    pub const FEEDBACK: Option<&str> = None;\n",
            "    pub const POSTAL: bool = false;\n",
            "    pub const PUSH_TOPIC: &str = \"com.example.hub.push\";\n",
            "    pub const CALL_NAME: &str = \"Hub Calls\";\n",
            "    pub const HOME_DIR_NAME: &str = \".hub\";\n",
            "    pub const UNIT_PREFIX: &str = \"hubd\";\n",
            "    pub const PORT_OFFSET: u16 = 100;\n",
            "    pub const ENV_PREFIX: &str = \"HUB\";\n",
            "pub const CLI_NO_BASH: bool = true;\n",
            "    pub const APP: &str = \"com.example.hub.desk\";\n",
            "    pub const PREFIX: &str = \"com.example.hub.desk\";\n",
            "    pub const DAEMON: &str = \"com.example.hub.desk.daemon\";\n",
            "    pub const LAUNCHD_DAEMON: &str = \"com.example.hub.desk.daemon\";\n",
            "    pub const KEYCHAIN_VAULT: &str = \"com.example.hub.desk.vault\";\n",
            "    pub const URL_SCHEME: Option<&str> = Some(\"hubdesk\");\n",
            "    pub const WIN_RUN_VALUE: &str = \"Initech Hub Daemon\";\n",
            "    pub const UPDATE_FEED: Option<&str> = None;\n",
            "    pub const AUTO_UPDATE: bool = false;\n",
            "    pub const AGENT_HOOKS: bool = false;\n",
            "    pub const SYSTEM_HELPERS: bool = false;\n",
            "    pub const TAKEOVER: bool = false;\n",
            "    pub const PATH_LINKS: bool = false;\n",
            "    pub const SERVER_FALLBACK_HANDLE: &str = \"hubhelper5\";\n",
        ] {
            assert!(out.contains(line), "{line:?} in:\n{out}");
        }
        // The names part is still the first thing written.
        assert!(out.starts_with(&render_names(&b)), "{out}");
    }

    /// A field a brand leaves out is the default brand's, except the ones
    /// made from the brand's own names. GOOD isn't ours, so it sets the
    /// fields of SETS_ITS_OWN and SETS_ON_PURPOSE; the rest are left out.
    #[test]
    fn a_left_out_field_is_the_default_brands_or_made_from_the_names() {
        let base = default_fields();
        let t = TempBrand::new("left-out", Some(GOOD));
        let got = load(&t.file(), &default_file()).expect("loads").fields;
        let s = |v: &str| v.to_string();
        let want = Fields {
            short: s("AB"),
            company: s("Initech"),
            lockup: s("AB by Initech"),
            server: s("AB Server"),
            login: s("Initech Account"),
            label_zone: s("box.ab.example.invalid"),
            app_zone: s("app.ab.example.invalid"),
            nameservers: vec![s("ns1.example.invalid"), s("ns2.example.invalid")],
            edge_keys: vec![(s("ab-edge-app-test"), s("Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y="))],
            claim_keys: Vec::new(),
            reserved: Vec::new(),
            account_db: Vec::new(),
            account_db_anon_key: None,
            connect: s("https://connect.example.invalid"),
            cert: s("https://cert.example.invalid/cert"),
            push: s("https://push.example.invalid"),
            relay: s("relay.example.invalid"),
            relay_list: s("https://example.invalid/api/tunnel/relays"),
            web_api: s("https://api.example.invalid"),
            daemon_feed: s("https://updates.example.invalid/ab/daemon-latest.json"),
            downloads: s("https://updates.example.invalid/ab/download"),
            app_updates: None,
            update_feed: Some(s("https://updates.example.invalid/ab/latest.json")),
            bundle_id: s("invalid.example.ab.app"),
            home: s(".ab"),
            site: s("https://ab.example.invalid"),
            support_email: s("help@ab.example.invalid"),
            contact_email: s("hello@ab.example.invalid"),
            repo: s("https://ab.example.invalid/source"),
            dashboard: None,
            feedback: None,
            system_from_name: s("AB"),
            postal: false,
            phone_bundle_id: s("invalid.example.ab"),
            phone_team_id: s("ABCDE12345"),
            push_topic: s("invalid.example.ab"),
            sew_call_name: s("AB"),
            agent: Agent { server_name: s(agent_file::NEUTRAL_SERVER_AGENT), server_handle: s(agent_file::NEUTRAL_SERVER_HANDLE) },
            ..base.clone()
        };
        assert_eq!(got, want);
        // Left out, so the default brand's: the program and unit names,
        // the other links, the sender. (Its home and its control endpoints
        // are its own: a brand that isn't ours sets them.)
        assert_eq!(
            (&got.binary_prefix, &got.terms, &got.system_from),
            (&base.binary_prefix, &base.terms, &base.system_from)
        );
        // System mail comes from each box's own server name by default.
        assert_eq!(base.system_from, format!("noreply@{SERVER_SLOT}"));
        let t = TempBrand::new(
            "own-from",
            Some(&good_with(
                "[mail]\n",
                "[mail]\nsystem_from = \"hello@{server}\"\n",
            )),
        );
        assert_eq!(
            load(&t.file(), &default_file())
                .expect("loads")
                .fields
                .system_from,
            "hello@{server}"
        );
        // An empty link is none, and stays none: it is not the default's.
        assert!(base.dashboard.is_some() && base.feedback.is_some());
        assert_eq!((got.dashboard, got.feedback), (None, None));
    }

    /// The default brand's file is where every left-out field comes from,
    /// so it must spell each one; a gap in it stops every brand's build
    /// and says it was the default brand's file. A gap in its [control]
    /// is refused by the all-or-none rule, naming the key; a gap anywhere
    /// else by the field's own missing line.
    #[test]
    fn the_default_brand_file_spells_every_field() {
        let text = std::fs::read_to_string(default_file()).expect("read brand/k2");
        let mut gaps = Vec::new();
        for k in CONTROL_KEYS {
            let want =
                format!("[control] leaves out {k}: a brand that sets [control] sets all six");
            gaps.push((k.to_string(), want));
        }
        for (key, field) in [
            ("daemon", "feeds.daemon"),
            ("app_updates", "feeds.app_updates"),
            ("app", "zones.app"),
            ("nameservers", "zones.nameservers"),
            ("edge_keys", "zones.edge_keys"),
            ("contact_email", "links.contact_email"),
            ("repo", "links.repo"),
        ] {
            let want = format!("{field} is missing; the default brand file spells every field");
            gaps.push((key.to_string(), want));
        }
        for (key, want) in gaps {
            let gap: String = text
                .lines()
                .filter(|l| !l.starts_with(&format!("{key} = ")))
                .map(|l| format!("{l}\n"))
                .collect();
            assert_eq!(
                gap.lines().count() + 1,
                text.lines().count(),
                "brand/k2 has one {key} line to take out"
            );
            let t = TempBrand::new(&format!("default-gap-{key}"), Some(&gap));
            let err = load(&t.file(), &t.file()).expect_err("a default with a gap");
            assert!(err.contains(&want), "{key}: {err}");
            let other = TempBrand::new(&format!("on-a-gap-{key}"), Some(GOOD));
            let err = load(&other.file(), &t.file()).expect_err("a brand on a default with a gap");
            assert!(err.ends_with("(the default brand file)"), "{key}: {err}");
            assert!(err.contains(&want), "{key}: {err}");
        }
    }

    /// Each shape refused, naming the field.
    #[test]
    fn a_field_of_the_wrong_shape_is_refused() {
        for (i, (from, to, want)) in [
            ("label = \"boxes.example.invalid\"", "label = \"Boxes.Example\"", "zones.label \"Boxes.Example\" must be a domain name"),
            ("label = \"boxes.example.invalid\"", "label = \"example\"", "zones.label \"example\" must be a domain name"),
            ("label = \"boxes.example.invalid\"", "label = \"boxes.example.invalid\"\ninternal = true", "[zones] holds a key it does not know: internal"),
            ("app = \"signin.example.invalid\"", "app = \"Signin\"", "zones.app \"Signin\" must be a domain name"),
            ("app = \"signin.example.invalid\"", "app = \"boxes.example.invalid\"", "zones.app \"boxes.example.invalid\" is zones.label: the sign-in edge's zone is a zone of its own"),
            ("\"ns2.example.invalid\", \"ns3.example.invalid\"]", "]", "zones.nameservers must be a list of two or more domain names"),
            ("\"ns2.example.invalid\", \"ns3.example.invalid\"]", "\"ns1.example.invalid\"]", "zones.nameservers lists ns1.example.invalid twice"),
            ("\"ns2.example.invalid\", \"ns3.example.invalid\"]", "\"NS2\"]", "zones.nameservers[1] \"NS2\" must be a domain name"),
            ("\"ns2.example.invalid\", \"ns3.example.invalid\"]", "7]", "zones.nameservers[1] must be a string"),
            ("edge_keys = [{ kid = \"hub-edge-app-test\", pubkey = \"Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y=\" }]", "edge_keys = []", "zones.edge_keys must be a list of { kid, pubkey } tables, at least one"),
            ("pubkey = \"Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y=\"", "pubkey = \"Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5\"", "zones.edge_keys[0].pubkey is not an Ed25519 public key: standard base64 of 32 bytes"),
            ("pubkey = \"Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y=\"", "pubkey = \"RWS4JDzahH23JaLG/sJZ6ECPc58g2hi5jkdAVvOH/XPJXUPnFf/6A99m\"", "zones.edge_keys[0].pubkey is not an Ed25519 public key"),
            ("kid = \"hub-edge-app-test\"", "kid = \"hub edge\"", "zones.edge_keys[0].kid \"hub edge\" must be 1 to 64 letters, digits, dots, dashes and underscores"),
            ("kid = \"hub-edge-app-test\",", "kid = \"hub-edge-app-test\", why = \"x\",", "zones.edge_keys[0] holds a key it does not know: why"),
            ("F91Y=\" }]", "F91Y=\" }, { kid = \"hub-edge-app-test\", pubkey = \"7gwQ5YtbNB3Qqyp/Ozb5s2X0Y7wbSoiylc2vi95qkZo=\" }]", "zones.edge_keys lists the kid hub-edge-app-test twice"),
            ("F91Y=\" }]", "F91Y=\" }, { kid = \"hub-2\", pubkey = \"Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y=\" }]", "zones.edge_keys lists one key twice (hub-edge-app-test and hub-2)"),
            ("app_updates = \"https://apps.example.invalid\"", "app_updates = \"http://apps.example.invalid\"", "feeds.app_updates \"http://apps.example.invalid\" must be an https URL"),
            ("connect = \"https://connect.example.invalid\"", "connect = \"http://connect.example.invalid\"", "control.connect \"http://connect.example.invalid\" must be an https URL"),
            ("connect = \"https://connect.example.invalid\"", "connect = \"https://connect.example.invalid/a b\"", "control.connect \"https://connect.example.invalid/a b\" must be an https URL"),
            ("connect = \"https://connect.example.invalid\"", "connect = \"https://connect.example.invalid:8443\"", "must be an https URL"),
            ("relay = \"relay.example.invalid\"", "relay = \"relay\"", "control.relay \"relay\" must be a domain name"),
            ("daemon = \"https://updates.example.invalid/daemon-latest.json\"", "daemon = \"\"", "feeds.daemon is empty"),
            ("key_id = \"25B77D84DA3C24B8\"", "key_id = \"0000000000000000\"", "update.keys[0].key_id \"0000000000000000\" is not the pubkey's key id (25B77D84DA3C24B8)"),
            ("pubkey = \"RWS4JDzahH23JaLG/sJZ6ECPc58g2hi5jkdAVvOH/XPJXUPnFf/6A99m\"", "pubkey = \"RWnotakey\"", "update.keys[0].pubkey is not a minisign public key line"),
            ("role = \"primary\"", "role = \"spare\"", "update.keys[0].role \"spare\" must be primary or backup"),
            ("role = \"primary\"", "role = \"backup\"", "update.keys must start with a primary key"),
            ("key_id = \"437A6680B65F314B\", pubkey = \"RWRLMV+2gGZ6Q8yHeWW6I/DeKsDpzmn/FdSN6+8WfGpqDP+vMI0Slieq\"", "key_id = \"25B77D84DA3C24B8\", pubkey = \"RWS4JDzahH23JaLG/sJZ6ECPc58g2hi5jkdAVvOH/XPJXUPnFf/6A99m\"", "update.keys lists 25B77D84DA3C24B8 twice"),
            ("role = \"primary\", key_id", "role = \"primary\", why = \"x\", key_id", "update.keys[0] holds a key it does not know: why"),
            ("accent = \"#3A6FF7\"", "accent = \"blue\"", "look.accent \"blue\" must be a colour in hex"),
            ("accent = \"#3A6FF7\"", "accent = \"#3A6FF\"", "look.accent \"#3A6FF\" must be a colour in hex"),
            ("icons = \"assets/icons\"", "icons = \"/abs/icons\"", "look.icons \"/abs/icons\" must be a folder from the brand folder"),
            ("icons = \"assets/icons\"", "icons = \"assets//icons\"", "look.icons \"assets//icons\" must be a folder"),
            ("support_email = \"help@example.invalid\"", "support_email = \"help\"", "links.support_email \"help\" must be an email address"),
            ("contact_email = \"hello@example.invalid\"", "contact_email = \"hello\"", "links.contact_email \"hello\" must be an email address"),
            ("contact_email = \"hello@example.invalid\"", "contact_email = \"\"", "links.contact_email is empty"),
            ("repo = \"https://example.invalid/source\"", "repo = \"http://example.invalid/source\"", "links.repo \"http://example.invalid/source\" must be an https URL"),
            ("repo = \"https://example.invalid/source\"", "repo = \"git@example.invalid:source\"", "links.repo \"git@example.invalid:source\" must be an https URL"),
            ("terms = \"https://example.invalid/terms\"", "terms = \"http://example.invalid/terms\"", "links.terms \"http://example.invalid/terms\" must be an https URL"),
            ("dashboard = \"\"", "dashboard = 7", "links.dashboard must be a string (\"\" for none)"),
            ("site = \"https://example.invalid\"", "site = \"\"", "links.site is empty"),
            ("system_from = \"noreply@example.invalid\"", "system_from = \"noreply\"", "mail.system_from \"noreply\" must be an email address"),
            ("system_from = \"noreply@example.invalid\"", "system_from = \"noreply@{box}\"", "mail.system_from \"noreply@{box}\" must be an email address"),
            ("system_from = \"noreply@example.invalid\"", "system_from = \"no reply@{server}\"", "mail.system_from \"no reply@{server}\" must be an email address: <name>@{server} or <name>@<domain>"),
            ("postal = false", "postal = 0", "mail.postal must be true or false"),
            ("bundle_id = \"com.example.hub\"", "bundle_id = \"Com.Example\"", "phone.bundle_id \"Com.Example\" must be a reverse-DNS id"),
            ("team_id = \"ABCDE12345\"", "team_id = \"abc\"", "phone.team_id \"abc\" must be an Apple team id"),
            ("short = \"Hub\"", "short = \" Hub\"", "names.short \" Hub\" must be one line of 1 to 40 characters"),
            ("short = \"Hub\"", "short = \"Hub\\nTwo\"", "names.short \"Hub\\nTwo\" must be one line"),
            ("call_name = \"Hub Calls\"", "call_name = \"\"", "sew.call_name is empty"),
            ("[sew]", "[sounds]", "a top-level key or table this build does not know: sounds"),
            ("site = ", "website = ", "[links] holds a key it does not know: website"),
        ]
        .iter()
        .enumerate()
        {
            refused(&format!("shape-{i}"), &full_with(from, to), want);
        }
        for (tag, text, want) in [
            (
                "rh-table",
                format!("{GOOD}[root_helper]\nkeys = []\n"),
                "root_helper: ",
            ),
            (
                "rh-key",
                good_with("[update]\n", "[update]\nroot_helper = []\n"),
                "update.root_helper: ",
            ),
            (
                "rh-top",
                format!("root_helper_keys = []\n{GOOD}"),
                "root_helper_keys: ",
            ),
        ] {
            refused(tag, &text, &format!("{want}{ROOT_HELPER_REFUSED}"));
        }
        assert!(ROOT_HELPER_REFUSED.contains("signed only by K5's release keys"));
        refused(
            "look-text",
            &format!("look = \"blue\"\n{GOOD}"),
            "[look] must be a table",
        );
    }

    /// A brand may name its own machine names now that the code reads
    /// them from the brand; one with its own home must also have its own
    /// app id (else two homes would share launchd labels and keychain
    /// items). Shapes are still checked.
    #[test]
    fn a_machine_name_of_its_own_needs_ids_of_its_own() {
        let base = default_fields();
        for (i, (key, other, want)) in [
            (
                "home",
                "\"gy\"",
                "machine.home \"gy\" must be a dot and a name".to_string(),
            ),
            (
                "unit_prefix",
                "\"Gy\"",
                "machine.unit_prefix \"Gy\" must match".to_string(),
            ),
            (
                "tag",
                "\"gy\"",
                "[machine] holds a key it does not know: tag".to_string(),
            ),
            (
                "port_offset",
                "2",
                "machine.port_offset 2 must be 0 or 4 to 120".to_string(),
            ),
            (
                "port_offset",
                "121",
                "machine.port_offset 121 must be 0 or 4 to 120".to_string(),
            ),
            (
                "port_offset",
                "\"100\"",
                "machine.port_offset must be a whole number".to_string(),
            ),
            (
                "home",
                "\".gy\"",
                format!(
                    "package.bundle_id {:?} makes the default brand's ids (dev.k2.*) while machine.home \".gy\" is its own",
                    base.bundle_id
                ),
            ),
        ]
        .iter()
        .enumerate()
        {
            let text = if *key == "home" {
                good_setting("machine.home", Some(other))
            } else {
                good_with("[machine]\nhome = \".ab\"\n", &format!("[machine]\nhome = \".ab\"\n{key} = {other}\n"))
            };
            let text = if want.contains("makes the default brand's ids") {
                text.replacen("bundle_id = \"invalid.example.ab.app\"", &format!("bundle_id = {:?}", base.bundle_id), 1)
            } else {
                text
            };
            refused(&format!("machine-{i}"), &text, want);
        }
        // A bundle id that only adds to ours still makes our prefix
        // (dev.k2.app and dev.k2 give the same labels): refused too.
        refused(
            "machine-k2-prefix",
            &good_setting("machine.home", Some("\".gy\"")).replacen("bundle_id = \"invalid.example.ab.app\"", "bundle_id = \"dev.k2\"", 1),
            "makes the default brand's ids (dev.k2.*)",
        );
        // Its own home with its own ids loads, every machine name its own.
        let t = TempBrand::new(
            "machine-own",
            Some(
                &good_with("[machine]\nhome = \".ab\"\n", "[machine]\nhome = \".gy\"\nbinary_prefix = \"gy\"\nunit_prefix = \"gyd\"\nport_offset = 4\n")
                    .replacen("bundle_id = \"invalid.example.ab.app\"", "bundle_id = \"com.example.gy\"", 1),
            ),
        );
        let f = load(&t.file(), &default_file()).expect("loads").fields;
        assert_eq!(
            (f.home.as_str(), f.binary_prefix.as_str(), f.unit_prefix.as_str(), f.port_offset),
            (".gy", "gy", "gyd", 4)
        );
        // A brand that isn't ours may not keep the default's home with
        // the default's ids either: both are ours (SETS_ITS_OWN).
        refused(
            "machine-same",
            &good_setting("machine.home", Some(&format!("{:?}", base.home)))
                .replacen("bundle_id = \"invalid.example.ab.app\"", &format!("bundle_id = {:?}", base.bundle_id), 1),
            &format!("package.bundle_id is the default brand's own value {:?}", base.bundle_id),
        );
    }

    /// The left-out settings have their fixed defaults, which are what the
    /// code does today: no URL scheme, no port offset, the bash hand-off
    /// on, every install switch on.
    #[test]
    fn the_left_out_settings_are_todays() {
        for f in [
            default_fields(),
            load(&TempBrand::new("settings", Some(GOOD)).file(), &default_file())
                .expect("loads")
                .fields,
        ] {
            assert_eq!(f.url_scheme, None);
            assert_eq!(f.port_offset, 0);
            assert_eq!(f.env_prefix, None);
            assert!(f.agent_hooks && f.system_helpers && f.takeover && f.path_links);
        }
        for (i, (from, to, want)) in [
            ("no_bash = true", "no_bash = 1", "cli.no_bash must be true or false"),
            ("url_scheme = \"hubdesk\"", "url_scheme = \"hub-desk\"", "package.url_scheme \"hub-desk\" must be a URL scheme"),
            ("url_scheme = \"hubdesk\"", "url_scheme = \"Hub\"", "package.url_scheme \"Hub\" must be a URL scheme"),
            ("update_feed = \"\"", "update_feed = \"http://x.example.invalid/l.json\"", "package.update_feed \"http://x.example.invalid/l.json\" must be an https URL"),
            ("bundle_id = \"com.example.hub.desk\"", "bundle_id = \"Hub\"", "package.bundle_id \"Hub\" must be a reverse-DNS id"),
            ("takeover = false", "takeover = \"no\"", "install.takeover must be true or false"),
            ("path_links = false", "path_links = 0", "install.path_links must be true or false"),
            ("env_prefix = \"HUB\"", "env_prefix = \"hub\"", "machine.env_prefix \"hub\" must match"),
            ("env_prefix = \"HUB\"", "env_prefix = \"K2\"", "machine.env_prefix \"K2\" is one of the registry's own prefixes"),
            ("env_prefix = \"HUB\"", "env_prefix = \"K2SO\"", "machine.env_prefix \"K2SO\" is one of the registry's own prefixes"),
            ("takeover = false", "takeover = false\nroot = false", "[install] holds a key it does not know: root"),
            ("url_scheme = ", "scheme = ", "[package] holds a key it does not know: scheme"),
        ]
        .iter()
        .enumerate()
        {
            refused(&format!("setting-{i}"), &full_with(from, to), want);
        }
        // `[install]` may not name the root helper either.
        refused(
            "install-rh",
            &format!("{GOOD}[install]\nroot_helper = false\n"),
            &format!("install.root_helper: {ROOT_HELPER_REFUSED}"),
        );
    }

    /// brand/k2's ids are today's, byte for byte: every bundle id, launchd
    /// label, keychain service and path the code spelled before they came
    /// from the brand. A change to the generator that moves one fails here.
    #[test]
    fn the_default_brand_gives_todays_ids() {
        let file = default_file();
        let b = load(&file, &file).expect("the default brand file loads");
        let ids = Ids::from_bundle(&b.fields.bundle_id);
        let s = |v: &[(&str, &str)]| -> Vec<(String, String)> {
            v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
        };
        assert_eq!(
            ids,
            Ids {
                app: "dev.k2.app".into(),
                prefix: "dev.k2".into(),
                helpers: s(&[
                    ("daemon", "dev.k2.app.daemon"),
                    ("screen", "dev.k2.app.screen"),
                    ("ptyd", "dev.k2.app.ptyd"),
                    ("export", "dev.k2.app.export"),
                    ("deckrender", "dev.k2.app.deckrender"),
                    ("scenerender", "dev.k2.app.scenerender"),
                    ("cli", "dev.k2.app.k5-cli"),
                ]),
                launchd: s(&[
                    ("daemon", "dev.k2.daemon"),
                    ("menubar", "dev.k2.menubar"),
                    ("heartbeat", "dev.k2.heartbeat"),
                    ("deskd", "dev.k2.deskd"),
                    ("claude-auth", "dev.k2.claude-auth"),
                ]),
                keychain: s(&[
                    ("vault", "dev.k2.vault"),
                    ("connect.account", "dev.k2.connect.account"),
                    ("connect.host-token", "dev.k2.connect.host-token"),
                    ("connect.host-password", "dev.k2.connect.host-password"),
                    ("voice.device", "dev.k2.voice.device"),
                ]),
                power_helper: "dev.k2.power-helper".into(),
                power_helper_path: "/Library/PrivilegedHelperTools/dev.k2.power-helper".into(),
                power_hold_state_path: "/var/run/dev.k2.power-helper.hold".into(),
                power_sudoers_path: "/etc/sudoers.d/dev-k2-power".into(),
            }
        );
        let out = render(&b);
        for line in [
            "    pub const APP: &str = \"dev.k2.app\";\n",
            "    pub const DAEMON: &str = \"dev.k2.app.daemon\";\n",
            "    pub const CLI: &str = \"dev.k2.app.k5-cli\";\n",
            "    pub const DAEMON_APP: &str = \"K2 Daemon.app\";\n",
            "    pub const SCREEN_APP: &str = \"K2 Screen.app\";\n",
            "    pub const LAUNCHD_CLAUDE_AUTH: &str = \"dev.k2.claude-auth\";\n",
            "    pub const KEYCHAIN_CONNECT_HOST_TOKEN: &str = \"dev.k2.connect.host-token\";\n",
            "    pub const URL_SCHEME: Option<&str> = None;\n",
            "    pub const WIN_RUN_VALUE: &str = \"K2 Daemon\";\n",
            "    pub const K2SO_LEGACY: bool = true;\n",
            "    pub const PORT_OFFSET: u16 = 0;\n",
            "    pub const ENV_PREFIX: &str = \"\";\n",
            "pub const CLI_NO_BASH: bool = false;\n",
            "    pub const UPDATE_FEED: Option<&str> = Some(\"https://github.com/Alakazam-211/K2/releases/latest/download/latest.json\");\n",
            "    pub const AUTO_UPDATE: bool = true;\n",
            "    pub const AGENT_HOOKS: bool = true;\n",
            "    pub const SYSTEM_HELPERS: bool = true;\n",
            "    pub const TAKEOVER: bool = true;\n",
            "    pub const PATH_LINKS: bool = true;\n",
            "    pub const HOME_DIR_NAME: &str = \".k2\";\n",
            "    pub const BINARY_PREFIX: &str = \"k2\";\n",
            "    pub const UNIT_PREFIX: &str = \"k2\";\n",
        ] {
            assert!(out.contains(line), "{line:?} in:\n{out}");
        }
    }

    /// The preview brand and the k5 brand never make one of k2's ids, and
    /// the preview never makes one of k5's: no label, keychain service,
    /// helper id or path is shared, so the three install side by side.
    /// K5 is a new app: brand/k5's own bundle id is dev.k5.app.
    #[test]
    fn other_brands_never_make_k2s_ids() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../brand");
        let read = |id: &str| {
            load(&root.join(id).join("brand.toml"), &default_file())
                .unwrap_or_else(|e| panic!("{e}"))
                .fields
        };
        let k2 = Ids::from_bundle(&read("k2").bundle_id);
        let preview_fields = read("k5-preview");
        let preview = Ids::from_bundle(&preview_fields.bundle_id);
        let k5_real = read("k5");
        let k5 = Ids::from_bundle(&k5_real.bundle_id);
        let shared = |a: &Ids, b: &Ids| -> Vec<String> {
            let theirs = b.all();
            a.all().into_iter().filter(|x| theirs.contains(x)).map(str::to_string).collect()
        };
        assert_eq!(shared(&preview, &k2), Vec::<String>::new(), "preview vs k2");
        assert_eq!(shared(&k5, &k2), Vec::<String>::new(), "k5 (dev.k5.app) vs k2");
        assert_eq!(shared(&preview, &k5), Vec::<String>::new(), "preview vs k5");
        // No label or service of one is a prefix of another's: a sweep
        // that matched by prefix would still not reach across.
        for (a, b) in [(&preview, &k2), (&k5, &k2), (&preview, &k5), (&k5, &preview)] {
            for x in a.launchd.iter().chain(&a.keychain).map(|(_, v)| v) {
                for y in b.launchd.iter().chain(&b.keychain).map(|(_, v)| v) {
                    assert!(!y.starts_with(&format!("{x}.")), "{y} starts with {x}.");
                }
            }
        }
        assert_eq!(preview_fields.bundle_id, "dev.k5.preview.app");
        // Each of our brands keeps its helper ids apart from its launchd
        // labels (the daemon helper's bundle id is never its job's label).
        for (name, ids) in [("k2", &k2), ("k5", &k5), ("k5-preview", &preview)] {
            for (_, label) in &ids.launchd {
                assert!(!ids.helpers.iter().any(|(_, h)| h == label), "{name}: {label} is a helper id and a launchd label");
            }
        }
        assert_eq!(
            preview.helpers.iter().find(|(p, _)| p == "daemon").map(|(_, id)| id.as_str()),
            Some("dev.k5.preview.app.daemon")
        );
        assert_eq!(
            preview.launchd.iter().find(|(p, _)| p == "daemon").map(|(_, id)| id.as_str()),
            Some("dev.k5.preview.daemon")
        );
        assert_ne!(preview_fields.home, read("k2").home);
        assert_ne!(preview_fields.home, ".k5", "the debut's takeover refuses an existing ~/.k5");
        assert_eq!(k5_real.bundle_id, "dev.k5.app", "K5 is a new app with its own bundle id");
        assert_eq!(k5.app, "dev.k5.app");
        assert_eq!(
            k5.helpers.iter().find(|(p, _)| p == "daemon").map(|(_, id)| id.as_str()),
            Some("dev.k5.app.daemon")
        );
    }

    /// K5's own feeds are never K2's: the app manifest, the daemon manifest
    /// and the downloads are K5's own, on dl.k5.dev, so a K2 app never reads
    /// a K5 manifest. Each keeps the release host's path shape (GitHub's,
    /// under /k5), so moving a feed is a change of host only.
    #[test]
    fn k5s_feeds_are_its_own_and_keep_the_release_paths() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../brand");
        let k5 = load(&root.join("k5/brand.toml"), &default_file())
            .unwrap_or_else(|e| panic!("{e}"))
            .fields;
        let k2 = default_fields();
        let app = |f: &Fields| f.update_feed.clone().expect("an update feed");
        for (what, mine, theirs) in [
            ("feeds.daemon", k5.daemon_feed.clone(), k2.daemon_feed.clone()),
            ("feeds.downloads", k5.downloads.clone(), k2.downloads.clone()),
            ("package.update_feed", app(&k5), app(&k2)),
        ] {
            assert_ne!(mine, theirs, "{what}: K5's is its own");
            let path = mine.strip_prefix("https://dl.k5.dev/k5").unwrap_or_else(|| panic!("{what} {mine} is on dl.k5.dev/k5"));
            let k2_path = theirs
                .strip_prefix("https://github.com/Alakazam-211/K2")
                .unwrap_or_else(|| panic!("{what} {theirs} is on K2's release repo"));
            assert_eq!(path, k2_path, "{what}: the same path, another host");
        }
    }

    /// brand/k5-preview: its own home, ids, scheme and ports; the bash
    /// hand-off, the updater, the hooks, the helpers and the takeover off.
    #[test]
    fn the_preview_brand_is_side_by_side() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../brand");
        let b = load(&root.join("k5-preview/brand.toml"), &default_file()).unwrap_or_else(|e| panic!("{e}"));
        let f = &b.fields;
        assert_eq!(b.id, "k5-preview");
        assert_eq!(f.home, ".k5-preview");
        assert_eq!(f.url_scheme.as_deref(), Some("k5preview"));
        assert_eq!(f.update_feed, None);
        assert!(b.no_bash);
        assert!(!f.agent_hooks && !f.system_helpers && !f.takeover && !f.path_links);
        assert!(f.port_offset > 0);
        assert_eq!(f.env_prefix.as_deref(), Some("K5P"), "its own names for what a session hands its programs");
        assert!(b.aliases.is_empty(), "an alias would take another brand's command");
        let k2 = default_fields();
        assert_ne!(b.cli_name, "k2");
        assert_ne!(b.cli_name, "k5");
        assert_ne!(f.home, k2.home);
    }

    #[test]
    fn domain_and_url_shapes() {
        for good in [
            "example.invalid",
            "a.b.example.invalid",
            "x-1.example.invalid",
            "k9.dev",
        ] {
            assert!(is_domain(good), "{good}");
        }
        for bad in [
            "",
            "example",
            "Example.invalid",
            "-a.example.invalid",
            "a-.example.invalid",
            "a..invalid",
            "a.invalid.",
            "a.in1",
            "a b.invalid",
            "\u{e9}.invalid",
        ] {
            assert!(!is_domain(bad), "{bad}");
        }
        for good in [
            "https://example.invalid",
            "https://example.invalid/",
            "https://a.example.invalid/x/y.json",
            "https://example.invalid/a?b=c",
        ] {
            assert!(is_https_url(good), "{good}");
        }
        for bad in [
            "http://example.invalid",
            "https://",
            "https://example",
            "https://example.invalid:443",
            "https://example.invalid/a b",
            "https://example.invalid/\"",
            "ftp://example.invalid",
            " https://example.invalid",
        ] {
            assert!(!is_https_url(bad), "{bad}");
        }
    }

    /// The key id reader agrees with the ids B9's readers checked for the
    /// default brand's update keys, and refuses what is not a key line.
    #[test]
    fn minisign_key_ids_are_read_as_minisign_prints_them() {
        let doc: toml::Table =
            toml::from_str(&std::fs::read_to_string(default_file()).expect("read")).expect("toml");
        let keys = doc["update"]["keys"].as_array().expect("update.keys");
        assert!(!keys.is_empty());
        for k in keys {
            let pubkey = k["pubkey"].as_str().expect("pubkey");
            let key_id = k["key_id"].as_str().expect("key_id");
            assert_eq!(minisign_key_id(pubkey).as_deref(), Some(key_id), "{pubkey}");
        }
        for bad in [
            "",
            "RWS",
            "RWS4JDzahH23JaLG/sJZ6ECPc58g2hi5jkdAVvOH/XPJXUPnFf/6A99",
            "!WS4JDzahH23JaLG/sJZ6ECPc58g2hi5jkdAVvOH/XPJXUPnFf/6A99m",
            "AAAAJDzahH23JaLG/sJZ6ECPc58g2hi5jkdAVvOH/XPJXUPnFf/6A99m",
        ] {
            assert_eq!(minisign_key_id(bad), None, "{bad}");
        }
    }

    /// `pub const NAME: &str = "...";` in a repo file, as written.
    fn rust_const(file: &str, name: &str) -> String {
        let text =
            std::fs::read_to_string(repo(file)).unwrap_or_else(|e| panic!("read {file}: {e}"));
        let head = format!("pub const {name}: &str = \"");
        let line = text
            .lines()
            .find(|l| l.starts_with(&head))
            .unwrap_or_else(|| panic!("no one-line {head}...\"; in {file}"));
        line[head.len()..]
            .strip_suffix("\";")
            .unwrap_or_else(|| panic!("{file}: {line}"))
            .to_string()
    }

    /// Drift: the default brand's phone app is the one the daemon's pair
    /// page and the approver name today (`<team>.<bundle id>`), and its
    /// push topic is the bundle id (an APNs topic is the app's bundle id).
    #[test]
    fn the_default_brands_phone_app_is_todays() {
        let f = default_fields();
        let app = format!("{}.{}", f.phone_team_id, f.phone_bundle_id);
        assert_eq!(
            rust_const("crates/k2-daemon/src/pair_page.rs", "COMPANION_APP_ID"),
            app
        );
        assert_eq!(
            rust_const("crates/k2-approve/src/attest.rs", "K2_PHONE_APP_ID"),
            app
        );
        assert_eq!(f.push_topic, f.phone_bundle_id);
    }

    /// The distributor template's example brand is a file this build uses.
    #[test]
    fn the_distributor_templates_brand_loads() {
        let b = load(
            &repo("templates/distributor/brand/brand.toml"),
            &default_file(),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let base = default_fields();
        for (what, mine, ours) in [
            ("names.company", &b.fields.company, &base.company),
            ("names.login", &b.fields.login, &base.login),
            ("zones.label", &b.fields.label_zone, &base.label_zone),
            ("zones.app", &b.fields.app_zone, &base.app_zone),
            ("links.site", &b.fields.site, &base.site),
            (
                "links.support_email",
                &b.fields.support_email,
                &base.support_email,
            ),
            (
                "links.contact_email",
                &b.fields.contact_email,
                &base.contact_email,
            ),
            ("links.repo", &b.fields.repo, &base.repo),
            ("feeds.daemon", &b.fields.daemon_feed, &base.daemon_feed),
        ] {
            assert_ne!(mine, ours, "the template sets its own {what}");
        }
    }

    /// `GOOD` with the line that sets `field` (`table.key`) taken out, or
    /// set to `value` (as TOML) when given.
    fn good_setting(field: &str, value: Option<&str>) -> String {
        let (table, key) = field.split_once('.').expect("table.key");
        let head = format!("{key} = ");
        let at = GOOD.find(&format!("[{table}]\n")).unwrap_or_else(|| panic!("GOOD has [{table}]"));
        let body = &GOOD[at..];
        let end = body[1..].find("\n[").map(|e| e + 2).unwrap_or(body.len());
        let in_table = &body[..end];
        let line = in_table
            .lines()
            .find(|l| l.starts_with(&head))
            .unwrap_or_else(|| panic!("GOOD sets {field}"));
        assert_eq!(
            in_table.lines().filter(|l| l.starts_with(&head)).count(),
            1,
            "GOOD has one {key} line in [{table}]"
        );
        let to = value.map(|v| format!("{key} = {v}\n")).unwrap_or_default();
        let line_at = at + in_table.find(&format!("{line}\n")).expect("the line");
        format!("{}{}{}", &GOOD[..line_at], to, &GOOD[line_at + line.len() + 1..])
    }

    /// `GOOD` with one whole `[table]` taken out.
    fn good_without(table: &str) -> String {
        let at = GOOD.find(&format!("[{table}]\n")).unwrap_or_else(|| panic!("GOOD has [{table}]"));
        let end = GOOD[at + 1..].find("\n[").map(|e| at + e + 2).unwrap_or(GOOD.len());
        format!("{}{}", &GOOD[..at], &GOOD[end..])
    }

    /// A brand that isn't ours leaves out none of the fields that name us
    /// or reach us: each one left out is refused, naming it. Left out, a
    /// partner's build would show our company, our sign-in name, our site
    /// or our support address, or take our updates.
    #[test]
    fn a_brand_not_ours_sets_each_field_that_names_us() {
        let t = TempBrand::new("not-ours-whole", Some(GOOD));
        let b = load(&t.file(), &default_file()).expect("GOOD sets every field it must");
        assert!(!b.ours, "a brand in the temp dir is not ours");
        for (i, field) in SETS_ITS_OWN.iter().enumerate() {
            refused(
                &format!("not-ours-missing-{i}"),
                &good_setting(field, None),
                &format!("{field} is missing: a brand that isn't ours sets its own (the default brand's would show ours)"),
            );
        }
        for (i, field) in SETS_ON_PURPOSE.iter().enumerate() {
            // [control] is all six or none: control.connect is left out
            // with its table (a table without it is refused for that).
            let text = if *field == "control.connect" { good_without("control") } else { good_setting(field, None) };
            refused(
                &format!("not-ours-unset-{i}"),
                &text,
                &format!("{field} is missing: a brand that isn't ours sets it on purpose (the default brand's is ours)"),
            );
        }
        // A whole table left out is named by its first field.
        let at = GOOD.find("[phone]\n").expect("GOOD has [phone]");
        refused(
            "not-ours-no-phone",
            &GOOD[..at],
            "phone.bundle_id is missing: a brand that isn't ours sets it on purpose",
        );
    }

    /// brand/xy (a partner's stand-in) sets its own bundle id and home, and
    /// is refused without either, naming the field.
    #[test]
    fn a_partner_brand_sets_its_own_bundle_id_and_home() {
        let xy_text = std::fs::read_to_string(repo("brand/xy/brand.toml")).expect("read brand/xy");
        let xy = load(&repo("brand/xy/brand.toml"), &default_file()).expect("brand/xy loads");
        let base = default_fields();
        assert_ne!(xy.fields.bundle_id, base.bundle_id);
        assert_ne!(xy.fields.home, base.home);
        for (field, line) in [
            ("package.bundle_id", format!("bundle_id = {:?}\n", xy.fields.bundle_id)),
            ("machine.home", format!("home = {:?}\n", xy.fields.home)),
        ] {
            assert_eq!(xy_text.matches(&line).count(), 1, "brand/xy spells {field} once");
            refused(
                &format!("xy-without-{field}"),
                &xy_text.replacen(&line, "", 1),
                &format!("{field} is missing: a brand that isn't ours sets its own"),
            );
        }
    }

    /// A brand that isn't ours may not set a field of SETS_ITS_OWN to the
    /// default brand's own value, nor carry one of its update keys. The
    /// fields of SETS_ON_PURPOSE may be ours when the brand writes them.
    #[test]
    fn a_brand_not_ours_may_not_take_our_values() {
        let text = std::fs::read_to_string(default_file()).expect("read brand/k2");
        let doc: toml::Table = toml::from_str(&text).expect("brand/k2 is TOML");
        let ours = |field: &str| -> String {
            let (table, key) = field.split_once('.').expect("table.key");
            doc[table][key]
                .as_str()
                .unwrap_or_else(|| panic!("brand/k2 spells {field}"))
                .to_string()
        };
        for (i, field) in SETS_ITS_OWN.iter().enumerate() {
            // Lists, below. Our app zone is refused by the password rule
            // first (xy_with_a_k2_dev_app_zone_is_refused).
            if ["update.keys", "zones.edge_keys", "zones.app"].contains(field) {
                continue;
            }
            let v = ours(field);
            assert!(!v.is_empty(), "brand/k2's {field} is a value of ours");
            // Our bundle id with a home of its own is refused for sharing
            // our ids (parse_fields) before this check: give it our home too.
            let text = good_setting(field, Some(&format!("{v:?}")));
            let text = if *field == "package.bundle_id" {
                text.replacen("home = \".ab\"", &format!("home = {:?}", ours("machine.home")), 1)
            } else {
                text
            };
            refused(
                &format!("not-ours-ours-{i}"),
                &text,
                &format!("{field} is the default brand's own value {v:?}: a brand that isn't ours sets its own"),
            );
        }
        let keys = doc["update"]["keys"]
            .as_array()
            .expect("brand/k2's update.keys");
        assert!(!keys.is_empty());
        for (i, k) in keys.iter().enumerate() {
            let (id, line) = (
                k["key_id"].as_str().expect("key_id"),
                k["pubkey"].as_str().expect("pubkey"),
            );
            refused(
                &format!("not-ours-key-{i}"),
                &good_setting(
                    "update.keys",
                    Some(&format!(
                        "[{{ role = \"primary\", key_id = \"{id}\", pubkey = \"{line}\" }}]"
                    )),
                ),
                &format!("update.keys holds the default brand's own update key {id}: a brand that isn't ours sets its own"),
            );
        }
        // "" is no link: not ours. GOOD's dashboard and feedback are "".
        assert!(GOOD.contains("dashboard = \"\"\n") && GOOD.contains("feedback = \"\"\n"));
        // The phone app and Postal may be ours, written on purpose.
        let mut text = good_setting("mail.postal", Some("true"));
        let phone_at = text.find("[phone]\n").expect("GOOD has [phone]");
        for key in ["bundle_id", "team_id", "push_topic"] {
            let line = text[phone_at..]
                .lines()
                .find(|l| l.starts_with(&format!("{key} = ")))
                .expect("GOOD sets the phone")
                .to_string();
            let (head, tail) = text.split_at(phone_at);
            text = format!(
                "{head}{}",
                tail.replacen(&line, &format!("{key} = {:?}", ours(&format!("phone.{key}"))), 1)
            );
        }
        let t = TempBrand::new("not-ours-our-phone", Some(&text));
        let f = load(&t.file(), &default_file())
            .expect("our phone app and Postal, written on purpose, load")
            .fields;
        let base = default_fields();
        assert_eq!(
            (
                &f.phone_bundle_id,
                &f.phone_team_id,
                &f.push_topic,
                f.postal
            ),
            (
                &base.phone_bundle_id,
                &base.phone_team_id,
                &base.push_topic,
                true
            )
        );
    }

    /// Ours is brand k2 or k5 in this repo's own brand/<id>. A copy of
    /// brand/k2 in a folder named k2 elsewhere is not ours: it is held to
    /// the rule of a brand that isn't ours, so it may not leave a field
    /// out, nor keep our values.
    #[test]
    fn a_copy_of_our_brand_elsewhere_is_not_ours() {
        let root = repo("");
        assert!(ours::is_ours("k2", &repo("brand/k2"), &root));
        assert!(ours::is_ours("k5", &repo("brand/k5"), &root));
        assert!(!ours::is_ours("xy", &repo("brand/xy"), &root));
        assert!(
            !ours::is_ours("k5", &repo("brand/k2"), &root),
            "the id and the folder agree"
        );
        let t = TempBrand::new("copy-k2", None);
        let dir = t.dir.join("brand").join("k2");
        std::fs::create_dir_all(&dir).expect("make the copy's folder");
        assert!(
            !ours::is_ours("k2", &dir, &root),
            "a folder named k2 outside the repo's brand/"
        );
        let text = std::fs::read_to_string(default_file()).expect("read brand/k2");
        let file = dir.join("brand.toml");
        let err_of = |text: &str| -> String {
            std::fs::write(&file, text).expect("write the copy");
            load(&file, &default_file()).expect_err("a copy of brand/k2 elsewhere is refused")
        };
        // The password rule is named first: our sign-in zone is ours.
        let err = err_of(&text);
        let app = default_fields().app_zone;
        assert!(
            err.contains(&format!("zones.app {app:?} is k2.dev or a name under it: a password is typed on the sign-in edge")),
            "{err}"
        );
        // With a sign-in zone of its own, our bundle id is named next.
        let err = err_of(&text.replacen(&format!("app = {app:?}"), "app = \"app.copy.example.invalid\"", 1));
        let bundle = default_fields().bundle_id;
        assert!(
            err.contains(&format!("package.bundle_id is the default brand's own value {bundle:?}: a brand that isn't ours sets its own")),
            "{err}"
        );
        let gap: String = text
            .lines()
            .filter(|l| !l.starts_with("login = "))
            .map(|l| format!("{l}\n"))
            .collect();
        assert_eq!(
            gap.lines().count() + 1,
            text.lines().count(),
            "brand/k2 has one login line"
        );
        let err = err_of(&gap);
        assert!(
            err.contains("names.login is missing: a brand that isn't ours sets its own (the default brand's would show ours)"),
            "{err}"
        );
    }

    /// Ours load unchanged and are ours; brand/xy is not ours and loads,
    /// with its own values for every field that names us.
    #[test]
    fn ours_load_as_ours_and_brand_xy_as_its_own() {
        let file = default_file();
        let k2 = load(&file, &file).expect("brand/k2 loads");
        assert!(k2.ours);
        assert!(render_names(&k2).contains("pub const IS_OURS: bool = true;\n"));
        let k5 = load(&repo("brand/k5/brand.toml"), &file).expect("brand/k5 loads");
        assert!(k5.ours);
        assert_eq!(
            k5.fields.company,
            default_fields().company,
            "brand/k5 keeps our names"
        );
        let xy = load(&repo("brand/xy/brand.toml"), &file).expect("brand/xy loads");
        assert!(!xy.ours);
        assert!(render_names(&xy).contains("pub const IS_OURS: bool = false;\n"));
        let base = default_fields();
        for (what, mine, ours) in [
            ("names.company", &xy.fields.company, &base.company),
            ("names.login", &xy.fields.login, &base.login),
            ("zones.label", &xy.fields.label_zone, &base.label_zone),
            ("zones.app", &xy.fields.app_zone, &base.app_zone),
            ("links.site", &xy.fields.site, &base.site),
            (
                "links.support_email",
                &xy.fields.support_email,
                &base.support_email,
            ),
            (
                "links.contact_email",
                &xy.fields.contact_email,
                &base.contact_email,
            ),
            ("links.repo", &xy.fields.repo, &base.repo),
            ("feeds.daemon", &xy.fields.daemon_feed, &base.daemon_feed),
            ("feeds.downloads", &xy.fields.downloads, &base.downloads),
        ] {
            assert_ne!(mine, ours, "brand/xy sets its own {what}");
        }
    }

    /// `[control]` is all six or none: a brand that sets one control
    /// endpoint sets them all (K2's ruling), so ours and a brand's are
    /// never mixed. Each one left out is named.
    #[test]
    fn a_partial_control_table_is_refused() {
        for (i, key) in CONTROL_KEYS.iter().enumerate() {
            let line = FULL
                .lines()
                .find(|l| l.starts_with(&format!("{key} = ")))
                .unwrap_or_else(|| panic!("FULL sets control.{key}"));
            refused(
                &format!("control-partial-{i}"),
                &full_with(&format!("{line}\n"), ""),
                &format!("[control] leaves out {key}: a brand that sets [control] sets all six"),
            );
        }
        refused(
            "control-empty",
            &format!("{}[control]\n", good_without("control")),
            "[control] leaves out relay, relay_list, connect, cert, push, web_api",
        );
    }

    /// brand/k5 (ours) has no [control]: it resolves to exactly our six
    /// control addresses, the ones `the_service_addresses_are_what_they_were`
    /// (k2-client's hosts module) spells out. Only ours may leave it out.
    #[test]
    fn a_brand_with_no_control_table_has_our_six_addresses() {
        let k5 = std::fs::read_to_string(repo("brand/k5/brand.toml")).expect("read brand/k5");
        let doc: toml::Table = toml::from_str(&k5).expect("brand/k5 is TOML");
        assert!(
            doc.get("control").is_none(),
            "brand/k5 leaves [control] out"
        );
        let f = load(&repo("brand/k5/brand.toml"), &default_file())
            .expect("brand/k5 loads")
            .fields;
        let hosts =
            std::fs::read_to_string(repo("crates/k2-client/src/hosts.rs")).expect("read hosts.rs");
        let spelled = |name: &str| -> String {
            let head = format!("assert_eq!({name}, \"");
            let line = hosts
                .lines()
                .map(str::trim)
                .find(|l| l.starts_with(&head))
                .unwrap_or_else(|| panic!("hosts.rs spells out {name}"));
            line[head.len()..]
                .strip_suffix("\");")
                .unwrap_or_else(|| panic!("{line}"))
                .to_string()
        };
        assert_eq!(
            [
                &f.relay,
                &f.relay_list,
                &f.connect,
                &f.cert,
                &f.push,
                &f.web_api
            ]
            .map(String::as_str),
            [
                spelled("RELAY_HOST"),
                spelled("RELAY_LIST_URL"),
                spelled("CONNECT_BASE"),
                spelled("CERT_BROKER_URL"),
                spelled("PUSH_GATEWAY_URL"),
                spelled("WEB_API_BASE"),
            ]
            .each_ref()
            .map(String::as_str)
        );
        let base = default_fields();
        assert_eq!(
            (
                &f.relay,
                &f.relay_list,
                &f.connect,
                &f.cert,
                &f.push,
                &f.web_api
            ),
            (
                &base.relay,
                &base.relay_list,
                &base.connect,
                &base.cert,
                &base.push,
                &base.web_api
            )
        );
    }
}
