-- 0343: wake-when heartbeats (prd-heartbeat-when-v1, 0.46.19). A heartbeat
-- row with frequency 'when' plus one heartbeat_checks row naming its check
-- job (a normal `jobs` row named `<heartbeat>.when`). The pair is on or off
-- by the heartbeat's own `enabled`; the jobs loop skips a check whose
-- heartbeat is off or archived. `check_kind`: shell (`--when '<cmd>'`, run
-- as `sh -c`) or file (`--when-file <script>`). `held_text` is the redacted
-- finding waiting for the cooldown, the wake budget or instructions;
-- `held_why` is why it waited the last time K2 looked (cooldown | budget |
-- instructions | heartbeat_busy). Independent of 0342 (job_runs.stopped_by,
-- slot_at): either may land first. Renumber freely on a slip (and edit the
-- migration-order tests). The store is `crate::heartbeats::checks`.
CREATE TABLE IF NOT EXISTS heartbeat_checks (
  heartbeat_id          TEXT PRIMARY KEY,
  project_id            TEXT NOT NULL,
  job_id                TEXT NOT NULL UNIQUE,
  check_kind            TEXT NOT NULL DEFAULT 'shell',
  cooldown_secs         INTEGER NOT NULL DEFAULT 600,
  fail_after            INTEGER NOT NULL DEFAULT 3,
  consecutive_failures  INTEGER NOT NULL DEFAULT 0,
  failing_since         TEXT,
  failure_notified_at   TEXT,
  last_check_at         TEXT,
  last_result           TEXT,
  last_exit             INTEGER,
  last_duration_ms      INTEGER,
  last_run_id           TEXT,
  last_found_at         TEXT,
  last_woke_at          TEXT,
  held_text             TEXT,
  held_since            TEXT,
  held_why              TEXT,
  created_by            TEXT NOT NULL,
  created_at            TEXT NOT NULL
);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS idx_heartbeat_checks_project ON heartbeat_checks(project_id);
--> statement-breakpoint
-- found | nothing | failed for a paired check's run; NULL for plain jobs.
ALTER TABLE job_runs ADD COLUMN check_result TEXT;
