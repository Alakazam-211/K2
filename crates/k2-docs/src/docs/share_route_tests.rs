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
use super::share_route::{wider_refusal, wider_than, with_store, NOT_YOUR_SHARE, OTHER_WORKSPACE, PROTECTED_PATH, WIDER_THAN_YOURS};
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

/// An agent never shares its own setup under `.k2/` writable (nor the
/// whole workspace, which holds it), and never shares a secrets folder at
/// all; read-only shares of `.k2/agent` are fine. These walls are an
/// agent's, not a person's.
#[test]
fn an_agent_never_shares_its_setup_writable_or_secrets_at_all() {
    let fx = Fx::new();
    let a = &fx.a.root;
    std::fs::create_dir_all(a.join(".k2/agent")).expect("agent folder");
    std::fs::write(a.join(".k2/agent/ROLE.md"), "# role\n").expect("role");
    std::fs::create_dir_all(a.join(".k2/secrets")).expect("secrets");
    std::fs::write(a.join(".k2/secrets/token.txt"), "x\n").expect("a secret");
    std::fs::create_dir_all(a.join(".ssh")).expect("ssh");
    let me = agent(&fx.a);
    let with = fx.b.id.as_str();

    let (st, v) = fx.call(SHARE, &me, &[], json!({ "path": ".k2/agent/ROLE.md", "with": with, "write": true }));
    refused(&st, &v, PROTECTED_PATH);
    assert_eq!(
        v["error"]["hint"],
        json!(".k2/agent/ROLE.md is under .k2/, which holds the agent's own setup; share it read-only, or share the files you mean"),
        "{v}"
    );
    // The folder itself, the whole .k2/, and the whole workspace (it holds .k2/).
    for path in [".k2/agent", ".k2", "", "."] {
        let (st, v) = fx.call(SHARE, &me, &[], json!({ "path": path, "with": with, "write": true }));
        refused(&st, &v, PROTECTED_PATH);
    }
    let (st, v) = fx.call(SHARE, &me, &[], json!({ "path": ".k2/agent", "with": with }));
    assert!(st.starts_with("200"), "a read-only share of .k2/agent: {st}: {v}");
    let (st, v) = fx.call(SHARE, &me, &[], json!({ "path": ".k2/agent/ROLE.md", "with": with, "comment": true }));
    assert!(st.starts_with("200"), "read-only with comments: {st}: {v}");

    for path in [".k2/secrets", ".k2/secrets/token.txt", ".ssh"] {
        for write in [false, true] {
            let (st, v) = fx.call(SHARE, &me, &[], json!({ "path": path, "with": with, "write": write }));
            refused(&st, &v, PROTECTED_PATH);
            assert!(v["error"]["hint"].as_str().is_some_and(|h| h.ends_with("holds secrets or private files; it is never shared")), "{v}");
        }
    }
    let shared: Vec<String> = fx.shares(&me, json!({})).iter().map(|s| s["path"].as_str().expect("path").to_string()).collect();
    assert_eq!(shared.len(), 2, "only the two read-only shares: {shared:?}");

    // The walls are an agent's: a person shares these.
    let owner = caller::owner();
    for body in [
        json!({ "workspace": fx.a.id, "path": ".k2/agent/ROLE.md", "with": fx.c.id, "write": true }),
        json!({ "workspace": fx.a.id, "path": "", "with": fx.c.id, "write": true }),
        json!({ "workspace": fx.a.id, "path": ".k2/secrets", "with": fx.c.id }),
    ] {
        let (st, v) = fx.call(SHARE, &owner, &[], body.clone());
        assert!(st.starts_with("200"), "a person isn't held to them: {body}: {st}: {v}");
    }
}

/// A share never reaches a secret path, whoever made it and
/// whatever folder it names. Through a person's read-only share of the
/// whole workspace, and an agent's of `.k2/`, the other side reads
/// `.k2/secrets/**` and `.ssh/**` as no file at all (and the kit's own
/// rights say no read), while the other files in the same share read.
#[test]
fn a_share_never_reaches_secrets_but_the_rest_reads() {
    let fx = Fx::new();
    let a = &fx.a.root;
    for (rel, body) in [(".k2/secrets/token.txt", "t\n"), (".ssh/config", "Host x\n"), (".k2/agent/ROLE.md", "# role\n")] {
        let p = a.join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(&p, body).expect("file");
    }
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for other in [&fx.b.id, &fx.c.id] {
            k2_core::db::schema::WorkspaceRelation::create(&conn, &uuid::Uuid::new_v4().to_string(), &fx.a.id, other, "connection")
                .expect("connect the workspaces");
        }
    }
    let owner = caller::owner();
    let (st, v) = fx.call(SHARE, &owner, &[], json!({ "workspace": fx.a.id, "path": "", "with": fx.b.id }));
    assert!(st.starts_with("200"), "a person shares the whole workspace read-only: {st}: {v}");
    let (st, v) = fx.call(SHARE, &agent(&fx.a), &[], json!({ "path": ".k2", "with": fx.c.id }));
    assert!(st.starts_with("200"), "an agent shares .k2 read-only: {st}: {v}");

    // What the other side may read, as every docs route asks it (and the kit).
    let reads = |reader: &Ws, rel: &str| -> Result<bool, String> {
        let me = agent(reader);
        let t = super::target::resolve(Some(&fx.a.id), rel, me.default_workspace()).map_err(|r| format!("{} {}", r.status, r.code))?;
        let kit = super::host::rights_for(&me.pid(), &t.key(), Some(&fx.store)).read;
        match super::routes::rights_or_refusal(&me, &t, Some(&fx.a.id), Some(&fx.store)) {
            Ok(r) => {
                assert_eq!(r.read, kit, "{rel}: the routes and the kit agree");
                Ok(r.read)
            }
            Err(resp) => {
                assert!(!kit, "{rel}: refused by the route, refused by the kit");
                let v: Value = serde_json::from_str(&resp.body).expect("json");
                Err(format!("{} {}", resp.status, v["error"]["code"].as_str().expect("code")))
            }
        }
    };
    for (reader, what) in [(&fx.b, "the person's whole-workspace share"), (&fx.c, "the agent's .k2 share")] {
        assert_eq!(reads(reader, ".k2/secrets/token.txt"), Err("404 Not Found file_not_found".into()), "{what}: no such file through a share");
        let ssh = reads(reader, ".ssh/config");
        assert!(matches!(&ssh, Err(e) if e.starts_with("404") || e.starts_with("422")), "{what}: .ssh never reads: {ssh:?}");
        assert_eq!(reads(reader, ".k2/agent/ROLE.md"), Ok(true), "{what}: the rest of the share reads");
    }
    assert_eq!(reads(&fx.b, "notes/plan.md"), Ok(true), "a normal file in the whole-workspace share");
    let outside = reads(&fx.c, "notes/plan.md");
    assert!(matches!(&outside, Err(e) if e.contains("doc_not_shared")), "outside the .k2 share: {outside:?}");
    // The share rows themselves never cover a secret path (what any listing
    // through a share asks).
    let rows = fx.shares(&owner, json!({ "workspace": fx.a.id }));
    for row in &rows {
        let s: super::shares::Share = serde_json::from_value(row.clone()).expect("a share");
        for secret in [".k2/secrets/token.txt", ".k2/secrets", ".ssh/config"] {
            assert!(!s.covers(secret), "{}: covers {secret}", s.path);
        }
        assert!(s.covers(".k2/agent/ROLE.md"), "{}", s.path);
    }
}

/// The rule that no share reaches a secret path holds for the
/// secret FOLDERS themselves too (`.ssh`, `.aws`, `.gnupg`, `.kube`,
/// `.auth`, at any depth), so a share row never covers one and an agent's
/// share of one is refused.
#[test]
fn a_secret_folder_is_never_shared_or_covered() {
    let fx = Fx::new();
    for folder in [".ssh", ".aws", ".gnupg", ".kube", ".auth", "sub/.ssh"] {
        assert!(super::shares::never_shared(folder), "{folder}");
        let whole = super::shares::Share {
            owner: "a".into(),
            sharee: "b".into(),
            path: String::new(),
            folder: true,
            write: false,
            history: false,
            comment: false,
            by: "person:owner".into(),
            at_ms: 1,
        };
        assert!(!whole.covers(folder), "{folder}: a whole-workspace share never covers it");
        std::fs::create_dir_all(fx.a.root.join(folder)).expect("folder");
        let (st, v) = fx.call(SHARE, &agent(&fx.a), &[], json!({ "path": folder, "with": fx.b.id }));
        refused(&st, &v, PROTECTED_PATH);
    }
}

fn connect(a: &str, b: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::WorkspaceRelation::create(&conn, &uuid::Uuid::new_v4().to_string(), a, b, "connection").expect("connect the workspaces");
}

/// Through a share, an existing secret answers exactly as a
/// missing file does (the same status and body, word for word): nothing
/// about it (that it exists, its kind, its size, a credential in it) is
/// read before the answer. Asked through the docs route itself.
#[test]
fn an_existing_secret_answers_exactly_as_a_missing_file() {
    let fx = Fx::new();
    connect(&fx.a.id, &fx.b.id);
    let owner = caller::owner();
    let (st, v) = fx.call(SHARE, &owner, &[], json!({ "workspace": fx.a.id, "path": "", "with": fx.b.id }));
    assert!(st.starts_with("200"), "a person shares the whole workspace: {st}: {v}");
    let me = agent(&fx.b);
    let ask = |rel: &str| {
        let params: HashMap<String, String> = [("workspace".to_string(), fx.a.id.clone()), ("path".to_string(), rel.to_string())].into();
        let r = super::routes::handle("GET", super::routes::READ, &params, b"", &me);
        (r.status, r.body)
    };
    let a = &fx.a.root;
    let big = "x".repeat((40 << 20) + 1);
    for (rel, body) in [
        (".k2/secrets/token.txt", concat!("aws_secret_access_key = AKIA", "ABCDEFGHIJKLMNOP\n").to_string()),
        (".ssh/config", "Host x\n".to_string()),
        (".env", "PASSWORD=hunter2\n".to_string()),
        (".k2/secrets/big.bin", big),
    ] {
        let p = a.join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(&p, body).expect("the secret");
        let there = ask(rel);
        std::fs::remove_file(&p).expect("remove it");
        let gone = ask(rel);
        assert_eq!(there, gone, "{rel}: an existing secret answers as a missing one");
        assert!(gone.0.starts_with("404"), "{rel}: {gone:?}");
    }
    // A folder of secrets, as a path: the same as a missing one.
    std::fs::create_dir_all(a.join(".k2/secrets/sub")).expect("a folder");
    let there = ask(".k2/secrets/sub");
    std::fs::remove_dir_all(a.join(".k2/secrets/sub")).expect("remove it");
    assert_eq!(there, ask(".k2/secrets/sub"), "a secrets folder answers the same whether present or absent");
    // Not connected: refused before the disk too, the same either way.
    let stranger = agent(&fx.c);
    let ask_c = |rel: &str| {
        let params: HashMap<String, String> = [("workspace".to_string(), fx.a.id.clone()), ("path".to_string(), rel.to_string())].into();
        let r = super::routes::handle("GET", super::routes::READ, &params, b"", &stranger);
        (r.status, r.body)
    };
    let there = ask_c("notes/plan.md");
    assert!(there.0.starts_with("403") && there.1.contains("not_connected"), "{there:?}");
    assert_eq!(there, ask_c("notes/no-such.md"), "not connected: the same whether the file exists");
}

/// A workspace nested inside another owns its files, whichever
/// root reaches them. The outer workspace can't share it (nested_workspace),
/// and a relative path through the outer one is the inner workspace's file
/// (its key, its rights): an outer share of a folder above it reaches
/// neither its private folder's setup nor its secrets.
#[test]
fn a_nested_workspace_is_never_reached_through_the_outer_ones_share() {
    let fx = Fx::new();
    let inner_root = fx.a.root.join("sub/ws_inner");
    for (rel, body) in [(".k2/agent/ROLE.md", "# role\n"), (".k2/secrets/t.txt", "t\n"), ("notes/x.md", "x\n")] {
        let p = inner_root.join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(&p, body).expect("file");
    }
    let inner_root = dunce::canonicalize(&inner_root).expect("canonical");
    let inner = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
            rusqlite::params![inner, format!("share-inner-{}", &inner[..8]), inner_root.to_string_lossy()],
        )
        .expect("register the nested workspace");
    }
    connect(&fx.a.id, &fx.c.id);
    let owner = caller::owner();
    for (caller, body) in [
        (&owner, json!({ "workspace": fx.a.id, "path": "sub/ws_inner", "with": fx.c.id, "write": true })),
        (&owner, json!({ "workspace": fx.a.id, "path": "sub/ws_inner/notes/x.md", "with": fx.c.id })),
    ] {
        let (st, v) = fx.call(SHARE, caller, &[], body.clone());
        assert!(st.starts_with("422"), "{body}: {st}: {v}");
        assert_eq!(v["error"]["code"], json!("nested_workspace"), "{v}");
    }
    let me = agent(&fx.a);
    let (st, v) = fx.call(SHARE, &me, &[], json!({ "path": "sub/ws_inner/notes", "with": fx.c.id }));
    assert!(st.starts_with("422") && v["error"]["code"] == json!("nested_workspace"), "an agent too: {st}: {v}");
    // A person's write share of the folder above it: still the outer
    // workspace's to give, but it reaches nothing of the inner one's.
    let (st, v) = fx.call(SHARE, &owner, &[], json!({ "workspace": fx.a.id, "path": "sub", "with": fx.c.id, "write": true }));
    assert!(st.starts_with("200"), "{st}: {v}");
    let c = agent(&fx.c);
    for rel in ["sub/ws_inner/.k2/agent/ROLE.md", "sub/ws_inner/notes/x.md"] {
        // Keyed as a person resolves it: the nested workspace's file.
        let t = super::target::resolve(Some(&fx.a.id), rel, None).unwrap_or_else(|r| panic!("{rel}: {r:?}"));
        assert_eq!(t.project_id, inner, "{rel}: the nested workspace's file");
        assert_eq!(t.root, inner_root, "{rel}");
        assert!(!t.rel.starts_with("sub/"), "{rel}: keyed inside the nested workspace: {}", t.rel);
        let kit = super::host::rights_for(&c.pid(), &t.key(), Some(&fx.store));
        assert!(!kit.read && !kit.edit, "{rel}: the outer share gives nothing in the nested workspace: {kit:?}");
        assert!(super::routes::rights_or_refusal(&c, &t, Some(&fx.a.id), Some(&fx.store)).is_err(), "{rel}");
        // The agent itself is refused at resolve (`cross_backstop`): the
        // nested workspace isn't connected to it.
        let e = super::target::resolve(Some(&fx.a.id), rel, c.default_workspace()).expect_err(rel);
        assert_eq!(e.code, "not_connected", "{rel}: {e:?}");
    }
    let params: HashMap<String, String> = [("workspace".to_string(), fx.a.id.clone()), ("path".to_string(), "sub/ws_inner/.k2/secrets/t.txt".to_string())].into();
    let r = super::routes::handle("GET", super::routes::READ, &params, b"", &c);
    assert!(r.status.starts_with("403") && r.body.contains("not_connected"), "the nested workspace isn't connected: {} {}", r.status, r.body);
}

/// A workspace registered inside `fx.a` at `sub/ws_inner`, with its own
/// `.k2/agent/ROLE.md`, `.k2/secrets/t.txt` and `notes/x.md`: (id, root).
fn nested_inner(fx: &Fx) -> (String, PathBuf) {
    let root = fx.a.root.join("sub/ws_inner");
    for (rel, body) in [(".k2/agent/ROLE.md", "# role\n"), (".k2/secrets/t.txt", "t\n"), ("notes/x.md", "x\n")] {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(&p, body).expect("file");
    }
    let root = dunce::canonicalize(&root).expect("canonical");
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
        rusqlite::params![id, format!("share-inner-{}", &id[..8]), root.to_string_lossy()],
    )
    .expect("register the nested workspace");
    (id, root)
}

/// Nothing writes into a nested workspace through the
/// outer one. A Board file made in one of its folders is its file (its
/// rights); `doc mv` from the outer workspace into it is refused; an
/// agent's `doc new` there is another workspace's (refused before anything
/// is written).
#[test]
fn nothing_writes_into_a_nested_workspace_through_the_outer_one() {
    let fx = Fx::new();
    let (inner, inner_root) = nested_inner(&fx);
    connect(&fx.a.id, &fx.c.id);
    let c = agent(&fx.c);
    let folder = super::target::board_folder(Some(&fx.a.id), "sub/ws_inner/.k2/agent", c.default_workspace()).expect("a folder");
    assert_eq!(folder.project_id, inner, "a board made there is the nested workspace's");
    assert_eq!(folder.root, inner_root);
    assert!(!super::host::rights_for(&c.pid(), &folder.key(), Some(&fx.store)).edit, "and an outer share gives no edit there");

    let src = super::target::resolve(Some(&fx.a.id), "notes/plan.md", None).expect("the outer workspace's file");
    for to in ["sub/ws_inner/.k2/agent/extra.md", "sub/ws_inner/notes/moved.md"] {
        let e = super::target::resolve_new(&src, to).expect_err(to);
        assert_eq!(e.code, "nested_workspace", "{to}: {e:?}");
    }
    let me = agent(&fx.a);
    let body = json!({ "path": "sub/ws_inner/notes/new.md" }).to_string();
    let r = super::routes::handle("POST", super::agent_live::NEW, &HashMap::new(), body.as_bytes(), &me);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert!(r.status.starts_with("403"), "{} {}", r.status, r.body);
    assert_eq!(v["error"]["code"], json!(super::agent_live::OTHER_WORKSPACE), "{v}");
    assert!(!inner_root.join("notes/new.md").exists(), "nothing was written");
}

/// GET /cli/docs/read as `who`, on `path` (in `workspace` when given).
#[cfg(unix)]
fn read_as(who: &DocCaller, workspace: Option<&str>, path: &str) -> (String, String) {
    let mut params: HashMap<String, String> = [("path".to_string(), path.to_string())].into();
    if let Some(w) = workspace {
        params.insert("workspace".into(), w.to_string());
    }
    let r = super::routes::handle("GET", super::routes::READ, &params, b"", who);
    (r.status.to_string(), r.body)
}

/// `/../<abs>` and a symlinked prefix are
/// placed as the file they reach; an existing secret answers word for word
/// as a missing one, through a share (connected) and without (not
/// connected, before the disk says whether it exists).
#[cfg(unix)]
#[test]
fn a_spelled_around_path_answers_as_a_missing_file() {
    let fx = Fx::new();
    connect(&fx.a.id, &fx.b.id);
    let (st, v) = fx.call(SHARE, &caller::owner(), &[], json!({ "workspace": fx.a.id, "path": "", "with": fx.b.id }));
    assert!(st.starts_with("200"), "{st}: {v}");
    let link = fx._scratch.path().join("link-to-a");
    std::os::unix::fs::symlink(&fx.a.root, &link).expect("a symlink to the workspace");
    let secret = fx.a.root.join(".k2/secrets/token.txt");
    std::fs::create_dir_all(secret.parent().expect("parent")).expect("mkdir");
    let spellings = [
        format!("/..{}", secret.display()),
        format!("/../..{}", secret.display()),
        link.join(".k2/secrets/token.txt").to_string_lossy().into_owned(),
    ];
    for who in [agent(&fx.b), agent(&fx.c)] {
        for path in &spellings {
            std::fs::write(&secret, concat!("aws_secret_access_key = AKIA", "ABCDEFGHIJKLMNOP\n")).expect("the secret");
            let there = read_as(&who, None, path);
            std::fs::remove_file(&secret).expect("remove it");
            let gone = read_as(&who, None, path);
            assert_eq!(there, gone, "{path}: an existing secret answers as a missing one");
            assert!(gone.0.starts_with("404") || gone.1.contains("not_connected"), "{path}: {gone:?}");
        }
    }
    let stranger = read_as(&agent(&fx.c), None, &spellings[2]);
    assert!(stranger.0.starts_with("403") && stranger.1.contains("not_connected"), "not connected, through the symlink: {stranger:?}");
}

/// `doc view --out` (render) and `doc open --for`
/// on another workspace's file are refused before the disk is read: the
/// same answer whether the file exists.
#[test]
fn render_and_open_for_refuse_another_workspaces_file_before_the_disk() {
    let fx = Fx::new();
    connect(&fx.a.id, &fx.b.id);
    let secret = fx.a.root.join(".k2/secrets/token.txt");
    std::fs::create_dir_all(secret.parent().expect("parent")).expect("mkdir");
    let me = agent(&fx.b);
    let ask = |method: &str, route: &str, path: &str| {
        let (params, body) = if method == "GET" {
            ([("path".to_string(), path.to_string())].into(), String::new())
        } else {
            (HashMap::new(), json!({ "path": path, "for": "owner" }).to_string())
        };
        let r = super::routes::handle(method, route, &params, body.as_bytes(), &me);
        (r.status.to_string(), r.body)
    };
    for (method, route) in [("GET", super::agent_live::RENDER), ("POST", super::agent_live::OPEN_FOR)] {
        for path in [secret.to_string_lossy().into_owned(), fx.a.root.join("notes/plan.md").to_string_lossy().into_owned()] {
            let existed = std::path::Path::new(&path).exists();
            std::fs::write(&path, "x\n").expect("the file");
            let there = ask(method, route, &path);
            std::fs::remove_file(&path).expect("remove it");
            let gone = ask(method, route, &path);
            if existed {
                std::fs::write(&path, "# plan\n").expect("put it back");
            }
            assert_eq!(there, gone, "{route} {path}: the same whether it exists");
            assert!(there.0.starts_with("403") && there.1.contains(super::agent_live::OTHER_WORKSPACE), "{route} {path}: {there:?}");
        }
    }
}

/// Render and open-for through a symlinked prefix into
/// a CONNECTED workspace (a spelling the request alone can't place) are
/// refused as another workspace's before anything about the file is read:
/// an ordinary file, one over the size cap, a folder and a missing path all
/// answer word for word the same (no metadata, deny scan, size or kind).
#[cfg(unix)]
#[test]
fn render_and_open_for_through_a_symlink_never_read_the_file() {
    let fx = Fx::new();
    connect(&fx.a.id, &fx.b.id);
    let link = fx._scratch.path().join("link-to-a");
    std::os::unix::fs::symlink(&fx.a.root, &link).expect("a symlink to the workspace");
    let me = agent(&fx.b);
    let ask = |method: &str, route: &str, path: &str| {
        let (params, body) = if method == "GET" {
            ([("path".to_string(), path.to_string())].into(), String::new())
        } else {
            (HashMap::new(), json!({ "path": path, "for": "owner" }).to_string())
        };
        let r = super::routes::handle(method, route, &params, body.as_bytes(), &me);
        (r.status.to_string(), r.body)
    };
    let big = "x".repeat((40 << 20) + 1);
    type Make = Box<dyn Fn(&std::path::Path)>;
    let kinds: Vec<(&str, Make, Make)> = vec![
        ("notes/view.md", Box::new(|p: &std::path::Path| std::fs::write(p, "# v\n").expect("file")), Box::new(|p: &std::path::Path| std::fs::remove_file(p).expect("rm"))),
        ("notes/big.md", Box::new(move |p: &std::path::Path| std::fs::write(p, &big).expect("big")), Box::new(|p: &std::path::Path| std::fs::remove_file(p).expect("rm"))),
        ("notes/a-folder", Box::new(|p: &std::path::Path| std::fs::create_dir_all(p).expect("dir")), Box::new(|p: &std::path::Path| std::fs::remove_dir_all(p).expect("rm"))),
        ("notes/creds.txt", Box::new(|p: &std::path::Path| std::fs::write(p, concat!("aws_secret_access_key = AKIA", "ABCDEFGHIJKLMNOP\n")).expect("creds")), Box::new(|p: &std::path::Path| std::fs::remove_file(p).expect("rm"))),
    ];
    for (method, route) in [("GET", super::agent_live::RENDER), ("POST", super::agent_live::OPEN_FOR)] {
        for (rel, make, unmake) in &kinds {
            let real = fx.a.root.join(rel);
            let spelled = link.join(rel).to_string_lossy().into_owned();
            make(&real);
            let there = ask(method, route, &spelled);
            unmake(&real);
            let gone = ask(method, route, &spelled);
            assert_eq!(there, gone, "{route} {rel}: the same whether it exists, and whatever it is");
            assert!(there.0.starts_with("403") && there.1.contains(super::agent_live::OTHER_WORKSPACE), "{route} {rel}: {there:?}");
        }
    }
}
