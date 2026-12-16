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

use std::path::{Path, PathBuf};

#[path = "ours.rs"]
pub mod ours;

#[path = "brand_file_hosts.rs"]
pub mod hosts;
use hosts::{
    check_account_db_not_ours, check_app_zone, check_box_zones, check_claim_keys, check_control_whole, check_no_k2_dev,
    check_ours_hold_none, check_ours_label, get_account_db, get_claim_keys, get_edge_keys, get_nameservers, get_reserved,
    key_list_literal, render_zones, url_host, CONTROL_TABLE_KEYS,
};
#[cfg(test)]
use hosts::CONTROL_KEYS;

#[cfg(test)]
#[path = "brand_file_hosts_tests.rs"]
mod hosts_tests;

#[path = "brand_file_agent.rs"]
pub mod agent_file;
use agent_file::Agent;

#[path = "brand_file_look.rs"]
mod look_file;
#[path = "brand_file_tray.rs"]
pub mod tray_file;
#[path = "brand_file_takeover.rs"]
mod takeover;

#[path = "brand_file_mail.rs"]
mod mail_file;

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
    ("look", &["icons", "accent", "mark", "favicons"]),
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
    ("mail", &["system_from", "system_from_name", "postal", "postal_code"]),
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
    /// launch and move the home (C3, I3). Default off; only brand k5 (`takeover`).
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
    /// `mail.postal_code`: the brand's Postal code (brand_file_mail.rs). None: plain addresses.
    pub postal_code: Option<String>,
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

/// Remove redundant `.` components and collapse lexical `..` segments
/// where safe, without touching the filesystem.
fn clean_lexical(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !matches!(
                    out.components().next_back(),
                    Some(Component::RootDir | Component::Prefix(_))
                ) {
                    out.push(comp);
                }
            }
            other => out.push(other),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

/// Resolve `K2_BRAND_DIR` (relative or absolute) against the workspace
/// `root`. Relative paths, `./brand/k5/`, and absolute paths pointing
/// inside `root` (directly or through symlinks) all normalize to the same
/// `<root>/<rel>` path, while out-of-tree brand folders keep their path.
pub fn resolve_brand_dir(raw: Option<&std::ffi::OsStr>, root: &Path) -> PathBuf {
    let joined = match raw {
        Some(d) if !d.is_empty() => root.join(d),
        _ => root.join("brand").join("k2"),
    };
    let cleaned = clean_lexical(&joined);
    let clean_root = clean_lexical(root);
    if let Ok(rel) = cleaned.strip_prefix(&clean_root) {
        return clean_root.join(rel);
    }
    if let (Ok(canon_dir), Ok(canon_root)) = (cleaned.canonicalize(), clean_root.canonicalize()) {
        if let Ok(rel) = canon_dir.strip_prefix(&canon_root) {
            return clean_root.join(rel);
        }
    }
    cleaned
}

/// Express `path` relative to `manifest` (`CARGO_MANIFEST_DIR`) for
/// `cargo:rerun-if-changed=` whenever `path` lies inside `manifest` or the
/// workspace `root`, so Cargo fingerprints stay checkout-path-independent.
/// Paths outside `root` (such as out-of-tree partner brands) stay absolute.
pub fn rerun_if_changed_path(path: &Path, manifest: &Path, root: &Path) -> PathBuf {
    let cleaned = clean_lexical(path);
    let clean_manifest = clean_lexical(manifest);
    let clean_root = clean_lexical(root);
    if let Ok(rel) = cleaned.strip_prefix(&clean_manifest) {
        return rel.to_path_buf();
    }
    let under_root = cleaned
        .strip_prefix(&clean_root)
        .map(Path::to_path_buf)
        .ok()
        .or_else(|| {
            let c_path = cleaned.canonicalize().ok()?;
            let c_root = clean_root.canonicalize().ok()?;
            c_path.strip_prefix(&c_root).ok().map(Path::to_path_buf)
        });
    if let Some(rel_from_root) = under_root {
        if let Ok(manifest_from_root) = clean_manifest.strip_prefix(&clean_root) {
            let mut out = PathBuf::new();
            for comp in manifest_from_root.components() {
                if matches!(comp, std::path::Component::Normal(_)) {
                    out.push("..");
                }
            }
            out.push(rel_from_root);
            return out;
        }
    }
    cleaned
}

/// Write `bytes` to `path` only when the file does not already hold the
/// exact same bytes, avoiding unnecessary mtime bumps in `$OUT_DIR`.
/// Returns `Ok(true)` if the file was written, `Ok(false)` if unchanged.
pub fn write_if_changed(path: &Path, bytes: &[u8]) -> std::io::Result<bool> {
    if std::fs::read(path).ok().as_deref() == Some(bytes) {
        return Ok(false);
    }
    std::fs::write(path, bytes)?;
    Ok(true)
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
    check_ours_label(ours, &fields).and_then(|()| takeover::check(fields.takeover, ours, &id, &fields.home))?;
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
    let takeover = get_bool(doc, "install", "takeover")?.unwrap_or(false);
    let path_links = get_bool(doc, "install", "path_links")?.unwrap_or(true);
    let icons = get_str(doc, "look", "icons", check_rel_path)?;
    let accent = get_str(doc, "look", "accent", check_colour)?;
    look_file::check_web_look(doc)?;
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
    let mail = mail_file::get_mail(doc, product, base)?;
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
        system_from: mail.system_from,
        system_from_name: mail.system_from_name,
        postal: mail.postal,
        postal_code: mail.postal_code,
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
    pub const POSTAL: bool = {postal};{postal_code}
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
        postal_code = mail_file::render(f),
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
#[path = "brand_file_tests.rs"]
mod tests;
