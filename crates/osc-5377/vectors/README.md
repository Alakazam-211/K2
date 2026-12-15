# OSC 5377 conformance vectors

Language-neutral test data for the Terminal Lifecycle and Presence
Protocol (`OSC 5377`), draft v1. Any parser, host or program can run them;
the osc-5377 crate runs them all in `tests/vectors.rs`, which is also the
reference runner for this format. Licence: MIT OR Apache-2.0, like the
specification.

| File | Kind | What it covers |
|---|---|---|
| `frames.json` | `scan` | One frame per case: the grammar, every verb's fields and values, direction (echo and reflection), terminators, duplicate keys, versions. |
| `stream.json` | `scan` | Frames in a byte stream: reads split anywhere (including inside `ESC \`), text and other sequences around frames, nested frames, aborts, truncated input, gaps, replayed (not live) output, and the 1,024-byte cap at its exact edges. |
| `host.json` | `host` | Negotiation on the host: reader consent, replacement and intersection, `features=none`, unsubscribe, consent loss, echo rejection, replay, the reply limit, withheld presence. |
| `program.json` | `program` | The program's side: replies matched by nonce, probe timeout, unsolicited and unsubscribed notices, stale counters, presence kept apart from repaint, coalesced repaints, quiet viewer changes. |
| `mux.json` | `mux` | A multiplexer's inner pane: combining the outer clients that show it. |
| `limits.json` | `limits` | The rate hooks: replies, presence spacing, repaint spacing, and a coalescing notice queue. |

## Conventions

- Each file is one JSON object: `format` (`"osc-5377-vectors/1"`), `kind`,
  `description`, `cases`. Each case has a unique `id` and a `description`.
  A runner should fail on keys it does not know, so a typo in a vector
  never passes silently.
- **Bytes.** A `text` string is bytes, one per character, and holds only
  U+0000 to U+007F (JSON writes ESC as `\u001b` and BEL as `\u0007`). Bytes
  above `0x7f` are given as `hex` (lower case, two digits a byte).
- **Integers** are decimal strings (`"18446744073709551615"`), so
  languages whose JSON numbers are doubles read them exactly.
- **Frames inside `host`, `program` and `limits` steps** are `text` strings.

## `scan` cases

```json
{
  "id": "split-in-terminator",
  "direction": "to_host",
  "input": [{"text": "\u001b]5377;query\u001b"}, {"text": "\\"}],
  "expect": [{"message": {"verb": "query"}}],
  "in_frame": false,
  "canonical": "\u001b]5377;query:v=1\u001b\\"
}
```

- `direction`: `to_host` means the frames were written by the program and
  are read by the host (the terminal's output); `to_program` means written
  by the host and read by the program (its input).
- `input`: the reads, in order. Each is `{"text": …}` or `{"hex": …}`,
  with optional `"live": false` (replayed scrollback, or output while
  shutting down) and optional `"repeat": "<n>"` (the chunk's bytes n times,
  in one read). `{"gap": true}` marks a hole in the stream between reads.
- `expect`: one entry per frame, in the order the frames end:
  `{"message": {…}}` for an accepted frame, `{"error": "<code>"}` for a
  rejected one. Text, other escape sequences and other OSCs produce
  nothing.
- `in_frame` (default `false`): whether the input ends inside an
  `OSC 5377` frame (after `ESC ] 5377 ;`, or after `ESC ] 5377` and a
  byte that is neither `;` nor a digit).
- `canonical` (only with exactly one message): the frame an encoder writes
  for that message. Encoders write `ESC \`, `v=1` on `query`, `subscribe`,
  `capabilities` and `subscribed`, the fields in the order of the message
  table below, and features in the order `attached,presence,repaint` (or
  `none`).

Run each case with a fresh scanner. **Also run it one byte per read** (same
liveness, gaps in the same places): the outcome must not change.

### Messages

`{"verb": …}` plus each field present, as strings:

| Verb | Fields |
|---|---|
| `query`, `unsubscribe` | `nonce` (when present) |
| `subscribe`, `capabilities`, `subscribed` | `features` (array, wire order), `nonce` (when present) |
| `attached` | `event`, `gen`, `loss`, `cols`, `rows` |
| `presence` | `viewers`, `active` (`"0"` or `"1"`), `pseq`, `reason` (when present) |
| `repaint` | `rseq`, `reason` (when present) |

`v` is never listed (a parsed message is always version 1). Unknown keys,
unknown feature tokens and an unknown `reason` value are dropped; an
unknown `event` or `loss` value rejects the frame (`invalid_value`).

### Error codes

A conforming implementation **must** reject every frame the vectors
reject, and accept every frame they accept, with the same message and the
same effect on state. The codes below, and their order for a frame with
several faults, are **informative**: the specification requires only
atomic rejection, so matching the exact code is optional (useful for
diagnostics and for comparing implementations).

| Code | Meaning |
|---|---|
| `overlong` | The frame, framing included, is over 1,024 bytes. |
| `aborted` | Cut off by `CAN`, `SUB`, or an `ESC` not followed by `\` (that `ESC` starts the next sequence). |
| `interrupted` | Cut off by a gap. |
| `not_live` | Some byte of the frame (from its `ESC` to its terminator) was not live. |
| `malformed` | Not the grammar: bad character, empty or overlong verb, key or value, field without `=`, empty field, or `ESC ] 5377` without `;`. |
| `unknown_verb` | A well-formed verb draft v1 does not define. |
| `wrong_direction` | A verb that travels the other way. |
| `wrong_terminator` | A frame from the host ended with `BEL`. |
| `duplicate_key` | A key appears twice (known or not). |
| `unsupported_version` | `v` is a canonical decimal other than 1. |
| `invalid_value` | A known field's value is not allowed (including `v` that is not a canonical decimal). |
| `missing_field` | A required field is absent. |

Order when several apply: `overlong`, then `aborted` / `interrupted`,
`not_live`, `malformed`, `unknown_verb`, `wrong_direction`,
`wrong_terminator`, `duplicate_key`, `unsupported_version` (and an invalid
`v`), then `invalid_value` and `missing_field` (fields checked in order of
appearance; a missing field is found after the last one).

## `host` cases

`supported` lists the features the host offers. Each step is one of:

- `{"consent": true | false}`: the host grants reader consent, or it ends
  (which drops the subscription).
- `{"receive": "<text>", "at_ms": "<t>", "live": false?, "reply": "<text>" | null}`:
  the text is scanned as program output (one scanner for the whole case)
  and each accepted message handed to the host at time `t`; `reply` is
  every reply the host writes, concatenated, or `null` for none. The host
  answers at most 4 requests in any 1,000 ms. A request over the limit
  gets no reply and adds nothing, but whatever it takes away is taken away
  at once: `unsubscribe` and `features=none` clear the subscription, and a
  narrower `subscribe` drops what it leaves out.
- `{"check": {"subscribed": [<features>]}}`.

## `program` cases

Each step is one of:

- `{"send": "<text>"}`: the program wrote this frame.
- `{"receive": "<text>", "verdicts": [...]}`: the text is scanned as the
  program's input (one scanner for the whole case); one verdict per frame:
  `accepted`, `stale`, `unsolicited`, `unsubscribed`, `wrong_direction`,
  or `error:<code>` for a frame the scanner rejected. (A reference
  implementation also has `invalid`, for a message built directly that the
  parser would reject; no vector can produce one.)
- `{"probe_timeout": true}`: the probe window passed without a reply.
- `{"check": {…}}` with any of: `subscribed` (features), `host_features`
  (features or `null`), `waiting` (a request awaits its reply),
  `presence` (`{"viewers", "active"}` or `null`), `repaint` (whether a
  redraw is pending; **reading it clears it**), `attached` (`{"event",
  "loss", "cols", "rows"}` or `null`; **reading it clears it**).

Rules the verdicts follow: a reply must carry exactly the nonce of the
waiting request (none if it had none); `subscribed` is held to the features
asked for; events need a subscription to their feature; `gen`, `pseq` and
`rseq` must each rise; `unsubscribe` stops events as soon as it is sent;
`attached` with `loss=gap` also asks for a redraw, and a gap not yet taken
survives a newer clean `attached` (the newest event and size win).

## `mux` cases

`views` (each `{"viewers", "active"}`) are the outer clients showing one
inner pane; `expect` is what the pane's program should be told: viewers
added up (stopping at the largest u32), active when any client with a
viewer is active.

## `limits` cases

- `{"limit": "replies" | "presence" | "repaint", "attempts_ms": [...], "allowed": [...]}`:
  at most 4 replies in any 1,000 ms, presence at least 150 ms apart,
  repaint at least 1,000 ms apart, counted over a sliding window of the
  last allowed times. A refused attempt does not count. A time earlier
  than the last allowed one is refused (the clock went back), whether or
  not the window is full, and elapsed time is computed without overflow at
  the end of the clock.
- `{"steps": [...]}` on a notice queue holding at most one `attached`, one
  `presence` and one `repaint`, each replaced by a newer one (higher
  counter) and never by an older one. A pending `attached` with `loss=gap`
  passes the gap on to the newer `attached` that replaces it:
  `{"push": "<frame>", "queued": bool}`,
  `{"pop_at_ms": "<t>", "expect": "<frame>" | null}` (`attached` first and
  never held back, then `presence`, then `repaint`), and
  `{"next_ready_at_ms": "<t>", "expect": "<t'>" | null}` (when a pop next
  returns something).

## Running them from another language

A scan runner in outline (Python):

```python
import json

def chunk_bytes(c):
    data = bytes.fromhex(c["hex"]) if "hex" in c else c["text"].encode("ascii")
    return data * int(c.get("repeat", "1"))

doc = json.load(open("stream.json"))
assert doc["format"] == "osc-5377-vectors/1"
for case in doc["cases"]:
    scanner = MyScanner(direction=case["direction"])
    got = []
    for c in case["input"]:
        if c.get("gap"):
            cut = scanner.gap()
            if cut:
                got.append({"error": cut})
        else:
            for outcome in scanner.feed(chunk_bytes(c), live=c.get("live", True)):
                got.append(outcome)  # {"message": {...}} or {"error": "<code>"}
    assert got == case["expect"], case["id"]
    assert scanner.in_frame() == case.get("in_frame", False), case["id"]
```
