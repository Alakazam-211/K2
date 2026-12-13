use k2_client::brand::PRODUCT_NAME;
use k2_client::update_gate;
use serde::Serialize;

const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
// 0.40.x: releases publish to the repo k2_client::brand names (release.sh
// RELEASE_REPO default). The old Alakazam-211/K2SO repo is archived — point
// the desktop "Check for updates" path here so every update channel (this,
// the Tauri auto-updater's latest.json, and the daemon's daemon-latest.json)
// reads from the same K2 repo. A brand that isn't ours has none: its
// "Check for updates" reads its own feed (LATEST_JSON_URL) instead.
const GITHUB_RELEASES_URL: Option<&str> = k2_client::brand::RELEASES_LATEST_API;
// Same endpoint as `plugins.updater.endpoints` in tauri.conf.json (the
// brand's `[package] update_feed`). GitHub 302s ours to
// release-assets.githubusercontent.com, which the webview CSP does not
// allow, so the app process fetches it. None: no feed.
const LATEST_JSON_URL: Option<&str> = k2_client::brand::APP_FEED_URL;
/// What the update commands answer in a build whose brand has no update
/// feed (`[package] update_feed = ""`, brand/k5-preview). brand/k2 has one.
const NO_UPDATE_FEED: &str = "This build doesn't update itself. Install a newer build by hand.";
/// The update check's User-Agent (the feed check and the K5 GitHub
/// fallback's manifests send the same word): `<names.short without
/// spaces>-UpdateChecker` from the brand file. "K2-UpdateChecker" in brand
/// k2, "K5-UpdateChecker" in brand k5, a partner's own name on its own feed.
fn checker_user_agent() -> String {
    format!("{}-UpdateChecker", k2_client::brand::SHORT_NAME.replace(' ', ""))
}

/// The feed this app's updates come from ("Get beta updates",
/// `k2_client::update_channel`): the `betaUpdates` setting read from the
/// daemon's settings file through `k2_client::app_settings_view` (the read
/// the updater makes for air-gap too, so it works while the daemon
/// restarts for an update), with this build's default (on in an rc build).
fn app_channel() -> k2_client::update_channel::Channel {
    k2_client::update_channel::channel(k2_client::app_settings_view::load().beta_updates, CURRENT_VERSION)
}

/// The beta feed's `latest.json` when this app reads it (beta on, and the
/// brand has the channel); None: the stable feed, exactly as before.
fn beta_app_feed_now() -> Option<String> {
    match app_channel() {
        k2_client::update_channel::Channel::Beta => k2_client::update_channel::beta_app_feed(),
        k2_client::update_channel::Channel::Stable => None,
    }
}

#[derive(Serialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub download_url: String,
    pub has_update: bool,
}

/// Whether `latest` is newer than `current`, in SemVer order: `x.y.z` and
/// release candidates `x.y.z-rc.N` (0.47.5-rc.1 < 0.47.5-rc.2 < 0.47.5), as
/// `k2_release_keys::release_order` reads them. A version that reads as
/// neither is never newer (no update is offered for it): the old reading
/// dropped "5-rc" and took 0.47.5-rc.1 for 0.47.1.
fn is_newer(current: &str, latest: &str) -> bool {
    match (k2_release_keys::release_order(current), k2_release_keys::release_order(latest)) {
        (Some(c), Some(l)) => l > c,
        _ => false,
    }
}

fn update_http_client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .user_agent(checker_user_agent())
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e: reqwest::Error| e.to_string())
}

/// `appimage` when `APPIMAGE` is set, else `arch` for an Arch/Omarchy
/// install, else `linux-package` (a deb or rpm install). `APPIMAGE` wins so
/// an AppImage launched on Arch is not offered the pacman package.
#[cfg(any(target_os = "linux", test))]
fn classify_install_kind(
    appimage_set: bool,
    arch_release_exists: bool,
    os_release: &str,
) -> &'static str {
    if appimage_set {
        return "appimage";
    }
    if arch_release_exists || os_release_is_arch(os_release) {
        return "arch";
    }
    "linux-package"
}

#[cfg(any(target_os = "linux", test))]
fn unquote(value: &str) -> &str {
    let value = value.trim();
    let bytes = value.as_bytes();
    if bytes.len() >= 2 {
        let open = bytes[0];
        let close = bytes[bytes.len() - 1];
        if (open == b'"' && close == b'"') || (open == b'\'' && close == b'\'') {
            return &value[1..value.len() - 1];
        }
    }
    value
}

#[cfg(any(target_os = "linux", test))]
fn os_release_is_arch(text: &str) -> bool {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, raw_value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key != "ID" && key != "ID_LIKE" {
            continue;
        }
        for token in unquote(raw_value).split_whitespace() {
            let token = unquote(token);
            if token == "arch" || token == "omarchy" {
                return true;
            }
        }
    }
    false
}

pub(crate) fn detect_install_kind() -> &'static str {
    // Before any Arch file: an AppImage on Arch must stay on check().
    if std::env::var_os("APPIMAGE").is_some() {
        return "appimage";
    }
    #[cfg(target_os = "linux")]
    {
        return linux_install_kind();
    }
    #[cfg(not(target_os = "linux"))]
    {
        "other"
    }
}

#[cfg(target_os = "linux")]
fn linux_install_kind() -> &'static str {
    if std::path::Path::new("/etc/arch-release").exists() {
        return "arch";
    }
    let os_release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    classify_install_kind(false, false, &os_release)
}

fn manifest_version(body: &str) -> Result<String, String> {
    let resp: serde_json::Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    match resp.get("version").and_then(|v| v.as_str()) {
        Some(version) if !version.is_empty() => Ok(version.to_string()),
        _ => Err("latest.json has no version".to_string()),
    }
}

/// Linux installs updated by their package, not the Tauri updater:
/// `latest.json` only has darwin entries, so plugin-updater `check()`
/// fails there with "None of the fallback platforms ... linux-x86_64".
fn is_package_install(kind: &str) -> bool {
    kind == "arch" || kind == "linux-package"
}

/// deb/rpm: the release page lists every package for that version. A
/// build whose releases aren't the release repo's GitHub releases (brand
/// k5 on dl.k5.dev, a brand that isn't ours) has no release page here: its
/// site.
fn linux_release_page_url(version: &str) -> String {
    if !k2_client::brand::RELEASES_ON_GITHUB {
        return k2_client::brand::PUBLIC_SITE.to_string();
    }
    let version = version.trim().trim_start_matches('v');
    k2_client::brand::release_tag_url(version)
}

fn arch_pacman_download_url(version: &str) -> String {
    let version = version.trim().trim_start_matches('v');
    let pkg = k2_client::brand::linux_package_asset("arch", version).expect("arch is a package kind");
    k2_client::brand::release_file_url(version, &pkg)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstallUpdateProbe {
    pub kind: String,
    pub version: Option<String>,
    pub has_update: bool,
    pub download_url: Option<String>,
    /// True when this install can take the in-app download, verify and
    /// pkexec install (commands::linux_pkg_update). False keeps the old
    /// "open the download" offer.
    pub can_install: bool,
}

fn non_arch_probe(kind: &str) -> InstallUpdateProbe {
    InstallUpdateProbe {
        kind: kind.to_string(),
        version: None,
        has_update: false,
        download_url: None,
        can_install: false,
    }
}

/// Kind plus a manifest body. Non-package kinds ignore the body (platforms
/// included). Arch and deb/rpm read `version` only and compare with
/// [`is_newer`]; Arch gets the pacman package, deb/rpm the release page.
fn decide_install_update(
    kind: &str,
    current: &str,
    manifest_body: &str,
) -> Result<InstallUpdateProbe, String> {
    if !is_package_install(kind) {
        return Ok(non_arch_probe(kind));
    }
    let version = manifest_version(manifest_body)?;
    if is_newer(current, &version) {
        update_gate::logged("linux package check", update_gate::check_update_version(&version))?;
        let download_url = if kind == "arch" {
            arch_pacman_download_url(&version)
        } else {
            linux_release_page_url(&version)
        };
        Ok(InstallUpdateProbe {
            kind: kind.to_string(),
            version: Some(version),
            has_update: true,
            download_url: Some(download_url),
            can_install: false,
        })
    } else {
        Ok(InstallUpdateProbe {
            kind: kind.to_string(),
            version: None,
            has_update: false,
            download_url: None,
            can_install: false,
        })
    }
}

pub(crate) fn fetch_latest_manifest() -> Result<String, String> {
    use k2_client::update_fallback as fb;
    let url = LATEST_JSON_URL.ok_or_else(|| NO_UPDATE_FEED.to_string())?;
    // Brand k5: when its own host doesn't answer, the K5 repo's GitHub copy
    // (k2_client::update_fallback); every other brand: the feed alone.
    let (body, source) = fb::fetch_with_fallback(url, fb::fallback_for, |u| fetch_text(u, false), |u| fetch_text(u, true))?;
    if source == fb::Source::GithubFallback {
        fallback_manifest_is_k5(&body)?;
    }
    if fb::ENABLED {
        log_debug!("[updater] latest.json from {}", source.label(url));
    }
    Ok(body)
}

/// One GET of a manifest. The primary: [`update_http_client`], its error
/// strings as before. The fallback: redirects only to the release repo's
/// download paths and GitHub's asset hosts, https only.
fn fetch_text(url: &str, fallback: bool) -> Result<String, k2_client::update_fallback::FetchFail> {
    fetch_manifest(url, fallback).map_err(|f| f.fail)
}

/// Why a manifest GET failed: the fallback rule's kind, and the HTTP status
/// when the host answered with one (`None`: no connection, TLS, timeout,
/// redirect refused, broken body).
#[derive(Debug)]
struct ManifestFail {
    fail: k2_client::update_fallback::FetchFail,
    status: Option<u16>,
}

/// [`fetch_text`], keeping the status: the K5 app check tells "both feeds
/// answered 404" (nothing published yet) from every other failure.
fn fetch_manifest(url: &str, fallback: bool) -> Result<String, ManifestFail> {
    use k2_client::update_fallback::FetchFail;
    let client = (if fallback { fallback_http_client() } else { update_http_client() })
        .map_err(|e| ManifestFail { fail: FetchFail::Answered(e), status: None })?;
    get_manifest(&client, url)
}

/// One GET of `url` with `client`, its body on a success status.
fn get_manifest(client: &reqwest::blocking::Client, url: &str) -> Result<String, ManifestFail> {
    use k2_client::update_fallback::FetchFail;
    let response = client.get(url).send().map_err(|e: reqwest::Error| {
        let fail = if e.is_redirect() { FetchFail::Answered(e.to_string()) } else { FetchFail::Unanswered(e.to_string()) };
        ManifestFail { fail, status: None }
    })?;
    let status = response.status().as_u16();
    let response = response
        .error_for_status()
        .map_err(|e: reqwest::Error| ManifestFail { fail: FetchFail::from_status(status, e.to_string()), status: Some(status) })?;
    response
        .text()
        .map_err(|e: reqwest::Error| ManifestFail { fail: FetchFail::Unanswered(e.to_string()), status: None })
}

/// The client for the K5 GitHub fallback's manifests.
fn fallback_http_client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .user_agent(checker_user_agent())
        .timeout(std::time::Duration::from_secs(10))
        .https_only(true)
        .redirect(fallback_redirects())
        .build()
        .map_err(|e: reqwest::Error| e.to_string())
}

/// Redirects a fallback fetch follows: the release repo's GitHub download
/// paths (its old name redirects to its new one) and GitHub's asset hosts.
fn fallback_redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 10 {
            attempt.error("too many redirects")
        } else if k2_client::update_fallback::fallback_redirect_allowed(attempt.url().as_str()) {
            attempt.follow()
        } else {
            attempt.error("redirected off the release repo's GitHub downloads")
        }
    })
}

/// A latest.json from the GitHub fallback names a K5 version (GitHub holds
/// K2's releases too; the fallback never takes one).
fn fallback_manifest_is_k5(body: &str) -> Result<(), String> {
    let version = manifest_version(body)?;
    k2_client::update_fallback::check_fallback_manifest_version(&version)
}

/// The client for the beta feed's pointer: https only, redirects only to
/// the release repo's beta tag or release files and GitHub's asset hosts.
fn beta_http_client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .user_agent(checker_user_agent())
        .timeout(std::time::Duration::from_secs(10))
        .https_only(true)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 10 {
                attempt.error("too many redirects")
            } else if k2_client::update_channel::beta_redirect_allowed(attempt.url().as_str()) {
                attempt.follow()
            } else {
                attempt.error("redirected off the beta feed's GitHub downloads")
            }
        }))
        .build()
        .map_err(|e: reqwest::Error| e.to_string())
}

/// The beta feed's `latest.json` at `url` (one of its pointers only).
/// `Ok(None)`: the feed answered 404, nothing is on it yet (no update).
/// Every other failure is the error line. No fallback.
fn fetch_beta_manifest(url: &str) -> Result<Option<String>, String> {
    let client = beta_http_client()?;
    beta_manifest_answer(url, |u| get_manifest(&client, u).map_err(|f| (f.status, f.fail.message().to_string())))
}

/// [`fetch_beta_manifest`] with the GET passed in (tests): its error is
/// `(HTTP status, line)`.
fn beta_manifest_answer(
    url: &str,
    get: impl FnOnce(&str) -> Result<String, (Option<u16>, String)>,
) -> Result<Option<String>, String> {
    if !k2_client::update_channel::is_beta_feed_url(url) {
        return Err(format!("refusing the beta feed {url}: not the release repo's {} tag", k2_client::update_channel::BETA_FEED_TAG));
    }
    match get(url) {
        Ok(body) => Ok(Some(body)),
        Err((Some(404), _)) => {
            log_debug!("[updater] the beta feed {url} has nothing on it yet (404): no update");
            Ok(None)
        }
        Err((_, line)) => Err(format!("the beta feed {url}: {line}")),
    }
}

/// The plugin's `check()` against the beta feed's `latest.json` (`url`).
/// The pointer is read first with this app's GitHub rule (and must name a
/// K5 version); then the plugin reads the same address, and what it found
/// must name a K5 version too. Everything after is the stable path's: the
/// offer's gate, the K2 update keys' signature on the downloaded bytes,
/// the bundle id. Nothing on the feed yet (404) is no update.
async fn check_via_beta(app: &tauri::AppHandle, url: String) -> Result<Option<tauri_plugin_updater::Update>, String> {
    use tauri_plugin_updater::UpdaterExt as _;
    let u2 = url.clone();
    let Some(body) = tokio::task::spawn_blocking(move || fetch_beta_manifest(&u2)).await.map_err(|e| e.to_string())?? else {
        return Ok(None);
    };
    let version = manifest_version(&body)?;
    k2_client::update_channel::check_beta_manifest_version(&version)?;
    let endpoint: url::Url = url.parse().map_err(|e: url::ParseError| format!("the beta feed {url}: {e}"))?;
    let found = app
        .updater_builder()
        .endpoints(vec![endpoint])
        .and_then(|b| b.build())
        .map_err(|e| format!("the beta feed {url}: {e}"))?
        .check()
        .await
        .map_err(|e| format!("the beta feed {url}: {e}"))?;
    if let Some(u) = &found {
        k2_client::update_channel::check_beta_manifest_version(&u.version)?;
    }
    log_debug!("[updater] app update check answered by the beta feed ({version})");
    Ok(found)
}

#[tauri::command]
pub async fn check_for_update() -> Result<UpdateInfo, String> {
    // A build whose brand has no update feed (brand/k5-preview) never
    // looks for updates: a newer one is built and handed over by hand.
    if !k2_client::brand::package::AUTO_UPDATE {
        return Err(NO_UPDATE_FEED.to_string());
    }
    if k2_client::airgap::enabled_for_client() {
        return Err(k2_client::airgap::TEACHING.to_string());
    }
    // Run the blocking HTTP call on a background thread to avoid freezing the UI
    tokio::task::spawn_blocking(|| {
        if k2_client::airgap::enabled_for_client() {
            return Err(k2_client::airgap::TEACHING.to_string());
        }
        // A brand that isn't ours: its own feed's version, and its site to
        // download from. Never the release repo.
        let Some(releases_url) = GITHUB_RELEASES_URL else {
            // Beta updates on: the beta feed's version, and its release
            // page (a test release is only on GitHub).
            if let Some(beta) = beta_app_feed_now() {
                let Some(body) = fetch_beta_manifest(&beta)? else {
                    return update_info(CURRENT_VERSION, CURRENT_VERSION, String::new());
                };
                let latest = manifest_version(&body)?;
                k2_client::update_channel::check_beta_manifest_version(&latest)?;
                let tag = latest.trim_start_matches('v').to_string();
                return update_info(CURRENT_VERSION, &tag, k2_client::brand::release_tag_url(&tag));
            }
            let latest = manifest_version(&fetch_latest_manifest()?)?;
            let tag = latest.trim_start_matches('v').to_string();
            return update_info(CURRENT_VERSION, &tag, k2_client::brand::PUBLIC_SITE.to_string());
        };
        let client = update_http_client()?;

        let body = client
            .get(releases_url)
            .send()
            .map_err(|e: reqwest::Error| e.to_string())?
            .text()
            .map_err(|e: reqwest::Error| e.to_string())?;

        let resp: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;

        let tag = resp["tag_name"]
            .as_str()
            .unwrap_or("")
            .trim_start_matches('v');

        let mut download_url = String::new();
        if let Some(assets) = resp["assets"].as_array() {
            for asset in assets {
                let name: &str = asset["name"].as_str().unwrap_or("");
                if is_platform_installer(name) {
                    download_url = asset["browser_download_url"]
                        .as_str()
                        .unwrap_or("")
                        .to_string();
                    break;
                }
            }
        }

        update_info(CURRENT_VERSION, tag, download_url)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// What "Check for updates" answers for the newest release `latest`: a
/// newer one of another product (0.47.0 is K5) is refused with the
/// update gate's line, never offered.
fn update_info(current: &str, latest: &str, download_url: String) -> Result<UpdateInfo, String> {
    let has_update = is_newer(current, latest);
    if has_update {
        update_gate::logged("check", update_gate::check_update_version(latest))?;
    }
    Ok(UpdateInfo {
        current_version: current.to_string(),
        latest_version: latest.to_string(),
        download_url,
        has_update,
    })
}

/// The release asset a person on this OS downloads by hand: the `.dmg` on
/// macOS (and, as before, elsewhere), the NSIS `*-setup.exe` on Windows.
fn is_platform_installer(name: &str) -> bool {
    if cfg!(windows) {
        name.ends_with("-setup.exe")
    } else {
        name.ends_with(".dmg")
    }
}

#[tauri::command]
pub fn get_current_version() -> String {
    CURRENT_VERSION.to_string()
}

/// Install kind, and on Arch the updater manifest version.
///
/// The webview cannot see `APPIMAGE` or `/etc/os-release`, and it cannot
/// follow the `latest.json` redirect. Arch and deb/rpm skip plugin-updater
/// `check()` (that manifest has no `linux-x86_64`). Only `version` is read.
#[tauri::command]
pub async fn probe_install_update() -> Result<InstallUpdateProbe, String> {
    let kind = detect_install_kind();
    if !is_package_install(kind) {
        return Ok(non_arch_probe(kind));
    }
    let body = tokio::task::spawn_blocking(fetch_latest_manifest)
        .await
        .map_err(|e| e.to_string())??;
    let mut probe = decide_install_update(kind, CURRENT_VERSION, &body)?;
    probe.can_install = probe.has_update && super::linux_pkg_update::this_install().is_ok();
    Ok(probe)
}

// ── Desktop app update, verified with the K2 update keys (SS4) ───────
//
// prd-security-sweep-0464-v1 SS4 (option C): the Tauri plugin verifies a
// download with ONE key, the `signature` field, which carries the retired
// key U1 for installs older than 0.46.6. This app instead trusts only
// `k2_release_keys::UPDATER_KEYS` (U2 + the offline backup U3) and reads
// `k2_signatures` from latest.json. The plugin still finds the update
// (`check()`, which verifies nothing) and installs the bytes (`install()`,
// which verifies nothing either); the download and the verify are ours.
// The webview no longer calls the plugin (no `updater:default`).

/// What the renderer shows for an available update.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct AppUpdateAvailable {
    pub version: String,
    pub notes: Option<String>,
}

/// Progress events while downloading (`app-update-progress`).
#[derive(Debug, Clone, Serialize)]
struct AppUpdateProgress {
    downloaded: u64,
    total: Option<u64>,
}

struct StagedAppUpdate {
    update: tauri_plugin_updater::Update,
    /// Set once downloaded AND verified.
    verified_bytes: Option<Vec<u8>>,
    /// Found on the beta feed: its files are the release repo's GitHub
    /// release files, downloaded with the GitHub rule (no fallback).
    beta: bool,
}

fn staged_app_update() -> &'static std::sync::Mutex<Option<StagedAppUpdate>> {
    static S: std::sync::OnceLock<std::sync::Mutex<Option<StagedAppUpdate>>> = std::sync::OnceLock::new();
    S.get_or_init(|| std::sync::Mutex::new(None))
}

/// Refuse before a 100 MB download when the entry has no K2 signature
/// from a key this build trusts (the full check runs on the bytes).
fn app_update_has_trusted_signature(raw_json: &serde_json::Value, download_url: &str) -> Result<(), String> {
    let entry = raw_json
        .get("platforms")
        .and_then(|p| p.as_object())
        .and_then(|p| p.values().find(|e| e.get("url").and_then(|u| u.as_str()) == Some(download_url)))
        .ok_or_else(|| format!("latest.json lists no platform with url {download_url}"))?;
    let sigs = entry.get("k2_signatures").and_then(|s| s.as_object()).ok_or_else(|| {
        format!(
            "this update has no {p} signature (k2_signatures): releases before {} are signed with the retired key only; download {p} from the website instead",
            k2_release_keys::FIRST_U2_SIGNED_VERSION,
            p = PRODUCT_NAME,
        )
    })?;
    if k2_release_keys::UPDATER_KEYS.iter().any(|k| sigs.contains_key(k.key_id)) {
        Ok(())
    } else {
        Err(format!("this update isn't signed by a key this version of {PRODUCT_NAME} trusts"))
    }
}

// The hosts an app update may be downloaded from are the brand's update
// feed's and downloads' hosts (k2_client::brand::app_update_hosts; brand
// k2: GitHub releases and the CDN it redirects to). Anything else,
// including a redirect elsewhere, is refused before any byte is read.

/// The largest app update K2 downloads (today's bundles are ~100-200 MB).
const APP_UPDATE_MAX_BYTES: u64 = 768 * 1024 * 1024;

fn app_update_url_allowed(url: &reqwest::Url) -> bool {
    k2_client::brand::app_update_url_allowed(url.as_str())
}

/// Download the update at `url` (the manifest's). Brand k5: when its own
/// host doesn't answer, the same file from the K5 repo's GitHub releases
/// (k2_client::update_fallback); the bytes then get exactly the checks the
/// primary's would ([`app_update_download`], against the manifest's URL).
fn download_app_update(app: &tauri::AppHandle, url: &str) -> Result<Vec<u8>, String> {
    use k2_client::update_fallback as fb;
    let (bytes, source) =
        fb::fetch_with_fallback(url, fb::fallback_for, |u| download_from(app, u, false), |u| download_from(app, u, true))?;
    if fb::ENABLED {
        log_debug!("[updater] app update downloaded from {}", source.label(url));
    }
    Ok(bytes)
}

/// One download. The primary: only from the brand's update hosts. The
/// fallback: only the release repo's GitHub download paths, and redirects
/// only to those and GitHub's asset hosts. Error strings as before.
fn download_from(app: &tauri::AppHandle, url: &str, fallback: bool) -> Result<Vec<u8>, k2_client::update_fallback::FetchFail> {
    use k2_client::update_fallback::{is_fallback_url, FetchFail};
    use std::io::Read as _;
    use tauri::Emitter;
    let parsed = reqwest::Url::parse(url).map_err(|e| FetchFail::Answered(format!("bad update URL {url}: {e}")))?;
    let allowed = if fallback { is_fallback_url(url) } else { app_update_url_allowed(&parsed) };
    if !allowed {
        return Err(FetchFail::Answered(format!("refusing to download an update from {url}: not a {PRODUCT_NAME} release host")));
    }
    let redirect = if fallback {
        fallback_redirects()
    } else {
        reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 10 {
                attempt.error("too many redirects")
            } else if app_update_url_allowed(attempt.url()) {
                attempt.follow()
            } else {
                attempt.error(format!("redirected off the {PRODUCT_NAME} release hosts"))
            }
        })
    };
    let client = reqwest::blocking::Client::builder()
        .user_agent("K2-Updater")
        .connect_timeout(std::time::Duration::from_secs(20))
        .timeout(std::time::Duration::from_secs(30 * 60))
        .redirect(redirect)
        .build()
        .map_err(|e| FetchFail::Answered(e.to_string()))?;
    let resp = client.get(parsed).send().map_err(|e| {
        let line = format!("download {url}: {e}");
        if e.is_redirect() {
            FetchFail::Answered(line)
        } else {
            FetchFail::Unanswered(line)
        }
    })?;
    let status = resp.status().as_u16();
    let mut resp = resp
        .error_for_status()
        .map_err(|e| FetchFail::from_status(status, format!("download {url}: {e}")))?;
    let total = resp.content_length();
    if total.is_some_and(|t| t > APP_UPDATE_MAX_BYTES) {
        return Err(FetchFail::Answered(format!(
            "refusing a {} byte update (the cap is {APP_UPDATE_MAX_BYTES})",
            total.unwrap_or(0)
        )));
    }
    let mut out = Vec::with_capacity(total.unwrap_or(0) as usize);
    let mut chunk = vec![0u8; 256 * 1024];
    let mut last_emit = 0u64;
    loop {
        let n = resp.read(&mut chunk).map_err(|e| FetchFail::Unanswered(format!("download {url}: {e}")))?;
        if n == 0 {
            break;
        }
        if out.len() as u64 + n as u64 > APP_UPDATE_MAX_BYTES {
            return Err(FetchFail::Answered(format!("refusing the update: larger than the {APP_UPDATE_MAX_BYTES} byte cap")));
        }
        out.extend_from_slice(&chunk[..n]);
        let done = out.len() as u64;
        if done - last_emit >= 1024 * 1024 {
            last_emit = done;
            let _ = app.emit("app-update-progress", AppUpdateProgress { downloaded: done, total });
        }
    }
    let _ = app.emit("app-update-progress", AppUpdateProgress { downloaded: out.len() as u64, total });
    Ok(out)
}

/// What the app offers for an update the plugin found: never an update of
/// another product (0.47.0 is K5, reached through Upgrade to K5, not as
/// an update); its line is logged and shown instead.
fn app_update_offer(version: &str, notes: Option<String>) -> Result<AppUpdateAvailable, String> {
    update_gate::logged("app update", update_gate::check_update_version(version))?;
    Ok(AppUpdateAvailable { version: version.to_string(), notes })
}

/// The bundle id of the app in a macOS update (`<name>.app.tar.gz`): the
/// top-level app's `Contents/Info.plist`. An archive with no such app, or
/// more than one, is refused.
fn bundle_id_of_app_tarball(bytes: &[u8]) -> Result<String, String> {
    use std::io::Read as _;
    let bad = |e: std::io::Error| format!("the update isn't a readable app archive: {e}");
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(bytes));
    let mut found: Option<String> = None;
    for entry in archive.entries().map_err(bad)? {
        let entry = entry.map_err(bad)?;
        let path = entry.path().map_err(bad)?.into_owned();
        let parts: Vec<String> = path
            .components()
            .filter_map(|c| match c {
                std::path::Component::Normal(p) => Some(p.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect();
        let is_plist = parts.len() == 3 && parts[0].ends_with(".app") && parts[1] == "Contents" && parts[2] == "Info.plist";
        if !is_plist {
            continue;
        }
        if found.is_some() {
            return Err("the update holds more than one app".into());
        }
        let mut text = String::new();
        entry.take(1 << 20).read_to_string(&mut text).map_err(bad)?;
        found = Some(
            update_gate::bundle_id_from_info_plist(&text)
                .ok_or_else(|| format!("the update's {} names no bundle id", path.display()))?,
        );
    }
    found.ok_or_else(|| "the update holds no app (no <name>.app/Contents/Info.plist)".into())
}

/// The downloaded update is this product: a macOS app archive's bundle id
/// must be this brand's. Other updates (the Windows installer) carry no id
/// this app can read; they are held to the version gate alone.
fn check_downloaded_product(url: &str, bytes: &[u8]) -> Result<(), String> {
    if !k2_release_keys::url_asset_name(url).is_some_and(|n| n.ends_with(".app.tar.gz")) {
        return Ok(());
    }
    update_gate::check_bundle_id(&bundle_id_of_app_tarball(bytes)?)
}

/// The plugin's `check()` failed without an answer from the feed: no
/// connection, a timeout, or a status that isn't success (the plugin then
/// says it found no release). A feed that answered with something that
/// doesn't parse is an answer, never a reason to try the fallback.
fn plugin_check_unanswered(e: &tauri_plugin_updater::Error) -> bool {
    match e {
        tauri_plugin_updater::Error::Reqwest(r) => !r.is_decode() && !r.is_redirect(),
        tauri_plugin_updater::Error::Network(_) | tauri_plugin_updater::Error::ReleaseNotFound => true,
        _ => false,
    }
}

/// What the K5 app feeds hold, read after the plugin's check of the app
/// feed found nothing ([`read_fallback_feed`]).
#[derive(Debug)]
enum FallbackFeed {
    /// The GitHub fallback has a latest.json, naming K5 `version`.
    Manifest { version: String },
    /// No update has been published yet: the app feed and the GitHub
    /// fallback both answered HTTP 404. K5's feed (the dl.k5.dev pointers
    /// and the `k5-feed` tag) goes up only once K2's successor note is live
    /// (scripts/k5-feed.sh "Release order"), so before the rollout both are
    /// 404 by design. Any other failure on either feed stays an error.
    NotPublished,
}

/// The fallback's manifest at `fb`, or [`FallbackFeed::NotPublished`] when
/// it answers 404 and so does the app feed (`primary`, asked only then;
/// `None`: its status isn't wanted, the plugin's failure wasn't a status).
/// Every other failure is the error line, as before: DNS, TLS, timeouts,
/// 5xx, a 200 that isn't a K5 manifest, a 404 on one feed with anything
/// else on the other.
fn read_fallback_feed(
    primary_error: &str,
    fb: &str,
    fetch_fallback: impl FnOnce(&str) -> Result<String, ManifestFail>,
    primary: impl FnOnce() -> Option<Result<String, ManifestFail>>,
) -> Result<FallbackFeed, String> {
    let both = |e: &str| format!("{primary_error}; the github fallback {fb} failed too: {e}");
    let f = match fetch_fallback(fb) {
        Ok(body) => {
            let version = manifest_version(&body)?;
            k2_client::update_fallback::check_fallback_manifest_version(&version)?;
            return Ok(FallbackFeed::Manifest { version });
        }
        Err(f) => f,
    };
    if f.status == Some(404) && matches!(primary(), Some(Err(ManifestFail { status: Some(404), .. }))) {
        return Ok(FallbackFeed::NotPublished);
    }
    Err(both(f.fail.message()))
}

/// The plugin's `check()` against the K5 repo's GitHub copy of latest.json
/// (`fb`). The plugin's own client can't take this app's redirect rule, so
/// the copy is read here first with it (and must name a K5 version), then
/// the plugin reads the same address; what it found must name a K5 version
/// too. Everything after is the primary's path (the offer's gate, the
/// signature on the downloaded bytes).
///
/// `primary_not_found`: the plugin's check of the app feed ended in
/// `ReleaseNotFound` (some non-success status; the plugin doesn't say
/// which). When the fallback then answers 404 too, the app feed is asked
/// once more for its status: 404 on both is [`FallbackFeed::NotPublished`],
/// and the check answers no update (`Ok(None)`).
async fn check_via_fallback(
    app: &tauri::AppHandle,
    primary_error: &str,
    primary_not_found: bool,
    fb: String,
) -> Result<Option<tauri_plugin_updater::Update>, String> {
    use tauri_plugin_updater::UpdaterExt as _;
    log_debug!("[updater] the app feed didn't answer ({primary_error}); trying the github fallback {fb}");
    let both = |e: String| format!("{primary_error}; the github fallback {fb} failed too: {e}");
    if !k2_client::update_fallback::is_fallback_url(&fb) {
        return Err(both("not one of the release repo's download paths".into()));
    }
    let primary = LATEST_JSON_URL.ok_or_else(|| NO_UPDATE_FEED.to_string())?;
    let (line, fb2) = (primary_error.to_string(), fb.clone());
    let feed = tokio::task::spawn_blocking(move || {
        read_fallback_feed(&line, &fb2, |u| fetch_manifest(u, true), || primary_not_found.then(|| fetch_manifest(primary, false)))
    })
    .await
    .map_err(|e| e.to_string())??;
    match feed {
        FallbackFeed::NotPublished => {
            log_debug!("[updater] no update published yet: the app feed and the github fallback {fb} both answered 404");
            return Ok(None);
        }
        FallbackFeed::Manifest { version } => log_debug!("[updater] the github fallback's latest.json names {version}"),
    }
    let endpoint: url::Url = fb.parse().map_err(|e: url::ParseError| both(e.to_string()))?;
    let found = app
        .updater_builder()
        .endpoints(vec![endpoint])
        .and_then(|b| b.build())
        .map_err(|e| both(e.to_string()))?
        .check()
        .await
        .map_err(|e| both(e.to_string()))?;
    if let Some(u) = &found {
        k2_client::update_fallback::check_fallback_manifest_version(&u.version)?;
    }
    log_debug!("[updater] app update check answered by the github fallback");
    Ok(found)
}

/// Is there a newer K2? (The plugin's `check()`; nothing is verified yet.)
#[tauri::command]
pub async fn app_update_check(app: tauri::AppHandle) -> Result<Option<AppUpdateAvailable>, String> {
    use tauri_plugin_updater::UpdaterExt as _;
    if !k2_client::brand::package::AUTO_UPDATE {
        return Err(NO_UPDATE_FEED.to_string());
    }
    if k2_client::airgap::enabled_for_client() {
        return Err(k2_client::airgap::TEACHING.to_string());
    }
    // Beta updates on (brand k5): the beta feed only, never the stable one
    // or its fallback. Off: exactly as before.
    let beta = beta_app_feed_now();
    let checked = match &beta {
        Some(url) => Ok(check_via_beta(&app, url.clone()).await?),
        None => app.updater().map_err(|e| e.to_string())?.check().await,
    };
    let found = match checked {
        Ok(found) => found,
        Err(e) => {
            // Brand k5: its own host didn't answer; the K5 repo's GitHub
            // copy. Every other brand (and any answer): the error, as before.
            let line = e.to_string();
            let fb = if plugin_check_unanswered(&e) { LATEST_JSON_URL.and_then(k2_client::update_fallback::fallback_for) } else { None };
            let not_found = matches!(e, tauri_plugin_updater::Error::ReleaseNotFound);
            drop(e);
            match fb {
                Some(fb) => check_via_fallback(&app, &line, not_found, fb).await?,
                None => return Err(line),
            }
        }
    };
    let mut slot = staged_app_update().lock().map_err(|_| "update state poisoned".to_string())?;
    Ok(match found {
        Some(update) => {
            let info = match app_update_offer(&update.version, update.body.clone()) {
                Ok(info) => info,
                Err(line) => {
                    *slot = None;
                    return Err(line);
                }
            };
            *slot = Some(StagedAppUpdate { update, verified_bytes: None, beta: beta.is_some() });
            Some(info)
        }
        None => {
            *slot = None;
            None
        }
    })
}

/// Download the update found by [`app_update_check`] and verify it with
/// the K2 update keys (`k2_signatures`: the URL's file name and the
/// announced version must both be in the signed comment). Returns the key
/// id that signed it. Nothing unverified is ever kept.
#[tauri::command]
pub async fn app_update_download(app: tauri::AppHandle) -> Result<String, String> {
    let (update, beta) = staged_app_update()
        .lock()
        .map_err(|_| "update state poisoned".to_string())?
        .as_ref()
        .map(|s| (s.update.clone(), s.beta))
        .ok_or("no update to download (check for updates first)")?;
    let url = update.download_url.to_string();
    let raw = update.raw_json.clone();
    let version = update.version.clone();
    app_update_offer(&version, None)?;
    app_update_has_trusted_signature(&raw, &url)?;
    let app2 = app.clone();
    let url2 = url.clone();
    let bytes = tokio::task::spawn_blocking(move || {
        if beta {
            // A beta update's files are the release repo's GitHub release
            // files: the GitHub rule, one try (the checks below are the same).
            download_from(&app2, &url2, true).map_err(|f| f.message().to_string())
        } else {
            download_app_update(&app2, &url2)
        }
    })
    .await
    .map_err(|e| e.to_string())??;
    let v = k2_release_keys::verify_app_update(&raw, &url, &version, &bytes)
        .map_err(|e| format!("{PRODUCT_NAME} refused this update: {e}"))?;
    // The signature covers these bytes; now the app inside them must be
    // this product's (macOS: its bundle id).
    let url3 = url.clone();
    let (bytes, product) = tokio::task::spawn_blocking(move || {
        let r = check_downloaded_product(&url3, &bytes);
        (bytes, r)
    })
    .await
    .map_err(|e| e.to_string())?;
    update_gate::logged("app download", product)?;
    let mut slot = staged_app_update().lock().map_err(|_| "update state poisoned".to_string())?;
    match slot.as_mut() {
        Some(s) if s.update.version == version && s.update.download_url.as_str() == url => s.verified_bytes = Some(bytes),
        _ => return Err("the update changed while downloading; check again".into()),
    }
    Ok(v.key_id)
}

/// Install the downloaded, verified update (the plugin's `install()`).
#[tauri::command]
pub async fn app_update_install() -> Result<(), String> {
    let staged = staged_app_update().lock().map_err(|_| "update state poisoned".to_string())?.take();
    let Some(staged) = staged else {
        // The renderer already stopped the bundled daemon (Windows) before
        // calling this; nothing will install, so bring it back.
        let _ = tokio::task::spawn_blocking(crate::restart_daemon_after_failed_update).await;
        return Err("no update to install (download it first)".into());
    };
    let Some(bytes) = staged.verified_bytes else {
        let _ = tokio::task::spawn_blocking(crate::restart_daemon_after_failed_update).await;
        return Err("the update isn't downloaded and verified yet".into());
    };
    match staged.update.install(&bytes) {
        Ok(()) => Ok(()),
        Err(e) => {
            // The renderer stopped the bundled daemon for the installer
            // (Windows file lock); nothing was installed, so bring it back.
            let _ = tokio::task::spawn_blocking(crate::restart_daemon_after_failed_update).await;
            Err(e.to_string())
        }
    }
}

// ── The successor signal (K5 ships as a new app) ─────────────────────
//
// K5 is a NEW app (a new bundle id, a separate
// download), not an in-place update of K2. latest.json may carry a signed
// `successor` block (k2_release_keys::successor). This app reads it from
// its own feed (it is about THIS computer's app, whichever server the
// window talks to), checks it with the update keys, and tells the renderer
// when it is offered here. It never downloads or installs anything: the
// K2 update offer, if any, stays as it is (the move is never forced), and
// the download is the bridge's (K2 Onboarding), which checks the
// platform signature (`verify_successor_download`) before opening it.

/// What the renderer shows for an offered successor. No free text: the
/// words live in the renderer and name `name`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppSuccessor {
    pub name: String,
    pub version: String,
    pub why_url: String,
    pub bundle_id: String,
    /// This build's target (the `platforms` key that offered it).
    pub target: String,
}

/// The offered successor in a latest.json body, if any: signed by one of
/// `keys`, every URL https on the allow-list, a `platforms` entry for
/// `target`, past `notBefore`, `running` at or above `minFrom`. A refused
/// block is logged and shows nothing.
fn decide_successor(
    keys: &[k2_release_keys::TrustedKey],
    body: &str,
    running: &str,
    target: &str,
    now: i64,
) -> Option<AppSuccessor> {
    let raw: serde_json::Value = serde_json::from_str(body).ok()?;
    match k2_release_keys::check_successor_with(keys, &raw, k2_release_keys::SUCCESSOR_URL_ALLOW) {
        k2_release_keys::SuccessorCheck::Absent => None,
        k2_release_keys::SuccessorCheck::Refused(why) => {
            log_debug!("[updater] REFUSED latest.json's successor block (nothing is shown): {why}");
            None
        }
        k2_release_keys::SuccessorCheck::Verified(s) => {
            let offer = s.offer(target, running, now);
            if !offer.offered() {
                log_debug!("[updater] successor {} {} not offered here: {}", s.name, s.version, offer.code());
                return None;
            }
            Some(AppSuccessor {
                name: s.name,
                version: s.version,
                why_url: s.why_url,
                bundle_id: s.bundle_id,
                target: target.to_string(),
            })
        }
    }
}

/// Is a new app that replaces this one offered here? (latest.json's
/// signed `successor` block.) Downloads nothing but the manifest.
#[tauri::command]
pub async fn app_successor_check() -> Result<Option<AppSuccessor>, String> {
    if k2_client::airgap::enabled_for_client() {
        return Ok(None);
    }
    let body = tokio::task::spawn_blocking(fetch_latest_manifest).await.map_err(|e| e.to_string())??;
    Ok(decide_successor(
        k2_release_keys::UPDATER_KEYS,
        &body,
        CURRENT_VERSION,
        &k2_release_keys::this_target(),
        chrono::Utc::now().timestamp(),
    ))
}

/// Broadcast an event from one window to all windows (used for tab sync etc.)
#[tauri::command]
pub fn broadcast_sync(
    app: tauri::AppHandle,
    channel: String,
    payload: serde_json::Value,
) -> Result<(), String> {
    use tauri::Emitter;
    app.emit(&channel, payload).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The update check names the brand: brand k2 keeps "K2-UpdateChecker",
    /// brand k5 says K5, a partner its own short name (no spaces).
    #[test]
    fn the_update_check_user_agent_names_the_brand() {
        let ua = checker_user_agent();
        assert_eq!(ua, format!("{}-UpdateChecker", k2_client::brand::SHORT_NAME.replace(' ', "")));
        assert!(!ua.contains(' '), "{ua}");
        match k2_client::brand::BRAND_ID {
            "k2" => assert_eq!(ua, "K2-UpdateChecker"),
            "k5" => assert_eq!(ua, "K5-UpdateChecker"),
            _ => assert!(!ua.starts_with("K2-") && !ua.starts_with("K5-"), "{ua}"),
        }
        reqwest::header::HeaderValue::from_str(&ua).expect("a valid header value");
    }

    /// The fallback: the plugin's check falls back only when the feed gave no
    /// answer; a feed that answered with something unreadable is an answer.
    #[test]
    fn h7_the_app_check_falls_back_only_when_the_feed_did_not_answer() {
        use tauri_plugin_updater::Error as E;
        assert!(plugin_check_unanswered(&E::ReleaseNotFound), "a non-success status: no release found");
        assert!(plugin_check_unanswered(&E::Network("connection refused".into())));
        let bad_json = serde_json::from_str::<u8>("not json").expect_err("not json");
        assert!(!plugin_check_unanswered(&E::Serialization(bad_json)), "an unreadable answer is an answer");
        assert!(!plugin_check_unanswered(&E::EmptyEndpoints));
    }

    /// The fallback: a latest.json from the GitHub fallback naming one of K2's
    /// releases is refused, whatever else it says.
    #[test]
    fn h7_a_fallback_manifest_naming_a_k2_release_is_refused() {
        let k2 = r#"{"version":"0.46.20","platforms":{"darwin-aarch64":{"url":"https://github.com/Alakazam-211/K2/releases/download/v0.46.20/K2.app.tar.gz","signature":"x"}}}"#;
        let e = fallback_manifest_is_k5(k2).expect_err("a K2 release");
        assert!(e.contains("0.46.20") && e.contains("K2 release"), "{e}");
        assert!(fallback_manifest_is_k5(r#"{"version":"0.47.1"}"#).is_ok());
        assert!(fallback_manifest_is_k5(r#"{"platforms":{}}"#).is_err(), "no version");
        assert!(fallback_manifest_is_k5("not json").is_err());
    }

    /// A local HTTP server for the feed tests: each path answers its
    /// `(status, body)`; any other path is a 404. Runs until the test ends.
    fn feed_server(routes: &[(&str, u16, &str)]) -> String {
        use std::io::{BufRead as _, BufReader, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a local port");
        let base = format!("http://{}", listener.local_addr().expect("local addr"));
        let routes: Vec<(String, u16, String)> = routes.iter().map(|(p, c, b)| (p.to_string(), *c, b.to_string())).collect();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.expect("accept");
                let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
                let mut first = String::new();
                reader.read_line(&mut first).expect("request line");
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).expect("header line");
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                }
                let path = first.split_whitespace().nth(1).expect("request path").to_string();
                let (code, body) = routes
                    .iter()
                    .find(|(p, _, _)| *p == path)
                    .map(|(_, c, b)| (*c, b.clone()))
                    .unwrap_or((404, "Not Found".to_string()));
                let reply = format!("HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                stream.write_all(reply.as_bytes()).expect("write reply");
            }
        });
        base
    }

    /// The K5 app check after the plugin found no release on the app feed,
    /// against `base` (the app feed at /latest.json, the fallback at
    /// /k5-feed/latest.json). `release_not_found`: the plugin's failure was
    /// a status (its `ReleaseNotFound`).
    fn read_feeds(base: &str, release_not_found: bool) -> Result<FallbackFeed, String> {
        let client = update_http_client().expect("http client");
        let primary = format!("{base}/latest.json");
        let fb = format!("{base}/k5-feed/latest.json");
        read_fallback_feed(
            "Could not fetch a valid release JSON from the remote",
            &fb,
            |u| get_manifest(&client, u),
            || release_not_found.then(|| get_manifest(&client, &primary)),
        )
    }

    const NEWER: &str = r#"{"version":"99.0.0","notes":"n","platforms":{"darwin-aarch64":{"url":"https://dl.k5.dev/k5/releases/download/v99.0.0/K5.app.tar.gz","signature":"x"}}}"#;

    /// Before K5's rollout both feeds are 404 by design (scripts/k5-feed.sh
    /// "Release order"): no update has been published, never an error.
    #[test]
    fn k5_both_feeds_404_is_no_update_published() {
        let base = feed_server(&[]);
        let got = read_feeds(&base, true).expect("both 404 is no update, not an error");
        assert!(matches!(got, FallbackFeed::NotPublished), "{got:?}");
    }

    /// A 404 on one feed and anything else on the other stays an error.
    #[test]
    fn k5_a_404_with_a_500_on_the_other_feed_is_an_error() {
        let base = feed_server(&[("/k5-feed/latest.json", 500, "boom")]);
        let e = read_feeds(&base, true).expect_err("a 500 on the fallback");
        assert!(e.contains("Could not fetch a valid release JSON") && e.contains("500"), "{e}");
        let base = feed_server(&[("/latest.json", 500, "boom")]);
        let e = read_feeds(&base, true).expect_err("a 500 on the app feed, a 404 on the fallback");
        assert!(e.contains("404"), "{e}");
        let base = feed_server(&[("/latest.json", 403, "no")]);
        read_feeds(&base, true).expect_err("a 403 on the app feed is no 404");
    }

    /// The plugin's failure wasn't a status (DNS, TLS, timeout): the app feed
    /// isn't asked again, and a 404 on the fallback is an error.
    #[test]
    fn k5_an_app_feed_that_never_answered_with_a_fallback_404_is_an_error() {
        let base = feed_server(&[]);
        let e = read_feeds(&base, false).expect_err("the app feed gave no status");
        assert!(e.contains("404"), "{e}");
    }

    /// No connection to the fallback at all: an error, whatever the app feed says.
    #[test]
    fn k5_a_fallback_that_refuses_the_connection_is_an_error() {
        let closed = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}", closed.local_addr().expect("addr"));
        drop(closed);
        let e = read_feeds(&base, true).expect_err("connection refused");
        assert!(e.contains("the github fallback"), "{e}");
    }

    /// The app feed 404 and the fallback with a newer K5 manifest: an update.
    #[test]
    fn k5_a_404_with_a_newer_fallback_manifest_is_an_update() {
        let base = feed_server(&[("/k5-feed/latest.json", 200, NEWER)]);
        match read_feeds(&base, true).expect("the fallback's manifest") {
            FallbackFeed::Manifest { version } => {
                assert_eq!(version, "99.0.0");
                assert!(is_newer(CURRENT_VERSION, &version), "{version} is newer than {CURRENT_VERSION}");
            }
            other => panic!("expected the fallback's manifest, got {other:?}"),
        }
    }

    /// A 200 whose body isn't a K5 manifest is an error, never "no update".
    #[test]
    fn k5_a_fallback_answering_invalid_json_is_an_error() {
        let base = feed_server(&[("/k5-feed/latest.json", 200, "<html>not json</html>")]);
        let asked = std::cell::Cell::new(false);
        let client = update_http_client().expect("http client");
        let fb = format!("{base}/k5-feed/latest.json");
        let got = read_fallback_feed("primary", &fb, |u| get_manifest(&client, u), || {
            asked.set(true);
            None
        });
        assert!(got.is_err(), "{got:?}");
        assert!(!asked.get(), "a fallback that answered 200 never sends the check back to the app feed");
        let base = feed_server(&[("/k5-feed/latest.json", 200, r#"{"version":"0.46.20"}"#)]);
        let e = read_feeds(&base, true).expect_err("a K2 release on the fallback");
        assert!(e.contains("K2 release"), "{e}");
    }

    /// The fallback: only brand k5 has a fallback for its app feed; every other
    /// brand's feed is read alone, as before.
    /// The beta feed's pointer: only the release repo's beta tag is read; a
    /// 404 is "nothing on it yet" (no update, no error); any other failure
    /// is the error line naming the feed.
    #[test]
    fn the_beta_feed_answer() {
        let feed = k2_client::update_channel::beta_feed_url_in(k2_client::brand::RELEASE_REPO, "latest.json");
        let got = beta_manifest_answer(&feed, |_| Ok(r#"{"version":"0.47.6-rc.1"}"#.to_string())).expect("read");
        assert_eq!(got.as_deref(), Some(r#"{"version":"0.47.6-rc.1"}"#));
        assert_eq!(beta_manifest_answer(&feed, |_| Err((Some(404), "http 404".into()))).expect("404"), None);
        let e = beta_manifest_answer(&feed, |_| Err((Some(500), "http 500".into()))).expect_err("500");
        assert!(e.contains("beta feed") && e.contains("500"), "{e}");
        let e = beta_manifest_answer(&feed, |_| Err((None, "timed out".into()))).expect_err("no answer");
        assert!(e.contains("timed out"), "{e}");
        let mut asked = false;
        let stable_tag = format!("https://github.com/{}/releases/download/k5-feed/latest.json", k2_client::brand::RELEASE_REPO);
        let e = beta_manifest_answer(&stable_tag, |_| {
            asked = true;
            Ok(String::new())
        })
        .expect_err("not the beta tag");
        assert!(!asked && e.contains("refusing the beta feed"), "{e}");
    }

    #[test]
    fn h7_only_brand_k5_falls_back() {
        let fb = LATEST_JSON_URL.and_then(k2_client::update_fallback::fallback_for);
        if k2_client::brand::BRAND_ID == "k5" {
            let fb = fb.expect("k5's app feed has a fallback");
            assert!(fb.ends_with("/releases/download/k5-feed/latest.json"), "{fb}");
            assert!(k2_client::update_fallback::is_fallback_url(&fb));
        } else {
            assert_eq!(fb, None, "{} has no GitHub fallback", k2_client::brand::BRAND_ID);
        }
    }

    /// A brand that isn't ours downloads from its own feed's host, never
    /// from github.com; brand k2 from GitHub, as below.
    #[test]
    fn app_update_downloads_only_from_the_brand_s_update_hosts() {
        let ok = |u: &str| app_update_url_allowed(&reqwest::Url::parse(u).expect("url"));
        for h in k2_client::brand::app_update_hosts() {
            assert!(ok(&format!("https://{h}/v0.46.4/App.app.tar.gz")), "{h}");
        }
        if !k2_client::brand::IS_OURS {
            assert!(!ok("https://github.com/x/releases/download/v0.46.4/App.app.tar.gz"));
            assert!(!ok("https://release-assets.githubusercontent.com/x/y"));
            assert!(GITHUB_RELEASES_URL.is_none(), "a brand that isn't ours never asks the release repo");
            assert!(linux_release_page_url("0.46.4") == k2_client::brand::PUBLIC_SITE);
        }
        if !k2_client::brand::RELEASES_ON_GITHUB {
            // Brand k5 too: its own feed on dl.k5.dev, never GitHub.
            assert!(!ok("https://github.com/x/releases/download/v0.46.4/App.app.tar.gz"));
            assert!(GITHUB_RELEASES_URL.is_none(), "{} asks its own feed", k2_client::brand::BRAND_ID);
            assert!(linux_release_page_url("0.46.4") == k2_client::brand::PUBLIC_SITE);
        }
    }

    #[test]
    fn app_update_downloads_only_from_k2_release_hosts() {
        if k2_client::brand::BRAND_ID != "k2" {
            return;
        }
        let ok = |u: &str| app_update_url_allowed(&reqwest::Url::parse(u).expect("url"));
        for name in k2_client::brand::RELEASE_REPO_NAMES {
            assert!(ok(&format!("https://github.com/{name}/releases/download/v0.46.4/K2.app.tar.gz")), "{name}");
        }
        assert!(ok("https://objects.githubusercontent.com/x/y"));
        assert!(ok("https://release-assets.githubusercontent.com/x/y"));
        assert!(!ok(&format!("http://github.com/{}/releases/download/v0.46.4/K2.app.tar.gz", k2_client::brand::RELEASE_REPO)), "plain http");
        assert!(!ok("https://github.com.evil.example/K2.app.tar.gz"));
        assert!(!ok("https://evil.example/K2.app.tar.gz"));
        assert!(!ok("https://github.com:8443/K2.app.tar.gz"), "odd port");
    }

    const DARWIN_ONLY: &str = r#"{
        "version": "0.41.2",
        "platforms": {
            "darwin-aarch64": {
                "url": "https://example.invalid/K2.app.tar.gz",
                "signature": "sig"
            }
        }
    }"#;

    fn zst_0412() -> String {
        // The brand's Arch package (k2-… for brand k2, as always; k5-… for K5).
        format!("{}/v0.41.2/{}-0.41.2-x86_64.pkg.tar.zst", k2_client::brand::RELEASE_DOWNLOAD_BASE, k2_client::brand::CLI_NAME)
    }

    #[test]
    fn arch_newer_manifest_ignores_darwin_platform_and_uses_zst() {
        let probe = decide_install_update("arch", "0.41.1", DARWIN_ONLY).unwrap();
        assert_eq!(probe.kind, "arch");
        assert!(probe.has_update);
        assert_eq!(probe.version.as_deref(), Some("0.41.2"));
        assert_eq!(probe.download_url, Some(zst_0412()));
        assert!(!format!("{probe:?}").contains("darwin-aarch64"));
    }

    #[test]
    fn arch_equal_manifest_is_not_an_update() {
        let body = r#"{"version":"0.41.1","platforms":{"darwin-aarch64":{}}}"#;
        let probe = decide_install_update("arch", "0.41.1", body).unwrap();
        assert_eq!(
            probe,
            InstallUpdateProbe {
                kind: "arch".into(),
                version: None,
                has_update: false,
                download_url: None,
                can_install: false,
            }
        );
    }

    #[test]
    fn arch_older_manifest_is_not_an_update() {
        let body = r#"{"version":"0.41.0","platforms":{"darwin-aarch64":{}}}"#;
        let probe = decide_install_update("arch", "0.41.1", body).unwrap();
        assert!(!probe.has_update);
        assert!(probe.download_url.is_none());
    }

    #[test]
    fn version_compare_is_numeric_not_string_order() {
        assert!(is_newer("0.41.9", "0.41.10"));
        assert!(!is_newer("0.41.10", "0.41.9"));
        assert!(is_newer("0.9.0", "0.10.0"));
        assert!(!is_newer("v0.41.2", "0.41.2"));
        assert!(is_newer("v0.41.1", "0.41.2"));
        assert_eq!(arch_pacman_download_url("v0.41.2"), zst_0412());
    }

    /// Release candidates (0.47.5): an installed rc is offered its release
    /// and a later rc, never an earlier rc or the release before; a release
    /// is never offered one of its own rcs. Anything else is never newer.
    #[test]
    fn version_compare_orders_release_candidates_semver_s_way() {
        assert!(is_newer("0.47.5-rc.1", "0.47.5"));
        assert!(is_newer("0.47.5-rc.1", "0.47.5-rc.2"));
        assert!(is_newer("0.47.5-rc.2", "0.47.5-rc.10"));
        assert!(is_newer("0.47.4", "0.47.5-rc.1"));
        assert!(!is_newer("0.47.5", "0.47.5-rc.1"));
        assert!(!is_newer("0.47.5-rc.2", "0.47.5-rc.1"));
        assert!(!is_newer("0.47.5-rc.1", "0.47.4"));
        assert!(!is_newer("0.47.5-rc.1", "0.47.5-rc.1"));
        // The old reading took 0.47.5-rc.1 for 0.47.1: never older than 0.47.4.
        assert!(!is_newer("0.47.5-rc.1", "0.47.2"));
        for odd in ["0.47.5-beta.1", "0.47.5-rc.0", "0.47", "latest", ""] {
            assert!(!is_newer("0.47.4", odd), "{odd}");
            assert!(!is_newer(odd, "0.47.6"), "{odd}");
        }
    }

    #[test]
    fn a_linux_package_install_of_an_rc_is_offered_its_release() {
        // Below 0.47.0, so brand k2's update gate (K2 takes only K2
        // updates) lets it through in every brand's test run.
        let body = r#"{"version":"0.46.21","platforms":{"darwin-aarch64":{}}}"#;
        let probe = decide_install_update("linux-package", "0.46.21-rc.1", body).unwrap();
        assert!(probe.has_update, "{probe:?}");
        assert_eq!(probe.version.as_deref(), Some("0.46.21"));
        let back = r#"{"version":"0.46.21-rc.1","platforms":{"darwin-aarch64":{}}}"#;
        assert!(!decide_install_update("linux-package", "0.46.21", back).unwrap().has_update);
    }

    // ── K2 takes only K2 updates (0.46.20): k2_client::update_gate ──

    /// The gates below hold in brand k2 (0.47.0 is K5); other brands have
    /// no ceiling.
    fn ceiling() -> bool {
        k2_client::brand::OTHER_PRODUCT_FROM.is_some()
    }

    #[test]
    fn the_app_updater_offers_a_k2_update_and_refuses_another_product() {
        assert_eq!(app_update_offer("0.46.21", Some("n".into())).expect("a K2 update").version, "0.46.21");
        if !ceiling() {
            return;
        }
        for v in ["0.47.0", "0.47.0-rc1", "1.0.0"] {
            let e = app_update_offer(v, None).expect_err(v);
            assert!(e.contains("different product") && e.contains("Use Upgrade to"), "{v}: {e}");
        }
    }

    #[test]
    fn check_for_updates_refuses_another_product() {
        let ok = update_info("0.46.20", "0.46.21", "u".into()).expect("a K2 update");
        assert!(ok.has_update);
        assert!(!update_info("0.46.20", "0.46.20", "u".into()).expect("same").has_update);
        if !ceiling() {
            return;
        }
        let e = update_info("0.46.20", "0.47.0", "u".into()).err().expect("another product");
        assert!(e.contains("different product"), "{e}");
    }

    #[test]
    fn linux_package_check_refuses_another_product() {
        let body = |v: &str| format!(r#"{{"version":"{v}","platforms":{{}}}}"#);
        for kind in ["arch", "linux-package"] {
            let probe = decide_install_update(kind, "0.46.20", &body("0.46.21")).expect("a K2 update");
            assert!(probe.has_update, "{kind}");
            if ceiling() {
                let e = decide_install_update(kind, "0.46.20", &body("0.47.0")).expect_err(kind);
                assert!(e.contains("different product"), "{kind}: {e}");
            }
        }
    }

    /// A gzipped tar holding `<name>.app/Contents/Info.plist` for each
    /// (name, bundle id).
    fn app_tarball(apps: &[(&str, &str)]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut b = tar::Builder::new(gz);
        for (name, id) in apps {
            let plist = format!(
                "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{id}</string></dict></plist>"
            );
            let mut h = tar::Header::new_gnu();
            h.set_size(plist.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, format!("{name}.app/Contents/Info.plist"), plist.as_bytes()).expect("append");
            let mut h = tar::Header::new_gnu();
            h.set_size(1);
            h.set_mode(0o755);
            h.set_cksum();
            b.append_data(&mut h, format!("{name}.app/Contents/MacOS/x"), &b"x"[..]).expect("append");
        }
        b.into_inner().expect("tar").finish().expect("gz")
    }

    #[test]
    fn a_downloaded_mac_app_must_be_this_product() {
        let own = k2_client::brand::ids::APP;
        let url = "https://github.com/o/r/releases/download/v0.46.21/K2.app.tar.gz";
        assert_eq!(check_downloaded_product(url, &app_tarball(&[("K2", own)])), Ok(()));
        let e = check_downloaded_product(url, &app_tarball(&[("K2", "dev.k5.app.other")])).expect_err("another app");
        assert!(e.contains("different product"), "{e}");
        assert!(check_downloaded_product(url, &app_tarball(&[("K2", own), ("K5", own)])).is_err(), "two apps");
        assert!(check_downloaded_product(url, &app_tarball(&[])).is_err(), "no app");
        assert!(check_downloaded_product(url, b"not a tarball").is_err());
        // The Windows installer carries no id this app reads: version only.
        assert_eq!(check_downloaded_product("https://x/K2_0.46.21_x64-setup.exe", b"MZ"), Ok(()));
    }

    #[test]
    fn macos_and_appimage_ignore_manifest_platforms() {
        let broken = r#"{"platforms":{"darwin-aarch64":{}}}"#;
        for kind in ["macos", "appimage", "other"] {
            let probe = decide_install_update(kind, "0.41.1", broken).unwrap();
            assert_eq!(probe, non_arch_probe(kind), "{kind}");
        }
    }

    #[test]
    fn deb_rpm_newer_manifest_offers_the_release_page_not_a_platform_error() {
        let probe = decide_install_update("linux-package", "0.41.1", DARWIN_ONLY).unwrap();
        // The release page: the version's GitHub tag where the brand's
        // releases are on GitHub; its public site where they aren't (its
        // own download host or feeds), never GitHub.
        let page = if k2_client::brand::RELEASES_ON_GITHUB {
            k2_client::brand::release_tag_url("0.41.2")
        } else {
            assert!(!k2_client::brand::PUBLIC_SITE.contains("github.com"), "{}", k2_client::brand::PUBLIC_SITE);
            k2_client::brand::PUBLIC_SITE.to_string()
        };
        assert_eq!(
            probe,
            InstallUpdateProbe {
                kind: "linux-package".into(),
                version: Some("0.41.2".into()),
                has_update: true,
                download_url: Some(page),
                can_install: false,
            }
        );
        let same = r#"{"version":"0.41.1","platforms":{"darwin-aarch64":{}}}"#;
        let probe = decide_install_update("linux-package", "0.41.1", same).unwrap();
        assert!(!probe.has_update);
        assert!(probe.download_url.is_none());
        assert_eq!(probe.kind, "linux-package");
    }

    #[test]
    fn rpm_os_release_is_a_linux_package() {
        let text = "NAME=\"Fedora Linux\"\nID=fedora\n";
        assert_eq!(classify_install_kind(false, false, text), "linux-package");
        assert_eq!(classify_install_kind(true, false, text), "appimage");
    }

    #[test]
    fn arch_manifest_without_version_is_not_a_missing_platform_error() {
        let body = r#"{"platforms":{"darwin-aarch64":{}}}"#;
        let err = decide_install_update("arch", "0.41.1", body).unwrap_err();
        assert_eq!(err, "latest.json has no version");
        assert!(!err.contains("fallback platforms"));
        assert!(!err.contains("linux-x86_64"));
    }

    #[test]
    fn os_release_id_arch() {
        assert!(os_release_is_arch("ID=arch\n"));
        assert_eq!(classify_install_kind(false, false, "ID=arch\n"), "arch");
    }

    #[test]
    fn os_release_id_quoted_arch() {
        assert!(os_release_is_arch("ID=\"arch\"\n"));
        assert_eq!(
            classify_install_kind(false, false, "NAME=\"Arch Linux\"\nID=\"arch\"\n"),
            "arch"
        );
    }

    #[test]
    fn os_release_omarchy_id_like_arch() {
        let text = "NAME=Omarchy\nID=omarchy\nID_LIKE=arch\n";
        assert!(os_release_is_arch(text));
        assert_eq!(classify_install_kind(false, false, text), "arch");
        let quoted = "ID=omarchy\nID_LIKE=\"arch\"\n";
        assert!(os_release_is_arch(quoted));
    }

    #[test]
    fn os_release_ubuntu_is_not_arch() {
        let text = "ID=ubuntu\nID_LIKE=debian\n";
        assert!(!os_release_is_arch(text));
        assert_eq!(classify_install_kind(false, false, text), "linux-package");
        assert!(!os_release_is_arch("ID=archlinux\n"));
    }

    // ── The successor signal ──────────────────────────────────────────

    struct SuccessorKey {
        seed: [u8; 32],
        id: [u8; 8],
        line: String,
    }

    fn successor_key(n: u8) -> SuccessorKey {
        let seed = [n; 32];
        let id = [n ^ 0x5a; 8];
        let line = k2_root_proto::testsign::public_key_b64(&seed, id);
        SuccessorKey { seed, id, line }
    }

    impl SuccessorKey {
        fn trusted(&self) -> k2_release_keys::TrustedKey {
            k2_release_keys::TrustedKey {
                role: "primary",
                key_id: Box::leak(k2_release_keys::key_id_of(&self.line).expect("id").into_boxed_str()),
                public_key_b64: Box::leak(self.line.clone().into_boxed_str()),
            }
        }
        fn sign(&self, data: &[u8], file: &str, version: &str) -> String {
            let tc = format!("timestamp:1795000000\tfile:{file}\tversion:{version}");
            k2_root_proto::testsign::sign(&self.seed, self.id, data, &tc)
        }
    }

    /// latest.json as release.sh writes it with K2_SUCCESSOR_JSON.
    fn latest_with_successor(k: &SuccessorKey, edit: impl FnOnce(&mut serde_json::Value)) -> String {
        use base64::Engine as _;
        let b64 = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
        let mut block = serde_json::json!({
            "name": "K5",
            "version": "0.47.0",
            "bundleId": "dev.k5.app",
            "whyUrl": "https://k5.dev/k2-to-k5",
            "platforms": { "darwin-aarch64": {
                "url": "https://github.com/Alakazam-211/K5/releases/download/v0.47.0/K5.dmg",
                "signature": b64(&k.sign(b"dmg", "K5.dmg", "0.47.0")),
            } },
        });
        let bytes = k2_release_keys::successor_canonical_bytes(&block).expect("canonical");
        let id = k2_release_keys::key_id_of(&k.line).expect("id");
        block["k2_signatures"] =
            serde_json::json!({ id: b64(&k.sign(&bytes, k2_release_keys::SUCCESSOR_ASSET, "0.46.16")) });
        edit(&mut block);
        serde_json::json!({
            "version": "0.46.16",
            "notes": "K2 v0.46.16",
            "pub_date": "2026-11-17T00:00:00Z",
            "platforms": { "darwin-aarch64": {
                "signature": "c2ln",
                "url": "https://github.com/Alakazam-211/K2/releases/download/v0.46.16/K2.app.tar.gz",
                "k2_signatures": { "0123456789ABCDEF": "c2ln" },
            } },
            "successor": block,
        })
        .to_string()
    }

    #[test]
    fn successor_a_signed_block_is_offered_and_nothing_is_staged() {
        let k = successor_key(7);
        let body = latest_with_successor(&k, |_| {});
        let s = decide_successor(&[k.trusted()], &body, "0.46.16", "darwin-aarch64", 0).expect("offered");
        assert_eq!(
            s,
            AppSuccessor {
                name: "K5".into(),
                version: "0.47.0".into(),
                why_url: "https://k5.dev/k2-to-k5".into(),
                bundle_id: "dev.k5.app".into(),
                target: "darwin-aarch64".into(),
            }
        );
        let wire = serde_json::to_value(&s).expect("json");
        assert_eq!(wire["whyUrl"], "https://k5.dev/k2-to-k5", "camelCase on the wire: {wire}");
        // Checking for a successor stages no update: nothing to install.
        assert!(staged_app_update().lock().expect("lock").is_none());
        // Another OS (no entry) and an older build below minFrom: not offered.
        assert!(decide_successor(&[k.trusted()], &body, "0.46.16", "windows-x86_64", 0).is_none());
        let body = latest_with_successor(&k, |b| {
            b["minFrom"] = serde_json::json!("0.46.17");
        });
        assert!(
            decide_successor(&[k.trusted()], &body, "0.46.16", "darwin-aarch64", 0).is_none(),
            "minFrom added after signing is a tampered block"
        );
    }

    #[test]
    fn successor_tampered_untrusted_http_or_absent_shows_nothing() {
        let (k, other) = (successor_key(7), successor_key(9));
        let tampered = latest_with_successor(&k, |b| b["whyUrl"] = serde_json::json!("https://k5.dev/phish"));
        assert!(decide_successor(&[k.trusted()], &tampered, "0.46.16", "darwin-aarch64", 0).is_none());
        let body = latest_with_successor(&k, |_| {});
        assert!(decide_successor(&[other.trusted()], &body, "0.46.16", "darwin-aarch64", 0).is_none(), "untrusted key");
        assert!(decide_successor(k2_release_keys::UPDATER_KEYS, &body, "0.46.16", "darwin-aarch64", 0).is_none(), "throwaway key vs the real list");
        assert!(decide_successor(&[k.trusted()], DARWIN_ONLY, "0.41.1", "darwin-aarch64", 0).is_none(), "absent");
        assert!(decide_successor(&[k.trusted()], "not json", "0.41.1", "darwin-aarch64", 0).is_none());
    }

    /// An app on 0.46.15 or older finds updates with the Tauri plugin's own
    /// parse of latest.json (`RemoteRelease`): the new top-level field is
    /// ignored and the update reads exactly as before. The Arch/deb probe
    /// (version only) too.
    #[test]
    fn successor_an_old_app_still_parses_latest_json_with_the_block() {
        let k = successor_key(7);
        let body = latest_with_successor(&k, |_| {});
        let rel: tauri_plugin_updater::RemoteRelease =
            serde_json::from_str(&body).expect("the plugin's parser ignores the successor field");
        assert_eq!(rel.version.to_string(), "0.46.16");
        assert_eq!(
            rel.download_url("darwin-aarch64").expect("platform").as_str(),
            "https://github.com/Alakazam-211/K2/releases/download/v0.46.16/K2.app.tar.gz"
        );
        let probe = decide_install_update("arch", "0.46.15", &body).expect("probe");
        assert!(probe.has_update);
        assert_eq!(probe.version.as_deref(), Some("0.46.16"));
    }

    #[test]
    fn appimage_wins_over_arch_os_release() {
        let text = "ID=arch\nID_LIKE=\"arch\"\n";
        assert_eq!(classify_install_kind(true, true, text), "appimage");
        assert_eq!(classify_install_kind(false, true, ""), "arch");
        assert_eq!(classify_install_kind(false, false, text), "arch");
    }
}
