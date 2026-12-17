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
    /// The box has a Connect name but no names list yet: nothing recorded
    /// or rewritten until it has one ([`must_wait`]).
    Waiting,
    /// This box moved from `from` to `to`; `rewritten` bare labels now
    /// carry `from` in full.
    Moved { from: String, to: String, rewritten: usize },
}

/// One settle at a time in this process (the daemon's sweep and a kicked
/// pass may both call it).
static SETTLE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Compare this box's bare-label zone now (`zone_now`) with the recorded
/// one; on a change, spell out the old zone on every bare-label peer, then
/// record the new zone. Call it before peers are dialed (the daemon's
/// address-notice sweep does, every pass). One at a time; the marker is
/// written to a unique temp file (0600) and renamed into place.
pub fn settle(zone_now: &str) -> Result<Settled, String> {
    let _g = SETTLE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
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
    write_marker(&path, &now)?;
    Ok(out)
}

fn write_marker(path: &std::path::Path, zone: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let tmp = path.with_extension(format!("tmp.{}", uuid::Uuid::new_v4()));
    // A new file, private from its creation (0600 on Unix), never one
    // that was there before.
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    let written = open.open(&tmp).and_then(|mut f| {
        use std::io::Write;
        f.write_all(format!("{zone}\n").as_bytes())?;
        f.sync_all()
    });
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("write {}: {e}", tmp.display()));
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("rename {}: {e}", path.display())
    })
}

/// Whether the zone must wait: a box with a Connect name whose names list
/// isn't held yet (a K2 box's first boot as K5, before its first relay
/// list) would read the build's zone (k5.dev), not the zone its names are
/// under, and record the wrong one. Such a box records nothing until the
/// list is there.
pub fn must_wait(has_connect_name: bool, names_held: bool) -> bool {
    has_connect_name && !names_held
}

/// Whether `cfg` is a box paired with K2 Connect under a name: a label and
/// a tunnel token (in the file, or kept in the vault). A label left behind
/// with no token (an unpaired box) never waits for a names list that will
/// not come.
pub fn is_paired_name(cfg: &crate::tunnel::config::TunnelConfig) -> bool {
    !cfg.subdomain.trim().is_empty()
        && (!cfg.token.trim().is_empty() || cfg.token_home.as_deref() == Some(crate::tunnel::config::TOKEN_HOME_VAULT))
}

/// Whether this box's zone depends on a names list it may not hold yet: a
/// paired bare label ([`is_paired_name`]). A full name stored in
/// `tunnel.json` names its own zone and needs no list.
pub fn needs_names_list(cfg: &crate::tunnel::config::TunnelConfig) -> bool {
    is_paired_name(cfg) && !cfg.subdomain.trim().contains('.')
}

/// [`settle`] with this box's zone now, or [`Settled::Waiting`] while
/// [`must_wait`] says so or the zone isn't known
/// (`dial::known_peer_label_zone`). The zone is never the build's as a
/// guess: a box paired under its full name (`alice.k2.dev`) with no list
/// yet records that name's zone (Astra, M3 at 2bc1625143: it recorded the
/// build's, k5.dev, and the k2.dev list then spelled its bare peers
/// `<label>.k5.dev`).
pub fn settle_now() -> Result<Settled, String> {
    crate::tunnel::names::ensure_loaded();
    // A config that can't be read is an error (the caller defers), never
    // "no name".
    let cfg = crate::tunnel::config::load_without_token().map_err(|e| format!("tunnel config: {e}"))?;
    if must_wait(needs_names_list(&cfg), crate::tunnel::names::current().is_some()) {
        return Ok(Settled::Waiting);
    }
    // Past `must_wait`, a box whose zone depends on its list holds one, so
    // the zone is known. Test builds read the zone from the list a test
    // holds (`dial::hold_names_for_test`), not the box's: with none held
    // there, the zone they read for a held box list.
    let zone = super::dial::known_peer_label_zone_with(&cfg)
        .or_else(|| crate::tunnel::names::current().map(|_| super::dial::peer_label_zone()));
    match zone {
        Some(zone) => settle(&zone),
        None => Ok(Settled::Waiting),
    }
}

/// A paired peer moved its name (`previous` to `new`, its signed address
/// notice): the connections saved to it here take its new host, so
/// `agent::<new name>` is the connection the agent already had. Rows bound
/// to its fingerprint always move. An unbound row (saved before rows were
/// bound) names its server by host alone, so it moves only when the notice
/// moves the same label to another of our zones (`rosita.k2.dev` to
/// `rosita.k5.dev`): a notice that changes the label never moves it, so a
/// peer can't claim another server's unbound rows over two notices. All in
/// one savepoint. Returns how many rows moved; a row whose new address
/// another row already holds is left as it was.
///
/// A bare new label while this box can't know the zone bare labels mean
/// (`dial::known_peer_label_zone`) moves nothing: its host would be a
/// guess, and the rows keep the host they have.
pub fn repoint_remote_connections(conn: &rusqlite::Connection, fingerprint: &str, previous: &str, new: &str) -> Result<usize, String> {
    if super::dial::is_connect_subdomain_label(new) && super::dial::known_peer_label_zone().is_none() {
        return Ok(0);
    }
    let new_host = crate::connections::normalize_remote_host(&super::address_notice::dial_host_of(new));
    if new_host.is_empty() || previous.trim().is_empty() {
        return Ok(0);
    }
    conn.execute_batch("SAVEPOINT repoint_remote").map_err(|e| e.to_string())?;
    match repoint_rows(conn, fingerprint, previous, new, &new_host) {
        Ok(n) => {
            conn.execute_batch("RELEASE repoint_remote").map_err(|e| e.to_string())?;
            Ok(n)
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK TO repoint_remote; RELEASE repoint_remote");
            Err(e)
        }
    }
}

fn repoint_rows(conn: &rusqlite::Connection, fingerprint: &str, previous: &str, new: &str, new_host: &str) -> Result<usize, String> {
    let same_label_move = super::address_notice::same_server_name(previous, new);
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
            None => same_label_move && super::address_notice::same_server_name(&host, previous),
        };
        if !ours || crate::connections::normalize_remote_host(&host) == new_host {
            continue;
        }
        let addr = crate::connections::display_remote_addr(&agent, new_host);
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

    /// A peer can't take another server's unbound rows over two notices:
    /// a notice that changes the label moves no unbound row (only bound
    /// rows, by the signer's key); the same label moved to our other zone
    /// does move them.
    #[test]
    fn unbound_rows_follow_only_a_same_label_zone_move() {
        let c = crate::db::isolated_test_connection();
        c.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
        c.execute(
            "INSERT INTO workspace_remote_connections (id, source_project_id, remote_addr, host, agent, peer_fingerprint) VALUES ('v1', 'p1', 'ai::victim.k2.dev', 'victim.k2.dev', 'ai', NULL)",
            [],
        )
        .unwrap();
        let host = || -> String { c.query_row("SELECT host FROM workspace_remote_connections WHERE id = 'v1'", [], |r| r.get(0)).unwrap() };
        // Notice 1 (peer-a takes the victim's name) and notice 2 (it moves
        // on to its own name in our other zone): the victim's row stays.
        assert_eq!(repoint_remote_connections(&c, "fp-a", "peer-a.k2.dev", "victim.k2.dev").unwrap(), 0);
        assert_eq!(repoint_remote_connections(&c, "fp-a", "victim.k2.dev", "peer-a.k5.dev").unwrap(), 0);
        assert_eq!(host(), "victim.k2.dev");
        if crate::brand::IS_OURS {
            assert_eq!(repoint_remote_connections(&c, "fp-v", "victim.k2.dev", "victim.k5.dev").unwrap(), 1, "the same label to k5.dev");
            assert_eq!(host(), "victim.k5.dev");
        }
    }

    /// A box with a Connect name but no names list yet (a K2 box's first
    /// boot as K5, before its first relay list) records nothing and rewrites
    /// nothing; one with no Connect name, or with its list, settles.
    #[test]
    fn a_named_box_waits_for_its_names_list_before_recording_a_zone() {
        assert!(must_wait(true, false));
        assert!(!must_wait(true, true));
        assert!(!must_wait(false, false));
        let vaulted = crate::tunnel::config::TunnelConfig {
            subdomain: "rosita".into(),
            token_home: Some(crate::tunnel::config::TOKEN_HOME_VAULT.to_string()),
            ..Default::default()
        };
        assert!(is_paired_name(&vaulted), "a token kept in the vault is paired");
        with_temp_home(|| {
            crate::tunnel::names::reset_for_test();
            // A label left with no token (unpaired) never waits.
            crate::tunnel::config::save(&crate::tunnel::config::TunnelConfig {
                subdomain: "rosita".into(),
                ..Default::default()
            })
            .expect("seed tunnel.json");
            assert!(!is_paired_name(&crate::tunnel::config::load_without_token().unwrap()));
            assert!(!matches!(settle_now().unwrap(), Settled::Waiting), "an unpaired label settles");
            std::fs::remove_file(marker_path()).expect("drop the marker for the next step");
            crate::tunnel::names::reset_for_test();
            crate::tunnel::config::save(&crate::tunnel::config::TunnelConfig {
                subdomain: "rosita".into(),
                token: "k2c_paired".into(),
                ..Default::default()
            })
            .expect("seed tunnel.json");
            let mut s = PeerStore::default();
            let b = add(&mut s, "b", "");
            s.save().expect("seed peers");
            assert_eq!(settle_now().unwrap(), Settled::Waiting);
            assert!(!marker_path().exists(), "nothing recorded while waiting");
            assert_eq!(PeerStore::load().unwrap().get(&b).unwrap().subdomain, "b", "nothing rewritten");
            crate::tunnel::names::reset_for_test();
        });
    }

    /// A box paired under its full name (`alice.k2.dev`) with no names list
    /// yet: the zone its bare peers mean is its own name's (k2.dev), never
    /// the build's. When the k2.dev list arrives nothing moves, so a bare
    /// peer `bob` is never written as `bob.k5.dev` (Astra, M3 at
    /// 2bc1625143).
    #[test]
    fn a_full_local_name_with_no_list_settles_its_own_zone_for_bare_peers() {
        if !crate::brand::IS_OURS {
            return;
        }
        with_temp_home(|| {
            crate::tunnel::names::reset_for_test();
            crate::tunnel::config::save(&crate::tunnel::config::TunnelConfig {
                subdomain: "alice.k2.dev".into(),
                token: "k2c_paired".into(),
                ..Default::default()
            })
            .expect("seed tunnel.json");
            let mut s = PeerStore::default();
            let bob = add(&mut s, "bob", "");
            s.save().expect("seed peers");
            let first = settle_now().expect("the first settle");
            // The list arrives: this box's names are under k2.dev.
            let second = {
                let _list = crate::federation::dial::hold_k2_dev_names_for_test();
                settle_now().expect("the settle with the list")
            };
            let saved = PeerStore::load().expect("peers").get(&bob).expect("bob").subdomain.clone();
            assert_ne!(saved, "bob.k5.dev", "bob qualified with the build's zone, not the box's own (k2.dev): {first:?}, then {second:?}");
            assert_eq!(saved, "bob", "a bare peer stays bare while the zone it means is unchanged");
            assert_eq!(first, Settled::Recorded("k2.dev".into()), "the zone of the box's own full name");
            assert_eq!(second, Settled::Unchanged);
            assert_eq!(std::fs::read_to_string(marker_path()).expect("marker").trim(), "k2.dev");
            crate::tunnel::names::reset_for_test();
        });
    }

    /// The marker is written through a unique temp file, 0600, and leaves
    /// no temp file behind.
    #[test]
    fn the_marker_is_private_and_leaves_no_temp_file() {
        with_temp_home(|| {
            assert_eq!(settle("k2.dev").unwrap(), Settled::Recorded("k2.dev".into()));
            let dir = marker_path().parent().expect("dir").to_path_buf();
            let leftovers: Vec<_> = std::fs::read_dir(&dir)
                .expect("dir")
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("peer-label-zone.tmp"))
                .collect();
            assert!(leftovers.is_empty(), "{leftovers:?}");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(marker_path()).expect("marker").permissions().mode() & 0o777;
                assert_eq!(mode, 0o600);
            }
        });
    }
}
