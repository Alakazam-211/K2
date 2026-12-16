# k1 test vectors

`k1.json` holds test vectors for the k1 wire format: frames as hex, with
the JSON object each one decodes to, and frames every decoder must refuse.
They are the shared check between this crate's Rust encoder and decoder and
decoders in other languages (a browser viewer's TypeScript decoder, for
one). The layout itself is specified in the `k1` module docs
(`src/k1.rs`); the vectors don't replace it.

## The file

```text
{
  "format": "k1",
  "about": "...",
  "frames":  [ { "name", "about", "kind": "snapshot" | "delta", "hex", "json" } ],
  "refused": [ { "name", "about", "hex" } ]
}
```

- `hex` is the whole frame, two lowercase hex digits per byte.
- `json` is the object the frame decodes to: the same object the JSON
  transport sends for that snapshot or delta (camelCase keys; `wrapped`
  and `cols` appear only on runs that set them; a colour is `null` for the
  terminal's default).

## What a decoder must do

1. For each entry in `frames`: decode `hex` and get an object equal to
   `json`, with no extra or missing keys. The kind must be `kind`.
2. For each entry in `frames`: refuse every proper prefix of `hex` (the
   frame cut short at any byte).
3. For each entry in `refused`: refuse `hex`. Among them are frames with
   bytes after their end: a frame is exactly one message.

An encoder checks itself the other way: encoding `json` as a frame of
`kind` gives exactly `hex`.

`version` values stay below 2^53, so a decoder whose numbers are doubles
reads every vector exactly.

## Who runs them

- `tests/vectors.rs` in this crate: the Rust encoder and decoder.
- A decoder in another language reads this file from the source tree.
  The file is not in the published package.

## Adding a vector

Add the entry with its `json`, run `cargo test -p kessel-wire --test
vectors`, and copy the hex the failing test prints for it. Check the new
hex by hand against the layout before you commit it: the test only proves
that the encoder and the file agree.
