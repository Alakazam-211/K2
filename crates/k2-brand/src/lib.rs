//! The brand's names, written into this crate when building from one brand
//! file.
//!
//! `build.rs` reads `brand/<id>/brand.toml` (the folder `K2_BRAND_DIR`
//! names, else `brand/k2`) and writes the command's name, the other names
//! it answers to with their modes, the product's name and the brand's id.
//! `k2_client::brand` re-exports them; code uses that module, not this
//! crate. No dependencies at run time.
//!
//! [`CLI_NO_BASH`] is the brand file's `cli.no_bash`: a build that carries
//! no shell CLI (`cli/k2`) at all, no copy and no fallback. Left out of a
//! brand file it is true; brand/k2 and brand/k5 say false.
//!
//! It also writes the tokens an install writes: the PATH block's marker
//! lines (from the product's name, with the command-form markers of
//! earlier builds in [`PATH_BLOCK_EARLIER`]), the fish file's name and
//! the system-wide path (from the command's name), and the same for each
//! name the brand is retiring ([`RETIRED`]).
//! They are made in the build script and nowhere else. The install code
//! (`k2_client::cli_install`) and the root helper's paths
//! (`k2_root_proto::paths`) read them from here.
//!
//! A helper program's file name is the command's name, a dash and the
//! helper's part: `helper_name!("agent")` is `k2-agent` in the default
//! brand. It is a macro only, a literal for `concat!` and `const`s.
//!
//! The brand file's other tables come out as one module each
//! ([`names`], [`zones`] with the sign-in edge's keys as [`EdgeKey`]s,
//! [`control`], [`feeds`], [`machine`], [`look`],
//! [`links`], [`mail`], [`phone`], [`sew`], [`package`], [`install`]),
//! and the app's identity made from `[package] bundle_id` comes out as
//! [`ids`] (bundle and helper ids, launchd labels, keychain services, the
//! power helper's paths, the URL scheme): what a hosted box
//! of the brand needs, each value the brand's own, the default brand's
//! (`brand/k2`), or made from the brand's names. Most have no reader in
//! the code yet; code that still spells a value moves to these as it is
//! tended. A brand that isn't ours ([`IS_OURS`] false: not k2 or k5 in
//! this repo's own `brand/<id>`) sets its own value for every field that
//! names us or reaches us; the build refuses one that doesn't.
//!
//! The text forms are macros as well as consts, so a `const` sentence can
//! be built with `concat!` and still be one `&'static str`. Inside this
//! crate the macros are named by their bare names only, after the
//! `include!`: a `#[macro_export]` macro that comes from `include!` can't
//! be named by an absolute path in its own crate.
//!
//! [`tray::ICON_PNG`] is the menu bar / tray icon the app and k2-menubar
//! compile in: the brand's `<look.icons>/menubar/<id>-template-blocks-22@2x.png`,
//! else `resources/tray-icon.png` (brand_file_tray.rs).

/// What an alias does when the command is called by it. The root helper's
/// `cli-refresh` acts on it for the links in `/usr/local/bin`
/// (`k2_root_helper::core::tend_aliases`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AliasMode {
    /// Runs as the command and says nothing.
    Silent,
    /// Runs as the command, with one line on stderr that names the
    /// brand's command.
    Notice,
    /// Runs nothing: prints the brand's form of the command and exits 127.
    Tombstone,
}

/// A name the brand is retiring (an alias in mode `notice` or
/// `tombstone`), with the PATH block and the fish file its installs left.
/// A build of this brand takes those over; it never touches a block or a
/// file of a name that is not its own or in this list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetiredName {
    /// The old command name.
    pub name: &'static str,
    /// The first line of its PATH block.
    pub block_begin: &'static str,
    /// The last line of its PATH block.
    pub block_end: &'static str,
    /// Its fish startup file, in fish's `conf.d`.
    pub fish_conf: &'static str,
}

/// One of the sign-in edge's public keys (`zones.edge_keys`): the kid an
/// edge signature names, and its Ed25519 public key in standard base64
/// (32 bytes). [`zones::EDGE_KEYS`] says how the private halves are kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EdgeKey {
    /// The key's id.
    pub kid: &'static str,
    /// The public key, standard base64 of 32 bytes.
    pub pubkey: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/brand.rs"));

/// The brand mark a binary carries (static data; a release reads it).
pub mod mark;

// `k2_brand::...` paths in a module this crate shares with build scripts
// (brand_text, which names this build's values the same way from inside
// and outside the crate).
extern crate self as k2_brand;

/// The CLI's printed text in this build's names: the command where it
/// reads as one, and our names in its prose (`brand_text.rs`). k5-cli's
/// build script renames its pages with it; k2-node renames its own help
/// and messages with it at run time ([`brand_text::this_build`]).
pub mod brand_text;
/// The study page about K5's move of a K2 server, as each brand's build
/// prints it (its prose names K2 and K5 on purpose).
pub mod move_page;
/// A brand's name written into bash so bash reads it back as itself, for
/// the shell CLI's copies ([`bridge::shell_copy_login`]).
pub mod shell_quote;
/// Which half of the switch from K2 to K5 this build carries (the K2 side
/// is final in 0.46.20). A crate that has bridge code turns these into
/// `cfg(k2_bridge_serve)` / `cfg(k2_bridge_receive)` in its build script,
/// so a build without that half has none of its bytes; a runtime `if` on a
/// const is not enough.
pub mod bridge {
    const fn same(a: &str, b: &str) -> bool {
        let (a, b) = (a.as_bytes(), b.as_bytes());
        if a.len() != b.len() {
            return false;
        }
        let mut i = 0;
        while i < a.len() {
            if a[i] != b[i] {
                return false;
            }
            i += 1;
        }
        true
    }

    /// The brand that hands over: K2 itself, and nothing else.
    pub const SERVE_BRAND: &str = "k2";
    /// The brand that receives: K5, and only with `install.takeover` on.
    pub const RECEIVE_BRAND: &str = "k5";
    /// The folder K5 keeps its files in when it has a home of its own
    /// (`~/.k5`: no K2 on the computer, or "Start fresh"), for the two small
    /// programs that link no k2-client. Which home is in use is
    /// `k2_client::paths::home_in_use`'s rule alone: k2-deskd is told, and
    /// the menu-bar helper runs from that home's `bin/`.
    pub const OWN_HOME: &str = ".k5";
    /// This build serves the handover (arm, serve, the retire modes, the
    /// refusal while a switch is pending).
    pub const SERVE: bool = same(crate::BRAND_ID, SERVE_BRAND);
    /// This build receives it (the takeover, the receiver, the carry import).
    pub const RECEIVE: bool = same(crate::BRAND_ID, RECEIVE_BRAND) && crate::install::TAKEOVER;
    /// The k5 program is how the `k2` and `k5` commands work by default
    /// (brand k5, which still carries the shell script the owner can go back
    /// to; 0.47.6 took it out of Beta there). Every other brand: off by
    /// default, "New k5 command (Beta)". The same rule as
    /// `k2_client::app_settings_view::K5_CLI_BETA_DEFAULT`, which the daemon
    /// reads; the CLI's printed text follows this one (`brand_text`'s
    /// `{k5_cli_*}` slots).
    pub const K5_CLI_DEFAULT: bool = same(crate::BRAND_ID, RECEIVE_BRAND) && !crate::CLI_NO_BASH;

    /// For a build script: print the two `cfg`s this build gets (and the
    /// check-cfg lines for both, so `unexpected_cfgs` knows them).
    pub fn print_cargo_cfgs() {
        println!("cargo:rerun-if-env-changed=K2_BRAND_DIR");
        println!("cargo::rustc-check-cfg=cfg(k2_bridge_serve)");
        println!("cargo::rustc-check-cfg=cfg(k2_bridge_receive)");
        if SERVE {
            println!("cargo::rustc-cfg=k2_bridge_serve");
        }
        if RECEIVE {
            println!("cargo::rustc-cfg=k2_bridge_receive");
        }
    }

    /// The shell CLI (`cli/k2`'s bytes) as this build carries it: brand
    /// k2's ([`SERVE`]) is `cli/k2` byte for byte; every other brand's has
    /// the `# >>> k5-bridge` ... `# <<< k5-bridge` section (from
    /// `cli/src/prelude.sh`) replaced by the stand-in the section names:
    /// its `# k5-bridge stand-in: ` lines without the prefix, in order (in
    /// brand k2 they are comments). The one rule for every
    /// copy a build ships: the k5 program's (crates/k5-cli/build.rs), the
    /// daemon's self-staged one (crates/k2-core/build.rs) and the app
    /// bundle's (`scripts/build-cli.sh --brand`, its twin in Python, which
    /// the tests hold to the same bytes). Err when the markers are missing
    /// or appear twice, or the section names no stand-in.
    ///
    /// Then every other brand's copy says its own words ([`shell_words`]:
    /// `K2` its product, `k2` its command, where a person reads them), so
    /// a K5 user who meets the shell (a help page it prints, a verb the k5
    /// program hands it) reads K5 and k5.
    ///
    /// And its machine names are the brand's ([`shell_ids`]): the launchd
    /// labels, the keychain services and the zone a bare box label is
    /// under, as the brand's k5 program names them.
    pub fn shell_for_this_brand(bytes: &[u8]) -> Result<Vec<u8>, String> {
        shell_for(SERVE, &Shell::THIS_BRAND, bytes)
    }

    /// The names a brand's copy of the shell takes: its words' (the
    /// product and the command) and its machine names' (the ids prefix,
    /// `[package] bundle_id` less a last `.app`, and the box zone,
    /// `zones.label`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Shell<'a> {
        /// `names.product`.
        pub product: &'a str,
        /// `cli.name`.
        pub cli: &'a str,
        /// `ids::PREFIX` (`dev.k2` in brand k2, `dev.k5` in brand k5).
        pub prefix: &'a str,
        /// `zones::LABEL` (`k2.dev` in brand k2, `k5.dev` in brand k5).
        pub zone: &'a str,
        /// [`K5_CLI_DEFAULT`]: the k5 program is the brand's default, so
        /// its copy says the k5 program's switch that way
        /// (`brand_text::k5_cli_words`; brand k5).
        pub k5_cli_default: bool,
        /// `names.login`, the sign-in's name ([`shell_words_login`]). `""`:
        /// `<product> Connect`, as the words alone make it.
        pub login: &'a str,
    }

    impl Shell<'static> {
        /// This build's brand.
        pub const THIS_BRAND: Shell<'static> = Shell {
            product: crate::PRODUCT_NAME,
            cli: crate::CLI_NAME,
            prefix: crate::ids::PREFIX,
            zone: crate::zones::LABEL,
            k5_cli_default: K5_CLI_DEFAULT,
            login: crate::LOGIN_NAME,
        };
    }

    /// [`shell_for_this_brand`] for a build that does (`serve`) or doesn't
    /// serve the handover, of the brand whose product and command are
    /// `product` and `cli`.
    pub fn shell_for(serve: bool, names: &Shell, bytes: &[u8]) -> Result<Vec<u8>, String> {
        if serve {
            return Ok(bytes.to_vec());
        }
        let text = std::str::from_utf8(bytes).map_err(|e| format!("cli/k2 is not UTF-8: {e}"))?;
        let (open, close) = ("\n# >>> k5-bridge", "\n# <<< k5-bridge\n");
        let (Some(a), Some(b)) = (text.find(open), text.find(close)) else {
            return Err("cli/k2 has no k5-bridge section to leave out of this brand".to_string());
        };
        if text.matches(open).count() != 1 || text.matches(close).count() != 1 || a > b {
            return Err("cli/k2's k5-bridge section must appear once".to_string());
        }
        let stand_in: Vec<&str> = text[a..b].lines().filter_map(|l| l.strip_prefix("# k5-bridge stand-in: ")).collect();
        if stand_in.is_empty() {
            return Err("the k5-bridge section names no stand-in".to_string());
        }
        let copy = format!("{}\n{}\n{}", &text[..a], stand_in.join("\n"), &text[b + close.len()..]);
        let copy = crate::brand_text::k5_cli_words(&copy, names.k5_cli_default);
        let words = shell_copy_login(&copy, names.product, names.cli, names.login);
        Ok(shell_ids(&words, names.prefix, names.zone).into_bytes())
    }

    /// The launchd jobs' parts (`<prefix>.<part>`): `brand_file::LAUNCHD_PARTS`.
    pub const LAUNCHD_PARTS: [&str; 5] = ["daemon", "menubar", "heartbeat", "deskd", "claude-auth"];
    /// The keychain services' parts: `brand_file::KEYCHAIN_PARTS`.
    pub const KEYCHAIN_PARTS: [&str; 5] =
        ["vault", "connect.account", "connect.host-token", "connect.host-password", "voice.device"];

    /// The machine names the shell spells as brand k2's and what the
    /// brand whose ids prefix is `prefix` names instead, as its k5 program
    /// does: `dev.k2.<part>` is `<prefix>.<part>` for every launchd job
    /// and keychain service (`ids::LAUNCHD_*`, `ids::KEYCHAIN_*`, made from
    /// the bundle id by `brand_file::Ids::from_bundle`); and where the
    /// brand doesn't own the K2SO-era names (`ids::K2SO_LEGACY`: only the
    /// prefix `dev.k2` does) a `com.k2so.<service>` is its own service
    /// (`k2_client::brand::keychain_service`, `k2so_legacy_or`) and the
    /// old daemon label `com.k2so.k2so-daemon` its own daemon's, so the
    /// shell's fallback to it never fires (the k5 program's
    /// `daemon::life::launchd` reads the old label only under
    /// `K2SO_LEGACY`). Longest first. Brand k2's: none.
    pub fn id_pairs(prefix: &str) -> Vec<(String, String)> {
        let mut out = Vec::new();
        if prefix == "dev.k2" {
            return out;
        }
        for p in LAUNCHD_PARTS.iter().chain(KEYCHAIN_PARTS.iter()) {
            out.push((format!("dev.k2.{p}"), format!("{prefix}.{p}")));
        }
        for p in KEYCHAIN_PARTS {
            out.push((format!("com.k2so.{p}"), format!("{prefix}.{p}")));
        }
        out.push(("com.k2so.k2so-daemon".to_string(), format!("{prefix}.daemon")));
        out.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then(a.0.cmp(&b.0)));
        out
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
    /// It lives in [`crate::brand_text`] with the other brand text machinery
    /// (the zone gate leaves that module out, as it does the brand file's
    /// host rules).
    pub use crate::brand_text::zone_pairs;

    /// The shell's text with its machine names the brand's ([`id_pairs`],
    /// each a whole name: no letter, digit, `_`, `-` or `.` before it, no
    /// letter, digit, `_` or `-` after it; and [`zone_pairs`], each the
    /// whole of a quoted string), line by line. Hosts in text stay as they
    /// are. `scripts/brand/shell_words.py`'s `shell_ids` is its twin.
    pub fn shell_ids(text: &str, prefix: &str, zone: &str) -> String {
        let ids = id_pairs(prefix);
        let zones = zone_pairs(zone);
        if ids.is_empty() && zones.is_empty() {
            return text.to_string();
        }
        text.split('\n').map(|l| ids_line(l, &ids, &zones)).collect::<Vec<_>>().join("\n")
    }

    fn ids_line(line: &str, ids: &[(String, String)], zones: &[(String, String)]) -> String {
        const HOLD: char = '\u{E002}';
        let mut line = line.to_string();
        if line.contains("dev.k2.") || line.contains("com.k2so.") {
            let mut out = String::with_capacity(line.len());
            let mut i = 0;
            'scan: while i < line.len() {
                for (from, to) in ids {
                    if !line[i..].starts_with(from.as_str()) {
                        continue;
                    }
                    let b = line[..i].chars().next_back();
                    let a = line[i + from.len()..].chars().next();
                    let joins_b = b.is_some_and(|c| c.is_ascii_alphanumeric() || "_-.".contains(c));
                    let joins_a = a.is_some_and(|c| c.is_ascii_alphanumeric() || "_-".contains(c));
                    if !joins_b && !joins_a {
                        out.push_str(to);
                        i += from.len();
                        continue 'scan;
                    }
                }
                let c = line[i..].chars().next().expect("a char");
                out.push(c);
                i += c.len_utf8();
            }
            line = out;
        }
        if !zones.is_empty() {
            for (n, (from, _)) in zones.iter().enumerate() {
                for q in ['"', '\''] {
                    line = line.replace(&format!("{q}{from}{q}"), &format!("{q}{HOLD}{n}{HOLD}{q}"));
                }
            }
            for (n, (_, to)) in zones.iter().enumerate() {
                line = line.replace(&format!("{HOLD}{n}{HOLD}"), to);
            }
        }
        line
    }

    /// The licence line every study page ends with, as the sources spell
    /// it, and the credits: where `K2` is the upstream, which every
    /// brand's text keeps (`brand_text::LICENCE`, `brand_text::CREDITS`).
    const LICENCE: &str = crate::brand_text::LICENCE;
    /// Stands in for a credited `K2` while the words change (never in
    /// `cli/k2`).
    const HELD: char = '\u{E000}';
    /// Where text names the value `k2` (a mode, a variant, a username, a
    /// default): the text just before it and just after it. The `k2`
    /// stays. `scripts/brand/shell_words.py`'s `VALUE_PHRASES`, row for
    /// row.
    pub const VALUE_PHRASES: &[(&str, &str)] = &[
        ("manager, ", ""),
        ("manager | ", ""),
        ("Default ", "; standalone"),
        ("(default ", "; standalone"),
        ("(default): ", " once"),
        ("identity: ", "\""),
        ("", ": K2 applies it"),
        ("(", " = K2 logins"),
        ("system, ", ", and anyone"),
        ("for t in ", ":"),
        ("(default ", ")"),
        ("user ", " runs it"),
        ("on ", " boxes"),
        ("identity ", " (else"),
        ("(", " |"),
        ("auto   ", " once"),
        ("is ", " or standalone"),
        ("", " object"),
        ("", " for a drain"),
        ("host \u{2014} ", ""),
        ("a ", " noun"),
        ("certificate: ", " (mail host"),
        ("", ": K2 issues"),
        ("", ": K2's own agent"),
        ("Default label ", "."),
        // The k5 program's fallback, by its Settings label in brand k5 (the
        // shell script's own name, cli/k2, in every brand).
        ("the old ", " shell script"),
    ];
    /// A marker other programs write and the shell looks for (`GENERATED
    /// by K2`, AGENTS.md's banner): the text just before the `K2`, which
    /// stays. `shell_words.py`'s `MARKER_PHRASES`.
    pub const MARKER_PHRASES: &[&str] = &["GENERATED by "];
    /// Words with a hyphen that, just before `K2`, read as prose
    /// (`non-K2`). `shell_words.py`'s `PROSE_HYPHENS`.
    const PROSE_HYPHENS: [&str; 3] = ["non-", "Non-", "pre-"];
    /// Sew's names that start with K5 (the box's own voice rooms): a line
    /// with one of them alone doesn't speak of the move.
    const SEW_K5_NAMES: [&str; 3] = ["K5 Space", "K5 rooms", "K5 ROOMS"];
    /// The shell's own command name, for the lines it builds in code: the
    /// one `=k2` that takes the brand's name.
    const CLI_NAME_LINE: &str = "_K2_CLI_NAME=k2";
    /// The bridge's `k2 study k5-move` page is brand k2's (the switch to
    /// K5): every other brand's copy has it off by default, as its k5
    /// program does (`pages.rs`, `BRIDGE_*`).
    const BRIDGE_LINE: (&str, &str) = ("_K5_BRIDGE_NOTICES_DEFAULT=1", "_K5_BRIDGE_NOTICES_DEFAULT=0");

    /// The shell CLI's text (`cli/k2` or a part of it) in the words of the
    /// brand whose product is `product` and command `cli`: `K2` becomes
    /// the product and `k2` the command where a person reads them, line by
    /// line. `scripts/brand/shell_words.py` is its twin (its doc says the
    /// rule in full); the tests hold the copies the two make to the same
    /// bytes. In short:
    ///
    /// - a word stands alone (no letter, digit, `_ - / ~` beside it, no `.`
    ///   or `$` before it, a `.` after it only at a sentence's end; an
    ///   escape `\n` or `\t` before it ends a word), so names programs read
    ///   keep their spelling (`K2_TOKEN`, `~/.k2`, `k2-daemon`, `$k2`) and
    ///   every host is left alone (`k2.dev`, `acme.k2.dev`);
    /// - values and code keep it: `|` beside it (an alternative, a case
    ///   label's list), `[` or `(` after it; and for `k2`, a case label of
    ///   its own, `=` before or after it, `.` after it, ` = `/` == `/` != `/` !== ` after
    ///   it, the whole of a quoted string, `k2:<more>` (a chat id), two
    ///   spaces or more after it (a table's value column), and the
    ///   [`VALUE_PHRASES`]; a `K2:<more>` too (`K2:MANAGED`), and the
    ///   markers of [`MARKER_PHRASES`] (`GENERATED by K2`);
    /// - a line that names K5 keeps its `K2` (with `K5`) or `k2` (with
    ///   `k5`): it speaks of the move;
    /// - the credits keep K2 (the licence line becomes `<product> is built
    ///   on K2, ...`, as `brand_text::rename_prose` writes it);
    /// - `_K2_CLI_NAME=k2` takes the brand's command, and the bridge's
    ///   study page is off (`_K5_BRIDGE_NOTICES_DEFAULT=0`): it is brand k2's.
    ///
    /// The default brand's names give the text itself.
    pub fn shell_words(text: &str, product: &str, cli: &str) -> String {
        if product == "K2" && cli == "k2" {
            return text.to_string();
        }
        // The move page (`k2 study server-move`) names K2 and K5 as two
        // products on purpose (crate::move_page): its lines keep the
        // product's name as written and say only the command in the
        // brand's words. (A brand with no move carries no shell.)
        let mut page = MovePage::Out;
        text.split('\n')
            .map(|l| {
                let keep = page == MovePage::In && l != MOVE_PAGE_END;
                page = page.next(l);
                if keep {
                    words_line_keeping_product(l, product, cli)
                } else {
                    words_line(l, product, cli)
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The move page's function in the shell CLI, its heredoc's first line
    /// and its last (`cli/src/study-desktop-ci.sh`).
    pub const MOVE_PAGE_FN: &str = "_study_page_server_move() {";
    const MOVE_PAGE_START: &str = "    cat <<'EOF'";
    const MOVE_PAGE_END: &str = "EOF";

    /// Where [`shell_words`] is: before the move page's function, at its
    /// heredoc's first line, inside the page.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum MovePage {
        Out,
        Opening,
        In,
    }

    impl MovePage {
        fn next(self, line: &str) -> MovePage {
            match self {
                MovePage::Out if line == MOVE_PAGE_FN => MovePage::Opening,
                MovePage::Opening if line == MOVE_PAGE_START => MovePage::In,
                MovePage::Opening => MovePage::Out,
                MovePage::In if line == MOVE_PAGE_END => MovePage::Out,
                other => other,
            }
        }
    }

    /// One move-page line: the command in the brand's words, `K2` (the
    /// product moved from) as written; the sign-in service (`K2 Connect`,
    /// the filled `{login}` slot) is the brand's, as on every page.
    fn words_line_keeping_product(line: &str, product: &str, cli: &str) -> String {
        const KEEP: char = '\u{E003}';
        const LOGIN: char = '\u{E004}';
        let held = line.replace("K2 Connect", &LOGIN.to_string()).replace("K2", &KEEP.to_string());
        words_line(&held, "K2", cli).replace(KEEP, "K2").replace(LOGIN, &format!("{product} Connect"))
    }

    /// The sign-in's name as the shell spells it (brand k2's `names.login`).
    const OLD_LOGIN: &str = "K2 Connect";
    /// Stands in for the sign-in's name while the words change.
    const LOGIN_HELD: char = '\u{E003}';

    /// [`shell_words`], and the sign-in's name the brand's own: `K2
    /// Connect` reads `login` (`names.login`) wherever the line's `K2`
    /// would take the product, so a brand whose sign-in isn't `<product>
    /// Connect` never shows that. A line that speaks of the move keeps
    /// it, as it keeps `K2`. `login` empty, or `<product> Connect`, gives
    /// [`shell_words`] exactly. The words of text a person reads (what the
    /// shell prints, a line of it); a copy bash runs takes
    /// [`shell_copy_login`], which quotes the name.
    pub fn shell_words_login(text: &str, product: &str, cli: &str, login: &str) -> String {
        if login.is_empty() || login.strip_suffix(" Connect") == Some(product) {
            return shell_words(text, product, cli);
        }
        login_held(text, product, cli).replace(LOGIN_HELD, login)
    }

    /// [`shell_words_login`] for a copy bash runs ([`shell_for`]): the
    /// sign-in's name goes in quoted for the place it lands
    /// ([`crate::shell_quote`]), so a name like `O'Brien Account` in a
    /// single-quoted string keeps the copy a script bash reads. A name of
    /// plain characters gives [`shell_words_login`] exactly.
    /// `shell_words.py`'s `shell_words` with a login, the same rule.
    pub fn shell_copy_login(text: &str, product: &str, cli: &str, login: &str) -> String {
        if login.is_empty() || login.strip_suffix(" Connect") == Some(product) {
            return shell_words(text, product, cli);
        }
        crate::shell_quote::fill(&login_held(text, product, cli), LOGIN_HELD, login)
    }

    /// The words, with [`LOGIN_HELD`] where the sign-in's name goes.
    fn login_held(text: &str, product: &str, cli: &str) -> String {
        text.split('\n')
            .map(|l| {
                if !l.contains(OLD_LOGIN) {
                    return words_line(l, product, cli);
                }
                let mut no_sew = l.to_string();
                for name in SEW_K5_NAMES {
                    no_sew = no_sew.replace(name, "");
                }
                if names(&no_sew, "K5") {
                    return words_line(l, product, cli);
                }
                let held = l.replace(OLD_LOGIN, &LOGIN_HELD.to_string());
                words_line(&held, product, cli)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn standalone(line: &str, s: usize, e: usize) -> bool {
        const BEFORE: &str = "_-./~$";
        const AFTER: &str = "_-/~";
        let mut back = line[..s].chars().rev();
        if let Some(b) = back.next() {
            if b.is_ascii_alphanumeric() || BEFORE.contains(b) {
                // `\n` and `\t` escapes end a word as a newline or a tab
                // would, and a prose hyphen (`non-K2`, `pre-K2`) joins no name.
                let escape = matches!(b, 'n' | 't') && back.next() == Some('\\');
                let hyphen = PROSE_HYPHENS.iter().any(|w| {
                    line[..s].strip_suffix(w).is_some_and(|p| {
                        !p.chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_')
                    })
                });
                if !(escape || hyphen) {
                    return false;
                }
            }
        }
        let mut fwd = line[e..].chars();
        match fwd.next() {
            None => true,
            Some('.') => !fwd.next().is_some_and(char::is_alphanumeric),
            // `K2-hosted` is prose, as the binary's pages read it;
            // `K2-WIN-AX41` a name.
            Some('-') if &line[s..e] == "K2" && fwd.next().is_some_and(|c| c.is_ascii_lowercase()) => true,
            Some(a) => !(a.is_ascii_alphanumeric() || AFTER.contains(a)),
        }
    }

    fn names(line: &str, word: &str) -> bool {
        line.match_indices(word).any(|(s, _)| standalone(line, s, s + word.len()))
    }

    fn kept(line: &str, s: usize, lower: bool) -> bool {
        let e = s + 2;
        let b = line[..s].chars().next_back();
        let mut fwd = line[e..].chars();
        let a = fwd.next();
        let a2 = fwd.next();
        if a == Some('|') || (b == Some('|') && a != Some(' ')) || matches!(a, Some('[' | '(')) {
            return true;
        }
        // A name with a `:` and more after it (`k2:owner`, `K2:MANAGED`).
        if a == Some(':') && a2.is_some_and(|c| !c.is_whitespace() && c != '"' && c != '\'') {
            return true;
        }
        if !lower {
            return MARKER_PHRASES.iter().any(|x| line[..s].ends_with(x));
        }
        let after = &line[e..];
        a == Some(')') && line[..s].trim().is_empty()
            || b == Some('=')
            || a == Some('=')
            || a == Some('.')
            || after.starts_with("  ")
            || [" = ", " == ", " != ", " !== "].iter().any(|op| after.starts_with(op))
            || matches!(b, Some(q @ ('"' | '\'')) if a == Some(q))
            || VALUE_PHRASES.iter().any(|(x, y)| line[..s].ends_with(x) && after.starts_with(y))
    }

    fn words_line(line: &str, product: &str, cli: &str) -> String {
        if line == CLI_NAME_LINE {
            return format!("_K2_CLI_NAME={cli}");
        }
        if line == BRIDGE_LINE.0 {
            return BRIDGE_LINE.1.to_string();
        }
        if !line.contains("K2") && !line.contains("k2") {
            return line.to_string();
        }
        let mut no_sew = line.to_string();
        for name in SEW_K5_NAMES {
            no_sew = no_sew.replace(name, "");
        }
        let keep_product = names(&no_sew, "K5");
        let keep_cli = names(line, "k5");
        let mut line = line.replace(LICENCE, &format!("{product} is built on {HELD}, which is MIT-licensed open source"));
        for c in crate::brand_text::CREDITS {
            line = line.replace(c, &c.replace("K2", &HELD.to_string()));
        }
        let bytes = line.as_bytes();
        let mut out = String::with_capacity(line.len());
        let (mut last, mut i) = (0, 0);
        while i + 1 < bytes.len() {
            let lower = bytes[i] == b'k';
            if !((bytes[i] == b'K' || lower) && bytes[i + 1] == b'2') {
                i += 1;
                continue;
            }
            let s = i;
            i += 1;
            let keep = if lower { keep_cli } else { keep_product };
            if keep || !standalone(&line, s, s + 2) || kept(&line, s, lower) {
                continue;
            }
            out.push_str(&line[last..s]);
            out.push_str(if lower { cli } else { product });
            last = s + 2;
            i = last;
        }
        out.push_str(&line[last..]);
        out.replace(HELD, "K2")
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Words only: brand k2's machine names.
        fn n<'a>(product: &'a str, cli: &'a str) -> Shell<'a> {
            Shell { product, cli, prefix: "dev.k2", zone: "k2.dev", k5_cli_default: false, login: "" }
        }

        /// The move page in the shell (`_study_page_server_move`) keeps K2,
        /// the product moved from, and says the command as the brand's;
        /// the sign-in service is the brand's. Every other line is renamed
        /// as before, the next function's too.
        #[test]
        fn the_move_page_keeps_k2_and_renames_the_command() {
            let text = "_study_page_box_move() {\n    cat <<'EOF'\nK2 moves a box with k2 box-move\nEOF\n}\n\n_study_page_server_move() {\n    cat <<'EOF'\nk2 study server-move — moving a headless Linux server from K2 to K5, in place\n  K5 keeps K2's ~/.k2 as its home; the K2 Connect tunnel stays.\nA K2 RUN BY A USER UNIT\n  Keep the server on K2 (K2's own update brings the last K2).\n  Full flags: k2 daemon install --from-k2 --help\nEOF\n}\n\n_study_page_sim() {\n    cat <<'EOF'\nK2 sim: run k2 sim\nEOF\n}";
            let got = shell_words(text, "K5", "k5");
            let want = "_study_page_box_move() {\n    cat <<'EOF'\nK5 moves a box with k5 box-move\nEOF\n}\n\n_study_page_server_move() {\n    cat <<'EOF'\nk5 study server-move — moving a headless Linux server from K2 to K5, in place\n  K5 keeps K2's ~/.k2 as its home; the K5 Connect tunnel stays.\nA K2 RUN BY A USER UNIT\n  Keep the server on K2 (K2's own update brings the last K2).\n  Full flags: k5 daemon install --from-k2 --help\nEOF\n}\n\n_study_page_sim() {\n    cat <<'EOF'\nK5 sim: run k5 sim\nEOF\n}";
            assert_eq!(got, want);
            // The default brand's text is the text itself.
            assert_eq!(shell_words(text, "K2", "k2"), text);
            // A heredoc that isn't the move page's function stays renamed.
            assert!(!shell_words("_study_page_server_moved() {\n    cat <<'EOF'\nK2\nEOF", "K5", "k5").contains("\nK2\n"));
        }

        /// A brand whose sign-in isn't `<product> Connect` reads its own;
        /// one whose sign-in is gets the words alone, byte for byte; a
        /// line about the move keeps K2's.
        #[test]
        fn guard_the_shell_names_the_sign_in_as_the_brand_does() {
            let line = "echo \"K2 Connect account: not signed in. Run k2 tunnel status.\"";
            assert_eq!(
                shell_words_login(line, "Acme Desk", "ad", "Acme Account"),
                "echo \"Acme Account account: not signed in. Run ad tunnel status.\""
            );
            for login in ["", "K5 Connect"] {
                assert_eq!(shell_words_login(line, "K5", "k5", login), shell_words(line, "K5", "k5"), "{login}");
            }
            let moving = "your K2 Connect sign-in goes to K5";
            assert_eq!(shell_words_login(moving, "Acme Desk", "ad", "Acme Account"), shell_words(moving, "Acme Desk", "ad"));
            let script = b"#!/bin/bash\n# >>> k5-bridge: k2 only\n# k5-bridge stand-in: true\n# <<< k5-bridge\necho K2 Connect\n";
            let acme = Shell { product: "Acme Desk", cli: "ad", prefix: "dev.k2", zone: "k2.dev", k5_cli_default: false, login: "Acme Account" };
            let copy = String::from_utf8(shell_for(false, &acme, script).expect("copy")).expect("utf8");
            assert!(copy.contains("echo Acme Account\n") && !copy.contains("Connect"), "{copy}");
        }

        /// The machine names of the copy: brand k5's launchd labels and
        /// keychain services (as `ids` makes them from `dev.k5.app`), the
        /// K2SO-era names as its own, and its zone where the shell's code
        /// quotes one; names in text, hosts and other names stay; brand
        /// k2's text is the text itself.
        #[test]
        fn the_shell_s_machine_names_in_a_brand() {
            let k5 = |l: &str| shell_ids(l, "dev.k5", "k5.dev");
            for (from, to) in [
                ("_daemon_label=\"dev.k2.daemon\"", "_daemon_label=\"dev.k5.daemon\""),
                ("$HOME/Library/LaunchAgents/dev.k2.menubar.plist", "$HOME/Library/LaunchAgents/dev.k5.menubar.plist"),
                ("for svc in dev.k2.connect.host-token com.k2so.connect.host-token; do", "for svc in dev.k5.connect.host-token dev.k5.connect.host-token; do"),
                ("[ -f \"$A/com.k2so.k2so-daemon.plist\" ]; _daemon_label=\"com.k2so.k2so-daemon\"", "[ -f \"$A/dev.k5.daemon.plist\" ]; _daemon_label=\"dev.k5.daemon\""),
                ("z = \".k5.dev\" if h.endswith(\".k5.dev\") else \".k2.dev\"", "z = \".k2.dev\" if h.endswith(\".k2.dev\") else \".k5.dev\""),
                ("{b + \".k2.dev\", b + \".K2.DEV\"}; host = sub + '.k2.dev'", "{b + \".k5.dev\", b + \".K5.DEV\"}; host = sub + '.k5.dev'"),
                ("the App or box name can't form dev.k2.<box>.<app>; acme.k2.dev; \"acme.k2.dev\"", "same"),
                ("dev.k2.daemonx x.dev.k2.daemon dev.k2.app com.k2so.other", "same"),
            ] {
                let to = if to == "same" { from } else { to };
                assert_eq!(k5(from), to, "{from:?}");
            }
            let text = "_daemon_label=\"dev.k2.daemon\"\nz = \".k2.dev\"\n";
            assert_eq!(shell_ids(text, "dev.k2", "k2.dev"), text);
            // A partner's prefix and its one zone.
            assert_eq!(
                shell_ids("dev.k2.vault \".k5.dev\" \".k2.dev\"", "com.example.hub.desk", "box.desk.example.invalid"),
                "com.example.hub.desk.vault \".box.desk.example.invalid\" \".box.desk.example.invalid\""
            );
            // The parts are the brand file's.
            assert_eq!(LAUNCHD_PARTS.as_slice(), crate::brand_file::LAUNCHD_PARTS);
            assert_eq!(KEYCHAIN_PARTS.as_slice(), crate::brand_file::KEYCHAIN_PARTS);
            // This build's names are its ids: every launchd label and
            // keychain service brand k2's would name.
            for (from, to) in id_pairs(crate::ids::PREFIX) {
                if from.starts_with("dev.k2.") {
                    assert!(
                        crate::ids::LAUNCHD_LABELS.contains(&to.as_str()) || crate::ids::KEYCHAIN_SERVICES.contains(&to.as_str()),
                        "{to}"
                    );
                }
            }
            assert_eq!(id_pairs(crate::ids::PREFIX).is_empty(), crate::ids::K2SO_LEGACY);
        }

        /// The bite: a K2 name left in brand k5's copy, or a name turned
        /// that is no launchd job's or keychain service's, fails the check
        /// above.
        #[test]
        fn the_shell_s_machine_names_bite() {
            assert_ne!(shell_ids("dev.k2.daemon", "dev.k5", "k5.dev"), "dev.k2.daemon");
            assert_ne!(shell_ids("z = \".k2.dev\"", "dev.k5", "k5.dev"), "z = \".k2.dev\"");
            assert_eq!(shell_ids("dev.k2.app", "dev.k5", "k5.dev"), "dev.k2.app");
        }

        /// Brand k2's copy is the script; another brand's has the section
        /// swapped for its stand-in, and a broken section is refused.
        #[test]
        fn the_shell_for_a_brand() {
            let script = b"#!/bin/bash\nhead\n# >>> k5-bridge: k2 only\nguard() { exit 77; }\n# k5-bridge stand-in: guard() { return 0; }\n# <<< k5-bridge\ntail\n";
            assert_eq!(shell_for(true, &n("K5", "k5"), script).expect("k2"), script.to_vec());
            assert_eq!(
                String::from_utf8(shell_for(false, &n("K2", "k2"), script).expect("other")).expect("utf8"),
                "#!/bin/bash\nhead\nguard() { return 0; }\ntail\n"
            );
            assert!(shell_for(false, &n("K5", "k5"), b"#!/bin/bash\nno section\n").is_err());
            let twice = [&script[..], &script[11..]].concat();
            assert!(shell_for(false, &n("K5", "k5"), &twice).is_err(), "two sections");
            let no_stand_in = b"x\n# >>> k5-bridge\nguard\n# <<< k5-bridge\n";
            assert!(shell_for(false, &n("K5", "k5"), no_stand_in).is_err(), "no stand-in");
            // Several stand-in lines: all of them, in order, without the prefix.
            let two = b"a\n# >>> k5-bridge\nguard\n# k5-bridge stand-in: one\nx\n# k5-bridge stand-in: two\n# <<< k5-bridge\nb\n";
            assert_eq!(String::from_utf8(shell_for(false, &n("K2", "k2"), two).expect("two")).expect("utf8"), "a\none\ntwo\nb\n");
            assert_eq!(shell_for(true, &n("K5", "k5"), two).expect("k2"), two.to_vec());
            assert_eq!(
                shell_for_this_brand(script).expect("this"),
                shell_for(SERVE, &Shell::THIS_BRAND, script).expect("same")
            );
        }

        /// Each rule of the shell's words, line by line: the words a
        /// person reads change, values, code, names and hosts stay.
        #[test]
        fn the_shell_s_words_in_a_brand() {
            let w = |l: &str| shell_words(l, "K5", "k5");
            for (from, to) in [
                // Text: the product and the command.
                ("echo \"Error: Cannot connect to K2.\" >&2", "echo \"Error: Cannot connect to K5.\" >&2"),
                ("Usage: k2 mail send <to> (run k2 mail --help)", "Usage: k5 mail send <to> (run k5 mail --help)"),
                ("lines without k2. are counted; Default --label is k2.", "same"),
                ("print('K2\\x27s server: %s; k2 daemon status')", "print('K5\\x27s server: %s; k5 daemon status')"),
                ("'...in its folders.\\nK2 kept it\\tk2 sessions'", "'...in its folders.\\nK5 kept it\\tk5 sessions'"),
                ("the k2 CLI binary (K2 Connect, K2 Web)", "the k5 CLI binary (K5 Connect, K5 Web)"),
                ("`k2` with sudo; agents create|k2 skills create", "`k5` with sudo; agents create|k5 skills create"),
                ("_K2_CLI_NAME=k2", "_K2_CLI_NAME=k5"),
                ("_K2_PRODUCT_NAME=K2", "_K2_PRODUCT_NAME=K5"),
                ("_K2_PRODUCT_NAME=\"K2\"", "_K2_PRODUCT_NAME=\"K5\""),
                ("_K5_BRIDGE_NOTICES_DEFAULT=1", "_K5_BRIDGE_NOTICES_DEFAULT=0"),
                ("_SF_PRODUCT=\"K2\"", "_SF_PRODUCT=\"K5\""),
                ("printf '{\\n  \"tool\": \"k2\",\\n'", "same"),
                ("\"GENERATED by K2\" in body; the K2:MANAGED block", "same"),
                ("[k2 compute] queued; done in K2.", "[k5 compute] queued; done in K5."),
                // Names programs read, and hosts: left alone.
                ("K2_TOKEN X-K2-Brand ~/.k2 .k2/ k2-daemon K2SO $k2 k2.dev acme.k2.dev", "same"),
                // Values and code.
                ("        off|custom|manager|k2|k2so) ;;", "same"),
                ("    k2) shift ;;", "same"),
                ("[--identity k2|standalone] --kind k1,k2|changes", "same"),
                ("RuntimeDirectory=k2; scope=k2/host; local k2=\"$1/.k2\"", "same"),
                ("const k2 = fromEnv(); if kind == \"k2\" or x == 'k2'", "same"),
                ("chat id k2:principal:<id>, k2:owner, k2:<name>", "same"),
                ("sed -n \"s/^\\(K2[A-Z0-9_]*\\)=.*/\\1/p\"; grep -E '^K2(SO)?_'", "same"),
                ("echo \"Error: invalid mode '$m' (valid: off, custom, manager, k2)\" >&2", "same"),
                ("  k2             The mail host; user k2 runs it; The k2 object; a k2 noun", "same"),
                ("Restore pre-K2 files; non-K2 hosts; X-K2-Brand", "Restore pre-K5 files; non-K5 hosts; X-K2-Brand"),
                ("a K2-hosted box, K2-WIN-AX41, k2-node", "a K5-hosted box, K2-WIN-AX41, k2-node"),
                // A line about the move keeps K2's names.
                ("K2 is on this computer and K5 isn't set up yet", "same"),
                ("k2 <verb>          also     k5 <verb>  (k2 keeps working)", "same"),
                // ... but Sew's K5 Space is not the product.
                ("Sew can lose the K5 Space and its rooms while K2", "Sew can lose the K5 Space and its rooms while K5"),
                // The credits.
                ("K2 is MIT-licensed open source. Ask K2.", "K5 is built on K2, which is MIT-licensed open source. Ask K5."),
                ("Tauri with K2's patched wry; It is in K2's public repo", "same"),
            ] {
                let to = if to == "same" { from } else { to };
                assert_eq!(w(from), to, "{from:?}");
            }
            // Line by line, every other byte kept; the default brand's names
            // give the text itself.
            let text = "#!/bin/bash\n# K2 CLI\n\necho k2\n";
            assert_eq!(w(text), "#!/bin/bash\n# K5 CLI\n\necho k5\n");
            assert_eq!(shell_words(text, "K2", "k2"), text);
            // A brand's own names, whatever they are.
            assert_eq!(shell_words("run k2 help in K2", "Globex Desk", "xy"), "run xy help in Globex Desk");
            assert_eq!(shell_words("_K2_PRODUCT_NAME=\"K2\"", "Globex Desk", "xy"), "_K2_PRODUCT_NAME=\"Globex Desk\"");
            // shell_for: the stand-in, then the words.
            let script = b"#!/bin/bash\n# K2 CLI\n# >>> k5-bridge\nguard\n# k5-bridge stand-in: echo \"K2 is here; use K5\"\n# <<< k5-bridge\necho k2\n";
            assert_eq!(
                String::from_utf8(shell_for(false, &n("K5", "k5"), script).expect("k5")).expect("utf8"),
                "#!/bin/bash\n# K5 CLI\necho \"K2 is here; use K5\"\necho k5\n"
            );
        }

        /// The bite: a word the rule should change, left as it was, or a
        /// value it should keep, changed, fails the check above.
        #[test]
        fn the_shell_s_words_bite() {
            assert_ne!(shell_words("Usage: k2 mail", "K5", "k5"), "Usage: k2 mail");
            assert_ne!(shell_words("off|custom|manager|k2)", "K5", "k5"), "off|custom|manager|k5)");
        }

        /// The Python twin (`scripts/brand/shell_words.py`, which
        /// `scripts/build-cli.sh --brand` and `check-no-bash.py` use) makes
        /// the same bytes from all of `cli/k2`, in any brand's build.
        #[test]
        fn the_shell_s_words_are_the_python_s() {
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let cli = std::fs::read_to_string(root.join("cli/k2")).expect("cli/k2");
            for (product, cli_name, prefix, zone, login) in [
                ("K5", "k5", "dev.k5", "k5.dev", "K5 Connect"),
                ("Globex Desk", "xy", "example.globex.desk", "box.desk.example.invalid", "Globex Account"),
                // tests/fixtures/brand/ob: a sign-in's name with an apostrophe.
                ("Brightwater Desk", "bw", "invalid.example.brightwater.desk", "box.brightwater.example.invalid", "O'Brien Account"),
            ] {
                let mut py = std::process::Command::new("python3")
                    .arg(root.join("scripts/brand/shell_words.py"))
                    .args(["--names", product, cli_name, prefix, zone, login])
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .spawn()
                    .expect("run python3 scripts/brand/shell_words.py");
                let mut stdin = py.stdin.take().expect("stdin");
                let text = cli.clone();
                let writer = std::thread::spawn(move || {
                    use std::io::Write as _;
                    stdin.write_all(text.as_bytes()).expect("write cli/k2");
                });
                let out = py.wait_with_output().expect("shell_words.py");
                writer.join().expect("writer");
                assert!(out.status.success(), "shell_words.py --names {product} {cli_name}");
                let got = shell_ids(&shell_copy_login(&cli, product, cli_name, login), prefix, zone);
                let want = String::from_utf8(out.stdout).expect("utf8");
                if got != want {
                    let line = got.lines().zip(want.lines()).position(|(a, b)| a != b);
                    panic!("Rust and Python differ for {product}/{cli_name}, first at line {line:?}");
                }
                assert_ne!(got, cli, "{product}: no word changed");
            }
        }

        #[test]
        fn at_most_one_half_and_only_ours() {
            assert!(!(SERVE && RECEIVE), "a build never carries both halves");
            assert!(same("k2", "k2") && !same("k2", "k5") && !same("k2", "k22") && !same("", "k2"));
            if SERVE {
                assert_eq!(crate::BRAND_ID, "k2");
            }
            if RECEIVE {
                assert_eq!(crate::BRAND_ID, "k5");
                assert!(crate::install::TAKEOVER);
            }
            if crate::BRAND_ID != "k2" && crate::BRAND_ID != "k5" {
                assert!(!SERVE && !RECEIVE, "a partner brand carries neither half");
            }
        }
    }
}

/// The reserved-label rule (`reserved.rs`), shared with the brand file's
/// reader.
mod reserved;

/// A label no server of this brand may take, as the shared control plane
/// decides it: the apex (`""` or `@`), a leading `_`, fewer than 3
/// characters, all digits, the `turn-` prefix, one of the control plane's
/// [`RESERVED_LABELS`], or one of this brand's own extras
/// ([`zones::RESERVED`]).
pub fn label_is_reserved(label: &str) -> bool {
    reserved::reserved_in(label, RESERVED_LABELS, zones::RESERVED)
}

/// Whether a bare label that [`label_is_reserved`] holds is refused as a
/// server (a peer to dial, a ticket's controller): in a brand that isn't
/// ours, and in our brand whose box zone is not k2.dev (brand k5's k5.dev,
/// a zone with no servers older than the rule). Brand k2 keeps k2.dev's
/// labels as they were.
pub const REFUSES_RESERVED_LABELS: bool = !IS_OURS || !zones::FIRST_ZONE;

#[cfg(test)]
mod brand_file;

#[cfg(test)]
mod tests {
    use super::*;

    /// The tray icon built in: brand k2's is resources/tray-icon.png byte
    /// for byte; brand k5's is its blocks-only menu bar mark, never K2's.
    #[test]
    fn the_tray_icon_is_the_brands_own() {
        let k2: &[u8] = include_bytes!("../../../resources/tray-icon.png");
        let k5: &[u8] = include_bytes!("../../../brand/k5/icons/menubar/k5-template-blocks-22@2x.png");
        match BRAND_ID {
            "k2" => assert!(tray::ICON_PNG == k2, "brand k2's tray icon is not resources/tray-icon.png"),
            "k5" => assert!(tray::ICON_PNG == k5, "brand k5's tray icon is not its menubar/k5-template-blocks-22@2x.png"),
            _ => assert!(tray::ICON_PNG != k2, "brand {BRAND_ID} compiles in K2's tray icon"),
        }
        assert_eq!(&tray::ICON_PNG[12..16], b"IHDR");
        assert_eq!(&tray::ICON_PNG[16..24], &[0, 0, 0, 44, 0, 0, 0, 44], "the tray icon is 44x44");
    }

    #[test]
    fn the_name_and_every_alias_have_the_command_shape() {
        assert!(brand_file::is_command_name(CLI_NAME), "{CLI_NAME:?}");
        for alias in CLI_ALIASES {
            assert!(brand_file::is_command_name(alias), "{alias:?}");
        }
    }

    #[test]
    fn no_alias_is_the_name_and_none_repeats() {
        for (i, alias) in CLI_ALIASES.iter().enumerate() {
            assert_ne!(*alias, CLI_NAME, "an alias is the command's own name");
            assert!(
                !CLI_ALIASES[..i].contains(alias),
                "{alias:?} is listed twice"
            );
        }
    }

    #[test]
    fn the_two_alias_lists_name_the_same_names_in_order() {
        let from_modes: Vec<&str> = CLI_ALIAS_MODES.iter().map(|(name, _)| *name).collect();
        assert_eq!(from_modes, CLI_ALIASES);
    }

    #[test]
    fn macros_and_consts_agree() {
        assert_eq!(cli_name!(), CLI_NAME);
        assert_eq!(product_name!(), PRODUCT_NAME);
        assert_eq!(login_name!(), LOGIN_NAME);
        assert_eq!(LOGIN_NAME, names::LOGIN);
        assert_eq!(box_zone!(), zones::LABEL);
        assert_eq!(app_zone!(), zones::APP);
        assert_eq!(site_host!(), links::SITE_HOST);
        assert!(!PRODUCT_NAME.is_empty());
        assert!(!BRAND_ID.is_empty());
    }

    /// Reserved labels are refused as servers in every brand but k2: a
    /// partner's, and brand k5's k5.dev (a new zone); brand k2's k2.dev
    /// keeps its older labels.
    #[test]
    fn brand_rule_reserved_labels_are_refused_off_k2_dev() {
        assert_eq!(zones::FIRST_ZONE, zones::LABEL == brand_file::hosts::OUR_ZONES[0]);
        assert_eq!(REFUSES_RESERVED_LABELS, !IS_OURS || !zones::FIRST_ZONE);
        match BRAND_ID {
            "k2" => assert!(!REFUSES_RESERVED_LABELS && zones::FIRST_ZONE),
            "k5" => {
                assert!(REFUSES_RESERVED_LABELS && !zones::FIRST_ZONE);
                assert!(label_is_reserved("www") && label_is_reserved("app"), "k5.dev's www and app are no server's");
                assert!(!label_is_reserved("zoe"));
            }
            "xy" => assert!(REFUSES_RESERVED_LABELS),
            _ => {}
        }
    }

    /// A build from this repo's own brand/<id> is ours exactly when the id
    /// is one of ours (under K2_BRAND_DIR=brand/xy it is not).
    #[test]
    fn is_ours_is_the_brand_ids() {
        assert_eq!(IS_OURS, brand_file::ours::OUR_IDS.contains(&BRAND_ID));
    }

    /// The compiled install tokens are the generator's: the PATH markers
    /// from the product's name, the earlier form from the command's, the
    /// files and paths from the command's (any brand: these tests also run
    /// under `K2_BRAND_DIR`).
    #[test]
    fn the_install_tokens_are_built_from_the_names() {
        let (begin, end) = brand_file::path_markers(PRODUCT_NAME);
        assert_eq!(
            (PATH_BLOCK_BEGIN, PATH_BLOCK_END),
            (begin.as_str(), end.as_str())
        );
        let earlier: Vec<(String, String)> = PATH_BLOCK_EARLIER
            .iter()
            .map(|(b, e)| (b.to_string(), e.to_string()))
            .collect();
        assert_eq!(earlier, brand_file::earlier_markers(PRODUCT_NAME, CLI_NAME));
        for (b, _) in PATH_BLOCK_EARLIER {
            assert_ne!(
                *b, PATH_BLOCK_BEGIN,
                "an earlier form is not the current one"
            );
        }
        let own = brand_file::install_tokens(CLI_NAME);
        assert_eq!(FISH_CONF, own.fish_conf);
        assert_eq!(SYSTEM_CLI_PATH, brand_file::system_cli_path(CLI_NAME));
        assert!(PATH_BLOCK_BEGIN.starts_with("# >>> ") && PATH_BLOCK_END.starts_with("# <<< "));
    }

    /// RETIRED is the aliases in mode notice or tombstone, in order, each
    /// with its own tokens; a silent alias is not there.
    #[test]
    fn retired_is_the_retiring_aliases_with_their_tokens() {
        let want: Vec<&str> = CLI_ALIAS_MODES
            .iter()
            .filter(|(_, mode)| matches!(mode, AliasMode::Notice | AliasMode::Tombstone))
            .map(|(name, _)| *name)
            .collect();
        let got: Vec<&str> = RETIRED.iter().map(|r| r.name).collect();
        assert_eq!(got, want);
        for r in RETIRED {
            let t = brand_file::install_tokens(r.name);
            assert_eq!(
                (r.block_begin, r.block_end, r.fish_conf),
                (
                    t.block_begin.as_str(),
                    t.block_end.as_str(),
                    t.fish_conf.as_str()
                ),
                "{}",
                r.name
            );
            assert_ne!(
                r.block_begin, PATH_BLOCK_BEGIN,
                "{} has the command's own marker",
                r.name
            );
        }
    }

    /// The reserved labels are the control plane's: the compiled list is
    /// the names vectors' `reservedLabels`, every `reserved-` case's label
    /// is reserved and every `-not-reserved` case's is not, every
    /// `reservedChecks` entry gives its answer, and the rules (the apex, a
    /// leading `_`, fewer than 3 characters, all digits, `turn-`) and the
    /// brand's extras hold. In any brand.
    #[test]
    fn brand_rule_reserved_labels_follow_the_control_plane() {
        let doc: serde_json::Value =
            serde_json::from_str(include_str!("../data/names-vectors.json")).expect("the names vectors are JSON");
        let list: Vec<&str> = doc["reservedLabels"]
            .as_array()
            .expect("a reservedLabels list")
            .iter()
            .map(|v| v.as_str().expect("a label"))
            .collect();
        assert_eq!(RESERVED_LABELS, list.as_slice());
        let (mut yes, mut no) = (0, 0);
        for c in doc["cases"].as_array().expect("a cases list") {
            let name = c["name"].as_str().expect("a case name");
            let label = || c["subdomain"]["label"].as_str().unwrap_or_else(|| panic!("{name}: no label"));
            if name.ends_with("-not-reserved") {
                assert!(!label_is_reserved(label()), "{name}");
                no += 1;
            } else if name.starts_with("reserved-") {
                assert!(label_is_reserved(label()), "{name}");
                yes += 1;
            }
        }
        assert!(yes >= 4 && no >= 1, "the reserved cases: {yes} reserved, {no} not");
        let checks: &[serde_json::Value] = doc.get("reservedChecks").map(|v| v.as_array().expect("reservedChecks is a list").as_slice()).unwrap_or(&[]);
        assert_eq!(checks.len(), RESERVED_CHECKS, "the reservedChecks entries the pinned copy holds");
        for c in checks {
            let label = c["label"].as_str().expect("a label");
            let want = c["reserved"].as_bool().expect("reserved is true or false");
            assert_eq!(label_is_reserved(label), want, "reservedChecks {label:?}");
        }
        for l in ["", "@", "_dmarc", "_domainkey", "_x", "www", "mail", "b", "b1", "42", "2024", "turn-alice", "WWW"] {
            assert!(label_is_reserved(l), "{l:?}");
        }
        for l in ["turnip", "box1", "alex", "turn"] {
            assert!(!label_is_reserved(l) || zones::RESERVED.contains(&l), "{l:?}");
        }
        for e in zones::RESERVED {
            assert!(label_is_reserved(e), "the brand's extra {e:?}");
        }
        assert!(reserved::reserved_in("shop", RESERVED_LABELS, &["shop"]));
        assert!(!reserved::reserved_in("shop", RESERVED_LABELS, &[]));
        if IS_OURS {
            assert!(zones::RESERVED.is_empty(), "ours hold no extras: {:?}", zones::RESERVED);
        }
    }

    /// The `reservedChecks` entries in the pinned names vectors. Moves with
    /// the copy and its pin, in one change.
    const RESERVED_CHECKS: usize = 15;

    /// The macros still work inside `concat!` in a `const`.
    #[test]
    fn the_macros_build_const_sentences() {
        const LINE: &str = concat!("run ", cli_name!(), " msg in ", product_name!());
        assert_eq!(LINE, format!("run {CLI_NAME} msg in {PRODUCT_NAME}"));
    }

    /// The other fields keep the shapes the reader checked, in any brand.
    #[test]
    fn the_compiled_fields_have_their_shapes() {
        assert!(brand_file::is_domain(zones::LABEL), "{}", zones::LABEL);
        assert!(brand_file::is_domain(zones::APP), "{}", zones::APP);
        assert_ne!(zones::APP, zones::LABEL, "the sign-in edge's zone is its own");
        assert!(zones::NAMESERVERS.len() >= 2, "{:?}", zones::NAMESERVERS);
        for ns in zones::NAMESERVERS {
            assert!(brand_file::is_domain(ns), "{ns}");
        }
        assert!(!zones::EDGE_KEYS.is_empty());
        for k in zones::EDGE_KEYS {
            assert!(brand_file::hosts::is_edge_kid(k.kid), "{k:?}");
            assert_eq!(k.pubkey.len(), 44, "{k:?} is standard base64 of 32 bytes");
        }
        // The claim keys: none in ours; never a sign-in edge key.
        if IS_OURS {
            assert!(control::CLAIM_KEYS.is_empty(), "{:?}", control::CLAIM_KEYS);
        }
        for k in control::CLAIM_KEYS {
            assert!(brand_file::hosts::is_edge_kid(k.kid), "{k:?}");
            assert_eq!(k.pubkey.len(), 44, "{k:?} is standard base64 of 32 bytes");
            assert!(
                !zones::EDGE_KEYS.iter().any(|e| e.kid == k.kid || e.pubkey == k.pubkey),
                "{k:?} is a sign-in edge key"
            );
        }
        // The account database bases: exact origins, today's three in ours,
        // none under k2.dev in a brand that isn't ours.
        for v in control::ACCOUNT_DB {
            assert!(brand_file::hosts::is_origin(v), "{v}");
            assert!(IS_OURS || !brand_file::hosts::names_k2_dev(v), "{v}");
        }
        if let Some(k) = control::ACCOUNT_DB_ANON_KEY {
            assert!(brand_file::hosts::is_anon_key(k), "{k}");
            assert!(brand_file::hosts::anon_key::has_anon_role(k), "the compiled key carries the anon role");
        }
        if IS_OURS {
            assert!(control::ACCOUNT_DB_ANON_KEY.is_some(), "ours carry the anon key");
            assert_eq!(
                control::ACCOUNT_DB,
                ["https://ttgcalfrzzgkxnfepkiu.supabase.co", "https://db.k5.dev", "https://db.k2.dev"]
            );
        }
        assert_eq!(links::SITE_HOST, brand_file::hosts::url_host(links::SITE));
        assert!(brand_file::is_domain(links::SITE_HOST), "{}", links::SITE_HOST);
        if let Some(url) = feeds::APP_UPDATES {
            assert!(brand_file::is_https_url(url), "{url}");
        }
        assert!(
            brand_file::is_domain(control::RELAY_HOST),
            "{}",
            control::RELAY_HOST
        );
        for url in [
            control::CONNECT,
            control::CERT,
            control::PUSH,
            control::RELAY_LIST,
            control::WEB_API,
            feeds::DAEMON,
            feeds::DOWNLOADS,
            links::SITE,
            links::REPO,
        ] {
            assert!(brand_file::is_https_url(url), "{url}");
        }
        for url in [
            links::SUPPORT_URL,
            links::TERMS,
            links::PRIVACY,
            links::DASHBOARD,
            links::FEEDBACK,
        ]
        .into_iter()
        .flatten()
        {
            assert!(brand_file::is_https_url(url), "{url}");
        }
        for name in [
            names::SHORT,
            names::COMPANY,
            names::LOCKUP,
            names::SERVER,
            names::LOGIN,
            mail::SYSTEM_FROM_NAME,
            sew::CALL_NAME,
            agent::SERVER_NAME,
        ] {
            assert!(!name.is_empty() && name.trim() == name, "{name:?}");
        }
        assert!(
            mail::SYSTEM_FROM.contains('@')
                && links::SUPPORT_EMAIL.contains('@')
                && links::CONTACT_EMAIL.contains('@')
        );
        // `{server}` is the box's own name; any other brace is a typo.
        let domain = mail::SYSTEM_FROM.rsplit('@').next().expect("a domain");
        assert!(
            domain == brand_file::SERVER_SLOT || brand_file::is_domain(domain),
            "{}",
            mail::SYSTEM_FROM
        );
        assert!(brand_file::is_home_name(machine::HOME_DIR_NAME), "{}", machine::HOME_DIR_NAME);
        assert!(brand_file::is_command_name(machine::BINARY_PREFIX));
        assert!(brand_file::is_command_name(machine::UNIT_PREFIX));
    }

    /// The compiled ids are the generator's, made from the compiled bundle
    /// id (any brand: these tests also run under `K2_BRAND_DIR`).
    #[test]
    fn the_compiled_ids_are_made_from_the_bundle_id() {
        let want = brand_file::Ids::from_bundle(ids::APP);
        assert_eq!(ids::PREFIX, want.prefix);
        let helpers: Vec<&str> = want.helpers.iter().map(|(_, v)| v.as_str()).collect();
        assert_eq!(ids::HELPERS, helpers.as_slice());
        assert_eq!(
            [ids::DAEMON, ids::SCREEN, ids::PTYD, ids::EXPORT, ids::DECKRENDER, ids::SCENERENDER, ids::CLI],
            helpers.as_slice()
        );
        let labels: Vec<&str> = want.launchd.iter().map(|(_, v)| v.as_str()).collect();
        assert_eq!(ids::LAUNCHD_LABELS, labels.as_slice());
        assert_eq!(
            [
                ids::LAUNCHD_DAEMON,
                ids::LAUNCHD_MENUBAR,
                ids::LAUNCHD_HEARTBEAT,
                ids::LAUNCHD_DESKD,
                ids::LAUNCHD_CLAUDE_AUTH
            ],
            labels.as_slice()
        );
        let services: Vec<&str> = want.keychain.iter().map(|(_, v)| v.as_str()).collect();
        assert_eq!(ids::KEYCHAIN_SERVICES, services.as_slice());
        assert_eq!(
            [
                ids::KEYCHAIN_VAULT,
                ids::KEYCHAIN_CONNECT_ACCOUNT,
                ids::KEYCHAIN_CONNECT_HOST_TOKEN,
                ids::KEYCHAIN_CONNECT_HOST_PASSWORD,
                ids::KEYCHAIN_VOICE_DEVICE
            ],
            services.as_slice()
        );
        assert_eq!(ids::POWER_HELPER, want.power_helper);
        assert_eq!(ids::POWER_HELPER_PATH, want.power_helper_path);
        assert_eq!(ids::POWER_HOLD_STATE_PATH, want.power_hold_state_path);
        assert_eq!(ids::POWER_SUDOERS_PATH, want.power_sudoers_path);
        assert_eq!(ids::WIN_RUN_VALUE, format!("{PRODUCT_NAME} Daemon"));
        assert_eq!(ids::DAEMON_APP, format!("{PRODUCT_NAME} Daemon.app"));
        assert_eq!(ids::SCREEN_APP, format!("{PRODUCT_NAME} Screen.app"));
        assert_eq!(ids::CLI, brand_file::cli_id(ids::APP));
        assert_eq!(ids::K2SO_LEGACY, ids::PREFIX == "dev.k2");
        assert_eq!(package::AUTO_UPDATE, package::UPDATE_FEED.is_some());
        if let Some(feed) = package::UPDATE_FEED {
            assert!(brand_file::is_https_url(feed), "{feed}");
        }
        let off = machine::PORT_OFFSET;
        assert!(off == 0 || (4..=brand_file::PORT_OFFSET_MAX).contains(&off), "{off}");
    }

    /// A helper's name is the command's name, a dash and the part, as a
    /// literal a `const` can hold.
    #[test]
    fn helper_names_are_the_command_a_dash_and_the_part() {
        const AGENT: &str = helper_name!("agent");
        assert_eq!(AGENT, format!("{CLI_NAME}-agent"));
        assert_eq!(helper_name!("ptyd"), format!("{CLI_NAME}-ptyd"));
        assert_eq!(
            concat!("/usr/bin/", helper_name!("daemon")),
            format!("/usr/bin/{CLI_NAME}-daemon")
        );
    }
}
