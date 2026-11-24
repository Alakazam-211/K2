//! How the shell's `python3` reads its stdin and writes its stdout and
//! stderr, from the environment and this machine's locales, by CPython's
//! own start-up rules (3.7 to 3.14; `Python/preconfig.c` and
//! `Python/initconfig.c`):
//!
//! 1. The `LC_CTYPE` locale is the first of `LC_ALL`, `LC_CTYPE` and
//!    `LANG` that is set and not empty, else C. A name this machine
//!    doesn't have leaves C (`setlocale` fails).
//! 2. `PYTHONUTF8=1` turns the UTF-8 mode on, `0` off; unset, it is on in
//!    the C or POSIX locale.
//! 3. In the C locale, with `LC_ALL` unset and `PYTHONCOERCECLOCALE` not
//!    `0`, Python takes the first of `C.UTF-8`, `C.utf8` and `UTF-8` this
//!    machine has instead (locale coercion).
//! 4. The streams' encoding: UTF-8 in the UTF-8 mode, else the locale's
//!    codeset. Their error handler (stdin, stdout): `surrogateescape` in
//!    the UTF-8 mode or in C, POSIX or a coercion name, else `strict`.
//! 5. `PYTHONIOENCODING=enc[:errors]` sets both; an encoding with no
//!    errors part means `strict`.
//! 6. stderr always uses `backslashreplace`.
//!
//! The outcome is one of three ways the binary reads and writes
//! ([`Decode`]): UTF-8 with stand-ins for bad bytes, strict UTF-8, or
//! Latin-1 (every byte one character; a character past U+00FF can't be
//! written). Any other encoding is [`Unread::Codec`]: the binary refuses
//! the command ([`refusal`]), as K2 ruled.
//!
//! Python 3.15 turns the UTF-8 mode on by default (PEP 686): there a
//! Latin-1 locale reads as UTF-8. The binary can't see the version
//! without starting Python, so it follows 3.7 to 3.14: the named
//! difference `python-utf8-default` in `scripts/cli-parity.sh`.
//!
//! Other `PYTHON*` settings: those that can't change what a
//! non-interactive `python3 -c` run prints ([`IGNORED`]) are ignored. Any
//! other is [`Unread::Python`]: the shell's, as before (lane step 3).

use crate::offline::Env;
use std::ffi::OsStr;

/// How the shell's Python reads its stdin and writes its stdout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decode {
    /// UTF-8, `strict`: bytes that are not UTF-8 are an error.
    Strict,
    /// UTF-8, `surrogateescape` (the UTF-8 mode, or C, POSIX or a
    /// coercion name): such bytes are kept as stand-ins, which JSON reads
    /// like any other character.
    Lossy,
    /// Latin-1: each byte is the character of that number, and a
    /// character past U+00FF raises `UnicodeEncodeError` on stdout (on
    /// stderr it is written `\uXXXX`).
    Latin1,
}

/// Why the binary can't follow the shell's Python here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unread {
    /// An encoding (or error handler) the binary doesn't have: the
    /// command is refused ([`refusal`]). The text is the encoding's name.
    Codec(String),
    /// A `PYTHON*` setting that may change what Python prints (or stop
    /// it starting): the shell's.
    Python,
}

/// `PYTHON*` settings that can't change the bytes a non-interactive
/// `python3 -c '...'` run prints: bytecode files, the hash seed (the
/// readers keep no set order), the module path's first entry (no
/// module is looked up in the working folder), the user site, buffering,
/// the start-up file and the history (interactive only), the fault
/// handler (fatal signals only), `breakpoint()` (never called) and the
/// two that only Windows reads.
pub const IGNORED: &[&str] = &[
    "PYTHONDONTWRITEBYTECODE",
    "PYTHONHASHSEED",
    "PYTHONSAFEPATH",
    "PYTHONNOUSERSITE",
    "PYTHONUNBUFFERED",
    "PYTHONPYCACHEPREFIX",
    "PYTHONSTARTUP",
    "PYTHONFAULTHANDLER",
    "PYTHONBREAKPOINT",
    "PYTHON_HISTORY",
    "PYTHON_BASIC_REPL",
    "PYTHONLEGACYWINDOWSFSENCODING",
    "PYTHONLEGACYWINDOWSSTDIO",
];

/// The three this module reads.
const READ: &[&str] = &["PYTHONIOENCODING", "PYTHONUTF8", "PYTHONCOERCECLOCALE"];

/// Python's locale coercion names, in its order.
const COERCION: [&str; 3] = ["C.UTF-8", "C.utf8", "UTF-8"];

/// A locale this machine has, by its codeset (`nl_langinfo(CODESET)`).
pub type Lookup<'a> = &'a dyn Fn(&[u8]) -> Option<String>;

/// [`decode_with`] on this machine's locales.
pub fn decode(env: &Env) -> Result<Decode, Unread> {
    decode_with(env, &codeset)
}

/// How the shell's Python reads and writes in `env`, `lookup` giving the
/// codeset of each locale the machine has.
pub fn decode_with(env: &Env, lookup: Lookup<'_>) -> Result<Decode, Unread> {
    resolve_with(env, lookup).map(|r| r.stdio)
}

/// What the shell's Python does in `env`: its streams, and how it reads
/// its arguments, its environment and file names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resolved {
    pub stdio: Decode,
    /// Arguments and file names read as Latin-1: a Latin-1 locale out of
    /// the UTF-8 mode, off macOS (where they are always UTF-8).
    pub argv_latin1: bool,
}

/// [`resolve_with`] on this machine's locales.
pub fn resolve(env: &Env) -> Result<Resolved, Unread> {
    resolve_with(env, &codeset)
}

/// [`Resolved`] in `env`, `lookup` as for [`decode_with`].
pub fn resolve_with(env: &Env, lookup: Lookup<'_>) -> Result<Resolved, Unread> {
    for name in env.names_starting("PYTHON") {
        if !READ.contains(&name) && !ignored(name, env.get(name)) {
            return Err(Unread::Python);
        }
    }
    let var = |n: &str| env.get(n).filter(|v| !v.is_empty());
    let utf8_mode = match var("PYTHONUTF8").map(OsStr::as_encoded_bytes) {
        None => None,
        Some(b"1") => Some(true),
        Some(b"0") => Some(false),
        // Python stops: "invalid PYTHONUTF8 environment variable value".
        Some(_) => return Err(Unread::Python),
    };
    let coerce = var("PYTHONCOERCECLOCALE").map(OsStr::as_encoded_bytes);
    // The LC_CTYPE locale's name and codeset; C when the machine lacks it.
    let mut ctype: Vec<u8> = b"C".to_vec();
    let mut codeset = String::from("ANSI_X3.4-1968");
    if let Some(name) = ["LC_ALL", "LC_CTYPE", "LANG"].iter().find_map(|n| var(n)) {
        if let Some(set) = lookup(name.as_encoded_bytes()) {
            ctype = name.as_encoded_bytes().to_vec();
            codeset = set;
        }
    }
    let c_like = |n: &[u8]| n == b"C" || n == b"POSIX";
    let utf8_mode = utf8_mode.unwrap_or_else(|| c_like(&ctype));
    if c_like(&ctype) && var("LC_ALL").is_none() && coerce != Some(&b"0"[..]) {
        if let Some((target, set)) = COERCION
            .iter()
            .find_map(|t| lookup(t.as_bytes()).map(|s| (t, s)))
        {
            if coerce == Some(&b"warn"[..]) {
                // Python says so on stderr.
                return Err(Unread::Python);
            }
            ctype = target.as_bytes().to_vec();
            codeset = set;
        }
    }
    let argv_latin1 =
        !utf8_mode && !cfg!(target_os = "macos") && codec(&codeset) == Some(Codec::Latin1);
    let (mut enc, mut errors) = if utf8_mode {
        ("utf-8".to_string(), "surrogateescape".to_string())
    } else {
        let named = c_like(&ctype) || COERCION.iter().any(|t| t.as_bytes() == ctype);
        let errors = if named { "surrogateescape" } else { "strict" };
        (codeset, errors.to_string())
    };
    if let Some(io) = var("PYTHONIOENCODING") {
        let io = io.to_str().ok_or(Unread::Python)?;
        let (e, er) = match io.split_once(':') {
            Some((e, er)) => (e, Some(er)),
            None => (io, None),
        };
        if !e.is_empty() {
            enc = e.to_string();
            errors = "strict".to_string();
        }
        if let Some(er) = er.filter(|er| !er.is_empty()) {
            errors = er.to_string();
        }
    }
    let lossy = errors == "surrogateescape";
    let stdio = match codec(&enc) {
        Some(Codec::Utf8) if lossy => Decode::Lossy,
        Some(Codec::Utf8) if errors == "strict" => Decode::Strict,
        // Latin-1 decodes every byte; on stdout a stand-in can't come up,
        // so both handlers write the same.
        Some(Codec::Latin1) if lossy || errors == "strict" => Decode::Latin1,
        _ => return Err(Unread::Codec(enc)),
    };
    Ok(Resolved { stdio, argv_latin1 })
}

/// `bytes.decode("latin-1")`: each byte the character of that number.
pub fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|b| char::from(*b)).collect()
}

/// Whether a `PYTHON*` setting is one of [`IGNORED`], with a value Python
/// starts with.
fn ignored(name: &str, value: Option<&OsStr>) -> bool {
    if !IGNORED.contains(&name) {
        return false;
    }
    if name != "PYTHONHASHSEED" {
        return true;
    }
    // "random" or 0 to 4294967295; anything else stops Python.
    match value.and_then(OsStr::to_str) {
        Some("" | "random") => true,
        Some(n) => {
            n.bytes().all(|b| b.is_ascii_digit())
                && n.parse::<u64>().is_ok_and(|v| v <= u64::from(u32::MAX))
        }
        None => false,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Codec {
    Utf8,
    Latin1,
}

/// The codec an encoding name is, by Python's `encodings` lookup
/// (`normalize_encoding`, lower case, then the alias table), for the two
/// the binary has. glibc's names for them (`UTF-8`, `ISO-8859-1`) and
/// macOS's (`ISO8859-1`) are among the aliases.
fn codec(name: &str) -> Option<Codec> {
    // normalize_encoding: runs of characters that are not alphanumeric
    // or a dot become one `_`, none at either end; only ASCII is kept.
    let mut norm = String::new();
    let mut gap = false;
    for c in name.chars() {
        if c.is_alphanumeric() || c == '.' {
            if gap && !norm.is_empty() {
                norm.push('_');
            }
            gap = false;
            if c.is_ascii() {
                norm.push(c.to_ascii_lowercase());
            }
        } else {
            gap = true;
        }
    }
    let norm = norm.replace('.', "_");
    match norm.as_str() {
        "utf_8" | "u8" | "utf" | "utf8" | "utf8_ucs2" | "utf8_ucs4" | "cp65001" => {
            Some(Codec::Utf8)
        }
        "latin_1" | "8859" | "cp819" | "csisolatin1" | "ibm819" | "iso8859" | "iso8859_1"
        | "iso_8859_1" | "iso_8859_1_1987" | "iso_ir_100" | "l1" | "latin" | "latin1" => {
            Some(Codec::Latin1)
        }
        _ => None,
    }
}

/// The codeset of the locale `name` for `LC_CTYPE`, when this machine has
/// it: `newlocale`, then `nl_langinfo(CODESET)` under it on this thread
/// only (`uselocale`), so the process's own locale never changes.
#[cfg(unix)]
pub fn codeset(name: &[u8]) -> Option<String> {
    let name = std::ffi::CString::new(name).ok()?;
    // SAFETY: a fresh locale object, used on this thread and freed before
    // returning; the thread's previous locale is put back first.
    unsafe {
        let loc = libc::newlocale(libc::LC_CTYPE_MASK, name.as_ptr(), std::ptr::null_mut());
        if loc.is_null() {
            return None;
        }
        let old = libc::uselocale(loc);
        let p = libc::nl_langinfo(libc::CODESET);
        let set =
            (!p.is_null()).then(|| std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned());
        libc::uselocale(old);
        libc::freelocale(loc);
        set
    }
}

/// Off Unix the shell's Python is never known ([`crate::python`]).
#[cfg(not(unix))]
pub fn codeset(_name: &[u8]) -> Option<String> {
    None
}

/// [`decode`] for a command: the way to read, or how the command ends
/// before anything is sent: `Some` the refusal ([`refusal`]), `None` the
/// shell's.
pub fn decide(env: &Env) -> Result<Decode, Option<crate::exit::Exit>> {
    match decode(env) {
        Ok(d) => Ok(d),
        Err(Unread::Codec(name)) => Err(Some(refusal(&name))),
        Err(Unread::Python) => Err(None),
    }
}

/// Whether a secret read from stdin is refused (K2's ruling): under a
/// locale that isn't UTF-8 the shell's Python would send other
/// characters than the ones typed, so a secret that isn't ASCII is
/// never sent ([`secret_refusal`]). ASCII reads the same either way.
pub fn secret_refused(decode: Decode, secret: &[u8]) -> bool {
    decode == Decode::Latin1 && !secret.is_ascii()
}

/// The refusal for such a secret (`what`: "password" or "token"): one
/// line that never shows the secret, exit 2.
pub fn secret_refusal(what: &str) -> crate::exit::Exit {
    crate::out::stderr_line(&secret_refusal_line(what));
    crate::exit::Exit::Usage
}

/// [`secret_refusal`]'s line.
pub fn secret_refusal_line(what: &str) -> String {
    format!(
        "Error: this {what} has non-ASCII characters and this terminal's locale isn't UTF-8, \
         so {} can't be sure which characters you typed. Use a UTF-8 locale (for example \
         LANG=C.UTF-8) and try again.",
        k2_client::brand::PRODUCT_NAME
    )
}

/// The refusal for an encoding the binary doesn't have (K2's ruling):
/// one line, exit 2, nothing sent.
pub fn refusal(name: &str) -> crate::exit::Exit {
    crate::out::stderr_line(&refusal_line(name));
    crate::exit::Exit::Usage
}

/// [`refusal`]'s line.
pub fn refusal_line(name: &str) -> String {
    format!(
        "Error: {} can't read this locale's encoding ({name}); use a UTF-8 locale",
        k2_client::brand::CLI_NAME
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine with these locales.
    fn has(names: &'static [(&'static str, &'static str)]) -> impl Fn(&[u8]) -> Option<String> {
        move |n: &[u8]| {
            names
                .iter()
                .find(|(l, _)| l.as_bytes() == n)
                .map(|(_, s)| s.to_string())
        }
    }

    const LINUX: &[(&str, &str)] = &[
        ("C", "ANSI_X3.4-1968"),
        ("POSIX", "ANSI_X3.4-1968"),
        ("C.UTF-8", "UTF-8"),
        ("C.utf8", "UTF-8"),
        ("en_US.UTF-8", "UTF-8"),
        ("en_US.ISO-8859-1", "ISO-8859-1"),
        ("ru_RU.KOI8-R", "KOI8-R"),
    ];

    fn on(pairs: &[(&str, &str)]) -> Result<Decode, Unread> {
        decode_with(&Env::of(pairs), &has(LINUX))
    }

    fn bare(pairs: &[(&str, &str)]) -> Result<Decode, Unread> {
        decode_with(&Env::of(pairs), &has(&[("C", "ANSI_X3.4-1968")]))
    }

    #[test]
    fn the_locale_says_how_python_reads() {
        assert_eq!(on(&[]), Ok(Decode::Lossy));
        assert_eq!(on(&[("LC_ALL", "C")]), Ok(Decode::Lossy));
        assert_eq!(on(&[("LANG", "POSIX")]), Ok(Decode::Lossy));
        assert_eq!(
            on(&[("LC_ALL", ""), ("LANG", "en_US.UTF-8")]),
            Ok(Decode::Strict)
        );
        assert_eq!(on(&[("LC_ALL", "C.UTF-8")]), Ok(Decode::Lossy));
        assert_eq!(on(&[("LC_ALL", "C.utf8")]), Ok(Decode::Lossy));
        assert_eq!(on(&[("LANG", "en_US.ISO-8859-1")]), Ok(Decode::Latin1));
        assert_eq!(on(&[("LC_CTYPE", "en_US.ISO-8859-1")]), Ok(Decode::Latin1));
        assert_eq!(
            on(&[("LC_ALL", "en_US.ISO-8859-1"), ("LANG", "C")]),
            Ok(Decode::Latin1)
        );
        assert_eq!(
            on(&[("LC_ALL", "C"), ("LANG", "en_US.ISO-8859-1")]),
            Ok(Decode::Lossy)
        );
        assert_eq!(
            on(&[("LANG", "ru_RU.KOI8-R")]),
            Err(Unread::Codec("KOI8-R".into()))
        );
    }

    #[test]
    fn a_locale_the_machine_lacks_reads_as_c() {
        // Not there: C, then the UTF-8 mode (LC_ALL set: no coercion).
        for v in ["LC_ALL", "LC_CTYPE", "LANG"] {
            assert_eq!(on(&[(v, "de_DE.ISO8859-15")]), Ok(Decode::Lossy), "{v}");
            assert_eq!(on(&[(v, "c.utf-8")]), Ok(Decode::Lossy), "{v}");
        }
        assert_eq!(on(&[("LANG", "en_US.UTF-8")]), Ok(Decode::Strict));
        assert_eq!(bare(&[("LANG", "en_US.UTF-8")]), Ok(Decode::Lossy));
    }

    #[test]
    fn python_s_own_settings() {
        assert_eq!(on(&[("PYTHONIOENCODING", "latin-1")]), Ok(Decode::Latin1));
        assert_eq!(on(&[("PYTHONIOENCODING", "ISO8859-1")]), Ok(Decode::Latin1));
        assert_eq!(on(&[("PYTHONIOENCODING", "utf-8")]), Ok(Decode::Strict));
        assert_eq!(
            on(&[("PYTHONIOENCODING", "UTF8:surrogateescape")]),
            Ok(Decode::Lossy)
        );
        assert_eq!(
            on(&[("PYTHONIOENCODING", ":surrogateescape")]),
            Ok(Decode::Lossy)
        );
        assert_eq!(on(&[("PYTHONIOENCODING", ":strict")]), Ok(Decode::Strict));
        assert_eq!(on(&[("PYTHONIOENCODING", "")]), Ok(Decode::Lossy));
        assert_eq!(
            on(&[("PYTHONIOENCODING", "utf-8:replace")]),
            Err(Unread::Codec("utf-8".into()))
        );
        assert_eq!(
            on(&[("PYTHONIOENCODING", "cp1252")]),
            Err(Unread::Codec("cp1252".into()))
        );
        // A latin-1 locale, but the UTF-8 mode by hand.
        assert_eq!(
            on(&[("LANG", "en_US.ISO-8859-1"), ("PYTHONUTF8", "1")]),
            Ok(Decode::Lossy)
        );
        // The UTF-8 mode off in C: coerced to C.UTF-8, read as C.
        assert_eq!(on(&[("PYTHONUTF8", "0")]), Ok(Decode::Lossy));
        // ... and with nothing to coerce to, ASCII.
        assert_eq!(
            bare(&[("PYTHONUTF8", "0")]),
            Err(Unread::Codec("ANSI_X3.4-1968".into()))
        );
        assert_eq!(
            on(&[("PYTHONUTF8", "0"), ("LC_ALL", "C")]),
            Err(Unread::Codec("ANSI_X3.4-1968".into()))
        );
        assert_eq!(on(&[("PYTHONCOERCECLOCALE", "0")]), Ok(Decode::Lossy));
        assert_eq!(
            on(&[("PYTHONCOERCECLOCALE", "0"), ("PYTHONUTF8", "0")]),
            Err(Unread::Codec("ANSI_X3.4-1968".into()))
        );
        assert_eq!(on(&[("PYTHONCOERCECLOCALE", "warn")]), Err(Unread::Python));
        assert_eq!(
            on(&[("PYTHONCOERCECLOCALE", "warn"), ("LANG", "en_US.UTF-8")]),
            Ok(Decode::Strict)
        );
        assert_eq!(on(&[("PYTHONUTF8", "2")]), Err(Unread::Python));
        assert_eq!(on(&[("PYTHONUTF8", "")]), Ok(Decode::Lossy));
    }

    #[test]
    fn other_python_settings() {
        for n in IGNORED {
            assert_eq!(on(&[(*n, "1")]), Ok(Decode::Lossy), "{n}");
        }
        assert_eq!(on(&[("PYTHONHASHSEED", "random")]), Ok(Decode::Lossy));
        assert_eq!(on(&[("PYTHONHASHSEED", "4294967295")]), Ok(Decode::Lossy));
        assert_eq!(on(&[("PYTHONHASHSEED", "4294967296")]), Err(Unread::Python));
        assert_eq!(on(&[("PYTHONHASHSEED", "x")]), Err(Unread::Python));
        for n in [
            "PYTHONHOME",
            "PYTHONPATH",
            "PYTHONWARNINGS",
            "PYTHONVERBOSE",
            "PYTHONX",
        ] {
            assert_eq!(on(&[(n, "1")]), Err(Unread::Python), "{n}");
        }
    }

    #[test]
    fn arguments_follow_the_locale_not_pythonioencoding() {
        let r = |p: &[(&str, &str)]| resolve_with(&Env::of(p), &has(LINUX)).unwrap();
        assert!(!r(&[("PYTHONIOENCODING", "latin-1")]).argv_latin1);
        assert!(!r(&[]).argv_latin1);
        assert!(!r(&[("LANG", "en_US.ISO-8859-1"), ("PYTHONUTF8", "1")]).argv_latin1);
        assert_eq!(
            r(&[("LANG", "en_US.ISO-8859-1")]).argv_latin1,
            !cfg!(target_os = "macos")
        );
    }

    #[test]
    fn python_s_encoding_names() {
        for n in ["utf-8", "UTF-8", "utf8", "U8", "utf_8", " utf--8 "] {
            assert_eq!(codec(n), Some(Codec::Utf8), "{n}");
        }
        for n in [
            "latin-1",
            "Latin1",
            "ISO-8859-1",
            "iso8859-1",
            "ISO8859-1",
            "l1",
            "cp819",
        ] {
            assert_eq!(codec(n), Some(Codec::Latin1), "{n}");
        }
        for n in [
            "ISO-8859-15",
            "KOI8-R",
            "ascii",
            "ANSI_X3.4-1968",
            "cp1252",
            "",
        ] {
            assert_eq!(codec(n), None, "{n}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn this_machine_has_c() {
        assert!(codeset(b"C").is_some());
        assert_eq!(codeset(b"no_SUCH.locale-here"), None);
        assert_eq!(codeset(b"a\0b"), None);
    }

    #[test]
    fn a_secret_is_refused_only_when_it_is_not_ascii_under_latin1() {
        assert!(secret_refused(Decode::Latin1, "p\u{e4}ss".as_bytes()));
        assert!(secret_refused(Decode::Latin1, b"p\xe4ss"));
        assert!(!secret_refused(Decode::Latin1, b"plain-ascii"));
        assert!(!secret_refused(Decode::Strict, "p\u{e4}ss".as_bytes()));
        assert!(!secret_refused(Decode::Lossy, b"p\xe4ss"));
        let line = secret_refusal_line("token");
        assert!(
            line.starts_with("Error: this token has non-ASCII characters"),
            "{line}"
        );
        assert!(line.contains(k2_client::brand::PRODUCT_NAME), "{line}");
        assert!(line.ends_with("Use a UTF-8 locale (for example LANG=C.UTF-8) and try again."));
    }

    #[test]
    fn the_refusal_names_the_encoding() {
        assert_eq!(
            refusal_line("KOI8-R"),
            format!(
                "Error: {} can't read this locale's encoding (KOI8-R); use a UTF-8 locale",
                k2_client::brand::CLI_NAME
            )
        );
    }
}
