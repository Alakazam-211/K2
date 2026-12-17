//! The App engine (`k2-app-engine`, what runs an App's container) at the
//! move. It updates together with the daemon: at its first start the new
//! daemon installs the engine of its own version, from the folder an update
//! stages it in (`~/.k2/update/engine/<version>/`), else from its release.
//! The release folder may hold the engine and its signature: the move checks
//! both and stages them, so the new daemon needs no network for it. Without
//! them the new daemon downloads it. Either way Apps keep running on the
//! engine that is there until the new one is in.
//!
//! The move never installs the engine itself: the daemon does, through the
//! root helper, which checks the signature again on the bytes it is given.

use super::{as_user, not_own, put_as_user, take, Ctx, Step, User, BRAND_ID, CLI, PRODUCT};
use k2_root_proto::engine::{asset_name, verify_engine_build};
use k2_root_proto::version::Semver;
use std::path::{Path, PathBuf};

/// Where the root helper installs the engine, relative to `/`.
pub(super) const ENGINE_REL: &str = "usr/local/libexec/k2-app-engine";

/// The engine of the release, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Engine {
    pub(super) bytes: Vec<u8>,
    pub(super) sig: String,
}

/// What the move does about the engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Plan {
    /// No engine on this server: no Apps run in one, nothing to do.
    None,
    /// Staged for the new daemon.
    Stage(Engine),
    /// Not in the release folder: the new daemon downloads it.
    Download,
}

/// Whether an engine is installed on this server.
pub(super) fn installed(ctx: &Ctx) -> bool {
    std::fs::metadata(ctx.at(ENGINE_REL)).is_ok_and(|m| m.is_file())
}

/// The release folder's engine for `arch`, checked as the daemon and the
/// root helper check it: signed with a root-helper key for exactly this
/// file and version, its build marker equal to the signed comment, this
/// brand's mark. `None` when the folder holds neither file; one without the
/// other is refused.
pub(super) fn in_folder(ctx: &Ctx, dir: &Path, arch: &str, version: &str) -> Step<Option<Engine>> {
    let name = asset_name(arch);
    let there = |n: &str| std::fs::symlink_metadata(dir.join(n)).is_ok();
    let sig_name = format!("{name}.sig");
    if !there(&name) && !there(&sig_name) {
        return Ok(None);
    }
    let both = |mut l: Vec<String>| {
        l.push(format!("The App engine is optional, but {name} and {sig_name} go together. Fetch the one that is missing (the signature may come up to an hour after the release), or delete the other: {PRODUCT} then downloads the engine itself after the move."));
        l
    };
    let bytes = take(dir, &name).map_err(both)?;
    let sig = String::from_utf8_lossy(&take(dir, &sig_name).map_err(both)?).into_owned();
    let refused = |why: String| vec![format!("APP ENGINE NOT VERIFIED ({name}): {why}. Nothing was changed.")];
    let v = verify_engine_build(&bytes, &sig, &ctx.helper_keys(), arch).map_err(|why| refused(why.to_string()))?;
    if Semver::parse(version) != Some(v.version) {
        return Err(refused(format!("it is v{}, but the release is v{version}: they must match", v.version)));
    }
    if let Some(found) = not_own(BRAND_ID, &bytes) {
        return Err(refused(format!("it is another product's (brand mark: {found}), not {PRODUCT}'s")));
    }
    Ok(Some(Engine { bytes, sig }))
}

/// The plan, from what is installed and what the folder holds.
pub(super) fn plan(installed: bool, in_folder: Option<Engine>) -> Plan {
    match (installed, in_folder) {
        (false, _) => Plan::None,
        (true, Some(e)) => Plan::Stage(e),
        (true, None) => Plan::Download,
    }
}

impl Plan {
    /// The bytes the plan stages.
    pub(super) fn len(&self) -> u64 {
        if let Plan::Stage(e) = self {
            (e.bytes.len() + e.sig.len()) as u64
        } else {
            0
        }
    }

    /// What the dry run and the report say (empty: nothing).
    pub(super) fn line(&self, arch: &str, version: &str) -> String {
        let name = asset_name(arch);
        match self {
            Plan::None => String::new(),
            Plan::Stage(_) => format!("v{version} from the release folder: {PRODUCT} installs it in the minutes after its first start; Apps run on the current one until then ({CLI} app engine status)"),
            Plan::Download => format!("{name} isn't in the release folder: {PRODUCT} downloads it after its first start, and Apps run on the current one until then. A server with no internet needs it from you: put {name} and {name}.sig of v{version} in the release folder before the move, or run {CLI} app engine install --from <a folder with both> after it"),
        }
    }
}

/// The folder the new daemon looks in first.
pub(super) fn staged_dir(k2_home: &Path, version: &str) -> PathBuf {
    k2_home.join("update").join("engine").join(version)
}

/// Puts the checked engine and its signature where the new daemon looks
/// first, as the daemon user. The signature goes last: a folder with no
/// signature is one the daemon completes or reports, never installs from.
pub(super) fn stage(ctx: &Ctx, user: &User, scratch: &Path, k2_home: &Path, version: &str, arch: &str, e: &Engine) -> Result<PathBuf, String> {
    let dir = staged_dir(k2_home, version);
    let (d, name) = (dir.to_string_lossy().into_owned(), asset_name(arch));
    let sig = dir.join(format!("{name}.sig"));
    let sig_s = sig.to_string_lossy().into_owned();
    for (tool, args) in [("mkdir", vec!["-p", "--", d.as_str()]), ("rm", vec!["-f", "--", sig_s.as_str()])] {
        let r = as_user(ctx, user, tool, &args);
        if !r.ok {
            return Err(format!("{tool} {} as {}: {}", args.join(" "), user.name, r.why()));
        }
    }
    put_as_user(ctx, user, scratch, &e.bytes, &dir.join(&name), "0644")?;
    put_as_user(ctx, user, scratch, e.sig.as_bytes(), &sig, "0644")?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::super::FIXED_PATH;
    use super::*;

    fn engine() -> Engine {
        Engine { bytes: vec![7; 4096], sig: "untrusted comment: x\n".into() }
    }

    #[test]
    fn the_plan_follows_what_is_installed_and_what_the_folder_holds() {
        assert_eq!(plan(false, Some(engine())), Plan::None, "no engine here: no Apps to keep current");
        assert_eq!(plan(false, None), Plan::None);
        assert_eq!(plan(true, None), Plan::Download);
        assert_eq!(plan(true, Some(engine())), Plan::Stage(engine()));
        assert_eq!((Plan::None.len(), Plan::Download.len()), (0, 0));
        assert_eq!(Plan::Stage(engine()).len(), 4096 + 21);
        assert_eq!(Plan::None.line("x86_64", "0.47.6"), "");
        // Without it, the line says who brings it, what Apps do meanwhile,
        // and what an owner with no internet does.
        let l = Plan::Download.line("x86_64", "0.47.6");
        for want in ["isn't in the release folder", "downloads it after its first start", "Apps run on the current one until then", "no internet", "k2-app-engine-linux-x86_64.sig", "app engine install --from"] {
            assert!(l.contains(want), "{want}: {l}");
        }
        let l = Plan::Stage(engine()).line("x86_64", "0.47.6");
        assert!(l.contains("v0.47.6 from the release folder") && l.contains("Apps run on the current one until then"), "{l}");
    }

    /// Staged as the daemon user, both files, byte for byte, over what an
    /// earlier run left; nothing else stays in the folder.
    #[test]
    fn it_is_staged_where_the_new_daemon_looks_first() {
        let d = std::env::temp_dir().join(format!("k5-move-engine-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("scratch")).expect("scratch");
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        let ctx = Ctx { root: PathBuf::from("/"), test: true, me, path: FIXED_PATH.into() };
        let user = User { name: "k2".into(), uid: me, gid: me, home: d.clone() };
        if me != 0 {
            let home = d.join(".k2");
            let at = staged_dir(&home, "0.47.6");
            std::fs::create_dir_all(&at).expect("an earlier run's");
            std::fs::write(at.join("k2-app-engine-linux-x86_64.sig"), b"old").expect("old sig");
            let got = stage(&ctx, &user, &d.join("scratch"), &home, "0.47.6", "x86_64", &engine()).expect("staged");
            assert_eq!(got, home.join("update/engine/0.47.6"));
            let mut names: Vec<String> = std::fs::read_dir(&got).expect("dir").flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            names.sort();
            assert_eq!(names, ["k2-app-engine-linux-x86_64", "k2-app-engine-linux-x86_64.sig"]);
            assert_eq!(std::fs::read(got.join("k2-app-engine-linux-x86_64")).expect("bin"), engine().bytes);
            assert_eq!(std::fs::read(got.join("k2-app-engine-linux-x86_64.sig")).expect("sig"), engine().sig.as_bytes());
            assert_eq!(std::fs::read_dir(d.join("scratch")).expect("scratch").count(), 0, "the passing copies are gone");
        }
        std::fs::remove_dir_all(&d).expect("clean up");
    }
}
