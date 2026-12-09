//! A systemd *system* unit with a given name (0.47.3, the Kessel Steward):
//! what K5 looks for before it writes a *user* unit of the same name, so
//! one name never means two daemons. K5's Linux switch
//! (`takeover::entry::linux_preflight`) and the k5 program's
//! `daemon install` both refuse when one is found, and say what was found
//! and how to remove it.
//!
//! What counts as found, in each of [`SYSTEM_UNIT_DIRS`] under the root:
//! - [`Found::Present`]: a unit file, or a link to one;
//! - [`Found::Masked`]: a link to `/dev/null` or an empty file (systemd
//!   never starts it, but the name is taken);
//! - [`Found::Unreadable`]: a name that can't be looked at, or a link that
//!   can't be followed (fail closed: it may be a unit).
//!
//! Where it is says how it goes away: the admin's folders (`/etc`,
//! `/usr/local/lib`) are removed by hand, the runtime folder (`/run`) is
//! stopped and goes at the next boot, and the packages' folders (`/usr/lib`,
//! `/lib`) belong to a package, which is what to remove.

use std::path::{Path, PathBuf};

/// Where systemd keeps system units (relative to `/`), in the order
/// systemd reads them: the admin's, the runtime's, then the packages'.
pub const SYSTEM_UNIT_DIRS: &[&str] = &["etc/systemd/system", "run/systemd/system", "usr/local/lib/systemd/system", "usr/lib/systemd/system", "lib/systemd/system"];

/// What is at a unit's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// A unit file (or a link to one).
    Present,
    /// Masked: a link to `/dev/null`, or an empty file.
    Masked,
    /// Can't be looked at (the reason).
    Unreadable(String),
}

/// Whose folder a unit is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// `/etc/systemd/system`, `/usr/local/lib/systemd/system`.
    Admin,
    /// `/run/systemd/system` (made at run time).
    Runtime,
    /// `/usr/lib/systemd/system`, `/lib/systemd/system`: a package's.
    Package,
}

/// A system unit found by [`system_unit_named`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemUnit {
    pub path: PathBuf,
    pub found: Found,
    pub place: Place,
}

fn place_of(dir: &str) -> Place {
    if dir.starts_with("run/") {
        Place::Runtime
    } else if dir == "usr/lib/systemd/system" || dir == "lib/systemd/system" {
        Place::Package
    } else {
        Place::Admin
    }
}

/// What is at `p`: `None` only for "not there".
fn look(p: &Path) -> Option<Found> {
    let md = match std::fs::symlink_metadata(p) {
        Ok(md) => md,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => return Some(Found::Unreadable(e.to_string())),
    };
    if md.file_type().is_symlink() {
        let target = match std::fs::read_link(p) {
            Ok(t) => t,
            Err(e) => return Some(Found::Unreadable(e.to_string())),
        };
        if target == Path::new("/dev/null") {
            return Some(Found::Masked);
        }
        return Some(match std::fs::metadata(p) {
            Ok(m) if m.is_file() && m.len() == 0 => Found::Masked,
            Ok(_) => Found::Present,
            Err(e) => Found::Unreadable(format!("a link to {} that can't be followed: {e}", target.display())),
        });
    }
    Some(if md.is_file() && md.len() == 0 { Found::Masked } else { Found::Present })
}

/// The first system unit named `unit` under `root` (`/` for real), in
/// [`SYSTEM_UNIT_DIRS`]' order.
pub fn system_unit_named(root: &Path, unit: &str) -> Option<SystemUnit> {
    SYSTEM_UNIT_DIRS.iter().find_map(|d| {
        let path = root.join(d).join(unit);
        look(&path).map(|found| SystemUnit { path, found, place: place_of(d) })
    })
}

impl SystemUnit {
    /// What was found, in words (`unit` is its name).
    pub fn describe(&self, unit: &str) -> String {
        let at = self.path.display();
        match &self.found {
            Found::Present => format!("a system service {unit} is installed at {at}"),
            Found::Masked => format!("a masked system service {unit} is at {at} (systemd never starts it, but the name is taken)"),
            Found::Unreadable(why) => format!("{at} can't be read ({why}), so a system service {unit} may be installed there"),
        }
    }

    /// How it goes away.
    pub fn removal(&self, unit: &str) -> String {
        let at = self.path.display();
        match (self.place, &self.found) {
            (Place::Package, _) => format!(
                "it belongs to a package: remove the package that owns it (dpkg -S {at}, rpm -qf {at} or pacman -Qo {at} names it), not the file"
            ),
            (_, Found::Unreadable(_)) => format!("look at it as root (sudo ls -l {at}) and remove it if it is a {unit}"),
            (Place::Runtime, _) => format!("stop it (sudo systemctl stop {unit}); a runtime unit goes away at the next boot unless something makes it again"),
            (Place::Admin, Found::Masked) => format!("remove it first (sudo rm {at}, then sudo systemctl daemon-reload)"),
            (Place::Admin, Found::Present) => format!("remove it first (sudo systemctl disable --now {unit}, then sudo rm {at})"),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        let d = std::env::temp_dir().join(format!("k5-system-units-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn at(r: &Path, dir: &str) -> PathBuf {
        let p = r.join(dir).join("k2-daemon.service");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        p
    }

    #[test]
    fn nothing_there_or_a_user_unit_is_none() {
        let r = root();
        assert_eq!(system_unit_named(&r, "k2-daemon.service"), None);
        let user = r.join("usr/lib/systemd/user/k2-daemon.service");
        std::fs::create_dir_all(user.parent().unwrap()).unwrap();
        std::fs::write(&user, b"[Unit]\n").unwrap();
        assert_eq!(system_unit_named(&r, "k2-daemon.service"), None, "a user unit is not a system unit");
        std::fs::remove_dir_all(&r).unwrap();
    }

    #[test]
    fn present_masked_and_unreadable_are_told_apart_with_their_place() {
        for dir in SYSTEM_UNIT_DIRS {
            let r = root();
            let p = at(&r, dir);
            std::fs::write(&p, b"[Service]\nExecStart=/usr/bin/k2-daemon\n").unwrap();
            let u = system_unit_named(&r, "k2-daemon.service").expect("found");
            assert_eq!((u.path.clone(), u.found.clone()), (p.clone(), Found::Present), "{dir}");
            assert_eq!(u.place, place_of(dir));
            // A link to a unit file elsewhere is that unit.
            std::fs::remove_file(&p).unwrap();
            let real = r.join("elsewhere.service");
            std::fs::write(&real, b"[Service]\n").unwrap();
            std::os::unix::fs::symlink(&real, &p).unwrap();
            assert_eq!(system_unit_named(&r, "k2-daemon.service").unwrap().found, Found::Present, "{dir}");
            // Masked: a link to /dev/null, or an empty file.
            std::fs::remove_file(&p).unwrap();
            std::os::unix::fs::symlink("/dev/null", &p).unwrap();
            assert_eq!(system_unit_named(&r, "k2-daemon.service").unwrap().found, Found::Masked, "{dir}");
            std::fs::remove_file(&p).unwrap();
            std::fs::write(&p, b"").unwrap();
            assert_eq!(system_unit_named(&r, "k2-daemon.service").unwrap().found, Found::Masked, "{dir}");
            // A dangling link can't be followed: unreadable, never "not there".
            std::fs::remove_file(&p).unwrap();
            std::os::unix::fs::symlink(r.join("gone"), &p).unwrap();
            assert!(matches!(system_unit_named(&r, "k2-daemon.service").unwrap().found, Found::Unreadable(ref w) if w.contains("can't be followed")), "{dir}");
            std::fs::remove_dir_all(&r).unwrap();
        }
        assert_eq!(place_of("etc/systemd/system"), Place::Admin);
        assert_eq!(place_of("usr/local/lib/systemd/system"), Place::Admin);
        assert_eq!(place_of("run/systemd/system"), Place::Runtime);
        assert_eq!(place_of("usr/lib/systemd/system"), Place::Package);
        assert_eq!(place_of("lib/systemd/system"), Place::Package);
    }

    #[test]
    fn the_words_say_what_was_found_and_how_it_goes() {
        let u = |found: Found, place: Place, dir: &str| SystemUnit { path: PathBuf::from(format!("/{dir}/k2-daemon.service")), found, place };
        let unit = "k2-daemon.service";
        let present = u(Found::Present, Place::Admin, "etc/systemd/system");
        assert_eq!(present.describe(unit), "a system service k2-daemon.service is installed at /etc/systemd/system/k2-daemon.service");
        assert_eq!(present.removal(unit), "remove it first (sudo systemctl disable --now k2-daemon.service, then sudo rm /etc/systemd/system/k2-daemon.service)");
        let masked = u(Found::Masked, Place::Admin, "etc/systemd/system");
        assert!(masked.describe(unit).starts_with("a masked system service k2-daemon.service is at /etc/systemd/system/k2-daemon.service"));
        assert!(!masked.describe(unit).contains("installed"));
        assert_eq!(masked.removal(unit), "remove it first (sudo rm /etc/systemd/system/k2-daemon.service, then sudo systemctl daemon-reload)");
        let unreadable = u(Found::Unreadable("Permission denied (os error 13)".into()), Place::Admin, "etc/systemd/system");
        assert_eq!(
            unreadable.describe(unit),
            "/etc/systemd/system/k2-daemon.service can't be read (Permission denied (os error 13)), so a system service k2-daemon.service may be installed there"
        );
        assert!(unreadable.removal(unit).starts_with("look at it as root"));
        let runtime = u(Found::Present, Place::Runtime, "run/systemd/system");
        assert!(runtime.removal(unit).starts_with("stop it (sudo systemctl stop k2-daemon.service)"));
        for dir in ["usr/lib/systemd/system", "lib/systemd/system"] {
            for found in [Found::Present, Found::Masked, Found::Unreadable("x".into())] {
                let packaged = u(found, Place::Package, dir);
                let r = packaged.removal(unit);
                assert!(r.starts_with("it belongs to a package: remove the package that owns it") && r.ends_with("not the file"), "{r}");
                assert!(!r.contains("sudo rm"), "never the file: {r}");
            }
        }
    }
}
