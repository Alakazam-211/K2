//! The link heal and the home it may touch (`paths::home_in_use`): on a
//! computer that never had K2, K5's first launch made a real `~/.k2` for
//! its lock file, and K5's daemon then took that folder for K2's home. In
//! brand k5 the heal never makes a `~/.k2`, and beside K2's home with
//! nothing chosen it writes nothing at all; brand k2 is as it was. Every
//! test runs in a temp home of its own and passes it in.

#[cfg(k2_bridge_receive)]
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::*;

const LOCK: &str = ".cli-install.lock";

struct Rig {
    root: PathBuf,
    home: PathBuf,
    cli: PathBuf,
}

impl Rig {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("k2-heal-home-{}", uuid::Uuid::new_v4()));
        let home = root.join("home");
        fs::create_dir_all(&home).unwrap();
        let cli = root.join("The.app/Contents/Resources/_up_/cli/k2");
        fs::create_dir_all(cli.parent().unwrap()).unwrap();
        fs::write(&cli, "#!/bin/bash\nK2_CLI_VERSION=\"0.47.5\"\necho k2\n").unwrap();
        ensure_executable(&cli);
        Self { root, home, cli }
    }

    fn heal(&self) -> Result<HealReport, String> {
        let input = HealInput {
            cli: &self.cli,
            legacy_shim: None,
            system_bin: None,
            shell: Path::new("/bin/zsh"),
            zdotdir: None,
            login_path: Some("/usr/bin:/bin"),
            force_path: false,
        };
        heal_at(&self.home, &input, &Choice::Script { note: None })
    }

    /// Every path under the home with what it is and holds.
    #[cfg(k2_bridge_receive)]
    fn tree(&self) -> BTreeMap<PathBuf, String> {
        fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, String>) {
            for e in fs::read_dir(dir).unwrap().flatten() {
                let (p, m) = (e.path(), e.path().symlink_metadata().unwrap());
                if m.is_dir() {
                    out.insert(p.clone(), "folder".into());
                    walk(&p, out);
                } else if m.file_type().is_symlink() {
                    out.insert(p.clone(), format!("link {}", fs::read_link(&p).unwrap().display()));
                } else {
                    out.insert(p.clone(), format!("{:?}", fs::read(&p).unwrap()));
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.home, &mut out);
        out
    }

    /// K2's home as a person has it.
    #[cfg(k2_bridge_receive)]
    fn k2s_home(&self) {
        let k2 = crate::paths::k2_home_in(&self.home);
        fs::create_dir_all(k2.join("hooks")).unwrap();
        fs::write(k2.join("k2.db"), b"k2's").unwrap();
        fs::write(k2.join("hooks/notify.sh"), b"k2's").unwrap();
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// No K2 on this computer: the heal links the command and keeps its lock
/// in the home this build uses. Twice, because the first run's files are
/// what the second one decides by.
#[test]
fn a_clean_home_gets_the_lock_in_this_builds_own_home() {
    let r = Rig::new();
    for pass in 1..=2 {
        r.heal().unwrap_or_else(|e| panic!("pass {pass}: {e}"));
        let used = crate::paths::home_in_use(&r.home);
        assert!(used.join(LOCK).is_file(), "pass {pass}: the lock is in {}", used.display());
        let k2 = crate::paths::k2_home_in(&r.home);
        if cfg!(k2_bridge_receive) {
            assert_eq!(used, crate::paths::k5_home_in(&r.home), "pass {pass}");
            assert!(fs::symlink_metadata(&k2).is_err(), "pass {pass}: no ~/.k2 on a computer with no K2");
        } else {
            assert_eq!(used, k2, "pass {pass}: every other brand as before");
        }
    }
    // The PATH line's opt-out mark lands in the same home.
    remove_path_block_at(&r.home, None).expect("undo");
    assert!(path_opted_out(&r.home));
    #[cfg(k2_bridge_receive)]
    {
        assert!(fs::symlink_metadata(crate::paths::k2_home_in(&r.home)).is_err(), "nor for the opt-out");
        assert_eq!(crate::k5_bridge::home_choice::command_line_hold_in(&r.home), None, "nothing holds the k5 command");
    }
}

/// Beside K2's home with nothing chosen yet, the heal and the Settings
/// steps change nothing: no link, no PATH line, no file in either home.
/// After "Start fresh" they work, and K2's home keeps every byte.
#[cfg(k2_bridge_receive)]
#[test]
fn beside_k2_nothing_is_written_until_the_choice_and_never_into_k2s_home() {
    let r = Rig::new();
    r.k2s_home();
    let before = r.tree();
    assert!(r.heal().expect_err("held").contains("nothing is chosen yet"));
    assert!(ensure_path_block(&r.home, Path::new("/bin/zsh"), None, Some("/usr/bin"), true).is_err());
    assert!(remove_path_block_at(&r.home, None).is_err());
    assert_eq!(r.tree(), before, "nothing written anywhere");

    crate::k5_bridge::home_choice::choose_fresh(&r.home, unsafe { libc::getuid() }).unwrap();
    r.heal().expect("after Start fresh");
    assert!(crate::paths::k5_home_in(&r.home).join(LOCK).is_file());
    let k2 = crate::paths::k2_home_in(&r.home);
    let of_k2 = |t: BTreeMap<PathBuf, String>| t.into_iter().filter(|(p, _)| p.starts_with(&k2)).collect::<Vec<_>>();
    assert_eq!(of_k2(r.tree()), of_k2(before), "K2's home is as it was");
}

/// Both in use ("Start fresh" beside K2): the `k5` command is K5's for
/// good, K2's own command and PATH block are K2's, and a K5 session finds
/// K5's program under either name. Before, each start of either took the
/// other's command back, and a `k5` typed in a K5 session could run K2's
/// program and work on K2, as its owner.
#[cfg(k2_bridge_receive)]
#[test]
fn beside_k2_each_program_keeps_its_own_command() {
    let r = Rig::new();
    r.k2s_home();
    crate::k5_bridge::home_choice::choose_fresh(&r.home, unsafe { libc::getuid() }).unwrap();
    let bin = user_bin_dir(&r.home);
    fs::create_dir_all(&bin).unwrap();
    let app = |name: &str, f: &str| {
        let p = r.root.join(name).join(f);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, format!("#!/bin/bash\n# {name} {f}\n")).unwrap();
        p
    };
    let k2_cli = app("K2.app/Contents/Resources/_up_/cli", "k2");
    let (k5_bin, k5_shim) = (app("K5.app/Contents/MacOS", "k5-cli"), app("K5.app/Contents/Resources/_up_/cli", "k2"));
    // K2 0.46.21 at its start: `k2`, and `k5` beside it, both its program.
    std::os::unix::fs::symlink(&k2_cli, bin.join("k2")).unwrap();
    std::os::unix::fs::symlink(&k2_cli, bin.join("k5")).unwrap();
    let k2_block = "# >>> K2 CLI >>>\nexport PATH=\"$HOME/.local/bin:$PATH\"\n# <<< K2 CLI <<<\n";
    fs::write(r.home.join(".zprofile"), k2_block).unwrap();

    let input = HealInput {
        cli: &k5_shim,
        legacy_shim: Some(&k5_shim),
        system_bin: None,
        shell: Path::new("/bin/zsh"),
        zdotdir: None,
        login_path: Some("/usr/bin:/bin"),
        force_path: false,
    };
    let runs = Choice::Binary { binary: k5_bin.clone() };
    let own = crate::paths::k5_home_in(&r.home).join("bin");
    // What K2 0.46.21 takes for its own, by the link's target alone.
    let k2_takes = |t: &Path| {
        let name = t.file_name().and_then(|n| n.to_str()).unwrap();
        (["k2", "k2so", "k5"].contains(&name) && t.parent().unwrap().ends_with("cli")) || name == "k5-cli"
    };
    for pass in 1..=2 {
        heal_at(&r.home, &input, &runs).unwrap_or_else(|e| panic!("pass {pass}: {e}"));
        assert_eq!(fs::read_link(bin.join("k2")).unwrap(), k2_cli, "pass {pass}: K2's command stays K2's");
        let k5 = fs::read_link(bin.join("k5")).unwrap();
        assert_eq!(k5, own.join("k5"), "pass {pass}");
        assert!(!k2_takes(&k5), "pass {pass}: K2's next start leaves it");
        assert_eq!(dunce::canonicalize(bin.join("k5")).unwrap(), dunce::canonicalize(&k5_bin).unwrap());
        assert_eq!(dunce::canonicalize(own.join("k2")).unwrap(), dunce::canonicalize(&k5_shim).unwrap(), "pass {pass}: K5 sessions' other name");
        assert!(fs::read_to_string(r.home.join(".zprofile")).unwrap().contains(k2_block), "pass {pass}: K2's PATH block");
    }
    // A link straight to the app (0.47.4's) is swapped too, and the
    // uninstall knows the new one.
    fs::remove_file(bin.join("k5")).unwrap();
    std::os::unix::fs::symlink(&k5_bin, bin.join("k5")).unwrap();
    heal_at(&r.home, &input, &runs).expect("again");
    assert_eq!(fs::read_link(bin.join("k5")).unwrap(), own.join("k5"));
    assert!(is_our_link(&bin.join("k5")));
}
