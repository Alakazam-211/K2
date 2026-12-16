//! The k5 command line in Rust, built piece by piece.
//!
//! It replaces the shell CLI (`cli/k2`, built from `cli/src`) one family of
//! verbs at a time; a verb it does not handle goes on to the shell script.
//! So it must resolve names, settings and paths exactly as the shell does.
//!
//! It is not std-only: it depends on `k2-client`, which holds the one
//! registry of setting names (`env_names`), the product's names (`brand`)
//! and the K2 home's paths (`paths`). This crate reads them there and
//! keeps no copy.
//!
//! So far it holds:
//!
//! - [`out::json`]: a JSON reader and printer whose output is byte for byte
//!   what Python 3 prints for `json.dumps(json.loads(text), **options)`. The
//!   shell CLI pipes the daemon's JSON through Python before printing it, so
//!   the Rust CLI must print the same bytes.
//! - [`transport::encode`]: the query string escaping the shell CLI gets from
//!   Python's `urllib.parse.quote(value, safe='')`.
//! - [`transport`]: the HTTP client that sends the daemon what the shell
//!   CLI's curl sends for the same call, over loopback TCP and the cell
//!   socket, with its tries, time limits and permission note, and the one
//!   line when the server's version is not the binary's
//!   ([`transport::skew`]).
//! - [`daemon`]: where the daemon is and the credential the binary's own
//!   requests use, by the shell CLI's settings.
//! - [`dashdash`]: a bare `--` as the shell reads it: which verbs take
//!   one, the refusal for the others, and the help scans that stop at it.
//! - [`called_as`]: the name the command was called by (its own, or one
//!   of the brand's aliases and its mode), and the variables the front
//!   hands the shell when a verb falls through.
//! - [`home`]: the K2 home and a workspace's private folder, by k2-client's
//!   rules.
//! - [`route`]: the route table, one row per arm of the shell router's
//!   top-level `case`: who answers each command (the binary, its
//!   `--schema` entry, or the shell CLI).
//! - [`front`]: what the binary (`src/main.rs`, `k5-cli`) does with a
//!   command line, by the route table: `--version`, `--version --check`
//!   ([`check`]), `cli status` ([`cli_status`]) and the families in
//!   [`families`] here, everything else to the shell CLI.
//! - [`families`]: the command families the binary answers itself, as the
//!   shell CLI does: `whoami`, `done`, `respond`, `read`, `activity` and
//!   the read forms of `inbox`, `sessions`, `connections` and `feedback`
//!   so far.
//! - [`prelude`]: what the shell CLI does around such a verb: its first
//!   line, its two gates, an `id` tool's passport checks and its EXIT
//!   trap's lines.
//! - [`confirm`]: the vault socket and the confirm token a person gives
//!   for a step (`_vault_confirm_token` and its helpers), shared by the
//!   families that ask for one.
//! - [`prompt`]: questions to a person and secrets from stdin, no-echo
//!   reads included, as the shell's `read -r`, `read -rs` and `$(cat)`.
//! - [`fallthrough`]: handing a verb to the shell CLI, byte for byte, from
//!   the copy of `cli/k2` packed into the binary ([`embedded`]); a build
//!   with no shell CLI carries none and refuses (exit 70).
//! - [`passport`]: the passport rule the front applies before a verb
//!   falls through. It only counts for now.
//! - [`port`]: the shell's port check, before any command runs: a port
//!   setting or saved port outside 1 to 65535 stops it (exit 2).
//! - [`trace`]: opt-in timing of the front's phases on stderr
//!   (`K5_CLI_TRACE_TIMING`).
//! - [`text`]: the study and help pages, embedded from `cli/text`, and the
//!   help forms the binary may answer; [`pages`]: which command line is
//!   which page, and whether the shell's environment ([`offline`]) lets
//!   the binary print it.
//! - [`cards`]: whether permission cards are on for this caller, asked
//!   as the shell asks before a page that depends on them.
//! - [`pylocale`]: how the shell's Python reads and writes, by the
//!   locale and its own settings.
//! - [`feedback_optin`]: whether send-feedback is hidden from this
//!   caller while agents may not report, asked as the shell asks before
//!   the daily tier of the help and send-feedback's study page.
//! - [`admin_agents`]: whether the K5 Admin Agent's server switch reads
//!   on, asked as the shell asks before the study list and usage.
//! - [`tools`]: the shell's tool table, which catalog tool a command line
//!   is and whether it needs the session's own passport.
//! - [`python`]: whether the shell has a Python 3 to run, and whether a
//!   native command runs without one.
//! - [`retired`]: the shell's table of retired verbs, for the line a
//!   retired verb gets and the deprecated tier of the help.
//! - [`sysrand`]: the system's random bytes (`/dev/urandom` on Unix, the
//!   system's generator on Windows).

pub mod admin_agents;
pub mod airgap;
pub mod control_hosts;
pub mod brand_check;
pub mod bytes;
pub mod called_as;
pub mod cards;
pub mod check;
pub mod cli_status;
pub mod codex_gate;
pub mod confirm;
pub mod daemon;
pub mod dashdash;
pub mod embedded;
pub mod exit;
pub mod fallthrough;
pub mod families;
pub mod feedback_optin;
pub mod front;
pub mod front_gate;
pub mod home;
pub mod notice;
pub mod offline;
pub mod out;
pub mod pages;
pub mod passport;
pub mod port;
pub mod prelude;
pub mod prompt;
pub mod pylocale;
pub mod python;
pub mod retired;
pub mod route;
pub mod shellpath;
pub mod sleep;
pub mod spec;
pub mod study_parts;
pub mod sysrand;
pub mod text;
pub mod tools;
pub mod trace;
pub mod transport;

/// The tests' view of the shell CLI in this brand: since 0.47.0 the copy
/// every brand but k2 ships says the brand's words (`K2` its product, `k2`
/// its command, `K2 Connect` its sign-in's name:
/// `k2_brand::bridge::shell_words_login`), so a test that holds a line of
/// the binary to the shell's holds it to the line as this brand's copy
/// says it. Brand k2's: the text itself.
#[cfg(test)]
pub(crate) mod shell_words {
    use k2_client::brand::{CLI_NAME, LOGIN_NAME, PRODUCT_NAME};

    /// `text` (the shell's source, a line of it, or what it prints) as
    /// this brand's copy of the shell says it.
    pub fn of(text: &str) -> String {
        k2_brand::bridge::shell_words_login(text, PRODUCT_NAME, CLI_NAME, LOGIN_NAME)
    }

    /// `cli/src/<file>` as this brand's copy of the shell says it.
    pub fn part(file: &str) -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../cli/src")
            .join(file);
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        of(&text)
    }

    /// `text` as this brand's binary says what the shell says: the shell's
    /// words ([`of`]), and the hosts its copy leaves as K2's (`acme.k2.dev`)
    /// in the brand's zones, as the binary's pages spell them
    /// (`brand_text::rename_prose`, the credits kept). Brand k2's: the text
    /// itself.
    pub fn named(text: &str) -> String {
        let text = of(text);
        let prose = k2_brand::brand_text::Prose::of_this_build();
        if prose.is_source() {
            return text;
        }
        const HELD: char = '\u{E001}';
        let mut credits = vec![format!("{PRODUCT_NAME} is built on K2")];
        credits.extend(k2_brand::brand_text::CREDITS.iter().map(|c| c.to_string()));
        let mut text = text;
        for (n, c) in credits.iter().enumerate() {
            text = text.replace(c.as_str(), &format!("{HELD}{n}{HELD}"));
        }
        let mut out = k2_brand::brand_text::rename_prose(&text, &prose);
        for (n, c) in credits.iter().enumerate() {
            out = out.replace(&format!("{HELD}{n}{HELD}"), c);
        }
        out
    }

    /// Whether `text` names no command but this build's: neither `k2 `
    /// nor `k5 ` unless it is this build's own name.
    pub fn no_other_command(text: &str) -> bool {
        ["k2", "k5"]
            .iter()
            .all(|n| *n == CLI_NAME || !text.contains(&format!("{n} ")))
    }

    /// The names in `names` that are no name of this build's (neither its
    /// command nor its product is in them): what its lines must not say.
    pub fn other_names(names: &[&'static str]) -> Vec<&'static str> {
        names
            .iter()
            .copied()
            .filter(|n| !n.contains(CLI_NAME) && !n.contains(PRODUCT_NAME))
            .collect()
    }
}
