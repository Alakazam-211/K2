//! What a start's settings don't set: K2's own names, and a login that
//! isn't this agent's. Everything else passes.

use std::path::PathBuf;

use super::*;

fn env(v: &[(&str, &str)]) -> HashMap<String, String> {
    v.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

struct At {
    _home: crate::test_support::TempHome,
    home: PathBuf,
    k2: PathBuf,
    ws: PathBuf,
    other: PathBuf,
}

fn at() -> At {
    let h = crate::test_support::TempHome::new();
    let home = std::fs::canonicalize(h.path()).unwrap();
    let a = At { k2: home.join(".k2"), ws: home.join("ws/a"), other: home.join("ws/b"), home, _home: h };
    for d in [&a.k2, &a.ws, &a.other] {
        std::fs::create_dir_all(d).unwrap();
    }
    a
}

impl At {
    fn left(&self, from_role_file: bool, fenced: bool, set: &[(&str, &str)], owner: &[(&str, &str)]) -> (Vec<String>, HashMap<String, String>) {
        let others = [self.other.clone()];
        let mut e = env(set);
        let out = keep_out(&mut e, &env(owner), from_role_file, &Place { home: &self.home, k2_home: &self.k2, workspace: &self.ws, others: &others, fenced });
        (out, e)
    }
}

/// A role file sets any name but K2's own, in any case, and the program that
/// opens links.
#[test]
fn a_role_file_sets_everything_but_k2s_own_names() {
    let a = at();
    let badges = [("K2_HOOK_TOKEN", "x"), ("K5_SESSION_ID", "x"), ("k2so_hook_sock", "x"), ("BROWSER", "x"), ("Browser", "x")];
    let passes = [("PATH", "/x"), ("HOME", "/x"), ("LD_LIBRARY_PATH", "/x"), ("NODE_OPTIONS", "x"), ("MY_K2_NAME", "x"), ("ANTHROPIC_MODEL", "x")];
    let all: Vec<_> = badges.iter().chain(&passes).copied().collect();
    for fenced in [false, true] {
        let (out, kept) = a.left(true, fenced, &all, &[]);
        let mut want: Vec<String> = badges.iter().map(|(k, _)| k.to_string()).collect();
        want.sort();
        assert_eq!(out, want);
        assert_eq!(kept, env(&passes));
    }
    // What a person set stays, and a preset's names are a person's words.
    assert_eq!(a.left(true, false, &badges[..1], &badges[..1]).0, Vec::<String>::new());
    assert_eq!(a.left(false, false, &badges[..1], &[]).0, Vec::<String>::new());
}

/// A login folder counts when it is the tool's own, the agent's workspace's,
/// or one a person set; another login slot or another workspace's folder
/// never, and for a fenced agent no other folder either.
#[test]
fn a_login_that_isnt_this_agents_is_left_out() {
    let a = at();
    let p = |d: &str| a.home.join(d).to_string_lossy().into_owned();
    let (slot, others, own, tool, mine) = (p(".k2/llm-accounts/codex/x"), p("ws/b/.codex"), p("ws/a/.codex"), p(".codex"), p(".codex-work"));
    for d in [&slot, &others, &own, &tool, &mine] {
        std::fs::create_dir_all(d).unwrap();
    }
    for role_file in [false, true] {
        let left = |dir: &str, fenced: bool, owner: &[(&str, &str)]| !a.left(role_file, fenced, &[("CODEX_HOME", dir)], owner).0.is_empty();
        assert!(left(&slot, false, &[]) && left(&others, false, &[]) && left(&slot, true, &[]));
        assert!(!left(&own, true, &[]) && !left(&tool, true, &[]));
        assert!(!left(&mine, false, &[]) && left(&mine, true, &[]), "a folder of the person's, for an agent with no fence");
        assert!(!left(&slot, true, &[("CODEX_HOME", &slot)]), "a person set it");
    }
}

/// The words name what wasn't used and what to do.
#[test]
fn the_words_say_what_was_left_out_and_what_to_do() {
    let s = left_out_words(&["K2_HOOK_TOKEN".into()], true);
    assert!(s.contains("without K2_HOOK_TOKEN") && s.contains("role file") && s.contains("Take them out"), "{s}");
    let s = left_out_words(&["CODEX_HOME".into()], false);
    assert!(s.contains("CODEX_HOME") && s.contains("preset") && s.contains("Choose its token"), "{s}");
}

/// Both spawn doors leave these names out before the session gets its
/// passport, and write the start down.
#[test]
fn both_spawn_doors_ask_the_one_rule() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for f in ["spawn.rs", "v2_spawn.rs"] {
        let s = std::fs::read_to_string(src.join(f)).unwrap();
        let at = |n: &str| s.find(n).unwrap_or_else(|| panic!("{f} has no {n}"));
        assert!(at("crate::start_env::keep_out_for(") < at(concat!("crate::session_token::prepare_agent", "_spawn_env(")), "{f}");
        assert!(at("crate::agent_isolation::give(") < at("DaemonPtySession::spawn(cfg)"), "{f}");
        assert_eq!(s.matches("crate::start_record::note(").count(), 1, "{f}");
    }
}
