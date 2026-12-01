-- 0346: an agent opens a private site once, on a person's card
-- (`publish.open`, 0.46.20).
--
-- `site_open_grants`: one row per Allow. It lets ONE agent session (the
-- workspace AND the session that asked) mint ONE one-time link for ONE site,
-- signed in as the person who allowed it (`approver`: a login, or the owner
-- token's marker), within 10 minutes of the Allow. The agent's next
-- `publish open <site>` spends it (an atomic DELETE … RETURNING); nothing
-- else reads it. `approver_stamp` is who clicked, for the audit.
--
-- `via` on `site_open_codes` and `site_sessions`: NULL for a person's own
-- link and session; `agent:<workspace id>` when a grant minted the link, so
-- the session it opens lasts 1 hour (not 12) and the audit tells agent
-- visits apart. Rows from before 0346 are a person's.
--
-- The store is `crate::site_visibility`. Safe to run again (IF NOT EXISTS;
-- a column re-add is skipped as a duplicate). Renumber freely on a slip (and
-- edit the migration-order tests).
CREATE TABLE IF NOT EXISTS site_open_grants (
    request_id     TEXT PRIMARY KEY NOT NULL,
    label          TEXT NOT NULL,
    workspace_id   TEXT NOT NULL,
    session_id     TEXT NOT NULL,
    approver       TEXT NOT NULL,
    approver_stamp TEXT NOT NULL,
    created_at     INTEGER NOT NULL,
    expires_at     INTEGER NOT NULL
);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS site_open_grants_who ON site_open_grants (workspace_id, session_id, label);
--> statement-breakpoint
ALTER TABLE site_open_codes ADD COLUMN via TEXT;
--> statement-breakpoint
ALTER TABLE site_sessions ADD COLUMN via TEXT;
