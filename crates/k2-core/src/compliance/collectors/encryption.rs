//! B-3f Encryption (pack §4.6): `net.tls`, `net.lan_mode`, `vault.config`.
//!
//! TSC: CC6.1 (protect information assets, encryption keys), CC6.6
//! (boundary protection), CC6.7 (data in transit), C1.1.
//!
//! `net.tls` reads the public cert `~/.k2/tunnel-cert.pem` and, for "in
//! use", only three booleans of `~/.k2/tunnel.json` through
//! [`TunnelFlags`](super::TunnelFlags): never the token, never a key file,
//! never `{:?}` of `TunnelConfig` (R-1, C-a).

use std::sync::Arc;

use serde_json::{json, Value};

use super::common::{allow, collected, s, DaemonReads, BOOT_ALLOW, DAY_MS, DOCTOR_ALLOW, PRIVILEGE_COLLECTOR};
use crate::compliance::framework::{CheckDef, CheckResult, CollectCtx, CollectError, Collected, Collector, ErrorCode, EvalCtx};
use crate::cli_name;
use crate::compliance::{Area, OwnerLabel, SourceKind, Status};

/// The public tunnel cert (`tls::cert_path()`); the only tunnel file read
/// besides the booleans of `tunnel.json`.
pub const CERT_FILE: &str = "tunnel-cert.pem";
/// A cert with this many days left or fewer is a gap.
pub const CERT_MIN_DAYS: i64 = 14;
const MAX_CERT_BYTES: u64 = 1024 * 1024;

pub const CONNECT_TLS: CheckDef = CheckDef {
    id: "encryption.connect_tls",
    area: Area::Encryption,
    group: None,
    title: "The Connect certificate is valid",
    criteria: &["CC6.7"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Alakazam,
    fix: "Renew the Connect certificate (it renews on its own; if it hasn't, restart the tunnel in Settings → Connect).",
};
pub const LAN_HTTP: CheckDef = CheckDef {
    id: "encryption.lan_http",
    area: Area::Encryption,
    group: None,
    title: "No plain-HTTP access from the local network",
    criteria: &["CC6.6", "CC6.7"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Alakazam,
    fix: "Turn off LAN access in Settings → Network, or put it behind TLS.",
};
pub const VAULT_KEK: CheckDef = CheckDef {
    id: "encryption.vault_kek",
    area: Area::Encryption,
    group: None,
    title: "The vault key isn't a file agents can read",
    criteria: &["CC6.1", "C1.1"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Alakazam,
    fix: concat!("Move the vault key to the keychain or the root helper (`", cli_name!(), " vault doctor` shows how)."),
};

static TLS_CHECKS: [CheckDef; 1] = [CONNECT_TLS];
static LAN_CHECKS: [CheckDef; 1] = [LAN_HTTP];
static VAULT_CHECKS: [CheckDef; 1] = [VAULT_KEK];

// ── net.tls ──────────────────────────────────────────────────────────

/// `net.tls@1`
pub struct Tls {
    reads: Arc<dyn DaemonReads>,
}

impl Tls {
    pub fn new(reads: Arc<dyn DaemonReads>) -> Self {
        Self { reads }
    }
}

impl Collector for Tls {
    fn id(&self) -> &'static str {
        "net.tls"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Encryption
    }
    fn checks(&self) -> &'static [CheckDef] {
        &TLS_CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let flags = self.reads.tunnel()?;
        let path = ctx.k2_home.join(CERT_FILE);
        let cert = match std::fs::metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({"present": false}),
            Err(_) => return Err(CollectError::new(ErrorCode::ReadFailed, "the tunnel cert couldn't be read")),
            Ok(m) if m.len() > MAX_CERT_BYTES => json!({"present": true, "parsed": false}),
            Ok(_) => {
                let pem = std::fs::read_to_string(&path).unwrap_or_default();
                match crate::tunnel::cert_broker::cert_not_after(&pem) {
                    Some(secs) => json!({"present": true, "parsed": true, "notAfterMs": secs.saturating_mul(1000)}),
                    None => json!({"present": true, "parsed": false}),
                }
            }
        };
        Ok(collected(
            json!({"tunnel": flags.facts(), "cert": cert}),
            format!("fn cert_broker::cert_not_after(~/.k2/{CERT_FILE}); ~/.k2/tunnel.json is_connectable(), enabled, e2e_enabled(), token_unreadable() only"),
            SourceKind::File,
            format!("~/.k2/{CERT_FILE}, ~/.k2/tunnel.json"),
            vec!["tunnel.json: every field except the in-use booleans (the token is never read into evidence)".into()],
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, ctx: &EvalCtx) -> Vec<CheckResult> {
        let id = CONNECT_TLS.id;
        let b = |p: &str| facts.pointer(p).and_then(Value::as_bool).unwrap_or(false);
        let r = |st: Status, why: String| vec![CheckResult::server(id, st, why)];
        if b("/tunnel/tokenUnreadable") {
            return r(Status::Unknown, "The tunnel token is locked in the vault, so whether the tunnel is in use can't be told.".into());
        }
        let present = b("/cert/present");
        let parsed = b("/cert/parsed");
        if present && !parsed {
            return r(Status::Unknown, "The Connect certificate file can't be read as a certificate.".into());
        }
        let paired = b("/tunnel/connectable") && b("/tunnel/enabled");
        if !paired {
            return r(Status::Pass, "No tunnel cert in use.".into());
        }
        if !b("/tunnel/e2e") {
            return r(Status::Pass, format!("TLS ends at the {} Connect relay. The relay can read the traffic.", crate::brand::PRODUCT_NAME));
        }
        if !present {
            return r(Status::Unknown, "The tunnel is in use but its certificate file is missing.".into());
        }
        let Some(not_after) = facts.pointer("/cert/notAfterMs").and_then(Value::as_i64) else {
            return r(Status::Unknown, "The Connect certificate has no expiry date.".into());
        };
        let left = not_after - ctx.now_ms;
        if left <= 0 {
            return r(Status::Gap, "The Connect certificate has expired.".into());
        }
        let days = left / DAY_MS;
        if days > CERT_MIN_DAYS {
            r(Status::Pass, format!("The Connect certificate is valid for {days} more days."))
        } else {
            r(Status::Gap, format!("The Connect certificate expires in {days} days."))
        }
    }
}

// ── net.lan_mode ─────────────────────────────────────────────────────

/// `net.lan_mode@1`: live `/boot-status` `listen.lan`.
pub struct LanMode {
    reads: Arc<dyn DaemonReads>,
}

impl LanMode {
    pub fn new(reads: Arc<dyn DaemonReads>) -> Self {
        Self { reads }
    }
}

impl Collector for LanMode {
    fn id(&self) -> &'static str {
        "net.lan_mode"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Encryption
    }
    fn checks(&self) -> &'static [CheckDef] {
        &LAN_CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let (boot, dropped) = allow("boot-status", &self.reads.boot_status()?, BOOT_ALLOW);
        Ok(collected(
            json!({"listenLan": boot.pointer("/listen/lan").cloned().unwrap_or(Value::Null), "settingListenLan": ctx.settings.listen_lan}),
            "fn boot_status full body listen.lan (lan_bound()); AppSettings.listen_lan",
            SourceKind::Function,
            "/boot-status (in-daemon)",
            dropped,
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        let id = LAN_HTTP.id;
        vec![match facts.get("listenLan").and_then(Value::as_bool) {
            Some(false) => CheckResult::server(id, Status::Pass, "LAN access is off."),
            Some(true) => CheckResult::server(id, Status::Gap, "LAN access is plain HTTP."),
            None => CheckResult::server(id, Status::Unknown, "Whether LAN access is on couldn't be read."),
        }]
    }
}

// ── vault.config ─────────────────────────────────────────────────────

/// Key homes that pass (§4.6).
pub const GOOD_KEY_HOMES: &[&str] = &["keychain", "keeper", "keeper+tpm", "systemd-creds"];

/// The residual-risk sentence of the vault's own honest line for a key
/// home (`vault_routes::honest_line`).
pub fn key_home_line(key_home: &str) -> String {
    match key_home {
        "keychain" => "The vault's key is in your Mac's Keychain.".to_string(),
        "keeper" | "keeper+tpm" => {
            "The vault's key is held by this server's root helper; agents with admin rights can still reach it.".to_string()
        }
        "systemd-creds" => format!(
            "The vault's key is a system credential, not a file in the home folder; agents on this server can still read it while {} runs.",
            crate::brand::PRODUCT_NAME
        ),
        _ => "The vault's key is a file on this server that agents can read, and full-disk copies include it.".to_string(),
    }
}

/// `vault.config@1`: key home, the doctor's `key_is_a_file`, and the sudo
/// half from [`PRIVILEGE_COLLECTOR`]'s facts. `agentsCanRead` is never read
/// (it is derived from the key home; K2 C-3, Q15).
pub struct VaultConfig {
    reads: Arc<dyn DaemonReads>,
}

impl VaultConfig {
    pub fn new(reads: Arc<dyn DaemonReads>) -> Self {
        Self { reads }
    }
}

impl Collector for VaultConfig {
    fn id(&self) -> &'static str {
        "vault.config"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Encryption
    }
    fn checks(&self) -> &'static [CheckDef] {
        &VAULT_CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let status = ctx.vault_meta.status().ok();
        let mut redactions = Vec::new();
        let key_is_a_file = match self.reads.vault_doctor() {
            Ok(body) => {
                let (kept, dropped) = allow("vault-doctor", &body, DOCTOR_ALLOW);
                redactions.extend(dropped);
                Some(
                    kept.get("findings")
                        .and_then(Value::as_array)
                        .is_some_and(|a| a.iter().any(|f| s(f, "code") == Some("key_is_a_file"))),
                )
            }
            Err(_) => None,
        };
        Ok(collected(
            json!({
                "keyHome": status.as_ref().and_then(|st| st.key_home.clone()),
                "statusReadable": status.is_some(),
                "keyIsAFile": key_is_a_file,
            }),
            "fn VaultMetaReader::status() keyHome; vault doctor findings[].code = key_is_a_file; agents.privilege sudo facts",
            SourceKind::Function,
            "/cli/vault/status, /cli/vault/doctor (in-daemon)",
            redactions,
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, ctx: &EvalCtx) -> Vec<CheckResult> {
        let id = VAULT_KEK.id;
        let r = |st: Status, why: String| vec![CheckResult::server(id, st, why)];
        let Some(home) = s(facts, "keyHome") else {
            return r(Status::Unknown, "The vault's status couldn't be read.".into());
        };
        let file_finding = facts.get("keyIsAFile").and_then(Value::as_bool);
        if home == "file" {
            return r(Status::Gap, format!("The vault key home is `file`. {}", key_home_line(home)));
        }
        if file_finding == Some(true) {
            return r(Status::Gap, "The vault doctor reports that the vault key is a file.".into());
        }
        // The sudo half (§4.8): a NOPASSWD entry other than K2's own lines.
        let sudo = ctx.facts_of(PRIVILEGE_COLLECTOR).and_then(|f| f.get("sudo")).cloned();
        if let Some(sudo) = &sudo {
            if s(sudo, "result") == Some("other") {
                let cmds: Vec<String> = sudo
                    .get("other")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(|e| s(e, "command").map(|c| format!("`{c}`"))).collect())
                    .unwrap_or_default();
                return r(
                    Status::Gap,
                    format!("The daemon's user has another passwordless sudo entry ({}), so agents could reach the key.", cmds.join(", ")),
                );
            }
        }
        if !GOOD_KEY_HOMES.contains(&home) {
            return r(Status::Unknown, format!("The vault key home `{home}` isn't one this check rates."));
        }
        if file_finding.is_none() {
            return r(Status::Unknown, "The vault doctor couldn't be read.".into());
        }
        match sudo.as_ref().and_then(|v| s(v, "result")) {
            Some("ok") => r(Status::Pass, format!("The vault key home is `{home}`. {}", key_home_line(home))),
            _ => r(
                Status::Unknown,
                "The sudo check didn't run, so whether agents can reach the vault key can't be told.".into(),
            ),
        }
    }
}
