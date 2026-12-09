//! A native doc's store bytes, for a row that compares two builds: this binary writes the same
//! store three times or more (fixed keys, a fixed host clock, the same edits by a person and an
//! agent, a close that cuts the doc, a reopen and more edits, a close), at the same path, and
//! rewrites each with the store's own rewrite, whose layout depends only on the rows. The bytes
//! that still differ between one build's writes are the rows' own random values (the store's
//! salt, each new store's nonce, the bytes sealed with them); the writers' ids come from a
//! fixed list through the kit's test hook for its client-ID draws. The store also records its
//! file's identity (device and inode), which follows the file, not the build. With
//! `MPC_STORE_BYTES_OUT=<dir>` it saves the files there (`store-1.redb` ... rewritten,
//! `raw-1.redb` ... as written, `store-1.id` the rewritten file's `dev ino`), so a release job
//! runs this file on two builds (it uses only the public API) and compares them: each build's
//! random positions must be the same set, and outside them and the file-identity bytes (found by
//! value) the two builds' stores must be byte-equal, and the same length. A stored name or value
//! one build changed shows there. Here it checks that the writes are comparable at all: the
//! same length, and most bytes equal.

#![cfg(feature = "native")]

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use k2_mpc_base::session::{
    AuditEvent, Config, DocEngine, Host, OpenOptions, Participant, ParticipantKind, Rights,
    SessionManager, Stay, TextFilePack,
};
use k2_mpc_base::store::{DocKey, DocStore};
use k2_mpc_base::text::diff::Hunk;
use k2_mpc_base::Edit;

const MD: TextFilePack = TextFilePack::new("markdown", 16 << 20);
const ROOT: &str = TextFilePack::ROOT;

/// The host: full rights, a clock the row moves.
struct H(AtomicU64);

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full()
    }
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

/// The host's keys for native docs: derived from the doc's id, so never another doc's.
struct Keys;

impl k2_mpc_base::session::NativeKeysFor for Keys {
    fn keys(&self, _: &DocKey, id: &k2_mpc_base::NativeDocId) -> Option<k2_mpc_base::NativeKeys> {
        let b = id.bytes();
        let (mut digest, mut secret) = ([7u8; 32], [9u8; 32]);
        digest[..24].copy_from_slice(&b);
        secret[8..].copy_from_slice(&b);
        Some(k2_mpc_base::NativeKeys::new(digest, secret))
    }
}

fn insert(at: usize, s: &str) -> Vec<Edit> {
    vec![Edit::Text {
        root: ROOT.to_owned(),
        hunks: vec![Hunk {
            start: at,
            end: at,
            insert: s.to_owned(),
        }],
    }]
}

/// One write of the store: its bytes as written, as rewritten, and its file's `dev ino`.
type Write = (Vec<u8>, Vec<u8>, String);

/// Write the row's store at `dir/d.redb` and return its bytes as written, and as the store's
/// own rewrite leaves them ([`DocStore::rewrite_file`]: every table copied in key order into a
/// fresh file, one transaction). The file as written depends on the order of its commits' page
/// allocations, which differs from write to write; the rewritten file holds the same rows in a
/// layout that depends only on them, so its bytes differ only where the rows' own values do.
fn write_store(dir: &Path) -> Write {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).unwrap();
    let file = dir.join("d.redb");
    // the writers' ids drawn from a fixed list (the kit's test hook for its client-ID draws),
    // the same in every write and on both builds: the ids, and every row ordered or sized by
    // them, are then the same bytes, and only the store's own random values differ
    let draws = (0..4096u64).map(|i| (1u64 << 52) + 7 * i + 1);
    k2_mpc_base::differential::with_client_draws(draws, || {
        let store = Arc::new(DocStore::open(&file).unwrap());
        let host = Arc::new(H(AtomicU64::new(1_000_000)));
        let mut c = Config::default();
        c.edit_rate_per_s = 1 << 30;
        c.edit_burst = 1 << 30;
        c.idle_leave_ms = u64::MAX / 4;
        c.native_beta = true;
        let mgr =
            SessionManager::new(store.clone(), host.clone(), c).with_native_keys(Arc::new(Keys));
        let key = DocKey {
            space: "ws".into(),
            path: "bytes.md".into(),
        };
        let opts = OpenOptions::new().engine(DocEngine::Native);
        let mut len = 2;
        for round in 0..2u64 {
            let s = mgr
                .open_with(Arc::new(MD), &key, Some(b"x\n".as_slice()), &opts)
                .unwrap();
            let pat = Participant::new("pat", "pat", "#2563eb", ParticipantKind::Person, "tab");
            let bot = Participant::new("bot", "bot", "#7c3aed", ParticipantKind::Agent, "cli");
            let p = s.join(pat, Stay::Held).unwrap().conn;
            let a = s.join(bot, Stay::Held).unwrap().conn;
            for k in 0..40u64 {
                host.0.fetch_add(10, Ordering::SeqCst);
                let (conn, t) = if k % 4 == 3 { (a, "b") } else { (p, "a") };
                s.edit(conn, insert(len, t), None)
                    .expect("control: the edit lands");
                len += 1;
            }
            drop(s);
            host.0.fetch_add(10, Ordering::SeqCst);
            assert!(
                mgr.close(&key, "row").unwrap(),
                "control: round {round}: the host closed the doc"
            );
            host.0.fetch_add(2_000, Ordering::SeqCst);
            mgr.tick().unwrap();
        }
    });
    let raw = std::fs::read(&file).unwrap();
    {
        let store = DocStore::open(&file).unwrap();
        store.rewrite_file().unwrap();
    }
    (raw, std::fs::read(&file).unwrap(), file_identity(&file))
}

/// The store file's identity as the file system gives it, `dev ino` (Unix; empty elsewhere): the
/// store records it (the writer incarnation, `store/incarnation.rs`) to tell a copy or a
/// restore from the file it wrote, so those bytes follow the file, never the build.
fn file_identity(file: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(file).unwrap();
        format!("{} {}", m.dev(), m.ino())
    }
    #[cfg(not(unix))]
    {
        let _ = file;
        String::new()
    }
}

/// FNV-1a, 64 bits: a digest with no dependency, the same on every build.
fn fnv(bytes: impl IntoIterator<Item = u8>) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

#[test]
fn a_native_store_writes_the_same_bytes_but_its_random_values() {
    let dir = std::env::temp_dir().join("k2mb-native-store-bytes");
    let out = std::env::var_os("MPC_STORE_BYTES_OUT").map(std::path::PathBuf::from);
    // three writes, or `MPC_STORE_BYTES_WRITES` (a release job takes more, so a value that
    // varies only by chance, as the order of two random writer ids does, varies in its sample)
    let n = std::env::var("MPC_STORE_BYTES_WRITES")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(3)
        .max(2);
    let writes: Vec<Write> = (0..n).map(|_| write_store(&dir)).collect();
    let _ = std::fs::remove_dir_all(&dir);
    if let Some(out) = &out {
        std::fs::create_dir_all(out).unwrap();
        for (i, (raw, rewritten, id)) in writes.iter().enumerate() {
            std::fs::write(out.join(format!("raw-{}.redb", i + 1)), raw).unwrap();
            std::fs::write(out.join(format!("store-{}.redb", i + 1)), rewritten).unwrap();
            std::fs::write(out.join(format!("store-{}.id", i + 1)), id).unwrap();
        }
    }
    // the bytes that differ between this process's writes, as written and as rewritten
    let masked = |pick: fn(&Write) -> &Vec<u8>| {
        let one = pick(&writes[0]);
        for w in &writes[1..] {
            assert_eq!(
                one.len(),
                pick(w).len(),
                "row: writes of the same store are the same length"
            );
        }
        (0..one.len())
            .filter(|&i| writes[1..].iter().any(|w| pick(w)[i] != one[i]))
            .count()
    };
    let (raw_mask, mask) = (masked(|w| &w.0), masked(|w| &w.1));
    let one = &writes[0].1;
    println!(
        "STORE-BYTES len={} masked={mask} raw_len={} raw_masked={raw_mask} digest={:016x} saved={}",
        one.len(),
        writes[0].0.len(),
        fnv(one.iter().copied()),
        out.is_some()
    );
    assert!(
        mask * 20 < one.len(),
        "row: most bytes of the rewritten store are equal between writes ({mask} of {} differ)",
        one.len()
    );
}
