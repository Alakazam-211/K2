//! Host seam connecting `k2-sql` to `k2-daemon` without depending back on it.
//!
//! `k2-daemon` installs its [`SqlHost`] implementation once via [`install`].
//! Standalone `k2-sql` unit tests fall back to a self-contained default host
//! (in-memory/temp vault, thread-local test principal, direct `k2_core::db`
//! workspace lookup, and no-op app/notice hooks).

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use k2_core::brand::CLI_NAME;
use k2_core::skin::SkinPass;
use k2_daemon_ctx::CliResponse;
use serde_json::Value;

/// Root helper probe status needed by SQL capability gates.
#[derive(Debug, Clone, PartialEq)]
pub struct HelperStatus {
    pub usable_root: bool,
    pub kind_label: &'static str,
    pub protocol: u32,
    pub version_json: Option<Value>,
}

impl HelperStatus {
    pub fn missing() -> Self {
        Self {
            usable_root: false,
            kind_label: "missing",
            protocol: 0,
            version_json: None,
        }
    }

    pub fn usable(&self, min: u32) -> bool {
        self.usable_root && self.protocol >= min
    }

    pub fn has_namespace(&self, ns: &str) -> bool {
        self.version_json
            .as_ref()
            .and_then(|v| v.pointer(&format!("/namespaces/{ns}")))
            .and_then(Value::as_bool)
            == Some(true)
    }
}

/// One validated root-helper call (`pg ...`) for pgmove's `HelperOps` and `HelperDualOps`.
pub trait HelperDoor: Send + Sync {
    fn call_argv(&self, argv: &[String], stdin: Option<&[u8]>) -> Result<Vec<u8>, String>;
}

/// Validated agent/session hook principal for caller identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookPrincipal {
    pub workspace_uuid: String,
    pub agent_address: String,
}

/// Resolved caller workspace for SQL identity checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallerWorkspace {
    pub path: String,
    pub workspace_uuid: String,
}

/// Why SQL caller identity resolution failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveCallerError {
    MissingClaim,
    NotFound(String),
    Unregistered(String),
    UnresolvablePrincipal,
}

impl ResolveCallerError {
    pub fn hint(&self) -> String {
        match self {
            Self::MissingClaim => {
                "missing 'project' (workspace name | path | UUID) - or present a scoped session token"
                    .to_string()
            }
            Self::NotFound(q) => format!("workspace not found: {q}"),
            Self::Unregistered(path) => format!("workspace not registered: {path}"),
            Self::UnresolvablePrincipal => {
                "scoped session principal has no resolvable workspace".to_string()
            }
        }
    }
}

/// Daemon callbacks used by `k2-sql`.
pub trait SqlHost: Send + Sync {
    // ── Root helper ──────────────────────────────────────────────────────
    fn root_helper_state(&self) -> HelperStatus;
    fn root_helper_pg_call(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String>;
    fn root_helper_needed(&self, feature: &str, min_protocol: u32, st: &HelperStatus) -> String;
    fn real_helper_door(&self) -> &'static dyn HelperDoor;

    // ── Vault ────────────────────────────────────────────────────────────
    /// Returns `Ok(vault)` or `Err((code, hint))`.
    fn vault_get(&self) -> Result<Arc<k2_vault::LocalVault>, (String, String)>;
    /// Vault used by `FileSecretStore::default()` (`Some` when open, or test vault in tests).
    fn vault_for_file_store(&self) -> Option<Arc<k2_vault::LocalVault>>;

    // ── Caller identity & workspace helpers ──────────────────────────────
    fn request_principal(&self) -> Option<HookPrincipal>;
    fn principal_from_params(&self, params: &HashMap<String, String>) -> Option<HookPrincipal>;
    fn person_may_manage(&self) -> bool;
    fn resolve_caller_workspace_claim(
        &self,
        claim: Option<&str>,
    ) -> Result<CallerWorkspace, ResolveCallerError>;
    fn resolve_caller_workspace_from_params(
        &self,
        params: &HashMap<String, String>,
    ) -> Result<CallerWorkspace, ResolveCallerError>;
    fn workspace_not_found_response(&self, q: &str) -> CliResponse;

    // ── Apps & daemon lifecycle glue ─────────────────────────────────────
    fn brokered_claims(&self, db: &str, principal: &str, pass_id: &str) -> Option<Value>;
    fn on_pg_boot_ready(&self);
    fn spawn_pgmove_boot_recovery(&self);
    fn after_db_change(&self, v: &mut Value);
    fn connections_on_db(&self, db: &str) -> Vec<(String, String)>;
    fn reconnect_for_switch(
        &self,
        by: &str,
        app: &str,
        as_name: &str,
    ) -> Result<Value, (String, String)>;

    // ── pg_stale glue ────────────────────────────────────────────────────
    fn sew_enabled(&self) -> bool;
    fn file_owner_notice(&self, title: &str, body: &str);
}

static HOST: OnceLock<&'static dyn SqlHost> = OnceLock::new();

/// Install the daemon's [`SqlHost`]. Idempotent: first call wins.
pub fn install(host: &'static dyn SqlHost) {
    let _ = HOST.set(host);
}

/// Active [`SqlHost`] (daemon host if installed, else standalone default).
pub fn get() -> &'static dyn SqlHost {
    HOST.get().copied().unwrap_or(&DEFAULT_HOST)
}

// ── Pure helpers shared by sql routes and standalone default host ────────

pub const STORE_READ: &str = k2_core::skin::CAP_STORE_READ;
pub const STORE_WRITE: &str = k2_core::skin::CAP_STORE_WRITE;

pub fn platform_store_forbidden() -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: r#"{"error":"platform tokens cannot use store"}"#.to_string(),
    }
}

pub fn missing_cap_response(cap: &str) -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({ "error": format!("missing capability {cap}") }).to_string(),
    }
}

pub fn skin_room_response() -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: r#"{"ok":false,"error":{"code":"skin_room","hint":"this pass cannot use that agent"}}"#
            .to_string(),
    }
}

/// Resolve a workspace token (id, handle, name, or path) via `k2_core::db`.
pub fn resolve_workspace_path(token: &str) -> Option<String> {
    if token.is_empty() {
        return None;
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    match k2_core::workspace::handle::resolve_workspace_token(&conn, token) {
        k2_core::workspace::handle::WorkspaceTokenResolve::Found { path } => Some(path),
        _ => None,
    }
}

/// Resolve a skin pass's workspace token to its `project_id` (403 `skin_room` on miss).
pub fn resolve_skin_workspace(pass: &SkinPass, token: &str) -> Result<String, CliResponse> {
    let token = token.trim();
    if token.is_empty() {
        return Err(skin_room_response());
    }
    let ids = match k2_core::skin::resolve_room_tokens(&[token.to_string()]) {
        Ok(ids) if ids.len() == 1 => ids,
        _ => return Err(skin_room_response()),
    };
    let project_id = ids[0].clone();
    if !pass.has_room(&project_id) {
        return Err(skin_room_response());
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    let exists: Option<String> = conn
        .query_row(
            "SELECT path FROM projects WHERE id = ?1",
            rusqlite::params![project_id],
            |r| r.get(0),
        )
        .ok()
        .filter(|p: &String| !p.trim().is_empty());
    if exists.is_none() {
        return Err(skin_room_response());
    }
    Ok(project_id)
}

/// Render a `k2v://` display reference for a user secret (workspace handle, not id).
pub fn display_vault_ref(meta: &k2_vault::SecretMeta) -> Option<String> {
    use k2_vault::ScopeKind;
    if meta.namespace != k2_vault::Namespace::User {
        return None;
    }
    let scope_ref = match meta.scope.kind {
        ScopeKind::Workspace => {
            k2_core::workspace_session_handles::workspace_address_name_shared(&meta.scope.id)
                .unwrap_or_else(|_| meta.scope.id.clone())
        }
        ScopeKind::Server => String::new(),
        _ => meta.scope.id.clone(),
    };
    Some(
        k2_vault::refs::VaultRef {
            scope_kind: meta.scope.kind,
            scope_ref,
            name: meta.name.clone(),
            version: None,
        }
        .render(),
    )
}

/// PA6: highest supported Postgres major admitted by every range.
pub fn best_pg_major<'a>(ranges: impl IntoIterator<Item = &'a str> + Clone) -> Option<u32> {
    k2_root_proto::pg_major::SUPPORTED
        .iter()
        .rev()
        .copied()
        .find(|m| {
            ranges
                .clone()
                .into_iter()
                .all(|r| k2_core::deploy::validate::pg_range_ok(r, *m) == Ok(true))
        })
}

// ── Standalone default host (used by `k2-sql` tests without `k2-daemon`) ─

struct DefaultRealDoor;

impl HelperDoor for DefaultRealDoor {
    fn call_argv(&self, argv: &[String], stdin: Option<&[u8]>) -> Result<Vec<u8>, String> {
        use std::io::Write;
        use std::process::Stdio;
        let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
        k2_root_proto::verbs::Verb::parse(&refs)
            .map_err(|e| format!("root helper: {e} (not sent)"))?;
        if !k2_core::brand::install::SYSTEM_HELPERS {
            return Err(
                "root helper: this build calls no root helper (install.system_helpers is off in its brand; not sent)"
                    .to_string(),
            );
        }
        let mut cmd = k2_core::bg_proc::command(k2_root_proto::paths::SUDO_PATH);
        cmd.arg("-n")
            .arg(k2_root_proto::paths::HELPER_PATH)
            .args(argv);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        cmd.stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("sudo -n {}: {e}", k2_root_proto::paths::HELPER_PATH))?;
        if let Some(bytes) = stdin {
            if let Some(mut sin) = child.stdin.take() {
                let _ = sin.write_all(bytes);
            }
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("sudo -n {}: {e}", k2_root_proto::paths::HELPER_PATH))?;
        if out.status.code() == Some(0) {
            Ok(out.stdout)
        } else {
            let verb = argv.join(" ");
            let stderr: String = String::from_utf8_lossy(&out.stderr)
                .trim()
                .chars()
                .take(2000)
                .collect();
            Err(format!(
                "root helper {verb}: exit {}: {stderr}",
                out.status.code().unwrap_or(-1)
            ))
        }
    }
}

static DEFAULT_DOOR: DefaultRealDoor = DefaultRealDoor;

#[cfg(any(test, feature = "test-util"))]
thread_local! {
    static TEST_PRINCIPAL: std::cell::RefCell<Option<HookPrincipal>> = const { std::cell::RefCell::new(None) };
    static TEST_PERSON_MANAGES: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with a request-scoped principal in standalone `k2-sql` tests.
#[cfg(any(test, feature = "test-util"))]
pub fn with_test_principal<R>(principal: Option<HookPrincipal>, f: impl FnOnce() -> R) -> R {
    struct Clear;
    impl Drop for Clear {
        fn drop(&mut self) {
            TEST_PRINCIPAL.with(|c| *c.borrow_mut() = None);
        }
    }
    let _g = Clear;
    TEST_PRINCIPAL.with(|c| *c.borrow_mut() = principal);
    f()
}

/// Standalone test vault for `k2-sql` unit tests (temp dir + fake keystore).
#[cfg(any(test, feature = "test-util"))]
pub fn ensure_standalone_test_vault() -> Arc<k2_vault::LocalVault> {
    static TEST_VAULT: OnceLock<(k2_vault::fsutil::TestDir, Arc<k2_vault::LocalVault>)> =
        OnceLock::new();
    let (_, v) = TEST_VAULT.get_or_init(|| {
        let dir = k2_vault::fsutil::TestDir::new("k2-sql-vault");
        let ks: Arc<dyn k2_vault::KeyStore> =
            Arc::new(k2_vault::keystore::fake::FakeKeyStore::new());
        let v = Arc::new(
            k2_vault::LocalVault::open(
                dir.path().join("vault"),
                ks,
                k2_vault::OpenOptions {
                    kdf: k2_vault::confirm::KdfCost::Floor,
                },
            )
            .expect("open k2-sql test vault"),
        );
        (dir, v)
    });
    v.clone()
}

struct DefaultSqlHost;

static DEFAULT_HOST: DefaultSqlHost = DefaultSqlHost;

fn default_resolve_from_principal(p: &HookPrincipal) -> Result<CallerWorkspace, ResolveCallerError> {
    let uuid = p.workspace_uuid.trim();
    if uuid.is_empty() {
        return Err(ResolveCallerError::UnresolvablePrincipal);
    }
    let Some(path) = resolve_workspace_path(uuid) else {
        return Err(ResolveCallerError::UnresolvablePrincipal);
    };
    let project_id = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace::agent_identity::resolve_project_id(&conn, &path)
    };
    match project_id {
        Some(id) if id == uuid => Ok(CallerWorkspace {
            path,
            workspace_uuid: id,
        }),
        Some(_) => Ok(CallerWorkspace {
            path,
            workspace_uuid: uuid.to_string(),
        }),
        None => Err(ResolveCallerError::Unregistered(path)),
    }
}

fn default_resolve_from_claim(claim: &str) -> Result<CallerWorkspace, ResolveCallerError> {
    let Some(path) = resolve_workspace_path(claim) else {
        return Err(ResolveCallerError::NotFound(claim.to_string()));
    };
    let project_id = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace::agent_identity::resolve_project_id(&conn, &path)
    };
    match project_id {
        Some(id) => Ok(CallerWorkspace {
            path,
            workspace_uuid: id,
        }),
        None => Err(ResolveCallerError::Unregistered(path)),
    }
}

impl SqlHost for DefaultSqlHost {
    fn root_helper_state(&self) -> HelperStatus {
        HelperStatus::missing()
    }

    fn root_helper_pg_call(&self, _args: &[&str], _stdin: Option<&[u8]>) -> Result<String, String> {
        let st = HelperStatus::missing();
        Err(self.root_helper_needed(
            "Postgres",
            k2_root_proto::version::PG_MIN_PROTOCOL,
            &st,
        ))
    }

    fn root_helper_needed(&self, feature: &str, min_protocol: u32, st: &HelperStatus) -> String {
        let have = if st.usable_root {
            format!("protocol {}", st.protocol)
        } else {
            st.kind_label.to_string()
        };
        format!(
            "helper_needed: {feature} needs k2-root-helper protocol {min_protocol} (this box: {have}). Run `{CLI_NAME} root-helper update`."
        )
    }

    fn real_helper_door(&self) -> &'static dyn HelperDoor {
        &DEFAULT_DOOR
    }

    fn vault_get(&self) -> Result<Arc<k2_vault::LocalVault>, (String, String)> {
        #[cfg(any(test, feature = "test-util"))]
        {
            Ok(ensure_standalone_test_vault())
        }
        #[cfg(not(any(test, feature = "test-util")))]
        {
            Err(("vault_not_open".into(), "the vault isn't open yet".into()))
        }
    }

    fn vault_for_file_store(&self) -> Option<Arc<k2_vault::LocalVault>> {
        #[cfg(any(test, feature = "test-util"))]
        {
            Some(ensure_standalone_test_vault())
        }
        #[cfg(not(any(test, feature = "test-util")))]
        {
            None
        }
    }

    fn request_principal(&self) -> Option<HookPrincipal> {
        #[cfg(any(test, feature = "test-util"))]
        {
            TEST_PRINCIPAL.with(|c| c.borrow().clone())
        }
        #[cfg(not(any(test, feature = "test-util")))]
        {
            None
        }
    }

    fn principal_from_params(&self, params: &HashMap<String, String>) -> Option<HookPrincipal> {
        if let Some(p) = self.request_principal() {
            return Some(p);
        }
        if params.get("principal_bound").map(String::as_str) != Some("1") {
            return None;
        }
        let workspace_uuid = params
            .get("project_id")
            .or_else(|| params.get("project"))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())?;
        Some(HookPrincipal {
            workspace_uuid,
            agent_address: params
                .get("agent_address")
                .cloned()
                .unwrap_or_default(),
        })
    }

    fn person_may_manage(&self) -> bool {
        #[cfg(any(test, feature = "test-util"))]
        {
            TEST_PERSON_MANAGES.with(|c| c.get()).unwrap_or(true)
        }
        #[cfg(not(any(test, feature = "test-util")))]
        {
            true
        }
    }

    fn resolve_caller_workspace_claim(
        &self,
        claim: Option<&str>,
    ) -> Result<CallerWorkspace, ResolveCallerError> {
        if let Some(p) = self.request_principal() {
            return default_resolve_from_principal(&p);
        }
        let claim = claim.map(str::trim).filter(|s| !s.is_empty());
        let Some(claim) = claim else {
            return Err(ResolveCallerError::MissingClaim);
        };
        default_resolve_from_claim(claim)
    }

    fn resolve_caller_workspace_from_params(
        &self,
        params: &HashMap<String, String>,
    ) -> Result<CallerWorkspace, ResolveCallerError> {
        if let Some(p) = self.principal_from_params(params) {
            return default_resolve_from_principal(&p);
        }
        let claim = params
            .get("project")
            .or_else(|| params.get("project_path"))
            .or_else(|| params.get("project_id"))
            .map(String::as_str);
        self.resolve_caller_workspace_claim(claim)
    }

    fn workspace_not_found_response(&self, q: &str) -> CliResponse {
        CliResponse {
            status: "404 Not Found",
            content_type: "application/json",
            body: serde_json::json!({
                "ok": false,
                "error": { "code": "not_found", "hint": format!("workspace not found: {q}") },
            })
            .to_string(),
        }
    }

    fn brokered_claims(&self, _db: &str, _principal: &str, _pass_id: &str) -> Option<Value> {
        None
    }

    fn on_pg_boot_ready(&self) {}

    fn spawn_pgmove_boot_recovery(&self) {}

    fn after_db_change(&self, _v: &mut Value) {}

    fn connections_on_db(&self, _db: &str) -> Vec<(String, String)> {
        Vec::new()
    }

    fn reconnect_for_switch(
        &self,
        _by: &str,
        _app: &str,
        _as_name: &str,
    ) -> Result<Value, (String, String)> {
        Ok(Value::Null)
    }

    fn sew_enabled(&self) -> bool {
        false
    }

    fn file_owner_notice(&self, _title: &str, _body: &str) {}
}
