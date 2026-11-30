//! The brand's terms on the App sign-in page K2 serves (the bundled
//! `login.html`, used when an App has no `login.html` of its own): where a
//! brand sets `links.terms` and/or `links.privacy`, the form says, above
//! the password field, "By signing in, you agree to <company>'s Terms and
//! Privacy Policy", each word a link to the brand's page (a new tab,
//! `rel="noopener"`). A brand with neither (ours) shows nothing: the page
//! is the file as it was, byte for byte. An App's own `login.html` is the
//! App's page and is served as it is.
use k2_core::brand::{COMPANY_NAME, PRIVACY_URL, TERMS_URL};

/// The line of the bundled page this module fills: a comment on a line of
/// its own, above the password field.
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
pub fn fill(html: &str, line: Option<&str>) -> String {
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

/// The bundled sign-in page for this build's brand.
pub fn bundled_login(html: &str) -> String {
    fill(html, terms_line(COMPANY_NAME, TERMS_URL, PRIVACY_URL).as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = include_str!("login.html");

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
        let page = fill(PAGE, Some(&line));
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
        assert_eq!(terms_line("Alakazam Labs", None, None), None);
        let page = fill(PAGE, None);
        assert!(!page.contains(MARKER) && !page.contains("sign-in-terms"));
        assert_eq!(page.lines().count(), PAGE.lines().count() - 1, "only the marker's line goes");
        assert_eq!(fill("<p>no marker</p>\n", None), "<p>no marker</p>\n");
    }

    /// This build's brand: ours sets neither link, so the bundled page is
    /// the file less its marker line; brand/xy sets both.
    #[test]
    fn this_build_follows_its_brand_file() {
        let page = bundled_login(PAGE);
        match (TERMS_URL, PRIVACY_URL) {
            (None, None) => assert_eq!(page, fill(PAGE, None)),
            _ => assert!(page.find("data-k2=\"sign-in-terms\"").unwrap() < password_at(&page)),
        }
    }
}
