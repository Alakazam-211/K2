# kessel-pty

kessel-pty is a small per-user PTY host: it runs terminal programs in its own
long-lived process, so they keep running when the program that drives them
restarts, updates or crashes. A new controller finds the same child and
resumes its output at the exact byte where the old one stopped.

> Part of the Kessel family of open-source terminal crates by Alakazam Labs.
> Not published yet (`publish = false`).

The crate is a library (a typed client, the protocol, the server) and the
host binary, `kessel-ptyd`. Below, *the host* means a running `kessel-ptyd`.

## Restart proof

[`examples/restart.rs`](examples/restart.rs) shows the one thing the host is
for. Controller A launches a private host, spawns a counter on a PTY and
records the counter's random nonce (the counter makes it), its PID and the
next output offset it hasn't read. A is then killed, its connections still
open. Controller B, a new process, connects to the same host, lists the
sessions, finds the same child (same nonce, same PID), attaches at A's offset
and checks every byte against the counter's deterministic output. B then
types `stop` once and reads the counter's last line (its nonce and PID again)
and exit code.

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
| `upgrade` | B asks the host to replace its own binary in place (`upgrade`). | The same host (boot id) and the same child; resumed exactly at A's offset. The host's log shows the new image resumed. |
| `host-lost` | The host itself is killed, and the counter with it. | The session is lost. B starts nothing in its place. |

`tests/restart.rs` runs the same code, plus a fifth scenario in which the
orphan timeout ends the session (it needs a debug build).

## What survives, and what doesn't

There are three separate promises: the **child** keeps running, its
**output** is kept (up to its ring), and a **controller** can tell exactly
what it missed. Each failure says which ones still hold.

| What happens | The child | Its output | What a controller sees |
|---|---|---|---|
| The controller crashes, is killed, restarts or is upgraded | Keeps running | Kept in the ring | A new controller lists it and attaches at its own next offset |
| Output overruns the ring while nobody reads | Keeps running | The oldest bytes are dropped | An exact `Gap { wanted, first }` before the kept bytes |
| An attached stream falls behind the ring | Keeps running | The oldest bytes are dropped | `Overrun` (owner event), the stream ends `Detached`; attach again |
| The host replaces its binary in place (`upgrade`) | Keeps running, same pid | Kept | Streams end `Detached`; reconnect (same boot id) and attach at the next offset |
| A failed `upgrade` (bad file, selftest or exec) | Keeps running | Kept | The old image keeps serving, same boot id and sessions |
| An `upgrade` while a child isn't reading input it was sent | Keeps running | Kept | Refused (`upgrade_failed: busy`) until the input is taken, rather than lost in the exec |
| A newer owner takes over | Keeps running | Kept | The old controller: `Evicted`; its streams close and its input is refused |
| Nobody returns within the orphan timeout (default 900 s) | Ended (`SIGHUP`, then `SIGKILL`) | Lost | `Unavailable`; old keys give `LostContinuity` |
| The host is killed or crashes | Ends when its PTY closes (unless it ignores `SIGHUP`) | Lost | `Unavailable`; a new host has a new boot id |
| A service manager kills the whole process group or cgroup | Ends (see [Platforms](#platforms)) | Lost | As above |
| Power loss or a reboot | Ends | Lost | As above |

Not promised: a persistent transcript (the ring is in memory), or answers to
a program's terminal queries while no controller is attached (the host
doesn't emulate a terminal: a program waiting for a reply waits until a
controller answers).

## The typed client

[`kessel_pty::host`](src/host.rs) is what a controller uses. Every call
blocks; nothing needs an async runtime. Its module docs have this as a
compiled example, and [`examples/typed.rs`](examples/typed.rs) runs it
end to end.

```rust,ignore
use kessel_pty::host::{Event, Host, HostConfig, SessionId, SpawnSpec};

let config = HostConfig::new(kessel_pty::Names::KESSEL, "/usr/local/bin/kessel-ptyd", "/var/lib/my-app/pty");
let host = Host::connect_or_launch(&config)?;     // never a second host for one home
let key = host.spawn(&SessionId::random()?, &spec)?; // the child gets exactly spec.env
let mut stream = host.attach(&key, 0)?;
while let Some(event) = stream.next_event()? {
    match event {
        Event::Gap { wanted, first } => screen.invalidate(wanted, first),
        Event::Output { offset, phase, bytes } => screen.feed(offset, phase, &bytes),
        Event::Live { next } => screen.caught_up(next),
        Event::Exited { status, end } => { screen.finish(status, end); host.ack_exit(&key)?; }
        Event::Detached { next } => stream = host.attach(&key, next)?, // the child still runs
    }
}
```

- **Keys.** A `SessionKey` is the session id, the child's pid and the host's
  boot id. Persist it (`to_string()` / `parse()`); a key from another boot,
  or for another child under the same id, is refused as `LostContinuity`,
  never sent to the wrong program.
- **Offsets.** An attach past the session's end is refused
  (`FutureOffset`). The stream reports one `Gap` when bytes are gone,
  backlog output split exactly at the attach-time end, one `Live`, then
  live output.
- **Exit and loss are different.** `Exited` comes only after the last byte;
  `Detached` means the transport ended while the child may run.
- **No blind retries.** A request that was sent but not answered is
  `UnknownOutcome`. After a spawn's, call `Host::find(&id)` before anything
  else; input is never repeated by the client.
- **Input pressure is visible.** `Input::send` waits while the session's
  input is full; `Input::try_send` returns how much was taken (0 when
  full) and never changes the stream's reader. `Host::stats()` reports the
  input the host holds.
- **Errors are typed:** `Busy`, `Evicted`, `Unavailable`, `Unauthorized`,
  `Incompatible`, `LostContinuity`, `Refused { code }`,
  `LimitReached { code }`, `FutureOffset`, `UnknownOutcome`, `Config`.

### Recipes

- **You already have a terminal emulator.** Feed `Output` bytes to its
  parser in order. On a `Gap`, reset the parser and the screen (the missing
  bytes can't be recovered; mark the view incomplete until the program
  repaints). Keep the next offset with any checkpoint you save, and attach
  there after a restart.
- **An IDE or a remote viewer.** Keep the controller (the owner) in one
  long-lived process and let viewers talk to it, never to the host: a
  viewer never gets the key or a raw stream. Check every viewer's right to
  type, resize or signal on each request.
- **Shipping the host under your own name.** Your binary's `main` is
  `std::process::exit(kessel_pty::cli::main(&YOUR_NAMES))`, and your
  controller passes the same [`Names`](src/names.rs) in its `HostConfig`.
  Hosts already running under a set of names keep working with new code as
  long as the names stay the same.

## The owner and its streams

One **owner** (the controller) is connected at a time. A second one is
refused (`busy`) unless it asks to take over, which evicts the first. Each
owner the host welcomes starts a new *epoch*: every data stream opened under
an earlier one is closed at once, refused if it tries to attach, and nothing
it writes reaches a PTY. So a controller that was replaced can neither read
nor type into a session, even with its sockets still open. A controller
connects its owner first and opens its streams after, naming its epoch
(from its `welcome`) in each `attach`: an attach for an older epoch is
refused (`stale_owner`), so a replaced controller can't open a new stream
over the new owner's either. A replaced owner's own requests are never
served, even one that arrived together with the takeover.

While no owner is connected the sessions keep running and their output goes
into their rings. If that lasts past the *orphan timeout* (default 900 s,
minimum 120 s) while a child runs, the host ends the sessions. An owner that
connects after half of it gets an `orphan_warning`. With no session and no
owner, the host exits after 60 s.

The host trusts its own user. A process with the same uid that can read the
key can act as the owner: run mutually untrusted workloads as different
users or in a sandbox.

## Budgets

Each budget is a refusal with its own code, never a silent drop or a closed
owner connection ([`server::Limits`](src/server/limits.rs)):

| Budget | Default | Flag | When full |
|---|---|---|---|
| Sessions, running or exited and not acknowledged, and terminals still held after an acknowledged exit | 1024 | `--max-sessions` | `spawn` → `too_many_sessions` |
| The whole `list` reply in one frame | 960 KiB | (fixed) | `spawn` / `update_meta` → `list_full` |
| Connections | 1088 | `--max-conns` | accepted and closed at once |
| Unanswered handshake or unattached stream | 10 s | `--hello-timeout-ms` | closed |
| Input queued for one PTY, on every path (a stream's writes, bytes behind its `attach`, a stream that hung up) | 1 MiB (at most 16 MiB, what an upgrade carries) | `--max-input-bytes` | the stream isn't read until the child reads (backpressure) |
| Output in all rings | 512 MiB | `--ring-total-bytes` | the largest ring drops its oldest bytes |
| One ring | 4 MiB (256 KiB to 64 MiB per spawn) | `ring_bytes` | its oldest bytes drop |
| Named held fds (`pty:` names are the host's own: `reserved_name`) | 1088 | `--max-held` | `too_many_held` |
| A frame, and a session's meta | 1 MiB, 64 KiB | (fixed) | the connection closes; `meta_too_large` |

A self-upgrade keeps the running host's budgets.

## Usage

```text
kessel-ptyd --launch [OPTIONS]            start detached; return once the server listens
kessel-ptyd --serve [OPTIONS]             run in the foreground (tests, debugging)
kessel-ptyd --version                     print `kessel-ptyd <version> proto <n>`
kessel-ptyd --selftest --state-format N   can this build take over a running host's state?
kessel-ptyd --help

options: --home DIR --orphan-secs N --max-sessions N --max-conns N
         --max-input-bytes N --ring-total-bytes N --max-held N --hello-timeout-ms N
```

The state home (socket, key, lock, log) is `--home` or `KESSEL_PTY_HOME`; the
orphan timeout `--orphan-secs` or `KESSEL_PTY_ORPHAN_SECS`. The host keeps
both in its own environment, so an in-place upgrade keeps them. `--version`,
`--help` and `--selftest` need no environment at all.

The host is a separate executable: adding the library to a project supplies
no running host. Install it with `cargo install kessel-pty` (or build it
with your project and ship it beside your binary), and give your controller
its absolute path.

### Exit codes

| Code | Meaning |
|---|---|
| 0 | `--launch`: a server is listening. `--serve`: the server stopped cleanly (shutdown request, idle exit, orphan timeout, `SIGTERM`/`SIGINT`). `--version`, `--help`, and `--selftest` when this build can read the state format. |
| 1 | Failure: the server couldn't start (see `<home>/logs/ptyd.log`), no state home or a relative one, or `--selftest` can't read that state format. Also every mode on Windows. |
| 2 | Usage error: an unknown mode, an unknown option, or a budget of zero. |
| 3 | `--launch` / `--serve`: another host already owns this state home. An owner can treat 3 like 0: a server is listening. |

## Versions and compatibility

Four version lines, kept apart:

| What | Now | Changes when |
|---|---|---|
| The crate | 0.1.0 | Its API changes (semver; in 0.x a breaking change bumps the minor) |
| The host (`--version`, the challenge) | 0.3.0 | The host's behaviour changes; owners compare it (`holds_pty`) |
| The control protocol | 1 | The wire format changes; both sides negotiate a range and refuse what they don't speak |
| The upgrade state format | 1 | What `upgrade` hands the new image changes; `--selftest --state-format N` checks it first |

The protocol's message tags, fields and refusal codes are API: removing or
changing one is breaking, adding one isn't. A client never guesses: an
unknown protocol is refused (`proto`), a missing capability is
`Incompatible`.

## Platforms

| Platform | Status |
|---|---|
| Linux | Supported. The host double-forks and calls `setsid`, which leaves the caller's process group but **not** its cgroup: under systemd, a unit with `KillMode=control-group` (the default) kills the host with the service. Run the host in its own unit or scope, or set `KillMode=process`. The host runs non-dumpable. |
| macOS | Supported. `setsid` takes the host out of a launchd job's process-group kill (tested with launchd). Long state homes use a short socket under the temp dir. |
| Windows | Not supported. |

MSRV: Rust 1.77 (declared; checked with the release).

## Security

The host serves one user. Its control socket lives in a private (0700)
directory. The server checks the peer's uid and an HMAC-SHA256 challenge over
a 0600 key file that a fresh instance mints each time. The client checks the
socket directory's owner and mode and the server's uid. The host runs
non-dumpable on Linux, launches with an allowlisted environment, closes every
other fd in spawned children and resets their signal state. It never logs
PTY bytes, metadata or environment values.

Please report vulnerabilities privately, not in a public issue, through
GitHub's private vulnerability reporting: <https://github.com/Alakazam-211/K2/security>,
then "Report a vulnerability". The repository's SECURITY.md has the policy.

**Issues:** for a bug or a question,
[open an issue](https://github.com/Alakazam-211/K2/issues/new?labels=kessel-terminal&template=kessel-terminal.yml)
(the Kessel terminal crates' form, under the `kessel-terminal` label; say
it's about kessel-pty). A way for another user, or a replaced controller,
to read or type into a session, or to make the host crash or grow without
bound, is a security issue: report it privately as above, never in an
issue.

## How the crates fit

kessel-pty keeps programs alive and their output in order. A terminal
emulator turns that output into a screen, and the other Kessel crates
(not yet published) turn a screen into snapshots and deltas for viewers.
Each works on its own; kessel-pty depends on none of them. It depends on
`libc`, `serde`, `serde_json`, `hmac`, `sha2` and `getrandom` only.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.
