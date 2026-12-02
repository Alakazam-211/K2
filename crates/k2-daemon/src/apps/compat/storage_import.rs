//! Storage import (PRD §10 "Import", slice S5b): copy a Supabase project's
//! buckets and objects into an App, resumable, every object checked.
//!
//! `k2 app storage import <app> --from https://<ref>.supabase.co --key-secret <name>`
//!
//! - **The source key** is the project's service-role key, kept in the App
//!   workspace's vault under `<name>` with the project's host allowed for
//!   it (`k2 vault hosts <name> --add <ref>.supabase.co`). The daemon reads
//!   it for that one origin (`Use::Fetch`); it is never printed, never in a
//!   CLI argument, never on disk outside the vault.
//! - **What it copies**: every bucket (id, name, public, file size limit,
//!   mime list), then every object, listed through the source's own
//!   `/storage/v1/object/list` and fetched through
//!   `/storage/v1/object/authenticated/…` as the service role.
//! - **Rows**: an object whose row is already in the App's database (the
//!   dump's rows, `k2 db import supabase`, lane B: those carry the owner)
//!   keeps that row's id and owner and gets its bytes. Otherwise the source's
//!   id, metadata and times are kept. **Policies** on `storage.objects`
//!   come with the dump; this verb moves buckets and bytes.
//! - **Checked**: each object's size against the source's `metadata.size`
//!   and its MD5 against the source's `eTag` (when the eTag is a plain MD5;
//!   a multipart upload's `…-N` eTag is size-checked only). A mismatch is
//!   that object's failure, never a silent copy. The SHA-256 of every byte
//!   placed is recorded; `--verify` re-hashes every placed object and
//!   compares.
//! - **Resumable**: the ledger (`~/.k2/apps/<app>/storage/import/done.jsonl`)
//!   lists every object copied, with the source's eTag and update time. A
//!   second run skips those still the same at the source and with their
//!   bytes on disk, and copies what changed or is new. A large object cut
//!   off mid-transfer resumes from its partial file with `Range`.
//! - **Progress** is `import/state.json` (`k2 app storage import-status`).
//!   Transient source errors (429, 5xx, a dropped connection, a timeout)
//!   are retried with bounded backoff; an object that still fails, or that
//!   the source doesn't have (404), is counted and named, and the run goes
//!   on. A refusal no other object would get past stops the run at once,
//!   `failed` with the reason in `errors`: the source refusing the key
//!   (400, 401, 403) or the App's database refusing a write.
//! - **Every source request** is one daemon log line: the method, the
//!   endpoint's kind (`bucket.list`, `object.list`, `object.download`;
//!   never the path, so no bucket, object name or query string), the
//!   header names sent (never a value) and the answer. Both `apikey` and
//!   `Authorization: Bearer` go on every request; Supabase Storage refuses
//!   a request without the second (400 "headers must have required
//!   property 'authorization'").
//! - **A run that ended without saying so** (the daemon stopped, the
//!   worker died) is shown as `interrupted`, never `running` forever; a
//!   rerun carries on.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;

use super::storage_bytes::{hash_file, Staged};
use super::storage_err::{SResult, StorageError};
use super::storage_ops::{self as ops, Ctx, Imported};
use k2_core::brand::CLI_NAME;

/// Objects listed per source call (Supabase's own cap is 1000).
const PAGE: i64 = 1000;
/// Tries per source request.
const TRIES: u32 = 5;
/// The most errors kept in the state file.
const MAX_ERRORS: usize = 50;
pub const DEFAULT_CONCURRENCY: usize = 8;
/// The longest one JSON call to the source (a bucket list, an object list
/// page) may take, start to end. Downloads have the client's idle timeout.
const JSON_TIMEOUT: Duration = Duration::from_secs(60);
/// The headers every source request carries (names only: what the log says).
pub const AUTH_HEADERS: [&str; 2] = ["apikey", "authorization"];
/// The source refused the key or the request (400, 401, 403): every other
/// request would be refused the same way, so the run stops.
pub const SOURCE_REFUSED: &str = "SourceRefused";
/// The App's database refused a write: the run stops.
pub const DATABASE_REFUSED: &str = "ImportDatabaseError";
/// `status` of a run that ended without writing its end.
pub const INTERRUPTED: &str = "interrupted";

/// The source: a Supabase project's URL and its service-role key.
#[derive(Clone)]
pub struct Source {
    /// `https://<ref>.supabase.co` (no trailing slash).
    pub base: String,
    pub key: String,
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Source({})", shown_url(&self.base))
    }
}

/// A source URL as K2 shows it, in answers, audit lines, the state file and
/// errors, read the way the requests read it (the parsed URL): a user name
/// becomes `***` and a password goes. A URL that doesn't parse is shown as
/// nothing of itself. The URL as typed is only ever used for the requests.
pub fn shown_url(u: &str) -> String {
    let Ok(mut p) = url::Url::parse(u) else {
        return "(not a valid URL)".to_string();
    };
    // An `@` that isn't the end of a user name: a password with digits
    // first parsed as a port and the rest as a path, query or fragment.
    if u.contains('@') && p.username().is_empty() {
        return "(not a valid URL)".to_string();
    }
    if p.password().is_none() && p.username().is_empty() {
        return u.to_string();
    }
    let _ = p.set_password(None);
    let _ = p.set_username("***");
    let s = p.to_string();
    // The parsed form adds a "/" for an empty path: keep the form as typed.
    if !u.ends_with('/') && p.path() == "/" && p.query().is_none() && p.fragment().is_none() {
        s.trim_end_matches('/').to_string()
    } else {
        s
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub from: String,
    /// `running`, `done`, `done_with_failures`, `failed`.
    pub status: String,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub buckets: usize,
    pub planned: usize,
    pub copied: usize,
    pub skipped: usize,
    pub failed: usize,
    pub bytes_copied: u64,
    pub errors: Vec<String>,
    /// The disk guard stopped the run (status `stopped_disk_low`); a rerun
    /// once there is room carries on where it stopped.
    #[serde(default)]
    pub disk_low: bool,
}

/// One ledger line: an object copied and checked.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Done {
    pub bucket: String,
    pub name: String,
    pub id: String,
    pub version: String,
    pub size: u64,
    pub sha256: String,
    pub md5: String,
    pub src_etag: Option<String>,
    pub src_updated_at: Option<String>,
}

/// An object listed at the source.
#[derive(Debug, Clone, PartialEq)]
pub struct SrcObject {
    pub bucket: String,
    pub name: String,
    pub id: Option<String>,
    pub metadata: Value,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

impl SrcObject {
    fn etag(&self) -> Option<String> {
        self.metadata.get("eTag").and_then(Value::as_str).map(str::to_string)
    }
    fn size(&self) -> Option<u64> {
        self.metadata.get("size").and_then(Value::as_u64)
    }
}

/// The MD5 an eTag states, when it is a plain one (`"<32 hex>"`).
pub fn etag_md5(etag: &str) -> Option<String> {
    let t = etag.trim().trim_matches('"').to_ascii_lowercase();
    (t.len() == 32 && t.bytes().all(|b| b.is_ascii_hexdigit())).then_some(t)
}

pub fn dir(app_id: &str) -> PathBuf {
    super::storage_bytes::ByteStore::for_app(app_id).root.join("import")
}

fn state_path(app_id: &str) -> PathBuf {
    dir(app_id).join("state.json")
}

fn ledger_path(app_id: &str) -> PathBuf {
    dir(app_id).join("done.jsonl")
}

pub fn read_state(app_id: &str) -> Option<State> {
    serde_json::from_str(&std::fs::read_to_string(state_path(app_id)).ok()?).ok()
}

/// The state as the CLI shows it: a file that still says `running` while
/// no run is live in this daemon is a run that ended without writing its
/// end (the daemon stopped, or its worker died). It reads `interrupted`,
/// with what to do, never `running` forever.
pub fn shown_state(app_id: &str) -> Option<State> {
    let mut s = read_state(app_id)?;
    if s.status == "running" && !is_running(app_id) {
        s.status = INTERRUPTED.into();
        s.errors.push(format!("the import stopped before it finished: run {CLI_NAME} app storage import again; it carries on where it stopped"));
    }
    Some(s)
}

fn write_state(app_id: &str, s: &State) {
    let p = state_path(app_id);
    let _ = std::fs::create_dir_all(dir(app_id));
    if let Ok(body) = serde_json::to_string_pretty(s) {
        let _ = k2_core::fs_atomic::atomic_write_str(&p, &(body + "\n"));
    }
}

/// The ledger, last line per object wins.
pub fn read_ledger(app_id: &str) -> HashMap<(String, String), Done> {
    let mut m = HashMap::new();
    if let Ok(raw) = std::fs::read_to_string(ledger_path(app_id)) {
        for l in raw.lines() {
            if let Ok(d) = serde_json::from_str::<Done>(l) {
                m.insert((d.bucket.clone(), d.name.clone()), d);
            }
        }
    }
    m
}

/// Is an import running for this App (in this daemon)?
fn running() -> &'static Mutex<std::collections::HashSet<String>> {
    static R: std::sync::OnceLock<Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
    R.get_or_init(Default::default)
}

pub fn is_running(app_id: &str) -> bool {
    running().lock().unwrap_or_else(|e| e.into_inner()).contains(app_id)
}

// ── the source ───────────────────────────────────────────────────────

/// The client for one source, through the daemon's egress gate: the
/// source's host resolved once and vetted (loopback, private, metadata and
/// this box's own addresses refused), *_PROXY ignored, no redirects. The
/// URL is the caller's. A test drill's source is a loopback mock, so test
/// builds let an IP literal through (`ip_literal_allowlisted`).
fn client(src: &Source) -> SResult<reqwest::Client> {
    let url = url::Url::parse(&src.base).map_err(|e| StorageError::unavailable(format!("the source URL {}: {e}", shown_url(&src.base))))?;
    let dest = crate::egress::Destination::vet(&url, cfg!(test)).map_err(|e| StorageError::unavailable(format!("the source {}: {e}", shown_url(&src.base))))?;
    crate::egress::async_client(crate::egress::Purpose::AppStorageImport, &dest, Duration::from_secs(120))
        .map_err(|e| StorageError::internal(format!("http client: {e}")))
}

/// Percent-encode an object name for a URL path (slashes kept).
pub fn enc_path(name: &str) -> String {
    name.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// A redirect from the source: the egress client follows none, and K2
/// doesn't yet follow redirects, so the import stops and says so.
pub const REDIRECT_NOT_FOLLOWED: &str = concat!("the source answered a redirect; ", k2_core::product_name!(), " doesn't follow it yet");

fn redirect_refusal(what: &str, r: &reqwest::Response) -> StorageError {
    let to = r.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok()).and_then(|l| url::Url::parse(l).ok()).and_then(|u| u.host_str().map(str::to_string));
    StorageError::unavailable(match to {
        Some(h) => format!("{what}: {REDIRECT_NOT_FOLLOWED} (HTTP {}, to {h})", r.status()),
        None => format!("{what}: {REDIRECT_NOT_FOLLOWED} (HTTP {})", r.status()),
    })
}

fn retryable(s: reqwest::StatusCode) -> bool {
    s.as_u16() == 429 || s.is_server_error()
}

/// A refusal of the key or the request itself: no other request would
/// get past it.
fn refuses_the_run(s: reqwest::StatusCode) -> bool {
    matches!(s.as_u16(), 400 | 401 | 403)
}

async fn backoff(try_no: u32) {
    tokio::time::sleep(Duration::from_millis(250u64 << try_no.min(6))).await;
}

/// A request to the source with both of Supabase Storage's credentials:
/// `apikey` and `Authorization: Bearer` (its API refuses a request
/// without the second). Every source request is built here.
fn authed(c: &reqwest::Client, src: &Source, method: reqwest::Method, url: &str) -> reqwest::RequestBuilder {
    c.request(method, url).header(AUTH_HEADERS[0], &src.key).bearer_auth(&src.key)
}

/// What a source path asks for, as the log names it: the endpoint's kind,
/// never the path itself. A path can carry a bucket and an object name
/// (the App's content) and a query string (a signed token); none of them
/// reaches the log.
pub fn endpoint_kind(path: &str) -> &'static str {
    let p = path.split(['?', '#']).next().unwrap_or("");
    let p = p.strip_prefix("/storage/v1").unwrap_or(p);
    if p == "/bucket" {
        "bucket.list"
    } else if p.starts_with("/object/list/") {
        "object.list"
    } else if p.starts_with("/object/authenticated/") {
        "object.download"
    } else {
        "other"
    }
}

/// The log line for one source request: method, endpoint kind, the
/// header names sent (never a value) and the answer.
fn log_line(method: &reqwest::Method, path: &str, extra: &[&str], answer: &str) -> String {
    let mut names: Vec<&str> = AUTH_HEADERS.to_vec();
    names.extend_from_slice(extra);
    format!("[storage] import source: {method} {} headers=[{}] -> {answer}", endpoint_kind(path), names.join(","))
}

/// One daemon log line per source request ([`log_line`]).
fn log_src(method: &reqwest::Method, path: &str, extra: &[&str], answer: &str) {
    k2_core::log_debug!("{}", log_line(method, path, extra, answer));
}

/// The source's refusal as the run's error: the status and the start of
/// what it said (Supabase's JSON names the reason; it carries no key).
fn source_refused(shown: &str, st: reqwest::StatusCode, text: &str) -> StorageError {
    let said: String = text.chars().take(300).collect();
    let msg = format!("{shown}: HTTP {st}: {said}");
    if refuses_the_run(st) {
        StorageError::new(503, SOURCE_REFUSED, "source_refused", format!("the source refused the import: {msg}"))
    } else {
        StorageError::unavailable(msg)
    }
}

/// A JSON call to the source, retried.
async fn src_json(c: &reqwest::Client, src: &Source, method: reqwest::Method, path: &str, body: Option<&Value>) -> SResult<Value> {
    let url = format!("{}/storage/v1{path}", src.base);
    let shown = shown_url(&url);
    let extra: &[&str] = if body.is_some() { &["content-type"] } else { &[] };
    let mut last = String::new();
    for t in 0..TRIES {
        let mut rq = authed(c, src, method.clone(), &url).timeout(JSON_TIMEOUT);
        if let Some(b) = body {
            rq = rq.header("Content-Type", "application/json").body(b.to_string());
        }
        // The transport error without its URL (a user name and password in
        // the source URL never reach the log).
        let sent = rq.send().await.map_err(reqwest::Error::without_url);
        match &sent {
            Ok(r) => log_src(&method, path, extra, r.status().as_str()),
            Err(e) => log_src(&method, path, extra, &format!("no answer ({e})")),
        }
        match sent {
            Ok(r) if r.status().is_success() => {
                let text = r.text().await.map_err(|e| StorageError::unavailable(format!("{shown}: {}", e.without_url())))?;
                return serde_json::from_str(&text).map_err(|e| StorageError::unavailable(format!("{shown}: not JSON: {e}")));
            }
            Ok(r) if r.status().is_redirection() => return Err(redirect_refusal(&shown, &r)),
            Ok(r) if retryable(r.status()) => last = format!("{shown}: HTTP {}", r.status()),
            Ok(r) => {
                let st = r.status();
                let text = r.text().await.unwrap_or_default();
                return Err(source_refused(&shown, st, &text));
            }
            Err(e) => last = format!("{shown}: {}", e.without_url()),
        }
        backoff(t).await;
    }
    Err(StorageError::unavailable(format!("the source kept failing: {last}")))
}

/// Every bucket at the source.
pub async fn src_buckets(c: &reqwest::Client, src: &Source) -> SResult<Vec<Value>> {
    match src_json(c, src, reqwest::Method::GET, "/bucket", None).await? {
        Value::Array(a) => Ok(a),
        other => Err(StorageError::unavailable(format!("the source's bucket list is not a list: {other}"))),
    }
}

/// Every object of a bucket at the source (folders walked).
pub async fn src_objects(c: &reqwest::Client, src: &Source, bucket: &str) -> SResult<Vec<SrcObject>> {
    let mut out = Vec::new();
    let mut folders = vec![String::new()];
    while let Some(prefix) = folders.pop() {
        let mut offset = 0i64;
        loop {
            let body = json!({ "prefix": prefix, "limit": PAGE, "offset": offset, "sortBy": { "column": "name", "order": "asc" } });
            let page = src_json(c, src, reqwest::Method::POST, &format!("/object/list/{}", enc_path(bucket)), Some(&body)).await?;
            let items = page.as_array().cloned().unwrap_or_default();
            for it in &items {
                let Some(n) = it.get("name").and_then(Value::as_str) else { continue };
                let full = format!("{prefix}{n}");
                if it.get("id").is_none_or(Value::is_null) {
                    folders.push(format!("{full}/"));
                } else {
                    out.push(SrcObject {
                        bucket: bucket.to_string(),
                        name: full,
                        id: it.get("id").and_then(Value::as_str).map(str::to_string),
                        metadata: it.get("metadata").cloned().unwrap_or(Value::Null),
                        created_at: it.get("created_at").and_then(Value::as_str).map(str::to_string),
                        updated_at: it.get("updated_at").and_then(Value::as_str).map(str::to_string),
                    });
                }
            }
            if (items.len() as i64) < PAGE {
                break;
            }
            offset += PAGE;
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Download one object into `part` (resuming a partial file with Range).
async fn fetch(c: &reqwest::Client, src: &Source, o: &SrcObject, part: &PathBuf) -> SResult<()> {
    let url = format!("{}/storage/v1/object/authenticated/{}/{}", src.base, enc_path(&o.bucket), enc_path(&o.name));
    // The log names the endpoint's kind only (`log_line`).
    let logged = format!("/object/authenticated/{}/{}", enc_path(&o.bucket), enc_path(&o.name));
    let mut last = String::new();
    for t in 0..TRIES {
        let have = tokio::fs::metadata(part).await.map(|m| m.len()).unwrap_or(0);
        let mut rq = authed(c, src, reqwest::Method::GET, &url);
        if have > 0 {
            rq = rq.header("Range", format!("bytes={have}-"));
        }
        let extra: &[&str] = if have > 0 { &["range"] } else { &[] };
        let mut resp = match rq.send().await {
            Ok(r) => {
                log_src(&reqwest::Method::GET, &logged, extra, r.status().as_str());
                r
            }
            Err(e) => {
                let e = e.without_url();
                log_src(&reqwest::Method::GET, &logged, extra, &format!("no answer ({e})"));
                last = format!("{e}");
                backoff(t).await;
                continue;
            }
        };
        let st = resp.status();
        let append = match st.as_u16() {
            206 if have > 0 => true,
            200 => false,
            // The partial file is already the whole object.
            416 if have > 0 && o.size() == Some(have) => return Ok(()),
            _ if st.is_redirection() => return Err(redirect_refusal(&format!("{}/{}", o.bucket, o.name), &resp)),
            _ if retryable(st) => {
                last = format!("HTTP {st}");
                backoff(t).await;
                continue;
            }
            // Supabase answers a missing object with HTTP 400 and the real
            // status in the body: that one is this object's failure only.
            _ => {
                let text = resp.text().await.unwrap_or_default();
                let missing = st.as_u16() == 404 || text.contains("\"statusCode\":\"404\"");
                if missing {
                    return Err(StorageError::unavailable(format!("{}/{}: HTTP {st}: not at the source", o.bucket, o.name)));
                }
                return Err(source_refused(&format!("{}/{}", o.bucket, o.name), st, &text));
            }
        };
        let mut f = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(append)
            .truncate(!append)
            .open(part)
            .await
            .map_err(|e| StorageError::internal(format!("partial file: {e}")))?;
        let mut cut = false;
        let mut wrote = 0u64;
        loop {
            match resp.chunk().await {
                Ok(Some(b)) => {
                    f.write_all(&b).await.map_err(|e| StorageError::internal(format!("partial file: {e}")))?;
                    let before = wrote;
                    wrote += b.len() as u64;
                    // An object bigger than its listing said, or a disk
                    // filling from elsewhere: ask the guard again as it grows.
                    if before / SPACE_EVERY != wrote / SPACE_EVERY {
                        if let Err(fd) = k2_core::disk_guard::reserve_ok(part, 0) {
                            f.flush().await.map_err(|e| StorageError::internal(format!("partial file: {e}")))?;
                            return Err(disk_low(&k2_core::disk_guard::upload_refusal_text(&fd)));
                        }
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    last = format!("transfer cut: {}", e.without_url());
                    cut = true;
                    break;
                }
            }
        }
        f.flush().await.map_err(|e| StorageError::internal(format!("partial file: {e}")))?;
        f.sync_all().await.map_err(|e| StorageError::internal(format!("partial file: {e}")))?;
        if !cut {
            return Ok(());
        }
        backoff(t).await;
    }
    Err(StorageError::unavailable(format!("{}/{}: {last}", o.bucket, o.name)))
}

/// How often a download asks the disk guard again.
const SPACE_EVERY: u64 = 16 << 20;

/// The import's disk-guard refusal: it stops the run (the partial file
/// stays, so a rerun resumes).
pub const DISK_LOW: &str = "InsufficientStorage";

fn disk_low(why: &str) -> StorageError {
    StorageError::new(507, DISK_LOW, "insufficient_storage", format!("the import stopped: {why}")).with_http(400)
}

/// The partial file for one object (named from a hash of its path).
fn part_path(app_id: &str, o: &SrcObject) -> PathBuf {
    use sha2::{Digest, Sha256};
    let h = super::storage_bytes::hex(&Sha256::digest(format!("{}\u{0}{}", o.bucket, o.name).as_bytes()));
    dir(app_id).join("partial").join(format!("{}.part", &h[..32]))
}

/// A write the App's database (or the byte store) refused: the run stops,
/// with the database's own words. An object name the door would refuse
/// stays that object's failure.
fn database_refused(bucket: &str, name: &str, e: StorageError) -> StorageError {
    if e.code == "InvalidKey" {
        return e;
    }
    StorageError::new(503, DATABASE_REFUSED, "database_refused", format!("{bucket}/{name}: the App's database refused the write: {} ({})", e.message, e.code))
}

/// Does this error stop the whole run (not only its object)?
fn stops_the_run(e: &StorageError) -> bool {
    e.code == SOURCE_REFUSED || e.code == DATABASE_REFUSED
}

/// Copy, check and place one object. Returns its ledger line.
async fn copy_one(c: &reqwest::Client, src: &Source, ctx: &Ctx, o: &SrcObject) -> SResult<Done> {
    let part = part_path(&ctx.app_id, o);
    if let Some(d) = part.parent() {
        tokio::fs::create_dir_all(d).await.map_err(|e| StorageError::internal(format!("import folder: {e}")))?;
    }
    // The disk guard's line for bulk writes (as a deploy): the refuse
    // line or the reserve, whichever this object would cross first.
    if let k2_core::disk_guard::Verdict::Refuse(f) = k2_core::disk_guard::check(&[part.clone()], o.size().unwrap_or(0)) {
        return Err(disk_low(&f.sentence("import")));
    }
    fetch(c, src, o, &part).await?;
    let p2 = part.clone();
    let staged = tokio::task::spawn_blocking(move || Staged::adopt(p2))
        .await
        .map_err(|e| StorageError::internal(format!("hash worker: {e}")))?
        .map_err(|e| StorageError::internal(format!("hash: {e}")))?;
    let mut staged = staged;
    if let Some(want) = o.size() {
        if staged.size != want {
            // A short or long copy is not kept: the next run starts clean.
            return Err(StorageError::invalid_request(format!("{}/{}: size {} at the source, {} copied", o.bucket, o.name, want, staged.size)));
        }
    }
    if let Some(md5) = o.etag().as_deref().and_then(etag_md5) {
        if staged.md5_hex != md5 {
            return Err(StorageError::invalid_request(format!("{}/{}: MD5 {} at the source, {} copied", o.bucket, o.name, md5, staged.md5_hex)));
        }
    }
    let mut metadata = o.metadata.clone();
    if !metadata.is_object() {
        metadata = json!({});
    }
    metadata["size"] = json!(staged.size);
    metadata["eTag"] = json!(staged.etag());
    let imp = Imported {
        bucket: o.bucket.clone(),
        name: o.name.clone(),
        src_id: o.id.clone(),
        metadata,
        created_at: o.created_at.clone(),
        updated_at: o.updated_at.clone(),
    };
    let (size, md5, sha) = (staged.size, staged.md5_hex.clone(), staged.sha256_hex.clone());
    let (id, version) = ops::put_imported(ctx, &mut staged, &imp).await.map_err(|e| database_refused(&o.bucket, &o.name, e))?;
    Ok(Done {
        bucket: o.bucket.clone(),
        name: o.name.clone(),
        id,
        version,
        size,
        sha256: sha,
        md5,
        src_etag: o.etag(),
        src_updated_at: o.updated_at.clone(),
    })
}

/// Options for one run.
#[derive(Debug, Clone)]
pub struct Opts {
    /// Only these buckets (empty: all).
    pub buckets: Vec<String>,
    pub concurrency: usize,
}

/// Run the import to the end (the route spawns this). Writes the state
/// file as it goes; returns the final state.
pub async fn run(ctx: Ctx, src: Source, opts: Opts) -> SResult<State> {
    let app = ctx.app_id.clone();
    if !running().lock().unwrap_or_else(|e| e.into_inner()).insert(app.clone()) {
        return Err(StorageError::invalid_request("an import is already running for this App"));
    }
    struct Release(String);
    impl Drop for Release {
        fn drop(&mut self) {
            running().lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
        }
    }
    let _release = Release(app.clone());
    let state = Arc::new(Mutex::new(State { from: shown_url(&src.base), status: "running".into(), started_at: k2_core::deploy::now(), ..Default::default() }));
    write_state(&app, &state.lock().unwrap_or_else(|e| e.into_inner()));
    let r = run_inner(&ctx, &src, &opts, &state).await;
    // The log names the kind of refusal, not its words (they can name an
    // object, which is the App's content); import-status has the words.
    let why = r.as_ref().err().map(|e| format!(": {} (the reason is in import-status)", e.code)).unwrap_or_default();
    let mut s = state.lock().unwrap_or_else(|e| e.into_inner()).clone();
    s.finished_at = Some(k2_core::deploy::now());
    match r {
        Ok(()) if s.disk_low => s.status = "stopped_disk_low".into(),
        Ok(()) => s.status = if s.failed == 0 { "done".into() } else { "done_with_failures".into() },
        Err(e) => {
            s.status = "failed".into();
            s.errors.push(e.message.clone());
        }
    }
    write_state(&app, &s);
    k2_core::log_debug!(
        "[storage] import for {app}: {} (buckets {}, planned {}, copied {}, skipped {}, failed {}){}",
        s.status,
        s.buckets,
        s.planned,
        s.copied,
        s.skipped,
        s.failed,
        why
    );
    Ok(s)
}

/// [`run`] as the route starts it, on a task of its own: a worker that
/// dies part way still ends the run, `failed`, in the state file (never
/// `running` with nobody behind it).
pub async fn run_guarded(ctx: Ctx, src: Source, opts: Opts) -> SResult<State> {
    let app = ctx.app_id.clone();
    match tokio::spawn(run(ctx, src, opts)).await {
        Ok(r) => r,
        Err(e) => {
            let why = if e.is_panic() { "the import's worker stopped unexpectedly" } else { "the import was cancelled" };
            let mut s = read_state(&app).unwrap_or_default();
            s.status = "failed".into();
            s.finished_at = Some(k2_core::deploy::now());
            s.errors.push(why.to_string());
            write_state(&app, &s);
            k2_core::log_debug!("[storage] import for {app}: failed: {why}");
            Err(StorageError::internal(why))
        }
    }
}

async fn run_inner(ctx: &Ctx, src: &Source, opts: &Opts, state: &Arc<Mutex<State>>) -> SResult<()> {
    let c = client(src)?;
    let mut buckets = src_buckets(&c, src).await?;
    if !opts.buckets.is_empty() {
        buckets.retain(|b| b.get("id").and_then(Value::as_str).is_some_and(|id| opts.buckets.iter().any(|w| w == id)));
    }
    let mut objects = Vec::new();
    for b in &buckets {
        let id = b.get("id").and_then(Value::as_str).ok_or_else(|| StorageError::unavailable("a source bucket without an id"))?;
        let name = b.get("name").and_then(Value::as_str).unwrap_or(id);
        let public = b.get("public").and_then(Value::as_bool).unwrap_or(false);
        let limit = b.get("file_size_limit").and_then(Value::as_i64);
        let mimes: Option<Vec<String>> = b.get("allowed_mime_types").and_then(|m| serde_json::from_value(m.clone()).ok());
        ops::put_bucket(ctx, id, name, public, limit, mimes).await.map_err(|e| database_refused("bucket", id, e))?;
        objects.extend(src_objects(&c, src, id).await?);
    }
    let ledger = read_ledger(&ctx.app_id);
    // What the App's database names now: a ledger line counts only while
    // its row still names those bytes (a database restored to an earlier
    // moment may not).
    let rows: std::collections::HashSet<(String, String, String, String)> = ops::all_objects(ctx)
        .await?
        .into_iter()
        .filter_map(|(b, n, id, v, _)| v.map(|v| (b, n, id, v)))
        .collect();
    {
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        s.buckets = buckets.len();
        s.planned = objects.len();
    }
    write_state(&ctx.app_id, &state.lock().unwrap_or_else(|e| e.into_inner()));
    let ledger_file = Arc::new(tokio::sync::Mutex::new(
        tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(ledger_path(&ctx.app_id))
            .await
            .map_err(|e| StorageError::internal(format!("import ledger: {e}")))?,
    ));
    let n = opts.concurrency.clamp(1, 32);
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    // The refusal that stopped the run (the source's key, the database).
    let fatal: Arc<Mutex<Option<StorageError>>> = Default::default();
    // Borrowed by every copy's future (each `async move` takes the reference).
    let rows = &rows;
    futures_util::stream::iter(objects)
        .for_each_concurrent(n, |o| {
            let (c, ledger_file, state, stop, fatal) = (c.clone(), ledger_file.clone(), state.clone(), stop.clone(), fatal.clone());
            let prev = ledger.get(&(o.bucket.clone(), o.name.clone())).cloned();
            async move {
                if stop.load(std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
                let same = prev.as_ref().is_some_and(|d| {
                    d.src_etag == o.etag()
                        && d.src_updated_at == o.updated_at
                        && o.size().is_none_or(|s| s == d.size)
                        && ctx.bytes.has(&d.id, &d.version)
                        && rows.contains(&(d.bucket.clone(), d.name.clone(), d.id.clone(), d.version.clone()))
                });
                if same {
                    state.lock().unwrap_or_else(|e| e.into_inner()).skipped += 1;
                    return;
                }
                match copy_one(&c, src, ctx, &o).await {
                    Ok(d) => {
                        let line = serde_json::to_string(&d).unwrap_or_default() + "\n";
                        let mut f = ledger_file.lock().await;
                        let wrote = f.write_all(line.as_bytes()).await.and(f.flush().await);
                        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
                        match wrote {
                            Ok(()) => {
                                s.copied += 1;
                                s.bytes_copied += d.size;
                            }
                            Err(e) => {
                                s.failed += 1;
                                push_err(&mut s, format!("{}/{}: ledger: {e}", o.bucket, o.name));
                            }
                        }
                        let _ = std::fs::remove_file(part_path(&ctx.app_id, &o));
                    }
                    Err(e) if e.code == DISK_LOW => {
                        // The disk guard: stop every copy, say so once.
                        if !stop.swap(true, std::sync::atomic::Ordering::SeqCst) {
                            let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
                            s.disk_low = true;
                            push_err(&mut s, e.message);
                        }
                    }
                    Err(e) if stops_the_run(&e) => {
                        // Every other object would be refused the same way:
                        // stop every copy; the run fails with this reason.
                        stop.store(true, std::sync::atomic::Ordering::SeqCst);
                        state.lock().unwrap_or_else(|e| e.into_inner()).failed += 1;
                        let mut f = fatal.lock().unwrap_or_else(|e| e.into_inner());
                        if f.is_none() {
                            *f = Some(e);
                        }
                    }
                    Err(e) => {
                        // A copy that failed its check starts clean next time.
                        if e.code == "InvalidRequest" {
                            let _ = std::fs::remove_file(part_path(&ctx.app_id, &o));
                        }
                        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
                        s.failed += 1;
                        push_err(&mut s, e.message);
                    }
                }
                let s = state.lock().unwrap_or_else(|e| e.into_inner()).clone();
                if (s.copied + s.skipped + s.failed) % 100 == 0 {
                    write_state(&ctx.app_id, &s);
                }
            }
        })
        .await;
    let first = fatal.lock().unwrap_or_else(|e| e.into_inner()).take();
    match first {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

fn push_err(s: &mut State, e: String) {
    if s.errors.len() < MAX_ERRORS {
        s.errors.push(e);
    }
}

/// What `--verify` found.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Verify {
    pub checked: usize,
    pub ok: usize,
    /// Rows with no bytes, or bytes that don't hash to what was recorded.
    pub bad: Vec<String>,
    /// Objects at the source not in the App (when a source was given).
    pub missing: Vec<String>,
    /// Bytes on disk no row names (`<id>/<version>`): after the database is
    /// restored to an earlier moment, or a write that never committed.
    /// Named, never removed by verify.
    pub orphans: Vec<String>,
    /// Bytes a row stopped naming, kept until the retire grace ends
    /// (`<id>/<version>`); not orphans.
    pub retired: Vec<String>,
}

/// Re-hash every imported object's bytes against the ledger, check every
/// row has its bytes, and (with a source) that every source object is here.
pub async fn verify(ctx: &Ctx, src: Option<&Source>) -> SResult<Verify> {
    let ledger = read_ledger(&ctx.app_id);
    let rows = ops::all_objects(ctx).await?;
    let mut v = Verify::default();
    let mut here = std::collections::HashSet::new();
    let named: std::collections::HashSet<(String, String)> =
        rows.iter().filter_map(|(_, _, id, version, _)| version.clone().map(|v| (id.clone(), v))).collect();
    let bytes = ctx.bytes.clone();
    let on_disk = tokio::task::spawn_blocking(move || bytes.all_bytes()).await.map_err(|e| StorageError::internal(format!("walk worker: {e}")))?;
    let retired: std::collections::HashSet<(String, String)> = ctx.bytes.retired().into_iter().map(|(_, i, v)| (i, v)).collect();
    for (i, ver) in on_disk.into_iter().filter(|k| !named.contains(k)) {
        if retired.contains(&(i.clone(), ver.clone())) {
            v.retired.push(format!("{i}/{ver}"));
        } else {
            v.orphans.push(format!("{i}/{ver}"));
        }
    }
    for (bucket, name, id, version, _size) in rows {
        here.insert((bucket.clone(), name.clone()));
        v.checked += 1;
        let Some(version) = version else {
            v.bad.push(format!("{bucket}/{name}: no bytes recorded"));
            continue;
        };
        let Some(p) = ctx.bytes.object_path(&id, &version) else {
            v.bad.push(format!("{bucket}/{name}: bad id or version"));
            continue;
        };
        let got = tokio::task::spawn_blocking(move || hash_file(&p)).await.map_err(|e| StorageError::internal(format!("hash worker: {e}")))?;
        match (got, ledger.get(&(bucket.clone(), name.clone()))) {
            (Err(_), _) => v.bad.push(format!("{bucket}/{name}: bytes missing")),
            (Ok((size, _, sha)), Some(d)) if d.id == id && d.version == version && (d.size != size || d.sha256 != sha) => {
                v.bad.push(format!("{bucket}/{name}: bytes don't match the copy's hash"))
            }
            (Ok(_), _) => v.ok += 1,
        }
    }
    if let Some(src) = src {
        let c = client(src)?;
        for b in src_buckets(&c, src).await? {
            let Some(id) = b.get("id").and_then(Value::as_str) else { continue };
            for o in src_objects(&c, src, id).await? {
                if !here.contains(&(o.bucket.clone(), o.name.clone())) {
                    v.missing.push(format!("{}/{}", o.bucket, o.name));
                }
            }
        }
    }
    Ok(v)
}

/// The source key from the App workspace's vault, for the source's one
/// origin. Never printed.
pub fn source_key(ws_id: &str, name: &str, base: &str) -> SResult<String> {
    use k2_vault::hosts::Origin;
    use k2_vault::{Requester, Scope, SecretStore, Selector, Use};
    let (_, origin) = Origin::parse_url(&format!("{base}/")).map_err(|e| StorageError::invalid_request(format!("--from {}: {}", shown_url(base), e.code)))?;
    let vault = crate::vault::get().map_err(|e| StorageError::unavailable(format!("the vault isn't open ({})", e.code)))?;
    let who = Requester::Session { workspace_id: ws_id.to_string(), session_id: None };
    let host = origin.host_str();
    let r = vault.resolve(&Selector::user(Scope::workspace(ws_id), name), Use::Fetch(&origin), &who).map_err(|e| match e.code {
        "no_allowed_hosts" | "host_not_allowed" => StorageError::access_denied(format!(
            "{name} may not be sent to {host}: a person runs {CLI_NAME} vault hosts {name} --add {host}"
        )),
        _ if e.status == 404 => StorageError::invalid_request(format!("no secret {name} in this workspace's vault: store the project's service-role key there")),
        c => StorageError::access_denied(format!("the vault refused {name} ({c}): {}", e.hint)),
    })?;
    r.value
        .expose_str()
        .map(|s| s.trim().to_string())
        .filter(|t| !t.is_empty())
        .ok_or_else(|| StorageError::invalid_request(format!("{name} is empty or not text")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn etags_and_paths() {
        assert_eq!(etag_md5("\"5EB63BBBE01EEED093CB22BB8F5ACDC3\"").as_deref(), Some("5eb63bbbe01eeed093cb22bb8f5acdc3"));
        assert_eq!(etag_md5("\"5eb63bbbe01eeed093cb22bb8f5acdc3-4\""), None, "a multipart eTag is not an MD5");
        assert_eq!(etag_md5("W/\"x\""), None);
        assert_eq!(enc_path("org 1/a#b/c%.jpg"), "org%201/a%23b/c%25.jpg");
    }

    /// A source that answers a redirect (0.46.18): the import stops with
    /// REDIRECT_NOT_FOLLOWED and names the host it was sent to; nothing is
    /// fetched from it. (Test builds let the loopback mock's IP literal
    /// through the egress gate; release builds refuse it.)
    #[tokio::test]
    async fn a_redirect_from_the_source_is_refused_by_name() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf).unwrap();
            s.write_all(b"HTTP/1.1 302 Found\r\nLocation: https://cdn.example.com/storage/v1/bucket\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let src = Source { base: format!("http://127.0.0.1:{port}"), key: "k".into() };
        let c = client(&src).expect("a test build reaches the loopback mock");
        let e = src_buckets(&c, &src).await.expect_err("a redirect is no bucket list");
        assert!(e.message.contains(REDIRECT_NOT_FOLLOWED) && e.message.contains("cdn.example.com"), "{}", e.message);
        srv.join().unwrap();
    }

    #[test]
    fn a_source_url_is_shown_without_its_user_name_or_password() {
        assert_eq!(shown_url("https://svc:hunter2@ref.supabase.co"), "https://***@ref.supabase.co");
        assert_eq!(shown_url("https://svc@ref.supabase.co/x?y=1"), "https://***@ref.supabase.co/x?y=1");
        assert_eq!(shown_url("https://a@b:c@ref.supabase.co/p@q"), "https://***@ref.supabase.co/p@q");
        assert_eq!(shown_url("https://ref.supabase.co/p@q"), "(not a valid URL)");
        assert_eq!(shown_url("https://ref.supabase.co/p"), "https://ref.supabase.co/p");
        assert_eq!(shown_url("ref.supabase.co"), "(not a valid URL)");
        assert_eq!(shown_url("https://svc:p%23ss@ref.supabase.co"), "https://***@ref.supabase.co");
        for typed in ["https://svc:pa#ss@ref.supabase.co", "https://svc:pa/ss@ref.supabase.co", "https://svc:pa?ss@ref.supabase.co"] {
            assert_eq!(shown_url(typed), "(not a valid URL)", "{typed}");
        }
        let s = Source { base: "https://svc:hunter2@ref.supabase.co".into(), key: "k".into() };
        assert_eq!(format!("{s:?}"), "Source(https://***@ref.supabase.co)");
    }

    /// A source that refuses the call: the error names the source without
    /// its user name and password (an HTTP answer, and a connection that
    /// can't be made, whose transport error would carry the URL).
    #[tokio::test]
    async fn a_failing_source_never_names_its_password() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf).unwrap();
            s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 4\r\nConnection: close\r\n\r\nnope").unwrap();
        });
        let src = Source { base: format!("http://svc:hunter2@127.0.0.1:{port}"), key: "k".into() };
        let c = client(&src).expect("a test build reaches the loopback mock");
        let e = src_buckets(&c, &src).await.expect_err("a 404 is no bucket list");
        assert!(e.message.contains(&format!("http://***@127.0.0.1:{port}/storage/v1/bucket: HTTP 404")), "{}", e.message);
        assert!(!e.message.contains("hunter2") && !e.message.contains("svc:"), "{}", e.message);
        srv.join().unwrap();

        // Nothing listens on the port now: every try fails in transport.
        let e = src_buckets(&c, &src).await.expect_err("nothing answers");
        assert!(e.message.starts_with("the source kept failing: "), "{}", e.message);
        assert!(!e.message.contains("hunter2") && !e.message.contains("svc:"), "{}", e.message);
    }

    /// A loopback source that answers like Supabase Storage: 400 "headers
    /// must have required property 'authorization'" to a request without
    /// `Authorization`, 401 to a wrong key, `[]` to `apikey` + `Bearer`.
    /// Returns its URL and a count of the requests it saw.
    fn supabase_like_source(conns: usize) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen2 = seen.clone();
        let srv = std::thread::spawn(move || {
            for _ in 0..conns {
                let (mut s, _) = l.accept().unwrap();
                let mut buf = [0u8; 8192];
                let n = s.read(&mut buf).unwrap();
                seen2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let head = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                let has = |l: &str| head.lines().any(|h| h.trim() == l);
                let (status, body) = if !head.lines().any(|h| h.starts_with("authorization:")) {
                    ("400 Bad Request", r#"{"statusCode":"400","error":"Error","message":"headers must have required property 'authorization'"}"#)
                } else if has("apikey: the-key") && has("authorization: bearer the-key") {
                    ("200 OK", "[]")
                } else {
                    ("401 Unauthorized", r#"{"statusCode":"403","error":"Unauthorized","message":"Invalid Compact JWS"}"#)
                };
                let out = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                s.write_all(out.as_bytes()).unwrap();
            }
        });
        (format!("http://127.0.0.1:{port}"), seen, srv)
    }

    /// Supabase Storage refuses a request with only `apikey` (400, a
    /// customer's import). Every source request carries both `apikey` and
    /// `Authorization: Bearer`.
    #[tokio::test]
    async fn every_source_request_sends_apikey_and_bearer() {
        let (base, seen, srv) = supabase_like_source(2);
        let src = Source { base: base.clone(), key: "the-key".into() };
        let c = client(&src).expect("a test build reaches the loopback mock");
        // The source really refuses a request with only apikey.
        let only_apikey = c.get(format!("{base}/storage/v1/bucket")).header("apikey", "the-key").send().await.expect("an answer");
        assert_eq!(only_apikey.status().as_u16(), 400);
        assert!(only_apikey.text().await.unwrap().contains("required property 'authorization'"));
        let b = src_buckets(&c, &src).await.unwrap_or_else(|e| panic!("the import's request was refused: {}", e.message));
        assert!(b.is_empty());
        assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 2);
        srv.join().unwrap();
        let built = authed(&c, &src, reqwest::Method::GET, "http://127.0.0.1:9/x").build().expect("a request");
        assert_eq!(built.headers().get("apikey").and_then(|v| v.to_str().ok()), Some("the-key"));
        assert_eq!(built.headers().get("authorization").and_then(|v| v.to_str().ok()), Some("Bearer the-key"));
    }

    /// A key the source refuses (a permanent 4xx) fails at once, by name,
    /// with no retries; the error carries the source's words, never the key.
    #[tokio::test]
    async fn a_refused_key_fails_at_once_without_retries() {
        let (base, seen, srv) = supabase_like_source(1);
        let src = Source { base, key: "a-wrong-key".into() };
        let c = client(&src).expect("a test build reaches the loopback mock");
        let e = src_buckets(&c, &src).await.expect_err("a refused key is no bucket list");
        srv.join().unwrap();
        assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 1, "a permanent 4xx is not retried");
        assert_eq!(e.code, SOURCE_REFUSED, "{}", e.message);
        assert!(stops_the_run(&e));
        assert!(e.message.contains("HTTP 401") && e.message.contains("Invalid Compact JWS"), "{}", e.message);
        assert!(!e.message.contains("a-wrong-key"), "{}", e.message);
    }

    /// The per-request log line names the endpoint's kind: no bucket, no
    /// object name, no query string (a signed token), no header value.
    #[test]
    fn a_source_log_line_names_no_bucket_object_or_query() {
        let get = reqwest::Method::GET;
        let line = log_line(&get, "/storage/v1/object/authenticated/secret-bucket/org%201/private-name.jpg?token=signed-abc123", &["range"], "206");
        assert_eq!(line, "[storage] import source: GET object.download headers=[apikey,authorization,range] -> 206");
        for leak in ["secret-bucket", "org%201", "private-name", "token", "signed-abc123", "?", "/object/"] {
            assert!(!line.contains(leak), "{leak} in {line}");
        }
        let post = reqwest::Method::POST;
        let line = log_line(&post, "/object/list/secret-bucket?x=1", &["content-type"], "200");
        assert_eq!(line, "[storage] import source: POST object.list headers=[apikey,authorization,content-type] -> 200");
        assert_eq!(endpoint_kind("/bucket"), "bucket.list");
        assert_eq!(endpoint_kind("/object/sign/secret-bucket/a.jpg?token=t"), "other");
    }

    /// A state file left `running` with no live run (the daemon stopped
    /// part way) reads `interrupted` with what to do, never `running`.
    #[test]
    fn a_run_nobody_is_behind_reads_interrupted() {
        let _home = crate::test_support::TempHome::new();
        let app = "left-running";
        write_state(app, &State { from: "https://ref.supabase.co".into(), status: "running".into(), started_at: 1, ..Default::default() });
        let s = shown_state(app).expect("a state");
        assert_eq!(s.status, INTERRUPTED);
        assert!(s.errors.last().is_some_and(|e| e.contains("app storage import again")), "{:?}", s.errors);
        assert_eq!(read_state(app).expect("the file").status, "running", "only the view changes");
        // A live run reads as it is.
        running().lock().unwrap().insert(app.to_string());
        assert_eq!(shown_state(app).expect("a state").status, "running");
        running().lock().unwrap().remove(app);
    }

    /// A refusal from the App's database stops the run; an object name the
    /// door refuses stays that object's failure.
    #[test]
    fn database_refusals_stop_the_run() {
        let e = database_refused("photos", "a.jpg", StorageError::access_denied("permission denied for schema storage"));
        assert!(stops_the_run(&e));
        assert!(e.message.contains("permission denied for schema storage") && e.message.contains("photos/a.jpg"), "{}", e.message);
        assert!(!stops_the_run(&database_refused("photos", "a#b", StorageError::invalid_key("a#b"))));
        assert!(!stops_the_run(&StorageError::invalid_request("photos/x: MD5 a at the source, b copied")));
    }

    #[test]
    fn a_source_never_prints_its_key() {
        let s = Source { base: "https://ref.supabase.co".into(), key: "service-role-secret".into() };
        assert!(!format!("{s:?}").contains("secret"));
    }
}
