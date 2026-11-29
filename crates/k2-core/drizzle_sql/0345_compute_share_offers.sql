-- 0345: share a compute node by assigning it (prd-compute-share-by-assign-v1
-- §5.14, 0.46.20).
--
-- `compute_share_offers` (the node owner's side): each offer this server
-- made of one of its nodes to a paired server. `peer_fp` is the partner's
-- federation key (what every answer must come from), `peer_host` the host
-- it was paired as; `partner_controller_fp` its compute key from `hello/1`.
-- `statement`/`sig` are the owner-signed offer (written when the owner
-- approves in person, `request_id` naming that approval). `state`:
-- waiting_approval | sent | accepted | connecting | active | declined |
-- withdrawn | expired | failed | denied | left | ended. `notice_json` holds a
-- change notice still to deliver (retried by the daemon ticker).
--
-- `compute_share_inbox` (the partner's side): offers made to this server.
-- Built only from fields (no free text from the other server). `code_binding`
-- is the binding of the one enrol code minted for it (`code/1`), never the
-- code; `code_expires_at` its 10 minutes. `state`: offered | accepted |
-- declined | withdrawn | expired | joined | left | ended.
--
-- Safe to run again (IF NOT EXISTS).
CREATE TABLE IF NOT EXISTS compute_share_offers (
    id TEXT PRIMARY KEY,
    node_id TEXT NOT NULL,
    peer_fp TEXT NOT NULL,
    peer_host TEXT NOT NULL,
    trust TEXT NOT NULL,
    limits_json TEXT NOT NULL,
    for_secs INTEGER NOT NULL DEFAULT 0,
    priority INTEGER NOT NULL DEFAULT 0,
    partner_controller_fp TEXT NOT NULL,
    statement_json TEXT,
    sig TEXT,
    state TEXT NOT NULL,
    request_id TEXT,
    tries INTEGER NOT NULL DEFAULT 0,
    next_try_at INTEGER,
    last_error TEXT,
    notice_json TEXT,
    created_by TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    decided_at INTEGER,
    accepted_by TEXT,
    assigned_at INTEGER,
    expires_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS compute_share_offers_peer ON compute_share_offers (peer_fp, state);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS compute_share_offers_node ON compute_share_offers (node_id, state);
--> statement-breakpoint
CREATE TABLE IF NOT EXISTS compute_share_inbox (
    id TEXT PRIMARY KEY,
    owner_peer_fp TEXT NOT NULL,
    owner_host TEXT NOT NULL,
    node_json TEXT NOT NULL,
    node_fp TEXT NOT NULL,
    trust TEXT NOT NULL,
    limits_json TEXT NOT NULL,
    for_secs INTEGER NOT NULL DEFAULT 0,
    offer_expires_at INTEGER NOT NULL,
    state TEXT NOT NULL,
    decided_by TEXT,
    decided_at INTEGER,
    workspaces TEXT,
    workspace_id TEXT,
    code_binding TEXT,
    code_expires_at INTEGER,
    node_id TEXT,
    notice_json TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
--> statement-breakpoint
CREATE INDEX IF NOT EXISTS compute_share_inbox_owner ON compute_share_inbox (owner_peer_fp, state);
