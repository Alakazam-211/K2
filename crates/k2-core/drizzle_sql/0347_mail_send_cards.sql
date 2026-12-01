-- 0347: the email approval card (prd-permission-card-tiers-v1 §2.5
-- `send_confirm`, 0.46.20). An agent's email held for approval gets one
-- general card on the agent's main Thread; this links the held message to
-- that card, so a decision made anywhere (the card, Settings → Cores →
-- Email Hosting → Approvals, the CLI, the 7-day auto-deny, the agent's
-- cancel) closes it. One row per message. Never stored: the message, its
-- recipients or its text; `message_sha256` is the hash of everything that
-- changes what gets sent, as the card showed it. The only writer is
-- `k2_daemon::mail::send_card`.
CREATE TABLE IF NOT EXISTS mail_send_cards (
    outbound_id     TEXT PRIMARY KEY,
    project_id      TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    card_id         TEXT NOT NULL,
    message_sha256  TEXT NOT NULL,
    posted_at       INTEGER NOT NULL,
    closed_at       INTEGER
);
--> statement-breakpoint

CREATE INDEX IF NOT EXISTS idx_mail_send_cards_card ON mail_send_cards(conversation_id, card_id);
