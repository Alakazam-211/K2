//! Sew 0.11.9, the pin for K2 0.47.5 (0.11.7, 0.11.5, 0.11.4, 0.11.3,
//! 0.11.1, 0.10.6, 0.10.5, 0.10.4, 0.10.3, 0.10.2 and 0.10.0 stay: upgrade
//! sources and rollback targets; 0.11.8 was never pinned).
//!
//! What 0.11.9 changes: posting a message with a link preview right after
//! uploading its picture no longer fails. That is its one fix; the rest is
//! 0.11.8's, which no pin carried. The sender's device can send a link preview
//! with a message, on create and on edit; Sew checks its shape and limits and
//! never fetches anything for it (a new feature flag, `sender_link_previews`,
//! so fifty-four: 0.11.7's fifty-three plus that one; K2 sends no preview to
//! Sew, so it gates on it nowhere). Exports carry the sender's preview (format
//! minor 15: 0.11.7 and older refuse to import one, "upgrade Sew first"; K2
//! runs neither an export nor an import). A viewer's video keeps playing at
//! its current quality until a lower one is ready, and a layer a camera paused
//! and restarted is offered again sooner. Dependency updates for advisories
//! (serde_json, lettre, p521). The systemd units Sew generates are
//! byte-identical to 0.11.7's (no `SEW_UNITS_CHANGED` row).
//!
//! Provenance: sew-releases tag v0.11.9, core commit
//! `ab529725a8a3bbbb68f83d20b4a03c6bb1944abe` (release.json `git_sha`),
//! SHA256SUMS sha256 `4d10fe05…dc40`, release.json sha256 `db1f863e…48f2`.
//! Printed by `scripts/sew-pins-from-release.sh` from the downloaded release,
//! tarballs included: it checked every tarball, every binary member and the
//! App kit against release.json and SHA256SUMS. Every core and sidecar
//! tarball, core binary, kit, model and DeepFilterNet3 hash in Sew's pin note
//! (core pins from sew-0.11.9-release.json, PINS-CHECK PASS) is equal. The
//! SUMS file is vendored as `testdata/sew/sew-0.11.9.SHA256SUMS` and a test
//! holds this entry to it.
//!
//! Migrations: one more than 0.11.7, 1100801 (release.json `schema_max`
//! 1100801; its x86_64 release binary's `sew version --json` reports schema
//! max 1100801, min 30001, 84 migrations). Sew runs it when it starts, so the
//! way back from 0.11.9 to 0.11.7 or any earlier release crosses it (`k2
//! hostchat rollback --accept-data-loss`, Sew's
//! `--accept-data-loss-since=<the pre-upgrade bundle>`; a plain rollback is
//! refused with `ROLLBACK_ACROSS_SCHEMA_HINT`). The upgrade itself from any
//! known release is a plain one. Upgrade sew and sew-media together (K2 always
//! does). The same three sidecars and no new root-helper verb. Its speech
//! model is 0.11.7's file (base-q8_0, sha256 `1e5914d5…41b8`, the same NOTICE
//! and licence files; [`crate::sew_recording::SEW_ASR_MODELS`]), so the
//! upgrade from 0.11.7 has no model step. Its DeepFilterNet3 asset
//! `sew-dfn3-0.11.9.tar.gz` holds the same bytes as 0.11.7's
//! ([`super::SEW_DFN3`]). Sew's client crates for it (sew-call-client and
//! tauri-plugin-sew-voice 0.9.9) are a separate change.

use super::{SewArtifact, SewRelease, SewSidecar};

/// The Sew 0.11.9 entry of [`super::SEW_RELEASES`].
pub(super) const SEW_0_11_9: SewRelease = SewRelease {
    version: "0.11.9",
    artifacts: &[
        SewArtifact {
            arch: "aarch64",
            triple: "aarch64-unknown-linux-gnu",
            tarball_sha256: "788b9e42207c74cb61ed1418f877ada36b694ea30ab97136376051ae9f9cc9e1",
            binary_sha256: "bccb7d5418e266f4d13fa17488530bab52dc20c90225a7d16253b9801a0c68cd",
        },
        SewArtifact {
            arch: "x86_64",
            triple: "x86_64-unknown-linux-gnu",
            tarball_sha256: "9e38582960dd5c57dc084990c20900f40baf1d307b74903fe8207f1f0e41e291",
            binary_sha256: "e795ed56aa6d573ed3d4c8195b81b463f7a3a64f62551a8ea2feac6750b3a53e",
        },
    ],
    media: Some(SewSidecar {
        version: "0.11.9",
        artifacts: &[
            SewArtifact {
                arch: "aarch64",
                triple: "aarch64-unknown-linux-gnu",
                tarball_sha256: "a65939c87a7dc70bbc6bec2ef8418c281176eac32814da18190ac869609ffda3",
                binary_sha256: "d252677139b0d5fbed29db55f504bda9f70061716b0e58d214c0e49e821c99b9",
            },
            SewArtifact {
                arch: "x86_64",
                triple: "x86_64-unknown-linux-gnu",
                tarball_sha256: "fa3db1a42bbd98647ac25c4101f87de0fa23139f0def6f71e87774558e77fdb3",
                binary_sha256: "7738688bc38fba6341f685e907d81e6cdbe95d178a7efb479eca831da747d0d3",
            },
        ],
    }),
    transcriber: Some(SewSidecar {
        version: "0.11.9",
        artifacts: &[
            SewArtifact {
                arch: "aarch64",
                triple: "aarch64-unknown-linux-gnu",
                tarball_sha256: "301cb1a1db1bee2c1ed0392aa560115e8a812a8c98847ba0d13e47f5caf1595b",
                binary_sha256: "893d1f8400261bc1a77d1652c2b587fd23730471a657c8ff8a2928d1e77232bc",
            },
            SewArtifact {
                arch: "x86_64",
                triple: "x86_64-unknown-linux-gnu",
                tarball_sha256: "683f8fae22bfab68141f53460c1f86bedaa49a6a2db1b3635df4889329469ef8",
                binary_sha256: "5016e0601a55f9c31b8e336291db4bedc24f1adf39b2aecb97462d14eb74cd83",
            },
        ],
    }),
    recorder: Some(SewSidecar {
        version: "0.11.9",
        artifacts: &[
            SewArtifact {
                arch: "aarch64",
                triple: "aarch64-unknown-linux-gnu",
                tarball_sha256: "686af776df21a9d4628378599a71af823df576b494dc7e2195c0ec5656b8d27c",
                binary_sha256: "365666d7d42966f3e92603b5905fdefcab96299953eed0198d4aff080fe2a690",
            },
            SewArtifact {
                arch: "x86_64",
                triple: "x86_64-unknown-linux-gnu",
                tarball_sha256: "02710d5c27019b644e3acae465b0a7f9a41c20765dc210700bae06d4f01359a6",
                binary_sha256: "21f071c30c84bce6d13d4a630fa2333f46932331b68a9078f806bf8f068a6105",
            },
        ],
    }),
};
