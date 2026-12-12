//! A live session over a workbook file: the kit's session manager, a store, a blob store for
//! the carrier, and a host that grants everyone everything; the sample workbook the live rows
//! share.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use k2_mpc_base::blob::{BlobConfig, BlobStore};
use k2_mpc_base::doc::Neutral;
use k2_mpc_base::elem::Value;
use k2_mpc_base::session::{
    AuditEvent, Config, ConnId, EditOptions, Host, Participant, ParticipantKind, Rights, Session,
    SessionError, SessionManager, Stay,
};
use k2_mpc_base::store::{DocKey, DocStore};
use k2_mpc_base::tools::{ToolOutput, ToolRunError};
use k2_mpc_xlsx::live::{XlsxLive, CELLS, ROWS};

use super::{fcell, inline, num, row, Book, SheetSpec};

pub struct TestHost {
    pub now: AtomicU64,
    pub events: Mutex<Vec<AuditEvent>>,
}

impl Host for TestHost {
    fn rights(&self, _who: &Participant, _key: &DocKey) -> Rights {
        Rights::full()
    }
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn on_event(&self, e: &AuditEvent) {
        self.events.lock().unwrap().push(e.clone());
    }
}

pub struct Fx {
    dir: PathBuf,
    pub ws: PathBuf,
    pub host: Arc<TestHost>,
    pub mgr: SessionManager,
    pub pack: Arc<XlsxLive>,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

pub const NAME: &str = "book.xlsx";

/// A fixture with the kit's default config, as `set` changes it.
pub fn fx(tag: &str, set: impl FnOnce(&mut Config)) -> Fx {
    fx_with(tag, set, XlsxLive::default())
}

/// [`fx`] with a pack of its own (other limits).
pub fn fx_with(tag: &str, set: impl FnOnce(&mut Config), pack: XlsxLive) -> Fx {
    static N: AtomicU64 = AtomicU64::new(0);
    let p = std::env::temp_dir().join(format!(
        "k2xlsx-live-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&p);
    let ws = p.join("ws");
    fs::create_dir_all(&ws).unwrap();
    let ws = fs::canonicalize(ws).unwrap();
    let host = Arc::new(TestHost {
        now: AtomicU64::new(1_793_111_400_000),
        events: Mutex::new(Vec::new()),
    });
    let store = Arc::new(DocStore::open(p.join("docs.redb")).unwrap());
    let h = host.clone();
    let blobs = Arc::new(
        BlobStore::open(
            store.clone(),
            p.join("blobs"),
            BlobConfig::default(),
            Arc::new(move || h.now_ms()),
        )
        .unwrap(),
    );
    let mut c = Config::default();
    c.edit_rate_per_s = 1_000_000;
    c.edit_burst = 1_000_000;
    set(&mut c);
    let mgr = SessionManager::new(store, host.clone(), c).with_blob_store(blobs);
    Fx {
        dir: p,
        ws,
        host,
        mgr,
        pack: Arc::new(pack),
    }
}

pub fn key() -> DocKey {
    DocKey {
        space: "ws".into(),
        path: NAME.into(),
    }
}

impl Fx {
    pub fn path(&self) -> PathBuf {
        self.ws.join(NAME)
    }
    pub fn write(&self, bytes: &[u8]) {
        fs::write(self.path(), bytes).unwrap();
    }
    /// The file's bytes now.
    pub fn bytes(&self) -> Vec<u8> {
        fs::read(self.path()).unwrap()
    }
    pub fn try_open(&self) -> Result<Arc<Session>, SessionError> {
        self.mgr
            .open_file(self.pack.clone(), &key(), &self.path(), &self.ws)
    }
    pub fn open(&self) -> Arc<Session> {
        self.try_open().expect("the workbook opens live")
    }
    pub fn join(&self, s: &Session, pid: &str, kind: ParticipantKind) -> ConnId {
        s.join(
            Participant::new(pid, pid, "#123456", kind, "cli"),
            Stay::Held,
        )
        .unwrap()
        .conn
    }
    pub fn person(&self, s: &Session) -> ConnId {
        self.join(s, "ada", ParticipantKind::Person)
    }
    pub fn agent(&self, s: &Session, pid: &str) -> ConnId {
        self.join(s, pid, ParticipantKind::Agent)
    }
}

pub fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

/// Run a verb as `c`, with no base.
pub fn run(s: &Session, c: ConnId, a: &[&str]) -> Result<ToolOutput, ToolRunError> {
    s.run_tool(c, ROWS, &args(a), b"")
}

/// Run an edit verb as `c` with `--base v`.
pub fn run_at(s: &Session, c: ConnId, v: u64, a: &[&str]) -> Result<ToolOutput, ToolRunError> {
    let mut all = args(a);
    all.push("--base".into());
    all.push(v.to_string());
    s.run_tool(c, ROWS, &all, b"")
}

/// Run an edit verb as `c`, with the doc's version now as its base.
pub fn run_based(s: &Session, c: ConnId, a: &[&str]) -> Result<ToolOutput, ToolRunError> {
    let v = s.status().unwrap().version;
    run_at(s, c, v, a)
}

/// Run an edit verb as `c` with `--base v` and `input` on its stdin.
pub fn run_in(
    s: &Session,
    c: ConnId,
    v: u64,
    a: &[&str],
    input: &[u8],
) -> Result<ToolOutput, ToolRunError> {
    let mut all = args(a);
    all.push("--base".into());
    all.push(v.to_string());
    s.run_tool(c, ROWS, &all, input)
}

pub fn stdout(o: &ToolOutput) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// The live doc's roots, as `c` sees them: from the view an edit closure gets, with no edit
/// (a read renders the file, which a changed live workbook can't until the splice lands).
pub fn content(s: &Session, c: ConnId) -> Vec<(String, Neutral)> {
    let mut out = None;
    s.edit_ops_with(c, &EditOptions::new(), |v| {
        out = Some(v.content());
        Ok::<_, ()>(Vec::new())
    })
    .expect("a view");
    out.expect("the closure ran")
}

pub fn map_get(c: &[(String, Neutral)], root: &str, k: &str) -> Option<String> {
    match &c.iter().find(|(r, _)| r == root)?.1 {
        Neutral::Map(m) => m.get(k).and_then(Value::as_str).map(str::to_owned),
        _ => None,
    }
}

pub fn list_keys(c: &[(String, Neutral)], root: &str) -> Vec<String> {
    match c.iter().find(|(r, _)| r == root).map(|(_, n)| n) {
        Some(Neutral::List(l)) => l.iter().map(|(k, _)| k.as_str().to_owned()).collect(),
        _ => Vec::new(),
    }
}

/// A cell register's raw value in `cells`.
pub fn reg(c: &[(String, Neutral)], row: &str, col: u64) -> Option<String> {
    map_get(c, CELLS, &format!("{row}\u{1f}c{col}"))
}

/// The sample workbook: `Data` (sheetId 3) with rows 1, 2, 3, 5, 6 and 10 (a blank run of one
/// above row 5 and of three above row 10), values in A and B, a formula in `C6`; `Calc` (sheetId
/// 7) with formulas over `Data`: an area, a cell, a whole column, a whole row, and one with an
/// array constant and a string literal spelling a token's body.
pub fn sample() -> Vec<u8> {
    let data = [
        row(1, &[inline("A1", "Item"), inline("B1", "Qty")]),
        row(2, &[inline("A2", "a"), num("B2", "2")]),
        row(3, &[inline("A3", "b"), num("B3", "3")]),
        row(5, &[inline("A5", "c"), num("B5", "5")]),
        row(
            6,
            &[inline("A6", "d"), num("B6", "6"), fcell("C6", "B6*2", "12")],
        ),
        row(10, &[inline("A10", "e"), num("B10", "10")]),
    ]
    .concat();
    let calc = [
        row(1, &[fcell("A1", "SUM(Data!B2:B10)", "26")]),
        row(2, &[fcell("A2", "Data!B5*2", "10")]),
        row(3, &[fcell("A3", "SUM(Data!$B:$B)", "26")]),
        row(4, &[fcell("A4", "SUM(Data!2:2)", "2")]),
        row(
            5,
            &[fcell("A5", "SUM(Data!B2,{1,2;3,4})&\"{s3|r1,c1}\"", "12")],
        ),
    ]
    .concat();
    Book::new(vec![
        SheetSpec::new("Data", 3, &data),
        SheetSpec::new("Calc", 7, &calc),
    ])
    .bytes()
}

/// An app's save: written beside the file, then renamed over it.
pub fn app_save(path: &std::path::Path, bytes: &[u8]) {
    let tmp = path.with_file_name(".app-save.tmp");
    fs::write(&tmp, bytes).unwrap();
    fs::rename(&tmp, path).unwrap();
}

/// One part's bytes, by its name in the package.
pub fn entry(bytes: &[u8], name: &str) -> Option<Vec<u8>> {
    let p =
        k2_mpc_opc::OpcPackage::open(bytes, &k2_mpc_xlsx::XlsxLimits::default().package).ok()?;
    p.content(&name.to_ascii_lowercase()).map(<[u8]>::to_vec)
}
