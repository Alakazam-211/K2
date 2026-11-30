//! The App gateway's bundled pages in this build's brand: the sign-in page
//! (`login.html`, used when an App has no `login.html` of its own), the
//! reset page, the Thread page and K2's own set-password page.
//!
//! - Their names: the tab title (`<title>… — K2</title>`), the heading
//!   (`<h1>K2</h1>`) and the fine print (`K2 is MIT-licensed open source.`)
//!   spell our product as the files do; a brand that isn't ours gets its
//!   product's name in the title and heading, and its lockup (its product
//!   by its company) in the fine print. Our brand's pages are the files,
//!   byte for byte.
//! - The brand's terms on the sign-in page: where a brand sets
//!   `links.terms` and/or `links.privacy`, the form says, above the
//!   password field, "By signing in, you agree to <company>'s Terms and
//!   Privacy Policy", each word a link to the brand's page (a new tab,
//!   `rel="noopener"`). A brand with neither (ours) shows nothing: the
//!   marker line goes, and the page is the file as it was.
//!
//! An App's own `login.html` and `reset.html` are the App's pages, served
//! as they are. The names the files spell are the CLI renamer's
//! (`brand_text::SOURCE_PRODUCT`, and its `LICENCE` line for the fine
//! print).
use std::sync::LazyLock;

use k2_core::brand::brand_text::{LICENCE, SOURCE_PRODUCT};
use k2_core::brand::{COMPANY_NAME, PRIVACY_URL, PRODUCT_LOCKUP, PRODUCT_NAME, TERMS_URL};

/// The line of the bundled sign-in page the terms go on: a comment on a
/// line of its own, above the password field.
pub const MARKER: &str = "<!-- k2:sign-in-terms -->";

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The terms line for `company` and the brand's links, or None when it
/// sets neither.
pub fn terms_line(company: &str, terms: Option<&str>, privacy: Option<&str>) -> Option<String> {
    let link = |url: &str, word: &str| format!("<a href=\"{}\" target=\"_blank\" rel=\"noopener\">{word}</a>", esc(url));
    let links = match (terms, privacy) {
        (Some(t), Some(p)) => format!("{} and {}", link(t, "Terms"), link(p, "Privacy Policy")),
        (Some(t), None) => link(t, "Terms"),
        (None, Some(p)) => link(p, "Privacy Policy"),
        (None, None) => return None,
    };
    Some(format!(
        "<p class=\"fine terms\" data-k2=\"sign-in-terms\">By signing in, you agree to {}'s {links}</p>",
        esc(company)
    ))
}

/// `html` with its [`MARKER`] line filled with `line`, or taken out (the
/// whole line) when there is none. A page without the marker is as it is.
pub fn fill_terms(html: &str, line: Option<&str>) -> String {
    let Some(at) = html.find(MARKER) else {
        return html.to_string();
    };
    let start = html[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = html[at..].find('\n').map_or(html.len(), |i| at + i + 1);
    match line {
        Some(l) => format!("{}{}{l}\n{}", &html[..start], &html[start..at], &html[end..]),
        None => format!("{}{}", &html[..start], &html[end..]),
    }
}

/// `html` with the names it shows in `product`'s and `lockup`'s: the tab
/// title, the heading and the fine print. For our product the page itself.
pub fn names(html: &str, product: &str, lockup: &str) -> String {
    if product == SOURCE_PRODUCT {
        return html.to_string();
    }
    let p = esc(product);
    html.replace(&format!(" — {SOURCE_PRODUCT}</title>"), &format!(" — {p}</title>"))
        .replace(&format!("<h1>{SOURCE_PRODUCT}</h1>"), &format!("<h1>{p}</h1>"))
        .replace(&format!("{LICENCE}."), &format!("{}.", esc(lockup)))
}

/// A bundled page in this build's names.
fn this_build(html: &str) -> String {
    names(html, PRODUCT_NAME, PRODUCT_LOCKUP)
}

static LOGIN: LazyLock<String> = LazyLock::new(|| {
    fill_terms(&this_build(super::LOGIN_HTML), terms_line(COMPANY_NAME, TERMS_URL, PRIVACY_URL).as_deref())
});
static RESET: LazyLock<String> = LazyLock::new(|| this_build(super::RESET_HTML));
static APP: LazyLock<String> = LazyLock::new(|| this_build(super::APP_HTML));
static SET_PASSWORD: LazyLock<String> = LazyLock::new(|| this_build(super::SET_PASSWORD_SOURCE));

/// The bundled sign-in page in this build's brand.
pub fn login() -> &'static str {
    &LOGIN
}

/// The bundled reset page in this build's brand.
pub fn reset() -> &'static str {
    &RESET
}

/// The bundled Thread page in this build's brand.
pub fn app() -> &'static str {
    &APP
}

/// K2's own set-password page in this build's brand.
pub fn set_password() -> &'static str {
    &SET_PASSWORD
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words a person reads on a page that name us: the text outside
    /// comments, scripts and styles, and attribute values, holding `K2` as
    /// a word (the renderer leak scan's rule, scripts/brand/renderer-leaks.mjs).
    fn visible_k2(html: &str) -> Vec<String> {
        fn strip(html: &str, open: &str, close: &str) -> String {
            let mut out = String::new();
            let mut rest = html;
            while let Some(a) = rest.find(open) {
                out.push_str(&rest[..a]);
                rest = match rest[a..].find(close) {
                    Some(b) => &rest[a + b + close.len()..],
                    None => "",
                };
            }
            out.push_str(rest);
            out
        }
        fn names_k2(s: &str) -> bool {
            let b = s.as_bytes();
            let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
            s.match_indices("K2").any(|(a, _)| {
                let before = if a == 0 { b' ' } else { b[a - 1] };
                let after = b.get(a + 2).copied().unwrap_or(b' ');
                !word(before) && !b".$/@".contains(&before) && !word(after)
            })
        }
        let text = strip(&strip(&strip(html, "<!--", "-->"), "<script", "</script>"), "<style", "</style>");
        text.split(['<', '>']).filter(|s| names_k2(s)).map(|s| s.trim().to_string()).collect()
    }

    /// Where the password field starts in a page.
    fn password_at(page: &str) -> usize {
        page.find("type=\"password\"").expect("the page has a password field")
    }

    #[test]
    fn both_links_show_above_the_password_field() {
        let line = terms_line("Globex Corporation", Some("https://desk.example.invalid/terms"), Some("https://desk.example.invalid/privacy"))
            .expect("a line for both links");
        assert_eq!(
            line,
            "<p class=\"fine terms\" data-k2=\"sign-in-terms\">By signing in, you agree to Globex Corporation's \
             <a href=\"https://desk.example.invalid/terms\" target=\"_blank\" rel=\"noopener\">Terms</a> and \
             <a href=\"https://desk.example.invalid/privacy\" target=\"_blank\" rel=\"noopener\">Privacy Policy</a></p>"
        );
        let page = fill_terms(super::super::LOGIN_HTML, Some(&line));
        let at = page.find("data-k2=\"sign-in-terms\"").expect("the line is on the page");
        assert!(at < password_at(&page), "the terms come before the password field");
        assert!(!page.contains(MARKER));
    }

    #[test]
    fn one_link_shows_alone() {
        let t = terms_line("Acme & Co", Some("https://a.example/t?x=1&y=2"), None).unwrap();
        assert!(t.contains("Acme &amp; Co's <a href=\"https://a.example/t?x=1&amp;y=2\""), "{t}");
        assert!(t.ends_with(">Terms</a></p>") && !t.contains("Privacy"), "{t}");
        let p = terms_line("Acme", None, Some("https://a.example/p")).unwrap();
        assert!(p.ends_with(">Privacy Policy</a></p>") && !p.contains(">Terms<"), "{p}");
    }

    #[test]
    fn neither_link_leaves_the_page_as_it_was() {
        let src = super::super::LOGIN_HTML;
        assert_eq!(terms_line("Alakazam Labs", None, None), None);
        let page = fill_terms(src, None);
        assert!(!page.contains(MARKER) && !page.contains("sign-in-terms"));
        assert_eq!(page.lines().count(), src.lines().count() - 1, "only the marker's line goes");
        assert_eq!(fill_terms("<p>no marker</p>\n", None), "<p>no marker</p>\n");
    }

    /// A brand that isn't ours: no page shows `K2` where a person reads it
    /// (title, heading, fine print). The bite: the pages as written do.
    #[test]
    fn a_partners_pages_name_its_own_product() {
        let pages = [
            ("login", super::super::LOGIN_HTML),
            ("reset", super::super::RESET_HTML),
            ("app", super::super::APP_HTML),
            ("set_password", super::super::SET_PASSWORD_SOURCE),
        ];
        for (name, src) in pages {
            assert!(!visible_k2(src).is_empty(), "the bite: {name} as written shows K2");
            let page = names(src, "Globex Desk", "Globex Desk by Globex Corporation");
            assert_eq!(visible_k2(&page), Vec::<String>::new(), "{name} for a partner still shows K2");
            assert!(page.contains(" — Globex Desk</title>"), "{name}: {page}");
        }
        let login = names(super::super::LOGIN_HTML, "Globex Desk", "Globex Desk by Globex Corporation");
        assert!(login.contains("<h1>Globex Desk</h1>"));
        assert!(login.contains("Globex Desk by Globex Corporation. To talk in this chat, use Thread."));
        assert_eq!(names(super::super::LOGIN_HTML, "A<B", "A<B by C").contains("<h1>A&lt;B</h1>"), true);
        // Ours: the files themselves.
        for (_, src) in pages {
            assert_eq!(names(src, "K2", "K2 by Alakazam Labs"), src);
        }
    }

    /// This build's pages: ours are the files (less the terms marker line);
    /// a brand that isn't ours (brand/xy in CI) shows no K2 anywhere a
    /// person reads, and its terms above the password field.
    #[test]
    fn this_builds_pages_follow_its_brand_file() {
        if PRODUCT_NAME == SOURCE_PRODUCT {
            assert_eq!(login(), fill_terms(super::super::LOGIN_HTML, None));
            assert_eq!(reset(), super::super::RESET_HTML);
            assert_eq!(app(), super::super::APP_HTML);
            assert_eq!(set_password(), super::super::SET_PASSWORD_SOURCE);
            return;
        }
        for page in [login(), reset(), app(), set_password()] {
            assert_eq!(visible_k2(page), Vec::<String>::new(), "{page}");
        }
        if TERMS_URL.is_some() || PRIVACY_URL.is_some() {
            assert!(login().find("data-k2=\"sign-in-terms\"").unwrap() < password_at(login()));
        }
    }
}
