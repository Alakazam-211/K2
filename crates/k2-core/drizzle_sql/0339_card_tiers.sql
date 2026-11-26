-- 0339: permission card tiers (prd-permission-card-tiers-v1 §3, §7).
--
-- 1. `projects.agents_can_ask_person`: each agent's general-tier switch
--    ("Let this agent ask you: choices, secrets, signatures…"). DEFAULT 1
--    for every existing and new row: the move-over rewrites no data (the
--    admin switch, `agents_can_request_permissions` from 0218, is left
--    exactly as it was). Written only by `POST /cli/agent-access/set
--    {toggle:"general_cards"}` (the owner token or an Owner/Admin login,
--    never a passport); read by `permission::gate::general_agent_on`.
ALTER TABLE projects ADD COLUMN agents_can_ask_person INTEGER NOT NULL DEFAULT 1;
--> statement-breakpoint

-- 2. `card_answers`: one append-only, hash-chained row per card event
--    (stable contract `k2.cards.answers`, schema 1; PRD §7.3, the column
--    order is the contract). The only writer is `crate::card_answers`.
--    Never stored: message bodies, card text, the agent's why, notes,
--    secrets, payload bytes, signature records, device names, IPs.
CREATE TABLE IF NOT EXISTS card_answers (
    seq                   INTEGER PRIMARY KEY AUTOINCREMENT,
    schema                INTEGER NOT NULL,
    row_id                TEXT NOT NULL UNIQUE,
    event                 TEXT NOT NULL,
    at                    INTEGER NOT NULL,
    tier                  TEXT NOT NULL,
    kind                  TEXT NOT NULL,
    action                TEXT,
    card_id               TEXT,
    request_id            TEXT,
    batch_id              TEXT,
    conversation_id       TEXT,
    asked_by_kind         TEXT NOT NULL,
    asked_by_workspace_id TEXT,
    asked_by_session_id   TEXT,
    on_behalf_of          TEXT,
    on_behalf_of_source   TEXT NOT NULL,
    target_workspace_id   TEXT,
    asked_for_kind        TEXT,
    asked_for_id          TEXT,
    approver_kind         TEXT NOT NULL,
    approver_id           TEXT NOT NULL,
    approver_name         TEXT,
    approver_role         TEXT,
    auth_method           TEXT NOT NULL,
    proof                 TEXT NOT NULL,
    key_id                TEXT,
    alg                   TEXT,
    surface               TEXT NOT NULL,
    surface_source        TEXT NOT NULL,
    place                 TEXT NOT NULL,
    ingress               TEXT,
    decision              TEXT NOT NULL,
    answer_index          INTEGER,
    answer_sha256         TEXT,
    shown_sha256          TEXT NOT NULL,
    shown_confirmed       INTEGER NOT NULL,
    params_sha256         TEXT,
    scope_kind            TEXT NOT NULL,
    scope_ref             TEXT,
    "grant"               TEXT NOT NULL,
    expires_at            INTEGER,
    outcome               TEXT NOT NULL,
    revokes_row_id        TEXT,
    revoked_at            INTEGER,
    revoked_by            TEXT,
    revoke_via            TEXT,
    client_version        TEXT,
    session_minted_by     TEXT,
    card_origin           TEXT,
    prev_hash             TEXT NOT NULL,
    hash                  TEXT NOT NULL
);
--> statement-breakpoint

CREATE INDEX IF NOT EXISTS idx_card_answers_asker_at ON card_answers(asked_by_workspace_id, at);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS idx_card_answers_approver_at ON card_answers(approver_id, at);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS idx_card_answers_tier_at ON card_answers(tier, at);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS idx_card_answers_request ON card_answers(request_id);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS idx_card_answers_revokes ON card_answers(revokes_row_id);
--> statement-breakpoint

-- Append-only: a correction is a new row, never an edit.
CREATE TRIGGER IF NOT EXISTS card_answers_no_update
BEFORE UPDATE ON card_answers
BEGIN
    SELECT RAISE(ABORT, 'card_answers is append-only');
END;
--> statement-breakpoint

CREATE TRIGGER IF NOT EXISTS card_answers_no_delete
BEFORE DELETE ON card_answers
BEGIN
    SELECT RAISE(ABORT, 'card_answers is append-only');
END;
