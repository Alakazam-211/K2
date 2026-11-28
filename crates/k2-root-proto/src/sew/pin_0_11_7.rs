//! Sew 0.11.7, the pin for K2 0.46.19 (0.11.5, 0.11.4, 0.11.3, 0.11.1,
//! 0.10.6, 0.10.5, 0.10.4, 0.10.3, 0.10.2 and 0.10.0 stay: upgrade sources
//! and rollback targets; 0.11.6 was never pinned).
//!
//! What 0.11.7 changes (with 0.11.6's changes, which no pin carried): a new
//! viewer's video starts at the quality it asked for sooner; call devices
//! from sign-ins that have ended no longer count toward an account's device
//! limit, and a call refused at the limit says so (`device_quota_exceeded`);
//! a call whose connection closes for good mid-call ends with a reason that
//! says so. No new feature flag (the same fifty-three as 0.11.5), no new
//! migration, contracts unchanged. The systemd unit Sew generates gains one
//! line against 0.11.5's: `SystemCallFilter=seccomp` in sew.service's
//! hardening drop-in, for the image worker (Sew writes its units; K2 holds
//! no copy of them).
//!
//! Provenance: sew-releases tag v0.11.7, core commit
//! `c7fcecb9c6517e0b39100289216874a470a5ba54` (release.json `git_sha`),
//! SHA256SUMS sha256 `dcb00d86…be11e`, release.json sha256 `18a40826…f09f`.
//! Printed by `scripts/sew-pins-from-release.sh` from the downloaded release,
//! tarballs included: it checked every tarball, every binary member and the
//! App kit against release.json and SHA256SUMS. Every core and sidecar
//! tarball, core binary, kit, model and DeepFilterNet3 hash in Sew's pin note
//! (core pins from sew-0.11.7-release.json, PINS-CHECK PASS) is equal. The
//! SUMS file is vendored as `testdata/sew/sew-0.11.7.SHA256SUMS` and a test
//! holds this entry to it.
//!
//! Migrations: still 0.11.0's two (release.json `schema_max` 1100101, as
//! 0.11.5's); 0.11.7 adds none. From 0.11.5, 0.11.4, 0.11.3 or 0.11.1 the
//! upgrade and the way back are plain ones. The way back from it to 0.10.6
//! or any earlier release crosses 0.11.0's two (`k2 hostchat rollback
//! --accept-data-loss`, Sew's `--accept-data-loss-since=<the pre-upgrade
//! bundle>`; a plain rollback is refused with `ROLLBACK_ACROSS_SCHEMA_HINT`).
//! Upgrade sew and sew-media together (K2 always does). The same three
//! sidecars and no new root-helper verb. Its speech model file is a new one
//! (base-q8_0, quantized again since 0.11.6: sha256 `1e5914d5…41b8`, the same
//! size; [`crate::sew_recording::SEW_ASR_MODELS`]). Its DeepFilterNet3 asset
//! `sew-dfn3-0.11.7.tar.gz` holds the same bytes as 0.11.5's
//! ([`super::SEW_DFN3`]). K2's client crates move with it (sew-call-client
//! and tauri-plugin-sew-voice 0.9.7).

use super::{SewArtifact, SewRelease, SewSidecar};

/// The Sew 0.11.7 entry of [`super::SEW_RELEASES`].
pub(super) const SEW_0_11_7: SewRelease = SewRelease {
    version: "0.11.7",
    artifacts: &[
        SewArtifact {
            arch: "aarch64",
            triple: "aarch64-unknown-linux-gnu",
            tarball_sha256: "a2c28e051076a4d1df5aa194cee34d11cd3031134248cdb08f0445f62e2d002b",
            binary_sha256: "7ae057ee48c3098473cf99c33d044b1e17b172086b7039bdc154bff9db8037ca",
        },
        SewArtifact {
            arch: "x86_64",
            triple: "x86_64-unknown-linux-gnu",
            tarball_sha256: "c8ba842dc1fa50b75fb7c4613756367d026f0045e6e4bf893de0e707bb8b3f28",
            binary_sha256: "4775b595590f17cace191673c1b1c7a94039d8d19beb2fffaa6d334a8685e2b8",
        },
    ],
    media: Some(SewSidecar {
        version: "0.11.7",
        artifacts: &[
            SewArtifact {
                arch: "aarch64",
                triple: "aarch64-unknown-linux-gnu",
                tarball_sha256: "63cf3bf00b9d5344d96bc2a93f2c3ca41e43f2247165b5a550ed0f0b74400f81",
                binary_sha256: "679fd24773f59c6af2d81c241380ffe94e303ec5da832f7b72feed0b73bcec20",
            },
            SewArtifact {
                arch: "x86_64",
                triple: "x86_64-unknown-linux-gnu",
                tarball_sha256: "fd6eb1450ac90965b078ccc62051ca4b4709ec0211dc8423867245478218b5f6",
                binary_sha256: "58d8d5eb15653e597555976c453de10ff3cdff4e00f40800452f4d52cf7ed36b",
            },
        ],
    }),
    transcriber: Some(SewSidecar {
        version: "0.11.7",
        artifacts: &[
            SewArtifact {
                arch: "aarch64",
                triple: "aarch64-unknown-linux-gnu",
                tarball_sha256: "5e63d5275673fb61934ffa6fa02d13f1781510139e7c32ea7b3ff1ce1a7153c2",
                binary_sha256: "0a120afb7dd16bc77be1dd4de7d76a01689d1ec264a8c5e83f16c3014146a5dc",
            },
            SewArtifact {
                arch: "x86_64",
                triple: "x86_64-unknown-linux-gnu",
                tarball_sha256: "853a00756d95b55947dc9ef3fc722d3cf6b059d1a5d9326ccab2857c0e64c65a",
                binary_sha256: "8201af410b2f86f98359dbc72f1d91f8b3ecb8d9f47320b9c7ef1494faa26448",
            },
        ],
    }),
    recorder: Some(SewSidecar {
        version: "0.11.7",
        artifacts: &[
            SewArtifact {
                arch: "aarch64",
                triple: "aarch64-unknown-linux-gnu",
                tarball_sha256: "8e902f815b958bcde89da582b0c4f929461c4fdd287c83d967ec859182f26da9",
                binary_sha256: "ee10b94298f6841681a9730bf7a26fd4f155b4be8d7ff4dd4321810d72fa7751",
            },
            SewArtifact {
                arch: "x86_64",
                triple: "x86_64-unknown-linux-gnu",
                tarball_sha256: "2a3b7c6d6bce7cff4f44593265d73f7359307baba9deeba1b82ccff265749a07",
                binary_sha256: "f2fa2608022c308aab5723ceeae84a862aaf70ddd62506270ca6c046584070d4",
            },
        ],
    }),
};
