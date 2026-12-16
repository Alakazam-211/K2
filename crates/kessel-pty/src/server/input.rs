//! Input from data connections: one admission rule for every path.
//!
//! A session's pending input (`Session::input`) never exceeds
//! [`Limits::max_input`]. Bytes reach it only through [`Server::take_input`]:
//! a connection's bytes go to its own small hold first (`Conn::held_input`,
//! at most one read or the tail behind an `attach` frame), and move on as
//! far as the session has room. A connection with held bytes, or whose
//! session is full, is not read; one that hung up while it can't be read is
//! left out of the poll set until there is room (no busy loop), so what it
//! sent before closing still arrives, in order.
//!
//! What is discarded, and when: the held bytes of a connection that is
//! replaced by a newer attach to the same session, revoked by a newer
//! owner, or closed by an overrun. Its sender is gone or superseded.
//!
//! An `upgrade` takes what each attached connection can still deliver
//! within the budget and refuses (`upgrade_failed: busy: input pending`)
//! while any connection still holds or has unread input, rather than lose
//! it in the exec.

use super::*;

/// Bytes of pending input the upgrade state reader accepts per session; no
/// budget may allow more (see [`Limits::validate`]).
pub const MAX_INPUT_LIMIT: usize = CTRL_WBUF_MAX;

impl Server {
    /// How many bytes a connection may read now: for an attached data
    /// connection, none while it holds bytes or its session is full.
    pub(super) fn read_room(&self, id: u64) -> usize {
        let Some(c) = self.conns.get(&id) else { return 0 };
        match &c.kind {
            Kind::Data { sid: Some(_), .. } if !c.held_input.is_empty() => 0,
            Kind::Data { sid: Some(sid), .. } => self.input_room(sid).min(READ_CHUNK),
            _ => READ_CHUNK,
        }
    }

    /// Bytes from an attached data connection: held, then moved into the
    /// session as far as it has room.
    pub(super) fn take_input(&mut self, conn: u64, bytes: &[u8]) {
        if let Some(c) = self.conns.get_mut(&conn) {
            c.held_input.extend(bytes);
        }
        self.pump_input(conn);
    }

    /// Move a connection's held bytes into its session, as far as it has
    /// room. A connection that may no longer write (not the session's
    /// stream, an older owner's, an ended session) loses them.
    pub(super) fn pump_input(&mut self, conn: u64) {
        let Some(c) = self.conns.get(&conn) else { return };
        if c.held_input.is_empty() {
            return;
        }
        let (sid, epoch) = match &c.kind {
            Kind::Data { sid: Some(sid), epoch } => (sid.clone(), *epoch),
            _ => {
                self.conns.get_mut(&conn).expect("checked").held_input.clear();
                return;
            }
        };
        let writable = epoch == self.owner_epoch
            && !c.closing
            && self.sessions.get(&sid).is_some_and(|s| s.stream == Some(conn) && s.running() && s.master.is_some());
        if !writable {
            self.conns.get_mut(&conn).expect("checked").held_input.clear();
            return;
        }
        let room = self.input_room(&sid);
        let c = self.conns.get_mut(&conn).expect("checked");
        let n = room.min(c.held_input.len());
        if n == 0 {
            return;
        }
        let moved: Vec<u8> = c.held_input.drain(..n).collect();
        if let Some(s) = self.sessions.get_mut(&sid) {
            s.input.extend(moved);
        }
        self.master_writable(&sid);
    }

    /// [`Server::pump_input`] for every connection holding bytes (after
    /// PTYs took input and made room).
    pub(super) fn pump_all_input(&mut self) {
        let holding: Vec<u64> = self.conns.iter().filter(|(_, c)| !c.held_input.is_empty()).map(|(id, _)| *id).collect();
        for id in holding {
            self.pump_input(id);
        }
    }

    /// Input bytes the host holds: queued for PTYs plus held by
    /// connections.
    pub(super) fn input_queued(&self) -> u64 {
        let queued: usize = self.sessions.values().map(|s| s.input.len()).sum();
        let held: usize = self.conns.values().map(|c| c.held_input.len()).sum();
        (queued + held) as u64
    }

    /// Before an upgrade: take what attached connections can deliver, and
    /// say whether any input would still be lost in the exec.
    pub(super) fn input_pending_for_upgrade(&mut self) -> bool {
        let data: Vec<u64> = self.conns.iter().filter(|(_, c)| matches!(c.kind, Kind::Data { sid: Some(_), .. })).map(|(i, _)| *i).collect();
        for id in &data {
            self.pump_input(*id);
            self.conn_readable(*id, false);
        }
        data.iter().any(|id| match self.conns.get(id) {
            Some(c) => !c.held_input.is_empty() || unread(c.sock.as_raw_fd()),
            None => false,
        })
    }
}

/// Whether a socket has bytes not read yet (without reading them).
fn unread(fd: RawFd) -> bool {
    let mut b = [0u8; 1];
    // SAFETY: a one-byte peek into a local buffer.
    let n = unsafe { libc::recv(fd, b.as_mut_ptr() as *mut libc::c_void, 1, libc::MSG_PEEK | libc::MSG_DONTWAIT) };
    n > 0
}
