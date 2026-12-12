//! The edit verbs inside the kit, on a blob doc through `BlobSession::run_tool`: each lands as
//! one version with its word, its dry run stores nothing and previews the digest the real run
//! stores, an agent's verb lands while its whole-file write is refused, two agents' calls from
//! one version land or refuse per node, `--base` and the outside-save merge agree on what overlaps, and a
//! person's app saving over an agent's verb merges when the kit knows what the app opened.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use k2_mpc_base::blob::{BlobConfig, BlobStore};
use k2_mpc_base::errors::Value;
use k2_mpc_base::index::{Digest, IndexStatus};
use k2_mpc_base::session::{
    AuditEvent, BatchCall, BlobMerge, BlobPack, BlobSession, BlobWriteOptions, ClaimPolicy, Config,
    ConnId, DiskCheck, Host, OpenedAt, Participant, ParticipantKind, RevertWhat, Rights,
    SessionError, SessionManager, Stay,
};
use k2_mpc_base::store::{DocKey, DocStore, VersionId};
use k2_mpc_base::tools::{ToolOptions, ToolOutput};
use k2_mpc_dxf::testgen::{self, Ver};
use k2_mpc_dxf::DxfPack;

struct TestHost {
    rights: Mutex<HashMap<String, Rights>>,
}

impl Host for TestHost {
    fn rights(&self, who: &Participant, _key: &DocKey) -> Rights {
        self.rights
            .lock()
            .unwrap()
            .get(&who.pid)
            .copied()
            .unwrap_or(Rights::none())
    }
    fn now_ms(&self) -> u64 {
        1_000_000
    }
    fn on_event(&self, _ev: &AuditEvent) {}
}

struct Fx {
    dir: PathBuf,
    host: Arc<TestHost>,
    mgr: SessionManager,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn fx(tag: &str) -> Fx {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2cad-edit-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("ws")).unwrap();
    let host = Arc::new(TestHost {
        rights: Mutex::new(HashMap::new()),
    });
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let blobs = Arc::new(
        BlobStore::open(
            store.clone(),
            dir.join("blobs"),
            BlobConfig::default(),
            Arc::new(|| 1_000_000),
        )
        .unwrap(),
    );
    let mut c = Config::default();
    c.edit_rate_per_s = 1_000_000;
    c.edit_burst = 1_000_000;
    let mgr = SessionManager::new(store, host.clone(), c).with_blob_store(blobs);
    Fx { dir, host, mgr }
}

fn key(p: &str) -> DocKey {
    DocKey {
        space: "ws".into(),
        path: p.into(),
    }
}

fn index(s: &BlobSession) {
    if let Some(j) = s.index_job(None).unwrap() {
        j.run().expect("the index job records");
    }
}

impl Fx {
    fn open(&self, path: &str, bytes: &[u8]) -> Arc<BlobSession> {
        let s = self
            .mgr
            .open_blob(
                Arc::new(DxfPack) as Arc<dyn BlobPack>,
                &key(path),
                Some(&mut &bytes[..]),
            )
            .unwrap();
        index(&s);
        s
    }
    fn ws(&self) -> PathBuf {
        self.dir.join("ws")
    }
    fn open_file(&self, name: &str, bytes: &[u8]) -> Arc<BlobSession> {
        let path = self.ws().join(name);
        std::fs::write(&path, bytes).unwrap();
        let s = self
            .mgr
            .open_blob_file(
                Arc::new(DxfPack) as Arc<dyn BlobPack>,
                &key(name),
                &path,
                &self.ws(),
            )
            .unwrap();
        index(&s);
        s
    }
    fn join(&self, s: &BlobSession, pid: &str, kind: ParticipantKind) -> ConnId {
        self.host
            .rights
            .lock()
            .unwrap()
            .insert(pid.into(), Rights::full().with_owner(true));
        s.join(
            Participant::new(pid, pid, "#123456", kind, "cli"),
            Stay::Held,
        )
        .unwrap()
        .conn
    }
}

fn call_with(s: &BlobSession, c: ConnId, a: &[&str], opts: ToolOptions) -> ToolOutput {
    let argv: Vec<String> = a.iter().map(|x| (*x).to_owned()).collect();
    s.run_tool(c, &argv, &opts.result_json(true))
        .expect("with the result asked for, every outcome is a result")
}

fn call(s: &BlobSession, c: ConnId, a: &[&str]) -> ToolOutput {
    call_with(s, c, a, ToolOptions::new())
}

fn res(o: &ToolOutput) -> &Value {
    o.result().expect("a result")
}

fn get<'v>(v: &'v Value, path: &[&str]) -> &'v Value {
    static NULL: Value = Value::Null;
    path.iter().fold(v, |v, k| v.get(k).unwrap_or(&NULL))
}

fn err_id(o: &ToolOutput) -> Option<String> {
    get(res(o), &["error", "id"]).as_str().map(str::to_owned)
}

fn head(s: &BlobSession) -> VersionId {
    s.status().unwrap().version
}

fn bytes_at(s: &BlobSession, c: ConnId, v: VersionId) -> Vec<u8> {
    let mut r = s.read_version(c, v).unwrap();
    let mut out = Vec::new();
    r.reader.read_to_end(&mut out).unwrap();
    out
}

fn sha(b: &[u8]) -> String {
    let d = Digest::of(b);
    let mut s = "sha256:".to_owned();
    for x in d.as_bytes() {
        s.push_str(&format!("{x:02x}"));
    }
    s
}

/// `verb` and its arguments as argv words (a two-word verb is two words).
fn argv<'a>(verb: &'a str, args: &[&'a str]) -> Vec<&'a str> {
    let mut v: Vec<&str> = verb.split(' ').collect();
    v.extend_from_slice(args);
    v
}

/// verbs_through_the_kit: each edit verb lands as one version through run_tool, its word in the
/// result; its dry run makes nothing and previews the digest, and the real run with `--expect`
/// stores exactly those bytes; the kit's own check of the output (only the nodes the verb
/// declared) passes for every verb.
#[test]
pub fn verbs_through_the_kit() {
    let f = fx("kit");
    let b = testgen::edit_sampler(Ver::R2018).build();
    let s = f.open("plan.dxf", &b.bytes);
    let ann = f.join(&s, "ann", ParticipantKind::Person);
    let (dev, wall, lamp, arc) = (b.addr("dev"), b.addr("wall"), b.addr("lamp"), b.addr("arc"));
    let room = b.addr("room");
    let calls: Vec<(&str, Vec<&str>, &str)> = vec![
        (
            "entity move",
            vec![&wall, "--by", "1,2", "--unit", "mm"],
            "moved",
        ),
        (
            "attrib set",
            vec![&dev, "--tag", "DEVICE", "--value", "CAM-07"],
            "set",
        ),
        ("entity set", vec![&lamp, "--color", "5"], "changed"),
        (
            "entity add",
            vec![
                "polyline",
                "--points",
                "0,0;5,0;5,5",
                "--unit",
                "mm",
                "--layer",
                "E-DEV",
            ],
            "added",
        ),
        ("entity delete", vec![&arc], "deleted"),
        (
            "entity rotate",
            vec![&lamp, "--by", "90", "--about", "0,0", "--unit", "mm"],
            "rotated",
        ),
        (
            "entity scale",
            vec![&wall, "--factor", "2", "--about", "0,0", "--unit", "mm"],
            "scaled",
        ),
        (
            "block insert",
            vec![
                "--block",
                "TAGGED",
                "--at",
                "5,5",
                "--attr",
                "DEVICE=CAM-60",
                "--unit",
                "mm",
            ],
            "inserted",
        ),
        ("text set", vec![&room, "--value", "ROOM 303"], "edited"),
        // a layer added and drawn on, changed, and another renamed with what is on it
        (
            "layer add",
            vec!["A-DOOR", "--color", "4", "--lineweight", "25"],
            "added",
        ),
        (
            "entity add",
            vec![
                "circle", "--center", "3,3", "--radius", "2", "--unit", "mm", "--layer", "A-DOOR",
            ],
            "added",
        ),
        (
            "entity add",
            vec![
                "arc", "--center", "3,3", "--radius", "4", "--start", "0", "--end", "90", "--unit",
                "mm", "--layer", "A-DOOR",
            ],
            "added",
        ),
        ("layer set", vec!["A-DOOR", "--off", "--lock"], "changed"),
        ("layer rename", vec!["ANNO", "ANNOTATION"], "renamed"),
        ("layer rename", vec!["E-DEV", "E-DEVICE"], "renamed"),
    ];
    let mut n = 0;
    for (verb, args, word) in &calls {
        let v = head(&s);
        let mut dry = args.clone();
        dry.push("--dry-run");
        let o = call(&s, ann, &argv(verb, &dry));
        assert_eq!(
            (o.exit, get(res(&o), &["dry_run"]) == &Value::Bool(true)),
            (0, true),
            "verbs_through_the_kit: {verb} --dry-run: {}",
            res(&o).to_json()
        );
        assert_eq!(
            head(&s),
            v,
            "verbs_through_the_kit: a dry run makes no version"
        );
        let digest = get(res(&o), &["changed", "bytes", "after_digest"])
            .as_str()
            .expect("the previewed digest")
            .to_owned();
        let mut real = args.clone();
        real.extend(["--expect", digest.as_str()]);
        let o = call(&s, ann, &argv(verb, &real));
        assert_eq!(
            o.exit,
            0,
            "verbs_through_the_kit: {verb}: {}",
            res(&o).to_json()
        );
        assert_eq!(
            get(res(&o), &["changed", "word"]).as_str(),
            Some(*word),
            "verbs_through_the_kit: {verb}'s word"
        );
        let after = o.version_made().expect("a version");
        assert_eq!(
            sha(&bytes_at(&s, ann, after)),
            digest,
            "verbs_through_the_kit: {verb} stored the bytes its dry run previewed"
        );
        n += 1;
    }
    println!("verbs_through_the_kit: {n} verbs, each dry run then real");
}

/// person_edits_with_base: a person runs each edit verb as K2's viewer does, a dry run then the
/// real call, both with `--base` at the version they read and the real one with the dry run's
/// digest, while an agent holds the layer the entities are on: every call lands (a hold refuses
/// an agent only), stores the previewed bytes, and names the person's base.
#[test]
pub fn person_edits_with_base() {
    let f = fx("person");
    let b = testgen::edit_sampler(Ver::R2018).build();
    let s = f.open("plan.dxf", &b.bytes);
    let ann = f.join(&s, "ann", ParticipantKind::Person);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let layer = s
        .index_view(None)
        .unwrap()
        .nodes
        .iter()
        .find(|n| n.kind == "layer" && n.name == "A-WALL")
        .map(|n| n.key.clone())
        .expect("the layer's node");
    s.claim_nodes(bot, &[layer], None, None).unwrap();
    let respect = || ToolOptions::new().policy(ClaimPolicy::Respect);
    let (wall, arc, lw, dev) = (b.addr("wall"), b.addr("arc"), b.addr("lw"), b.addr("dev"));
    let room = b.addr("room");
    let calls: Vec<(&str, Vec<&str>)> = vec![
        ("entity move", vec![&wall, "--by", "1,2", "--unit", "mm"]),
        ("entity set", vec![&arc, "--color", "5"]),
        (
            "attrib set",
            vec![&dev, "--tag", "DEVICE", "--value", "CAM-21"],
        ),
        (
            "entity add",
            vec![
                "line", "--from", "0,0", "--to", "2,2", "--unit", "mm", "--layer", "A-WALL",
            ],
        ),
        ("entity delete", vec![&lw]),
        (
            "entity rotate",
            vec![&wall, "--by", "45", "--about", "0,0", "--unit", "mm"],
        ),
        (
            "entity scale",
            vec![&arc, "--factor", "1.5", "--about", "30,0", "--unit", "mm"],
        ),
        (
            "block insert",
            vec![
                "--block", "TAGGED", "--at", "2,2", "--unit", "mm", "--layer", "A-WALL",
            ],
        ),
        ("text set", vec![&room, "--value", "ROOM 404"]),
    ];
    let mut n = 0;
    for (verb, args) in &calls {
        index(&s);
        let v = head(&s).to_string();
        let mut dry = args.clone();
        dry.extend(["--base", v.as_str(), "--dry-run"]);
        let o = call_with(&s, ann, &argv(verb, &dry), respect());
        assert_eq!(
            o.exit,
            0,
            "person_edits_with_base: {verb} --dry-run: {}",
            res(&o).to_json()
        );
        let digest = get(res(&o), &["changed", "bytes", "after_digest"])
            .as_str()
            .expect("the previewed digest")
            .to_owned();
        let mut real = args.clone();
        real.extend(["--base", v.as_str(), "--expect", digest.as_str()]);
        let o = call_with(&s, ann, &argv(verb, &real), respect());
        assert_eq!(
            o.exit,
            0,
            "person_edits_with_base: {verb}: {}",
            res(&o).to_json()
        );
        let after = o.version_made().expect("a version");
        assert_eq!(
            sha(&bytes_at(&s, ann, after)),
            digest,
            "person_edits_with_base: {verb} stored what its dry run previewed"
        );
        n += 1;
    }
    println!(
        "person_edits_with_base: {n} verbs by a person, dry run then real, under an agent's hold"
    );
}

/// unit_left_out_person_and_agent: a person and an agent each run geometry verbs with `--unit`
/// left out on the same drawing: every call lands, the two store the same bytes and give the
/// same result, its `unit` the drawing's (`mm` from `$INSUNITS`, `given` false), and the pack's
/// line (the same calls in text mode, on a second copy) says so.
#[test]
pub fn unit_left_out_person_and_agent() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let wall = b.addr("wall");
    let calls: Vec<(&str, Vec<&str>)> = vec![
        ("entity add", vec!["line", "--from", "1,1", "--to", "4,5"]),
        ("entity move", vec![&wall, "--by", "1,0"]),
        ("block insert", vec!["--block", "TAGGED", "--at", "2,2"]),
    ];
    let mut seen: Vec<Vec<[String; 3]>> = Vec::new();
    for kind in [ParticipantKind::Person, ParticipantKind::Agent] {
        let f = fx("unit");
        let s = f.open("plan.dxf", &b.bytes);
        let who = f.join(&s, "who", kind);
        let tf = fx("unit-text");
        let t = tf.open("plan.dxf", &b.bytes);
        let tw = tf.join(&t, "who", kind);
        let mut rows = Vec::new();
        for (verb, args) in &calls {
            let o = call(&s, who, &argv(verb, args));
            assert_eq!(
                o.exit,
                0,
                "unit_left_out_person_and_agent: {verb}: {}",
                res(&o).to_json()
            );
            let after = o.version_made().expect("a version");
            let words: Vec<String> = argv(verb, args).iter().map(|x| (*x).to_owned()).collect();
            let line = match t.run_tool(tw, &words, &ToolOptions::new()) {
                Ok(text) => String::from_utf8_lossy(&text.stdout).into_owned(),
                Err(_) => "refused in text mode".to_owned(),
            };
            rows.push([
                sha(&bytes_at(&s, who, after)),
                get(res(&o), &["data", "unit"]).to_json(),
                line,
            ]);
        }
        seen.push(rows);
    }
    let (person, agent) = (&seen[0], &seen[1]);
    assert_eq!(
        person, agent,
        "unit_left_out_person_and_agent: the person's and the agent's"
    );
    let want = r#"{"word":"mm","insunits":4,"given":false}"#;
    for [_, unit, line] in person {
        assert_eq!(unit, want, "unit_left_out_person_and_agent: the unit");
        assert!(
            line.trim_end().ends_with("; units=mm from $INSUNITS"),
            "unit_left_out_person_and_agent: the line {line:?}"
        );
    }
    println!(
        "unit_left_out_person_and_agent: {} verbs by a person and an agent",
        calls.len()
    );
}

fn r(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}

/// agent_writes_refused_verbs_land: agents change a drawing through the verbs only
/// (`AgentWrites::VerbsOnly`): an agent's whole-file write and its write on a base are refused
/// (`MPC-E715`, typed) and the file is unchanged, for the agent and for a person, whose read and
/// index are unaffected; the agent's verb lands; a person's whole-file write still lands. Plants:
/// `AgentWritesAllowed` (the write lands), `AgentWritesRefused` (the verb is refused too).
#[test]
pub fn agent_writes_refused_verbs_land() {
    let f = fx("agents");
    let b = testgen::edit_sampler(Ver::R2018).build();
    let s = f.open("plan.dxf", &b.bytes);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let ann = f.join(&s, "ann", ParticipantKind::Person);
    let v = head(&s);
    let moved = testgen::splice_move(&b.bytes, b.handle("wall"), 1.0);
    // the whole-file write and the write on a base: refused, typed, nothing recorded
    let w = s.write_bytes(bot, &moved, v);
    assert!(
        matches!(&w, Err(SessionError::AgentWriteRefused)),
        "agent_writes_refused_verbs_land: an agent's whole-file write is refused: {w:?}"
    );
    assert_eq!(
        w.unwrap_err().report().id(),
        "MPC-E715",
        "agent_writes_refused_verbs_land: by MPC-E715"
    );
    let w = s.write_bytes_with(bot, &moved, v, &BlobWriteOptions::new());
    assert!(
        matches!(&w, Err(SessionError::AgentWriteRefused)),
        "agent_writes_refused_verbs_land: an agent's write on a base is refused: {w:?}"
    );
    assert_eq!(
        head(&s),
        v,
        "agent_writes_refused_verbs_land: no version recorded"
    );
    for (who, c) in [("the agent", bot), ("the person", ann)] {
        assert!(
            bytes_at(&s, c, v) == b.bytes,
            "agent_writes_refused_verbs_land: {who} reads the file unchanged"
        );
    }
    assert!(
        s.index_view(None)
            .unwrap()
            .nodes
            .iter()
            .any(|n| n.key.as_str() == b.addr("wall")),
        "agent_writes_refused_verbs_land: the index still has the wall"
    );
    // the agent's verb lands
    let o = call(
        &s,
        bot,
        &[
            "entity",
            "move",
            &b.addr("wall"),
            "--by",
            "1,0",
            "--unit",
            "mm",
        ],
    );
    assert_eq!(
        o.exit,
        0,
        "agent_writes_refused_verbs_land: the agent's verb lands: {}",
        res(&o).to_json()
    );
    // a person's whole-file write is the person's
    let v = head(&s);
    let w = s.write_bytes(ann, &b.bytes, v);
    assert!(
        w.is_ok(),
        "agent_writes_refused_verbs_land: a person's whole-file write lands: {w:?}"
    );
    println!("agent_writes_refused_verbs_land: the write refused (MPC-E715), the verb landed");
}

/// The outcome of a call: `landed`, or the refusal's id.
fn outcome(o: &ToolOutput) -> String {
    if o.exit == 0 {
        "landed".into()
    } else {
        err_id(o).unwrap_or_else(|| format!("exit {}", o.exit))
    }
}

/// two_agents_one_drawing: two agents read one version and call from it (`--base`): changes
/// to different entities land, and different fields of one entity land; the same field of one
/// entity refuses the second (`MPC-E723`, naming the field); two adds land with distinct
/// handles; two attribute values of one reference land when their tags differ (each is a field
/// of its own, index format 4) and refuse the second when the tag is the same (`MPC-E723`,
/// naming `att.device`); a hold on a layer refuses another agent's move of an entity on it
/// (`MPC-E301`). Plant: `AttribsAsOneText`.
#[test]
pub fn two_agents_one_drawing() {
    let f = fx("race");
    let b = testgen::edit_sampler(Ver::R2018).build();
    let s = f.open("plan.dxf", &b.bytes);
    let a1 = f.join(&s, "atlas", ParticipantKind::Agent);
    let a2 = f.join(&s, "bea", ParticipantKind::Agent);
    let run = |c: ConnId, base: VersionId, verb: &str, args: &[&str]| {
        let bs = base.to_string();
        let mut v = argv(verb, args);
        v.extend(["--base", bs.as_str()]);
        let o = call(&s, c, &v);
        index(&s);
        o
    };
    let mv = |l: &str| {
        vec![
            b.addr(l),
            "--by".into(),
            "1,0".into(),
            "--unit".into(),
            "mm".into(),
        ]
    };
    let mut rows = Vec::new();
    // different entities
    let v = head(&s);
    let x = run(a1, v, "entity move", &r(&mv("wall")));
    let y = run(a2, v, "entity move", &r(&mv("lamp")));
    rows.push(("different entities", outcome(&x), outcome(&y), "landed"));
    // the same field of one entity
    let v = head(&s);
    let x = run(a1, v, "entity move", &r(&mv("arc")));
    let y = run(a2, v, "entity move", &r(&mv("arc")));
    let field = get(res(&y), &["error", "details", "conflicts"]).to_json();
    rows.push(("the same field", outcome(&x), outcome(&y), "MPC-E723"));
    // different fields of one entity: its geometry and its colour; its geometry and its text
    let v = head(&s);
    let x = run(a1, v, "entity move", &r(&mv("ellipse")));
    let y = run(a2, v, "entity set", &[&b.addr("ellipse"), "--color", "4"]);
    rows.push(("geometry and colour", outcome(&x), outcome(&y), "landed"));
    let v = head(&s);
    let x = run(a1, v, "entity move", &r(&mv("dev")));
    let y = run(
        a2,
        v,
        "attrib set",
        &[&b.addr("dev"), "--tag", "DEVICE", "--value", "CAM-11"],
    );
    rows.push(("geometry and attribute", outcome(&x), outcome(&y), "landed"));
    // two attribute values of one reference: different tags are different fields
    let v = head(&s);
    let x = run(
        a1,
        v,
        "attrib set",
        &[&b.addr("dev"), "--tag", "DEVICE", "--value", "CAM-12"],
    );
    let y = run(
        a2,
        v,
        "attrib set",
        &[&b.addr("dev"), "--tag", "LABEL", "--value", "C12"],
    );
    rows.push(("two attribute tags", outcome(&x), outcome(&y), "landed"));
    // the same tag twice: one field
    let v = head(&s);
    let x = run(
        a1,
        v,
        "attrib set",
        &[&b.addr("dev"), "--tag", "DEVICE", "--value", "CAM-13"],
    );
    let y = run(
        a2,
        v,
        "attrib set",
        &[&b.addr("dev"), "--tag", "DEVICE", "--value", "CAM-14"],
    );
    let att_field = get(res(&y), &["error", "details", "conflicts"]).to_json();
    rows.push(("one attribute tag", outcome(&x), outcome(&y), "MPC-E723"));
    // two adds
    let v = head(&s);
    let line = ["line", "--from", "0,0", "--to", "1,1", "--unit", "mm"];
    let x = run(a1, v, "entity add", &line);
    let y = run(a2, v, "entity add", &line);
    let keys: Vec<String> = [&x, &y]
        .iter()
        .map(|o| get(res(o), &["data", "entities"]).to_json())
        .collect();
    rows.push(("two adds", outcome(&x), outcome(&y), "landed"));
    // a hold on a layer
    let layer = s
        .index_view(None)
        .unwrap()
        .nodes
        .iter()
        .find(|n| n.kind == "layer" && n.name == "A-WALL")
        .map(|n| n.key.clone())
        .expect("the layer's node");
    s.claim_nodes(a1, &[layer], None, None).unwrap();
    let o = call_with(
        &s,
        a2,
        &argv("entity move", &r(&mv("wall"))),
        ToolOptions::new().policy(ClaimPolicy::Respect),
    );
    let held = outcome(&o);
    for (what, first, second, want) in &rows {
        assert_eq!(
            (first.as_str(), second.as_str()),
            ("landed", *want),
            "two_agents_one_drawing: {what}"
        );
    }
    assert!(
        ["attrs.geom", "attrs.bbox", "bounds"]
            .iter()
            .any(|x| field.contains(x)),
        "two_agents_one_drawing: the conflict names the field: {field}"
    );
    assert!(
        att_field.contains("att.device"),
        "two_agents_one_drawing: the attribute conflict names its field: {att_field}"
    );
    assert!(
        keys[0] != keys[1],
        "two_agents_one_drawing: the two adds have distinct handles: {keys:?}"
    );
    assert_eq!(held, "MPC-E301", "two_agents_one_drawing: the hold");
    println!(
        "two_agents_one_drawing: {} pairs, the hold refused; adds {keys:?}",
        rows.len()
    );
}

/// The merge's answer for two changes from one version: theirs made by `t`, ours by `o`.
fn merged(base: &[u8], o: &[u8], t: &[u8]) -> &'static str {
    match DxfPack.merge3_bytes(base, o, t) {
        BlobMerge::Merged(_) => "landed",
        BlobMerge::Conflict => "MPC-E723",
        BlobMerge::Unsupported => "unsupported",
    }
}

/// One call: its verb and its arguments.
type Call = (&'static str, Vec<String>);

/// merge_and_base_agree: for each pair of changes from one version, `--base` per node and the
/// pack's merge of an app's save give the same answer: both land, or both overlap. Two
/// attribute values of one reference by different tags land in both (each tag is a field of its
/// own); by one tag, both overlap. Plants: `MergeFieldSplitDiffers`, `MergeAttribsAsOneText`.
#[test]
pub fn merge_and_base_agree() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let a = |l: &str| b.addr(l);
    let mv = |l: &str| {
        vec![
            a(l),
            "--by".into(),
            "1,0".into(),
            "--unit".into(),
            "mm".into(),
        ]
    };
    let st = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect::<Vec<String>>();
    let mut pairs: Vec<(&str, Call, Call)> = vec![
        (
            "move, colour",
            ("entity move", mv("wall")),
            ("entity set", st(&[&a("wall"), "--color", "3"])),
        ),
        (
            "move, move",
            ("entity move", mv("wall")),
            (
                "entity move",
                st(&[&a("wall"), "--by", "2,0", "--unit", "mm"]),
            ),
        ),
        (
            "layer, linetype",
            ("entity set", st(&[&a("lamp"), "--layer", "ANNO"])),
            ("entity set", st(&[&a("lamp"), "--ltype", "CONTINUOUS"])),
        ),
        (
            "move, attribute",
            ("entity move", mv("dev")),
            (
                "attrib set",
                st(&[&a("dev"), "--tag", "LABEL", "--value", "X1"]),
            ),
        ),
        (
            "move, other entity",
            ("entity move", mv("wall")),
            ("entity move", mv("lamp")),
        ),
        (
            "two attribute tags",
            (
                "attrib set",
                st(&[&a("dev"), "--tag", "DEVICE", "--value", "CAM-31"]),
            ),
            (
                "attrib set",
                st(&[&a("dev"), "--tag", "LABEL", "--value", "C31"]),
            ),
        ),
        (
            "one attribute tag",
            (
                "attrib set",
                st(&[&a("dev"), "--tag", "DEVICE", "--value", "CAM-32"]),
            ),
            (
                "attrib set",
                st(&[&a("dev"), "--tag", "DEVICE", "--value", "CAM-33"]),
            ),
        ),
    ];
    pairs.push((
        "rotate, colour",
        (
            "entity rotate",
            st(&[&a("lamp"), "--by", "90", "--about", "0,0", "--unit", "mm"]),
        ),
        ("entity set", st(&[&a("lamp"), "--color", "3"])),
    ));
    pairs.push((
        "rotate, scale",
        (
            "entity rotate",
            st(&[&a("lamp"), "--by", "90", "--about", "0,0", "--unit", "mm"]),
        ),
        (
            "entity scale",
            st(&[
                &a("lamp"),
                "--factor",
                "2",
                "--about",
                "0,0",
                "--unit",
                "mm",
            ]),
        ),
    ));
    pairs.push((
        "text, layer",
        ("text set", st(&[&a("room"), "--value", "ROOM 9"])),
        ("entity set", st(&[&a("room"), "--layer", "A-WALL"])),
    ));
    // layers, by their address: two facts of one layer land, one fact twice overlaps; a rename
    // and a change to an entity on the layer land; a rename and another change to the layer
    // overlap (a new name is the node's own)
    let (wall_l, dev_l) = (
        layer_addr(&b.bytes, "A-WALL"),
        layer_addr(&b.bytes, "E-DEV"),
    );
    let ls = |l: &str, more: &[&str]| {
        let mut v = vec![l.to_owned()];
        v.extend(more.iter().map(|x| (*x).to_owned()));
        ("layer set", v)
    };
    pairs.push((
        "layer colour, freeze",
        ls(&wall_l, &["--color", "2"]),
        ls(&wall_l, &["--freeze"]),
    ));
    pairs.push((
        "layer colour, colour",
        ls(&wall_l, &["--color", "2"]),
        ls(&wall_l, &["--color", "4"]),
    ));
    pairs.push((
        "layer off, colour",
        ls(&wall_l, &["--off"]),
        ls(&wall_l, &["--color", "4"]),
    ));
    pairs.push((
        "layer freeze, lock",
        ls(&wall_l, &["--freeze"]),
        ls(&wall_l, &["--lock", "--lineweight", "50"]),
    ));
    pairs.push((
        "rename, entity colour",
        ("layer rename", st(&[&dev_l, "E-DEVICE"])),
        ("entity set", st(&[&a("lamp"), "--color", "3"])),
    ));
    pairs.push((
        "rename, layer colour",
        ("layer rename", st(&[&dev_l, "E-DEVICE"])),
        ls(&dev_l, &["--color", "4"]),
    ));
    pairs.push((
        "rename, other layer",
        ("layer rename", st(&[&dev_l, "E-DEVICE"])),
        ls(&wall_l, &["--color", "4"]),
    ));
    // the pairs that must land in both, and must overlap in both
    let must: [(&str, &str); 12] = [
        ("two attribute tags", "landed"),
        ("one attribute tag", "MPC-E723"),
        ("rotate, colour", "landed"),
        ("rotate, scale", "MPC-E723"),
        ("text, layer", "landed"),
        ("layer colour, freeze", "landed"),
        ("layer colour, colour", "MPC-E723"),
        ("layer off, colour", "landed"),
        ("layer freeze, lock", "landed"),
        ("rename, entity colour", "landed"),
        ("rename, layer colour", "MPC-E723"),
        ("rename, other layer", "landed"),
    ];
    let mut agreed = 0;
    for (what, (v1, a1), (v2, a2)) in &pairs {
        let f = fx("agree");
        let s = f.open("plan.dxf", &b.bytes);
        let c1 = f.join(&s, "atlas", ParticipantKind::Agent);
        let c2 = f.join(&s, "bea", ParticipantKind::Agent);
        let base = head(&s);
        let bs = base.to_string();
        let r1: Vec<&str> = a1.iter().map(String::as_str).collect();
        let r2: Vec<&str> = a2.iter().map(String::as_str).collect();
        let mut x = argv(v1, &r1);
        x.extend(["--base", bs.as_str()]);
        let mut y = argv(v2, &r2);
        y.extend(["--base", bs.as_str()]);
        let o1 = call(&s, c1, &x);
        assert_eq!(o1.exit, 0, "merge_and_base_agree: {what}: the first lands");
        index(&s);
        let kit = outcome(&call(&s, c2, &y));
        let ours = k2_mpc_dxf::edit::plan(&b.bytes, v1, &r1).unwrap().output;
        let theirs = k2_mpc_dxf::edit::plan(&b.bytes, v2, &r2).unwrap().output;
        let merge = merged(&b.bytes, &ours, &theirs);
        assert_eq!(
            merge, kit,
            "merge_and_base_agree: {what}: the merge and --base disagree"
        );
        if let Some((_, want)) = must.iter().find(|(w, _)| w == what) {
            assert_eq!(
                (kit.as_str(), merge),
                (*want, *want),
                "merge_and_base_agree: {what}: --base and the merge"
            );
        }
        agreed += 1;
    }
    println!("merge_and_base_agree: {agreed} pairs agree");
}

fn app_save(path: &Path, bytes: &[u8]) {
    let tmp = path.with_file_name(".app-save.tmp");
    std::fs::write(&tmp, bytes).unwrap();
    std::fs::rename(&tmp, path).unwrap();
}

/// app_save_after_verb: a person's app opened version V; an agent's verb lands; the app saves
/// its own change of another entity. With the opened version noted, the save merges (both
/// changes in the file, no copy); without, both are kept (a conflict copy).
#[test]
pub fn app_save_after_verb() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let mut seen = Vec::new();
    for pin in [true, false] {
        let f = fx(if pin { "pinned" } else { "unpinned" });
        let s = f.open_file("plan.dxf", &b.bytes);
        let ann = f.join(&s, "ann", ParticipantKind::Person);
        let bot = f.join(&s, "bot", ParticipantKind::Agent);
        let v = head(&s);
        if pin {
            s.note_opened(ann, OpenedAt::Version(v)).expect("noted");
        }
        let o = call(
            &s,
            bot,
            &[
                "entity",
                "move",
                &b.addr("wall"),
                "--by",
                "1,0",
                "--unit",
                "mm",
            ],
        );
        assert_eq!(o.exit, 0, "app_save_after_verb: the agent's verb");
        s.flush(ann).expect("a flush");
        let theirs = k2_mpc_dxf::edit::plan(
            &b.bytes,
            "entity move",
            &[&b.addr("lamp"), "--by", "100,0", "--unit", "mm"],
        )
        .unwrap()
        .output;
        let path = f.ws().join("plan.dxf");
        app_save(&path, &theirs);
        let out = s.file_changed().unwrap();
        let file = std::fs::read(&path).unwrap();
        let both = {
            let want = k2_mpc_dxf::edit::plan(
                &theirs,
                "entity move",
                &[&b.addr("wall"), "--by", "1,0", "--unit", "mm"],
            )
            .unwrap()
            .output;
            file == want
        };
        seen.push((pin, format!("{out:?}"), both));
        if pin {
            assert!(
                matches!(out, DiskCheck::Merged { .. }) && both,
                "app_save_after_verb: pinned: the save merges, both changes in the file: {out:?}"
            );
        } else {
            assert!(
                matches!(out, DiskCheck::Conflict { .. }),
                "app_save_after_verb: unpinned: both kept: {out:?}"
            );
        }
    }
    println!("app_save_after_verb: {seen:?}");
}

/// The handles of `bytes`' entities.
fn entity_handles(bytes: &[u8]) -> std::collections::BTreeSet<u64> {
    let l = k2_mpc_dxf::Limits::default();
    let s =
        k2_mpc_dxf::structure::walk(k2_mpc_dxf::token::tokenize(bytes, &l).unwrap(), &l).unwrap();
    k2_mpc_dxf::convert::doc(&s)
        .entities
        .iter()
        .filter_map(|e| e.handle)
        .collect()
}

/// The one handle `after` has that `before` hasn't.
fn added_handle(before: &[u8], after: &[u8]) -> Result<u64, String> {
    let (b, a) = (entity_handles(before), entity_handles(after));
    let new: Vec<u64> = a.difference(&b).copied().collect();
    match new.as_slice() {
        [h] => Ok(*h),
        other => Err(format!("one entity added, got {other:X?}")),
    }
}

fn join_as(host: &TestHost, s: &BlobSession, pid: &str, kind: ParticipantKind) -> ConnId {
    host.rights
        .lock()
        .unwrap()
        .insert(pid.into(), Rights::full().with_owner(true));
    s.join(
        Participant::new(pid, pid, "#123456", kind, "cli"),
        Stay::Held,
    )
    .unwrap()
    .conn
}

/// `entity add line` at `x`, in millimetres, as argv.
fn add_line_at(x: &str) -> Vec<String> {
    vec![
        "entity".to_owned(),
        "add".to_owned(),
        "line".to_owned(),
        "--from".to_owned(),
        format!("{x},0"),
        "--to".to_owned(),
        format!("{x},5"),
        "--unit".to_owned(),
        "mm".to_owned(),
    ]
}

/// A blob session on the file doc `ws/plan.dxf` under `dir`, a new manager's, indexed, with an
/// agent joined.
fn reopen(dir: &Path) -> (SessionManager, Arc<BlobSession>, ConnId) {
    let (host, mgr) = manager_at(dir);
    let ws = dir.join("ws");
    let s = mgr
        .open_blob_file(
            Arc::new(DxfPack) as Arc<dyn BlobPack>,
            &key("plan.dxf"),
            &ws.join("plan.dxf"),
            &ws,
        )
        .unwrap();
    index(&s);
    let bot = join_as(&host, &s, "bot", ParticipantKind::Agent);
    (mgr, s, bot)
}

/// One case of `handles_never_reused_across_reload` in `dir`: the deleted handle, the one the
/// add after the reload minted, and the one the file on disk holds; or what stopped it.
fn reuse_across_reload(dir: &Path, stale: bool) -> Result<(u64, u64, u64), String> {
    let path = dir.join("ws").join("plan.dxf");
    let before = std::fs::read(&path).unwrap();
    let stopped = |step: &str, o: &ToolOutput| format!("{step}: exit {} {:?}", o.exit, err_id(o));
    let (top, after_delete) = {
        let (_mgr, s, bot) = reopen(dir);
        let o = call(&s, bot, &r(&add_line_at("1")));
        if o.exit != 0 {
            return Err(stopped("the first add", &o));
        }
        let after = bytes_at(&s, bot, head(&s));
        let top = added_handle(&before, &after)?;
        s.flush(bot).expect("a flush");
        if stale {
            // another program saves with its own, stale, $HANDSEED
            let theirs = testgen::splice_header_value(&after, "$HANDSEED", "11");
            app_save(&path, &theirs);
            s.file_changed().unwrap();
            index(&s);
        }
        let addr = format!("@h:{top:X}");
        let o = call(&s, bot, &["entity", "delete", &addr]);
        if o.exit != 0 {
            return Err(stopped("the delete", &o));
        }
        s.flush(bot).expect("a flush");
        (top, bytes_at(&s, bot, head(&s)))
    };
    if std::fs::read(&path).unwrap() != after_delete {
        return Err("the file on disk isn't the head after the delete".into());
    }
    // the reload: a new manager on the same store and file
    let (_mgr, s, bot) = reopen(dir);
    let o = call(&s, bot, &r(&add_line_at("2")));
    if o.exit != 0 {
        return Err(stopped("the add after the reload", &o));
    }
    let new = added_handle(&after_delete, &bytes_at(&s, bot, head(&s)))?;
    s.flush(bot).expect("a flush");
    let on_disk = added_handle(&after_delete, &std::fs::read(&path).unwrap())?;
    Ok((top, new, on_disk))
}

/// handles_never_reused_across_reload: through the kit, on a file doc. An agent adds an entity
/// (the top handle), the doc is saved, it is deleted, saved again, and the store and the file
/// are opened again by a new manager; then the add after the reload mints above the deleted
/// handle, in the head and in the file on disk. With `$HANDSEED`, with none, and with a stale
/// one (another program's save after the add). Plants: `SeedNotInserted`, `DeleteSeedLeft`.
#[test]
pub fn handles_never_reused_across_reload() {
    static N: AtomicU64 = AtomicU64::new(0);
    let b = testgen::edit_sampler(Ver::R2018).build();
    let (mut seen, mut bad) = (Vec::new(), Vec::new());
    for (label, bytes0, stale) in [
        ("seeded", b.bytes.clone(), false),
        (
            "no $HANDSEED",
            testgen::splice_header_drop(&b.bytes, "$HANDSEED"),
            false,
        ),
        ("stale $HANDSEED", b.bytes.clone(), true),
    ] {
        let dir = std::env::temp_dir().join(format!(
            "k2cad-reuse-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("ws")).unwrap();
        std::fs::write(dir.join("ws").join("plan.dxf"), &bytes0).unwrap();
        let got = match reuse_across_reload(&dir, stale) {
            Ok((top, new, on_disk)) => {
                let got =
                    format!("{label}: deleted @h:{top:X}, minted @h:{new:X}, file @h:{on_disk:X}");
                if new <= top || on_disk != new {
                    bad.push(got.clone());
                }
                got
            }
            Err(why) => {
                bad.push(format!("{label}: {why}"));
                format!("{label}: {why}")
            }
        };
        let _ = std::fs::remove_dir_all(&dir);
        seen.push(got);
    }
    println!("handles_never_reused_across_reload: {seen:?}");
    assert!(
        bad.is_empty(),
        "handles_never_reused_across_reload: after a reload, a handle the drawing has had was \
         minted again (or the file on disk isn't the head): {bad:?}"
    );
}

/// The value of attribute `tag` of entity `h` in `bytes`.
fn attrib_value(bytes: &[u8], h: u64, tag: &str) -> Option<String> {
    let d = k2_mpc_dxf::read_doc(bytes, &k2_mpc_dxf::Limits::default()).ok()?;
    let e = d.entities.iter().find(|e| e.handle == Some(h))?;
    let x = e.extra.as_ref()?;
    x.attribs
        .iter()
        .find(|a| a.tag.eq_ignore_ascii_case(tag))
        .map(|a| a.value.to_string())
}

/// verb_values_that_look_like_flags: through the kit, a value that starts with `--` reaches the
/// verb as `--value=V` (`--value=--foo`, and `--value=--dry-run`, which the kit doesn't take for
/// its own flag) and as `--value V` (`--value --foo`); after a lone `--` the kit takes no flag
/// and the verb reads the rest as words. `--value --dry-run` is the kit's dry run: the kit takes
/// its flags out first, wherever they are before a `--`.
#[test]
pub fn verb_values_that_look_like_flags() {
    let f = fx("dashes");
    let b = testgen::edit_sampler(Ver::R2018).build();
    let s = f.open("plan.dxf", &b.bytes);
    let ann = f.join(&s, "ann", ParticipantKind::Person);
    let dev = b.addr("dev");
    let mut seen = Vec::new();
    for (args, want) in [
        (vec!["--tag", "DEVICE", "--value=--foo"], "--foo"),
        (vec!["--tag", "DEVICE", "--value=--dry-run"], "--dry-run"),
        (vec!["--tag", "DEVICE", "--value", "--bar"], "--bar"),
        (vec!["--tag", "LABEL", "--value", "x=y"], "x=y"),
    ] {
        let mut v = vec!["attrib", "set", dev.as_str()];
        v.extend(args.iter().copied());
        let o = call(&s, ann, &v);
        assert_eq!(
            o.exit,
            0,
            "verb_values_that_look_like_flags: {args:?}: {}",
            res(&o).to_json()
        );
        let tag = args[1];
        let got = attrib_value(&bytes_at(&s, ann, head(&s)), b.handle("dev"), tag);
        assert_eq!(
            got.as_deref(),
            Some(want),
            "verb_values_that_look_like_flags: {args:?} sets {tag}"
        );
        seen.push(want);
    }
    // a lone `--`: the words after it are the verb's
    let o = call(
        &s,
        ann,
        &[
            "entity",
            "move",
            "--by",
            "1,0",
            "--unit",
            "mm",
            "--",
            &b.addr("wall"),
        ],
    );
    assert_eq!(
        o.exit,
        0,
        "verb_values_that_look_like_flags: an address after --: {}",
        res(&o).to_json()
    );
    // `--value --dry-run`: the kit's flag, taken first
    let v = head(&s);
    let o = call(
        &s,
        ann,
        &[
            "attrib",
            "set",
            &dev,
            "--tag",
            "DEVICE",
            "--value",
            "--dry-run",
        ],
    );
    assert!(
        o.exit != 0 || get(res(&o), &["dry_run"]) == &Value::Bool(true),
        "verb_values_that_look_like_flags: --value --dry-run is the kit's: {}",
        res(&o).to_json()
    );
    assert_eq!(
        head(&s),
        v,
        "verb_values_that_look_like_flags: nothing recorded"
    );
    println!("verb_values_that_look_like_flags: {seen:?} set; -- ends the kit's flags");
}

/// refusal_ids_as_hosts_see_them: the id each refusal has through the kit (`run_tool`, what a
/// host and its viewer read in `error.id`) and from the pack's own call (`edit::plan`): the
/// shared model's `CAD-E0nn` is the pack's `DXF-E0nn` through the kit, and a call that doesn't
/// parse is the kit's usage refusal. A pin of the table in the hosts' note.
#[test]
pub fn refusal_ids_as_hosts_see_them() {
    let f = fx("ids");
    let b = testgen::edit_sampler(Ver::R2018).build();
    let s = f.open("plan.dxf", &b.bytes);
    let ann = f.join(&s, "ann", ParticipantKind::Person);
    let (dev, twice) = (b.addr("dev"), b.addr("twice"));
    let cases: Vec<(Vec<&str>, &str, u8, &str)> = vec![
        (
            vec!["entity", "move", "@h:FFFFF", "--by", "1,0", "--unit", "mm"],
            "DXF-E010",
            4,
            "CAD-E010",
        ),
        (
            vec!["attrib", "set", &twice, "--tag", "DEVICE", "--value", "x"],
            "DXF-E011",
            2,
            "CAD-E011",
        ),
        (
            vec!["attrib", "set", &dev, "--tag", "DEVICE"],
            "MPC-E122",
            2,
            "CAD-E004",
        ),
        (
            vec!["entity", "move", &dev, "--by", "1,0", "--unit", "in"],
            "DXF-E022",
            2,
            "DXF-E022",
        ),
        (
            vec!["attrib", "set", &dev, "--tag", "NOPE", "--value", "x"],
            "DXF-E047",
            2,
            "DXF-E047",
        ),
    ];
    let mut table = Vec::new();
    for (argv, kit_id, exit, lib_id) in &cases {
        let o = call(&s, ann, argv);
        let got = (err_id(&o).unwrap_or_default(), o.exit);
        let verb = format!("{} {}", argv[0], argv[1]);
        let lib = k2_mpc_dxf::edit::plan(&b.bytes, &verb, &argv[2..])
            .err()
            .map(|e| e.code.id.to_owned())
            .unwrap_or_default();
        table.push(format!("{verb}: kit {} exit {}, pack {lib}", got.0, got.1));
        assert_eq!(
            (got.0.as_str(), got.1, lib.as_str()),
            (*kit_id, *exit, *lib_id),
            "refusal_ids_as_hosts_see_them: {argv:?}"
        );
    }
    println!("refusal_ids_as_hosts_see_them: {table:?}");
}

/// model_space_block_is_the_hold_address: `draw header`'s `model_space_block` is model space's
/// own block record by the address the index keys it with (`@h:<HEX>`), so a viewer matches a
/// hold on it: an agent's hold on that node is reported, when another agent's move of an entity
/// in model space is refused (`MPC-E301`), with that same address.
#[test]
pub fn model_space_block_is_the_hold_address() {
    let f = fx("msb");
    let b = testgen::edit_sampler(Ver::R2018).build();
    let s = f.open("plan.dxf", &b.bytes);
    let a1 = f.join(&s, "atlas", ParticipantKind::Agent);
    let a2 = f.join(&s, "bea", ParticipantKind::Agent);
    let v = head(&s).to_string();
    let o = call(&s, a1, &["draw", "header", "--version", &v]);
    assert_eq!(
        o.exit, 0,
        "model_space_block_is_the_hold_address: draw header"
    );
    let msb = get(res(&o), &["data", "model_space_block"])
        .as_str()
        .map(str::to_owned);
    let node = s
        .index_view(None)
        .unwrap()
        .nodes
        .iter()
        .find(|n| n.kind == "model")
        .map(|n| n.key.as_str().to_owned());
    assert!(
        msb.is_some() && msb == node,
        "model_space_block_is_the_hold_address: header {msb:?}, the index's model node {node:?}"
    );
    let key = s
        .index_view(None)
        .unwrap()
        .nodes
        .iter()
        .find(|n| n.kind == "model")
        .map(|n| n.key.clone())
        .unwrap();
    s.claim_nodes(a1, &[key], None, None).unwrap();
    let o = call_with(
        &s,
        a2,
        &[
            "entity",
            "move",
            &b.addr("wall"),
            "--by",
            "1,0",
            "--unit",
            "mm",
        ],
        ToolOptions::new().policy(ClaimPolicy::Respect),
    );
    let json = res(&o).to_json();
    assert!(
        err_id(&o).as_deref() == Some("MPC-E301") && json.contains(msb.as_deref().unwrap()),
        "model_space_block_is_the_hold_address: the hold reported by that address: {json}"
    );
    println!("model_space_block_is_the_hold_address: {msb:?}");
}

/// The release before (v0.2.0), as far as its index goes: the same pack, its index format 3,
/// a block reference's attributes as its text (`TAG=value` lines) and no `att.<tag>` field.
struct Format3;

impl BlobPack for Format3 {
    fn can_merge(&self) -> bool {
        DxfPack.can_merge()
    }
    fn merge3_bytes(&self, base: &[u8], ours: &[u8], theirs: &[u8]) -> BlobMerge {
        DxfPack.merge3_bytes(base, ours, theirs)
    }
    fn index_spec(&self) -> Option<k2_mpc_base::index::IndexSpec> {
        Some(k2_mpc_base::index::IndexSpec::new(
            "dxf",
            3,
            &k2_mpc_dxf::pack::VERBS,
        ))
    }
    fn index(
        &self,
        src: &mut dyn Read,
        size: u64,
        limits: &k2_mpc_base::index::IndexLimits,
    ) -> Result<k2_mpc_base::index::IndexDraft, k2_mpc_base::index::IndexRefused> {
        let mut d = DxfPack.index(src, size, limits)?;
        for n in &mut d.nodes {
            let att: Vec<(String, String)> = n
                .attrs
                .iter()
                .filter(|(k, _)| k.starts_with("att."))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            if att.is_empty() {
                continue;
            }
            let mut lines = Vec::new();
            for (k, v) in att {
                n.attrs.remove(&k);
                lines.push(format!(
                    "{}={v}",
                    k.trim_start_matches("att.").to_uppercase()
                ));
            }
            n.text = Some(lines.join("\n"));
        }
        Ok(d)
    }
    fn verbs(&self) -> &'static [k2_mpc_base::session::BlobVerb] {
        DxfPack.verbs()
    }
    fn errors(&self) -> &'static [k2_mpc_base::errors::ErrorEntry] {
        DxfPack.errors()
    }
    fn hold_reach(&self, kind: &str) -> k2_mpc_base::session::HoldReach {
        DxfPack.hold_reach(kind)
    }
    fn agent_writes(&self) -> k2_mpc_base::session::AgentWrites {
        DxfPack.agent_writes()
    }
}

/// A store at `dir` and a session manager on it.
fn manager_at(dir: &Path) -> (Arc<TestHost>, SessionManager) {
    let host = Arc::new(TestHost {
        rights: Mutex::new(HashMap::new()),
    });
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let blobs = Arc::new(
        BlobStore::open(
            store.clone(),
            dir.join("blobs"),
            BlobConfig::default(),
            Arc::new(|| 1_000_000),
        )
        .unwrap(),
    );
    let mut c = Config::default();
    c.edit_rate_per_s = 1_000_000;
    c.edit_burst = 1_000_000;
    (
        host.clone(),
        SessionManager::new(store, host, c).with_blob_store(blobs),
    )
}

/// index_format_n1: the structure index's format 3 → 4 (attribute fields) across releases.
/// A store indexed by one release and opened by the other (v0.2.0 meeting format-4 rows, this
/// release meeting format-3 rows): the version is not ready under the opener's format, a
/// `--base` call on it is the kit's typed `MPC-E713 index_pending`, and the index job indexes it
/// again under the opener's format (attributes as text for v0.2.0, `att.<tag>` fields here). No
/// row of the other format is read.
#[test]
pub fn index_format_n1() {
    static N: AtomicU64 = AtomicU64::new(0);
    let b = testgen::edit_sampler(Ver::R2018).build();
    let dev = b.addr("dev");
    let mut seen = Vec::new();
    for (first, then, label) in [
        (
            Arc::new(DxfPack) as Arc<dyn BlobPack>,
            Arc::new(Format3) as Arc<dyn BlobPack>,
            "v0.2.0 meets format 4",
        ),
        (
            Arc::new(Format3) as Arc<dyn BlobPack>,
            Arc::new(DxfPack) as Arc<dyn BlobPack>,
            "v0.2.1 meets format 3",
        ),
    ] {
        let dir = std::env::temp_dir().join(format!(
            "k2cad-n1-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let v = {
            let (_h, mgr) = manager_at(&dir);
            let s = mgr
                .open_blob(first, &key("plan.dxf"), Some(&mut &b.bytes[..]))
                .unwrap();
            index(&s);
            assert!(
                matches!(s.index_status(None).unwrap(), IndexStatus::Ready { .. }),
                "index_format_n1: {label}: indexed by the first release"
            );
            head(&s)
        };
        let (host, mgr) = manager_at(&dir);
        let s = mgr.open_blob(then.clone(), &key("plan.dxf"), None).unwrap();
        let status = s.index_status(None).unwrap();
        assert!(
            !matches!(status, IndexStatus::Ready { .. }),
            "index_format_n1: {label}: the other format's rows aren't read: {status:?}"
        );
        host.rights
            .lock()
            .unwrap()
            .insert("bot".into(), Rights::full().with_owner(true));
        let bot = s
            .join(
                Participant::new("bot", "bot", "#123456", ParticipantKind::Agent, "cli"),
                Stay::Held,
            )
            .unwrap()
            .conn;
        let vs = v.to_string();
        let o = call(
            &s,
            bot,
            &[
                "entity",
                "move",
                &b.addr("wall"),
                "--by",
                "1,0",
                "--unit",
                "mm",
                "--base",
                &vs,
            ],
        );
        assert_eq!(
            err_id(&o).as_deref(),
            Some("MPC-E713"),
            "index_format_n1: {label}: a --base call before it is indexed again: {}",
            res(&o).to_json()
        );
        index(&s);
        let view = s.index_view(Some(v)).unwrap();
        let n = view
            .nodes
            .iter()
            .find(|n| n.key.as_str() == dev)
            .expect("the reference's node");
        let fields = n.attrs.keys().any(|k| k.starts_with("att."));
        let text = n.text.clone().unwrap_or_default();
        let want_fields = label.starts_with("v0.2.1");
        assert_eq!(
            (fields, text.contains("DEVICE=")),
            (want_fields, !want_fields),
            "index_format_n1: {label}: indexed again under the opener's format"
        );
        seen.push(label);
        drop(s);
        drop(mgr);
        let _ = std::fs::remove_dir_all(&dir);
    }
    println!("index_format_n1: {seen:?}: not ready, MPC-E713, indexed again");
}

/// rotate_negative_through_the_kit: `entity rotate --by -90` through the kit is a turn of -90
/// degrees (the kit takes no `-90` for a flag of its own, nor does the verb), the same bytes as
/// `--by 270`, and `--by=-90` is the same again.
#[test]
pub fn rotate_negative_through_the_kit() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let lamp = b.addr("lamp");
    let want = k2_mpc_dxf::edit::plan(
        &b.bytes,
        "entity rotate",
        &[&lamp, "--by", "270", "--about", "0,0", "--unit", "mm"],
    )
    .unwrap()
    .output;
    let mut seen = Vec::new();
    for by in [vec!["--by", "-90"], vec!["--by=-90"]] {
        let f = fx("negrot");
        let s = f.open("plan.dxf", &b.bytes);
        let ann = f.join(&s, "ann", ParticipantKind::Person);
        let mut v = vec!["entity", "rotate", lamp.as_str()];
        v.extend(by.iter().copied());
        v.extend(["--about", "0,0", "--unit", "mm"]);
        let o = call(&s, ann, &v);
        assert_eq!(
            o.exit,
            0,
            "rotate_negative_through_the_kit: {by:?}: {}",
            res(&o).to_json()
        );
        let after = o.version_made().expect("a version");
        assert!(
            bytes_at(&s, ann, after) == want,
            "rotate_negative_through_the_kit: {by:?} isn't the same turn as --by 270"
        );
        seen.push(by.join(" "));
    }
    println!("rotate_negative_through_the_kit: {seen:?} land as --by 270");
}

fn revert(s: &BlobSession, c: ConnId, what: RevertWhat) -> ToolOutput {
    s.run_revert(c, what, &[], &ToolOptions::new().result_json(true))
        .expect("with the result asked for, every outcome is a result")
}

/// Head's log entry: its verb and the version it reverts.
fn head_entry(s: &BlobSession, c: ConnId) -> (Option<String>, Option<VersionId>) {
    let h = head(s);
    s.log(c)
        .unwrap()
        .into_iter()
        .find(|e| e.id == h)
        .map(|e| (e.verb, e.reverts))
        .unwrap_or((None, None))
}

/// The bytes one verb makes of `bytes` alone (the pack's own plan, no kit): what a revert that
/// keeps only that verb's change must equal.
fn planned(bytes: &[u8], verb: &str, args: &[&str]) -> Vec<u8> {
    k2_mpc_dxf::edit::plan(bytes, verb, args)
        .unwrap_or_else(|e| panic!("{verb} plans: {e}"))
        .output
}

/// revert_one_past_edit: an agent moves the wall (version K); a person then colours another
/// line. Reverting K, through the kit's tier-0 revert (the pack's merge with base K, ours head,
/// theirs K-1), lands as the agent's version with the verb `revert` and `reverts: K`, and its
/// bytes are exactly the drawing with the colour change alone: the colour verb's own output on
/// the first version. Kit plant: `revert-takes-whole-version`.
#[test]
pub fn revert_one_past_edit() {
    let f = fx("revert");
    let b = testgen::edit_sampler(Ver::R2018).build();
    let s = f.open("plan.dxf", &b.bytes);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let ann = f.join(&s, "ann", ParticipantKind::Person);
    let (wall, red) = (b.addr("wall"), b.addr("red"));
    let mv = [wall.as_str(), "--by", "1.5,-2.25", "--unit", "mm"];
    let colour = [red.as_str(), "--color", "3"];
    let o = call(&s, bot, &argv("entity move", &mv));
    assert_eq!(err_id(&o), None, "revert_one_past_edit: the move lands");
    let k = head(&s);
    let o = call(&s, ann, &argv("entity set", &colour));
    assert_eq!(
        err_id(&o),
        None,
        "revert_one_past_edit: the later colour lands"
    );
    index(&s);
    let o = revert(&s, bot, RevertWhat::Version(k));
    assert_eq!(
        (err_id(&o), head_entry(&s, bot)),
        (None, (Some("revert".to_owned()), Some(k))),
        "revert_one_past_edit: the revert lands as a version of its own ({})",
        res(&o).to_json()
    );
    let want = planned(&b.bytes, "entity set", &colour);
    let got = bytes_at(&s, bot, head(&s));
    assert!(
        got != b.bytes,
        "revert_one_past_edit: the later colour is kept (head is not the first version)"
    );
    assert_eq!(
        sha(&got),
        sha(&want),
        "revert_one_past_edit: head is the colour change alone, byte for byte"
    );
}

/// revert_refused_same_field_changed_since: an agent moves the wall (version K); a person then
/// moves the same wall again (the same field). Reverting K is refused `MPC-E731`, naming the
/// wall and who changed it since and in which version; head and its bytes are unchanged. Kit
/// plant: `revert-overwrites`.
#[test]
pub fn revert_refused_same_field_changed_since() {
    let f = fx("revert-conflict");
    let b = testgen::edit_sampler(Ver::R2018).build();
    let s = f.open("plan.dxf", &b.bytes);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let ann = f.join(&s, "ann", ParticipantKind::Person);
    let wall = b.addr("wall");
    let o = call(
        &s,
        bot,
        &argv("entity move", &[&wall, "--by", "1,0", "--unit", "mm"]),
    );
    assert_eq!(
        err_id(&o),
        None,
        "revert_refused_same_field_changed_since: the move"
    );
    let k = head(&s);
    let o = call(
        &s,
        ann,
        &argv("entity move", &[&wall, "--by", "0,2", "--unit", "mm"]),
    );
    assert_eq!(
        err_id(&o),
        None,
        "revert_refused_same_field_changed_since: the later move"
    );
    index(&s);
    let h = head(&s);
    let before = bytes_at(&s, bot, h);
    let o = revert(&s, bot, RevertWhat::Version(k));
    let first = match res(&o).get("conflicts") {
        Some(Value::List(l)) => l.first().map(|c| {
            (
                c.get("key").and_then(Value::as_str).map(str::to_owned),
                c.get("by").and_then(Value::as_str).map(str::to_owned),
                c.get("change").and_then(Value::as_u64),
            )
        }),
        _ => None,
    };
    assert_eq!(
        (err_id(&o), first, head(&s)),
        (
            Some("MPC-E731".to_owned()),
            Some((Some(wall.clone()), Some("ann".to_owned()), Some(h))),
            h
        ),
        "revert_refused_same_field_changed_since: refused, naming the wall and who ({})",
        res(&o).to_json()
    );
    assert_eq!(
        sha(&bytes_at(&s, bot, head(&s))),
        sha(&before),
        "revert_refused_same_field_changed_since: nothing written"
    );
}

/// undo_redo_own_last_verb: an agent colours the wall; a person then colours another line. The
/// agent's undo takes its own change away (the wall's colour back, the person's kept: the
/// person's verb's own output on the first version) as a version with the verb `undo`; its
/// redo puts it back (both colours, the bytes from before the undo), as `redo`. Kit plant:
/// `undo-latest-any`.
#[test]
pub fn undo_redo_own_last_verb() {
    let f = fx("undo");
    let b = testgen::edit_sampler(Ver::R2018).build();
    let s = f.open("plan.dxf", &b.bytes);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let ann = f.join(&s, "ann", ParticipantKind::Person);
    let (wall, red) = (b.addr("wall"), b.addr("red"));
    let mine = [wall.as_str(), "--color", "5"];
    let theirs = [red.as_str(), "--color", "3"];
    let o = call(&s, bot, &argv("entity set", &mine));
    assert_eq!(
        err_id(&o),
        None,
        "undo_redo_own_last_verb: the agent's verb"
    );
    let v = head(&s);
    let o = call(&s, ann, &argv("entity set", &theirs));
    assert_eq!(
        err_id(&o),
        None,
        "undo_redo_own_last_verb: the person's verb"
    );
    index(&s);
    let both = bytes_at(&s, bot, head(&s));
    let u = revert(&s, bot, RevertWhat::Undo);
    let theirs_alone = planned(&b.bytes, "entity set", &theirs);
    assert_eq!(
        (err_id(&u), head_entry(&s, bot)),
        (None, (Some("undo".to_owned()), Some(v))),
        "undo_redo_own_last_verb: the undo lands, of the agent's own version ({})",
        res(&u).to_json()
    );
    assert_eq!(
        sha(&bytes_at(&s, bot, head(&s))),
        sha(&theirs_alone),
        "undo_redo_own_last_verb: after the undo, the person's change alone"
    );
    index(&s);
    let r = revert(&s, bot, RevertWhat::Redo);
    assert_eq!(
        (err_id(&r), head_entry(&s, bot).0),
        (None, Some("redo".to_owned())),
        "undo_redo_own_last_verb: the redo lands ({})",
        res(&r).to_json()
    );
    assert_eq!(
        sha(&bytes_at(&s, bot, head(&s))),
        sha(&both),
        "undo_redo_own_last_verb: after the redo, both changes, as before the undo"
    );
}

/// The address (`@h:…`) of layer `name` in `bytes`.
fn layer_addr(bytes: &[u8], name: &str) -> String {
    let l = k2_mpc_dxf::Limits::default();
    let s =
        k2_mpc_dxf::structure::walk(k2_mpc_dxf::token::tokenize(bytes, &l).unwrap(), &l).unwrap();
    let d = k2_mpc_dxf::convert::doc(&s);
    let i = d.layer_named(name).expect("the layer");
    k2_mpc_dxf::handle::key(d.layers[i].handle.expect("its handle"))
}

/// layer_edits_merge_by_fact: two changes to one layer's different facts from one version merge
/// with both kept, frozen beside locked (two bits of one number) and a colour beside off (one
/// number's size and sign), as the kit keeps them through `--base`; two agents adding layers
/// from one version both land, with different handles. Plant: `LayerFactDropped`.
#[test]
pub fn layer_edits_merge_by_fact() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let facts = |bytes: &[u8]| {
        let l = k2_mpc_dxf::Limits::default();
        let s = k2_mpc_dxf::structure::walk(k2_mpc_dxf::token::tokenize(bytes, &l).unwrap(), &l)
            .unwrap();
        let d = k2_mpc_dxf::convert::doc(&s);
        let x = &d.layers[d.layer_named("A-WALL").unwrap()];
        (
            x.color,
            x.frozen,
            x.locked,
            x.lw.as_deref().map(|w| w.trim().to_owned()),
        )
    };
    let want = (Some(-4), true, true, Some("50".to_owned()));
    let ours = k2_mpc_dxf::edit::plan(&b.bytes, "layer set", &["A-WALL", "--freeze", "--off"])
        .unwrap()
        .output;
    let theirs = k2_mpc_dxf::edit::plan(
        &b.bytes,
        "layer set",
        &["A-WALL", "--lock", "--color", "4", "--lineweight", "50"],
    )
    .unwrap()
    .output;
    let merged = match DxfPack.merge3_bytes(&b.bytes, &ours, &theirs) {
        BlobMerge::Merged(m) => m,
        _ => panic!("layer_edits_merge_by_fact: the merge didn't land"),
    };
    assert_eq!(
        facts(&merged),
        want,
        "layer_edits_merge_by_fact: the merge keeps both sides' facts"
    );
    // the same through the kit
    let f = fx("layer-facts");
    let s = f.open("plan.dxf", &b.bytes);
    let a1 = f.join(&s, "atlas", ParticipantKind::Agent);
    let a2 = f.join(&s, "bea", ParticipantKind::Agent);
    let base = head(&s).to_string();
    let o = call(
        &s,
        a1,
        &[
            "layer",
            "set",
            "A-WALL",
            "--freeze",
            "--off",
            "--base",
            base.as_str(),
        ],
    );
    assert_eq!(
        o.exit,
        0,
        "layer_edits_merge_by_fact: {}",
        res(&o).to_json()
    );
    index(&s);
    let o = call(
        &s,
        a2,
        &[
            "layer",
            "set",
            "A-WALL",
            "--lock",
            "--color",
            "4",
            "--lineweight",
            "50",
            "--base",
            base.as_str(),
        ],
    );
    assert_eq!(
        o.exit,
        0,
        "layer_edits_merge_by_fact: {}",
        res(&o).to_json()
    );
    index(&s);
    let kit = bytes_at(&s, a1, head(&s));
    assert_eq!(
        facts(&kit),
        want,
        "layer_edits_merge_by_fact: the kit keeps both agents' facts"
    );
    // two layers added from one version
    let base = head(&s).to_string();
    let x = call(&s, a1, &["layer", "add", "A-X", "--base", base.as_str()]);
    index(&s);
    let y = call(&s, a2, &["layer", "add", "A-Y", "--base", base.as_str()]);
    index(&s);
    let adds = (outcome(&x), outcome(&y));
    let names: Vec<String> = [&x, &y]
        .iter()
        .map(|o| get(res(o), &["data", "tables"]).to_json())
        .collect();
    assert_eq!(
        (adds.0.as_str(), adds.1.as_str()),
        ("landed", "landed"),
        "layer_edits_merge_by_fact: two layer adds: {names:?}"
    );
    let end = bytes_at(&s, a1, head(&s));
    let a_x = layer_addr(&end, "A-X");
    let a_y = layer_addr(&end, "A-Y");
    assert_ne!(a_x, a_y, "layer_edits_merge_by_fact: two handles");
    println!("layer_edits_merge_by_fact: both facts kept, merge and kit; adds {a_x} {a_y}");
}

/// The addresses a find's result lists, in its order.
fn found(o: &ToolOutput) -> Vec<String> {
    let Value::List(rows) = get(res(o), &["data", "rows"]) else {
        return Vec::new();
    };
    rows.iter()
        .filter_map(|r| get(r, &["address"]).as_str())
        .map(str::to_owned)
        .collect()
}

/// The strings of a list value; none for anything else.
fn strings(v: &Value) -> Option<Vec<String>> {
    let Value::List(l) = v else { return None };
    let words = l.iter().filter_map(Value::as_str).map(str::to_owned);
    Some(words.collect())
}

/// find_after_deleted_anchor: an agent pages `entity find`; between its pages a person deletes
/// the entity its cursor names. The next page lands (no refusal), and the pages together are
/// the first answer, each row once. Plant: `AfterLooksUp` (the old cursor, refused).
#[test]
pub fn find_after_deleted_anchor() {
    let f = fx("after");
    let b = testgen::edit_sampler(Ver::R2018).build();
    let s = f.open("plan.dxf", &b.bytes);
    let ann = f.join(&s, "ann", ParticipantKind::Person);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let find = ["entity", "find", "--layer", "A-WALL"];
    let before = found(&call(&s, bot, &[&find[..], &["--all"][..]].concat()));
    let first = call(&s, bot, &[&find[..], &["--limit", "2"][..]].concat());
    let mut seen = found(&first);
    let anchor = seen.last().cloned().expect("a first page");
    let o = call(&s, ann, &["entity", "delete", &anchor]);
    assert_eq!(
        o.exit,
        0,
        "find_after_deleted_anchor: the person's delete: {}",
        res(&o).to_json()
    );
    let mut next = strings(get(res(&first), &["data", "next"]));
    let mut pages = 1;
    while let Some(n) = next {
        let mut argv = vec!["entity", "find"];
        argv.extend(n.iter().map(String::as_str));
        let o = call(&s, bot, &argv);
        pages += 1;
        assert_eq!(
            o.exit,
            0,
            "find_after_deleted_anchor: page {pages}: {}",
            res(&o).to_json()
        );
        seen.extend(found(&o));
        next = strings(get(res(&o), &["data", "next"]));
    }
    assert_eq!(
        seen, before,
        "find_after_deleted_anchor: the pages are the first answer, each row once"
    );
    println!(
        "find_after_deleted_anchor: {pages} pages, {} rows, {anchor} deleted between",
        seen.len()
    );
}

/// find_all_names_its_version: `entity find --all` through the kit gives every match of the
/// version it read and says which (`version` in the data, and its last line); no next page.
#[test]
pub fn find_all_names_its_version() {
    let f = fx("all");
    let b = testgen::edit_sampler(Ver::R2018).build();
    let s = f.open("plan.dxf", &b.bytes);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let o = call(&s, bot, &["entity", "find", "--in", "model", "--all"]);
    let v = head(&s);
    // the pack's lines, as a client in text mode sees them
    let words: Vec<String> = ["entity", "find", "--in", "model", "--all"]
        .iter()
        .map(|x| (*x).to_owned())
        .collect();
    let text = match s.run_tool(bot, &words, &ToolOptions::new()) {
        Ok(t) => String::from_utf8_lossy(&t.stdout).into_owned(),
        Err(_) => "refused in text mode".to_owned(),
    };
    let rows = found(&o);
    let last = text.lines().next_back().unwrap_or("").to_owned();
    let version = get(res(&o), &["data", "version"]).to_json();
    assert_eq!(o.exit, 0, "find_all_names_its_version: {text}");
    assert_eq!(
        last,
        format!("all {} matches, v{v}", rows.len()),
        "find_all_names_its_version: the last line"
    );
    assert_eq!(
        version,
        v.to_string(),
        "find_all_names_its_version: the version"
    );
    assert_eq!(
        get(res(&o), &["data", "next"]),
        &Value::Null,
        "find_all_names_its_version: no next page"
    );
    println!("find_all_names_its_version: {} rows of v{v}", rows.len());
}

/// find_next_call: a paged `entity find` through the kit gives its next page's call, in text
/// (`ToolOutput::next_call`) and with the result asked for (the same, and the result's
/// `page.next`): the find's words and the data's `next`. Each next call reads the next page, the
/// pages together are the whole answer, and the last page gives none. Plant: `NextPageDropped`
/// (the next page left in the data only).
#[test]
pub fn find_next_call() {
    let f = fx("nextcall");
    let b = testgen::edit_sampler(Ver::R2018).build();
    let s = f.open("plan.dxf", &b.bytes);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let find = ["entity", "find", "--layer", "A-WALL"];
    let all = found(&call(&s, bot, &[&find[..], &["--all"][..]].concat()));
    assert!(all.len() > 2, "find_next_call: more than one page: {all:?}");
    let next = |o: &ToolOutput| o.next_call().map(|n| n.argv());
    let mut argv: Vec<String> = [&find[..], &["--limit", "2"][..]]
        .concat()
        .iter()
        .map(|x| (*x).to_owned())
        .collect();
    let (mut pages, mut seen) = (0, Vec::new());
    loop {
        let words: Vec<&str> = argv.iter().map(String::as_str).collect();
        let t = s
            .run_tool(bot, &argv, &ToolOptions::new())
            .expect("in text");
        let j = call(&s, bot, &words);
        pages += 1;
        assert_eq!(
            (t.exit, j.exit),
            (0, 0),
            "find_next_call: page {pages}: {}",
            res(&j).to_json()
        );
        seen.extend(found(&j));
        let data = strings(get(res(&j), &["data", "next"]));
        let want: Option<Vec<String>> = data.clone().map(|n| {
            let mut w = vec!["entity".to_owned(), "find".to_owned()];
            w.extend(n);
            w
        });
        let page = (
            get(res(&j), &["page", "next", "verb"])
                .as_str()
                .map(str::to_owned),
            strings(get(res(&j), &["page", "next", "args"])),
        );
        assert_eq!(
            (next(&t), next(&j), page),
            (
                want.clone(),
                want.clone(),
                (data.as_ref().map(|_| "entity find".to_owned()), data)
            ),
            "find_next_call: page {pages}: the next call, in text and as data"
        );
        match want {
            Some(w) => argv = w,
            None => break,
        }
    }
    assert_eq!(
        (seen.len(), pages > 1),
        (all.len(), true),
        "find_next_call: the pages are the whole answer"
    );
    assert_eq!(seen, all, "find_next_call: each row once, in order");
    println!("find_next_call: {pages} pages, {} rows", seen.len());
}

/// text_set_rotate_undo: an agent's `text set --rotate` through the kit, undone: the bytes are
/// the drawing's before it.
#[test]
pub fn text_set_rotate_undo() {
    let f = fx("rotundo");
    let b = testgen::edit_sampler(Ver::R2018).build();
    let s = f.open("plan.dxf", &b.bytes);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let room = b.addr("room");
    let o = call(&s, bot, &argv("text set", &[&room, "--rotate", "90"]));
    assert_eq!(
        err_id(&o),
        None,
        "text_set_rotate_undo: the verb ({})",
        res(&o).to_json()
    );
    index(&s);
    let u = revert(&s, bot, RevertWhat::Undo);
    assert_eq!(
        err_id(&u),
        None,
        "text_set_rotate_undo: the undo ({})",
        res(&u).to_json()
    );
    assert_eq!(
        sha(&bytes_at(&s, bot, head(&s))),
        sha(&b.bytes),
        "text_set_rotate_undo: the bytes before the verb"
    );
    println!("text_set_rotate_undo: turned and undone, the bytes as they were");
}

/// The addresses of the units a call's result says it changed.
fn unit_addrs(o: &ToolOutput) -> Vec<String> {
    let Value::List(units) = get(res(o), &["changed", "units"]) else {
        return Vec::new();
    };
    units
        .iter()
        .filter_map(|u| get(u, &["address"]).as_str())
        .map(str::to_owned)
        .collect()
}

/// primitives_one_change: through the kit, each shape (a rect, a door, a stair) is one version
/// whose result names every entity it adds, and one undo puts the bytes back.
#[test]
pub fn primitives_one_change() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let shapes = [
        "rect --from 0,0 --to 40,30",
        "door --hinge 0,0 --width 9 --wall 90 --swing right",
        "stair --from 0,0 --to 0,50 --width 20 --treads 4",
    ];
    for (shape, entities) in shapes.iter().zip([1, 2, 6]) {
        let f = fx("prim");
        let s = f.open("plan.dxf", &b.bytes);
        let bot = f.join(&s, "bot", ParticipantKind::Agent);
        let before = head(&s);
        let mut a = vec!["entity", "add"];
        a.extend(shape.split(' '));
        let o = call(&s, bot, &a);
        assert_eq!(
            err_id(&o),
            None,
            "primitives_one_change: {shape}: {}",
            res(&o).to_json()
        );
        let got = (o.version_made(), unit_addrs(&o).len());
        assert_eq!(
            got,
            (Some(before + 1), entities),
            "primitives_one_change: {shape}: one version, every entity"
        );
        index(&s);
        let u = revert(&s, bot, RevertWhat::Undo);
        assert_eq!(err_id(&u), None, "primitives_one_change: {shape}: the undo");
        let back = sha(&bytes_at(&s, bot, head(&s))) == sha(&b.bytes);
        assert!(back, "primitives_one_change: {shape}: the bytes before");
    }
    println!("primitives_one_change: 3 shapes, each one version and one undo");
}

/// A batch of calls through the kit, its result as data.
fn batch_of(s: &BlobSession, c: ConnId, cs: &[&[&str]]) -> ToolOutput {
    let calls: Vec<BatchCall> = cs
        .iter()
        .map(|a| BatchCall::new(a.iter().map(|x| (*x).to_owned()).collect()))
        .collect();
    s.run_batch(c, &[], &calls, &ToolOptions::new().result_json(true))
        .expect("with the result asked for, every outcome is a result")
}

/// Each call's `created`, from a batch's result.
fn batch_created(o: &ToolOutput) -> Vec<Vec<String>> {
    let Value::List(calls) = get(res(o), &["batch", "calls"]) else {
        return Vec::new();
    };
    calls
        .iter()
        .map(|c| strings(get(c, &["created"])).unwrap_or_default())
        .collect()
}

/// The call a batch's refusal names (1-based).
fn batch_failed_at(o: &ToolOutput) -> Option<u64> {
    get(res(o), &["batch", "failed_at"]).as_u64()
}

/// `bytes` as the index reads it.
fn model_of(bytes: &[u8]) -> k2_mpc_dxf::Doc {
    let l = k2_mpc_dxf::Limits::default();
    let t = k2_mpc_dxf::token::tokenize(bytes, &l).unwrap();
    k2_mpc_dxf::convert::doc(&k2_mpc_dxf::structure::walk(t, &l).unwrap())
}

/// The handles of the entities of `bytes`.
fn handles(bytes: &[u8]) -> std::collections::BTreeSet<u64> {
    model_of(bytes)
        .entities
        .iter()
        .filter_map(|e| e.handle)
        .collect()
}

/// Five adds (a shape among them) and a set of the first one's layer (`$1`).
const BATCH_CALLS: [&[&str]; 6] = [
    &["entity", "add", "line", "--from", "0,0", "--to", "10,0"],
    &["entity", "add", "polyline", "--points", "0,0;5,5"],
    &["entity", "add", "line", "--from", "0,5", "--to", "10,5"],
    &["entity", "add", "rect", "--from", "0,0", "--to", "4,3"],
    &["entity", "add", "line", "--from", "1,1", "--to", "2,2"],
    &["entity", "set", "$1", "--layer", "A-WALL"],
];

/// cad_batch_one_version: five adds and a set of the first one's layer (`$1`) in one batch
/// through the kit are one version; each call's `created` names its new handle, all distinct
/// and above the drawing's highest, and `$HANDSEED` ends above every one. Plant:
/// `HandseedLeft` (its second row: the self-check refuses the batch).
#[test]
pub fn cad_batch_one_version() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let f = fx("batch");
    let s = f.open("plan.dxf", &b.bytes);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let before = head(&s);
    let o = batch_of(&s, bot, &BATCH_CALLS);
    assert_eq!(
        err_id(&o),
        None,
        "cad_batch_one_version: {}",
        res(&o).to_json()
    );
    assert_eq!(
        o.version_made(),
        Some(before + 1),
        "cad_batch_one_version: one version"
    );
    let created = batch_created(&o);
    let counts: Vec<usize> = created.iter().map(Vec::len).collect();
    let want: [usize; 6] = [1, 1, 1, 1, 1, 0];
    assert_eq!(counts, want, "cad_batch_one_version: created per call");
    let keys = created.concat();
    let mut all: Vec<u64> = keys
        .iter()
        .filter_map(|k| k2_mpc_dxf::handle::from_addr(k))
        .collect();
    let n = all.len();
    all.sort_unstable();
    all.dedup();
    let old = model_of(&b.bytes);
    let floor = old.hmax.unwrap_or(0).max(old.handseed.unwrap_or(1) - 1);
    let fresh = all.len() == n && n == 5 && all[0] > floor;
    assert!(fresh, "cad_batch_one_version: {keys:?} above {floor:X}");
    let seed = model_of(&bytes_at(&s, bot, head(&s))).handseed.unwrap_or(0);
    assert!(
        seed > all[n - 1],
        "cad_batch_one_version: $HANDSEED {seed:X}"
    );
    println!("cad_batch_one_version: 6 calls, one version, handles {keys:?}");
}

/// cad_batch_equals_singles: a batch's bytes are the same calls planned one after another
/// (`edit::plan`, `$1` the first call's handle).
#[test]
pub fn cad_batch_equals_singles() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let f = fx("batch-singles");
    let s = f.open("plan.dxf", &b.bytes);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let o = batch_of(&s, bot, &BATCH_CALLS);
    assert_eq!(err_id(&o), None, "cad_batch_equals_singles: the batch");
    let mut bytes = b.bytes.clone();
    let mut first = String::new();
    for (k, c) in BATCH_CALLS.iter().enumerate() {
        let verb = c[..2].join(" ");
        let args: Vec<String> = c[2..].iter().map(|a| a.replace("$1", &first)).collect();
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let p = match k2_mpc_dxf::edit::plan(&bytes, &verb, &refs) {
            Ok(p) => p,
            Err(e) => panic!("cad_batch_equals_singles: {verb} {refs:?}: {e}"),
        };
        if k == 0 {
            first = p.created.concat();
        }
        bytes = p.output;
    }
    let batched = bytes_at(&s, bot, head(&s));
    assert!(
        sha(&batched) == sha(&bytes),
        "cad_batch_equals_singles: the batch's bytes and the singles'"
    );
    println!("cad_batch_equals_singles: 6 calls, the same bytes");
}

/// cad_batch_all_or_nothing: a batch whose third call adds on a locked layer is refused at that
/// call (`DXF-E045`, `failed_at` 3): no version, the head and the bytes as they were.
#[test]
pub fn cad_batch_all_or_nothing() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let f = fx("batch-none");
    let s = f.open("plan.dxf", &b.bytes);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let before = head(&s);
    let locked = [BATCH_CALLS[0], &["--layer", "LOCKED"][..]].concat();
    let calls: [&[&str]; 3] = [BATCH_CALLS[0], BATCH_CALLS[2], &locked];
    let o = batch_of(&s, bot, &calls);
    let got = (err_id(&o), batch_failed_at(&o), o.version_made());
    assert_eq!(
        got,
        (Some("DXF-E045".to_owned()), Some(3), None),
        "cad_batch_all_or_nothing: {}",
        res(&o).to_json()
    );
    let same = head(&s) == before && sha(&bytes_at(&s, bot, before)) == sha(&b.bytes);
    assert!(same, "cad_batch_all_or_nothing: nothing applied");
    println!("cad_batch_all_or_nothing: refused at call 3, nothing applied");
}

/// cad_batch_one_undo: one undo puts a batch's bytes back exactly.
#[test]
pub fn cad_batch_one_undo() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let f = fx("batch-undo");
    let s = f.open("plan.dxf", &b.bytes);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let o = batch_of(&s, bot, &BATCH_CALLS);
    assert_eq!(err_id(&o), None, "cad_batch_one_undo: the batch");
    index(&s);
    let u = revert(&s, bot, RevertWhat::Undo);
    assert_eq!(err_id(&u), None, "cad_batch_one_undo: the undo");
    let back = sha(&bytes_at(&s, bot, head(&s))) == sha(&b.bytes);
    assert!(back, "cad_batch_one_undo: the bytes before the batch");
    println!("cad_batch_one_undo: 6 calls undone in one step");
}

/// result_names_every_unit: through the kit, each kind of DXF edit names in its result the
/// version it made (`version.after`, the head) and every entity it added or changed
/// (`changed.units`): the entities new in the file, and the one the verb names. Plant:
/// `CreatedUndeclared` (a shape's last entity left out of its plan's `created`).
#[test]
pub fn result_names_every_unit() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let wall = b.addr("wall");
    let room = b.addr("room");
    let calls = [
        "entity add line --from 0,0 --to 1,1".to_owned(),
        "entity add rect --from 0,0 --to 4,3".to_owned(),
        "entity add door --hinge 0,0 --width 9 --wall 0 --swing left".to_owned(),
        "entity add stair --from 0,0 --to 0,50 --width 20 --treads 4".to_owned(),
        format!("entity move {wall} --by 1,0"),
        format!("text set {room} --rotate 90"),
        "block insert --block TAGGED --at 2,2".to_owned(),
    ];
    for line in &calls {
        let f = fx("result");
        let s = f.open("plan.dxf", &b.bytes);
        let bot = f.join(&s, "bot", ParticipantKind::Agent);
        let a: Vec<&str> = line.split(' ').collect();
        let o = call(&s, bot, &a);
        assert_eq!(err_id(&o), None, "result_names_every_unit: {line}");
        let after = get(res(&o), &["version", "after"]).to_json();
        assert_eq!(
            after,
            head(&s).to_string(),
            "result_names_every_unit: {line}: the version"
        );
        let new = handles(&bytes_at(&s, bot, head(&s)));
        let old = handles(&b.bytes);
        let mut want: Vec<String> = new
            .difference(&old)
            .map(|h| k2_mpc_dxf::handle::key(*h))
            .collect();
        let named = a.iter().filter(|w| w.starts_with("@h:"));
        want.extend(named.map(|w| (*w).to_owned()));
        let got = unit_addrs(&o);
        let missing: Vec<&String> = want.iter().filter(|w| !got.contains(w)).collect();
        assert!(
            !want.is_empty() && missing.is_empty(),
            "result_names_every_unit: {line}: {missing:?} not in {got:?}"
        );
    }
    println!("result_names_every_unit: {} kinds of edit", calls.len());
}

/// delete_window_person_and_agent: a person and an agent each run the same counted window
/// delete on the same drawing: both land, as one version each, and store the same bytes with
/// the same changed units (the two lines inside the window, never the one outside).
#[test]
pub fn delete_window_person_and_agent() {
    use k2_mpc_dxf::template::{empty_doc, EmptyDoc};
    let mut bytes = empty_doc(&EmptyDoc::new("mm")).expect("the empty drawing");
    let mut keys = Vec::new();
    for a in [
        ["line", "--from", "0,0", "--to", "10,0"],
        ["line", "--from", "2,2", "--to", "8,8"],
        ["line", "--from", "40,40", "--to", "50,40"],
    ] {
        let p = k2_mpc_dxf::edit::plan(&bytes, "entity add", &a).expect("a fixture line");
        keys.extend(p.created);
        bytes = p.output;
    }
    let a = [
        "entity",
        "delete",
        "--window",
        "-1,-1,21,11",
        "--count",
        "2",
    ];
    let mut seen = Vec::new();
    for kind in [ParticipantKind::Person, ParticipantKind::Agent] {
        let f = fx("delwin");
        let s = f.open("plan.dxf", &bytes);
        let who = f.join(&s, "who", kind);
        let before = head(&s);
        let o = call(&s, who, &a);
        let id = err_id(&o);
        assert_eq!(
            id,
            None,
            "delete_window_person_and_agent: {}",
            res(&o).to_json()
        );
        assert_eq!(
            o.version_made(),
            Some(before + 1),
            "delete_window_person_and_agent"
        );
        let stored = sha(&bytes_at(&s, who, before + 1));
        let mut units = unit_addrs(&o);
        units.sort();
        seen.push((stored, units));
    }
    let (person, agent) = (&seen[0], &seen[1]);
    assert_eq!(
        person, agent,
        "delete_window_person_and_agent: the person's and the agent's"
    );
    let named = |k: &String| person.1.contains(k);
    let ok = named(&keys[0]) && named(&keys[1]) && !named(&keys[2]);
    assert!(
        ok,
        "delete_window_person_and_agent: the units {:?}",
        person.1
    );
    println!("delete_window_person_and_agent: one window delete by a person and an agent");
}

/// delete_mine: in one window agent A draws three lines and agent B two. A's `--window --mine
/// --count 3` deletes A's three and none of B's. On a second copy, after B moves one of A's
/// lines, A's own are two: `--count 3` is refused (`DXF-E055`) and `--count 2` deletes those
/// two, leaving the line B moved. A plan on bytes alone refuses `--mine` (usage). Each version is
/// indexed, so the blame settles. Plant: `MineIgnored`.
#[test]
pub fn delete_mine() {
    use k2_mpc_dxf::template::{empty_doc, EmptyDoc};
    let empty = empty_doc(&EmptyDoc::new("mm")).expect("the empty drawing");
    let window = [
        "entity",
        "delete",
        "--window",
        "-1,-1,11,11",
        "--mine",
        "--count",
    ];
    for moved in [false, true] {
        let f = fx("mine");
        let s = f.open("plan.dxf", &empty);
        let a = f.join(&s, "a", ParticipantKind::Agent);
        let b = f.join(&s, "b", ParticipantKind::Agent);
        let (mut ours, mut theirs) = (Vec::new(), Vec::new());
        for (by_a, y) in [
            (true, "0"),
            (true, "2"),
            (true, "4"),
            (false, "6"),
            (false, "8"),
        ] {
            let who = if by_a { a } else { b };
            index(&s);
            let before = handles(&bytes_at(&s, who, head(&s)));
            let (from, to) = (format!("0,{y}"), format!("5,{y}"));
            let o = call(
                &s,
                who,
                &["entity", "add", "line", "--from", &from, "--to", &to],
            );
            assert_eq!(err_id(&o), None, "delete_mine: the line at {y}");
            let after = handles(&bytes_at(&s, who, head(&s)));
            let new = after.difference(&before).copied();
            if by_a {
                ours.extend(new);
            } else {
                theirs.extend(new);
            }
        }
        if moved {
            index(&s);
            let key = k2_mpc_dxf::handle::key(ours[0]);
            let o = call(&s, b, &["entity", "move", &key, "--by", "0,1"]);
            assert_eq!(err_id(&o), None, "delete_mine: B moves A's line");
            theirs.push(ours.remove(0));
        }
        index(&s);
        let n = ours.len().to_string();
        if moved {
            let mut over = window.to_vec();
            over.push("3");
            let id = err_id(&call(&s, a, &over));
            assert_eq!(
                id.as_deref(),
                Some("DXF-E055"),
                "delete_mine: B's move made it theirs"
            );
        }
        let mut del = window.to_vec();
        del.push(n.as_str());
        let o = call(&s, a, &del);
        assert_eq!(err_id(&o), None, "delete_mine: {}", res(&o).to_json());
        let left = handles(&bytes_at(&s, a, head(&s)));
        let ok = ours.iter().all(|h| !left.contains(h)) && theirs.iter().all(|h| left.contains(h));
        assert!(
            ok,
            "delete_mine: moved {moved}: ours {ours:?} theirs {theirs:?} left {left:?}"
        );
    }
    let mut bytes = empty;
    for y in ["0", "2"] {
        let (from, to) = (format!("0,{y}"), format!("5,{y}"));
        let a = ["line", "--from", from.as_str(), "--to", to.as_str()];
        bytes = k2_mpc_dxf::edit::plan(&bytes, "entity add", &a)
            .expect("a line")
            .output;
    }
    let a = ["--window", "-1,-1,11,11", "--mine", "--count", "2"];
    let alone = match k2_mpc_dxf::edit::plan(&bytes, "entity delete", &a) {
        Ok(_) => "landed".to_owned(),
        Err(e) => k2_mpc_dxf::pack::pack_id(e.code.id),
    };
    assert_eq!(alone, "DXF-E004", "delete_mine: --mine on bytes alone");
    println!(
        "delete_mine: A's own deleted, B's kept; B's move made one theirs; bytes alone refused"
    );
}

/// mint_floor_after_outside_save: through the kit, on a file doc. An agent adds a line (the top
/// handle) and the version is indexed; another program then saves the drawing without that line
/// and with a stale `$HANDSEED`, and the save is indexed; the next add mints above the line's
/// handle, from the doc's mint floor the index kept, though the drawing itself no longer holds
/// it. Plants: `FloorUnreported`, `FloorIgnored`.
#[test]
pub fn mint_floor_after_outside_save() {
    static N: AtomicU64 = AtomicU64::new(0);
    let b = testgen::edit_sampler(Ver::R2018).build();
    let n = N.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("k2cad-floor-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("ws")).unwrap();
    let path = dir.join("ws").join("plan.dxf");
    std::fs::write(&path, &b.bytes).unwrap();
    let (_mgr, s, bot) = reopen(&dir);
    let o = call(&s, bot, &r(&add_line_at("1")));
    assert_eq!(
        err_id(&o),
        None,
        "mint_floor_after_outside_save: the first add"
    );
    let top = added_handle(&b.bytes, &bytes_at(&s, bot, head(&s))).expect("one new line");
    s.flush(bot).expect("a flush");
    index(&s);
    // another program saves the drawing as it was before the line, with a stale $HANDSEED
    let theirs = testgen::splice_header_value(&b.bytes, "$HANDSEED", "11");
    app_save(&path, &theirs);
    s.file_changed().unwrap();
    index(&s);
    let now = bytes_at(&s, bot, head(&s));
    let dropped = !handles(&now).contains(&top);
    assert!(
        dropped,
        "mint_floor_after_outside_save: the save dropped @h:{top:X}"
    );
    let o = call(&s, bot, &r(&add_line_at("2")));
    assert_eq!(
        err_id(&o),
        None,
        "mint_floor_after_outside_save: the add after"
    );
    let new = added_handle(&now, &bytes_at(&s, bot, head(&s))).expect("one new line");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        new > top,
        "mint_floor_after_outside_save: minted @h:{new:X}, at or below @h:{top:X}"
    );
    println!("mint_floor_after_outside_save: @h:{top:X} dropped by a save; next minted @h:{new:X}");
}
