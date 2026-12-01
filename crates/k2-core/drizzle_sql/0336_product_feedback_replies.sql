-- 0336: replies and statuses from the makers to Send feedback to K2
-- (0.46.20, docs/product-feedback-replies-v1.md). The daemon PULLS them
-- from the intake (`GET /v1/replies?since=<cursor>&ticket=<id>...`, only
-- the ids this server sent) and keeps them here, one row per event id (a
-- fetch that sees an event again changes nothing). The store is
-- `crate::product_feedback::replies`.
--
-- An event is kept only when its `client_id` and `ticket_id` name a sent
-- row of this server's outbox (`id`, `remote_id`); `sender_kind` /
-- `sender` are copied from that row. Who reads it is the daemon's rule:
-- the person or agent who sent it and the owner. `kind` is `reply` (staff
-- wrote a message, maybe with a status change) or `status` (only the
-- status changed: `author` and `body` are empty). `status` is the ticket's
-- status after the event (`received`, `need_more_info`, `planned`,
-- `fixed`, `wont_fix`, `duplicate`, or `unknown` for a word this build
-- doesn't know), with `version` for planned / fixed and `duplicate_of`
-- (another ticket of this server) for duplicate. `body` is plain text (at
-- most 4000 bytes). `created_at` is the intake's time, `received_at` this
-- server's, both milliseconds. `owner_read_at` / `sender_read_at`: when
-- each side read it; `notice_at`: when the sender was told (an agent's
-- inbox note, a person's notice).
CREATE TABLE IF NOT EXISTS product_feedback_replies (
  reply_id TEXT PRIMARY KEY NOT NULL,
  ticket_id TEXT NOT NULL,
  client_id TEXT NOT NULL,
  kind TEXT NOT NULL DEFAULT 'reply' CHECK (kind IN ('reply', 'status')),
  created_at INTEGER NOT NULL,
  received_at INTEGER NOT NULL,
  author TEXT NOT NULL,
  body TEXT NOT NULL,
  status TEXT NOT NULL,
  version TEXT,
  duplicate_of TEXT,
  sender_kind TEXT NOT NULL CHECK (sender_kind IN ('person', 'agent')),
  sender TEXT NOT NULL,
  owner_read_at INTEGER,
  sender_read_at INTEGER,
  notice_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_product_feedback_replies_client ON product_feedback_replies (client_id, created_at);
CREATE INDEX IF NOT EXISTS idx_product_feedback_replies_sender ON product_feedback_replies (sender, created_at);
-- The fetch's own state, one row: the intake's opaque cursor (one per
-- server), when this server last asked and how it ended, the fetches of
-- the last hour (a JSON array of milliseconds: the intake takes 10 an hour,
-- this server asks at most 8) and a `retry-after` the intake gave
-- (`hold_until`).
CREATE TABLE IF NOT EXISTS product_feedback_reply_fetch (
  id INTEGER PRIMARY KEY NOT NULL CHECK (id = 1),
  cursor TEXT,
  last_attempt_at INTEGER,
  last_ok_at INTEGER,
  last_result TEXT,
  recent_fetches TEXT NOT NULL DEFAULT '[]',
  hold_until INTEGER NOT NULL DEFAULT 0
);
INSERT OR IGNORE INTO product_feedback_reply_fetch (id) VALUES (1);
-- Answers from this server to the makers (`POST /v1/replies`): the sender
-- or the owner answering a report this server sent. A small outbox of its
-- own: `queued` -> `sending` -> `sent`, back to `queued` after a failure
-- that may pass, `refused` when the intake said no (the ticket is closed
-- or no longer on file), `failed` after 7 days. `id` is the messageId
-- (`pfm_` + 22 base62, the intake's idempotency key); `body` is the text
-- with vault values replaced (at most 4000 bytes); `sender_kind` /
-- `sender` are who wrote it here (only `sender_kind` leaves).
CREATE TABLE IF NOT EXISTS product_feedback_answers (
  id TEXT PRIMARY KEY NOT NULL,
  client_id TEXT NOT NULL,
  ticket_id TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  sender_kind TEXT NOT NULL CHECK (sender_kind IN ('person', 'agent')),
  sender TEXT NOT NULL,
  body TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('queued', 'sending', 'sent', 'failed', 'refused')),
  attempts INTEGER NOT NULL DEFAULT 0,
  next_attempt_at INTEGER NOT NULL,
  last_error TEXT,
  remote_id TEXT,
  sent_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_product_feedback_answers_client ON product_feedback_answers (client_id, created_at);
CREATE INDEX IF NOT EXISTS idx_product_feedback_answers_due ON product_feedback_answers (state, next_attempt_at);
--> statement-breakpoint
-- "Still happening": a new feedback that follows an earlier ticket of this
-- server (the intake's id). Sent as `follows`.
ALTER TABLE product_feedback_outbox ADD COLUMN follows TEXT;
