-- 0337: what each update's signature check found (SOC 2 report card R0,
-- build item B-6). One row per check; nothing here is ever updated except
-- `applied_at`, once, when the daemon comes back on the version a row's
-- job installed.
--
-- source = 'start_job': written by the daemon's update start job
--   (`POST /cli/daemon/update/start`, standalone and unknown installs) for
--   every outcome, failures included:
--     ok               the `.sig2` verified with K2's update keys and the
--                      SHA-256 matched (the only result that can pass)
--     bad_sig          the `.sig2` didn't verify (or wasn't text)
--     no_sig           the release has no `.sig2` for this platform
--     sha_mismatch     the signature verified but the SHA-256 didn't match
--     download_failed  the binary or its `.sig2` couldn't be downloaded
-- source = 'app_updater': bundled-app installs (the Mac app). The update's
--   own check runs in the app's updater, so on the daemon's first start on
--   a new version it runs a local `/usr/bin/codesign --verify --strict`
--   of the installed app against K2's Apple Team ID (no notarization, no
--   spctl). Results: codesign_ok | codesign_failed | codesign_error. Never
--   'ok' (the CHECK below holds that): a good app signature shows the app
--   is K2's, not that this update was authorised.
--
-- Times are unix milliseconds. `started_by` is `owner-token` or
-- `login:<ConnectUser.id>` (NULL for app_updater rows). This table is in
-- k2.db, which an unfenced agent can write: evidence read from it is
-- self-reported while any agent is unfenced. Store:
-- `crate::update_verifications`. Safe to run again (IF NOT EXISTS).
CREATE TABLE IF NOT EXISTS update_verifications (
  id           INTEGER PRIMARY KEY AUTOINCREMENT,
  job_id       TEXT,
  version      TEXT    NOT NULL,
  platform     TEXT    NOT NULL,
  asset        TEXT    NOT NULL DEFAULT '',
  sig_key_id   TEXT,
  source       TEXT    NOT NULL CHECK (source IN ('start_job', 'app_updater')),
  result       TEXT    NOT NULL,
  started_by   TEXT,
  started_at   INTEGER,
  verified_at  INTEGER NOT NULL,
  applied_at   INTEGER,
  install_kind TEXT    NOT NULL,
  CHECK (
    (source = 'start_job' AND result IN ('ok', 'bad_sig', 'no_sig', 'sha_mismatch', 'download_failed'))
    OR (source = 'app_updater' AND result IN ('codesign_ok', 'codesign_failed', 'codesign_error'))
  )
);
CREATE INDEX IF NOT EXISTS idx_update_verifications_version ON update_verifications (version, id);
CREATE INDEX IF NOT EXISTS idx_update_verifications_job ON update_verifications (job_id);
