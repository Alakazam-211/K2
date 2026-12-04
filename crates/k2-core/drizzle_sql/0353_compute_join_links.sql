-- 0353: compute join links (prd-compute-join-links-v1 §9, 0.47.1).
--
-- `compute_join_links`: one reusable link many machines can join with,
-- until it is used up, expires or is revoked. `at_rest` is
-- HMAC-SHA256(pepper, "k2-compute-join-link-at-rest-v2" || code binding),
-- the pepper derived from the controller key (tunnel-key.pem), never kept
-- here: never the code and never the binding the enroll socket takes, so
-- a copy of this table can't join, nor be searched for the code. `uses`/`used` count machines that joined (pending or
-- pre-approved). `pre_approve` 1 = joins become active at once (the
-- owner's explicit opt-in, off by default). `home` is `private` | `leave`
-- (the setup's home question, answered on the link).
-- `auto_approve_max`: an optional cap on a pre-approved link (NULL = no
-- cap, the default): at most this many machines become active at once;
-- the rest still join and wait for the owner. `auto_approved` counts them.
--
-- `compute_join_uses`: one row per machine that joined by a link: the
-- facts it reported about itself (`join.*` labels, unverified), the route
-- the server saw, and the owner's decision (`approved` | `rejected`).
--
-- Safe to run again (IF NOT EXISTS).
CREATE TABLE IF NOT EXISTS compute_join_links (
    id TEXT PRIMARY KEY,
    at_rest TEXT NOT NULL,
    label TEXT,
    os TEXT,
    uses INTEGER NOT NULL,
    used INTEGER NOT NULL DEFAULT 0,
    pre_approve INTEGER NOT NULL DEFAULT 0,
    home TEXT NOT NULL DEFAULT 'private',
    auto_approve_max INTEGER,
    auto_approved INTEGER NOT NULL DEFAULT 0,
    created_by TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    revoked_by TEXT,
    revoked_at INTEGER
);
--> statement-breakpoint
CREATE UNIQUE INDEX IF NOT EXISTS compute_join_links_at_rest ON compute_join_links (at_rest);
--> statement-breakpoint
CREATE TABLE IF NOT EXISTS compute_join_uses (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    link_id TEXT NOT NULL,
    node_id TEXT NOT NULL,
    name TEXT NOT NULL,
    facts_json TEXT NOT NULL DEFAULT '{}',
    route TEXT NOT NULL,
    node_version TEXT,
    joined_at INTEGER NOT NULL,
    decision TEXT,
    decided_by TEXT,
    decided_at INTEGER
);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS compute_join_uses_link ON compute_join_uses (link_id);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS compute_join_uses_node ON compute_join_uses (node_id);
