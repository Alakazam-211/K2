-- 0344: phone approver keys and ON from a phone (agent-access-signed-on-v1,
-- 0.46.20). Reserved in the wiki's migration numbers. The store is
-- `crate::approver_keys`; the routes are k2-daemon's `agent_access`.
--
-- `approver_keys`: a person's phone keys, imported at the person's own
-- desktop login from the phone's App Attest enrolment (never a phone
-- session, the owner token or a passport). One row per key; a phone gives
-- two (its Face ID key, `biometric`, and its passcode key, `credential`).
-- Only `biometric` keys ever approve an ON.
--   `person_id`    the login's stable id (`ConnectUser.id`): a removed and
--                  re-added name inherits nothing. `person_login` is the
--                  name at enrolment (the payload's `approver`).
--   `device_id`    the paired phone's install id (its device session's).
--                  Unpairing that phone, removing the person or a role
--                  below Admin deletes the row (`approver_keys::prune`).
--   `key_id`       SHA-256(SPKI DER), lowercase hex.
--   `spki`         the public key, DER.
--   `attest_env`   App Attest's environment at enrolment.
CREATE TABLE IF NOT EXISTS approver_keys (
  key_id        TEXT PRIMARY KEY,
  person_id     TEXT NOT NULL,
  person_login  TEXT NOT NULL,
  device_id     TEXT NOT NULL,
  kind          TEXT NOT NULL CHECK (kind IN ('biometric','credential')),
  spki          BLOB NOT NULL,
  attest_format TEXT NOT NULL,
  attest_env    TEXT NOT NULL,
  attested_at   INTEGER NOT NULL,
  added_at      INTEGER NOT NULL
);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS idx_approver_keys_person ON approver_keys (person_id, device_id);
--> statement-breakpoint
-- `agent_access_on_requests`: the ON requests the daemon itself issued from
-- `POST /cli/agent-access/request-on` (one per `approval_requests` row of
-- kind k2.agent.access). Only a row here is ever applied: a payload of that
-- kind from anywhere else changes nothing.
--   `state`  waiting → applied | refused (an answer that passed the
--            signature but failed the re-check) | declined | expired.
CREATE TABLE IF NOT EXISTS agent_access_on_requests (
  request_id   TEXT PRIMARY KEY,
  person_id    TEXT NOT NULL,
  person_login TEXT NOT NULL,
  device_id    TEXT NOT NULL,
  workspace_id TEXT NOT NULL,
  toggle       TEXT NOT NULL,
  core         TEXT,
  nonce        TEXT NOT NULL UNIQUE,
  state        TEXT NOT NULL DEFAULT 'waiting'
               CHECK (state IN ('waiting','applied','refused','declined','expired')),
  key_id       TEXT,
  created_at   INTEGER NOT NULL,
  finished_at  INTEGER
);
--> statement-breakpoint
-- Burned nonces: an answer's nonce is written here inside the apply's
-- critical section, once; a second answer with it is refused.
CREATE TABLE IF NOT EXISTS agent_access_used_nonces (
  nonce      TEXT PRIMARY KEY,
  request_id TEXT NOT NULL,
  used_at    INTEGER NOT NULL
);
