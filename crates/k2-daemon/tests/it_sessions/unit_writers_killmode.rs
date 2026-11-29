//! k2-ptyd P87: every writer of the daemon's systemd unit sets
//! `KillMode=process`, so a restart, update or crash never kills k2-ptyd
//! and its agents with the unit's cgroup (with `control-group` the daemon
//! keeps sessions in-process: `ptyd: off (killmode_control-group)`). Pins
//! each writer, so a new one (or a reverted line) fails here.

use std::path::Path;

const WRITERS: &[&str] = &[
    "scripts/install-daemon.sh",
    "scripts/provision-k2-server.sh",
    "scripts/bootstrap-k2-dedicated.sh",
    "scripts/package-daemon-deb.sh",
    "packaging/arch/k2-daemon.service",
    "cli/k2",
];

#[test]
fn every_daemon_unit_writer_sets_killmode_process() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for w in WRITERS {
        let src = std::fs::read_to_string(root.join(w)).unwrap_or_else(|e| panic!("read {w}: {e}"));
        let modes: Vec<&str> = src.lines().filter_map(|l| l.trim().strip_prefix("KillMode=")).collect();
        assert_eq!(modes, vec!["process"], "{w}: the daemon unit must set exactly KillMode=process (P87), found {modes:?}");
        // The k2-ptyd and runtime-dir lines live side by side in each unit.
        assert!(src.contains("OOMPolicy=continue"), "{w}: OOMPolicy=continue missing");
    }
}

/// The daemon's own unit never runs it with no-new-privileges: every writer
/// leaves `NoNewPrivileges` unset or off, and sets none of the options
/// that turn it on for a unit with a `User=` (the vault socket tells a
/// fenced agent apart by it; a daemon with it relies on agent identity
/// alone). The root helper's hand-off drop-in, too.
#[test]
fn every_daemon_unit_writer_keeps_no_new_privileges_off() {
    const IMPLY: &[&str] = &[
        "SystemCallFilter",
        "SystemCallArchitectures",
        "SystemCallLog",
        "RestrictAddressFamilies",
        "MemoryDenyWriteExecute",
        "RestrictNamespaces",
        "ProtectKernelTunables",
        "ProtectKernelModules",
        "ProtectKernelLogs",
        "ProtectClock",
        "ProtectHostname",
        "LockPersonality",
        "RestrictRealtime",
        "RestrictSUIDSGID",
        "PrivateDevices",
        "DynamicUser",
    ];
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let check = |w: &str, src: &str| {
        for l in src.lines().map(str::trim) {
            let Some((k, v)) = l.split_once('=') else { continue };
            let v = v.trim().to_ascii_lowercase();
            let off = matches!(v.as_str(), "" | "false" | "no" | "0" | "off");
            if k == "NoNewPrivileges" {
                assert!(off, "{w}: the daemon unit must not set {l}");
            }
            if IMPLY.contains(&k) {
                assert!(off, "{w}: {l} turns no-new-privileges on for the daemon");
            }
        }
    };
    for w in WRITERS {
        let src = std::fs::read_to_string(root.join(w)).unwrap_or_else(|e| panic!("read {w}: {e}"));
        check(w, &src);
    }
    check("the hand-off drop-in", k2_root_proto::templates::handoff_dropin());
    // The dedicated-server bootstrap says so in so many words.
    let boot = std::fs::read_to_string(root.join("scripts/bootstrap-k2-dedicated.sh")).expect("bootstrap");
    assert!(boot.lines().any(|l| l.trim() == "NoNewPrivileges=false"), "bootstrap-k2-dedicated.sh keeps NoNewPrivileges=false");
}

/// Every daemon unit writer carries the ExecStop that waits for the main
/// process, exactly as the daemon checks for it before a hand-off
/// (`handoff::EXEC_STOP_WAIT_MAINPID`). Without it a hand-off successor
/// (not systemd's child) is SIGKILLed at stop/restart, so a stop would
/// leave k2-ptyd agents running; the daemon then refuses hand-offs and a
/// reload is a plain restart.
#[test]
fn every_daemon_unit_writer_waits_for_the_main_process_at_stop() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let want = k2_daemon::handoff::EXEC_STOP_WAIT_MAINPID;
    assert!(k2_daemon::handoff::exec_stop_waits_for_main(want));
    // The unquoted shell heredocs escape `$` (the file gets `$$MAINPID`).
    let want_escaped = want.replace('$', "\\$");
    for w in WRITERS {
        let src = std::fs::read_to_string(root.join(w)).unwrap_or_else(|e| panic!("read {w}: {e}"));
        let stops: Vec<&str> = src.lines().filter(|l| l.trim_start().starts_with("ExecStop=")).collect();
        assert_eq!(stops.len(), 1, "{w}: exactly one ExecStop in the daemon unit, found {stops:?}");
        assert!(stops[0] == want || stops[0] == want_escaped, "{w}: ExecStop differs from the daemon's:\n  {}\n  {want}", stops[0]);
    }
    // What `systemctl show -p ExecStop` prints for it.
    assert!(k2_daemon::handoff::exec_stop_waits_for_main(
        "{ path=/bin/sh ; argv[]=/bin/sh -c kill -TERM \"$MAINPID\" 2>/dev/null; while kill -0 \"$MAINPID\" 2>/dev/null; do sleep 0.2; done k2-wait-mainpid ; ignore_errors=no ; start_time=[n/a] ; stop_time=[n/a] ; pid=0 ; code=(null) ; status=0/0 }"
    ));
    assert!(!k2_daemon::handoff::exec_stop_waits_for_main(""), "no ExecStop");
}

/// The root helper's hand-off drop-in (`<unit>.d/k2-handoff.conf`, written
/// on install and on every helper upgrade / daemon boot) carries the same
/// ExecStop as the unit writers, after a reset, so a system unit converged
/// by the helper waits for a hand-off successor at stop too (0.46.6; before,
/// only `KillMode=process` came from the drop-in).
#[test]
fn the_handoff_dropin_waits_for_the_main_process_at_stop() {
    let d = k2_root_proto::templates::handoff_dropin();
    let stops: Vec<&str> = d.lines().filter(|l| l.starts_with("ExecStop=")).collect();
    assert_eq!(
        stops,
        vec!["ExecStop=", k2_daemon::handoff::EXEC_STOP_WAIT_MAINPID],
        "the drop-in must reset ExecStop, then carry exactly the daemon's line:\n{d}"
    );
    let service = d.lines().position(|l| l == "[Service]").expect("[Service]");
    let at = d.lines().position(|l| l == k2_daemon::handoff::EXEC_STOP_WAIT_MAINPID).expect("ExecStop line");
    assert!(at > service, "ExecStop must sit in [Service]:\n{d}");
}
