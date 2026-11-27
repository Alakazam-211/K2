//! What a requester gets: its effective deliveries for a secret and the
//! widest of them.

use super::*;

impl LocalVault {
    /// Effective deliveries for a requester: (delivery, env, file, hosts).
    #[allow(clippy::type_complexity)]
    pub(super) fn effective(&self, conn: &Connection, keys: &Keys, m: &SecretMeta, who: &Requester) -> Result<Vec<(Delivery, Option<String>, Option<String>, Option<Vec<String>>, bool)>> {
        let mut out = vec![];
        // Implicit grants: a workspace's own secrets; a chat's own secrets.
        if let Requester::Session { workspace_id, session_id } = who {
            let implicit = match m.scope.kind {
                ScopeKind::Workspace => &m.scope.id == workspace_id,
                ScopeKind::Session => session_id.as_deref() == Some(m.scope.id.as_str()),
                _ => false,
            };
            if implicit {
                out.push((m.default_delivery, None, None, None, false));
            }
        }
        let t = now();
        for g in self.grants_for(conn, keys, &m.id)? {
            if let Some(x) = g.expires_at.as_deref().and_then(parse_ts) {
                if x < t {
                    continue;
                }
            }
            let matches = match who {
                Requester::Session { workspace_id, session_id } => match g.consumer.kind {
                    ConsumerKind::Workspace => &g.consumer.id == workspace_id || g.consumer.id == "*",
                    ConsumerKind::Session => session_id.as_deref() == Some(g.consumer.id.as_str()),
                    _ => false,
                },
                Requester::PublishedService { id, .. } => g.consumer.kind == ConsumerKind::PublishedService && &g.consumer.id == id,
                Requester::Engine(e) => g.consumer.kind == ConsumerKind::Engine && &g.consumer.id == e,
                Requester::System(_) => false,
                Requester::Source { id } => {
                    g.consumer.kind == ConsumerKind::Daemon && g.consumer.id.strip_prefix("source:") == Some(id.as_str())
                }
                Requester::Job { workspace_id, job_id, .. } => {
                    g.consumer.kind == ConsumerKind::Job && g.consumer.id == format!("{workspace_id}/{job_id}")
                }
                // SE10/Q2: the named node, or `*` only on a node this
                // server owns. Never an implicit workspace grant.
                // A lane grant (V25/V26): only for the seat the controller
                // checked this node against.
                Requester::Compute { workspace_id, node_id, owned_node, lane_seat, .. } => {
                    match (g.consumer.compute_parts(), g.consumer.compute_lane_parts()) {
                        (Some((ws, node)), _) => ws == workspace_id && (node == node_id || (node == "*" && *owned_node)),
                        (None, Some((ws, seat))) => ws == workspace_id && lane_seat.as_deref() == Some(seat),
                        (None, None) => false,
                    }
                }
            };
            if matches {
                out.push((g.delivery, g.env_name.clone(), g.file_name.clone(), g.hosts_narrowed.clone(), true));
            }
        }
        Ok(out)
    }

    /// The widest delivery `who` has for a secret now: its own workspace's
    /// or chat's default and its live grants ([`Delivery::None`]: none). A
    /// refreshing sign-in is fetch at most (§6.1). A vault send by an agent
    /// gives the copy no more than this.
    pub fn delivery_held(&self, sel: &Selector, who: &Requester) -> Result<Delivery> {
        let keys = self.keys.read();
        let conn = self.conn.lock();
        let row = self.find_row(&conn, &keys, sel)?;
        let mut best = Delivery::None;
        for (d, _, _, _, _) in self.effective(&conn, &keys, &row.meta, who)? {
            if d.level() > best.level() {
                best = d;
            }
        }
        if oauth_store::is_oauth_refresh(&row.meta) && best.level() > Delivery::Fetch.level() {
            best = Delivery::Fetch;
        }
        Ok(best)
    }
}
