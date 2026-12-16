//! A server's learned routes (its `Welcome.routes`), kept on disk beside
//! its pin so a node that restarts, reboots or updates itself dials them
//! first, never only the routes it was enrolled with.
//!
//! Why: a server that moves its name (`https://<label>.k2.dev` to
//! `https://<label>.k5.dev`) tells its nodes the new address in every
//! Welcome. Kept only in memory, a node restarted after the old name stops
//! answering knew nothing but its enrolment routes and was orphaned until
//! someone enrolled it again. The node still trusts the server only by the
//! key it pinned (`controller_fp`), so a route is an address, never trust.
//!
//! The file is `state/controller.routes.json` for the owner and
//! `state/servers/<slot>.routes.json` for another server: beside the pin,
//! never inside it, so the pin files keep their 0.46.2 shape (root's
//! readers and older nodes read them as before). It names the
//! `controller_fp` it was learned from; a file kept for another key (the
//! node was enrolled again, to another server) is never read.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// At most this many learned routes are kept for one server.
pub const MAX_KEPT: usize = 16;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    controller_fp: String,
    routes: Vec<String>,
}

/// The routes file beside the pin at `pin`.
pub fn path_for(pin: &Path) -> PathBuf {
    pin.with_extension("routes.json")
}

/// The routes kept for `controller_fp` beside the pin at `pin`: none when
/// the file is missing, unreadable, not ours to read (a link, not a regular
/// file) or kept for another key.
pub fn read(pin: &Path, controller_fp: &str) -> Vec<String> {
    let fp = controller_fp.trim();
    if fp.is_empty() {
        return Vec::new();
    }
    let Ok(body) = crate::util::read_regular(&path_for(pin)) else {
        return Vec::new();
    };
    match serde_json::from_str::<Kept>(&body) {
        Ok(k) if k.controller_fp == fp => k.routes.into_iter().take(MAX_KEPT).collect(),
        _ => Vec::new(),
    }
}

/// Keep `routes` (the first [`MAX_KEPT`]) for `controller_fp` beside the
/// pin at `pin`. Returns whether the file was written: the same routes for
/// the same key are not written again.
pub fn write(pin: &Path, controller_fp: &str, routes: &[String]) -> Result<bool, String> {
    let fp = controller_fp.trim();
    if fp.is_empty() {
        return Ok(false);
    }
    let kept = Kept { controller_fp: fp.to_string(), routes: routes.iter().take(MAX_KEPT).cloned().collect() };
    if read(pin, fp) == kept.routes && std::fs::symlink_metadata(path_for(pin)).is_ok_and(|m| m.file_type().is_file()) {
        return Ok(false);
    }
    let body = serde_json::to_vec_pretty(&kept).map_err(|e| format!("encode learned routes: {e}"))?;
    crate::util::atomic_write(&path_for(pin), &body, 0o600)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin_in(dir: &Path, name: &str) -> PathBuf {
        dir.join(name)
    }

    /// Kept beside the pin, for the key that taught them, and read back
    /// after a restart; another key reads nothing.
    #[test]
    fn routes_are_kept_beside_the_pin_for_their_key() {
        let d = crate::util::temp_dir("learned-routes");
        let pin = pin_in(&d, "controller.json");
        assert_eq!(path_for(&pin), d.join("controller.routes.json"));
        assert_eq!(path_for(&d.join("servers").join("3.json")), d.join("servers").join("3.routes.json"));
        assert!(read(&pin, "fp-a").is_empty(), "nothing kept yet");
        let routes = vec!["https://box.k5.dev".to_string(), "http://192.0.2.10:38471".to_string()];
        assert!(write(&pin, "fp-a", &routes).expect("write"));
        assert_eq!(read(&pin, "fp-a"), routes, "read back as a restarted node would");
        assert!(!write(&pin, "fp-a", &routes).expect("write"), "the same routes are not written again");
        assert!(read(&pin, "fp-b").is_empty(), "another server's key reads nothing");
        assert!(read(&pin, "").is_empty());
        assert!(!write(&pin, " ", &routes).expect("no key"), "no key: nothing kept");
    }

    /// At most MAX_KEPT routes; a file that doesn't parse is nothing.
    #[test]
    fn at_most_max_kept_and_a_bad_file_is_nothing() {
        let d = crate::util::temp_dir("learned-routes-cap");
        let pin = pin_in(&d, "controller.json");
        let many: Vec<String> = (0..40).map(|i| format!("https://r{i}.example")).collect();
        write(&pin, "fp", &many).expect("write");
        assert_eq!(read(&pin, "fp"), many[..MAX_KEPT].to_vec());
        std::fs::write(path_for(&pin), "not json").expect("write junk");
        assert!(read(&pin, "fp").is_empty());
    }
}
