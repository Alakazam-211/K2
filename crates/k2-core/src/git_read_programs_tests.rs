//! T13, extended: no program a repository's own config names runs
//! through K2's git steps in a workspace nobody trusted.
//!
//! For each program-running key (core.fsmonitor, filter.<x>.clean /
//! .smudge / .process, diff.<x>.textconv, diff.<x>.command,
//! merge.<x>.driver, core.pager, pager.<cmd>, core.sshCommand) a canary
//! repository names a program that leaves a mark file. First a twin proves
//! the fixture is armed (plain git runs that program); then K2's status,
//! diffs (with `--binary`), the AI-commit context, `--dirty`, the Land
//! sheet, worktree add and Land run over it, and no mark may appear. Each
//! fix family then gets a bite: the same step without the fix (git's own
//! worktree add, Land's plain cherry-pick, a read without the overrides)
//! leaves the mark, so the fix is what keeps it away.
//!
//! The pager keys need a terminal: those steps run under `script`, which
//! gives git one.

use crate::git_fixture::{self as fx, write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn s(p: &Path) -> &str {
    p.to_str().expect("utf8 path")
}

/// An isolated HOME (folder trust, K2's own records, the global git
/// config) and a test database.
fn trust_env() -> crate::test_env::TempHome {
    let t = crate::test_env::TempHome::new();
    crate::db::init_for_tests();
    t
}

/// Mark files the canary programs leave.
struct Marks {
    dir: PathBuf,
    progs: PathBuf,
}

impl Marks {
    fn new(tag: &str) -> Self {
        Self { dir: fx::tmp(&format!("{tag}-marks")), progs: fx::tmp(&format!("{tag}-progs")) }
    }
    /// A program that leaves mark `name`, then runs `tail`.
    fn prog(&self, name: &str, tail: &str) -> String {
        let p = self.progs.join(format!("{name}.sh"));
        crate::test_env::write_executable(&p, &format!("#!/bin/sh\n: > '{}'\n{tail}\n", self.dir.join(name).display()));
        p.display().to_string()
    }
    fn ran(&self) -> Vec<String> {
        let mut v: Vec<String> =
            std::fs::read_dir(&self.dir).expect("marks").map(|e| e.expect("entry").file_name().to_string_lossy().to_string()).collect();
        v.sort();
        v
    }
    fn clear(&self) {
        for m in self.ran() {
            std::fs::remove_file(self.dir.join(m)).expect("clear mark");
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Key {
    Fsmonitor,
    FilterClean,
    FilterSmudge,
    FilterProcess,
    Textconv,
    DiffCommand,
    MergeDriver,
    CorePager,
    PagerCmd,
    SshCommand,
}

const ALL: [Key; 10] = [
    Key::Fsmonitor,
    Key::FilterClean,
    Key::FilterSmudge,
    Key::FilterProcess,
    Key::Textconv,
    Key::DiffCommand,
    Key::MergeDriver,
    Key::CorePager,
    Key::PagerCmd,
    Key::SshCommand,
];

impl Key {
    fn name(self) -> &'static str {
        match self {
            Key::Fsmonitor => "fsmonitor",
            Key::FilterClean => "filter-clean",
            Key::FilterSmudge => "filter-smudge",
            Key::FilterProcess => "filter-process",
            Key::Textconv => "textconv",
            Key::DiffCommand => "diff-command",
            Key::MergeDriver => "merge-driver",
            Key::CorePager => "core-pager",
            Key::PagerCmd => "pager-cmd",
            Key::SshCommand => "ssh-command",
        }
    }
    /// What the program does after leaving its mark.
    fn tail(self) -> &'static str {
        match self {
            Key::FilterClean | Key::FilterSmudge | Key::CorePager | Key::PagerCmd => "cat",
            Key::Textconv => "cat \"$1\"",
            Key::DiffCommand => "exit 0",
            Key::Fsmonitor | Key::FilterProcess | Key::MergeDriver | Key::SshCommand => "exit 1",
        }
    }
    /// The repository config that names the program.
    fn config(self, prog: &str) -> Vec<(&'static str, String)> {
        match self {
            Key::Fsmonitor => vec![("core.fsmonitor", prog.into())],
            Key::FilterClean => vec![("filter.canary.clean", prog.into())],
            Key::FilterSmudge => vec![("filter.canary.smudge", prog.into())],
            Key::FilterProcess => vec![("filter.canary.process", prog.into())],
            Key::Textconv => vec![("diff.canary.textconv", prog.into())],
            Key::DiffCommand => vec![("diff.canary.command", prog.into())],
            Key::MergeDriver => vec![("merge.canary.driver", format!("{prog} %O %A %B"))],
            Key::CorePager => vec![("core.pager", prog.into())],
            Key::PagerCmd => vec![("pager.log", prog.into()), ("pager.status", prog.into()), ("pager.diff", prog.into())],
            Key::SshCommand => vec![("core.sshCommand", prog.into())],
        }
    }
    fn needs_tty(self) -> bool {
        matches!(self, Key::CorePager | Key::PagerCmd)
    }
}

/// A repository with every path sent through filter, diff and merge
/// driver `canary` (not named yet), a K2-style worktree `.worktrees/k2-work`
/// on `k2/work` one commit ahead, main diverged on the same file (a
/// cherry-pick merges it), a `side` branch, and a dirty work tree: a
/// same-size edit (status must read the file), a binary change, an
/// untracked file.
struct Fixture {
    root: PathBuf,
    wt: PathBuf,
    tip: String,
}

fn build(tag: &str) -> Fixture {
    let d = fx::init(tag);
    write(&d, ".gitattributes", "*.txt filter=canary diff=canary merge=canary\n*.bin filter=canary diff=canary merge=canary\n");
    write(&d, ".gitignore", ".worktrees/\n");
    write(&d, "a.txt", "one\n");
    write(&d, "b.bin", [0u8, 1, 2]);
    fx::commit_all(&d, "base");
    fx::git(&d, &["branch", "side"]);
    let wt = d.join(".worktrees/k2-work");
    fx::git(&d, &["worktree", "add", "-q", "-b", "k2/work", s(&wt), "HEAD"]);
    write(&wt, "a.txt", "work\n");
    let tip = fx::commit_all(&wt, "work");
    write(&d, "a.txt", "main\n");
    fx::commit_all(&d, "main");
    write(&d, "a.txt", "MAIN\n");
    write(&d, "b.bin", [0u8, 1, 3]);
    write(&d, "new-untracked.txt", "u\n");
    Fixture { root: d, wt, tip }
}

fn arm(f: &Fixture, key: Key, prog: &str) {
    for (k, v) in key.config(prog) {
        fx::git(&f.root, &["config", k, &v]);
    }
}

/// `c` run with a terminal for its output (`script`): what a pager needs.
fn under_tty(c: &Command) -> Output {
    let prog = c.get_program().to_string_lossy().to_string();
    let args: Vec<String> = c.get_args().map(|a| a.to_string_lossy().to_string()).collect();
    let mut sc = Command::new("script");
    if cfg!(target_os = "macos") {
        sc.arg("-q").arg("/dev/null").arg(&prog).args(&args);
    } else {
        let line = std::iter::once(prog)
            .chain(args)
            .map(|a| format!("'{}'", a.replace('\'', "'\\''")))
            .collect::<Vec<_>>()
            .join(" ");
        sc.args(["-qec", &line, "/dev/null"]);
    }
    for (k, v) in c.get_envs() {
        match v {
            Some(v) => sc.env(k, v),
            None => sc.env_remove(k),
        };
    }
    if let Some(d) = c.get_current_dir() {
        sc.current_dir(d);
    }
    sc.stdin(Stdio::null()).output().expect("run script (the pager steps need it)")
}

/// Plain git, as a person runs it in the fixture (no K2 hardening).
fn plain(dir: &Path, args: &[&str]) -> Command {
    let mut c = fx::git_cmd(dir);
    c.args(args).env_remove("GIT_PAGER").env_remove("PAGER");
    c
}

/// Prove the fixture is armed: plain git runs `key`'s program.
fn assert_armed(key: Key, twin: &Fixture, marks: &Marks) {
    match key {
        Key::Fsmonitor => drop(plain(&twin.root, &["status"]).output()),
        Key::FilterClean | Key::FilterProcess | Key::Textconv | Key::DiffCommand => drop(plain(&twin.root, &["diff"]).output()),
        Key::FilterSmudge => drop(plain(&twin.root, &["worktree", "add", "-q", "--detach", s(&fx::tmp("armed-wt").join("w")), "HEAD"]).output()),
        Key::MergeDriver => {
            write(&twin.root, "a.txt", "main\n");
            write(&twin.root, "b.bin", [0u8, 1, 2]);
            drop(plain(&twin.root, &["cherry-pick", &twin.tip]).output())
        }
        Key::CorePager | Key::PagerCmd => drop(under_tty(&plain(&twin.root, &["log", "-1"]))),
        Key::SshCommand => drop(plain(&twin.root, &["ls-remote", "ssh://example.invalid/x"]).output()),
    }
    assert!(marks.ran().contains(&key.name().to_string()), "fixture: plain git must run {key:?} (marks {:?})", marks.ran());
    marks.clear();
}

fn ok_out(o: Output, what: &str) -> String {
    assert!(o.status.success(), "{what}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).to_string()
}

/// K2's own read through git (`git_safe::read`), neutralised.
fn read(root: &Path, args: &[&str]) -> Command {
    let r = crate::git_safe::read(root).expect("a read in an untrusted repo runs, neutralised");
    assert!(r.neutralised, "the repository's program keys are turned off");
    let mut c = r.command;
    c.args(args);
    c
}

fn with_no_ext(sub: &str, rest: &[&'static str]) -> Vec<&'static str> {
    let mut v: Vec<&'static str> = vec![if sub == "diff" { "diff" } else { "log" }];
    v.extend(crate::git_safe::NO_EXT_DIFF);
    v.extend_from_slice(rest);
    v
}

/// Every K2 step over the armed (untrusted) fixture.
fn run_k2_steps(key: Key, f: &Fixture) {
    let root = &f.root;
    // Reads that still run git: status, diff, diff --binary, log -p.
    let st = ok_out(read(root, &["status", "--porcelain", crate::git_safe::SUBMODULES_HEAD_ONLY]).output().expect("status"), "status");
    assert!(st.contains("a.txt") && st.contains("b.bin"), "status sees the changes: {st:?}");
    let diff = ok_out(read(root, &with_no_ext("diff", &[])).output().expect("diff"), "diff");
    assert!(diff.contains("-main") && diff.contains("+MAIN"), "a raw diff: {diff:?}");
    let bin = ok_out(read(root, &with_no_ext("diff", &["--binary", "HEAD"])).output().expect("diff --binary"), "diff --binary");
    assert!(bin.contains("GIT binary patch"), "{bin:?}");
    ok_out(read(root, &with_no_ext("log", &["-p", "-1"])).output().expect("log -p"), "log -p");
    let remote = read(root, &["ls-remote", "ssh://example.invalid/x"]).output().expect("ls-remote");
    assert!(!remote.status.success(), "no transport in a neutralised read");
    if key.needs_tty() {
        for args in [vec!["log", "-1"], vec!["status"], with_no_ext("diff", &[])] {
            drop(under_tty(&read(root, &args)));
        }
    }
    // The AI-commit context.
    let ctx = crate::git::gather_git_context(s(root));
    assert!(ctx["status"].as_str().is_some_and(|v| v.contains("a.txt")), "{ctx}");
    assert!(ctx.get("refused").is_none(), "{ctx}");
    // `k2 compute run --dirty` (gix).
    use crate::compute::sync;
    assert!(sync::is_dirty(root).expect("is_dirty"));
    assert_eq!(sync::dirty_counts(root).expect("dirty_counts"), (2, 1));
    let tar = fx::tmp("canary-dirty").join("d.tar");
    sync::create_dirty_blob(root, &tar, 1 << 20).expect("dirty blob");
    // The Land sheet (gix + neutralised git).
    use crate::worktree_task as wt;
    assert_eq!(wt::tracked_changes(root).expect("tracked"), vec!["a.txt".to_string(), "b.bin".to_string()]);
    assert!(wt::dirty_files(root).expect("dirty").contains(&"new-untracked.txt".to_string()));
    assert!(wt::changed_files(root, "main", "k2/work").expect("changed").iter().any(|c| c.path == "a.txt" && c.status == "M"));
    let r = wt::review(root, Some(&f.wt), "main", "k2/work").expect("review");
    assert_eq!(r.blocked, Some(wt::codes::GIT_CONFIG_RUNS_PROGRAMS), "{r:?}");
    assert_eq!(r.commits.len(), 1, "{r:?}");
    // Writes that run checkout or cherry-pick: refused before anything.
    let gitignore = std::fs::read(root.join(".gitignore")).expect(".gitignore");
    let worktrees: Vec<_> = std::fs::read_dir(root.join(".worktrees")).expect("worktrees").map(|e| e.expect("e").file_name()).collect();
    let refused = |e: String| {
        assert_eq!(crate::git::refusal::code_of(&e), Some(crate::git::refusal::GIT_CONFIG_RUNS_PROGRAMS), "{e}");
    };
    refused(crate::git::create_worktree_from(s(root), "k2/x", "HEAD").map(|_| ()).expect_err("worktree add is refused"));
    refused(crate::git::create_worktree(s(root), "plain-x").map(|_| ()).expect_err("worktree add is refused"));
    refused(crate::git::checkout_worktree(s(root), "side").map(|_| ()).expect_err("worktree checkout is refused"));
    let e = wt::create(root, "y", None).map(|_| ()).expect_err("the sidecar's worktree is refused");
    assert_eq!((e.code, e.status), (wt::codes::GIT_CONFIG_RUNS_PROGRAMS, 409), "{e}");
    let e = wt::land(root, "main", "k2/work", None, &f.tip).map(|_| ()).expect_err("Land is refused");
    assert_eq!((e.code, e.status), (wt::codes::GIT_CONFIG_RUNS_PROGRAMS, 409), "{e}");
    assert_eq!(std::fs::read(root.join(".gitignore")).expect(".gitignore"), gitignore, ".gitignore untouched");
    let after: Vec<_> = std::fs::read_dir(root.join(".worktrees")).expect("worktrees").map(|e| e.expect("e").file_name()).collect();
    assert_eq!(after, worktrees, "no worktree folder made");
}

/// The bites: each step without its fix, on the same fixture.
fn bites(key: Key, f: &Fixture, marks: &Marks) -> Vec<&'static str> {
    let root = &f.root;
    let mut bit = Vec::new();
    let mark = |m: &Marks| m.ran().contains(&key.name().to_string());
    // 1. Reads without the overrides (git_safe::git alone, as before).
    let raw = |args: &[&str]| {
        let mut c = crate::git_safe::git(root);
        c.args(args).env_remove("GIT_PAGER").env_remove("PAGER");
        c
    };
    drop(raw(&["status", "--porcelain"]).output());
    drop(raw(&with_no_ext("diff", &["--binary", "HEAD"])).output());
    drop(raw(&["ls-remote", "ssh://example.invalid/x"]).output());
    if key.needs_tty() {
        drop(under_tty(&raw(&["log", "-1"])));
    }
    if mark(marks) {
        bit.push("read");
    }
    marks.clear();
    // 2. Worktree add without the guard (what create_worktree_from ran).
    let w = root.join(".worktrees/bite");
    drop(raw(&["worktree", "add", "-q", "-b", "k2/bite", s(&w), "HEAD"]).output());
    if mark(marks) {
        bit.push("worktree-add");
    }
    marks.clear();
    // 3. Land's cherry-pick as plain git (main clean first).
    write(root, "a.txt", "main\n");
    write(root, "b.bin", [0u8, 1, 2]);
    drop(raw(&["cherry-pick", &f.tip]).output());
    drop(raw(&["cherry-pick", "--abort"]).output());
    if mark(marks) {
        bit.push("land");
    }
    marks.clear();
    bit
}

/// The bite each key must show (the harden flags already cover the rest:
/// `core.fsmonitor=false`, `--no-ext-diff --no-textconv`).
fn expected_bites(key: Key) -> Vec<&'static str> {
    match key {
        Key::Fsmonitor | Key::Textconv | Key::DiffCommand => vec![],
        Key::FilterClean => vec!["read"],
        Key::FilterSmudge => vec!["worktree-add", "land"],
        Key::FilterProcess => vec!["read", "worktree-add", "land"],
        Key::MergeDriver => vec!["land"],
        Key::CorePager | Key::PagerCmd | Key::SshCommand => vec!["read"],
    }
}

#[cfg(unix)]
#[test]
fn no_repo_program_runs_through_k2_git_steps_in_an_untrusted_workspace() {
    let _home = trust_env();
    eprintln!("fixture: {}", fx::git(&std::env::temp_dir(), &["--version"]));
    let mut summary = Vec::new();
    for key in ALL {
        let marks = Marks::new(&format!("canary-{}", key.name()));
        let prog = marks.prog(key.name(), key.tail());
        let twin = build(&format!("canary-twin-{}", key.name()));
        arm(&twin, key, &prog);
        assert_armed(key, &twin, &marks);

        let f = build(&format!("canary-{}", key.name()));
        arm(&f, key, &prog);
        run_k2_steps(key, &f);
        assert!(marks.ran().is_empty(), "{key:?}: a repository-named program ran through K2: {:?}", marks.ran());

        let bit = bites(key, &f, &marks);
        for want in expected_bites(key) {
            assert!(bit.contains(&want), "{key:?}: the bite without the {want} fix left no mark (got {bit:?})");
        }
        summary.push(format!("{key:?}: bites {bit:?}"));
    }
    eprintln!("canary bites:\n{}", summary.join("\n"));
}

/// The same keys behind an include, and an include K2 can't follow: the
/// read either turns the key off or refuses; nothing runs.
#[cfg(unix)]
#[test]
fn an_included_program_is_turned_off_and_an_unreadable_include_refuses() {
    let _home = trust_env();
    let marks = Marks::new("canary-include");
    let prog = marks.prog("filter-clean", "cat");
    let f = build("canary-include");
    write(&f.root, ".git/extra.cfg", format!("[filter \"canary\"]\n\tclean = {prog}\n"));
    fx::git(&f.root, &["config", "include.path", "extra.cfg"]);
    let st = ok_out(read(&f.root, &["status", "--porcelain"]).output().expect("status"), "status");
    assert!(st.contains("a.txt"), "{st}");
    assert!(marks.ran().is_empty(), "{:?}", marks.ran());
    // A legacy `[filter.CANARY]` header names `filter.canary` to git.
    let g = build("canary-legacy");
    let cfg = g.root.join(".git/config");
    let mut text = std::fs::read_to_string(&cfg).expect("config");
    text.push_str(&format!("[filter.CANARY]\n\tclean = {prog}\n"));
    std::fs::write(&cfg, text).expect("config");
    let st = ok_out(read(&g.root, &["status", "--porcelain"]).output().expect("status"), "status");
    assert!(st.contains("a.txt"), "{st}");
    assert!(marks.ran().is_empty(), "legacy header: {:?}", marks.ran());
    // An include that is a folder can't be read: refused, nothing runs.
    std::fs::create_dir_all(f.root.join(".git/adir")).expect("dir");
    let cfg = f.root.join(".git/config");
    let mut text = std::fs::read_to_string(&cfg).expect("config");
    text.push_str("[include]\n\tpath = adir\n");
    std::fs::write(&cfg, text).expect("config");
    let e = crate::git_safe::read(&f.root).map(|_| ()).expect_err("fails closed");
    assert!(e.starts_with("git_config_runs_programs: ") && e.contains("include.path"), "{e}");
    // The AI-commit context runs no git at all (gix).
    let ctx = crate::git::gather_git_context(s(&f.root));
    assert!(ctx["status"].as_str().is_some_and(|v| v.contains("a.txt")), "{ctx}");
    assert!(marks.ran().is_empty());
}

/// A trusted workspace, or one K2 made, works as before: worktree add
/// checks out (its filter runs, the person's choice), Land runs, reads
/// aren't changed. The person's global filter (LFS-style) runs through
/// K2's reads whether or not the workspace is trusted.
#[cfg(unix)]
#[test]
fn trusted_and_k2_made_repos_work_and_global_filters_still_run() {
    let home = trust_env();
    let marks = Marks::new("canary-trusted");
    let canary = marks.prog("canary", "cat");
    let glob = marks.prog("glob", "cat");
    // The person's global config names filter `glob`.
    std::fs::write(home.path().join(".gitconfig"), format!("[filter \"glob\"]\n\tclean = {glob}\n\tsmudge = {glob}\n")).expect("global");

    let d = fx::init("canary-trusted");
    write(&d, ".gitattributes", "*.txt filter=canary\n*.g filter=glob\n");
    write(&d, ".gitignore", ".worktrees/\n");
    write(&d, "a.txt", "one\n");
    write(&d, "c.g", "gee\n");
    fx::commit_all(&d, "base");
    fx::git(&d, &["config", "filter.canary.clean", &canary]);
    fx::git(&d, &["config", "filter.canary.smudge", &canary]);
    write(&d, "c.g", "GEE\n");

    // Untrusted: the read turns `canary` off, the global `glob` still runs.
    let st = ok_out(read(&d, &["status", "--porcelain"]).output().expect("status"), "status");
    assert!(st.contains("c.g"), "{st}");
    assert_eq!(marks.ran(), vec!["glob".to_string()], "only the global filter ran");
    marks.clear();
    assert!(crate::git::create_worktree(s(&d), "feature/u").is_err(), "untrusted: refused");
    assert!(marks.ran().is_empty());

    // Trusted: nothing is overridden; worktree add checks out and runs both.
    crate::cli_folder_trust::gate::decide(s(&d), crate::cli_folder_trust::gate::Decision::Always, "owner", None).expect("trust");
    assert!(!crate::git_safe::read(&d).expect("read").neutralised, "a trusted repo's reads are unchanged");
    let made = crate::git::create_worktree(s(&d), "feature/t").expect("trusted: worktree add works");
    assert!(Path::new(&made.path).join("a.txt").is_file() && Path::new(&made.path).join("c.g").is_file(), "checked out");
    let ran = marks.ran();
    assert!(ran.contains(&"canary".to_string()) && ran.contains(&"glob".to_string()), "trusted: its filters ran: {ran:?}");
    marks.clear();

    // Land in a trusted workspace runs as before.
    let wt = crate::worktree_task::create(&d, "land-ok", None).expect("trusted: sidecar worktree");
    write(Path::new(&wt.path), "b.txt", "b\n");
    let tip = fx::commit_all(Path::new(&wt.path), "add b");
    write(&d, "c.g", "gee\n");
    let landed = crate::worktree_task::land(&d, "main", "k2/land-ok", None, &tip).expect("trusted: Land works");
    assert_eq!(landed.commits.len(), 1);
    assert_eq!(std::fs::read_to_string(d.join("b.txt")).expect("landed"), "b\n");

    // K2-made (K2's own git init, naming no program): no trust decision
    // needed. A program named in its config afterwards loses that.
    let k = fx::tmp("canary-k2made").join("ws");
    std::fs::create_dir_all(&k).expect("mkdir");
    write(&k, ".gitattributes", "*.txt filter=canary\n");
    write(&k, "a.txt", "one\n");
    crate::git::init_repo_on(s(&k), Some("main")).expect("K2's own init");
    fx::commit_all(&k, "base");
    assert!(!crate::git_safe::read(&k).expect("read").neutralised);
    let made = crate::git::create_worktree(s(&k), "feature/k").expect("K2-made: worktree add works");
    assert!(Path::new(&made.path).join("a.txt").is_file());
    marks.clear();
    fx::git(&k, &["config", "filter.canary.smudge", &canary]);
    assert!(crate::git_safe::read(&k).expect("read").neutralised, "a program named afterwards is turned off");
    let e = crate::git::create_worktree(s(&k), "feature/k2").map(|_| ()).expect_err("named afterwards: refused");
    assert_eq!(crate::git::refusal::code_of(&e), Some(crate::git::refusal::GIT_CONFIG_RUNS_PROGRAMS), "{e}");
    assert!(marks.ran().is_empty(), "{:?}", marks.ran());
}

/// A submodule's own config (`.git/modules/<name>/config`) names a filter,
/// the top-level config names none (so nothing is turned off there): the
/// AI-commit context and K2's status (gix) never run it, and a K2 status
/// through git with the submodule flag doesn't either. Bite: the same
/// status through git without the flag runs the submodule's filter.
#[test]
fn a_submodules_own_program_never_runs_through_k2_reads() {
    let _home = trust_env();
    let marks = Marks::new("canary-submodule");
    let prog = marks.prog("sub-filter", "cat");
    let sub = fx::init("canary-sub-src");
    write(&sub, ".gitattributes", "*.txt filter=x\n");
    write(&sub, "s.txt", "one\n");
    fx::commit_all(&sub, "sub");
    let top = fx::init("canary-sub-top");
    write(&top, "a.txt", "a\n");
    fx::commit_all(&top, "base");
    fx::git(&top, &["-c", "protocol.file.allow=always", "submodule", "add", "-q", s(&sub), "sub"]);
    fx::commit_all(&top, "add sub");
    fx::git(&top.join("sub"), &["config", "filter.x.clean", &prog]);
    write(&top.join("sub"), "s.txt", "two\n");
    assert!(crate::git_write_guard::program_keys(&crate::gitx::open(&top).expect("open")).is_empty(), "the top config names nothing");

    let ctx = crate::git::gather_git_context(s(&top));
    assert!(ctx["status"].as_str().is_some_and(|v| v.contains("sub")), "the dirty submodule shows: {ctx}");
    let rows = crate::gitx::status::statuses(&crate::gitx::open(&top).expect("open"), crate::gitx::status::Options::changes()).expect("gix status");
    assert!(rows.iter().any(|r| r.path == "sub"), "{rows:?}");
    let mut st = crate::git_safe::read(&top).expect("read").command;
    ok_out(st.args(["status", "--porcelain", crate::git_safe::SUBMODULES_HEAD_ONLY]).output().expect("status"), "status");
    assert!(marks.ran().is_empty(), "the submodule's filter never ran: {:?}", marks.ran());

    // Bite: a K2 read through git without the submodule flag.
    let _ = crate::git_safe::git(&top).args(["status", "--porcelain"]).output();
    assert!(marks.ran().contains(&"sub-filter".to_string()), "bite: a plain status runs the submodule's filter: {:?}", marks.ran());
}
