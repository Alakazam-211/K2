# Notices

This repository is licensed under MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`; see the
README). It holds no third-party code.

Crates it depends on keep their own licences: all permissive, checked transitively at the locks'
exact versions by `scripts/check-licences.sh`. The pack uses the package layer `k2-mpc-opc` and the
kit `k2-mpc-base` (both MIT OR Apache-2.0, by path) and `roxmltree`; tests also use `flate2` for
their own zip writer. The fuzz crate (`fuzz/`, its own workspace, never shipped) also uses
`libfuzzer-sys`, `(MIT OR Apache-2.0) AND NCSA`; the gate allows NCSA there alone.

The test corpus in `corpus/` is a manifest only: each file is fetched from its source at a pinned
commit, under that project's licence (named in the manifest), and is never committed.

xlsx is a file format specified by ECMA-376 and ISO/IEC 29500. This project is not affiliated
with, endorsed by or sponsored by the format's original vendor.
