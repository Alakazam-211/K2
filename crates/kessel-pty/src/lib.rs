//! A small per-user PTY host: it owns terminal sessions in its own process,
//! so they survive restarts, updates and crashes of the program that drives
//! them.
//!
//! The host is a long-lived, single-threaded Unix process. One **owner**
//! client (the program that drives the sessions, such as a terminal server)
//! connects over a private Unix socket, authenticated both ways: the server
//! checks the peer uid and an HMAC challenge over a 0600 key file; the
//! client checks the socket directory and the server's uid. The owner asks
//! the host to spawn programs on fresh PTYs; the host reaps them, always
//! reads every master into a per-session ring with monotonic byte offsets,
//! and streams output to **data** connections from any offset. When the
//! owner goes away, the sessions keep running; a new owner takes over,
//! lists them and re-attaches where it left off. The host can also hold
//! listening sockets and other fds by name across an owner restart, and can
//! replace its own binary in place (`upgrade`) without dropping a session.
//!
//! The crate is both the host binary (`kessel-ptyd`) and a library:
//!
//! - [`names`]: what the host and its clients are called (the program,
//!   its environment variables, the short socket prefix). [`Names::KESSEL`]
//!   for `kessel-ptyd`; a program that ships its own host binary passes its
//!   own [`Names`];
//! - [`proto`]: the wire protocol (length-prefixed JSON frames, `Request` /
//!   `Reply`);
//! - [`auth`]: the key file and the HMAC challenge;
//! - [`paths`]: the socket, key, lock and log layout under a state home;
//! - [`ring`]: the per-session output ring;
//! - [`client`]: a small blocking client (handshake, requests, fd passing,
//!   data-stream attach);
//! - [`cli`]: the host binary's entry point, for a program that ships the
//!   host under its own name;
//! - [`launch`], [`server`], [`spawn`], [`sys`], [`fsutil`]: the server side
//!   (Unix only).
//!
//! The dependency surface is deliberately tiny: no async runtime, no
//! terminal emulator, no network or TLS crates. Windows is not supported
//! yet.
//!
//! `examples/restart.rs` is the runnable proof: controller A spawns a
//! counter and is killed, controller B (a new process) finds the same child
//! and resumes at A's offset; a ring overrun is reported as an exact gap and
//! a lost host as a lost session.

pub mod auth;
pub mod names;
pub mod paths;
pub mod proto;
pub mod ring;

pub use names::Names;

#[cfg(unix)]
pub mod cli;
#[cfg(unix)]
pub mod client;
#[cfg(unix)]
pub mod fsutil;
#[cfg(unix)]
pub mod launch;
/// The restart proof behind `examples/restart.rs` and the restart tests.
/// Not supported API.
#[cfg(unix)]
#[doc(hidden)]
pub mod proof;
#[cfg(unix)]
pub mod server;
#[cfg(unix)]
pub mod spawn;
#[cfg(unix)]
pub mod sys;
