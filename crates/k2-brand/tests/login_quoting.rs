//! A partner brand whose sign-in's name has an apostrophe (the test brand
//! `tests/fixtures/brand/ob`: "O'Brien Account"): the shell CLI's copy for
//! it (`bridge::shell_for`) still parses, and says the name intact in each
//! place bash can read it. Runs bash, so Unix only.
#![cfg(unix)]

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use k2_brand::bridge::{shell_for, Shell};

const LOGIN: &str = "O'Brien Account";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The test brand's names, as its brand file gives them.
fn ob() -> Shell<'static> {
    let file = std::fs::read_to_string(root().join("tests/fixtures/brand/ob/brand.toml")).expect("the test brand's file");
    for line in ["product = \"Brightwater Desk\"", "login = \"O'Brien Account\"", "name = \"bw\"", "bundle_id = \"invalid.example.brightwater.desk\"", "label = \"box.brightwater.example.invalid\""] {
        assert!(file.lines().any(|l| l == line), "the test brand's file says {line}");
    }
    Shell { product: "Brightwater Desk", cli: "bw", prefix: "invalid.example.brightwater.desk", zone: "box.brightwater.example.invalid", k5_cli_default: false, login: LOGIN }
}

fn bash(args: &[&str], script: &[u8]) -> std::process::Output {
    let mut child = Command::new("bash")
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run bash");
    let mut stdin = child.stdin.take().expect("stdin");
    let script = script.to_vec();
    let writer = std::thread::spawn(move || stdin.write_all(&script));
    let out = child.wait_with_output().expect("bash");
    let _ = writer.join();
    out
}

/// Each quoting the name can land in, as the shell's source spells `K2
/// Connect` there: the copy prints the name back intact from every one.
#[test]
fn guard_the_name_prints_intact_from_every_quoting() {
    let source = "#!/bin/bash\n\
# >>> k5-bridge\n\
# k5-bridge stand-in: :\n\
# <<< k5-bridge\n\
echo 'K2 Connect'\n\
echo \"K2 Connect\"\n\
echo $'K2 Connect'\n\
echo K2 Connect\n\
cat <<EOF\n\
K2 Connect\n\
EOF\n\
cat <<'EOF'\n\
K2 Connect\n\
EOF\n\
x=\"$(echo \"K2 Connect\")\"; echo \"$x\"\n\
# K2 Connect\n";
    let copy = shell_for(false, &ob(), source.as_bytes()).expect("the copy");
    let out = bash(&[], &copy);
    let got = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "the copy ran: {}\n{}", String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&copy));
    assert_eq!(got.lines().collect::<Vec<_>>(), vec![LOGIN; 7], "{}", String::from_utf8_lossy(&copy));
}

/// All of `cli/k2` in the test brand's copy: bash parses it, and the name
/// sits quoted for its place in a single-quoted line, a Python line inside
/// a single-quoted `-c`, and a double-quoted line.
#[test]
fn guard_the_whole_copy_parses() {
    let cli = std::fs::read(root().join("cli/k2")).expect("cli/k2");
    let copy = shell_for(false, &ob(), &cli).expect("the copy");
    let out = bash(&["-n"], &copy);
    assert!(out.status.success(), "bash -n on the copy: {}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(copy).expect("utf8");
    for want in [
        "relay-only TURN through O'\\''Brien Account, no public port",
        "print(\"Path B (through O'\\''Brien Account): not open here",
        "echo \"the certificate) and tells O'Brien Account NOTHING",
    ] {
        assert!(text.contains(want), "the copy holds {want}");
    }
}

/// The CI test brand (`brand/xy`: "Globex Desk", a two-word product name).
fn xy() -> Shell<'static> {
    let file = std::fs::read_to_string(root().join("brand/xy/brand.toml")).expect("brand/xy/brand.toml");
    for line in [
        "product = \"Globex Desk\"",
        "login = \"Globex Account\"",
        "name = \"xy\"",
        "bundle_id = \"example.globex.desk\"",
        "label = \"box.desk.example.invalid\"",
    ] {
        assert!(file.lines().any(|l| l == line), "brand/xy/brand.toml says {line}");
    }
    Shell {
        product: "Globex Desk",
        cli: "xy",
        prefix: "example.globex.desk",
        zone: "box.desk.example.invalid",
        k5_cli_default: false,
        login: "Globex Account",
    }
}

/// A brand with a multi-word product name (`brand/xy`: "Globex Desk"):
/// `bridge::shell_for` keeps `_K2_PRODUCT_NAME` quoted, so bash parses the
/// copy (`bash -n`) and runs `prelude.sh` and the offline commands.
#[test]
fn guard_multi_word_product_name_runs() {
    let cli = std::fs::read(root().join("cli/k2")).expect("cli/k2");
    let copy = shell_for(false, &xy(), &cli).expect("the xy copy");
    let parse = bash(&["-n"], &copy);
    assert!(parse.status.success(), "bash -n on xy copy: {}", String::from_utf8_lossy(&parse.stderr));
    let text = std::str::from_utf8(&copy).expect("utf8");
    assert!(
        text.lines().any(|l| l == "_K2_PRODUCT_NAME=\"Globex Desk\""),
        "xy copy quotes _K2_PRODUCT_NAME"
    );

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = loop {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = std::env::temp_dir().join(format!(
            "k2-brand-xy-product-{}-{nanos}-{n}",
            std::process::id()
        ));
        match std::fs::create_dir(&candidate) {
            Ok(()) => break candidate,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("create temp dir {}: {e}", candidate.display()),
        }
    };
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _guard = Cleanup(dir.clone());
    let script = dir.join("xy");
    std::fs::write(&script, &copy).expect("write xy copy");

    let study = Command::new("bash")
        .arg(&script)
        .arg("study")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &dir)
        .output()
        .expect("run xy study");
    assert!(
        study.status.success(),
        "xy study failed ({:?}): {}",
        study.status.code(),
        String::from_utf8_lossy(&study.stderr)
    );
    let study_stdout = String::from_utf8_lossy(&study.stdout);
    assert!(study_stdout.contains("xy study") && study_stdout.contains("Globex Desk"), "xy study output: {study_stdout}");

    let warn = Command::new("bash")
        .arg(&script)
        .args(["server-login", "agents-nopasswd", "on"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &dir)
        .output()
        .expect("run xy server-login agents-nopasswd on");
    assert_eq!(warn.status.code(), Some(1), "expected refusal exit 1, stderr: {}", String::from_utf8_lossy(&warn.stderr));
    let combined = format!("{}{}", String::from_utf8_lossy(&warn.stdout), String::from_utf8_lossy(&warn.stderr));
    assert!(
        combined.contains("turn off Globex Desk's protections"),
        "_K2_PRODUCT_NAME expanded intact at runtime: {combined}"
    );
}
