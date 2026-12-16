# Changelog

## 0.1.0 (not yet published)

The first release as its own crate. The host itself (version 0.3.0,
protocol 1, upgrade state format 1) is K5's PTY host (`k2-ptyd`), moved
here; its wire format is unchanged, with new refusal codes added.

- A typed client, `kessel_pty::host`: connect or launch, spawn, list,
  attach with gap, backlog, live and exit events, input, resize, signal,
  kill and acknowledge, with typed errors. Session keys are bound to the
  host's boot and the child's pid; future offsets are refused.
- `kessel-ptyd` takes its configuration as flags: `--home`,
  `--orphan-secs` and the budgets. `--version`, `--help` and `--selftest`
  need no environment.
- Budgets, each with its own refusal: sessions (`too_many_sessions`), a
  `list` that always fits in one frame (`list_full`), named held fds
  (`too_many_held`), connections, a handshake timeout, input queued per
  PTY (backpressure instead of an unbounded queue) and all rings together.
  A self-upgrade keeps them.
- Owner epochs: when a new owner connects, the data streams of the previous
  one are closed and their input is refused. `welcome` reports the owner's
  epoch and `attach` may name it (both optional fields): an attach for an
  older epoch is refused (`stale_owner`). An evicted owner's requests are
  never served.
- One input budget for every path into a PTY; an `upgrade` is refused while
  input is still pending (`busy`) or the state couldn't be read back.
  Terminals held past an acknowledged exit count as sessions; `pty:` names
  are reserved (`reserved_name`). `ping` reports `input_queued`.
- The typed client's `Input::try_send` writes without waiting and without
  touching the stream's reader; `Host::stats` and `Host::upgrade`.
- `Names` keeps every product-specific name in one value, so a program can
  ship the host under its own name.
