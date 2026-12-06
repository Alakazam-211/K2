//! The runner guard for the grouped test binaries (`tests/it_*/main.rs`).
//!
//! Each group holds what used to be many test binaries, one module each.
//! Those tests were written for a process of their own: they change `$HOME`
//! and `K2_*` env, write to the shared test DB (`k2_core::db::init_for_tests`)
//! and fill process-wide statics.
//!
//! - Under cargo-nextest (CI, `k2 compute test`, the Linux gate and soak)
//!   every test runs in its own process, so a module boundary changes
//!   nothing.
//! - Under plain `cargo test` the modules of a group would share one
//!   process. A run filtered to one module (`cargo test -p k2-daemon --test
//!   it_apps -- app_grace_integration::`) holds exactly the tests the old
//!   binary held, and the filter skips `runner_guard`. A whole-binary run
//!   mixes modules, so `runner_guard` runs and fails the run with the fix
//!   in its message, whatever the other tests did.

/// Fails unless this process was started by cargo-nextest, which sets
/// `NEXTEST=1` in every test process.
pub fn require_nextest() {
    if std::env::var_os("NEXTEST").is_some() {
        return;
    }
    let bin = env!("CARGO_CRATE_NAME");
    panic!(
        "{bin} holds many test modules that each expect a process of their own \
         ($HOME, K2_* env, the shared test DB, statics). Run it with cargo-nextest: \
         `cargo nextest run -p k2-daemon --test {bin}`. With plain cargo test, run \
         one module at a time: `cargo test -p k2-daemon --test {bin} -- <module>::`."
    );
}

/// `text` in brand k2's words: another brand's product and command names
/// (`PRODUCT_NAME`, `CLI_NAME`) go back to `K2` and `k2`, as whole words
/// only (never inside a longer word, a path, a host or an identifier:
/// `k5-cli`, `~/.k5`, `k5.dev`, `K5_…`). For a test that pins text the
/// daemon writes in the brand's names. Brand k2: the text itself.
#[allow(dead_code)]
pub fn in_k2_words(text: &str) -> String {
    use k2_core::brand::brand_text::{SOURCE_NAME, SOURCE_PRODUCT};
    use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
    fn put_back(t: &str, from: &str, to: &str) -> String {
        let mut out = String::with_capacity(t.len());
        let mut last = 0;
        for (i, _) in t.match_indices(from) {
            let before = t[..i].chars().next_back();
            let mut after = t[i + from.len()..].chars();
            let ends = match after.next() {
                None => true,
                // A period ends it (`K5.`); a name goes on after one (`k5.dev`).
                Some('.') => !after.next().is_some_and(char::is_alphanumeric),
                Some(c) => !(c.is_alphanumeric() || "_-/~".contains(c)),
            };
            if ends && !before.is_some_and(|c| c.is_alphanumeric() || "_-./~$".contains(c)) {
                out.push_str(&t[last..i]);
                out.push_str(to);
                last = i + from.len();
            }
        }
        out.push_str(&t[last..]);
        out
    }
    if CLI_NAME == SOURCE_NAME && PRODUCT_NAME == SOURCE_PRODUCT {
        return text.to_string();
    }
    put_back(&put_back(text, PRODUCT_NAME, SOURCE_PRODUCT), CLI_NAME, SOURCE_NAME)
}

/// The folder this build's code takes as its home in the user home
/// `home`: `<home>/.k2`; in a brand-k5 build on a fresh computer (no K2
/// home beside it) K5's own `<home>/.k5` (`k5_bridge::home_choice`). Never
/// the override: the caller chose the home.
#[allow(dead_code)]
pub fn brand_home(home: &std::path::Path) -> std::path::PathBuf {
    k2_core::paths::k2_home_from(None, || Some(home.to_path_buf()))
        .expect("no override is read here")
        .expect("a user home was given")
}
