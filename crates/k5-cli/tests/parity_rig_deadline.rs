//! The parity rig's deadline: a side that never ends fails its row fast,
//! naming the side, instead of hanging the test binary.
//!
//! The row is `compute wait <job>` with no answer queued: the stub's
//! default answer has no state, so the wait polls forever (the hang the
//! deadline was made for), on whichever side runs it first.

#![cfg(unix)]

mod common;

use common::parity::*;
use std::time::{Duration, Instant};

#[test]
fn a_side_that_never_ends_fails_its_row_fast() {
    let rig = Rig::new("compute", "deadline");
    let c = Case {
        deadline: Some(Duration::from_secs(3)),
        ..case(
            "a wait the stub never ends",
            &["wait", "aaaa1111"],
            &[],
            vec![],
            owner_and_port,
            0,
            1,
        )
    };
    let started = Instant::now();
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rig.check(&c)))
        .expect_err("a row whose side never ends must fail");
    let text = failed
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| failed.downcast_ref::<&str>().map(|s| s.to_string()))
        .expect("the failure's text");
    assert!(
        text.starts_with("a wait the stub never ends: the ") && text.contains(" side hung"),
        "{text}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "the row took {:?} to fail",
        started.elapsed()
    );
}

/// [`run_within`] alone: a process that ends in time gives its output.
#[test]
fn a_side_that_ends_in_time_gives_its_output() {
    let mut cmd = std::process::Command::new("sh");
    cmd.args(["-c", "cat; echo err >&2; exit 3"]);
    let o = run_within(&mut cmd, Some(b"in\n"), Duration::from_secs(30), "sh");
    assert_eq!(o.status.code(), Some(3));
    assert_eq!(o.stdout, b"in\n");
    assert_eq!(o.stderr, b"err\n");
}

/// A no-answer line's seconds, counted on each side's own clock, may be one
/// apart and still compare as the same text; two apart, or any other text,
/// may not.
#[test]
fn waited_seconds_one_apart_compare_the_same_and_nothing_else_does() {
    let k5 = "Error: K2's server gave an empty answer to /cli/tunnel/config after 0 s; run k2 daemon status\n";
    let bash = "Error: K2's server gave an empty answer to /cli/tunnel/config after 1 s; run k2 daemon status\n";
    assert!(waited_apart(k5, bash), "0 s against 1 s");
    let mut got = k5.to_string();
    settle_waited(&mut got, bash);
    assert_eq!(got, bash, "settled to the other side's text");
    let two = bash.replace("after 1 s", "after 2 s");
    assert!(!waited_apart(k5, &two), "0 s against 2 s is a difference");
    let mut got = k5.to_string();
    settle_waited(&mut got, &two);
    assert_eq!(got, k5, "left as it was, so the comparison shows it");
    let other = bash.replace("tunnel/config", "tunnel/start");
    assert!(!waited_apart(k5, &other), "another route is a difference");
    assert!(!waited_apart("after 1 s\n", "after 1 s\nafter 1 s\n"), "a waited line more is a difference");
}
