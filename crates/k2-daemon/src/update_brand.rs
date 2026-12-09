//! The updater installs only its own brand's programs (0.47.3).
//!
//! A release's signature names a file and a version, not a brand: K2 and
//! K5 sign with the same update keys, so a signed K2 daemon would pass a K5
//! daemon's signature and SHA-256 checks (and the reverse). After those
//! checks pass, every program the updater is about to install is read for
//! its brand mark (`k2_brand::mark`, found with `find_mark_in` on the bytes
//! the updater already holds; nothing is run) and refused unless the mark
//! names this build's brand:
//!
//! - the daemon itself, at download
//!   (`update_verifications::fetch_and_verify`), again at apply from the
//!   staged file (`update_routes::prepare_apply`: the stage folder is under
//!   the home, which agents can write), and the backup a failed update
//!   puts back (`update_routes::verify_pending_update`, Linux);
//! - the k5 program staged beside a Linux daemon (`k5_cli_update::stage`);
//! - the App engine, at stage and at install (`apps::engine_install::check`).
//!
//! The root helper carries no mark (a helper names the mark only to keep
//! it, scripts/brand/mark-static-gate.sh, and the root helper doesn't), so
//! there is nothing to read in it; its own signed-build check stays.
//!
//! A program with no mark, a malformed one, or two different ones is
//! refused like another brand's: there is no default.

/// Why `bytes` (the program `what`) may not be installed by a build of
/// brand `brand`, or `Ok` when their mark names `brand`.
pub fn check_for(brand: &str, what: &str, bytes: &[u8]) -> Result<(), String> {
    match k2_core::brand::session::find_mark_in(bytes) {
        Some(id) if id == brand => Ok(()),
        Some(id) => Err(format!(
            "{what} refused: it is built for brand {id}, and this daemon is brand {brand}; an update installs only its own brand's programs"
        )),
        None => Err(format!(
            "{what} refused: it carries no brand mark, and this daemon is brand {brand}; an update installs only a program marked for its own brand"
        )),
    }
}

/// [`check_for`] this build's brand.
pub fn check(what: &str, bytes: &[u8]) -> Result<(), String> {
    check_for(k2_core::brand::BRAND_ID, what, bytes)
}

/// [`check`] on the file at `path` (read, never run).
pub fn check_file(what: &str, path: &std::path::Path) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{what} refused: {} can't be read: {e}", path.display()))?;
    check(what, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use k2_brand::mark::test_mark;

    /// A stand-in program: an ELF head, some bytes, the mark, a tail.
    fn program(mark: Option<&str>) -> Vec<u8> {
        let mut b = b"\x7fELF\x02\x01\x01\0 some code ".to_vec();
        if let Some(id) = mark {
            b.extend_from_slice(&test_mark(id));
        }
        b.extend_from_slice(b" tail");
        b
    }

    #[test]
    fn a_k5_daemon_refuses_a_k2_marked_program_and_takes_its_own() {
        let e = check_for("k5", "the daemon", &program(Some("k2"))).unwrap_err();
        assert_eq!(
            e,
            "the daemon refused: it is built for brand k2, and this daemon is brand k5; an update installs only its own brand's programs"
        );
        assert_eq!(check_for("k5", "the daemon", &program(Some("k5"))), Ok(()));
        // The other way round: a K2 daemon never installs K5's.
        let e = check_for("k2", "the k5 program", &program(Some("k5"))).unwrap_err();
        assert!(e.contains("built for brand k5") && e.contains("this daemon is brand k2"), "{e}");
        assert_eq!(check_for("k2", "the daemon", &program(Some("k2"))), Ok(()));
    }

    #[test]
    fn a_program_with_no_mark_or_two_marks_is_refused() {
        let e = check_for("k5", "the daemon", &program(None)).unwrap_err();
        assert!(e.contains("carries no brand mark") && e.contains("this daemon is brand k5"), "{e}");
        let mut two = program(Some("k5"));
        two.extend_from_slice(&test_mark("k2"));
        assert!(check_for("k5", "the daemon", &two).unwrap_err().contains("carries no brand mark"));
        assert!(check_for("k5", "the daemon", b"").is_err());
    }

    /// This build's own brand passes [`check`], in every brand's test build.
    #[test]
    fn this_builds_brand_is_the_one_checked() {
        assert_eq!(check("the daemon", &program(Some(k2_core::brand::BRAND_ID))), Ok(()));
        let other = if k2_core::brand::BRAND_ID == "k5" { "k2" } else { "k5" };
        assert!(check("the daemon", &program(Some(other))).is_err());
        let d = std::env::temp_dir().join(format!("k2-update-brand-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("own"), program(Some(k2_core::brand::BRAND_ID))).unwrap();
        std::fs::write(d.join("other"), program(Some(other))).unwrap();
        assert_eq!(check_file("the staged daemon", &d.join("own")), Ok(()));
        assert!(check_file("the staged daemon", &d.join("other")).unwrap_err().contains(&format!("built for brand {other}")));
        assert!(check_file("the staged daemon", &d.join("missing")).unwrap_err().contains("can't be read"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
