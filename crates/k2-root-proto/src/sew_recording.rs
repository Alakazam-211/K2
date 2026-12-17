//! Sew recording on K2 (0.46.11, K-a): the recorder and transcriber
//! sidecars and the speech model, installed through the root helper's
//! `engine sew recording …` verbs (protocol 15, `namespaces.sewrecording`).
//!
//! **Trust.** The helper stages a blob only when its sha256 is this build's
//! pin: the release's `sew-recorder` or `sew-transcriber` tarball (and its
//! binary member), or the speech model K2 pins for the release
//! ([`asr_models`], from Sew's `release.json` `models[]`). Anything else is
//! refused before it is written, and a model that isn't the pinned one is
//! a hard failure: no install, no other model, no retry (the Kessel
//! Steward's condition R28: models are Sew release assets, MIT and
//! Apache-2.0 sources only). Sew checks the tarballs and the model against
//! its own pins again.
//!
//! **Argv.** The helper's argv is enum names only (`engine sew recording
//! stage|install|status|plan|upgrade|uninstall`). The model name reaches the
//! helper as JSON on stdin ([`RecordingRequest`]); paths are the helper's
//! own fixed staging files. Sew's argv is built in ONE place, [`sew_argv`],
//! so Sew's final 0.9.0 flags change one function.
//!
//! **Sew's verbs** (Sew 0.9.0's final argv, its release note of 2026-11-10,
//! checked against the 0.9.0 binary's own `--help`): `sew recording plan
//! --model <name>` (read-only; writes nothing), `sew recording install
//! --recorder-tarball <f> --transcriber-tarball <f> --model-file <f> --model
//! <name> --no-start`, then `sew recording enable` (it sets transcribe too);
//! `status`; `upgrade --recorder-tarball <f> --transcriber-tarball <f>
//! --when-idle` (after `sew upgrade`, only where recording is installed);
//! `uninstall -y` (it stops the units itself). K2 never runs `sew recording
//! disable`: K2's disable flips the org policy only. Every one takes the
//! global `--i-am-k2`, as Sew's final argv names it (Sew refuses the
//! guarded ones without it on a box marked K2-managed, exit 3 `k2_managed`;
//! on the read-only ones it changes nothing); the helper adds `--json` to
//! every Sew run.

use serde::{Deserialize, Serialize};

use crate::sew::{checksum_is_placeholder, hex64, pinned, SewArtifact, SewRelease, SewSidecar};

// ── fixed paths ─────────────────────────────────────────────────────────

/// The staged, pinned sidecar tarballs and model (root 0600 under the
/// helper's 0700 staging dir; removed after a successful install). The
/// model's licence files are staged beside it ([`staged_licence`]).
pub const SEW_STAGE_RECORDER_TARBALL: &str = "/var/lib/k2-root-helper/sew/sew-recorder.tar.gz";
pub const SEW_STAGE_TRANSCRIBER_TARBALL: &str = "/var/lib/k2-root-helper/sew/sew-transcriber.tar.gz";
/// Sew copies the model to `/usr/local/share/sew/asr/<its own file name>`,
/// so the staged name doesn't matter.
pub const SEW_STAGE_ASR_MODEL: &str = "/var/lib/k2-root-helper/sew/asr-model.gguf";

/// The binary member of each sidecar tarball.
pub const RECORDER_MEMBER: &str = "sew-recorder";
pub const TRANSCRIBER_MEMBER: &str = "sew-transcriber";

pub const UNIT_RECORDER: &str = "sew-recorder.service";
pub const UNIT_TRANSCRIBER: &str = "sew-transcriber.service";

/// What Sew's install writes beside each sidecar (`{version, line,
/// tarball_sha256, binary_sha256}`). Read by `engine sew recording status`
/// until Sew's own status names the versions (Sew 2026-11-10).
pub const RECORDER_VERSION_JSON: &str = "/usr/local/lib/sew/recorder/version.json";
pub const TRANSCRIBER_VERSION_JSON: &str = "/usr/local/lib/sew/transcriber/version.json";
pub const MAX_VERSION_JSON: usize = 4096;

/// Each sidecar's licence files, from its own pinned tarball (as
/// `sew-media`'s go under `/usr/share/doc/sew-media`).
pub const SEW_RECORDER_DOC_DIR: &str = "/usr/share/doc/sew-recorder";
pub const SEW_TRANSCRIBER_DOC_DIR: &str = "/usr/share/doc/sew-transcriber";
/// The speech model's licence texts and NOTICE (separate release assets,
/// not inside a tarball), written before Sew installs the model, so the
/// model is never on the box without its attribution; removed with the
/// recorder.
pub const SEW_ASR_DOC_DIR: &str = "/usr/share/doc/sew-asr";
/// The largest licence file the helper stages (Sew's are about 11 KB).
pub const MAX_ASR_LICENCE: usize = 256 * 1024;

/// Where the helper stages one pinned licence file: beside the staged
/// model, under its own pinned file name (from [`SewAsrModel::licences`],
/// never from input).
pub fn staged_licence(file: &str) -> String {
    format!("/var/lib/k2-root-helper/sew/{file}")
}

// ── the rules K2 checks before asking Sew (docs/recording.md) ──────────

/// Recording is refused below 8 GiB of RAM.
pub const MIN_RAM_BYTES: u64 = 8 * 1024 * 1024 * 1024;
/// The recorder's `MemoryMax` (Sew's placeholder until measured).
pub const RECORDER_MEMORY_MAX_MIB: u64 = 512;
/// On a `shared` (K2) box, K2's own SQL sidecar may take this share of RAM
/// (the fence of Sew's fit rule).
pub const SHARED_FENCE_PCT: u64 = 40;
/// Kept free beyond every unit's `MemoryMax`.
pub const FIT_SLACK_MIB: u64 = 512;
/// The largest speech model the helper stages (Sew's `base-q8_0` is about
/// 83 MB; `small-q8_0` doesn't fit a shared 8 GiB box).
pub const MAX_ASR_MODEL: usize = 512 * 1024 * 1024;

/// Sew's fit rule on a `shared` box: every Sew unit's `MemoryMax` at once
/// must fit in RAM − the 40% fence − 512 MiB. `units_mib` = sew-db + sew +
/// sew-media; the recorder and the model are added here. `(fits, sum,
/// budget)`, all MiB.
pub fn shared_fit(ram_mib: u64, units_mib: u64, model_mib: u64) -> (bool, u64, u64) {
    let budget = ram_mib.saturating_sub(ram_mib * SHARED_FENCE_PCT / 100).saturating_sub(FIT_SLACK_MIB);
    let sum = units_mib + RECORDER_MEMORY_MAX_MIB + model_mib;
    (sum <= budget, sum, budget)
}

// ── the speech model pin ────────────────────────────────────────────────

/// One licence file of a speech model (a release asset beside the model:
/// `sew-<v>-models.json` `license_files[]` and `notice`, hashes from
/// `SHA256SUMS-models`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SewAsrLicence {
    pub file: &'static str,
    pub sha256: &'static str,
    pub size: u64,
}

impl SewAsrLicence {
    fn usable(&self) -> bool {
        hex64(self.sha256)
            && self.size > 0
            && self.size <= MAX_ASR_LICENCE as u64
            && !self.file.is_empty()
            && self.file.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            && !self.file.starts_with('.')
    }
}

/// One speech model of one Sew release (`release.json` `models[]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SewAsrModel {
    /// The Sew release that ships it (its core version).
    pub sew_version: &'static str,
    /// Sew's model name (`--model <name>`).
    pub name: &'static str,
    pub backend: &'static str,
    /// The release asset's file name.
    pub file: &'static str,
    pub sha256: &'static str,
    pub size: u64,
    /// The transcriber's `MemoryMax` with this model (Sew's pin
    /// `memory_max_mib`; 0 = not measured, never installable).
    pub memory_max_mib: u64,
    /// Its licence texts and NOTICE, staged and installed with it. A model
    /// without them is never installable.
    pub licences: &'static [SewAsrLicence],
}

impl SewAsrModel {
    fn usable(&self) -> bool {
        hex64(self.sha256)
            && self.size > 0
            && self.size <= MAX_ASR_MODEL as u64
            && self.memory_max_mib > 0
            && !self.licences.is_empty()
            && self.licences.iter().all(SewAsrLicence::usable)
    }

    /// The pinned licence file with this sha256.
    pub fn licence_by_sha(&self, sha256_hex: &str) -> Option<&'static SewAsrLicence> {
        self.licences.iter().find(|l| hex64(l.sha256) && l.sha256.eq_ignore_ascii_case(sha256_hex))
    }
}

/// The model K2 installs, per Sew release: `base-q8_0` (candle), the only
/// model past Sew's quality gate and the one for a shared 8 GiB box (Sew
/// 2026-11-10). Never `auto`: K2 stages the file before Sew picks.
///
/// Sew 0.9.0's: release assets added to the same v0.9.0 release after the
/// Kessel Steward's licence check (Apache-2.0; quantized by Alakazam Labs
/// from openai/whisper-base@e37978b9, whose weights are MIT). The row is
/// `sew-0.9.0-models.json` (sha256 `d4ffbf22…53cd`) `models[0]`, each hash
/// equal to `SHA256SUMS-models` (sha256 `9ae56512…9159`), checked against
/// the downloaded files (vendored as `testdata/sew/sew-0.9.0.SHA256SUMS-models`,
/// held by a test). Sew checks the model against the pin built into `sew`
/// (`asr_pin_sha256` `6d67c041…b472`) again. A sha256 mismatch is a hard
/// failure (the Steward's R28): no install, no other model, no retry.
///
/// Sew 0.9.2's: the same file and licence files, byte for byte, now in the
/// v0.9.2 release's own `SHA256SUMS` and `release.json` `models[]`
/// (memory_max_mib 704), checked against the downloaded files (the vendored
/// `testdata/sew/sew-0.9.2.SHA256SUMS`, held by a test).
///
/// Sew 0.9.3's: the same file and licence files again, as its `SHA256SUMS`
/// lists them (the vendored `testdata/sew/sew-0.9.3.SHA256SUMS`, held by a
/// test).
///
/// Sew 0.10.0's: the same file and licence files again, as its `SHA256SUMS`
/// and `release.json` `models[]` list them (sha256 `19221e8b…937c`,
/// 82,578,976 bytes, memory_max_mib 704; the vendored
/// `testdata/sew/sew-0.10.0.SHA256SUMS`, held by a test).
///
/// Sew 0.10.2's, 0.10.3's, 0.10.4's, 0.10.5's, 0.10.6's, 0.11.1's, 0.11.3's,
/// 0.11.4's and 0.11.5's: the same file and licence files again (the
/// vendored `testdata/sew/sew-0.10.2.SHA256SUMS`, `sew-0.10.3.SHA256SUMS`,
/// `sew-0.10.4.SHA256SUMS`, `sew-0.10.5.SHA256SUMS`, `sew-0.10.6.SHA256SUMS`,
/// `sew-0.11.1.SHA256SUMS`, `sew-0.11.3.SHA256SUMS`, `sew-0.11.4.SHA256SUMS`
/// and `sew-0.11.5.SHA256SUMS`, held by a test).
///
/// Sew 0.11.7's: a new file ([`BASE_Q8_0_0_11_7`]). Sew quantized
/// base-q8_0 again for 0.11.6 (its speech code moved to a newer candle), so
/// the model's sha256 and its NOTICE change; the size, memory_max_mib, backend
/// and the two licence texts stay (`release.json` `models[]` and the vendored
/// `testdata/sew/sew-0.11.7.SHA256SUMS`, held by a test).
///
/// Sew 0.11.9's and 0.11.11's (the pin): 0.11.7's file and licence files again
/// (the vendored `testdata/sew/sew-0.11.9.SHA256SUMS` and
/// `sew-0.11.11.SHA256SUMS`, held by a test).
pub const SEW_ASR_MODELS: &[SewAsrModel] = &[
    SewAsrModel { sew_version: "0.9.0", ..BASE_Q8_0 },
    SewAsrModel { sew_version: "0.9.2", ..BASE_Q8_0 },
    SewAsrModel { sew_version: "0.9.3", ..BASE_Q8_0 },
    SewAsrModel { sew_version: "0.10.0", ..BASE_Q8_0 },
    SewAsrModel { sew_version: "0.10.2", ..BASE_Q8_0 },
    SewAsrModel { sew_version: "0.10.3", ..BASE_Q8_0 },
    SewAsrModel { sew_version: "0.10.4", ..BASE_Q8_0 },
    SewAsrModel { sew_version: "0.10.5", ..BASE_Q8_0 },
    SewAsrModel { sew_version: "0.10.6", ..BASE_Q8_0 },
    SewAsrModel { sew_version: "0.11.1", ..BASE_Q8_0 },
    SewAsrModel { sew_version: "0.11.3", ..BASE_Q8_0 },
    SewAsrModel { sew_version: "0.11.4", ..BASE_Q8_0 },
    SewAsrModel { sew_version: "0.11.5", ..BASE_Q8_0 },
    SewAsrModel { sew_version: "0.11.7", ..BASE_Q8_0_0_11_7 },
    SewAsrModel { sew_version: "0.11.9", ..BASE_Q8_0_0_11_7 },
    SewAsrModel { sew_version: "0.11.11", ..BASE_Q8_0_0_11_7 },
];

/// Sew's base-q8_0 (candle) and its licence files, as published with 0.9.0
/// and again, unchanged, with 0.9.2, 0.9.3, 0.10.0, 0.10.2, 0.10.3, 0.10.4, 0.10.5, 0.10.6, 0.11.1, 0.11.3, 0.11.4 and 0.11.5.
const BASE_Q8_0: SewAsrModel = SewAsrModel {
    sew_version: "",
    name: "base-q8_0",
    backend: "candle",
    file: "sew-asr-base-q8_0.gguf",
    sha256: "19221e8b84f5ffa4e5589557792302257e445cec8f0c147515049ad86e52937c",
    size: 82_578_976,
    memory_max_mib: 704,
    licences: &[
        SewAsrLicence {
            file: "asr-license-Apache-2.0.txt",
            sha256: "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30",
            size: 11_358,
        },
        SewAsrLicence {
            file: "asr-license-openai-whisper-MIT.txt",
            sha256: "b5d65a59060e68c4ff940e1eddfa6f94b2d68fdf58ed7f4dd57721c997e35e9d",
            size: 1_063,
        },
        SewAsrLicence {
            file: "sew-asr-models-NOTICE.txt",
            sha256: "04716eeb41bc4c8e7d98707100ce248aa6cbd6cec1c3643ec912b87e99972b7f",
            size: 955,
        },
    ],
};

/// Sew's base-q8_0 (candle) as published with 0.11.7: quantized again from the
/// same openai/whisper-base revision with a newer candle (Sew 0.11.6 on;
/// release.json `models[]` `build.candle_rev` 9515d410), so the file and its
/// NOTICE have new hashes. The same size, memory and licence texts as
/// [`BASE_Q8_0`]. Published again, unchanged, with 0.11.9 and 0.11.11.
const BASE_Q8_0_0_11_7: SewAsrModel = SewAsrModel {
    sha256: "1e5914d503b4137767e6019f01d822390262bff814e2aa1bdaab3023af6d41b8",
    licences: &[
        SewAsrLicence {
            file: "asr-license-Apache-2.0.txt",
            sha256: "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30",
            size: 11_358,
        },
        SewAsrLicence {
            file: "asr-license-openai-whisper-MIT.txt",
            sha256: "b5d65a59060e68c4ff940e1eddfa6f94b2d68fdf58ed7f4dd57721c997e35e9d",
            size: 1_063,
        },
        SewAsrLicence {
            file: "sew-asr-models-NOTICE.txt",
            sha256: "3c2cbf8a30bf91e9d715048b3d2f707de55d9a9b633be9be29e3ec590be244ab",
            size: 955,
        },
    ],
    ..BASE_Q8_0
};

/// K2's fixture model for the `test-signer` fixture release 0.0.2
/// (`testdata/sew/sew-asr-test-q8_0.gguf`, never a real model; made by
/// `testdata/sew/make-recording-fixtures.py`).
pub const TEST_ASR_MODELS: &[SewAsrModel] = &[SewAsrModel {
    sew_version: "0.0.2",
    name: "test-q8_0",
    backend: "candle",
    file: "sew-asr-test-q8_0.gguf",
    sha256: "4ff03f6b28aec08b02957c8b8692db4aa50f4d3c61e1cca61aa659ad9e816330",
    size: 3200,
    memory_max_mib: 640,
    licences: &[SewAsrLicence {
        file: "sew-asr-test-LICENSE.txt",
        sha256: "925a8e505c54df2f25afca649e33a3cc4460380423c74c15fd6fe2d3473b8991",
        size: 76,
    }],
}];

/// The model table this build uses (fixtures under `test-signer`).
pub fn asr_models() -> &'static [SewAsrModel] {
    if cfg!(feature = "test-signer") {
        TEST_ASR_MODELS
    } else {
        SEW_ASR_MODELS
    }
}

/// The code a missing or placeholder model pin answers.
pub const MODEL_UNPINNED: &str = "recording_model_unpinned";

/// The model K2 installs with the pinned Sew release.
pub fn pinned_asr_model() -> Result<&'static SewAsrModel, String> {
    model_in(asr_models(), pinned().version)
}

/// The model `models` pins for Sew `version` (pure).
pub fn model_in(models: &'static [SewAsrModel], version: &str) -> Result<&'static SewAsrModel, String> {
    let m = models.iter().find(|m| m.sew_version == version).ok_or_else(|| {
        format!("{MODEL_UNPINNED}: this build pins no speech model for Sew {version} (recording needs Sew 0.9.0 or later)")
    })?;
    if !m.usable() {
        return Err(format!(
            "{MODEL_UNPINNED}: this build has no speech model pin for Sew {version} yet (Sew hasn't published {} with its sha256 and measured memory)",
            m.file
        ));
    }
    Ok(m)
}

// ── the sidecar pins ────────────────────────────────────────────────────

/// Which sidecar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sidecar {
    Recorder,
    Transcriber,
}

impl Sidecar {
    pub const BOTH: [Sidecar; 2] = [Sidecar::Recorder, Sidecar::Transcriber];

    pub fn member(self) -> &'static str {
        match self {
            Sidecar::Recorder => RECORDER_MEMBER,
            Sidecar::Transcriber => TRANSCRIBER_MEMBER,
        }
    }
    pub fn staged(self) -> &'static str {
        match self {
            Sidecar::Recorder => SEW_STAGE_RECORDER_TARBALL,
            Sidecar::Transcriber => SEW_STAGE_TRANSCRIBER_TARBALL,
        }
    }
    pub fn doc_dir(self) -> &'static str {
        match self {
            Sidecar::Recorder => SEW_RECORDER_DOC_DIR,
            Sidecar::Transcriber => SEW_TRANSCRIBER_DOC_DIR,
        }
    }
    pub fn version_json(self) -> &'static str {
        match self {
            Sidecar::Recorder => RECORDER_VERSION_JSON,
            Sidecar::Transcriber => TRANSCRIBER_VERSION_JSON,
        }
    }
    /// `recorder` / `transcriber`.
    pub fn key(self) -> &'static str {
        match self {
            Sidecar::Recorder => "recorder",
            Sidecar::Transcriber => "transcriber",
        }
    }
}

/// The pinned (version, artifact) of a sidecar for `arch`.
pub fn pinned_sidecar(which: Sidecar, arch: &str) -> Result<(&'static str, &'static SewArtifact), String> {
    sidecar_in(pinned(), which, arch)
}

/// [`pinned_sidecar`] of any release (pure).
pub fn sidecar_in(rel: &'static SewRelease, which: Sidecar, arch: &str) -> Result<(&'static str, &'static SewArtifact), String> {
    let side: &'static SewSidecar = match which {
        Sidecar::Recorder => rel.recorder.as_ref(),
        Sidecar::Transcriber => rel.transcriber.as_ref(),
    }
    .ok_or_else(|| format!("this build pins no {} for Sew {}", which.member(), rel.version))?;
    let a = side
        .artifacts
        .iter()
        .find(|a| a.arch == arch)
        .ok_or_else(|| format!("unsupported CPU architecture '{arch}' for {}", which.member()))?;
    if checksum_is_placeholder(a) {
        return Err(format!("refusing to install: this build has no {} pin (placeholder checksum)", which.member()));
    }
    Ok((side.version, a))
}

/// What a staged blob is, by its sha256: one of the pinned sidecar
/// tarballs, the pinned model or one of its licence files. `None`: not
/// this build's pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blob {
    Sidecar(Sidecar),
    Model,
    ModelLicence(&'static SewAsrLicence),
}

pub fn classify(sha256_hex: &str, arch: &str) -> Option<Blob> {
    classify_in(pinned(), asr_models(), sha256_hex, arch)
}

/// [`classify`] against one release and model table (pure).
pub fn classify_in(rel: &'static SewRelease, models: &'static [SewAsrModel], sha256_hex: &str, arch: &str) -> Option<Blob> {
    for s in Sidecar::BOTH {
        if sidecar_in(rel, s, arch).is_ok_and(|(_, a)| a.tarball_sha256.eq_ignore_ascii_case(sha256_hex)) {
            return Some(Blob::Sidecar(s));
        }
    }
    let m = model_in(models, rel.version).ok()?;
    if m.sha256.eq_ignore_ascii_case(sha256_hex) {
        return Some(Blob::Model);
    }
    m.licence_by_sha(sha256_hex).map(Blob::ModelLicence)
}

// ── stdin input ─────────────────────────────────────────────────────────

/// `engine sew recording install|plan`'s stdin: the model Sew installs. It
/// must be the pinned model (the only one the helper stages).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordingRequest {
    pub model: String,
}

impl RecordingRequest {
    pub fn validate(&self) -> Result<&'static SewAsrModel, String> {
        self.validate_against(pinned_asr_model()?)
    }

    /// Against a given pinned model (pure).
    pub fn validate_against(&self, m: &'static SewAsrModel) -> Result<&'static SewAsrModel, String> {
        if self.model != m.name {
            return Err(format!("model refused: {:?} is not the speech model this build pins ({})", self.model, m.name));
        }
        Ok(m)
    }
}

// ── Sew's argv (the ONE place) ──────────────────────────────────────────

/// The global flag a K2-managed Sew wants on its guarded verbs.
pub const I_AM_K2: &str = "--i-am-k2";

/// One Sew step the recording verbs run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SewStep<'a> {
    Install { recorder: &'a str, transcriber: &'a str, model_file: &'a str, model: &'a str },
    Enable,
    Status,
    Plan { model: &'a str },
    Upgrade { recorder: &'a str, transcriber: &'a str },
    /// `sew recording set-model --model-file <f> <name>` (Sew 0.9.0 on):
    /// Sew checks the file against its own pin, writes it under
    /// `/usr/local/share/sew/asr/`, rewrites the transcriber's unit with the
    /// new sha256 and restarts the transcriber when it is active.
    SetModel { model_file: &'a str, model: &'a str },
    Uninstall,
}

/// Sew's argv for a step (the helper appends `--json`).
pub fn sew_argv(step: SewStep) -> Vec<String> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    match step {
        SewStep::Install { recorder, transcriber, model_file, model } => s(&[
            "recording",
            "install",
            "--recorder-tarball",
            recorder,
            "--transcriber-tarball",
            transcriber,
            "--model-file",
            model_file,
            "--model",
            model,
            "--no-start",
            I_AM_K2,
        ]),
        SewStep::Enable => s(&["recording", "enable", I_AM_K2]),
        SewStep::Status => s(&["recording", "status", I_AM_K2]),
        SewStep::Plan { model } => s(&["recording", "plan", "--model", model, I_AM_K2]),
        SewStep::Upgrade { recorder, transcriber } => {
            s(&["recording", "upgrade", "--recorder-tarball", recorder, "--transcriber-tarball", transcriber, "--when-idle", I_AM_K2])
        }
        SewStep::SetModel { model_file, model } => s(&["recording", "set-model", "--model-file", model_file, model, I_AM_K2]),
        SewStep::Uninstall => s(&["recording", "uninstall", "-y", I_AM_K2]),
    }
}

/// One sidecar's `version.json` as Sew wrote it (other keys ignored).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarVersion {
    pub version: String,
    #[serde(default)]
    pub tarball_sha256: Option<String>,
    #[serde(default)]
    pub binary_sha256: Option<String>,
}

/// A `version.json`, strictly: at most [`MAX_VERSION_JSON`] bytes, a plain
/// `x.y.z` version. Root's file, read as untrusted input.
pub fn parse_sidecar_version(bytes: &[u8]) -> Option<SidecarVersion> {
    if bytes.len() > MAX_VERSION_JSON {
        return None;
    }
    let v: SidecarVersion = serde_json::from_slice(bytes).ok()?;
    crate::version::Semver::parse(&v.version)?;
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_release() -> &'static SewRelease {
        crate::sew::TEST_RELEASES.last().expect("fixture releases")
    }

    /// The real pin's model: Sew 0.11.11's base-q8_0, exactly as its
    /// `SHA256SUMS` lists it (vendored, both ways for the model and its
    /// licence files): 0.11.7's file, which was new (quantized again since
    /// 0.11.6), its NOTICE new, the two licence texts the same. 0.11.5's, 0.11.4's, 0.11.3's, 0.11.1's, 0.10.6's, 0.10.5's, 0.10.4's, 0.10.3's, 0.10.2's, 0.10.0's, 0.9.3's and 0.9.2's rows are the same file, as their
    /// own `SHA256SUMS` published it, and 0.9.0's too, as its
    /// `SHA256SUMS-models` published it; an older Sew has no row.
    #[test]
    fn the_real_model_pin_is_sews_0_11_11_base_q8_0_and_equals_its_sums() {
        let pin = crate::sew::SEW_RELEASES.last().expect("real pins");
        assert_eq!(pin.version, "0.11.11");
        let m = model_in(SEW_ASR_MODELS, pin.version).expect("the 0.11.11 model is pinned");
        assert_eq!((m.name, m.backend, m.file), ("base-q8_0", "candle", "sew-asr-base-q8_0.gguf"), "never auto");
        assert!(SEW_ASR_MODELS.iter().all(|m| m.name != "auto"));
        assert_eq!((m.sha256, m.size, m.memory_max_mib), ("1e5914d503b4137767e6019f01d822390262bff814e2aa1bdaab3023af6d41b8", 82_578_976, 704));
        let sha = |b: &str| {
            use sha2::Digest;
            sha2::Sha256::digest(b.as_bytes()).iter().map(|x| format!("{x:02x}")).collect::<String>()
        };
        let rows = |m: &SewAsrModel| {
            let mut want: Vec<String> = vec![format!("{}  {}", m.sha256, m.file)];
            want.extend(m.licences.iter().map(|l| format!("{}  {}", l.sha256, l.file)));
            want.sort();
            want
        };
        // The release's own SHA256SUMS (it also lists Sew's binaries,
        // LICENSE, NOTICE and THIRD_PARTY_NOTICES.md: only the model's lines count).
        let model_lines = |sums: &str| {
            let mut published: Vec<String> =
                sums.lines().filter(|l| l.ends_with(".gguf") || l.contains("  asr-license-") || l.contains("  sew-asr-")).map(str::to_string).collect();
            published.sort();
            published
        };
        // 0.11.11, the pin.
        let sums = include_str!("../testdata/sew/sew-0.11.11.SHA256SUMS");
        assert_eq!(sha(sums), "c4183653aa8eaa987ba38f6b79a2135105f29ad2fe3297ec83f159bc351002ad", "the vendored SHA256SUMS is the published one");
        assert_eq!(rows(m), model_lines(sums), "the model and its licence files, both ways");
        // 0.11.9: the same file and licence files (no model step from 0.11.9).
        let p1111 = m;
        let m = model_in(SEW_ASR_MODELS, "0.11.9").expect("the 0.11.9 model stays pinned");
        let sums = include_str!("../testdata/sew/sew-0.11.9.SHA256SUMS");
        assert_eq!(sha(sums), "4d10fe05e2855bb038838cb6705ff621be222c5e706c6dccd9ec05aeadb2dc40", "the vendored SHA256SUMS is the published one");
        assert_eq!(rows(m), model_lines(sums), "0.11.9's model and its licence files, both ways");
        assert_eq!(rows(m), rows(p1111), "the same model file in 0.11.9 and 0.11.11");
        assert_eq!((m.name, m.backend, m.size, m.memory_max_mib), (p1111.name, p1111.backend, p1111.size, p1111.memory_max_mib));
        // 0.11.7: the same file and licence files (no model step from 0.11.7).
        let p119 = m;
        let m = model_in(SEW_ASR_MODELS, "0.11.7").expect("the 0.11.7 model stays pinned");
        let sums = include_str!("../testdata/sew/sew-0.11.7.SHA256SUMS");
        assert_eq!(sha(sums), "dcb00d86cacfeecef7181c7486e8991d9aa2f3fa8ddf319c4ac97153e57be11e", "the vendored SHA256SUMS is the published one");
        assert_eq!(rows(m), model_lines(sums), "0.11.7's model and its licence files, both ways");
        assert_eq!(rows(m), rows(p119), "the same model file in 0.11.7 and 0.11.9");
        assert_eq!((m.name, m.backend, m.size, m.memory_max_mib), (p119.name, p119.backend, p119.size, p119.memory_max_mib));
        // 0.11.5: the file before Sew quantized it again. Only the model and
        // its NOTICE differ; every older row is 0.11.5's file (`m` below).
        let p117 = m;
        let m = model_in(SEW_ASR_MODELS, "0.11.5").expect("the 0.11.5 model stays pinned");
        let sums = include_str!("../testdata/sew/sew-0.11.5.SHA256SUMS");
        assert_eq!(sha(sums), "c55d50be8f8ae7b7369ef5e83a9c380b4f1b6db879a5785a25b5671acb38f62c", "the vendored SHA256SUMS is the published one");
        assert_eq!(rows(m), model_lines(sums), "0.11.5's model and its licence files, both ways");
        assert_eq!((m.name, m.backend, m.file, m.size, m.memory_max_mib), (p117.name, p117.backend, p117.file, p117.size, p117.memory_max_mib));
        assert_ne!(m.sha256, p117.sha256, "0.11.7 shipped a new model file");
        assert_eq!(&m.licences[..2], &p117.licences[..2], "the same two licence texts");
        assert_eq!((m.licences[2].file, m.licences[2].size), (p117.licences[2].file, p117.licences[2].size));
        assert_ne!(m.licences[2].sha256, p117.licences[2].sha256, "a new NOTICE");
        // 0.11.4: the same file.
        let p114 = model_in(SEW_ASR_MODELS, "0.11.4").expect("the 0.11.4 model stays pinned");
        let sums = include_str!("../testdata/sew/sew-0.11.4.SHA256SUMS");
        assert_eq!(sha(sums), "082839cd0aafb8f6cae4cff92f9b210bae8fbf52f377ea821362e590a01b6d26", "the vendored SHA256SUMS is the published one");
        assert_eq!(rows(p114), model_lines(sums), "0.11.4's model and its licence files, both ways");
        assert_eq!(rows(p114), rows(m), "the same model file in 0.11.4 and 0.11.5");
        // 0.11.3: the same file.
        let p113 = model_in(SEW_ASR_MODELS, "0.11.3").expect("the 0.11.3 model stays pinned");
        let sums = include_str!("../testdata/sew/sew-0.11.3.SHA256SUMS");
        assert_eq!(sha(sums), "c10cd9c7487dc05c0f74d3184624826670013949db50ef4e8a35cc3fcd1168b9", "the vendored SHA256SUMS is the published one");
        assert_eq!(rows(p113), model_lines(sums), "0.11.3's model and its licence files, both ways");
        assert_eq!(rows(p113), rows(m), "the same model file in 0.11.3 and 0.11.5");
        // 0.11.1: the same file.
        let p111 = model_in(SEW_ASR_MODELS, "0.11.1").expect("the 0.11.1 model stays pinned");
        let sums = include_str!("../testdata/sew/sew-0.11.1.SHA256SUMS");
        assert_eq!(sha(sums), "6f42ab68714a57d3552b1b4a4d21400f39167bc76cc49868e7f69ec6fb715438", "the vendored SHA256SUMS is the published one");
        assert_eq!(rows(p111), model_lines(sums), "0.11.1's model and its licence files, both ways");
        assert_eq!(rows(p111), rows(m), "the same model file in 0.11.1 and 0.11.5");
        // 0.10.6: the same file.
        let p106 = model_in(SEW_ASR_MODELS, "0.10.6").expect("the 0.10.6 model stays pinned");
        let sums = include_str!("../testdata/sew/sew-0.10.6.SHA256SUMS");
        assert_eq!(sha(sums), "6a0a29dc80392d345792ca7e9ed4774ff5b6d5dd1f5c81d856dbdcc5baa7c6f4", "the vendored SHA256SUMS is the published one");
        assert_eq!(rows(p106), model_lines(sums), "0.10.6's model and its licence files, both ways");
        assert_eq!(rows(p106), rows(m), "the same model file in 0.10.6 and 0.11.5");
        // 0.10.5: the same file.
        let p105 = model_in(SEW_ASR_MODELS, "0.10.5").expect("the 0.10.5 model stays pinned");
        let sums = include_str!("../testdata/sew/sew-0.10.5.SHA256SUMS");
        assert_eq!(sha(sums), "2cb14372555b9a866e73ea0753393ed497e6fc13996c853686506f8032d4b84f", "the vendored SHA256SUMS is the published one");
        assert_eq!(rows(p105), model_lines(sums), "0.10.5's model and its licence files, both ways");
        assert_eq!(rows(p105), rows(m), "the same model file in 0.10.5 and 0.11.5");
        // 0.10.4: the same file.
        let p104 = model_in(SEW_ASR_MODELS, "0.10.4").expect("the 0.10.4 model stays pinned");
        let sums = include_str!("../testdata/sew/sew-0.10.4.SHA256SUMS");
        assert_eq!(sha(sums), "8fdcdf24d5db5c1a46dec63f3219e7f6f90e036b5fcc291744bab5ded754b1f0", "the vendored SHA256SUMS is the published one");
        assert_eq!(rows(p104), model_lines(sums), "0.10.4's model and its licence files, both ways");
        assert_eq!(rows(p104), rows(m), "the same model file in 0.10.4 and 0.11.5");
        // 0.10.3: the same file.
        let p103 = model_in(SEW_ASR_MODELS, "0.10.3").expect("the 0.10.3 model stays pinned");
        let sums = include_str!("../testdata/sew/sew-0.10.3.SHA256SUMS");
        assert_eq!(sha(sums), "c5d18339dcccc4af27390ea447ba7d3a64f9766ebc7afe4e58ad5cf32c8c7c67", "the vendored SHA256SUMS is the published one");
        assert_eq!(rows(p103), model_lines(sums), "0.10.3's model and its licence files, both ways");
        assert_eq!(rows(p103), rows(m), "the same model file in 0.10.3 and 0.11.5");
        // 0.10.2: the same file.
        let p102 = model_in(SEW_ASR_MODELS, "0.10.2").expect("the 0.10.2 model stays pinned");
        let sums = include_str!("../testdata/sew/sew-0.10.2.SHA256SUMS");
        assert_eq!(sha(sums), "1b1ae068e250b9bd0ec18a504507379cdfb755d6bb168c09b76f9f705a73ae33", "the vendored SHA256SUMS is the published one");
        assert_eq!(rows(p102), model_lines(sums), "0.10.2's model and its licence files, both ways");
        assert_eq!(rows(p102), rows(m), "the same model file in 0.10.2 and 0.11.5");
        // 0.10.0: the same file.
        let p100 = model_in(SEW_ASR_MODELS, "0.10.0").expect("the 0.10.0 model stays pinned");
        let sums = include_str!("../testdata/sew/sew-0.10.0.SHA256SUMS");
        assert_eq!(sha(sums), "4b3bce65cec92e144811a77365390de2946543cc4a83cff048055317f1f6905a", "the vendored SHA256SUMS is the published one");
        assert_eq!(rows(p100), model_lines(sums), "0.10.0's model and its licence files, both ways");
        assert_eq!(rows(p100), rows(m), "the same model file in 0.10.0 and 0.11.5");
        // 0.9.3: the same file.
        let p93 = model_in(SEW_ASR_MODELS, "0.9.3").expect("the 0.9.3 model stays pinned");
        let sums = include_str!("../testdata/sew/sew-0.9.3.SHA256SUMS");
        assert_eq!(sha(sums), "2811b8e144cf90da7ed763c4d41807a7058c510aa62ce79db36c73ab00837264", "the vendored SHA256SUMS is Sew's");
        assert_eq!(rows(p93), model_lines(sums), "0.9.3's model and its licence files, both ways");
        assert_eq!(rows(p93), rows(m), "the same model file in 0.9.3 and 0.11.5");
        // 0.9.2: the same file.
        let prev = model_in(SEW_ASR_MODELS, "0.9.2").expect("the 0.9.2 model stays pinned");
        let sums = include_str!("../testdata/sew/sew-0.9.2.SHA256SUMS");
        assert_eq!(sha(sums), "8e9a63bb00acb76d14eb91d5fe927bc2b247bd1d4ef40422a3ea7a2654a3f25d", "the vendored SHA256SUMS is the published one");
        assert_eq!(rows(prev), model_lines(sums), "0.9.2's model and its licence files, both ways");
        assert_eq!(rows(prev), rows(m), "the same model file in 0.9.2 and 0.11.5");
        // 0.9.0: the same file, from its SHA256SUMS-models.
        let old = model_in(SEW_ASR_MODELS, "0.9.0").expect("the 0.9.0 model stays pinned");
        let sums = include_str!("../testdata/sew/sew-0.9.0.SHA256SUMS-models");
        assert_eq!(sha(sums), "9ae56512521e96c2898b2c0020b083b7c8d19d1251d63b7c411de52b06b79159", "the vendored SHA256SUMS-models is the published one");
        let mut published: Vec<String> =
            sums.lines().filter(|l| l.ends_with(".gguf") || l.contains("license") || l.contains("NOTICE")).map(str::to_string).collect();
        published.sort();
        assert_eq!(rows(old), published, "0.9.0's model and its licence files, both ways");
        assert_eq!(rows(old), rows(m), "the same model file in both releases");
        assert_eq!(m.licences.len(), 3, "two licence texts and the NOTICE");
        assert_eq!(p117.licences.len(), 3, "two licence texts and the NOTICE");
        // A wrong file is no blob of the pin: the stage refuses it before Sew.
        let wrong = "0".repeat(64);
        assert_eq!(classify_in(pin, SEW_ASR_MODELS, &wrong, "x86_64"), None);
        assert_eq!(classify_in(pin, SEW_ASR_MODELS, p117.sha256, "x86_64"), Some(Blob::Model));
        for l in p117.licences {
            assert_eq!(classify_in(pin, SEW_ASR_MODELS, l.sha256, "aarch64"), Some(Blob::ModelLicence(l)));
            assert!(l.usable(), "{l:?}");
        }
        // 0.11.5's model file and NOTICE are no blobs of the 0.11.11 pin.
        assert_eq!(classify_in(pin, SEW_ASR_MODELS, m.sha256, "x86_64"), None);
        assert_eq!(classify_in(pin, SEW_ASR_MODELS, m.licences[2].sha256, "x86_64"), None);
        // An older Sew has no row at all.
        let e = model_in(SEW_ASR_MODELS, "0.8.3").unwrap_err();
        assert!(e.starts_with(MODEL_UNPINNED) && e.contains("recording needs Sew 0.9.0"), "{e}");
    }

    /// A model row without its licence files is never installable.
    #[test]
    fn a_model_without_its_licences_is_unpinned() {
        static BARE: [SewAsrModel; 1] = [SewAsrModel { licences: &[], ..SEW_ASR_MODELS[0] }];
        let e = model_in(&BARE, "0.9.0").unwrap_err();
        assert!(e.starts_with(MODEL_UNPINNED), "{e}");
        static ODD: [SewAsrLicence; 1] = [SewAsrLicence { file: "../x", sha256: "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30", size: 1 }];
        static BAD_NAME: [SewAsrModel; 1] = [SewAsrModel { licences: &ODD, ..SEW_ASR_MODELS[0] }];
        assert!(model_in(&BAD_NAME, "0.9.0").is_err(), "a licence file name is a plain name");
    }

    #[test]
    fn the_fixture_release_pins_both_sidecars_and_a_model() {
        let rel = fixture_release();
        let (v, r) = sidecar_in(rel, Sidecar::Recorder, "x86_64").expect("recorder");
        let (_, t) = sidecar_in(rel, Sidecar::Transcriber, "x86_64").expect("transcriber");
        assert_eq!(v, "0.0.2");
        let c = |sha: &str| classify_in(rel, TEST_ASR_MODELS, sha, "x86_64");
        assert_eq!(c(r.tarball_sha256), Some(Blob::Sidecar(Sidecar::Recorder)));
        assert_eq!(c(&t.tarball_sha256.to_uppercase()), Some(Blob::Sidecar(Sidecar::Transcriber)));
        let m = model_in(TEST_ASR_MODELS, rel.version).expect("model");
        assert_eq!(c(m.sha256), Some(Blob::Model));
        assert_eq!(c(m.licences[0].sha256), Some(Blob::ModelLicence(&m.licences[0])));
        assert_eq!(c(&"0".repeat(64)), None, "anything else is no pin");
        assert_eq!(c(r.binary_sha256), None, "a bare binary is not a tarball");
        assert!(sidecar_in(rel, Sidecar::Recorder, "riscv64").is_err());
        // The real pin's sidecars are known too.
        let real = crate::sew::SEW_RELEASES.last().expect("real pins");
        let (_, rr) = sidecar_in(real, Sidecar::Recorder, "x86_64").expect("the real pin pins the recorder");
        assert_eq!(classify_in(real, SEW_ASR_MODELS, rr.tarball_sha256, "x86_64"), Some(Blob::Sidecar(Sidecar::Recorder)));
    }

    /// The fixture files match the fixture pins byte for byte.
    #[test]
    fn the_fixture_files_hash_to_the_fixture_pins() {
        use sha2::Digest;
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/sew");
        let sha = |f: &str| -> String {
            let b = std::fs::read(dir.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
            sha2::Sha256::digest(&b).iter().map(|x| format!("{x:02x}")).collect()
        };
        let rel = fixture_release();
        for s in Sidecar::BOTH {
            let f = format!("{}-0.0.2-x86_64-unknown-linux-gnu.tar.gz", s.member());
            assert_eq!(sha(&f), sidecar_in(rel, s, "x86_64").expect("pinned").1.tarball_sha256, "{f}");
        }
        let m = &TEST_ASR_MODELS[0];
        assert_eq!(sha(m.file), m.sha256);
        assert_eq!(std::fs::metadata(dir.join(m.file)).expect("model").len(), m.size);
        for l in m.licences {
            assert_eq!(sha(l.file), l.sha256, "{}", l.file);
            assert_eq!(std::fs::metadata(dir.join(l.file)).expect("licence").len(), l.size);
        }
    }

    #[test]
    fn the_request_names_only_the_pinned_model() {
        assert!(serde_json::from_str::<RecordingRequest>(r#"{"model":"x","path":"/etc/shadow"}"#).is_err(), "unknown keys refused");
        let m = &TEST_ASR_MODELS[0];
        assert!(RecordingRequest { model: "test-q8_0".into() }.validate_against(m).is_ok());
        for bad in ["auto", "small-q8_0", "", "../x"] {
            assert!(RecordingRequest { model: bad.into() }.validate_against(m).is_err(), "{bad}");
        }
    }

    #[test]
    fn sews_argv_carries_i_am_k2_on_every_guarded_verb_and_never_auto() {
        let inst = sew_argv(SewStep::Install { recorder: "/r.tgz", transcriber: "/t.tgz", model_file: "/m.gguf", model: "base-q8_0" });
        assert_eq!(
            inst,
            [
                "recording",
                "install",
                "--recorder-tarball",
                "/r.tgz",
                "--transcriber-tarball",
                "/t.tgz",
                "--model-file",
                "/m.gguf",
                "--model",
                "base-q8_0",
                "--no-start",
                "--i-am-k2"
            ]
        );
        for step in [SewStep::Enable, SewStep::Uninstall, SewStep::Upgrade { recorder: "/r", transcriber: "/t" }] {
            assert!(sew_argv(step).iter().any(|a| a == I_AM_K2), "{step:?}");
        }
        assert_eq!(sew_argv(SewStep::Uninstall), ["recording", "uninstall", "-y", "--i-am-k2"]);
        // Sew 0.9.0's final argv: the read-only verbs carry it too.
        assert_eq!(sew_argv(SewStep::Status), ["recording", "status", "--i-am-k2"]);
        assert_eq!(sew_argv(SewStep::Plan { model: "base-q8_0" }), ["recording", "plan", "--model", "base-q8_0", "--i-am-k2"]);
        assert_eq!(
            sew_argv(SewStep::Upgrade { recorder: "/r", transcriber: "/t" }),
            ["recording", "upgrade", "--recorder-tarball", "/r", "--transcriber-tarball", "/t", "--when-idle", "--i-am-k2"]
        );
        assert_eq!(sew_argv(SewStep::Enable), ["recording", "enable", "--i-am-k2"]);
        assert!(!inst.iter().any(|a| a == "auto"));
        // Sew 0.11.7's `sew recording set-model --model-file <FILE> <NAME>`:
        // the name is positional, never auto.
        assert_eq!(
            sew_argv(SewStep::SetModel { model_file: "/m.gguf", model: "base-q8_0" }),
            ["recording", "set-model", "--model-file", "/m.gguf", "base-q8_0", "--i-am-k2"]
        );
    }

    /// The staged licence paths sit beside the staged model, by pinned name.
    #[test]
    fn licences_stage_beside_the_model() {
        let dir = SEW_STAGE_ASR_MODEL.rsplit_once('/').expect("dir").0;
        for l in SEW_ASR_MODELS[0].licences.iter().chain(TEST_ASR_MODELS[0].licences) {
            assert_eq!(staged_licence(l.file), format!("{dir}/{}", l.file));
        }
    }

    #[test]
    fn the_fit_rule_matches_sews_table() {
        // docs/recording.md: shared 8 GiB, voice's units 3,200 MiB.
        let (fits, sum, budget) = shared_fit(8192, 1216 + 1216 + 768, 692);
        assert_eq!((sum, budget), (4404, 8192 - 3276 - 512));
        assert!(fits, "base-q8_0 at ≤ 692 MiB fits");
        assert!(!shared_fit(8192, 3200, 1075).0, "small-q8_0 does not");
    }

    #[test]
    fn sidecar_versions_are_read_strictly() {
        let ok = br#"{"version":"0.9.0","line":"0.9","tarball_sha256":"aa","binary_sha256":"bb"}"#;
        assert_eq!(parse_sidecar_version(ok).expect("parses").version, "0.9.0");
        assert!(parse_sidecar_version(br#"{"version":"0.9.0-rc1"}"#).is_none());
        assert!(parse_sidecar_version(&vec![b' '; MAX_VERSION_JSON + 1]).is_none());
        assert!(parse_sidecar_version(b"not json").is_none());
    }
}
