//! K2's app side of the handover to K5 (K2 0.46.20; PRD 6.6, 7.4, 12.3).
//! Brand k2 builds only.
//!
//! - [`boot_mode`]: what the app is at start: normal, "K2 has moved to K5"
//!   (state 5, K5's marker), or "the switch was interrupted" (5′, a pending
//!   switch). In the last two it starts no daemon.
//! - [`k5_handover_send_app_set`]: after the person armed the handover, the
//!   app reads its own items (server sign-ins, remembered passwords, voice
//!   device keys) in Rust, straight into one locked buffer, and hands them
//!   to its daemon over the handover socket, whose listener it checks is
//!   K2's daemon. The WebView gets counts only, never a value (T8c). The
//!   daemon answers the retire secret's hash, which the app keeps in an
//!   item of its own (`dev.k2.app-retire`, delete-add-check).
//! - [`headless_mode`]: `--retire-k2-app-items`, run by K5 after its
//!   commit with the retire secret on stdin.
//! - [`k5_bridge_status`], [`k5_bridge_restore`], [`k5_bridge_cleanup`],
//!   [`k5_bridge_open_k5`]: the state-5 and 5′ screens.

use serde::{Deserialize, Serialize};

use k2_client::k5_bridge::pending::{first_check, FirstCheck};
use k2_client::k5_bridge::real_home::real_user_home;
use k2_client::k5_bridge::restore::{self, Offer};
use k2_client::k5_bridge::{move_back, moved};
use k2_client::k5_bridge::retire::{self, APP_MODE_ARG};

/// What the app is at start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootMode {
    Normal,
    /// K5 owns the home (state 5).
    Moved,
    /// A switch is pending (5′).
    Pending,
}

/// The first check, for the app (before any daemon is started or asked
/// for): the user record's home, never the environment.
pub fn boot_mode() -> BootMode {
    match first_check() {
        FirstCheck::Go => BootMode::Normal,
        // K5's folder without the facts is the "interrupted" screen too.
        FirstCheck::Pending(_) | FirstCheck::Unconfirmed(_) => BootMode::Pending,
        FirstCheck::MovedToK5(_) => BootMode::Moved,
    }
}

/// `k2 --retire-k2-app-items` (the app binary): `Some(exit code)` when
/// argv asks for it. Headless: no window, no network, one JSON line.
pub fn headless_mode(args: &[String]) -> Option<i32> {
    if args.get(1).map(String::as_str) != Some(APP_MODE_ARG) {
        return None;
    }
    let out = app_retire(args);
    println!("{}", out.json_line());
    Some(out.exit_code())
}

#[cfg(target_os = "macos")]
fn app_retire(args: &[String]) -> retire::Outcome {
    use k2_client::k5_bridge::mac::{code::MacCode, keychain::MacKeychain};
    let mode = &APP_MODE_ARG[2..];
    let confirm_here = match retire::parse_args(args, APP_MODE_ARG) {
        Ok(c) => c,
        Err(r) => return retire::Outcome::refused(mode, r),
    };
    let ctx = retire::Ctx { keychain: &MacKeychain, code: &MacCode, real_home: real_user_home() };
    if confirm_here {
        // The state-5 cleanup: the arrival checks decide; nobody is asked.
        return retire::run_app(&ctx, &retire::Proof::ArrivalChecked);
    }
    let secret = retire::read_secret(&mut std::io::stdin().lock());
    retire::run_app(&ctx, &retire::Proof::Secret(secret.as_deref()))
}

/// Windows and Linux: nothing is served there, so no retire secret exists.
/// K5 reads K2's Credential Manager / Secret Service entries by their exact
/// names and deletes them itself after its commit (PRD 15, S7; v2.2); this
/// mode refuses.
#[cfg(not(target_os = "macos"))]
fn app_retire(args: &[String]) -> retire::Outcome {
    let mode = &APP_MODE_ARG[2..];
    if let Err(r) = retire::parse_args(args, APP_MODE_ARG) {
        return retire::Outcome::refused(mode, r);
    }
    retire::Outcome::refused(mode, retire::Refused { code: "not-on-this-system", detail: "only a Mac retires K2's items this way".into() })
}

/// One server the renderer has saved (non-secret).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct HostIn {
    pub host_id: String,
    pub host: String,
    pub port: u16,
    pub secure: bool,
}

/// What the WebView gets back: counts, never a value.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AppSetDone {
    pub items: u64,
    pub counts: serde_json::Value,
}

/// The origin a host was saved for.
#[cfg(any(target_os = "macos", test))] // its callers: the macOS handover path and the tests
pub fn origin_of(h: &HostIn) -> String {
    let host = if h.host.contains(':') && !h.host.starts_with('[') { format!("[{}]", h.host) } else { h.host.clone() };
    format!("{}://{}:{}", if h.secure { "https" } else { "http" }, host, h.port)
}

/// Keep only what the daemon passes on to WebView: counts.
#[cfg(any(target_os = "macos", test))] // its callers: the macOS handover path and the tests
pub fn reply_for_webview(reply: &serde_json::Map<String, serde_json::Value>) -> Result<AppSetDone, String> {
    if reply.get("result").and_then(|r| r.as_str()) != Some("ok") {
        let why = reply.get("reason").and_then(|r| r.as_str()).unwrap_or("refused");
        return Err(format!("K2's daemon didn't take the items ({why})"));
    }
    Ok(AppSetDone {
        items: reply.get("items").and_then(|i| i.as_u64()).unwrap_or(0),
        counts: reply.get("counts").cloned().unwrap_or(serde_json::Value::Null),
    })
}

/// Hand the app's items to the armed daemon.
#[tauri::command]
pub async fn k5_handover_send_app_set(hosts: Vec<HostIn>) -> Result<AppSetDone, String> {
    tokio::task::spawn_blocking(move || send_app_set(hosts)).await.map_err(|e| e.to_string())?
}

#[cfg(target_os = "macos")]
fn send_app_set(hosts: Vec<HostIn>) -> Result<AppSetDone, String> {
    use k2_client::k5_bridge::frame::{entry, tag};
    use k2_client::k5_bridge::keychain::Keychain;
    use k2_client::k5_bridge::mac::{code::MacInspector, keychain::MacKeychain};
    use k2_client::k5_bridge::secret_buf::SecretBuf;
    use k2_client::k5_bridge::{RUN_DIR, SOCKET_NAME};

    let kc = MacKeychain;
    let svc = |s: &str| k2_client::brand::keychain_service(s);
    let (token_svc, pass_svc, voice_svc) = (svc("dev.k2.connect.host-token"), svc("dev.k2.connect.host-password"), svc("dev.k2.voice.device"));
    let mut buf = SecretBuf::with_capacity(512 * 1024).map_err(|e| format!("can't lock memory for the handover ({e})"))?;
    let mut lines = Vec::new();
    let mut host_list = Vec::new();
    for h in &hosts {
        if h.host_id.is_empty() || h.host.is_empty() {
            continue;
        }
        let origin = origin_of(h);
        let server_id = if h.secure { server_id_for(h, &kc, &token_svc) } else { None };
        host_list.push(serde_json::json!({"hostId": h.host_id, "origin": origin, "secure": h.secure, "serverId": server_id}));
        for (t, s) in [(tag::HOST_TOKEN, &token_svc), (tag::HOST_PASSWORD, &pass_svc)] {
            let start = buf.len();
            if kc.read_into(s, &h.host_id, &mut buf).map_err(|e| e.to_string())? {
                lines.push((entry(t, s, &h.host_id, Some(&origin)), start..buf.len()));
            }
        }
    }
    for account in kc.accounts(&voice_svc).map_err(|e| e.to_string())? {
        let start = buf.len();
        if kc.read_into(&voice_svc, &account, &mut buf).map_err(|e| e.to_string())? {
            lines.push((entry(tag::VOICE_DEVICE, &voice_svc, &account, None), start..buf.len()));
        }
    }
    let home = real_user_home().ok_or("this user has no home in the user record")?;
    let sock = k2_client::paths::k2_home_in(&home).join(RUN_DIR).join(SOCKET_NAME);
    let mut stream = std::os::unix::net::UnixStream::connect(&sock).map_err(|e| format!("K2's daemon isn't armed for the handover ({e})"))?;
    // The listener must be K2's own daemon before anything is sent.
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let items: Vec<_> = lines.iter().map(|(e, r)| (e.clone(), buf.get(r.clone()))).collect();
    let reply = k2_client::k5_bridge::serve::send_app_set_to_k2_daemon(&mut stream, &MacInspector, uid, serde_json::Value::Array(host_list), &items)?;
    drop(items);
    buf.wipe();
    let done = reply_for_webview(&reply)?;
    // Keep the retire secret's hash in an item of the app's own.
    let hex = reply.get("retireHash").and_then(|h| h.as_str()).ok_or("the daemon sent no retire hash")?;
    let hash: Vec<u8> = (0..hex.len() / 2).filter_map(|i| hex.get(2 * i..2 * i + 2).and_then(|b| u8::from_str_radix(b, 16).ok())).collect();
    if hash.len() != 32 {
        return Err("the daemon's retire hash is malformed".into());
    }
    kc.put_checked(&svc(retire::APP_HASH_SERVICE), retire::APP_HASH_ACCOUNT, &hash).map_err(|e| e.to_string())?;
    Ok(done)
}

/// A secure host's `serverId`, only from `/boot-status` fetched with its
/// own credential over verified TLS (PRD 8). For joining entries in the
/// display only; it never moves a sign-in.
#[cfg(target_os = "macos")]
fn server_id_for(h: &HostIn, kc: &k2_client::k5_bridge::mac::keychain::MacKeychain, token_svc: &str) -> Option<String> {
    use k2_client::k5_bridge::keychain::Keychain;
    let mut buf = k2_client::k5_bridge::secret_buf::SecretBuf::with_capacity(8192).ok()?;
    if !kc.read_into(token_svc, &h.host_id, &mut buf).ok()? {
        return None;
    }
    let token = std::str::from_utf8(buf.get(0..buf.len())).ok()?.trim();
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .https_only(true)
        .redirect(crate::daemon_client::same_host_redirects())
        .build()
        .ok()?;
    let resp = client.get(format!("{}/boot-status", origin_of(h))).bearer_auth(token).send().ok()?;
    k2_client::k5_bridge::serve::server_id_from_boot_status(&resp.text().ok()?)
}

#[cfg(not(target_os = "macos"))]
fn send_app_set(_hosts: Vec<HostIn>) -> Result<AppSetDone, String> {
    Err("only a Mac hands the app's sign-ins over this way".into())
}

/// The screens' facts.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BridgeStatus {
    /// `normal`, `moved` (state 5) or `pending` (5′).
    pub mode: &'static str,
    pub pending: Option<PendingView>,
    pub moved: Option<MovedView>,
    pub cleanup: CleanupView,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PendingView {
    /// `k5-finishing` (K5 holds the lock: Open K5 only) or `interrupted`.
    pub offer: &'static str,
    pub k5_installed: bool,
    /// Restore K2 is offered (decided from facts).
    pub restore: bool,
    /// "K5 stopped mid-switch": the words, and Restore asks a second time
    /// after the person check (K5's handoff file says "serving"; it steers
    /// the words only, never the decision).
    pub mid_switch: bool,
    /// Move back is offered (`~/.k2` a link into `~/.k5`, no commit, no K5
    /// vault item, nothing running: PRD 12.3.5).
    pub move_back: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MovedView {
    pub by_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CleanupView {
    /// K2's old items are still in this Mac's keychain (state 5 offers the
    /// cleanup behind the person's step).
    pub items_left: bool,
}

/// Where K5 is installed, if it is.
pub fn k5_app_path() -> Option<std::path::PathBuf> {
    let mut places = vec![std::path::PathBuf::from("/Applications/K5.app")];
    if let Some(h) = real_user_home() {
        places.push(h.join("Applications").join("K5.app"));
    }
    places.into_iter().find(|p| p.join("Contents").join("Info.plist").is_file())
}

/// The pending screen's offer from the facts.
pub fn pending_view(offer: &Offer) -> PendingView {
    match offer {
        Offer::K5Finishing => PendingView { offer: "k5-finishing", k5_installed: true, restore: false, mid_switch: false, move_back: false },
        Offer::Interrupted { k5_installed, restore, mid_switch, .. } => {
            PendingView { offer: "interrupted", k5_installed: *k5_installed, restore: *restore, mid_switch: *mid_switch, move_back: false }
        }
    }
}

#[cfg(target_os = "macos")]
fn keychain() -> impl k2_client::k5_bridge::keychain::Keychain {
    k2_client::k5_bridge::mac::keychain::MacKeychain
}

/// Windows and Linux keep K5's vault key in a file that moves with the
/// home (PRD 15), never in a keychain item, so there is nothing to list.
#[cfg(not(target_os = "macos"))]
fn keychain() -> impl k2_client::k5_bridge::keychain::Keychain {
    k2_client::k5_bridge::keychain::MemKeychain::new()
}

fn items_left(kc: &dyn k2_client::k5_bridge::keychain::Keychain) -> bool {
    let mut services: Vec<String> = retire::APP_SERVICES.iter().map(|s| k2_client::brand::keychain_service(s)).collect();
    services.push(retire::vault_service().to_string());
    services.iter().any(|s| kc.accounts(s).is_ok_and(|a| !a.is_empty()))
}

/// The facts for the state-5 and 5′ screens.
#[tauri::command]
pub async fn k5_bridge_status() -> Result<BridgeStatus, String> {
    tokio::task::spawn_blocking(status).await.map_err(|e| e.to_string())
}

fn status() -> BridgeStatus {
    let kc = keychain();
    match first_check() {
        FirstCheck::Go => BridgeStatus { mode: "normal", pending: None, moved: None, cleanup: CleanupView { items_left: false } },
        FirstCheck::Pending(_) | FirstCheck::Unconfirmed(_) => {
            let home = real_user_home();
            let offer = match &home {
                Some(h) => restore::offer(&restore::facts(h, &kc), k5_app_path().is_some()),
                None => Offer::Interrupted { k5_installed: k5_app_path().is_some(), restore: false, why_not: vec!["no home".into()], mid_switch: false },
            };
            let mut view = pending_view(&offer);
            view.move_back = !matches!(offer, Offer::K5Finishing)
                && home.as_deref().is_some_and(|h| move_back::offer(h, moved::own_uid(), moved::code_check(), &kc).is_ok());
            BridgeStatus { mode: "pending", pending: Some(view), moved: None, cleanup: CleanupView { items_left: false } }
        }
        FirstCheck::MovedToK5(marker) => {
            let by_version = marker.by_version;
            BridgeStatus { mode: "moved", pending: None, moved: Some(MovedView { by_version }), cleanup: CleanupView { items_left: items_left(&kc) } }
        }
    }
}

/// The words of Restore's person check (K2 Design).
#[cfg(test)] // no caller outside the tests on any system (the sheet's words are pinned here)
pub const RESTORE_REASON: &str = "cancel the switch to K5 and start K2 again on this computer";

/// Restore K2, from every screen where K2 refuses to start (pending, an
/// unconfirmed move, interrupted), on every system (the Steward's V3 mark):
/// only when the facts still allow it, after the person confirms (Touch ID
/// or the password on a Mac, Windows Hello on Windows, the login password
/// on Linux, which the screen asks for and passes here); then the pending
/// flag goes and K2's daemon is installed afresh and started. Never while
/// something holds daemon.lock (a takeover running).
///
/// "K5 stopped mid-switch" (PRD 12.3.4 row 4): after the person check the
/// answer is `second-confirm` and Restore keeps holding daemon.lock; the
/// screen asks "K5 was still bringing things over when it stopped. Restore
/// K2 anyway?" and calls again with `second_confirm: true` (or
/// [`k5_bridge_restore_cancel`]). The answer is `done` once K2 is restored.
#[tauri::command]
pub async fn k5_bridge_restore(password: Option<String>, second_confirm: Option<bool>) -> Result<&'static str, String> {
    tokio::task::spawn_blocking(move || {
        let mut password = password.map(String::into_bytes);
        let r = restore_now(password.as_deref(), second_confirm == Some(true));
        if let Some(p) = password.as_mut() {
            zeroize_bytes(p);
        }
        r
    })
    .await
    .map_err(|e| e.to_string())?
}

fn zeroize_bytes(b: &mut [u8]) {
    for x in b.iter_mut() {
        // SAFETY: a valid, aligned byte of the slice.
        unsafe { std::ptr::write_volatile(x, 0) };
    }
}

/// How long a confirmed Restore waits for the second confirm, holding
/// daemon.lock; then the lock is dropped on its own.
const SECOND_CONFIRM: std::time::Duration = std::time::Duration::from_secs(120);

/// A Restore the person confirmed that waits for the second confirm.
static WAITER: restore::Waiter = restore::Waiter::new();

/// Drop a Restore that waits for the second confirm (the person said no).
#[tauri::command]
pub fn k5_bridge_restore_cancel() {
    WAITER.cancel();
}

/// Restore's steps are `k5_bridge::restore::restore_now` (tested there);
/// here only the person check, and K2's daemon installed afterwards.
fn restore_now(password: Option<&[u8]>, second_confirm: bool) -> Result<&'static str, String> {
    let home = real_user_home().ok_or("this user has no home in the user record")?;
    let kc = keychain();
    let confirm = || person_confirm("restore", password);
    match restore::restore_now(&home, &kc, &confirm, second_confirm, &WAITER, SECOND_CONFIRM)? {
        restore::Step::SecondConfirm => Ok("second-confirm"),
        // K2's daemon takes the lock itself when it starts.
        restore::Step::Done => crate::commands::daemon::daemon_install_blocking().map(|_| "done"),
    }
}

/// Move back (PRD 12.3.5), from the unconfirmed-move screen: K2's daemon
/// binary runs it (`--k5-move-back`; it asks the person itself, and on
/// Linux the login password the screen asked for goes to its stdin). Then,
/// when nothing else stops K2, K2's daemon is installed afresh and started.
#[tauri::command]
pub async fn k5_bridge_move_back(password: Option<String>) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let mut password = password.map(String::into_bytes);
        let r = move_back_now(password.as_deref());
        if let Some(p) = password.as_mut() {
            zeroize_bytes(p);
        }
        r
    })
    .await
    .map_err(|e| e.to_string())?
}

fn move_back_now(password: Option<&[u8]>) -> Result<String, String> {
    use std::io::Write;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let daemon = k2_client::daemon_lifecycle::bundled_daemon_path(&exe).ok_or("K2's daemon isn't in this app")?;
    let mut child = k2_client::bg_proc::command(daemon)
        .arg("--k5-move-back")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("couldn't run K2's daemon ({e})"))?;
    if let Some(mut stdin) = child.stdin.take() {
        if let (true, Some(p)) = (cfg!(target_os = "linux"), password) {
            let _ = stdin.write_all(p);
        }
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let line = String::from_utf8_lossy(&out.stdout).lines().last().unwrap_or("").to_string();
    let v: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
    let detail = v.get("detail").and_then(|d| d.as_str()).unwrap_or("").to_string();
    if !out.status.success() {
        return Err(match out.status.code() {
            Some(3) => "Not confirmed, so nothing was changed.".to_string(),
            _ if detail.is_empty() => "Move back didn't run.".to_string(),
            _ => detail,
        });
    }
    if !first_check().stops() {
        crate::commands::daemon::daemon_install_blocking()?;
    }
    Ok(v.get("code").and_then(|c| c.as_str()).unwrap_or("moved-back").to_string())
}

/// The person's step for `id` (`restore`), with its fixed words.
#[cfg(target_os = "macos")]
fn person_confirm(id: &str, _password: Option<&[u8]>) -> Result<(), String> {
    let words = k2_client::k5_bridge::person::reason(id).ok_or("unknown person check")?;
    k2_client::k5_bridge::mac::person::confirm(words)
}

/// Windows: K2's daemon binary from this app's own install asks (Windows
/// Hello, else the credential prompt) with the fixed words for `id`.
#[cfg(windows)]
fn person_confirm(id: &str, _password: Option<&[u8]>) -> Result<(), String> {
    use k2_client::k5_bridge::person::{PERSON_CHECK_ARG, PERSON_OK};
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let daemon = k2_client::daemon_lifecycle::bundled_daemon_path(&exe).ok_or("K2's daemon isn't in this app")?;
    let status = k2_client::bg_proc::command(daemon).args([PERSON_CHECK_ARG, id]).status().map_err(|e| format!("couldn't ask ({e})"))?;
    if status.code() == Some(PERSON_OK) {
        Ok(())
    } else {
        Err("Not confirmed, so nothing was changed.".into())
    }
}

/// Linux: the person's login password, checked by the system.
#[cfg(target_os = "linux")]
fn person_confirm(_id: &str, password: Option<&[u8]>) -> Result<(), String> {
    let password = password.ok_or("your login password is needed")?;
    k2_client::k5_bridge::person::check_login_password(password).map_err(|_| "Not confirmed, so nothing was changed.".to_string())
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
fn person_confirm(_id: &str, _password: Option<&[u8]>) -> Result<(), String> {
    Err("no person check on this system".into())
}

/// What the state-5 cleanup did. `plain`: what stayed and why, in plain
/// words (`None`: K2's copies are gone).
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CleanupDone {
    pub app_items: String,
    pub vault_keys: String,
    pub plain: Option<String>,
}

/// The state-5 cleanup (PRD 7.4, v2.1): K2's old copies,
/// removed by themselves once K5's arrival checks pass, with no person
/// step. The screen runs it as soon as it finds K2's copies left. The app
/// removes its own items; the vault's key items belong to K2's daemon
/// binary (`--retire-k2-vault-keys --confirm-here`, the same checks, no
/// prompt). A check that fails removes nothing, and `plain` says so.
#[tauri::command]
pub async fn k5_bridge_cleanup() -> Result<CleanupDone, String> {
    tokio::task::spawn_blocking(cleanup_now).await.map_err(|e| e.to_string())?
}

#[cfg(target_os = "macos")]
fn cleanup_now() -> Result<CleanupDone, String> {
    use k2_client::k5_bridge::mac::{code::MacCode, keychain::MacKeychain};
    let ctx = retire::Ctx { keychain: &MacKeychain, code: &MacCode, real_home: real_user_home() };
    let app = retire::run_app(&ctx, &retire::Proof::ArrivalChecked);
    // The vault's key items: only when K2's are still here (K2's daemon
    // binary, which made them, removes them under the same checks).
    use k2_client::k5_bridge::keychain::Keychain;
    let vault_left = MacKeychain.accounts(retire::vault_service()).is_ok_and(|a| !a.is_empty());
    let (vault, vault_ok) = if vault_left {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let daemon = k2_client::daemon_lifecycle::bundled_daemon_path(&exe).ok_or("K2's daemon isn't in this app")?;
        let out = k2_client::bg_proc::command(daemon)
            .args([retire::VAULT_MODE_ARG, retire::CONFIRM_HERE_ARG])
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("couldn't run K2's daemon ({e})"))?;
        let line = String::from_utf8_lossy(&out.stdout).lines().last().unwrap_or("").to_string();
        let ok = serde_json::from_str::<serde_json::Value>(&line).ok().and_then(|v| v.get("result").and_then(|r| r.as_str()).map(|r| r == "ok")).unwrap_or(false);
        (line, ok)
    } else {
        (String::new(), true)
    };
    // Plain words: the app mode's own outcome, else the vault mode's.
    let plain = retire::plain_words(&app).or_else(|| {
        (!vault_ok).then(|| "K2\u{2019}s old vault key is still on this Mac. K5 couldn\u{2019}t confirm that everything arrived, so it wasn\u{2019}t removed.".to_string())
    });
    Ok(CleanupDone { app_items: app.json_line(), vault_keys: vault, plain })
}

#[cfg(not(target_os = "macos"))]
fn cleanup_now() -> Result<CleanupDone, String> {
    Err("only a Mac has this cleanup".into())
}

/// Open K5 (installed in /Applications or ~/Applications).
#[tauri::command]
pub fn k5_bridge_open_k5() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let app = k5_app_path().ok_or("K5 isn't installed")?;
        k2_client::bg_proc::command("/usr/bin/open").arg(&app).status().map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    Err("open K5 from your apps".into())
}

/// Whether the Mac can use Touch ID (the confirm button's words).
#[tauri::command]
pub fn k5_bridge_has_touch_id() -> bool {
    #[cfg(target_os = "macos")]
    return k2_client::k5_bridge::mac::person::has_touch_id();
    #[cfg(not(target_os = "macos"))]
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// T8c (the app's half): what the WebView gets has counts only; a
    /// reply carrying anything else is reduced to counts.
    #[test]
    fn t8c_the_webview_gets_counts_only() {
        let reply: serde_json::Map<String, serde_json::Value> = serde_json::from_value(serde_json::json!({
            "v": 1, "result": "ok", "items": 3,
            "counts": {"hostTokens": 2, "hostPasswords": 1, "voiceDevices": 0},
            "retireHash": "ab".repeat(32),
            "token": "never-for-the-webview"
        }))
        .unwrap();
        let done = reply_for_webview(&reply).unwrap();
        let text = serde_json::to_string(&done).unwrap();
        assert_eq!(text, r#"{"items":3,"counts":{"hostPasswords":1,"hostTokens":2,"voiceDevices":0}}"#);
        assert!(!text.contains("retireHash") && !text.contains("never-for-the-webview"));
        let refused: serde_json::Map<String, serde_json::Value> = serde_json::from_value(serde_json::json!({"result": "refused", "reason": "peer-check:requirement"})).unwrap();
        assert!(reply_for_webview(&refused).unwrap_err().contains("peer-check:requirement"));
    }

    #[test]
    fn origins_are_exact() {
        let h = |host: &str, port, secure| HostIn { host_id: "h".into(), host: host.into(), port, secure };
        assert_eq!(origin_of(&h("box.example", 8443, true)), "https://box.example:8443");
        assert_eq!(origin_of(&h("10.0.0.5", 7777, false)), "http://10.0.0.5:7777");
        assert_eq!(origin_of(&h("fe80::1", 443, true)), "https://[fe80::1]:443");
    }

    #[test]
    fn the_pending_screen_never_offers_restore_while_k5_finishes() {
        assert_eq!(
            pending_view(&Offer::K5Finishing),
            PendingView { offer: "k5-finishing", k5_installed: true, restore: false, mid_switch: false, move_back: false }
        );
        let v = pending_view(&Offer::Interrupted { k5_installed: false, restore: true, why_not: vec![], mid_switch: true });
        assert!(v.mid_switch);
        assert_eq!(v.offer, "interrupted");
        assert!(!v.k5_installed && v.restore);
    }

    #[test]
    fn the_headless_mode_only_answers_its_flag() {
        assert_eq!(headless_mode(&["k2".into()]), None);
        assert_eq!(headless_mode(&["k2".into(), "--version".into()]), None);
    }

    #[test]
    fn the_reasons_start_with_a_verb() {
        assert!(RESTORE_REASON.starts_with("cancel "));
    }
}
