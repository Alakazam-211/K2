-- 0356: "Sessions in the Thread" (prd-sessions-in-the-thread, S1; 0.47.5,
-- experimental). Per workspace, for every client of the room: 1 moves the
-- agent-session tabs out of the top bar into the Chat tab's Sessions pane,
-- 0 (the default) keeps today's tabs. Written via `/cli/workspace/set
-- {sessions_in_thread}` ('0' | '1'); agents can't set it (it changes the
-- layout for everyone). Additive only: no existing row changes.
ALTER TABLE projects ADD COLUMN sessions_in_thread INTEGER NOT NULL DEFAULT 0;
