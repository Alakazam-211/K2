-- 0338: the person an agent acts for (SOC 2 report card R0, build item B-7).
--
-- `projects.principal_login`: the Connect login id (`ConnectUser.id`, never
-- the username, which can be removed and given out again) of the person
-- this agent acts for; NULL when none is named. `principal_set_by` is who
-- set it (`owner-token` or `login:<ConnectUser.id>`), `principal_set_at`
-- when (unix ms). Written only by POST /cli/agent-principal/set: the owner
-- token or an Owner or Admin login. Never an agent passport, and never a
-- shell-tab passport (an agent started in a person's shell tab inherits
-- that tab's passport). Each change is in auth-audit.jsonl as
-- `agent-principal-set`. `.k2/agent/template.lock` never sets it.
--
-- k2.db is writable by any unfenced agent, so the report card labels
-- evidence read from these columns self-reported while any agent is
-- unfenced. Safe to run again (each column re-add is skipped as a
-- duplicate on its own).
ALTER TABLE projects ADD COLUMN principal_login TEXT;
--> statement-breakpoint
ALTER TABLE projects ADD COLUMN principal_set_by TEXT;
--> statement-breakpoint
ALTER TABLE projects ADD COLUMN principal_set_at INTEGER;
