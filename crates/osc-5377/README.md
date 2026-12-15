# osc-5377

A reference parser and encoder for `OSC 5377`, the Terminal Lifecycle and
Presence Protocol: a host tells a program running in its terminal that the
terminal survived a restart of the host (`attached`), how many viewers are
watching (`presence`), and when to redraw at the same size (`repaint`).
The protocol is a **Draft**; this crate follows draft v1 and may change
with it.

The crate does no I/O and allocates only in `Message::to_vec`: a streaming
`Scanner` finds frames in terminal bytes of any read size, the typed
`Message` encodes and decodes every verb, and small state machines
(`HostSession`, `ProgramState`, `NoticeQueue`) carry the
negotiation, consent and rate rules. It is `no_std`.

## Example

```rust
use osc_5377::{Direction, Features, HostSession, Message, ProgramState, Scanner};

// The program asks for presence and repaint notices.
let subscribe = Message::Subscribe {
    features: Features::PRESENCE | Features::REPAINT,
    nonce: Some(osc_5377::Nonce::new("n1")?),
};
let mut program = ProgramState::new();
program.sent(&subscribe);
let program_output = subscribe.encoded()?.as_bytes().to_vec();

// The host scans the program's output. It answers only because it has
// reader consent of its own (here: it launched this program itself).
let mut host = HostSession::new(Features::ALL);
host.grant_consent();
let mut from_output = Scanner::new(Direction::ToHost);
let mut program_input = Vec::new();
from_output.feed(&program_output, true, |frame| {
    if let Ok(msg) = frame {
        if let Some(reply) = host.receive(&msg, 0) {
            // Replies are always valid messages.
            program_input.extend_from_slice(reply.encoded().expect("valid").as_bytes());
        }
    }
});
assert_eq!(
    program_input,
    b"\x1b]5377;subscribed:v=1:features=presence,repaint:nonce=n1\x1b\\"
);

// The program scans its input and takes the reply.
let mut from_input = Scanner::new(Direction::ToProgram);
from_input.feed(&program_input, true, |frame| {
    if let Ok(msg) = frame {
        program.receive(&msg);
    }
});
assert_eq!(program.subscribed(), Features::PRESENCE | Features::REPAINT);
# Ok::<(), osc_5377::Error>(())
```

`examples/host_scan.rs` in the repository shows a host loop with
liveness, gaps and the notice queue.

## The wire format

```text
ESC ] 5377 ; verb *( : key = value ) ST
```

| Verb | Direction | Fields |
|---|---|---|
| `query` | program to host | `v`, `nonce` |
| `subscribe` | program to host | `v`, `features` (required), `nonce` |
| `unsubscribe` | program to host | `nonce` |
| `capabilities` | host to program | `v`, `features` (required), `nonce` |
| `subscribed` | host to program | `v`, `features` (required), `nonce` |
| `attached` | host to program | `event`, `gen`, `loss`, `cols`, `rows` (all required) |
| `presence` | host to program | `viewers`, `active`, `pseq` (required), `reason` |
| `repaint` | host to program | `rseq` (required), `reason` |

What the parser enforces:

- **Length.** A frame, framing included, is at most 1,024 bytes. The
  scanner holds one frame in a fixed buffer and stops storing at the cap;
  the rest is discarded up to the frame's end and reported as `overlong`.
- **Grammar.** Verbs and keys are `a-z 0-9 - _` (1 to 24 and 1 to 32
  bytes); values are `A-Z a-z 0-9 . _ , / -` (1 to 64 bytes); no spaces.
  A frame is validated whole before anything is returned (atomic).
- **Direction.** A host never answers a host-to-program verb printed on
  the terminal's output, and a program ignores a program-to-host verb on
  its input: both are `wrong_direction`. Frames from the host must end
  with `ESC \`; programs may also end theirs with `BEL`.
- **Forward compatibility.** Unknown keys and unknown feature tokens are
  ignored on known verbs. Duplicate keys, unknown verbs and `v` other than
  1 reject the frame.
- **Liveness and gaps.** Each read is fed as live or not; a frame with any
  byte from replayed output is `not_live`. `Scanner::gap` discards a frame
  cut by a hole in the stream.
- **Rates.** `HostSession` answers at most 4 requests in any second and
  answers nothing without reader consent; over the limit a request gets no
  reply and adds nothing, but an `unsubscribe` (or anything a request
  drops) still takes effect at once. `NoticeQueue` keeps one pending notice
  of each kind (a pending `loss=gap` is never lost to a newer `attached`),
  sends `presence` at least 150 ms apart with the latest value winning, and
  `repaint` at most once a second. Queue notices with
  `NoticeQueue::push_granted` and write them with
  `NoticeQueue::pop_permitted`, which drops any queued under a grant that
  has since ended (consent revoked, unsubscribed, or granted again).
- **Valid output only.** The encoder, the queue and `ProgramState` refuse
  a `Message` the parser would reject (`Message::validate`: counters start
  at 1, no active viewer without a viewer).
- **Unknown values.** An unknown `reason` is ignored; an unknown `event` or
  `loss` rejects the frame.

## Conformance vectors

The protocol's conformance vectors are JSON files in the repository, next
to the crate but not in the package:
[`vectors/`](https://github.com/Alakazam-211/K2/tree/main/crates/osc-5377/vectors),
with a README on running them from any language. `cargo test` in the
repository runs them all against this crate.

## Features

| Feature | Default | What it turns on |
|---|---|---|
| `alloc` | yes | `Message::to_vec`. Everything else works without it. |

## Platforms and MSRV

Rust 1.81 or later. `no_std`, no `unsafe` (`#![forbid(unsafe_code)]`), no
dependencies; it builds for any target with `core`. Tested on Linux
(x86-64) and macOS (arm64).

## Licence

MIT OR Apache-2.0, at your option ([LICENSE-MIT](LICENSE-MIT),
[LICENSE-APACHE](LICENSE-APACHE)). The conformance vectors are under the
same licence.

## Security

Please report vulnerabilities privately, never in a public issue: see
[SECURITY.md](https://github.com/Alakazam-211/K2/blob/main/SECURITY.md)
(GitHub's private vulnerability reporting on the Security tab of
the repository, <https://github.com/Alakazam-211/K2/security>).

## Issues

A bug, a frame parsed differently from the spec, or a question:
[open an issue](https://github.com/Alakazam-211/K2/issues/new?labels=osc-5377&template=osc-5377.yml)
with the bytes you fed (escaped) and what you expected.
