//! Helper first (0.46.19, the Kessel Steward's condition for the
//! hosted-claim marker): on a server with a hosted-claim marker, a daemon
//! update brings the root helper to the target version before the daemon
//! is swapped, so a claim made right after the hop finds a helper that can
//! remove the marker. No marker: nothing here does anything.
//!
//! - [`before_stage`]: the download stage, before the job is `staged`; a
//!   helper that can't get there fails the job.
//! - [`at_apply`]: `prepare_apply`, before the swap; the helper must still
//!   be at the target (409 `root_helper_first` if not).

use crate::cli_response::CliResponse;

/// Bring the helper to `target` first on a marked box
/// ([`crate::root_helper::heal::before_daemon_update_live`]).
pub fn before_stage(target: &str) -> Result<(), String> {
    crate::root_helper::heal::before_daemon_update_live(target)
}

/// On a marked box (Linux), the helper is at `target` or newer now, or the
/// apply is refused.
pub fn at_apply(target: &str) -> Result<(), CliResponse> {
    if !(cfg!(target_os = "linux") && crate::first_owner_claim::marker_present()) {
        return Ok(());
    }
    crate::root_helper::invalidate();
    let st = crate::root_helper::state();
    if crate::root_helper::heal::helper_at_least(&st, target) {
        return Ok(());
    }
    let why = format!("it is v{} now", st.version.as_deref().unwrap_or("?"));
    Err(CliResponse {
        status: "409 Conflict",
        content_type: "application/json",
        body: serde_json::json!({
            "error": crate::root_helper::heal::helper_first_refusal(target, &why),
            "code": "root_helper_first",
        })
        .to_string(),
    })
}

/// Through the HTTP apply handler itself (the `shutdown_tx == None` seam):
/// on a marked box a helper short of the target gets 409
/// `root_helper_first`; a helper at the target, or no marker, goes on.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::super::{clear_jobs_for_test, create_job, handle_apply, update_job, Phase};
    use crate::root_helper::{test_seam, Kind, RootHelperState};

    fn helper(version: &str, protocol: u32) -> RootHelperState {
        RootHelperState { kind: Kind::Root, version: Some(version.into()), protocol, ..RootHelperState::missing() }
    }

    fn apply_staged(target: &str, staged: &std::path::Path) -> crate::cli_response::CliResponse {
        let id = create_job(target);
        update_job(&id, |j| {
            j.phase = Phase::Staged;
            j.staged_path = Some(staged.to_path_buf());
            // 0.47.x: every plannable target is older than this build in
            // brand k2 (newer ones are K5's): the owner's override.
            j.version_override = true;
        });
        handle_apply(serde_json::json!({ "job_id": id }).to_string().as_bytes(), None)
    }

    #[test]
    fn the_http_apply_refuses_a_marked_box_whose_helper_is_short_of_the_target() {
        let _home = k2_core::test_env::TempHome::new();
        let _g = clear_jobs_for_test();
        let staged = k2_core::paths::k2_home().join("stage").join("k2-daemon");
        std::fs::create_dir_all(staged.parent().expect("parent")).expect("mkdir");
        std::fs::write(&staged, super::super::tests::own_brand_bin(b"#!fake binary")).expect("write staged");
        let (marker, _) = crate::first_owner_claim::marker_location();
        std::fs::create_dir_all(marker.parent().expect("parent")).expect("mkdir");
        std::fs::write(&marker, b"k2 hosted claim\n").expect("marker");

        test_seam::set(Some(helper("0.46.18", 19)));
        let r = apply_staged("0.46.999", &staged);
        assert_eq!(r.status, "409 Conflict", "{}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!(v["code"], "root_helper_first", "{v}");
        let e = v["error"].as_str().expect("error");
        assert!(e.contains("hosted-claim marker") && e.contains("v0.46.999") && e.contains("it is v0.46.18 now"), "{e}");

        test_seam::set(Some(helper("0.46.999", 20)));
        let r = apply_staged("0.46.999", &staged);
        assert_eq!(r.status, "200 OK", "a helper at the target: {}", r.body);

        std::fs::remove_file(&marker).expect("rm marker");
        test_seam::set(Some(helper("0.46.18", 19)));
        let r = apply_staged("0.46.999", &staged);
        assert_eq!(r.status, "200 OK", "no marker, no check: {}", r.body);
        test_seam::set(None);
    }
}
