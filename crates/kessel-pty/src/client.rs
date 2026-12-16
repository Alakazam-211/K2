//! A small blocking client: connect, handshake, request/response with event
//! buffering, SCM_RIGHTS, and data-stream attach. Used by the owner
//! process and by the tests.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use crate::auth::{self, KEY_LEN};
use crate::paths::Paths;
use crate::proto::{self, Frame, FrameDecoder, Reply, Request, Role, PROTO_MAX};
use crate::sys;

/// What the handshake learned.
#[derive(Debug, Clone)]
pub struct Hello {
    /// The host's version (its challenge).
    pub ptyd_version: String,
    /// The protocol agreed for this connection.
    pub proto: u32,
    /// The host's boot id: kept across its in-place upgrades.
    pub boot_id: String,
    /// Sessions the host had when it welcomed this connection.
    pub sessions: usize,
    /// The protocol range the running ptyd speaks (its challenge), for the
    /// owner's self-upgrade decision.
    pub proto_min: u32,
    /// The highest protocol the host speaks.
    pub proto_max: u32,
    /// For an owner: its epoch, from a host that reports one (data streams
    /// pass it in `attach`).
    pub epoch: Option<u64>,
}

#[derive(Debug)]
/// Why connecting or the handshake failed.
pub enum ConnectError {
    /// The socket, the key file or the connection failed.
    Io(io::Error),
    /// The host refused: `bad_mac|proto|busy|uid`.
    Refused {
        /// The refusal code.
        code: String,
        /// Free text.
        detail: String,
    },
    /// The host answered something this client doesn't understand.
    Protocol(String),
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectError::Io(e) => write!(f, "io: {e}"),
            ConnectError::Refused { code, detail } => write!(f, "refused: {code} {detail}"),
            ConnectError::Protocol(s) => write!(f, "protocol: {s}"),
        }
    }
}

impl std::error::Error for ConnectError {}

impl From<io::Error> for ConnectError {
    fn from(e: io::Error) -> Self {
        ConnectError::Io(e)
    }
}

/// Raw framed connection with fd-aware reads.
pub struct Conn {
    /// The socket.
    pub stream: UnixStream,
    dec: FrameDecoder,
    fds: VecDeque<OwnedFd>,
}

/// The client authenticates the SERVER too. Before
/// connecting, the socket's directory must be a real directory (not a
/// symlink) owned by us with no group/other access — ptyd creates it 0700,
/// including the short `$TMPDIR/<prefix><hash>/` fallback, which another local
/// user could otherwise pre-create. After connecting, the peer must run as
/// our uid (`SO_PEERCRED` / `getpeereid`), mirroring the server's peer
/// check. Either failure is `PermissionDenied`: an owner should treat it as
/// "ptyd unavailable" (and, for example, fall back to hosting its
/// sessions in-process).
///
/// No server key proof in `welcome`: it could only be optional (an older
/// ptyd an owner must still adopt can't send it), and an optional proof
/// stops nobody. Same-uid processes can read the key anyway.
pub fn check_socket_dir(sock: &Path) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let denied = |why: String| io::Error::new(io::ErrorKind::PermissionDenied, why);
    let dir = sock.parent().ok_or_else(|| denied(format!("{} has no parent dir", sock.display())))?;
    let md = std::fs::symlink_metadata(dir)?;
    if md.file_type().is_symlink() || !md.is_dir() {
        return Err(denied(format!("ptyd socket dir {} is not a real directory", dir.display())));
    }
    if md.uid() != sys::euid() {
        return Err(denied(format!("ptyd socket dir {} belongs to uid {}, not us", dir.display(), md.uid())));
    }
    if md.mode() & 0o077 != 0 {
        return Err(denied(format!("ptyd socket dir {} is mode {:o}, not private", dir.display(), md.mode() & 0o777)));
    }
    Ok(())
}

impl Conn {
    /// Connect to the host on `sock`, checking the socket's directory and
    /// the server's uid first ([`check_socket_dir`]).
    pub fn connect(sock: &Path) -> io::Result<Conn> {
        Self::connect_expecting(sock, sys::euid())
    }

    /// [`Conn::connect`] expecting the server to run as `uid` (tests).
    pub fn connect_expecting(sock: &Path, uid: u32) -> io::Result<Conn> {
        check_socket_dir(sock)?;
        let stream = UnixStream::connect(sock)?;
        let peer = sys::peer_uid(stream.as_raw_fd())?;
        if peer != uid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("the process on {} runs as uid {peer}, not {uid}: not our PTY host", sock.display()),
            ));
        }
        Ok(Conn { stream, dec: FrameDecoder::default(), fds: VecDeque::new() })
    }

    /// Read and write timeout (`None`: block).
    pub fn set_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        self.stream.set_read_timeout(t)?;
        self.stream.set_write_timeout(t)
    }

    /// Send one frame.
    pub fn send<T: serde::Serialize>(&mut self, v: &T) -> io::Result<()> {
        proto::write_frame(&mut self.stream, v)
    }

    /// Send one frame with `fd` attached (SCM_RIGHTS).
    pub fn send_with_fd<T: serde::Serialize>(&mut self, v: &T, fd: &impl AsRawFd) -> io::Result<()> {
        let bytes = proto::encode(v)?;
        let n = sys::send_with_fd(self.stream.as_raw_fd(), &bytes, Some(fd.as_raw_fd()))?;
        self.stream.write_all(&bytes[n..])
    }

    /// Next frame, blocking.
    pub fn recv(&mut self) -> io::Result<Frame<Reply>> {
        let mut buf = [0u8; 64 * 1024];
        loop {
            match self.dec.next_frame() {
                Ok(Some(f)) => return serde_json::from_slice(&f).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
                Ok(None) => {}
                Err(_) => return Err(io::Error::new(io::ErrorKind::InvalidData, "frame_too_large")),
            }
            let (n, fds) = sys::recv_with_fds(self.stream.as_raw_fd(), &mut buf)?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "ptyd closed the connection"));
            }
            self.fds.extend(fds);
            self.dec.push(&buf[..n]);
        }
    }

    /// The oldest fd received and not taken yet.
    pub fn take_fd(&mut self) -> Option<OwnedFd> {
        self.fds.pop_front()
    }

    /// Bytes the decoder read past the last frame (raw stream data).
    pub fn take_rest(&mut self) -> Vec<u8> {
        self.dec.take_rest()
    }

    /// Run the handshake on a fresh connection. `client` is the
    /// informational client name (usually [`crate::Names::client`]);
    /// `client_version` is bound into the MAC.
    pub fn handshake(&mut self, client: &str, key: &[u8; KEY_LEN], client_version: &str, role: Role, takeover: bool) -> Result<Hello, ConnectError> {
        let ch = self.recv()?;
        let Reply::Challenge { nonce, ptyd_version, proto_min, proto_max, boot_id } = ch.body else {
            return Err(ConnectError::Protocol(format!("expected challenge, got {:?}", ch.body)));
        };
        let nonce = auth::unhex(&nonce).ok_or_else(|| ConnectError::Protocol("bad nonce".into()))?;
        let proto = PROTO_MAX.min(proto_max);
        if proto < proto_min {
            return Err(ConnectError::Refused { code: "proto".into(), detail: format!("ptyd {proto_min}..{proto_max}") });
        }
        self.send(&Frame::new(
            None,
            Request::Hello { proto, client: client.into(), client_version: client_version.into(), mac: auth::mac(key, &nonce, client_version), takeover, role },
        ))?;
        match self.recv()?.body {
            Reply::Welcome { proto, sessions, epoch } => Ok(Hello { ptyd_version, proto, boot_id, sessions, proto_min, proto_max, epoch }),
            Reply::Refused { code, detail } => Err(ConnectError::Refused { code, detail }),
            other => Err(ConnectError::Protocol(format!("expected welcome, got {other:?}"))),
        }
    }
}

/// Owner client: request/response multiplexing; events are queued.
pub struct Client {
    /// The owner connection.
    pub conn: Conn,
    /// What its handshake learned.
    pub hello: Hello,
    next_id: u64,
    /// Events read while waiting for a response, oldest first.
    pub events: VecDeque<Reply>,
    paths: Paths,
    key: [u8; KEY_LEN],
    client_version: String,
    timeout: Duration,
}

/// Everything a data stream needs to attach for an owner, without the
/// owner connection itself (so a caller can attach without holding it).
#[derive(Clone)]
pub struct AttachTicket {
    paths: Paths,
    key: [u8; KEY_LEN],
    client_version: String,
    timeout: Duration,
    boot_id: String,
    epoch: Option<u64>,
}

impl std::fmt::Debug for AttachTicket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AttachTicket").field("boot_id", &self.boot_id).field("epoch", &self.epoch).finish_non_exhaustive()
    }
}

impl AttachTicket {
    /// Open a data stream for `sid` from offset `from`. The stream must
    /// come from the same host boot as the owner (else `boot_changed`),
    /// and is for the owner's epoch (a newer owner's host refuses it:
    /// `stale_owner`).
    pub fn attach(&self, sid: &str, from: u64) -> Result<DataStream, ConnectError> {
        let mut conn = Conn::connect(&self.paths.client_sock())?;
        conn.set_timeout(Some(self.timeout))?;
        let hello = conn.handshake(self.paths.names.client, &self.key, &self.client_version, Role::Data, false)?;
        if hello.boot_id != self.boot_id {
            return Err(ConnectError::Refused { code: "boot_changed".into(), detail: format!("owner boot {}, stream boot {}", self.boot_id, hello.boot_id) });
        }
        conn.send(&Frame::new(Some(1), Request::Attach { sid: sid.into(), from, owner_epoch: self.epoch }))?;
        match conn.recv()?.body {
            Reply::Attached { start, end } => {
                let pending = conn.take_rest();
                clear_timeout_after_attach(&conn)?;
                Ok(DataStream { stream: conn.stream, start, end, pending })
            }
            Reply::Error { code, detail } => Err(ConnectError::Refused { code, detail }),
            other => Err(ConnectError::Protocol(format!("expected attached, got {other:?}"))),
        }
    }
}

impl Client {
    /// Connect as the owner. The client name comes from `paths.names`.
    /// Answers wait up to 10 s ([`Client::connect_owner_within`]).
    pub fn connect_owner(paths: &Paths, client_version: &str, takeover: bool) -> Result<Client, ConnectError> {
        Client::connect_owner_within(paths, client_version, takeover, Duration::from_secs(10))
    }

    /// [`Client::connect_owner`] waiting up to `timeout` for the handshake
    /// and for each later answer (and a data stream's handshake).
    pub fn connect_owner_within(paths: &Paths, client_version: &str, takeover: bool, timeout: Duration) -> Result<Client, ConnectError> {
        let key = auth::read_key(&paths.key)?;
        let mut conn = Conn::connect(&paths.client_sock())?;
        conn.set_timeout(Some(timeout))?;
        let hello = conn.handshake(paths.names.client, &key, client_version, Role::Owner, takeover)?;
        Ok(Client { conn, hello, next_id: 1, events: VecDeque::new(), paths: paths.clone(), key, client_version: client_version.to_string(), timeout })
    }

    /// How long an answer may take.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// What a data stream for this owner needs (see [`AttachTicket`]).
    pub fn attach_ticket(&self) -> AttachTicket {
        AttachTicket {
            paths: self.paths.clone(),
            key: self.key,
            client_version: self.client_version.clone(),
            timeout: self.timeout,
            boot_id: self.hello.boot_id.clone(),
            epoch: self.hello.epoch,
        }
    }

    /// Send a request and wait for its response (events meanwhile are
    /// queued in [`Client::events`]).
    pub fn request(&mut self, body: Request) -> io::Result<Reply> {
        let id = self.next_id;
        self.next_id += 1;
        self.conn.send(&Frame::new(Some(id), body))?;
        self.wait(id)
    }

    /// Request carrying an fd (`hold_fd`).
    pub fn request_with_fd(&mut self, body: Request, fd: &impl AsRawFd) -> io::Result<Reply> {
        let id = self.next_id;
        self.next_id += 1;
        self.conn.send_with_fd(&Frame::new(Some(id), body), fd)?;
        self.wait(id)
    }

    fn wait(&mut self, id: u64) -> io::Result<Reply> {
        loop {
            let f = self.conn.recv()?;
            match f.id {
                Some(i) if i == id => return Ok(f.body),
                Some(_) => continue,
                None => self.events.push_back(f.body),
            }
        }
    }

    /// Block for the next event (or return a queued one).
    pub fn next_event(&mut self) -> io::Result<Reply> {
        if let Some(e) = self.events.pop_front() {
            return Ok(e);
        }
        loop {
            let f = self.conn.recv()?;
            if f.id.is_none() {
                return Ok(f.body);
            }
        }
    }

    /// The fd that rode on the last fd-carrying reply.
    pub fn take_fd(&mut self) -> Option<OwnedFd> {
        self.conn.take_fd()
    }

    /// Open a data stream for `sid` from offset `from` ([`AttachTicket::attach`]).
    pub fn attach(&self, sid: &str, from: u64) -> Result<DataStream, ConnectError> {
        self.attach_ticket().attach(sid, from)
    }
}

/// Drop the handshake timeout once a data stream is attached. For an
/// exited session ptyd sends the backlog and closes right away; macOS then
/// refuses `setsockopt` on the disconnected socket with EINVAL, while the
/// buffered bytes (and EOF) are still readable. That one case is fine.
pub fn clear_timeout_after_attach(conn: &Conn) -> io::Result<()> {
    match conn.set_timeout(None) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(libc::EINVAL) => Ok(()),
        Err(e) => Err(e),
    }
}

/// A raw byte stream for one session after `attached`.
pub struct DataStream {
    /// The socket: session output to read, input to write.
    pub stream: UnixStream,
    /// First offset this stream delivers.
    pub start: u64,
    /// Ring end at attach time (bytes below it are backlog / replay).
    pub end: u64,
    /// Stream bytes read together with the `attached` frame.
    pending: Vec<u8>,
}

impl Read for DataStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.pending.is_empty() {
            let n = buf.len().min(self.pending.len());
            buf[..n].copy_from_slice(&self.pending[..n]);
            self.pending.drain(..n);
            return Ok(n);
        }
        self.stream.read(buf)
    }
}

impl Write for DataStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

impl DataStream {
    /// Build from an attached connection (`pending` = bytes read past the
    /// `attached` frame).
    pub fn from_parts(stream: UnixStream, start: u64, end: u64, pending: Vec<u8>) -> DataStream {
        DataStream { stream, start, end, pending }
    }

    /// Split into a reader that first yields the pending bytes, and the raw socket.
    pub fn into_parts(self) -> (Vec<u8>, UnixStream) {
        (self.pending, self.stream)
    }
}
