//! A kit session for the verb rows: a PSD file on disk opened as a blob doc of the pack, its
//! participants, and calls through the pack's runner (`k2_mpc_psd::command::run`).
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use k2_mpc_base::blob::{BlobConfig, BlobStore};
use k2_mpc_base::errors::Value;
use k2_mpc_base::index::{Digest, IndexView, NodeKey};
use k2_mpc_base::session::{
    AuditEvent, BlobPack, BlobSession, ClaimId, Config, ConnId, Host, Participant, ParticipantKind,
    Rights, SessionManager, Stay,
};
use k2_mpc_base::store::{DocKey, DocStore, VersionId};
use k2_mpc_base::tools::{ToolOptions, ToolOutput};
use k2_mpc_psd::command::{self, Outcome, Run};
use k2_mpc_psd::PsdPack;

pub struct TestHost {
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

pub struct Fx {
    pub dir: PathBuf,
    pub host: Arc<TestHost>,
    pub mgr: SessionManager,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A fresh store, blob store and manager in a folder of their own.
pub fn fx(tag: &str) -> Fx {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2psd-verbs-{tag}-{}-{}",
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

impl Fx {
    /// The workspace folder the docs' files are in.
    pub fn ws(&self) -> PathBuf {
        self.dir.join("ws")
    }

    /// `bytes` opened as a doc with no file (nothing written back to disk), its first version
    /// indexed.
    pub fn open_mem(&self, name: &str, bytes: &[u8]) -> Arc<BlobSession> {
        let key = DocKey {
            space: "ws".into(),
            path: name.into(),
        };
        let s = self
            .mgr
            .open_blob(
                Arc::new(PsdPack) as Arc<dyn BlobPack>,
                &key,
                Some(&mut &bytes[..]),
            )
            .unwrap();
        index(&s);
        s
    }

    /// `bytes` written to the file `name` and opened as a doc, its first version indexed.
    pub fn open_file(&self, name: &str, bytes: &[u8]) -> Arc<BlobSession> {
        let path = self.ws().join(name);
        std::fs::write(&path, bytes).unwrap();
        let key = DocKey {
            space: "ws".into(),
            path: name.into(),
        };
        let s = self
            .mgr
            .open_blob_file(
                Arc::new(PsdPack) as Arc<dyn BlobPack>,
                &key,
                &path,
                &self.ws(),
            )
            .unwrap();
        index(&s);
        s
    }

    /// `pid` joins as `kind`, with every right.
    pub fn join(&self, s: &BlobSession, pid: &str, kind: ParticipantKind) -> ConnId {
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

/// Runs the current version's index job, if one is due.
pub fn index(s: &BlobSession) {
    if let Some(j) = s.index_job(None).unwrap() {
        j.run().expect("the index job records");
    }
}

pub fn head(s: &BlobSession) -> VersionId {
    s.status().unwrap().version
}

pub fn view(s: &BlobSession) -> IndexView {
    s.index_view(None).unwrap()
}

pub fn bytes_at(s: &BlobSession, c: ConnId, v: VersionId) -> Vec<u8> {
    let mut r = s.read_version(c, v).unwrap();
    let mut out = Vec::new();
    r.reader.read_to_end(&mut out).unwrap();
    out
}

pub fn sha(b: &[u8]) -> String {
    let d = Digest::of(b);
    let mut s = "sha256:".to_owned();
    for x in d.as_bytes() {
        s.push_str(&format!("{x:02x}"));
    }
    s
}

pub fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| (*w).to_owned()).collect()
}

/// The key of the node named `name` in the current version's index.
pub fn key_of(s: &BlobSession, name: &str) -> String {
    view(s)
        .nodes
        .iter()
        .find(|n| n.name == name)
        .unwrap_or_else(|| panic!("no layer {name}"))
        .key
        .as_str()
        .to_owned()
}

/// The current version's node `key`.
pub fn node(s: &BlobSession, key: &str) -> k2_mpc_base::index::IndexNode {
    view(s)
        .nodes
        .into_iter()
        .find(|n| n.key.as_str() == key)
        .unwrap_or_else(|| panic!("no node {key}"))
}

/// `c` claims the node `key`.
pub fn claim(s: &BlobSession, c: ConnId, key: &str) -> ClaimId {
    s.claim_nodes(c, &[NodeKey::parse(key).expect("a key")], None, None)
        .unwrap_or_else(|e| panic!("claim {key}: {e}"))
        .id
}

/// `calls` run for `c` on version `base`, then the new version indexed (as a host's job would).
pub fn run_on(s: &BlobSession, c: ConnId, base: VersionId, calls: &[Vec<String>]) -> Outcome {
    run_with(s, c, base, calls, &Run::new())
}

pub fn run_with(
    s: &BlobSession,
    c: ConnId,
    base: VersionId,
    calls: &[Vec<String>],
    how: &Run,
) -> Outcome {
    let o = command::run(s, c, base, calls, how, &ToolOptions::new())
        .unwrap_or_else(|e| panic!("{calls:?}: the runner failed: {e}"));
    index(s);
    o
}

pub fn get<'v>(v: &'v Value, path: &[&str]) -> &'v Value {
    static NULL: Value = Value::Null;
    path.iter().fold(v, |v, k| v.get(k).unwrap_or(&NULL))
}

/// The result's error id.
pub fn err_id(o: &ToolOutput) -> Option<String> {
    get(o.result()?, &["error", "id"])
        .as_str()
        .map(str::to_owned)
}

/// The result's error message.
pub fn err_message(o: &ToolOutput) -> String {
    o.result()
        .map(|r| {
            get(r, &["error", "message"])
                .as_str()
                .unwrap_or("")
                .to_owned()
        })
        .unwrap_or_default()
}

/// What an outcome came to, in a line: `v<N>` for a version made, else what stopped it.
pub fn outcome(o: &Outcome) -> String {
    match o {
        Outcome::Ran { output, .. } => match (output.version_made(), err_id(output)) {
            (Some(v), _) => format!("v{v}"),
            (None, Some(id)) => format!("{id}: {}", err_message(output)),
            (None, None) => "no version".into(),
        },
        Outcome::Held(h) => format!("held: {}", h.to_value().to_json()),
        Outcome::Claimed { layer, by, .. } => format!("claimed: {layer} by {by}"),
        Outcome::NotClaimed { layers } => format!("not claimed: {layers:?}"),
        Outcome::Busy { holder, .. } => format!("busy: {holder}"),
        _ => "another outcome".into(),
    }
}

/// The plant the env names (`PSD_VERB_PLANT`), echoed, around `f`.
pub fn planted<R>(f: impl FnOnce() -> R) -> R {
    const PLANTS: [&str; 7] = [
        "neighbour-touched",
        "in-place",
        "claim-ignored",
        "parallel-runs",
        "verb-log-skipped",
        "verb-log-on-refusal",
        "digest-skipped",
    ];
    match std::env::var("PSD_VERB_PLANT")
        .ok()
        .filter(|p| !p.is_empty())
    {
        Some(p) => {
            let name = PLANTS
                .into_iter()
                .find(|x| *x == p)
                .unwrap_or_else(|| panic!("unknown plant {p}"));
            eprintln!("plant: {name}");
            k2_mpc_psd::mutant::with(name, f)
        }
        None => {
            eprintln!("plant: none");
            f()
        }
    }
}

/// How many times `needle` is in the store file's bytes (a purge or an erasure rewrites the file,
/// so content it removed is gone from it too).
pub fn store_hits(f: &Fx, needle: &str) -> usize {
    let b = std::fs::read(f.dir.join("docs.redb")).unwrap();
    b.windows(needle.len())
        .filter(|w| *w == needle.as_bytes())
        .count()
}
