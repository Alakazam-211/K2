//! The Antigravity limits probe: a scripted `AgyIo` for the rules, and a
//! stub `agy` script on disk for how it is run.

use super::*;
use std::sync::atomic::AtomicUsize;
use std::sync::Mutex;

/// The shape `agy usage --json` answers (agy 1.5.22, per T3 Code), with an
/// untouched bucket whose reset is the Unix epoch.
const USAGE_JSON: &str = r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[
  {"name":"Gemini","buckets":[
    {"id":"gemini-5h","name":"5 hours","window":"5h","remaining_fraction":0.75,"reset_time":"2030-01-01T05:00:00Z"},
    {"id":"gemini-weekly","name":"Week","window":"weekly","remaining_fraction":0.4,"reset_time":"2030-01-07T00:00:00Z"}]},
  {"name":"Claude/GPT","buckets":[
    {"id":"3p-5h","name":"5 hours","window":"5h","remaining_fraction":1.0,"reset_time":"1970-01-01T00:00:00Z"},
    {"id":"3p-weekly","name":"Week","window":"weekly","remaining_fraction":0.1,"reset_time":"2030-01-07T00:00:00Z"}]}]}}}"#;

struct Fake {
    found: bool,
    version: String,
    usage: Mutex<Result<RunOut, String>>,
    stamp: Mutex<Option<String>>,
    versions: AtomicUsize,
    usages: AtomicUsize,
    bin: PathBuf,
    /// The run itself changes the activity stamp (agy writes its log).
    touches: bool,
}

impl Fake {
    fn new(dir: &Path, version: &str, usage: Result<RunOut, String>) -> Arc<Fake> {
        let bin = dir.join("agy");
        fs::write(&bin, "stub").expect("bin");
        Arc::new(Fake {
            found: true,
            version: version.into(),
            usage: Mutex::new(usage),
            stamp: Mutex::new(Some("1:1/".into())),
            versions: AtomicUsize::new(0),
            usages: AtomicUsize::new(0),
            bin,
            touches: false,
        })
    }
    fn calls(&self) -> (usize, usize) {
        (self.versions.load(Ordering::SeqCst), self.usages.load(Ordering::SeqCst))
    }
}

impl AgyIo for Fake {
    fn locate(&self) -> Option<PathBuf> {
        self.found.then(|| self.bin.clone())
    }
    fn version(&self, _program: &Path) -> Result<RunOut, String> {
        self.versions.fetch_add(1, Ordering::SeqCst);
        Ok(RunOut { code: Some(0), stdout: format!("{}\n", self.version), stderr: String::new() })
    }
    fn usage(&self, _program: &Path) -> Result<RunOut, String> {
        let n = self.usages.fetch_add(1, Ordering::SeqCst);
        if self.touches {
            *self.stamp.lock().unwrap_or_else(|p| p.into_inner()) = Some(format!("touched-by-run-{n}"));
        }
        self.usage.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
    fn activity_stamp(&self) -> Option<String> {
        self.stamp.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

fn ok(stdout: &str) -> Result<RunOut, String> {
    Ok(RunOut { code: Some(0), stdout: stdout.into(), stderr: String::new() })
}

fn exit(code: i32, stderr: &str) -> Result<RunOut, String> {
    Ok(RunOut { code: Some(code), stdout: "SECRET-LOOKING OUTPUT".into(), stderr: stderr.into() })
}

struct Tmp(PathBuf);
impl Tmp {
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The probe lock (env lock first), air-gap off, probes not denied.
fn guard() -> (k2_core::test_env::SerialGuard, k2_core::test_env::EnvVar, Tmp) {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let g = super::super::tests::probe_lock();
    super::super::tests::set_airgap(false);
    let deny = k2_core::test_env::EnvVar::remove("K2_SUBSCRIPTION_PROBE");
    let dir = std::env::temp_dir().join(format!("k2-agy-probe-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::SeqCst)));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("tmp");
    (g, deny, Tmp(dir))
}

fn t(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).expect("time").with_timezone(&Utc)
}

const NOW: &str = "2029-12-31T12:00:00Z";

#[test]
fn limits_are_on_by_default_except_on_macos_and_tokens_off() {
    let mac = cfg!(target_os = "macos");
    let d = k2_core::app_settings::AppSettings::default();
    assert_eq!(d.usage_antigravity_limits, !mac, "Show Antigravity limits starts on (as T3 Code), off on macOS for now");
    assert_eq!(k2_core::app_settings::default_antigravity_limits(), !mac);
    assert!(!d.usage_antigravity_tokens, "Read Antigravity token history starts off everywhere");
    let parsed: k2_core::app_settings::AppSettings = serde_json::from_str("{}").expect("an old settings file");
    assert_eq!((parsed.usage_antigravity_limits, parsed.usage_antigravity_tokens), (!mac, false), "an old settings file gets the same defaults");
    // A stored choice wins over the default on every OS.
    let on: k2_core::app_settings::AppSettings = serde_json::from_str(r#"{"usageAntigravityLimits":true}"#).expect("stored on");
    let off: k2_core::app_settings::AppSettings = serde_json::from_str(r#"{"usageAntigravityLimits":false}"#).expect("stored off");
    assert!(on.usage_antigravity_limits && !off.usage_antigravity_limits);
}

#[test]
fn off_launches_nothing_and_serves_nothing() {
    let (_g, _e, dir) = guard();
    let io = Fake::new(dir.path(), "1.5.25", ok(USAGE_JSON));
    let path = dir.path().join("antigravity.json");
    assert_eq!(probe_if_due(io.as_ref(), &path, false, t(NOW)), Probed::Off);
    assert_eq!(io.calls(), (0, 0), "no agy launched while off");
    assert!(!path.exists(), "nothing written while off");
    // A reading from before the switch went off is not served either.
    assert!(matches!(probe_if_due(io.as_ref(), &path, true, t(NOW)), Probed::Wrote(_)));
    assert!(served_row(&path, true, t(NOW)).is_some());
    assert!(served_row(&path, false, t(NOW)).is_none(), "off: no row in the usage bar");
}

#[test]
fn air_gap_and_deny_launch_nothing() {
    let (_g, _e, dir) = guard();
    let io = Fake::new(dir.path(), "1.5.25", ok(USAGE_JSON));
    let path = dir.path().join("antigravity.json");
    super::super::tests::set_airgap(true);
    assert_eq!(probe_if_due(io.as_ref(), &path, true, t(NOW)), Probed::Off);
    super::super::tests::set_airgap(false);
    let _deny = k2_core::test_env::EnvVar::set("K2_SUBSCRIPTION_PROBE", "deny");
    assert_eq!(probe_if_due(io.as_ref(), &path, true, t(NOW)), Probed::Off);
    assert_eq!(io.calls(), (0, 0));
}

#[test]
#[allow(clippy::type_complexity)]
fn a_usage_answer_becomes_gemini_and_claude_gpt_windows() {
    let (_g, _e, dir) = guard();
    let io = Fake::new(dir.path(), "1.5.22", ok(USAGE_JSON));
    let path = dir.path().join("antigravity.json");
    let Probed::Wrote(row) = probe_if_due(io.as_ref(), &path, true, t(NOW)) else { panic!("probed") };
    assert_eq!(io.calls(), (1, 1));
    assert_eq!((row.harness.as_str(), row.status.as_str(), row.error.as_deref()), ("agy", "", None));
    let got: Vec<(&str, &str, &str, f64, &str, Option<i64>)> =
        row.windows.iter().map(|w| (w.id.as_str(), w.label.as_str(), w.kind.as_str(), w.used, w.resets_at.as_str(), w.window_secs)).collect();
    assert_eq!(
        got,
        vec![
            ("gemini-5h", "Gemini · 5-hour", "session", 0.25, "2030-01-01T05:00:00+00:00", Some(18_000)),
            ("gemini-weekly", "Gemini · Weekly", "weekly", 0.6, "2030-01-07T00:00:00+00:00", Some(604_800)),
            ("3p-5h", "Claude/GPT · 5-hour", "session", 0.0, "", Some(18_000)),
            ("3p-weekly", "Claude/GPT · Weekly", "weekly", 0.9, "2030-01-07T00:00:00+00:00", Some(604_800)),
        ],
        "used = 1 - remaining; the untouched bucket's epoch reset is dropped"
    );
    let served = served_row(&path, true, t(NOW)).expect("served");
    let v = served_json(&served, t(NOW));
    assert_eq!(
        v["chipGroups"],
        json!([{"group":"gemini","label":"Gemini","percent":60},{"group":"3p","label":"Claude/GPT","percent":90}]),
        "one top-bar number per group, the highest window each"
    );
    assert_eq!(v["maxPercent"], json!(90));
    assert_eq!(v["state"], json!("ok"));
}

#[test]
fn an_old_agy_says_update_and_never_runs_usage() {
    let (_g, _e, dir) = guard();
    let io = Fake::new(dir.path(), "1.5.21", ok(USAGE_JSON));
    let path = dir.path().join("antigravity.json");
    let Probed::Wrote(row) = probe_if_due(io.as_ref(), &path, true, t(NOW)) else { panic!("probed") };
    assert_eq!(row.status, STATUS_AGY_UPDATE);
    assert_eq!(STATUS_AGY_UPDATE, "Needs agy 1.5.22 or newer");
    assert_eq!(io.calls(), (1, 0), "an agy without `usage` is never asked for it");
    assert!(row.windows.is_empty());
    // A PATH agy whose version we couldn't read: its own refusal says so.
    let io = Fake::new(dir.path(), "unknown", exit(2, "error: unexpected argument \"usage\" found"));
    let path = dir.path().join("b.json");
    let Probed::Wrote(row) = probe_if_due(io.as_ref(), &path, true, t(NOW)) else { panic!("probed") };
    assert_eq!(row.status, STATUS_AGY_UPDATE);
}

#[test]
fn sign_in_failure_and_api_key_states() {
    let (_g, _e, dir) = guard();
    // agy 1.5.25's own words when signed out (seen on a test node).
    let io = Fake::new(dir.path(), "1.5.25", exit(1, "Error: Please sign in to view account usage. Launch the CLI without arguments to sign in."));
    let Probed::Wrote(row) = probe_if_due(io.as_ref(), &dir.path().join("a.json"), true, t(NOW)) else { panic!() };
    assert_eq!(row.status, STATUS_NOT_SIGNED_IN);
    // An API-key sign-in: success with no buckets → no limits.
    let io = Fake::new(dir.path(), "1.5.25", ok(r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[]}}}"#));
    let Probed::Wrote(row) = probe_if_due(io.as_ref(), &dir.path().join("b.json"), true, t(NOW)) else { panic!() };
    assert_eq!(row.status, STATUS_NOT_SUPPORTED);
}

#[test]
fn a_failed_check_keeps_the_last_numbers_and_names_only_the_exit_code() {
    let (_g, _e, dir) = guard();
    let io = Fake::new(dir.path(), "1.5.25", ok(USAGE_JSON));
    let path = dir.path().join("antigravity.json");
    probe_if_due(io.as_ref(), &path, true, t(NOW));
    *io.usage.lock().unwrap() = exit(3, "boom with details");
    let later = t(NOW) + chrono::Duration::minutes(16);
    *io.stamp.lock().unwrap() = Some("2:2/".into());
    let Probed::Wrote(row) = probe_if_due(io.as_ref(), &path, true, later) else { panic!("probed") };
    assert_eq!(row.windows.len(), 4, "the last good reading stays");
    assert_eq!(row.error.as_deref(), Some("agy usage exited 3"));
    let file = fs::read_to_string(&path).expect("cache");
    assert!(!file.contains("SECRET-LOOKING") && !file.contains("boom"), "agy's output is never kept");
    assert_eq!(served_json(&served_row(&path, true, later).expect("row"), later)["state"], json!("probe_failed"));
}

#[test]
fn at_most_every_15_minutes_and_skipped_when_nothing_changed() {
    let (_g, _e, dir) = guard();
    let io = Fake::new(dir.path(), "1.5.25", ok(USAGE_JSON));
    let path = dir.path().join("antigravity.json");
    let t0 = t(NOW);
    assert!(matches!(probe_if_due(io.as_ref(), &path, true, t0), Probed::Wrote(_)));
    assert_eq!(io.calls(), (1, 1));
    // Inside 15 minutes: never, even with new activity.
    *io.stamp.lock().unwrap() = Some("9:9/".into());
    assert_eq!(probe_if_due(io.as_ref(), &path, true, t0 + chrono::Duration::minutes(14)), Probed::NotDue);
    assert_eq!(io.calls(), (1, 1));
    // After 15 minutes with activity: runs (the version is not asked again).
    assert!(matches!(probe_if_due(io.as_ref(), &path, true, t0 + chrono::Duration::minutes(16)), Probed::Wrote(_)));
    assert_eq!(io.calls(), (1, 2));
    // After another 15 minutes with nothing changed: skipped.
    assert_eq!(probe_if_due(io.as_ref(), &path, true, t0 + chrono::Duration::minutes(40)), Probed::NotDue);
    assert_eq!(io.calls(), (1, 2), "nothing changed: agy is not launched");
    // A window's reset passed: runs again.
    let after_reset = t("2030-01-01T06:00:00Z");
    assert!(matches!(probe_if_due(io.as_ref(), &path, true, after_reset), Probed::Wrote(_)));
    assert_eq!(io.calls(), (1, 3));
}

#[test]
fn agys_own_writes_during_our_run_are_not_new_activity() {
    let (_g, _e, dir) = guard();
    let fake = Fake::new(dir.path(), "1.5.25", ok(USAGE_JSON));
    let io = Arc::new(Fake { touches: true, ..Arc::try_unwrap(fake).ok().expect("one owner") });
    let path = dir.path().join("antigravity.json");
    let t0 = t(NOW);
    assert!(matches!(probe_if_due(io.as_ref(), &path, true, t0), Probed::Wrote(_)));
    assert_eq!(
        probe_if_due(io.as_ref(), &path, true, t0 + chrono::Duration::minutes(16)),
        Probed::NotDue,
        "the stamp is taken after the run, so agy's own log write doesn't make the next check due"
    );
    assert_eq!(io.calls(), (1, 1));
}

#[test]
fn no_agy_installed_hides_the_row() {
    let (_g, _e, dir) = guard();
    let fake = Fake::new(dir.path(), "1.5.25", ok(USAGE_JSON));
    let io = Arc::new(Fake { found: false, ..Arc::try_unwrap(fake).ok().expect("one owner") });
    let path = dir.path().join("antigravity.json");
    let Probed::Wrote(row) = probe_if_due(io.as_ref(), &path, true, t(NOW)) else { panic!() };
    assert_eq!(row.status, STATUS_AGY_MISSING);
    assert!(served_row(&path, true, t(NOW)).is_none(), "agy not installed: nothing in the usage bar");
    assert_eq!(probe_if_due(io.as_ref(), &path, true, t(NOW)), Probed::NotDue);
}

#[test]
fn versions_parse() {
    assert_eq!(parse_version("agy version 1.5.22 (abc)"), Some((1, 5, 22)));
    assert_eq!(parse_version("Antigravity CLI v1.10.3\n"), Some((1, 10, 3)));
    assert_eq!(parse_version("no version"), None);
    assert!(parse_version("1.5.21").expect("v") < MIN_VERSION && parse_version("1.6.0").expect("v") >= MIN_VERSION);
}

#[test]
fn the_shape_we_do_not_know_is_an_error() {
    assert!(parse_usage("not json").is_err());
    assert!(parse_usage(r#"{"status":"ERROR"}"#).is_err());
    assert!(parse_usage(r#"{"status":"SUCCESS","command":{"name":"credits","data":{"groups":[]}}}"#).is_err());
}

// ── A stub agy on disk ──────────────────────────────────────────────

#[cfg(unix)]
fn stub(dir: &Path, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join("agy");
    fs::write(&p, format!("#!/bin/sh\n{body}\n")).expect("stub");
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).expect("chmod");
    p
}

#[cfg(unix)]
#[test]
fn the_stub_agy_runs_as_the_person_with_usage_json_and_auto_update_off() {
    let (_g, _e, dir) = guard();
    let log = dir.path().join("seen.txt");
    let json_file = dir.path().join("usage.json");
    fs::write(&json_file, USAGE_JSON).expect("json");
    let program = stub(
        dir.path(),
        &format!(
            "echo \"args=$* home=$HOME auto=$AGY_CLI_DISABLE_AUTO_UPDATE stdin=$(cat | wc -c | tr -d ' ')\" >> '{}'\nif [ \"$1\" = --version ]; then echo 'agy 1.5.25'; else cat '{}'; fi",
            log.display(),
            json_file.display()
        ),
    );
    let v = run(&program, &["--version"], Duration::from_secs(10)).expect("version");
    assert_eq!(parse_version(&v.stdout), Some((1, 5, 25)));
    let out = run(&program, &["usage", "--json"], Duration::from_secs(10)).expect("usage");
    assert_eq!(out.code, Some(0));
    assert_eq!(parse_usage(&out.stdout).expect("parsed").len(), 4);
    let seen = fs::read_to_string(&log).expect("log");
    let home = std::env::var("HOME").unwrap_or_default();
    assert!(seen.contains(&format!("args=usage --json home={home} auto=true stdin=0")), "{seen}");
}

#[cfg(unix)]
#[test]
fn a_hung_agy_is_killed_at_the_timeout() {
    let (_g, _e, dir) = guard();
    let program = stub(dir.path(), "sleep 30");
    let started = Instant::now();
    let err = run(&program, &["usage", "--json"], Duration::from_millis(300)).expect_err("timed out");
    assert!(err.contains("timed out"), "{err}");
    assert!(started.elapsed() < Duration::from_secs(10), "killed, not waited out");
}
