//! What each update's signature check found (migration 0337; SOC 2 report
//! card R0, build item B-6). The report card's `change.binary_verified`
//! check reads it.
//!
//! - **`start_job`** rows: the daemon's update start job, for every
//!   outcome (failures included), on standalone and unknown installs.
//!   Only [`RESULT_OK`] can pass, and only once `applied_at` is set (the
//!   daemon came back on that version).
//! - **`app_updater`** rows: bundled-app installs (the Mac app). The
//!   update's own check ran in the app's updater, so the daemon records a
//!   local `codesign --verify --strict` of the installed app on its first
//!   start on a new version. These rows never hold [`RESULT_OK`]: a good
//!   app signature shows the app is K2's, not that the update was
//!   authorised. The table's CHECK refuses the pair, and so does
//!   [`record`].
//!
//! **Self-reported.** The table is in k2.db, which any unfenced agent can
//! write, so evidence read from it is self-reported while any agent on the
//! server is unfenced. The reader labels it; this store can't prevent it.
//!
//! Times are unix milliseconds.

use rusqlite::{params, Connection, OptionalExtension};

/// Written by the daemon's update start job (`.sig2` check).
pub const SOURCE_START_JOB: &str = "start_job";
/// Written for a bundled-app install (local `codesign` check).
pub const SOURCE_APP_UPDATER: &str = "app_updater";

/// The `.sig2` verified with K2's update keys and the SHA-256 matched.
pub const RESULT_OK: &str = "ok";
/// The `.sig2` didn't verify (or wasn't text).
pub const RESULT_BAD_SIG: &str = "bad_sig";
/// The release has no `.sig2` for this platform.
pub const RESULT_NO_SIG: &str = "no_sig";
/// The signature verified, the SHA-256 didn't match.
pub const RESULT_SHA_MISMATCH: &str = "sha_mismatch";
/// The binary or its `.sig2` couldn't be downloaded.
pub const RESULT_DOWNLOAD_FAILED: &str = "download_failed";
/// `codesign --verify --strict` with K2's Team ID requirement passed.
pub const RESULT_CODESIGN_OK: &str = "codesign_ok";
/// `codesign` said the app's signature is bad or isn't K2's.
pub const RESULT_CODESIGN_FAILED: &str = "codesign_failed";
/// `codesign` couldn't give an answer (didn't run, timed out, usage).
pub const RESULT_CODESIGN_ERROR: &str = "codesign_error";

/// The results each source may write (the table's CHECK, in Rust).
pub fn result_allowed(source: &str, result: &str) -> bool {
    match source {
        SOURCE_START_JOB => matches!(result, RESULT_OK | RESULT_BAD_SIG | RESULT_NO_SIG | RESULT_SHA_MISMATCH | RESULT_DOWNLOAD_FAILED),
        SOURCE_APP_UPDATER => matches!(result, RESULT_CODESIGN_OK | RESULT_CODESIGN_FAILED | RESULT_CODESIGN_ERROR),
        _ => false,
    }
}

/// One row to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewVerification<'a> {
    pub job_id: Option<&'a str>,
    /// The version the update installs (start job), or the running version
    /// (app updater).
    pub version: &'a str,
    pub platform: &'a str,
    /// The release asset (`k2-daemon-<platform>`), or the app bundle's
    /// file name (`K2.app`).
    pub asset: &'a str,
    pub sig_key_id: Option<&'a str>,
    pub source: &'a str,
    pub result: &'a str,
    /// `owner-token` or `login:<ConnectUser.id>`.
    pub started_by: Option<&'a str>,
    pub started_at: Option<i64>,
    pub verified_at: i64,
    pub applied_at: Option<i64>,
    pub install_kind: &'a str,
}

/// One stored row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verification {
    pub id: i64,
    pub job_id: Option<String>,
    pub version: String,
    pub platform: String,
    pub asset: String,
    pub sig_key_id: Option<String>,
    pub source: String,
    pub result: String,
    pub started_by: Option<String>,
    pub started_at: Option<i64>,
    pub verified_at: i64,
    pub applied_at: Option<i64>,
    pub install_kind: String,
}

fn store_err(e: rusqlite::Error) -> String {
    format!("update_verifications: {e}")
}

const COLUMNS: &str =
    "id, job_id, version, platform, asset, sig_key_id, source, result, started_by, started_at, verified_at, applied_at, install_kind";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Verification> {
    Ok(Verification {
        id: r.get(0)?,
        job_id: r.get(1)?,
        version: r.get(2)?,
        platform: r.get(3)?,
        asset: r.get(4)?,
        sig_key_id: r.get(5)?,
        source: r.get(6)?,
        result: r.get(7)?,
        started_by: r.get(8)?,
        started_at: r.get(9)?,
        verified_at: r.get(10)?,
        applied_at: r.get(11)?,
        install_kind: r.get(12)?,
    })
}

/// Write one row; returns its id. A result its source may not write (an
/// `app_updater` row saying `ok`) is refused before the database is asked.
pub fn record(conn: &Connection, v: &NewVerification<'_>) -> Result<i64, String> {
    if !result_allowed(v.source, v.result) {
        return Err(format!("update_verifications: source {:?} can't record result {:?}", v.source, v.result));
    }
    conn.execute(
        "INSERT INTO update_verifications \
         (job_id, version, platform, asset, sig_key_id, source, result, started_by, started_at, verified_at, applied_at, install_kind) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            v.job_id,
            v.version,
            v.platform,
            v.asset,
            v.sig_key_id,
            v.source,
            v.result,
            v.started_by,
            v.started_at,
            v.verified_at,
            v.applied_at,
            v.install_kind
        ],
    )
    .map_err(store_err)?;
    Ok(conn.last_insert_rowid())
}

/// The start job `job_id` installed its version: set `applied_at` on its
/// row (once; a row already applied keeps its time). Returns the rows set.
pub fn mark_applied(conn: &Connection, job_id: &str, at: i64) -> Result<usize, String> {
    conn.execute(
        "UPDATE update_verifications SET applied_at = ?2 \
         WHERE job_id = ?1 AND source = 'start_job' AND result = 'ok' AND applied_at IS NULL",
        params![job_id, at],
    )
    .map_err(store_err)
}

/// Is there a row from `source` for `version`?
pub fn has_for_version(conn: &Connection, source: &str, version: &str) -> Result<bool, String> {
    conn.query_row(
        "SELECT 1 FROM update_verifications WHERE source = ?1 AND version = ?2 LIMIT 1",
        params![source, version],
        |_| Ok(()),
    )
    .optional()
    .map(|o| o.is_some())
    .map_err(store_err)
}

/// The newest row for `version` (any source), or `None`.
pub fn latest_for_version(conn: &Connection, version: &str) -> Result<Option<Verification>, String> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM update_verifications WHERE version = ?1 ORDER BY id DESC LIMIT 1"),
        params![version],
        row,
    )
    .optional()
    .map_err(store_err)
}

/// Every row for `job_id`, oldest first.
pub fn for_job(conn: &Connection, job_id: &str) -> Result<Vec<Verification>, String> {
    let mut st = conn
        .prepare(&format!("SELECT {COLUMNS} FROM update_verifications WHERE job_id = ?1 ORDER BY id"))
        .map_err(store_err)?;
    let rows = st.query_map(params![job_id], row).map_err(store_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(store_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start_row<'a>(job: &'a str, version: &'a str, result: &'a str) -> NewVerification<'a> {
        NewVerification {
            job_id: Some(job),
            version,
            platform: "linux-x86_64",
            asset: "k2-daemon-linux-x86_64",
            sig_key_id: (result == RESULT_OK).then_some("ABCDEF0123456789"),
            source: SOURCE_START_JOB,
            result,
            started_by: Some("owner-token"),
            started_at: Some(10),
            verified_at: 20,
            applied_at: None,
            install_kind: "standalone",
        }
    }

    /// Every column round-trips; `applied_at` is set once, only on the
    /// job's `ok` row; the newest row for a version is the one read.
    #[test]
    fn a_start_job_row_round_trips_and_is_applied_once() {
        let _db = crate::db::scoped_for_test();
        let db = crate::db::shared();
        let conn = db.lock();
        let bad = record(&conn, &start_row("j1", "0.47.0", RESULT_BAD_SIG)).expect("a failure is recorded");
        let good = record(&conn, &start_row("j2", "0.47.0", RESULT_OK)).expect("ok is recorded");
        assert!(good > bad);
        let latest = latest_for_version(&conn, "0.47.0").expect("read").expect("a row");
        assert_eq!(
            latest,
            Verification {
                id: good,
                job_id: Some("j2".into()),
                version: "0.47.0".into(),
                platform: "linux-x86_64".into(),
                asset: "k2-daemon-linux-x86_64".into(),
                sig_key_id: Some("ABCDEF0123456789".into()),
                source: SOURCE_START_JOB.into(),
                result: RESULT_OK.into(),
                started_by: Some("owner-token".into()),
                started_at: Some(10),
                verified_at: 20,
                applied_at: None,
                install_kind: "standalone".into(),
            }
        );
        assert_eq!(mark_applied(&conn, "j1", 30).expect("mark"), 0, "a failed check is never applied");
        assert_eq!(mark_applied(&conn, "j2", 30).expect("mark"), 1);
        assert_eq!(mark_applied(&conn, "j2", 40).expect("mark"), 0, "applied once");
        assert_eq!(latest_for_version(&conn, "0.47.0").expect("read").expect("row").applied_at, Some(30));
        assert_eq!(for_job(&conn, "j1").expect("read").len(), 1);
        assert!(latest_for_version(&conn, "0.46.18").expect("read").is_none());
        assert!(has_for_version(&conn, SOURCE_START_JOB, "0.47.0").expect("read"));
        assert!(!has_for_version(&conn, SOURCE_APP_UPDATER, "0.47.0").expect("read"));
    }

    /// T-CHG-9 (store side): an `app_updater` row never holds `ok`, from
    /// this module or from raw SQL (the table's CHECK); a start-job row
    /// never holds a codesign result.
    #[test]
    fn an_app_updater_row_never_holds_ok() {
        let _db = crate::db::scoped_for_test();
        let db = crate::db::shared();
        let conn = db.lock();
        let mut v = start_row("j", "0.47.0", RESULT_CODESIGN_OK);
        v.job_id = None;
        v.source = SOURCE_APP_UPDATER;
        v.started_by = None;
        v.install_kind = "bundled-app";
        for r in [RESULT_CODESIGN_OK, RESULT_CODESIGN_FAILED, RESULT_CODESIGN_ERROR] {
            v.result = r;
            record(&conn, &v).unwrap_or_else(|e| panic!("{r}: {e}"));
        }
        v.result = RESULT_OK;
        let e = record(&conn, &v).expect_err("app_updater + ok is refused");
        assert!(e.contains("can't record"), "{e}");
        let raw = conn.execute(
            "INSERT INTO update_verifications (version, platform, source, result, verified_at, install_kind) \
             VALUES ('0.47.0', 'darwin-aarch64', 'app_updater', 'ok', 1, 'bundled-app')",
            [],
        );
        assert!(raw.is_err(), "the table's CHECK refuses app_updater + ok");
        let e = record(&conn, &start_row("j", "0.47.0", RESULT_CODESIGN_OK)).expect_err("a start job can't write codesign_ok");
        assert!(e.contains("can't record"), "{e}");
        let raw = conn.execute(
            "INSERT INTO update_verifications (version, platform, source, result, verified_at, install_kind) \
             VALUES ('0.47.0', 'linux-x86_64', 'start_job', 'codesign_ok', 1, 'standalone')",
            [],
        );
        assert!(raw.is_err(), "the table's CHECK refuses start_job + codesign_ok");
        let raw = conn.execute(
            "INSERT INTO update_verifications (version, platform, source, result, verified_at, install_kind) \
             VALUES ('0.47.0', 'linux-x86_64', 'other', 'ok', 1, 'standalone')",
            [],
        );
        assert!(raw.is_err(), "an unknown source is refused");
        let latest = latest_for_version(&conn, "0.47.0").expect("read").expect("row");
        assert_eq!((latest.source.as_str(), latest.result.as_str()), (SOURCE_APP_UPDATER, RESULT_CODESIGN_ERROR));
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM update_verifications WHERE result = 'ok'", [], |r| r.get::<_, i64>(0)).expect("count"),
            0,
            "nothing reads ok"
        );
    }
}
