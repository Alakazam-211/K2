//! Custom widget folders (prd-zen-user-widgets-v2 UW4–UW12, UWA7, UWB13,
//! UWB17, UWB21).
//!
//! A user widget is one flat folder, `~/.k2/zen/widgets/<name>/`:
//! `manifest.json`, the entry HTML, `*.js`, `*.css` and image and font
//! assets. A built-in widget (`k2:<name>@<n>`, `builtin_widgets`) is the
//! same file set compiled into K2. Both go through [`check_files`]: the
//! manifest (strict, the shared schema 1), the folder rules (flat, no
//! links, sizes, real image types, no SVG) and the bundler
//! (`zen::bundle`).
//!
//! What the daemon keeps (UW11) lives in `~/.k2/zen/.history/widgets/<name>/`
//! and is written by `ZenFiles` (`store`): the last good bundle and the
//! last 20 good versions of the code files.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::Serialize;
use serde_json::{json, Value as J};

use super::bundle::{self, asset_mime, sniff_asset, Bundle};
use super::schema::Diagnostic;
use super::stdlib;
use crate::brand::{CLI_NAME, PRODUCT_NAME};
use crate::{cli_name, product_name};

/// `~/.k2/zen/widgets/`.
pub const WIDGETS_DIR: &str = "widgets";
pub const MANIFEST_FILE: &str = "manifest.json";
pub const DEFAULT_ENTRY: &str = "index.html";
/// Manifest `schema` this K2 reads (the shared schema, UWA7).
pub const MANIFEST_SCHEMA: u64 = 1;
/// `name` is 1 to this many characters (UW5).
pub const MAX_NAME_CHARS: usize = 40;
pub const MAX_DESCRIPTION_CHARS: usize = 200;
pub const MAX_REASON_CHARS: usize = 140;
/// One asset (UW8).
pub const MAX_ASSET_BYTES: u64 = 1024 * 1024;
/// All assets of one widget (UW8).
pub const MAX_ASSETS_BYTES: u64 = 2 * 1024 * 1024;
/// Any one file K2 reads from a widget folder (a guard before reading).
pub const MAX_FILE_BYTES: u64 = 3 * 1024 * 1024;
/// Code files: copied into history and restored by `reset --widget`.
pub const CODE_EXTS: &[&str] = &["html", "js", "css", "json"];

/// The `/boot-status` feature keys a manifest's `requires.features` may
/// name without a warning: the catalog's verb features plus these (the
/// daemon test keeps this list inside its `features()`).
pub const KNOWN_FEATURES: &[&str] = &[
    "zen-v1",
    "zen-gardens-v1",
    "zen-chrome-v1",
    "zen-widgets-v1",
    "zen-lib-v1",
    "zen-sync-v1",
    "zen-garden-lock-v1",
    "thread-latest",
    "thread-widget-origin",
    "thread-address-stable",
    "daemon-activity",
    "thread-push-v1",
    "thread-read-v1",
    "thread-attachments-v1",
    "thread-images-v1",
    "thread-delta-v1",
    // 0.46.11: Delete message (a person deletes a post they sent).
    "thread-message-delete-v1",
    // 0.46.15: K2's own Thread lines carry `system_notice`.
    "thread-system-notice-v1",
    // 0.46.13: an agent's posts and cards carry `author {kind: "agent"}`.
    "thread-author-agent-v1",
    // 0.46.18: a reply carries `replyTo {seq, cardId?}`.
    "thread-reply-to-v1",
    // 0.47.5: a message that waits for the agent carries `delivery`.
    "thread-delivery-state-v1",
    // 0.46.3: the Garden bridge's person rows (tickets, activity, files,
    // thread.catchup/unread/mute through `/cli/zen/call`).
    "garden-person-rows-v1",
    "thread-stream-v1",
    // 0.46.3: the App guests' counts-only activity ear.
    "thread-activity-ear-v1",
    // 0.46.5 activity SDK: the ear's batched catch-up (thread.activityRooms).
    "thread-activity-rooms-v1",
    // 0.46.15: who is typing in a Thread (overlay socket and hub frames).
    "thread-typing-v1",
    // 0.46.3 r10: the Board context chip (`conversation.setContext`).
    "thread-context-v1",
    // 0.46.5 (prd-garden-board-needs-v1): k2.download, k2.pick, k2.onDrop.
    "zen-files-v1",
    // 0.46.5 Mark all as read (thread-read-all-v1, catalog v27).
    "thread-read-all-v1",
];

/// A widget's manifest after checking (UW5, UWA7, UWB13).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub schema: u64,
    pub name: String,
    pub description: Option<String>,
    pub entry: String,
    /// The caps it asks for, each in `USER_WIDGET_CAPS`, no repeats.
    pub caps: Vec<String>,
    pub reasons: BTreeMap<String, String>,
    /// `requires.libs`, as written (strings or `{url, integrity}`), checked.
    pub libs: Vec<J>,
    /// `requires.features`.
    pub features: Vec<String>,
    /// Garden v3 (contract-sources-v1 §6): `"config"` (the placement's
    /// `config.source` / `config.sources` / `config.latest` name the data
    /// sources) or a list of source names on this computer (≤ 16).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sources: Option<J>,
    /// 0.46.1 (gap 5): other widgets whose Garden data this one may READ
    /// (`k2.store.get/list/subscribe` with `{from}`), each a folder name or
    /// a built-in `k2:<name>` (no `@version`), ≤ [`MAX_MANIFEST_READS`].
    /// Read-only; the other widget must be placed on the same Garden, and
    /// the reader's maker needs read rights there. Needs `store:read`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reads: Vec<String>,
    /// 0.46.3: `"own"` opts out of K2 forcing the Garden's light/dark
    /// (`color-scheme`) on the frame; the widget's CSS decides. `None` (the
    /// default, `"garden"`): the frame follows the Garden, never the OS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_scheme: Option<String>,
    /// 0.46.6 (prd-garden-board-needs-v1 GH11): key prefixes a
    /// `store.restore` leaves alone unless the call names them in
    /// `prefixes` (keys that mirror who-can-see-what), at most
    /// [`crate::garden_data::history::MAX_RESTORE_SKIPS`]. It narrows
    /// restores only, so it isn't part of the version digest.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub restore_skips: Vec<String>,
}

/// The manifest's `colorScheme` that lets the widget's own CSS decide.
pub const OWN_COLOR_SCHEME: &str = "own";

/// At most this many other widgets in a manifest's `reads`.
pub const MAX_MANIFEST_READS: usize = 8;

/// At most this many fixed source names in a manifest.
pub const MAX_MANIFEST_SOURCES: usize = 16;

/// The placement `config` keys that name source addresses, for a widget
/// whose manifest says `"sources": "config"`. `sources` is a comma
/// separated list (config values are text, numbers or true/false).
pub const SOURCE_CONFIG_KEYS: &[&str] = &["source", "sources", "latest"];

/// The source addresses a placement binds: the manifest's fixed names, or
/// (with `"sources": "config"`) the addresses in [`SOURCE_CONFIG_KEYS`].
/// Unparsable entries are returned too (`validate` reports them).
pub fn placement_source_addresses(sources: Option<&J>, config: &J) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |a: &str| {
        let a = a.trim();
        if !a.is_empty() && !out.iter().any(|x| x == a) {
            out.push(a.to_string());
        }
    };
    match sources {
        Some(J::String(s)) if s == "config" => {
            for k in SOURCE_CONFIG_KEYS {
                if let Some(v) = config.get(*k).and_then(J::as_str) {
                    for part in v.split(',') {
                        push(part);
                    }
                }
            }
        }
        Some(J::Array(list)) => {
            for v in list.iter().filter_map(J::as_str) {
                push(v);
            }
        }
        _ => {}
    }
    out
}

impl Manifest {
    /// Read back what [`Manifest`]'s JSON wrote (`last-good.json`).
    pub fn from_saved(v: &J) -> Option<Self> {
        Some(Self {
            schema: v["schema"].as_u64()?,
            name: v["name"].as_str()?.to_string(),
            description: v["description"].as_str().map(str::to_string),
            entry: v["entry"].as_str()?.to_string(),
            caps: v["caps"].as_array()?.iter().map(|c| c.as_str().map(str::to_string)).collect::<Option<_>>()?,
            reasons: v["reasons"]
                .as_object()?
                .iter()
                .map(|(k, r)| r.as_str().map(|r| (k.clone(), r.to_string())))
                .collect::<Option<_>>()?,
            libs: v["libs"].as_array()?.clone(),
            features: v["features"]
                .as_array()?
                .iter()
                .map(|c| c.as_str().map(str::to_string))
                .collect::<Option<_>>()?,
            sources: v.get("sources").filter(|s| !s.is_null()).cloned(),
            reads: v
                .get("reads")
                .and_then(J::as_array)
                .map(|a| a.iter().filter_map(J::as_str).map(str::to_string).collect())
                .unwrap_or_default(),
            color_scheme: v.get("colorScheme").and_then(J::as_str).filter(|s| *s == OWN_COLOR_SCHEME).map(str::to_string),
            restore_skips: v
                .get("restoreSkips")
                .and_then(J::as_array)
                .map(|a| a.iter().filter_map(J::as_str).map(str::to_string).collect())
                .unwrap_or_default(),
        })
    }
}

// ── JSON key positions (for errors at a key's line and column) ──────────

/// `(line, col)` of each object key in `src`, by dotted path
/// (`requires.libs`, `bindings.main.type`). A tiny scanner: `src` already
/// parsed with serde_json, so it is valid JSON.
fn key_positions(src: &str) -> BTreeMap<String, (usize, usize)> {
    struct P<'a> {
        b: &'a [u8],
        i: usize,
        line: usize,
        col_start: usize,
        out: BTreeMap<String, (usize, usize)>,
    }
    impl P<'_> {
        fn ws(&mut self) {
            while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() {
                if self.b[self.i] == b'\n' {
                    self.line += 1;
                    self.col_start = self.i + 1;
                }
                self.i += 1;
            }
        }
        fn pos(&self) -> (usize, usize) {
            let col = String::from_utf8_lossy(&self.b[self.col_start..self.i]).chars().count() + 1;
            (self.line, col)
        }
        fn string(&mut self) -> String {
            let start = self.i + 1;
            self.i += 1;
            while self.i < self.b.len() && self.b[self.i] != b'"' {
                if self.b[self.i] == b'\\' {
                    self.i += 1;
                }
                self.i += 1;
            }
            let s = String::from_utf8_lossy(&self.b[start..self.i.min(self.b.len())]).to_string();
            self.i += 1;
            s
        }
        fn value(&mut self, path: &str) {
            self.ws();
            match self.b.get(self.i) {
                Some(b'{') => {
                    self.i += 1;
                    loop {
                        self.ws();
                        match self.b.get(self.i) {
                            Some(b'}') | None => {
                                self.i += 1;
                                return;
                            }
                            Some(b',') => self.i += 1,
                            Some(b'"') => {
                                let at = self.pos();
                                let k = self.string();
                                let p = if path.is_empty() { k } else { format!("{path}.{k}") };
                                self.out.entry(p.clone()).or_insert(at);
                                self.ws();
                                self.i += 1; // ':'
                                self.value(&p);
                            }
                            Some(_) => self.i += 1,
                        }
                    }
                }
                Some(b'[') => {
                    self.i += 1;
                    let mut n = 0;
                    loop {
                        self.ws();
                        match self.b.get(self.i) {
                            Some(b']') | None => {
                                self.i += 1;
                                return;
                            }
                            Some(b',') => {
                                self.i += 1;
                                n += 1;
                            }
                            Some(_) => {
                                let p = format!("{path}.{n}");
                                let at = self.pos();
                                self.out.entry(p.clone()).or_insert(at);
                                self.value(&p);
                            }
                        }
                    }
                }
                Some(b'"') => {
                    self.string();
                }
                Some(_) => {
                    while self.i < self.b.len() && !matches!(self.b[self.i], b',' | b'}' | b']') && !self.b[self.i].is_ascii_whitespace() {
                        self.i += 1;
                    }
                }
                None => {}
            }
        }
    }
    let mut p = P { b: src.as_bytes(), i: 0, line: 1, col_start: 0, out: BTreeMap::new() };
    p.value("");
    p.out
}

// ── The manifest (UW5, UWA7, UWB13) ─────────────────────────────────────

/// Keys UWA7 reserves for later: accepted with one warning, type-checked.
const RESERVED_KEYS: &[(&str, &str)] = &[("version", "string"), ("license", "string"), ("bindings", "object")];
/// Keys of a package root, refused in a widget folder (UWA7).
const ROOT_KEYS: &[(&str, &str)] = &[
    ("kind", "a Garden bundle's or app package's root manifest"),
    ("contents", "a Garden bundle's root manifest"),
    ("host", "an app package's root manifest"),
    ("roles", "an app package's root manifest"),
];

/// Parse and check `manifest.json`. `folder` is the folder name (or the
/// built-in's name) `id` must match.
pub fn parse_manifest(file: &str, src: &str, folder: &str) -> (Option<Manifest>, Vec<Diagnostic>, Vec<Diagnostic>) {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let d = |line: usize, col: usize, message: String| Diagnostic { suggestion: None, file: file.to_string(), line, col, message };
    let src = src.trim_start_matches('\u{feff}');
    let v: J = match serde_json::from_str(src) {
        Ok(v) => v,
        Err(e) => {
            errors.push(d(e.line().max(1), e.column().max(1), format!("manifest.json isn't valid JSON: {e}")));
            return (None, errors, warnings);
        }
    };
    let Some(obj) = v.as_object() else {
        errors.push(d(1, 1, "manifest.json must be one JSON object".into()));
        return (None, errors, warnings);
    };
    let pos = key_positions(src);
    let at = |k: &str| pos.get(k).copied().unwrap_or((1, 1));
    let mut err = |k: &str, m: String| {
        let (l, c) = at(k);
        errors.push(d(l, c, m));
    };
    let user_caps = super::USER_WIDGET_CAPS;

    let mut name = None;
    let mut description = None;
    let mut entry = DEFAULT_ENTRY.to_string();
    let mut caps: Vec<String> = Vec::new();
    let mut reasons: BTreeMap<String, String> = BTreeMap::new();
    let mut libs: Vec<J> = Vec::new();
    let mut features: Vec<String> = Vec::new();
    let mut sources: Option<J> = None;
    let mut reads: Vec<String> = Vec::new();
    let mut color_scheme: Option<String> = None;
    let mut restore_skips: Vec<String> = Vec::new();
    let mut saw_schema = false;

    for (k, val) in obj {
        match k.as_str() {
            "schema" => {
                saw_schema = true;
                if val.as_u64() != Some(MANIFEST_SCHEMA) {
                    err(k, format!("schema must be {MANIFEST_SCHEMA}; this {PRODUCT_NAME} reads widget manifest schema 1"));
                }
            }
            "name" => match val.as_str().map(str::trim) {
                Some(n) if !n.is_empty() && n.chars().count() <= MAX_NAME_CHARS && !n.chars().any(char::is_control) => {
                    name = Some(n.to_string())
                }
                _ => err(k, format!("name must be 1 to {MAX_NAME_CHARS} characters of text, no control characters")),
            },
            "description" => match val.as_str() {
                Some(s) if s.chars().count() <= MAX_DESCRIPTION_CHARS && !s.chars().any(|c| c.is_control() && c != '\n') => {
                    description = Some(s.to_string())
                }
                _ => err(k, format!("description must be text of at most {MAX_DESCRIPTION_CHARS} characters")),
            },
            "entry" => match val.as_str() {
                Some(e) if !e.is_empty() && !e.contains(['/', '\\']) && !e.starts_with('.') && e.to_ascii_lowercase().ends_with(".html") => {
                    entry = e.to_string()
                }
                _ => err(k, "entry must be an .html file name in the widget's folder (no folders)".into()),
            },
            "id" => match val.as_str() {
                Some(id) if id == folder => {}
                Some(id) => err(k, format!("id '{id}' doesn't match the folder '{folder}'")),
                None => err(k, "id must be the folder name (a string)".into()),
            },
            "caps" => match val.as_array() {
                Some(list) => {
                    for (i, c) in list.iter().enumerate() {
                        let p = format!("caps.{i}");
                        match c.as_str() {
                            Some(c) if !user_caps.contains(&c) => {
                                err(&p, format!("'{c}' isn't available to custom widgets; they may ask for {}", user_caps.join(", ")))
                            }
                            Some(c) if caps.iter().any(|x| x == c) => err(&p, format!("'{c}' is listed twice")),
                            Some(c) => caps.push(c.to_string()),
                            None => err(&p, "each cap is a string".into()),
                        }
                    }
                }
                None => err(k, format!("caps must be a list of: {}", user_caps.join(", "))),
            },
            "reasons" => match val.as_object() {
                Some(m) => {
                    for (cap, r) in m {
                        let p = format!("reasons.{cap}");
                        match r.as_str() {
                            Some(r) if r.chars().count() <= MAX_REASON_CHARS && !r.chars().any(char::is_control) => {
                                reasons.insert(cap.clone(), r.to_string());
                            }
                            _ => err(&p, format!("each reason is one line of at most {MAX_REASON_CHARS} characters")),
                        }
                    }
                }
                None => err(k, "reasons must be an object: {\"<cap>\": \"why it needs it\"}".into()),
            },
            "requires" => match val.as_object() {
                Some(m) => {
                    for (rk, rv) in m {
                        let p = format!("requires.{rk}");
                        match rk.as_str() {
                            "features" => match rv.as_array().and_then(|a| a.iter().map(J::as_str).collect::<Option<Vec<_>>>()) {
                                Some(list) => {
                                    let catalog_features: Vec<&str> =
                                        crate::contract::catalog().verbs.iter().map(|v| v.feature.as_str()).collect();
                                    for (i, f) in list.iter().enumerate() {
                                        if !KNOWN_FEATURES.contains(f) && !catalog_features.contains(f) {
                                            let (l, c) = at(&format!("{p}.{i}"));
                                            warnings.push(d(
                                                l,
                                                c,
                                                format!("no {PRODUCT_NAME} feature is called '{f}'; copy the key from the verb's row in {CLI_NAME} zen guide api"),
                                            ));
                                        }
                                        features.push(f.to_string());
                                    }
                                }
                                None => err(&p, "requires.features is a list of feature keys (strings)".into()),
                            },
                            "libs" => match rv.as_array() {
                                Some(list) => {
                                    // 0.46.5 (WL3–WL7): the one resolver. Its
                                    // errors stop the version; its warnings
                                    // (write the line, listed twice, retired)
                                    // never do. `libs` keeps what was written.
                                    let r = stdlib::resolve(stdlib::zen_lib_manifest(), list);
                                    for f in &r.findings {
                                        let key = f.index.map_or_else(|| p.clone(), |i| format!("{p}.{i}"));
                                        if f.error {
                                            err(&key, f.message.clone());
                                        } else {
                                            let (l, c) = at(&key);
                                            warnings.push(Diagnostic {
                                                suggestion: Some(concat!("ask for a line, never a patch: ", cli_name!(), " zen guide libs").into()),
                                                ..d(l, c, f.message.clone())
                                            });
                                        }
                                    }
                                    libs = list.clone();
                                }
                                None => err(&p, "requires.libs is a list: \"<id>@<version>\" or {url, integrity}".into()),
                            },
                            other => {
                                let (l, c) = at(&p);
                                warnings.push(d(l, c, format!("requires.{other} is read by a later {PRODUCT_NAME}; this version ignores it")));
                            }
                        }
                    }
                }
                None => err(k, "requires must be an object: {features?, libs?}".into()),
            },
            // Garden v3 (contract-sources-v1 §6): which data sources a card reads.
            "sources" => match val {
                J::String(s) if s == "config" => sources = Some(val.clone()),
                J::Array(list) if list.len() <= MAX_MANIFEST_SOURCES => {
                    let mut ok = true;
                    for (i, a) in list.iter().enumerate() {
                        let p = format!("sources.{i}");
                        match a.as_str().map(crate::sources::Address::parse) {
                            Some(Ok(addr)) if addr.host.is_none() => {}
                            Some(Ok(_)) => {
                                ok = false;
                                err(&p, "a manifest names sources on this computer only (no ::host); put other servers' addresses in the placement's config.source".into())
                            }
                            Some(Err(e)) => {
                                ok = false;
                                err(&p, format!("bad source name: {}", e.hint))
                            }
                            None => {
                                ok = false;
                                err(&p, "each source is a name (a string)".into())
                            }
                        }
                    }
                    if ok {
                        sources = Some(val.clone());
                    }
                }
                J::Array(_) => err(k, format!("sources lists at most {MAX_MANIFEST_SOURCES} names")),
                _ => err(k, "sources is \"config\" (the placement's config.source names them) or a list of source names".into()),
            },
            // 0.46.1 (gap 5): other widgets' data this one may read.
            "reads" => match val.as_array() {
                Some(list) if list.len() <= MAX_MANIFEST_READS => {
                    for (i, r) in list.iter().enumerate() {
                        let p = format!("reads.{i}");
                        let Some(r) = r.as_str().map(str::trim) else {
                            err(&p, "each entry in reads is a widget name (a string)".into());
                            continue;
                        };
                        let ok = match r.strip_prefix("k2:") {
                            Some(n) => !n.is_empty() && !n.contains('@') && super::valid_theme_name(n),
                            None => super::valid_theme_name(r),
                        };
                        if !ok {
                            err(&p, format!("'{r}' isn't a widget: name its folder (fleet-ops-lists) or a built-in without a version (k2:kanban)"));
                        } else if r == folder {
                            err(&p, "a widget reads its own data without listing it; reads names other widgets".into());
                        } else if reads.iter().any(|x| x == r) {
                            err(&p, format!("'{r}' is listed twice"));
                        } else {
                            reads.push(r.to_string());
                        }
                    }
                }
                Some(_) => err(k, format!("reads lists at most {MAX_MANIFEST_READS} widgets")),
                None => err(k, "reads is a list of other widgets whose data this one reads: [\"fleet-ops-lists\"]".into()),
            },
            // 0.46.3: the frame follows the Garden's light/dark unless "own".
            "colorScheme" => match val.as_str() {
                Some("garden") => {}
                Some(OWN_COLOR_SCHEME) => color_scheme = Some(OWN_COLOR_SCHEME.to_string()),
                _ => err(
                    k,
                    "colorScheme is \"garden\" (the default: the frame follows the Garden's light/dark, never the computer's) or \"own\" (your CSS decides)".into(),
                ),
            },
            // 0.46.6 (GH11): prefixes a restore leaves alone unless named.
            "restoreSkips" => match val.as_array() {
                Some(list) if list.len() <= crate::garden_data::history::MAX_RESTORE_SKIPS => {
                    for (i, r) in list.iter().enumerate() {
                        let p = format!("restoreSkips.{i}");
                        match r.as_str() {
                            Some(s) if !s.is_empty() && crate::garden_data::keys::validate_prefix(s).is_ok() => {
                                if restore_skips.iter().any(|x| x == s) {
                                    err(&p, format!("'{s}' is listed twice"));
                                } else {
                                    restore_skips.push(s.to_string());
                                }
                            }
                            _ => err(&p, "each entry in restoreSkips is a key prefix of this widget's data, like \"access/\"".into()),
                        }
                    }
                }
                Some(_) => err(k, format!("restoreSkips lists at most {} prefixes", crate::garden_data::history::MAX_RESTORE_SKIPS)),
                None => err(k, "restoreSkips is a list of key prefixes a restore leaves alone: [\"access/\"]".into()),
            },
            "net" | "secrets" => {
                err(k, format!("'{k}' isn't part of manifest schema 1; outside data comes from data sources: ask for sources:read and name them in \"sources\" ({CLI_NAME} study data-sources)"))
            }
            other => {
                if let Some((_, ty)) = RESERVED_KEYS.iter().find(|(r, _)| *r == other) {
                    let ok = match *ty {
                        "string" => val.is_string(),
                        _ => val.is_object(),
                    };
                    if !ok {
                        err(k, format!("'{other}' must be a{} {ty}", if *ty == "object" { "n" } else { "" }));
                        continue;
                    }
                    if other == "bindings" {
                        let mut bad = false;
                        for (slot, sv) in val.as_object().into_iter().flatten() {
                            let ty = sv.get("type").and_then(J::as_str);
                            if ty != Some("home") {
                                let p = if sv.get("type").is_some() { format!("bindings.{slot}.type") } else { format!("bindings.{slot}") };
                                err(
                                    &p,
                                    format!(
                                        "a widget's binding slot is type \"home\" (a Home group, or one agent in it); '{}' isn't one",
                                        ty.unwrap_or("(none)")
                                    ),
                                );
                                bad = true;
                            }
                        }
                        if bad {
                            continue;
                        }
                    }
                    let (l, c) = at(k);
                    warnings.push(d(l, c, format!("'{other}' is read when Gardens are shared; this version ignores it")));
                } else if let Some((_, whose)) = ROOT_KEYS.iter().find(|(r, _)| *r == other) {
                    err(k, format!("'{other}' belongs in {whose}, not in a widget folder"));
                } else {
                    err(
                        k,
                        format!(
                            "unknown key '{other}' in manifest.json; use schema, name, description, entry, caps, reasons, id, requires, sources, reads, colorScheme"
                        ),
                    );
                }
            }
        }
    }
    if !saw_schema {
        errors.push(d(1, 1, "manifest.json needs \"schema\": 1".into()));
    }
    if name.is_none() && !obj.contains_key("name") {
        errors.push(d(1, 1, concat!("manifest.json needs a \"name\" (shown in ", product_name!(), "'s review dialog as the widget's own words)").into()));
    }
    let sources_cap = crate::sources::SOURCES_READ_CAP;
    if sources.is_some() && !caps.iter().any(|c| c == sources_cap) {
        let (l, c) = at("sources");
        errors.push(d(l, c, format!("sources_needs_cap: a widget that names sources must ask for \"{sources_cap}\" in caps")));
    }
    // 0.46.1: a sources reader keeps thread:post and
    // store:write when it asks for them. Validate says so plainly, as a
    // note (a warning, never an error), so the person sees the reach.
    if caps.iter().any(|c| c == sources_cap) && caps.iter().any(|c| c == super::widget_access::THREAD_POST) {
        let (l, c) = at("caps");
        warnings.push(d(
            l,
            c,
            format!(
                "{}: this widget reads data sources and may post to the Thread, so source values it shows can reach the agents it posts to; keep posts to what the person asked for. {}",
                super::widget_access::SOURCES_REACH_THREAD,
                super::widget_access::SOURCES_REACH_SAVES
            ),
        ));
    }
    if caps.iter().any(|c| c == sources_cap) && caps.iter().any(|c| c == super::widget_access::STORE_WRITE) {
        let (l, c) = at("caps");
        warnings.push(d(
            l,
            c,
            format!(
                "{}: this widget reads data sources and may save to its shared data, which agents granted that data can read; don't save values from sources that hide them from agents. {}",
                super::widget_access::SOURCES_REACH_STORE,
                super::widget_access::SOURCES_REACH_SAVES
            ),
        ));
    }
    if caps.iter().any(|c| c == sources_cap) && caps.iter().any(|c| c == super::widget_access::TICKETS_POST) {
        let (l, c) = at("caps");
        warnings.push(d(
            l,
            c,
            format!(
                "{}: this widget reads data sources and may file tickets, which agents and people on this server can read; don't put source values in a ticket. {}",
                super::widget_access::SOURCES_REACH_TICKETS,
                super::widget_access::SOURCES_REACH_SAVES
            ),
        ));
    }
    if !reads.is_empty() && !caps.iter().any(|c| c == "store:read") {
        let (l, c) = at("reads");
        errors.push(d(l, c, "reads_needs_cap: a widget that reads other widgets' data must ask for \"store:read\" in caps".into()));
    }
    for cap in reasons.keys() {
        if !caps.contains(cap) {
            let (l, c) = at(&format!("reasons.{cap}"));
            errors.push(d(l, c, format!("reasons names '{cap}', which caps doesn't ask for")));
        }
    }
    if !errors.is_empty() {
        return (None, errors, warnings);
    }
    let m = Manifest {
        schema: MANIFEST_SCHEMA,
        name: name.unwrap_or_default(),
        description,
        entry,
        caps,
        reasons,
        libs,
        features,
        sources,
        reads,
        color_scheme,
        restore_skips,
    };
    (Some(m), errors, warnings)
}

// ── The folder (UW4, UW8) ───────────────────────────────────────────────

/// A widget folder's files, read flat.
#[derive(Debug, Clone, Default)]
pub struct WidgetFiles {
    pub files: BTreeMap<String, Vec<u8>>,
    pub errors: Vec<Diagnostic>,
    pub warnings: Vec<Diagnostic>,
}

/// What a file name is to K2: code, an asset, ignored quietly, or ignored
/// with a warning.
fn file_role(name: &str) -> Option<bool> {
    let lower = name.to_ascii_lowercase();
    if lower.starts_with('.') || lower.starts_with("readme") || lower == "license" || lower.starts_with("license.") {
        return Some(false);
    }
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    if CODE_EXTS.contains(&ext) || asset_mime(&lower).is_some() || ext == "svg" {
        return Some(true);
    }
    None
}

/// Read a widget folder: top-level regular files only. Subfolders and
/// unknown files are ignored with a warning; links and oversized files are
/// errors; dotfiles and README/LICENSE are ignored quietly.
pub fn read_folder(dir: &Path, prefix: &str) -> WidgetFiles {
    let mut out = WidgetFiles::default();
    let at = |file: &str, message: String| Diagnostic { suggestion: None, file: format!("{prefix}/{file}"), line: 1, col: 1, message };
    let rd = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) => {
            out.errors.push(at("", format!("can't read the widget's folder: {e}")));
            return out;
        }
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().to_string();
        let Ok(meta) = fs::symlink_metadata(e.path()) else { continue };
        if meta.file_type().is_symlink() {
            if file_role(&name) != Some(false) {
                out.errors.push(at(&name, format!("'{name}' is a link; put the file itself in the widget's folder")));
            }
            continue;
        }
        if meta.is_dir() {
            if !name.starts_with('.') {
                out.warnings.push(at(&name, format!("widgets are one flat folder; {PRODUCT_NAME} ignores {name}/")));
            }
            continue;
        }
        match file_role(&name) {
            Some(false) => continue,
            None => {
                out.warnings.push(at(&name, format!("{PRODUCT_NAME} ignores '{name}': a widget reads .html, .js, .css, images and .woff2 fonts")));
                continue;
            }
            Some(true) => {}
        }
        if meta.len() > MAX_FILE_BYTES {
            out.errors.push(at(&name, format!("'{name}' is {} bytes; no widget file may be over 3 MB", meta.len())));
            continue;
        }
        match fs::read(e.path()) {
            Ok(b) => {
                out.files.insert(name, b);
            }
            Err(err) => out.errors.push(at(&name, format!("can't read '{name}': {err}"))),
        }
    }
    out
}

/// A built-in widget's files (UWB21).
pub fn builtin_files(w: &super::builtin_widgets::BuiltinWidget) -> BTreeMap<String, Vec<u8>> {
    w.files.iter().map(|(n, t)| (n.to_string(), t.as_bytes().to_vec())).collect()
}

/// A widget's state after checking.
#[derive(Debug, Clone, Default)]
pub struct Checked {
    pub manifest: Option<Manifest>,
    pub bundle: Option<Bundle>,
    pub errors: Vec<Diagnostic>,
    pub warnings: Vec<Diagnostic>,
    /// The folder's images and fonts, in bytes (the 2 MB asset cap's count).
    pub assets_bytes: u64,
}

/// The bytes of the libraries a manifest's `requires.libs` names, as K2
/// would load them today, and whether any is a CDN file whose size K2
/// doesn't know until it is fetched (vs-live L14: counted as 0 with the flag).
pub fn libs_bytes(libs: &[J]) -> (u64, bool) {
    let r = stdlib::resolve(stdlib::zen_lib_manifest(), libs);
    (r.bytes, r.unknown_bytes)
}

/// The libraries a widget's frame loads, in order (`libKeys`, WL7): the
/// resolver's exact keys, needs first, every key once; CDN entries as
/// written. Empty when the list doesn't resolve (the version wouldn't be
/// good then). `None` when the list doesn't resolve on this K2 (an old saved
/// copy): the payload then leaves `libKeys` out, so the frame's loader
/// refuses it loudly instead of loading part of it.
pub fn lib_keys(libs: &[J]) -> Option<Vec<J>> {
    let r = stdlib::resolve(stdlib::zen_lib_manifest(), libs);
    if r.errors().next().is_some() {
        return None;
    }
    Some(r.keys)
}

/// A widget's sizes and their limits, in bytes (prd-widget-size-and-shared-
/// libs-v1 WS9): the code (HTML, JS and CSS) and the page count toward the
/// limits; K2's libraries never do (they count toward their own 8 MB).
/// `assets` is `None` for a saved copy (a frozen or last good bundle keeps
/// no asset count).
pub fn size_json(code: usize, page: usize, assets: Option<u64>, libs: &[J]) -> J {
    let (lib_bytes, unknown) = libs_bytes(libs);
    json!({
        "code": code,
        "codeWarnAt": bundle::WARN_CODE_BYTES,
        "codeMax": bundle::MAX_CODE_BYTES,
        "page": page,
        "pageMax": bundle::MAX_BUNDLE_BYTES,
        "assets": assets,
        "assetsMax": MAX_ASSETS_BYTES,
        "libs": lib_bytes,
        "libsMax": stdlib::zen_lib_manifest().max_bytes_per_widget,
        "libsUnknown": unknown,
    })
}

impl Checked {
    pub fn is_clean(&self) -> bool {
        self.errors.is_empty() && self.bundle.is_some() && self.manifest.is_some()
    }
}

/// Check a widget's files: manifest, asset rules, bundle. `prefix` labels
/// findings (`widgets/<name>`), `folder` is the name `id` must match.
pub fn check_files(prefix: &str, folder: &str, files: &BTreeMap<String, Vec<u8>>) -> Checked {
    let mut c = Checked::default();
    let label = |f: &str| format!("{prefix}/{f}");
    // Assets: sizes, real types, no SVG (UW8).
    let mut total: u64 = 0;
    for (name, bytes) in files {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".svg") {
            c.errors.push(Diagnostic {
                suggestion: None,
                file: label(name),
                line: 1,
                col: 1,
                message: format!("'{name}': SVG files aren't supported in this version; use .png, .webp, .jpg or .gif"),
            });
            continue;
        }
        let Some(want) = asset_mime(name) else { continue };
        total += bytes.len() as u64;
        if bytes.len() as u64 > MAX_ASSET_BYTES {
            c.errors.push(Diagnostic {
                suggestion: None,
                file: label(name),
                line: 1,
                col: 1,
                message: format!("'{name}' is {} bytes; each image or font is at most 1 MB", bytes.len()),
            });
        }
        match sniff_asset(bytes) {
            Some(m) if m == want => {}
            Some(m) => c.errors.push(Diagnostic {
                suggestion: None,
                file: label(name),
                line: 1,
                col: 1,
                message: format!("'{name}' is really {m}, not {want}; fix its extension"),
            }),
            None => c.errors.push(Diagnostic {
                suggestion: None,
                file: label(name),
                line: 1,
                col: 1,
                message: format!("'{name}' is not a {want} file"),
            }),
        }
    }
    c.assets_bytes = total;
    if total > MAX_ASSETS_BYTES {
        c.errors.push(Diagnostic {
            suggestion: None,
            file: label(""),
            line: 1,
            col: 1,
            message: format!("this widget's images and fonts are {total} bytes together; the limit is 2 MB"),
        });
    }
    let Some(raw) = files.get(MANIFEST_FILE) else {
        c.errors.push(Diagnostic {
            suggestion: None,
            file: label(MANIFEST_FILE),
            line: 1,
            col: 1,
            message: "no manifest.json: a widget needs one ({\"schema\": 1, \"name\": …, \"caps\": […]})".into(),
        });
        return c;
    };
    let Ok(src) = std::str::from_utf8(raw) else {
        c.errors.push(Diagnostic { suggestion: None, file: label(MANIFEST_FILE), line: 1, col: 1, message: "manifest.json is not UTF-8 text".into() });
        return c;
    };
    let (manifest, errs, warns) = parse_manifest(&label(MANIFEST_FILE), src, folder);
    c.errors.extend(errs);
    c.warnings.extend(warns);
    let Some(manifest) = manifest else { return c };
    let out = bundle::bundle(prefix, &manifest.entry, files);
    c.errors.extend(out.errors);
    c.warnings.extend(out.warnings);
    c.warnings.extend(library_globals_not_loaded(&manifest, &out.declared, &out.globals_read));
    if c.errors.is_empty() {
        // S0: the version is the document AND the manifest's run fields.
        c.bundle = out.bundle.map(|b| b.bound(version_digest(&manifest)));
    }
    c.manifest = Some(manifest);
    c
}

/// The manifest's run fields as one canonical JSON text (0.46.5 S0, vs-live
/// L1): what the version hash covers besides the document. `entry`,
/// `caps` and `reads` (sorted: their order changes nothing), `sources`,
/// `libs` **as written** (request strings and CDN `{url, integrity}`, in
/// load order, never the resolved rows, so a K2 patch update inside a
/// line never unsigns a widget), `colorScheme`, and `reasons` (the "why"
/// shown next to each cap when the person decides: security review
/// finding 7, so it can't be rewritten after signing). `name`,
/// `description` and `requires.features` stay out: they change nothing a
/// person decides on, and `features` has no runtime effect.
pub fn version_digest(m: &Manifest) -> String {
    let mut caps = m.caps.clone();
    caps.sort();
    let mut reads = m.reads.clone();
    reads.sort();
    super::defaults::canonical_json(&json!({
        "v": 1,
        "entry": m.entry,
        "caps": caps,
        "reads": reads,
        "sources": m.sources.clone().unwrap_or(J::Null),
        "libs": m.libs,
        "colorScheme": m.color_scheme.as_deref().unwrap_or("garden"),
        "reasons": m.reasons,
    }))
}

/// WL16 (vs-live L10): a script reads a global that one of K2's libraries
/// defines (`uPlot`, `Chart`, `marked`, …), no script of the widget declares
/// it, and the widget doesn't load that library: one warning per name, at
/// its first read. (A library's other globals, like Howler's `Howl`, aren't
/// in the manifest; those misses are accepted.)
pub fn library_globals_not_loaded(
    manifest: &Manifest,
    declared: &std::collections::BTreeSet<String>,
    reads: &[(String, Diagnostic)],
) -> Vec<Diagnostic> {
    let m = stdlib::zen_lib_manifest();
    let r = stdlib::resolve(m, &manifest.libs);
    let loaded: Vec<&str> = r
        .keys
        .iter()
        .filter_map(J::as_str)
        .filter_map(|k| m.libs.iter().find(|e| e.key() == k))
        .map(|e| e.global.as_str())
        .collect();
    let mut out = Vec::new();
    for (name, place) in reads {
        if declared.contains(name) || loaded.contains(&name.as_str()) {
            continue;
        }
        let Some(e) = m
            .libs
            .iter()
            .filter(|e| e.global == *name)
            .max_by(|a, b| stdlib::version_cmp(&a.version, &b.version))
        else {
            continue;
        };
        out.push(Diagnostic {
            message: format!(
                "{name} is {PRODUCT_NAME}'s {} library, but this widget doesn't load it; add \"{}@{}\" to requires.libs",
                e.id, e.id, e.line
            ),
            suggestion: Some(concat!(product_name!(), "'s libraries are globals that load before your scripts; list them, never copy them (", cli_name!(), " zen guide libs)").into()),
            ..place.clone()
        });
    }
    out
}

/// The bytes of every code file (manifest, HTML, JS, CSS), for history.
pub fn code_files(files: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, Vec<u8>> {
    files
        .iter()
        .filter(|(n, _)| {
            let lower = n.to_ascii_lowercase();
            lower.rsplit_once('.').is_some_and(|(_, e)| CODE_EXTS.contains(&e))
        })
        .map(|(n, b)| (n.clone(), b.clone()))
        .collect()
}

/// A hash of every file's name and bytes: the bundle cache key.
pub fn content_hash(files: &BTreeMap<String, Vec<u8>>) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for (n, b) in files {
        h.update((n.len() as u64).to_le_bytes());
        h.update(n.as_bytes());
        h.update((b.len() as u64).to_le_bytes());
        h.update(b);
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The manifest as `last-good.json` and the `get` payload carry it.
pub fn manifest_json(m: &Manifest) -> J {
    serde_json::to_value(m).unwrap_or_else(|e| panic!("manifest to JSON: {e}"))
}

// ── Examples (UW44) ─────────────────────────────────────────────────────

/// A copy-from starter for `k2 zen widget new --from`: `(file, text)`.
pub struct Example {
    pub name: &'static str,
    pub files: &'static [(&'static str, &'static str)],
}

/// `hello` (a clock and "hello <first agent>") and `arcade` (the game
/// Garden widget). Never placed by setup; starters and test fixtures.
pub const EXAMPLES: &[Example] = &[
    Example {
        name: "hello",
        files: &[
            ("manifest.json", include_str!("examples/hello/manifest.json")),
            ("index.html", include_str!("examples/hello/index.html")),
            ("hello.js", include_str!("examples/hello/hello.js")),
            ("hello.css", include_str!("examples/hello/hello.css")),
        ],
    },
    Example {
        name: "arcade",
        files: &[
            ("manifest.json", include_str!("examples/arcade/manifest.json")),
            ("index.html", include_str!("examples/arcade/index.html")),
            ("arcade.js", include_str!("examples/arcade/arcade.js")),
            ("arcade.css", include_str!("examples/arcade/arcade.css")),
        ],
    },
    // Garden data (contract-garden-data-v1 §11.4, PRD §7): sticky notes in
    // the widget's own keyspace; `k2 zen guide example board-lite`.
    Example {
        name: "board-lite",
        files: &[
            ("manifest.json", include_str!("examples/board-lite/manifest.json")),
            ("index.html", include_str!("examples/board-lite/index.html")),
            ("board-lite.js", include_str!("examples/board-lite/board-lite.js")),
            ("board-lite.css", include_str!("examples/board-lite/board-lite.css")),
        ],
    },
    // The 0.46.1 widget SDK: one data source with a handler-object
    // subscription (re-subscribes on its own), k2.shape guards and a chart
    // library by its line (uplot@1, 0.46.5); `k2 zen widget new trend --from source-trend`.
    Example {
        name: "source-trend",
        files: &[
            ("manifest.json", include_str!("examples/source-trend/manifest.json")),
            ("index.html", include_str!("examples/source-trend/index.html")),
            ("trend.js", include_str!("examples/source-trend/trend.js")),
            ("trend.css", include_str!("examples/source-trend/trend.css")),
        ],
    },
];

pub fn example(name: &str) -> Option<&'static Example> {
    EXAMPLES.iter().find(|e| e.name == name)
}

/// A manifest's text with `id` set to `name` when it has an `id` key (a
/// copy of a built-in or example into a new folder).
pub fn rename_manifest(src: &str, name: &str) -> String {
    match serde_json::from_str::<J>(src) {
        Ok(mut v) if v.get("id").is_some() => {
            v["id"] = json!(name);
            serde_json::to_string_pretty(&v).map(|s| s + "\n").unwrap_or_else(|_| src.to_string())
        }
        _ => src.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(body: &str) -> (Option<Manifest>, Vec<Diagnostic>, Vec<Diagnostic>) {
        parse_manifest("widgets/agent-arcade/manifest.json", body, "agent-arcade")
    }

    const BASE: &str = "{\n  \"schema\": 1,\n  \"name\": \"Agent Arcade\",\n  \"caps\": [\"agents:read\"]";

    fn with(extra: &str) -> String {
        format!("{BASE},\n  {extra}\n}}\n")
    }

    /// Garden data (contract-garden-data-v1 §7.2): store caps are widget
    /// caps; with sources:read, store:write is kept (0.46.1) and validate notes the reach.
    #[test]
    fn store_caps_are_widget_caps_and_sources_keep_store_write_with_a_note() {
        let src = "{\n  \"schema\": 1,\n  \"name\": \"Board\",\n  \"caps\": [\"store:read\", \"store:write\"]\n}\n";
        let (m, errs, warns) = manifest(src);
        assert!(errs.is_empty(), "{errs:?}");
        assert!(warns.is_empty(), "{warns:?}");
        assert_eq!(m.expect("manifest").caps, vec!["store:read".to_string(), "store:write".to_string()]);
        let src = "{\n  \"schema\": 1,\n  \"name\": \"Board\",\n  \"caps\": [\"store:write\", \"sources:read\"],\n  \"sources\": \"config\"\n}\n";
        let (m, errs, warns) = manifest(src);
        assert!(errs.is_empty(), "{errs:?}");
        assert!(m.is_some());
        let w: Vec<&str> = warns.iter().map(|d| d.message.as_str()).collect();
        assert!(w.iter().any(|m| m.starts_with("sources_reach_store")), "{w:?}");
        assert!(!w.iter().any(|m| m.starts_with("sources_reach_thread")), "{w:?}");
    }

    /// 0.46.3: `colorScheme` is "garden" (the default, not written) or
    /// "own"; anything else is an error; it round-trips through the saved
    /// manifest.
    #[test]
    fn color_scheme_is_garden_by_default_and_own_opts_out() {
        let plain = manifest(&with("\"reasons\": {}")).0.expect("plain");
        assert_eq!(plain.color_scheme, None);
        assert!(serde_json::to_value(&plain).expect("json").get("colorScheme").is_none());
        let garden = manifest(&with("\"colorScheme\": \"garden\"")).0.expect("garden");
        assert_eq!(garden.color_scheme, None, "garden is the default, nothing to write");
        let own = manifest(&with("\"colorScheme\": \"own\"")).0.expect("own");
        assert_eq!(own.color_scheme.as_deref(), Some("own"));
        let saved = serde_json::to_value(&own).expect("json");
        assert_eq!(saved["colorScheme"], "own");
        assert_eq!(Manifest::from_saved(&saved).expect("saved").color_scheme.as_deref(), Some("own"));
        // 0.46.6 (GH11): restoreSkips are key prefixes and round-trip too.
        let skips = manifest(&with("\"restoreSkips\": [\"access/\", \"settings/access\"]")).0.expect("skips");
        assert_eq!(skips.restore_skips, vec!["access/".to_string(), "settings/access".to_string()]);
        let saved = serde_json::to_value(&skips).expect("json");
        assert_eq!(Manifest::from_saved(&saved).expect("saved").restore_skips, skips.restore_skips);
        assert_eq!(version_digest(&skips), version_digest(&plain), "restoreSkips only narrows restores");
        for bad in ["\"restoreSkips\": \"access/\"", "\"restoreSkips\": [\"\"]", "\"restoreSkips\": [\"a/\", \"a/\"]", "\"restoreSkips\": [\"../x\"]"] {
            let (m, e, _) = manifest(&with(bad));
            assert!(m.is_none() && !e.is_empty(), "{bad}: {e:?}");
        }
        for bad in ["\"colorScheme\": \"dark\"", "\"colorScheme\": \"light dark\"", "\"colorScheme\": true"] {
            let (m, e, _) = manifest(&with(bad));
            assert!(m.is_none(), "{bad}");
            assert!(e.iter().any(|d| d.message.starts_with("colorScheme is \"garden\"")), "{bad}: {e:?}");
        }
    }

    /// Gap 5 (0.46.1): `reads` names other widgets, needs store:read, never
    /// itself, no versions, no repeats, at most 8; it round-trips through
    /// the saved manifest.
    #[test]
    fn reads_names_other_widgets_and_needs_store_read() {
        let base = "{\n  \"schema\": 1,\n  \"name\": \"Rollouts\",\n  \"caps\": [\"store:read\", \"sources:read\"],\n  \"sources\": \"config\",\n  \"reads\": ";
        let (m, e, _) = manifest(&format!("{base}[\"fleet-ops-lists\", \"k2:kanban\"]\n}}\n"));
        assert!(e.is_empty(), "{e:?}");
        let m = m.expect("manifest");
        assert_eq!(m.reads, vec!["fleet-ops-lists".to_string(), "k2:kanban".to_string()]);
        let saved = serde_json::to_value(&m).expect("json");
        assert_eq!(saved["reads"], json!(["fleet-ops-lists", "k2:kanban"]));
        assert_eq!(Manifest::from_saved(&saved).expect("saved").reads, m.reads);
        let plain = manifest(&with("\"reasons\": {}")).0.expect("plain");
        assert!(serde_json::to_value(&plain).expect("json").get("reads").is_none(), "empty reads isn't written");
        for (bad, why) in [
            ("[\"agent-arcade\"]", "a widget reads its own data"),
            ("[\"k2:kanban@1\"]", "isn't a widget"),
            ("[\"Fleet Ops\"]", "isn't a widget"),
            ("[\"a\", \"a\"]", "listed twice"),
            ("[1]", "a widget name"),
            ("\"fleet\"", "reads is a list"),
            ("[\"a\",\"b\",\"c\",\"d\",\"e\",\"f\",\"g\",\"h\",\"i\"]", "at most 8"),
        ] {
            let (m, e, _) = manifest(&format!("{base}{bad}\n}}\n"));
            assert!(m.is_none(), "{bad}");
            assert!(e.iter().any(|d| d.message.contains(why)), "{bad}: {e:?}");
        }
        let no_cap = "{\n  \"schema\": 1,\n  \"name\": \"X\",\n  \"caps\": [\"agents:read\"],\n  \"reads\": [\"board\"]\n}\n";
        let (m, e, _) = manifest(no_cap);
        assert!(m.is_none());
        assert!(e.iter().any(|d| d.message.starts_with("reads_needs_cap")), "{e:?}");
    }

    #[test]
    fn a_good_manifest_parses() {
        let (m, e, w) = manifest(&with("\"reasons\": {\"agents:read\": \"to draw your agents\"}"));
        assert!(e.is_empty() && w.is_empty(), "{e:?} {w:?}");
        let m = m.expect("manifest");
        assert_eq!(m.entry, "index.html");
        assert_eq!(m.caps, vec!["agents:read".to_string()]);
        assert_eq!(Manifest::from_saved(&manifest_json(&m)), Some(m));
    }

    /// TUWA8 + TUW1.2's manifest lines: one finding each, at the key.
    #[test]
    fn reserved_unknown_and_refused_keys() {
        for (extra, errs, warns, line_col) in [
            ("\"version\": \"1.0.0\"", 0, 1, (5, 3)),
            ("\"license\": \"MIT\"", 0, 1, (5, 3)),
            ("\"bindings\": {\"main\": {\"type\": \"home\"}}", 0, 1, (5, 3)),
            ("\"requires\": {\"features\": [\"zen-widgets-v1\"]}", 0, 0, (0, 0)),
            ("\"requires\": {\"features\": [\"made-up\"]}", 0, 1, (5, 29)),
            ("\"bindings\": {\"main\": {\"type\": \"agents\"}}", 1, 0, (5, 25)),
            ("\"bindings\": {\"main\": {\"type\": \"room\"}}", 1, 0, (5, 25)),
            ("\"net\": [\"example.test\"]", 1, 0, (5, 3)),
            ("\"secrets\": {}", 1, 0, (5, 3)),
            ("\"kind\": \"garden\"", 1, 0, (5, 3)),
            ("\"contents\": []", 1, 0, (5, 3)),
            ("\"host\": {}", 1, 0, (5, 3)),
            ("\"roles\": []", 1, 0, (5, 3)),
            ("\"colour\": \"red\"", 1, 0, (5, 3)),
            ("\"id\": \"arcade\"", 1, 0, (5, 3)),
            ("\"id\": \"agent-arcade\"", 0, 0, (0, 0)),
            ("\"requires\": {\"libs\": [\"nope@1\"]}", 1, 0, (5, 25)),
            ("\"requires\": {\"libs\": [{\"url\": \"https://cdn.jsdelivr.net/npm/x@latest/x.js\", \"integrity\": \"sha384-x\"}]}", 1, 0, (5, 25)),
        ] {
            let (_, e, w) = manifest(&with(extra));
            assert_eq!((e.len(), w.len()), (errs, warns), "{extra}: errors {e:?} warnings {w:?}");
            if let Some(d) = e.first().or(w.first()) {
                assert_eq!((d.line, d.col), line_col, "{extra}: {d:?}");
            }
        }
    }

    #[test]
    fn bad_caps_and_json_are_errors_with_place() {
        let (_, e, _) = manifest("{\n  \"schema\": 1,\n  \"name\": \"A\",\n  \"caps\": [\"agents:read\", \"gardens:manage\"]\n}");
        assert_eq!(e.len(), 1, "{e:?}");
        assert_eq!((e[0].line, e[0].col), (4, 27));
        assert!(e[0].message.contains("'gardens:manage' isn't available to custom widgets"));
        let (_, e, _) = manifest("{\n  \"schema\": 1,\n  \"name\": \"A\",\n}");
        assert_eq!(e.len(), 1, "{e:?}");
        assert_eq!(e[0].line, 4);
        assert!(e[0].message.contains("valid JSON"));
    }

    fn folder(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("k2-zen-widget-{tag}-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&d).expect("mkdir");
        d
    }

    #[test]
    fn the_folder_is_flat_and_links_are_refused() {
        let d = folder("flat");
        fs::write(d.join("manifest.json"), "{}").expect("w");
        fs::write(d.join("README.md"), "x").expect("w");
        fs::write(d.join(".DS_Store"), "x").expect("w");
        fs::write(d.join("notes.txt"), "x").expect("w");
        fs::create_dir_all(d.join("assets")).expect("mkdir");
        #[cfg(unix)]
        std::os::unix::fs::symlink(d.join("manifest.json"), d.join("x.js")).expect("link");
        let f = read_folder(&d, "widgets/w");
        assert_eq!(f.files.keys().cloned().collect::<Vec<_>>(), vec!["manifest.json".to_string()]);
        assert_eq!(f.warnings.len(), 2, "{:?}", f.warnings);
        assert!(f.warnings.iter().any(|w| crate::test_brand::in_k2_words(&w.message).contains("one flat folder; K2 ignores assets/")));
        #[cfg(unix)]
        assert!(f.errors.iter().any(|e| e.message.contains("is a link")));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn assets_must_be_what_they_say_and_svg_is_refused() {
        let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        files.insert("manifest.json".into(), with("\"entry\": \"index.html\"").into_bytes());
        files.insert("index.html".into(), b"<p>hi</p>".to_vec());
        files.insert("cat.gif".into(), b"\x89PNG\r\n\x1a\nxxxx".to_vec());
        files.insert("logo.svg".into(), b"<svg/>".to_vec());
        let c = check_files("widgets/agent-arcade", "agent-arcade", &files);
        assert_eq!(c.errors.len(), 2, "{:?}", c.errors);
        assert!(c.errors.iter().any(|e| e.message.contains("is really image/png, not image/gif")));
        assert!(c.errors.iter().any(|e| e.message.contains("SVG")));
        assert!(!c.is_clean());
    }

    #[test]
    fn examples_bundle_clean() {
        for ex in EXAMPLES {
            let files: BTreeMap<String, Vec<u8>> =
                ex.files.iter().map(|(n, t)| (n.to_string(), t.as_bytes().to_vec())).collect();
            let c = check_files(&format!("widgets/{}", ex.name), ex.name, &files);
            assert!(c.is_clean(), "{}: {:?}", ex.name, c.errors);
            let m = c.manifest.expect("manifest");
            assert!(m.caps.iter().all(|c| super::super::USER_WIDGET_CAPS.contains(&c.as_str())));
        }
        assert_eq!(example("hello").map(|e| e.name), Some("hello"));
        // 0.46.1: the SDK example names a pinned chart library and the
        // handler-object subscription.
        let trend = example("source-trend").expect("source-trend example");
        let manifest = trend.files.iter().find(|(n, _)| *n == "manifest.json").expect("manifest").1;
        assert!(manifest.contains("\"uplot@1\""), "0.46.5: a line, never a patch: {manifest}");
        // Every example and built-in manifest resolves clean, with no
        // "write the line" warning (S2: nothing K2 ships teaches a patch).
        let lib_warnings: Vec<String> = EXAMPLES
            .iter()
            .flat_map(|ex| {
                let files: BTreeMap<String, Vec<u8>> = ex.files.iter().map(|(n, t)| (n.to_string(), t.as_bytes().to_vec())).collect();
                check_files(&format!("widgets/{}", ex.name), ex.name, &files).warnings
            })
            .chain(super::super::builtin_widgets::BUILTIN_WIDGETS.iter().flat_map(|w| {
                check_files(&format!("builtin:{}", w.id()), w.name, &builtin_files(w)).warnings
            }))
            .filter(|d| d.suggestion.as_deref().is_some_and(|s| s.starts_with("ask for a line")))
            .map(|d| format!("{}: {}", d.file, d.message))
            .collect();
        assert!(lib_warnings.is_empty(), "{lib_warnings:?}");
        let js = trend.files.iter().find(|(n, _)| *n == "trend.js").expect("trend.js").1;
        assert!(js.contains("k2.sources.subscribe(source, {") && js.contains("err.retrying") && js.contains("new uPlot("));
        assert!(!js.contains("setInterval") && !js.contains(".innerHTML"), "no hand-rolled retry, no innerHTML");
    }

    /// WL16: a library global used without listing it warns once, naming
    /// the line; listed, or declared by the widget itself, it doesn't.
    #[test]
    fn a_library_global_used_but_not_listed_warns() {
        let check = |libs: &str, js: &str| {
            let mut f: BTreeMap<String, Vec<u8>> = BTreeMap::new();
            f.insert("manifest.json".into(), format!("{{\"schema\": 1, \"name\": \"Chart\", \"caps\": []{libs}}}").into_bytes());
            f.insert("index.html".into(), b"<script src=\"a.js\"></script>".to_vec());
            f.insert("a.js".into(), js.as_bytes().to_vec());
            let c = check_files("widgets/chart", "chart", &f);
            assert!(c.errors.is_empty(), "{:?}", c.errors);
            c.warnings.into_iter().filter(|d| crate::test_brand::in_k2_words(&d.message).contains("is K2's")).collect::<Vec<_>>()
        };
        let w = check("", "const el = document.body\nnew uPlot({}, [], el)\nnew uPlot({}, [], el)\n");
        assert_eq!(w.len(), 1, "{w:?}");
        assert_eq!((w[0].file.as_str(), w[0].line), ("widgets/chart/a.js", 2));
        assert!(crate::test_brand::in_k2_words(&w[0].message).starts_with("uPlot is K2's uplot library") && w[0].message.contains("add \"uplot@1\" to requires.libs"), "{w:?}");
        assert!(check(", \"requires\": {\"libs\": [\"uplot@1\"]}", "new uPlot({}, [], document.body)\n").is_empty());
        assert!(check("", "function uPlot() {}\nnew uPlot()\n").is_empty(), "the widget's own uPlot");
        let w = check("", "window.marked.parse('x')\n");
        assert!(w.iter().any(|d| crate::test_brand::in_k2_words(&d.message).starts_with("marked is K2's marked library")), "{w:?}");
    }

    #[test]
    fn rename_manifest_sets_id_only_when_present() {
        assert_eq!(rename_manifest("{\"schema\":1}", "x"), "{\"schema\":1}");
        let r: J = serde_json::from_str(&rename_manifest("{\"id\":\"diary\",\"schema\":1}", "my-diary")).expect("json");
        assert_eq!(r["id"], "my-diary");
    }
}
