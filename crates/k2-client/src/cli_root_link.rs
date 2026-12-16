//! `cli-link <name>`: the macOS power helper's verb for the system
//! command links (helper protocol 2, 0.47.5).
//!
//! K2 0.46.x and earlier linked `/usr/local/bin/k2` (and `k2so`) at
//! `/Applications/K2.app/Contents/Resources/_up_/cli/k2` through Settings →
//! Install CLI, with macOS's administrator prompt, so the link is in a
//! root-owned folder. After the switch to K5 that link still runs K2's
//! command, and the app may not ask the person for an admin password to
//! change it (12-11: the move from K2 to K5 just happens). When
//! this brand's signed power helper is installed (a root copy in
//! `/Library/PrivilegedHelperTools`, run with `sudo -n` through its one
//! sudoers line), the app asks it instead. This module is that verb's
//! contract and its root side, shared by the helper (`k2-power-helper`)
//! and the app (`takeover::system_cli_link`).
//!
//! The verb is narrow, like the helper's other verbs:
//! - **Fixed folder and names.** Only `/usr/local/bin/k2` and
//!   `/usr/local/bin/k5` ([`NAMES`]); the folder is fixed in the helper and
//!   must be a real folder, owned by root and writable by no one else.
//! - **Fixed target.** The link always becomes this brand's app's CLI at
//!   its installed place, `/Applications/<product>.app/Contents/Resources/
//!   _up_/cli/k2` ([`own_target`]); the caller passes no path. The file must
//!   be there, a regular file (not a link), and the K2 CLI script.
//! - **Only K2's or this app's links are replaced.** A link is replaced
//!   only when it points at `…/K2.app/Contents/Resources/_up_/cli/k2` or at
//!   this app's own (an absolute path, no `.` or `..`), whether or not that
//!   file is still there (K2.app may be in the Trash). A missing name is
//!   created. A link anywhere else, a file or a folder is never touched.
//! - **One step.** A temp link beside it, renamed over it: the name never
//!   goes missing, and `rename` replaces the link itself, never a folder
//!   it points at.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The verb (`sudo -n <helper> cli-link <name>`).
pub const VERB: &str = "cli-link";
/// The helper protocol that has [`VERB`].
pub const MIN_PROTOCOL: u32 = 2;
/// The one folder the verb writes in.
pub const SYSTEM_BIN: &str = "/usr/local/bin";
/// The only names it links: K2's command, and K5's.
pub const NAMES: [&str; 2] = ["k2", "k5"];
/// K2's command: only ever re-pointed, never made.
pub const PREDECESSOR_NAME: &str = NAMES[0];
/// The name made where it is missing.
pub const MADE_WHEN_MISSING: &str = NAMES[1];
/// Where an app bundle carries the shell CLI.
pub const CLI_IN_BUNDLE: &str = "Contents/Resources/_up_/cli/k2";
/// K2's bundle name (the predecessor, as installed in the field).
pub const PREDECESSOR_APP_NAME: &str = "K2.app";
/// Where macOS apps are installed.
pub const APPLICATIONS: &str = "/Applications";

/// This brand's bundle name (`K5.app`).
pub fn own_app_name() -> String {
    format!("{}.app", crate::brand::PRODUCT_NAME)
}

/// This brand's app at its installed place (`/Applications/K5.app`).
pub fn own_app() -> PathBuf {
    Path::new(APPLICATIONS).join(own_app_name())
}

/// What the verb links at: [`own_app`]'s CLI.
pub fn own_target() -> PathBuf {
    own_app().join(CLI_IN_BUNDLE)
}

/// `name` if the verb links it.
pub fn known_name(name: &str) -> Option<&'static str> {
    NAMES.iter().copied().find(|n| *n == name)
}

/// The app bundle whose CLI `target` is: an absolute path with no `.` or
/// `..` (a `.` inside is the same path), `<folders>/<X>.app/Contents/
/// Resources/_up_/cli/k2`. `None` for
/// anything else (a relative link is never judged by its name).
pub fn bundle_of_cli(target: &Path) -> Option<PathBuf> {
    if !target.is_absolute() || target.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir)) {
        return None;
    }
    let mut app = target.to_path_buf();
    for _ in Path::new(CLI_IN_BUNDLE).components() {
        if !app.pop() {
            return None;
        }
    }
    if app.join(CLI_IN_BUNDLE) != target {
        return None;
    }
    let name = app.file_name()?.to_str()?;
    (name.len() > ".app".len() && name.ends_with(".app")).then_some(app)
}

/// May a link at `target` be replaced: it runs K2.app's CLI or the CLI
/// of a bundle named `own_app_name`.
pub fn replaceable(target: &Path, own_app_name: &str) -> bool {
    bundle_of_cli(target)
        .and_then(|app| app.file_name().and_then(|n| n.to_str()).map(str::to_string))
        .is_some_and(|n| n == PREDECESSOR_APP_NAME || n == own_app_name)
}

/// What the verb did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "done", rename_all = "kebab-case")]
pub enum Done {
    /// A link into K2.app (or an older place of this app) now runs this app's CLI.
    Repointed { old: PathBuf },
    /// The name was missing; made.
    Created,
    /// Already this app's CLI: nothing changed.
    Already,
}

/// The verb's fixed facts. The helper builds them from constants
/// ([`Rules::system`]); tests point them at a temp folder and their own uid.
#[derive(Debug, Clone)]
pub struct Rules {
    /// The folder (`/usr/local/bin`).
    pub dir: PathBuf,
    /// Who must own it (root).
    pub owner_uid: u32,
    /// This app at its installed place.
    pub app: PathBuf,
}

impl Rules {
    /// The helper's: `/usr/local/bin`, root, [`own_app`].
    pub fn system() -> Rules {
        Rules { dir: PathBuf::from(SYSTEM_BIN), owner_uid: 0, app: own_app() }
    }

    #[cfg(unix)]
    fn target(&self) -> PathBuf {
        self.app.join(CLI_IN_BUNDLE)
    }

    #[cfg(unix)]
    fn app_name(&self) -> String {
        self.app.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

/// The verb's answer on stdout (one JSON line).
pub fn answer_line(link: &Path, done: &Done) -> String {
    let mut v = serde_json::to_value(done).unwrap_or_default();
    v["link"] = serde_json::Value::String(link.display().to_string());
    v.to_string()
}

/// Link `rules.dir/<name>` at this app's CLI, under the rules above.
/// Every refusal changes nothing.
#[cfg(unix)]
pub fn apply(rules: &Rules, name: &str) -> Result<Done, String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let name = known_name(name).ok_or_else(|| format!("cli-link: {name:?} is not a command this helper links"))?;

    // The folder: a real folder, the owner's, writable by no one else.
    let dir = &rules.dir;
    let meta = std::fs::symlink_metadata(dir).map_err(|e| format!("cli-link: {}: {e}", dir.display()))?;
    if !meta.file_type().is_dir() {
        return Err(format!("cli-link: {} is not a folder", dir.display()));
    }
    if meta.uid() != rules.owner_uid {
        return Err(format!("cli-link: {} is not owned by uid {}", dir.display(), rules.owner_uid));
    }
    if meta.permissions().mode() & 0o022 != 0 {
        return Err(format!("cli-link: {} is writable by others", dir.display()));
    }

    // The target: this app's CLI, a regular file, the K2 CLI script.
    let target = rules.target();
    let app_meta = std::fs::symlink_metadata(&rules.app).map_err(|e| format!("cli-link: {}: {e}", rules.app.display()))?;
    if !app_meta.file_type().is_dir() {
        return Err(format!("cli-link: {} is not an app folder", rules.app.display()));
    }
    let t_meta = std::fs::symlink_metadata(&target).map_err(|e| format!("cli-link: {}: {e}", target.display()))?;
    if !t_meta.file_type().is_file() {
        return Err(format!("cli-link: {} is not a file", target.display()));
    }
    if !crate::cli_install::is_k2_cli_script(&target) {
        return Err(format!("cli-link: {} is not the command's script", target.display()));
    }

    // What is at the name now.
    let link = dir.join(name);
    let old = match std::fs::symlink_metadata(&link) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("cli-link: {}: {e}", link.display())),
        Ok(m) if m.file_type().is_symlink() => {
            let now = std::fs::read_link(&link).map_err(|e| format!("cli-link: read {}: {e}", link.display()))?;
            if now == target {
                return Ok(Done::Already);
            }
            if !replaceable(&now, &rules.app_name()) {
                return Err(format!("cli-link: {} points at {}, not a link this helper replaces; left as it is", link.display(), now.display()));
            }
            Some(now)
        }
        Ok(_) => return Err(format!("cli-link: {} is not a link; left as it is", link.display())),
    };
    if old.is_none() && name != MADE_WHEN_MISSING {
        return Err(format!("cli-link: {} is missing, and only {MADE_WHEN_MISSING} is made", link.display()));
    }

    // One step: a temp link beside it, renamed over it.
    let tmp = dir.join(format!(".{name}.cli-link-{}", std::process::id()));
    if std::fs::symlink_metadata(&tmp).is_ok_and(|m| m.file_type().is_symlink()) {
        let _ = std::fs::remove_file(&tmp);
    }
    std::os::unix::fs::symlink(&target, &tmp).map_err(|e| format!("cli-link: link {}: {e}", tmp.display()))?;
    if let Err(e) = std::fs::rename(&tmp, &link) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("cli-link: replace {}: {e}", link.display()));
    }
    match std::fs::read_link(&link) {
        Ok(now) if now == target => Ok(match old {
            Some(old) => Done::Repointed { old },
            None => Done::Created,
        }),
        Ok(now) => Err(format!("cli-link: {} points at {} after the change", link.display(), now.display())),
        Err(e) => Err(format!("cli-link: read {} after the change: {e}", link.display())),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    struct Root {
        root: PathBuf,
        rules: Rules,
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn uid() -> u32 {
        // SAFETY: getuid has no preconditions.
        unsafe { libc::getuid() }
    }

    /// A temp `bin` (this user's, 0755) and `Applications/K5.app` with its CLI.
    fn root() -> Root {
        let root = std::env::temp_dir().join(format!("k5-cli-root-link-{}", uuid::Uuid::new_v4()));
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = root.join("Applications").join("K5.app");
        let cli = app.join(CLI_IN_BUNDLE);
        std::fs::create_dir_all(cli.parent().unwrap()).unwrap();
        std::fs::write(&cli, "#!/bin/bash\nK2_CLI_VERSION=\"0.47.5\"\n").unwrap();
        Root { rules: Rules { dir: bin, owner_uid: uid(), app }, root }
    }

    const K2_CLI: &str = "/Applications/K2.app/Contents/Resources/_up_/cli/k2";

    fn at(r: &Root, name: &str) -> PathBuf {
        r.rules.dir.join(name)
    }

    fn target_of(p: &Path) -> PathBuf {
        std::fs::read_link(p).unwrap_or_else(|e| panic!("{} must be a link: {e}", p.display()))
    }

    #[test]
    fn a_cli_path_names_its_bundle_only_when_plain_and_whole() {
        assert_eq!(bundle_of_cli(Path::new(K2_CLI)), Some(PathBuf::from("/Applications/K2.app")));
        assert_eq!(bundle_of_cli(Path::new("/Users/p/Applications/K5.app/Contents/Resources/_up_/cli/k2")), Some(PathBuf::from("/Users/p/Applications/K5.app")));
        for t in [
            "Applications/K2.app/Contents/Resources/_up_/cli/k2",
            "/Applications/K2.app/../Evil.app/Contents/Resources/_up_/cli/k2",
            "/Applications/K2.app/Contents/Resources/cli/k2",
            "/Applications/K2.app/Contents/Resources/_up_/cli/k2so",
            "/Applications/K2/Contents/Resources/_up_/cli/k2",
            "/Applications/.app/Contents/Resources/_up_/cli/k2",
            "/opt/homebrew/bin/k2",
        ] {
            assert_eq!(bundle_of_cli(Path::new(t)), None, "{t}");
        }
        assert!(replaceable(Path::new(K2_CLI), "K5.app"));
        assert!(replaceable(Path::new("/Volumes/Old/K5.app/Contents/Resources/_up_/cli/k2"), "K5.app"));
        assert!(!replaceable(Path::new("/Applications/Evil.app/Contents/Resources/_up_/cli/k2"), "K5.app"));
        assert!(!replaceable(Path::new("/Applications/K2.app.evil/Contents/Resources/_up_/cli/k2"), "K5.app"));
    }

    #[test]
    fn a_link_into_k2_app_is_repointed_even_when_k2_app_is_gone() {
        let r = root();
        symlink(K2_CLI, at(&r, "k2")).unwrap();
        assert_eq!(apply(&r.rules, "k2"), Ok(Done::Repointed { old: K2_CLI.into() }));
        assert_eq!(target_of(&at(&r, "k2")), r.rules.target());
        // Again: nothing to do.
        assert_eq!(apply(&r.rules, "k2"), Ok(Done::Already));
        // No temp link left beside it.
        let left: Vec<_> = std::fs::read_dir(&r.rules.dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, vec![std::ffi::OsString::from("k2")]);
    }

    #[test]
    fn a_missing_k5_is_created() {
        let r = root();
        assert_eq!(apply(&r.rules, "k5"), Ok(Done::Created));
        assert_eq!(target_of(&at(&r, "k5")), r.rules.target());
        // K2's name is only ever re-pointed.
        assert!(apply(&r.rules, "k2").expect_err("missing k2").contains("only k5 is made"));
        assert!(std::fs::symlink_metadata(at(&r, "k2")).is_err());
    }

    #[test]
    fn anything_not_k2_s_or_this_app_s_is_never_touched() {
        let r = root();
        for foreign in ["/opt/homebrew/bin/k2", "/Applications/Evil.app/Contents/Resources/_up_/cli/k2", "../k2"] {
            let _ = std::fs::remove_file(at(&r, "k2"));
            symlink(foreign, at(&r, "k2")).unwrap();
            let e = apply(&r.rules, "k2").expect_err(foreign);
            assert!(e.contains("left as it is"), "{e}");
            assert_eq!(target_of(&at(&r, "k2")), PathBuf::from(foreign));
        }
        std::fs::write(at(&r, "k5"), "a file").unwrap();
        assert!(apply(&r.rules, "k5").expect_err("a file").contains("not a link"));
        assert_eq!(std::fs::read(at(&r, "k5")).unwrap(), b"a file");
    }

    #[test]
    fn only_the_two_names() {
        let r = root();
        for bad in ["k2so", "sudo", "../k2", "k2/../k5", ""] {
            assert!(apply(&r.rules, bad).expect_err(bad).contains("not a command this helper links"));
        }
        assert_eq!(std::fs::read_dir(&r.rules.dir).unwrap().count(), 0);
    }

    #[test]
    fn a_folder_someone_else_owns_or_others_may_write_is_refused() {
        let r = root();
        let other = Rules { owner_uid: uid().wrapping_add(1), ..r.rules.clone() };
        assert!(apply(&other, "k5").expect_err("owner").contains("not owned by"));
        std::fs::set_permissions(&r.rules.dir, std::fs::Permissions::from_mode(0o775)).unwrap();
        assert!(apply(&r.rules, "k5").expect_err("group-writable").contains("writable by others"));
        std::fs::set_permissions(&r.rules.dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A folder that is a link.
        let linked = r.root.join("linked-bin");
        symlink(&r.rules.dir, &linked).unwrap();
        assert!(apply(&Rules { dir: linked, ..r.rules.clone() }, "k5").expect_err("link").contains("not a folder"));
        assert_eq!(std::fs::read_dir(&r.rules.dir).unwrap().count(), 0);
    }

    #[test]
    fn the_target_must_be_this_app_s_real_script() {
        let r = root();
        let t = r.rules.target();
        std::fs::write(&t, "#!/bin/sh\necho not the CLI\n").unwrap();
        assert!(apply(&r.rules, "k5").expect_err("not the CLI").contains("not the command's script"));
        std::fs::remove_file(&t).unwrap();
        symlink("/bin/sh", &t).unwrap();
        assert!(apply(&r.rules, "k5").expect_err("a link").contains("is not a file"));
        assert_eq!(std::fs::read_dir(&r.rules.dir).unwrap().count(), 0);
    }

    #[test]
    fn the_answer_line_names_the_link_and_what_was_done() {
        let v: serde_json::Value = serde_json::from_str(&answer_line(Path::new("/usr/local/bin/k2"), &Done::Repointed { old: K2_CLI.into() })).unwrap();
        assert_eq!(v["link"], "/usr/local/bin/k2");
        assert_eq!(v["done"], "repointed");
        assert_eq!(v["old"], K2_CLI);
        let back: Done = serde_json::from_value(v).unwrap();
        assert_eq!(back, Done::Repointed { old: K2_CLI.into() });
    }
}
