//! K2 Connect tunnel connector (CLIENT side, in this MIT repo).
//!
//! This is the **open-core** half: the daemon-side machinery that
//! exposes the local K2 daemon to the internet at
//! `https://<user>.k2.dev` by running an `frpc` client that dials the
//! hosted (proprietary) K2 Connect frps server.
//!
//! Pipeline: `frpc (this machine) → frps (Hetzner) → Caddy (*.k2.dev TLS)
//! → https://{user}.k2.dev`.
//!
//! The control plane authorizes each frpc Login by validating the K2SO
//! bearer token carried in the login metas, and *forces* the proxy
//! subdomain to the token's canonical `{user}` namespace. So the client
//! supplies `{ token, requested-subdomain, localPort }`; the server
//! canonicalizes. See the proprietary `k2-connect` repo for the server
//! contract.
//!
//! Modules:
//!   * [`config`]    — `~/.k2/tunnel.json` (the secret token lives here).
//!   * [`render`]    — frpc v0.61 TOML renderer.
//!   * [`connector`] — spawn / supervise / stop the `frpc` child, and
//!     drive the daemon-owned subdomain lease renewal
//!     while the tunnel is up.
//!   * [`failover`]  — pure multi-relay failover policy: which relay of
//!     the ordered fallback list frpc should dial now
//!     (frpc itself can't fail over — one `serverAddr`).
//!   * [`relay_list`] — 0.45.7: keeps `relays` current from k2.dev
//!     (`GET /api/tunnel/relays`) at boot, every
//!     `refresh_s`, after relay switches and pairing.
//!   * [`names`]     : multi-zone A1, this box's names from the same
//!     answer, parsed and stored; read-only, unused yet.
//!   * [`watchdog`]  — pure mid-session relay-death detection: frpc never
//!     exits when an ESTABLISHED session's relay dies (it
//!     reconnect-retries internally), so the connector
//!     watches its log lines and kills the stuck child to
//!     hand the failure to the exit-based failover path.
//!   * [`lease`]     — subdomain claim/lease keepalive (K2SO #674): the
//!     daemon re-POSTs the `claim_subdomain` RPC on its own
//!     timer so the lease never lapses with the UI closed
//!     or the daemon headless.
//!   * [`tls`]       — E2E TLS material: ECDSA key, CSR, rustls ServerConfig
//!     (PRD `k2-connect-e2e-encryption.md` §4/§6).
//!   * [`cert_broker`] — E2E cert-broker client: POST the CSR to
//!     `cert.k2.dev/cert`, install the issued chain, and
//!     report renewal timing (PRD §5/§6).
//!
//! Public facade ([`start_tunnel`] / [`stop_tunnel`] / [`tunnel_status`])
//! is what the daemon's `/cli/tunnel/*` routes call.

use serde::{Deserialize, Serialize};

pub mod cert_broker;
pub mod client_ip_labels;
pub mod config;
pub mod confirmed_label;
pub mod connector;
pub mod cp_proxy;
pub mod custom_names;
pub mod failover;
pub(crate) mod frpc_proc;
pub mod identity;
pub mod ingress;
pub mod kept_home_zone;
pub mod lease;
pub mod names;
pub mod names_release;
pub mod own_names;
pub mod relay_list;
pub mod render;
pub mod subdomains;
pub mod tls;
pub mod unpair;
pub mod voice_lane;
pub mod watchdog;
pub mod zone_broker;
pub mod zone_certs;

pub use config::{e2e_enabled, RelayEndpoint, TunnelConfig};
pub use connector::{
    parse_local_port_from_frpc_toml, tunnel_port_invariant_ok, FrpcBinary, TunnelStatus,
};
pub use failover::{RelaySelector, RelaySwitch};
pub use watchdog::{frpc_line_signals_disconnect, frpc_line_signals_recovery, DisconnectTracker};

/// Redacted view of the tunnel config for the UI. NEVER carries the
/// secret token — only `tokenSet`. Field names are camelCase to match
/// the renderer's `TunnelConfigView` interface.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelConfigView {
    pub server_addr: String,
    pub server_port: u16,
    /// Ordered relay fallback list as STORED (index 0 = preferred). Hosts
    /// and ports only — nothing secret — so the redacted view carries it
    /// verbatim. Empty (every legacy single-endpoint config) is omitted
    /// from the JSON, mirroring the on-disk shape, so a pre-failover
    /// client sees a byte-identical view.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub relays: Vec<RelayEndpoint>,
    pub subdomain: String,
    pub token_set: bool,
    /// 0.45.7: the token lives in the K2 vault and could not be read just
    /// now (`tokenSet` is then false, but the device is NOT unpaired; the
    /// stored token is kept). Omitted when false.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub token_unreadable: bool,
    pub public_url: Option<String>,
    /// Re-launch this tunnel on daemon boot (camelCase `autoStart`).
    pub auto_start: bool,
    /// End-to-end encryption preference as STORED in the config (camelCase
    /// `e2e`). ON by default (0.40.6+); a user opts out by setting it false.
    /// This is the persisted field — not the env-override-resolved effective
    /// state; see `e2eEffective` for what the daemon will actually do.
    pub e2e: bool,
    /// The EFFECTIVE E2E state the daemon will use, after applying the
    /// `K2_E2E` env override on top of the stored field (camelCase
    /// `e2eEffective`). The renderer should render the toggle from `e2e`
    /// but can surface this to explain when an env var is overriding the
    /// stored preference.
    pub e2e_effective: bool,
    /// The persisted PAUSE flag (PRD tunnel-disable-unpair §2A, camelCase
    /// `enabled`): `false` = the user disabled the tunnel on this device;
    /// no frpc spawns until re-enabled.
    pub enabled: bool,
    /// True when this device is in the RELEASED (unpaired) state (PRD
    /// §2B): the identity was deleted + tombstoned. The UI's tunnel card
    /// tri-state (Connected / Disabled / Released) reads this.
    pub released: bool,
    /// 0.46.6: the K2 Connect account server base URL this daemon resolved
    /// ([`crate::connect_db::base`]: `K2_CONNECT_DB_URL`, then the
    /// `connectDbUrl` setting, then the built-in default). The desktop
    /// client sends its account calls here, so it and the daemon's lease
    /// loop always talk to the same server.
    pub account_db_url: String,
    /// 0.46.19: where `accountDbUrl` came from: `env` | `setting` (the
    /// owner's override) | `served` (the relay list) | `default` | `none`
    /// (the brand lists no account database: `accountDbUrl` is empty).
    pub account_db_source: String,
}

impl From<&TunnelConfig> for TunnelConfigView {
    fn from(c: &TunnelConfig) -> Self {
        let db = crate::connect_db::base();
        Self {
            server_addr: c.server_addr.clone(),
            server_port: c.server_port,
            relays: c.relays.clone(),
            subdomain: c.subdomain.clone(),
            token_set: !c.token.trim().is_empty(),
            token_unreadable: c.token_unreadable(),
            public_url: c.public_url(),
            auto_start: c.auto_start,
            e2e: c.e2e,
            e2e_effective: config::e2e_enabled(c),
            enabled: c.enabled,
            // Disk read (tombstone), like e2e_effective's env read: the
            // view reports the EFFECTIVE device state, not just the file.
            released: unpair::released_state(c),
            account_db_url: db.url,
            account_db_source: db.source.as_str().to_string(),
        }
    }
}

/// Partial config update from the UI. Absent fields leave the stored
/// value untouched; a blank `token` is ignored so re-saving the other
/// fields can't wipe the secret.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelConfigUpdate {
    pub server_addr: Option<String>,
    pub server_port: Option<u16>,
    /// Ordered relay fallback list (multi-relay edge resilience). Absent →
    /// the stored list is untouched, so a legacy client that never sends
    /// the field changes NOTHING. Present replaces the list wholesale; an
    /// explicit empty list is the "clear" verb — back to the legacy single
    /// `server_addr`/`server_port` endpoint (via `relay_list()`). 0.46.6:
    /// a running tunnel follows a new list live (the connector's
    /// `LiveList`: adopted in place while the relay in use is listed, one
    /// jittered move when it is not).
    pub relays: Option<Vec<RelayEndpoint>>,
    pub subdomain: Option<String>,
    pub token: Option<String>,
    pub auto_start: Option<bool>,
    /// End-to-end encryption opt-out (0.40.6+). Absent → leave the stored
    /// value untouched (default-on). `Some(false)` is the explicit user
    /// opt-out (legacy terminating path); `Some(true)` re-enables E2E.
    pub e2e: Option<bool>,
    /// Stable per-install device id for the subdomain lease (K2SO #674).
    /// The renderer persists its claim identity here so the daemon renews
    /// under the same device.
    pub device_id: Option<String>,
    /// Cosmetic device label that accompanies `device_id`.
    pub device_label: Option<String>,
}

/// Read the stored tunnel config as a redacted view (token stays in the
/// daemon — only `tokenSet` crosses the wire).
pub fn get_config_view() -> Result<TunnelConfigView, String> {
    Ok((&config::load()?).into())
}

/// Apply a partial config update, persist it, and return the redacted
/// view. A blank/absent token is ignored so the secret survives re-saves.
pub fn set_config(upd: TunnelConfigUpdate) -> Result<TunnelConfigView, String> {
    crate::airgap::refuse()?;
    let cfg = config::update(|c| {
        if let Some(a) = upd.server_addr {
            if !a.trim().is_empty() {
                c.server_addr = a.trim().to_string();
            }
        }
        if let Some(p) = upd.server_port {
            if p > 0 {
                c.server_port = p;
            }
        }
        // Relay fallback list. Absent → untouched (legacy clients never
        // send it). Present replaces wholesale; an explicit `[]` clears the
        // list, reverting to the legacy single-endpoint pair. A running
        // tunnel follows it live (0.46.6, D7).
        // An explicit list is provisioned, not fetched (0.45.7 status source).
        if let Some(r) = upd.relays {
            c.relays = r;
            c.relays_fetched_at = None;
        }
        if let Some(s) = upd.subdomain {
            c.subdomain = s.trim().to_string();
        }
        if let Some(t) = upd.token {
            if !t.trim().is_empty() {
                c.token = t.trim().to_string();
            }
        }
        if let Some(a) = upd.auto_start {
            c.auto_start = a;
        }
        // E2E opt-out (0.40.6+). An explicit value (true to keep/restore the
        // default-on E2E path, false to opt out to the legacy terminating
        // path) is persisted; absent leaves the stored preference untouched.
        if let Some(e) = upd.e2e {
            c.e2e = e;
        }
        // Device identity for the lease (K2SO #674). A blank value is
        // ignored so re-saving other fields can't wipe a stored id; an
        // explicit non-blank value updates it.
        if let Some(d) = upd.device_id {
            if !d.trim().is_empty() {
                c.device_id = Some(d.trim().to_string());
            }
        }
        if let Some(l) = upd.device_label {
            let l = l.trim();
            c.device_label = if l.is_empty() { None } else { Some(l.to_string()) };
        }
    })?;
    Ok((&cfg).into())
}

/// Start the tunnel using the stored config (auto-locating `frpc`).
///
/// * `subdomain` — optional override for the requested subdomain
///   (persisted to the config when present).
/// * `daemon_port` — the live daemon HTTP port to expose when the config
///   doesn't pin a `local_port`.
pub fn start_tunnel(
    subdomain: Option<String>,
    daemon_port: u16,
) -> Result<TunnelStatus, String> {
    connector::start(subdomain, daemon_port, &FrpcBinary::Auto)
}

/// Stop the tunnel (kills the supervised `frpc` child; no restart).
///
/// `reason` names the caller (route + caller kind, shutdown, update) for
/// the `[tunnel] stop` log line.
pub fn stop_tunnel(reason: &str) -> Result<(), String> {
    connector::stop(reason)
}

/// **Disable** the tunnel (PRD `prd-tunnel-disable-unpair-v1.md` §2A) —
/// the persisted PAUSE. Writes `enabled: false` into `tunnel.json` FIRST
/// (so the state survives daemon restarts, reboots, and orphaned daemons
/// — the spawn gate re-reads it from disk at every spawn), then stops the
/// live connector. Identity/lease are untouched; [`enable_tunnel`] is the
/// symmetric one-click undo. Returns the post-disable status.
pub fn disable_tunnel() -> Result<TunnelStatus, String> {
    config::update(|c| c.enabled = false)?;
    connector::stop("disable: tunnel paused, enabled=false persisted")?;
    Ok(connector::status())
}

/// **Re-enable** a disabled tunnel (PRD §2A) and bring it up. Persists
/// `enabled: true` (plus an optional subdomain override), then starts the
/// connector when the config is connectable; a not-yet-configured device
/// just persists the flag and reports the (stopped) status — enabling is
/// meaningful before pairing too.
///
/// `auto_start` (0.45.2): `Some(v)` persists the re-launch-on-boot flag
/// (`auto_start` in `tunnel.json`, the same field the Settings "Re-launch
/// tunnel on restart" toggle writes); `None` leaves it. Before 0.45.2
/// `k2 tunnel enable` never touched it, so a box with `auto_start: false`
/// printed "enabled and running" and then stayed dark after a reboot. The
/// CLI now sends `Some(true)` unless `--no-auto-start`; the app's Start
/// button sends nothing (the toggle owns it).
pub fn enable_tunnel(
    subdomain: Option<String>,
    daemon_port: u16,
    auto_start: Option<bool>,
) -> Result<TunnelStatus, String> {
    crate::airgap::refuse()?;
    let cfg = config::update(|c| {
        c.enabled = true;
        if let Some(a) = auto_start {
            c.auto_start = a;
        }
        if let Some(s) = &subdomain {
            let s = s.trim();
            if !s.is_empty() {
                c.subdomain = s.to_string();
            }
        }
    })?;
    if cfg.is_connectable() {
        connector::start(None, daemon_port, &FrpcBinary::Auto)
    } else {
        Ok(connector::status())
    }
}

/// **Release (unpair)** this device's tunnel identity (PRD §2B) — the
/// destructive divorce: stop, report upstream (queue on failure),
/// tombstone, and delete `tunnel.json` + the rendered frpc config + the
/// E2E keypair. The device can never re-claim its old subdomain; the
/// subdomain stays owned by the ACCOUNT and re-attachable elsewhere.
pub fn release_tunnel_identity() -> Result<unpair::ReleaseReport, String> {
    unpair::perform_release()
}

/// Current tunnel status (running? + predicted public URL).
pub fn tunnel_status() -> TunnelStatus {
    connector::status()
}

/// Render the frpc TOML for the stored config + given local port, without
/// spawning anything. Handy for diagnostics / `--dry-run`. Reflects the
/// current E2E flag ([`config::e2e_enabled`]) so the dry-run output matches
/// what `start_tunnel` would actually write.
pub fn render_config(local_port: u16) -> Result<String, String> {
    let mut cfg = config::load()?;
    // 0.46.8: the proxy is named from the confirmed label (cached; a
    // dry-run makes no control-plane call).
    cfg.confirmed_label = confirmed_label::cached(&cfg.token);
    let e2e = config::e2e_enabled(&cfg);
    // Dial the preferred relay (index 0) of the SAME list `start_tunnel`
    // dials (0.46.6: an old baked list is dialed as relay.k2.dev).
    let relays = relay_list::effective(&cfg).relays;
    Ok(render::render_frpc_toml_for_relay(&cfg, &relays[0], local_port, e2e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use test_support::with_temp_home;

    fn ep(host: &str, port: u16) -> RelayEndpoint {
        RelayEndpoint {
            host: host.to_string(),
            port,
        }
    }

    /// 0.46.6 (PRD test 12, dry run): `render_config` dials the same list
    /// as `start` — a legacy single-IP `tunnel.json` renders the name once
    /// it resolves, and the file is left as it was.
    #[test]
    fn render_config_dials_the_name_for_an_old_baked_endpoint() {
        with_temp_home(|| {
            config::save(&TunnelConfig {
                server_addr: "178.156.232.105".to_string(),
                token: "tok".to_string(),
                subdomain: "myserver".to_string(),
                e2e: false,
                ..Default::default()
            })
            .expect("seed a 0.46.5 tunnel.json");
            let before = std::fs::read(config::config_path()).expect("read");
            let toml = render_config(4242).expect("render");
            assert!(toml.contains("serverAddr = \"178.156.232.105\""), "name not resolved yet\n{toml}");
            relay_list::set_name_ok_for_test(Some(vec!["147.135.65.8".parse().expect("ip")]));
            let toml = render_config(4242).expect("render");
            assert!(toml.contains(&format!("serverAddr = \"{}\"", config::DEFAULT_SERVER_HOST)), "{toml}");
            assert!(toml.contains("serverPort = 7000"), "{toml}");
            assert_eq!(std::fs::read(config::config_path()).expect("read"), before);
        });
    }

    #[test]
    fn update_json_without_relays_field_deserializes_to_none() {
        // The legacy-compat contract at the wire: a pre-failover client
        // POSTing its usual body must parse with relays = None, which
        // set_config maps to "change NOTHING" about the stored list.
        let upd: TunnelConfigUpdate =
            serde_json::from_str(r#"{"subdomain":"myserver","token":"tok"}"#)
                .expect("parse legacy update body");
        assert!(upd.relays.is_none(), "absent relays must deserialize None");
    }

    #[test]
    fn update_json_with_relays_parses_ordered_with_port_default() {
        // The new wire shape mirrors tunnel.json: ordered array, index 0 =
        // primary, a host-only entry gets the default frps port.
        let upd: TunnelConfigUpdate = serde_json::from_str(
            r#"{"relays":[{"host":"10.0.0.1","port":7001},{"host":"10.0.0.2"}]}"#,
        )
        .expect("parse relays update body");
        assert_eq!(
            upd.relays,
            Some(vec![
                ep("10.0.0.1", 7001),
                ep("10.0.0.2", config::DEFAULT_SERVER_PORT),
            ]),
            "relays must parse in order with the port defaulting"
        );
    }

    #[test]
    fn set_config_with_relays_persists_and_view_round_trips() {
        with_temp_home(|| {
            let list = vec![ep("10.0.0.1", 7000), ep("10.0.0.2", 7000)];
            let view = set_config(TunnelConfigUpdate {
                relays: Some(list.clone()),
                subdomain: Some("myserver".to_string()),
                token: Some("tok".to_string()),
                ..Default::default()
            })
            .expect("set_config with relays");
            assert_eq!(view.relays, list, "view must echo the new list back");
            // ...and the list must actually be ON DISK for the next start.
            let stored = config::load().expect("load");
            assert_eq!(stored.relays, list, "relays must persist via the update path");
            assert_eq!(stored.relay_list(), list, "list is authoritative when non-empty");
        });
    }

    #[test]
    fn set_config_without_relays_leaves_stored_list_untouched() {
        with_temp_home(|| {
            // Seed a multi-relay config, then apply a relays-LESS update
            // (what every legacy client sends). The stored list must
            // survive — absent field changes NOTHING.
            let list = vec![ep("10.0.0.1", 7000), ep("10.0.0.2", 7000)];
            config::save(&TunnelConfig {
                relays: list.clone(),
                token: "tok".to_string(),
                subdomain: "myserver".to_string(),
                ..Default::default()
            })
            .expect("seed multi-relay config");
            let view = set_config(TunnelConfigUpdate {
                subdomain: Some("myserver2".to_string()),
                ..Default::default()
            })
            .expect("relays-less update");
            assert_eq!(view.subdomain, "myserver2", "the update itself applied");
            assert_eq!(
                config::load().expect("load").relays,
                list,
                "absent relays field must not touch the stored list"
            );
        });
    }

    #[test]
    fn set_config_empty_relays_clears_back_to_legacy_endpoint() {
        with_temp_home(|| {
            config::save(&TunnelConfig {
                server_addr: "9.9.9.9".to_string(),
                server_port: 7009,
                relays: vec![ep("10.0.0.1", 7000), ep("10.0.0.2", 7000)],
                token: "tok".to_string(),
                subdomain: "myserver".to_string(),
                ..Default::default()
            })
            .expect("seed multi-relay config");
            // The explicit "clear" verb: `relays: []` empties the list, so
            // relay_list() folds back to the legacy single-endpoint pair.
            set_config(TunnelConfigUpdate {
                relays: Some(Vec::new()),
                ..Default::default()
            })
            .expect("clear relays");
            let stored = config::load().expect("load");
            assert!(stored.relays.is_empty(), "explicit [] must clear the list");
            assert_eq!(
                stored.relay_list(),
                vec![ep("9.9.9.9", 7009)],
                "cleared config must fold back to the legacy endpoint"
            );
        });
    }

    #[test]
    fn legacy_view_json_omits_relays_key() {
        with_temp_home(|| {
            // A legacy (relays-empty) config's redacted view must serialize
            // WITHOUT a relays key — a pre-failover client sees the exact
            // JSON shape it always did.
            config::save(&TunnelConfig {
                token: "tok".to_string(),
                subdomain: "myserver".to_string(),
                ..Default::default()
            })
            .expect("seed legacy config");
            let view = get_config_view().expect("view");
            let json = serde_json::to_string(&view).expect("serialize view");
            assert!(
                !json.contains("relays"),
                "empty relay list must be skipped in the view JSON\n{json}"
            );
        });
    }

    #[test]
    fn airgap_blocks_start_enable_and_config() {
        with_temp_home(|| {
            let _airgap = crate::test_env::EnvVar::set("K2_AIRGAP", "1");
            let start_err = start_tunnel(None, 9).expect_err("start must refuse");
            assert!(
                start_err.contains("K2_AIRGAP=1"),
                "start teaching error must name the env; got {start_err}"
            );
            let enable_err = enable_tunnel(None, 9, Some(true)).expect_err("enable must refuse");
            assert!(
                enable_err.contains("K2_AIRGAP=1"),
                "enable teaching error must name the env; got {enable_err}"
            );
            let cfg_err = set_config(TunnelConfigUpdate {
                subdomain: Some("x".into()),
                ..Default::default()
            })
            .expect_err("config POST must refuse");
            assert!(
                cfg_err.contains("K2_AIRGAP=1"),
                "config teaching error must name the env; got {cfg_err}"
            );
        });
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    //! Shared test scaffolding. Tunnel tests touch `$HOME` (config +
    //! frpc.toml + log all live under `~/.k2/`), so they must
    //! serialize and redirect HOME to a tempdir. A `test_env::TempHome`
    //! holds the ONE crate-wide env lock, so we never race the other
    //! HOME-mutating test suites (app_settings, themes, companion).

    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use crate::test_env::StubProcs;

    /// The running [`with_temp_home`]'s stub guard ([`stub_dir`] and
    /// [`write_stub`] use it). One at a time: the temp home holds the env lock.
    static CURRENT: Mutex<Option<Arc<StubProcs>>> = Mutex::new(None);

    fn current() -> Arc<StubProcs> {
        CURRENT
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .expect("stub helpers run inside tunnel::test_support::with_temp_home")
    }

    /// A fresh folder for a test's fake programs. When the test ends, no
    /// process whose argv or cwd is under it may still run.
    pub fn stub_dir(tag: &str) -> PathBuf {
        let dir = crate::test_env::unique_temp_path(tag);
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("create {}: {e}", dir.display()));
        current().watch(&dir);
        dir
    }

    /// Write a `#!/bin/sh` stub that first records its pid with the test's
    /// guard, which ends it when the test ends (pass or fail), however it
    /// was started (the connector `setsid`s frpc out of the test's group).
    pub fn write_stub(path: &Path, script: &str) {
        let procs = current();
        if let Some(dir) = path.parent() {
            procs.watch(dir);
        }
        crate::test_env::write_executable(path, &procs.with_record_line(script));
    }

    /// Stop the connector and the voice lane, as at the start of a test.
    fn teardown() {
        let _ = super::connector::stop("test teardown");
        super::voice_lane::disarm("test teardown");
        crate::voice_rooms::set_tunnel_enabled(false);
        // 0.46.6: the relay-list refresh state (served list, default-name
        // lookups) is a process global that decides what the tunnel dials;
        // no test may inherit another's.
        super::relay_list::reset_state_for_test();
    }

    /// [`teardown`] on drop, so a panicking test's supervisors stop
    /// respawning stubs before the stub guard ends them.
    struct Teardown;

    impl Drop for Teardown {
        fn drop(&mut self) {
            teardown();
            *CURRENT.lock().unwrap_or_else(|p| p.into_inner()) = None;
        }
    }

    /// Run `f` with `$HOME` pointed at a fresh tempdir, under the global
    /// env lock, and clean up afterward. Also clears any prior tunnel
    /// connector singleton state so start/stop tests don't bleed.
    ///
    /// Every process the test's stubs start ([`write_stub`]) is ended when
    /// `f` returns or panics; then no process under the temp home or a
    /// [`stub_dir`] may still run, or the test fails naming it.
    pub fn with_temp_home<F: FnOnce()>(f: F) {
        // Restores HOME and removes the dir on drop (after the teardown
        // below, which still needs the temp HOME), even on panic.
        let home = crate::test_env::TempHome::new();
        // Dropped after the teardown, before the home: ends the stubs, then
        // checks that nothing under the home or a stub folder still runs.
        let procs = Arc::new(StubProcs::new());
        procs.watch(home.path());
        *CURRENT.lock().unwrap_or_else(|p| p.into_inner()) = Some(procs.clone());
        // 0.46.8: the fake control plane confirms the requested label.
        *super::confirmed_label::TEST_SOURCE.lock().unwrap_or_else(|p| p.into_inner()) =
            Some(super::confirmed_label::confirms_requested);

        // Ensure a clean connector singleton for this test.
        teardown();
        let stop_on_exit = Teardown;

        f();

        // In this order on a panic too (locals drop in reverse).
        drop(stop_on_exit);
        drop(procs);
        drop(home);
    }
}
