//! `compliance nft-input-policy` (protocol 21, `namespaces.compliance`;
//! build pack `build-k5-report-card-r0-v1` §4.12, T-ENC-17, T-ENC-19,
//! T-ENC-20) over the temp root and fakes of `tests.rs`. A fake `nft` is
//! either a closure or `/bin/sh` run through the real bounded runner; the
//! real `nft` never runs.

use std::rc::Rc;
use std::time::{Duration, Instant};

use k2_root_proto::compliance::{
    ERR_NFT_FAILED, ERR_NFT_MISSING, ERR_TIMEOUT, ERR_TRUNCATED, LEGACY_IPV4, LEGACY_IPV6, NFT, NFT_ARGS, NFT_MAX_BYTES,
    NFT_TIMEOUT_MS, STDERR_LINE, STDERR_LOG_LINE,
};
use k2_root_proto::verbs::{exit, Class, Verb};
use k2_root_proto::version::{COMPLIANCE_MIN_PROTOCOL, PROTOCOL};

use super::{box_root, ok, NoRead, T};
use crate::ctx::{CappedOut, Exec, RealExec};

const ARGV: &[&str] = &["compliance", "nft-input-policy"];

/// `nft -j list chains` on a box with an inet filter table (drop), an
/// iptables-nft `ip6 filter INPUT` (accept), K2's own output-only `k2app`
/// table and a set whose element is `canary`.
fn nft_json(canary: &str) -> String {
    serde_json::json!({"nftables": [
        {"metainfo": {"version": "1.0.9", "release_name": "Old Doc Yak #3", "json_schema_version": 1}},
        {"chain": {"family": "inet", "table": "filter", "name": "input", "handle": 1, "type": "filter", "hook": "input", "prio": 0, "policy": "drop"}},
        {"chain": {"family": "inet", "table": "filter", "name": "forward", "handle": 2, "type": "filter", "hook": "forward", "prio": 0, "policy": "drop"}},
        {"chain": {"family": "ip6", "table": "filter", "name": "INPUT", "handle": 1, "type": "filter", "hook": "input", "prio": 0, "policy": "accept"}},
        {"chain": {"family": "inet", "table": "k2app", "name": "output", "handle": 1, "type": "filter", "hook": "output", "prio": 0, "policy": "accept"}},
        {"set": {"family": "inet", "table": "filter", "name": "allow_v4", "type": "ipv4_addr", "elem": [canary]}},
    ]})
    .to_string()
}

fn answers(t: &T, out: CappedOut) {
    t.exec.0.borrow_mut().capped = Some(Rc::new(move |_: &str, _: &[String], _: usize, _: Duration| Ok::<CappedOut, std::io::Error>(out.clone())));
}

fn nft_ok(stdout: &str) -> CappedOut {
    CappedOut { status: Some(0), stdout: stdout.as_bytes().to_vec(), ..CappedOut::default() }
}

/// The fake `nft` is `/bin/sh -c <script>` through the REAL bounded
/// runner, with the cap the op asked for and `timeout` (the op's own
/// timeout is checked, then shortened so a test doesn't wait 5 s).
fn shell_nft(t: &T, script: &'static str, timeout: Duration) {
    t.exec.0.borrow_mut().capped = Some(Rc::new(move |prog: &str, args: &[String], cap: usize, asked: Duration| {
        assert_eq!(prog, NFT);
        assert_eq!(args, NFT_ARGS);
        assert_eq!(cap, NFT_MAX_BYTES);
        assert_eq!(asked, Duration::from_millis(NFT_TIMEOUT_MS));
        RealExec.run_capped("/bin/sh", &["-c".to_string(), script.to_string()], cap, timeout)
    }));
}

fn reply(o: &crate::Outcome) -> serde_json::Value {
    ok(o);
    serde_json::from_slice(&o.stdout).expect("one JSON object")
}

fn audit_lines(t: &T) -> Vec<String> {
    t.audit.0.borrow().clone()
}

fn nft_calls(t: &T) -> Vec<(String, Vec<String>)> {
    t.calls().into_iter().filter(|(p, _, _)| p == NFT).map(|(p, a, _)| (p, a)).collect()
}

// ── class, lock, argv (T-ENC-20) ─────────────────────────────────────

/// The op is daemon-class, never open; a call from a non-daemon process
/// running as the daemon's user (an agent through sudo) is refused 77
/// before stdin, before any lock and before `nft` runs.
#[test]
fn it_is_daemon_class_and_refuses_anyone_else() {
    let v = Verb::parse(ARGV).expect("in the catalog");
    assert_eq!(v, Verb::ComplianceNftInputPolicy);
    assert_eq!(v.class(), Class::Daemon);
    assert_ne!(v.class(), Class::Open);
    assert_eq!(v.namespace(), "compliance");
    assert_eq!(v.stdin_cap(), None, "no stdin");
    assert!(v.needs_root());

    let t = box_root();
    answers(&t, nft_ok(&nft_json("x")));
    t.as_agent();
    let o = crate::run(&t.ctx, ARGV, NoRead);
    assert_eq!(o.code, exit::NOT_DAEMON, "{}", o.stderr);
    assert_eq!(o.stderr, "caller_not_daemon");
    assert!(o.stdout.is_empty());
    assert!(nft_calls(&t).is_empty(), "nft never ran for an agent");
    let a = audit_lines(&t);
    assert_eq!(a.len(), 1, "{a:?}");
    assert!(a[0].contains("caller_not_daemon") && a[0].contains("compliance nft-input-policy"), "{}", a[0]);

    // The daemon itself is answered.
    t.as_daemon();
    ok(&crate::run(&t.ctx, ARGV, NoRead));
}

/// It never takes the global lock (any namespace's): with every lock held
/// it still answers at once, and it leaves no lock file of its own.
#[test]
fn it_never_takes_a_lock() {
    assert!(!Verb::ComplianceNftInputPolicy.takes_lock());
    let t = box_root();
    answers(&t, nft_ok(&nft_json("x")));
    let held: Vec<_> = ["compliance", "helper", "mail", "pg", "keep", "apps", "agents", "front", "creds", "sew", "daemon", "desktop"]
        .iter()
        .map(|ns| crate::take_lock(&t.ctx, ns).expect("lock"))
        .collect();
    let started = Instant::now();
    ok(&t.call(ARGV));
    assert!(started.elapsed() < Duration::from_millis(t.ctx.lock_timeout_ms), "never waited on a lock");
    drop(held);
    let t = box_root();
    answers(&t, nft_ok(&nft_json("x")));
    ok(&t.call(ARGV));
    assert!(!t.p("/run/k2-root-helper.compliance.lock").exists(), "no lock file");
}

/// The argv is exactly `/usr/sbin/nft -j list chains` (never `list
/// ruleset`), with the 64 KiB cap and the 5 s timeout; nothing from the
/// caller can reach it; extra tokens are refused before anything runs.
#[test]
fn the_argv_is_fixed() {
    let t = box_root();
    let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
    let s2 = Rc::clone(&seen);
    t.exec.0.borrow_mut().capped = Some(Rc::new(move |prog: &str, args: &[String], cap: usize, timeout: Duration| {
        s2.borrow_mut().push((prog.to_string(), args.to_vec(), cap, timeout));
        Ok::<CappedOut, std::io::Error>(nft_ok(&nft_json("x")))
    }));
    ok(&t.call(ARGV));
    let seen = seen.borrow().clone();
    assert_eq!(
        seen,
        vec![(
            "/usr/sbin/nft".to_string(),
            vec!["-j".to_string(), "list".to_string(), "chains".to_string()],
            65_536,
            Duration::from_secs(5)
        )]
    );
    assert_eq!(t.non_query_calls(), vec!["/usr/sbin/nft -j list chains".to_string()], "nothing else ran");

    for bad in [
        &["compliance", "nft-input-policy", "ruleset"][..],
        &["compliance", "nft-input-policy", "inet"],
        &["compliance", "nft-input-policy", "--json"],
        &["compliance", "nft", "list", "ruleset"],
    ] {
        let t = box_root();
        answers(&t, nft_ok(&nft_json("x")));
        let o = crate::run(&t.ctx, bad, NoRead);
        assert_eq!(o.code, exit::ARGV, "{bad:?}");
        assert!(nft_calls(&t).is_empty(), "{bad:?} ran nft");
    }
}

/// Source check: the op reads no path but the two fixed legacy files, and
/// never names `ruleset`; its only command is the fixed nft argv.
#[test]
fn the_only_files_read_are_the_two_legacy_files() {
    let src = include_str!("compliance.rs");
    let code: String = src.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
    assert!(!code.contains("ruleset"));
    assert_eq!(code.matches("ctx.p(").count(), 1, "one path read, in legacy()");
    assert_eq!(code.matches("legacy(ctx, ").count(), 2);
    assert!(code.contains("legacy(ctx, LEGACY_IPV4)") && code.contains("legacy(ctx, LEGACY_IPV6)"));
    assert_eq!(code.matches(".run_capped(").count(), 1);
    assert!(code.contains("run_capped(NFT, &args, NFT_MAX_BYTES"));
    assert!(!code.contains(".run(") && !code.contains("run_ok("), "no unbounded run");
    assert!(!code.contains("stdin"), "takes no stdin");
}

// ── the reply (R-8, T-ENC-18, T-ENC-19) ──────────────────────────────

/// The reply holds only family, table, chain, hook and policy of input
/// base chains, with the family (so ip6 accept next to inet drop shows),
/// plus the legacy table names; never a set element, never another hook.
#[test]
fn the_reply_is_input_chains_with_family_and_legacy_names() {
    let canary = "ghp_nftsetelement00000000000000000000000";
    let t = box_root();
    std::fs::create_dir_all(t.p("/proc/net")).unwrap();
    std::fs::write(t.p(LEGACY_IPV4), "filter\nnat\n").unwrap();
    answers(&t, nft_ok(&nft_json(canary)));
    let o = t.call(ARGV);
    let v = reply(&o);
    assert_eq!(
        v["chains"],
        serde_json::json!([
            {"family": "inet", "table": "filter", "chain": "input", "hook": "input", "policy": "drop"},
            {"family": "ip6", "table": "filter", "chain": "INPUT", "hook": "input", "policy": "accept"},
        ])
    );
    assert_eq!(v["legacy"], serde_json::json!({"ipv4": ["filter", "nat"], "ipv6": []}));
    assert!(v["bytes"].as_u64().unwrap() > 0);
    let all = format!("{}{}{:?}", String::from_utf8_lossy(&o.stdout), o.stderr, audit_lines(&t));
    assert!(!all.contains(canary), "a set element came back");
    assert!(!all.contains("forward") && !all.contains("k2app"), "only input chains");

    // Only the IPv6 legacy file lists filter.
    let t = box_root();
    std::fs::create_dir_all(t.p("/proc/net")).unwrap();
    std::fs::write(t.p(LEGACY_IPV6), "filter\n").unwrap();
    answers(&t, nft_ok(r#"{"nftables": [{"metainfo": {}}]}"#));
    let v = reply(&t.call(ARGV));
    assert_eq!(v["chains"], serde_json::json!([]));
    assert_eq!(v["legacy"], serde_json::json!({"ipv4": [], "ipv6": ["filter"]}));
}

/// One audit entry per call: op, caller, result and byte count; never the
/// output.
#[test]
fn each_call_writes_one_audit_entry_without_output() {
    let t = box_root();
    let body = nft_json("x");
    answers(&t, nft_ok(&body));
    ok(&t.call(ARGV));
    let a = audit_lines(&t);
    assert_eq!(a.len(), 1, "{a:?}");
    let e: serde_json::Value = serde_json::from_str(&a[0]).unwrap();
    assert_eq!(e["ns"], "compliance");
    assert_eq!(e["verb"], "compliance nft-input-policy");
    assert_eq!(e["class"], "daemon");
    assert_eq!(e["result"], "ok");
    assert_eq!(e["bytes"], body.len());
    assert_eq!(e["caller"]["isDaemon"], true);
    assert!(!a[0].contains("INPUT") && !a[0].contains("\"drop\"") && !a[0].contains("filter"), "{}", a[0]);

    // A failure is audited too (its code), still without output.
    let t = box_root();
    answers(&t, CappedOut { status: Some(1), ..CappedOut::default() });
    let o = t.call(ARGV);
    assert_eq!(o.code, exit::IO);
    let a = audit_lines(&t);
    assert_eq!(a.len(), 1, "{a:?}");
    assert!(a[0].contains("refused_or_failed"), "{}", a[0]);
}

#[test]
fn version_announces_the_compliance_namespace() {
    let t = box_root();
    let v: serde_json::Value = serde_json::from_slice(&t.call(&["helper", "version"]).stdout).unwrap();
    assert_eq!(v["protocol"], PROTOCOL);
    assert!(v["protocol"].as_u64().unwrap() >= u64::from(COMPLIANCE_MIN_PROTOCOL));
    assert_eq!(v["namespaces"]["compliance"], true, "{v}");
    assert_eq!(v["namespaces"]["agentscope"], true, "the earlier flags are still there");
    assert_eq!(v["namespaces"]["hostedclaim"], true, "protocol 20's flags are still there");
    assert_eq!(v["namespaces"]["agentnft"], true, "protocol 20's flags are still there");
}

/// The op is protocol 21, on top of 20 (the hosted-claim marker and the
/// agents table): this build answers 21 and its signed marker says 21; the
/// daemon never asks a helper below 21 (k2-core's client test).
#[test]
fn compliance_rides_protocol_21_never_20() {
    assert_eq!(COMPLIANCE_MIN_PROTOCOL, 21, "the report card's nft read is protocol 21");
    assert!(PROTOCOL >= 21, "21 or later (22 is 0.46.20's terminal devices)");
    assert!(COMPLIANCE_MIN_PROTOCOL > k2_root_proto::version::AGENTNFT_MIN_PROTOCOL);
    assert!(COMPLIANCE_MIN_PROTOCOL > k2_root_proto::version::HOSTED_CLAIM_MIN_PROTOCOL);
    assert!(crate::BUILD_MARKER.contains(&format!(" proto={PROTOCOL} ")), "{}", crate::BUILD_MARKER);
    let t = box_root();
    let v: serde_json::Value = serde_json::from_slice(&t.call(&["helper", "version"]).stdout).unwrap();
    assert_eq!(v["protocol"], PROTOCOL, "{v}");
}

// ── failures read as fixed errors (T-ENC-17) ─────────────────────────

#[test]
fn a_missing_or_failing_nft_is_a_fixed_error() {
    let t = box_root();
    let o = t.call(ARGV);
    assert_eq!((o.code, o.stderr.as_str()), (exit::STATE, ERR_NFT_MISSING));
    let t = box_root();
    answers(&t, CappedOut { status: Some(1), stdout: b"Error: boom".to_vec(), stderr_written: true, ..CappedOut::default() });
    let o = t.call(ARGV);
    assert_eq!((o.code, o.stderr.as_str()), (exit::IO, ERR_NFT_FAILED));
    let t = box_root();
    answers(&t, nft_ok("not json"));
    assert_eq!(t.call(ARGV).code, exit::IO);
}

/// Over 64 KiB of `nft` output: reading stops at the cap (it is not all
/// buffered first), `nft` is killed, and the op answers `truncated`.
#[test]
fn over_the_cap_is_truncated() {
    let t = box_root();
    // Endless output: a runner that buffered everything would never end.
    shell_nft(&t, "exec yes 0123456789abcdef", Duration::from_secs(5));
    let started = Instant::now();
    let o = t.call(ARGV);
    assert!(started.elapsed() < Duration::from_secs(4), "stopped at the cap, not at the timeout");
    assert_eq!((o.code, o.stderr.as_str()), (exit::IO, ERR_TRUNCATED));
    assert!(o.stdout.is_empty());
}

/// `nft` past the helper's timeout is killed by the helper and the op
/// answers `timed out`.
#[test]
fn a_slow_nft_is_killed_at_the_timeout() {
    let t = box_root();
    shell_nft(&t, "exec sleep 30", Duration::from_millis(300));
    let started = Instant::now();
    let o = t.call(ARGV);
    assert!(started.elapsed() < Duration::from_secs(5), "killed, not waited for");
    assert_eq!((o.code, o.stderr.as_str()), (exit::IO, ERR_TIMEOUT));
}

/// Over 1 MiB on stderr (with a canary): no hang, nothing from stderr in
/// the reply or the helper log, and exactly one fixed line saying it was
/// discarded. A quiet `nft` gets no such line.
#[test]
fn stderr_is_discarded_with_one_fixed_line() {
    let t = box_root();
    shell_nft(
        &t,
        "yes ghp_stderrcanary000000000000000000000000 | head -c 1300000 >&2; printf '%s' '{\"nftables\": [{\"chain\": {\"family\": \"inet\", \"table\": \"filter\", \"name\": \"input\", \"type\": \"filter\", \"hook\": \"input\", \"prio\": 0, \"policy\": \"drop\"}}]}'",
        Duration::from_secs(10),
    );
    let o = t.call(ARGV);
    let v = reply(&o);
    assert_eq!(v["chains"][0]["policy"], "drop");
    let a = audit_lines(&t);
    let all = format!("{}{}{a:?}", String::from_utf8_lossy(&o.stdout), o.stderr);
    assert!(!all.contains("stderrcanary"), "stderr bytes leaked");
    assert_eq!(a.iter().filter(|l| l.contains(STDERR_LINE)).count(), 1, "{a:?}");
    assert_eq!(a.iter().filter(|l| l.as_str() == STDERR_LOG_LINE).count(), 1);
    assert_eq!(a.len(), 2, "the fixed line and the call's entry: {a:?}");

    let t = box_root();
    shell_nft(&t, "printf '%s' '{\"nftables\": []}'", Duration::from_secs(10));
    ok(&t.call(ARGV));
    assert!(audit_lines(&t).iter().all(|l| !l.contains(STDERR_LINE)), "no line when nft wrote nothing");
}

// ── the real bounded runner ──────────────────────────────────────────

fn sh(script: &str, cap: usize, timeout: Duration) -> CappedOut {
    RealExec.run_capped("/bin/sh", &["-c".to_string(), script.to_string()], cap, timeout).expect("runs")
}

#[test]
fn the_runner_stops_reading_at_the_cap_and_kills() {
    let started = Instant::now();
    let o = sh("exec yes abcdefgh", 1024, Duration::from_secs(10));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(o.truncated);
    assert_eq!(o.stdout.len(), 1024);
    assert_eq!(o.status, None);
    assert!(!o.timed_out);

    // Exactly at the cap is not truncated.
    let o = sh("printf '%s' 0123456789", 10, Duration::from_secs(5));
    assert!(!o.truncated);
    assert_eq!(o.stdout, b"0123456789");
    assert_eq!(o.status, Some(0));
    let o = sh("printf '%s' 0123456789x", 10, Duration::from_secs(5));
    assert!(o.truncated);
}

#[test]
fn the_runner_kills_at_the_timeout() {
    let started = Instant::now();
    let o = sh("exec sleep 30", 1024, Duration::from_millis(200));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(o.timed_out);
    assert_eq!(o.status, None);
}

#[test]
fn the_runner_drains_stderr_and_keeps_none_of_it() {
    let o = sh("yes stderrbytes | head -c 2000000 >&2; printf ok", 1024, Duration::from_secs(10));
    assert_eq!(o.status, Some(0), "never blocked on a full stderr pipe");
    assert_eq!(o.stdout, b"ok");
    assert!(o.stderr_written);
    let o = sh("printf ok", 1024, Duration::from_secs(5));
    assert!(!o.stderr_written);
    let o = sh("exit 3", 1024, Duration::from_secs(5));
    assert_eq!(o.status, Some(3));
    assert!(RealExec.run_capped("nft", &[], 1024, Duration::from_secs(1)).is_err(), "absolute paths only");
}
