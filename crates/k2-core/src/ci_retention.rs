//! CI history retention (0.47.6, before CI on compute is switched on):
//! the CI tables grow with every run and nothing else ever deletes from
//! them. A daily pass (the CI loop, `k2-daemon` `ci_engine`) keeps them
//! bounded:
//!
//! - check runs (`ci_runs` of kind `checks`, ended) and their `ci_checks`,
//!   `ci_test_jobs`, `ci_test_failures` and `ci_test_stats` rows older than
//!   [`KEEP_SECS`] (90 days: the longest window `k2 ci stats` reads);
//! - the failure messages (the bulky part) of `ci_test_failures` rows older
//!   than [`MESSAGE_KEEP_SECS`] (30 days: the flaky window); the rows stay
//!   for the counts.
//!
//! Release runs (`ci_runs` of kind `release`) are kept: `k2 ci evidence`
//! and App update evidence name them, and there are few. A running run is
//! never touched. At most [`BATCH`] rows per table per pass, so a first
//! pass over a large backlog never holds the database for long.

use rusqlite::{params, Connection};

/// How long CI history is kept.
pub const KEEP_SECS: i64 = crate::ci_stats::MAX_DAYS * 86_400;
/// How long a failure keeps its message.
pub const MESSAGE_KEEP_SECS: i64 = crate::ci_tests::FLAKY_WINDOW_SECS;
/// Most rows one pass deletes (or clears) per table.
pub const BATCH: i64 = 5_000;

/// What one pass did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pruned {
    pub runs: usize,
    pub checks: usize,
    pub test_jobs: usize,
    pub failures: usize,
    pub messages: usize,
    pub stats: usize,
}

impl Pruned {
    pub fn total(&self) -> usize {
        self.runs + self.checks + self.test_jobs + self.failures + self.messages + self.stats
    }
}

/// One pass at `now` (unix seconds), in one transaction.
pub fn prune(conn: &Connection, now: i64) -> Result<Pruned, String> {
    let cut = now - KEEP_SECS;
    let msg_cut = now - MESSAGE_KEEP_SECS;
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let e = |r: rusqlite::Result<usize>| r.map_err(|e| e.to_string());
    const OLD_RUNS: &str = "SELECT id FROM ci_runs WHERE kind = 'checks' AND state != 'running' AND created_at < ?1 ORDER BY created_at LIMIT ?2";
    let checks = e(tx.execute(&format!("DELETE FROM ci_checks WHERE run_id IN ({OLD_RUNS})"), params![cut, BATCH]))?;
    let runs = e(tx.execute(&format!("DELETE FROM ci_runs WHERE id IN ({OLD_RUNS})"), params![cut, BATCH]))?;
    let test_jobs = e(tx.execute("DELETE FROM ci_test_jobs WHERE rowid IN (SELECT rowid FROM ci_test_jobs WHERE at < ?1 LIMIT ?2)", params![cut, BATCH]))?;
    let failures = e(tx.execute("DELETE FROM ci_test_failures WHERE id IN (SELECT id FROM ci_test_failures WHERE at < ?1 LIMIT ?2)", params![cut, BATCH]))?;
    let messages = e(tx.execute(
        "UPDATE ci_test_failures SET message = NULL WHERE id IN (SELECT id FROM ci_test_failures WHERE at < ?1 AND message IS NOT NULL LIMIT ?2)",
        params![msg_cut, BATCH],
    ))?;
    let stats = e(tx.execute("DELETE FROM ci_test_stats WHERE rowid IN (SELECT rowid FROM ci_test_stats WHERE last_seen < ?1 LIMIT ?2)", params![cut, BATCH]))?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(Pruned { runs, checks, test_jobs, failures, messages, stats })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;
    const NOW: i64 = 1_000 * DAY;

    fn conn() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        for sql in [
            include_str!("../drizzle_sql/0273_ci.sql"),
            include_str!("../drizzle_sql/0287_ci_release.sql"),
            include_str!("../drizzle_sql/0295_ci_test_history.sql"),
        ] {
            c.execute_batch(sql).unwrap();
        }
        c
    }

    /// One row in each CI table, `age_days` old.
    fn put(c: &Connection, tag: &str, age_days: i64, kind: &str, state: &str) {
        let at = NOW - age_days * DAY;
        c.execute(
            "INSERT INTO ci_runs (id, workspace_id, sha, trigger, state, created_at, kind) VALUES (?1, 'ws', 'abc', 'watch', ?2, ?3, ?4)",
            params![format!("run-{tag}"), state, at, kind],
        )
        .unwrap();
        c.execute("INSERT INTO ci_checks (run_id, name, job_id, state) VALUES (?1, 'unit', ?2, 'success')", params![format!("run-{tag}"), format!("job-{tag}")]).unwrap();
        c.execute("INSERT INTO ci_test_jobs (job_id, workspace_id, check_name, run_id, state, at) VALUES (?1, 'ws', 'unit', ?2, 'done', ?3)", params![format!("job-{tag}"), format!("run-{tag}"), at])
            .unwrap();
        c.execute(
            "INSERT INTO ci_test_failures (workspace_id, check_name, test_id, name, kind, mark, job_id, message, at) VALUES ('ws', 'unit', ?1, ?1, 'failure', 'new', ?2, 'thread panicked at …', ?3)",
            params![format!("t-{tag}"), format!("job-{tag}"), at],
        )
        .unwrap();
        c.execute(
            "INSERT INTO ci_test_stats (workspace_id, check_name, test_id, name, runs, first_seen, last_seen) VALUES ('ws', 'unit', ?1, ?1, 1, ?2, ?2)",
            params![format!("t-{tag}"), at],
        )
        .unwrap();
    }

    fn count(c: &Connection, sql: &str) -> i64 {
        c.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    /// 100-day-old CI history goes from all five tables; 5-day-old stays
    /// whole; a 40-day-old failure keeps its row but loses its message;
    /// a release run and a running run are never pruned; a second pass
    /// finds nothing.
    #[test]
    fn old_ci_history_goes_and_recent_history_stays() {
        let c = conn();
        put(&c, "old", 100, "checks", "passed");
        put(&c, "new", 5, "checks", "failed");
        put(&c, "mid", 40, "checks", "failed");
        put(&c, "rel", 100, "release", "passed");
        put(&c, "run", 100, "checks", "running");
        let p = prune(&c, NOW).unwrap();
        assert_eq!((p.runs, p.checks), (1, 1), "only the old ended check run: {p:?}");
        assert_eq!((p.test_jobs, p.failures, p.stats), (3, 3, 3), "every 100-day-old test row: {p:?}");
        assert_eq!(p.messages, 1, "the 40-day-old message: {p:?}");
        let ids: Vec<String> = c.prepare("SELECT id FROM ci_runs ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(ids, ["run-mid", "run-new", "run-rel", "run-run"]);
        assert_eq!(count(&c, "SELECT COUNT(*) FROM ci_checks WHERE run_id = 'run-old'"), 0);
        assert_eq!(count(&c, "SELECT COUNT(*) FROM ci_checks"), 4);
        for t in ["ci_test_jobs", "ci_test_failures", "ci_test_stats"] {
            assert_eq!(count(&c, &format!("SELECT COUNT(*) FROM {t}")), 2, "{t}: the 5- and 40-day-old rows");
        }
        assert_eq!(count(&c, "SELECT COUNT(*) FROM ci_test_failures WHERE test_id = 't-new' AND message IS NOT NULL"), 1, "a recent message stays");
        assert_eq!(count(&c, "SELECT COUNT(*) FROM ci_test_failures WHERE test_id = 't-mid' AND message IS NULL"), 1);
        assert_eq!(prune(&c, NOW).unwrap(), Pruned::default(), "nothing left to do");
    }

    /// A pass deletes at most `BATCH` rows per table; the next pass goes on.
    #[test]
    fn a_large_backlog_goes_in_batches() {
        let c = conn();
        let n = BATCH + 7;
        let tx = c.unchecked_transaction().unwrap();
        for i in 0..n {
            tx.execute("INSERT INTO ci_test_stats (workspace_id, check_name, test_id, name, first_seen, last_seen) VALUES ('ws', 'unit', ?1, ?1, 0, 0)", params![format!("t{i}")]).unwrap();
        }
        tx.commit().unwrap();
        assert_eq!(prune(&c, NOW).unwrap().stats as i64, BATCH);
        assert_eq!(prune(&c, NOW).unwrap().stats, 7);
        assert_eq!(count(&c, "SELECT COUNT(*) FROM ci_test_stats"), 0);
    }
}
