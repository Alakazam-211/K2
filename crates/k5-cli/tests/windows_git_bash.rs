//! Windows: a command the binary hands to the shell CLI runs in Git Bash
//! (our own brands keep the bash fallback; `src/fallthrough.rs`), from
//! the cache copy under the K2 home, and the front exits with bash's code.
//!
//! The built binary runs `hostchat open`, which the binary hands over on
//! Windows (its page is made with Unix modes), with a scratch home and
//! `BASH_ENV` naming a file that writes a marker: bash reads `BASH_ENV`
//! before the script, so the marker says Git Bash ran, whatever the shell
//! CLI then does without a daemon. Needs Git for Windows on the machine
//! (the Windows builder has it); without it the test fails, saying so.

#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn scratch(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("k5-gitbash-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `path` as bash spells it: forward slashes (Git Bash reads `C:/x`).
fn for_bash(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

#[test]
fn a_handed_over_command_runs_in_git_bash_and_exits_with_its_code() {
    let bash = k2_client::win_cli::find_git_bash(|v| std::env::var_os(v), |p| p.is_file());
    assert!(
        bash.is_some(),
        "this test needs Git for Windows (Git Bash) on the machine, where k2.cmd looks for it"
    );
    let home = scratch("run");
    let marker = home.join("bash-ran");
    let env_file = home.join("bash-env.sh");
    // The marker, then exit 42 before the script itself runs: the front's
    // exit must be bash's.
    std::fs::write(
        &env_file,
        format!("printf '%s\\n' \"$1\" > '{}'\nexit 42\n", for_bash(&marker)),
    )
    .unwrap();

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_k5-cli"));
    cmd.args(["hostchat", "open"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (name, _) in std::env::vars_os() {
        let n = name.to_string_lossy().to_ascii_uppercase();
        if n.starts_with("K2_") || n.starts_with("K5_") || n.starts_with("K2SO_") {
            cmd.env_remove(&name);
        }
    }
    cmd.env("HOME", &home).env("USERPROFILE", &home).env("BASH_ENV", &env_file);
    let mut child = cmd.spawn().expect("the k5 binary starts");
    let deadline = Instant::now() + Duration::from_secs(90);
    let status = loop {
        if let Some(st) = child.try_wait().unwrap() {
            break st;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("k5 hostchat open still running after 90 s");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let out = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);

    assert!(
        !stderr.contains("not built into k5 for Windows yet"),
        "the front refused instead of handing over: {stderr}"
    );
    assert!(marker.is_file(), "Git Bash never ran (no marker); stderr: {stderr}");
    assert_eq!(status.code(), Some(42), "the front exits with bash's code; stderr: {stderr}");

    // It ran the cache copy under the K2 home, the one file there.
    let cache = home.join(".k2").join("run").join("cli");
    let names: Vec<String> = std::fs::read_dir(&cache)
        .unwrap_or_else(|e| panic!("no cache folder at {}: {e}", cache.display()))
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
    assert!(names[0].starts_with("k2-") && names[0].ends_with(".sh"), "{names:?}");
    let ran = std::fs::read_to_string(&marker).unwrap();
    assert_eq!(ran.trim_end(), "hostchat", "bash got the arguments as they came: {ran:?}");

    std::fs::remove_dir_all(&home).unwrap();
}
