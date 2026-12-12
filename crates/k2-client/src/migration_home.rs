//! 0.40.0 rebrand — one-time `~/.k2so` → `~/.k2` home-directory
//! migration.
//!
//! Everything daemon-owned (the home DB, then k2so.db, daemon.port/token, heartbeat.port/
//! token, logs, frpc config, themes, settings.json, connect-users.json,
//! clone-tmp) lived under `~/.k2so`. As of 0.40.0 the canonical home is
//! `~/.k2`; this module moves the directory ONCE and leaves
//! `~/.k2so` as a SYMLINK to `~/.k2` so:
//!   - older CLIs / user scripts that hardcode `~/.k2so/...` keep
//!     working through the transition (symlink-transparent), and
//!   - a half-upgraded fleet (old app + new daemon, or vice versa)
//!     reads/writes the same underlying files either way.
//!
//! Idempotent and crash-safe by construction:
//!   - `~/.k2` exists already → nothing to move (subsequent boots, or a
//!     fresh 0.40 install). If a REAL `~/.k2so` dir also exists (not a
//!     symlink), it is left untouched and we log — that machine ran
//!     mixed versions; the operator decides. We never merge or delete.
//!   - `~/.k2so` is already a symlink → done (migration ran before).
//!   - neither exists → fresh machine; create `~/.k2` AND the `~/.k2so`
//!     compat symlink (the app/CLI still resolve hardcoded `~/.k2so/...`
//!     paths — incl. the daemon pairing handshake — through it).
//!
//! MUST run before anything touches the DB or port files — both the
//! daemon (`main.rs`, before `db::shared()`/port claim) and the app
//! (`src-tauri` setup, before spawning/handshaking the daemon) call
//! [`migrate_home_dir`] at boot. First caller wins; the other finds the
//! migrated layout.

use std::path::{Path, PathBuf};

/// Outcome of a migration attempt — returned for logging/telemetry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HomeMigration {
    /// `~/.k2so` was moved to `~/.k2` and the compat symlink created.
    Migrated,
    /// Already in the post-migration layout (or fresh `~/.k2`).
    AlreadyDone,
    /// Fresh machine: created `~/.k2` + compat symlink.
    FreshInit,
    /// BOTH a real `~/.k2` and a real `~/.k2so` directory exist —
    /// ambiguous; nothing was touched. Carries both paths for the log.
    Conflict(PathBuf, PathBuf),
}

/// Run the one-time migration against the real `$HOME`. See module docs.
///
/// With the home override set (`paths::home_override`) the K2 home is not
/// under `$HOME`, so there is nothing of `$HOME`'s to move: this touches
/// nothing and answers `AlreadyDone`.
pub fn migrate_home_dir() -> Result<HomeMigration, String> {
    if crate::paths::home_override().is_some() {
        return Ok(HomeMigration::AlreadyDone);
    }
    let home = crate::paths::home_dir().ok_or("no home dir")?;
    migrate_home_dir_at(&home)
}

/// Testable core — operates on an explicit home root.
pub fn migrate_home_dir_at(home: &Path) -> Result<HomeMigration, String> {
    migrate_home_dir_at_for(home, crate::brand::ids::K2SO_LEGACY)
}

/// [`migrate_home_dir_at`] for a brand that owns the K2SO-era names
/// (`legacy`, [`crate::brand::ids::K2SO_LEGACY`]: brand/k2) or not. A brand
/// that doesn't (a preview beside K2, with a home of its own) never moves,
/// makes or heals `~/.k2so`: that folder or link is the installed K2's.
/// It only makes its own home when that is missing.
pub fn migrate_home_dir_at_for(home: &Path, legacy: bool) -> Result<HomeMigration, String> {
    // The K2SO-era move is K2's, into ~/.k2. Any other brand only makes its
    // own home: K5 its ~/.k5 on a computer with no K2 (a ~/.k2 made here
    // would be taken for K2's), and nothing beside K2 before the choice.
    let new = if legacy { crate::paths::k2_home_in(home) } else { crate::paths::home_in_use(home) };
    if !legacy && crate::paths::writes_allowed_in(home).is_err() {
        return Ok(HomeMigration::AlreadyDone);
    }
    // K5's home move (the Steward's S4): while ~/.k5 is there and ~/.k2 is
    // not (K5's rename-to-link window, or a Move back between its steps),
    // never make or move a ~/.k2 here: a fresh one would strand the data
    // in ~/.k5. Whoever holds the move lock finishes the layout.
    if std::fs::symlink_metadata(&new).is_err() && std::fs::symlink_metadata(crate::paths::k5_home_in(home)).is_ok() {
        crate::log_debug!("[migration/0.40] {} is missing beside {}: a home move is under way; nothing made", new.display(), crate::paths::k5_home_in(home).display());
        return Ok(HomeMigration::AlreadyDone);
    }
    if !legacy {
        if new.exists() {
            return Ok(HomeMigration::AlreadyDone);
        }
        std::fs::create_dir_all(&new).map_err(|e| format!("create {}: {e}", new.display()))?;
        return Ok(HomeMigration::FreshInit);
    }
    let old = home.join(".k2so");

    let old_is_symlink = old.symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    let old_is_real_dir = !old_is_symlink && old.is_dir();
    let new_exists = new.exists();

    if old_is_symlink {
        // Migration already ran (or operator pre-linked). Ensure ~/.k2
        // exists for the symlink to resolve to.
        if !new_exists {
            std::fs::create_dir_all(&new).map_err(|e| format!("create ~/.k2: {e}"))?;
        }
        return Ok(HomeMigration::AlreadyDone);
    }

    match (old_is_real_dir, new_exists) {
        (true, false) => {
            // The migration proper: move, then symlink.
            std::fs::rename(&old, &new)
                .map_err(|e| format!("move ~/.k2so → ~/.k2: {e}"))?;
            #[cfg(unix)]
            std::os::unix::fs::symlink(&new, &old)
                .map_err(|e| format!("symlink ~/.k2so → ~/.k2: {e}"))?;
            crate::log_debug!(
                "[migration/0.40] moved {} → {} (+compat symlink)",
                old.display(),
                new.display()
            );
            Ok(HomeMigration::Migrated)
        }
        (true, true) => {
            // Ambiguous — refuse to guess. Log loudly; the newer layout
            // (~/.k2) is what the code will use from here on.
            crate::log_debug!(
                "[migration/0.40] CONFLICT: both {} and {} exist — left untouched; \
                 the app uses ~/.k2. Merge or remove ~/.k2so manually.",
                old.display(),
                new.display()
            );
            Ok(HomeMigration::Conflict(old, new))
        }
        (false, true) => {
            // `~/.k2` exists but `~/.k2so` is neither a symlink nor a real
            // dir — i.e. the compat symlink is MISSING. A normal
            // post-migration machine has the symlink and returns at the top,
            // so reaching here means a 0.40.33/0.40.34 fresh install created
            // `~/.k2` WITHOUT the symlink (the pairing-breaking regression).
            // SELF-HEAL: create it now so the next launch pairs. Only when
            // `~/.k2so` is genuinely absent (never clobber a user file that
            // happens to sit there).
            #[cfg(unix)]
            {
                if old.symlink_metadata().is_err() {
                    std::os::unix::fs::symlink(&new, &old).map_err(|e| {
                        format!("heal missing ~/.k2so → ~/.k2 symlink: {e}")
                    })?;
                    crate::log_debug!(
                        "[migration/0.40] healed missing ~/.k2so compat symlink \
                         (0.40.33/0.40.34 fresh-install pairing regression)"
                    );
                }
            }
            Ok(HomeMigration::AlreadyDone)
        }
        (false, false) => {
            // Fresh install — create `~/.k2` AND the `~/.k2so` compat
            // symlink. The symlink is NOT optional cosmetics: the Tauri app
            // (and CLI, and user hook scripts) still resolve dozens of
            // hardcoded `~/.k2so/...` paths — daemon.port/daemon.token (the
            // client↔daemon pairing handshake, src-tauri/src/lib.rs +
            // daemon_events.rs), bin/frpc, templates/, connect-hosts.json,
            // heartbeat.*, hooks/notify.sh — and the symlink is what maps
            // them onto the canonical `~/.k2`. 0.40.33 briefly dropped it
            // here to avoid a "mystery folder"; that BROKE first-launch
            // pairing on every fresh Mac (the daemon writes `~/.k2/...`, the
            // app read `~/.k2so/...` → not found). Restored 0.40.35. Do NOT
            // remove without first de-hardcoding every `~/.k2so` reader.
            std::fs::create_dir_all(&new).map_err(|e| format!("create ~/.k2: {e}"))?;
            #[cfg(unix)]
            std::os::unix::fs::symlink(&new, &old)
                .map_err(|e| format!("symlink ~/.k2so → ~/.k2: {e}"))?;
            Ok(HomeMigration::FreshInit)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Steward's S4: with ~/.k5 there and no ~/.k2 (K5's move between
    /// its rename and its link), nothing makes or moves a ~/.k2, whatever
    /// the brand and whether a ~/.k2so is there.
    #[test]
    fn a_home_move_under_way_makes_no_k2() {
        for legacy in [true, false] {
            for with_k2so in [false, true] {
                let home = std::env::temp_dir().join(format!("k2-mig-k5-{}-{}", std::process::id(), uuid::Uuid::new_v4().simple()));
                std::fs::create_dir_all(crate::paths::k5_home_in(&home)).unwrap();
                if with_k2so {
                    std::fs::create_dir_all(home.join(".k2so")).unwrap();
                }
                assert_eq!(migrate_home_dir_at_for(&home, legacy), Ok(HomeMigration::AlreadyDone), "legacy {legacy}, ~/.k2so {with_k2so}");
                assert!(std::fs::symlink_metadata(crate::paths::k2_home_in(&home)).is_err(), "no ~/.k2 made (legacy {legacy}, ~/.k2so {with_k2so})");
                assert_eq!(std::fs::symlink_metadata(home.join(".k2so")).is_ok(), with_k2so, "~/.k2so untouched");
                std::fs::remove_dir_all(&home).unwrap();
            }
        }
    }

    /// A brand that doesn't own the K2SO-era names (the preview beside K2)
    /// leaves `~/.k2so` alone, whatever is there: a fresh machine gets no
    /// `~/.k2so` link, and an old real `~/.k2so` (K2's, from before 0.40)
    /// is not moved into the preview's home.
    #[cfg(unix)]
    #[test]
    fn a_brand_without_the_k2so_names_never_touches_k2so() {
        let home = tmp_home("not-legacy-fresh");
        assert_eq!(migrate_home_dir_at_for(&home, false), Ok(HomeMigration::FreshInit));
        assert!(crate::paths::home_in_use(&home).is_dir(), "its own home is made");
        assert!(home.join(".k2so").symlink_metadata().is_err(), "no ~/.k2so link is made");
        if cfg!(k2_bridge_receive) {
            assert!(std::fs::symlink_metadata(crate::paths::k2_home_in(&home)).is_err(), "K5 makes no ~/.k2");
        }
        assert_eq!(migrate_home_dir_at_for(&home, false), Ok(HomeMigration::AlreadyDone));

        let home = tmp_home("not-legacy-old");
        let old = home.join(".k2so");
        std::fs::create_dir_all(&old).expect("old ~/.k2so");
        std::fs::write(old.join("daemon.port"), "1234").expect("a file of K2's");
        assert_eq!(migrate_home_dir_at_for(&home, false), Ok(HomeMigration::FreshInit));
        let m = old.symlink_metadata().expect("~/.k2so is still there");
        assert!(m.is_dir() && !m.file_type().is_symlink(), "still K2's real folder");
        assert_eq!(std::fs::read_to_string(old.join("daemon.port")).expect("read"), "1234");
        assert!(!crate::paths::home_in_use(&home).join("daemon.port").exists(), "nothing moved in");
    }

    /// The K2SO-era move as brand/k2 runs it: brand k2's own run
    /// (`migrate_home_dir_at`, as these tests always called it); in a brand
    /// that doesn't own the K2SO-era names, the same path by its switch,
    /// since its own run never takes it (see the test below and
    /// `a_brand_without_the_k2so_names_never_touches_k2so`).
    fn legacy_run(home: &Path) -> Result<HomeMigration, String> {
        if crate::brand::ids::K2SO_LEGACY {
            migrate_home_dir_at(home)
        } else {
            migrate_home_dir_at_for(home, true)
        }
    }

    /// The brand's own run takes the K2SO-era path only in the brand that
    /// owns those names: a fresh machine gets the `~/.k2so` link in brand
    /// k2 and none in any other.
    #[cfg(unix)]
    #[test]
    fn the_brands_own_run_follows_its_k2so_switch() {
        let home = tmp_home("own-run");
        assert_eq!(migrate_home_dir_at(&home), Ok(HomeMigration::FreshInit));
        assert!(crate::paths::home_in_use(&home).is_dir());
        assert_eq!(home.join(".k2so").symlink_metadata().is_ok(), crate::brand::ids::K2SO_LEGACY, "a ~/.k2so link only where the brand owns the K2SO-era names");
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// Beside K2's home with nothing chosen, K5 makes no home at all.
    #[cfg(all(unix, k2_bridge_receive))]
    #[test]
    fn beside_k2_nothing_is_made_before_the_choice() {
        let home = tmp_home("held");
        std::fs::create_dir_all(crate::paths::k2_home_in(&home)).unwrap();
        std::fs::write(crate::paths::k2_home_in(&home).join("k2.db"), b"k2's").unwrap();
        assert_eq!(migrate_home_dir_at(&home), Ok(HomeMigration::AlreadyDone));
        assert!(std::fs::symlink_metadata(crate::paths::k5_home_in(&home)).is_err(), "no ~/.k5 yet");
        std::fs::remove_dir_all(&home).unwrap();
    }

    fn tmp_home(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "k2-mig-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    /// THE convergence-critical case: a real pre-0.40 ~/.k2so moves to
    /// ~/.k2, contents intact, with a working compat symlink behind.
    // The ~/.k2so compat symlink exists only for Unix installs from before
    // the 0.40.4 rename; Windows K2 began (0.40.94) with ~/.k2 and makes none.
    #[cfg(unix)]
    #[test]
    fn migrates_real_k2so_dir_and_leaves_symlink() {
        let home = tmp_home("move");
        let old = home.join(".k2so");
        std::fs::create_dir_all(old.join("hooks")).unwrap();
        std::fs::write(old.join("k2so.db"), b"dbdb").unwrap();
        std::fs::write(old.join("daemon.port"), b"12345").unwrap();

        let out = legacy_run(&home).expect("migration ok");
        assert_eq!(out, HomeMigration::Migrated);

        // Contents moved.
        assert_eq!(std::fs::read(crate::paths::k2_home_in(&home).join("k2so.db")).unwrap(), b"dbdb");
        assert_eq!(std::fs::read(crate::paths::k2_home_in(&home).join("daemon.port")).unwrap(), b"12345");
        assert!(crate::paths::k2_home_in(&home).join("hooks").is_dir());
        // Compat symlink resolves to the same files.
        assert!(home.join(".k2so").symlink_metadata().unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read(home.join(".k2so/daemon.port")).unwrap(), b"12345");
        // Writing through the OLD path lands in the new dir (old CLIs).
        std::fs::write(home.join(".k2so/probe"), b"x").unwrap();
        assert!(crate::paths::k2_home_in(&home).join("probe").exists());
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn idempotent_on_second_run() {
        let home = tmp_home("idem");
        std::fs::create_dir_all(home.join(".k2so")).unwrap();
        std::fs::write(home.join(".k2so/t"), b"1").unwrap();
        assert_eq!(legacy_run(&home).unwrap(), HomeMigration::Migrated);
        assert_eq!(legacy_run(&home).unwrap(), HomeMigration::AlreadyDone);
        assert_eq!(std::fs::read(crate::paths::k2_home_in(&home).join("t")).unwrap(), b"1");
        std::fs::remove_dir_all(&home).unwrap();
    }

    // The ~/.k2so compat symlink exists only for Unix installs from before
    // the 0.40.4 rename; Windows K2 began (0.40.94) with ~/.k2 and makes none.
    #[cfg(unix)]
    #[test]
    fn heals_missing_symlink_from_0_40_33_34_fresh_install() {
        // The regression state: `~/.k2` exists, no `~/.k2so` at all. Next
        // 0.40.35 launch must CREATE the compat symlink so pairing works.
        let home = tmp_home("heal");
        std::fs::create_dir_all(crate::paths::k2_home_in(&home)).unwrap();
        std::fs::write(crate::paths::k2_home_in(&home).join("daemon.port"), b"5000").unwrap();
        assert!(home.join(".k2so").symlink_metadata().is_err(), "precondition");
        assert_eq!(legacy_run(&home).unwrap(), HomeMigration::AlreadyDone);
        let link = home.join(".k2so");
        assert!(
            link.symlink_metadata().unwrap().file_type().is_symlink(),
            "must heal the missing ~/.k2so symlink"
        );
        // The app's hardcoded ~/.k2so/daemon.port read now resolves.
        assert_eq!(std::fs::read(link.join("daemon.port")).unwrap(), b"5000");
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// Windows: a fresh machine gets ~/.k2 and no ~/.k2so; a real ~/.k2so
    /// (copied over by hand) still moves to ~/.k2 with its contents.
    #[cfg(windows)]
    #[test]
    fn windows_creates_or_moves_to_dot_k2_without_a_compat_link() {
        let home = tmp_home("fresh-win");
        assert_eq!(legacy_run(&home).unwrap(), HomeMigration::FreshInit);
        assert!(crate::paths::k2_home_in(&home).is_dir());
        assert!(home.join(".k2so").symlink_metadata().is_err(), "no ~/.k2so on Windows");
        std::fs::remove_dir_all(&home).unwrap();

        let home = tmp_home("move-win");
        std::fs::create_dir_all(home.join(".k2so")).unwrap();
        std::fs::write(home.join(".k2so/daemon.port"), b"12345").unwrap();
        assert_eq!(legacy_run(&home).unwrap(), HomeMigration::Migrated);
        assert_eq!(std::fs::read(crate::paths::k2_home_in(&home).join("daemon.port")).unwrap(), b"12345");
        assert!(home.join(".k2so").symlink_metadata().is_err());
        std::fs::remove_dir_all(&home).unwrap();
    }

    // The ~/.k2so compat symlink exists only for Unix installs from before
    // the 0.40.4 rename; Windows K2 began (0.40.94) with ~/.k2 and makes none.
    #[cfg(unix)]
    #[test]
    fn fresh_machine_creates_k2_and_compat_symlink() {
        // 0.40.35: fresh installs MUST get the `~/.k2so` symlink — the app's
        // hardcoded `~/.k2so/daemon.{port,token}` reads (the client↔daemon
        // pairing handshake) resolve through it. 0.40.33 dropped it here and
        // broke first-launch pairing on every fresh Mac.
        let home = tmp_home("fresh");
        assert_eq!(legacy_run(&home).unwrap(), HomeMigration::FreshInit);
        assert!(crate::paths::k2_home_in(&home).is_dir());
        let link = home.join(".k2so");
        assert!(
            link.symlink_metadata().unwrap().file_type().is_symlink(),
            "fresh install must create the ~/.k2so compat symlink"
        );
        // And it must resolve to ~/.k2 (writing through it lands in ~/.k2).
        std::fs::write(link.join("probe"), b"x").unwrap();
        assert!(crate::paths::k2_home_in(&home).join("probe").exists());
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn conflict_touches_nothing() {
        let home = tmp_home("conflict");
        std::fs::create_dir_all(home.join(".k2so")).unwrap();
        std::fs::write(home.join(".k2so/old"), b"o").unwrap();
        std::fs::create_dir_all(crate::paths::k2_home_in(&home)).unwrap();
        std::fs::write(crate::paths::k2_home_in(&home).join("new"), b"n").unwrap();
        match legacy_run(&home).unwrap() {
            HomeMigration::Conflict(..) => {}
            other => panic!("expected Conflict, got {other:?}"),
        }
        // Both intact, no symlink games.
        assert!(home.join(".k2so/old").exists());
        assert!(crate::paths::k2_home_in(&home).join("new").exists());
        assert!(!home.join(".k2so").symlink_metadata().unwrap().file_type().is_symlink());
        std::fs::remove_dir_all(&home).unwrap();
    }
}
