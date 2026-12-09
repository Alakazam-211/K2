# Fuzz seeds

The `dwg_read` fuzz target's seeds: whole DWG files it starts from, so it reaches the sections
and objects behind a file's header instead of searching for them from nothing. Each is written by
this crate's own test builder or is the one DWG fixture: none is a fuzzer's input, a crash input
or anyone's drawing. `tests/seeds.rs` checks each file below is, byte for byte, what
`tests/fuzz_seeds.rs` writes today (`DWG_SEEDS_OUT=DIR cargo test -p dwg-format --test
fuzz_seeds`).

| File | Size (bytes) | SHA-256 | Source |
|---|---|---|---|
| `draw_sampler.dwg` | 11852 | `9672014d7f5ff45c8f768ab8bb81bbc9a001068be1d27adff61f36e47c134461` | the DWG fixture (a copy): a 2018 drawing of our own, made once by our own test tooling |
| `synthetic-AC1015.dwg` | 2892 | `a5f37ff750576da3ad53e1cb39f54140b260aeab0ec06afddee81a05098b85a0` | the standard container stamped 2000 (`AC1015`): refused at the version |
| `synthetic-AC1018.dwg` | 2892 | `9d5dc84f7a424019a788542c99a758b97f8058bbf7d7989d8f28cdc98d21320f` | the standard container stamped `AC1018` |
| `synthetic-AC1021.dwg` | 2892 | `53b790b769307af2a9c9e83b3f0c38ba22f2f011a97b09c93d4b758cba66ee9b` | the standard container stamped 2007 (`AC1021`): refused at the version |
| `synthetic-AC1024.dwg` | 2892 | `838b3d385c5d24ea99435fb34393489812f6c73d04dd4e09e653debdca208569` | the standard container stamped `AC1024` |
| `synthetic-AC1027.dwg` | 2892 | `ae9b0f21b1183f6ba8eeeb2bcc54a6dcff47ba4b2f70e1a6e85d3c5c6edb07b2` | the standard container stamped `AC1027` |
| `synthetic-encrypted-section.dwg` | 2892 | `42f2e352c63962c706a9a7417e04cf15e28d60489e4bddea0672df6a4892d5f4` | the standard container with an encrypted section: refused |
| `synthetic-gaps.dwg` | 3052 | `2777108d0f733861f635af9839accdefdd0e8d0765d9ff24f45371024cd2cc7e` | the standard container with free space after two data pages |
| `synthetic-pages-claimed.dwg` | 2892 | `be4240ae0ca165f7cba91b1e95ceef7965224e16a2c8129ca02488d6792d6358` | the standard container claiming more pages than it holds: refused within the limits |
| `synthetic-security.dwg` | 2892 | `3502f0094fbce254a58bfe6c9569c9aaa9add3814164029ec69b42bec1a0b033` | the standard container with its security flags set: refused |
| `synthetic-size-claimed.dwg` | 2892 | `fd349c1a343731f232bd410ea94ee431c69f79c27aceea5aaf997653247e1a43` | the standard container claiming a larger section than it holds: refused within the limits |
| `synthetic-standard-AC1032.dwg` | 2892 | `1cd4bdf542b112e1f509a4cba077ecb475aa952308fe4cae8b3a8e70ae1c6811` | the test builder's standard container (2018) |
