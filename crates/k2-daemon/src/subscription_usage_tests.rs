use super::*;

fn percent_left(used: f64) -> i64 {
    ((1.0 - used) * 100.0).round() as i64
}

/// Guards the module's probe state (`probe_hits`, the test IO and
/// air-gap slots), NOT the env. A test that also touches the env takes
/// the ONE shared env lock FIRST, then this (one lock order everywhere).
pub(crate) fn probe_lock() -> k2_core::test_env::SerialGuard {
    // Env lock first (`k2_core::test_env::serial`), then the probe lock.
    static LOCK: Mutex<()> = Mutex::new(());
    k2_core::test_env::serial(&LOCK)
}

struct ScriptIo {
    login: ClaudeLogin,
    body: Mutex<Result<String, String>>,
    gets: AtomicUsize,
    codex: Mutex<CodexOutcome>,
    grok: Mutex<GrokOutcome>,
}

impl UsageIo for ScriptIo {
    fn claude_login(&self) -> ClaudeLogin {
        self.login.clone()
    }
    fn claude_get(&self, _access_token: &str) -> Result<String, String> {
        self.gets.fetch_add(1, Ordering::SeqCst);
        self.body.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
    fn codex(&self) -> CodexOutcome {
        self.codex.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
    fn grok(&self) -> GrokOutcome {
        self.grok.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

pub(crate) struct PanicIo;

impl UsageIo for PanicIo {
    fn claude_login(&self) -> ClaudeLogin {
        panic!("claude login probe ran");
    }
    fn claude_get(&self, _access_token: &str) -> Result<String, String> {
        panic!("claude usage GET ran");
    }
    fn codex(&self) -> CodexOutcome {
        panic!("codex probe ran");
    }
    fn grok(&self) -> GrokOutcome {
        panic!("grok probe ran");
    }
}

struct MemCodex {
    lines: Vec<String>,
    account: Value,
    limits: Value,
}

impl CodexTransport for MemCodex {
    fn write_line(&mut self, line: &str) -> Result<(), String> {
        self.lines.push(line.to_string());
        Ok(())
    }
    fn read_matching(&mut self, id: i64, _timeout: Duration) -> Result<Value, String> {
        let last = self.lines.last().map(|s| s.as_str()).unwrap_or("");
        let sent: Value = serde_json::from_str(last).map_err(|e| e.to_string())?;
        let method = sent.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let result = match method {
            "initialize" => json!({}),
            "account/read" => self.account.clone(),
            "account/rateLimits/read" => self.limits.clone(),
            other => return Err(format!("unexpected method {other}")),
        };
        Ok(json!({"id": id, "result": result}))
    }
}

pub(crate) fn with_isolated(f: impl FnOnce()) {
    // Env lock (TempHome) first, then the module probe lock.
    let _home = crate::test_support::TempHome::new();
    let _probe = probe_lock();
    // Own wallet DB: the probe records readings on wallet tokens, and
    // another test's rows in the shared DB must not change this one.
    let _db = k2_core::db::scoped_for_test();
    probe_hits().store(0, Ordering::SeqCst);
    // These tests are the old path; keep them there after any default
    // flip (U19).
    let _single_record = crate::usage_store::pin(false);
    // Back-off and single-flight state are process-wide: start clean.
    backoffs().lock().unwrap_or_else(|p| p.into_inner()).clear();
    *flight_last().lock().unwrap_or_else(|p| p.into_inner()) = None;
    *test_io_slot().lock().unwrap_or_else(|p| p.into_inner()) = None;
    // Air-gap off unless a test says otherwise; immune to a parallel
    // test that sets K2_AIRGAP.
    set_airgap(false);
    let _deny = k2_core::test_env::EnvVar::set("K2_SUBSCRIPTION_PROBE", "deny");
    *test_vendor_timeout_slot().lock().unwrap_or_else(|p| p.into_inner()) = None;
    f();
    // A background refresh a test started must not outlive its home.
    assert!(wait_refresh_idle(Duration::from_secs(60)), "a background refresh is still running");
    *test_vendor_timeout_slot().lock().unwrap_or_else(|p| p.into_inner()) = None;
    *test_io_slot().lock().unwrap_or_else(|p| p.into_inner()) = None;
    *test_airgap_slot().lock().unwrap_or_else(|p| p.into_inner()) = None;
}

pub(super) fn install(io: Arc<dyn UsageIo>) {
    *test_io_slot().lock().unwrap_or_else(|p| p.into_inner()) = Some(io);
}

pub(crate) fn write_cache_for_tests(doc: &SubscriptionFile) {
    write_cache(doc).expect("seed the cache");
}

pub(crate) fn set_airgap(on: bool) {
    *test_airgap_slot().lock().unwrap_or_else(|p| p.into_inner()) = Some(on);
}

fn signed_in_script() -> Arc<ScriptIo> {
    Arc::new(ScriptIo {
        login: ClaudeLogin::Token {
            access_token: "LEAK-ACCESS".into(),
            expires_at: Some(future_expiry_secs()),
            plan: "Max 20x".into(),
        },
        body: Mutex::new(Ok(usage_body())),
        gets: AtomicUsize::new(0),
        codex: Mutex::new(CodexOutcome::NotSignedIn),
        grok: Mutex::new(GrokOutcome::NotSignedIn),
    })
}

fn assert_airgap_body(body: &str) {
    let v: Value = serde_json::from_str(body).expect("airgap body is JSON");
    assert_eq!(v["airgap"], json!(true), "{body}");
    assert_eq!(v["reason"], json!(STATUS_AIRGAP), "{body}");
    let rows = v["harnesses"].as_array().expect("harnesses array");
    let names: Vec<&str> = rows
        .iter()
        .map(|r| r["harness"].as_str().expect("harness name"))
        .collect();
    assert_eq!(names, vec![HARNESS_CLAUDE, HARNESS_CODEX, HARNESS_GROK]);
    for row in rows {
        assert_eq!(row["status"], json!(STATUS_AIRGAP), "{body}");
        assert_eq!(row["windows"], json!([]), "air-gap must not show a stale number: {body}");
    }
}

#[test]
fn airgap_background_tick_makes_no_http_call_and_spawns_no_cli() {
    with_isolated(|| {
        set_airgap(true);
        // PanicIo panics on any login read, GET, codex or grok spawn.
        install(Arc::new(PanicIo));
        assert!(!background_tick(), "air-gap tick must not probe");
        assert_eq!(probe_hits().load(Ordering::SeqCst), 0);
        assert!(!cache_path().exists(), "air-gap tick must not write the cache");
    });
}

#[test]
fn airgap_probe_and_write_refuses_before_any_io() {
    with_isolated(|| {
        set_airgap(true);
        let err = probe_and_write(Arc::new(PanicIo)).expect_err("air-gap must refuse");
        assert_eq!(err, k2_core::airgap::TEACHING);
        assert_eq!(probe_hits().load(Ordering::SeqCst), 0);
    });
}

#[test]
fn airgap_refresh_route_reports_airgap_and_does_not_probe() {
    with_isolated(|| {
        set_airgap(true);
        install(Arc::new(PanicIo));
        let response = handle_refresh();
        assert_eq!(response.status, "200 OK");
        assert_airgap_body(&response.body);
        assert_eq!(probe_hits().load(Ordering::SeqCst), 0);
        assert!(!cache_path().exists());
    });
}

#[test]
fn airgap_get_route_reports_airgap_not_the_stale_cache() {
    with_isolated(|| {
        let now = Utc::now();
        let doc = SubscriptionFile {
            harnesses: vec![harness(
                HARNESS_CLAUDE,
                vec![UsageWindow {
                    label: "Weekly".into(),
                    used: 0.42,
                    resets_at: future_reset(now),
                    ..Default::default()
                }],
                "",
                &now.to_rfc3339(),
            )],
        };
        write_cache(&doc).expect("seed");
        set_airgap(true);
        let response = crate::cli::dispatch(
            "/cli/usage/subscriptions",
            &std::collections::HashMap::new(),
        );
        assert_eq!(response.status, "200 OK");
        assert_airgap_body(&response.body);
        assert!(!response.body.contains("0.42"), "{}", response.body);
    });
}

#[test]
fn without_airgap_tick_and_refresh_still_probe() {
    with_isolated(|| {
        set_airgap(false);
        let io = signed_in_script();
        install(io.clone());
        assert!(background_tick(), "tick must probe without air-gap");
        assert_eq!(probe_hits().load(Ordering::SeqCst), 1);
        assert_eq!(io.gets.load(Ordering::SeqCst), 1);
        let written = read_cache_file().expect("cache written");
        assert_eq!(written.harnesses.len(), 3);

        let stale = (Utc::now() - chrono::Duration::seconds(16)).to_rfc3339();
        let mut doc = written;
        for h in &mut doc.harnesses {
            h.checked_at = stale.clone();
        }
        write_cache(&doc).expect("age cache");
        let response = handle_refresh();
        assert_eq!(response.status, "200 OK");
        assert_eq!(probe_hits().load(Ordering::SeqCst), 2);
        assert!(!response.body.contains("\"airgap\""), "{}", response.body);
        assert!(response.body.contains("Max 20x"), "{}", response.body);

        let get = handle_get();
        assert_eq!(get.status, "200 OK");
        assert!(!get.body.contains("\"airgap\""), "{}", get.body);
    });
}

#[test]
fn airgap_gate_reads_the_shared_helper() {
    let head = include_str!("subscription_usage.rs")
        .split("mod tests")
        .next()
        .expect("module head");
    assert!(head.contains("k2_core::airgap::enabled()"));
    assert!(!head.contains("var(\"K2_AIRGAP\")"), "use the airgap helper, not the env var");
}

fn token_login(expires_at: Option<i64>) -> ClaudeLogin {
    ClaudeLogin::Token {
        access_token: "LEAK-ACCESS".into(),
        expires_at,
        plan: "Max 20x".into(),
    }
}

/// A seconds-shaped expiry still in the future on the machine running the test.
pub(crate) fn future_expiry_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_secs() as i64
        + 3600
}

pub(crate) fn usage_body() -> String {
    r#"{"five_hour":{"utilization":10,"resets_at":"2026-09-26T20:00:00Z"},"seven_day":{"utilization":31,"resets_at":"2026-10-03T00:00:00Z"},"seven_day_oauth_apps":null,"limits":[{"kind":"weekly_scoped","percent":12,"resets_at":"2026-10-03T00:00:00Z","scope":{"model":{"display_name":"Opus","id":"claude-opus"}}}]}"#.into()
}

pub(crate) fn future_reset(now: DateTime<Utc>) -> String {
    (now + chrono::Duration::days(2)).to_rfc3339()
}

pub(crate) fn harness(name: &str, windows: Vec<UsageWindow>, status: &str, checked: &str) -> HarnessUsage {
    HarnessUsage {
        error: None,
        account_id: None,
        attempted_at: None,
        harness: name.into(),
        plan: "Max 20x".into(),
        windows,
        checked_at: checked.into(),
        status: status.into(),
        ..Default::default()
    }
}

fn wall(secs: i64) -> (SystemTime, DateTime<Utc>) {
    let now = DateTime::<Utc>::from_timestamp(secs, 0).expect("timestamp");
    let wall = UNIX_EPOCH + Duration::from_secs(secs as u64);
    (wall, now)
}

#[test]
fn claude_utilization_31_stores_used_0_31_and_69_percent_left() {
    let windows = parse_claude_usage(&usage_body()).expect("usage json");
    let weekly = windows
        .iter()
        .find(|w| w.label == "Weekly")
        .expect("weekly row");
    assert_eq!((weekly.used * 100.0).round() as i64, 31);
    assert_eq!(percent_left(weekly.used), 69);
    let session = windows
        .iter()
        .find(|w| w.label == "Session")
        .expect("session row");
    assert_eq!((session.used * 100.0).round() as i64, 10);
}

#[test]
fn model_scoped_limits_row_is_kept() {
    let windows = parse_claude_usage(&usage_body()).expect("usage json");
    let scoped = windows
        .iter()
        .find(|w| w.label == "Opus Weekly")
        .expect("model-scoped row");
    assert_eq!((scoped.used * 100.0).round() as i64, 12);
    assert!(windows.len() >= 3);
}

#[test]
fn plan_max_20x_label() {
    assert_eq!(plan_label("max_20x", "pro"), "Ultra");
    assert_eq!(plan_label("ultra", ""), "Ultra");
    assert_eq!(plan_label("", "ultra"), "Ultra");
    assert_eq!(plan_label("max_5x", "max"), "Max 5x");
    assert_eq!(plan_label("", "plus"), "Plus");
}

#[test]
fn written_file_has_no_access_token() {
    with_isolated(|| {
        let io = Arc::new(ScriptIo {
            login: token_login(Some(future_expiry_secs())),
            body: Mutex::new(Ok(usage_body())),
            gets: AtomicUsize::new(0),
            codex: Mutex::new(CodexOutcome::NotSignedIn),
            grok: Mutex::new(GrokOutcome::NotSignedIn),
        });
        let doc = probe_and_write(io.clone()).expect("write");
        assert_eq!(io.gets.load(Ordering::SeqCst), 1);
        let text = fs::read_to_string(cache_path()).expect("cache file");
        assert!(!text.contains("accessToken"), "{text}");
        assert!(!text.contains("refreshToken"), "{text}");
        assert!(!text.contains("Authorization"), "{text}");
        assert!(!text.contains("LEAK-ACCESS"), "{text}");
        assert!(!text.contains("LEAK-REFRESH"), "{text}");
        let weekly = doc
            .harnesses
            .iter()
            .find(|h| h.harness == HARNESS_CLAUDE)
            .expect("claude")
            .windows
            .iter()
            .find(|w| w.label == "Weekly")
            .expect("weekly");
        assert_eq!(percent_left(weekly.used), 69);
    });
}

fn wall_secs(wall: SystemTime) -> i64 {
    wall.duration_since(UNIX_EPOCH).expect("wall").as_secs() as i64
}

#[test]
fn expired_millisecond_token_does_not_get_and_keeps_open_window() {
    let (wall, now) = wall(1_700_000_000);
    let expires_ms = wall_secs(wall) * 1000 - 5_000;
    assert!(expires_ms > EXPIRY_UNIT_THRESHOLD);
    let reset = future_reset(now);
    let prev = harness(
        HARNESS_CLAUDE,
        vec![UsageWindow {
            label: "Weekly".into(),
            used: 0.31,
            resets_at: reset.clone(),
            ..Default::default()
        }],
        "",
        now.to_rfc3339().as_str(),
    );
    let mut gets = 0;
    let got = probe_claude(
        token_login(Some(expires_ms)),
        |_| {
            gets += 1;
            Err("must not GET".into())
        },
        Some(&prev),
        wall,
        now,
    );
    assert_eq!(gets, 0);
    assert_eq!(got.status, STATUS_SIGN_IN_EXPIRED);
    assert_eq!(got.windows.len(), 1);
    assert_eq!(got.windows[0].label, "Weekly");
    assert_eq!(percent_left(got.windows[0].used), 69);
    assert_eq!(got.windows[0].resets_at, reset);
}

#[test]
fn seconds_expires_at_in_the_future_may_get() {
    let (wall, now) = wall(1_700_000_000);
    let expires = wall_secs(wall) + 3600;
    assert!(expires < EXPIRY_UNIT_THRESHOLD);
    let mut gets = 0;
    let got = probe_claude(
        token_login(Some(expires)),
        |_| {
            gets += 1;
            Ok(usage_body())
        },
        None,
        wall,
        now,
    );
    assert_eq!(gets, 1);
    assert_eq!(got.status, "");
    let weekly = got
        .windows
        .iter()
        .find(|w| w.label == "Weekly")
        .expect("weekly");
    assert_eq!(percent_left(weekly.used), 69);
}

#[test]
fn millisecond_expires_at_in_the_future_may_get() {
    let (wall, now) = wall(1_700_000_000);
    let expires_ms = (wall_secs(wall) + 3600) * 1000;
    assert!(expires_ms > EXPIRY_UNIT_THRESHOLD);
    let mut gets = 0;
    let got = probe_claude(
        token_login(Some(expires_ms)),
        |_| {
            gets += 1;
            Ok(usage_body())
        },
        None,
        wall,
        now,
    );
    assert_eq!(gets, 1);
    assert_eq!(got.status, "");
}

#[test]
fn five_minute_buffer_still_gets_and_does_not_refresh() {
    let (wall, now) = wall(1_700_000_000);
    let expires = wall_secs(wall) + 60;
    let mut gets = 0;
    let got = probe_claude(
        token_login(Some(expires)),
        |_| {
            gets += 1;
            Ok(usage_body())
        },
        None,
        wall,
        now,
    );
    assert_eq!(gets, 1);
    assert_eq!(got.status, "");
    let head = include_str!("subscription_usage.rs")
        .split("mod tests")
        .next()
        .expect("module head");
    assert!(!head.contains("handle_refresh_now"));
}

#[test]
fn empty_access_token_is_not_signed_in_and_does_not_get() {
    let raw = r#"{"claudeAiOauth":{"accessToken":"","refreshToken":"LEAK-REFRESH","expiresAt":1999999999,"rateLimitTier":"max_20x"}}"#;
    let login = parse_claude_login(raw);
    assert!(matches!(login, ClaudeLogin::Missing));
    let (wall, now) = wall(1_700_000_000);
    let reset = future_reset(now);
    let prev = harness(
        HARNESS_CLAUDE,
        vec![UsageWindow {
            label: "Weekly".into(),
            used: 0.31,
            resets_at: reset,
            ..Default::default()
        }],
        "",
        &now.to_rfc3339(),
    );
    let mut gets = 0;
    let got = probe_claude(
        login,
        |_| {
            gets += 1;
            Err("must not GET".into())
        },
        Some(&prev),
        wall,
        now,
    );
    assert_eq!(gets, 0);
    assert_eq!(got.status, STATUS_NOT_SIGNED_IN);
    assert_eq!(got.windows.len(), 1);
    assert_eq!(got.windows[0].label, "Weekly");
}

#[test]
fn access_token_without_refresh_token_is_not_signed_in() {
    // It can't renew: Claude Code asks for /login when it expires.
    let raw = r#"{"claudeAiOauth":{"accessToken":"present","expiresAt":1999999999,"rateLimitTier":"max_20x"}}"#;
    assert!(matches!(parse_claude_login(raw), ClaudeLogin::Missing));
    let empty = r#"{"claudeAiOauth":{"accessToken":"present","refreshToken":"","expiresAt":1999999999}}"#;
    assert!(matches!(parse_claude_login(empty), ClaudeLogin::Missing));
}

#[test]
fn ended_claude_login_is_not_signed_in_and_does_not_get() {
    // Claude Code 2.1.319 after the time limit: block kept, tokens empty.
    let ended = r#"{"claudeAiOauth":{"accessToken":"","refreshToken":"","expiresAt":0,"loginEnded":"time_limit","subscriptionType":"max"},"mcpOAuth":{}}"#;
    assert!(matches!(parse_claude_login(ended), ClaudeLogin::Missing));
    // loginEnded with tokens still in it, and a past refreshTokenExpiresAt.
    let flagged = r#"{"claudeAiOauth":{"accessToken":"a","refreshToken":"r","expiresAt":4102444800000,"loginEnded":"revoked"}}"#;
    assert!(matches!(parse_claude_login(flagged), ClaudeLogin::Missing));
    let past = r#"{"claudeAiOauth":{"accessToken":"a","refreshToken":"r","expiresAt":4102444800000,"refreshTokenExpiresAt":1700000000000}}"#;
    assert!(matches!(parse_claude_login(past), ClaudeLogin::Missing));
    // A good file, with a future refreshTokenExpiresAt and unknown fields, stays signed in.
    let good = r#"{"claudeAiOauth":{"accessToken":"a","refreshToken":"r","expiresAt":4102444800000,"refreshTokenExpiresAt":4102444800000,"someNewField":1,"rateLimitTier":"max_20x"}}"#;
    assert!(matches!(parse_claude_login(good), ClaudeLogin::Token { .. }));
    let (wall, now) = wall(1_700_000_000);
    let mut gets = 0;
    let got = probe_claude(parse_claude_login(ended), |_| { gets += 1; Err("must not GET".into()) }, None, wall, now);
    assert_eq!(gets, 0);
    assert_eq!(got.status, STATUS_NOT_SIGNED_IN);
}

#[test]
fn keychain_fixture_beats_missing_file() {
    let raw = r#"{"claudeAiOauth":{"accessToken":"keychain-token","refreshToken":"r","expiresAt":1700000000000,"rateLimitTier":"max_20x","subscriptionType":"max"}}"#;
    let login = login_from_sources(Some(raw), &[None]);
    match login {
        ClaudeLogin::Token {
            plan, expires_at, ..
        } => {
            assert_eq!(plan, "Ultra");
            assert_eq!(expires_at, Some(1_700_000_000_000));
        }
        ClaudeLogin::Missing => panic!("keychain fixture must count as signed in"),
    }
}

#[test]
fn keychain_wins_over_file() {
    let keychain = r#"{"claudeAiOauth":{"accessToken":"from-keychain","refreshToken":"r","expiresAt":1700003600,"rateLimitTier":"max_20x"}}"#;
    let file = r#"{"claudeAiOauth":{"accessToken":"from-file","refreshToken":"r","expiresAt":1700003600,"subscriptionType":"pro"}}"#;
    let login = login_from_sources(Some(keychain), &[Some(file)]);
    match login {
        ClaudeLogin::Token {
            access_token, plan, ..
        } => {
            assert_eq!(access_token, "from-keychain");
            assert_eq!(plan, "Ultra");
        }
        ClaudeLogin::Missing => panic!("keychain login missing"),
    }
}

#[test]
fn claude_config_dir_is_not_the_only_file_path() {
    // Env lock first (the guard holds it; restores on drop), then the
    // module probe lock.
    let config_dir =
        k2_core::test_env::EnvVar::set("CLAUDE_CONFIG_DIR", "/tmp/k2-claude-config-dir");
    let _probe = probe_lock();
    let paths = credential_file_paths();
    drop(config_dir);
    assert_eq!(
        paths.first().map(|p| p.as_path()),
        Some(Path::new("/tmp/k2-claude-config-dir/.credentials.json"))
    );
    assert!(
        paths.len() >= 2,
        "home credentials file must stay in the list: {paths:?}"
    );
    assert!(paths.iter().any(|p| {
        p.ends_with(".claude/.credentials.json") || p.ends_with(".claude\\.credentials.json")
    }));
    let head = include_str!("subscription_usage.rs")
        .split("mod tests")
        .next()
        .expect("module head");
    let live = head.find("fn live_claude_login").expect("live login");
    let body = &head[live..];
    let keychain = body.find("read_keychain").expect("keychain reader");
    let files = body.find("credential_file_paths()").expect("file reader");
    assert!(keychain < files, "keychain must run before the file");
}

#[test]
fn codex_used_percent_18_and_10080_minutes_is_weekly() {
    let account = json!({
        "id": 2,
        "result": {
            "account": {"type": "chatgpt", "planType": "plus"},
            "requiresOpenaiAuth": true
        }
    });
    let limits = json!({
        "id": 3,
        "result": {
            "rateLimits": {
                "planType": "plus",
                "primary": {"usedPercent": 18, "windowDurationMins": 10080, "resetsAt": 1893456000},
                "secondary": {"usedPercent": 4, "windowDurationMins": 300, "resetsAt": 1893456000}
            }
        }
    });
    let parsed = parse_codex_results(&account, &limits).expect("codex parse");
    assert_eq!(parsed.plan, "plus");
    let weekly = parsed
        .windows
        .iter()
        .find(|w| w.label == "Weekly")
        .expect("weekly");
    assert_eq!((weekly.used * 100.0).round() as i64, 18);
    assert!((weekly.used - 0.18).abs() < 1e-9);
    let session = parsed.windows.iter().find(|w| w.label == "5h").expect("5h");
    assert_eq!((session.used * 100.0).round() as i64, 4);
}

/// A9: under a temp HOME the usage probes never resolve to a real
/// CLI; only a test shim (when a shim dir is set) may run.
#[test]
fn probes_resolve_through_the_spawn_guard() {
    crate::test_support::with_temp_home(|| {
        for name in ["codex", "grok"] {
            match guarded_program(name) {
                Err(msg) => assert!(msg.contains("refusing") || msg.contains("not found"), "{msg}"),
                Ok(p) => {
                    let shims = std::env::var_os(k2_core::terminal::agent_spawn_guard::SHIM_DIR_ENV)
                        .unwrap_or_else(|| panic!("{name} resolved to {p} with no shim dir under a temp HOME"));
                    assert!(
                        std::env::split_paths(&shims).any(|d| std::path::Path::new(&p).starts_with(&d)),
                        "{name} resolved outside the shim dirs: {p}"
                    );
                }
            }
        }
    });
}

#[test]
fn codex_argv_is_app_server_without_resume_or_session() {
    let cmd = codex_command("codex");
    assert_eq!(cmd.get_program().to_string_lossy(), "codex");
    let args: Vec<String> = cmd
        .get_args()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    assert_eq!(args, vec!["app-server".to_string()]);
    assert!(!args.iter().any(|a| a == "resume" || a.contains("session")));
}

#[test]
fn codex_exchange_does_not_resume_or_refresh_login() {
    let mut io = MemCodex {
        lines: Vec::new(),
        account: json!({
            "account": {"type": "chatgpt", "planType": "plus"},
            "requiresOpenaiAuth": true
        }),
        limits: json!({
            "rateLimits": {
                "planType": "plus",
                "primary": {"usedPercent": 18, "windowDurationMins": 10080, "resetsAt": 1893456000},
                "secondary": null
            }
        }),
    };
    let parsed = codex_exchange(&mut io).expect("exchange");
    let joined = io.lines.join("\n");
    assert!(joined.contains("\"method\":\"initialize\""));
    assert!(joined.contains("\"method\":\"initialized\""));
    assert!(joined.contains("\"method\":\"account/read\""));
    assert!(joined.contains("\"method\":\"account/rateLimits/read\""));
    assert!(joined.contains("\"refreshToken\":false"));
    assert!(!joined.contains("resume"));
    assert!(!joined.contains("sessionId"));
    assert!(!joined.contains("auth.json"));
    assert_eq!(parsed.windows[0].label, "Weekly");
    assert_eq!((parsed.windows[0].used * 100.0).round() as i64, 18);
}

#[test]
fn codex_missing_login_is_not_signed_in_not_zero_percent() {
    let account = json!({
        "id": 2,
        "result": {"account": null, "requiresOpenaiAuth": true}
    });
    let limits = json!({"id": 3, "result": {"rateLimits": null}});
    let err = parse_codex_results(&account, &limits).expect_err("no login");
    assert!(matches!(err, CodexFail::NotSignedIn));
    let now = Utc::now();
    let got = probe_codex(CodexOutcome::NotSignedIn, None, now);
    assert_eq!(got.status, STATUS_NOT_SIGNED_IN);
    assert!(got.windows.is_empty());
    assert!(got
        .windows
        .iter()
        .all(|w| w.used != 0.0 || w.label.is_empty()));
    let missing = map_spawn_err(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "no such file",
    ));
    assert!(matches!(missing, CodexFail::NotSignedIn));
    let harness = probe_codex(CodexOutcome::NotSignedIn, None, now);
    assert_eq!(harness.status, STATUS_NOT_SIGNED_IN);
    assert!(harness.windows.is_empty());
}

#[test]
fn unknown_harness_is_absent_and_probe_does_not_add_one() {
    with_isolated(|| {
        let now = Utc::now().to_rfc3339();
        let doc = SubscriptionFile {
            harnesses: vec![harness(
                "gemini",
                vec![UsageWindow {
                    label: "Weekly".into(),
                    used: 0.99,
                    resets_at: now.clone(),
                    ..Default::default()
                }],
                "",
                &now,
            )],
        };
        write_cache(&doc).expect("seed");
        let response = handle_get();
        assert_eq!(response.status, "200 OK");
        assert!(!response.body.contains("gemini"), "{}", response.body);
        let on_disk = fs::read_to_string(cache_path()).expect("disk");
        assert!(on_disk.contains("gemini"), "GET must not rewrite the file");
        let io = Arc::new(ScriptIo {
            login: token_login(Some(future_expiry_secs())),
            body: Mutex::new(Ok(usage_body())),
            gets: AtomicUsize::new(0),
            codex: Mutex::new(CodexOutcome::NotSignedIn),
            grok: Mutex::new(GrokOutcome::NotSignedIn),
        });
        let written = probe_and_write(io.clone()).expect("probe");
        assert_eq!(written.harnesses.len(), 3);
        assert!(written.harnesses.iter().all(|h| h.harness != "gemini"));
        let names: Vec<&str> = written
            .harnesses
            .iter()
            .map(|h| h.harness.as_str())
            .collect();
        assert_eq!(names, vec![HARNESS_CLAUDE, HARNESS_CODEX, HARNESS_GROK]);
    });
}

#[test]
fn get_is_not_404_and_writes_nothing() {
    with_isolated(|| {
        let response = crate::cli::dispatch(
            "/cli/usage/subscriptions",
            &std::collections::HashMap::new(),
        );
        assert_eq!(response.status, "200 OK");
        assert!(
            !response.body.contains("route not found"),
            "{}",
            response.body
        );
        assert!(response.body.contains("harnesses"), "{}", response.body);
        assert!(!cache_path().exists(), "GET must not create the cache");
    });
}

#[test]
fn get_on_refresh_path_is_405_and_post_refresh_exists() {
    let response = crate::cli::dispatch(
        "/cli/usage/subscriptions/refresh",
        &std::collections::HashMap::new(),
    );
    assert_eq!(response.status, "405 Method Not Allowed");
    assert!(response.body.contains("POST required"), "{}", response.body);

    let dispatcher = include_str!("routes/dispatcher.rs");
    // POST allowlist = the route policy table: only the refresh verb.
    assert!(crate::routes::route_policy::post_allowed(
        "/cli/usage/subscriptions/refresh"
    ));
    assert!(!crate::routes::route_policy::post_allowed("/cli/usage/subscriptions"));
    let arm = dispatcher
        .find("\"/cli/usage/subscriptions/refresh\" =>")
        .expect("refresh arm");
    let window = &dispatcher[arm..arm + 1600];
    assert!(window.contains("require_post"));
    assert!(window.contains("spawn_blocking"));
    assert!(window.contains("handle_refresh"));
    assert!(!window.contains("require_owner"));
}

#[test]
fn refresh_fresher_than_15_seconds_does_not_probe() {
    with_isolated(|| {
        install(Arc::new(PanicIo));
        let now = Utc::now().to_rfc3339();
        let doc = SubscriptionFile {
            harnesses: vec![
                harness(HARNESS_CLAUDE, Vec::new(), STATUS_NOT_SIGNED_IN, &now),
                harness(HARNESS_CODEX, Vec::new(), STATUS_NOT_SIGNED_IN, &now),
                harness(HARNESS_GROK, Vec::new(), STATUS_NOT_SIGNED_IN, &now),
            ],
        };
        write_cache(&doc).expect("seed");
        probe_hits().store(0, Ordering::SeqCst);
        let response = handle_refresh();
        assert_eq!(response.status, "200 OK");
        assert_eq!(probe_hits().load(Ordering::SeqCst), 0);
        assert!(response.body.contains(STATUS_NOT_SIGNED_IN));
    });
}

#[test]
fn refresh_older_than_15_seconds_probes() {
    with_isolated(|| {
        let stale = (Utc::now() - chrono::Duration::seconds(16)).to_rfc3339();
        let doc = SubscriptionFile {
            harnesses: vec![
                harness(HARNESS_CLAUDE, Vec::new(), STATUS_NOT_SIGNED_IN, &stale),
                harness(HARNESS_CODEX, Vec::new(), STATUS_NOT_SIGNED_IN, &stale),
                harness(HARNESS_GROK, Vec::new(), STATUS_NOT_SIGNED_IN, &stale),
            ],
        };
        write_cache(&doc).expect("seed");
        install(Arc::new(ScriptIo {
            login: ClaudeLogin::Token {
                access_token: "LEAK-ACCESS".into(),
                expires_at: Some(future_expiry_secs()),
                plan: "Max 20x".into(),
            },
            body: Mutex::new(Ok(usage_body())),
            gets: AtomicUsize::new(0),
            codex: Mutex::new(CodexOutcome::NotSignedIn),
            grok: Mutex::new(GrokOutcome::NotSignedIn),
        }));
        probe_hits().store(0, Ordering::SeqCst);
        let response = handle_refresh();
        assert_eq!(response.status, "200 OK");
        assert_eq!(probe_hits().load(Ordering::SeqCst), 1);
        assert!(response.body.contains("Max 20x"), "{}", response.body);
        assert!(!response.body.contains("LEAK-ACCESS"), "{}", response.body);
    });
}

#[test]
fn failed_probe_keeps_future_window_and_does_not_truncate_first() {
    with_isolated(|| {
        let reset = (Utc::now() + chrono::Duration::days(3)).to_rfc3339();
        let checked = (Utc::now() - chrono::Duration::seconds(30)).to_rfc3339();
        let doc = SubscriptionFile {
            harnesses: vec![harness(
                HARNESS_CLAUDE,
                vec![UsageWindow {
                    label: "keep-me-weekly".into(),
                    used: 0.31,
                    resets_at: reset,
                    ..Default::default()
                }],
                "",
                &checked,
            )],
        };
        write_cache(&doc).expect("seed");
        let before = fs::read(cache_path()).expect("seed bytes");
        assert!(!before.is_empty());
        let io = Arc::new(ScriptIo {
            login: token_login(Some(future_expiry_secs())),
            body: Mutex::new(Err("usage endpoint down".into())),
            gets: AtomicUsize::new(0),
            codex: Mutex::new(CodexOutcome::Failed),
            grok: Mutex::new(GrokOutcome::Failed),
        });
        let written = probe_and_write(io.clone()).expect("preserved write");
        assert_eq!(io.gets.load(Ordering::SeqCst), 1);
        let text = fs::read_to_string(cache_path()).expect("cache");
        assert!(text.contains("keep-me-weekly"), "{text}");
        assert!(!text.is_empty());
        let claude = written
            .harnesses
            .iter()
            .find(|h| h.harness == HARNESS_CLAUDE)
            .expect("claude");
        assert_eq!(claude.windows.len(), 1);
        assert_eq!(claude.windows[0].label, "keep-me-weekly");
        assert_eq!(percent_left(claude.windows[0].used), 69);
        // Field bug 2026-10-14: a failed check used to re-stamp the
        // old numbers as checked now.
        assert_eq!(claude.checked_at, checked, "a failed check keeps the old time");
        assert_eq!(claude.error.as_deref(), Some("usage endpoint down"));
        assert!(claude.attempted_at.is_some());
        let codex = written.harnesses.iter().find(|h| h.harness == HARNESS_CODEX).expect("codex");
        assert_eq!(codex.checked_at, "", "never read: no time");
        assert!(codex.error.is_some());
    });
}

/// Insert two Claude wallet tokens; `active` is the server default.
pub(crate) fn seed_wallet(active: &str, idle: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    for (i, id) in [active, idle].iter().enumerate() {
        conn.execute(
            "INSERT INTO llm_accounts (id, tool, label, kind, position, created_at, state) \
                 VALUES (?1, 'claude', ?1, 'subscription', ?2, 1, 'signed_in')",
            rusqlite::params![id, i as i64],
        )
        .expect("seed token");
    }
    conn.execute(
        "INSERT INTO llm_active (tool, account_id, switched_at) VALUES ('claude', ?1, 1)",
        rusqlite::params![active],
    )
    .expect("seed active");
}

fn wallet_usage(id: &str) -> (Option<String>, Option<i64>) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let e = k2_core::llm_accounts::get(&conn, id).expect("db").expect("token");
    (e.usage_json, e.usage_checked_at)
}

#[test]
fn readings_stay_with_the_token_they_belong_to() {
    with_isolated(|| {
        seed_wallet("acc_live", "acc_old");
        // The cache still holds the PREVIOUS default's numbers (the
        // switch happened since): they belong to acc_old.
        let now = Utc::now();
        let mut old = harness(
            HARNESS_CLAUDE,
            vec![UsageWindow { label: "old-account-weekly".into(), used: 0.95, resets_at: future_reset(now), ..Default::default() }],
            "",
            &(now - chrono::Duration::minutes(40)).to_rfc3339(),
        );
        old.account_id = Some("acc_old".into());
        write_cache(&SubscriptionFile { harnesses: vec![old] }).expect("seed");
        // The check for the new default fails (429): the old account's
        // numbers must not appear as the new default's.
        let failing = Arc::new(ScriptIo {
            login: token_login(Some(future_expiry_secs())),
            body: Mutex::new(Err("usage endpoint status 429".into())),
            gets: AtomicUsize::new(0),
            codex: Mutex::new(CodexOutcome::NotSignedIn),
            grok: Mutex::new(GrokOutcome::NotSignedIn),
        });
        let doc = probe_and_write(failing.clone()).expect("write");
        let claude = doc.harnesses.iter().find(|h| h.harness == HARNESS_CLAUDE).expect("claude");
        assert!(claude.windows.is_empty(), "another token's windows were shown: {claude:?}");
        assert_eq!(claude.checked_at, "", "never read for this token");
        assert_eq!(claude.error.as_deref(), Some("usage endpoint status 429"));
        assert_eq!(claude.account_id.as_deref(), Some("acc_live"));
        let (json_live, checked_live) = wallet_usage("acc_live");
        assert!(json_live.expect("failure recorded").contains("429"));
        assert_eq!(checked_live, None, "a failed check never stamps usage_checked_at");
        // A good reading lands on the live token only.
        let ok_io = signed_in_script();
        let doc = probe_and_write(ok_io.clone()).expect("write");
        let claude = doc.harnesses.iter().find(|h| h.harness == HARNESS_CLAUDE).expect("claude");
        assert!(claude.error.is_none());
        assert_eq!(claude.account_id.as_deref(), Some("acc_live"));
        let (json_live, checked_live) = wallet_usage("acc_live");
        let row: HarnessUsage = serde_json::from_str(&json_live.expect("reading")).expect("row");
        assert_eq!(row.windows, claude.windows);
        assert!(checked_live.is_some_and(|t| (Utc::now().timestamp() - t).abs() < 60));
        let (json_old, checked_old) = wallet_usage("acc_old");
        assert_eq!((json_old, checked_old), (None, None), "the idle token's row is untouched");
        // A later failure keeps THIS token's last good reading and time.
        *ok_io.body.lock().unwrap() = Err("usage endpoint status 500".into());
        let doc = probe_and_write(ok_io.clone()).expect("write");
        let claude = doc.harnesses.iter().find(|h| h.harness == HARNESS_CLAUDE).expect("claude");
        let still_open: Vec<UsageWindow> = row.windows.iter().filter(|w| window_still_open(w, Utc::now())).cloned().collect();
        assert_eq!(claude.windows, still_open, "this token's own windows (closed ones dropped)");
        assert_eq!(claude.error.as_deref(), Some("usage endpoint status 500"));
        assert_eq!(claude.checked_at, row.checked_at, "not re-stamped");
        assert_eq!(wallet_usage("acc_live").1, checked_live);
        assert!(!fs::read_to_string(cache_path()).unwrap().contains("LEAK-ACCESS"));
    });
}

#[test]
fn probe_now_checks_one_tool_and_keeps_the_others() {
    with_isolated(|| {
        let now = Utc::now();
        let stamp = (now - chrono::Duration::minutes(5)).to_rfc3339();
        let mut codex = harness(HARNESS_CODEX, Vec::new(), STATUS_NO_WINDOW, &stamp);
        codex.plan = "pro".into();
        write_cache(&SubscriptionFile { harnesses: vec![codex.clone()] }).expect("seed");
        let io = signed_in_script();
        install(io.clone());
        let doc = probe_now(Some(HARNESS_CLAUDE)).expect("probe");
        assert_eq!(io.gets.load(Ordering::SeqCst), 1);
        let names: Vec<&str> = doc.harnesses.iter().map(|h| h.harness.as_str()).collect();
        assert_eq!(names, vec![HARNESS_CLAUDE, HARNESS_CODEX], "grok had no row and was not probed");
        assert_eq!(doc.harnesses[1], codex, "codex kept as it was");
    });
}

#[cfg(unix)]
#[test]
fn unix_cache_file_is_0600_and_dir_is_0700() {
    use std::os::unix::fs::PermissionsExt;
    with_isolated(|| {
        let now = Utc::now().to_rfc3339();
        let doc = SubscriptionFile {
            harnesses: vec![harness(
                HARNESS_CLAUDE,
                Vec::new(),
                STATUS_NOT_SIGNED_IN,
                &now,
            )],
        };
        write_cache(&doc).expect("write");
        let file_mode = fs::metadata(cache_path())
            .expect("file meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(file_mode, 0o600);
        let dir_mode = fs::metadata(cache_path().parent().expect("usage dir"))
            .expect("dir meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
    });
}

#[test]
fn probe_interval_is_fifteen_minutes_and_not_the_heartbeat() {
    assert_eq!(PROBE_INTERVAL.as_secs(), 15 * 60);
    // The boot sequence lives in daemon_main.rs (main.rs is a shim).
    let main = include_str!("daemon_main.rs");
    let usage = main
        .find("subscription_usage::spawn()")
        .expect("usage loop");
    let heart = main
        .find("heartbeat_monitor::spawn()")
        .expect("heartbeat loop");
    assert_ne!(usage, heart);
    let line = main[..usage].lines().last().expect("spawn line");
    assert!(!line.contains("heartbeat"));
    let head = include_str!("subscription_usage.rs")
        .split("mod tests")
        .next()
        .expect("module head");
    let code: String = head
        .lines()
        .filter(|line| {
            let trimmed = line.trim_start();
            !trimmed.starts_with("//") && !trimmed.starts_with("//!")
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!code.contains("spawn_session"));
    assert!(!code.contains("v2_session_map"));
    assert!(!code.contains("auth.json"));
    assert!(!code.contains("compute_auth_state"));
    assert!(!code.contains("webview"));
    assert!(!code.contains("heartbeat_monitor"));
}

#[test]
fn utilization_under_one_is_a_small_percent_not_a_fraction() {
    // B5: right after a reset every window is under 1 %; 0.4 is 0.4 %,
    // never 40 %.
    let body = r#"{"five_hour":{"utilization":0,"resets_at":"2026-09-26T20:00:00Z"},"seven_day":{"utilization":0.6,"resets_at":"2026-10-03T00:00:00Z"}}"#;
    let windows = parse_claude_usage(body).expect("usage json");
    let weekly = windows.iter().find(|w| w.label == "Weekly").expect("weekly");
    assert!((weekly.used - 0.006).abs() < 1e-12, "{}", weekly.used);
    assert_ne!((weekly.used * 100.0).round() as i64, 60);
    assert_eq!(percent_left(weekly.used), 99);
    let session = windows.iter().find(|w| w.label == "Session").expect("session");
    assert_eq!(session.used, 0.0);
}

#[test]
fn weekly_is_seven_day_and_the_apps_allowance_is_its_own_row() {
    // B6: the oauth-apps bucket never stands in for the all-models week.
    let body = r#"{"five_hour":{"utilization":10,"resets_at":"2026-09-26T20:00:00Z"},"seven_day":{"utilization":31,"resets_at":"2026-10-03T00:00:00Z"},"seven_day_oauth_apps":{"utilization":0,"resets_at":"2026-10-03T00:00:00Z"}}"#;
    let windows = parse_claude_usage(body).expect("usage json");
    let weekly = windows.iter().find(|w| w.label == "Weekly").expect("weekly");
    assert_eq!((weekly.id.as_str(), (weekly.used * 100.0).round() as i64), ("seven_day", 31));
    assert!(windows.iter().all(|w| w.id != "seven_day_oauth_apps"), "a 0 % apps bucket is not shown");
    let used = r#"{"seven_day":{"utilization":31,"resets_at":"2026-10-03T00:00:00Z"},"seven_day_oauth_apps":{"utilization":12,"resets_at":"2026-10-03T00:00:00Z"}}"#;
    let windows = parse_claude_usage(used).expect("usage json");
    let apps = windows.iter().find(|w| w.id == "seven_day_oauth_apps").expect("apps row");
    assert_eq!(apps.label, "Weekly (apps)");
    assert_eq!((windows.iter().find(|w| w.label == "Weekly").expect("w").used * 100.0).round() as i64, 31);
}

#[test]
fn windows_carry_ids_kinds_and_lengths_for_the_pace_mark() {
    let windows = parse_claude_usage(&usage_body()).expect("usage json");
    let get = |id: &str| windows.iter().find(|w| w.id == id).cloned().expect(id);
    assert_eq!((get("five_hour").kind.as_str(), get("five_hour").window_secs), ("session", Some(5 * 3600)));
    assert_eq!((get("seven_day").kind.as_str(), get("seven_day").window_secs), ("weekly", Some(7 * 86_400)));
    let scoped = get("model:opus:weekly");
    assert_eq!((scoped.label.as_str(), scoped.window_secs), ("Opus Weekly", Some(7 * 86_400)));
    let codex = codex_windows(
        &json!({"primary": {"usedPercent": 18.0, "windowDurationMins": 300, "resetsAt": 1_800_000_000}, "secondary": {"usedPercent": 3.0, "windowDurationMins": 10080}}),
        None,
    )
    .1;
    assert_eq!((codex[0].id.as_str(), codex[0].kind.as_str(), codex[0].window_secs), ("primary", "session", Some(18_000)));
    assert_eq!((codex[1].label.as_str(), codex[1].kind.as_str()), ("Weekly", "weekly"));
    // The session-log shape (snake case, resets_in_seconds).
    let log = codex_windows(&json!({"primary": {"used_percent": 40.0, "window_minutes": 300, "resets_in_seconds": 600}}), Some(1_800_000_000_000)).1;
    assert!((log[0].used - 0.4).abs() < 1e-12);
    assert_eq!(log[0].resets_at, DateTime::<Utc>::from_timestamp(1_800_000_600, 0).expect("t").to_rfc3339());
    let grok = parse_grok_billing(&grok_value(GROK_FIXTURE)).expect("grok");
    assert_eq!((grok.windows[0].id.as_str(), grok.windows[0].window_secs), ("credit", Some(7 * 86_400)), "period start → end");
}

#[test]
fn served_rows_have_state_percent_pace_start_and_reset_flags() {
    let now = DateTime::parse_from_rfc3339("2026-10-16T12:00:00Z").expect("t").with_timezone(&Utc);
    let row = HarnessUsage {
        harness: "claude".into(),
        checked_at: "2026-10-16T11:58:00Z".into(),
        windows: vec![
            window("five_hour", "Session", "session", 0.315, "2026-10-16T14:00:00Z".into(), Some(18_000)),
            window("seven_day", "Weekly", "weekly", 0.97, "2026-10-16T11:00:00Z".into(), Some(604_800)),
        ],
        ..Default::default()
    };
    let r = decorate_row(row, now, "decorate-test-key");
    assert_eq!(r.state, "ok");
    assert_eq!(r.source, "probe");
    assert!((r.windows[0].used_percent - 31.5).abs() < 1e-9);
    assert_eq!(r.windows[0].window_start.as_deref(), Some("2026-10-16T09:00:00+00:00"));
    assert!(!r.windows[0].reset_passed);
    assert!(r.windows[1].reset_passed, "past resetsAt (B18)");
    let state = |status: &str, err: Option<&str>, wins: usize| {
        derive_state(&HarnessUsage {
            status: status.into(),
            error: err.map(str::to_string),
            windows: vec![UsageWindow::default(); wins],
            ..Default::default()
        })
    };
    assert_eq!(state(STATUS_SIGN_IN_EXPIRED, Some("x"), 1), "expired", "kept visible with a typed state (B22)");
    assert_eq!(state(STATUS_NOT_SIGNED_IN, None, 0), "not_signed_in");
    assert_eq!(state("", Some("usage endpoint status 500"), 1), "probe_failed");
    assert_eq!(state(STATUS_NOT_SUPPORTED, None, 0), "unsupported");
    assert_eq!(state(STATUS_AIRGAP, None, 0), "airgap");
    assert_eq!(state("", None, 0), "no_window");
}

#[test]
fn a_get_past_a_reset_marks_it_and_kicks_one_recheck() {
    with_isolated(|| {
        let past = (Utc::now() - chrono::Duration::minutes(5)).to_rfc3339();
        write_cache(&SubscriptionFile {
            harnesses: vec![harness(HARNESS_CLAUDE, vec![window("seven_day", "Weekly", "weekly", 0.97, past, Some(604_800))], "", &Utc::now().to_rfc3339())],
        })
        .expect("cache");
        let before = kicks().load(Ordering::SeqCst);
        let resp = handle_get();
        let v: Value = serde_json::from_str(&resp.body).expect("json");
        assert_eq!(v["harnesses"][0]["windows"][0]["resetPassed"], json!(true));
        assert_eq!(v["harnesses"][0]["state"], json!("ok"));
        assert_eq!(kicks().load(Ordering::SeqCst), before + 1, "the GET started a re-check");
        assert_eq!(probe_hits().load(Ordering::SeqCst), 0, "never inline");
    });
}

#[test]
fn concurrent_refreshes_share_one_probe() {
    struct SlowIo(AtomicUsize);
    impl UsageIo for SlowIo {
        fn claude_login(&self) -> ClaudeLogin {
            ClaudeLogin::Token { access_token: "T".into(), expires_at: Some(future_expiry_secs()), plan: String::new() }
        }
        fn claude_get(&self, _t: &str) -> Result<String, String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(300));
            Ok(usage_body())
        }
        fn codex(&self) -> CodexOutcome {
            CodexOutcome::NotSignedIn
        }
        fn grok(&self) -> GrokOutcome {
            GrokOutcome::NotSignedIn
        }
    }
    with_isolated(|| {
        let io = Arc::new(SlowIo(AtomicUsize::new(0)));
        install(io.clone());
        let threads: Vec<_> = (0..4).map(|_| std::thread::spawn(|| refresh_shared(None).map(|d| d.harnesses.len()))).collect();
        for t in threads {
            assert_eq!(t.join().expect("join").expect("refresh"), 3);
        }
        assert_eq!(io.0.load(Ordering::SeqCst), 1, "one GET for four callers (B19)");
        assert_eq!(probe_hits().load(Ordering::SeqCst), 1);
    });
}

#[test]
fn failures_back_off_and_a_429_retry_after_is_honoured() {
    let _probe = probe_lock();
    let now = Utc::now();
    let failed = |err: &str| HarnessUsage { error: Some(err.into()), ..Default::default() };
    let key = format!("backoff-test-{}", std::process::id());
    note_outcome(&key, &failed("usage endpoint status 500"), now);
    let (until, limited) = backing_off(&key, now).expect("backing off");
    assert_eq!((until - now).num_minutes(), 15);
    assert!(!limited);
    note_outcome(&key, &failed("usage endpoint status 500"), now);
    assert_eq!((backing_off(&key, now).expect("2nd").0 - now).num_minutes(), 30, "doubles");
    for _ in 0..10 {
        note_outcome(&key, &failed("x"), now);
    }
    assert_eq!((backing_off(&key, now).expect("cap").0 - now).num_minutes(), 120, "capped at 2 h");
    note_outcome(&key, &HarnessUsage::default(), now);
    assert!(backing_off(&key, now).is_none(), "a success clears it");
    note_outcome(&key, &failed("usage endpoint status 429 retry-after 7200"), now);
    let (until, limited) = backing_off(&key, now).expect("429");
    assert!(limited);
    assert_eq!((until - now).num_seconds(), 7200, "Retry-After wins when longer");
    assert_eq!(retry_after_secs("status 429 retry-after 90"), Some(90));
    assert_eq!(retry_after_secs("status 500"), None);
}

#[test]
fn background_skips_live_fresh_and_backed_off_logins_manual_waits_only_for_429() {
    let _probe = probe_lock();
    let now = Utc::now();
    let live = HarnessUsage { source: "live_statusline".into(), checked_at: (now - chrono::Duration::minutes(5)).to_rfc3339(), ..Default::default() };
    assert!(skip_reason(Some(&live), None, "skip-test-a", Mode::Background, now).is_some(), "a 5-minute-old live reading is not polled");
    assert!(skip_reason(Some(&live), None, "skip-test-a", Mode::Manual, now).is_none(), "a person's refresh still checks");
    let other = HarnessUsage { account_id: Some("acc_other".into()), ..live.clone() };
    assert!(skip_reason(Some(&other), Some("acc_me"), "skip-test-a", Mode::Background, now).is_none(), "never keep another token's row");
    let probed = HarnessUsage { source: "probe".into(), checked_at: now.to_rfc3339(), ..Default::default() };
    let key = format!("skip-test-{}", std::process::id());
    note_outcome(&key, &HarnessUsage { error: Some("status 500".into()), ..Default::default() }, now);
    assert!(skip_reason(Some(&probed), None, &key, Mode::Background, now).is_some());
    assert!(skip_reason(Some(&probed), None, &key, Mode::Manual, now).is_none());
    note_outcome(&key, &HarnessUsage { error: Some("status 429 retry-after 60".into()), ..Default::default() }, now);
    assert!(skip_reason(Some(&probed), None, &key, Mode::Manual, now).is_some(), "a 429 with Retry-After holds a person's refresh too");
    note_outcome(&key, &HarnessUsage::default(), now);
    note_outcome(&key, &HarnessUsage { error: Some("usage endpoint status 429".into()), ..Default::default() }, now);
    assert!(skip_reason(Some(&probed), None, &key, Mode::Manual, now).is_none(), "a bare 429 only slows the loop");
    note_outcome(&key, &HarnessUsage::default(), now);
    let past = (now - chrono::Duration::minutes(1)).to_rfc3339();
    let live_reset = HarnessUsage { windows: vec![window("five_hour", "Session", "session", 0.9, past, Some(18_000))], ..live.clone() };
    assert!(skip_reason(Some(&live_reset), None, "skip-test-b", Mode::Background, now).is_none(), "a reset window is re-checked even when live");
}

#[test]
fn a_probe_announces_itself_and_keeps_a_newer_live_row() {
    with_isolated(|| {
        let mut rx = crate::session_events::subscribe();
        let future = (Utc::now() + chrono::Duration::days(2)).to_rfc3339();
        let live_at = (Utc::now() + chrono::Duration::seconds(30)).to_rfc3339();
        install(signed_in_script());
        // A live row lands "after" the probe's start.
        write_cache(&SubscriptionFile {
            harnesses: vec![HarnessUsage {
                harness: HARNESS_CODEX.into(),
                windows: vec![window("primary", "5h", "session", 0.5, future, Some(18_000))],
                checked_at: live_at.clone(),
                source: "live_rollout".into(),
                ..Default::default()
            }],
        })
        .expect("cache");
        let doc = probe_now(None).expect("probe");
        let codex = doc.harnesses.iter().find(|h| h.harness == HARNESS_CODEX).expect("codex");
        assert_eq!((codex.source.as_str(), codex.checked_at.as_str()), ("live_rollout", live_at.as_str()), "the newer live row wins");
        let mut saw = false;
        while let Ok(ev) = rx.try_recv() {
            if matches!(ev, crate::session_events::SessionEvent::SubscriptionUsageChanged { ref source, .. } if source == "probe") {
                saw = true;
            }
        }
        assert!(saw, "subscription_usage_changed after the write (B20)");
    });
}

#[test]
fn a_missing_or_old_cache_is_stale_at_boot() {
    with_isolated(|| {
        assert!(cache_stale(Utc::now()), "missing");
        let fresh = Utc::now().to_rfc3339();
        write_cache(&SubscriptionFile {
            harnesses: PROBED_HARNESSES.iter().map(|n| harness(n, Vec::new(), "", &fresh)).collect(),
        })
        .expect("cache");
        assert!(!cache_stale(Utc::now()));
        assert!(cache_stale(Utc::now() + chrono::Duration::minutes(16)), "older than 15 minutes (B18)");
    });
}

const GROK_FIXTURE: &str = r#"{"jsonrpc":"2.0","id":1,"result":{"config":{"creditUsagePercent":22.0,"currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY","start":"2026-09-19T00:00:00Z","end":"2026-09-26T00:00:00Z"}},"subscription_tier":"SuperGrok"}}"#;

fn grok_value(raw: &str) -> Value {
    serde_json::from_str(raw).expect("grok json")
}

struct MemGrok {
    lines: Vec<String>,
    closed_after: Option<usize>,
    billing: Value,
}

impl GrokTransport for MemGrok {
    fn write_line(&mut self, line: &str) -> Result<(), String> {
        self.lines.push(line.to_string());
        Ok(())
    }
    fn close_stdin(&mut self) -> Result<(), String> {
        self.closed_after = Some(self.lines.len());
        Ok(())
    }
    fn read_matching(&mut self, id: i64, _timeout: Duration) -> Result<Value, String> {
        let last = self.lines.last().map(|s| s.as_str()).unwrap_or("");
        let sent: Value = serde_json::from_str(last).map_err(|e| e.to_string())?;
        let method = sent.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let result = match method {
            "initialize" => json!({}),
            "_x.ai/billing" => self.billing.clone(),
            other => return Err(format!("unexpected method {other}")),
        };
        Ok(json!({"id": id, "result": result}))
    }
}

#[test]
fn grok_fixture_stores_used_0_22_supergrok_and_period_end() {
    let parsed = parse_grok_billing(&grok_value(GROK_FIXTURE)).expect("fixture");
    assert_eq!(parsed.plan, "SuperGrok");
    assert_eq!(parsed.windows.len(), 1);
    assert_eq!(parsed.windows[0].label, "Weekly");
    assert!((parsed.windows[0].used - 0.22).abs() < 1e-9);
    assert_eq!(parsed.windows[0].resets_at, "2026-09-26T00:00:00Z");
    assert!(parsed.windows.iter().all(|w| w.label != "Grok Build"));
}

#[test]
fn grok_subscription_tier_camel_case_is_plan() {
    let raw = r#"{"jsonrpc":"2.0","id":1,"result":{"config":{"creditUsagePercent":22.0,"currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY","end":"2026-09-26T00:00:00Z"}},"subscriptionTier":"SuperGrok"}}"#;
    let parsed = parse_grok_billing(&grok_value(raw)).expect("camel tier");
    assert_eq!(parsed.plan, "SuperGrok");
    assert!((parsed.windows[0].used - 0.22).abs() < 1e-9);
}

#[test]
fn grok_credit_under_one_is_a_small_percent() {
    // B5: creditUsagePercent is a percent: 0.22 is 0.22 %, never 22 %.
    let raw = r#"{"jsonrpc":"2.0","id":1,"result":{"config":{"creditUsagePercent":0.22,"currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY","end":"2026-09-26T00:00:00Z"}},"subscription_tier":"SuperGrok"}}"#;
    let parsed = parse_grok_billing(&grok_value(raw)).expect("small percent");
    assert!((parsed.windows[0].used - 0.0022).abs() < 1e-12, "{}", parsed.windows[0].used);
}

#[test]
fn grok_build_window_when_product_usage_present() {
    let raw = r#"{"jsonrpc":"2.0","id":1,"result":{"config":{"creditUsagePercent":22.0,"currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY","end":"2026-09-26T00:00:00Z"},"productUsage":{"GrokBuild":{"usagePercent":4.0}}},"subscription_tier":"SuperGrok"}}"#;
    let parsed = parse_grok_billing(&grok_value(raw)).expect("build");
    assert_eq!(parsed.windows.len(), 2);
    assert_eq!(parsed.windows[0].label, "Weekly");
    let build = parsed
        .windows
        .iter()
        .find(|w| w.label == "Grok Build")
        .expect("grok build");
    assert!((build.used - 0.04).abs() < 1e-9);
    assert_eq!(build.resets_at, "2026-09-26T00:00:00Z");
}

/// Live `_x.ai/billing` result on grok 1.0.46 just after the weekly
/// reset. Protobuf JSON leaves out the zero `creditUsagePercent`.
const GROK_ZERO_AFTER_RESET: &str = r#"{"jsonrpc":"2.0","id":2,"result":{"config":{"currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY","start":"2026-10-02T22:47:50.098695+00:00","end":"2026-10-09T22:47:50.098695+00:00"},"onDemandCap":{"val":0},"onDemandUsed":{"val":0},"prepaidBalance":{"val":0},"isUnifiedBillingUser":true,"billingPeriodStart":"2026-10-02T22:47:50.098695+00:00","billingPeriodEnd":"2026-10-09T22:47:50.098695+00:00"},"subscription_tier":"SuperGrok Heavy"}}"#;

#[test]
fn grok_omitted_zero_with_period_is_weekly_window_at_0() {
    let parsed = parse_grok_billing(&grok_value(GROK_ZERO_AFTER_RESET)).expect("zero");
    assert_eq!(parsed.plan, "SuperGrok Heavy");
    assert_eq!(parsed.windows.len(), 1);
    assert_eq!(parsed.windows[0].label, "Weekly");
    assert_eq!(parsed.windows[0].used, 0.0);
    assert_eq!(
        parsed.windows[0].resets_at,
        "2026-10-09T22:47:50.098695+00:00"
    );
    let got = probe_grok(
        GrokOutcome::Ready {
            plan: parsed.plan,
            windows: parsed.windows,
        },
        None,
        Utc::now(),
    );
    assert_eq!(got.status, "");
    assert_eq!(got.windows.len(), 1);
}

#[test]
fn grok_empty_grok_build_is_build_window_at_0() {
    let raw = r#"{"jsonrpc":"2.0","id":1,"result":{"config":{"creditUsagePercent":22.0,"currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY","end":"2026-09-26T00:00:00Z"},"productUsage":{"GrokBuild":{}}},"subscription_tier":"SuperGrok"}}"#;
    let parsed = parse_grok_billing(&grok_value(raw)).expect("empty build");
    assert_eq!(parsed.windows.len(), 2);
    assert_eq!(parsed.windows[0].label, "Weekly");
    assert!((parsed.windows[0].used - 0.22).abs() < 1e-9);
    let build = parsed
        .windows
        .iter()
        .find(|w| w.label == "Grok Build")
        .expect("grok build");
    assert_eq!(build.used, 0.0);
    assert_eq!(build.resets_at, "2026-09-26T00:00:00Z");
}

#[test]
fn grok_missing_percent_and_period_is_no_usage_window() {
    let raw = r#"{"jsonrpc":"2.0","id":1,"result":{"config":{"productUsage":{"GrokBuild":{"usagePercent":4.0}}},"subscription_tier":"SuperGrok"}}"#;
    let parsed = parse_grok_billing(&grok_value(raw)).expect("no percent");
    assert!(parsed.windows.is_empty());
    assert_eq!(parsed.plan, "SuperGrok");
    let got = probe_grok(
        GrokOutcome::Ready {
            plan: parsed.plan,
            windows: parsed.windows,
        },
        None,
        Utc::now(),
    );
    assert_eq!(got.status, STATUS_NO_WINDOW);
    assert!(got.windows.is_empty());
}

#[test]
fn grok_auth_error_is_not_signed_in() {
    let raw = r#"{"jsonrpc":"2.0","id":1,"error":{"code":401,"message":"unauthorized"}}"#;
    let err = parse_grok_billing(&grok_value(raw)).expect_err("auth");
    assert!(matches!(err, GrokFail::NotSignedIn));
    let missing = map_grok_spawn_err(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "no such file",
    ));
    assert!(matches!(missing, GrokFail::NotSignedIn));
    let now = Utc::now();
    let got = probe_grok(GrokOutcome::NotSignedIn, None, now);
    assert_eq!(got.status, STATUS_NOT_SIGNED_IN);
    assert!(got.windows.is_empty());
    assert_eq!(got.harness, HARNESS_GROK);
}

#[test]
fn grok_not_signed_in_leaves_claude_and_codex_rows() {
    with_isolated(|| {
        let io = Arc::new(ScriptIo {
            login: token_login(Some(future_expiry_secs())),
            body: Mutex::new(Ok(usage_body())),
            gets: AtomicUsize::new(0),
            codex: Mutex::new(CodexOutcome::Ready {
                plan: "plus".into(),
                windows: vec![UsageWindow {
                    label: "Weekly".into(),
                    used: 0.18,
                    resets_at: "2026-10-03T00:00:00Z".into(),
                    ..Default::default()
                }],
            }),
            grok: Mutex::new(GrokOutcome::NotSignedIn),
        });
        let doc = probe_and_write(io.clone()).expect("probe");
        let claude = doc
            .harnesses
            .iter()
            .find(|h| h.harness == HARNESS_CLAUDE)
            .expect("claude");
        assert_eq!(claude.status, "");
        assert!(claude.windows.iter().any(|w| w.label == "Weekly"));
        let codex = doc
            .harnesses
            .iter()
            .find(|h| h.harness == HARNESS_CODEX)
            .expect("codex");
        assert_eq!(codex.plan, "plus");
        assert_eq!(codex.status, "");
        assert!((codex.windows[0].used - 0.18).abs() < 1e-9);
        let grok = doc
            .harnesses
            .iter()
            .find(|h| h.harness == HARNESS_GROK)
            .expect("grok");
        assert_eq!(grok.status, STATUS_NOT_SIGNED_IN);
        assert!(grok.windows.is_empty());
    });
}

#[test]
fn grok_argv_is_agent_stdio_without_reauth() {
    let cmd = grok_command("grok");
    assert_eq!(cmd.get_program().to_string_lossy(), "grok");
    let args: Vec<String> = cmd
        .get_args()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    assert_eq!(args, vec!["agent".to_string(), "stdio".to_string()]);
    assert!(!args.iter().any(|a| a == "--no-leader"));
    assert!(!args
        .iter()
        .any(|a| { a == "--reauth" || a.contains("auth.json") || a == "usage" }));
    let head = include_str!("subscription_usage.rs")
        .split("mod tests")
        .next()
        .expect("module head");
    assert!(head.contains("Its own session (bg_proc), so its own process group"));
    assert!(head.contains("killpg"));
    assert!(!head.contains("cli-chat-proxy.grok.com"));
}

#[test]
fn grok_exchange_initializes_then_billing_and_closes_stdin() {
    let fixture = grok_value(GROK_FIXTURE);
    let billing = fixture.get("result").cloned().expect("result");
    let mut io = MemGrok {
        lines: Vec::new(),
        closed_after: None,
        billing,
    };
    let parsed = grok_exchange(&mut io).expect("exchange");
    assert_eq!(parsed.plan, "SuperGrok");
    assert_eq!(parsed.windows.len(), 1);
    assert!((parsed.windows[0].used - 0.22).abs() < 1e-9);
    assert_eq!(parsed.windows[0].resets_at, "2026-09-26T00:00:00Z");
    let joined = io.lines.join("\n");
    assert!(joined.contains("\"method\":\"initialize\""));
    assert!(joined.contains("\"protocolVersion\":1"));
    assert!(joined.contains("\"method\":\"notifications/initialized\""));
    assert!(joined.contains("\"method\":\"_x.ai/billing\""));
    let init_at = joined.find("\"method\":\"initialize\"").expect("init");
    let ready_at = joined
        .find("\"method\":\"notifications/initialized\"")
        .expect("initialized");
    let bill_at = joined
        .find("\"method\":\"_x.ai/billing\"")
        .expect("billing");
    assert!(init_at < ready_at && ready_at < bill_at);
    assert_eq!(io.closed_after, Some(3));
    assert!(!joined.contains("\"method\":\"initialized\""));
    assert!(!joined.contains("--reauth"));
    assert!(!joined.contains("auth.json"));
    assert!(!joined.contains("cli-chat-proxy"));
}

// ── Chip parity: the same fixture the renderer test reads ──────────

const CHIP_PARITY: &str = include_str!("../../../src/shared/usage-chip-parity.json");

fn at(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).expect("fixture time").with_timezone(&Utc)
}

fn expected_of(v: &Value, harness: &str) -> Option<i64> {
    let e = v.get(harness).unwrap_or_else(|| panic!("fixture expected has no {harness}"));
    if e.is_null() {
        None
    } else {
        Some(e.as_i64().unwrap_or_else(|| panic!("fixture expected {harness} is not an integer: {e}")))
    }
}

/// The daemon serves exactly the fixture's `served` windows (usedPercent,
/// resetPassed, chip) and `maxPercent` for its cache rows, and the chip
/// at the later clock — the numbers the renderer test pins too.
#[test]
fn chip_parity_fixture_matches_the_renderer() {
    let fixture: Value = serde_json::from_str(CHIP_PARITY).expect("parity fixture is JSON");
    let cases = fixture["cases"].as_array().expect("cases");
    assert!(cases.len() >= 2, "the parity fixture lost its cases");
    for case in cases {
        let name = case["name"].as_str().expect("case name");
        let now = at(case["now"].as_str().expect("now"));
        let rows: Vec<HarnessUsage> = serde_json::from_value(case["rows"].clone()).expect("rows are cache rows");
        let served = case["served"].as_array().expect("served");
        assert_eq!(rows.len(), served.len(), "{name}");
        for (row, want) in rows.into_iter().zip(served) {
            let harness = row.harness.clone();
            let got = served_row_json(&decorate_row(row, now, &format!("chip-parity-{harness}")), now);
            assert_eq!(got["harness"], want["harness"], "{name}");
            assert_eq!(got["maxPercent"], want["maxPercent"], "{name} {harness} maxPercent");
            assert_eq!(
                got["maxPercent"].as_i64(),
                expected_of(&case["expected"], &harness),
                "{name} {harness}: served maxPercent vs expected"
            );
            let gw = got["windows"].as_array().expect("served windows");
            let ww = want["windows"].as_array().expect("fixture windows");
            assert_eq!(gw.len(), ww.len(), "{name} {harness} windows");
            for (g, w) in gw.iter().zip(ww) {
                for key in ["label", "used", "resetsAt", "usedPercent", "resetPassed", "chip"] {
                    assert_eq!(g[key], w[key], "{name} {harness} window {} field {key}", w["label"]);
                }
            }
        }
        // The same served doc at a later clock (before the next poll).
        let later = at(case["later"]["now"].as_str().expect("later.now"));
        let served_rows: Vec<HarnessUsage> = serde_json::from_value(case["served"].clone()).expect("served rows parse");
        for row in &served_rows {
            assert_eq!(
                chip_percent(row, later),
                expected_of(&case["later"]["expected"], &row.harness),
                "{name} {} at the later clock",
                row.harness
            );
        }
    }
}

#[test]
fn window_percent_counts_a_passed_reset_as_zero_and_never_rounds_twice_differently() {
    let now = at("2026-10-24T12:00:00Z");
    let w = |used: f64, resets: &str| UsageWindow { label: "Session".into(), used, resets_at: resets.into(), ..Default::default() };
    assert_eq!(window_percent(&w(0.41496, "2026-10-24T13:00:00Z"), now), 42, "41.5 served → 42, as the renderer rounds it");
    assert_eq!(window_percent(&w(0.004, ""), now), 0);
    assert_eq!(window_percent(&w(1.7, ""), now), 100);
    assert_eq!(window_percent(&w(-0.2, ""), now), 0);
    assert_eq!(window_percent(&w(0.97, "2026-10-24T12:00:00Z"), now), 0, "reset at exactly now counts 0");
    let mut flagged = w(0.97, "2026-10-24T13:00:00Z");
    flagged.reset_passed = true;
    assert_eq!(window_percent(&flagged, now), 0);
    // No reading → no number.
    let empty = HarnessUsage { harness: "claude".into(), status: STATUS_NO_WINDOW.into(), ..Default::default() };
    assert_eq!(chip_percent(&empty, now), None);
    let gemini = HarnessUsage { harness: "gemini".into(), windows: vec![w(0.5, "")], ..Default::default() };
    assert_eq!(chip_percent(&gemini, now), None, "only probed tools have a chip");
}
