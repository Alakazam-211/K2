//! The 12-09 switch on a real Mac (K2 0.46.20 to K5 0.47.2), as 0.47.3
//! fixes it. A child of `tests` (its scene and helpers).
//!
//! 1. launchd opened K5's daemon's logs under `~/.k5` at its spawn, so the
//!    home move refused (both homes real). The plan's real plist now logs
//!    outside both homes.
//! 2. The undo's sweep ran in K5's app, which can't delete K5's vault
//!    items (they trust K5's daemon only, owner entry included: -25244),
//!    and it stopped at the first one: `anchor` and `kek` stayed and K2's
//!    Restore was blocked (its fact 4). The vault items now go through K5's
//!    daemon, the sweep goes on past a failure and names each one.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use super::*;
use crate::k5_bridge::keychain::{KcError, Keychain};
use crate::k5_bridge::receive::control::Answer;
use crate::k5_bridge::receive::{K5Names, Received, VaultWritten};
use crate::k5_bridge::secret_buf::SecretBuf;
use crate::takeover::handover_hooks::{sweep_after_undo, Handover, HelperPipe};

const VAULT: &str = "dev.k5.vault";
const CONNECT: &str = "dev.k5.connect.account";
/// What a vault item holds here: never in an error, a log or a report.
const SECRET: &[u8] = b"K5TEST-VAULT-KEY-0123456789abcdef";
const K2_JOBS: [&str; 4] = ["dev.k2.daemon", "dev.k2.menubar", "dev.k2.deskd", "dev.k2.claude-auth"];

fn names() -> K5Names {
    K5Names {
        vault: VAULT.into(),
        connect: CONNECT.into(),
        host_token: "dev.k5.connect.host-token".into(),
        host_password: "dev.k5.connect.host-password".into(),
        voice: "dev.k5.voice.device".into(),
    }
}

/// (service, account) -> (data, the programs the item's owner entry
/// trusts): the legacy keychain's rule that only those may delete it.
type Items = Arc<Mutex<BTreeMap<(String, String), (Vec<u8>, Vec<&'static str>)>>>;

/// The keychain as one program sees it.
struct View {
    items: Items,
    me: &'static str,
}

impl Keychain for View {
    fn read_into(&self, service: &str, account: &str, buf: &mut SecretBuf) -> Result<bool, KcError> {
        match self.items.lock().unwrap().get(&(service.into(), account.into())) {
            None => Ok(false),
            Some((d, owners)) if owners.contains(&self.me) => {
                buf.push(d).map_err(|e| KcError::new("keychain-error", e.to_string()))?;
                Ok(true)
            }
            Some(_) => Err(KcError::new("keychain-error", format!("read {service}/{account} (-25293)"))),
        }
    }
    fn accounts(&self, service: &str) -> Result<Vec<String>, KcError> {
        Ok(self.items.lock().unwrap().keys().filter(|(s, _)| s == service).map(|(_, a)| a.clone()).collect())
    }
    fn delete(&self, service: &str, account: &str) -> Result<bool, KcError> {
        let mut items = self.items.lock().unwrap();
        match items.get(&(service.into(), account.into())) {
            None => Ok(false),
            Some((_, owners)) if owners.contains(&self.me) => {
                items.remove(&(service.into(), account.into()));
                Ok(true)
            }
            // What macOS answered K5's app on 12-09.
            Some(_) => Err(KcError::new("keychain-error", format!("delete {service}/{account} (-25244)"))),
        }
    }
    fn put_checked(&self, service: &str, account: &str, data: &[u8]) -> Result<(), KcError> {
        self.items.lock().unwrap().insert((service.into(), account.into()), (data.to_vec(), vec![self.me]));
        Ok(())
    }
    fn access_is_ours(&self, service: &str, account: &str) -> Result<bool, KcError> {
        Ok(self.items.lock().unwrap().get(&(service.into(), account.into())).is_some_and(|(_, o)| o.contains(&self.me)))
    }
}

/// The handover helper: the sign-in at `start` (K5's app and daemon
/// trusted), the four vault items at `write-vault` (K5's daemon only, as
/// `write_exact_pinned` writes them). It is on no item's list itself.
struct Helper(Items);

impl HelperPipe for Helper {
    fn start(&mut self) -> Result<Answer<Received>, String> {
        self.0.lock().unwrap().insert((CONNECT.into(), "session".into()), (b"session".to_vec(), vec!["app", "daemon"]));
        Ok(Answer::Ok(Received {
            from_version: crate::takeover_marker::bridge_version().into(),
            hosts: Vec::new(),
            written: vec![format!("{CONNECT}/session")],
            vault: true,
            session_sha256: Some("d".repeat(64)),
            k2_version: crate::takeover_marker::bridge_version().into(),
            k2_cdhash: "ab".into(),
        }))
    }
    fn write_vault(&mut self) -> Result<Answer<VaultWritten>, String> {
        let mut items = self.0.lock().unwrap();
        for a in crate::k5_bridge::receive::VAULT_WRITE_ORDER {
            items.insert((VAULT.into(), a.into()), (SECRET.to_vec(), vec!["daemon"]));
        }
        Ok(Answer::Ok(VaultWritten { written: crate::k5_bridge::receive::VAULT_WRITE_ORDER.iter().map(|a| format!("{VAULT}/{a}")).collect() }))
    }
    fn abort_and_close(self: Box<Self>) -> Result<(), String> {
        Ok(())
    }
    fn close(self: Box<Self>) -> Result<(), String> {
        Ok(())
    }
}

/// K2 0.46.20 as on the 12-09 Mac: all four of its jobs loaded.
fn mac_scene() -> FakeOs {
    let os = scene();
    for l in ["dev.k2.deskd", "dev.k2.claude-auth"] {
        os.put(&format!("{AGENTS}/{l}.plist"), &format!("{l} plist"));
        os.loaded.borrow_mut().insert(l.to_string());
    }
    os
}

fn mac_plan() -> Plan {
    let mut p = plan();
    p.old_jobs = super::super::plan::predecessor::LAUNCH_AGENTS.iter().map(|l| job(l)).collect();
    p
}

/// The real Mac plan's daemon plist (`Plan::for_this_mac`), in the scene's
/// test plan.
fn with_real_plist(mut p: Plan) -> Plan {
    let own = super::super::plan::OwnIds { bundle_id: "dev.k5.app", launch_agents: &["dev.k5.daemon"], cli_names: &["k5", "k2"], version: "0.47.3" };
    let real = Plan::for_this_mac(Path::new(HOME), Path::new(K5_APP), Path::new(K5_DAEMON), Path::new(K5_CLI), &own).unwrap();
    p.new_daemon_file = real.new_daemon_file;
    p.new_log_dir = real.new_log_dir;
    p
}

fn logs_of(p: &Plan) -> Vec<PathBuf> {
    let text = String::from_utf8(p.new_daemon_file.clone().expect("a plist")).unwrap();
    ["StandardErrorPath", "StandardOutPath"]
        .iter()
        .map(|k| PathBuf::from(super::super::fake::plist_string(&text, k).unwrap_or_else(|| panic!("no {k} in {text}"))))
        .collect()
}

/// 1: the real plist's logs, opened by launchd at the spawn, don't make
/// `~/.k5`; K5's daemon moves the home and commits. The bite: the 0.47.2
/// plist (logs in `~/.k5`) makes the move refuse and the switch roll back.
#[test]
fn the_real_plists_logs_dont_make_the_new_home_and_the_move_lands() {
    let p = with_real_plist(plan());
    let logs = logs_of(&p);
    for log in &logs {
        assert!(!log.starts_with(NEW), "a log in the new home: {log:?}");
        if crate::brand::BRAND_ID != "k2" {
            assert!(!log.starts_with(OLD), "a log in K2's home: {log:?}");
            assert!(log.starts_with(format!("{HOME}/Library/Logs/")), "{log:?}");
        }
    }
    if crate::brand::BRAND_ID != "k2" {
        assert_eq!(p.new_log_dir.as_deref(), logs[0].parent(), "start-new makes the logs' folder");
    }
    let os = scene();
    let log_dir = p.new_log_dir.clone();
    let out = Takeover::new(p, &os, vec![]).run();
    assert!(matches!(out, Outcome::Done(_)), "{out:?}");
    if let Some(d) = log_dir {
        assert_eq!(os.node(&d.to_string_lossy()), Some(Node::Dir));
        // start-new makes it (0700, `ensure_private_dir`) before the job
        // starts: when it can't, the job never starts.
        let os = scene();
        os.fail("private", &d.to_string_lossy());
        match Takeover::new(with_real_plist(plan()), &os, vec![]).run() {
            Outcome::RolledBack { step, why } => assert!(step == START_NEW && why.contains("can't make"), "{why}"),
            other => panic!("{other:?}"),
        }
        assert!(os.logged("bootstrap dev.k5.daemon").is_none(), "the job never started");
    }
    assert_eq!(os.node(NEW), Some(Node::Dir), "the home moved");
    assert_eq!(os.node(OLD), Some(Node::Link(NEW.into())));
    for log in &logs {
        assert!(matches!(os.node(&os.resolve(log).to_string_lossy()), Some(Node::File(_))), "launchd opened {log:?}");
    }

    // The bite: the same plist with 0.47.2's logs, in ~/.k5.
    let mut old = plan();
    old.new_daemon_file = Some(crate::wake::DaemonPlist::canonical_logs_in(K5_DAEMON.into(), NEW.into()).to_xml().into_bytes());
    let os = scene();
    let out = Takeover::new(old, &os, vec![]).run();
    match &out {
        Outcome::RolledBack { step, why } => {
            assert_eq!(step, START_NEW);
            assert!(why.contains("did not answer ready"), "{why}");
        }
        other => panic!("0.47.2's plist must make the switch roll back: {other:?}"),
    }
    assert_eq!(os.node(OLD), Some(Node::Dir), "K2's home stayed");
    assert!(matches!(os.node(&format!("{NEW}/daemon.stderr.log")), Some(Node::File(_))), "launchd made ~/.k5 with its log");
}

struct Run {
    items: Items,
    real_home: PathBuf,
}

impl Run {
    fn new() -> Run {
        let real_home = std::env::temp_dir().join(format!("k5-0473-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&real_home).unwrap();
        Run { items: Arc::new(Mutex::new(BTreeMap::new())), real_home }
    }
    fn k5_items(&self, service: &str) -> usize {
        self.items.lock().unwrap().keys().filter(|(s, _)| s == service).count()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.real_home);
    }
}

/// The takeover with the receiver's real steps and the real sweep;
/// `daemon_sweep_works`: K5's daemon's `--k5-vault-sweep` runs (else it
/// fails, as a missing daemon binary would).
fn run_with_handover(os: &FakeOs, p: Plan, r: &Run, daemon_sweep_works: bool) -> Outcome {
    let items = r.items.clone();
    let spawn = move || -> Result<Box<dyn HelperPipe>, String> { Ok(Box::new(Helper(items.clone()))) };
    let app = View { items: r.items.clone(), me: "app" };
    let daemon = View { items: r.items.clone(), me: "daemon" };
    let daemon_sweep = || -> Result<(), String> {
        if !daemon_sweep_works {
            return Err("run k5-daemon: No such file or directory".into());
        }
        crate::k5_bridge::receive::delete_k5_vault_items(&daemon, VAULT).map(|_| ())
    };
    let n = names();
    let delete = || sweep_after_undo(&app, &n, &r.real_home, &daemon_sweep);
    let reads = || -> Result<usize, String> { Ok(1) };
    let now = || 1u64;
    let h = Handover::new(&spawn, &delete, &reads, &now, super::super::handover_hooks::K2Wait::real(&|| true));
    let (rh, wv, ar) = h.steps();
    Takeover::new(p, os, vec![&rh, &wv, &ar]).run()
}

/// 2 and (d): K5's daemon never answers (start-new fails, as on 12-09).
/// The undo deletes every K5 vault item (K5's daemon may, K5's app may
/// not) and the sign-in, finishes, and K2 is in charge with all four of
/// its jobs loaded. Then, K2 quit, K2's Restore facts allow Restore with
/// no keychain item deleted by hand: not moved, no `daemon.lock` holder,
/// `~/.k2` a real folder, no `dev.k5.vault` item.
#[test]
fn a_failed_start_new_deletes_every_k5_vault_item_and_reloads_all_four_k2_jobs() {
    let os = mac_scene();
    os.never_ready.borrow_mut().insert("dev.k5.daemon".into());
    let r = Run::new();
    let out = run_with_handover(&os, with_real_plist(mac_plan()), &r, true);
    match &out {
        Outcome::RolledBack { step, .. } => assert_eq!(step, START_NEW),
        other => panic!("a finished undo: {other:?}"),
    }
    assert_eq!(r.k5_items(VAULT), 0, "no dev.k5.vault item is left: {:?}", r.items.lock().unwrap().keys().collect::<Vec<_>>());
    assert_eq!(r.k5_items(CONNECT), 0);
    assert_k2_in_charge(&os);
    for l in K2_JOBS {
        assert!(os.job_loaded(l), "{l} loaded again after the undo");
        assert!(matches!(os.node(&format!("{AGENTS}/{l}.plist")), Some(Node::File(_))), "{l}'s job file is back");
    }
    for l in ["dev.k2.deskd", "dev.k2.claude-auth"] {
        assert_eq!(os.text(&format!("{AGENTS}/{l}.plist")), Some(format!("{l} plist")));
    }
    assert!(os.node(NEW).is_none(), "no ~/.k5: the plist's logs are outside it");

    // K2 quits; its Restore screen reads the facts (K2 0.46.20's
    // `restore::facts`): not moved, no daemon.lock holder, ~/.k2 a real
    // folder, no dev.k5.vault item.
    for l in K2_JOBS {
        os.loaded.borrow_mut().remove(l);
    }
    let marker = os.node(&format!("{NEW}/takeover.json")).is_some();
    let lock_held = os.lock_held(Path::new(OLD));
    let k2_real_folder = os.node(OLD) == Some(Node::Dir);
    let k5_vault_items = r.k5_items(VAULT);
    assert!(!marker && !lock_held && k2_real_folder && k5_vault_items == 0, "{marker} {lock_held} {k2_real_folder} {k5_vault_items}");
    // K2's own rule over them (brand k2's build has it).
    #[cfg(k2_bridge_serve)]
    {
        let facts = crate::k5_bridge::restore::Facts {
            marker: Ok(marker),
            lock_held: Ok(lock_held),
            k2_real_folder: Ok(k2_real_folder),
            k5_vault_items: Ok(k5_vault_items),
            wording: crate::k5_bridge::handoff::Wording::Plain,
        };
        match crate::k5_bridge::restore::offer(&facts, true) {
            crate::k5_bridge::restore::Offer::Interrupted { restore, why_not, .. } => assert!(restore && why_not.is_empty(), "{why_not:?}"),
            other => panic!("{other:?}"),
        }
    }
}

/// The 0.47.2 shape, for the bite: K5's daemon's sweep doesn't run, and
/// K5's app can't delete a vault item. The sweep still goes on past each
/// failure (the sign-in goes), names every vault item that stayed by
/// service/account only, never what it holds, and the undo stays
/// unfinished (the journal is kept for the next launch).
#[test]
fn without_the_daemons_sweep_each_vault_item_is_named_and_the_rest_still_goes() {
    let os = mac_scene();
    os.never_ready.borrow_mut().insert("dev.k5.daemon".into());
    let r = Run::new();
    let out = run_with_handover(&os, with_real_plist(mac_plan()), &r, false);
    let Outcome::RollbackIncomplete { undo_errors, .. } = &out else { panic!("{out:?}") };
    let all = undo_errors.join("\n");
    for a in crate::k5_bridge::receive::VAULT_WRITE_ORDER {
        assert!(all.contains(&format!("{VAULT}/{a}: keychain-error: delete {VAULT}/{a} (-25244)")), "{a} named: {all}");
    }
    assert!(all.contains("K5's daemon's vault sweep"), "{all}");
    assert!(!all.contains(std::str::from_utf8(SECRET).unwrap()), "no vault key in the error: {all}");
    assert_eq!(r.k5_items(CONNECT), 0, "the sweep went on past the vault's failures");
    assert_eq!(r.k5_items(VAULT), 4);
    assert!(os.node(JOURNAL).is_some(), "the journal is kept for the next launch");
    // 12-09: K2 came back with none of its jobs. Now its job files are
    // back and all four are loaded even though the undo stopped; the flag
    // stays up (K2's Restore decides).
    for l in K2_JOBS {
        assert!(matches!(os.node(&format!("{AGENTS}/{l}.plist")), Some(Node::File(_))), "{l}'s job file is back");
        assert!(os.job_loaded(l), "{l} loaded after the failed undo");
    }
    assert!(!os.job_loaded("dev.k5.daemon"));
    assert!(os.kind(Path::new(FLAG_OLD)) != Kind::Missing, "the flag keeps K2 off until its Restore");
}

/// An undo step that fails early (the home move's undo, here) no longer
/// stops the rest: K2's job files come back and its jobs load (not K2's
/// daemon while K5's runs or the home isn't a real folder), every failed
/// step is reported, and the flag's undo (the sweep, the flag) never runs
/// after a failure.
#[test]
fn an_early_failed_undo_still_gives_k2_its_jobs_and_reports_every_failure() {
    let os = mac_scene();
    os.never_ready.borrow_mut().insert("dev.k5.daemon".into());
    // The home move's undo fails (the home stays moved), and so does
    // putting claude-auth's job file back.
    os.fail("run", "k5-daemon");
    os.fail("rename", "progress.json.d/dev.k2.claude-auth");
    let r = Run::new();
    let out = run_with_handover(&os, with_real_plist(mac_plan()), &r, true);
    let Outcome::RollbackIncomplete { undo_errors, .. } = &out else { panic!("{out:?}") };
    let all = undo_errors.join("\n");
    assert!(all.contains(&format!("{START_NEW}: undo the home move")), "{all}");
    assert!(all.contains(&format!("{RETIRE_OLD_JOBS}: move dev.k2.claude-auth back")), "both failed steps reported: {all}");
    assert_eq!(os.node(OLD), Some(Node::Link(NEW.into())), "the home is still moved");
    for l in ["dev.k2.menubar", "dev.k2.deskd"] {
        assert!(matches!(os.node(&format!("{AGENTS}/{l}.plist")), Some(Node::File(_))), "{l}'s job file is back");
        assert!(os.job_loaded(l), "{l} loaded after the failed undo");
    }
    assert!(!os.job_loaded("dev.k2.daemon"), "never K2's daemon on a home that is still moved");
    assert!(!os.job_loaded("dev.k2.claude-auth"), "its job file couldn't be put back");
    assert!(!os.job_loaded("dev.k5.daemon"));
    assert_eq!(r.k5_items(VAULT), 4, "no sweep after a failed undo");
    assert!(os.kind(Path::new(FLAG_OLD)) != Kind::Missing);
}
