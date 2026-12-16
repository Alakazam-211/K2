//! Daemon-side TLS material for K2 Connect end-to-end encryption
//! (PRD `k2-connect-e2e-encryption.md` §4 Option A, §6 cert broker).
//!
//! In Option A the **daemon** — not the relay — terminates TLS for the
//! user's `<sub>.k2.dev` subdomain, so the relay only ever carries
//! ciphertext. That requires three pieces, all owned here:
//!
//!   1. an ECDSA P-256 **keypair**, persisted 0600 at `~/.k2/tunnel-key.pem`
//!      and reused across boots (the private key NEVER leaves the daemon);
//!   2. a **CSR** for the SANs `<sub>.k2.dev` + `*.<sub>.k2.dev` (the
//!      per-user wildcard covers every nested Pro subdomain) — this is what
//!      the future control-plane ACME broker (§6) signs;
//!   3. for the **Phase-0 spike only**, a **self-signed cert** for those
//!      same SANs so the rustls listener works end-to-end *locally* before
//!      the broker exists.
//!
//! ## The broker seam
//!
//! [`load_or_provision_cert`] is the single seam the later broker task
//! swaps. Today it self-signs; tomorrow it will POST the CSR over the
//! authenticated control-plane channel and install the returned
//! broker-issued cert. **The rustls listener calls only
//! [`load_or_provision_cert`] / [`server_config`] — it never knows whether
//! the cert is self-signed or broker-issued**, so the swap touches this
//! file and nothing in `k2-daemon`.

use std::fs;
use std::path::{Path, PathBuf};

use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair, SanType};

/// Directory holding the tunnel TLS material (`~/.k2/`). Honors `$HOME`
/// so tests can redirect it to a tempdir (matches `config::config_dir`).
fn k2_dir() -> PathBuf {
    crate::paths::k2_home()
}

/// Path to the persisted ECDSA P-256 private key (PEM, 0600).
pub fn key_path() -> PathBuf {
    k2_dir().join("tunnel-key.pem")
}

/// Path to the installed leaf cert (PEM). In the spike this is the
/// self-signed cert; the broker task will overwrite it with the
/// LE/GTS-issued chain — same path, same listener.
pub fn cert_path() -> PathBuf {
    k2_dir().join("tunnel-cert.pem")
}

/// Path to the file the daemon publishes its rustls HTTPS-listener port
/// into (`~/.k2/tunnel-https.port`). The tunnel connector reads this when
/// E2E is on so frpc's `localPort` targets the daemon's TLS listener
/// rather than its cleartext HTTP port. Mirrors `~/.k2/daemon.port`.
pub fn https_port_path() -> PathBuf {
    k2_dir().join("tunnel-https.port")
}

/// Publish the daemon's chosen HTTPS-listener port for the connector to
/// read. Written via tmp+rename so a reader never sees a half-written
/// value. Called by the daemon right after it binds the rustls listener.
pub fn publish_https_port(port: u16) -> Result<(), String> {
    let dir = k2_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let path = https_port_path();
    let tmp = dir.join(format!("tunnel-https.port.tmp.{}", std::process::id()));
    fs::write(&tmp, port.to_string().as_bytes())
        .map_err(|e| format!("write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename into place {}: {e}", path.display())
    })
}

/// The STICKY record of the E2E listener's port (`~/.k2/tunnel-https.sticky-port`).
///
/// Unlike [`https_port_path`] (cleared whenever the accept loop dies so a
/// reader never trusts a dead port), this file is never cleared: it is what
/// the NEXT bind tries first, so the tunnel TLS port stays the same across
/// a listener re-bind, a subdomain switch and a daemon restart (runtime
/// stage H, vs-live AR3/K37). frpc's `localPort` therefore stays valid when
/// the daemon comes back, and an adopted frpc keeps working.
pub fn https_sticky_port_path() -> PathBuf {
    k2_dir().join("tunnel-https.sticky-port")
}

/// The sticky record of the tunnel-ingress listener's port (E2E off: frpc's
/// cleartext `localPort`; E2E on: the decrypted splice target).
pub fn ingress_sticky_port_path() -> PathBuf {
    k2_dir().join("tunnel-ingress.sticky-port")
}

/// Bind a loopback listener, preferring the port recorded in `sticky`, and
/// record the port actually bound. Returns `(listener, port, reused)`.
///
/// The port is taken only when it is free (`bind` succeeds); a port held by
/// something else falls back to a kernel-assigned one, which then becomes
/// the new sticky port. The listener is returned blocking (callers set
/// non-blocking before handing it to tokio).
pub fn claim_sticky_loopback(
    sticky: &Path,
) -> Result<(std::net::TcpListener, u16, bool), String> {
    // A listener being retired (re-bind, subdomain switch) closes its
    // socket when its aborted accept task finishes, a moment after the
    // abort: retry the sticky port briefly before giving it up.
    let mut claimed = crate::port_claim::claim_port(sticky)
        .ok_or_else(|| "bind a loopback port: no port available".to_string())?;
    if !claimed.reused && crate::port_claim::read_port_file(sticky).is_some() {
        for _ in 0..20 {
            std::thread::sleep(std::time::Duration::from_millis(25));
            if let Some(again) = crate::port_claim::claim_port(sticky) {
                if again.reused {
                    claimed = again;
                    break;
                }
            }
        }
    }
    write_port_file(sticky, claimed.port)?;
    Ok((claimed.listener, claimed.port, claimed.reused))
}

/// Write `port` to `path` via tmp+rename (0600 on unix).
pub fn write_port_file(path: &Path, port: u16) -> Result<(), String> {
    let dir = path
        .parent()
        .ok_or_else(|| format!("{} has no parent", path.display()))?;
    fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "port".into());
    let tmp = dir.join(format!("{name}.tmp.{}", std::process::id()));
    fs::write(&tmp, port.to_string().as_bytes())
        .map_err(|e| format!("write {}: {e}", tmp.display()))?;
    let _ = restrict_mode(&tmp);
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename into place {}: {e}", path.display())
    })
}

/// Read the daemon's published HTTPS-listener port, if any. `None` when the
/// file is absent (E2E listener never started) or unparsable.
pub fn read_https_port() -> Option<u16> {
    let raw = fs::read_to_string(https_port_path()).ok()?;
    raw.trim().parse::<u16>().ok().filter(|p| *p != 0)
}

/// Remove the published HTTPS-listener port file (best-effort).
///
/// Called when the E2E accept loop dies or the daemon is about to re-bind so
/// readers do not treat a **dead** port as live. Idempotent if the file is
/// already gone.
pub fn clear_https_port() {
    let path = https_port_path();
    let _ = fs::remove_file(&path);
}

/// Signature of the daemon-registered "ensure the E2E HTTPS listener is up"
/// hook. Given the daemon's cleartext HTTP port, it must (idempotently)
/// obtain/install the per-subdomain cert, bind + spawn the rustls listener if
/// it isn't already running, publish the HTTPS port, and return it — or a
/// loud error string if issuance/bind failed. Blocking is fine; the connector
/// calls it from a `spawn_blocking` worker.
pub type EnsureHttpsListener = dyn Fn(u16) -> Result<u16, String> + Send + Sync + 'static;

/// Process-wide hook the daemon installs at boot so the (k2-core) tunnel
/// connector can demand the (k2-daemon) E2E HTTPS listener on first connect
/// without a layering inversion. `None` in a headless/library context with no
/// daemon — callers then fall back to reading the published port.
static ENSURE_HTTPS_LISTENER: std::sync::OnceLock<Box<EnsureHttpsListener>> =
    std::sync::OnceLock::new();

/// Register the daemon's "ensure HTTPS listener" hook. Idempotent-by-first-
/// write (a second registration is ignored) — the daemon calls this once at
/// boot. See [`ensure_https_port`].
pub fn register_ensure_https_listener(hook: Box<EnsureHttpsListener>) {
    let _ = ENSURE_HTTPS_LISTENER.set(hook);
}

/// Signature of the daemon-registered "retire the E2E listener" hook (the
/// tunnel-identity-changed path, 0.45.2). Given the subdomain the listener
/// SHOULD serve now (`None` = no listener wanted: E2E off, no subdomain,
/// released), the daemon stops its listener and cert renewer when they
/// serve any other name, and returns that old name. `None` when there was
/// nothing to stop.
pub type RetireHttpsListener = dyn Fn(Option<&str>) -> Option<String> + Send + Sync + 'static;

static RETIRE_HTTPS_LISTENER: std::sync::OnceLock<Box<RetireHttpsListener>> =
    std::sync::OnceLock::new();

/// Register the daemon's "retire the E2E listener" hook (first write wins,
/// like [`register_ensure_https_listener`]).
pub fn register_retire_https_listener(hook: Box<RetireHttpsListener>) {
    let _ = RETIRE_HTTPS_LISTENER.set(hook);
}

/// Stop the daemon's E2E listener (and its cert renewer) unless it already
/// serves `desired`. Returns the subdomain of the listener that was
/// stopped. A library/test context with no daemon hook has no listener,
/// so this is a no-op there.
pub fn retire_https_listener_unless(desired: Option<&str>) -> Option<String> {
    RETIRE_HTTPS_LISTENER.get().and_then(|hook| hook(desired))
}

/// Ensure the daemon's E2E HTTPS listener is up and return its port, so a
/// tunnel start on the E2E (now-default) path can obtain-then-serve rather
/// than erroring when the port was never published.
///
/// Resolution order:
///   1. If the daemon registered an ensure-hook ([`register_ensure_https_listener`]),
///      call it — it (idempotently) provisions the cert + spawns the listener
///      if needed and returns the live port. This is the robust first-connect
///      path: a brand-new subdomain configured AFTER boot still gets a cert +
///      listener on demand instead of failing.
///   2. Otherwise (no hook — e.g. a library/test context), fall back to the
///      already-published port from [`read_https_port`].
///
/// `Err` (issuance/bind failure, or no hook AND no published port) is returned
/// loud — the caller must NOT silently forward cleartext to the HTTP port.
pub fn ensure_https_port(http_port: u16) -> Result<u16, String> {
    if let Some(hook) = ENSURE_HTTPS_LISTENER.get() {
        return hook(http_port);
    }
    read_https_port().ok_or_else(|| {
        "E2E is enabled but the daemon's HTTPS listener is not running and no \
         on-demand listener hook is registered (~/.k2/tunnel-https.port missing) \
         — refusing to start the tunnel against the cleartext HTTP port (would \
         leak plaintext to the relay)."
            .to_string()
    })
}

/// The two SANs every K2 Connect cert covers for a subdomain `sub`:
/// the apex `<sub>.k2.dev` and the per-user wildcard `*.<sub>.k2.dev`
/// (so one cert covers all of the user's nested Pro subdomains).
///
/// The zone is the box's own ([`super::names::box_zone`]): the build's
/// zone, or our other zone when the held names list is there (a K5 box
/// that kept its k2.dev names keeps its k2.dev certificate).
pub fn sans_for(subdomain: &str) -> Vec<String> {
    sans_in(subdomain, &super::names::box_zone())
}

/// [`sans_for`] under `zone`.
pub fn sans_in(subdomain: &str, zone: &str) -> Vec<String> {
    let sub = subdomain.trim();
    vec![format!("{sub}.{zone}"), format!("*.{sub}.{zone}")]
}

#[cfg(unix)]
fn restrict_mode(file: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(file, fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("chmod 0600 {}: {e}", file.display()))
}

#[cfg(not(unix))]
fn restrict_mode(_file: &Path) -> Result<(), String> {
    Ok(())
}

/// Load the persisted keypair, or generate + persist a fresh ECDSA P-256
/// one at [`key_path`] (0600) and return it. Reused across boots so the
/// daemon's identity — and thus the cert the broker signs — is stable.
///
/// Fails loud: an unreadable/malformed key file is an error (we never
/// silently regenerate over a key that might already be certified — that
/// would orphan a live cert).
pub fn load_or_generate_keypair() -> Result<KeyPair, String> {
    let path = key_path();
    let load = || -> Result<KeyPair, String> {
        let pem = fs::read_to_string(&path)
            .map_err(|e| format!("read tunnel key {}: {e}", path.display()))?;
        KeyPair::from_pem(&pem).map_err(|e| format!("parse tunnel key {}: {e}", path.display()))
    };
    if path.exists() {
        return load();
    }
    // One first key, ever: two first uses at once (threads of one daemon
    // share a pid, so a pid-named temp was shared too and one rename lost
    // with ENOENT) must agree on the same key. Threads take a lock; across
    // processes the key goes in with a hard link, which never replaces a
    // key another writer put there first, and the loser loads that one.
    static GEN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _g = GEN.lock().unwrap_or_else(|p| p.into_inner());
    if path.exists() {
        return load();
    }

    // Fresh keypair. rcgen's default algorithm for a plain `generate()` is
    // ECDSA P-256 / SHA-256 (PKCS_ECDSA_P256_SHA256) — exactly the curve
    // the PRD calls for; we pin it explicitly so a future rcgen default
    // change can't silently swap the algorithm.
    let key_pair = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
        .map_err(|e| format!("generate ECDSA P-256 keypair: {e}"))?;

    let dir = k2_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    // A whole temp file first (a crash mid-write never leaves a half key),
    // named for this attempt alone.
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let tmp = dir.join(format!("tunnel-key.pem.tmp.{}.{nanos}", std::process::id()));
    fs::write(&tmp, key_pair.serialize_pem().as_bytes())
        .map_err(|e| format!("write {}: {e}", tmp.display()))?;
    restrict_mode(&tmp)?;
    let linked = fs::hard_link(&tmp, &path);
    let _ = fs::remove_file(&tmp);
    match linked {
        Ok(()) => {
            restrict_mode(&path)?;
            Ok(key_pair)
        }
        // Another process put its key there first: that one is the key.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => load(),
        Err(e) => Err(format!("put the tunnel key in place {}: {e}", path.display())),
    }
}

/// Build a PEM CSR for `subdomain`'s SANs, signed by `key_pair`. This is
/// the artifact the control-plane ACME broker (§6) will sign; in the spike
/// it's also fed to [`self_sign`] so the listener works without a broker.
///
/// The CSR carries BOTH SANs (`<sub>.k2.dev` + `*.<sub>.k2.dev`); the CN
/// is set to the apex so older verifiers that still read CN see a sane
/// value. Fails loud on an empty subdomain — a CSR with no host is useless
/// and would mask a misconfigured tunnel.
pub fn build_csr_pem(subdomain: &str, key_pair: &KeyPair) -> Result<String, String> {
    let sub = subdomain.trim();
    if sub.is_empty() {
        return Err(
            "cannot build a tunnel CSR with an empty subdomain — \
             select/claim a subdomain first"
                .to_string(),
        );
    }
    let params = csr_params(sub)?;
    // serialize_request consumes the SAN/DN we set and signs with the key.
    let csr = params
        .serialize_request(key_pair)
        .map_err(|e| format!("serialize CSR: {e}"))?;
    csr.pem().map_err(|e| format!("encode CSR PEM: {e}"))
}

/// Shared `CertificateParams` for both the CSR and the spike self-signed
/// cert, so they carry the IDENTICAL SAN set (the broker signs exactly the
/// SANs the listener will serve).
fn csr_params(sub: &str) -> Result<CertificateParams, String> {
    let sans = sans_for(sub);
    csr_params_for(&sans[0], &sans)
}

/// `CertificateParams` with common name `cn` and the DNS SANs `sans`, in
/// that order. The k2.dev path ([`csr_params`]) and the per-zone path
/// ([`super::zone_certs`]) both build their CSRs here.
pub(crate) fn csr_params_for(cn: &str, sans: &[String]) -> Result<CertificateParams, String> {
    let mut params = CertificateParams::default();
    let mut san_types = Vec::with_capacity(sans.len());
    for name in sans {
        san_types.push(
            SanType::DnsName(
                name.clone()
                    .try_into()
                    .map_err(|e| format!("invalid DNS SAN {name:?}: {e}"))?,
            ),
        );
    }
    params.subject_alt_names = san_types;

    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, cn.to_string());
    params.distinguished_name = dn;
    Ok(params)
}

/// **Spike-only.** Self-sign a leaf cert for `subdomain`'s SANs with
/// `key_pair`, returning the cert PEM. Lets the rustls listener stand up
/// end-to-end locally before the ACME broker exists. The broker task
/// replaces the call site in [`load_or_provision_cert`] — this stays as a
/// dev/test fallback.
pub fn self_sign(subdomain: &str, key_pair: &KeyPair) -> Result<String, String> {
    let sub = subdomain.trim();
    if sub.is_empty() {
        return Err("cannot self-sign a tunnel cert with an empty subdomain".to_string());
    }
    let params = csr_params(sub)?;
    let cert = params
        .self_signed(key_pair)
        .map_err(|e| format!("self-sign tunnel cert: {e}"))?;
    Ok(cert.pem())
}

/// **THE BROKER SEAM.** Return the cert+key PEM pair the rustls listener
/// should serve for `subdomain`, provisioning via the cert broker if needed.
///
/// ## The real path (default): broker-issued
///
/// 1. load the persisted key (or generate it);
/// 2. if `~/.k2/tunnel-cert.pem` already holds a chain for this subdomain
///    that has NOT expired, reuse it — also inside the renewal window (the
///    daemon's renewer renews it in the background; a failed renewal must
///    never take a still-valid cert out of service, 0.46.2);
/// 3. otherwise POST the CSR ([`build_csr_pem`]) to the control-plane
///    `/cert` broker ([`super::cert_broker::provision_via_broker`]) and
///    install the returned publicly-trusted chain.
///
/// A broker-unreachable / broker-error on this path is a **LOUD error** — we
/// NEVER silently fall back to cleartext or to a self-signed cert clients
/// won't trust (that would defeat E2E). The error is the broker's typed
/// failure, stringified.
///
/// ## The spike path (opt-in): self-signed
///
/// Only when `K2_E2E_SELF_SIGNED=1` (an explicit dev/spike escape hatch) do
/// we self-sign locally so the listener can stand up without a live broker.
/// This stays for local development; production is always broker-issued.
///
/// The listener only ever calls this fn + [`server_config`], so neither
/// branch is visible to `k2-daemon`. Returns `(cert_pem, key_pem)`.
pub fn load_or_provision_cert(subdomain: &str) -> Result<(String, String), String> {
    if super::cert_broker::self_signed_mode() {
        return load_or_provision_self_signed(subdomain);
    }
    load_or_provision_broker(subdomain)
}

/// Real path: prefer an installed broker-issued cert that's still fresh,
/// else (re)provision via the broker. See [`load_or_provision_cert`].
fn load_or_provision_broker(subdomain: &str) -> Result<(String, String), String> {
    let key_pair = load_or_generate_keypair()?;
    let key_pem = key_pair.serialize_pem();

    let cert_file = cert_path();
    if cert_file.exists() {
        let cert_pem = fs::read_to_string(&cert_file)
            .map_err(|e| format!("read tunnel cert {}: {e}", cert_file.display()))?;
        if cert_pem.trim().is_empty() {
            return Err(format!(
                "tunnel cert {} is empty — delete it to re-provision",
                cert_file.display()
            ));
        }
        // Reuse only if it's a real cert that (a) COVERS this subdomain's
        // SANs and (b) isn't near expiry. (a) is the subdomain-rename case:
        // after a subdomain rename the installed old-name cert was fresh for months,
        // so an expiry-only check kept serving it under the new name and
        // every browser flagged the site (live bug on a customer box,
        // 2026-07-07). Wrong-name or unparseable falls through to a fresh
        // broker request, same as near-expiry.
        //
        // The names are this box's own zone ([`sans_for`]): load the stored
        // names list first, so at a daemon start (before any relay refresh)
        // a box that kept its names in our other zone keeps serving its
        // cert for them instead of asking the broker for the build's zone.
        super::names::ensure_loaded();
        if !super::cert_broker::cert_covers(&cert_pem, &sans_for(subdomain)) {
            crate::log_debug!(
                "[tunnel/tls] installed cert does not cover {subdomain} \
                 (subdomain changed?) — requesting a fresh broker-issued chain"
            );
        } else if !super::cert_broker::cert_needs_renewal(
            &cert_pem,
            super::cert_broker::RENEWAL_WINDOW,
            super::cert_broker::now_unix(),
        ) {
            return Ok((cert_pem, key_pem));
        } else if !super::cert_broker::cert_expired(&cert_pem, super::cert_broker::now_unix()) {
            // Inside the renewal window but still valid: SERVE IT. Renewal
            // is the daemon renewer's job (it checks at once, then retries
            // with backoff). Before 0.46.2 this path called the broker
            // inline and a failed ACME order kept the tunnel and the E2E
            // listener down for a cert with weeks left (a server was dark
            // for 14 minutes that way).
            let left_days = super::cert_broker::cert_not_after(&cert_pem)
                .map(|na| (na - super::cert_broker::now_unix()) / 86_400)
                .unwrap_or(0);
            crate::log_debug!(
                "[tunnel/tls] WARN: installed cert for {subdomain} is within the renewal \
                 window ({left_days}d left) — serving it now; the renewer requests a \
                 fresh broker-issued chain in the background"
            );
            return Ok((cert_pem, key_pem));
        } else {
            crate::log_debug!(
                "[tunnel/tls] installed cert for {subdomain} has expired — requesting a \
                 fresh broker-issued chain (no usable cert until it is issued)"
            );
        }
    }

    // No usable cert → the real issuance path. Fail loud on any broker error.
    let (cert_pem, key_pem) = super::cert_broker::provision_via_broker(subdomain)
        .map_err(|e| e.to_string())?;
    Ok((cert_pem, key_pem))
}

/// Spike path: reuse an existing self-signed cert or mint a fresh one.
/// Only reachable via `K2_E2E_SELF_SIGNED=1`. See [`load_or_provision_cert`].
fn load_or_provision_self_signed(subdomain: &str) -> Result<(String, String), String> {
    let key_pair = load_or_generate_keypair()?;
    let key_pem = key_pair.serialize_pem();

    let cert_file = cert_path();
    if cert_file.exists() {
        let cert_pem = fs::read_to_string(&cert_file)
            .map_err(|e| format!("read tunnel cert {}: {e}", cert_file.display()))?;
        if cert_pem.trim().is_empty() {
            return Err(format!(
                "tunnel cert {} is empty — delete it to re-provision",
                cert_file.display()
            ));
        }
        // Same subdomain-rename guard as the broker path: a cached
        // self-signed cert for the OLD name must not be reused — fall
        // through and mint a fresh one for the current SANs.
        if super::cert_broker::cert_covers(&cert_pem, &sans_for(subdomain)) {
            return Ok((cert_pem, key_pem));
        }
        crate::log_debug!(
            "[tunnel/tls] cached self-signed cert does not cover {subdomain} \
             (subdomain changed?) — minting a fresh one"
        );
    }

    let cert_pem = self_sign(subdomain, &key_pair)?;
    let dir = k2_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let tmp = dir.join(format!("tunnel-cert.pem.tmp.{}", std::process::id()));
    fs::write(&tmp, cert_pem.as_bytes()).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, &cert_file).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename into place {}: {e}", cert_file.display())
    })?;
    Ok((cert_pem, key_pem))
}

/// Parse a cert+key PEM pair into a rustls [`ServerConfig`] ready for a
/// `TlsAcceptor`. Fails loud on an empty chain or unparsable key — a TLS
/// listener with no usable identity must NOT silently start.
///
/// Requires a rustls `CryptoProvider` to be installed in the process
/// (the daemon installs aws-lc-rs at boot, `main.rs:223`).
pub fn server_config(
    cert_pem: &str,
    key_pem: &str,
) -> Result<rustls::ServerConfig, String> {
    use rustls_pemfile::Item;

    // Certs (the leaf, plus any chain the broker returns).
    let mut cert_chain = Vec::new();
    for item in rustls_pemfile::read_all(&mut cert_pem.as_bytes()) {
        match item.map_err(|e| format!("parse cert PEM: {e}"))? {
            Item::X509Certificate(der) => cert_chain.push(der),
            _ => {}
        }
    }
    if cert_chain.is_empty() {
        return Err("no X.509 certificate found in tunnel cert PEM".to_string());
    }

    // Private key (PKCS#8 / SEC1 — rcgen emits PKCS#8 for ECDSA).
    let key_der = rustls_pemfile::private_key(&mut key_pem.as_bytes())
        .map_err(|e| format!("parse tunnel key PEM: {e}"))?
        .ok_or_else(|| "no private key found in tunnel key PEM".to_string())?;

    let mut config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(cert_chain, key_der)
        .map_err(|e| format!("build rustls ServerConfig: {e}"))?;

    // Advertise ALPN. On the E2E path the relay forwards only ciphertext and
    // never sees ALPN, so THIS daemon's TLS terminator negotiates it. We
    // terminate TLS and then RAW-SPLICE the decrypted stream to a backend (the
    // daemon's HTTP server, or an arbitrary nested target like a user's
    // localhost:3000) — we do NOT translate protocols. HTTP/2 frames spliced
    // into an HTTP/1.1 backend break the connection: browsers negotiate h2 and
    // hit ERR_HTTP2_PROTOCOL_ERROR. So offer ONLY http/1.1, which every backend
    // speaks. (Revisit only if the splice ever becomes a real HTTP/2 proxy.)
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tunnel::test_support::with_temp_home;

    #[test]
    fn sans_cover_apex_and_wildcard() {
        with_temp_home(|| {
            crate::tunnel::names::reset_for_test(); // no names list held
            let zone = crate::hosts::ZONE;
            assert_eq!(sans_for("myserver"), [format!("myserver.{zone}"), format!("*.myserver.{zone}")]);
            assert_eq!(sans_in("myserver", "k2.dev"), vec!["myserver.k2.dev", "*.myserver.k2.dev"]);
            if crate::brand::BRAND_ID == "k2" {
                assert_eq!(sans_for("myserver"), vec!["myserver.k2.dev", "*.myserver.k2.dev"]);
            }
        });
    }

    // The subdomain rename bug (a customer box): a fresh, valid cert for the OLD
    // subdomain must NOT satisfy the reuse check for the new one.
    #[test]
    fn cert_for_old_subdomain_does_not_cover_renamed_one() {
        with_temp_home(|| {
            let kp = load_or_generate_keypair().expect("keypair");
            let cert = self_sign("cfed", &kp).expect("self-signed cert");
            let sans = crate::tunnel::cert_broker::cert_dns_sans(&cert);
            // Under this build's box zone (k2.dev in brand k2).
            let z = crate::hosts::ZONE;
            assert!(sans.contains(&format!("cfed.{z}")), "sans: {sans:?}");
            assert!(sans.contains(&format!("*.cfed.{z}")), "sans: {sans:?}");
            assert!(
                crate::tunnel::cert_broker::cert_covers(&cert, &sans_for("cfed")),
                "a cert must cover its own subdomain"
            );
            assert!(
                !crate::tunnel::cert_broker::cert_covers(&cert, &sans_for("rekall")),
                "the cfed cert must NOT cover rekall after a rename"
            );
        });
    }

    #[test]
    fn cert_covers_rejects_garbage_and_case_matches() {
        assert!(!crate::tunnel::cert_broker::cert_covers(
            "not a pem",
            &sans_for("cfed")
        ));
        with_temp_home(|| {
            let kp = load_or_generate_keypair().expect("keypair");
            let cert = self_sign("cfed", &kp).expect("self-signed cert");
            // Case-insensitive: required names match regardless of case.
            assert!(crate::tunnel::cert_broker::cert_covers(
                &cert,
                &[format!("CFED.{}", crate::hosts::ZONE)]
            ));
        });
    }

    #[test]
    fn csr_carries_both_sans() {
        with_temp_home(|| {
            let kp = load_or_generate_keypair().expect("keypair");
            let pem = build_csr_pem("myserver", &kp).expect("csr");
            assert!(
                pem.contains("BEGIN CERTIFICATE REQUEST"),
                "must be a PEM CSR\n{pem}"
            );
            // Decode the PEM body to DER and assert BOTH SAN dNSNames are
            // encoded in it (the subjectAltName extension stores each name as
            // raw ASCII bytes). A CSR with only the apex would silently drop
            // every Pro subdomain, so both must be present. We search the DER
            // bytes rather than re-parsing to avoid pulling rcgen's
            // `x509-parser` feature in just for a test.
            let der = decode_pem_body(&pem);
            // Under this build's box zone (k2.dev in brand k2).
            let apex = format!("myserver.{}", crate::hosts::ZONE);
            let wild = format!("*.{apex}");
            assert!(
                contains_ascii(&der, apex.as_bytes()),
                "apex SAN `{apex}` not encoded in CSR DER"
            );
            assert!(
                contains_ascii(&der, wild.as_bytes()),
                "wildcard SAN `{wild}` not encoded in CSR DER"
            );
        });
    }

    /// The broker's strict parser (k2-connect #84, for zone k5.dev and the
    /// rest): the CSR's subject CN is exactly `<label>.<zone>` (never a
    /// library default such as rcgen's "rcgen self signed cert"), and its
    /// SANs are exactly the two DNS names, no IP, URI or email name. The
    /// zone is this build's box zone: k2.dev in brand k2, k5.dev in brand k5.
    #[test]
    fn csr_subject_and_sans_pass_the_strict_parser() {
        use x509_parser::certification_request::X509CertificationRequest;
        use x509_parser::extensions::{GeneralName, ParsedExtension};
        use x509_parser::prelude::FromDer;
        with_temp_home(|| {
            let kp = load_or_generate_keypair().expect("keypair");
            let pem = build_csr_pem("acme", &kp).expect("csr");
            let der = decode_pem_body(&pem);
            let (_, csr) = X509CertificationRequest::from_der(&der).expect("a CSR");
            let zone = crate::hosts::ZONE;
            let cns: Vec<&str> = csr
                .certification_request_info
                .subject
                .iter_common_name()
                .map(|cn| cn.as_str().expect("a text CN"))
                .collect();
            assert_eq!(cns, [format!("acme.{zone}").as_str()], "exactly one CN, the apex");
            let mut names = Vec::new();
            for ext in csr.requested_extensions().expect("requested extensions") {
                if let ParsedExtension::SubjectAlternativeName(san) = ext {
                    for g in &san.general_names {
                        match g {
                            GeneralName::DNSName(n) => names.push(n.to_string()),
                            other => panic!("a SAN that isn't a DNS name: {other:?}"),
                        }
                    }
                }
            }
            assert_eq!(names, [format!("acme.{zone}"), format!("*.acme.{zone}")]);
            if crate::brand::BRAND_ID == "k5" {
                assert_eq!(names, ["acme.k5.dev", "*.acme.k5.dev"]);
                assert_eq!(cns, ["acme.k5.dev"]);
            }
        });
    }

    /// Strip the PEM armor + whitespace and base64-decode the body to DER.
    fn decode_pem_body(pem: &str) -> Vec<u8> {
        let b64: String = pem
            .lines()
            .filter(|l| !l.starts_with("-----"))
            .flat_map(|l| l.chars())
            .filter(|c| !c.is_whitespace())
            .collect();
        use base64::Engine;
        base64::engine::general_purpose::STANDARD
            .decode(b64.as_bytes())
            .expect("decode CSR base64")
    }

    /// True when `needle`'s bytes appear contiguously in `haystack`.
    fn contains_ascii(haystack: &[u8], needle: &[u8]) -> bool {
        haystack.windows(needle.len()).any(|w| w == needle)
    }

    #[test]
    fn empty_subdomain_csr_fails_loud() {
        with_temp_home(|| {
            let kp = load_or_generate_keypair().expect("keypair");
            let err = build_csr_pem("  ", &kp).expect_err("empty subdomain must fail");
            assert!(err.contains("empty subdomain"), "got: {err}");
        });
    }

    #[test]
    fn keypair_persists_and_is_reused() {
        with_temp_home(|| {
            let kp1 = load_or_generate_keypair().expect("first keypair");
            assert!(key_path().exists(), "key must be persisted");
            let kp2 = load_or_generate_keypair().expect("reload keypair");
            assert_eq!(
                kp1.serialize_pem(),
                kp2.serialize_pem(),
                "second load must reuse the SAME persisted key, not regenerate"
            );
        });
    }

    /// First uses at once (the daemon's threads share a pid) all succeed
    /// and agree on one key; no temp file is left behind.
    #[test]
    fn concurrent_first_uses_agree_on_one_key() {
        with_temp_home(|| {
            let threads: Vec<_> = (0..8).map(|_| std::thread::spawn(|| load_or_generate_keypair().map(|k| k.serialize_pem()))).collect();
            let pems: Vec<String> = threads.into_iter().map(|t| t.join().unwrap().expect("every first use succeeds")).collect();
            assert!(pems.iter().all(|p| *p == pems[0]), "one key for everyone");
            assert_eq!(fs::read_to_string(key_path()).unwrap(), pems[0]);
            let left: Vec<_> = fs::read_dir(k2_dir()).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().contains(".tmp.")).collect();
            assert!(left.is_empty(), "{left:?}");
        });
    }

    #[test]
    fn clear_https_port_removes_published_file() {
        with_temp_home(|| {
            publish_https_port(41234).expect("publish");
            assert_eq!(read_https_port(), Some(41234));
            clear_https_port();
            assert_eq!(
                read_https_port(),
                None,
                "clear must remove tunnel-https.port so ensure can re-bind"
            );
            // Idempotent.
            clear_https_port();
            assert_eq!(read_https_port(), None);
        });
    }

    /// Stage H (AR3): the tunnel TLS port is sticky — a second claim after
    /// the first listener is gone gets the SAME port, and a held port falls
    /// back to a fresh one that becomes the new sticky port.
    #[test]
    fn sticky_loopback_port_is_reused_after_release() {
        with_temp_home(|| {
            let sticky = https_sticky_port_path();
            let (l1, p1, reused1) = claim_sticky_loopback(&sticky).expect("first claim");
            assert!(!reused1, "nothing recorded yet → fresh port");
            assert_eq!(
                std::fs::read_to_string(&sticky).expect("sticky written").trim(),
                p1.to_string()
            );
            drop(l1);
            let (l2, p2, reused2) = claim_sticky_loopback(&sticky).expect("second claim");
            assert!(reused2, "the recorded port is free again → reused");
            assert_eq!(p2, p1, "tunnel TLS port must survive a re-bind");

            // Held port → fall back, and the new port becomes sticky.
            let (l3, p3, reused3) = claim_sticky_loopback(&sticky).expect("third claim");
            assert!(!reused3, "p1 is held by l2");
            assert_ne!(p3, p1);
            assert_eq!(
                std::fs::read_to_string(&sticky).expect("sticky").trim(),
                p3.to_string()
            );
            drop((l2, l3));
        });
    }

    #[cfg(unix)]
    #[test]
    fn persisted_key_is_owner_only_0600() {
        use std::os::unix::fs::PermissionsExt;
        with_temp_home(|| {
            load_or_generate_keypair().expect("keypair");
            let mode = std::fs::metadata(key_path())
                .expect("stat key")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "private key must be chmod 0600, got {mode:o}");
        });
    }

    /// Run `f` with the self-signed spike escape hatch engaged
    /// (`K2_E2E_SELF_SIGNED=1`). Called from inside `with_temp_home`; the
    /// `EnvVar` guard takes the ONE (re-entrant) env lock and restores the
    /// var on drop, also on panic.
    fn with_self_signed<T>(f: impl FnOnce() -> T) -> T {
        let _self_signed = crate::test_env::EnvVar::set("K2_E2E_SELF_SIGNED", "1");
        f()
    }

    #[test]
    fn self_signed_cert_loads_into_rustls_server_config() {
        // Ensure a crypto provider is installed (the daemon does this at
        // boot; tests must do it too or with_single_cert panics).
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        with_temp_home(|| {
            let (cert_pem, key_pem) = with_self_signed(|| load_or_provision_cert("myserver"))
                .expect("provision self-signed cert");
            assert!(
                cert_pem.contains("BEGIN CERTIFICATE"),
                "cert PEM malformed\n{cert_pem}"
            );
            let cfg = server_config(&cert_pem, &key_pem)
                .expect("self-signed cert+key must build a rustls ServerConfig");
            // The config MUST advertise ONLY http/1.1. The E2E listener
            // raw-splices the decrypted stream to an HTTP/1.1 backend (the
            // daemon HTTP server or an arbitrary nested target); advertising h2
            // made browsers negotiate HTTP/2 and break (ERR_HTTP2_PROTOCOL_ERROR).
            assert_eq!(
                cfg.alpn_protocols,
                vec![b"http/1.1".to_vec()],
                "server_config must advertise only http/1.1 (raw-splice backend)"
            );
        });
    }

    #[test]
    fn provision_reuses_existing_cert_file() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        with_temp_home(|| {
            with_self_signed(|| {
                let (cert1, _) = load_or_provision_cert("myserver").expect("first provision");
                assert!(cert_path().exists(), "cert must be persisted");
                let (cert2, _) = load_or_provision_cert("myserver").expect("second provision");
                assert_eq!(
                    cert1, cert2,
                    "second provision must reuse the persisted cert, not re-sign"
                );
            });
        });
    }

    /// The DEFAULT path (no `K2_E2E_SELF_SIGNED`) is the broker: with no
    /// broker reachable and no token, `load_or_provision_cert` must FAIL
    /// LOUD — never silently self-sign. This is the core anti-fallback
    /// guarantee at the seam.
    #[test]
    fn default_path_does_not_self_sign_when_broker_absent() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        with_temp_home(|| {
            // Ensure the spike hatch is OFF for this test.
            let _self_signed = crate::test_env::EnvVar::remove("K2_E2E_SELF_SIGNED");
            // Point the broker at a closed port so the call fails fast.
            let closed = crate::test_env::ClosedPort::new();
            let dead = format!("http://127.0.0.1:{}/cert", closed.port());
            let _broker_url = crate::test_env::EnvVar::set(super::super::cert_broker::BROKER_URL_ENV, &dead);
            super::super::config::save(&super::super::config::TunnelConfig {
                token: "tok".to_string(),
                subdomain: "myserver".to_string(),
                ..Default::default()
            })
            .expect("seed config");

            let err = load_or_provision_cert("myserver")
                .expect_err("default path must NOT self-sign — broker is the real path");
            assert!(
                err.contains("cert broker"),
                "expected a broker error, got: {err}"
            );
            assert!(
                !cert_path().exists(),
                "a failed broker call must not leave a (self-signed) cert behind"
            );
        });
    }

    /// Install a cert for `sub` signed by the persisted key, valid until
    /// `now + days` (negative = already expired).
    fn install_cert_valid_for(sub: &str, days: i64) -> String {
        let kp = load_or_generate_keypair().expect("keypair");
        let mut params = CertificateParams::new(sans_for(sub)).expect("params");
        let now = time::OffsetDateTime::now_utc();
        params.not_before = now - time::Duration::days(60);
        params.not_after = now + time::Duration::days(days);
        let pem = params.self_signed(&kp).expect("sign").pem();
        crate::tunnel::cert_broker::install_cert(&pem).expect("install");
        pem
    }

    /// Point the broker at a closed port and seed a connectable config.
    fn dead_broker() -> (crate::test_env::ClosedPort, crate::test_env::EnvVar, crate::test_env::EnvVar) {
        let off = crate::test_env::EnvVar::remove("K2_E2E_SELF_SIGNED");
        let closed = crate::test_env::ClosedPort::new();
        let dead = format!("http://127.0.0.1:{}/cert", closed.port());
        let url = crate::test_env::EnvVar::set(super::super::cert_broker::BROKER_URL_ENV, &dead);
        super::super::config::save(&super::super::config::TunnelConfig {
            token: "tok".to_string(),
            subdomain: "myserver".to_string(),
            ..Default::default()
        })
        .expect("seed config");
        (closed, off, url)
    }

    /// The 2026-10-19 outage: a still-valid cert inside the renewal window
    /// is served as-is, without waiting on (or failing with) the broker.
    #[test]
    fn valid_cert_in_renewal_window_is_served_when_broker_is_down() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        with_temp_home(|| {
            let _broker = dead_broker();
            let installed = install_cert_valid_for("myserver", 10);
            let (cert, key) = load_or_provision_cert("myserver")
                .expect("a valid cert inside the renewal window must be served");
            assert_eq!(cert, installed, "the installed cert must be served unchanged");
            server_config(&cert, &key).expect("installed cert + persisted key must build");
        });
    }

    /// At a daemon start (memory empty, before any relay refresh) a box
    /// whose stored names list is in our OTHER platform zone (a K5 box that
    /// kept its k2.dev name, a K2 box moved to k5.dev) serves its installed
    /// cert for that zone. The broker is dead: any call to it fails the test.
    #[test]
    fn a_cert_in_the_stored_names_zone_is_served_at_boot_without_the_broker() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let Some(other) = crate::hosts::PLATFORM_ZONES.get(1) else {
            assert!(crate::hosts::PLATFORM_ZONE.is_none(), "our brands have two platform zones");
            return; // a brand that isn't ours: no legacy cert in another zone
        };
        with_temp_home(|| {
            crate::tunnel::names::reset_for_test();
            let _broker = dead_broker();
            let cfg = super::super::config::load().expect("seeded config");
            let body = format!(
                r#"{{"names":[{{"zone":"{other}","fqdn":"myserver.{other}","features":{{"e2e":true}}}}],"primaryZone":"{other}","namesVersion":1,"namesStatus":"ok"}}"#
            );
            assert_eq!(
                crate::tunnel::names::apply_json_for_test(&body, &cfg),
                crate::tunnel::names::ApplyOutcome::Replaced,
                "the names list is stored"
            );
            let kp = load_or_generate_keypair().expect("keypair");
            let mut params = CertificateParams::new(sans_in("myserver", other)).expect("params");
            let now = time::OffsetDateTime::now_utc();
            params.not_before = now - time::Duration::days(1);
            params.not_after = now + time::Duration::days(80);
            let installed = params.self_signed(&kp).expect("sign").pem();
            crate::tunnel::cert_broker::install_cert(&installed).expect("install");

            crate::tunnel::names::reset_for_test(); // a daemon start: the store on disk only
            let (cert, key) = load_or_provision_cert("myserver")
                .expect("the installed cert for the stored zone must be served without the broker");
            assert_eq!(cert, installed, "the installed cert must be served unchanged");
            server_config(&cert, &key).expect("installed cert + persisted key must build");
            assert_eq!(
                sans_for("myserver"),
                [format!("myserver.{other}"), format!("*.myserver.{other}")],
                "the stored list is held after the check"
            );
            crate::tunnel::names::reset_for_test();
        });
    }

    /// A server moved in place from K2 to K5 (it kept K2's home) with no
    /// names file yet: at K5's first boot, before any relay refresh, its
    /// zone is the one K2 named it under, and the valid cert K2 left for
    /// that name is served as is. The broker is dead: any call to it (a
    /// cert for the build's zone written over K2's) fails the test.
    #[cfg(all(unix, k2_bridge_receive))]
    #[test]
    fn a_kept_k2_home_with_no_names_file_keeps_its_zone_and_its_cert() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        with_temp_home(|| {
            crate::tunnel::names::reset_for_test();
            let home = crate::paths::home_dir().expect("the test home");
            let k2 = home.join(crate::paths::HOME_DIR_NAME);
            fs::create_dir_all(&k2).expect("K2's home");
            fs::write(k2.join("projects.json"), b"[]").expect("something of K2's in it");
            // SAFETY: getuid has no preconditions.
            let uid = unsafe { libc::getuid() };
            crate::k5_bridge::home_choice::keep_k2_home(&home, uid).expect("the server keeps K2's home");
            assert!(crate::tunnel::kept_home_zone::kept_k2_home(), "a server's kept K2 home");
            assert_eq!(crate::paths::k2_home(), k2, "the kept home is the one in use");

            let _broker = dead_broker();
            let zone = crate::hosts::FIRST_ZONE;
            let kp = load_or_generate_keypair().expect("keypair");
            let mut params = CertificateParams::new(sans_in("myserver", zone)).expect("params");
            let now = time::OffsetDateTime::now_utc();
            params.not_before = now - time::Duration::days(1);
            params.not_after = now + time::Duration::days(80);
            let installed = params.self_signed(&kp).expect("sign").pem();
            crate::tunnel::cert_broker::install_cert(&installed).expect("install");
            assert!(
                fs::symlink_metadata(crate::tunnel::names::store_path()).is_err(),
                "no names file: the control plane hasn't answered with names yet"
            );

            crate::tunnel::names::reset_for_test(); // a daemon start
            let (cert, key) = load_or_provision_cert("myserver")
                .expect("K2's cert for the box's name must be served without the broker");
            assert_eq!(cert, installed, "the installed cert must be served unchanged");
            assert_eq!(fs::read_to_string(cert_path()).expect("the cert file"), installed, "never written over");
            server_config(&cert, &key).expect("installed cert + persisted key must build");
            assert_eq!(crate::tunnel::names::box_zone(), zone, "the zone K2 named the box under");
            assert_eq!(sans_for("myserver"), sans_in("myserver", zone));
            assert_eq!(crate::tunnel::cert_broker::request_zone(), None, "the broker's default zone");

            // A names file exists (another token's here): its list rules,
            // never the kept home's default.
            fs::write(crate::tunnel::names::store_path(), b"{}").expect("a names file");
            crate::tunnel::names::reset_for_test();
            crate::tunnel::names::ensure_loaded();
            assert_eq!(crate::tunnel::names::box_platform_zone().as_deref(), crate::hosts::PLATFORM_ZONE);
            crate::tunnel::names::reset_for_test();
        });
    }

    /// A home that isn't a server's kept K2 home, with no names file: the
    /// box's zone is the build's platform zone, as before.
    #[test]
    fn a_home_that_was_not_kept_with_no_names_file_is_under_the_build_s_zone() {
        with_temp_home(|| {
            crate::tunnel::names::reset_for_test();
            let _broker = dead_broker();
            assert!(!crate::tunnel::kept_home_zone::kept_k2_home(), "the test home is no kept K2 home");
            assert!(fs::symlink_metadata(crate::tunnel::names::store_path()).is_err(), "no names file");
            crate::tunnel::names::ensure_loaded();
            assert_eq!(crate::tunnel::names::box_platform_zone().as_deref(), crate::hosts::PLATFORM_ZONE);
            assert_eq!(crate::tunnel::names::box_zone(), crate::hosts::ZONE);
            assert_eq!(sans_for("myserver"), sans_in("myserver", crate::hosts::ZONE));
            crate::tunnel::names::reset_for_test();
        });
    }

    /// An expired cert is not usable: the broker must issue a new one, and
    /// a broker failure is an error (nothing to serve).
    #[test]
    fn expired_cert_is_not_served_when_broker_is_down() {
        with_temp_home(|| {
            let _broker = dead_broker();
            install_cert_valid_for("myserver", -1);
            let err = load_or_provision_cert("myserver")
                .expect_err("an expired cert must not be served");
            assert!(err.contains("cert broker"), "expected a broker error, got: {err}");
        });
    }

    #[test]
    fn server_config_rejects_empty_cert() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let err = server_config("", "")
            .expect_err("empty cert+key must not build a ServerConfig");
        assert!(
            err.contains("no X.509 certificate"),
            "expected loud empty-cert error, got: {err}"
        );
    }
}
