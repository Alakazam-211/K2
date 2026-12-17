//! Sew 0.11.11, the pin for K2 0.47.6 (0.11.9, 0.11.7, 0.11.5, 0.11.4, 0.11.3,
//! 0.11.1, 0.10.6, 0.10.5, 0.10.4, 0.10.3, 0.10.2 and 0.10.0 stay: upgrade
//! sources and rollback targets; 0.11.10 was never pinned).
//!
//! What 0.11.11 changes: a screen share a viewer enlarges sharpens sooner, sound
//! may use more of the line for resends when packets are lost, and sharing a
//! screen again no longer forces a reconnect. It carries 0.11.10's changes too:
//! people who only listen no longer drive up the voice engine's CPU, and video
//! steps down once per congestion instead of in several small steps. No new
//! feature flag (the same fifty-four, as its x86_64 release binary reports
//! them), no new config, the same protocol and bundle format. The systemd units
//! Sew generates are 0.11.9's (no `SEW_UNITS_CHANGED` row). From 0.11.10 on,
//! `sew upgrade --rollback` with recording installed adds the warning
//! `recording_not_rolled_back`; K2 passes it on beside its own recorder note,
//! which says what to do.
//!
//! Provenance: sew-releases tag v0.11.11, core commit
//! `8cd077c513dca7124520708ba11ffcb7236e8375` (release.json `git_sha`),
//! SHA256SUMS sha256 `c4183653…02ad`, release.json sha256 `9322a060…744d`.
//! Printed by `scripts/sew-pins-from-release.sh` from the downloaded release,
//! tarballs included: it checked every tarball, every binary member and the
//! App kit against release.json and SHA256SUMS. Every hash in Sew's pin note is
//! equal. The SUMS file is vendored as `testdata/sew/sew-0.11.11.SHA256SUMS`
//! and a test holds this entry to it.
//!
//! Migrations: none over 0.11.9 (its x86_64 release binary's `sew version
//! --json` reports schema max 1100801, min 30001, 84 migrations), so the way
//! back to 0.11.9 is the plain rollback. Going back to 0.11.7 or any earlier
//! release crosses 1100801 (`k2 hostchat rollback --accept-data-loss`). Upgrade
//! sew and sew-media together (K2 always does). The same three sidecars and no
//! new root-helper verb. Its speech model is 0.11.7's file
//! ([`crate::sew_recording::SEW_ASR_MODELS`]), and its DeepFilterNet3 asset
//! `sew-dfn3-0.11.11.tar.gz` holds the same bytes as 0.11.9's
//! ([`super::SEW_DFN3`]). Sew's client crates for it (sew-call-client and
//! tauri-plugin-sew-voice 0.9.11) are a separate change.

use super::{SewArtifact, SewRelease, SewSidecar};

/// The Sew 0.11.11 entry of [`super::SEW_RELEASES`].
pub(super) const SEW_0_11_11: SewRelease = SewRelease {
    version: "0.11.11",
    artifacts: &[
        SewArtifact {
            arch: "aarch64",
            triple: "aarch64-unknown-linux-gnu",
            tarball_sha256: "c3a12d4e22049ed9feacf79253eff95af5c0a339ccde3199bc7f0d8f43270844",
            binary_sha256: "34d342c924156da89a01237097bed4a499c6caa39beccc500f9a2215b3642e8d",
        },
        SewArtifact {
            arch: "x86_64",
            triple: "x86_64-unknown-linux-gnu",
            tarball_sha256: "006af9a3475da3f904f785fc7bfe41e9133a0a63605aa33ccefdd0908a9b4426",
            binary_sha256: "57233c9e8008b4773edd9b42ed286a9d212cafe5788b1fb39aae43ec92560975",
        },
    ],
    media: Some(SewSidecar {
        version: "0.11.11",
        artifacts: &[
            SewArtifact {
                arch: "aarch64",
                triple: "aarch64-unknown-linux-gnu",
                tarball_sha256: "b87b1da59a8fa0b20970a276a359e32529653b1863e7d2600865e289b52430cd",
                binary_sha256: "98bf8bf428e9f1d424037ea6c6a5ab869567c33e125b28da7040205e07bc99e2",
            },
            SewArtifact {
                arch: "x86_64",
                triple: "x86_64-unknown-linux-gnu",
                tarball_sha256: "f926bcbd32d615ede2334571b217ffa103e4bce506a7d3f955ed98843408c2a7",
                binary_sha256: "ef9d73ff9115e97d7a894524035dc92530db3107949879c7c9fa8caabaed51d0",
            },
        ],
    }),
    transcriber: Some(SewSidecar {
        version: "0.11.11",
        artifacts: &[
            SewArtifact {
                arch: "aarch64",
                triple: "aarch64-unknown-linux-gnu",
                tarball_sha256: "2116343436b92de21f0491e06c739b448d68d746fa0c80ed127b861e8d5cf7cf",
                binary_sha256: "191cdd254c48d7dd7539f67e0f6869db95c033336674d3895101ceda2d4be434",
            },
            SewArtifact {
                arch: "x86_64",
                triple: "x86_64-unknown-linux-gnu",
                tarball_sha256: "0ff0805a8450a6431655ec45a38da061de02ed8fdbe63d95da449d900d002d00",
                binary_sha256: "88fcfb41ccc70dd401ac3be064037ca582942e78c13cf54c354ea7912f753f4a",
            },
        ],
    }),
    recorder: Some(SewSidecar {
        version: "0.11.11",
        artifacts: &[
            SewArtifact {
                arch: "aarch64",
                triple: "aarch64-unknown-linux-gnu",
                tarball_sha256: "c33dcd0d56af26bfad853d531520b4ad1c07660cd9f9fd9513ffaea85f17719f",
                binary_sha256: "d13b57722946ff341eb6bc730e42681044192707b9c381e3dbea7d80cad19f01",
            },
            SewArtifact {
                arch: "x86_64",
                triple: "x86_64-unknown-linux-gnu",
                tarball_sha256: "b7257c1129de488303f40de5dea54ab7cd8518e5096ae4f1251e7794aa7aecf3",
                binary_sha256: "b923322bb7e90a0ed66dcb5f61c8eb4a93069c24f6ed492947bec63cd4591752",
            },
        ],
    }),
};
