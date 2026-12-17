//! Tests: text this build wrote, put back in brand k2's names, for the
//! comparisons with files the tree holds as brand k2 writes them (the
//! checked Apps under `tests/app-template/`, contract-gen's outputs).

use std::sync::OnceLock;

use crate::brand::brand_text::{Prose, SOURCE_NAME, SOURCE_PRODUCT};
use crate::brand::{BRAND_ID, CLI_NAME, LOGIN_NAME, PRODUCT_NAME};

/// The default brand's sign-in service name (`"K2 Connect"`).
fn source_login() -> &'static str {
    static LOGIN: OnceLock<String> = OnceLock::new();
    LOGIN.get_or_init(|| Prose::source().login).as_str()
}

/// Where `w` stands alone in `t`: not part of a longer word, a path, a
/// host or an identifier (`k5_cli`, `crates/k5-cli`, `~/.k5`, `k5.dev`).
fn alone(t: &str, w: &str) -> Vec<usize> {
    t.match_indices(w)
        .map(|(i, _)| i)
        .filter(|&i| {
            let before = t[..i].chars().next_back();
            let mut after = t[i + w.len()..].chars();
            let ends = match after.next() {
                None => true,
                // A period ends it (`K5.`); a name goes on after one (`k5.dev`).
                Some('.') => !after.next().is_some_and(char::is_alphanumeric),
                Some(c) => !(c.is_alphanumeric() || "_-/~".contains(c)),
            };
            ends && !before.is_some_and(|c| c.is_alphanumeric() || "_-./~$".contains(c))
        })
        .collect()
}

fn put_back(t: &str, from: &str, to: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let mut last = 0;
    for i in alone(t, from) {
        out.push_str(&t[last..i]);
        out.push_str(to);
        last = i + from.len();
    }
    out.push_str(&t[last..]);
    out
}

/// `text` (this build's) with the brand's sign-in name, product and command
/// put back as brand k2's (`K2 Connect`, `K2`, `k2`), to compare with
/// `k2_text`, the tree's brand k2 copy. Brand k2: `text` itself. Another
/// brand: `k2_text` must never name that brand's differing words as
/// standalone words (asserted), so every word put back is one the build took
/// from the brand, and the rest still compares byte for byte.
pub(crate) fn as_k2(text: &str, k2_text: &str) -> String {
    if same_names() {
        return text.to_string();
    }
    let src_login = source_login();
    let bad_login = LOGIN_NAME != src_login && !alone(k2_text, LOGIN_NAME).is_empty();
    let bad_product = PRODUCT_NAME != SOURCE_PRODUCT && !alone(k2_text, PRODUCT_NAME).is_empty();
    let bad_cli = CLI_NAME != SOURCE_NAME && !alone(k2_text, CLI_NAME).is_empty();
    assert!(
        !bad_login && !bad_product && !bad_cli,
        "brand k2's copy names brand {BRAND_ID}'s {CLI_NAME}, {PRODUCT_NAME} or {LOGIN_NAME}, so it can't be compared word for word"
    );
    in_k2_words(text)
}

/// `text` (this build's) with the brand's sign-in name, product and command,
/// as words, put back as brand k2's: for checks written in brand k2's words.
/// Brand k2: `text` itself.
pub(crate) fn in_k2_words(text: &str) -> String {
    if same_names() {
        return text.to_string();
    }
    let mut out = text.to_string();
    let src_login = source_login();
    if LOGIN_NAME != src_login {
        out = put_back(&out, LOGIN_NAME, src_login);
    }
    if PRODUCT_NAME != SOURCE_PRODUCT {
        out = put_back(&out, PRODUCT_NAME, SOURCE_PRODUCT);
    }
    if CLI_NAME != SOURCE_NAME {
        out = put_back(&out, CLI_NAME, SOURCE_NAME);
    }
    out
}

/// This build says the sources' names (brand k2).
fn same_names() -> bool {
    CLI_NAME == SOURCE_NAME && PRODUCT_NAME == SOURCE_PRODUCT && LOGIN_NAME == source_login()
}

#[test]
fn only_the_brands_words_go_back() {
    assert_eq!(put_back("k5 app x (K5's); ~/.k5 k5_cli crates/k5-cli k5.dev k5", "k5", "k2"), "k2 app x (K5's); ~/.k5 k5_cli crates/k5-cli k5.dev k2");
    assert_eq!(put_back("A K5 App, K5. K5Connect", "K5", "K2"), "A K2 App, K2. K5Connect");
    assert_eq!(
        put_back("behind Globex Account: a Globex Desk App", "Globex Account", source_login()),
        "behind K2 Connect: a Globex Desk App"
    );
    assert_eq!(put_back("a Globex Desk App (Globex Desk's)", "Globex Desk", SOURCE_PRODUCT), "a K2 App (K2's)");
}
