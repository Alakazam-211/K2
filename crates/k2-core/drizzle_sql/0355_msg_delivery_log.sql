-- 0355: what `k2 msg log` and `k2 msg show` read (0.47.5). Store:
-- `crate::hire::deliveries`.
--
-- `msg_deliveries` kept who sent a message, to whom and whether it was
-- typed in (`delivered`). It now also keeps, for rows written from 0355 on:
--   * summary: the sender's one-line summary, else the text's first line.
--   * chatter_doc_id: the Chatter doc (overlay redb) that holds the text,
--     when the message was typed in. The text itself stays in Chatter only.
--   * state: pending (no outcome yet, or the daemon stopped mid-send),
--     typed_in (written with Enter into a prompt that was idle),
--     typed_in_busy (written with Enter while the agent was mid-turn: its
--     own CLI holds it in its queue, out of K2's sight), failed, and for a
--     message to another server sent_remote, queued_remote,
--     declined_remote. The agent pane's hold states are named here too
--     (written from 0.47.7): held_in_pane, waiting_in_turn, accepted,
--     refused.
--     held_at_prompt: a permission prompt or a question is open in the
--     agent's terminal; typed in once it is answered (written by
--     the message hold).
--   * attempts, woke, wake_ms, target_session_id, reason, hint, branch:
--     the send's answer, as `k2 msg` printed it.
--   * recipient_busy: the recipient's screen showed it mid-turn when the
--     text was written (NULL: not looked at).
--   * finished_at_ms: when the outcome was written.
--   * remote_peer, remote_msg_uuid: a message to another server (its
--     pinned key's fingerprint, and the envelope's id the peer dedupes on).
--
-- Additive only: rows written before 0355 keep every value and have NULL
-- in each new column; nothing is filled in for them.
ALTER TABLE msg_deliveries ADD COLUMN summary TEXT;
--> statement-breakpoint
ALTER TABLE msg_deliveries ADD COLUMN chatter_doc_id TEXT;
--> statement-breakpoint
ALTER TABLE msg_deliveries ADD COLUMN state TEXT CHECK (state IS NULL OR state IN ('pending', 'typed_in', 'typed_in_busy', 'failed', 'sent_remote', 'queued_remote', 'declined_remote', 'held_in_pane', 'waiting_in_turn', 'accepted', 'refused', 'held_at_prompt'));
--> statement-breakpoint
ALTER TABLE msg_deliveries ADD COLUMN attempts INTEGER;
--> statement-breakpoint
ALTER TABLE msg_deliveries ADD COLUMN woke INTEGER;
--> statement-breakpoint
ALTER TABLE msg_deliveries ADD COLUMN wake_ms INTEGER;
--> statement-breakpoint
ALTER TABLE msg_deliveries ADD COLUMN target_session_id TEXT;
--> statement-breakpoint
ALTER TABLE msg_deliveries ADD COLUMN reason TEXT;
--> statement-breakpoint
ALTER TABLE msg_deliveries ADD COLUMN hint TEXT;
--> statement-breakpoint
ALTER TABLE msg_deliveries ADD COLUMN branch TEXT;
--> statement-breakpoint
ALTER TABLE msg_deliveries ADD COLUMN recipient_busy INTEGER;
--> statement-breakpoint
ALTER TABLE msg_deliveries ADD COLUMN finished_at_ms INTEGER;
--> statement-breakpoint
ALTER TABLE msg_deliveries ADD COLUMN remote_peer TEXT;
--> statement-breakpoint
ALTER TABLE msg_deliveries ADD COLUMN remote_msg_uuid TEXT;
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS msg_deliveries_sender ON msg_deliveries (sender_workspace_id, at);
