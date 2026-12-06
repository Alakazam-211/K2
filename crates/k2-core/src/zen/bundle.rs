//! The widget bundler (prd-zen-user-widgets-v2 UW8–UW10, UW13, UW46).
//!
//! A custom widget is one flat folder: an entry HTML file, local `*.js` and
//! `*.css`, and image and font assets. The daemon turns it into ONE
//! document the sealed frame loads from `srcdoc`:
//!
//! - `<script src="x.js">` → the file's text inline; `<link
//!   rel="stylesheet" href="x.css">` → `<style>`;
//! - `src` on `img`, `source`, `audio`, `video` (and `poster`, and an SVG
//!   `<image href>`) naming a folder file, and `url(x.png)` in CSS → a
//!   `data:` URL;
//! - every `<script>` gets `nonce="<N>"`; `N` is filled in per response
//!   ([`Bundle::render`]), so the widget CSP (`script-src 'nonce-N'`) runs
//!   only the scripts the daemon bundled, never markup injected later
//!   (an agent's text put into `innerHTML`);
//! - `window.K2_ASSETS` (name → `data:` URL) is set by a nonced script
//!   before the widget's first script, so `k2.asset("cat.png")` works.
//!
//! The bundle hash is the widget's **version**: the sha256 of the document
//! with every nonce empty, a 0 byte, and the manifest's run fields
//! ([`Bundle::bound`], `widgets::version_digest`; 0.46.5 S0). It is stable
//! across responses, and a manifest-only change (caps, reads, sources,
//! libraries) is a new version, as a code change is. HTML is read with html5ever's
//! tokenizer (the copy `feedback_brief` uses) and written back token by
//! token; comments are dropped.
//!
//! Errors stop a version (the last good one stays live); warnings never
//! block. Every finding is `widgets/<name>/<file>:line:col` (the Z13
//! shape).

use std::cell::RefCell;
use std::collections::BTreeMap;

use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    BufferQueue, CharacterTokens, CommentToken, DoctypeToken, EndTag, NullCharacterToken, StartTag, Tag, TagToken,
    Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};
use sha2::{Digest, Sha256};

use super::schema::Diagnostic;
use crate::jscheck::{self, Lang, Severity, Surface};
use crate::brand::{CLI_NAME, PRODUCT_NAME};
use crate::{cli_name, product_name};

/// Code (HTML + JS + CSS that is inlined; assets and K2's libraries
/// excluded) per widget: over it is an error (UW8; 1 MB from 0.46.5, WS1).
pub const MAX_CODE_BYTES: usize = 1024 * 1024;
/// Code above this (strictly) gets one size warning, never an error
/// (0.46.5 WS2, Rosson 2026-10-26).
pub const WARN_CODE_BYTES: usize = 512 * 1024;
/// The bundled document, assets included (UW8; 3.5 MB from 0.46.5, WS6:
/// the code cap rose by 0.5 MB, so the room for images stays as it was).
pub const MAX_BUNDLE_BYTES: usize = 3 * 1024 * 1024 + 512 * 1024;

/// A byte count in K2's own words: "740 KB", "1 MB", "3.5 MB" (1 KB = 1,024
/// bytes, as the limits are).
pub fn human_bytes(n: usize) -> String {
    const KB: usize = 1024;
    const MB: usize = 1024 * 1024;
    if n >= MB {
        let tenths = (n * 10 + MB / 2) / MB;
        if tenths % 10 == 0 {
            format!("{} MB", tenths / 10)
        } else {
            format!("{}.{} MB", tenths / 10, tenths % 10)
        }
    } else if n >= KB {
        format!("{} KB", (n + KB / 2) / KB)
    } else {
        format!("{n} bytes")
    }
}

/// The large-widget warning's text (WS2), for `code` bytes of code.
pub fn large_widget_message(code: usize) -> String {
    format!(
        "this widget is large: {} of code ({PRODUCT_NAME} warns above {}; the limit is {})",
        human_bytes(code),
        human_bytes(WARN_CODE_BYTES),
        human_bytes(MAX_CODE_BYTES)
    )
}

/// The large-widget warning's suggestion (WS2).
pub const LARGE_WIDGET_SUGGESTION: &str =
    concat!("consider splitting it or using an App; ", product_name!(), "'s shared libraries don't count toward the limit (", cli_name!(), " zen guide libs)");

/// Asset file types K2 inlines (UW8): extension → MIME. No SVG in this
/// cut, as for theme backgrounds.
pub const ASSET_TYPES: &[(&str, &str)] = &[
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("webp", "image/webp"),
    ("gif", "image/gif"),
    ("woff2", "font/woff2"),
];

/// The MIME type of an asset file name, by extension (case-insensitive).
pub fn asset_mime(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    ASSET_TYPES.iter().find(|(e, _)| *e == ext).map(|(_, m)| *m)
}

/// What an asset's first bytes say it is.
pub fn sniff_asset(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("image/webp")
    } else if b.starts_with(b"wOF2") {
        Some("font/woff2")
    } else {
        None
    }
}

/// A bundled document with its nonce slots. `parts.join(nonce)` is the
/// document a frame loads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundle {
    parts: Vec<String>,
    /// The version hash (hex): [`version_hash`] of the nonce-free document
    /// and [`Bundle::digest`]. The signer gate, the data door's stale
    /// check, the frame key, runs and history all key on it.
    pub hash: String,
    /// HTML + JS + CSS bytes inlined (UW8: warn above 512 KB, limit 1 MB).
    pub code_bytes: usize,
    /// The manifest's run fields in canonical JSON (`widgets::version_digest`);
    /// empty for a bundle the bundler made and nobody bound yet.
    digest: String,
}

/// The version hash of a nonce-free document and a manifest digest:
/// `sha256(template ‖ 0x00 ‖ digest)` (0.46.5 S0, vs-live L1).
pub fn version_hash(template: &str, digest: &str) -> String {
    let mut h = Sha256::new();
    h.update(template.as_bytes());
    h.update([0u8]);
    h.update(digest.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

impl Bundle {
    fn new(parts: Vec<String>, code_bytes: usize, digest: String) -> Self {
        let hash = version_hash(&parts.concat(), &digest);
        Self { parts, hash, code_bytes, digest }
    }

    /// This document bound to a manifest digest: the hash becomes the
    /// version of both (`widgets::check_files` binds every bundle it
    /// returns).
    pub fn bound(self, digest: String) -> Self {
        Self::new(self.parts, self.code_bytes, digest)
    }

    /// The manifest digest this version is bound to.
    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// The hash K2 before 0.46.5 gave this document: the sha256 of the
    /// nonce-free document alone. Only the one-time carry of old
    /// signatures (`zen::version_carry`) and `last-good.json`'s downgrade
    /// field read it.
    pub fn template_hash(&self) -> String {
        sha256_hex(self.template().as_bytes())
    }

    /// The document with `nonce` in every script's `nonce` attribute.
    pub fn render(&self, nonce: &str) -> String {
        self.parts.join(nonce)
    }

    /// The document with every nonce empty: what the hash covers and what
    /// `last-good.html` holds.
    pub fn template(&self) -> String {
        self.parts.concat()
    }

    /// Byte offsets in [`Bundle::template`] where a nonce goes.
    pub fn nonce_offsets(&self) -> Vec<usize> {
        let mut at = 0;
        let mut out = Vec::new();
        for p in &self.parts[..self.parts.len().saturating_sub(1)] {
            at += p.len();
            out.push(at);
        }
        out
    }

    /// The size of the template (the rendered document adds 24 bytes per
    /// script).
    pub fn bytes(&self) -> usize {
        self.parts.iter().map(String::len).sum()
    }

    /// Rebuild from a stored template, its nonce offsets and the manifest
    /// digest it is bound to. `None` when an offset is out of order, past
    /// the end, or not on a char boundary.
    pub fn from_template(html: &str, offsets: &[usize], code_bytes: usize, digest: String) -> Option<Self> {
        let mut parts = Vec::with_capacity(offsets.len() + 1);
        let mut prev = 0;
        for &o in offsets {
            if o < prev || o > html.len() || !html.is_char_boundary(o) {
                return None;
            }
            parts.push(html[prev..o].to_string());
            prev = o;
        }
        parts.push(html[prev..].to_string());
        Some(Self::new(parts, code_bytes, digest))
    }
}

/// 16 random bytes, base64: one per bundle response (UW9).
pub fn new_nonce() -> String {
    use base64::Engine as _;
    let mut b = [0u8; 16];
    getrandom::getrandom(&mut b).unwrap_or_else(|e| panic!("OS random for a widget nonce: {e}"));
    base64::engine::general_purpose::STANDARD.encode(b)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The result of bundling one folder.
#[derive(Debug, Clone, Default)]
pub struct BundleOut {
    pub bundle: Option<Bundle>,
    pub errors: Vec<Diagnostic>,
    pub warnings: Vec<Diagnostic>,
    /// Every top-level name the widget's scripts declare (WL16).
    pub declared: std::collections::BTreeSet<String>,
    /// Globals the scripts read without declaring them, each once, in
    /// document order, with where it is first read (WL16): `(name, place)`.
    pub globals_read: Vec<(String, Diagnostic)>,
}

/// What a `src` / `href` / `url()` value names.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Ref {
    Empty,
    Fragment,
    Data,
    /// A URL with a scheme or `//`.
    Remote(String),
    /// A path with `/`, `\` or `..`.
    Path,
    /// A file in the folder (leading `./`, `?…` and `#…` dropped).
    Local(String),
}

fn classify(v: &str) -> Ref {
    let v = v.trim();
    if v.is_empty() {
        return Ref::Empty;
    }
    if v.starts_with('#') {
        return Ref::Fragment;
    }
    if v.len() >= 5 && v[..5].eq_ignore_ascii_case("data:") {
        return Ref::Data;
    }
    if v.starts_with("//") {
        return Ref::Remote(v.to_string());
    }
    if let Some((scheme, _)) = v.split_once(':') {
        let ok_scheme = scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'));
        if ok_scheme {
            return Ref::Remote(scheme.to_ascii_lowercase());
        }
    }
    let v = v.strip_prefix("./").unwrap_or(v);
    let v = v.split(['?', '#']).next().unwrap_or(v);
    if v.contains('/') || v.contains('\\') || v.contains("..") || v.starts_with('.') || v.is_empty() {
        return Ref::Path;
    }
    Ref::Local(v.to_string())
}

const NETWORK: &str = "widgets can't load from the network in this version; put the file in the widget's folder";
const FLAT: &str = "widgets are one flat folder: name the file itself (like \"cat.png\"), with no folders or ..";

fn remote_message(scheme: &str) -> String {
    if scheme == "javascript" {
        "javascript: URLs don't run in a widget; use addEventListener in a script file".to_string()
    } else {
        NETWORK.to_string()
    }
}

/// Elements a widget can't use (UW10).
const BANNED_ELEMENTS: &[(&str, &str)] = &[
    ("iframe", "<iframe> isn't allowed in a widget: a widget can't hold other pages"),
    ("frame", "<frame> isn't allowed in a widget: a widget can't hold other pages"),
    ("frameset", "<frameset> isn't allowed in a widget: a widget can't hold other pages"),
    ("object", "<object> isn't allowed in a widget"),
    ("embed", "<embed> isn't allowed in a widget"),
    ("applet", "<applet> isn't allowed in a widget"),
    ("portal", "<portal> isn't allowed in a widget"),
    ("base", "<base> isn't allowed in a widget: name files by their own names"),
];

/// Attributes that hold a URL: any network value is an error.
const URL_ATTRS: &[&str] = &[
    "src", "href", "poster", "action", "formaction", "xlink:href", "background", "data", "cite", "longdesc", "ping",
    "manifest", "codebase", "archive", "icon",
];

/// 1-based `(line, col)` of byte `off` in `text`.
fn line_col(text: &str, off: usize) -> (usize, usize) {
    crate::jscheck::line_col(text, off)
}

/// Escape inlined JS so it can't end its `<script>` early or enter the
/// HTML parser's double-escaped state.
fn escape_script(js: &str) -> String {
    escape_close(js, "</script").replace("<!--", "<\\!--")
}

/// Escape inlined CSS so it can't end its `<style>` early.
fn escape_style(css: &str) -> String {
    escape_close(css, "</style")
}

/// Write every case-insensitive `needle` (ASCII, starting `</`) in `s` as
/// `<\/` plus the original letters. ASCII lowering keeps byte offsets.
fn escape_close(s: &str, needle: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let mut out = String::with_capacity(s.len() + 8);
    let mut last = 0;
    for (i, _) in lower.match_indices(needle) {
        out.push_str(&s[last..i]);
        out.push_str("<\\/");
        out.push_str(&s[i + 2..i + needle.len()]);
        last = i + needle.len();
    }
    out.push_str(&s[last..]);
    out
}

fn escape_text(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn escape_attr(s: &str) -> String {
    s.replace('&', "&amp;").replace('"', "&quot;")
}

/// Run html5ever's tokenizer over `html`, collecting `(token, line)`.
/// Switches to the raw-text states the tree builder would (a `<script>`
/// always, self-closing or not, as browsers do), so script and style
/// bodies never read as tags.
fn tokenize(html: &str) -> Vec<(Token, u64)> {
    struct Sink {
        out: RefCell<Vec<(Token, u64)>>,
    }
    impl TokenSink for Sink {
        type Handle = ();
        fn process_token(&self, token: Token, line: u64) -> TokenSinkResult<()> {
            let raw = match &token {
                TagToken(Tag { kind: StartTag, name, self_closing, .. }) => match &**name {
                    "script" => Some(TokenSinkResult::RawData(RawKind::ScriptData)),
                    "style" | "xmp" | "iframe" | "noembed" | "noframes" | "noscript" if !*self_closing => {
                        Some(TokenSinkResult::RawData(RawKind::Rawtext))
                    }
                    "title" | "textarea" if !*self_closing => Some(TokenSinkResult::RawData(RawKind::Rcdata)),
                    _ => None,
                },
                _ => None,
            };
            self.out.borrow_mut().push((token, line));
            raw.unwrap_or(TokenSinkResult::Continue)
        }
    }
    let input = BufferQueue::default();
    input.push_back(StrTendril::from(html));
    let tok = Tokenizer::new(Sink { out: RefCell::new(Vec::new()) }, TokenizerOpts::default());
    let _ = tok.feed(&input);
    tok.end();
    tok.sink.out.take()
}

/// Where a needle sits: the first match on `line` (1-based) or the lines
/// before it, searching back (the tokenizer reports a tag at its `>`).
fn find_col(src: &str, line: u64, needle: &str) -> (usize, usize) {
    let lines: Vec<&str> = src.split('\n').collect();
    let needle = needle.to_ascii_lowercase();
    let mut l = (line as usize).clamp(1, lines.len().max(1));
    loop {
        if let Some(text) = lines.get(l - 1) {
            if let Some(i) = text.to_ascii_lowercase().find(&needle) {
                return (l, text[..i].chars().count() + 1);
            }
        }
        if l == 1 {
            return ((line as usize).max(1), 1);
        }
        l -= 1;
    }
}

/// Where an element's text starts: just after the `>` of its start tag
/// (`open` is `<script` or `<style`), found from the tag's line.
fn after_tag(src: &str, line: u64, open: &str) -> (usize, usize) {
    let (l, c) = find_col(src, line, open);
    let Some(text) = src.split('\n').nth(l - 1) else { return (l, 1) };
    let start: usize = text.char_indices().nth(c - 1).map_or(text.len(), |(i, _)| i);
    match text[start..].find('>') {
        Some(gt) => (l, text[..start + gt + 1].chars().count() + 1),
        None => (l + 1, 1),
    }
}

/// One inline `<script>` in an HTML page (for App pages, `jscheck::app`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineScript {
    /// Where the body starts in the page: 1-based `(line, col)`.
    pub base: (usize, usize),
    pub body: String,
    /// The `type` attribute, if any.
    pub type_attr: Option<String>,
    /// A `src` script: the browser ignores its body.
    pub has_src: bool,
}

/// Every `<script>` body in `html`, read with the same tokenizer the
/// bundler uses (so a `</script>` inside a string ends it the same way).
pub fn inline_scripts(html: &str) -> Vec<InlineScript> {
    let mut out = Vec::new();
    let mut open: Option<InlineScript> = None;
    let mut open_line = 0u64;
    for (token, line) in tokenize(html) {
        if let Some(s) = open.as_mut() {
            match token {
                CharacterTokens(t) => {
                    s.body.push_str(&t);
                    continue;
                }
                NullCharacterToken => {
                    s.body.push('\u{FFFD}');
                    continue;
                }
                _ => {
                    let mut done = open.take().unwrap_or_else(|| unreachable!("open script"));
                    done.base = after_tag(html, open_line, "<script");
                    out.push(done);
                }
            }
        }
        if let TagToken(Tag { kind: StartTag, ref name, ref attrs, .. }) = token {
            if &**name == "script" {
                let attr = |k: &str| attrs.iter().find(|a| &*a.name.local == k).map(|a| a.value.to_string());
                open_line = line;
                open = Some(InlineScript { base: (1, 1), body: String::new(), type_attr: attr("type"), has_src: attr("src").is_some() });
            }
        }
    }
    if let Some(mut s) = open.take() {
        s.base = after_tag(html, open_line, "<script");
        out.push(s);
    }
    out
}

/// Builds the output document with nonce slots.
struct Out {
    parts: Vec<String>,
    cur: String,
}

impl Out {
    fn push(&mut self, s: &str) {
        self.cur.push_str(s);
    }
    fn nonce_attr(&mut self) {
        self.cur.push_str(" nonce=\"");
        self.parts.push(std::mem::take(&mut self.cur));
        self.cur.push('"');
    }
    fn finish(mut self) -> Vec<String> {
        self.parts.push(self.cur);
        self.parts
    }
}

/// Inside a raw-text element.
enum Raw {
    /// A `<script>`: `emit` is false when its `src` was inlined (or
    /// refused): the body is dropped, as a browser ignores it.
    Script { emit: bool, body: String, line: u64, lang: Option<Lang> },
    Style { body: String, line: u64 },
    /// `noscript`, `xmp`, …: passed through as written.
    Other { name: String },
}

struct Ctx<'a> {
    prefix: &'a str,
    entry: &'a str,
    src: &'a str,
    files: &'a BTreeMap<String, Vec<u8>>,
    errors: Vec<Diagnostic>,
    warnings: Vec<Diagnostic>,
    data_urls: BTreeMap<String, String>,
    code_bytes: usize,
    declared: std::collections::BTreeSet<String>,
    globals_read: Vec<(String, Diagnostic)>,
    /// Scripts that look like a copied library (WL17), reported at the end
    /// with the code size before and after.
    copies: Vec<Copied>,
}

/// One script that looks like a copy of K2's library `id`.
struct Copied {
    file: String,
    pos: (usize, usize),
    /// `None`: an inline `<script>` in the entry HTML.
    src: Option<String>,
    bytes: usize,
    id: String,
    line: String,
    title: String,
    how: &'static str,
}

impl Ctx<'_> {
    fn label(&self, file: &str) -> String {
        format!("{}/{file}", self.prefix)
    }

    fn error_at(&mut self, file: &str, pos: (usize, usize), msg: impl Into<String>) {
        self.errors.push(Diagnostic { suggestion: None, file: self.label(file), line: pos.0, col: pos.1, message: msg.into() });
    }

    fn html_error(&mut self, line: u64, needle: &str, msg: impl Into<String>) {
        let pos = find_col(self.src, line, needle);
        let entry = self.entry.to_string();
        self.error_at(&entry, pos, msg);
    }

    /// Parse and lint a script's text (crate::jscheck): parse errors stop
    /// the version, rule findings are warnings. `base` is where the text
    /// starts in `file` (an inline `<script>`); `None` = not JavaScript.
    fn js(&mut self, file: &str, text: &str, base: (usize, usize), lang: Option<Lang>) {
        let Some(lang) = lang else { return };
        let (findings, facts) = jscheck::check_with_facts(text, lang, Surface::Widget);
        for f in findings {
            let (line, col) = jscheck::line_col_from(text, f.offset as usize, base);
            let d = Diagnostic { file: self.label(file), line, col, message: f.message, suggestion: Some(f.suggestion) };
            match f.severity {
                Severity::Error => self.errors.push(d),
                Severity::Warning => self.warnings.push(d),
            }
        }
        // WL16: what the scripts declare and the globals they read.
        self.declared.extend(facts.declared);
        let mut reads: Vec<(String, u32)> = facts.unresolved.into_iter().collect();
        reads.sort_by_key(|(_, at)| *at);
        for (name, at) in reads {
            if self.globals_read.iter().any(|(n, _)| *n == name) {
                continue;
            }
            let (line, col) = jscheck::line_col_from(text, at as usize, base);
            let place = Diagnostic { file: self.label(file), line, col, message: String::new(), suggestion: None };
            self.globals_read.push((name, place));
        }
    }

    /// WL17 (vs-live L11): does this script body look like a copy of one of
    /// K2's libraries? By sha256 (K2's file or the npm package's own), by
    /// its banner in the first 1 KB, or (a `<script src>` file) by its name.
    /// Bodies under 16 KB are never flagged.
    fn note_copy(&mut self, file: &str, pos: (usize, usize), src: Option<&str>, body: &str) {
        let bytes = body.len();
        if bytes < COPY_FLOOR_BYTES {
            return;
        }
        let m = super::stdlib::zen_lib_manifest();
        let sum = sha256_hex(body.as_bytes());
        let newest = |id: &str| m.libs.iter().filter(|e| e.id == id).max_by(|a, b| super::stdlib::version_cmp(&a.version, &b.version));
        let mut hit: Option<(&super::stdlib::ZenLibEntry, &'static str)> = None;
        for e in &m.libs {
            if e.files.iter().any(|f| f.sha256 == sum || f.upstream_sha256.as_deref() == Some(sum.as_str())) {
                hit = Some((e, "byte for byte"));
                break;
            }
        }
        if hit.is_none() {
            let mut cut = body.len().min(super::stdlib::FINGERPRINT_WINDOW);
            while !body.is_char_boundary(cut) {
                cut -= 1;
            }
            let head = &body[..cut];
            hit =m.libs.iter().find(|e| e.fingerprints.iter().any(|f| head.contains(f.as_str()))).map(|e| (e, "by its banner"));
        }
        if hit.is_none() {
            if let Some(name) = src {
                let stem = name.to_ascii_lowercase();
                let stem = stem.trim_end_matches(".js");
                let matches = |id: &str| stem == id || stem.strip_prefix(id).is_some_and(|r| r.starts_with(['.', '-', '_']));
                hit = m.libs.iter().find(|e| matches(&e.id.to_ascii_lowercase())).map(|e| (e, "by its name")).or_else(|| {
                    COMMON_LIBRARIES
                        .iter()
                        .find(|(alias, _)| matches(alias))
                        .and_then(|(_, id)| newest(id))
                        .map(|e| (e, "by its name"))
                });
            }
        }
        if let Some((e, how)) = hit {
            let e = newest(&e.id).unwrap_or(e);
            self.copies.push(Copied {
                file: file.to_string(),
                pos,
                src: src.map(str::to_string),
                bytes,
                id: e.id.clone(),
                line: e.line.clone(),
                title: e.title.clone(),
                how,
            });
        }
    }

    /// A folder file as a `data:` URL, or the message why not.
    fn data_url(&mut self, name: &str) -> Result<String, String> {
        if let Some(u) = self.data_urls.get(name) {
            return Ok(u.clone());
        }
        let Some(bytes) = self.files.get(name) else {
            return Err(format!("'{name}' isn't in this widget's folder"));
        };
        let Some(mime) = asset_mime(name) else {
            return Err(format!(
                "'{name}' isn't an image or font; {PRODUCT_NAME} inlines .png, .jpg, .jpeg, .webp, .gif and .woff2"
            ));
        };
        use base64::Engine as _;
        let url = format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes));
        self.data_urls.insert(name.to_string(), url.clone());
        Ok(url)
    }

    /// A text file in the folder (`.js` / `.css`), counted as code.
    fn text_file(&mut self, name: &str, ext: &str) -> Result<String, String> {
        if !name.to_ascii_lowercase().ends_with(ext) {
            return Err(format!("'{name}' must be a {ext} file"));
        }
        let Some(bytes) = self.files.get(name) else {
            return Err(format!("'{name}' isn't in this widget's folder"));
        };
        let text = std::str::from_utf8(bytes).map_err(|_| format!("'{name}' is not UTF-8 text"))?;
        self.code_bytes += bytes.len();
        Ok(text.trim_start_matches('\u{feff}').to_string())
    }

    /// Rewrite `url(…)` in CSS to `data:` URLs; `@import` is an error.
    /// Findings go to `file` at `base` (+ the offset inside `css`).
    fn rewrite_css(&mut self, file: &str, css: &str, base: (usize, usize)) -> String {
        let at = |off: usize| {
            let (l, c) = line_col(css, off);
            if l == 1 { (base.0, base.1 + c - 1) } else { (base.0 + l - 1, c) }
        };
        let lower = css.to_ascii_lowercase();
        if let Some(i) = lower.find("@import") {
            let pos = at(i);
            self.error_at(file, pos, "@import doesn't load in a widget; link each CSS file from the HTML");
        }
        let mut out = String::with_capacity(css.len());
        let mut last = 0;
        let mut from = 0;
        while let Some(i) = lower[from..].find("url(").map(|i| i + from) {
            let start = i + 4;
            let Some(close_rel) = css[start..].find(')') else { break };
            let close = start + close_rel;
            let raw = css[start..close].trim();
            let value = raw.trim_matches(|c| c == '"' || c == '\'');
            let pos = at(i);
            let replacement = match classify(value) {
                Ref::Empty | Ref::Fragment | Ref::Data => None,
                Ref::Remote(s) => {
                    self.error_at(file, pos, remote_message(&s));
                    None
                }
                Ref::Path => {
                    self.error_at(file, pos, FLAT);
                    None
                }
                Ref::Local(name) => match self.data_url(&name) {
                    Ok(u) => Some(u),
                    Err(m) => {
                        self.error_at(file, pos, m);
                        None
                    }
                },
            };
            if let Some(u) = replacement {
                out.push_str(&css[last..i]);
                out.push_str("url(\"");
                out.push_str(&u);
                out.push_str("\")");
                last = close + 1;
            }
            from = close + 1;
        }
        out.push_str(&css[last..]);
        out
    }
}

/// Bundle `entry` from `files` (every top-level file of the folder).
/// `prefix` labels findings (`widgets/<name>`). Asset size and type rules
/// are the folder check's (`widgets`); this checks what the HTML and CSS
/// reference.
pub fn bundle(prefix: &str, entry: &str, files: &BTreeMap<String, Vec<u8>>) -> BundleOut {
    let mut out = BundleOut::default();
    let Some(raw) = files.get(entry) else {
        out.errors.push(Diagnostic {
            suggestion: None,
            file: format!("{prefix}/manifest.json"),
            line: 1,
            col: 1,
            message: format!("the entry file '{entry}' isn't in this widget's folder"),
        });
        return out;
    };
    let Ok(text) = std::str::from_utf8(raw) else {
        out.errors.push(Diagnostic {
            suggestion: None,
            file: format!("{prefix}/{entry}"),
            line: 1,
            col: 1,
            message: format!("'{entry}' is not UTF-8 text"),
        });
        return out;
    };
    let src = text.trim_start_matches('\u{feff}');
    let mut cx = Ctx {
        prefix,
        entry,
        src,
        files,
        errors: Vec::new(),
        warnings: Vec::new(),
        data_urls: BTreeMap::new(),
        code_bytes: raw.len(),
        declared: std::collections::BTreeSet::new(),
        globals_read: Vec::new(),
        copies: Vec::new(),
    };
    let mut doc = Out { parts: Vec::new(), cur: String::new() };
    let mut raw_state: Option<Raw> = None;
    let mut assets_injected = false;
    let entry_owned = entry.to_string();

    for (token, line) in tokenize(src) {
        if let Some(state) = raw_state.as_mut() {
            let ends = matches!(&token, TagToken(Tag { kind: EndTag, name, .. })
                if match state { Raw::Script { .. } => &**name == "script", Raw::Style { .. } => &**name == "style", Raw::Other { name: n } => &**name == n.as_str() })
                || matches!(token, Token::EOFToken);
            if !ends {
                let text: String = match &token {
                    CharacterTokens(t) => t.to_string(),
                    NullCharacterToken => "\u{FFFD}".to_string(),
                    _ => String::new(),
                };
                match state {
                    Raw::Script { body, .. } | Raw::Style { body, .. } => body.push_str(&text),
                    Raw::Other { .. } => doc.push(&text),
                }
                continue;
            }
            match raw_state.take() {
                Some(Raw::Script { emit, body, line: l, lang }) => {
                    if emit {
                        let base = after_tag(src, l, "<script");
                        cx.js(&entry_owned, &body, base, lang);
                        if lang.is_some() {
                            cx.note_copy(&entry_owned, base, None, &body);
                        }
                        doc.push(&body);
                    }
                    doc.push("</script>");
                }
                Some(Raw::Style { body, line: l }) => {
                    let base = after_tag(src, l, "<style");
                    let css = cx.rewrite_css(&entry_owned, &body, base);
                    doc.push(&escape_style(&css));
                    doc.push("</style>");
                }
                Some(Raw::Other { name }) => doc.push(&format!("</{name}>")),
                None => {}
            }
            continue;
        }
        match token {
            DoctypeToken(d) => {
                let name = d.name.as_ref().map(|n| n.to_string()).unwrap_or_else(|| "html".into());
                doc.push(&format!("<!DOCTYPE {name}>"));
            }
            CommentToken(_) => {}
            CharacterTokens(t) => doc.push(&escape_text(&t)),
            NullCharacterToken => doc.push("\u{FFFD}"),
            TagToken(tag) if tag.kind == EndTag => {
                let name = &*tag.name;
                if BANNED_ELEMENTS.iter().any(|(n, _)| *n == name) || name == "link" {
                    continue;
                }
                doc.push(&format!("</{name}>"));
            }
            TagToken(tag) => {
                let name = tag.name.to_string();
                if let Some((_, msg)) = BANNED_ELEMENTS.iter().find(|(n, _)| *n == name) {
                    cx.html_error(line, &format!("<{name}"), *msg);
                    if !tag.self_closing && matches!(name.as_str(), "iframe") {
                        raw_state = Some(Raw::Other { name });
                    }
                    continue;
                }
                let attr = |k: &str| tag.attrs.iter().find(|a| &*a.name.local == k).map(|a| a.value.to_string());
                if name == "meta" && attr("http-equiv").is_some() {
                    cx.html_error(line, "http-equiv", "<meta http-equiv> isn't allowed in a widget");
                    continue;
                }
                // Inline event handlers never run under the nonce CSP.
                for a in &tag.attrs {
                    let an = a.name.local.to_string();
                    if an.len() > 2 && an.starts_with("on") {
                        cx.html_error(
                            line,
                            &format!("{an}="),
                            format!("{an}= won't run; use addEventListener in a script file"),
                        );
                    }
                }
                if name == "script" {
                    if !assets_injected {
                        assets_injected = true;
                        doc.push("<script");
                        doc.nonce_attr();
                        doc.push(">window.K2_ASSETS=Object.freeze(");
                        doc.push(&assets_json(&mut cx));
                        doc.push(");</script>");
                    }
                    let mut emit_body = true;
                    let mut opened = false;
                    let lang = jscheck::script_lang(attr("type").as_deref());
                    if let Some(s) = attr("src") {
                        emit_body = false;
                        match classify(&s) {
                            Ref::Local(file) => match cx.text_file(&file, ".js") {
                                Ok(js) => {
                                    cx.js(&file, &js, (1, 1), lang);
                                    cx.note_copy(&file, (1, 1), Some(&file), &js);
                                    write_start(&mut doc, "script", &tag, &["src", "nonce", "integrity", "crossorigin", "async", "defer"]);
                                    doc.nonce_attr();
                                    doc.push(">");
                                    doc.push(&escape_script(&js));
                                    opened = true;
                                }
                                Err(m) => cx.html_error(line, "src", m),
                            },
                            Ref::Remote(sch) => cx.html_error(line, "src", remote_message(&sch)),
                            Ref::Path => cx.html_error(line, "src", FLAT),
                            Ref::Empty | Ref::Fragment | Ref::Data => {
                                cx.html_error(line, "src", "a script's src names a .js file in the widget's folder")
                            }
                        }
                    } else {
                        write_start(&mut doc, "script", &tag, &["nonce", "integrity", "crossorigin"]);
                        doc.nonce_attr();
                        doc.push(">");
                        opened = true;
                    }
                    if opened {
                        raw_state = Some(Raw::Script { emit: emit_body, body: String::new(), line, lang });
                    } else {
                        // Refused: swallow its body and end tag.
                        doc.push("<script");
                        doc.nonce_attr();
                        doc.push(">");
                        raw_state = Some(Raw::Script { emit: false, body: String::new(), line, lang: None });
                    }
                    continue;
                }
                if name == "link" {
                    let rel = attr("rel").unwrap_or_default().to_ascii_lowercase();
                    let href = attr("href").unwrap_or_default();
                    let is_sheet = rel.split_ascii_whitespace().any(|r| r == "stylesheet");
                    match classify(&href) {
                        Ref::Remote(sch) => cx.html_error(line, "href", remote_message(&sch)),
                        Ref::Path => cx.html_error(line, "href", FLAT),
                        Ref::Local(file) if is_sheet => match cx.text_file(&file, ".css") {
                            Ok(css) => {
                                let css = cx.rewrite_css(&file, &css, (1, 1));
                                doc.push("<style>");
                                doc.push(&escape_style(&css));
                                doc.push("</style>");
                            }
                            Err(m) => cx.html_error(line, "href", m),
                        },
                        _ => {
                            let pos = find_col(src, line, "<link");
                            cx.warnings.push(Diagnostic {
                                suggestion: None,
                                file: cx.label(&entry_owned),
                                line: pos.0,
                                col: pos.1,
                                message: concat!(product_name!(), " ignores this <link>; only <link rel=\"stylesheet\" href=\"file.css\"> loads in a widget")
                                    .to_string(),
                            });
                        }
                    }
                    continue;
                }
                // Every other element: check URL attributes, inline assets.
                let mut rewritten: Vec<(String, String)> = Vec::with_capacity(tag.attrs.len());
                for a in &tag.attrs {
                    let an = a.name.local.to_string();
                    let av = a.value.to_string();
                    if an.len() > 2 && an.starts_with("on") {
                        continue;
                    }
                    if an == "srcset" || an == "imagesrcset" {
                        cx.html_error(line, &an, format!("{an} isn't supported in a widget; use src"));
                        continue;
                    }
                    if an == "style" {
                        let css = cx.rewrite_css(&entry_owned, &av, find_col(src, line, "style="));
                        rewritten.push((an, css));
                        continue;
                    }
                    if !URL_ATTRS.contains(&an.as_str()) {
                        rewritten.push((an, av));
                        continue;
                    }
                    let inlines = matches!(
                        (name.as_str(), an.as_str()),
                        ("img" | "source" | "audio" | "video" | "track" | "input" | "image", "src")
                            | ("video", "poster")
                            | ("image", "href" | "xlink:href")
                    );
                    match classify(&av) {
                        Ref::Empty | Ref::Fragment | Ref::Data => rewritten.push((an, av)),
                        Ref::Remote(sch) => cx.html_error(line, &format!("{an}="), remote_message(&sch)),
                        Ref::Path => cx.html_error(line, &format!("{an}="), FLAT),
                        Ref::Local(file) if inlines => match cx.data_url(&file) {
                            Ok(u) => rewritten.push((an, u)),
                            Err(m) => cx.html_error(line, &format!("{an}="), m),
                        },
                        Ref::Local(_) if matches!(name.as_str(), "a" | "area") => cx.html_error(
                            line,
                            &format!("{an}="),
                            "a widget is one page: links can only jump within it (href=\"#id\")",
                        ),
                        Ref::Local(file) => cx.html_error(
                            line,
                            &format!("{an}="),
                            format!("{PRODUCT_NAME} inlines '{file}' only from src on img, source, audio and video"),
                        ),
                    }
                }
                doc.push(&format!("<{name}"));
                for (k, v) in &rewritten {
                    doc.push(&format!(" {k}=\"{}\"", escape_attr(v)));
                }
                doc.push(if tag.self_closing { " />" } else { ">" });
                if !tag.self_closing && name == "style" {
                    raw_state = Some(Raw::Style { body: String::new(), line });
                } else if !tag.self_closing && matches!(name.as_str(), "noscript" | "xmp" | "noembed" | "noframes") {
                    raw_state = Some(Raw::Other { name });
                }
            }
            Token::EOFToken | Token::ParseError(_) => {}
        }
    }
    // An unterminated script or style: close it like a browser at EOF.
    match raw_state.take() {
        Some(Raw::Script { emit, body, line, lang }) => {
            if emit {
                cx.js(&entry_owned, &body, after_tag(src, line, "<script"), lang);
                doc.push(&body);
            }
            doc.push("</script>");
        }
        Some(Raw::Style { body, line }) => {
            let css = cx.rewrite_css(&entry_owned, &body, (line as usize, 1));
            doc.push(&escape_style(&css));
            doc.push("</style>");
        }
        Some(Raw::Other { name }) => doc.push(&format!("</{name}>")),
        None => {}
    }
    copied_library_warnings(&mut cx);
    if cx.code_bytes > MAX_CODE_BYTES {
        cx.errors.push(Diagnostic {
            suggestion: None,
            file: cx.label(&entry_owned),
            line: 1,
            col: 1,
            message: format!(
                "this widget's code (HTML, JS and CSS) is {} bytes; the limit is {}. Split it into widgets, move data into k2.store, use {PRODUCT_NAME}'s libraries ({CLI_NAME} zen guide libs), or make it an App",
                cx.code_bytes,
                human_bytes(MAX_CODE_BYTES)
            ),
        });
    } else if cx.code_bytes > WARN_CODE_BYTES {
        // WS2/WS3: a size fact, raised on every check while it stays large;
        // never an error, never a pause.
        cx.warnings.push(Diagnostic {
            suggestion: Some(LARGE_WIDGET_SUGGESTION.to_string()),
            file: cx.label(&entry_owned),
            line: 1,
            col: 1,
            message: large_widget_message(cx.code_bytes),
        });
    }
    let bundle = Bundle::new(doc.finish(), cx.code_bytes, String::new());
    if bundle.bytes() > MAX_BUNDLE_BYTES {
        cx.errors.push(Diagnostic {
            suggestion: None,
            file: cx.label(&entry_owned),
            line: 1,
            col: 1,
            message: format!(
                "the bundled widget is {} bytes; the limit is {MAX_BUNDLE_BYTES} bytes ({}). Use smaller images",
                bundle.bytes(),
                human_bytes(MAX_BUNDLE_BYTES)
            ),
        });
    }
    out.declared = std::mem::take(&mut cx.declared);
    out.globals_read = std::mem::take(&mut cx.globals_read);
    out.errors = cx.errors;
    out.warnings = cx.warnings;
    if out.errors.is_empty() {
        out.bundle = Some(bundle);
    }
    out
}

/// `window.K2_ASSETS`: every asset in the folder, name → `data:` URL, as a
/// JSON object safe inside `<script>`.
fn assets_json(cx: &mut Ctx<'_>) -> String {
    let names: Vec<String> = cx.files.keys().filter(|n| asset_mime(n).is_some()).cloned().collect();
    let mut map = serde_json::Map::new();
    for n in names {
        if let Ok(u) = cx.data_url(&n) {
            map.insert(n, serde_json::Value::String(u));
        }
    }
    serde_json::Value::Object(map)
        .to_string()
        .replace('<', "\\u003c")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

/// Write `<name attrs…` (no closing `>`), skipping `skip` and handlers.
fn write_start(doc: &mut Out, name: &str, tag: &Tag, skip: &[&str]) {
    doc.push(&format!("<{name}"));
    for a in &tag.attrs {
        let an = &*a.name.local;
        if skip.contains(&an) || (an.len() > 2 && an.starts_with("on")) {
            continue;
        }
        doc.push(&format!(" {an}=\"{}\"", escape_attr(&a.value)));
    }
}

/// File-name stems that mean one of K2's libraries (UWB17): `(stem, id)`.
/// A library's own id always counts too.
const COMMON_LIBRARIES: &[(&str, &str)] = &[
    ("pixi", "pixi.js"),
    ("matter", "matter-js"),
    ("chart", "chart.js"),
    ("anime", "animejs"),
    ("lottie", "lottie-web"),
    ("rough", "roughjs"),
    ("purify", "dompurify"),
    ("highlight", "highlight.js"),
    ("babylon", "babylonjs"),
    ("plotly", "plotly.js-dist-min"),
    ("globe", "globe.gl"),
    ("cannon", "cannon-es"),
];

/// A script body this big or bigger may be a copied library (WL17: 16 KB,
/// was 30 KB and names only).
pub const COPY_FLOOR_BYTES: usize = 16 * 1024;

/// WL17's warning for each copy, with the saving: the file (or inline
/// script), its size, and the code before and after.
fn copied_library_warnings(cx: &mut Ctx<'_>) {
    let before = cx.code_bytes;
    for c in std::mem::take(&mut cx.copies) {
        let what = match &c.src {
            Some(f) => format!("remove {f} ({})", human_bytes(c.bytes)),
            None => format!("remove this inline <script> ({})", human_bytes(c.bytes)),
        };
        let after = before.saturating_sub(c.bytes);
        let file = cx.label(&c.file);
        cx.warnings.push(Diagnostic {
            suggestion: Some(format!(
                "{what} and add \"{}@{}\" to requires.libs; code drops from {} to {} ({CLI_NAME} zen guide libs)",
                c.id,
                c.line,
                human_bytes(before),
                human_bytes(after)
            )),
            file,
            line: c.pos.0,
            col: c.pos.1,
            message: format!(
                "this looks like a copy of {} ({}, matched {}); {PRODUCT_NAME} ships it as a shared library that doesn't count toward the code limit",
                c.title, c.id, c.how
            ),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(list: &[(&str, &[u8])]) -> BTreeMap<String, Vec<u8>> {
        list.iter().map(|(n, b)| (n.to_string(), b.to_vec())).collect()
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n0000";

    #[test]
    fn inlines_scripts_styles_and_assets_with_nonce_slots() {
        let f = files(&[
            (
                "index.html",
                b"<!doctype html>\n<html><head><link rel=\"stylesheet\" href=\"a.css\"></head>\n<body><img src=\"cat.png\" alt=\"a & b\">\n<p>1 &lt; 2</p><!-- gone -->\n<script src=\"./a.js\"></script>\n<script>k2.ready()</script></body></html>\n",
            ),
            ("a.js", b"console.log('</script>')"),
            ("a.css", b"body { background: url(cat.png) }"),
            ("cat.png", PNG),
        ]);
        let out = bundle("widgets/w", "index.html", &f);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let b = out.bundle.expect("bundle");
        let html = b.render("NONCE");
        assert_eq!(html.matches("nonce=\"NONCE\"").count(), 3, "assets script + 2 scripts: {html}");
        assert!(!html.contains("src=\"./a.js\"") && !html.contains("src=\"cat.png\""), "{html}");
        assert!(html.contains("window.K2_ASSETS=Object.freeze({\"cat.png\":\"data:image/png;base64,"));
        assert!(html.contains("<img src=\"data:image/png;base64,"));
        assert!(html.contains("url(\"data:image/png;base64,"));
        assert!(html.contains("console.log('<\\/script>')"), "{html}");
        assert!(html.contains("alt=\"a &amp; b\""));
        assert!(html.contains("<p>1 &lt; 2</p>"));
        assert!(!html.contains("gone"), "comments are dropped");
        assert_eq!(b.render("x").len(), b.template().len() + 3, "three one-byte nonces");
        assert_eq!(b.hash, version_hash(&b.template(), ""), "unbound: the template and an empty digest");
        assert_eq!(b.template_hash(), sha256_hex(b.template().as_bytes()));
        assert_eq!(b.render("A") != b.render("B"), true);
        let again = Bundle::from_template(&b.template(), &b.nonce_offsets(), b.code_bytes, String::new()).expect("rebuild");
        assert_eq!(again, b);
        // S0: binding a manifest digest changes the version, never the document.
        let bound = b.clone().bound("{\"caps\":[]}".into());
        assert_ne!(bound.hash, b.hash);
        assert_eq!(bound.template(), b.template());
        assert_eq!(bound.hash, version_hash(&b.template(), "{\"caps\":[]}"));
        let rebuilt =
            Bundle::from_template(&bound.template(), &bound.nonce_offsets(), bound.code_bytes, bound.digest().to_string())
                .expect("rebuild bound");
        assert_eq!(rebuilt, bound);
    }

    #[test]
    fn escape_close_keeps_case_and_text() {
        assert_eq!(escape_script("a</SCRIPT>b<!--c"), "a<\\/SCRIPT>b<\\!--c");
        assert_eq!(escape_style("x</style y"), "x<\\/style y");
        assert_eq!(escape_script("plain"), "plain");
    }

    fn one_error(html: &str) -> Diagnostic {
        let f = files(&[("index.html", html.as_bytes()), ("ok.js", b"1"), ("cat.png", PNG)]);
        let out = bundle("widgets/w", "index.html", &f);
        assert_eq!(out.errors.len(), 1, "{html}: {:?}", out.errors);
        assert!(out.bundle.is_none());
        out.errors[0].clone()
    }

    #[test]
    fn each_bad_line_is_one_error_at_its_place() {
        for (html, line, col, has) in [
            ("<p>\n<script src=\"https://cdn.example.test/x.js\"></script>", 2, 9, "network"),
            ("<p>\n<link rel=\"stylesheet\" href=\"//cdn.example.test/x.css\">", 2, 24, "network"),
            ("<p>\n  <script src=\"../x.js\"></script>", 2, 11, "flat folder"),
            ("<script src=\"missing.js\"></script>", 1, 9, "isn't in this widget's folder"),
            ("<p>\n<button onclick=\"go()\">x</button>", 2, 9, "addEventListener"),
            ("<iframe src=\"x.html\"></iframe>", 1, 1, "<iframe>"),
            ("<p></p>\n<base href=\"x\">", 2, 1, "<base>"),
            ("<meta http-equiv=\"refresh\" content=\"0\">", 1, 7, "http-equiv"),
            ("<img srcset=\"cat.png 2x\">", 1, 6, "srcset"),
            ("<a href=\"javascript:alert(1)\">x</a>", 1, 4, "javascript:"),
            ("<style>@import \"x.css\";</style>", 1, 8, "@import"),
        ] {
            let d = one_error(html);
            assert_eq!((d.line, d.col), (line, col), "{html}: {d:?}");
            assert!(d.message.contains(has), "{html}: {}", d.message);
            assert_eq!(d.file, "widgets/w/index.html");
        }
    }

    #[test]
    fn js_warnings_name_their_place_and_never_block() {
        let f = files(&[
            ("index.html", b"<script src=\"a.js\"></script>"),
            (
                "a.js",
                b"// fetch( in a comment\nel.innerHTML = t\nfetch('/x')\nlocalStorage.x = 1\nconst y = eval('1')\nmyfetch(1)\n",
            ),
        ]);
        let out = bundle("widgets/w", "index.html", &f);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert!(out.bundle.is_some());
        let got: Vec<(usize, usize, String)> =
            out.warnings.iter().map(|d| (d.line, d.col, d.message.split(':').next().unwrap_or("").to_string())).collect();
        for want in [(2, 1, "innerHTML"), (3, 1, "fetch"), (4, 1, "localStorage"), (5, 11, "eval")] {
            assert!(got.contains(&(want.0, want.1, want.2.to_string())), "missing {want:?} in {got:?}");
        }
        assert_eq!(got.len(), 4, "myfetch( is not fetch(, and a comment is not code: {got:?}");
        assert!(out.warnings.iter().all(|d| d.file == "widgets/w/a.js"));
        assert!(out.warnings.iter().all(|d| d.suggestion.as_deref().is_some_and(|s| !s.is_empty())), "{:?}", out.warnings);
    }

    #[test]
    fn a_script_that_does_not_parse_stops_the_version_at_its_place() {
        let f = files(&[("index.html", b"<script src=\"a.js\"></script>"), ("a.js", b"const a = 1\nconst b = ;\n")]);
        let out = bundle("widgets/w", "index.html", &f);
        assert!(out.bundle.is_none(), "a parse error stops the version");
        assert_eq!(out.errors.len(), 1, "{:?}", out.errors);
        let e = &out.errors[0];
        assert_eq!((e.file.as_str(), e.line), ("widgets/w/a.js", 2), "{e:?}");
        assert!(e.suggestion.as_deref().is_some_and(|s| s.contains("doesn't parse")), "{e:?}");
    }

    #[test]
    fn inline_script_findings_are_placed_in_the_html_file() {
        let html = b"<!doctype html>\n<p>hi</p>\n<script>\n  const ok = 1\n  el.innerHTML = ok\n</script>\n";
        let out = bundle("widgets/w", "index.html", &files(&[("index.html", html)]));
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let w: Vec<(&str, usize, usize)> = out.warnings.iter().map(|d| (d.file.as_str(), d.line, d.col)).collect();
        assert_eq!(w, vec![("widgets/w/index.html", 5, 3)]);
        let broken = b"<!doctype html>\n<script>\n  const ok = 1\n  const no = ;\n</script>\n";
        let out = bundle("widgets/w", "index.html", &files(&[("index.html", broken)]));
        let e: Vec<(&str, usize)> = out.errors.iter().map(|d| (d.file.as_str(), d.line)).collect();
        assert_eq!(e, vec![("widgets/w/index.html", 4)]);
    }

    #[test]
    fn import_needs_a_module_script_and_json_scripts_are_not_code() {
        let classic = files(&[("index.html", b"<script src=\"a.js\"></script>"), ("a.js", b"import x from './b.js'\nx()\n")]);
        let out = bundle("widgets/w", "index.html", &classic);
        assert_eq!(out.errors.iter().map(|d| (d.line, d.col)).collect::<Vec<_>>(), vec![(1, 1)], "{:?}", out.errors);
        assert!(out.errors[0].message.contains("type=\"module\""), "{:?}", out.errors);
        let module =
            files(&[("index.html", b"<script type=\"module\" src=\"a.js\"></script>"), ("a.js", b"import x from './b.js'\nx()\n")]);
        let out = bundle("widgets/w", "index.html", &module);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert!(out.warnings.iter().any(|d| d.message.starts_with("import:")), "{:?}", out.warnings);
        let data = files(&[("index.html", b"<script type=\"application/json\" id=\"cfg\">{\"a\": 1, \"b\": [}</script>")]);
        let out = bundle("widgets/w", "index.html", &data);
        assert!(out.errors.is_empty() && out.warnings.is_empty(), "{:?} {:?}", out.errors, out.warnings);
    }

    const ENTRY: &[u8] = b"<script src=\"a.js\"></script>";

    /// `code` bytes of code in all: the entry HTML plus `a.js` (a comment,
    /// so the size is all there is to check).
    fn code_of(code: usize) -> BTreeMap<String, Vec<u8>> {
        let mut js = b"//".to_vec();
        js.resize(code - ENTRY.len(), b'x');
        files(&[("index.html", ENTRY), ("a.js", &js)])
    }

    #[test]
    fn the_caps_are_pinned() {
        assert_eq!(MAX_CODE_BYTES, 1 << 20, "0.46.5 WS1: the code cap is 1 MB");
        assert_eq!(WARN_CODE_BYTES, 512 << 10, "0.46.5 WS2: warn above 512 KB");
        assert_eq!(MAX_BUNDLE_BYTES, 3 * 1024 * 1024 + 512 * 1024, "0.46.5 WS6: the page is 3.5 MB");
        assert_eq!(human_bytes(MAX_CODE_BYTES), "1 MB");
        assert_eq!(human_bytes(WARN_CODE_BYTES), "512 KB");
        assert_eq!(human_bytes(MAX_BUNDLE_BYTES), "3.5 MB");
        assert_eq!(human_bytes(740 * 1024 + 300), "740 KB");
    }

    /// WS1–WS3 at the exact boundaries (the entry HTML counts, L6).
    #[test]
    fn code_warns_above_512_kb_and_stops_above_1_mb() {
        let out = bundle("widgets/w", "index.html", &code_of(WARN_CODE_BYTES));
        assert!(out.errors.is_empty() && out.warnings.is_empty(), "{:?} {:?}", out.errors, out.warnings);
        assert_eq!(out.bundle.as_ref().map(|b| b.code_bytes), Some(WARN_CODE_BYTES));

        let out = bundle("widgets/w", "index.html", &code_of(WARN_CODE_BYTES + 1));
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert!(out.bundle.is_some(), "a warning never blocks");
        assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
        let w = &out.warnings[0];
        assert_eq!((w.file.as_str(), w.line, w.col), ("widgets/w/index.html", 1, 1));
        assert!(w.message.starts_with("this widget is large: ") && w.message.contains("512 KB") && w.message.contains("1 MB"), "{w:?}");
        // In brand k2's words (another brand says its own command and product).
        let k2_words = crate::test_brand::in_k2_words;
        assert!(w.suggestion.as_deref().is_some_and(|s| k2_words(s).contains("k2 zen guide libs")), "{w:?}");

        let out = bundle("widgets/w", "index.html", &code_of(MAX_CODE_BYTES));
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
        assert_eq!(
            k2_words(&out.warnings[0].message),
            "this widget is large: 1 MB of code (K2 warns above 512 KB; the limit is 1 MB)",
            "exactly at the cap: still a warning"
        );

        let out = bundle("widgets/w", "index.html", &code_of(MAX_CODE_BYTES + 1));
        assert!(out.bundle.is_none());
        assert_eq!(out.errors.len(), 1, "{:?}", out.errors);
        assert!(out.errors[0].message.contains("the limit is 1 MB") && k2_words(&out.errors[0].message).contains("k2 zen guide libs"), "{:?}", out.errors);
        assert!(out.warnings.is_empty(), "over the cap is the error, not also the warning: {:?}", out.warnings);
    }

    /// WS6 with exact bytes (vs-live L6): 1 MB of code plus 1.7 MB of
    /// unreferenced images bundles; one more referenced image (assets
    /// still under the 2 MB asset cap) passes 3.5 MB and the error names
    /// the page, not the assets.
    #[test]
    fn the_page_cap_is_3_5_mb_with_the_same_room_for_images() {
        let png = |n: usize| {
            let mut b = PNG.to_vec();
            b.resize(n, 0);
            b
        };
        let (a, b) = (png(850_000), png(850_000));
        let mut f = code_of(MAX_CODE_BYTES);
        f.insert("a.png".into(), a.clone());
        f.insert("b.png".into(), b.clone());
        let out = bundle("widgets/w", "index.html", &f);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let page = out.bundle.as_ref().expect("bundle").bytes();
        assert!(page > 3 * 1024 * 1024 && page <= MAX_BUNDLE_BYTES, "{page}");

        let html: &[u8] = b"<img src=\"r.png\"><script src=\"a.js\"></script>";
        let mut js = b"//".to_vec();
        js.resize(MAX_CODE_BYTES - html.len(), b'x');
        let mut f = files(&[("index.html", html), ("a.js", &js), ("a.png", &a), ("b.png", &b), ("r.png", &png(200_000))]);
        let assets: usize = ["a.png", "b.png", "r.png"].iter().map(|n| f[*n].len()).sum();
        assert!((assets as u64) < crate::zen::widgets::MAX_ASSETS_BYTES, "under the asset cap: {assets}");
        let out = bundle("widgets/w", "index.html", &f);
        assert_eq!(out.errors.len(), 1, "{:?}", out.errors);
        assert!(out.errors[0].message.contains("(3.5 MB)") && out.errors[0].message.contains("bundled widget"), "{:?}", out.errors);
        // The folder check agrees: the page is the one limit hit.
        f.insert("manifest.json".into(), b"{\"schema\": 1, \"name\": \"W\", \"caps\": []}".to_vec());
        let c = crate::zen::widgets::check_files("widgets/w", "w", &f);
        assert_eq!(c.errors.len(), 1, "{:?}", c.errors);
        assert!(c.errors[0].message.contains("3.5 MB"), "{:?}", c.errors);
    }

    /// K2's uPlot file (byte for byte the npm package's, `upstreamSha256`).
    fn uplot_file() -> Vec<u8> {
        let m = crate::zen::stdlib::zen_lib_manifest();
        let e = m.libs.iter().find(|e| e.id == "uplot").expect("uplot row");
        let f = e.files.iter().find(|f| f.name.ends_with(".js") && f.upstream_sha256.is_some()).expect("the copied uPlot file");
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../src/renderer/zen-lib/{}/{}", e.key(), f.name));
        let b = std::fs::read(&p).unwrap_or_else(|err| panic!("{}: {err}", p.display()));
        assert_eq!(sha256_hex(&b), f.sha256);
        b
    }

    /// WL17 (vs-live L11): a renamed exact copy is caught by sha256; a
    /// pasted inline copy by its banner; the warning names the file, its
    /// size and the code before and after.
    #[test]
    fn a_copied_library_is_caught_by_hash_banner_or_name() {
        let up = uplot_file();
        let f = files(&[("index.html", b"<script src=\"vendor.js\"></script><script src=\"a.js\"></script>"), ("vendor.js", &up), ("a.js", b"1")]);
        let out = bundle("widgets/w", "index.html", &f);
        let w: Vec<&Diagnostic> = out.warnings.iter().filter(|d| d.message.starts_with("this looks like a copy of")).collect();
        assert_eq!(w.len(), 1, "{:?}", out.warnings);
        assert_eq!(w[0].file, "widgets/w/vendor.js");
        assert!(w[0].message.contains("(uplot, matched byte for byte)"), "{}", w[0].message);
        let s = w[0].suggestion.as_deref().expect("suggestion");
        let code = out.bundle.as_ref().expect("bundle").code_bytes;
        let want = format!(
            "remove vendor.js ({}) and add \"uplot@1\" to requires.libs; code drops from {} to {}",
            human_bytes(up.len()),
            human_bytes(code),
            human_bytes(code - up.len())
        );
        assert!(s.starts_with(&want), "{s}\nwant {want}");

        // The same pasted inline, with a changed byte: caught by its banner.
        let mut text = String::from_utf8(up.clone()).expect("utf8");
        text.push_str("\n;var extra=1\n");
        let html = format!("<script>{}</script>", text.replace("</script", "<\\/script"));
        let out = bundle("widgets/w", "index.html", &files(&[("index.html", html.as_bytes())]));
        let w: Vec<&Diagnostic> = out.warnings.iter().filter(|d| d.message.starts_with("this looks like a copy of")).collect();
        assert_eq!(w.len(), 1, "{:?}", out.warnings);
        assert!(w[0].message.contains("matched by its banner"), "{}", w[0].message);
        assert_eq!(w[0].file, "widgets/w/index.html");
        assert!(w[0].suggestion.as_deref().is_some_and(|s| s.starts_with("remove this inline <script>")), "{:?}", w[0].suggestion);

        // A 16 KB file named like a library (no banner, other bytes): by its name.
        let mut body = b"//".to_vec();
        body.resize(COPY_FLOOR_BYTES, b'x');
        let out = bundle("widgets/w", "index.html", &files(&[("index.html", b"<script src=\"chart.min.js\"></script>"), ("chart.min.js", &body)]));
        assert!(out.warnings.iter().any(|d| d.message.contains("(chart.js, matched by its name)")), "{:?}", out.warnings);
        // Under 16 KB: never.
        body.truncate(COPY_FLOOR_BYTES - 1);
        let out = bundle("widgets/w", "index.html", &files(&[("index.html", b"<script src=\"chart.min.js\"></script>"), ("chart.min.js", &body)]));
        assert!(!out.warnings.iter().any(|d| d.message.starts_with("this looks like a copy")), "{:?}", out.warnings);
    }

    /// WL16 (vs-live L10): what the scripts declare and read is collected
    /// from the same parse, in document order.
    #[test]
    fn the_bundle_reports_declared_names_and_globals_read() {
        let f = files(&[
            ("index.html", b"<script src=\"a.js\"></script>\n<script>\n  draw(new uPlot(opts, data, el))\n</script>"),
            ("a.js", b"function draw(x) { return window.Chart }\nconst opts = {}\n"),
        ]);
        let out = bundle("widgets/w", "index.html", &f);
        assert!(out.declared.contains("draw") && out.declared.contains("opts"), "{:?}", out.declared);
        let names: Vec<&str> = out.globals_read.iter().map(|(n, _)| n.as_str()).collect();
        assert!(names.contains(&"Chart") && names.contains(&"uPlot") && names.contains(&"data"), "{names:?}");
        let (_, at) = out.globals_read.iter().find(|(n, _)| n == "uPlot").expect("uPlot");
        assert_eq!((at.file.as_str(), at.line), ("widgets/w/index.html", 3), "{at:?}");
    }

    #[test]
    fn classify_values() {
        assert_eq!(classify("cat.png"), Ref::Local("cat.png".into()));
        assert_eq!(classify("./cat.png?v=2"), Ref::Local("cat.png".into()));
        assert_eq!(classify("#top"), Ref::Fragment);
        assert_eq!(classify("DATA:image/png;base64,AA"), Ref::Data);
        assert_eq!(classify("https://example.test/x"), Ref::Remote("https".into()));
        assert_eq!(classify("//example.test/x"), Ref::Remote("//example.test/x".into()));
        assert_eq!(classify("a/b.png"), Ref::Path);
        assert_eq!(classify("..x.png"), Ref::Path);
    }
}
