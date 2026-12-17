//! Agents share their own workspace's files (0.47.6, [`super::share_route`]):
//! the three routes on a store of the test's own, with registered
//! workspaces under a temp home. Each refusal is the server's, whatever the
//! CLI sent.

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::{json, Value};

use k2_mpc_base::store::DocStore;

use super::caller::{self, DocCaller};
use super::host::DocRights;
use super::routes::{Input, SHARE, SHARES, UNSHARE};
use super::share_route::{wider_refusal, wider_than, with_store, NOT_YOUR_SHARE, OTHER_WORKSPACE, WIDER_THAN_YOURS};
use crate::test_support::{Scratch, TempHome};

/// Dropped in field order: the store, then its folder, then the home.
struct Fx {
    store: DocStore,
    /// Three workspaces: `a` shares, `b` is shared with, `c` is neither.
    a: Ws,
    b: Ws,
    c: Ws,
    _scratch: Scratch,
    _home: TempHome,
}

struct Ws {
    id: String,
    root: PathBuf,
}

impl Fx {
    fn new() -> Fx {
        let home = TempHome::new();
        let scratch = Scratch::new();
        let store = DocStore::open(scratch.path().join("docs.redb")).expect("open the store");
        let ws = |label: &str| {
            let root = scratch.path().join(label);
            std::fs::create_dir_all(root.join("notes")).expect("workspace");
            let root = dunce::canonicalize(&root).expect("canonical root");
            let id = uuid::Uuid::new_v4().to_string();
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
                rusqlite::params![id, format!("share-{label}-{}", &id[..8]), root.to_string_lossy()],
            )
            .expect("register the workspace");
            Ws { id, root }
        };
        let (a, b, c) = (ws("a"), ws("b"), ws("c"));
        std::fs::write(a.root.join("notes/plan.md"), "# plan\n").expect("file");
        Fx { store, a, b, c, _scratch: scratch, _home: home }
    }

    fn call(&self, path: &str, caller: &DocCaller, params: &[(&str, &str)], body: Value) -> (String, Value) {
        let params: HashMap<String, String> = params.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let input = Input { params: &params, body };
        let r = with_store(path, caller, &input, &self.store);
        let v: Value = serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", r.body));
        (r.status.to_string(), v)
    }

    fn shares(&self, caller: &DocCaller, body: Value) -> Vec<Value> {
        let (st, v) = self.call(SHARES, caller, &[], body);
        assert!(st.starts_with("200"), "{st}: {v}");
        v["shares"].as_array().unwrap_or_else(|| panic!("no shares list: {v}")).clone()
    }
}

fn agent(ws: &Ws) -> DocCaller {
    DocCaller::Agent { project_id: ws.id.clone(), session: Some(format!("sess-{}", &ws.id[..8])) }
}

fn refused(st: &str, v: &Value, code: &str) {
    assert!(st.starts_with("403"), "{st}: {v}");
    assert_eq!(v["error"]["code"], json!(code), "{v}");
    assert_eq!(v["error"]["exit"], json!(3), "exit 3: {v}");
    let hint = v["error"]["hint"].as_str().unwrap_or_else(|| panic!("no hint: {v}"));
    assert!(!hint.contains('\n'), "one line: {hint}");
}

/// An agent shares a file of its own workspace on its own authority: read
/// only by default, then with --write (it holds edit there). The share
/// names the agent as who made it.
#[test]
fn an_agent_shares_its_own_file_read_only_then_with_write() {
    let fx = Fx::new();
    let me = agent(&fx.a);
    let (st, v) = fx.call(SHARE, &me, &[], json!({ "path": "notes/plan.md", "with": fx.b.id }));
    assert!(st.starts_with("200"), "an agent shares its own file: {st}: {v}");
    let s = &v["share"];
    assert_eq!((&s["owner"], &s["sharee"], &s["path"]), (&json!(fx.a.id), &json!(fx.b.id), &json!("notes/plan.md")), "{v}");
    assert_eq!((&s["write"], &s["history"], &s["comment"], &s["folder"]), (&json!(false), &json!(false), &json!(false), &json!(false)), "{v}");
    assert_eq!(s["by"], json!(format!("agent:{}", fx.a.id)), "{v}");

    let (st, v) = fx.call(SHARE, &me, &[], json!({ "workspace": fx.a.id, "path": "notes/plan.md", "with": fx.b.id, "write": true }));
    assert!(st.starts_with("200"), "--write, held: {st}: {v}");
    assert_eq!(v["share"]["write"], json!(true), "{v}");
    assert_eq!(v["replaced"]["write"], json!(false), "it replaced its own read-only share: {v}");

    let (st, v) = fx.call(SHARE, &me, &[], json!({ "path": "notes", "with": fx.b.id, "history": true, "comment": true }));
    assert!(st.starts_with("200"), "a folder, with history: {st}: {v}");
    assert_eq!((&v["share"]["folder"], &v["share"]["history"]), (&json!(true), &json!(true)), "{v}");
}

/// An agent can't share another workspace's file, by naming it in the body
/// or the query, or a workspace that doesn't exist; nothing is written.
#[test]
fn an_agent_cant_share_another_workspaces_file() {
    let fx = Fx::new();
    std::fs::write(fx.b.root.join("notes/theirs.md"), "x\n").expect("file");
    let me = agent(&fx.a);
    for (params, body) in [
        (vec![], json!({ "workspace": fx.b.id, "path": "notes/theirs.md", "with": fx.c.id })),
        (vec![], json!({ "workspace": fx.b.root.to_string_lossy(), "path": "notes/theirs.md", "with": fx.a.id })),
        (vec![("workspace", fx.b.id.as_str())], json!({ "path": "notes/theirs.md", "with": fx.c.id })),
        (vec![("workspace", fx.b.id.as_str())], json!({ "workspace": fx.a.id, "path": "notes/plan.md", "with": fx.c.id })),
        (vec![], json!({ "workspace": "no-such-workspace", "path": "notes/theirs.md", "with": fx.c.id })),
    ] {
        let (st, v) = fx.call(SHARE, &me, &params, body.clone());
        refused(&st, &v, OTHER_WORKSPACE);
        let (st, v) = fx.call(UNSHARE, &me, &params, body);
        refused(&st, &v, OTHER_WORKSPACE);
    }
    let (st, v) = fx.call(SHARE, &me, &[], json!({ "path": "/etc/passwd", "with": fx.b.id }));
    assert!(st.starts_with("400"), "an absolute path never leaves the workspace: {st}: {v}");
    let (st, v) = fx.call(SHARE, &me, &[], json!({ "path": "../b/notes/theirs.md", "with": fx.c.id }));
    assert!(st.starts_with("400"), "nor '..': {st}: {v}");
    assert!(fx.shares(&caller::owner(), json!({})).is_empty(), "nothing was shared");
}

/// A share is never wider than the agent's own rights: --write on a file
/// it can't edit (a .dwg while the CAD core is on) is refused, and so is
/// --history or --comment it doesn't hold; nothing is written.
#[test]
fn an_agent_cant_share_rights_it_lacks() {
    // The core switches are the process's: the mirror lock first (as the
    // cores' own tests take it), then the home.
    let _m = super::cores::tests::mirror_lock();
    let fx = Fx::new();
    super::cores::tests::all_off();
    super::cores::set_for_test("cad", true);
    std::fs::write(fx.a.root.join("notes/site.dwg"), b"AC1032 drawing").expect("drawing");
    let me = agent(&fx.a);
    let (st, v) = fx.call(SHARE, &me, &[], json!({ "path": "notes/site.dwg", "with": fx.b.id, "write": true }));
    refused(&st, &v, WIDER_THAN_YOURS);
    let hint = v["error"]["hint"].as_str().expect("hint");
    assert_eq!(
        hint,
        "you can't share notes/site.dwg with --write: you don't have edit there yourself, and a share is never wider than your own rights"
    );
    assert!(fx.shares(&me, json!({})).is_empty(), "nothing was shared");
    let (st, v) = fx.call(SHARE, &me, &[], json!({ "path": "notes/site.dwg", "with": fx.b.id, "history": true }));
    assert!(st.starts_with("200"), "read-only with history, which it holds: {st}: {v}");
    super::cores::tests::all_off();

    // History and comment, which no path of its own takes from an agent
    // today: the same check on the rights it has.
    let no_history = DocRights { read: true, edit: true, history: false, owner: false, comment: false };
    let (flags, rights) = wider_than(no_history, false, true, false).expect("--history it lacks");
    assert_eq!((flags.as_slice(), rights.as_slice()), (["--history"].as_slice(), ["history"].as_slice()));
    let read_only = DocRights { read: true, edit: false, history: false, owner: false, comment: false };
    let (flags, rights) = wider_than(read_only, true, true, true).expect("all three");
    assert_eq!(flags, ["--write", "--history"], "--comment rides --write");
    assert_eq!(rights, ["edit", "history"]);
    assert_eq!(wider_than(read_only, false, false, true).map(|(f, _)| f), Some(vec!["--comment"]));
    assert_eq!(wider_than(DocRights::FULL, true, true, true), None, "its own workspace: everything");
    let r = wider_refusal("notes/a.md", &["--write", "--history"], &["edit", "history"]);
    assert!(r.status.starts_with("403"), "{}", r.status);
    assert!(
        r.body.contains("you can't share notes/a.md with --write and --history: you don't have edit and history there yourself"),
        "{}",
        r.body
    );
}

/// The share shows in `doc shares` for both workspaces: their people (the
/// owner, by either workspace), the sharing agent and the agent it was
/// shared with; a third workspace's agent doesn't see it.
#[test]
fn an_agents_share_shows_for_both_workspaces() {
    let fx = Fx::new();
    let (st, v) = fx.call(SHARE, &agent(&fx.a), &[], json!({ "path": "notes/plan.md", "with": fx.b.id }));
    assert!(st.starts_with("200"), "{st}: {v}");
    let owner = caller::owner();
    let paths = |rows: Vec<Value>| rows.iter().map(|s| s["path"].as_str().expect("path").to_string()).collect::<Vec<_>>();
    assert_eq!(paths(fx.shares(&owner, json!({ "workspace": fx.a.id }))), ["notes/plan.md"], "out of a");
    assert_eq!(paths(fx.shares(&owner, json!({ "workspace": fx.b.id }))), ["notes/plan.md"], "into b");
    assert_eq!(paths(fx.shares(&owner, json!({ "workspace": fx.b.id, "with": fx.a.id }))), ["notes/plan.md"], "the pair");
    assert_eq!(paths(fx.shares(&owner, json!({}))), ["notes/plan.md"], "every share");
    assert_eq!(paths(fx.shares(&agent(&fx.a), json!({}))), ["notes/plan.md"], "the agent that shared it");
    assert_eq!(paths(fx.shares(&agent(&fx.b), json!({}))), ["notes/plan.md"], "the agent it was shared with");
    assert!(fx.shares(&agent(&fx.c), json!({})).is_empty(), "a third workspace sees nothing");
    assert!(fx.shares(&owner, json!({ "workspace": fx.c.id })).is_empty());
    let (st, v) = fx.call(SHARES, &agent(&fx.c), &[], json!({ "workspace": fx.a.id }));
    refused(&st, &v, OTHER_WORKSPACE);
}

/// The owner takes back an agent's share. An agent takes back or changes
/// only the shares it made: not a person's at its own path, and never
/// another workspace's.
#[test]
fn an_owner_revokes_an_agents_share_and_an_agent_only_its_own() {
    let fx = Fx::new();
    let me = agent(&fx.a);
    let owner = caller::owner();
    let share = json!({ "path": "notes/plan.md", "with": fx.b.id });
    assert!(fx.call(SHARE, &me, &[], share.clone()).0.starts_with("200"));
    let (st, v) = fx.call(UNSHARE, &agent(&fx.b), &[], json!({ "workspace": fx.a.id, "path": "notes/plan.md", "with": fx.b.id }));
    refused(&st, &v, OTHER_WORKSPACE);
    let (st, v) = fx.call(UNSHARE, &owner, &[], json!({ "workspace": fx.a.id, "path": "notes/plan.md", "with": fx.b.id }));
    assert!(st.starts_with("200"), "the owner revokes it: {st}: {v}");
    assert_eq!(v["removed"]["by"], json!(format!("agent:{}", fx.a.id)), "{v}");
    assert!(fx.shares(&owner, json!({})).is_empty(), "gone");

    // A person's share at the agent's own path: the agent can't take it
    // back, nor change it by sharing the same path again.
    let (st, v) = fx.call(SHARE, &owner, &[], json!({ "workspace": fx.a.id, "path": "notes/plan.md", "with": fx.b.id, "write": true }));
    assert!(st.starts_with("200"), "{st}: {v}");
    let (st, v) = fx.call(UNSHARE, &me, &[], share.clone());
    refused(&st, &v, NOT_YOUR_SHARE);
    let (st, v) = fx.call(SHARE, &me, &[], share.clone());
    refused(&st, &v, NOT_YOUR_SHARE);
    let rows = fx.shares(&owner, json!({}));
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!((&rows[0]["by"], &rows[0]["write"]), (&json!("person:owner"), &json!(true)), "the person's share stands as it was");

    // Its own share: it takes it back.
    let (st, v) = fx.call(SHARE, &me, &[], json!({ "path": "notes", "with": fx.c.id }));
    assert!(st.starts_with("200"), "{st}: {v}");
    let (st, v) = fx.call(UNSHARE, &me, &[], json!({ "path": "notes", "with": fx.c.id }));
    assert!(st.starts_with("200"), "its own share: {st}: {v}");
    let (st, v) = fx.call(UNSHARE, &me, &[], json!({ "path": "notes", "with": fx.c.id }));
    assert!(st.starts_with("404"), "already gone: {st}: {v}");
}

/// Every agent share and unshare is an Access Audit line naming the agent
/// (its pid), its workspace and its session.
#[test]
fn an_agents_share_and_unshare_are_attributed_in_the_audit() {
    let fx = Fx::new();
    let me = agent(&fx.a);
    let body = json!({ "path": "notes/plan.md", "with": fx.b.id, "comment": true });
    assert!(fx.call(SHARE, &me, &[], body.clone()).0.starts_with("200"));
    assert!(fx.call(UNSHARE, &me, &[], body).0.starts_with("200"));
    let lines = k2_core::auth_audit::read_all().expect("read the audit");
    let pid = format!("agent:{}", fx.a.id);
    let session = format!("session=sess-{}", &fx.a.id[..8]);
    for event in ["doc-share", "doc-unshare"] {
        let line = lines
            .iter()
            .rev()
            .find(|l| l["event"] == json!(event) && l["user"] == json!(pid))
            .unwrap_or_else(|| panic!("no {event} line by {pid}: {lines:?}"));
        let outcome = line["outcome"].as_str().expect("outcome");
        assert!(outcome.starts_with(&format!("{}:notes/plan.md with={}", fx.a.id, fx.b.id)), "{outcome}");
        assert!(outcome.contains(&format!("agent_workspace=share-a-{}", &fx.a.id[..8])), "its workspace: {outcome}");
        assert!(outcome.contains(&session), "its session: {outcome}");
    }
}
