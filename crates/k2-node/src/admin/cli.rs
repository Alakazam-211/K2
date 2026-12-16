//! `k2-node admin …` (prd-k2-node-admin-v1 §13.2, "at the node machine").

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use k2_node_proto::admin::Level;
use k2_node_proto::crypto;

use super::config::{self, AdminFile};
use super::exec::{ExecPaths, Executor, LocalRequest, LocalResponse, Platform, SystemPlatform};
use super::server;
use super::units::{self, AdminUnitParams};

fn need_root(what: &str) -> Result<(), String> {
    if unsafe { libc::geteuid() } != 0 {
        return Err(format!("{what} runs as root at this machine (sudo k2-node admin …)"));
    }
    Ok(())
}

fn platform() -> Arc<dyn Platform> {
    #[cfg(feature = "test-keys")]
    if let Some(h) = std::env::var_os("K2_NODE_ADMIN_TEST_HOOK") {
        return Arc::new(super::exec::HookPlatform(PathBuf::from(h)));
    }
    Arc::new(SystemPlatform)
}

/// `admin serve` (root; started by systemd/launchd).
pub fn serve(paths: ExecPaths, socket: &Path) -> Result<(), String> {
    need_root("admin serve")?;
    super::exec::ensure_state_dir(&paths.state_dir)?;
    let node_user = config::read(&paths.config_dir.join(config::ADMIN_FILE))
        .ok()
        .flatten()
        .map(|c| c.node_user)
        .unwrap_or_else(|| config::default_node_user().to_string());
    let rule = server::PeerRule::for_node_user(&node_user);
    let gid = server::user_ids(&node_user).map(|(_, g)| g);
    let l = server::listener(socket, gid)?;
    let mut exec = Executor::new(paths, platform());
    exec.exit_after_update = true;
    // A health gate that was running when the executor died resumes.
    super::update::resume_pending(&exec);
    // An owner change the last executor didn't finish goes on first, while
    // control still says `draining` (prd-macos-tenant-compute-v1 MT33).
    // In the background: it holds control at `draining` and waits for
    // running jobs first (review F1); control stays held until it's done.
    super::owner::spawn_resume(&exec);
    // A drain the last executor left behind never keeps the owner's
    // control at `draining` (B-M2).
    super::update::recover_drain(&exec);
    // The node's plist as this build writes it (0.46.13: ProcessType):
    // updates swap only the binary, so a changed one is applied here, at
    // a drained moment (macOS).
    super::service::refresh_on_start(&exec);
    // needrestart never restarts a job unit (it killed a running job).
    if cfg!(target_os = "linux") {
        match super::jobs::keep_needrestart_off_job_units(Path::new(super::jobs::NEEDRESTART_DIR)) {
            Ok(true) => crate::nlog!("admin executor: told needrestart to leave k2job-* units alone ({}/{})", super::jobs::NEEDRESTART_DIR, super::jobs::NEEDRESTART_DROPIN),
            Ok(false) => {}
            Err(e) => crate::nlog!("admin executor: needrestart drop-in: {e}"),
        }
    }
    // Pool hosts: a VM a crash or a reboot left behind is released, and
    // its account caches go back to root (logged).
    super::vmops::recover_on_start(&exec);
    // TODO(0.46.5): drop with the legacy mark read.
    super::update::remove_legacy_mark(&exec.paths.config_dir);
    crate::nlog!("admin executor {} serving (peers: root, {node_user})", crate::PRODUCT_VERSION);
    let reexec = exec.reexec.clone();
    server::serve(&exec, &rule, l, &|| reexec.load(Ordering::SeqCst))?;
    crate::nlog!("admin executor: exiting so the service manager starts the updated binary");
    Ok(())
}

/// The controller key from the node's own pin, as root sees it now (the
/// person at the machine is confirming it by running this).
fn controller_from_node_pin(home: &Path) -> Result<Option<(String, Vec<u8>)>, String> {
    let layout = crate::paths::Layout::new(home, "/nonexistent");
    match crate::identity::read_pin(&layout.pin())? {
        Some(p) if !p.revoked => Ok(Some((p.controller_fp.clone(), p.controller_spki()?))),
        _ => Ok(None),
    }
}

/// `admin init` (installer): create admin.toml when missing, set the
/// level when given, pin the controller when the node is enrolled.
pub fn init(config_dir: &Path, home: &Path, level: Option<Level>, auto_update: Option<&str>) -> Result<String, String> {
    need_root("admin init")?;
    init_unchecked(config_dir, home, level, auto_update)
}

/// `admin init` after its root check (the unit tests run this part).
fn init_unchecked(config_dir: &Path, home: &Path, level: Option<Level>, auto_update: Option<&str>) -> Result<String, String> {
    let path = config_dir.join(config::ADMIN_FILE);
    let mut f = match config::read(&path)? {
        Some(c) => c.file,
        None => AdminFile::default(),
    };
    if let Some(l) = level {
        f.remote_admin = l.as_str().into();
    }
    if let Some(a) = auto_update {
        f.auto_update = a.to_string();
    }
    if let Some((fp, der)) = controller_from_node_pin(home)? {
        repin(&mut f, &fp, &der);
    }
    config::write(&path, &f)?;
    Ok(format!(
        "remote admin: {}; controller: {}; approval keys: {}; auto update: {}",
        f.remote_admin,
        f.controller_fp.as_deref().map(|s| &s[..16]).unwrap_or("not pinned yet (enroll, then sudo k2-node admin pin)"),
        f.approval_keys.len(),
        f.auto_update
    ))
}

/// Pin `fp` as the controller root trusts. A new controller (another than
/// the one pinned) drops every approval key: they were the old owner's, and
/// the new owner pins its own (first pin). The one rule for `admin init` and
/// `admin pin`; before 0.46.20 init kept the old owner's keys.
fn repin(f: &mut AdminFile, fp: &str, der: &[u8]) {
    if f.controller_fp.as_deref().is_some_and(|old| old != fp) {
        f.approval_keys.clear();
    }
    f.controller_fp = Some(fp.to_string());
    f.controller_key = Some(crypto::b64(der));
}

/// `admin pin`: copy the enrolled controller's key into root's admin.toml.
pub fn pin(config_dir: &Path, home: &Path) -> Result<String, String> {
    need_root("admin pin")?;
    let path = config_dir.join(config::ADMIN_FILE);
    let mut f = config::read(&path)?.map(|c| c.file).unwrap_or_default();
    let (fp, der) = controller_from_node_pin(home)?.ok_or("this node is not enrolled (k2-node status); enroll first")?;
    repin(&mut f, &fp, &der);
    config::write(&path, &f)?;
    Ok(format!("pinned controller {fp}"))
}

/// After an enrol: a note when root's admin.toml in `config_dir` pins a
/// controller other than `enrolled_fp`, the one the node just enrolled
/// with (a re-enrol without `admin pin`). Jobs run on the node's own pin,
/// but root refuses every remote admin command and update until someone
/// runs `sudo k2-node admin pin`. `None` when root pins this controller,
/// pins none yet (`admin init` pins it) or has no admin.toml.
pub fn enroll_pin_note(config_dir: &Path, enrolled_fp: &str) -> Option<String> {
    let path = config_dir.join(config::ADMIN_FILE);
    match config::read(&path) {
        Ok(Some(c)) => match c.file.controller_fp.as_deref() {
            Some(fp) if fp != enrolled_fp => Some(format!(
                "note: root's {} pins another controller ({}), so it will refuse remote admin and updates from this one.\n\
                 Run once at this machine: sudo k2-node admin pin",
                path.display(),
                fp.get(..16).unwrap_or(fp),
            )),
            _ => None,
        },
        Ok(None) => None,
        Err(e) => Some(format!(
            "note: couldn't check which controller root pins ({e}). If remote admin or updates are refused, run once at this machine: sudo k2-node admin pin"
        )),
    }
}

/// `admin level off|policy|full` (raising is only possible here).
pub fn level(config_dir: &Path, l: Level) -> Result<String, String> {
    need_root("admin level")?;
    let path = config_dir.join(config::ADMIN_FILE);
    let mut f = config::read(&path)?.map(|c| c.file).unwrap_or_default();
    let was = f.remote_admin.clone();
    f.remote_admin = l.as_str().into();
    config::write(&path, &f)?;
    let _ = super::store::Audit::new(&config::default_state_dir().join("audit.log")).append(
        super::store::AuditEntry { event: "level".into(), detail: serde_json::json!({"from": was, "to": l.as_str(), "by": "local"}), ..Default::default() },
        crate::util::now(),
    );
    Ok(format!("remote admin: {was} → {}", l.as_str()))
}

/// `admin job-uid on|off` and `admin lane-secrets on|off` (0.46.10, CI on
/// compute preview, both off by default): the machine owner's opt-ins in
/// admin.toml. `which` is `job_uid_pool` or `lane_secrets`. Restart k2-node
/// (and k2-node-admin for the pool) for it to take effect.
pub fn ci_opt_in(config_dir: &Path, which: &str, on: bool) -> Result<String, String> {
    need_root(&format!("admin {}", which.replace('_', "-")))?;
    let path = config_dir.join(config::ADMIN_FILE);
    let mut f = config::read(&path)?.map(|c| c.file).unwrap_or_default();
    let was = match which {
        "job_uid_pool" => std::mem::replace(&mut f.job_uid_pool, on),
        "lane_secrets" => std::mem::replace(&mut f.lane_secrets, on),
        o => return Err(format!("{o:?}: job_uid_pool or lane_secrets")),
    };
    config::write(&path, &f)?;
    let _ = super::store::Audit::new(&config::default_state_dir().join("audit.log")).append(
        super::store::AuditEntry { event: which.into(), detail: serde_json::json!({"from": was, "to": on, "by": "local"}), ..Default::default() },
        crate::util::now(),
    );
    Ok(format!(
        "{which}: {} → {} (CI on compute preview). Restart the node for it to take effect (systemctl restart k2-node-admin k2-node, or the launchd equivalents).",
        if was { "on" } else { "off" },
        if on { "on" } else { "off" }
    ))
}

/// `admin cache-gens on|off` (prd-compute-blacksmith-class-v1 §4.1, off by
/// default): the machine owner's switch, in its own root file
/// (`cache-gens.toml`, BK-16). `on` is refused on a machine that can't
/// wall jobs (`cache_gens_needs_wall`, BK-2): Linux needs the job user set
/// up (`jobs.toml`), macOS needs Seatbelt. 0.47.6: `on` is also refused
/// where the node's home can't clone (`cache_gens_no_clone`: ext4 would
/// copy every fork byte for byte) unless `allow_copy`.
pub fn cache_gens(config_dir: &Path, home: &Path, on: bool, allow_copy: bool) -> Result<String, String> {
    need_root("admin cache-gens")?;
    // Where the generations will live: the gens root once it exists (a
    // cache volume may be mounted there), else the home it goes in.
    let gens = crate::gens::gens_root(home);
    let at = if gens.is_dir() { gens } else { home.to_path_buf() };
    let clone = if on { Some(crate::gens::probe_clone_at(&at)?) } else { None };
    if on {
        if let Some(why) = crate::gens::mount_split(&crate::gens::gens_roots(home)) {
            return Err(why);
        }
    }
    cache_gens_unchecked(config_dir, on, crate::wall::network_none_supported(config_dir), clone.as_ref().map(|(fs, m)| (fs.as_str(), *m)), allow_copy)
}

/// [`cache_gens`] without the root check (`walled`: this machine can wall
/// jobs; `clone`: what the probe of the node's home found, for `on`).
pub fn cache_gens_unchecked(config_dir: &Path, on: bool, walled: bool, clone: Option<(&str, k2_node_proto::gens::CloneMethod)>, allow_copy: bool) -> Result<String, String> {
    if on && !walled {
        return Err(format!(
            "{}: this machine has no job wall, so a job could reach the shared build copies. Set it up first (sudo k2-node setup; Linux: sudo k2-node admin job-user k2job)",
            k2_node_proto::gens::codes::CACHE_GENS_NEEDS_WALL
        ));
    }
    if on {
        if let Some(why) = no_clone_refusal(clone, allow_copy) {
            return Err(why);
        }
    }
    let mut f = crate::gens::read_switch(config_dir);
    let was = std::mem::replace(&mut f.on, on);
    crate::gens::write_switch(config_dir, &f)?;
    let _ = super::store::Audit::new(&config::default_state_dir().join("audit.log")).append(
        super::store::AuditEntry { event: "cache_gens".into(), detail: serde_json::json!({"from": was, "to": on, "by": "local"}), ..Default::default() },
        crate::util::now(),
    );
    Ok(format!(
        "cache generations: {} → {}. Restart k2-node for it to take effect (systemctl restart k2-node, or the launchd equivalent).",
        if was { "on" } else { "off" },
        if on { "on" } else { "off" }
    ))
}

/// Why `cache-gens on` is refused for the probed filesystem, if it is:
/// no probe at all, or one that found only byte copies (ext4 and the
/// like) without `allow_copy`. Clonefile (APFS), reflink (XFS with
/// `reflink=1`, btrfs) and btrfs subvolumes are fine.
pub fn no_clone_refusal(clone: Option<(&str, k2_node_proto::gens::CloneMethod)>, allow_copy: bool) -> Option<String> {
    use k2_node_proto::gens::CloneMethod;
    match clone {
        None => Some(format!("{}: the node's home wasn't probed for clones", k2_node_proto::gens::codes::CACHE_GENS_NO_CLONE)),
        Some((_, CloneMethod::Clonefile | CloneMethod::Reflink | CloneMethod::Subvolume)) => None,
        Some((_, CloneMethod::Copy)) if allow_copy => None,
        Some((fs, CloneMethod::Copy)) => Some(format!(
            "{}: the node's home is on {fs}, which can't clone files, so every job would start from a full byte copy of the build (slow, and double the disk). \
             Put the node's home on APFS (macOS), XFS made with reflink=1, or btrfs, then turn it on. To turn it on anyway (testing only): sudo k2-node admin cache-gens on --allow-copy",
            k2_node_proto::gens::codes::CACHE_GENS_NO_CLONE
        )),
    }
}

/// `admin audit`: check the chain, print the tail.
pub fn audit(state_dir: &Path, tail: usize, json: bool) -> Result<(), String> {
    let lines = super::store::Audit::new(&state_dir.join("audit.log")).verify()?;
    let start = lines.len().saturating_sub(tail);
    for l in &lines[start..] {
        if json {
            println!("{}", serde_json::to_string(l).map_err(|e| e.to_string())?);
        } else {
            println!(
                "{:>5} {} {:<8} {} {} {}",
                l.seq,
                l.at,
                l.event,
                l.verb.as_deref().unwrap_or("-"),
                l.cmd_id.as_deref().unwrap_or("-"),
                l.code.as_deref().unwrap_or("")
            );
        }
    }
    eprintln!("audit chain ok ({} lines)", lines.len());
    Ok(())
}

/// `admin status`: what the executor says about itself.
pub fn status(socket: &Path) -> Result<(), String> {
    match server::request(socket, &LocalRequest::Status, None, Duration::from_secs(5)) {
        Ok(LocalResponse::Status(s)) => {
            println!("{}", serde_json::to_string_pretty(&s).map_err(|e| e.to_string())?);
            Ok(())
        }
        Ok(other) => Err(format!("unexpected answer: {other:?}")),
        Err(e) => Err(e.to_string()),
    }
}

/// `admin install-files`: render the executor's service files (installers).
pub fn install_files(os: &str, p: &AdminUnitParams<'_>, out: &Path) -> Result<Vec<PathBuf>, String> {
    std::fs::create_dir_all(out).map_err(|e| format!("create {}: {e}", out.display()))?;
    let files: Vec<(&str, String)> = match os {
        "linux" => vec![(units::LINUX_SOCKET_UNIT, units::render_socket_unit(p)), (units::LINUX_SERVICE_UNIT, units::render_service_unit(p))],
        "macos" => vec![("dev.k2.node-admin.plist", units::render_plist(p))],
        o => return Err(format!("--os {o:?}: use linux or macos")),
    };
    let mut written = Vec::new();
    for (n, b) in files {
        let path = out.join(n);
        std::fs::write(&path, b).map_err(|e| format!("write {}: {e}", path.display()))?;
        written.push(path);
    }
    Ok(written)
}

#[cfg(test)]
mod init_tests {
    use super::*;
    use k2_node_proto::admin::ApprovalSigner;
    use k2_node_proto::crypto::SigningKey;

    /// The node enrolled to controller `k` (its own pin, as `enroll` writes it).
    fn enrol(home: &Path, k: &SigningKey) {
        let layout = crate::paths::Layout::new(home, "/nonexistent");
        let mut pin = crate::identity::Pin::for_test("n1");
        pin.controller_fp = k.fingerprint();
        pin.controller_public_key_pem = k.spki_pem();
        std::fs::create_dir_all(layout.pin().parent().unwrap()).unwrap();
        crate::identity::write_pin(&layout.pin(), &pin).unwrap();
    }

    /// `admin init` on a node that changed controller keeps none of the old
    /// owner's approval keys; the same controller again keeps its keys (no
    /// needless lockout).
    #[test]
    fn init_with_a_new_controller_drops_the_old_owners_approval_keys() {
        let d = crate::util::temp_dir("admin-init-repin");
        let (cfg, home) = (d.join("etc"), d.join("home"));
        std::fs::create_dir_all(&cfg).unwrap();
        let (old, new) = (SigningKey::generate().unwrap(), SigningKey::generate().unwrap());
        let key = ApprovalSigner::generate().unwrap().public().encode();
        let path = cfg.join(config::ADMIN_FILE);
        let start = AdminFile { controller_fp: Some(old.fingerprint()), controller_key: Some(crypto::b64(old.spki_der())), approval_keys: vec![key.clone()], ..Default::default() };
        config::write(&path, &start).unwrap();
        enrol(&home, &old);
        init_unchecked(&cfg, &home, None, None).unwrap();
        assert_eq!(config::read(&path).unwrap().unwrap().file.approval_keys, vec![key.clone()], "the same controller keeps its keys");
        enrol(&home, &new);
        init_unchecked(&cfg, &home, None, None).unwrap();
        let f = config::read(&path).unwrap().unwrap().file;
        assert_eq!(f.controller_fp.as_deref(), Some(new.fingerprint().as_str()));
        assert!(f.approval_keys.is_empty(), "init with a new controller kept the old owner's approval keys: {:?}", f.approval_keys);
    }

    /// A re-enrol to another controller with root still pinning the old
    /// one: the enrol says to run `admin pin`. The same controller, no
    /// pin yet, or no admin.toml: nothing to say.
    #[test]
    fn enrol_notes_a_root_pin_of_another_controller() {
        let d = crate::util::temp_dir("admin-enrol-note");
        let cfg = d.join("etc");
        std::fs::create_dir_all(&cfg).unwrap();
        let (old, new) = (SigningKey::generate().unwrap(), SigningKey::generate().unwrap());
        assert_eq!(enroll_pin_note(&cfg, &new.fingerprint()), None, "no admin.toml");
        let path = cfg.join(config::ADMIN_FILE);
        config::write(&path, &AdminFile::default()).unwrap();
        assert_eq!(enroll_pin_note(&cfg, &new.fingerprint()), None, "nothing pinned yet: admin init pins it");
        config::write(&path, &AdminFile { controller_fp: Some(old.fingerprint()), controller_key: Some(crypto::b64(old.spki_der())), ..Default::default() }).unwrap();
        assert_eq!(enroll_pin_note(&cfg, &old.fingerprint()), None, "root pins this controller");
        let note = enroll_pin_note(&cfg, &new.fingerprint()).expect("a stale root pin is named");
        assert!(note.contains("sudo k2-node admin pin"), "{note}");
        assert!(note.contains(&old.fingerprint()[..16]), "{note}");
        std::fs::write(&path, "remote_admin = \"root\"\n").unwrap();
        let note = enroll_pin_note(&cfg, &new.fingerprint()).expect("an unreadable admin.toml is said");
        assert!(note.contains("couldn't check") && note.contains("sudo k2-node admin pin"), "{note}");
    }
}
