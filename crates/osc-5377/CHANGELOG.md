# Changelog

## 0.1.0 (unreleased)

The first release, following draft v1 of the OSC 5377 specification.

- MSRV: Rust 1.81. `no_std`, no dependencies, no `unsafe`.
- `Scanner`: finds OSC 5377 frames in terminal bytes fed in reads of any
  size, in a fixed 1,016-byte buffer. Reports each frame once, when it
  ends, as a `Message` or an `Error`; other escape sequences and OSCs pass
  by unstored. Liveness per read (`not_live`) and stream gaps
  (`Scanner::gap`).
- `parse_frame`, `parse_body`: one frame, validated whole.
- `Message`: every verb of draft v1 (`query`, `subscribe`, `unsubscribe`,
  `capabilities`, `subscribed`, `attached`, `presence`, `repaint`), with
  `encode`, `encoded` (inline, no allocation) and `to_vec` (`alloc`).
  `Message::validate` catches what the types allow but the protocol does
  not (zero counters, an active viewer with no viewers); the encoder,
  `NoticeQueue` and `ProgramState` refuse such messages.
- `parse_body` holds the 1,024-byte cap on its own, like `parse_frame` and
  the scanner. An unknown `reason` is ignored; an unknown `event` or `loss`
  rejects the frame.
- `Error` with stable codes, as the conformance vectors use them.
- `HostSession`: reader consent, subscription replacement and
  intersection, nonce echo, at most 4 replies a second. Over the limit a
  request adds nothing, but an `unsubscribe` (or whatever a request drops)
  still takes effect at once.
- `ProgramState`: reply matching by nonce, stale and unsubscribed notices
  dropped, presence and repaint kept apart, repaints coalesced; a
  `loss=gap` not yet taken survives a newer clean `attached`.
- `NoticeQueue` and `RateLimit`: one pending notice per kind (a pending
  gap is kept), `presence` at least 150 ms apart with the latest value
  winning, `repaint` at most once a second. `push_granted` tags a notice
  with the session's grant (`HostSession::grant_epoch`); `pop_permitted`
  writes only notices whose grant is still the one in force. `next_ready`
  names no turn past the end of the clock. `RateLimit` refuses a clock that went
  back and holds at the end of the clock.
- `mux`: per-pane counters and combining outer clients' viewers.
