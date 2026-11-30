//! Read only: how many stored rows in a home name a path under
//! `<user home>/<name>` (K2 0.46.20's Move back, PRD 12.3.5, Q19). The same
//! store items as the rewrite, planned with the reverse rule
//! (`<name>` back to `<back_to>`) and never applied: each planned change is
//! a row that still names the moved home.
//!
//! **Accepted deviation (the Steward's v2.4 review; PRD 12.3.5):** this
//! counts 14 of the rewrite's 17 store items. The thread store and
//! `docs.redb` change only at a workspace move (row I5), which K2 0.46.20
//! never runs; the home move alone leaves both as they were, so they aren't
//! counted.

use std::path::Path;

use rusqlite::{Connection, OpenFlags};

use super::{is_file, main_dbs, sqlite, Rule};

/// The rows of the home's stores whose paths are under
/// `<user_home>/<name>`.
pub fn rows_under(home: &Path, user_home: &Path, name: &str, back_to: &str) -> Result<usize, String> {
    let rule = Rule::for_home(user_home, name, back_to, Vec::new());
    let mut n = 0;
    for (store, path) in main_dbs(home) {
        n += count_store(&path, &store, sqlite::MAIN, &rule)?;
    }
    for (store, items) in [("usage/tokens.sqlite", sqlite::TOKENS), ("skin.db", sqlite::SKIN)] {
        let path = home.join(store);
        if is_file(&path) {
            n += count_store(&path, store, items, &rule)?;
        }
    }
    Ok(n)
}

fn count_store(path: &Path, store: &str, items: &[sqlite::Item], rule: &Rule) -> Result<usize, String> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX).map_err(|e| format!("{store}: {e}"))?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| format!("{store}: {e}"))?;
    Ok(sqlite::plan(&conn, store, items, rule)?.len())
}
