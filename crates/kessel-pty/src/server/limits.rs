//! The host's budgets: how much any client, all clients together, or a
//! state carried across a self-upgrade can make it hold.
//!
//! Every budget is a refusal with its own code, never a silent drop and
//! never a closed owner connection:
//!
//! | Budget | Refusal |
//! |---|---|
//! | sessions (running, exited-unacked, and terminals still held after an acknowledged exit) | `spawn` → `too_many_sessions` |
//! | the whole `list` reply fits in one frame | `spawn` / `update_meta` → `list_full` |
//! | named held fds | `hold_fd` / `hold_unix_listener` → `too_many_held`; a `pty:` name is the host's own (`reserved_name`) |
//! | connections | accepted and closed at once |
//! | pending input per session | the data connection is not read (backpressure) |
//! | bytes in all rings | the largest ring loses its oldest bytes (an `overrun` for a stream behind) |
//!
//! A connection that hasn't finished its handshake, or a data connection
//! that hasn't attached, is closed after [`Limits::hello_timeout_ms`], so
//! idle connections can't hold the slots an owner needs.

use serde::{Deserialize, Serialize};

use super::*;

/// The host's budgets. [`Limits::default`] is what `kessel-ptyd` runs
/// with unless its flags say otherwise; a self-upgrade carries the running
/// host's limits into the new image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limits {
    /// Sessions the host keeps at once, running or exited and not yet
    /// acknowledged (`ack_exit`).
    pub max_sessions: usize,
    /// Client connections at once (owner, data and handshaking). Keep it
    /// above `max_sessions`: each attached session has one data
    /// connection.
    pub max_conns: usize,
    /// Input bytes queued for one session's PTY. Past it, the host stops
    /// reading that session's data connection until the child reads.
    pub max_input: usize,
    /// Bytes in all session rings together.
    pub ring_total: usize,
    /// Named fds held for the owner (`hold_fd`, `hold_unix_listener`).
    /// Terminals held past their child's exit (`spawn{hold_pty}`) are
    /// bounded by `max_sessions` instead.
    pub max_held: usize,
    /// The largest `list` reply, in bytes. Admission keeps every session's
    /// largest possible record within it, so a recovering owner always
    /// gets the whole list in one frame.
    pub list_budget: usize,
    /// How long a connection may take to finish its handshake, and a data
    /// connection to attach, before the host closes it.
    pub hello_timeout_ms: u64,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_sessions: 1024,
            max_conns: 1024 + 64,
            max_input: 1 << 20,
            ring_total: TOTAL_CAP,
            // One listener per session and a few more.
            max_held: 1024 + 64,
            list_budget: proto::MAX_FRAME - (64 << 10),
            hello_timeout_ms: 10_000,
        }
    }
}

/// The fewest connections a host may be configured for.
pub const MIN_CONNS: usize = 4;

impl Limits {
    /// Check that every budget can hold at least one of its unit (a host
    /// with no room for one session is a misconfiguration, not a policy).
    pub fn validate(&self) -> Result<(), String> {
        let positive = [
            ("max_sessions", self.max_sessions),
            ("max_conns", self.max_conns),
            ("max_input", self.max_input),
            ("ring_total", self.ring_total),
            ("list_budget", self.list_budget),
        ];
        for (name, v) in positive {
            if v == 0 {
                return Err(format!("{name} must be at least 1"));
            }
        }
        if self.list_budget > proto::MAX_FRAME - 1024 {
            return Err(format!("list_budget must leave room for the frame's envelope (at most {})", proto::MAX_FRAME - 1024));
        }
        if self.ring_total < crate::ring::MIN_RING {
            return Err(format!("ring_total must be at least one ring ({} bytes)", crate::ring::MIN_RING));
        }
        if self.hello_timeout_ms == 0 {
            return Err("hello_timeout_ms must be at least 1".into());
        }
        // An upgrade's new image reads at most this much pending input per
        // session; a larger budget could queue a state it can't resume.
        if self.max_input > super::input::MAX_INPUT_LIMIT {
            return Err(format!("max_input must be at most {} bytes", super::input::MAX_INPUT_LIMIT));
        }
        // An owner, a data stream and a takeover (or a stalled handshake)
        // must always fit.
        if self.max_conns < MIN_CONNS {
            return Err(format!("max_conns must be at least {MIN_CONNS}"));
        }
        Ok(())
    }

    pub(super) fn hello_timeout(&self) -> Duration {
        Duration::from_millis(self.hello_timeout_ms)
    }
}

/// The largest a session's record in a `list` reply can become, in bytes:
/// its sid and meta as they are, every number at its widest and an exited
/// state. Admission counts this, so a record can't outgrow the budget as
/// its session runs and exits.
pub(super) fn record_bound(sid: &str, meta: &serde_json::Value) -> usize {
    let widest = SessionInfo {
        sid: sid.to_string(),
        pid: i32::MIN,
        state: SessionState::Exited { code: Some(i32::MIN), signal: Some(i32::MIN), at: u64::MAX },
        cols: u16::MAX,
        rows: u16::MAX,
        ring_start: u64::MAX,
        ring_end: u64::MAX,
        started_at: u64::MAX,
        meta: meta.clone(),
    };
    // `,` between records.
    serde_json::to_vec(&widest).map(|v| v.len() + 1).unwrap_or(usize::MAX)
}

impl Server {
    /// Bytes the `list` records of every session can take at most.
    pub(super) fn list_bytes(&self) -> usize {
        self.sessions.values().map(|s| s.list_bound).fold(0usize, usize::saturating_add)
    }

    /// `None` when a session with this record bound fits, replacing
    /// `replacing` bytes of an existing one; else the refusal.
    pub(super) fn admit_record(&self, bound: usize, replacing: usize) -> Option<Reply> {
        let after = self.list_bytes().saturating_sub(replacing).saturating_add(bound);
        (after > self.cfg.limits.list_budget).then(|| err("list_full", &format!("{after} > {}", self.cfg.limits.list_budget)))
    }

    /// Named held fds (not held terminals).
    pub(super) fn named_held(&self) -> usize {
        let pty = proto::held_pty_name("");
        self.held.keys().filter(|n| !n.starts_with(&pty)).count()
    }

    /// Sessions charged against `max_sessions`: every record, plus every
    /// terminal still held for a session whose record was acknowledged
    /// (it holds a PTY until `release_pty`).
    pub(super) fn charged_sessions(&self) -> usize {
        let pty = proto::held_pty_name("");
        let orphan_holds = self.held.keys().filter_map(|n| n.strip_prefix(&pty)).filter(|sid| !self.sessions.contains_key(*sid)).count();
        self.sessions.len() + orphan_holds
    }

    /// `None` when one more named fd fits (or `name` replaces one). A
    /// `pty:` name is the host's own (held terminals): never the owner's to
    /// hold, replace or release by name.
    pub(super) fn admit_held(&self, name: &str) -> Option<Reply> {
        if name.starts_with(&proto::held_pty_name("")) {
            return Some(err("reserved_name", "pty: names are the host's held terminals"));
        }
        if self.held.contains_key(name) || self.named_held() < self.cfg.limits.max_held {
            return None;
        }
        Some(err("too_many_held", &self.cfg.limits.max_held.to_string()))
    }

    /// Room left in a session's input queue.
    pub(super) fn input_room(&self, sid: &str) -> usize {
        self.sessions.get(sid).map(|s| self.cfg.limits.max_input.saturating_sub(s.input.len())).unwrap_or(0)
    }

    /// Close connections that have not finished their handshake, or data
    /// connections that have not attached, within the hello timeout.
    pub(super) fn expire_unattached(&mut self) {
        let within = self.cfg.limits.hello_timeout();
        let mut n = 0;
        for c in self.conns.values_mut() {
            let waiting = matches!(c.kind, Kind::Hello { .. } | Kind::Data { sid: None, .. });
            if waiting && !c.closing && c.since.elapsed() >= within {
                c.closing = true;
                c.wbuf.clear();
                n += 1;
            }
        }
        if n > 0 {
            self.log.line(&format!("closed {n} connection(s) idle past the handshake timeout"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_valid_and_keep_a_list_in_one_frame() {
        let l = Limits::default();
        l.validate().unwrap();
        // The largest input budget an upgrade can carry is allowed.
        Limits { max_input: super::super::input::MAX_INPUT_LIMIT, ..l }.validate().unwrap();
        assert!(l.max_held > l.max_sessions, "a listener per session fits");
        assert!(l.max_conns > l.max_sessions);
        assert!(l.list_budget < proto::MAX_FRAME);
        assert_eq!(l.ring_total, TOTAL_CAP);
    }

    #[test]
    fn a_zero_or_oversized_budget_is_refused() {
        for bad in [
            Limits { max_sessions: 0, ..Limits::default() },
            Limits { max_conns: 0, ..Limits::default() },
            Limits { max_input: 0, ..Limits::default() },
            Limits { ring_total: 1, ..Limits::default() },
            Limits { list_budget: proto::MAX_FRAME, ..Limits::default() },
            Limits { hello_timeout_ms: 0, ..Limits::default() },
            Limits { max_input: super::super::input::MAX_INPUT_LIMIT + 1, ..Limits::default() },
            Limits { max_conns: MIN_CONNS - 1, ..Limits::default() },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
    }

    /// The bound covers the record at every stage of its life: running
    /// with small numbers, and exited with the widest ones.
    #[test]
    fn a_records_bound_covers_its_widest_form() {
        let meta = serde_json::json!({"label": "x".repeat(100), "n": [1, 2, 3]});
        let bound = record_bound("sid-\"quoted\"", &meta);
        let running = SessionInfo {
            sid: "sid-\"quoted\"".into(),
            pid: 1,
            state: SessionState::Running,
            cols: 80,
            rows: 24,
            ring_start: 0,
            ring_end: 0,
            started_at: 0,
            meta: meta.clone(),
        };
        let exited = SessionInfo {
            pid: -2147483648,
            state: SessionState::Exited { code: Some(-2147483648), signal: Some(-2147483648), at: u64::MAX },
            cols: u16::MAX,
            rows: u16::MAX,
            ring_start: u64::MAX,
            ring_end: u64::MAX,
            started_at: u64::MAX,
            ..running.clone()
        };
        for info in [running, exited] {
            assert!(serde_json::to_vec(&info).unwrap().len() < bound);
        }
    }

    /// Limits ride in a self-upgrade's state; a state from a host without
    /// them (or with fewer fields) takes the defaults for what's missing.
    #[test]
    fn limits_round_trip_and_fill_in_missing_fields() {
        let l = Limits { max_sessions: 7, ..Limits::default() };
        let back: Limits = serde_json::from_value(serde_json::to_value(l).unwrap()).unwrap();
        assert_eq!(back, l);
        let partial: Limits = serde_json::from_str(r#"{"max_sessions": 3}"#).unwrap();
        assert_eq!(partial, Limits { max_sessions: 3, ..Limits::default() });
    }
}
