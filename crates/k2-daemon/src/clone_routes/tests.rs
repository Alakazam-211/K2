//! Integration-ish tests for the Clone-to unpack route.
//!
//! Each test builds a synthetic bundle (via the k2-core engine) from a
//! temp source workspace, then unpacks it into a temp DEST with a temp
//! HOME override so the `~/.claude/projects/<slug>/` placement is hermetic
//! and the real home is never touched. Registration goes through the
//! shared in-memory test DB (k2-core `test-util`).

use super::*;
use k2_core::clone;
use k2_core::overlay::transfer::ThreadsChoice;
use std::fs;
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

// ── temp dir (no tempfile dep; mirrors the core clone tests) ──────────
struct TempDir {
    path: PathBuf,
}
impl TempDir {
    fn new(prefix: &str) -> Self {
        let pid = std::process::id();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        static CTR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = CTR.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("{prefix}-{pid}-{nanos}-{n}"));
        fs::create_dir_all(&path).expect("create tempdir");
        Self { path }
    }
    fn path(&self) -> &Path {
        &self.path
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("mkdir -p");
    }
    fs::write(path, contents).expect("write file");
}

/// Build a synthetic SOURCE: a workspace tree + a hermetic
/// `<src_home>/.claude/projects/<slug>/` with memory + a session. Returns
/// the bundle path (built with `agent_mode='manager'` settings) and the
/// roots so the caller can keep them alive.
fn build_source_bundle(
    root: &TempDir,
    settings: Option<clone::WorkspaceSettings>,
) -> (PathBuf, String) {
    build_source_bundle_with_identity(root, settings, None, vec![])
}

fn build_source_bundle_with_identity(
    root: &TempDir,
    settings: Option<clone::WorkspaceSettings>,
    pinned_chat: Option<clone::PinnedChatIdentity>,
    chat_pins: Vec<clone::ChatPinEntry>,
) -> (PathBuf, String) {
    let project = root.path().join("source").join("My Agent");
    let src_home = root.path().join("src-home");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(&src_home).unwrap();

    write(&project.join("README.md"), "# My Agent\nproject docs\n");
    write(&project.join(".k2so/PROJECT.md"), "# Project\n");
    write(&project.join("src/main.rs"), "fn main() {}\n");

    let canon = dunce::canonicalize(&project).unwrap();
    let slug = k2_core::chat_history::claude_project_hash(&canon.to_string_lossy());
    let slug_dir = src_home.join(".claude").join("projects").join(&slug);
    write(&slug_dir.join("memory/MEMORY.md"), "## Memory Index\nm1\n");
    write(&slug_dir.join("memory/a.md"), "memory a\n");
    write(
        &slug_dir.join("44444444-4444-4444-4444-444444444444.jsonl"),
        "{\"type\":\"live\"}\n",
    );

    let opts = clone::CloneOptions {
        home_override: Some(src_home.clone()),
        ..Default::default()
    };
    let inv = clone::inventory(&canon.to_string_lossy(), opts.clone()).unwrap();
    let bundle = root.path().join("bundle.tar.gz");
    clone::build_bundle(
        &inv,
        &opts,
        "2026-06-05T00:00:00Z".to_string(),
        settings,
        pinned_chat,
        chat_pins,
        &bundle,
    )
    .unwrap();

    (bundle, slug)
}

fn manager_settings() -> clone::WorkspaceSettings {
    clone::WorkspaceSettings {
        agent_mode: "manager".to_string(),
        agent_enabled: true,
        heartbeat_enabled: true,
        name: "My Agent".to_string(),
        color: "#aa00aa".to_string(),
        worktree_mode: 2,
    }
}

#[test]
fn unpack_places_files_registers_and_applies_settings() {
    let root = TempDir::new("k2-unpack-test");
    let (bundle, _src_slug) = build_source_bundle(&root, Some(manager_settings()));

    let dest_parent = root.path().join("dest");
    let remote_home = root.path().join("remote-home");
    fs::create_dir_all(&dest_parent).unwrap();
    fs::create_dir_all(&remote_home).unwrap();

    let (project, dest_path) =
        super::unpack_and_register(&bundle, &dest_parent, &remote_home)
            .expect("unpack + register must succeed");

    // dest_path = <dest_parent>/My Agent
    let expected_dest = dest_parent.join("My Agent");
    assert_eq!(
        Path::new(&dest_path),
        expected_dest,
        "dest dir named after the source workspace"
    );

    // workspace files landed at dest_path
    assert!(
        expected_dest.join("README.md").is_file(),
        "workspace README at dest"
    );
    assert!(expected_dest.join(".k2so/PROJECT.md").is_file());
    assert!(expected_dest.join("src/main.rs").is_file());

    // memory + session under the RECOMPUTED remote slug dir
    let remote_slug =
        k2_core::chat_history::claude_project_hash(&dest_path);
    let remote_slug_dir = remote_home
        .join(".claude")
        .join("projects")
        .join(&remote_slug);
    assert!(
        remote_slug_dir.join("memory/MEMORY.md").is_file(),
        "memory under recomputed slug, looked at {}",
        remote_slug_dir.display()
    );
    assert!(remote_slug_dir.join("memory/a.md").is_file());
    assert!(
        remote_slug_dir
            .join("44444444-4444-4444-4444-444444444444.jsonl")
            .is_file(),
        "live session re-rooted under recomputed slug"
    );

    // project registered at dest_path with the applied settings
    assert_eq!(project.path, dest_path, "registered at dest_path");
    assert_eq!(project.name, "My Agent");
    assert_eq!(project.color, "#aa00aa");
    assert_eq!(project.agent_mode, "manager");
    assert_eq!(project.agent_enabled, 1, "manager → enabled");
    // d410883: `heartbeat_enabled` on a Project READ is a LIVE aggregate
    // ("≥1 enabled, non-archived heartbeat row?"), not the legacy
    // projects-column flag the clone settings write. The clone does not
    // bundle workspace_heartbeats rows, so the truthful aggregate for a
    // fresh unpack is 0 — asserting the legacy 1 here was stale (the
    // suite's only red since that change).
    assert_eq!(
        project.heartbeat_enabled, 0,
        "no heartbeat rows cloned → live aggregate is off"
    );
    assert_eq!(project.worktree_mode, 2);

    // confirm it's queryable in the DB
    let db = k2_core::db::shared();
    let conn = db.lock();
    let fetched = Project::get(&conn, &project.id).expect("row exists");
    assert_eq!(fetched.agent_mode, "manager");
    drop(conn);

    // cleanup DB row so the shared in-memory DB stays tidy.
    let _ = pops::projects_delete(&project.id);
}

#[test]
fn unpack_is_collision_safe() {
    let root = TempDir::new("k2-unpack-collide");
    let (bundle, _slug) = build_source_bundle(&root, Some(manager_settings()));

    let dest_parent = root.path().join("dest");
    let remote_home = root.path().join("remote-home");
    fs::create_dir_all(&dest_parent).unwrap();
    fs::create_dir_all(&remote_home).unwrap();

    // Pre-create the target dir so the first unpack must collision-rename.
    fs::create_dir_all(dest_parent.join("My Agent")).unwrap();

    let (project, dest_path) =
        super::unpack_and_register(&bundle, &dest_parent, &remote_home)
            .expect("unpack succeeds despite collision");

    assert_eq!(
        Path::new(&dest_path),
        dest_parent.join("My Agent (1)"),
        "collision-safe rename to 'name (1)', got {dest_path}"
    );
    assert!(dest_parent.join("My Agent (1)").join("README.md").is_file());

    let _ = pops::projects_delete(&project.id);
}

#[test]
fn unpack_with_no_settings_registers_with_defaults() {
    let root = TempDir::new("k2-unpack-nosettings");
    let (bundle, _slug) = build_source_bundle(&root, None);

    let dest_parent = root.path().join("dest");
    let remote_home = root.path().join("remote-home");
    fs::create_dir_all(&dest_parent).unwrap();
    fs::create_dir_all(&remote_home).unwrap();

    let (project, _dest) =
        super::unpack_and_register(&bundle, &dest_parent, &remote_home)
            .expect("unpack with no settings still registers");

    // Default registration: agent off, default color, name = folder.
    assert_eq!(project.name, "My Agent");
    assert_eq!(project.agent_mode, "off");

    let _ = pops::projects_delete(&project.id);
}

/// Pinned chat + chat pins in the manifest are applied AFTER settings,
/// including when settings is Some (the early-return path that used to
/// skip identity apply).
#[test]
fn unpack_applies_pinned_chat_and_chat_pins() {
    let root = TempDir::new("k2-unpack-identity");
    let sid = "44444444-4444-4444-4444-444444444444";
    let (bundle, _slug) = build_source_bundle_with_identity(
        &root,
        Some(manager_settings()),
        Some(clone::PinnedChatIdentity {
            session_id: sid.to_string(),
            harness: "claude".to_string(),
        }),
        vec![clone::ChatPinEntry {
            provider: "claude".to_string(),
            session_id: sid.to_string(),
            custom_name: "Migrated Chat".to_string(),
            pinned: true,
        }],
    );

    let dest_parent = root.path().join("dest");
    let remote_home = root.path().join("remote-home");
    fs::create_dir_all(&dest_parent).unwrap();
    fs::create_dir_all(&remote_home).unwrap();

    let (project, dest_path) =
        super::unpack_and_register(&bundle, &dest_parent, &remote_home)
            .expect("unpack + identity must succeed");

    // Settings still applied (proves we didn't break that path).
    assert_eq!(project.agent_mode, "manager");
    assert_eq!(project.name, "My Agent");

    // Session file landed under remote home.
    let remote_slug = k2_core::chat_history::claude_project_hash(&dest_path);
    assert!(
        remote_home
            .join(".claude")
            .join("projects")
            .join(&remote_slug)
            .join(format!("{sid}.jsonl"))
            .is_file(),
        "session must exist on dest for pin apply"
    );

    let db = k2_core::db::shared();
    let conn = db.lock();
    let ws = k2_core::db::schema::WorkspaceSession::get(&conn, &project.id)
        .expect("db ok")
        .expect("workspace_sessions row after identity apply");
    assert_eq!(
        ws.session_id.as_deref(),
        Some(sid),
        "pinned session_id stamped on dest"
    );
    assert_eq!(ws.harness, "claude");

    let (custom_name, pinned): (String, i64) = conn
        .query_row(
            "SELECT custom_name, pinned FROM chat_session_names \
             WHERE provider = 'claude' AND session_id = ?1",
            rusqlite::params![sid],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("chat pin row applied");
    assert_eq!(custom_name, "Migrated Chat");
    assert_eq!(pinned, 1);
    // Leave the shared test DB tidy.
    conn.execute(
        "DELETE FROM chat_session_names WHERE session_id = ?1",
        rusqlite::params![sid],
    )
    .expect("cleanup chat pin");
    drop(conn);

    let _ = pops::projects_delete(&project.id);
}

#[test]
fn unpack_handler_400s_on_missing_bundle() {
    // The token gate lives in the dispatcher, not the handler (the
    // garbage-token → 403 path is covered end-to-end in
    // it_misc/clone_routes_integration.rs). This asserts the HANDLER itself
    // produces a clean 400 on a nonexistent bundle path rather than
    // panicking.
    let _home = crate::test_support::TempHome::new();
    let body = serde_json::json!({
        "bundle_path": "/nonexistent/bundle.tar.gz",
        "dest_parent": "/tmp",
    })
    .to_string();
    let resp = super::handle_clone_unpack(body.as_bytes(), None, &crate::compute_routes::Who::Owner, "loopback");
    assert_eq!(resp.status, "400 Bad Request", "missing bundle → 400");
}

/// The last `clone-unpack` row of the auth audit.
fn last_unpack_audit_row() -> serde_json::Value {
    let rows = k2_core::auth_audit::read_all().expect("read the auth audit");
    rows.into_iter().rev().find(|r| r["event"] == "clone-unpack").expect("a clone-unpack audit row")
}

/// Every unpack request writes one `clone-unpack` audit row: who asked,
/// the ingress, the sending server's id as the bundle states it, the
/// bundle's SHA-256 and entry count, the clone id, and the outcome (the
/// new folder when it landed, the error when it was refused).
#[test]
fn unpack_writes_an_audit_row_for_every_request() {
    use sha2::{Digest, Sha256};
    let _home = crate::test_support::TempHome::new();
    let root = TempDir::new("k2-unpack-audit");
    let project = root.path().join("source").join("Audit Agent");
    let src_home = root.path().join("src-home");
    write(&project.join("README.md"), "# Audit Agent\n");
    write(&project.join("src/main.rs"), "fn main() {}\n");
    fs::create_dir_all(&src_home).unwrap();
    let canon = dunce::canonicalize(&project).unwrap();
    let opts = clone::CloneOptions { home_override: Some(src_home.clone()), ..Default::default() };
    let inv = clone::inventory(&canon.to_string_lossy(), opts.clone()).unwrap();
    let bundle = root.path().join("audit-bundle.tar.gz");
    clone::build_bundle_with_extras(
        &inv,
        &opts,
        "2026-11-23T00:00:00Z".to_string(),
        None,
        None,
        vec![],
        clone::BundleExtras {
            clone_id: Some("clone-audit-1".into()),
            source_server_id: Some("00aa11bb22cc33dd".into()),
            ..Default::default()
        },
        &bundle,
    )
    .unwrap();
    let sha = k2_core::federation::sas::to_hex(&Sha256::digest(fs::read(&bundle).unwrap()));
    let entries = inv.entries.len() as u64 + 1; // + manifest.json
    // Read now: a landed unpack deletes its bundle.
    let manifest = serde_json::to_vec(&clone::read_manifest_from_bundle(&bundle).unwrap()).unwrap();
    let dest_parent = root.path().join("dest");
    fs::create_dir_all(&dest_parent).unwrap();

    let body = serde_json::json!({ "bundle_path": bundle, "dest_parent": dest_parent }).to_string();
    let dana = crate::compute_routes::Who::Login {
        username: "dana".into(),
        role: k2_core::connect_users::Role::Member,
    };
    let resp = super::handle_clone_unpack(body.as_bytes(), None, &dana, "tunnel");
    assert_eq!(resp.status, "200 OK", "{}", resp.body);
    let landed: serde_json::Value = serde_json::from_str(&resp.body).unwrap();
    let row = last_unpack_audit_row();
    assert_eq!(row["user"], "login:dana");
    assert_eq!(row["outcome"], "ok");
    assert_eq!(row["ingress"], "tunnel");
    assert_eq!(row["client"], "clone");
    let d = &row["detail"];
    assert_eq!(d["claimedServerId"], "00aa11bb22cc33dd", "the manifest's claim, recorded as a claim");
    assert_eq!(d["peer"], serde_json::Value::Null, "no verified peer for a login upload: null, not the claim");
    assert_eq!(d["login"], "dana");
    assert!(d.get("senderServerId").is_none(), "{d}");
    assert_eq!(d["bundleSha256"], serde_json::json!(sha));
    assert_eq!(d["entries"], serde_json::json!(entries));
    assert_eq!(d["cloneId"], "clone-audit-1");
    assert_eq!(d["destPath"], landed["dest_path"]);
    let project_id = landed["project"]["id"].as_str().expect("project id").to_string();

    // A refused bundle is audited too: here one with a symlink entry.
    let refused = root.path().join("refused.tar.gz");
    {
        let f = fs::File::create(&refused).unwrap();
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(f, flate2::Compression::default()));
        let mut h = tar::Header::new_gnu();
        h.set_size(manifest.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        b.append_data(&mut h, "manifest.json", &manifest[..]).unwrap();
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Symlink);
        h.set_path("workspace/link").unwrap();
        h.set_link_name("elsewhere").unwrap();
        h.set_size(0);
        h.set_mode(0o777);
        h.set_cksum();
        b.append(&h, std::io::empty()).unwrap();
        b.into_inner().unwrap().finish().unwrap();
    }
    let refused_sha = k2_core::federation::sas::to_hex(&Sha256::digest(fs::read(&refused).unwrap()));
    let body = serde_json::json!({ "bundle_path": refused, "dest_parent": dest_parent }).to_string();
    let resp = super::handle_clone_unpack(body.as_bytes(), None, &crate::compute_routes::Who::Owner, "loopback");
    assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
    let row = last_unpack_audit_row();
    assert_eq!((row["user"].as_str(), row["outcome"].as_str()), (Some("owner"), Some("refused")));
    let d = &row["detail"];
    assert_eq!(d["bundleSha256"], serde_json::json!(refused_sha));
    assert_eq!(d["entries"], serde_json::json!(2));
    assert_eq!(d["claimedServerId"], "00aa11bb22cc33dd");
    assert_eq!((&d["peer"], &d["login"]), (&serde_json::Value::Null, &serde_json::Value::Null), "owner token: no peer, no login");
    assert!(d["error"].as_str().expect("error").contains("is a symlink"), "{d}");
    assert_eq!((&d["removedFolder"], &d["removalError"]), (&serde_json::Value::Null, &serde_json::Value::Null), "refused before any folder");

    // One that fails partway: its claimed folder is deleted, and the row
    // says so.
    let partway = root.path().join("partway.tar.gz");
    {
        let f = fs::File::create(&partway).unwrap();
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(f, flate2::Compression::default()));
        let parts: [(&str, &[u8]); 3] =
            [("manifest.json", &manifest[..]), ("workspace/a", &b"a file\n"[..]), ("workspace/a/b.txt", &b"below a file\n"[..])];
        for (name, bytes) in parts {
            let mut h = tar::Header::new_gnu();
            h.set_size(bytes.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, name, bytes).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap();
    }
    let partway_parent = root.path().join("dest-partway");
    fs::create_dir_all(&partway_parent).unwrap();
    let body = serde_json::json!({ "bundle_path": partway, "dest_parent": partway_parent }).to_string();
    let resp = super::handle_clone_unpack(body.as_bytes(), None, &crate::compute_routes::Who::Owner, "loopback");
    assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
    let row = last_unpack_audit_row();
    assert_eq!(row["outcome"], "failed");
    let d = &row["detail"];
    let claimed = partway_parent.join("Audit Agent");
    assert_eq!(d["removedFolder"], serde_json::json!(claimed.to_string_lossy()), "{d}");
    assert_eq!(d["removalError"], serde_json::Value::Null);
    assert_eq!(d["entries"], serde_json::json!(3));
    assert!(!claimed.exists() && fs::read_dir(&partway_parent).unwrap().next().is_none(), "no folder left behind");

    let _ = pops::projects_delete(&project_id);
}

#[test]
fn bundle_handler_rejects_invalid_json() {
    let resp = super::handle_clone_bundle(b"not json", None);
    assert_eq!(resp.status, "400 Bad Request");
}

// ── 0.40.22 pull-pack job ("Clone to this computer") ──────────────────

/// The pack-job map is process-global and `insert_pack_job` evicts
/// finished jobs — tests that insert/read jobs must serialize or a
/// parallel insert can evict another test's just-finished job.
static PACK_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn pack_lock() -> std::sync::MutexGuard<'static, ()> {
    PACK_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn pack_handler_rejects_invalid_json() {
    let resp = super::handle_clone_pack(b"not json", None);
    assert_eq!(resp.status, "400 Bad Request");
}

/// The pull-pack gate: a path that exists but is NOT a registered
/// workspace must 400 before any job is created.
#[test]
fn pack_rejects_unregistered_workspace() {
    let root = TempDir::new("k2-pack-unregistered");
    let body = serde_json::json!({ "project_path": root.path().to_string_lossy() })
        .to_string();
    let resp = super::handle_clone_pack(body.as_bytes(), None);
    assert_eq!(resp.status, "400 Bad Request", "body: {}", resp.body);
    assert!(
        resp.body.contains("not a registered workspace"),
        "must say WHY it was rejected, got: {}",
        resp.body
    );
}

/// Nonexistent path → the shared `validate_path` 400, not a failed job.
#[test]
fn pack_rejects_nonexistent_path() {
    let resp = super::handle_clone_pack(
        br#"{"project_path":"/nonexistent/definitely-not-here-k2/ws"}"#,
        None,
    );
    assert_eq!(resp.status, "400 Bad Request", "body: {}", resp.body);
}

/// Worker happy path, hermetic: the bundle lands under `<home>/.k2/
/// clone-tmp/`, the job flips to `done` with a path + summary fields, and
/// `pack-cleanup` then removes the bundle (idempotently).
#[test]
fn pack_job_builds_bundle_and_cleanup_removes_it() {
    let _g = pack_lock();
    let root = TempDir::new("k2-pack-ok");
    let project = root.path().join("Pack WS");
    let home = root.path().join("home");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(&home).unwrap();
    write(&project.join("README.md"), "# Pack WS\n");

    let job_id = "pack-test-ok".to_string();
    super::insert_pack_job(super::PackJob {
        job_id: job_id.clone(),
        phase: "running",
        bundle_path: None,
        size_bytes: None,
        entry_count: None,
        scrubbed_secret_count: None,
        clone_id: None,
        threads: None,
        error: None,
        vault_carry_b64: None,
        vault_carry: None,
    });
    let opts = clone::CloneOptions {
        home_override: Some(home.clone()),
        ..Default::default()
    };
    super::run_pack_job(
        &job_id,
        &project.to_string_lossy(),
        &opts,
        &home,
        k2_core::fs_commands::MAX_TRANSFER_SIZE,
        k2_core::overlay::transfer::ThreadsChoice::All,
        None,
        None,
    );

    let job = super::get_pack_job(&job_id).expect("job stays in the map");
    assert_eq!(job.phase, "done", "error: {:?}", job.error);
    let bundle_path = job.bundle_path.expect("done job carries bundle_path");
    let bundle = Path::new(&bundle_path);
    assert!(bundle.is_file(), "bundle missing at {bundle_path}");
    assert!(
        bundle.starts_with(k2_core::paths::home_in_use(&home).join("clone-tmp")),
        "bundle must land in <home>/.k2/clone-tmp, got {bundle_path}"
    );
    assert_eq!(job.size_bytes, Some(fs::metadata(bundle).unwrap().len()));
    assert!(job.entry_count.unwrap_or(0) >= 1, "README must be bundled");

    // Cleanup removes the bundle; a second call is a no-op success.
    let body = serde_json::json!({ "job_id": job_id }).to_string();
    let resp = super::handle_clone_pack_cleanup(body.as_bytes());
    assert_eq!(resp.status, "200 OK", "body: {}", resp.body);
    assert!(!bundle.exists(), "cleanup must delete the bundle");
    let resp = super::handle_clone_pack_cleanup(body.as_bytes());
    assert_eq!(resp.status, "200 OK", "idempotent; body: {}", resp.body);
}

/// A bundle over the transfer ceiling flips the job to `failed` AND is
/// deleted from disk — no terminal "success" the download would refuse.
#[test]
fn pack_job_enforces_transfer_ceiling() {
    let _g = pack_lock();
    let root = TempDir::new("k2-pack-oversize");
    let project = root.path().join("Big WS");
    let home = root.path().join("home");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(&home).unwrap();
    write(&project.join("README.md"), "# Big WS — bigger than 1 byte\n");

    let job_id = "pack-test-oversize".to_string();
    super::insert_pack_job(super::PackJob {
        job_id: job_id.clone(),
        phase: "running",
        bundle_path: None,
        size_bytes: None,
        entry_count: None,
        scrubbed_secret_count: None,
        clone_id: None,
        threads: None,
        error: None,
        vault_carry_b64: None,
        vault_carry: None,
    });
    let opts = clone::CloneOptions {
        home_override: Some(home.clone()),
        ..Default::default()
    };
    // 1-byte ceiling: any real bundle is over it.
    super::run_pack_job(
        &job_id,
        &project.to_string_lossy(),
        &opts,
        &home,
        1,
        k2_core::overlay::transfer::ThreadsChoice::All,
        None,
        None,
    );

    let job = super::get_pack_job(&job_id).expect("job stays in the map");
    assert_eq!(job.phase, "failed");
    assert!(
        job.error.as_deref().unwrap_or("").contains("transfer ceiling"),
        "error must name the ceiling, got {:?}",
        job.error
    );
    assert!(job.bundle_path.is_none(), "failed job must not expose a path");
    let leftovers: Vec<_> = fs::read_dir(k2_core::paths::home_in_use(&home).join("clone-tmp"))
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().to_string_lossy().ends_with(".tar.gz"))
                .collect()
        })
        .unwrap_or_default();
    assert!(
        leftovers.is_empty(),
        "over-ceiling bundle must be deleted, found {leftovers:?}"
    );
}

#[test]
fn pack_status_rejects_unknown_job_id() {
    let params = std::collections::HashMap::from([(
        "job_id".to_string(),
        "no-such-job".to_string(),
    )]);
    let resp = super::handle_clone_pack_status(&params);
    assert_eq!(resp.status, "400 Bad Request", "body: {}", resp.body);
}

#[test]
fn pack_cleanup_rejects_unknown_job_and_running_job() {
    let _g = pack_lock();
    let resp = super::handle_clone_pack_cleanup(br#"{"job_id":"no-such-job"}"#);
    assert_eq!(resp.status, "400 Bad Request", "body: {}", resp.body);

    super::insert_pack_job(super::PackJob {
        job_id: "pack-test-running".to_string(),
        phase: "running",
        bundle_path: None,
        size_bytes: None,
        entry_count: None,
        scrubbed_secret_count: None,
        clone_id: None,
        threads: None,
        error: None,
        vault_carry_b64: None,
        vault_carry: None,
    });
    let resp = super::handle_clone_pack_cleanup(br#"{"job_id":"pack-test-running"}"#);
    assert_eq!(
        resp.status, "400 Bad Request",
        "running job must not be cleanable; body: {}",
        resp.body
    );
}

// ── #655 disk-leak cleanup ────────────────────────────────────────────

/// A successfully-unpacked bundle file must be deleted on the destination
/// so `~/.k2so/clone-tmp/*.tar.gz` doesn't accumulate over repeated clones.
#[test]
fn unpack_removes_the_uploaded_bundle_file() {
    let root = TempDir::new("k2-unpack-cleanup");
    let (bundle, _slug) = build_source_bundle(&root, Some(manager_settings()));

    // Simulate the uploaded bundle living under the dest's clone-tmp dir so
    // we assert the EXACT delete-after-unpack behaviour.
    let remote_home = root.path().join("remote-home");
    let clone_tmp = k2_core::paths::home_in_use(&remote_home).join("clone-tmp");
    fs::create_dir_all(&clone_tmp).unwrap();
    let uploaded = clone_tmp.join("My Agent-20260605-000000.tar.gz");
    fs::copy(&bundle, &uploaded).unwrap();
    assert!(uploaded.is_file(), "precondition: uploaded bundle present");

    let dest_parent = root.path().join("dest");
    fs::create_dir_all(&dest_parent).unwrap();

    let (project, _dest_path) =
        super::unpack_and_register(&uploaded, &dest_parent, &remote_home)
            .expect("unpack + register must succeed");

    assert!(
        !uploaded.exists(),
        "uploaded bundle must be deleted after a successful unpack, still at {}",
        uploaded.display()
    );

    let _ = pops::projects_delete(&project.id);
}

/// The stale-prune deletes an old `*.tar.gz` while leaving a fresh bundle
/// and any non-matching file untouched, and never recurses into subdirs.
#[test]
fn prune_stale_bundles_removes_only_old_tar_gz() {
    let root = TempDir::new("k2-prune");
    let tmp_dir = root.path().join(".k2").join("clone-tmp");
    fs::create_dir_all(&tmp_dir).unwrap();

    let stale = tmp_dir.join("old-workspace-20200101-000000.tar.gz");
    let fresh = tmp_dir.join("new-workspace-20260605-000000.tar.gz");
    let other = tmp_dir.join("keepme.txt");
    let nested_dir = tmp_dir.join("nested");
    let nested_bundle = nested_dir.join("deep-20200101-000000.tar.gz");
    write(&stale, "stale");
    write(&fresh, "fresh");
    write(&other, "not a bundle");
    fs::create_dir_all(&nested_dir).unwrap();
    write(&nested_bundle, "should not be touched (no recursion)");

    // Backdate the stale bundle's mtime to ~2 hours ago.
    let two_hours_ago = std::time::SystemTime::now()
        - std::time::Duration::from_secs(2 * 60 * 60);
    filetime_set(&stale, two_hours_ago);

    // Prune anything older than 1 hour.
    super::prune_stale_bundles(&tmp_dir, std::time::Duration::from_secs(60 * 60));

    assert!(
        !stale.exists(),
        "stale *.tar.gz must be pruned, still at {}",
        stale.display()
    );
    assert!(
        fresh.exists(),
        "fresh *.tar.gz must be left, missing at {}",
        fresh.display()
    );
    assert!(
        other.exists(),
        "non-matching file must be left untouched, missing at {}",
        other.display()
    );
    assert!(
        nested_bundle.exists(),
        "prune must NOT recurse into subdirs, missing at {}",
        nested_bundle.display()
    );
}

/// Set a file's mtime via `set-file-times`-style raw libc, with no extra
/// crate dep. We re-write the file then use `std::fs` + a filetime shim:
/// here we lean on the `filetime` crate if present, else fall back to
/// touching with a backdated time through a small unsafe utimes call.
#[cfg(windows)]
fn filetime_set(path: &Path, when: std::time::SystemTime) {
    let f = std::fs::OpenOptions::new().write(true).open(path).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    f.set_times(std::fs::FileTimes::new().set_accessed(when).set_modified(when))
        .unwrap_or_else(|e| panic!("set_times failed for {}: {e}", path.display()));
}

#[cfg(unix)]
fn filetime_set(path: &Path, when: std::time::SystemTime) {
    let dur = when
        .duration_since(std::time::UNIX_EPOCH)
        .expect("time before epoch");
    let secs = dur.as_secs() as libc::time_t;
    let micros = dur.subsec_micros() as libc::suseconds_t;
    let tv = [
        libc::timeval { tv_sec: secs, tv_usec: micros },
        libc::timeval { tv_sec: secs, tv_usec: micros },
    ];
    let cpath = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    let rc = unsafe { libc::utimes(cpath.as_ptr(), tv.as_ptr()) };
    assert_eq!(rc, 0, "utimes failed for {}", path.display());
}

// ── 0.46.0 slice B: the bundle carries the Threads; unpack imports them ──

/// A registered source workspace with a pinned Chat that has Thread lines
/// and Chatter, and its Claude session on disk under `src_home`.
fn threads_source(root: &TempDir, name: &str) -> (PathBuf, PathBuf, String, String) {
    let project = root.path().join("source").join(name);
    let src_home = root.path().join("src-home");
    fs::create_dir_all(&project).unwrap();
    write(&project.join("README.md"), "# threads source\n");
    let canon = dunce::canonicalize(&project).unwrap();
    let slug = k2_core::chat_history::claude_project_hash(&canon.to_string_lossy());
    let sid = uuid::Uuid::new_v4().to_string();
    write(&src_home.join(".claude/projects").join(&slug).join(format!("{sid}.jsonl")), "{\"type\":\"live\"}\n");
    let p = pops::projects_add_without_git(&canon.to_string_lossy()).expect("register source");
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::WorkspaceSession::upsert(&conn, &uuid::Uuid::new_v4().to_string(), &p.id, None, Some(&sid), "claude", "system", "stopped")
        .unwrap();
    let handle = k2_core::workspace_session_handles::workspace_address_name(&conn, &p.id).unwrap();
    k2_core::overlay::post_thread(&conn, &sid, &p.id, &handle, &handle, "first line", "thread").unwrap();
    k2_core::overlay::post_thread_with_origin(
        &conn, &sid, &p.id, "Rosita", &handle, "owner line", "compose", None,
        Some(k2_core::overlay::PostAuthor::owner()),
    )
    .unwrap();
    k2_core::overlay::record_chatter(&conn, &sid, &p.id, None, "peer", &handle, "ct chatter never travels", "msg", "accepted", None)
        .unwrap();
    (canon, src_home, p.id, sid)
}

/// Same daemon (the clone re-pins the source's session id): the Threads
/// land as pending history under `import:<id>` and the source Thread is
/// untouched (CL11). The manifest carries the clone id + summary.
///
/// The export's `source_host` (part of every import key) comes from
/// `$HOME/.k2/tunnel.json` (`default_source_host`), read once for the
/// bundle and again for the re-export below. Without the HOME lock a
/// parallel test's `TempHome` could swap `$HOME` between the two reads (a
/// box whose real home has a paired tunnel.json, like the Linux gate, then
/// answers `<sub>.k2.dev` once and the hostname the other time): new keys,
/// so the "adds nothing" re-import imported 2. The test holds a temp HOME
/// for its whole run, so both reads see the same file.
#[test]
fn bundle_carries_threads_and_unpack_imports_them_without_touching_the_source() {
    let _home = crate::test_support::TempHome::new();
    let root = TempDir::new("ct-daemon-threads");
    let (project, src_home, src_id, sid) = threads_source(&root, "Threads Agent");
    let opts = clone::CloneOptions { home_override: Some(src_home.clone()), ..Default::default() };
    let out = match super::build_workspace_bundle(
        &project.to_string_lossy(),
        &opts,
        &src_home,
        ThreadsChoice::All,
        Some("ct-clone-daemon-1".into()),
    ) {
        Ok(o) => o,
        Err(super::BundleError::BadRequest(e)) | Err(super::BundleError::Internal(e)) => panic!("bundle: {e}"),
    };
    assert_eq!(out.clone_id, "ct-clone-daemon-1");
    let summary = out.threads.expect("threads summary");
    assert_eq!((summary.conversations, summary.docs), (1, 2), "Thread lines only, no Chatter");
    let m = clone::read_manifest_from_bundle(&out.bundle_path).unwrap();
    assert_eq!(m.clone_id.as_deref(), Some("ct-clone-daemon-1"));
    assert_eq!(m.threads, Some(summary));

    let dest_parent = root.path().join("dest");
    let remote_home = root.path().join("remote-home");
    fs::create_dir_all(&dest_parent).unwrap();
    fs::create_dir_all(&remote_home).unwrap();
    let res = super::unpack_and_register_with_threads(&out.bundle_path, &dest_parent, &remote_home)
        .expect("unpack + register");
    assert_eq!(res.threads_error, None);
    assert_eq!(res.clone_id.as_deref(), Some("ct-clone-daemon-1"));
    let rep = res.threads.expect("threads imported");
    assert_eq!((rep.docs_imported, rep.docs_skipped), (2, 0));
    assert!(rep.pending, "the shared pin belongs to the source: waits for the clone's own pin");
    let key = &rep.conversations[0].local_conversation_id;
    assert!(k2_core::overlay::transfer::is_import_key(key), "{key}");
    let docs = k2_core::overlay::read_thread(key, 0).unwrap();
    assert_eq!(docs.len(), 3, "divider + 2 lines");
    assert!(docs[0].doc.imported.as_ref().unwrap().divider);
    assert!(docs.iter().all(|i| !i.doc.body.as_deref().unwrap_or("").contains("chatter")));
    let src_docs = k2_core::overlay::read_thread(&sid, 0).unwrap();
    assert_eq!(src_docs.len(), 2, "source Thread untouched");
    assert!(src_docs.iter().all(|i| i.doc.imported.is_none()));
    // A second import of the same bundle's Threads adds nothing.
    let json = k2_core::overlay::transfer::ThreadsExport::parse(
        &super::export_threads_for_clone(&project.to_string_lossy(), ThreadsChoice::All, "ct-clone-daemon-1", None)
            .unwrap()
            .expect("export")
            .0,
    )
    .unwrap();
    assert_eq!(json.source_host, rep.source_host, "the re-export names the same source host as the bundle");
    let again = super::import_threads_for_clone(&res.project.id, &m, &json.to_json().unwrap(), &Default::default()).unwrap();
    assert_eq!((again.docs_imported, again.docs_skipped), (0, 2));
    // An export from another clone id is refused for this bundle.
    let mut other = json.clone();
    other.clone_id = "someone-else".into();
    let err = super::import_threads_for_clone(&res.project.id, &m, &other.to_json().unwrap(), &Default::default())
        .unwrap_err();
    assert!(err.contains("belongs to clone"), "{err}");

    let _ = pops::projects_delete(&res.project.id);
    let _ = pops::projects_delete(&src_id);
}

/// "Bring the Thread" unticked: no threads file, no summary, nothing
/// imported, and the clone still lands.
#[test]
fn threads_none_leaves_them_behind() {
    let _home = crate::test_support::TempHome::new();
    let root = TempDir::new("ct-daemon-nothreads");
    let (project, src_home, src_id, _sid) = threads_source(&root, "Quiet Agent");
    let opts = clone::CloneOptions { home_override: Some(src_home.clone()), ..Default::default() };
    let out = match super::build_workspace_bundle(&project.to_string_lossy(), &opts, &src_home, ThreadsChoice::None, None) {
        Ok(o) => o,
        Err(super::BundleError::BadRequest(e)) | Err(super::BundleError::Internal(e)) => panic!("bundle: {e}"),
    };
    assert!(out.threads.is_none());
    assert!(!out.clone_id.is_empty(), "a clone id is always minted");
    let m = clone::read_manifest_from_bundle(&out.bundle_path).unwrap();
    assert_eq!(m.threads, None);
    let dest_parent = root.path().join("dest");
    let remote_home = root.path().join("remote-home");
    fs::create_dir_all(&dest_parent).unwrap();
    fs::create_dir_all(&remote_home).unwrap();
    let res = super::unpack_and_register_with_threads(&out.bundle_path, &dest_parent, &remote_home).unwrap();
    assert!(res.threads.is_none() && res.threads_error.is_none());
    let _ = pops::projects_delete(&res.project.id);
    let _ = pops::projects_delete(&src_id);
}

#[test]
fn bundle_body_threads_defaults_to_all_and_parses_every_form() {
    let b: super::BundleBody = serde_json::from_str(r#"{"project_path":"/x"}"#).unwrap();
    assert_eq!(b.threads, ThreadsChoice::All, "Bring the Thread is ticked by default (D3)");
    let b: super::BundleBody = serde_json::from_str(r#"{"project_path":"/x","threads":"none"}"#).unwrap();
    assert_eq!(b.threads, ThreadsChoice::None);
    let b: super::BundleBody = serde_json::from_str(r#"{"project_path":"/x","threads":{"sinceDays":30},"clone_id":"c1"}"#).unwrap();
    assert_eq!((b.threads, b.clone_id.as_deref()), (ThreadsChoice::SinceDays(30), Some("c1")));
    assert!(serde_json::from_str::<super::BundleBody>(r#"{"project_path":"/x","threads":"maybe"}"#).is_err());
}
