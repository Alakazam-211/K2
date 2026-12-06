//! The guarded engine (`prd-k2-app-runtime-v1` §4.2, S12): `RuntimeEngine`
//! over `k2-app-engine`, the binary that runs as `k2app` and drives
//! rootless Podman + Quadlet (S11). Linux only, behind the runtime
//! preview; the process engine keeps serving every other App.
//!
//! A guarded deploy:
//! 1. the base image (a pinned digest, fetched by the daemon with skopeo
//!    into an OCI archive and streamed to the engine; `k2app` itself has
//!    no network at all) and the Seed (a tar of the stored Seed) reach the
//!    engine once each;
//! 2. `prepare` gives the App its id slot and gateway port and pays the
//!    first start of its id mapping (W §5.5) — before any switch;
//! 3. `start` opens the App's gateway link (S14, `gateway.rs`: a listener
//!    on the slot's gateway port and a fresh one-hour App pass), renders
//!    the Quadlet unit (the floor, §4.2) and starts it; the daemon then
//!    installs the App's gateway rule (root helper `apps nft app`, which
//!    nft resolves to the cgroup inode now, W §2.12);
//! 4. health, the switch, drain, the watch window and rollback are the
//!    shared pipeline's (`supervisor.rs`), probing the App's port on host
//!    loopback from the daemon (AR45: daemon-side HTTP probing).
//!
//! Secrets granted to the service travel as Podman secrets, never in the
//! unit or the env file. The App pass (S14) is a file the engine keeps in
//! the App's pass folder (tmpfs), mounted read-only at `/run/k2`; the
//! gateway rotates it through the engine's `pass-write`.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
#[cfg(unix)]
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use k2_core::deploy::engine::{
    AppSpec, CgroupStats, EngineCaps, EngineError, ExecStream, Isolation, Liveness, Prepared, Result, RunHandle, RuntimeEngine,
    SeedRef,
};
use k2_core::deploy::codes;
use k2_root_proto::apps::AppId;
use k2_root_proto::engine::{self as wire, Request, SecretItem, StartSpec, Wall};
#[cfg(unix)]
use k2_root_proto::engine::Answer;
use serde_json::{json, Value};
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::cli_name;

/// `engine_ref` prefix that marks a handle as the guarded engine's.
pub const REF_PREFIX: &str = "podman:";
/// `engine_ref` prefix of a relaxed (open path) instance: the same engine,
/// routed to `apps::open` by `supervisor::engine_of`.
pub const RELAXED_REF_PREFIX: &str = "relaxed:";

/// The pinned base images: the platform manifest digest per arch (checked
/// against the registry 2026-10-17). The local name carries the digest's
/// first 12 hex, so a new pin is a new image.
/// - `node24` (`node:24-bookworm-slim`): the guarded path's runtime.
/// - `node24-full` (`node:24-bookworm`: Debian's toolchain, python3, git,
///   gcc, make): the open path's relaxed container ("any toolchain", K4)
///   and every in-wall build (S16: native modules compile; the output runs
///   on the same Debian and Node line as the slim image).
pub struct BaseImage {
    pub name: &'static str,
    pub digest: &'static str,
}

pub const NODE24_AMD64: &str = "sha256:ec857ea6bb60cb3d0fa4d97495590c5fe7d51be8572c307b55957eeb06569cf7";
pub const NODE24_ARM64: &str = "sha256:156e9bc7a0a267cc6ca77b4283e32b123479342df684ce297455d7b95ff5a6b5";
pub const NODE24_FULL_AMD64: &str = "sha256:7f7f17f773027e7f0475fa829fc0d793d75918fda85b9e517c9cc5aa46200406";
pub const NODE24_FULL_ARM64: &str = "sha256:56c5d272cd7214c7f8b076c25146e79f75f7fcf951757511143dba0ce5b90140";

pub fn base_image_for(arch: &str) -> Option<BaseImage> {
    match arch {
        "x86_64" => Some(BaseImage { name: "node24", digest: NODE24_AMD64 }),
        "aarch64" => Some(BaseImage { name: "node24", digest: NODE24_ARM64 }),
        _ => None,
    }
}

/// The open path's and the builds' image (toolchain included).
pub fn full_image_for(arch: &str) -> Option<BaseImage> {
    match arch {
        "x86_64" => Some(BaseImage { name: "node24-full", digest: NODE24_FULL_AMD64 }),
        "aarch64" => Some(BaseImage { name: "node24-full", digest: NODE24_FULL_ARM64 }),
        _ => None,
    }
}

impl BaseImage {
    pub fn local(&self) -> String {
        let hex = self.digest.trim_start_matches("sha256:");
        format!("localhost/k2-base/{}:{}", self.name, &hex[..12])
    }
    pub fn remote(&self) -> String {
        format!("docker://docker.io/library/node@{}", self.digest)
    }
}

// ── the client ───────────────────────────────────────────────────────

fn eng_err(code: &'static str, m: impl Into<String>) -> EngineError {
    EngineError::new(code, m)
}

/// Engine answer codes → the daemon's stable codes.
#[cfg_attr(not(unix), allow(dead_code))]
fn code_of(engine_code: Option<&str>) -> &'static str {
    match engine_code {
        Some(wire::codes::BAD_REQUEST) => codes::BAD_REQUEST,
        Some(wire::codes::TOO_LARGE) => codes::BAD_REQUEST,
        Some(wire::codes::NOT_FOUND) => "engine_not_found",
        Some(wire::codes::NO_SLOT) => "engine_no_slot",
        Some(wire::codes::CALLER_NOT_DAEMON) => "engine_caller_refused",
        _ => codes::ENGINE_UNAVAILABLE,
    }
}

/// One request to the engine at `socket` (one connection, a header line,
/// an optional body, one answer line).
#[cfg(unix)]
pub fn call_at(socket: &Path, req: &Request, body: Option<(&mut dyn Read, u64)>, timeout: Duration) -> Result<Value> {
    use std::os::unix::net::UnixStream;
    // A4: no socket / nothing listening is K2's fault, coded so the
    // supervisor never counts it as the App's crash.
    let mut c = UnixStream::connect(socket).map_err(|e| {
        eng_err(
            codes::ENGINE_NOT_ANSWERING,
            format!(
                "the App engine isn't answering at {} ({e}); install it as the owner: {CLI_NAME} app engine install",
                socket.display()
            ),
        )
    })?;
    let _ = c.set_read_timeout(Some(timeout));
    let _ = c.set_write_timeout(Some(Duration::from_secs(120)));
    let mut line = serde_json::to_vec(req).map_err(|e| eng_err(codes::BAD_REQUEST, e.to_string()))?;
    line.push(b'\n');
    c.write_all(&line).map_err(|e| eng_err(codes::ENGINE_UNAVAILABLE, format!("engine write: {e}")))?;
    // An engine that refuses a request before reading its body (a cap, a
    // bad field) answers and closes: the body write then fails. Its answer
    // names the real cause, so read it before reporting the write.
    let mut body_err = None;
    if let Some((r, len)) = body {
        match std::io::copy(&mut r.take(len), &mut c) {
            Ok(n) if n != len => return Err(eng_err(codes::ENGINE_UNAVAILABLE, format!("body ended at {n} of {len} bytes"))),
            Ok(_) => {}
            Err(e) => body_err = Some(format!("engine body: {e}")),
        }
    }
    let _ = c.shutdown(std::net::Shutdown::Write);
    let mut ans = String::new();
    let read = BufReader::new(c).take(4 * wire::MAX_OUTPUT as u64).read_line(&mut ans);
    if let Some(why) = body_err {
        if let Ok(a) = serde_json::from_str::<Answer>(ans.trim()) {
            if !a.ok {
                return Err(eng_err(code_of(a.code.as_deref()), format!("App engine: {}", a.message.unwrap_or_default())));
            }
        }
        return Err(eng_err(codes::ENGINE_UNAVAILABLE, why));
    }
    read.map_err(|e| eng_err(codes::ENGINE_UNAVAILABLE, format!("engine answer: {e}")))?;
    let a: Answer = serde_json::from_str(ans.trim()).map_err(|_| eng_err(codes::ENGINE_NOT_ANSWERING, "the App engine gave no answer"))?;
    if a.ok {
        Ok(a.data)
    } else {
        Err(eng_err(code_of(a.code.as_deref()), format!("App engine: {}", a.message.unwrap_or_default())))
    }
}

#[cfg(not(unix))]
pub fn call_at(_: &Path, _: &Request, _: Option<(&mut dyn Read, u64)>, _: Duration) -> Result<Value> {
    Err(eng_err(codes::ENGINE_UNAVAILABLE, "the guarded engine runs on Linux boxes only"))
}

pub fn call(req: &Request, body: Option<(&mut dyn Read, u64)>, timeout: Duration) -> Result<Value> {
    if !cfg!(target_os = "linux") {
        return Err(eng_err(codes::ENGINE_UNAVAILABLE, "the guarded engine runs on Linux boxes only"));
    }
    call_at(Path::new(wire::SOCKET), req, body, timeout)
}

/// The engine's `version` answer (None when it isn't there).
pub fn engine_version() -> std::result::Result<Value, String> {
    engine_version_e().map_err(|e| e.message)
}

/// [`engine_version`] with its code (A4: `engine_not_answering`,
/// `engine_caller_refused`, …).
pub fn engine_version_e() -> Result<Value> {
    call(&Request::Version, None, Duration::from_secs(10))
}

/// A4/R34: the engine's `version` answer must carry this daemon's protocol;
/// another one is `engine_protocol_mismatch` (K2's fault, not the App's).
pub fn require_protocol() -> Result<Value> {
    let v = engine_version_e()?;
    if v["protocol"].as_u64() != Some(wire::ENGINE_PROTOCOL as u64) {
        return Err(eng_err(
            codes::ENGINE_PROTOCOL_MISMATCH,
            format!("the App engine speaks protocol {} and this daemon {}: {CLI_NAME} app engine install", v["protocol"], wire::ENGINE_PROTOCOL),
        ));
    }
    Ok(v)
}

fn checked() -> &'static Mutex<HashMap<String, Value>> {
    static C: OnceLock<Mutex<HashMap<String, Value>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// R10 (A8): the `version` answer `prepare` checked for a deployment, kept
/// until it goes live (its fingerprint is written from it, never from a
/// later answer).
pub fn remember_checked(deployment: &str, version: Value) {
    checked().lock().unwrap_or_else(|e| e.into_inner()).insert(deployment.to_string(), version);
}

/// What [`remember_checked`] kept for a deployment, left in place.
pub fn checked_of(deployment: &str) -> Option<Value> {
    checked().lock().unwrap_or_else(|e| e.into_inner()).get(deployment).cloned()
}

/// Take what [`remember_checked`] kept for a deployment.
pub fn take_checked(deployment: &str) -> Option<Value> {
    checked().lock().unwrap_or_else(|e| e.into_inner()).remove(deployment)
}

/// `K2_TEST_APP_ENGINE=installed`: a test build answers yes to
/// [`engine_installed`] (`absent`, the default there: no). A test build never
/// looks at the box: the engine's path is absolute, so a temp `$HOME` doesn't
/// hide a real install. On such a box the tests' daemons wait for an engine
/// they can't reach, forever (R33), and no App tick ever runs. A release build
/// never reads this ([`k2_core::TEST_BUILD`]).
pub const TEST_ENGINE_ENV: &str = "K2_TEST_APP_ENGINE";

/// Is `k2-app-engine` installed on this box (the root helper's file)?
pub fn engine_installed() -> bool {
    if k2_core::TEST_BUILD {
        return match std::env::var(TEST_ENGINE_ENV).as_deref() {
            Ok("installed") => true,
            Ok("absent") | Err(_) => false,
            Ok(other) => panic!("{TEST_ENGINE_ENV}={other:?}: use absent or installed"),
        };
    }
    cfg!(target_os = "linux") && Path::new(k2_root_proto::apps::ENGINE_PATH).exists()
}

// ── env and secrets ──────────────────────────────────────────────────

/// Names the engine or K2 sets itself; a manifest can't declare them.
const OWN: &[&str] = &[
    "PATH",
    "HOME",
    "PORT",
    super::bind_host::HOST_ENV,
    "NODE_ENV",
    "TMPDIR",
    "LANG",
    "TZ",
    "NODE_OPTIONS",
    // The egress proxy (S15): the engine sets these.
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "NODE_USE_ENV_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
];

/// The container's environment from the daemon's side: the manifest's
/// declared variables, then the App identity (S24/AR37: `K2_APP_ID` = the
/// published service UUID, `K2_APP_NAME` = the slug) and the gateway link
/// (`K2_HOST`/`K2_PORT` point at the link inside the wall, AR37; the same
/// in-wall `127.0.0.1:8730` for every App, S14), and `HOST=0.0.0.0`, the
/// App's own bind address in the container (`bind_host.rs`; the process
/// exception sets its own). The engine adds `PORT`,
/// `HOME`, `TMPDIR`, `NODE_OPTIONS`, `K2_APP_DATA`, `K2_APP_CACHE` and the
/// secret/pass file variables.
pub fn guarded_env(spec: &AppSpec, host_lang: Option<String>, host_tz: Option<String>) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    for (k, v) in &spec.env {
        if !OWN.contains(&k.as_str()) && !k.starts_with("K2_") && wire::env_name_ok(k) && wire::value_ok(v, 32 * 1024) {
            env.insert(k.clone(), v.clone());
        }
    }
    if let Some(l) = host_lang.filter(|l| wire::value_ok(l, 64)) {
        env.insert("LANG".into(), l);
    }
    if let Some(t) = host_tz.filter(|t| wire::value_ok(t, 64)) {
        env.insert("TZ".into(), t);
    }
    env.insert("NODE_ENV".into(), "production".into());
    env.insert(k2_core_app_id_env().into(), spec.service_id.clone());
    env.insert(super::process_engine::APP_NAME_ENV.into(), spec.app_id.clone());
    env.insert("K2_APP_DEPLOYMENT".into(), spec.deployment_id.clone());
    env.insert(super::bind_host::HOST_ENV.into(), super::bind_host::IN_CONTAINER.into());
    env.insert("K2_HOST".into(), "127.0.0.1".into());
    env.insert("K2_PORT".into(), wire::IN_WALL_GATEWAY_PORT.to_string());
    env.insert("K2_GATEWAY_URL".into(), super::gateway::in_wall_url());
    for (k, v) in super::origins::env_pairs(&spec.public_origins) {
        if wire::value_ok(&v, 32 * 1024) {
            env.insert(k.into(), v);
        }
    }
    env
}

/// The live Seed's manifest caps (the ceiling of the App's link pass):
/// its stored row first (the manifest K2 validated at build; an open-path
/// folder snapshot carries its manifest only there, and a `manifest.json`
/// that happens to sit in an agent's folder never sets caps), else the
/// Seed's own `manifest.json`.
pub(crate) fn seed_caps(seed_dir: &Path) -> Result<Vec<String>> {
    let hash = seed_dir.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::deploy::store::get_seed(&conn, &hash).map_err(|e| eng_err(codes::SEED_NOT_FOUND, e.to_string()))?
    };
    if let Some(row) = row {
        let m: k2_core::deploy::manifest::Manifest =
            serde_json::from_value(row.manifest).map_err(|e| eng_err(codes::MANIFEST_INVALID, format!("the Seed's stored manifest: {e}")))?;
        return Ok(m.caps);
    }
    let path = seed_dir.join(k2_core::deploy::manifest::MANIFEST_FILE);
    let text = std::fs::read_to_string(&path).map_err(|e| eng_err(codes::SEED_NOT_FOUND, format!("{}: {e}", path.display())))?;
    let m: k2_core::deploy::manifest::Manifest =
        serde_json::from_str(&text).map_err(|e| eng_err(codes::MANIFEST_INVALID, format!("the Seed's manifest: {e}")))?;
    Ok(m.caps)
}

/// Rotations reach the App through the engine (`pass-write` swaps the
/// file every instance of the App mounts).
pub(crate) fn deliver_for(app: &str) -> super::gateway::Deliver {
    let app = app.to_string();
    std::sync::Arc::new(move |raw: &str| {
        call(&Request::PassWrite { app: app.clone(), pass_hex: wire::hex_encode(raw.as_bytes()) }, None, Duration::from_secs(30))
            .map(|_| ())
            .map_err(|e| e.message)
    })
}

/// The link an installed App gets on `gw` (adopt after a daemon restart).
pub(crate) fn link_spec_for(app_id: &str, gw: u16) -> Option<super::gateway::LinkSpec> {
    let (app, seed) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let app = k2_core::deploy::store::get_app(&conn, app_id).ok().flatten()?;
        let seed = app.live_seed.as_deref().and_then(|h| k2_core::deploy::store::get_seed(&conn, h).ok().flatten());
        (app, seed)
    };
    let caps: Vec<String> = seed
        .and_then(|s| serde_json::from_value::<k2_core::deploy::manifest::Manifest>(s.manifest).ok())
        .map(|m| m.caps)
        .unwrap_or_default();
    let (caps, rooms, _) = super::gateway::link_policy(&caps, &app.owner_workspace);
    Some(super::gateway::LinkSpec { app_id: app.app_id, service_id: app.service_id, workspace_id: app.owner_workspace, port: gw, caps, rooms })
}

fn k2_core_app_id_env() -> &'static str {
    crate::vault::publish_env::APP_ID_ENV
}

/// Vault grants as Podman secrets. A name the wire refuses is dropped
/// (logged), never renamed.
pub fn secret_items(env: Vec<(String, String)>, files: Vec<(String, Vec<u8>)>) -> (Vec<SecretItem>, Vec<String>) {
    let mut out = Vec::new();
    let mut dropped = Vec::new();
    for (k, v) in env {
        if wire::env_name_ok(&k) && !k.starts_with("K2_") && !OWN.contains(&k.as_str()) {
            out.push(SecretItem { env: Some(k), file: None, value_hex: wire::hex_encode(v.as_bytes()) });
        } else {
            dropped.push(k);
        }
    }
    for (n, b) in files {
        if wire::secret_file_ok(&n) {
            out.push(SecretItem { env: None, file: Some(n), value_hex: wire::hex_encode(&b) });
        } else {
            dropped.push(n);
        }
    }
    (out, dropped)
}

/// With a database door (S21): every granted env secret that is a box
/// Postgres URL (`pg_choice::in_wall_dsn`) becomes its in-wall form, the
/// door at `127.0.0.1:5432` with `sslmode=disable`; inside the wall no
/// other port answers. The door routes by database name, so the in-wall
/// URL is the same on every cluster. Returns the env and the names it
/// moved (names only, for the App's log).
pub fn in_wall_db_env(env: Vec<(String, String)>) -> (Vec<(String, String)>, Vec<String>) {
    let mut moved = Vec::new();
    let out = env
        .into_iter()
        .map(|(k, v)| match super::pg_choice::in_wall_dsn(&v) {
            Some(w) if w != v => {
                moved.push(k.clone());
                (k, w)
            }
            _ => (k, v),
        })
        .collect();
    (out, moved)
}

/// The App's memory cap on the wire (MiB). `None` = no per-App cap (L1,
/// Rosson 2026-10-10, confirmed in Q4 2026-10-17: the 512 MiB default is
/// gone; the Apps slice's ceiling is the bound).
pub fn memory_cap_mib(limit_bytes: Option<i64>) -> Option<u64> {
    match limit_bytes {
        Some(b) if b > 0 => Some(((b as u64) / (1024 * 1024)).clamp(wire::MEMORY_MIB_BOUNDS.0, wire::MEMORY_MIB_BOUNDS.1)),
        _ => None,
    }
}

/// The process exception's cap: its system unit needs a number, so no
/// per-App cap means the largest the root helper takes (the Apps slice's
/// budget still bounds every App together, L1).
pub fn process_memory_mib(limit_bytes: Option<i64>) -> u64 {
    let (lo, hi) = k2_root_proto::apps::PROCESS_MEM_MIB;
    memory_cap_mib(limit_bytes).map(|m| m.clamp(lo, hi)).unwrap_or(hi)
}

/// Every container's resource lines (S17): the owner's cap if any, the
/// App's task limit and CPU weight, K2's open-files and log caps.
pub fn resources_for(spec: &AppSpec) -> wire::Resources {
    let d = wire::Resources::k2_default();
    wire::Resources {
        memory_mib: memory_cap_mib(spec.memory_limit_bytes),
        tasks: spec.wall.tasks.map(|t| t.clamp(wire::TASKS_BOUNDS.0, wire::TASKS_BOUNDS.1)).unwrap_or(d.tasks),
        nofile: d.nofile,
        cpu_weight: spec.wall.cpu_weight.map(|w| w.clamp(wire::CPU_WEIGHT_BOUNDS.0, wire::CPU_WEIGHT_BOUNDS.1)),
        log_bytes: d.log_bytes,
    }
}

// ── the engine ───────────────────────────────────────────────────────

#[derive(Default)]
pub struct GuardedEngine {
    /// deployment → (slot, gateway port) from `prepare`.
    prepared: Mutex<HashMap<String, (u64, u16)>>,
    /// unit → (when, answer): the supervisor asks every 250 ms.
    live: Mutex<HashMap<String, (Instant, Liveness)>>,
}

pub fn engine() -> &'static GuardedEngine {
    static E: OnceLock<GuardedEngine> = OnceLock::new();
    E.get_or_init(GuardedEngine::default)
}

fn app_id(spec_app: &str) -> Result<AppId> {
    AppId::parse(spec_app).ok_or_else(|| {
        eng_err(
            codes::APP_ID_INVALID,
            format!("App id '{spec_app}' doesn't fit the guarded engine (at most 32 characters, starting with a letter, no '--' and no trailing '-')"),
        )
    })
}

fn images_dir() -> PathBuf {
    k2_core::paths::k2_home().join("apps").join("images")
}

fn tmp_dir() -> PathBuf {
    k2_core::paths::k2_home().join("apps").join("tmp")
}

pub const SKOPEO: &str = "/usr/bin/skopeo";

/// The guarded base image on the engine (see [`ensure_base`]).
pub fn ensure_image() -> Result<String> {
    let base = base_image_for(std::env::consts::ARCH).ok_or_else(|| eng_err(codes::ENGINE_UNAVAILABLE, "no pinned base image for this CPU"))?;
    ensure_base(&base)
}

/// The open path's and the builds' image on the engine.
pub fn ensure_full_image() -> Result<String> {
    let base = full_image_for(std::env::consts::ARCH).ok_or_else(|| eng_err(codes::ENGINE_UNAVAILABLE, "no pinned base image for this CPU"))?;
    ensure_base(&base)
}

/// A pinned image on the engine: present, or fetched (skopeo, by digest,
/// as the daemon user) and streamed in.
pub fn ensure_base(base: &BaseImage) -> Result<String> {
    let image = base.local();
    let has = call(&Request::ImageHas { image: image.clone() }, None, Duration::from_secs(60))?;
    if has["present"] == true {
        return Ok(image);
    }
    let dir = images_dir();
    std::fs::create_dir_all(&dir).map_err(|e| eng_err(codes::ENGINE_UNAVAILABLE, format!("mkdir {}: {e}", dir.display())))?;
    let hex = base.digest.trim_start_matches("sha256:");
    let archive = dir.join(format!("{}-{}.oci.tar", base.name, &hex[..12]));
    if !archive.is_file() {
        if k2_core::airgap::enabled() {
            return Err(eng_err(
                codes::ENGINE_UNAVAILABLE,
                format!(
                    "air-gapped: put the base image archive at {} (skopeo copy {} oci-archive:<file>:{image}) and deploy again",
                    archive.display(),
                    base.remote()
                ),
            ));
        }
        if !Path::new(SKOPEO).exists() {
            return Err(eng_err(codes::ENGINE_UNAVAILABLE, concat!("skopeo is missing (box prep installs it: ", cli_name!(), " app box prepare)")));
        }
        let tmp = dir.join(format!(".fetch-{}.oci.tar", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let dest = format!("oci-archive:{}:{image}", tmp.display());
        // Anonymous: the base image is public and pinned by digest. Without
        // --src-no-creds skopeo reads /run/containers/<uid>/auth.json (no
        // XDG_RUNTIME_DIR here), and where root has run the distro's Podman
        // that folder is root's 0700: "permission denied", deploy failed
        // (Ubuntu 24.04 e2e, lane P).
        let out = k2_core::bg_proc::command(SKOPEO)
            .args(["copy", "--quiet", "--retry-times", "3", "--src-no-creds", &base.remote(), &dest])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", k2_core::paths::k2_home())
            .env("TMPDIR", &dir)
            .output()
            .map_err(|e| eng_err(codes::ENGINE_UNAVAILABLE, format!("skopeo: {e}")))?;
        if !out.status.success() {
            let _ = std::fs::remove_file(&tmp);
            return Err(eng_err(
                codes::ENGINE_UNAVAILABLE,
                format!("skopeo copy {}: {}", base.remote(), String::from_utf8_lossy(&out.stderr).trim()),
            ));
        }
        std::fs::rename(&tmp, &archive).map_err(|e| eng_err(codes::ENGINE_UNAVAILABLE, format!("place image archive: {e}")))?;
    }
    let len = std::fs::metadata(&archive).map_err(|e| eng_err(codes::ENGINE_UNAVAILABLE, e.to_string()))?.len();
    let mut f = std::fs::File::open(&archive).map_err(|e| eng_err(codes::ENGINE_UNAVAILABLE, e.to_string()))?;
    call(&Request::ImageLoad { image: image.clone(), len }, Some((&mut f, len)), Duration::from_secs(900))?;
    Ok(image)
}

/// The Seed on the engine: present, or tarred (links kept as links) and
/// streamed in.
pub fn ensure_seed(seed: &SeedRef) -> Result<()> {
    let has = call(&Request::SeedHas { hash: seed.hash.clone() }, None, Duration::from_secs(30))?;
    if has["present"] == true {
        return Ok(());
    }
    let dir = tmp_dir();
    std::fs::create_dir_all(&dir).map_err(|e| eng_err(codes::ENGINE_UNAVAILABLE, format!("mkdir {}: {e}", dir.display())))?;
    let tar_path = dir.join(format!("seed-{}-{}.tar", &seed.hash[..12.min(seed.hash.len())], std::process::id()));
    let res = (|| -> Result<()> {
        {
            let f = std::fs::File::create(&tar_path).map_err(|e| eng_err(codes::ENGINE_UNAVAILABLE, e.to_string()))?;
            let mut b = tar::Builder::new(f);
            b.follow_symlinks(false);
            b.mode(tar::HeaderMode::Deterministic);
            b.append_dir_all(".", &seed.path).map_err(|e| eng_err(codes::ENGINE_UNAVAILABLE, format!("tar the Seed: {e}")))?;
            b.into_inner().and_then(|f| f.sync_all()).map_err(|e| eng_err(codes::ENGINE_UNAVAILABLE, e.to_string()))?;
        }
        let len = std::fs::metadata(&tar_path).map_err(|e| eng_err(codes::ENGINE_UNAVAILABLE, e.to_string()))?.len();
        let mut f = std::fs::File::open(&tar_path).map_err(|e| eng_err(codes::ENGINE_UNAVAILABLE, e.to_string()))?;
        call(&Request::SeedPut { hash: seed.hash.clone(), len }, Some((&mut f, len)), Duration::from_secs(900)).map(|_| ())
    })();
    let _ = std::fs::remove_file(&tar_path);
    res
}

fn log_line(spec: &AppSpec, line: &str) {
    if let Some(p) = spec.log_path.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&spec.log_path) {
        let _ = writeln!(f, "[k2] {line}");
    }
}

/// The App's gateway rule (root helper, protocol 6). Without it the App
/// can't reach its gateway port at all (the table drops it): fail closed.
/// It carries the App's approved box services' host ports every time (the
/// helper replaces the App's list), so every re-apply keeps them.
pub fn install_gateway_rule(app: &str, gw: u16) -> std::result::Result<(), String> {
    let st = crate::root_helper::state();
    if !st.usable(k2_root_proto::version::APPS_MIN_PROTOCOL) {
        return Err("the root helper is older than protocol 6".into());
    }
    // 0.46.11 (protocol 15, prd-named-pg-clusters-v1 §9a): the App's own
    // database ports ride every install, for the per-App table. What was
    // sent is kept (`reach`), so a database change re-sends it live.
    let (box_ports, db) = super::reach::wanted(app, crate::sql::sysops::pgnamed_ok(&st));
    super::reach::send(&gateway_rule_argv(app, gw, &box_ports, db.as_deref()))?;
    super::reach::record(app, super::reach::Applied { gw, box_ports, db_ports: db });
    // The agents table names each App's cgroup: check it soon (review F1).
    crate::agent_isolation_nft::poke("an App started", crate::agent_isolation_nft::APP_CHECK_DELAY);
    Ok(())
}

/// `apps nft app <id> <gw> [<box port>…] [--db <port>…]`.
pub fn gateway_rule_argv(app: &str, gw: u16, box_ports: &[u16], db_ports: Option<&[u16]>) -> Vec<String> {
    let mut a: Vec<String> = vec!["apps".into(), "nft".into(), "app".into(), app.into(), gw.to_string()];
    a.extend(box_ports.iter().map(u16::to_string));
    if let Some(d) = db_ports {
        a.push("--db".into());
        a.extend(d.iter().map(u16::to_string));
    }
    a
}

pub fn remove_gateway_rule(app: &str) {
    super::reach::forget(app);
    let st = crate::root_helper::state();
    if st.usable(k2_root_proto::version::APPS_MIN_PROTOCOL) {
        let _ = crate::root_helper::call_text(&["apps".into(), "nft".into(), "app-remove".into(), app.into()], None);
    }
    crate::agent_isolation_nft::poke("an App stopped", crate::agent_isolation_nft::APP_CHECK_DELAY);
}

/// A walled deployment's output: its capped log file through the engine
/// (protocol 3, `logs`); a deployment a protocol-2 engine started logged
/// to the journal, which the root helper reads (`apps logs`).
pub fn logs(app: &str, deployment: &str, lines: u32) -> Result<String> {
    match call(&Request::Logs { app: app.into(), deployment: deployment.into(), lines: lines.clamp(1, wire::MAX_LOG_LINES) }, None, Duration::from_secs(90)) {
        Ok(v) => return Ok(v["text"].as_str().unwrap_or("").to_string()),
        Err(e) if e.code == "engine_not_found" => {}
        Err(e) => return Err(e),
    }
    journal_logs(app, deployment, lines)
}

/// The unit's journal (k2app is a system user, so journald files its lines
/// in the system journal), read by the root helper.
pub fn journal_logs(app: &str, deployment: &str, lines: u32) -> Result<String> {
    let st = crate::root_helper::state();
    if !st.usable(k2_root_proto::version::APPS_MIN_PROTOCOL) {
        return Err(eng_err(codes::ENGINE_UNAVAILABLE, "reading a guarded App's journal needs the root helper (protocol 6)"));
    }
    let out = crate::root_helper::call_text(&["apps".into(), "logs".into(), app.into(), deployment.into(), lines.clamp(1, 5000).to_string()], None)
        .map_err(|e| eng_err(codes::ENGINE_UNAVAILABLE, e))?;
    let v: Value = serde_json::from_str(&out).map_err(|_| eng_err(codes::ENGINE_UNAVAILABLE, "apps logs: not JSON"))?;
    Ok(fold_pasta_noise(v["text"].as_str().unwrap_or("")))
}

/// The one pasta line [`fold_pasta_noise`] folds (both parts must match).
const PASTA_SPLICED: &str = "(TCP connection (spliced)): ERROR on epoll_ctl(): No such file or directory";

/// Fold pasta's spliced-flow `epoll_ctl` ENOENT spam in a guarded App's
/// journal (field report 2026-10: Debian 13, Podman 5.4.2, its passt).
///
/// Why it is safe to fold: pasta splices loopback TCP between the App and
/// its `-T` forwards (the gateway link, the egress proxy, box services).
/// When both ends of a spliced flow close, pasta tears the flow down and
/// can then ask epoll to modify or drop a socket that is already out of
/// its epoll set; the kernel answers ENOENT and pasta logs it as an
/// ERROR. The flow is already gone and nothing is lost: it's log noise
/// from a race on closed flows (the passt versions Debian 13 ships), and a
/// busy App writes one per closed connection, burying its own output.
/// There is no pasta option that silences one message class without its
/// real errors (`--quiet` only drops informational ones), so K2 folds it
/// when it shows the log instead.
///
/// Only this exact line is folded: any other pasta error (another errno,
/// a non-spliced flow, a failed forward) stays as it is. The first one
/// stays verbatim; the rest become one `[k2]` line with the count.
pub fn fold_pasta_noise(text: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut hidden = 0usize;
    let mut first_at: Option<usize> = None;
    for line in text.lines() {
        if line.contains(PASTA_SPLICED) && line.contains("Flow ") {
            if first_at.is_none() {
                first_at = Some(out.len());
                out.push(line);
            } else {
                hidden += 1;
            }
            continue;
        }
        out.push(line);
    }
    let note = (hidden > 0).then(|| {
        format!(
            "[k2] {hidden} more pasta \"ERROR on epoll_ctl(): No such file or directory\" lines for closed spliced flows hidden \
             (a harmless pasta race when a loopback connection closes; other pasta errors are shown)"
        )
    });
    let mut s = String::with_capacity(text.len());
    for (i, l) in out.iter().enumerate() {
        s.push_str(l);
        s.push('\n');
        if Some(i) == first_at {
            if let Some(n) = &note {
                s.push_str(n);
                s.push('\n');
            }
        }
    }
    if !text.ends_with('\n') && s.ends_with('\n') && note.is_none() {
        s.pop();
    }
    s
}

/// Uninstall: every instance stopped; `purge` also deletes its data and
/// frees its id slot. Then the gateway rule goes.
pub fn remove_app(app: &str, purge: bool) -> Result<Value> {
    let v = call(&Request::RemoveApp { app: app.into(), data: purge }, None, Duration::from_secs(1200))?;
    remove_gateway_rule(app);
    super::box_service_routes::forget_live(app);
    super::db_door::forget_live(app);
    super::egress_proxy::stop(app);
    Ok(v)
}

/// The App's egress proxy port from an engine answer (`pxPort`, engine
/// protocol 2), or the one its gateway port implies.
pub fn proxy_port_of(answer: &Value, gw: Option<u16>) -> Option<u16> {
    answer["pxPort"]
        .as_u64()
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p != 0)
        .or_else(|| gw.and_then(k2_root_proto::apps::proxy_port_for_gateway))
}

/// Open the App's egress proxy listener (S15). Without it the App has no
/// way out at all (fail closed), so a failure is logged, never fatal.
pub fn ensure_proxy(app: &str, px: Option<u16>) -> std::result::Result<u16, String> {
    let px = px.ok_or_else(|| "no proxy port for this App's slot".to_string())?;
    if k2_root_proto::apps::PROXY_PORTS.lo > px || px > k2_root_proto::apps::PROXY_PORTS.hi {
        return Err(format!("proxy port {px} is outside {PRODUCT_NAME}'s proxy range"));
    }
    super::egress_proxy::ensure(app, px).map(|_| px)
}

/// What the label in the App's log says for a wall.
fn wall_word(w: Wall) -> &'static str {
    match w {
        Wall::Guarded => "guarded",
        Wall::Relaxed => "open (relaxed container)",
    }
}

impl GuardedEngine {
    /// `prepare` for either wall: the engine at protocol 3, the wall's
    /// image and the Seed on the engine, the App's slot and gateway port.
    pub(crate) fn prepare_with(&self, seed: &SeedRef, spec: &AppSpec, wall: Wall) -> Result<Prepared> {
        let app = app_id(&spec.app_id)?;
        remember_checked(&spec.deployment_id, require_protocol()?);
        let image = match wall {
            Wall::Guarded => ensure_image()?,
            Wall::Relaxed => ensure_full_image()?,
        };
        ensure_seed(seed)?;
        let t0 = Instant::now();
        let p = call(&Request::Prepare { app: app.as_str().into(), image, seed: seed.hash.clone() }, None, Duration::from_secs(960))?;
        let slot = p["slot"].as_u64().ok_or_else(|| eng_err(codes::ENGINE_UNAVAILABLE, "prepare gave no slot"))?;
        let gw = p["gwPort"].as_u64().and_then(|g| u16::try_from(g).ok()).ok_or_else(|| eng_err(codes::ENGINE_UNAVAILABLE, "prepare gave no gateway port"))?;
        log_line(spec, &format!("{}: slot {slot}, gateway port {gw}, id mapping warmed in {} ms", wall_word(wall), t0.elapsed().as_millis()));
        self.prepared.lock().unwrap_or_else(|e| e.into_inner()).insert(spec.deployment_id.clone(), (slot, gw));
        Ok(Prepared { workdir: seed.path.clone() })
    }

    /// `start` for either wall (S12 guarded, S13 relaxed): the gateway
    /// link and pass, granted secrets, box services and the egress proxy
    /// are the same; the relaxed container adds its own port inside and
    /// extra ports, and copies the code at start (the engine does).
    pub(crate) fn start_with(&self, spec: &AppSpec, p: &Prepared, port: u16, wall: Wall) -> Result<RunHandle> {
        let app = app_id(&spec.app_id)?;
        let word = wall_word(wall);
        if !wire::app_port_ok(port) {
            return Err(eng_err(codes::ENGINE_UNAVAILABLE, format!("port {port} is in {PRODUCT_NAME}'s reserved range")));
        }
        let (_, gw) = self
            .prepared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&spec.deployment_id)
            .ok_or_else(|| eng_err(codes::ENGINE_UNAVAILABLE, "start before prepare"))?;
        let seed_hash = spec_seed_hash(p).ok_or_else(|| eng_err(codes::SEED_NOT_FOUND, "the prepared Seed has no hash"))?;
        let (app_port, extra_ports) = match wall {
            Wall::Guarded => (None, Vec::new()),
            Wall::Relaxed => (spec.wall.app_port, spec.wall.extra_ports.clone()),
        };
        let mut env = guarded_env(spec, std::env::var("LANG").ok(), std::env::var("TZ").ok());
        // Box services: approved and held ones are forwarded into the wall;
        // the App's nft rule opens only the approved ones.
        let in_wall_port = app_port.unwrap_or(port);
        let (mut box_forwards, mut skipped) = super::box_service_routes::forwards_for(app.as_str(), in_wall_port);
        box_forwards.retain(|f| {
            let clash = extra_ports.contains(&f.app_port);
            if clash {
                skipped.push(format!("{} (in-wall port {} is one of the App's own ports)", f.host_port, f.app_port));
            }
            !clash
        });
        if !skipped.is_empty() {
            log_line(spec, &format!("{word}: box services not forwarded (refused port, or on one of the App's own ports): {}", skipped.join(", ")));
        }
        if !box_forwards.is_empty() {
            for (k, v) in super::box_service_routes::env_for(app.as_str(), false) {
                if box_forwards.iter().any(|f| v.ends_with(&format!(":{}", f.app_port))) {
                    env.insert(k, v);
                }
            }
            log_line(
                spec,
                &format!(
                    "{word}: box services in the wall: {} ({CLI_NAME} app box-service {})",
                    box_forwards.iter().map(|f| format!("127.0.0.1:{} -> host {}", f.app_port, f.host_port)).collect::<Vec<_>>().join(", "),
                    spec.app_id
                ),
            );
        }
        // S14: the App's gateway link and a fresh pass, before the App
        // starts (it may call K2 on boot). A redeploy keeps the listener.
        let (caps, rooms, dropped_caps) = super::gateway::link_policy(&seed_caps(&p.workdir)?, &spec.workspace_id);
        if !dropped_caps.is_empty() {
            log_line(spec, &format!("{word}: caps the App pass can't carry (owner widenings): {}", dropped_caps.join(", ")));
        }
        let had_link = super::gateway::port_of(app.as_str()).is_some();
        let link = super::gateway::LinkSpec {
            app_id: app.as_str().into(),
            service_id: spec.service_id.clone(),
            workspace_id: spec.workspace_id.clone(),
            port: gw,
            caps,
            rooms,
        };
        let pass = super::gateway::open(link, Some(deliver_for(app.as_str())))
            .map_err(|e| eng_err(codes::ENGINE_UNAVAILABLE, format!("the App's gateway link: {e}")))?;
        let close_new_link = || {
            if !had_link {
                super::gateway::close(app.as_str(), Some(&spec.service_id), true);
            }
        };
        // S21: the App's database door rides its proxy port, when the engine
        // that prepared this deployment renders it (`db-door`).
        let px_planned = k2_root_proto::apps::proxy_port_for_gateway(gw);
        let db_port = super::db_door::door_port_for(px_planned, checked_of(&spec.deployment_id).as_ref());
        let g = crate::vault::publish_env::granted(&spec.service_id, &spec.workspace_id, &p.workdir);
        let env_secrets = match db_port {
            Some(_) => {
                let (env, moved) = in_wall_db_env(g.env);
                if !moved.is_empty() {
                    log_line(spec, &format!("{word}: box database URLs point at the database door (127.0.0.1:5432 in the wall): {}", moved.join(", ")));
                }
                env
            }
            None => g.env,
        };
        let (secrets, dropped) = secret_items(env_secrets, g.files);
        if !dropped.is_empty() {
            log_line(spec, &format!("{word}: granted secrets not delivered (names the wall refuses): {}", dropped.join(", ")));
        }
        match db_port {
            Some(d) => log_line(spec, &format!("{word}: database door on 127.0.0.1:{} in the wall (host {d}; {CLI_NAME} app doctor {})", wire::IN_WALL_DB_PORT, spec.app_id)),
            None => log_line(spec, &format!("{word}: no database door (this box's App engine predates it: {CLI_NAME} app engine install)")),
        }
        let base = match wall {
            Wall::Guarded => base_image_for(std::env::consts::ARCH),
            Wall::Relaxed => full_image_for(std::env::consts::ARCH),
        }
        .ok_or_else(|| eng_err(codes::ENGINE_UNAVAILABLE, "no pinned base image for this CPU"))?;
        let s = StartSpec {
            app: app.as_str().into(),
            deployment: spec.deployment_id.clone(),
            seed: seed_hash,
            image: base.local(),
            wall,
            port,
            app_port,
            extra_ports,
            argv: spec.argv.clone(),
            env,
            resources: resources_for(spec),
            drain_secs: spec.drain_secs.min(600),
            secrets,
            pass_hex: Some(wire::hex_encode(pass.as_bytes())),
            io: k2_root_proto::apps::IoMax::from_column(spec.io_max_json.as_deref()),
            box_forwards,
            db_port,
        };
        if let Err(w) = wire::check_start(&s) {
            close_new_link();
            return Err(eng_err(codes::MANIFEST_INVALID, format!("the {word} engine can't run this: {w}")));
        }
        // S15: the App's egress proxy listens before the App starts, so a
        // request at boot finds it (same slot offset as the gateway port).
        // It is the database door's listener too (S21).
        match ensure_proxy(app.as_str(), px_planned) {
            Ok(px) => log_line(spec, &format!("{word}: egress proxy on 127.0.0.1:{px} ({CLI_NAME} app egress {})", spec.app_id)),
            Err(e) => log_line(spec, &format!("{word}: egress proxy not listening ({e}); the App has no egress until it is")),
        }
        let v = match call(&Request::Start(Box::new(s)), None, Duration::from_secs(1200)) {
            Ok(v) => v,
            Err(mut e) => {
                close_new_link();
                // Podman's and the OCI runtime's own words are in the unit's
                // journal, which only the root helper reads for k2app.
                if let Ok(t) = journal_logs(app.as_str(), &spec.deployment_id, 12) {
                    let t: String = t.trim().chars().rev().take(1500).collect::<Vec<_>>().into_iter().rev().collect();
                    if !t.is_empty() {
                        e.message.push_str(&format!("; the unit said: {t}"));
                    }
                }
                return Err(e);
            }
        };
        let unit = v["unit"].as_str().unwrap_or_default().to_string();
        super::box_service_routes::record_live(app.as_str(), &v);
        super::db_door::record_live(app.as_str(), &v);
        log_line(
            spec,
            &format!("{word} container {unit} started on 127.0.0.1:{port}{}; its output: {CLI_NAME} app logs {}", match app_port {
                Some(ap) if ap != port => format!(" (the App's port {ap} inside)"),
                _ => String::new(),
            }, spec.app_id),
        );
        if let Err(e) = install_gateway_rule(app.as_str(), gw) {
            log_line(spec, &format!("{word}: gateway rule not installed ({e}); the App can't reach {PRODUCT_NAME} until it is"));
        }
        // The engine's answer is the truth for the forward it rendered.
        if let Some(px) = proxy_port_of(&v, Some(gw)).filter(|p| Some(*p) != px_planned) {
            if let Err(e) = ensure_proxy(app.as_str(), Some(px)) {
                log_line(spec, &format!("{word}: egress proxy not listening ({e}); the App has no egress until it is"));
            }
        }
        Ok(RunHandle {
            app_id: spec.app_id.clone(),
            deployment_id: spec.deployment_id.clone(),
            port,
            pid: v["pid"].as_i64().and_then(|p| i32::try_from(p).ok()),
            engine_ref: format!("{}{unit}", ref_prefix(wall)),
        })
    }
}

/// `engine_ref` prefix per wall (`supervisor::engine_of` routes by it).
pub fn ref_prefix(w: Wall) -> &'static str {
    match w {
        Wall::Guarded => REF_PREFIX,
        Wall::Relaxed => RELAXED_REF_PREFIX,
    }
}

impl RuntimeEngine for GuardedEngine {
    fn isolation(&self) -> Isolation {
        Isolation::Container
    }

    fn caps(&self) -> EngineCaps {
        EngineCaps {
            separate_user: true,
            memory_limit: true,
            cpu_limit: false,
            read_only_seed: true,
            // Egress only through the App's own proxy (S15); the table
            // drops everything else.
            egress_gate: true,
            exec: true,
            adopt: true,
        }
    }

    fn prepare(&self, seed: &SeedRef, spec: &AppSpec) -> Result<Prepared> {
        self.prepare_with(seed, spec, Wall::Guarded)
    }

    fn start(&self, spec: &AppSpec, p: &Prepared, port: u16) -> Result<RunHandle> {
        self.start_with(spec, p, port, Wall::Guarded)
    }

    fn liveness(&self, h: &RunHandle) -> Liveness {
        let key = h.engine_ref.clone();
        if let Some((at, l)) = self.live.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
            if at.elapsed() < Duration::from_secs(2) {
                return *l;
            }
        }
        let l = match call(&Request::Liveness { app: h.app_id.clone(), deployment: h.deployment_id.clone() }, None, Duration::from_secs(15)) {
            Ok(v) => match v["state"].as_str() {
                Some("running") => Liveness::Running,
                Some("exited") => Liveness::Exited(v["code"].as_i64().and_then(|c| i32::try_from(c).ok())),
                _ => Liveness::Unknown,
            },
            Err(_) => Liveness::Unknown,
        };
        self.live.lock().unwrap_or_else(|e| e.into_inner()).insert(key, (Instant::now(), l));
        l
    }

    fn stop(&self, h: &RunHandle, grace: Duration) -> Result<()> {
        call(&Request::Stop { app: h.app_id.clone(), deployment: h.deployment_id.clone() }, None, grace + Duration::from_secs(180))?;
        self.live.lock().unwrap_or_else(|e| e.into_inner()).remove(&h.engine_ref);
        Ok(())
    }

    fn exec(&self, h: &RunHandle, argv: &[String], tty: bool) -> Result<ExecStream> {
        if tty {
            return Err(eng_err(codes::ENGINE_UNAVAILABLE, concat!("a terminal goes through exec_tty (", cli_name!(), " app shell)")));
        }
        let v = exec_once(&h.app_id, &h.deployment_id, argv, wire::EXEC_TIMEOUT_DEFAULT, None)?;
        Ok(ExecStream {
            exit_code: v["exitCode"].as_i64().and_then(|c| i32::try_from(c).ok()),
            output: v["output"].as_str().unwrap_or("").as_bytes().to_vec(),
        })
    }

    fn stats(&self, h: &RunHandle) -> Result<CgroupStats> {
        let v = call(&Request::Stats { app: h.app_id.clone(), deployment: h.deployment_id.clone() }, None, Duration::from_secs(15))?;
        // `cpuUsec` (0.46.4 trends) is a field an older engine build leaves
        // out: no CPU number, never a failure.
        Ok(CgroupStats { mem_current: v["memCurrent"].as_u64(), pids: v["pids"].as_u64(), cpu_usec: v["cpuUsec"].as_u64() })
    }

    fn adopt(&self) -> Result<Vec<RunHandle>> {
        if !cfg!(target_os = "linux") {
            return Ok(Vec::new());
        }
        // G15/A3: no socket is "nothing running" only when no engine is
        // installed; with one installed it is "not answering yet" and boot
        // waits instead of starting a second instance beside a survivor.
        if !Path::new(wire::SOCKET).exists() {
            if !engine_installed() {
                return Ok(Vec::new());
            }
            return Err(eng_err(codes::ENGINE_NOT_ANSWERING, format!("the App engine's socket {} isn't there yet", wire::SOCKET)));
        }
        let v = call(&Request::Adopt, None, Duration::from_secs(120))?;
        let mut out = Vec::new();
        for i in v["instances"].as_array().cloned().unwrap_or_default() {
            let (Some(app), Some(dep), Some(port), Some(unit)) =
                (i["app"].as_str(), i["deployment"].as_str(), i["port"].as_u64(), i["unit"].as_str())
            else {
                continue;
            };
            let Ok(port) = u16::try_from(port) else { continue };
            let gw = i["gwPort"].as_u64().and_then(|g| u16::try_from(g).ok());
            super::box_service_routes::record_live(app, &i);
            super::db_door::record_live(app, &i);
            if let Some(gw) = gw {
                // After a daemon restart the rule may point at an old inode.
                let _ = install_gateway_rule(app, gw);
                // S14: the link listener is the daemon's, so it re-opens;
                // the App gets a fresh pass (the one it holds stays valid
                // until it expires).
                if super::gateway::port_of(app).is_none() {
                    if let Some(spec) = link_spec_for(app, gw) {
                        let deliver = deliver_for(app);
                        match super::gateway::open(spec, Some(deliver.clone())).and_then(|raw| deliver(&raw)) {
                            Ok(()) => {}
                            Err(e) => k2_core::log_debug!("[apps] adopt {app}: gateway link: {e}"),
                        }
                    }
                }
            }
            // The proxy is the daemon's: re-open it for the running App.
            if let Err(e) = ensure_proxy(app, proxy_port_of(&i, gw)) {
                k2_core::log_debug!("[apps] {app}: egress proxy after adopt: {e}");
            }
            out.push(RunHandle {
                app_id: app.into(),
                deployment_id: dep.into(),
                port,
                pid: i["pid"].as_i64().and_then(|p| i32::try_from(p).ok()),
                // Relaxed and guarded instances come back from one engine;
                // the prefix routes each to its own `RuntimeEngine`.
                engine_ref: format!("{}{unit}", ref_prefix(serde_json::from_value::<Wall>(i["wall"].clone()).unwrap_or_default())),
            });
        }
        Ok(out)
    }
}

/// `Prepared.workdir` is the daemon's Seed folder, `<seeds>/<hash>`.
fn spec_seed_hash(p: &Prepared) -> Option<String> {
    let h = p.workdir.file_name()?.to_str()?.to_string();
    wire::seed_hash_ok(&h).then_some(h)
}

/// S28 one-shot exec into a guarded deployment's container (`k2 app
/// exec`): `{exitCode, timedOut, bytes, ms, output}` (output raw; the route
/// strips and frames it). `stdin` (0.46.11) goes as the request's body;
/// send it only to an engine with [`wire::FEATURE_EXEC_STDIN`]
/// ([`engine_has_feature`]): an older one refuses the request.
pub fn exec_once(app: &str, deployment: &str, argv: &[String], timeout_secs: u64, stdin: Option<&[u8]>) -> Result<Value> {
    if !cfg!(target_os = "linux") {
        return Err(eng_err(codes::ENGINE_UNAVAILABLE, "the guarded engine runs on Linux boxes only"));
    }
    exec_once_at(Path::new(wire::SOCKET), app, deployment, argv, timeout_secs, stdin)
}

/// [`exec_once`] against the engine at `socket`.
pub fn exec_once_at(socket: &Path, app: &str, deployment: &str, argv: &[String], timeout_secs: u64, stdin: Option<&[u8]>) -> Result<Value> {
    let req = Request::Exec {
        app: app.into(),
        deployment: deployment.into(),
        argv: argv.to_vec(),
        timeout_secs,
        stdin_len: stdin.map(|s| s.len() as u64),
    };
    let timeout = Duration::from_secs(timeout_secs + 30);
    match stdin {
        Some(s) => {
            let mut r: &[u8] = s;
            call_at(socket, &req, Some((&mut r, s.len() as u64)), timeout)
        }
        None => call_at(socket, &req, None, timeout),
    }
}

/// Does the engine list `feature` in its `version` answer? (An engine
/// update is a separate install from the daemon's: a box can run an older
/// engine for a while.)
pub fn engine_has_feature(feature: &str) -> Result<bool> {
    engine_version_e().map(|v| lists_feature(&v, feature))
}

/// [`engine_has_feature`] against the engine at `socket`.
pub fn engine_has_feature_at(socket: &Path, feature: &str) -> Result<bool> {
    call_at(socket, &Request::Version, None, Duration::from_secs(10)).map(|v| lists_feature(&v, feature))
}

fn lists_feature(version: &Value, feature: &str) -> bool {
    version["features"].as_array().is_some_and(|a| a.iter().any(|f| f.as_str() == Some(feature)))
}

/// S28 `k2 app shell`: ask the engine for a terminal; on `ok` the returned
/// stream carries `wire::tty` frames until the command exits.
#[cfg(unix)]
pub fn exec_tty_at(socket: &Path, app: &str, deployment: &str, argv: &[String], cols: u16, rows: u16) -> Result<std::os::unix::net::UnixStream> {
    use std::os::unix::net::UnixStream;
    let mut c = UnixStream::connect(socket)
        .map_err(|e| eng_err(codes::ENGINE_UNAVAILABLE, format!("the App engine isn't answering at {} ({e})", socket.display())))?;
    let _ = c.set_write_timeout(Some(Duration::from_secs(60)));
    let req = Request::ExecTty { app: app.into(), deployment: deployment.into(), argv: argv.to_vec(), cols, rows };
    let mut line = serde_json::to_vec(&req).map_err(|e| eng_err(codes::BAD_REQUEST, e.to_string()))?;
    line.push(b'\n');
    c.write_all(&line).map_err(|e| eng_err(codes::ENGINE_UNAVAILABLE, format!("engine write: {e}")))?;
    // The answer line, byte by byte: nothing of the frame stream after it
    // may be swallowed by a buffer.
    let _ = c.set_read_timeout(Some(Duration::from_secs(60)));
    let mut ans = Vec::new();
    let mut b = [0u8; 1];
    loop {
        match c.read(&mut b) {
            Ok(1) if b[0] == b'\n' => break,
            Ok(1) if ans.len() < 64 * 1024 => ans.push(b[0]),
            Ok(_) => return Err(eng_err(codes::ENGINE_UNAVAILABLE, "the App engine gave no answer")),
            Err(e) => return Err(eng_err(codes::ENGINE_UNAVAILABLE, format!("engine answer: {e}"))),
        }
    }
    let a: Answer = serde_json::from_slice(&ans).map_err(|_| eng_err(codes::ENGINE_UNAVAILABLE, "the App engine gave no answer"))?;
    if !a.ok {
        return Err(eng_err(code_of(a.code.as_deref()), format!("App engine: {}", a.message.unwrap_or_default())));
    }
    let _ = c.set_read_timeout(None);
    Ok(c)
}

#[cfg(unix)]
pub fn exec_tty(app: &str, deployment: &str, argv: &[String], cols: u16, rows: u16) -> Result<std::os::unix::net::UnixStream> {
    if !cfg!(target_os = "linux") {
        return Err(eng_err(codes::ENGINE_UNAVAILABLE, "the guarded engine runs on Linux boxes only"));
    }
    exec_tty_at(Path::new(wire::SOCKET), app, deployment, argv, cols, rows)
}

/// Is this handle the guarded engine's?
pub fn owns(h: &RunHandle) -> bool {
    h.engine_ref.starts_with(REF_PREFIX)
}

/// `GET /cli/app/box`'s view of the engine (doctor).
pub fn doctor_json() -> Value {
    match engine_version() {
        Ok(v) => json!({ "answering": true, "version": v["version"], "protocol": v["protocol"], "runtime": v["runtime"], "podman": v["podman"] }),
        Err(e) => json!({ "answering": false, "error": e }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test build answers what the test asked, whatever this box has; the
    /// `/boot-status` block follows it.
    #[test]
    fn a_test_can_say_whether_the_engine_is_installed() {
        use k2_core::test_env::EnvVar;
        {
            let _absent = EnvVar::set(TEST_ENGINE_ENV, "absent");
            assert!(!engine_installed());
            assert!(crate::apps::engine_heal::app_engine_json().is_none());
            assert_eq!(crate::apps::engine_heal::decorate_boot_status(serde_json::json!({})), serde_json::json!({}));
        }
        let _installed = EnvVar::set(TEST_ENGINE_ENV, "installed");
        assert!(engine_installed());
        assert!(crate::apps::engine_heal::app_engine_json().is_some());
    }

    fn spec() -> AppSpec {
        AppSpec {
            app_id: "acme-skin".into(),
            service_id: "6f1c0d7e-1111-4222-8333-944455556666".into(),
            workspace_id: "ws-1".into(),
            deployment_id: "d-0123456789ab".into(),
            isolation: Isolation::Container,
            argv: vec!["node".into(), "server.mjs".into()],
            env: [
                ("API_BASE".to_string(), "https://x".to_string()),
                ("K2_HOOK_TOKEN".to_string(), "stolen".to_string()),
                ("PATH".to_string(), "/evil".to_string()),
                ("NODE_OPTIONS".to_string(), "--inspect".to_string()),
                ("BAD-NAME".to_string(), "x".to_string()),
                ("HTTPS_PROXY".to_string(), "http://evil:1".to_string()),
                ("MULTI".to_string(), "a\nb".to_string()),
            ]
            .into_iter()
            .collect(),
            memory_limit_bytes: None,
            drain_secs: 30,
            io_max_json: None,
            devices: vec![],
            public_origins: vec![],
            data_dir: "/x/data".into(),
            cache_dir: "/x/cache".into(),
            home_dir: "/x/home".into(),
            log_path: "/x/log".into(),
            wall: Default::default(),
        }
    }

    #[test]
    fn env_is_the_manifest_plus_identity_and_the_link() {
        let e = guarded_env(&spec(), Some("C.UTF-8".into()), Some("bad\nzone".into()));
        assert_eq!(e["API_BASE"], "https://x");
        for never in ["K2_HOOK_TOKEN", "PATH", "NODE_OPTIONS", "BAD-NAME", "MULTI", "TZ", "HTTPS_PROXY"] {
            assert!(!e.contains_key(never), "{never}");
        }
        assert_eq!(e["K2_APP_ID"], "6f1c0d7e-1111-4222-8333-944455556666", "AR37: the service UUID");
        assert_eq!(e["K2_APP_NAME"], "acme-skin");
        assert_eq!(e["K2_HOST"], "127.0.0.1");
        assert_eq!(e["K2_PORT"], "8730", "inside the wall K2_PORT is the link, the same port for every App");
        assert_eq!(e["K2_GATEWAY_URL"], "http://127.0.0.1:8730");
        assert!(!e.contains_key("K2_PASS_FILE"), "the engine sets the pass file variable");
        assert_eq!(e["LANG"], "C.UTF-8");
        assert_eq!(e["NODE_ENV"], "production");
        assert!(!e.contains_key("K2_APP_ORIGIN") && !e.contains_key("K2_APP_ORIGINS"), "no public URL: unset");
    }

    #[test]
    fn pasta_spliced_flow_noise_folds_and_real_errors_stay() {
        let spam = |n: u32| format!("Oct 17 10:00:0{} box pasta[812]: Flow {n} (TCP connection (spliced)): ERROR on epoll_ctl(): No such file or directory", n % 10);
        let text = [
            "Oct 17 10:00:00 box node[900]: listening on 3000".to_string(),
            spam(41),
            spam(42),
            "Oct 17 10:00:02 box node[900]: GET / 200".to_string(),
            spam(43),
            "Oct 17 10:00:03 box pasta[812]: Flow 44 (TCP connection (spliced)): ERROR on epoll_ctl(): Bad file descriptor".to_string(),
            "Oct 17 10:00:03 box pasta[812]: Flow 45 (TCP connection): ERROR on epoll_ctl(): No such file or directory".to_string(),
            "Oct 17 10:00:04 box pasta[812]: Failed to bind port 8730".to_string(),
        ]
        .join("\n")
            + "\n";
        let out = fold_pasta_noise(&text);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 7, "8 lines in, two folded into one note: {out}");
        assert_eq!(lines[1], spam(41), "the first one stays verbatim");
        assert!(lines[2].starts_with("[k2] 2 more pasta"), "{out}");
        assert_eq!(lines[3], "Oct 17 10:00:02 box node[900]: GET / 200", "App output keeps its order");
        assert!(!out.contains("Flow 42") && !out.contains("Flow 43"), "{out}");
        for real in ["Bad file descriptor", "Flow 45 (TCP connection): ERROR", "Failed to bind port 8730"] {
            assert!(out.contains(real), "a real pasta error was hidden: {real}\n{out}");
        }
        // Nothing to fold: the text comes back unchanged.
        let plain = "a\nb";
        assert_eq!(fold_pasta_noise(plain), plain);
        assert_eq!(fold_pasta_noise(&format!("{}\n", spam(1))), format!("{}\n", spam(1)), "one alone stays");
    }

    #[test]
    fn env_carries_the_public_origins() {
        let mut s = spec();
        s.env.insert("K2_APP_ORIGIN".into(), "https://forged.example".into());
        // Only the label.
        s.public_origins = vec!["https://acme-skin.sewlab.k2.dev".into()];
        let e = guarded_env(&s, None, None);
        assert_eq!(e["K2_APP_ORIGIN"], "https://acme-skin.sewlab.k2.dev", "a manifest can't set it");
        assert_eq!(e["K2_APP_ORIGINS"], "https://acme-skin.sewlab.k2.dev");
        // A custom domain first, then the label.
        s.public_origins = vec!["https://jobs.example.com".into(), "https://acme-skin.sewlab.k2.dev".into()];
        let e = guarded_env(&s, None, None);
        assert_eq!(e["K2_APP_ORIGIN"], "https://jobs.example.com");
        assert_eq!(e["K2_APP_ORIGINS"], "https://jobs.example.com,https://acme-skin.sewlab.k2.dev");
    }

    #[test]
    fn secrets_become_items_and_bad_names_are_dropped() {
        let (items, dropped) = secret_items(
            vec![("STRIPE_KEY".into(), "sk_x".into()), ("K2_X".into(), "y".into()), ("PATH".into(), "z".into())],
            vec![("db.json".into(), b"{}".to_vec()), ("../shadow".into(), b"x".to_vec())],
        );
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].env.as_deref(), Some("STRIPE_KEY"));
        assert_eq!(wire::hex_decode(&items[0].value_hex).unwrap(), b"sk_x");
        assert_eq!(items[1].file.as_deref(), Some("db.json"));
        assert_eq!(dropped, vec!["K2_X", "PATH", "../shadow"]);
    }

    #[test]
    fn memory_and_base_image() {
        // L1 / Q4: no default cap; the owner's cap is passed through.
        assert_eq!(memory_cap_mib(None), None);
        assert_eq!(memory_cap_mib(Some(0)), None);
        assert_eq!(memory_cap_mib(Some(1 << 30)), Some(1024));
        assert_eq!(memory_cap_mib(Some(1)), Some(64));
        assert_eq!(process_memory_mib(None), 65_536, "the process unit needs a number: the helper's top");
        assert_eq!(process_memory_mib(Some(2 << 30)), 2048);
        let mut s = spec();
        let r = resources_for(&s);
        assert_eq!((r.memory_mib, r.tasks, r.nofile, r.cpu_weight), (None, 512, 4096, None));
        assert_eq!(r.node_heap_mib(), None);
        s.memory_limit_bytes = Some(1 << 30);
        s.wall.tasks = Some(1_000_000);
        s.wall.cpu_weight = Some(300);
        let r = resources_for(&s);
        assert_eq!((r.memory_mib, r.tasks, r.cpu_weight, r.node_heap_mib()), (Some(1024), 65_536, Some(300), Some(512)));
        assert!(r.check().is_ok());
        let f = full_image_for("x86_64").unwrap();
        assert_eq!(f.local(), "localhost/k2-base/node24-full:7f7f17f77302");
        assert!(wire::image_ok(&f.local()) && wire::image_ok(&full_image_for("aarch64").unwrap().local()));
        assert!(full_image_for("riscv64").is_none());
        assert_eq!(ref_prefix(Wall::Guarded), "podman:");
        assert_eq!(ref_prefix(Wall::Relaxed), "relaxed:");
        let b = base_image_for("x86_64").unwrap();
        assert_eq!(b.local(), "localhost/k2-base/node24:ec857ea6bb60");
        assert!(wire::image_ok(&b.local()));
        assert!(b.remote().starts_with("docker://docker.io/library/node@sha256:"));
        assert!(wire::image_ok(&base_image_for("aarch64").unwrap().local()));
        assert!(base_image_for("riscv64").is_none());
        assert_eq!(code_of(Some("caller_not_daemon")), "engine_caller_refused");
        // S15: the proxy port from the engine's answer, else the gateway's offset.
        assert_eq!(proxy_port_of(&json!({"pxPort": 38_905}), Some(38_601)), Some(38_905));
        assert_eq!(proxy_port_of(&json!({"pxPort": 0}), Some(38_601)), Some(38_901), "a protocol-1 state file");
        assert_eq!(proxy_port_of(&json!({}), Some(38_601)), Some(38_901));
        assert_eq!(proxy_port_of(&json!({}), None), None);
        assert!(ensure_proxy("x", None).is_err());
        assert!(ensure_proxy("x", Some(38_601)).unwrap_err().contains("outside"));
        assert_eq!(code_of(Some("podman_failed")), codes::ENGINE_UNAVAILABLE);
    }

    /// The client against a stub engine on a temp socket: request line,
    /// streamed body, answer mapping.
    #[cfg(unix)]
    #[test]
    fn client_speaks_the_wire() {
        use std::os::unix::net::UnixListener;
        // Short path: a Unix socket path is at most ~104 bytes on macOS.
        let d = std::path::PathBuf::from(format!("/tmp/k2gt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let sock = d.join("e.sock");
        let l = UnixListener::bind(&sock).unwrap();
        let t = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..2 {
                let (c, _) = l.accept().unwrap();
                let mut r = BufReader::new(c.try_clone().unwrap());
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                let req: Request = serde_json::from_str(line.trim()).unwrap();
                let mut w = c;
                match &req {
                    Request::SeedPut { len, .. } => {
                        let mut b = vec![0u8; *len as usize];
                        r.read_exact(&mut b).unwrap();
                        seen.push(b);
                        w.write_all(b"{\"ok\":true,\"data\":{\"stored\":true}}\n").unwrap();
                    }
                    _ => w.write_all(b"{\"ok\":false,\"code\":\"caller_not_daemon\",\"message\":\"nope\"}\n").unwrap(),
                }
            }
            seen
        });
        let body = b"tarbytes";
        let v = call_at(&sock, &Request::SeedPut { hash: "a".repeat(64), len: 8 }, Some((&mut &body[..], 8)), Duration::from_secs(5)).unwrap();
        assert_eq!(v["stored"], true);
        let e = call_at(&sock, &Request::Adopt, None, Duration::from_secs(5)).unwrap_err();
        assert_eq!(e.code, "engine_caller_refused");
        assert!(e.message.contains("nope"));
        assert_eq!(t.join().unwrap(), vec![body.to_vec()]);
        let gone = call_at(&d.join("none.sock"), &Request::Version, None, Duration::from_secs(1)).unwrap_err();
        assert_eq!(gone.code, codes::ENGINE_NOT_ANSWERING, "A4: no socket is K2's fault, coded so");
        assert!(gone.message.contains(&format!("{CLI_NAME} app engine install")), "{}", gone.message);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
