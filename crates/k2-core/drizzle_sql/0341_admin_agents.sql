-- 0341: the K5 Admin Agent switches (prd-k5-admin-agent-v3 §7, L-4).
--
-- Six new tables (and one index), all empty after the migration; no existing table or row
-- is changed and nothing is backfilled, so every switch reads off.
--
-- 1. `admin_agent_server`: the server-wide switch (`adminAgents`). At most
--    one row (id = 1); no row, or `enabled = 0`, is off. Written only by
--    `POST /cli/admin-agent/beta` (the owner, with this computer's owner
--    check) and K2's own burst shut-off; never by `/cli/settings/update`, an
--    environment variable or a brand file. Read by `crate::admin_agent`,
--    which also reads it as off until the rules it needs are in this build.
-- 2. `admin_agents`: one row per agent whose "K5 Admin Agent" switch is on
--    (no row: off), with the items the owner ticked for direct action and
--    the owner's caps (JSON). Written only by `POST /cli/admin-agent/switch`
--    (the owner, with the check). Goes with its workspace.
-- 3. `admin_agent_reserved_names`: a path and handle an admin agent's
--    retire reserved until a person releases them. Tables 4 to 6 follow.
-- Safe to run again (IF NOT EXISTS).
CREATE TABLE IF NOT EXISTS admin_agent_server (
  id      INTEGER PRIMARY KEY CHECK (id = 1),
  enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
  set_by  TEXT,
  set_at  INTEGER
);
--> statement-breakpoint
CREATE TABLE IF NOT EXISTS admin_agents (
  workspace_id TEXT    PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
  set_by       TEXT    NOT NULL,
  set_at       INTEGER NOT NULL,
  direct_json  TEXT    NOT NULL DEFAULT '[]',
  caps_json    TEXT
);
--> statement-breakpoint
CREATE TABLE IF NOT EXISTS admin_agent_reserved_names (
  path        TEXT    NOT NULL,
  handle      TEXT    NOT NULL,
  reserved_by TEXT    NOT NULL,
  reserved_at INTEGER NOT NULL,
  released_by TEXT,
  released_at INTEGER
);
--> statement-breakpoint
-- 4. `admin_agent_actions`: every step an admin agent took or tried (the
--    caps and the burst shut-off count these; "Changes it made" and
--    `records` read them; a person's undo names one by id). Agent text in
--    `why` is kept as the agent wrote it (≤ 200 characters).
CREATE TABLE IF NOT EXISTS admin_agent_actions (
  id        INTEGER PRIMARY KEY AUTOINCREMENT,
  admin_ws  TEXT    NOT NULL,
  target_ws TEXT    NOT NULL,
  kind      TEXT    NOT NULL,
  writer    TEXT    NOT NULL,
  value     INTEGER,
  outcome   TEXT    NOT NULL,
  why       TEXT    NOT NULL DEFAULT '',
  source    TEXT,
  card      TEXT,
  detail    TEXT,
  undone_by TEXT,
  undone_at INTEGER,
  at        INTEGER NOT NULL
);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS idx_admin_agent_actions_admin_at ON admin_agent_actions(admin_ws, kind, at);
--> statement-breakpoint
-- 5. `admin_agent_policy`: an admin agent's learned policy, one rule a
--    row. The agent proposes; only a person accepts, edits or removes.
CREATE TABLE IF NOT EXISTS admin_agent_policy (
  id          INTEGER PRIMARY KEY AUTOINCREMENT,
  admin_ws    TEXT    NOT NULL,
  text        TEXT    NOT NULL,
  scope_json  TEXT    NOT NULL DEFAULT '{}',
  state       TEXT    NOT NULL CHECK (state IN ('proposed', 'accepted', 'rejected', 'removed')),
  proposed_at INTEGER NOT NULL,
  decided_by  TEXT,
  decided_at  INTEGER
);
--> statement-breakpoint
-- 6. `admin_agent_onboarding`: K2 added the "Overseeing the agents on this
--    server" context layer to this agent once; a person who removes it
--    doesn't get it back. Kept when the switch goes off.
CREATE TABLE IF NOT EXISTS admin_agent_onboarding (
  workspace_id TEXT    PRIMARY KEY,
  added_at     INTEGER NOT NULL
);
