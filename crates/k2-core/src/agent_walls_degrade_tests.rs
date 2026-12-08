//! 0.47.1 walls, record mode: a refused placement degrades (the exec
//! helper's degrade file), never beside the terminal device rule.

use crate::agent_fence::{degrade_allowed, wait_placed_or, ExecSpec, FenceView, Waited};
use crate::agent_terminals::{Mode as TMode, TerminalsSpec};

fn spec(degrade: Option<&str>) -> ExecSpec {
    ExecSpec {
        v: 1,
        degrade: degrade.map(str::to_string),
        cgroup: None,
        wait_cgroup: Some("/sys/fs/cgroup/k2agents.slice/k2agents-open.slice/k2-agent-ws:0123456789abcdef.scope".into()),
        fence: None,
        unset: vec![],
        set: Default::default(),
        sockblock: None,
        terminals: None,
    }
}

#[test]
fn a_degrade_file_only_where_the_session_can_run_unplaced() {
    assert_eq!(degrade_allowed(&spec(None)), Ok(()), "no degrade file: nothing to check");
    assert_eq!(degrade_allowed(&spec(Some("/home/k2/.k2/agents/ws/unplaced-0123456789abcdef"))), Ok(()));
    // A fenced session in the shared mode keeps its fence without a scope.
    let shared = ExecSpec { fence: Some(FenceView::default()), terminals: Some(TerminalsSpec::new(TMode::Shared)), ..spec(Some("/x/unplaced-ab")) };
    assert_eq!(degrade_allowed(&shared), Ok(()));
    // The device rule lives on the scope: never unplaced.
    let device = ExecSpec { fence: Some(FenceView::default()), terminals: Some(TerminalsSpec::new(TMode::Device)), ..spec(Some("/x/unplaced-ab")) };
    let e = degrade_allowed(&device).expect_err("device rule");
    assert!(e.contains("device rule"), "{e}");
    let no_wait = ExecSpec { wait_cgroup: None, ..spec(Some("/x/unplaced-ab")) };
    assert!(degrade_allowed(&no_wait).expect_err("no wait").contains("without a placement"));
    assert!(degrade_allowed(&spec(Some("relative/unplaced-ab"))).expect_err("relative").contains("absolute"));
}

#[test]
fn the_helper_runs_unplaced_once_the_file_is_there_and_removes_it() {
    let dir = std::env::temp_dir().join(format!("k2-degrade-{}-{:?}", std::process::id(), std::thread::current().id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("unplaced-0123456789abcdef");
    std::fs::write(&f, b"").unwrap();
    let got = wait_placed_or("/sys/fs/cgroup/k2agents.slice/nowhere.scope", std::time::Duration::from_secs(5), Some(&f));
    assert_eq!(got, Ok(Waited::Degraded));
    assert!(!f.exists(), "the file is removed once seen");
    // Without the file and never placed: refused once the wait ends.
    let got = wait_placed_or("/sys/fs/cgroup/k2agents.slice/nowhere.scope", std::time::Duration::from_millis(60), Some(&f));
    assert!(got.is_err(), "{got:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_degrade_file_is_named_by_agent_and_scope_only() {
    let f = crate::agent_cgroup::degrade_file("ws-1", "0123456789abcdef").unwrap();
    assert!(f.ends_with("agents/ws-1/unplaced-0123456789abcdef"), "{}", f.display());
    assert!(crate::agent_cgroup::degrade_file("../x", "0123").is_err());
    assert!(crate::agent_cgroup::degrade_file("ws-1", "../x").is_err());
    assert!(crate::agent_cgroup::degrade_file("ws-1", "").is_err());
}

#[test]
fn the_degrade_reason_keeps_no_pid_or_path() {
    use crate::agent_cgroup::degrade_reason;
    assert_eq!(degrade_reason("root helper: agents scope refused: the process exited during the move (scope stopped)"), "the process exited during the move");
    assert_eq!(degrade_reason("no start time for pid 41234"), "no start time for pid N");
    assert_eq!(degrade_reason(""), "placement refused");
    assert_eq!(degrade_reason("x: (only a parenthesis)"), "x");
    assert!(degrade_reason(&"ab ".repeat(100)).chars().count() <= 120);
}
