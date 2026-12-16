//! The command's name in the CLI's printed text, rewritten for a brand.
//!
//! **Wording and pairs only.** The zone gate (scripts/garden/zone-gate.py)
//! leaves this file out, so it may spell our zones in the pairs it writes
//! (`zone_pairs`). No host, URL or address logic goes here under that
//! exemption: code that builds or checks a host lives in k2_core::hosts
//! (the Steward's condition, 12-05).
//!
//! The pages under `cli/text` and the `--schema` manifest spell the
//! command as the default brand does ([`SOURCE_NAME`]). A build of another
//! brand (`K2_BRAND_DIR`) prints its own name there instead: `build.rs`
//! runs [`rewrite`] over every page and over the manifest before it embeds
//! them. A default build embeds the files as they are.
//!
//! The rule is `scripts/garden/cli-name-flip.py`'s for printed text (a
//! `cli/text` page or a schema entry): a use of the name is rewritten only
//! where it reads as the command (a verb, a flag or a placeholder after
//! it, backticks around it, words such as `run` or `Usage:` before it, or
//! one of a few exact phrases, `COMMAND_PHRASES`).
//! A `[k2 ...]` stamp, a string that is exactly the name (a value) and any
//! other use stay as they are. `text.rs`'s tests hold this port to the
//! Python, file by file.
//!
//! The company, the sign-in service, the contact address and the source
//! repo are slots in the same text, `{company}`, `{login}`,
//! `{contact_email}` and `{repo}` ([`SLOTS`]): every build fills them with
//! its brand's `names.company`, `names.login`, `links.contact_email` and
//! `links.repo` ([`fill`]; `scripts/build-cli.sh` fills bash's with ours,
//! through `scripts/brand/page_slots.py`), after the rewrite, so a brand's
//! names are never read as the command. In the default brand the filled
//! text is the text as it was before the slots, byte for byte.
//!
//! Our product's names in the same text's prose follow the brand too
//! ([`rename_prose`], [`Prose`]): `K2` and `K5` become the brand's product,
//! `K2 Connect` its sign-in service, `Alakazam Labs` its company, and the
//! hosts under `k2.dev` its own zones and services, after the command's
//! rewrite and before the slots are filled. Names programs read (`.k2/`,
//! `K2_TOKEN`, `K2SO`, `X-K2-...`) stay. The default brand's text is never
//! touched. `scripts/brand/output-judges.py` judge f checks the result with
//! its own eyes.
//!
//! Shared through k2-brand (`k2_brand::brand_text`): k5-cli's `build.rs`
//! renames its pages and manifest with it when building, and k2-node its
//! own help and messages at run time ([`this_build`]), so a brand's
//! programs spell its names one way.

use std::collections::BTreeSet;
use std::path::Path;

/// The name the sources spell: the default brand's command
/// (`brand/k2/brand.toml`). It changes with the rename's switch, when the
/// sources are rewritten once.
pub const SOURCE_NAME: &str = "k2";

/// Words after the name that make it the command, beside the CLI's verbs
/// (the flip's `EXTRA_VERBS`).
const EXTRA_VERBS: &[&str] = &[
    "help",
    "version",
    "study",
    "update",
    "setup",
    "explain",
    "capabilities",
    "whoami",
    "cli",
    "command",
    "commands",
    "verb",
    "verbs",
];

/// Exact phrases where the name is the command though no other rule says
/// so: the text just before it and just after it (the flip's
/// `COMMAND_PHRASES`, the same rows; its reasons are there).
const COMMAND_PHRASES: &[(&str, &str)] = &[
    ("ran ", " from"),
    ("run ", " from a terminal"),
    ("", " asks for the confirm"),
    ("where ", " uses the owner's token"),
    ("No ", " hostdb"),
    ("without one, ", " prints a hint"),
    ("a ", " it runs refuses"),
    ("since ", " nouns are reserved"),
    ("Do not sudo ", " — that is not"),
    ("(", ": Python 3, for a command"),
    ("(", " keeps working)"),
];

/// Words that, with spaces after them, put the command after them (the
/// flip's `reads_as_command`, its fourth rule).
const LEADS: &[&str] = &[
    "Usage:", "usage:", "run", "Run", "try", "Try", "use", "Use", "via", "with", "the", "The",
    "see", "See", ":",
];

/// The first words of the CLI's commands, as the flip reads them from
/// `root`: every `"name": "<verb>` in a schema part, every label of the
/// router's arms, and [`EXTRA_VERBS`]. Reads `cli/src/*.sh`,
/// `cli/src/**/*.entries` and `cli/text/**/*.txt` under `root`.
pub fn verbs(root: &Path) -> Result<BTreeSet<String>, String> {
    let mut found: BTreeSet<String> = EXTRA_VERBS.iter().map(|w| w.to_string()).collect();
    let mut files = Vec::new();
    walk(&root.join("cli/src"), &[".sh", ".entries"], &mut files)?;
    walk(&root.join("cli/text"), &[".txt"], &mut files)?;
    for path in files {
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let base = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if base.ends_with(".entries") || base.starts_with("schema") {
            schema_names(&text, &mut found);
        }
        if base == "router.sh" {
            for line in text.split('\n') {
                router_labels(line, &mut found);
            }
        }
    }
    Ok(found)
}

/// Every file under `dir` whose name ends with one of `ends`. A folder
/// that is not there has none.
fn walk(dir: &Path, ends: &[&str], out: &mut Vec<std::path::PathBuf>) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| format!("read {}: {e}", dir.display()))?
        .map(|e| e.map(|e| e.path()))
        .collect::<Result<_, _>>()
        .map_err(|e| format!("read {}: {e}", dir.display()))?;
    entries.sort();
    for path in entries {
        if path.is_dir() {
            walk(&path, ends, out)?;
        } else if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| ends.iter().any(|e| n.ends_with(e)))
        {
            out.push(path);
        }
    }
    Ok(())
}

/// `"name":\s*"([a-z][a-z0-9-]*)`, every match.
fn schema_names(text: &str, found: &mut BTreeSet<String>) {
    const KEY: &str = "\"name\":";
    let mut from = 0;
    while let Some(at) = text[from..].find(KEY) {
        let rest = text[from + at + KEY.len()..].trim_start();
        from += at + KEY.len();
        if let Some(word) = rest.strip_prefix('"').and_then(lead_word) {
            found.insert(word.to_string());
        }
    }
}

/// `^\s+([a-z][a-z0-9-]*(?:\|[a-z][a-z0-9-]*)*)\)`: the words of one
/// router arm's label.
fn router_labels(line: &str, found: &mut BTreeSet<String>) {
    let rest = line.trim_start();
    if rest.len() == line.len() {
        return;
    }
    let mut words = Vec::new();
    let mut tail = rest;
    loop {
        let Some(word) = lead_word(tail) else { return };
        words.push(word);
        tail = &tail[word.len()..];
        match tail.chars().next() {
            Some('|') => tail = &tail[1..],
            Some(')') => break,
            _ => return,
        }
    }
    found.extend(words.into_iter().map(str::to_string));
}

/// `[a-z][a-z0-9-]*` at the start of `s`.
fn lead_word(s: &str) -> Option<&str> {
    let b = s.as_bytes();
    if !b.first().is_some_and(u8::is_ascii_lowercase) {
        return None;
    }
    let end = b
        .iter()
        .position(|c| !(c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-'))
        .unwrap_or(b.len());
    Some(&s[..end])
}

/// A word character as Python's `\w` reads one in a `str`.
fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `text` with every use of `from` that reads as the command spelled `to`.
/// Line by line (a name that ends a line reads the next line's start, the
/// flip's `wraps_to_command`); every other byte is kept.
pub fn rewrite(text: &str, from: &str, to: &str, known: &BTreeSet<String>) -> String {
    if from == to {
        return text.to_string();
    }
    let all: Vec<&str> = text.split('\n').collect();
    let lines: Vec<String> = all
        .iter()
        .enumerate()
        .map(|(n, line)| rewrite_line(line, all.get(n + 1).copied(), from, to, known))
        .collect();
    lines.join("\n")
}

fn rewrite_line(
    line: &str,
    next: Option<&str>,
    from: &str,
    to: &str,
    known: &BTreeSet<String>,
) -> String {
    let mut out = String::with_capacity(line.len());
    let mut last = 0;
    let mut i = 0;
    while let Some(at) = line[i..].find(from) {
        let start = i + at;
        let end = start + from.len();
        i = start + 1;
        while !line.is_char_boundary(i) {
            i += 1;
        }
        let before = &line[..start];
        let after = &line[end..];
        let b = before.chars().next_back();
        let a = after.chars().next();
        // The flip's WORD: (?<![\w./$~-])k2(?![\w.:/-])
        if b.is_some_and(|c| word_char(c) || "./$~-".contains(c))
            || a.is_some_and(|c| word_char(c) || ".:/-".contains(c))
        {
            continue;
        }
        if is_command(before, after, next, known) {
            out.push_str(&line[last..start]);
            out.push_str(to);
            last = end;
        }
        i = i.max(end);
    }
    out.push_str(&line[last..]);
    out
}

/// The flip's `classify` for printed text: `text` (true) or not.
fn is_command(before: &str, after: &str, next: Option<&str>, known: &BTreeSet<String>) -> bool {
    // A `[k2 ...]` or `[k2]` stamp.
    if before.ends_with('[') && (after.starts_with(']') || after.starts_with(' ')) {
        return false;
    }
    // A string that is exactly the name (with nothing on either side, the
    // whole line is that string).
    let b = before.chars().next_back();
    let a = after.chars().next();
    match (b, a) {
        (None, None) => return false,
        (Some(q @ ('\'' | '"')), Some(c)) if c == q => return false,
        _ => {}
    }
    reads_as_command(before, after, known)
        || in_command_phrase(before, after)
        || wraps_to_command(after, next, known)
}

/// The flip's `wraps_to_command`: the name ends its line (nothing but
/// spaces after it) and the next line, the rest of a wrapped sentence,
/// starts with one of the CLI's verbs, a flag or a placeholder.
fn wraps_to_command(after: &str, next: Option<&str>, known: &BTreeSet<String>) -> bool {
    let Some(next) = next else {
        return false;
    };
    if !after.trim().is_empty() {
        return false;
    }
    let tail = format!(" {}", next.trim_start());
    command_tail(&tail) || lead_word(&tail[1..]).is_some_and(|w| known.contains(w))
}

/// The flip's `COMMAND_TAIL` at the start of the text after the name: a
/// space, then a flag, a placeholder or an ellipsis.
fn command_tail(after: &str) -> bool {
    let Some(tail) = after.strip_prefix(' ') else {
        return false;
    };
    let flag = |s: &str| s.chars().next().is_some_and(|c| c.is_ascii_lowercase());
    tail.strip_prefix("--").is_some_and(flag)
        || tail.strip_prefix('-').is_some_and(flag)
        || tail.starts_with('<')
        || tail.starts_with('[')
        || tail.starts_with('\u{2026}')
        || tail.starts_with("...")
}

/// The flip's `in_command_phrase`.
fn in_command_phrase(before: &str, after: &str) -> bool {
    COMMAND_PHRASES
        .iter()
        .any(|(b, a)| before.ends_with(b) && after.starts_with(a))
}

/// The flip's `reads_as_command`.
fn reads_as_command(before: &str, after: &str, known: &BTreeSet<String>) -> bool {
    if command_tail(after) {
        return true;
    }
    if let Some(tail) = after.strip_prefix(' ') {
        if lead_word(tail).is_some_and(|w| known.contains(w)) {
            return true;
        }
    }
    if before.ends_with('`') && after.trim_start_matches('\\').starts_with('`') {
        return true;
    }
    lead_before(before) && command_end(after)
}

/// `(Usage:|...|:)\s+[`'"]?$` on the text before the name.
fn lead_before(before: &str) -> bool {
    let b = before.strip_suffix(['`', '\'', '"']).unwrap_or(before);
    let trimmed = b.trim_end();
    trimmed.len() < b.len() && LEADS.iter().any(|w| trimmed.ends_with(w))
}

/// `[`'"]?( CLI\b|[`'".,;)]|$)` at the start of the text after the name.
fn command_end(after: &str) -> bool {
    let Some(c) = after.chars().next() else {
        return true;
    };
    if "`'\".,;)".contains(c) {
        return true;
    }
    after
        .strip_prefix(" CLI")
        .is_some_and(|rest| !rest.chars().next().is_some_and(word_char))
}

/// The slot a page or a schema entry holds for the company's name
/// (`names.company`).
pub const COMPANY_SLOT: &str = "{company}";

/// The slot for the sign-in service's name (`names.login`).
pub const LOGIN_SLOT: &str = "{login}";

/// The slot for the address people write to when a server can't send
/// feedback (`links.contact_email`).
pub const CONTACT_EMAIL_SLOT: &str = "{contact_email}";

/// The slot for the source repo's page (`links.repo`).
pub const REPO_SLOT: &str = "{repo}";

/// The slot for where a release's files are (`feeds.downloads`:
/// `<this>/v<version>/<file>`), as the root helper's install line names
/// them: the same base the daemon's own line uses
/// (`k2_client::brand::RELEASE_DOWNLOAD_BASE`).
pub const DOWNLOADS_SLOT: &str = "{downloads}";

/// The k5 program's switch in `help advanced`: what follows "The native
/// `k2` program" on the `cli status` line, and the line under it
/// ([`Values::k5_cli_default`] picks the words).
pub const K5_CLI_HELP_SLOT: &str = "{k5_cli_help}";

/// The same as a sentence, in the `--schema` manifest's `cli status` entry.
pub const K5_CLI_SENTENCE_SLOT: &str = "{k5_cli_sentence}";

/// The k5 slots' words where the k5 program is off by default (brand k2:
/// "New k5 command (Beta)" in Advanced's Early features card): bash's own,
/// `cli/k2` is filled with them. `[help, sentence]`.
pub const K5_CLI_BETA_WORDS: [&str; 2] = [
    " (Beta): what it answers itself\n                                                \
     Off by default (Settings → General → Advanced → Early features); not on Windows yet",
    "The binary is in Beta: off by default; the owner turns it on in Settings → General → Advanced → Early features. Not on Windows yet.",
];

/// The k5 slots' words where it is the default (brand k5, 0.47.6): the old
/// shell script is the owner's fallback in Advanced. No `"` or `\\`, so the
/// sentence goes in a JSON string as it is.
pub const K5_CLI_DEFAULT_WORDS: [&str; 2] = [
    ": what it answers itself\n                                                \
     The default on macOS and Linux; the old shell script: Settings → General → Advanced → “Use the old k2 shell script”",
    "The binary is how the commands work on macOS and Linux; an owner who still needs the shell script turns on “Use the old k2 shell script” in Settings → General → Advanced. Not on Windows yet.",
];

/// `text` filled with the Beta words (bash's join, `cli/k2`) with the k5
/// program's switch said as a brand whose default it is (`default`) says
/// it; the text itself otherwise. A brand's copy of the shell goes through
/// it (`bridge::shell_for`; `scripts/brand/page_slots.py` `k5_words` for
/// `build-cli.sh --brand`).
pub fn k5_cli_words(text: &str, default: bool) -> String {
    if !default {
        return text.to_string();
    }
    let mut out = text.to_string();
    for (beta, own) in K5_CLI_BETA_WORDS.iter().zip(K5_CLI_DEFAULT_WORDS.iter()) {
        out = out.replace(beta, own);
    }
    out
}

/// Every slot, in the order [`fill`] fills them.
pub const SLOTS: [&str; 7] = [
    COMPANY_SLOT,
    LOGIN_SLOT,
    CONTACT_EMAIL_SLOT,
    REPO_SLOT,
    DOWNLOADS_SLOT,
    K5_CLI_HELP_SLOT,
    K5_CLI_SENTENCE_SLOT,
];

/// What a build fills the slots with: its brand's values.
#[derive(Clone, Copy, Debug)]
pub struct Values<'a> {
    /// For [`COMPANY_SLOT`].
    pub company: &'a str,
    /// For [`LOGIN_SLOT`].
    pub login: &'a str,
    /// For [`CONTACT_EMAIL_SLOT`].
    pub contact_email: &'a str,
    /// For [`REPO_SLOT`].
    pub repo: &'a str,
    /// For [`DOWNLOADS_SLOT`].
    pub downloads: &'a str,
    /// For the k5 slots ([`K5_CLI_HELP_SLOT`], [`K5_CLI_SENTENCE_SLOT`]):
    /// whether the k5 program is the default
    /// ([`K5_CLI_DEFAULT_WORDS`]) or a Beta, off by default
    /// ([`K5_CLI_BETA_WORDS`]). A build passes
    /// `k2_brand::bridge::K5_CLI_DEFAULT`.
    pub k5_cli_default: bool,
}

impl<'a> Values<'a> {
    /// Each slot of [`SLOTS`] with its value, in that order.
    fn pairs(&self) -> [(&'static str, &'a str); 7] {
        let k5 = if self.k5_cli_default { K5_CLI_DEFAULT_WORDS } else { K5_CLI_BETA_WORDS };
        [
            (COMPANY_SLOT, self.company),
            (LOGIN_SLOT, self.login),
            (CONTACT_EMAIL_SLOT, self.contact_email),
            (REPO_SLOT, self.repo),
            (DOWNLOADS_SLOT, self.downloads),
            (K5_CLI_HELP_SLOT, k5[0]),
            (K5_CLI_SENTENCE_SLOT, k5[1]),
        ]
    }
}

/// `text` with every slot of [`SLOTS`] spelled as `values` says. Every
/// other byte is kept.
pub fn fill(text: &str, values: &Values) -> String {
    let mut out = text.to_string();
    for (slot, value) in values.pairs() {
        out = out.replace(slot, value);
    }
    out
}

/// The product's name the sources spell in prose: the default brand's
/// `names.product`.
pub const SOURCE_PRODUCT: &str = "K2";

/// The server's own agent's name the sources spell: the default brand's
/// `agent.server_name`.
pub const SOURCE_AGENT: &str = "Kessel";

/// Its default handle the sources spell: `agent.server_handle`'s.
pub const SOURCE_AGENT_HANDLE: &str = "kessel";

/// Where the sources name the agent's default handle: the text before it
/// and after it. A brand with another handle says its own there; every
/// other `kessel` (the `kessel` template, `setup kessel`, `kesselFirstRun`)
/// is a name a program reads and stays.
const HANDLE_PHRASES: &[(&str, &str)] = &[("--handle ", " by default"), ("Default ", "; its folder")];

/// Where the sources use our agent's name only as an example of a name
/// (project names), and what a brand whose agent has another name says
/// there instead: a neutral word, so the example still reads as one.
const NAME_EXAMPLES: &[(&str, &str)] = &[
    ("(\"Kessel\" and \"kessel\"", "(\"Atlas\" and \"atlas\""),
    ("\"Kessel Perf\"", "\"Atlas Perf\""),
];

/// The zone the sources spell for boxes, the public site and our
/// services: the default brand's `zones.label`.
pub const SOURCE_ZONE: &str = "k2.dev";

/// The home folder's name the sources spell (`~/.k2`): the default
/// brand's `machine.home`.
pub const SOURCE_HOME: &str = ".k2";

/// The program's own file name the sources spell in a few places: the
/// binary every build ships, `k5` (a brand's is its command).
const SOURCE_PROGRAM: &str = "k5";

/// Where the sources spell [`SOURCE_PROGRAM`]: the text before it and
/// after it. A brand whose command is another says its own there.
const PROGRAM_PHRASES: &[(&str, &str)] = &[("(", ": Python 3, for a command")];

/// Where the sources use our product's name in an example path, and what a
/// brand with another product says there instead: a neutral word, so the
/// example still reads as one.
const PATH_EXAMPLES: &[(&str, &str)] = &[("~/DevProjects/K2", "~/DevProjects/myapp")];

/// The names a brand's build prints in prose where the sources spell ours
/// (`K2`, `K5`, `K2 Connect`, `K2 Web`, `Alakazam Labs`, and the hosts
/// under `k2.dev`). [`rename_prose`] reads them; [`Prose::is_source`] is
/// true for the default brand, whose text is never touched.
///
/// The home folder (`~/.k2`) is the brand's own (`machine.home`). A
/// workspace's `.k2` folder, file and program names, env vars and other
/// names a program reads are never prose: they keep their spelling in
/// every brand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prose {
    /// `names.product`, for `K2` and `K5`.
    pub product: String,
    /// `names.login`, for `K2 Connect`.
    pub login: String,
    /// `names.company`, for `Alakazam Labs`.
    pub company: String,
    /// Who runs the site and the shared services, for `K2 Web` (the team
    /// that runs k2.dev): `<product> Web` in our brands, the company in
    /// any other.
    pub web_team: String,
    /// `agent.server_name`, for `Kessel`, the server's own agent.
    pub agent: String,
    /// `agent.server_handle`, for its default handle (`--handle kessel`).
    pub agent_handle: String,
    /// `zones.label`: the zone a box's name is under, for `<x>.k2.dev`
    /// and a bare `k2.dev` that names the zone.
    pub zone: String,
    /// `zones.app`, for `app.k2.dev` (`<sub>.app.k2.dev`).
    pub app_zone: String,
    /// The host of `links.site`, for a bare `k2.dev` that names the site
    /// or its account service (`Sign in to k2.dev`, `the k2.dev account`).
    pub site: String,
    /// `links.dashboard` (else `links.site`), for `https://k2.dev/dashboard`.
    pub dashboard: String,
    /// The host of `control.web_api`, for `https://k2.dev/api/`.
    pub web_api: String,
    /// Our service hosts and what this brand names in their place:
    /// `relay.k2.dev`, `connect.k2.dev`, `cert.k2.dev`, `push.k2.dev`,
    /// `ns1.k2.dev`, `ns2.k2.dev` and `dl.k2.dev`.
    pub hosts: Vec<(String, String)>,
    /// `cli.name`, for the program's own file name `k5` where
    /// [`PROGRAM_PHRASES`] say the sources spell it.
    pub cli: String,
    /// `machine.home`, for the home folder `~/.k2`.
    pub home: String,
}

/// A program's own text in this build's names, at run time (k2-node's
/// help and messages): the command where it reads as one (followed by one
/// of `verbs`, [`rewrite`]), then our names in its prose
/// ([`rename_prose`]). In the default brand the text itself.
pub fn this_build(text: &str, verbs: &[&str]) -> String {
    let cli = k2_brand::CLI_NAME;
    let text = if cli == SOURCE_NAME {
        text.to_string()
    } else {
        let known: BTreeSet<String> = verbs.iter().map(|v| v.to_string()).collect();
        rewrite(text, SOURCE_NAME, cli, &known)
    };
    let prose = Prose::of_this_build();
    if prose.is_source() {
        text
    } else {
        rename_prose(&text, &prose)
    }
}

/// The host of a URL (`https://host/...` or a bare host), lowercase as
/// given: what [`Prose`] names a service by.
pub fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let end = rest.find(['/', ':', '?', '#']).unwrap_or(rest.len());
    &rest[..end]
}

impl Prose {
    /// The default brand's names: every rename is the text itself.
    pub fn source() -> Prose {
        Prose {
            product: SOURCE_PRODUCT.into(),
            login: "K2 Connect".into(),
            company: "Alakazam Labs".into(),
            web_team: "K2 Web".into(),
            agent: SOURCE_AGENT.into(),
            agent_handle: SOURCE_AGENT_HANDLE.into(),
            zone: SOURCE_ZONE.into(),
            app_zone: "app.k2.dev".into(),
            site: SOURCE_ZONE.into(),
            dashboard: "https://k2.dev/dashboard".into(),
            web_api: SOURCE_ZONE.into(),
            hosts: Self::service_hosts()
                .iter()
                .map(|h| (h.to_string(), h.to_string()))
                .collect(),
            cli: SOURCE_NAME.into(),
            home: SOURCE_HOME.into(),
        }
    }

    /// This build's names in prose, from the brand file (`k2-brand`: a
    /// build dependency of `build.rs`, a dev-dependency of the tests).
    /// The default brand's are the sources' own: the build fails if they
    /// drift, so its pages are never touched.
    pub fn of_this_build() -> Prose {
        let product = k2_brand::PRODUCT_NAME;
        let source = Prose::service_hosts();
        let ns = k2_brand::zones::NAMESERVERS;
        let to = [
            k2_brand::control::RELAY_HOST.to_string(),
            host_of(k2_brand::control::CONNECT).to_string(),
            host_of(k2_brand::control::CERT).to_string(),
            host_of(k2_brand::control::PUSH).to_string(),
            ns.first().map_or(source[4], |s| *s).to_string(),
            ns.get(1).map_or(source[5], |s| *s).to_string(),
            host_of(k2_brand::feeds::APP_UPDATES.unwrap_or(k2_brand::feeds::DOWNLOADS))
                .to_string(),
        ];
        let prose = Prose {
            product: product.to_string(),
            login: k2_brand::LOGIN_NAME.to_string(),
            company: k2_brand::names::COMPANY.to_string(),
            agent: k2_brand::agent::SERVER_NAME.to_string(),
            agent_handle: k2_brand::agent::SERVER_HANDLE.to_string(),
            web_team: if k2_brand::IS_OURS {
                format!("{product} Web")
            } else {
                k2_brand::names::COMPANY.to_string()
            },
            zone: k2_brand::zones::LABEL.to_string(),
            app_zone: k2_brand::zones::APP.to_string(),
            site: host_of(k2_brand::links::SITE).to_string(),
            dashboard: k2_brand::links::DASHBOARD
                .unwrap_or(k2_brand::links::SITE)
                .to_string(),
            web_api: host_of(k2_brand::control::WEB_API).to_string(),
            hosts: source
                .iter()
                .zip(to)
                .map(|(from, to)| (from.to_string(), to))
                .collect(),
            cli: k2_brand::CLI_NAME.to_string(),
            home: k2_brand::machine::HOME_DIR_NAME.to_string(),
        };
        // The default brand: ours, with the command the sources spell.
        if k2_brand::IS_OURS && k2_brand::CLI_NAME == SOURCE_NAME {
            assert!(
                prose.is_source(),
                "brand/k2's names are not the ones the CLI's pages spell: {prose:?} (crates/k5-cli/src/brand_text.rs, Prose::source)"
            );
        }
        prose
    }

    /// The service hosts the sources spell, in the order [`Prose::hosts`]
    /// holds them.
    pub fn service_hosts() -> [&'static str; 7] {
        [
            "relay.k2.dev",
            "connect.k2.dev",
            "cert.k2.dev",
            "push.k2.dev",
            "ns1.k2.dev",
            "ns2.k2.dev",
            "dl.k2.dev",
        ]
    }

    /// Whether this is the default brand's prose (nothing to rename).
    pub fn is_source(&self) -> bool {
        *self == Prose::source()
    }

    /// `to` with every backslash doubled: a name as it goes into a captured
    /// page, whose text is escaped (`\n`, `\c`, ...).
    fn escaped_for_captured(&self) -> Prose {
        let e = |s: &String| s.replace('\\', "\\\\");
        Prose {
            product: e(&self.product),
            login: e(&self.login),
            company: e(&self.company),
            web_team: e(&self.web_team),
            agent: e(&self.agent),
            agent_handle: e(&self.agent_handle),
            zone: e(&self.zone),
            app_zone: e(&self.app_zone),
            site: e(&self.site),
            dashboard: e(&self.dashboard),
            web_api: e(&self.web_api),
            hosts: self.hosts.iter().map(|(a, b)| (a.clone(), e(b))).collect(),
            cli: e(&self.cli),
            home: e(&self.home),
        }
    }

    /// The same, escaped for the JSON strings of the schema manifest.
    pub fn escaped_for_json(&self) -> Prose {
        let e = |s: &String| json_escaped(s);
        Prose {
            product: e(&self.product),
            login: e(&self.login),
            company: e(&self.company),
            web_team: e(&self.web_team),
            agent: e(&self.agent),
            agent_handle: e(&self.agent_handle),
            zone: e(&self.zone),
            app_zone: e(&self.app_zone),
            site: e(&self.site),
            dashboard: e(&self.dashboard),
            web_api: e(&self.web_api),
            hosts: self.hosts.iter().map(|(a, b)| (a.clone(), e(b))).collect(),
            cli: e(&self.cli),
            home: e(&self.home),
        }
    }
}

/// Exact phrases where a bare `k2.dev` is the site or its account service,
/// not the zone: the text just before it and just after it.
const SITE_PHRASES: &[(&str, &str)] = &[
    ("Sign in to ", ""),
    ("sign in to ", ""),
    ("", " account"),
    ("runs ", ""),
];

/// A character a host is made of (with the placeholders and wildcards the
/// pages write in one: `<box>`, `{x}`, `*`).
fn host_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-_.<>*{}".contains(c)
}

/// `text` with our names in prose spelled as `prose` says: hosts first
/// (`relay.k2.dev`, `<x>.k2.dev`, a bare `k2.dev`), then `K2 Connect`,
/// `K2 Web`, `Alakazam Labs`, and `K2` and `K5` as words. A name inside a
/// path, an identifier or another word (`.k2`, `K2_TOKEN`, `K2SO`,
/// `X-K2-Brand`, `/K2/`, `K2:MANAGED`) stays. Line by line; for the
/// default brand's prose the text itself.
pub fn rename_prose(text: &str, prose: &Prose) -> String {
    if prose.is_source() {
        return text.to_string();
    }
    let lines: Vec<String> = text
        .split('\n')
        .map(|line| rename_line(line, prose))
        .collect();
    lines.join("\n")
}

/// [`rename_prose`] for a captured page's escaped text: a `\n` or `\t`
/// escape ends a word as a newline or a tab would, and the names put in
/// have their backslashes escaped.
pub fn rename_prose_escaped(text: &str, prose: &Prose) -> String {
    if prose.is_source() {
        return text.to_string();
    }
    let prose = prose.escaped_for_captured();
    // Split at `\n` and `\t` escapes (an escaped backslash `\\` is kept
    // with its pair), rename each piece, and join them with their escapes.
    let mut out = String::with_capacity(text.len());
    let mut piece = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some(e @ ('n' | 't')) => {
                    out.push_str(&rename_prose(&piece, &prose));
                    piece.clear();
                    out.push('\\');
                    out.push(e);
                }
                Some(e) => {
                    piece.push('\\');
                    piece.push(e);
                }
                None => piece.push('\\'),
            }
        } else {
            piece.push(c);
        }
    }
    out.push_str(&rename_prose(&piece, &prose));
    out
}

/// The licence line every study page ends with. A brand's build says what
/// it is built on, as `skill_regen::licence_line` does in the agent files:
/// `<product> is built on K2, which is MIT-licensed open source` (the one
/// K2 that stays, a credit).
pub const LICENCE: &str = "K2 is MIT-licensed open source";

/// Stands in for the credited `K2` while the names are renamed: a
/// private-use character, never in our text and never a word character.
const CREDIT: char = '\u{E000}';

/// Where `K2` is the upstream's name, a fact the same in every brand: the
/// patched wry and the public repo the signer and the voice check live in.
/// The `K2` in each stays.
pub const CREDITS: &[&str] = &["K2's patched wry", "K2's public", "It is in K2's"];

fn rename_line(line: &str, prose: &Prose) -> String {
    let mut line = rename_hosts(&rename_home(line, prose), prose);
    if prose.cli != SOURCE_PROGRAM {
        for (before, after) in PROGRAM_PHRASES {
            let from = format!("{before}{SOURCE_PROGRAM}{after}");
            line = line.replace(&from, &format!("{before}{}{after}", prose.cli));
        }
    }
    if prose.product != SOURCE_PRODUCT {
        for (from, to) in PATH_EXAMPLES {
            line = line.replace(from, to);
        }
    }
    if prose.agent != SOURCE_AGENT {
        for (from, to) in NAME_EXAMPLES {
            line = line.replace(from, to);
        }
    }
    if prose.agent_handle != SOURCE_AGENT_HANDLE {
        for (before, after) in HANDLE_PHRASES {
            let from = format!("{before}{SOURCE_AGENT_HANDLE}{after}");
            line = line.replace(&from, &format!("{before}{}{after}", prose.agent_handle));
        }
    }
    let credit = CREDIT.to_string();
    let licence =
        format!("{SOURCE_PRODUCT} is built on {CREDIT}, which is MIT-licensed open source");
    line = line.replace(LICENCE, &licence);
    for phrase in CREDITS {
        if line.contains(phrase) {
            line = line.replace(phrase, &phrase.replace(SOURCE_PRODUCT, &credit));
        }
    }
    rename_names(&line, prose).replace(CREDIT, SOURCE_PRODUCT)
}

/// `line` with the home folder `~/.k2` spelled `~/<machine.home>`: where
/// it ends the folder's name (a `/`, a space, punctuation or the line's
/// end after it), never in a longer name (`~/.k2x`, `~/.k2.db`).
fn rename_home(line: &str, prose: &Prose) -> String {
    const FROM: &str = "~/.k2";
    if prose.home == SOURCE_HOME || !line.contains(FROM) {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len());
    let mut last = 0;
    let mut from = 0;
    while let Some(at) = line[from..].find(FROM) {
        let start = from + at;
        let end = start + FROM.len();
        from = end;
        let mut rest = line[end..].chars();
        let ends = match rest.next() {
            None => true,
            Some(c) if c.is_alphanumeric() || c == '_' || c == '-' => false,
            Some('.') => rest.next().is_none_or(|c| !c.is_alphanumeric()),
            _ => true,
        };
        if !ends {
            continue;
        }
        out.push_str(&line[last..start]);
        out.push_str("~/");
        out.push_str(&prose.home);
        last = end;
    }
    out.push_str(&line[last..]);
    out
}

fn rename_hosts(line: &str, prose: &Prose) -> String {
    let mut out = String::with_capacity(line.len());
    let mut last = 0;
    let mut from = 0;
    while let Some(at) = line[from..].find(SOURCE_ZONE) {
        let start = from + at;
        let end = start + SOURCE_ZONE.len();
        from = end;
        let before = &line[..start];
        let after = &line[end..];
        let b = before.chars().next_back();
        let a = after.chars().next();
        // `k2.dev` ends a name: no label character after it (a dot after
        // it is the end of a sentence or a rooted name).
        if a.is_some_and(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            || (a == Some('.')
                && after[1..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric()))
        {
            continue;
        }
        // Inside another word (`mk2.dev`) or an address (`@k2.dev`).
        if b.is_some_and(|c| c.is_ascii_alphanumeric() || "-_@".contains(c)) {
            continue;
        }
        let host_start = before
            .char_indices()
            .rev()
            .take_while(|(_, c)| host_char(*c))
            .last()
            .map_or(start, |(i, _)| i);
        let prefix = &line[host_start..start];
        let (from_at, to) = if b == Some('.') {
            let label_start = prefix[..prefix.len() - 1]
                .rfind(|c: char| !host_char(c) || c == '.')
                .map_or(0, |i| i + 1);
            let label = &prefix[label_start..prefix.len() - 1];
            let service = format!("{label}.{SOURCE_ZONE}");
            if let Some((_, to)) = prose
                .hosts
                .iter()
                .find(|(h, _)| *h == service && label_start == 0)
            {
                (host_start, to.clone())
            } else if label == "app" {
                (host_start + label_start, prose.app_zone.clone())
            } else {
                (start, prose.zone.clone())
            }
        } else if before.ends_with("https://") && after.starts_with("/dashboard") {
            let end_dash = end + "/dashboard".len();
            out.push_str(&line[last..start - "https://".len()]);
            out.push_str(&prose.dashboard);
            last = end_dash;
            from = end_dash;
            continue;
        } else if before.ends_with("https://") && after.starts_with("/api/") {
            (start, prose.web_api.clone())
        } else if SITE_PHRASES
            .iter()
            .any(|(b, a)| before.ends_with(b) && after.starts_with(a))
        {
            (start, prose.site.clone())
        } else {
            (start, prose.zone.clone())
        };
        out.push_str(&line[last..from_at]);
        out.push_str(&to);
        last = end;
    }
    out.push_str(&line[last..]);
    out
}

/// A character that, just before a name, makes it part of something else:
/// a word, a path, an address, an identifier or a header (`X-K2-...`).
fn joins_before(c: char) -> bool {
    c.is_alphanumeric() || "_$/.@-\\{".contains(c)
}

fn rename_names(line: &str, prose: &Prose) -> String {
    // The longer names first, each where it stands as words.
    let web = prose.web_team.as_str();
    let pairs: [(&str, &str); 6] = [
        ("K2 Connect", prose.login.as_str()),
        ("K2 Web", web),
        ("Alakazam Labs", prose.company.as_str()),
        ("K2", prose.product.as_str()),
        ("K5", prose.product.as_str()),
        (SOURCE_AGENT, prose.agent.as_str()),
    ];
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    let mut last = 0;
    'scan: while i < line.len() {
        if !line.is_char_boundary(i) {
            i += 1;
            continue;
        }
        for (name, to) in pairs {
            if !line[i..].starts_with(name) {
                continue;
            }
            let before = &line[..i];
            let after = &line[i + name.len()..];
            let b = before.chars().next_back();
            let mut rest = after.chars();
            let a = rest.next();
            let a2 = rest.next();
            let ends = match a {
                None => true,
                Some(c) if c.is_alphanumeric() || c == '_' => false,
                // `K2:MANAGED`, a marker; `K2: x` is prose.
                Some(':') => a2.is_none_or(|c| c == ' '),
                // `K2-WIN-AX41`, a name; `K2-hosted` is prose.
                Some('-') => a2.is_some_and(|c| c.is_ascii_lowercase()),
                Some('.') => a2.is_none_or(|c| !c.is_alphanumeric()),
                // `K2/OS versions` is prose; `K2/releases` a path.
                Some('/') => a2.is_some_and(|c| c.is_ascii_uppercase()),
                _ => true,
            };
            // `non-K2` is prose (a word, a hyphen); `X-K2-Brand` a name.
            let prose_hyphen = ["non-", "Non-"].iter().any(|w| {
                before
                    .strip_suffix(w)
                    .is_some_and(|p| !p.chars().next_back().is_some_and(word_char))
            });
            if ends && (prose_hyphen || !b.is_some_and(joins_before)) {
                out.push_str(&line[last..i]);
                out.push_str(to);
                i += name.len();
                last = i;
                continue 'scan;
            }
        }
        i += 1;
    }
    out.push_str(&line[last..]);
    out
}

/// `name` as it goes inside a JSON string: the schema manifest's slots
/// sit in its strings, and a brand's name may hold a quote or a
/// backslash (a name is one line, so no other escape is needed).
pub fn json_escaped(name: &str) -> String {
    name.replace('\\', "\\\\").replace('"', "\\\"")
}

/// The zone suffixes the shell's code spells as whole quoted strings
/// (`".k2.dev"`, `'.k5.dev'`, `".K2.DEV"`) and what the brand whose box
/// zone is `zone` spells there, as its k5 program resolves a host:
/// `transport::remote::zone_of` gives the box zone a host ends with
/// (`hosts::BOX_NAME_ZONE_SUFFIXES`: k2.dev and k5.dev in our brands),
/// else this build's (`hosts::ZONE_SUFFIX`), and a bare label is under
/// this build's. The shell writes this build's as `.k2.dev` and our
/// other as `.k5.dev`, so brand k5's copy swaps the two; a brand that
/// isn't ours has one zone, its own. Brand k2's: none.
pub fn zone_pairs(zone: &str) -> Vec<(String, String)> {
    let pairs: Vec<(&str, String)> = match zone {
        "k2.dev" => Vec::new(),
        "k5.dev" => vec![(".k2.dev", ".k5.dev".into()), (".k5.dev", ".k2.dev".into())],
        z => vec![(".k2.dev", format!(".{z}")), (".k5.dev", format!(".{z}"))],
    };
    let mut out = Vec::new();
    for (from, to) in pairs {
        out.push((from.to_string(), to.clone()));
        out.push((from.to_uppercase(), to.to_uppercase()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACME: Values<'static> = Values {
        company: "Acme",
        login: "Acme ID",
        contact_email: "hello@acme.example",
        repo: "https://acme.example/source",
        downloads: "https://dl.acme.example/download",
        k5_cli_default: false,
    };

    /// A program's run-time text (k2-node's): in our default brand the text
    /// itself, byte for byte.
    #[test]
    fn this_build_is_the_text_itself_in_the_default_brand() {
        if !(k2_brand::IS_OURS && k2_brand::CLI_NAME == SOURCE_NAME) {
            return;
        }
        let text = "k2-node — K2 compute node runtime\n  run `k2 compute node add`; own K2, also over K2 Connect; acme.k2.dev\n";
        assert_eq!(this_build(text, &["compute"]), text);
    }

    #[test]
    fn the_slots_are_filled_and_nothing_else_moves() {
        assert_eq!(
            fill("Tell {company}; {login} ({login}).", &ACME),
            "Tell Acme; Acme ID (Acme ID)."
        );
        assert_eq!(
            fill(
                "email {contact_email}; curl {repo}/releases/x.sh ({repo})",
                &ACME
            ),
            "email hello@acme.example; curl https://acme.example/source/releases/x.sh (https://acme.example/source)"
        );
        assert_eq!(
            fill("curl {downloads}/v<version>/install-root-helper.sh", &ACME),
            "curl https://dl.acme.example/download/v<version>/install-root-helper.sh"
        );
        let other = "{cli} {product} {Company} {company {contact} {repos} {Repo} {download}";
        assert_eq!(fill(other, &ACME), other);
        let filled = fill(&SLOTS.join(" "), &ACME);
        assert!(SLOTS.iter().all(|s| !filled.contains(s)), "{filled}");
        assert_eq!(json_escaped(r#"Say "hi" \ bye"#), r#"Say \"hi\" \\ bye"#);
        assert_eq!(json_escaped("Globex Corporation"), "Globex Corporation");
    }

    /// The k5 slots: the Beta words where the k5 program is off by default,
    /// the default's where it is on; a brand's copy of bash, filled with the
    /// Beta words, says the default's after `k5_cli_words`; the sentence
    /// needs no JSON escape (the manifest fills it as it is).
    #[test]
    fn the_k5_slots_follow_the_k5_program_s_default() {
        let page = "  cli status [--json]                           The native `k2` program{k5_cli_help}\n";
        let beta = fill(page, &ACME);
        assert_eq!(
            beta,
            "  cli status [--json]                           The native `k2` program (Beta): what it answers itself\n                                                Off by default (Settings → General → Advanced → Early features); not on Windows yet\n"
        );
        let own = fill(page, &Values { k5_cli_default: true, ..ACME });
        assert!(own.contains("program: what it answers itself\n"), "{own}");
        assert!(own.contains("“Use the old k2 shell script”"), "{own}");
        assert!(!own.to_lowercase().contains("beta") && !own.contains("Early features"), "{own}");
        assert_eq!(k5_cli_words(&beta, true), own);
        assert_eq!(k5_cli_words(&beta, false), beta);
        let sentence = "{k5_cli_sentence}";
        assert_eq!(k5_cli_words(&fill(sentence, &ACME), true), fill(sentence, &Values { k5_cli_default: true, ..ACME }));
        assert_eq!(json_escaped(K5_CLI_BETA_WORDS[1]), K5_CLI_BETA_WORDS[1]);
        assert_eq!(json_escaped(K5_CLI_DEFAULT_WORDS[1]), K5_CLI_DEFAULT_WORDS[1]);
    }

    fn known() -> BTreeSet<String> {
        ["msg", "agent", "help"]
            .iter()
            .map(|w| w.to_string())
            .collect()
    }

    fn xy(line: &str) -> String {
        rewrite(line, "k2", "xy", &known())
    }

    #[test]
    fn a_use_that_reads_as_the_command_is_rewritten() {
        for (line, want) in [
            ("Run k2 msg k2 hi", "Run xy msg k2 hi"),
            ("  k2 agent list", "  xy agent list"),
            ("k2 --help", "xy --help"),
            ("k2 -h", "xy -h"),
            ("k2 <noun>", "xy <noun>"),
            ("k2 [--json]", "xy [--json]"),
            ("k2 \u{2026}", "xy \u{2026}"),
            ("k2 ...", "xy ..."),
            ("type `k2` here", "type `xy` here"),
            ("run k2,", "run xy,"),
            ("Usage: k2", "Usage: xy"),
            ("try 'k2 msg'", "try 'xy msg'"),
            ("the k2 CLI", "the xy CLI"),
            ("k2 msg and k2 agent", "xy msg and xy agent"),
            (
                "or where you ran k2 from inside it",
                "or where you ran xy from inside it",
            ),
            (
                "or run k2 from a terminal outside K2.",
                "or run xy from a terminal outside K2.",
            ),
            (
                "  terminal), k2 asks for the confirm.",
                "  terminal), xy asks for the confirm.",
            ),
            (
                "where k2 uses the owner's token;",
                "where xy uses the owner's token;",
            ),
            ("No k2 hostdb.", "No xy hostdb."),
            (
                "Over ~600 characters without one, k2 prints a hint",
                "Over ~600 characters without one, xy prints a hint",
            ),
            (
                "and a k2 it runs refuses (exit 3)",
                "and a xy it runs refuses (exit 3)",
            ),
            (
                "since k2 nouns are reserved):",
                "since xy nouns are reserved):",
            ),
            (
                "Do not sudo k2 \u{2014} that is not an owner passport.",
                "Do not sudo xy \u{2014} that is not an owner passport.",
            ),
        ] {
            assert_eq!(xy(line), want, "{line:?}");
        }
    }

    /// A name that ends a wrapped line is the command when the next line
    /// starts with a verb, a flag or a placeholder (the flip's
    /// `wraps_to_command`); the next line is never rewritten for it.
    #[test]
    fn a_name_that_ends_a_wrapped_line_reads_the_next_line() {
        for (text, want) in [
            (
                "records, then k2\n    msg the owner.",
                "records, then xy\n    msg the owner.",
            ),
            (
                "key (k2\nagent list shows it",
                "key (xy\nagent list shows it",
            ),
            (
                "key (k2  \n  help msg)",
                "key (xy  \n  help msg)",
            ),
            ("and k2\n--help", "and xy\n--help"),
            ("or k2\n<noun>", "or xy\n<noun>"),
        ] {
            assert_eq!(xy(text), want, "{text:?}");
        }
        for text in [
            "mail host \u{2014} k2\n  box: K2's issuer",
            "a k2\n\nmsg",
            "ends at k2",
            "k2 x\nmsg",
            "a k2\nMsg",
        ] {
            assert_eq!(xy(text), text, "{text:?}");
        }
    }

    #[test]
    fn every_other_use_stays() {
        for line in [
            "[k2 note] x",
            "[k2]",
            "\"k2\"",
            "'k2'",
            "see 'k2'",
            "run k2.",
            "k2",
            "--mode <off|custom|manager|k2>",
            "default k2; standalone",
            "~/.k2/x",
            "cli/k2",
            "k2-daemon",
            "k2so",
            "$k2",
            "k2.dev",
            "k2: x",
            "k2 nope",
            "the k2 CLIs",
            "K2 msg",
            // Values a program reads, in every brand: the widget API's
            // object and firewall's --managed-by k2.
            "            k2 object's helpers.",
            "  k2     K2 applies it at your provider's firewall",
            "  auto   k2 once an apply was recorded, else owner",
            "ran k2.",
            "No k2",
        ] {
            assert_eq!(xy(line), line, "{line:?}");
        }
    }

    #[test]
    fn the_same_name_is_the_text_itself() {
        let text = "Run k2 msg\nk2 agent\n";
        assert_eq!(rewrite(text, "k2", "k2", &known()), text);
        assert_eq!(xy(text), "Run xy msg\nxy agent\n");
    }

    /// The xy brand's names (brand/xy), as a build of it reads them.
    fn globex() -> Prose {
        let mut hosts: Vec<(String, String)> = Prose::service_hosts()
            .iter()
            .map(|h| (h.to_string(), h.replace("k2.dev", "k5.dev")))
            .collect();
        hosts[6].1 = "updates.example.invalid".into();
        Prose {
            product: "Globex Desk".into(),
            login: "Globex Account".into(),
            company: "Globex Corporation".into(),
            web_team: "Globex Corporation".into(),
            agent: "Server Assistant".into(),
            agent_handle: "assistant".into(),
            zone: "box.desk.example.invalid".into(),
            app_zone: "app.desk.example.invalid".into(),
            site: "desk.example.invalid".into(),
            dashboard: "https://desk.example.invalid".into(),
            web_api: "k5.dev".into(),
            hosts,
            cli: "xy".into(),
            home: ".globex-desk".into(),
        }
    }

    #[test]
    fn our_names_in_prose_become_the_brands() {
        let g = globex();
        for (line, want) in [
            ("K2 CLI — workspace orchestration for AI agents", "Globex Desk CLI — workspace orchestration for AI agents"),
            ("a folder K2 manages.", "a folder Globex Desk manages."),
            (
                "K2 is MIT-licensed open source. To change this box",
                "Globex Desk is built on K2, which is MIT-licensed open source. To change this box",
            ),
            ("K2's own agent; K2-hosted (K2).", "Globex Desk's own agent; Globex Desk-hosted (Globex Desk)."),
            ("Sign in with K2 Connect, ask K2 Web", "Sign in with Globex Account, ask Globex Corporation"),
            ("Alakazam Labs reads it. K2: yes", "Globex Corporation reads it. Globex Desk: yes"),
            ("the K5 Space", "the Globex Desk Space"),
            ("Meet Kessel, the agent that runs K2", "Meet Server Assistant, the agent that runs Globex Desk"),
            ("It joins Kessel's Focus Group", "It joins Server Assistant's Focus Group"),
            (
                "--name Kessel and --handle kessel by default (its folder",
                "--name Server Assistant and --handle assistant by default (its folder",
            ),
            (
                "\"Default kessel; its folder is <hire root>/<handle>.\"",
                "\"Default assistant; its folder is <hire root>/<handle>.\"",
            ),
            ("k2 setup kessel --handle h", "k2 setup kessel --handle h"),
            ("(\"Kessel\" and \"kessel\" collide)", "(\"Atlas\" and \"atlas\" collide)"),
            ("  k2 project create \"Kessel Perf\"", "  k2 project create \"Atlas Perf\""),
            ("the client and the K2/OS versions", "the client and the Globex Desk/OS versions"),
            ("K2's patched wry, in K2's public", "K2's patched wry, in K2's public"),
            ("checks. It is in K2's", "checks. It is in K2's"),
            ("relay.k2.dev, connect.k2.dev and ns2.k2.dev", "relay.k5.dev, connect.k5.dev and ns2.k5.dev"),
            ("dl.k2.dev", "updates.example.invalid"),
            ("<app>.<box>.k2.dev and *.k2.dev.", "<app>.<box>.box.desk.example.invalid and *.box.desk.example.invalid."),
            ("x.relay.k2.dev", "x.relay.box.desk.example.invalid"),
            ("`<sub>.app.k2.dev`", "`<sub>.app.desk.example.invalid`"),
            ("point at k2.dev yet", "point at box.desk.example.invalid yet"),
            ("Sign in to k2.dev (email)", "Sign in to desk.example.invalid (email)"),
            ("the k2.dev account server", "the desk.example.invalid account server"),
            ("the team that runs k2.dev:", "the team that runs desk.example.invalid:"),
            ("on https://k2.dev/dashboard", "on https://desk.example.invalid"),
            ("https://k2.dev/api/ops/fleet", "https://k5.dev/api/ops/fleet"),
            (
                "in ~/.k2/cache/sew, (~/.k2) and ~/.k2. Or ~/.k2",
                "in ~/.globex-desk/cache/sew, (~/.globex-desk) and ~/.globex-desk. Or ~/.globex-desk",
            ),
            ("it doesn't stop non-K2 load", "it doesn't stop non-Globex Desk load"),
            (
                "(k5: Python 3, for a command it hands to the shell CLI).",
                "(xy: Python 3, for a command it hands to the shell CLI).",
            ),
            (
                "--workspace ~/DevProjects/K2 --pass-stdin",
                "--workspace ~/DevProjects/myapp --pass-stdin",
            ),
        ] {
            assert_eq!(rename_prose(line, &g), want, "{line:?}");
        }
    }

    #[test]
    fn names_a_program_reads_stay() {
        let g = globex();
        for line in [
            "K2_TOKEN and $K2_HOME",
            "~/.k2x/y, ~/.k2.db, ~/.k2-x and .k2/skills",
            "/home/k2/.k2/tunnel.json and $HOME/x",
            "Xnon-K2 and anon-K2",
            "(k5: Python 2) and k5 alone",
            "K2SO",
            "X-K2-Brand",
            "github.com/Alakazam-211/K2/releases",
            "the K2:MANAGED block",
            "K2-WIN-AX41",
            "MK2 and K2x",
            "k2 msg",
            "mk2.dev and me@k2.dev and k2.devices",
            "{login} and {company}",
            "kessel-welcome and --handle kessel and kesselFirstRun",
        ] {
            assert_eq!(rename_prose(line, &g), line, "{line:?}");
        }
    }

    #[test]
    fn the_default_brand_is_the_text_itself() {
        let text = "K2 on relay.k2.dev; Sign in to k2.dev; K2 Web; K5.";
        assert!(Prose::source().is_source());
        assert_eq!(rename_prose(text, &Prose::source()), text);
        assert_eq!(rename_prose_escaped(text, &Prose::source()), text);
    }

    #[test]
    fn a_captured_page_ends_words_at_its_escapes() {
        let mut g = globex();
        assert_eq!(
            rename_prose_escaped("x\\nK2 runs\\tK2's\\\\nK2 \\pK2", &g),
            "x\\nGlobex Desk runs\\tGlobex Desk's\\\\nK2 \\pK2"
        );
        g.product = "A\\B".into();
        assert_eq!(rename_prose_escaped("K2.", &g), "A\\\\B.");
        assert_eq!(g.escaped_for_json().product, "A\\\\B");
        assert_eq!(host_of("https://cert.k5.dev/cert"), "cert.k5.dev");
        assert_eq!(host_of("relay.k5.dev"), "relay.k5.dev");
    }

    #[test]
    fn the_verbs_come_from_the_schema_parts_and_the_router() {
        let mut found = BTreeSet::new();
        schema_names(
            "{\"name\": \"mail send\"},\n{\"name\":\n \"agent\"}, \"name\": \"Nope\"",
            &mut found,
        );
        router_labels("    msg|send)", &mut found);
        router_labels("msg2)", &mut found);
        router_labels("    *)", &mut found);
        router_labels("    a|B)", &mut found);
        let want: BTreeSet<String> = ["mail", "agent", "msg", "send"]
            .iter()
            .map(|w| w.to_string())
            .collect();
        assert_eq!(found, want);
    }
}
