//! Test-only: damage to one doc's rows in a store file nobody holds
//! (`session/grouped_commit_tests/damaged_rows.rs`), in every table a doc has
//! ([`super::DOC_TABLES`], so a table added later is in the rows by itself).

use std::path::Path;

use redb::{Database, ReadableTable};

use super::{history, DocId, DocRows, DOC_TABLES, META};

/// What becomes of a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum How {
    /// Bytes no kit ever wrote.
    Garbage,
    /// As a later kit may write it: the row, and more after it.
    Longer,
}

impl How {
    fn bytes(self, v: &[u8]) -> Vec<u8> {
        match self {
            Self::Garbage => vec![0xff; 3],
            Self::Longer => [v, &[1, 2, 3]].concat(),
        }
    }
}

/// Every table a doc has rows in, by name.
pub(crate) fn doc_tables() -> Vec<String> {
    let names = DOC_TABLES.iter().map(|(t, _)| t.name().to_owned());
    names.collect()
}

/// Every row of doc `id` in `table` of the store file at `path`, damaged; with none, one no kit ever
/// wrote, put there. How many there were.
pub(crate) fn damage(path: &Path, table: &str, id: DocId, how: How) -> usize {
    let db = Database::open(path).unwrap();
    let w = db.begin_write().unwrap();
    let (rows, _) = DOC_TABLES.iter().find(|(t, _)| t.name() == table).unwrap();
    let n = match history::has_table(&w, table).unwrap() {
        true => rows_in(&w, *rows, id, how),
        false => 0,
    };
    if n == 0 {
        put(&w, *rows, id);
    }
    w.commit().unwrap();
    n
}

/// One row at a key the table could have for doc `id`, its bytes no kit's.
fn put(w: &redb::WriteTransaction, rows: DocRows, id: DocId) {
    let v: &[u8] = &[0xff; 3];
    match rows {
        DocRows::One(t) => drop(w.open_table(t).unwrap().insert(id, v).unwrap()),
        DocRows::Pair(t) => drop(w.open_table(t).unwrap().insert((id, 1), v).unwrap()),
        DocRows::Slot(t) => drop(w.open_table(t).unwrap().insert((id, 0), v).unwrap()),
        DocRows::Clock(t) => drop(w.open_table(t).unwrap().insert((id, 1, 1), v).unwrap()),
        DocRows::Elem(t) => drop(
            w.open_table(t)
                .unwrap()
                .insert((id, "r", "k", 0), v)
                .unwrap(),
        ),
        DocRows::Named(t) => drop(w.open_table(t).unwrap().insert((id, "k"), v).unwrap()),
        DocRows::Bytes(t) => {
            let k: &[u8] = b"k";
            drop(w.open_table(t).unwrap().insert((id, k), v).unwrap());
        }
        DocRows::Owner(t) => drop(w.open_table(t).unwrap().insert((id, 1), "").unwrap()),
    }
}

fn rows_in(w: &redb::WriteTransaction, rows: DocRows, id: DocId, how: How) -> usize {
    // each row of the doc's range, read first and written back changed
    macro_rules! each {
        ($t:expr, $range:expr, $own:expr, $key:expr) => {{
            let mut t = w.open_table($t).unwrap();
            let all: Vec<_> = t
                .range($range)
                .unwrap()
                .map(|kv| kv.map(|(k, v)| ($own(k.value()), v.value().to_vec())))
                .collect::<Result<_, _>>()
                .unwrap();
            for (k, v) in &all {
                t.insert($key(k), how.bytes(v).as_slice()).unwrap();
            }
            all.len()
        }};
    }
    match rows {
        DocRows::One(t) => each!(t, id..=id, |k: u64| k, |k: &u64| *k),
        DocRows::Pair(t) => each!(t, (id, 0)..=(id, u64::MAX), |k: (u64, u64)| k, |k: &(
            u64,
            u64
        )| {
            *k
        }),
        DocRows::Slot(t) => each!(t, (id, 0)..=(id, u8::MAX), |k: (u64, u8)| k, |k: &(
            u64,
            u8
        )| *k),
        DocRows::Clock(t) => each!(
            t,
            (id, 0, 0)..=(id, u64::MAX, u64::MAX),
            |k: (u64, u64, u64)| k,
            |k: &(u64, u64, u64)| *k
        ),
        DocRows::Elem(t) => {
            let own = |k: (u64, &str, &str, u8)| (k.0, k.1.to_owned(), k.2.to_owned(), k.3);
            let mut t = w.open_table(t).unwrap();
            let all: Vec<_> = t
                .range((id, "", "", 0)..(id + 1, "", "", 0))
                .unwrap()
                .map(|kv| kv.map(|(k, v)| (own(k.value()), v.value().to_vec())))
                .collect::<Result<_, _>>()
                .unwrap();
            for ((d, a, b, c), v) in &all {
                t.insert((*d, a.as_str(), b.as_str(), *c), how.bytes(v).as_slice())
                    .unwrap();
            }
            all.len()
        }
        DocRows::Named(t) => {
            let mut t = w.open_table(t).unwrap();
            let all: Vec<_> = t
                .range((id, "")..(id + 1, ""))
                .unwrap()
                .map(|kv| kv.map(|(k, v)| (k.value().1.to_owned(), v.value().to_vec())))
                .collect::<Result<_, _>>()
                .unwrap();
            for (k, v) in &all {
                t.insert((id, k.as_str()), how.bytes(v).as_slice()).unwrap();
            }
            all.len()
        }
        DocRows::Bytes(t) => {
            let mut t = w.open_table(t).unwrap();
            let none: &[u8] = &[];
            let all: Vec<_> = t
                .range((id, none)..(id + 1, none))
                .unwrap()
                .map(|kv| kv.map(|(k, v)| (k.value().1.to_vec(), v.value().to_vec())))
                .collect::<Result<_, _>>()
                .unwrap();
            for (k, v) in &all {
                t.insert((id, k.as_slice()), how.bytes(v).as_slice())
                    .unwrap();
            }
            all.len()
        }
        DocRows::Owner(t) => {
            let mut t = w.open_table(t).unwrap();
            let all: Vec<_> = t
                .range((id, 0)..=(id, u64::MAX))
                .unwrap()
                .map(|kv| kv.map(|(k, v)| (k.value(), v.value().to_owned())))
                .collect::<Result<_, _>>()
                .unwrap();
            for (k, v) in &all {
                let v = match how {
                    How::Garbage => String::new(),
                    How::Longer => format!("{v}\u{1}more"),
                };
                t.insert(*k, v.as_str()).unwrap();
            }
            all.len()
        }
    }
}

/// A row of `meta` (the store's own table, a doc's floors and marks among them), as it is.
pub(crate) fn put_meta(path: &Path, key: &str, value: u64) {
    let db = Database::open(path).unwrap();
    let w = db.begin_write().unwrap();
    w.open_table(META).unwrap().insert(key, value).unwrap();
    w.commit().unwrap();
}

/// [`put_meta`]'s row, while no one holds the store.
pub(crate) fn meta_row(path: &Path, key: &str) -> Option<u64> {
    let db = Database::open(path).unwrap();
    let r = db.begin_read().unwrap();
    let t = r.open_table(META).unwrap();
    let v = t.get(key).unwrap().map(|v| v.value());
    v
}

/// The rows of `meta` whose key starts with `prefix`: the rest of the key, and the value.
pub(crate) fn meta_rows(path: &Path, prefix: &str) -> Vec<(String, u64)> {
    let db = Database::open(path).unwrap();
    let r = db.begin_read().unwrap();
    let t = r.open_table(META).unwrap();
    let end = format!("{prefix}~");
    let rows = t.range(prefix..end.as_str()).unwrap().map(|kv| {
        let (k, v) = kv.unwrap();
        (k.value()[prefix.len()..].to_owned(), v.value())
    });
    rows.collect()
}

/// Every row of doc `id` in `table` (one keyed by the doc and a number) gone. How many there were.
pub(crate) fn clear(path: &Path, table: &str, id: DocId) -> usize {
    let db = Database::open(path).unwrap();
    let w = db.begin_write().unwrap();
    let rows = DOC_TABLES.iter().find(|(t, _)| t.name() == table);
    let Some((DocRows::Pair(t), _)) = rows else {
        unreachable!("{table}: not keyed by the doc and a number");
    };
    let mut n = 0;
    w.open_table(*t)
        .unwrap()
        .retain_in((id, 0)..=(id, u64::MAX), |_, _| {
            n += 1;
            false
        })
        .unwrap();
    w.commit().unwrap();
    n
}

/// Every row of `meta` whose key starts with `prefix` gone. How many there were.
pub(crate) fn clear_meta(path: &Path, prefix: &str) -> usize {
    let rows = meta_rows(path, prefix);
    let db = Database::open(path).unwrap();
    let w = db.begin_write().unwrap();
    for (rest, _) in &rows {
        let key = format!("{prefix}{rest}");
        w.open_table(META).unwrap().remove(key.as_str()).unwrap();
    }
    w.commit().unwrap();
    rows.len()
}
