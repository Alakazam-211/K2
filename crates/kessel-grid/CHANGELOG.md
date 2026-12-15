# Changelog

## 0.1.0 (unreleased)

The first release.

- `grid_snapshot`: `TermGridSnapshot` and `TermGridDelta` built from an
  `alacritty_terminal` `Term` (rows as style runs with soft-wrap and
  column-span hints, scrollback, cursor, mouse and alternate-screen modes),
  with `build_emit` and `drain_damage` to turn the Term's damage into the
  next frame.
- `grid_types`: the compact line model (`GridUpdate`, `CompactLine`,
  `StyleSpan`).
- Every type serializes as camelCase JSON.
