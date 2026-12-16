# Changelog

## 0.1.0 (unreleased)

The first release.

- The k1 wire format, version 1: `encode_snapshot`, `encode_delta` and
  `decode_frame` for kessel-grid's `TermGridSnapshot` and `TermGridDelta`.
  The layout is in the `k1` module docs.
- `decode_frame` refuses another magic byte, version or kind, a truncated
  frame, invalid UTF-8 and bytes after the end of the frame with a
  `WireDecodeError` (which implements `std::error::Error`).
- Shared test vectors for decoders in other languages in the source tree
  (`tests/vectors/k1.json`; not in the package).
