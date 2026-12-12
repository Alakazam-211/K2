-- 0357: "Messages wait while the agent asks something" (0.47.5). Per
-- workspace: 1 (the default) holds a message while a prompt is open on the
-- agent's screen and types it in once the prompt is answered; 0 types every
-- message straight in, as before 0.47.5. Written via `/cli/workspace/set
-- {hold_messages_at_prompt}` ('0' | '1') by the owner or an Admin only;
-- agents can't set it. Additive only: no existing row changes.
ALTER TABLE projects ADD COLUMN hold_messages_at_prompt INTEGER NOT NULL DEFAULT 1;
