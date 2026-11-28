-- 0342: two facts the Jobs UI shows about a run (prd-heartbeat-when-v1 S6,
-- 0.46.19). Additive only.
-- * `stopped_by` — who stopped a run that ended `killed` (`k2 job kill`, or
--   Stop in the app): an actor stamp (`owner`, `login:<name>`,
--   `agent:<ws>/<sid>`). NULL for every other run and for runs from before
--   0342. The UI says "Stopped by <who>".
-- * `slot_at` — the schedule slot a `skipped_overlap` / `skipped_busy` /
--   `skipped_missed` row stands for (RFC 3339). A missed slot can be hours
--   before the row was written (`started_at` is when K2 looked). NULL for
--   runs that ran, and for rows from before 0342.
-- The store is `crate::jobs`. Renumber freely on a slip (and edit the
-- migration-order tests).
ALTER TABLE job_runs ADD COLUMN stopped_by TEXT;
--> statement-breakpoint
ALTER TABLE job_runs ADD COLUMN slot_at TEXT;
