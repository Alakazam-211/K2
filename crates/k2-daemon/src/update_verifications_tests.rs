//! B-6: the update start job writes one `update_verifications` row for
//! every outcome of its check (signed with throwaway keys made here, bytes
//! served from memory: no network), the row is marked applied when the job
//! comes back done, and the bundled-app `codesign` check runs a fake
//! `codesign` that records its argv (never this Mac's real one).

use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use super::*;
use crate::update_routes::{self as ur, Artifact, Phase};
use k2_core::update_verifications as store;

struct Key {
    seed: [u8; 32],
    id: [u8; 8],
    line: String,
}

fn key(tag: &str) -> Key {
    let salt = format!("b6:{tag}:{}:{}", std::process::id(), uuid::Uuid::new_v4().simple());
    let seed: [u8; 32] = Sha256::digest(format!("seed:{salt}").as_bytes()).into();
    let mut id = [0u8; 8];
    id.copy_from_slice(&Sha256::digest(format!("id:{salt}").as_bytes())[..8]);
    let line = k2_root_proto::testsign::public_key_b64(&seed, id);
    Key { seed, id, line }
}

impl Key {
    fn trusted(&self) -> k2_release_keys::TrustedKey {
        k2_release_keys::TrustedKey {
            role: "primary",
            key_id: Box::leak(k2_release_keys::key_id_of(&self.line).expect("key id").into_boxed_str()),
            public_key_b64: Box::leak(self.line.clone().into_boxed_str()),
        }
    }
    /// A `.sig2` over `bin` naming this platform's daemon asset and `version`.
    fn sign(&self, bin: &[u8], version: &str) -> Vec<u8> {
        let tc = format!("timestamp:1\tfile:{}\tversion:{version}", ur::daemon_asset_name(&ur::platform_key()));
        k2_root_proto::testsign::sign(&self.seed, self.id, bin, &tc).into_bytes()
    }
}

/// A stand-in daemon carrying `brand`'s mark (k2_brand::mark::test_mark).
fn marked(head: &[u8], brand: &str) -> Vec<u8> {
    let mut b = head.to_vec();
    b.extend_from_slice(&k2_brand::mark::test_mark(brand));
    b
}

/// A stand-in daemon of this build's brand (what the check takes).
fn own_brand(head: &[u8]) -> Vec<u8> {
    marked(head, k2_core::brand::BRAND_ID)
}

const BIN_URL: &str = "mem:binary";
const SIG_URL: &str = "mem:sig2";

fn artifact(bin: &[u8], sig2: bool) -> Artifact {
    Artifact {
        url: BIN_URL.into(),
        sig: "mem:retired-sig".into(),
        sha256: format!("{:x}", Sha256::digest(bin)),
        sig2: sig2.then(|| SIG_URL.to_string()),
    }
}

/// Serve the binary and the `.sig2` from memory; `None` = that download fails.
fn serve(bin: Option<Vec<u8>>, sig: Option<Vec<u8>>) -> impl Fn(&str) -> Result<Vec<u8>, String> {
    move |url: &str| {
        let got = match url {
            BIN_URL => bin.clone(),
            SIG_URL => sig.clone(),
            other => panic!("the stage fetched {other}"),
        };
        got.ok_or_else(|| format!("http status 404 for {url}"))
    }
}

fn rows_for(job: &str) -> Vec<store::Verification> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    store::for_job(&conn, job).expect("read update_verifications")
}

fn stage_dir(job: &str) -> PathBuf {
    k2_core::paths::k2_home().join("update").join(job)
}

/// B-6: a good update writes `result = ok` with the signing key, who
/// started it and when; the binary is staged. When the job comes back done
/// on its version after the restart, the row is marked applied (once, and
/// never for another version).
#[test]
fn a_good_update_writes_ok_and_is_marked_applied_when_it_comes_back() {
    let _home = crate::test_support::TempHome::new();
    let _jobs = ur::clear_jobs_for_test();
    let _db = k2_core::db::scoped_for_test();
    let k = key("good");
    let keys = [k.trusted()];
    let version = "0.47.0";
    let bin = own_brand(b"the new daemon");
    let id = ur::create_job(version);
    ur::update_job(&id, |j| j.started_by = Some("login:3b1d".into()));
    let made = ur::get_job(&id).expect("job").started_at_ms;
    assert!(made > 0, "the job knows when it was made");

    ur::run_download_stage_with(&keys, &serve(Some(bin.clone()), Some(k.sign(&bin, version))), &id, &artifact(&bin, true), version);

    let j = ur::get_job(&id).expect("job");
    assert_eq!(j.phase, Phase::Staged, "{:?}", j.error);
    let rows = rows_for(&id);
    assert_eq!(rows.len(), 1, "one row per check: {rows:?}");
    let r = &rows[0];
    let platform = ur::platform_key();
    assert_eq!((r.source.as_str(), r.result.as_str()), (store::SOURCE_START_JOB, store::RESULT_OK));
    assert_eq!(r.sig_key_id.as_deref(), Some(keys[0].key_id));
    assert_eq!(r.version, version);
    assert_eq!(r.platform, platform);
    assert_eq!(r.asset, ur::daemon_asset_name(&platform));
    assert_eq!(r.started_by.as_deref(), Some("login:3b1d"));
    assert_eq!(r.started_at, Some(made));
    assert!(r.verified_at >= made, "verified after it started: {r:?}");
    assert_eq!(r.applied_at, None, "not applied before the restart");
    assert_eq!(r.install_kind, crate::boot_status::install_kind());

    // The restart: the job is read back done on its version.
    ur::update_job(&id, |j| j.phase = Phase::Done);
    assert_eq!(mark_done_jobs_applied("0.46.99"), 0, "another version applies nothing");
    assert_eq!(mark_done_jobs_applied(version), 1);
    let applied = rows_for(&id)[0].applied_at.expect("applied");
    assert!(applied >= r.verified_at);
    assert_eq!(mark_done_jobs_applied(version), 0, "applied once");
    assert_eq!(rows_for(&id)[0].applied_at, Some(applied));
}

/// B-6: every failed check writes its row too, with its own result, and
/// nothing is staged. A bad `.sig2` (another key, or not text) is
/// `bad_sig`; a signature that verifies over a binary whose SHA-256
/// doesn't match keeps the key that signed it.
#[test]
fn every_failed_check_is_recorded_and_nothing_is_staged() {
    let _home = crate::test_support::TempHome::new();
    let _jobs = ur::clear_jobs_for_test();
    let _db = k2_core::db::scoped_for_test();
    let k = key("signer");
    let stranger = key("stranger");
    let keys = [k.trusted()];
    let version = "0.47.0";
    let bin = own_brand(b"the new daemon");
    let good = k.sign(&bin, version);
    let mut wrong_sha = artifact(&bin, true);
    wrong_sha.sha256 = format!("{:x}", Sha256::digest(b"some other build"));
    let cases: Vec<(&str, Artifact, Option<Vec<u8>>, Option<Vec<u8>>, &str, Option<&str>)> = vec![
        ("no sig2 in the release", artifact(&bin, false), Some(bin.clone()), Some(good.clone()), store::RESULT_NO_SIG, None),
        ("the binary doesn't download", artifact(&bin, true), None, Some(good.clone()), store::RESULT_DOWNLOAD_FAILED, None),
        ("the sig2 doesn't download", artifact(&bin, true), Some(bin.clone()), None, store::RESULT_DOWNLOAD_FAILED, None),
        ("the sig2 isn't text", artifact(&bin, true), Some(bin.clone()), Some(vec![0xff, 0xfe, 0x00]), store::RESULT_BAD_SIG, None),
        ("a key this daemon doesn't trust", artifact(&bin, true), Some(bin.clone()), Some(stranger.sign(&bin, version)), store::RESULT_BAD_SIG, None),
        ("signed for another version", artifact(&bin, true), Some(bin.clone()), Some(k.sign(&bin, "0.46.1")), store::RESULT_BAD_SIG, None),
        ("the SHA-256 doesn't match", wrong_sha, Some(bin.clone()), Some(good.clone()), store::RESULT_SHA_MISMATCH, Some(keys[0].key_id)),
    ];
    for (what, art, b, s, result, key_id) in cases {
        let id = ur::create_job(version);
        ur::run_download_stage_with(&keys, &serve(b, s), &id, &art, version);
        let j = ur::get_job(&id).expect("job");
        assert_eq!(j.phase, Phase::Failed, "{what}: the job fails");
        assert!(j.staged_path.is_none(), "{what}: nothing staged");
        assert!(!stage_dir(&id).exists(), "{what}: no stage folder");
        let rows = rows_for(&id);
        assert_eq!(rows.len(), 1, "{what}: one row: {rows:?}");
        assert_eq!(rows[0].source, store::SOURCE_START_JOB, "{what}");
        assert_eq!(rows[0].result, result, "{what}: {:?}", j.error);
        assert_eq!(rows[0].sig_key_id.as_deref(), key_id, "{what}");
        assert_eq!(rows[0].applied_at, None, "{what}");
        ur::update_job(&id, |j| j.phase = Phase::Done);
    }
    assert_eq!(mark_done_jobs_applied(version), 0, "a failed check is never marked applied");
}

/// 0.47.3: a release signed by a trusted key with the right SHA-256 is
/// still refused when its brand mark isn't this build's (K2 and K5 sign
/// with the same keys): another brand's daemon (a K2 daemon offered to a
/// K5 one, or the reverse), or one with no mark. The job fails with the
/// refusal naming both brands and nothing is staged; the row records what
/// the signature check found (`ok`, with its key) and is never applied.
#[test]
fn a_signed_daemon_of_another_brand_or_none_is_refused_and_nothing_is_staged() {
    let _home = crate::test_support::TempHome::new();
    let _jobs = ur::clear_jobs_for_test();
    let _db = k2_core::db::scoped_for_test();
    let k = key("brand");
    let keys = [k.trusted()];
    let version = "0.47.3";
    let own = k2_core::brand::BRAND_ID;
    let other = if own == "k5" { "k2" } else { "k5" };
    let cases: Vec<(&str, Vec<u8>, String)> = vec![
        ("another brand's daemon", marked(b"the other daemon", other), format!("built for brand {other}, and this daemon is brand {own}")),
        ("a daemon with no mark", b"an unmarked daemon".to_vec(), format!("carries no brand mark, and this daemon is brand {own}")),
    ];
    for (what, bin, want) in cases {
        let id = ur::create_job(version);
        ur::run_download_stage_with(&keys, &serve(Some(bin.clone()), Some(k.sign(&bin, version))), &id, &artifact(&bin, true), version);
        let j = ur::get_job(&id).expect("job");
        assert_eq!(j.phase, Phase::Failed, "{what}: the job fails");
        let err = j.error.clone().expect("the job says why");
        assert!(err.starts_with("the downloaded daemon refused: ") && err.contains(&want), "{what}: {err}");
        assert!(j.staged_path.is_none(), "{what}: nothing staged");
        assert!(!stage_dir(&id).exists(), "{what}: no stage folder");
        let rows = rows_for(&id);
        assert_eq!(rows.len(), 1, "{what}: one row: {rows:?}");
        assert_eq!((rows[0].result.as_str(), rows[0].sig_key_id.as_deref()), (store::RESULT_OK, Some(keys[0].key_id)), "{what}");
        assert_eq!(rows[0].applied_at, None, "{what}");
    }
    assert_eq!(mark_done_jobs_applied(version), 0, "a refused brand is never marked applied");
    // The same bytes with this build's mark go through.
    let bin = own_brand(b"the other daemon");
    let id = ur::create_job(version);
    ur::run_download_stage_with(&keys, &serve(Some(bin.clone()), Some(k.sign(&bin, version))), &id, &artifact(&bin, true), version);
    let j = ur::get_job(&id).expect("job");
    assert_eq!(j.phase, Phase::Staged, "this build's brand stages: {:?}", j.error);
}

/// K5's GitHub fallback (brand k5): the download stage behind the
/// fallback fetch. dl.k5.dev doesn't answer, GitHub serves the files, and
/// the check is the primary's, unchanged: a good file stages; one signed
/// by a stranger, or a K2 release's file (signed for 0.46.20), is refused
/// exactly like it would be from dl.k5.dev. When dl.k5.dev answers with a
/// file the check refuses, GitHub is never asked. (The mapping is K5's,
/// passed in, so this runs in every brand's build.)
#[test]
fn h7_a_github_fallback_download_gets_the_primarys_checks() {
    use k2_core::update_fallback::{fallback_for_with, fetch_with_fallback, FetchFail, Feeds};
    let _home = crate::test_support::TempHome::new();
    let _jobs = ur::clear_jobs_for_test();
    let _db = k2_core::db::scoped_for_test();
    const K5: Feeds<'static> = Feeds {
        app_feed: Some("https://dl.k5.dev/k5/releases/latest/download/latest.json"),
        daemon_feed: "https://dl.k5.dev/k5/releases/latest/download/daemon-latest.json",
        downloads: "https://dl.k5.dev/k5/releases/download",
        repo: "Alakazam-211/K2",
    };
    let k = key("h7-signer");
    let stranger = key("h7-stranger");
    let keys = [k.trusted()];
    let version = "0.47.1";
    let asset = ur::daemon_asset_name(&ur::platform_key());
    let bin = own_brand(b"the new K5 daemon");
    let art = Artifact {
        url: format!("{}/v{version}/{asset}", K5.downloads),
        sig: format!("{}/v{version}/{asset}.sig", K5.downloads),
        sha256: format!("{:x}", Sha256::digest(&bin)),
        sig2: Some(format!("{}/v{version}/{asset}.sig2", K5.downloads)),
    };
    let gh_bin = format!("https://github.com/Alakazam-211/K2/releases/download/v{version}/{asset}");
    let gh_sig = format!("{gh_bin}.sig2");
    // On Linux the download stage also asks for the k5 program beside the
    // daemon (k5_cli_update::stage: the same release folder, the same fetch,
    // so the same fallback). This GitHub release has none: a 404, which
    // never blocks the daemon's update. Any other URL is still a failure.
    let gh_k5: Vec<String> = ur::platform_key()
        .strip_prefix("linux-")
        .map(|arch| {
            let k5 = format!("https://github.com/Alakazam-211/K2/releases/download/v{version}/{}", crate::k5_cli_update::asset_name(arch));
            vec![format!("{k5}.sig2"), k5]
        })
        .unwrap_or_default();

    // dl.k5.dev down; GitHub serves `sig`.
    let via_github = |sig: Vec<u8>| {
        let (gh_bin, gh_sig, gh_k5, bin) = (gh_bin.clone(), gh_sig.clone(), gh_k5.clone(), bin.clone());
        move |url: &str| -> Result<Vec<u8>, String> {
            fetch_with_fallback(
                url,
                |u| fallback_for_with(&K5, u),
                |_| Err(FetchFail::Unanswered("request failed: dl.k5.dev timed out".into())),
                |g| match g {
                    g if g == gh_bin => Ok(bin.clone()),
                    g if g == gh_sig => Ok(sig.clone()),
                    g if gh_k5.iter().any(|k| k == g) => Err(FetchFail::Unanswered(format!("http status 404 for {g}"))),
                    other => panic!("the fallback fetched {other}"),
                },
            )
            .map(|(b, _)| b)
        }
    };
    let cases: Vec<(&str, Vec<u8>, Option<&str>)> = vec![
        ("signed by our key for this version", k.sign(&bin, version), None),
        ("signed by a key this daemon doesn't trust", stranger.sign(&bin, version), Some(store::RESULT_BAD_SIG)),
        ("a K2 release's signature (0.46.20)", k.sign(&bin, "0.46.20"), Some(store::RESULT_BAD_SIG)),
        ("no signature at all", Vec::new(), Some(store::RESULT_BAD_SIG)),
    ];
    for (what, sig, refused) in cases {
        let id = ur::create_job(version);
        ur::run_download_stage_with(&keys, &via_github(sig), &id, &art, version);
        let j = ur::get_job(&id).expect("job");
        match refused {
            None => {
                assert_eq!(j.phase, Phase::Staged, "{what}: {:?}", j.error);
                assert!(j.k5_cli_staged.is_none(), "{what}: no k5 program on this release, none staged");
            }
            Some(result) => {
                assert_eq!(j.phase, Phase::Failed, "{what}: refused");
                assert!(j.staged_path.is_none(), "{what}: nothing staged");
                let rows = rows_for(&id);
                assert_eq!(rows.len(), 1, "{what}: {rows:?}");
                assert_eq!(rows[0].result, result, "{what}: {:?}", j.error);
            }
        }
    }

    // dl.k5.dev answers with a file the check refuses: never GitHub.
    let answered = |url: &str| -> Result<Vec<u8>, String> {
        let bin = bin.clone();
        let bad = stranger.sign(&bin, version);
        fetch_with_fallback(
            url,
            |u| fallback_for_with(&K5, u),
            |u| Ok(if u.ends_with(".sig2") { bad } else { bin }),
            |g| panic!("dl.k5.dev answered; the fallback must not be asked ({g})"),
        )
        .map(|(b, _)| b)
    };
    let id = ur::create_job(version);
    ur::run_download_stage_with(&keys, &answered, &id, &art, version);
    let j = ur::get_job(&id).expect("job");
    assert_eq!(j.phase, Phase::Failed, "a refused primary file is a refusal");
    assert_eq!(rows_for(&id)[0].result, store::RESULT_BAD_SIG);
}

#[test]
fn the_actor_is_the_owner_token_or_a_login_id() {
    let _home = crate::test_support::TempHome::new();
    assert_eq!(person_actor("token=the-owner", "the-owner").as_deref(), Some("owner-token"));
    assert_eq!(person_actor("token=junk", "the-owner"), None);
    assert_eq!(person_actor("token=", "the-owner"), None);
    assert_eq!(person_actor("", "the-owner"), None);
    k2_core::connect_users::add_user("alex", "a password 12345").expect("add alex");
    let id = k2_core::connect_users::user_uuid("alex").expect("read").expect("alex has an id");
    assert!(!id.is_empty());
    assert_eq!(login_actor("alex"), format!("login:{id}"), "the login id, not the username");
}

/// The Team ID constant is the one the Mac app is signed with.
#[test]
fn the_team_id_is_the_release_signing_identitys() {
    let release = include_str!("../../../scripts/release.sh");
    let line = release
        .lines()
        .find(|l| l.starts_with("SIGNING_IDENTITY=\"Developer ID Application:"))
        .expect("release.sh names its Developer ID Application identity");
    assert!(line.ends_with(&format!("({K2_MAC_TEAM_ID})\"")), "{line}");
    let req = codesign_requirement(K2_MAC_TEAM_ID);
    assert!(req.starts_with("=anchor apple generic "), "{req}");
    assert!(req.ends_with(&format!("certificate leaf[subject.OU] = \"{K2_MAC_TEAM_ID}\"")), "{req}");
}

#[test]
fn the_installed_app_is_the_outermost_bundle() {
    assert_eq!(
        installed_app_bundle(Path::new("/Applications/K2.app/Contents/Helpers/K2 Daemon.app/Contents/MacOS/k2-daemon")),
        Some(PathBuf::from("/Applications/K2.app"))
    );
    assert_eq!(installed_app_bundle(Path::new("/Applications/K2.app/Contents/MacOS/k2")), Some(PathBuf::from("/Applications/K2.app")));
    assert_eq!(installed_app_bundle(Path::new("/usr/local/bin/k2-daemon")), None);
}

/// A fake `codesign` in `dir`: writes its argv (one per line) to
/// `argv.log`, then exits 0 when the requirement (its 4th argument) names
/// the team in the app's `team.txt`, else 3 (requirement not met). A fake
/// `spctl` beside it leaves `spctl.called` if anything runs it.
#[cfg(unix)]
fn fake_tools(dir: &Path) -> PathBuf {
    let log = dir.join("argv.log");
    let script = format!(
        r#"#!/bin/sh
: > '{log}'
for a in "$@"; do printf '%s\n' "$a" >> '{log}'; done
for app in "$@"; do :; done
team=$(cat "$app/team.txt")
case "$4" in
  *"subject.OU] = \"$team\""*) exit 0 ;;
esac
exit 3
"#,
        log = log.display()
    );
    let codesign = dir.join("codesign");
    k2_core::test_env::write_executable(&codesign, &script);
    k2_core::test_env::write_executable(&dir.join("spctl"), &format!("#!/bin/sh\n: > '{}'\n", dir.join("spctl.called").display()));
    codesign
}

/// An installed app at `<dir>/<name>.app` signed (in the fake's eyes) by
/// `team`; returns the daemon's path inside it.
#[cfg(unix)]
fn fake_app(dir: &Path, name: &str, team: &str) -> (PathBuf, PathBuf) {
    let app = dir.join(format!("{name}.app"));
    std::fs::create_dir_all(&app).expect("app dir");
    std::fs::write(app.join("team.txt"), team).expect("team");
    (app.clone(), app.join("Contents/Helpers/K2 Daemon.app/Contents/MacOS/k2-daemon"))
}

#[cfg(unix)]
fn argv(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("argv.log")).expect("the fake codesign ran").lines().map(str::to_string).collect()
}

/// T-CHG-11: the argv is exactly `codesign --verify --strict -R <K2's Team
/// ID requirement> <app>`; no notarization flag, `spctl` never runs; an
/// app signed by another team reads `codesign_failed`.
#[cfg(unix)]
#[test]
fn t_chg_11_codesign_runs_the_pinned_requirement_and_nothing_else() {
    let s = crate::test_support::Scratch::new();
    let prog = fake_tools(s.path());
    let (app, _) = fake_app(s.path(), "K2", K2_MAC_TEAM_ID);
    assert_eq!(codesign_result(&prog, &app, K2_MAC_TEAM_ID, Duration::from_secs(20)), store::RESULT_CODESIGN_OK);
    let expected = vec![
        "--verify".to_string(),
        "--strict".to_string(),
        "-R".to_string(),
        codesign_requirement(K2_MAC_TEAM_ID),
        app.display().to_string(),
    ];
    assert_eq!(argv(s.path()), expected);
    assert!(argv(s.path()).iter().all(|a| !a.contains("notariz")), "no notarization check");

    let (other, _) = fake_app(s.path(), "Other", "GLOBEX0000");
    assert_eq!(codesign_result(&prog, &other, K2_MAC_TEAM_ID, Duration::from_secs(20)), store::RESULT_CODESIGN_FAILED, "another team's app");
    assert!(!s.path().join("spctl.called").exists(), "spctl never runs");
    assert_eq!(Path::new(CODESIGN), Path::new("/usr/bin/codesign"), "the daemon runs codesign by its absolute path");
}

/// `codesign` that can't answer is `codesign_error`: missing, a usage error,
/// or past the timeout (killed, and the call returns promptly).
#[cfg(unix)]
#[test]
fn codesign_that_cant_answer_is_an_error() {
    let s = crate::test_support::Scratch::new();
    let (app, _) = fake_app(s.path(), "K2", K2_MAC_TEAM_ID);
    assert_eq!(codesign_result(&s.path().join("no-such-codesign"), &app, K2_MAC_TEAM_ID, Duration::from_secs(5)), store::RESULT_CODESIGN_ERROR);
    let usage = s.path().join("usage");
    k2_core::test_env::write_executable(&usage, "#!/bin/sh\nexit 2\n");
    assert_eq!(codesign_result(&usage, &app, K2_MAC_TEAM_ID, Duration::from_secs(20)), store::RESULT_CODESIGN_ERROR);
    let slow = s.path().join("slow");
    k2_core::test_env::write_executable(&slow, "#!/bin/sh\nexec sleep 30\n");
    let t0 = Instant::now();
    assert_eq!(codesign_result(&slow, &app, K2_MAC_TEAM_ID, Duration::from_millis(300)), store::RESULT_CODESIGN_ERROR);
    assert!(t0.elapsed() < Duration::from_secs(10), "the timeout holds: {:?}", t0.elapsed());
}

/// T-CHG-9/10 (record side): the first start on a version writes one
/// `app_updater` row with the codesign result, never `ok`; a later start
/// on the same version doesn't check again; a daemon outside an app bundle
/// writes nothing.
#[cfg(unix)]
#[test]
fn t_chg_9_the_app_check_is_recorded_once_per_version_and_never_reads_ok() {
    let _db = k2_core::db::scoped_for_test();
    let s = crate::test_support::Scratch::new();
    let prog = fake_tools(s.path());
    let (_, exe) = fake_app(s.path(), "K2", K2_MAC_TEAM_ID);
    let t = Duration::from_secs(20);

    assert_eq!(check_installed_app(&prog, &exe, "0.47.0", K2_MAC_TEAM_ID, t), Ok(Some(store::RESULT_CODESIGN_OK)));
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::latest_for_version(&conn, "0.47.0").expect("read").expect("a row")
    };
    assert_eq!((row.source.as_str(), row.result.as_str()), (store::SOURCE_APP_UPDATER, store::RESULT_CODESIGN_OK));
    assert_ne!(row.result, store::RESULT_OK, "an app_updater row never reads ok");
    assert_eq!(row.install_kind, "bundled-app");
    assert_eq!(row.asset, "K2.app");
    assert_eq!((row.job_id.as_deref(), row.sig_key_id.as_deref(), row.started_by.as_deref()), (None, None, None));
    assert_eq!(row.applied_at, Some(row.verified_at), "the version checked is the one running");

    std::fs::remove_file(s.path().join("argv.log")).expect("clear the log");
    assert_eq!(check_installed_app(&prog, &exe, "0.47.0", K2_MAC_TEAM_ID, t), Ok(None), "checked once per version");
    assert!(!s.path().join("argv.log").exists(), "codesign didn't run again");

    let (_, other_exe) = fake_app(s.path(), "Other", "GLOBEX0000");
    assert_eq!(check_installed_app(&prog, &other_exe, "0.47.1", K2_MAC_TEAM_ID, t), Ok(Some(store::RESULT_CODESIGN_FAILED)));
    assert_eq!(check_installed_app(&prog, Path::new("/usr/local/bin/k2-daemon"), "0.47.2", K2_MAC_TEAM_ID, t), Ok(None));
    let n: i64 = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row("SELECT COUNT(*) FROM update_verifications", [], |r| r.get(0)).expect("count")
    };
    assert_eq!(n, 2, "0.47.0 once, 0.47.1 once, nothing for a daemon outside a bundle");
}
