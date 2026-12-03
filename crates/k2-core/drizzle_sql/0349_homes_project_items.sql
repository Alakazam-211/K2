-- 0349: projects a person adds to Home from their other servers
-- (prd-home-cross-server-projects-tickets-v1 §5.2, H2; feature
-- `homes-projects-v1`). One list per person, synced between their devices
-- through Homes sync: `{kind:"project", address:"<group id>::<serverId>",
-- label, order, updatedAt, deleted?}`. Addresses and labels only, never a
-- token or any other secret.
--
-- Its own table, for the reason 0307 gives: an older release reads every
-- `homes_items` row of a person and takes any kind but `row` for a Home, so
-- a server rolled back to it must never see a project there. The columns
-- and CHECKs are `homes_chat_items`' (0307); `home_id` holds the one list's
-- fixed id (`projects`). The person's cursor (`homes_people.seq`) is
-- shared, so one pull answers all three tables in seq order. Checked in
-- k2-core (`crate::homes_sync`), like the rest of the item. Safe to run
-- again (IF NOT EXISTS).
CREATE TABLE IF NOT EXISTS homes_project_items (
  person      TEXT    NOT NULL,
  kind        TEXT    NOT NULL CHECK (kind IN ('project')),
  home_id     TEXT    NOT NULL CHECK (length(home_id) BETWEEN 1 AND 128),
  address     TEXT    NOT NULL DEFAULT '' CHECK (length(address) <= 300),
  name        TEXT,
  label       TEXT,
  workspace_id TEXT,
  ord         TEXT    NOT NULL DEFAULT '',
  updated_at  INTEGER NOT NULL,
  device_id   TEXT    NOT NULL,
  deleted     INTEGER NOT NULL DEFAULT 0 CHECK (deleted IN (0, 1)),
  merged_into TEXT,
  seq         INTEGER NOT NULL,
  icon        TEXT,
  recent_first INTEGER NOT NULL DEFAULT 0,
  pin_order   TEXT,
  last_messaged_at INTEGER,
  PRIMARY KEY (person, kind, home_id, address)
);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS homes_project_items_person_seq ON homes_project_items (person, seq);
