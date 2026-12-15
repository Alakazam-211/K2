# k2-ptyd

K5's PTY host binary: [kessel-pty](../kessel-pty) under the names K5 has
always used for it. The host itself (protocol, auth, paths, ring, client,
server, self-upgrade) is in kessel-pty; this crate holds only what is K5's:

- `k2_ptyd::NAMES`: the binary name `k2-ptyd`, the `K2_HOME` and
  `K2_PTYD_*` environment variables, the `k2p-` short socket prefix, the
  `k2-daemon` client name and the self-upgrade state tag. Hosts already
  running on people's machines use these, so they never change.
- `k2_ptyd::launch::spawn_detached` / `launch_env` with those names filled in.
- The `k2-ptyd` binary with the brand mark.

Every other module (`proto`, `client`, `paths`, `auth`, `server`, ...) is
kessel-pty's, re-exported.

```text
k2-ptyd --launch | --serve | --version | --selftest --state-format N | --help
```

Tests: `tests/ptyd.rs` and `tests/fuzz_proto.rs` (the host under K5's
names, with the `k2-ptyd-test-agent` child), and `tests/restart_k5.rs`
(kessel-pty's restart proof against this binary).

Not published (`publish = false`).
