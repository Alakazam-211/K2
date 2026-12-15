//! OSC 7501 across a k2-ptyd self-upgrade (prd-osc7501-status-v3 §3.2):
//! the session's data stream drops at the exec and the IO loop reattaches
//! at its exact next byte. The reattach bumps the stream generation and
//! fences any backlog; with nothing lost the records stay, and a live
//! report after the upgrade counts.
//!
//! Needs k2-ptyd: `K2_PTYD_BIN`, else the test builds it (`cargo build -p
//! k2-ptyd --bins` into its own target dir). A failed build fails loudly.
//! Its own process (it upgrades the process-wide ptyd client), a temp
//! `HOME`; never touches the real `~/.k2` or a running daemon.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use k2_core::terminal::daemon_pty::{DaemonPtyConfig, DaemonPtySession};
use k2_core::terminal::osc_status::OscHintState;
use k2_core::terminal::ptyd::client;

fn wait_for<T>(what: &str, within: Duration, mut f: impl FnMut() -> Option<T>) -> T {
    let t = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(t.elapsed() < within, "timed out after {within:?} waiting for {what}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Ends this test's ptyd (and its sessions) and removes its temp home,
/// also when the test panics, so nothing lingers.
struct Cleanup(PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Some(owner) = client::global().current_owner() {
            let _ = owner.request(k2_ptyd::proto::Request::Shutdown { end_sessions: true });
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn on_screen(s: &DaemonPtySession, needle: &str) -> bool {
    s.visible_text_rows().iter().any(|r| r.contains(needle))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upgrade_reattach_keeps_records_bumps_the_generation_and_counts_later_reports() {
    let ptyd_bin = k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd");
    for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K2SO_")).collect::<Vec<_>>() {
        std::env::remove_var(k);
    }
    std::env::remove_var("INVOCATION_ID");
    let home = k2_core::test_env::short_tmp(format!("k2uo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let _cleanup = Cleanup(home.clone());
    let k2 = k2_core::paths::home_in_use(&home);
    std::fs::create_dir_all(&k2).unwrap();
    std::fs::create_dir_all(home.join("tmp")).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("K2_PTYD_BIN", &ptyd_bin);
    std::env::set_var("K2_PTYD", "1");
    // The first owner connection must not upgrade on its own; this test
    // upgrades explicitly.
    std::env::set_var("K2_PTYD_TEST_MIN_VERSION", "0.0.1");
    client::set_home_for_tests(&k2);
    k2_core::db::init_for_tests();

    let st = std::process::Command::new(&ptyd_bin)
        .arg("--launch")
        .env_clear()
        .env("K2_HOME", &k2)
        .env("HOME", &home)
        .env("PATH", "/usr/bin:/bin")
        .env("TMPDIR", home.join("tmp"))
        .env("K2_PTYD_TEST_VERSION", "0.0.1")
        .status()
        .expect("launch ptyd");
    assert!(st.success(), "launch: {st}");
    let ptyd = client::global();
    wait_for("ptyd lock", Duration::from_secs(10), || ptyd.ptyd_pid());

    let cfg = DaemonPtyConfig {
        program: Some("/bin/sh".into()),
        args: vec![
            "-c".into(),
            "printf '\\033]7501;state=done:id=before\\007one'; read a; printf '\\033]7501;state=working:id=after\\007two'; sleep 60".into(),
        ],
        cwd: Some(home.clone()),
        survive: true,
        ..DaemonPtyConfig::default()
    };
    let s: Arc<DaemonPtySession> = DaemonPtySession::spawn(cfg).expect("spawn");
    assert_eq!(s.backend_name(), "ptyd");
    let owner = ptyd.current_owner().expect("owner");
    assert_eq!(owner.version(), "0.0.1", "connected to the prelaunched ptyd");
    let gen_owner = owner.generation();
    wait_for("the report before the upgrade", Duration::from_secs(10), || {
        (s.osc_status().summary().hint.map(|h| h.state) == Some(OscHintState::Done)).then_some(())
    });
    let gen0 = s.osc_status().summary().gen;

    let exe = client::run_location(&k2).expect("run location");
    assert!(Path::new(&exe).is_absolute());
    ptyd.upgrade_now(&exe).expect("upgrade");
    assert_eq!(owner.generation(), gen_owner + 1, "the owner reconnected in place");

    // The IO loop reattached: a new stream generation, nothing lost, so
    // the record from before the upgrade is still there.
    wait_for("the reattach's new generation", Duration::from_secs(10), || (s.osc_status().summary().gen > gen0).then_some(()));
    assert_eq!(s.osc_status().records(), 1, "nothing was lost: the record stays");
    assert_eq!(s.osc_status().summary().hint.map(|h| h.state), Some(OscHintState::Done));
    assert!(s.is_child_alive());

    // A live report after the upgrade counts.
    s.write(b"1\n".to_vec());
    wait_for("the screen after the upgrade", Duration::from_secs(10), || on_screen(&s, "two").then_some(()));
    wait_for("the live report after the upgrade", Duration::from_secs(10), || {
        (s.osc_status().summary().hint.map(|h| h.state) == Some(OscHintState::Working)).then_some(())
    });
    assert_eq!(s.osc_status().records(), 2);

    s.kill();
    assert_eq!(owner.request(k2_ptyd::proto::Request::Shutdown { end_sessions: true }).expect("shutdown"), k2_ptyd::proto::Reply::Ok);
}
