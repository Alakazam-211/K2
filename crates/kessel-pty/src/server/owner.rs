//! The owner's lifecycle: one owner at a time, and a replaced owner's data
//! connections go with it.
//!
//! Each owner the host welcomes starts a new **epoch**. A data connection
//! remembers the epoch it authenticated in; when a new owner arrives, every
//! data connection of an older epoch is closed at once (its reader sees
//! EOF), an attach from one is refused (`stale_owner`) and nothing it sends
//! reaches a PTY. So a controller that was replaced (by `takeover`, or
//! after its owner connection was lost) can neither read a session's
//! output nor type into it, even while its old sockets stay open.
//!
//! A controller therefore connects its owner first and opens its data
//! connections after the welcome, and opens them again whenever it
//! reconnects as the owner.

use super::*;

impl Server {
    /// Start a new owner epoch and close every data connection of an
    /// older one.
    pub(super) fn new_owner_epoch(&mut self) {
        self.owner_epoch += 1;
        let epoch = self.owner_epoch;
        let mut revoked = 0usize;
        let mut detached: Vec<(u64, String)> = Vec::new();
        for (id, c) in self.conns.iter_mut() {
            let (sid, e) = match &c.kind {
                Kind::Data { sid, epoch } => (sid.clone(), *epoch),
                _ => continue,
            };
            if e >= epoch || c.closing {
                continue;
            }
            if let Some(sid) = sid {
                detached.push((*id, sid));
            }
            c.closing = true;
            c.wbuf.clear();
            c.kind = Kind::Data { sid: None, epoch: e };
            revoked += 1;
        }
        for (id, sid) in detached {
            if let Some(s) = self.sessions.get_mut(&sid) {
                if s.stream == Some(id) {
                    s.stream = None;
                }
            }
        }
        if revoked > 0 {
            self.log.line(&format!("new owner: closed {revoked} data connection(s) of the previous one"));
        }
    }
}
