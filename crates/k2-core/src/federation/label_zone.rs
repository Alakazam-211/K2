//! The zone this box's saved bare peer labels mean, kept across a move of
//! its own name between our zones.
//!
//! A peer saved by its bare label (`rosita`) is dialed under the zone bare
//! labels are under on this box (`dial::peer_label_zone`: the zone of this
//! box's own names). When this box moves its names from k2.dev to k5.dev,
//! that zone changes, and a bare `rosita` would suddenly be dialed as
//! `rosita.k5.dev`, though `rosita` itself may still be on k2.dev only
//! (each side moves on its own day). So the zone the saved labels meant is
//! kept (`~/.k2/federation/peer-label-zone`), and when this box's zone
//! differs from it, every peer still saved by a bare label is written with
//! that zone in full (`rosita.k2.dev`) before anything dials it. The peer's
//! own signed address notice moves it on when it moves.
//!
//! Only the spelling changes: the same host is dialed as before; keys,
//! trust and capabilities are never touched.

use std::path::PathBuf;

use super::peers::PeerStore;

/// The file that keeps the zone saved bare labels mean.
pub fn marker_path() -> PathBuf {
    super::identity::identity_dir().join("peer-label-zone")
}

/// Every peer in `store` saved by a bare Connect label gets `zone` in
/// full (`<label>.<zone>`). Returns how many were written.
pub fn qualify_bare_labels(store: &mut PeerStore, zone: &str) -> usize {
    let zone = zone.trim().trim_start_matches('.');
    if zone.is_empty() {
        return 0;
    }
    let bare: Vec<String> = store
        .list()
        .iter()
        .filter(|p| super::dial::is_connect_subdomain_label(&p.subdomain))
        .map(|p| p.fingerprint.clone())
        .collect();
    for fp in &bare {
        if let Some(p) = store.get_mut(fp) {
            p.subdomain = format!("{}.{zone}", p.subdomain.trim().to_ascii_lowercase());
        }
    }
    bare.len()
}

/// What [`settle`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Settled {
    /// First run: the zone is recorded, nothing rewritten.
    Recorded(String),
    /// The zone is the one recorded.
    Unchanged,
    /// This box moved from `from` to `to`; `rewritten` bare labels now
    /// carry `from` in full.
    Moved { from: String, to: String, rewritten: usize },
}

/// Compare this box's bare-label zone now (`zone_now`) with the recorded
/// one; on a change, spell out the old zone on every bare-label peer, then
/// record the new zone. Call it before peers are dialed (the daemon's
/// address-notice sweep does, every pass).
pub fn settle(zone_now: &str) -> Result<Settled, String> {
    let now = zone_now.trim().trim_start_matches('.').to_ascii_lowercase();
    if now.is_empty() {
        return Ok(Settled::Unchanged);
    }
    let path = marker_path();
    let before = match std::fs::read_to_string(&path) {
        Ok(s) => Some(s.trim().to_ascii_lowercase()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("read {}: {e}", path.display())),
    };
    let out = match before {
        Some(b) if b == now => return Ok(Settled::Unchanged),
        Some(from) if !from.is_empty() => {
            let n = PeerStore::transact(|store| {
                let n = qualify_bare_labels(store, &from);
                Ok::<_, String>((n, n > 0))
            })??;
            super::address_notice::qualify_bare_state(&from)?;
            Settled::Moved { from, to: now.clone(), rewritten: n }
        }
        _ => Settled::Recorded(now.clone()),
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, format!("{now}\n")).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("rename {}: {e}", path.display()))?;
    Ok(out)
}

/// [`settle`] with this box's zone now (`dial::peer_label_zone`).
pub fn settle_now() -> Result<Settled, String> {
    settle(&super::dial::peer_label_zone())
}

/// A paired peer moved its name (`previous` to `new`, its signed address
/// notice): the connections saved to it here (`workspace_remote_connections`
/// rows bound to its fingerprint, or unbound rows whose host is the same
/// server as `previous`) take its new host, so `agent::<new name>` is the
/// connection the agent already had. Returns how many rows moved; a row
/// whose new address another row already holds is left as it was.
pub fn repoint_remote_connections(conn: &rusqlite::Connection, fingerprint: &str, previous: &str, new: &str) -> Result<usize, String> {
    let new_host = crate::connections::normalize_remote_host(&super::address_notice::dial_host_of(new));
    if new_host.is_empty() || previous.trim().is_empty() {
        return Ok(0);
    }
    let rows: Vec<(String, String, String, Option<String>)> = {
        let mut stmt = conn
            .prepare("SELECT id, agent, host, peer_fingerprint FROM workspace_remote_connections")
            .map_err(|e| e.to_string())?;
        let it = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .map_err(|e| e.to_string())?;
        it.collect::<Result<_, _>>().map_err(|e| e.to_string())?
    };
    let mut moved = 0;
    for (id, agent, host, fp) in rows {
        let ours = match fp.as_deref().map(str::trim).filter(|f| !f.is_empty()) {
            Some(f) => f == fingerprint,
            None => super::address_notice::same_server_name(&host, previous),
        };
        if !ours || crate::connections::normalize_remote_host(&host) == new_host {
            continue;
        }
        let addr = crate::connections::display_remote_addr(&agent, &new_host);
        moved += conn
            .execute(
                "UPDATE OR IGNORE workspace_remote_connections SET host = ?2, remote_addr = ?3 WHERE id = ?1",
                rusqlite::params![id, new_host, addr],
            )
            .map_err(|e| e.to_string())?;
    }
    Ok(moved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::federation::peers::{FederationPeer, PeerTrust};
    use crate::tunnel::test_support::with_temp_home;
    use rcgen::KeyPair;

    fn add(store: &mut PeerStore, sub: &str, base: &str) -> String {
        let k = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("gen key");
        let f = store.upsert(FederationPeer::pin("peer", sub, k.public_key_pem()).expect("pin").with_base_url(base));
        store.set_trust(&f, PeerTrust::Trusted);
        f
    }

    /// Box A moves from k2.dev to k5.dev while its peer B is still on
    /// k2.dev: B, saved as the bare label `b`, is spelled `b.k2.dev` (the
    /// host A dialed all along), never dialed as `b.k5.dev`. A full name and
    /// a LAN URL are left alone; the first run only records; the same zone
    /// again changes nothing.
    #[test]
    fn a_move_spells_out_the_old_zone_on_bare_labels() {
        with_temp_home(|| {
            let mut s = PeerStore::default();
            let b = add(&mut s, "b", "");
            let d = add(&mut s, "d.k5.dev", "");
            let e = add(&mut s, "", "http://192.0.2.4:38471");
            s.save().expect("seed");
            assert_eq!(settle("k2.dev").unwrap(), Settled::Recorded("k2.dev".into()));
            assert_eq!(PeerStore::load().unwrap().get(&b).unwrap().subdomain, "b", "recorded only");
            assert_eq!(settle(".k2.dev").unwrap(), Settled::Unchanged);
            assert_eq!(settle("k5.dev").unwrap(), Settled::Moved { from: "k2.dev".into(), to: "k5.dev".into(), rewritten: 1 });
            let st = PeerStore::load().unwrap();
            assert_eq!(st.get(&b).unwrap().subdomain, "b.k2.dev");
            assert_eq!(st.get(&d).unwrap().subdomain, "d.k5.dev");
            assert_eq!(st.get(&e).unwrap().subdomain, "");
            assert_eq!(st.get(&b).unwrap().trust, PeerTrust::Trusted, "trust untouched");
            if !crate::airgap::enabled() {
                assert_eq!(
                    crate::federation::dial::resolve_peer_base_url(&st.get(&b).unwrap().subdomain, ""),
                    "https://b.k2.dev",
                    "dialed where it always was, whatever this box's zone"
                );
            }
            assert_eq!(settle("k5.dev").unwrap(), Settled::Unchanged);
        });
    }

    /// A peer that moved from k2.dev to k5.dev: the rows bound to it, and
    /// an unbound row naming the same server in either zone, take the new
    /// host; a row to another server or another peer's row stays.
    #[test]
    fn saved_connections_follow_a_peer_s_move() {
        let c = crate::db::isolated_test_connection();
        c.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
        // One agent per row: (source, remote_addr) is unique.
        let ins = |id: &str, host: &str, fp: Option<&str>| {
            c.execute(
                "INSERT INTO workspace_remote_connections (id, source_project_id, remote_addr, host, agent, peer_fingerprint) VALUES (?1, 'p1', ?2, ?3, ?1, ?4)",
                rusqlite::params![id, format!("{id}::{host}"), host, fp],
            )
            .unwrap();
        };
        ins("r1", "rosita.k2.dev", Some("fp-a"));
        ins("r2", "rosita.k2.dev", None);
        ins("r3", "other.k2.dev", None);
        ins("r4", "rosita.k2.dev", Some("fp-b"));
        let n = repoint_remote_connections(&c, "fp-a", "rosita.k2.dev", "rosita.k5.dev").unwrap();
        let host = |id: &str| -> (String, String) {
            c.query_row("SELECT host, remote_addr FROM workspace_remote_connections WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
        };
        if crate::brand::IS_OURS {
            assert_eq!(n, 2);
            assert_eq!(host("r1"), ("rosita.k5.dev".into(), "r1::rosita.k5.dev".into()));
            assert_eq!(host("r2").0, "rosita.k5.dev", "an unbound row to the same server");
        }
        assert_eq!(host("r3").0, "other.k2.dev");
        assert_eq!(host("r4").0, "rosita.k2.dev", "another peer's row is its own");
        assert_eq!(repoint_remote_connections(&c, "fp-a", "rosita.k2.dev", "rosita.k5.dev").unwrap(), 0, "once");
    }
}
