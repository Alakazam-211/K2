kessel-pty is a small per-user PTY host: it runs terminal programs in its own long-lived process, so they keep running when the program that drives them restarts, updates or crashes.

# kessel-pty

> Part of the Kessel family of open-source terminal crates by Alakazam Labs.
> Not published yet (`publish = false`).

The crate is a library (protocol, client, server) and the host binary,
`kessel-ptyd`. Below, *ptyd* means the running host.

## What it does

- **Owns the PTYs.** The *owner* (see [Terms](#terms)) asks ptyd to spawn
  programs on fresh PTYs. ptyd is never the owner's child (double fork +
  `setsid`), so restarting or unloading the owner's service doesn't take the
  programs with it.
- **Never loses output.** ptyd always reads every PTY master into a
  per-session ring with monotonic byte offsets. A program never blocks on
  output while nobody is attached, and a client can re-attach from any offset
  still in the ring.
- **Hands sessions over.** A new owner connects, takes over, lists the running
  and exited sessions and re-attaches where the old one left off. Listening
  sockets and other fds can be held by name across *the gap*.
- **Upgrades in place.** `upgrade` checks a new binary (sha256, `--selftest`),
  then `exec`s it with the full state handed over: same pid, same sessions,
  same socket.
- **Stays small.** It's one thread and one `poll(2)` loop. It depends on
  `libc`, `serde`, `serde_json`, `hmac`, `sha2` and `getrandom` only: no async
  runtime, no terminal emulator, no network or TLS crates.

## How the crates fit

Three crates make a terminal that runs on a server and that any number of
viewers can watch and type into over a websocket:

1. **kessel-pty** keeps the programs alive: it
   owns their PTYs in its own process and keeps their output in a ring.
2. Their output feeds an [`alacritty_terminal`](https://crates.io/crates/alacritty_terminal)
   `Term`, which runs the terminal emulation.
3. **kessel-grid** (not yet published) turns that `Term` into snapshots and
   deltas.
4. **kessel-wire** (not yet published) encodes the snapshots and deltas as
   compact binary websocket messages.

Each crate works on its own. kessel-crdt and kessel-sync are unrelated
sibling crates in the Kessel family; nothing here depends on them.

Used in [K5](https://k5.dev) for its terminal and agent sessions, as a
binary of its own under its own names (see [Names](#names)).

## Restart proof

[`examples/restart.rs`](examples/restart.rs) shows the one thing ptyd is for.
Controller A launches a private ptyd, spawns a counter on a PTY and records
the counter's random nonce (the counter makes it), its PID and the next
output offset it hasn't read. A is then killed, its connections still open.
Controller B, a new process, connects to the same
ptyd, lists the sessions, finds the same child (same nonce, same PID),
attaches at A's offset and checks every byte against the counter's
deterministic output. B then types `stop` once and reads the counter's last
line (its nonce and PID again) and exit code. The proof's code is
`kessel_pty::proof` (`src/proof.rs`, not supported API).

```text
cargo build -p kessel-pty --bins
cargo run -p kessel-pty --example restart
```

It runs four scenarios in a fresh private temp directory and removes it at
the end:

| Scenario | What happens while no controller is attached | What B reports |
|---|---|---|
| `restart` | The counter keeps printing into the ring. | The same child; resumed exactly at A's offset, nothing repeated or missing. |
| `gap` | The counter overruns the smallest ring (256 KiB). | The same child; the exact number of bytes lost, then every byte after the gap. |
| `upgrade` | B asks ptyd to replace its own binary in place (`upgrade`). | The same host (boot id) and the same child; resumed exactly at A's offset. The host's log shows the new image resumed. |
| `host-lost` | ptyd itself is killed, and the counter with it. | The session is lost. B starts nothing in its place. |

`tests/restart.rs` runs the same code, plus a fifth scenario in which the
orphan timeout ends the session (it needs a debug build).

The owner side in short:

```rust,ignore
use std::io::Read;
use kessel_pty::{client::Client, launch, paths::Paths, proto::{Reply, Request}, Names};

// Controller A: launch (double-forks the server out of this process and
// returns once it listens), connect as the owner, spawn.
let names = Names::KESSEL;
launch::spawn_detached(&names, &ptyd_exe, &home, &[])?;
let paths = Paths::from_home(&home, &names);
let mut owner = Client::connect_owner(&paths, "controller-a", true)?;
owner.request(Request::Spawn {
    sid: "counter".into(),
    argv: vec![counter_exe],
    env: vec![("PATH".into(), "/usr/bin:/bin".into())], // exactly this, nothing inherited
    cwd: None, cols: 80, rows: 24, ring_bytes: None,
    meta: serde_json::json!({ "nonce": nonce }), hold_pty: false,
})?;
let mut stream = owner.attach("counter", 0)?;
// ... read, and remember `next`, the first offset not consumed ...

// Controller B, in a new process after A is gone:
let mut owner = Client::connect_owner(&paths, "controller-b", true)?;
let Reply::Sessions { sessions } = owner.request(Request::List)? else { unreachable!() };
// ... find "counter": same pid, same meta nonce ...
let mut stream = owner.attach("counter", next)?;
let lost = stream.start - next; // 0 unless the ring wrapped past `next`
stream.read(&mut buf)?;         // the bytes from `stream.start` on
```

## Terms

- **Owner.** The single control client: the program that drives the
  sessions (for example a terminal server). It connects with the `owner`
  role, spawns, resizes, signals and kills sessions, and receives events
  (`exited`; `overrun` when an attached stream fell so far behind that the
  ring overwrote bytes it hadn't sent; `orphan_warning`). Only one owner is connected at a
  time: a new owner that connects with `takeover` evicts the old one (which
  gets `evicted`); without `takeover` it's refused as `busy`. Every other
  connection is a **data** connection: one byte stream for one session,
  opened with `attach { sid, from }`.
- **The gap.** The time between one owner going away (it restarts, updates or
  crashes) and the next one taking over. During the gap the sessions keep
  running, their output keeps going into the rings (once a ring is full its
  oldest bytes drop; `list` reports each ring's start and end offsets, and
  `attached` says where a stream really starts), exits are recorded, and fds
  held by name stay open. If the gap outlasts the
  *orphan timeout* (default 900 s, minimum 120 s) while sessions are still
  running, ptyd ends them and exits. An owner that connects after half the
  timeout gets an `orphan_warning` with the seconds left. With no sessions
  and no owner, ptyd exits after 60 s idle.
- **`--state-format N`.** The format of the state that `upgrade` hands from
  the running ptyd to the new binary (sessions, rings, held fds, key). Before
  it `exec`s, the running ptyd runs `<new binary> --selftest --state-format N`
  with its own format number. A build that can read format N prints
  `ok <version> N` and exits 0; otherwise it prints why on stderr and exits 1,
  and the upgrade is refused with nothing changed. This build reads format 1.

## Usage

```text
kessel-ptyd --launch                      start detached; return once the server listens
kessel-ptyd --serve                       run in the foreground (tests, debugging)
kessel-ptyd --version                     print `kessel-ptyd <version> proto <n>`
kessel-ptyd --selftest --state-format N   can this build take over a running ptyd's state?
kessel-ptyd --help
```

The state home (socket, key, lock, log) comes from `KESSEL_PTY_HOME`, and
the orphan timeout from `KESSEL_PTY_ORPHAN_SECS`. `--version`, `--help` and
`--selftest` need no environment.

### Exit codes

| Code | Meaning |
|---|---|
| 0 | `--launch`: a new server is listening. `--serve`: the server stopped cleanly (shutdown request, idle exit, orphan timeout, `SIGTERM`/`SIGINT`). `--version`, `--help`, and `--selftest` when this build can read the state format. |
| 1 | Failure: the server couldn't start (see `<home>/logs/ptyd.log`), `KESSEL_PTY_HOME` is missing or not absolute, or `--selftest` can't read that state format (or `--state-format N` is missing). Also every mode on Windows. |
| 2 | Usage error: an unknown mode or bad arguments. The home is checked first, so without it a bad mode exits 1. |
| 3 | `--launch` / `--serve`: another ptyd already owns this state home. An owner can treat 3 like 0: a server is listening. |

### Names

Everything product-specific about a host is in one value,
[`Names`](src/names.rs): the program name (log lines, messages,
`--version`, the `argv[0]` of a self-upgrade), the client name in `hello`,
the home variable, the prefix of the other variables (`<prefix>ORPHAN_SECS`
and the debug-build test knobs), the short socket directory prefix and the
self-upgrade state tag. `kessel-ptyd` uses `Names::KESSEL`. A program that
ships the host as its own binary calls `kessel_pty::cli::main(&its_names)`
from that binary's `main`, and passes the same names to `Paths`,
`launch::spawn_detached` and `Conn::handshake`; there is no default to
fall back on. Hosts already running under a set of names keep working
with new code as long as the names stay the same.

The library half has the wire protocol (`proto`), the authentication
(`auth`), the path layout (`paths`), the ring (`ring`) and a small blocking
client (`client`) for owners written in Rust.

## Security model

ptyd serves one user. Its control socket lives in a private (0700) directory.
The server checks the peer's uid and an HMAC-SHA256 challenge over a 0600 key
file that a fresh instance mints each time. The client checks the socket
directory's owner and mode and the server's uid. ptyd runs non-dumpable on
Linux, launches with an allowlisted environment, closes every other fd in
spawned children and resets their signal state. It never logs PTY bytes or
environment values.

## Platforms

macOS and Linux. Windows isn't supported yet.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.
