//! The `linkPreview` field of a Thread message (`prd-link-previews-v1` §3):
//! the type, its cleaning rules, and the check that a preview belongs to
//! the words it rides with (D5).
//!
//! A preview is untrusted sender text. Every text field loses its control,
//! bidi, zero-width and tag characters, has its whitespace squashed and is
//! cut to its cap on a character boundary. A field that is too long is
//! cut, not refused; a field of the wrong type, or a bad `url`, is refused.
//! The image is a reference only (`lp:sha256-<hex>` on a Thread doc),
//! never bytes.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `/boot-status` feature key.
pub const FEATURE: &str = "link-preview-v1";

/// Longest `url` / `canonicalUrl`, in characters.
pub const MAX_URL_CHARS: usize = 2048;
pub const MAX_TITLE_CHARS: usize = 200;
pub const MAX_SITE_CHARS: usize = 80;
pub const MAX_DESCRIPTION_CHARS: usize = 300;
pub const MAX_REF_CHARS: usize = 128;
/// Largest stored picture side (the daemon shrinks to this).
pub const MAX_IMAGE_SIDE: u32 = 600;
/// The whole object as JSON.
pub const MAX_JSON_BYTES: usize = 4 * 1024;
/// The mime types a receiver accepts on `image`; v1 writes only JPEG.
pub const IMAGE_MIMES: &[&str] = &["image/jpeg", "image/png", "image/webp"];
/// The prefix of a Thread doc's image ref.
pub const REF_PREFIX: &str = "lp:sha256-";

/// One link preview (§3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkPreview {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<LinkPreviewImage>,
}

/// The picture's reference and size. The bytes live behind the
/// transport's own door (`/cli/thread/link-preview-image` on a Thread).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkPreviewImage {
    #[serde(rename = "ref")]
    pub reference: String,
    pub width: u32,
    pub height: u32,
    pub mime: String,
}

/// Why a posted `linkPreview` was refused (400).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewError {
    pub code: &'static str,
    pub hint: String,
}

impl PreviewError {
    fn new(code: &'static str, hint: impl Into<String>) -> Self {
        PreviewError { code, hint: hint.into() }
    }
}

impl std::fmt::Display for PreviewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.hint)
    }
}

/// Every C0 and C1 control except `\n`, the bidi overrides and isolates,
/// the zero-width characters (U+200B–U+200D, U+2060, U+FEFF) and the
/// Unicode tag characters (U+E0000–U+E007F) gone. The daemon's
/// `overlay_routes::strip_untrusted_controls` (Voice & Chat only posts)
/// calls this, so the rule lives in one place.
pub fn strip_untrusted_controls(s: &str) -> String {
    s.chars().filter(|&c| c == '\n' || !is_untrusted_control(c)).collect()
}

fn is_untrusted_control(c: char) -> bool {
    let u = c as u32;
    let c0_c1 = u < 0x20 || (0x7f..=0x9f).contains(&u);
    let bidi = matches!(u, 0x061c | 0x200e | 0x200f | 0x202a..=0x202e | 0x2066..=0x2069);
    let invisible = matches!(u, 0x200b..=0x200d | 0x2060 | 0xfeff | 0xe0000..=0xe007f);
    c0_c1 || bidi || invisible
}

/// One line of untrusted text: every whitespace (line breaks included)
/// becomes a space, controls go, runs of spaces become one, trimmed, cut
/// to `cap` characters. `None` when nothing is left.
pub fn clean_line(s: &str, cap: usize) -> Option<String> {
    let mut out = String::with_capacity(s.len().min(cap * 4));
    let mut pending_space = false;
    let mut n = 0usize;
    for c in s.chars() {
        if c.is_whitespace() {
            pending_space = !out.is_empty();
            continue;
        }
        if is_untrusted_control(c) {
            continue;
        }
        if pending_space {
            if n + 1 >= cap {
                break;
            }
            out.push(' ');
            n += 1;
            pending_space = false;
        }
        if n >= cap {
            break;
        }
        out.push(c);
        n += 1;
    }
    (!out.is_empty()).then_some(out)
}

/// A `url` / `canonicalUrl` value: `http`/`https`, a host, no user name or
/// password, at most [`MAX_URL_CHARS`] characters, no control or space
/// characters. Returns the parsed URL; the stored text is `s` trimmed.
pub fn check_url(s: &str) -> Result<url::Url, PreviewError> {
    let s = s.trim();
    if s.is_empty() {
        return Err(PreviewError::new("bad_url", "the link is empty"));
    }
    if s.chars().count() > MAX_URL_CHARS {
        return Err(PreviewError::new("bad_url", format!("the link is longer than {MAX_URL_CHARS} characters")));
    }
    if s.chars().any(|c| c.is_whitespace() || is_untrusted_control(c)) {
        return Err(PreviewError::new("bad_url", "the link has a space or a control character"));
    }
    let u = url::Url::parse(s).map_err(|_| PreviewError::new("bad_url", "not a link"))?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err(PreviewError::new("bad_url", "only http and https links get a preview"));
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err(PreviewError::new("bad_url", "a link with a user name or password gets no preview"));
    }
    if u.host_str().is_none_or(|h| h.is_empty()) {
        return Err(PreviewError::new("bad_url", "the link has no host"));
    }
    Ok(u)
}

/// Is `r` a Thread doc image ref (`lp:sha256-<64 lower hex>`)?
pub fn is_thread_ref(r: &str) -> bool {
    r.strip_prefix(REF_PREFIX)
        .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

/// The ref for a stored JPEG: `lp:sha256-<hex>`.
pub fn ref_for(jpeg: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(jpeg);
    let mut s = String::with_capacity(REF_PREFIX.len() + 64);
    s.push_str(REF_PREFIX);
    for b in d {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

impl LinkPreview {
    /// Build a preview from fetched page text, cleaning every field the
    /// same way a posted one is cleaned. A bad `url` is refused; a bad
    /// `canonical` is dropped.
    pub fn build(
        url: &str,
        canonical: Option<&str>,
        title: Option<&str>,
        site_name: Option<&str>,
        description: Option<&str>,
    ) -> Result<LinkPreview, PreviewError> {
        check_url(url)?;
        let mut p = LinkPreview {
            url: url.trim().to_string(),
            canonical_url: canonical.filter(|c| check_url(c).is_ok()).map(|c| c.trim().to_string()),
            title: title.and_then(|t| clean_line(t, MAX_TITLE_CHARS)),
            site_name: site_name.and_then(|t| clean_line(t, MAX_SITE_CHARS)),
            description: description.and_then(|t| clean_line(t, MAX_DESCRIPTION_CHARS)),
            image: None,
        };
        p.fit()?;
        Ok(p)
    }

    /// Clean a posted `linkPreview` object (§3). Wrong types and a bad
    /// `url` or `image` are refused; long text is cut; a bad
    /// `canonicalUrl` is dropped. Unknown keys are ignored (`image.base64`
    /// included: bytes never ride a doc).
    pub fn from_value(v: &Value) -> Result<LinkPreview, PreviewError> {
        let o = v.as_object().ok_or_else(|| PreviewError::new("bad_link_preview", "linkPreview must be an object"))?;
        let text = |k: &str| -> Result<Option<&str>, PreviewError> {
            match o.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(s)) => Ok(Some(s.as_str())),
                Some(_) => Err(PreviewError::new("bad_link_preview", format!("linkPreview.{k} must be a string"))),
            }
        };
        let url = text("url")?.ok_or_else(|| PreviewError::new("bad_link_preview", "linkPreview.url is required"))?;
        // Cut any field before cleaning so a huge one costs nothing more.
        let canonical = text("canonicalUrl")?;
        let mut p = LinkPreview::build(url, canonical, text("title")?, text("siteName")?, text("description")?)?;
        p.image = match o.get("image") {
            None | Some(Value::Null) => None,
            Some(img) => Some(LinkPreviewImage::from_value(img)?),
        };
        p.fit()?;
        Ok(p)
    }

    /// Keep the object under [`MAX_JSON_BYTES`]: drop the description, then
    /// the canonical URL; refuse if it still doesn't fit.
    fn fit(&mut self) -> Result<(), PreviewError> {
        let size = |p: &LinkPreview| serde_json::to_vec(p).map(|v| v.len()).unwrap_or(usize::MAX);
        if size(self) > MAX_JSON_BYTES {
            self.description = None;
        }
        if size(self) > MAX_JSON_BYTES {
            self.canonical_url = None;
        }
        if size(self) > MAX_JSON_BYTES {
            return Err(PreviewError::new("bad_link_preview", format!("linkPreview is larger than {MAX_JSON_BYTES} bytes")));
        }
        Ok(())
    }

    /// The copy a clone or `thread import` keeps: the text, no picture.
    pub fn without_image(&self) -> LinkPreview {
        LinkPreview { image: None, ..self.clone() }
    }
}

impl LinkPreviewImage {
    fn from_value(v: &Value) -> Result<LinkPreviewImage, PreviewError> {
        let bad = |h: &str| PreviewError::new("bad_link_preview", format!("linkPreview.image: {h}"));
        let o = v.as_object().ok_or_else(|| bad("must be an object"))?;
        let reference = o.get("ref").and_then(Value::as_str).ok_or_else(|| bad("ref must be a string"))?;
        if reference.is_empty() || reference.chars().count() > MAX_REF_CHARS || reference.chars().any(|c| c.is_whitespace() || is_untrusted_control(c)) {
            return Err(bad("ref must be 1 to 128 visible characters"));
        }
        let side = |k: &str| -> Result<u32, PreviewError> {
            o.get(k)
                .and_then(Value::as_u64)
                .filter(|n| (1..=u64::from(MAX_IMAGE_SIDE)).contains(n))
                .map(|n| n as u32)
                .ok_or_else(|| bad(&format!("{k} must be a whole number from 1 to {MAX_IMAGE_SIDE}")))
        };
        let width = side("width")?;
        let height = side("height")?;
        let mime = o.get("mime").and_then(Value::as_str).ok_or_else(|| bad("mime must be a string"))?;
        if !IMAGE_MIMES.contains(&mime) {
            return Err(bad("mime must be image/jpeg, image/png or image/webp"));
        }
        Ok(LinkPreviewImage { reference: reference.to_string(), width, height, mime: mime.to_string() })
    }
}

/// The `http(s)` links in `text`, found the way the desktop's
/// `LinkifiedText` finds them: `https?://` (any case) up to whitespace or
/// one of `<>"'` and the backtick, then sentence punctuation (`.,);:!?`)
/// trimmed off the end.
pub fn links_in(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let lower = text.to_ascii_lowercase();
    let mut i = 0usize;
    while i < text.len() {
        let rest = &lower[i..];
        let next = match (rest.find("http://"), rest.find("https://")) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => break,
        };
        let start = i + next;
        let end = text[start..]
            .char_indices()
            .find(|&(_, c)| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '`'))
            .map(|(k, _)| start + k)
            .unwrap_or(text.len());
        let mut link = &text[start..end];
        while link.ends_with(['.', ',', ')', ';', ':', '!', '?']) && !link.ends_with(")/") {
            link = &link[..link.len() - 1];
        }
        // `https://` alone (nothing after the scheme) isn't a link.
        if link.len() > link.find("://").map(|k| k + 3).unwrap_or(link.len()) {
            out.push(link);
        }
        i = end.max(start + 1);
        while !text.is_char_boundary(i) {
            i += 1;
        }
    }
    out
}

/// D5: the preview's `url` is one of the links in the sender's own words.
pub fn url_in_text(url: &str, text: &str) -> bool {
    links_in(text).contains(&url)
}

/// The first `http(s)` link in `text` (a `"auto"` preview's target).
pub fn first_link(text: &str) -> Option<&str> {
    links_in(text).into_iter().next()
}

/// Query parameter names (or a `_`/`-` separated part of one) that mark a
/// link as one-time or secret-bearing.
const ONE_TIME_QUERY: &[&str] = &[
    "token", "code", "key", "apikey", "sig", "signature", "otp", "reset", "invite", "invitation", "confirm",
    "confirmation", "unsubscribe", "auth", "session", "sid", "secret", "password", "passwd", "pwd", "nonce", "ticket",
    "magic", "login", "verify", "verification", "jwt", "credential", "hash", "activation", "activate",
];

/// Path segments that mark a link as one-time (a reset, a verification, an
/// invite, an unsubscribe, a sign-in or magic link).
const ONE_TIME_PATH: &[&str] = &[
    "reset", "reset-password", "password-reset", "resetpassword", "verify", "verify-email", "verification", "invite",
    "invites", "invitation", "unsubscribe", "login", "signin", "sign-in", "magic", "magic-link", "magiclink", "confirm",
    "confirmation", "activate", "activation", "auth", "oauth", "sso", "callback", "token", "otp", "one-time", "onetime",
];

/// F1: does this link look one-time or secret-bearing, so opening it on
/// the sender's behalf could use it up or leak it? A query name such as
/// `token`, `code`, `key`, `sig` or `reset` (or a part of one, like
/// `reset_token` or `X-Amz-Signature`); a path segment such as `/reset`,
/// `/verify`, `/invite`, `/unsubscribe`, `/login` or `/magic`; or a long
/// random-looking path segment or query value (a run of 20+ letters and
/// digits mixing both, or 32+ hex). Such links get no preview, from a
/// person or an agent; the fetcher runs this on every redirect target too.
pub fn looks_one_time(u: &url::Url) -> bool {
    let word_hit = |name: &str, list: &[&str]| {
        let n = name.to_ascii_lowercase();
        list.contains(&n.as_str()) || n.split(|c: char| !c.is_ascii_alphanumeric()).any(|part| list.contains(&part))
    };
    // A name like `token`, or a value that looks random (a click-tracking
    // `upn=…`, a signed token): either can be one-time.
    if u.query_pairs().any(|(k, v)| word_hit(&k, ONE_TIME_QUERY) || v.split(|c: char| !c.is_ascii_alphanumeric()).any(random_looking)) {
        return true;
    }
    let Some(segs) = u.path_segments() else { return false };
    for seg in segs {
        let lower = percent_decoded(seg).to_ascii_lowercase();
        if ONE_TIME_PATH.contains(&lower.as_str()) {
            return true;
        }
        if lower.split(['-', '_', '.', '~']).any(random_looking) {
            return true;
        }
    }
    false
}

fn percent_decoded(seg: &str) -> String {
    url::form_urlencoded::parse(format!("x={seg}").as_bytes()).next().map(|(_, v)| v.into_owned()).unwrap_or_default()
}

fn random_looking(part: &str) -> bool {
    if !part.chars().all(|c| c.is_ascii_alphanumeric()) {
        return false;
    }
    let hex = part.chars().all(|c| c.is_ascii_hexdigit());
    let digits = part.chars().any(|c| c.is_ascii_digit());
    let letters = part.chars().any(|c| c.is_ascii_alphabetic());
    (hex && part.len() >= 32) || (part.len() >= 20 && digits && letters)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn controls_bidi_zero_width_and_tags_are_stripped() {
        let raw = "A\u{202e}B\u{2066}C\u{200b}D\u{feff}E\u{e0041}F\u{7}G\u{9b}H";
        assert_eq!(clean_line(raw, 200).as_deref(), Some("ABCDEFGH"));
        assert_eq!(strip_untrusted_controls("a\nb\u{0}c"), "a\nbc");
    }

    #[test]
    fn whitespace_squashed_and_lines_joined() {
        assert_eq!(clean_line("  one\n\ntwo\t three  ", 200).as_deref(), Some("one two three"));
        assert_eq!(clean_line(" \n\u{200b} ", 200), None);
    }

    #[test]
    fn caps_cut_on_a_character_boundary() {
        let t = "é".repeat(500);
        let c = clean_line(&t, MAX_TITLE_CHARS).expect("text");
        assert_eq!(c.chars().count(), MAX_TITLE_CHARS);
        let mixed = format!("{}{}", "a".repeat(199), "😀😀");
        assert_eq!(clean_line(&mixed, 200).expect("t").chars().count(), 200);
        // A space at the cap is never the last character.
        let spaced = format!("{} b", "a".repeat(199));
        assert_eq!(clean_line(&spaced, 200).expect("t"), "a".repeat(199));
    }

    #[test]
    fn posted_object_is_cleaned_and_cut_not_refused() {
        let v = json!({
            "url": "https://example.com/story?id=7",
            "canonicalUrl": "javascript:alert(1)",
            "title": format!("T\u{202e}{}", "x".repeat(400)),
            "siteName": "Example\nNews",
            "description": "line one\nline two",
            "image": {"ref": format!("lp:sha256-{}", "a".repeat(64)), "width": 600, "height": 315, "mime": "image/jpeg", "base64": "AAAA"},
            "extra": 1
        });
        let p = LinkPreview::from_value(&v).expect("clean");
        assert_eq!(p.url, "https://example.com/story?id=7");
        assert_eq!(p.canonical_url, None, "a javascript: canonical is dropped");
        assert_eq!(p.title.as_deref().map(|t| t.chars().count()), Some(MAX_TITLE_CHARS));
        assert!(!p.title.as_deref().expect("title").contains('\u{202e}'));
        assert_eq!(p.site_name.as_deref(), Some("Example News"));
        assert_eq!(p.description.as_deref(), Some("line one line two"));
        let img = p.image.as_ref().expect("image");
        assert_eq!((img.width, img.height, img.mime.as_str()), (600, 315, "image/jpeg"));
        let out = serde_json::to_value(&p).expect("json");
        assert!(out["image"].get("base64").is_none(), "bytes never ride a doc");
        assert!(out.get("extra").is_none());
        assert_eq!(out["image"]["ref"], json!(format!("lp:sha256-{}", "a".repeat(64))));
    }

    #[test]
    fn wrong_types_and_bad_urls_are_refused() {
        for v in [
            json!("https://example.com"),
            json!({"title": "no url"}),
            json!({"url": 7}),
            json!({"url": "ftp://example.com/x"}),
            json!({"url": "javascript:alert(1)"}),
            json!({"url": "https://user:pw@example.com/"}),
            json!({"url": format!("https://example.com/{}", "a".repeat(2100))}),
            json!({"url": "https://example.com/", "title": 5}),
            json!({"url": "https://example.com/", "image": {"ref": "x", "width": 0, "height": 10, "mime": "image/jpeg"}}),
            json!({"url": "https://example.com/", "image": {"ref": "x", "width": 601, "height": 10, "mime": "image/jpeg"}}),
            json!({"url": "https://example.com/", "image": {"ref": "x", "width": 10, "height": 10, "mime": "image/svg+xml"}}),
            json!({"url": "https://example.com/", "image": {"ref": "x".repeat(129), "width": 10, "height": 10, "mime": "image/png"}}),
        ] {
            let e = LinkPreview::from_value(&v).expect_err(&v.to_string());
            assert!(e.code == "bad_link_preview" || e.code == "bad_url", "{v}: {e}");
        }
    }

    #[test]
    fn the_whole_object_fits_in_4_kib() {
        let long = format!("https://example.com/{}", "a".repeat(2000));
        let v = json!({"url": long, "canonicalUrl": long, "title": "t".repeat(200), "description": "d".repeat(300)});
        let p = LinkPreview::from_value(&v).expect("fits after dropping");
        assert!(serde_json::to_vec(&p).expect("json").len() <= MAX_JSON_BYTES);
        assert_eq!(p.url, long);
    }

    #[test]
    fn links_found_like_the_desktop() {
        let t = "See https://example.com/a?b=1. And (http://x.test/p), or HTTPS://Up.Example/Q! `https://tick.test/x`";
        assert_eq!(
            links_in(t),
            vec!["https://example.com/a?b=1", "http://x.test/p", "HTTPS://Up.Example/Q", "https://tick.test/x"]
        );
        assert!(url_in_text("https://example.com/a?b=1", t));
        assert!(!url_in_text("https://example.com/a", t), "a prefix of a link isn't the link");
        assert!(!url_in_text("https://evil.test/", t));
        assert_eq!(first_link("no links, https:// alone"), None);
        assert_eq!(first_link("é https://é.test/ü."), Some("https://é.test/ü"));
    }

    #[test]
    fn one_time_links_are_skipped() {
        let yes = [
            "https://example.com/account?token=abc",
            "https://example.com/x?reset_token=1",
            "https://bucket.test/f.png?X-Amz-Signature=deadbeef",
            "https://example.com/cb?code=123&state=9",
            "https://example.com/u?key=1",
            "https://example.com/reset/abc",
            "https://example.com/users/verify",
            "https://example.com/invite/team",
            "https://example.com/email/unsubscribe?u=1",
            "https://example.com/login",
            "https://example.com/magic-link",
            "https://example.com/s/aB3dE5gH7jK9mN1pQ3rS5",
            "https://example.com/d/0123456789abcdef0123456789abcdef",
            "https://example.com/a/Reset",
            "https://example.com/%72eset",
            // A click-tracking link: the token is a query VALUE.
            "https://links.example.com/ls/click?upn=aB3dE5gH7jK9mN1pQ3rS5tU",
            "https://example.com/r?u=0123456789abcdef0123456789abcdef",
        ];
        for s in yes {
            assert!(looks_one_time(&url::Url::parse(s).expect(s)), "{s} should be skipped");
        }
        let no = [
            "https://example.com/news/story?id=7",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://blog.example.com/2026/11/a-long-article-title-about-rust-1a2b3c4d",
            "https://example.com/search?q=keyword&page=2",
            "https://example.com/products/blue-widget",
            "https://en.wikipedia.org/wiki/Rust_(programming_language)",
            "https://youtu.be/dQw4w9WgXcQ?si=AbCdEfGh12345678",
            "https://example.com/item?id=12345678901234567890",
        ];
        for s in no {
            assert!(!looks_one_time(&url::Url::parse(s).expect(s)), "{s} should get a preview");
        }
    }

    #[test]
    fn refs() {
        let r = ref_for(b"jpeg");
        assert!(is_thread_ref(&r), "{r}");
        assert!(!is_thread_ref("lp:sha256-ABC"));
        assert!(!is_thread_ref(&format!("lp:sha256-{}", "g".repeat(64))));
    }

    #[test]
    fn a_doc_without_a_preview_omits_every_key() {
        let p = LinkPreview::build("https://example.com/", None, None, None, None).expect("bare");
        assert_eq!(serde_json::to_string(&p).expect("json"), r#"{"url":"https://example.com/"}"#);
    }
}
