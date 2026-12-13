//! The installer in a brand whose home folder is not `.k2` (0.47.5).
//!
//! 0.46.18–0.47.4 matched K2 entries by `/.k2/hooks/notify.sh` only, so a
//! brand with its own home never found the entries it wrote and appended a
//! full set on every pass (boot + every 10 minutes): ~1,000 copies per
//! event and a ~3.8 MB `~/.claude/settings.json`, which Claude Code then
//! skipped as a whole. These tests run the installer as such a brand.

use super::*;

const BRAND_HOME: &str = ".acme-desk";
const SUPERSET: &str = "/opt/superset/hook.sh Stop";
const CLAUDE: &str = "2.1.292 (Claude Code)";

struct TempHome(PathBuf);
impl TempHome {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after 1970")
            .as_nanos();
        let p = std::env::temp_dir().join(format!("k2-hooks-brand-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(p.join(".claude")).expect("temp home");
        Self(p)
    }
}
impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn req(home: &Path, remove: bool) -> InstallRequest<'_> {
    InstallRequest { home, daemon_version: "0.47.5", claude_version: Some(CLAUDE.to_string()), remove }
}

fn brand() -> Owner {
    Owner::for_home_dir(BRAND_HOME)
}

fn settings(home: &Path) -> PathBuf {
    home.join(".claude").join("settings.json")
}

fn read(home: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(settings(home)).expect("settings.json")).expect("settings.json parses")
}

fn claude_report(r: &InstallReport) -> &CliReport {
    r.clis.iter().find(|c| c.cli == "claude").expect("a claude report")
}

/// How many hooks in `event`'s list run `owner`'s notify.sh.
fn count_ours(v: &Value, event: &str, owner: &Owner) -> usize {
    v["hooks"][event]
        .as_array()
        .unwrap_or_else(|| panic!("hooks.{event} is a list: {v}"))
        .iter()
        .flat_map(|g| g["hooks"].as_array().expect("group hooks").iter())
        .filter(|h| owner.owns_command(h["command"].as_str().expect("command")))
        .count()
}

/// Backups the installer left beside settings.json.
fn backups(home: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(home.join(".claude"))
        .expect("read .claude")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.file_name().expect("name").to_string_lossy().starts_with("settings.json.hooks-backup-"))
        .collect();
    out.sort();
    out
}

/// The bug: every pass appended. Now three passes leave one entry per event,
/// and the second and third write nothing.
#[test]
fn a_brand_home_finds_its_own_entries_and_never_appends() {
    let home = TempHome::new("append");
    let h = &home.0;
    let first = run_for(&req(h, false), &brand());
    assert_eq!(claude_report(&first).state, ConfigState::Written);
    let after_first = std::fs::read(settings(h)).expect("written");
    for pass in 2..=3 {
        let r = run_for(&req(h, false), &brand());
        assert_eq!(claude_report(&r).state, ConfigState::Unchanged, "pass {pass} must not write");
        assert_eq!(std::fs::read(settings(h)).expect("settings"), after_first, "pass {pass}: byte-identical");
    }
    let v = read(h);
    for event in CLAUDE_FULL_SET {
        assert_eq!(count_ours(&v, event, &brand()), 1, "{event}: exactly one entry");
    }
    let cmd = v["hooks"]["Stop"][0]["hooks"][0]["command"].as_str().expect("command");
    assert!(cmd.contains(&format!("/{BRAND_HOME}/hooks/notify.sh")), "the brand's own script: {cmd}");
    assert_eq!(claude_report(&first).events.len(), CLAUDE_FULL_SET.len(), "status sees every event");
    assert!(backups(h).is_empty(), "a healthy file is never backed up");
}

/// An affected file: ~1,000 copies per event among the person's own keys
/// and another tool's hook. One pass keeps exactly one copy, keeps every
/// other key, and backs the file up first; the next pass does nothing.
#[test]
fn duplicates_collapse_once_with_a_backup_and_the_persons_keys_kept() {
    let home = TempHome::new("collapse");
    let h = &home.0;
    let owner = brand();
    let ours = hook_command(&owner.script(h), HookSource::Claude, None);
    const COPIES: usize = 971;
    let mut hooks = Map::new();
    for event in CLAUDE_FULL_SET {
        let mut list: Vec<Value> = Vec::new();
        if *event == "Stop" {
            list.push(json!({ "hooks": [ { "type": "command", "command": SUPERSET } ] }));
        }
        list.extend((0..COPIES).map(|_| claude_group(&ours, false)));
        hooks.insert(event.to_string(), Value::Array(list));
    }
    let persons = json!({
        "model": "opus",
        "skipDangerousModePermissionPrompt": true,
        "permissions": { "allow": ["Bash(ls)"], "additionalDirectories": ["/srv/shared"] },
        "env": { "FOO": "bar" },
    });
    let mut root = persons.as_object().expect("object").clone();
    root.insert("hooks".into(), Value::Object(hooks));
    let original = serde_json::to_string_pretty(&Value::Object(root)).expect("serialize");
    std::fs::write(settings(h), &original).expect("write affected file");
    assert!(original.len() > 1_000_000, "the fixture is the oversized shape: {} bytes", original.len());

    let r = run_for(&req(h, false), &owner);
    let c = claude_report(&r);
    assert_eq!(c.state, ConfigState::Written);
    assert_eq!(c.duplicates_removed, (COPIES - 1) * CLAUDE_FULL_SET.len());
    let b = backups(h);
    assert_eq!(b.len(), 1, "one backup: {b:?}");
    // The same file, however it's spelled (a Mac's temp home is under /var, a link to /private/var).
    let real = |p: &std::path::Path| std::fs::canonicalize(p).expect("the backup resolves");
    assert_eq!(c.backup.as_deref().map(|p| real(std::path::Path::new(p))), Some(real(&b[0])));
    assert_eq!(std::fs::read_to_string(&b[0]).expect("backup"), original, "the backup is the file before");

    let v = read(h);
    for (k, want) in persons.as_object().expect("object") {
        assert_eq!(&v[k], want, "the person's {k} is kept");
    }
    for event in CLAUDE_FULL_SET {
        assert_eq!(count_ours(&v, event, &owner), 1, "{event}: one copy left");
    }
    assert_eq!(v["hooks"]["Stop"][0]["hooks"][0]["command"], SUPERSET, "another tool's hook kept, in its place");
    let size = std::fs::metadata(settings(h)).expect("meta").len();
    assert!(size < 16_000, "the file is back to its normal size: {size} bytes");

    let again = run_for(&req(h, false), &owner);
    assert_eq!(claude_report(&again).state, ConfigState::Unchanged);
    assert_eq!(claude_report(&again).duplicates_removed, 0);
    assert_eq!(backups(h).len(), 1, "no second backup");
}

/// A K2 build and a brand build on one machine own only their own entries.
#[test]
fn each_home_owns_only_its_own_entries() {
    let home = TempHome::new("two");
    let h = &home.0;
    let k2 = Owner::for_home_dir(".k2");
    run_for(&req(h, false), &brand());
    run_for(&req(h, false), &k2);
    let v = read(h);
    assert_eq!(count_ours(&v, "Stop", &brand()), 1, "the brand's entry is not taken by K2");
    assert_eq!(count_ours(&v, "Stop", &k2), 1);
    assert!(!brand().owns_command("[ -x '/h/.k2so/hooks/notify.sh' ] && '/h/.k2so/hooks/notify.sh' || true"), "K2's old .k2so entry is K2's only");
    assert!(k2.owns_command("[ -x '/h/.k2so/hooks/notify.sh' ] && '/h/.k2so/hooks/notify.sh' || true"));
    assert!(Owner::this_build(h).owns_command(&hook_command(&script_path(h), HookSource::Claude, None)), "this build owns what it writes");

    // Removing the brand's entries leaves K2's.
    let r = run_for(&req(h, true), &brand());
    assert_eq!(claude_report(&r).state, ConfigState::Written);
    let v = read(h);
    assert_eq!(count_ours(&v, "Stop", &brand()), 0);
    assert_eq!(count_ours(&v, "Stop", &k2), 1);
}

/// The brand's statusLine is its own: kept on later passes, removed on
/// uninstall (0.47.4 saw it as the person's and never removed it).
#[test]
fn a_brand_statusline_is_owned_and_removed_on_uninstall() {
    let home = TempHome::new("status");
    let h = &home.0;
    let r = run_for(&req(h, false), &brand());
    assert_eq!(r.statusline, Some(StatusLineState::Installed));
    let r = run_for(&req(h, false), &brand());
    assert_eq!(r.statusline, Some(StatusLineState::Unchanged), "ours, not the person's");
    let r = run_for(&req(h, true), &brand());
    assert_eq!(r.statusline, Some(StatusLineState::Removed));
    assert!(read(h).get("statusLine").is_none());
}

/// A backup that can't be made stops the write: the file is never shrunk
/// without its copy.
#[cfg(unix)]
#[test]
fn no_backup_no_write() {
    use std::os::unix::fs::PermissionsExt;
    let home = TempHome::new("nobackup");
    let h = &home.0;
    let owner = brand();
    let ours = hook_command(&owner.script(h), HookSource::Claude, None);
    let body = serde_json::to_string(&json!({
        "hooks": { "Stop": [ claude_group(&ours, false), claude_group(&ours, false) ] }
    }))
    .expect("serialize");
    std::fs::write(settings(h), &body).expect("write");
    // The folder can't take a new file (the backup); the settings file itself stays writable.
    let dir = h.join(".claude");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).expect("chmod");
    if std::fs::write(dir.join("probe"), b"x").is_ok() {
        // Running as root: permissions don't stop the copy, so there is nothing to prove here.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("chmod back");
        panic!("this test must not run as root: the read-only folder didn't stop a write");
    }
    let r = run_for(&req(h, false), &owner);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("chmod back");
    let c = claude_report(&r);
    assert_eq!(c.state, ConfigState::Error, "{c:?}");
    assert!(c.error.as_deref().expect("an error").contains("backup"), "{c:?}");
    assert_eq!(std::fs::read_to_string(settings(h)).expect("settings"), body, "untouched");
}

/// K5's own `~/.k5` beside K2 ("Start fresh"): the daemon's pass writes its
/// scripts and entries under `~/.k5`, its script reads K5's port, and K2's
/// home and K2's entries stay as they are. Once the home moved (the switch
/// from K2 afterwards) the entries K5 wrote before are still its own: one
/// entry per event, not two.
#[cfg(all(unix, k2_bridge_receive))]
#[test]
fn k5_beside_k2_writes_its_own_home_only_and_keeps_one_entry_after_a_move() {
    let home = TempHome::new("k5beside");
    let h = &home.0;
    let k2 = Owner::for_home_dir(".k2");
    std::fs::create_dir_all(h.join(".k2")).expect("K2's home");
    std::fs::write(h.join(".k2/k2.db"), b"db").expect("K2's database");
    let mut k2s = req(h, false);
    k2s.daemon_version = "0.46.21";
    run_for(&k2s, &k2);
    let bytes = |p: &str| std::fs::read(h.join(p)).unwrap_or_else(|e| panic!("{p}: {e}"));
    let before = (bytes(".k2/hooks/notify.sh"), bytes(".k2/hooks/statusline.sh"));

    crate::k5_bridge::home_choice::choose_fresh(h, unsafe { libc::getuid() }).expect("Start fresh");
    run(&req(h, false));
    run(&req(h, false));
    assert_eq!((bytes(".k2/hooks/notify.sh"), bytes(".k2/hooks/statusline.sh")), before, "K2's scripts as they were");
    let script = String::from_utf8(bytes(".k5/hooks/notify.sh")).expect("text");
    assert!(script.contains("$HOME/.k5/heartbeat.port") && !script.contains("/.k2/"), "K5's own port only");
    let v = read(h);
    for event in CLAUDE_FULL_SET {
        assert_eq!(count_ours(&v, event, &Owner::this_build(h)), 1, "{event}: K5's entry");
        assert_eq!(count_ours(&v, event, &k2), 1, "{event}: K2's entry stays");
    }

    // The switch from K2 later: one home, reached as ~/.k2.
    std::fs::remove_dir_all(h.join(".k5")).expect("K5's fresh home goes");
    std::fs::rename(h.join(".k2"), h.join(".k5")).expect("the move");
    std::os::unix::fs::symlink(".k5", h.join(".k2")).expect("the link");
    run(&req(h, false));
    let v = read(h);
    for event in CLAUDE_FULL_SET {
        let all: usize = v["hooks"][event].as_array().expect("list").iter().flat_map(|g| g["hooks"].as_array().expect("hooks")).count();
        assert_eq!(all, 1, "{event}: one entry after the move: {v}");
    }
}
