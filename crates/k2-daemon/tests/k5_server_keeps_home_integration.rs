//! Brand k5 on a server keeps K2's home (Rosson's go, 12-06: upgrading a
//! server from K2 to K5 changes nothing). A real brand-k5 daemon in a
//! scratch HOME holding a real `~/.k2` (no home override, so the home rule
//! runs as on a box), with the machine's facts played through the debug
//! builds' `K2_TEST_SERVER_ROOT` (`k5_bridge::server_home`):
//!
//! - a server (no desktop app, no display, no display manager): the daemon
//!   boots and answers on `~/.k2`, its vault opens there, K2's file is
//!   untouched, nothing is made at `~/.k5`, and the decision is recorded in
//!   K5's journal folder; a restart keeps it (even where the facts now say
//!   desktop) and boots on the same vault;
//! - a desktop (K5's desktop entry installed, or a display in the daemon's
//!   environment): the daemon holds as before, exit 77, records nothing
//!   and writes nothing under the user home.
//!
//! `HOME` here is not the user record's home: the move gate reads the
//! record's, so this also proves a kept home is never moved whichever home
//! the gate reads (`daemon_main::k5_move_names`).
#![cfg(all(unix, k2_bridge_receive))]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Daemon {
    child: Child,
    log: PathBuf,
}

impl Daemon {
    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Scratch {
    dir: PathBuf,
    home: PathBuf,
    _rt: k2_core::test_env::DaemonRuntime,
}

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let dir = k2_core::test_env::short_tmp(format!("k5sk-{tag}-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
        let home = dir.join("h");
        std::fs::create_dir_all(home.join(".k2")).expect("K2's home");
        std::fs::write(home.join(".k2").join("k2-was-here.txt"), b"K2 0.46.20's file").expect("K2's file");
        let rt = k2_core::test_env::DaemonRuntime::new(&dir.join("rt"));
        Scratch { dir, home, _rt: rt }
    }

    /// A machine root for the facts: `files` made under it.
    fn root(&self, name: &str, files: &[&str]) -> PathBuf {
        let r = self.dir.join(name);
        std::fs::create_dir_all(&r).unwrap();
        for f in files {
            let p = r.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        }
        r
    }

    fn start(&self, root: &Path, extra: &[(&str, &str)], n: usize) -> Daemon {
        let shim = self.dir.join("shim");
        std::fs::create_dir_all(&shim).unwrap();
        let log = self.dir.join(format!("daemon-{n}.log"));
        let child = Command::new(env!("CARGO_BIN_EXE_k2-daemon"))
            .env_clear()
            .env("PATH", std::env::var("PATH").expect("PATH"))
            .env("HOME", &self.home)
            .envs(self._rt.envs())
            .env("K2_TEST_AGENT_SHIM_DIR", &shim)
            .env("K2_HEARTBEAT_NO_SELF_HEAL", "1")
            .env("K2SO_WATCHDOG_DISABLED", "1")
            .env("K2_TEST_SERVER_ROOT", root)
            .envs(extra.iter().copied())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .expect("spawn k2-daemon");
        Daemon { child, log }
    }

    fn keep_file(&self) -> PathBuf {
        k2_core::k5_bridge::home_choice::keep_path(&self.home).expect("a journal folder")
    }

    /// Every path under the user home with its bytes (files) or link
    /// target, sorted: what a held start must leave as it was. The boot's
    /// move lock file beside the homes (`home_move::MOVE_LOCK_NAME`, which
    /// every start that becomes the daemon takes before it reads the home)
    /// is left out.
    fn tree(&self) -> Vec<(String, Vec<u8>)> {
        fn walk(d: &Path, root: &Path, out: &mut Vec<(String, Vec<u8>)>) {
            let Ok(rd) = std::fs::read_dir(d) else { return };
            for e in rd {
                let p = e.unwrap().path();
                let rel = p.strip_prefix(root).unwrap().display().to_string();
                let m = std::fs::symlink_metadata(&p).unwrap();
                if m.file_type().is_symlink() {
                    out.push((rel, std::fs::read_link(&p).unwrap().into_os_string().into_encoded_bytes()));
                } else if m.is_dir() {
                    out.push((rel, Vec::new()));
                    walk(&p, root, out);
                } else {
                    out.push((rel, std::fs::read(&p).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.home, &self.home, &mut out);
        out.retain(|(rel, _)| rel != k2_core::home_move::MOVE_LOCK_NAME);
        out.sort();
        out
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// Only the server test (Linux) asks the daemon over HTTP.
#[cfg(target_os = "linux")]
fn curl_json(url: &str) -> serde_json::Value {
    let out = Command::new("curl").env_clear().env("PATH", std::env::var("PATH").expect("PATH")).args(["-sS", "--max-time", "20", url]).output().expect("run curl");
    serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null)
}

/// Wait until the daemon answers on `~/.k2` with its vault open; its vault
/// id.
#[cfg(target_os = "linux")]
fn up_on_k2(s: &Scratch, d: &mut Daemon) -> String {
    let k2 = s.home.join(".k2");
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        if let Some(st) = d.child.try_wait().expect("try_wait") {
            panic!("the daemon exited ({st}) instead of booting on ~/.k2:\n{}", d.log());
        }
        if k2.join("heartbeat.port").exists() && k2.join("heartbeat.token").exists() {
            let port = std::fs::read_to_string(k2.join("heartbeat.port")).unwrap();
            let token = std::fs::read_to_string(k2.join("heartbeat.token")).unwrap();
            let st = curl_json(&format!("http://127.0.0.1:{}/cli/vault/status?token={}", port.trim(), token.trim()));
            if st["open"] == true {
                return st["vaultId"].as_str().unwrap_or_else(|| panic!("no vaultId: {st}")).to_string();
            }
        }
        assert!(Instant::now() < deadline, "the daemon never answered on ~/.k2 with its vault open:\n{}", d.log());
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The daemon stops for good (77) before it writes anything.
fn holds(d: &mut Daemon) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(st) = d.child.try_wait().expect("try_wait") {
            assert_eq!(st.code(), Some(77), "the daemon must hold with 77:\n{}", d.log());
            return;
        }
        assert!(Instant::now() < deadline, "the daemon didn't hold (still running):\n{}", d.log());
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_server_boots_on_k2s_home_in_place_and_keeps_the_decision() {
    let s = Scratch::new("srv");
    let server = s.root("server-root", &[]);
    assert!(!s.keep_file().exists());
    let mut d = s.start(&server, &[], 1);
    let vault = up_on_k2(&s, &mut d);
    assert!(d.log().contains("K5 keeps K2's home"), "the decision's log line:\n{}", d.log());
    assert!(std::fs::symlink_metadata(s.home.join(".k5")).is_err(), "something was made at ~/.k5:\n{}", d.log());
    assert!(std::fs::symlink_metadata(s.home.join(".k2")).unwrap().is_dir(), "~/.k2 is still the real folder (no move, no link)");
    assert_eq!(std::fs::read(s.home.join(".k2/k2-was-here.txt")).unwrap(), b"K2 0.46.20's file");
    assert!(s.home.join(".k2/vault").is_dir(), "the vault is in ~/.k2");
    assert!(std::fs::symlink_metadata(s.keep_file()).unwrap().is_file(), "the decision is recorded");
    assert_eq!(k2_core::k5_bridge::home_choice::decide(&s.home), k2_core::k5_bridge::home_choice::HomeChoice::Kept);
    drop(d);

    // A restart keeps it, even where the facts now say desktop.
    let desktop = s.root("desktop-root", &["usr/share/applications/dev.k5.app.desktop"]);
    let mut d = s.start(&desktop, &[], 2);
    assert_eq!(up_on_k2(&s, &mut d), vault, "the same vault in ~/.k2 after the restart");
    assert!(!d.log().contains("not a server"), "a kept home asks nothing again:\n{}", d.log());
    assert!(std::fs::symlink_metadata(s.home.join(".k5")).is_err(), "something was made at ~/.k5 after the restart");
    assert!(std::fs::symlink_metadata(s.home.join(".k2")).unwrap().is_dir());
    assert_eq!(std::fs::read(s.home.join(".k2/k2-was-here.txt")).unwrap(), b"K2 0.46.20's file");
}

/// A desktop still holds: K5's desktop entry installed, or a display in
/// the daemon's environment. Exit 77, nothing recorded, nothing written.
#[test]
fn a_desktop_still_holds_and_writes_nothing() {
    let s = Scratch::new("dsk");
    let cases: Vec<(&str, PathBuf, Vec<(&str, &str)>)> = vec![
        ("K5's desktop entry", s.root("app-root", &["usr/share/applications/dev.k5.app.desktop"]), vec![]),
        ("K2's GUI program", s.root("gui-root", &["usr/lib/k2/k2-gui"]), vec![]),
        ("a display", s.root("bare-root", &[]), vec![("DISPLAY", ":0")]),
        ("a display manager", s.root("dm-root", &["etc/systemd/system/display-manager.service"]), vec![]),
    ];
    for (n, (what, root, extra)) in cases.into_iter().enumerate() {
        let before = s.tree();
        let mut d = s.start(&root, &extra, n);
        holds(&mut d);
        assert!(!s.keep_file().exists(), "{what}: a desktop recorded the server's decision");
        assert_eq!(s.tree(), before, "{what}: the held start wrote under the user home:\n{}", d.log());
        assert_eq!(k2_core::k5_bridge::home_choice::decide(&s.home), k2_core::k5_bridge::home_choice::HomeChoice::Undecided);
    }
}
