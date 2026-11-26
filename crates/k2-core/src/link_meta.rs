//! Read the preview fields from a page's head (`prd-link-previews-v1`
//! §4.2 rule 7). Only tokens are read, through the shared html5ever
//! tokenizer ([`crate::html_tokens`]): script, style and the other raw-text
//! elements are tokenized the way the tree builder would, so nothing inside
//! them reads as a tag. Reading stops at `</head>` or the first `<body>`.
//! Nothing is ever run.
//!
//! The order each field is taken from:
//! - title: `og:title`, `twitter:title`, `<title>`;
//! - site: `og:site_name`;
//! - description: `og:description`, `twitter:description`, `meta name=description`;
//! - image: `og:image:secure_url`, `og:image`, `og:image:url`, `twitter:image`, `twitter:image:src`;
//! - canonical: `<link rel=canonical>`, `og:url`.
//!
//! Relative URLs are resolved against the final response URL; only `http`
//! and `https` results are kept. The charset comes from the
//! `Content-Type` header, else `<meta charset>` / `http-equiv`, else UTF-8
//! (a byte-order mark wins over all three).

use std::collections::HashMap;

use html5ever::tokenizer::{CharacterTokens, EndTag, StartTag, TagToken};

use crate::html_tokens::tokenize;

/// The raw (uncleaned) fields a page offers. The caller cleans them
/// (`overlay::link_preview::LinkPreview::build`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageMeta {
    pub title: Option<String>,
    pub site_name: Option<String>,
    pub description: Option<String>,
    /// Absolute `http(s)` URL.
    pub image: Option<String>,
    /// Absolute `http(s)` URL.
    pub canonical: Option<String>,
}

impl PageMeta {
    /// Anything worth a card? (A site name alone isn't.)
    pub fn is_empty(&self) -> bool {
        self.title.is_none() && self.description.is_none() && self.image.is_none()
    }
}

/// The `charset` parameter of a `Content-Type` value.
pub fn charset_from_content_type(ct: &str) -> Option<String> {
    ct.split(';').skip(1).find_map(|p| {
        let (k, v) = p.split_once('=')?;
        (k.trim().eq_ignore_ascii_case("charset")).then(|| v.trim().trim_matches(['"', '\'']).to_string())
    })
}

/// Decode `bytes` to text: the header charset, else a `<meta>` charset,
/// else UTF-8. A BOM wins. Unknown labels fall through to the next source.
pub fn decode(bytes: &[u8], header_charset: Option<&str>) -> String {
    let enc = header_charset
        .and_then(|l| encoding_rs::Encoding::for_label(l.as_bytes()))
        .or_else(|| meta_charset(bytes).and_then(|l| encoding_rs::Encoding::for_label(l.as_bytes())))
        .unwrap_or(encoding_rs::UTF_8);
    let (text, _, _) = enc.decode(bytes);
    text.into_owned()
}

/// `<meta charset=…>` or `<meta http-equiv=content-type content="…;
/// charset=…">` in the head, read from an ASCII-compatible view.
fn meta_charset(bytes: &[u8]) -> Option<String> {
    let view = String::from_utf8_lossy(&bytes[..bytes.len().min(16 * 1024)]);
    let mut found: Option<String> = None;
    let mut done = false;
    tokenize(&view, |t| {
        if done || found.is_some() {
            return;
        }
        if let TagToken(tag) = t {
            match (tag.kind, &*tag.name) {
                (StartTag, "body") | (EndTag, "head") => done = true,
                (StartTag, "meta") => {
                    let attrs = attr_map(&tag.attrs);
                    if let Some(c) = attrs.get("charset") {
                        found = Some(c.trim().to_string());
                    } else if attrs.get("http-equiv").is_some_and(|v| v.eq_ignore_ascii_case("content-type")) {
                        found = attrs.get("content").and_then(|c| charset_from_content_type(c));
                    }
                }
                _ => {}
            }
        }
    });
    found
}

fn attr_map(attrs: &[html5ever::Attribute]) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for a in attrs {
        m.entry((*a.name.local).to_ascii_lowercase()).or_insert_with(|| a.value.to_string());
    }
    m
}

fn absolute(base: &url::Url, raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let u = base.join(raw).ok()?;
    matches!(u.scheme(), "http" | "https").then(|| u.to_string())
}

/// Parse the head of `text` (already decoded) against `base`.
pub fn parse_head(text: &str, base: &url::Url) -> PageMeta {
    let mut metas: HashMap<String, String> = HashMap::new();
    let mut canonical_link: Option<String> = None;
    let mut title: Option<String> = None;
    let mut in_title = false;
    let mut title_buf = String::new();
    let mut done = false;
    tokenize(text, |t| {
        if done {
            return;
        }
        match t {
            CharacterTokens(s) if in_title => title_buf.push_str(&s),
            TagToken(tag) => match (tag.kind, &*tag.name) {
                (StartTag, "body") | (EndTag, "head") => done = true,
                (StartTag, "title") if title.is_none() && !tag.self_closing => {
                    in_title = true;
                    title_buf.clear();
                }
                (EndTag, "title") if in_title => {
                    in_title = false;
                    title = Some(std::mem::take(&mut title_buf));
                }
                (StartTag, "meta") => {
                    let a = attr_map(&tag.attrs);
                    let key = a.get("property").or_else(|| a.get("name")).map(|k| k.trim().to_ascii_lowercase());
                    if let (Some(k), Some(v)) = (key, a.get("content")) {
                        metas.entry(k).or_insert_with(|| v.clone());
                    }
                }
                (StartTag, "link") if canonical_link.is_none() => {
                    let a = attr_map(&tag.attrs);
                    let is_canonical =
                        a.get("rel").is_some_and(|r| r.split_ascii_whitespace().any(|t| t.eq_ignore_ascii_case("canonical")));
                    if is_canonical {
                        canonical_link = a.get("href").cloned();
                    }
                }
                _ => {}
            },
            _ => {}
        }
    });
    let pick = |keys: &[&str]| keys.iter().find_map(|k| metas.get(*k).filter(|v| !v.trim().is_empty()).cloned());
    let image = ["og:image:secure_url", "og:image", "og:image:url", "twitter:image", "twitter:image:src"]
        .iter()
        .find_map(|k| metas.get(*k).and_then(|v| absolute(base, v)));
    let canonical = canonical_link.as_deref().and_then(|c| absolute(base, c)).or_else(|| metas.get("og:url").and_then(|v| absolute(base, v)));
    PageMeta {
        title: pick(&["og:title", "twitter:title"]).or(title.filter(|t| !t.trim().is_empty())),
        site_name: pick(&["og:site_name"]),
        description: pick(&["og:description", "twitter:description", "description"]),
        image,
        canonical,
    }
}

/// Decode and parse in one step.
pub fn parse(bytes: &[u8], header_charset: Option<&str>, base: &url::Url) -> PageMeta {
    parse_head(&decode(bytes, header_charset), base)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> url::Url {
        url::Url::parse("https://example.com/news/story?id=7").expect("base")
    }

    #[test]
    fn og_wins_over_twitter_and_title() {
        let html = r#"<!doctype html><html><head><title>Plain</title>
            <meta name="twitter:title" content="Tw">
            <meta property="og:title" content="OG &amp; more">
            <meta property="og:site_name" content="Example News">
            <meta name="description" content="Desc">
            <meta property="og:image" content="/img/a.png">
            <link rel="Canonical" href="/news/story">
            </head><body><meta property="og:description" content="late"></body></html>"#;
        let m = parse_head(html, &base());
        assert_eq!(m.title.as_deref(), Some("OG & more"), "entities decoded");
        assert_eq!(m.site_name.as_deref(), Some("Example News"));
        assert_eq!(m.description.as_deref(), Some("Desc"), "nothing after <body> is read");
        assert_eq!(m.image.as_deref(), Some("https://example.com/img/a.png"), "relative og:image resolved");
        assert_eq!(m.canonical.as_deref(), Some("https://example.com/news/story"));
    }

    #[test]
    fn fallbacks() {
        let html = "<head><title> Only &lt;title&gt; </title><meta name=twitter:description content=TD><meta name=twitter:image content='https://cdn.test/t.jpg'><meta property=og:url content='https://example.com/c'></head>";
        let m = parse_head(html, &base());
        assert_eq!(m.title.as_deref(), Some(" Only <title> "));
        assert_eq!(m.description.as_deref(), Some("TD"));
        assert_eq!(m.image.as_deref(), Some("https://cdn.test/t.jpg"));
        assert_eq!(m.canonical.as_deref(), Some("https://example.com/c"));
        let secure = "<meta property='og:image' content='http://a.test/1.png'><meta property='og:image:secure_url' content='https://a.test/1.png'>";
        assert_eq!(parse_head(secure, &base()).image.as_deref(), Some("https://a.test/1.png"));
    }

    #[test]
    fn title_inside_script_or_style_is_not_read() {
        let html = r#"<head><script>document.write("<title>Evil</title><meta property='og:title' content='Evil'>")</script>
            <style>/* <title>Nope</title> */</style><noscript><meta property="og:image" content="https://x.test/n.png"></noscript>
            <title>Real</title></head>"#;
        let m = parse_head(html, &base());
        assert_eq!(m.title.as_deref(), Some("Real"));
        assert_eq!(m.image, None, "a tag inside noscript is raw text");
    }

    #[test]
    fn javascript_and_data_urls_dropped() {
        let html = "<head><link rel=canonical href='javascript:alert(1)'><meta property=og:image content='data:image/png;base64,AAAA'><meta property=og:url content='file:///etc/passwd'><title>t</title></head>";
        let m = parse_head(html, &base());
        assert_eq!(m.canonical, None);
        assert_eq!(m.image, None);
    }

    #[test]
    fn charset_from_header_meta_or_utf8() {
        // "日本" in Shift_JIS, declared by meta.
        let mut sjis = b"<html><head><meta charset=\"Shift_JIS\"><title>".to_vec();
        sjis.extend_from_slice(&[0x93, 0xfa, 0x96, 0x7b]);
        sjis.extend_from_slice(b"</title></head>");
        assert_eq!(parse(&sjis, None, &base()).title.as_deref(), Some("日本"));
        // "Привет" in windows-1251, declared by the header only.
        let mut cp = b"<head><title>".to_vec();
        cp.extend_from_slice(&[0xcf, 0xf0, 0xe8, 0xe2, 0xe5, 0xf2]);
        cp.extend_from_slice(b"</title></head>");
        let ct = "text/html; charset=windows-1251";
        assert_eq!(parse(&cp, charset_from_content_type(ct).as_deref(), &base()).title.as_deref(), Some("Привет"));
        // http-equiv form.
        let mut eq = b"<head><meta http-equiv=\"Content-Type\" content=\"text/html; charset=windows-1251\"><title>".to_vec();
        eq.extend_from_slice(&[0xcf, 0xf0, 0xe8, 0xe2, 0xe5, 0xf2]);
        eq.extend_from_slice(b"</title></head>");
        assert_eq!(parse(&eq, None, &base()).title.as_deref(), Some("Привет"));
        // No declaration: UTF-8.
        assert_eq!(parse("<title>café</title>".as_bytes(), None, &base()).title.as_deref(), Some("café"));
        assert_eq!(charset_from_content_type("text/html; Charset=\"UTF-8\"").as_deref(), Some("UTF-8"));
    }

    #[test]
    fn empty_page_has_no_metadata() {
        assert!(parse_head("<html><head></head><body><h1>Hi</h1></body></html>", &base()).is_empty());
        let only_site = parse_head("<meta property=og:site_name content=S>", &base());
        assert!(only_site.is_empty());
    }
}
