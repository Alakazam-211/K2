//! The verb catalog (`prd-k2-root-helper-v1` §7): one exact argv per verb,
//! its class (`open` = safe whoever asks; `daemon` = caller must be the
//! daemon's main process, §6), its stdin cap, and whether it takes the
//! global lock.
//!
//! Rules (§5.3): argv is an exact match. Tokens are enum names, never
//! paths. Ids are validated by one rule per kind. Meta characters, empty
//! tokens and extra tokens are refused. Refusals are static strings: caller
//! bytes are never echoed.

/// Exit codes (§5.2).
pub mod exit {
    pub const OK: i32 = 0;
    /// Refused argv.
    pub const ARGV: i32 = 2;
    /// Refused state (unit running, no space, missing view, missing file).
    pub const STATE: i32 = 3;
    /// Signature or self-update refusal.
    pub const SIGNATURE: i32 = 4;
    /// I/O failure.
    pub const IO: i32 = 5;
    /// The caller is not the K2 daemon's main process.
    pub const NOT_DAEMON: i32 = 77;
}

/// Stdin caps.
pub const CAP_TEMPLATE: usize = 64 * 1024;
pub const CAP_SQL: usize = 64 * 1024;
pub const CAP_INSTALL_BIN: usize = 256 * 1024 * 1024;
/// `helper self-update` (`<u32 BE sig len><sig><ELF>`) in helpers from
/// [`SELF_UPDATE_BIG_CAP_FROM`] on. Helpers before it enforce
/// [`CAP_SELF_UPDATE_LEGACY`]; the daemon sends each helper only what its
/// own cap takes ([`self_update_cap_of`]).
pub const CAP_SELF_UPDATE: usize = 32 * 1024 * 1024;
/// The self-update cap of every helper up to 0.46.17. Their stdin read
/// refuses more, so a release's helper must fit it while such helpers are
/// in the field (scripts/lib/root-helper-size.sh gates the build).
pub const CAP_SELF_UPDATE_LEGACY: usize = 8 * 1024 * 1024;
/// The first helper version whose self-update takes [`CAP_SELF_UPDATE`].
pub const SELF_UPDATE_BIG_CAP_FROM: crate::version::Semver = crate::version::Semver(0, 46, 18, 0);
/// What the release gate keeps free under a cap for the signature and its
/// length prefix (a minisign signature is about 300 bytes).
pub const SELF_UPDATE_SIG_ROOM: usize = 4096;

/// The self-update payload cap of an installed helper that reported
/// `version` (`helper version`). Unknown or unreadable: the legacy cap (a
/// helper that can't say it is new is treated as old).
pub fn self_update_cap_of(version: Option<&str>) -> usize {
    match version.and_then(crate::version::Semver::parse) {
        Some(v) if v >= SELF_UPDATE_BIG_CAP_FROM => CAP_SELF_UPDATE,
        _ => CAP_SELF_UPDATE_LEGACY,
    }
}
/// `apps install-engine`: `<u32 BE sig len><sig><ELF>` of k2-app-engine.
pub const CAP_ENGINE: usize = 64 * 1024 * 1024;
/// `engine sew rotate-master`: 43 base64url chars + an optional `\n`.
pub const CAP_SEW_KEY: usize = 64;
/// `engine sew install|config|media install`: one small JSON object.
pub const CAP_SEW_JSON: usize = 64 * 1024;
/// `pg copy-roles`: one small JSON object (at most 256 role names).
pub const CAP_ROLES: usize = 32 * 1024;
/// `pg move-restore`: `{"role": …, "password": …}`.
pub const CAP_MOVE_LOGIN: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// Read-only, converges to a state K2 would set anyway, only restarts a
    /// service, or is gated by a signature or sha pin.
    Open,
    /// Loses data, disables a service, sets a credential, hands over a
    /// secret, or undoes anti-rollback.
    Daemon,
}

impl Class {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Daemon => "daemon",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Legacy {
    Mail,
    Pg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MkdirTarget {
    Config,
    Data,
    Log,
    DropinDir,
}

impl MkdirTarget {
    /// The mode `mail mkdir` gives the target, new or existing (protocol
    /// 17): Stalwart's config, data and log dirs
    /// [`crate::paths::STALWART_TREE_MASK`] (`0750`, Stalwart's alone); the
    /// systemd drop-in dir `0755` (systemd reads it, it holds no secret).
    pub fn mode(self) -> u32 {
        match self {
            MkdirTarget::Config | MkdirTarget::Data | MkdirTarget::Log => {
                crate::paths::STALWART_TREE_MASK
            }
            MkdirTarget::DropinDir => 0o755,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChownTarget {
    Config,
    Data,
    Log,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoveTarget {
    Unit,
    DropinDir,
    Bin,
    Data,
    Log,
    Config,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailSystemctl {
    DaemonReload,
    EnableNow,
    Restart,
    Stop,
    DisableNow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PgOp {
    Start,
    Restart,
    Enable,
    Stop,
    Disable,
    IsActive,
}

/// `postgresql`, `postgresql.service` or `postgresql@<n>-main`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgUnit(String);

impl PgUnit {
    pub fn parse(s: &str) -> Option<Self> {
        let ok = s == "postgresql"
            || s == "postgresql.service"
            || s.strip_prefix("postgresql@")
                .and_then(|r| r.strip_suffix("-main"))
                .is_some_and(|n| {
                    !n.is_empty() && n.len() <= 2 && n.bytes().all(|b| b.is_ascii_digit())
                });
        ok.then(|| Self(s.to_string()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// `^[a-z0-9_]{1,63}$`, not `template0`/`template1` (RH10: `k2 db create
/// --name` makes names without the `ws_` prefix).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbName(String);

impl DbName {
    pub fn parse(s: &str) -> Option<Self> {
        let ok = !s.is_empty()
            && s.len() <= 63
            && s != "template0"
            && s != "template1"
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        ok.then(|| Self(s.to_string()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// `pg allow-conn` modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnMode {
    On,
    Quiesce,
    Off,
    /// Protocol 10 (`pgdual`): the cut-over's write block. Like `quiesce`
    /// but the logical walsender keeps streaming (L6).
    QuiesceRepl,
}

impl ConnMode {
    pub fn parse(t: &str) -> Option<Self> {
        Some(match t {
            "on" => Self::On,
            "quiesce" => Self::Quiesce,
            "off" => Self::Off,
            "quiesce-repl" => Self::QuiesceRepl,
            _ => return None,
        })
    }
    pub fn token(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Quiesce => "quiesce",
            Self::Off => "off",
            Self::QuiesceRepl => "quiesce-repl",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PsqlFlags {
    pub on_error_stop: bool,
    pub tuples_only: bool,
    pub unaligned: bool,
}

/// `engine sew systemctl <op>`: fixed unit sets, never a unit name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SewSystemctl {
    /// `enable sew-db.service sew.service sew-backup.timer sew-drill.timer`
    Enable,
    /// `start sew-db.service`
    StartDb,
    /// `start sew-migrate.service` (runs the binary's own migrations)
    Migrate,
    /// `start sew.service sew-backup.timer sew-drill.timer`
    Start,
    /// `restart sew.service`
    Restart,
    /// `stop sew.service` (boot enablement untouched)
    Stop,
    /// `disable --now sew.service sew-db.service sew-backup.timer sew-drill.timer`
    DisableNow,
    /// `reset-failed` on Sew's units (protocol 11, 0.46.6: the first step of
    /// `k2 hostchat restart`, S32 Q2): clears a hit start limit.
    ResetFailed,
}

impl SewSystemctl {
    pub fn token(self) -> &'static str {
        match self {
            Self::Enable => "enable",
            Self::StartDb => "start-db",
            Self::Migrate => "migrate",
            Self::Start => "start",
            Self::Restart => "restart",
            Self::Stop => "stop",
            Self::DisableNow => "disable-now",
            Self::ResetFailed => "reset-failed",
        }
    }
    fn parse(t: &str) -> Option<Self> {
        Some(match t {
            "enable" => Self::Enable,
            "start-db" => Self::StartDb,
            "migrate" => Self::Migrate,
            "start" => Self::Start,
            "restart" => Self::Restart,
            "stop" => Self::Stop,
            "disable-now" => Self::DisableNow,
            "reset-failed" => Self::ResetFailed,
            _ => return None,
        })
    }
    pub const ALL: [SewSystemctl; 8] =
        [Self::Enable, Self::StartDb, Self::Migrate, Self::Start, Self::Restart, Self::Stop, Self::DisableNow, Self::ResetFailed];
}

/// The `engine sew` namespace (protocol 7, Sew S29 K11). Argv is enum
/// tokens plus, for purge and restore, one validated id
/// ([`crate::sew::install_id_ok`], [`crate::sew::bundle_id_ok`]). URLs,
/// hosts, paths and keys come on stdin as JSON or key text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SewVerb {
    /// Pin, on-disk binary (sha → known version), staged tarballs, units,
    /// config/data presence. Read-only.
    Status,
    /// Stdin: the core release tarball. Kept only when its sha256 is the
    /// pin's for this arch.
    Stage,
    /// Stdin: a `sew-media` release tarball. The pin's is staged (as the
    /// core's); an OLDER release's of this build's table is kept instead
    /// (`crate::sew::SEW_KEEP_DIR`) for a rollback's `media rollback`
    /// (protocol 8). Anything else is refused.
    StageMedia,
    /// Remove the staged files.
    Unstage,
    /// Install `sew` from the staged tarball when `/usr/local/bin/sew` is
    /// absent (member sha = pin). Never replaces an installed binary.
    InstallBin,
    /// Stdin: [`crate::sew::InstallRequest`]. `sew install --config-json
    /// <staged json> --master-key-from - --no-start`, then the daemon's uid
    /// (from the caller check) into `[mgmt] allow_uids` (SW7).
    Install,
    /// Stdin: [`crate::sew::ReconfigureRequest`] (protocol 11, 0.46.6):
    /// `sew install --reconfigure --config-json <staged json>` on an
    /// existing install of the pinned version, after an upgrade from Sew
    /// 0.3.0 (Sew 2026-10-27). Same inputs as `install` (provider, K2's
    /// JWKS, `pg_major`, the daemon's uid from the caller check) and no
    /// master key: the install's keys stay. Sew restarts nothing; the
    /// daemon restarts `sew` after.
    InstallReconfigure,
    /// Stdin: [`crate::sew::ConfigRequest`] → `sew config set` per key.
    Config,
    Systemctl(SewSystemctl),
    /// `sew upgrade --binary <the staged pin tarball's sew member>
    /// --sha256 <pin binary_sha256>` run by the known installed binary
    /// (protocol 8: `--binary`, never `--tarball`: Sew 0.1.x takes only a
    /// one-member tarball, and 0.2.0 on ship the notices beside `sew`).
    /// Sew backs up, swaps, migrates, checks health and rolls back by
    /// itself; its exit code comes back as data, a refusal with its reason.
    Upgrade,
    /// `engine sew upgrade accept-binary <sha256>` (0.46.5, item 12): the
    /// owner accepted the installed binary by its exact sha256 (the daemon
    /// asks the owner AND a fresh vault confirm). The helper re-hashes
    /// `/usr/local/bin/sew` and runs it ONLY when it is exactly that sha and
    /// not a release K2 knows; the target is always the pin. Additive argv:
    /// an older helper refuses it (exit 2) before anything runs.
    UpgradeAcceptBinary(String),
    /// `sew upgrade --rollback` (never `--accept-data-loss-since`).
    Rollback,
    /// `engine sew rollback accept-data-loss <bundle-id>` (protocol 11,
    /// `namespaces.sewrbloss`): the person-only emergency
    /// rollback across a schema change, `sew upgrade --rollback
    /// --accept-data-loss-since=<bundle-id>` (the pre-upgrade bundle the
    /// daemon recorded). The daemon takes a fresh backup first and asks a
    /// person with a confirm; the helper only runs it. Additive argv: an
    /// older helper refuses it (exit 2) before anything runs.
    RollbackAcceptDataLoss(String),
    /// `sew uninstall` (data, config and secrets kept).
    Uninstall,
    /// `sew uninstall --purge --yes-delete-all-data=<id>` [`--keep-backups`].
    Purge { install_id: String, keep_backups: bool },
    Doctor,
    /// Stdin: the new master key text → `sew keys rotate-master --new-from -`.
    RotateMaster,
    /// `sew keys drop-prev`.
    DropPrev,
    // No backup verbs: since Sew SW15 the daemon makes and lists backups
    // over Sew's mgmt socket (`POST /mgmt/v1/backup`, `GET /mgmt/v1/backups`)
    // as itself; only restore needs root (`sew restore`, Sew has no mgmt
    // restore).
    /// Stop `sew.service`, `sew restore <id> --replace` (Sew takes its
    /// safety bundle first), start it again.
    Restore(String),
    /// The mgmt token (`sewsvc_…`) for the daemon: SW7 lets its uid onto the
    /// socket without the `sew-mgmt` group, so it can't read the file.
    Token,
    /// Stdin: [`crate::sew::MirrorDirRequest`] (protocol 12, 0.46.8,
    /// `namespaces.sewmirror`): create Sew's keyring mirror folder
    /// `<ship path>/sew-keyring-<install id>/` owned by `sew:sew`, mode 0700,
    /// never through a link (SW-8; the daemon then points `keys.mirror.path`
    /// at it with `config`). The ship folder must exist; an existing mirror
    /// folder is kept (owner and mode reset). Sew writes the mirror as `sew`,
    /// which the daemon can't create for it.
    MirrorDir,
    /// `engine sew box-backup` (protocol 13, 0.46.9,
    /// `namespaces.sewboxbackup`; read-only, no stdin, no argv beyond the
    /// verb): [`crate::box_backup::BoxBackupFacts`], the box backup
    /// client's fixed `paths` and `excludes` files and whether its timer is
    /// enabled. Never its `env` (the restic password).
    BoxBackup,
    /// Stdin: [`crate::sew::MediaRequest`] → `sew media install
    /// --config-json` with the staged media tarball (Sew writes its own
    /// sysctl drop-in when `sysctl` is `apply`). TURN TLS PEM text in the
    /// request is written to the helper's fixed staging files (K13).
    MediaInstall,
    /// `sew media uninstall -y` (0.46.3: `-y` answers Sew's "Live calls
    /// end." prompt, which refuses with no terminal; the daemon asks the
    /// person first).
    MediaUninstall,
    /// `sew media upgrade --tarball <staged pin media tarball> --now`, run
    /// by the installed core once it IS the pin (protocol 8): the sidecar
    /// pins are baked into the `sew` binary, so the daemon upgrades the core
    /// first, checks it, and only then the voice engine. Sew swaps, drains,
    /// restarts and rolls back the engine by itself; exit code as data.
    MediaUpgrade,
    /// The reverse of `media upgrade` (protocol 8, Sew 2026-10-17): after a
    /// core rollback, the OLD (installed) core runs `sew media upgrade
    /// --tarball <kept engine tarball of its own release> --now`. Refused,
    /// with nothing run, when that tarball is not kept.
    MediaRollback,
    /// Stdin: [`crate::sew::MediaRequest`] (no tarball) → `sew media install
    /// --reconfigure --config-json`: a new `voice.public_url`, node IP or
    /// TURN material on an installed engine (K13). `restart_now` adds
    /// `--restart --now` (a new node IP: calls on the old one are already
    /// broken, so the engine drains and restarts at once).
    MediaReconfigure { restart_now: bool },
    /// Stdin: [`crate::sew::TurnCertRequest`] → `sew media turn-cert --cert
    /// <staged> --key <staged> --when-idle` (renewal, K13).
    MediaTurnCert,
    /// `sew media status` (read-only).
    MediaStatus,
    /// `sew media enable` / `sew media disable -y` (start / drain and stop;
    /// `-y` answers Sew's "Disable voice?" prompt, 0.46.3).
    MediaEnable,
    MediaDisable,
    /// `sew media probe-record --udp <r> --tcp <r> --turn-tls <r> --from k2`
    /// (an outside probe's results, each `ok`|`fail`).
    MediaProbeRecord { udp: bool, tcp: bool, tls: bool },
    // ── recording (protocol 15, 0.46.11 K-a, `namespaces.sewrecording`;
    // `crate::sew_recording`) ─────────────────────────────────────────────
    /// `engine sew recording stage`. Stdin: one blob, staged only when its
    /// sha256 is this build's pinned `sew-recorder` or `sew-transcriber`
    /// tarball (its binary member checked too) or the pinned speech model;
    /// anything else is refused before it is written.
    StageRecording,
    /// `engine sew recording install`. Stdin:
    /// [`crate::sew_recording::RecordingRequest`] (the pinned model's name).
    /// Re-checks the three staged files, then runs `sew recording install
    /// … --no-start` and `sew recording enable` (both `--i-am-k2`).
    RecordingInstall,
    /// `engine sew recording status` (read-only): `sew recording status`
    /// plus each sidecar's `version.json`.
    RecordingStatus,
    /// `engine sew recording plan` (read-only): `sew recording plan` for the
    /// pinned model (a Sew without the verb answers its own exit code).
    RecordingPlan,
    /// `engine sew recording upgrade`: the staged pinned sidecars to `sew
    /// recording upgrade … --when-idle` (after a Sew upgrade).
    RecordingUpgrade,
    /// `engine sew recording set-model` (protocol 20, `namespaces.sewsetmodel`):
    /// the staged pinned speech model to `sew recording set-model --model-file
    /// <staged> <name>` (`--i-am-k2`), for a box whose installed model is not
    /// the pin's (Sew 0.11.7 publishes a new base-q8_0 file). Re-checks the
    /// staged model and every pinned licence file first; on Sew's success the
    /// licence files replace the installed ones. No stdin: the model is the
    /// pin's, by name.
    RecordingSetModel,
    /// `engine sew recording uninstall`: `sew recording uninstall -y`
    /// (sidecars and the model go; recordings stay).
    RecordingUninstall,
}

impl SewVerb {
    fn parse(rest: &[&str]) -> Option<Self> {
        Some(match rest {
            ["status"] => Self::Status,
            ["stage"] => Self::Stage,
            ["stage-media"] => Self::StageMedia,
            ["unstage"] => Self::Unstage,
            ["install-bin"] => Self::InstallBin,
            ["install"] => Self::Install,
            ["install", "reconfigure"] => Self::InstallReconfigure,
            ["config"] => Self::Config,
            ["systemctl", op] => Self::Systemctl(SewSystemctl::parse(op)?),
            ["upgrade"] => Self::Upgrade,
            ["upgrade", "accept-binary", sha] if crate::sew::accept_sha_ok(sha) => Self::UpgradeAcceptBinary(sha.to_string()),
            ["rollback"] => Self::Rollback,
            ["rollback", "accept-data-loss", id] if crate::sew::bundle_id_ok(id) => Self::RollbackAcceptDataLoss(id.to_string()),
            ["uninstall"] => Self::Uninstall,
            ["purge", id] if crate::sew::install_id_ok(id) => {
                Self::Purge { install_id: id.to_string(), keep_backups: false }
            }
            ["purge", id, "keep-backups"] if crate::sew::install_id_ok(id) => {
                Self::Purge { install_id: id.to_string(), keep_backups: true }
            }
            ["doctor"] => Self::Doctor,
            ["rotate-master"] => Self::RotateMaster,
            ["drop-prev"] => Self::DropPrev,
            ["restore", id] if crate::sew::bundle_id_ok(id) => Self::Restore(id.to_string()),
            ["token"] => Self::Token,
            ["mirror-dir"] => Self::MirrorDir,
            ["box-backup"] => Self::BoxBackup,
            ["media", "install"] => Self::MediaInstall,
            ["media", "uninstall"] => Self::MediaUninstall,
            ["media", "upgrade"] => Self::MediaUpgrade,
            ["media", "rollback"] => Self::MediaRollback,
            ["media", "reconfigure"] => Self::MediaReconfigure { restart_now: false },
            ["media", "reconfigure", "restart-now"] => Self::MediaReconfigure { restart_now: true },
            ["media", "turn-cert"] => Self::MediaTurnCert,
            ["media", "status"] => Self::MediaStatus,
            ["media", "enable"] => Self::MediaEnable,
            ["media", "disable"] => Self::MediaDisable,
            ["media", "probe-record", u, t, l]
                if crate::sew::probe_result_ok(u) && crate::sew::probe_result_ok(t) && crate::sew::probe_result_ok(l) =>
            {
                Self::MediaProbeRecord { udp: *u == "ok", tcp: *t == "ok", tls: *l == "ok" }
            }
            ["recording", "stage"] => Self::StageRecording,
            ["recording", "install"] => Self::RecordingInstall,
            ["recording", "status"] => Self::RecordingStatus,
            ["recording", "plan"] => Self::RecordingPlan,
            ["recording", "upgrade"] => Self::RecordingUpgrade,
            ["recording", "set-model"] => Self::RecordingSetModel,
            ["recording", "uninstall"] => Self::RecordingUninstall,
            _ => return None,
        })
    }

    fn tail(&self) -> Vec<String> {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        match self {
            Self::Status => s(&["status"]),
            Self::Stage => s(&["stage"]),
            Self::StageMedia => s(&["stage-media"]),
            Self::Unstage => s(&["unstage"]),
            Self::InstallBin => s(&["install-bin"]),
            Self::Install => s(&["install"]),
            Self::InstallReconfigure => s(&["install", "reconfigure"]),
            Self::Config => s(&["config"]),
            Self::Systemctl(op) => s(&["systemctl", op.token()]),
            Self::Upgrade => s(&["upgrade"]),
            Self::UpgradeAcceptBinary(sha) => s(&["upgrade", "accept-binary", sha]),
            Self::Rollback => s(&["rollback"]),
            Self::RollbackAcceptDataLoss(id) => s(&["rollback", "accept-data-loss", id]),
            Self::Uninstall => s(&["uninstall"]),
            Self::Purge { install_id, keep_backups: false } => s(&["purge", install_id]),
            Self::Purge { install_id, keep_backups: true } => s(&["purge", install_id, "keep-backups"]),
            Self::Doctor => s(&["doctor"]),
            Self::RotateMaster => s(&["rotate-master"]),
            Self::DropPrev => s(&["drop-prev"]),
            Self::Restore(id) => s(&["restore", id]),
            Self::Token => s(&["token"]),
            Self::MirrorDir => s(&["mirror-dir"]),
            Self::BoxBackup => s(&["box-backup"]),
            Self::MediaInstall => s(&["media", "install"]),
            Self::MediaUninstall => s(&["media", "uninstall"]),
            Self::MediaUpgrade => s(&["media", "upgrade"]),
            Self::MediaRollback => s(&["media", "rollback"]),
            Self::MediaReconfigure { restart_now: false } => s(&["media", "reconfigure"]),
            Self::MediaReconfigure { restart_now: true } => s(&["media", "reconfigure", "restart-now"]),
            Self::MediaTurnCert => s(&["media", "turn-cert"]),
            Self::MediaStatus => s(&["media", "status"]),
            Self::MediaEnable => s(&["media", "enable"]),
            Self::MediaDisable => s(&["media", "disable"]),
            Self::MediaProbeRecord { udp, tcp, tls } => {
                let r = |b: &bool| if *b { "ok" } else { "fail" };
                s(&["media", "probe-record", r(udp), r(tcp), r(tls)])
            }
            Self::StageRecording => s(&["recording", "stage"]),
            Self::RecordingInstall => s(&["recording", "install"]),
            Self::RecordingStatus => s(&["recording", "status"]),
            Self::RecordingPlan => s(&["recording", "plan"]),
            Self::RecordingUpgrade => s(&["recording", "upgrade"]),
            Self::RecordingSetModel => s(&["recording", "set-model"]),
            Self::RecordingUninstall => s(&["recording", "uninstall"]),
        }
    }

    /// `open`: read-only, sha-pin gated, or converging to what K2 sets
    /// anyway (start, restart, enable). `daemon`: sets a
    /// credential, hands over a secret, changes config, stops or removes
    /// the service, migrates or replaces data, or swaps the binary.
    fn class(&self) -> Class {
        use SewSystemctl as S;
        match self {
            Self::Status
            | Self::Stage
            | Self::StageMedia
            | Self::Unstage
            | Self::InstallBin
            | Self::Doctor
            | Self::MediaStatus
            | Self::BoxBackup
            | Self::StageRecording
            | Self::RecordingStatus
            | Self::RecordingPlan
            | Self::Systemctl(S::Enable | S::StartDb | S::Start | S::Restart | S::ResetFailed) => Class::Open,
            Self::Install
            | Self::InstallReconfigure
            | Self::Config
            | Self::Systemctl(S::Migrate | S::Stop | S::DisableNow)
            | Self::Upgrade
            | Self::UpgradeAcceptBinary(_)
            | Self::Rollback
            | Self::RollbackAcceptDataLoss(_)
            | Self::Uninstall
            | Self::Purge { .. }
            | Self::RotateMaster
            | Self::DropPrev
            | Self::Restore(_)
            | Self::Token
            | Self::MirrorDir
            | Self::MediaInstall
            | Self::MediaUninstall
            | Self::MediaUpgrade
            | Self::MediaRollback
            | Self::MediaReconfigure { .. }
            | Self::MediaTurnCert
            | Self::MediaEnable
            | Self::MediaDisable
            | Self::MediaProbeRecord { .. }
            | Self::RecordingInstall
            | Self::RecordingUpgrade
            | Self::RecordingSetModel
            | Self::RecordingUninstall => Class::Daemon,
        }
    }

    fn stdin_cap(&self) -> Option<usize> {
        match self {
            Self::Stage | Self::StageMedia => Some(CAP_INSTALL_BIN),
            // A sidecar tarball or the speech model, whichever is larger.
            Self::StageRecording => Some(CAP_INSTALL_BIN.max(crate::sew_recording::MAX_ASR_MODEL)),
            Self::RecordingInstall => Some(CAP_SEW_JSON),
            Self::Install
            | Self::InstallReconfigure
            | Self::Config
            | Self::MirrorDir
            | Self::MediaInstall
            | Self::MediaReconfigure { .. }
            | Self::MediaTurnCert => {
                Some(CAP_SEW_JSON)
            }
            Self::RotateMaster => Some(CAP_SEW_KEY),
            _ => None,
        }
    }

    fn reads_only(&self) -> bool {
        matches!(self, Self::Status | Self::Doctor | Self::MediaStatus | Self::BoxBackup | Self::RecordingStatus | Self::RecordingPlan)
    }

    /// One of each (tests, docs).
    pub fn catalog() -> Vec<SewVerb> {
        let mut v = vec![
            Self::Status,
            Self::Stage,
            Self::StageMedia,
            Self::Unstage,
            Self::InstallBin,
            Self::Install,
            Self::InstallReconfigure,
            Self::Config,
            Self::Upgrade,
            Self::UpgradeAcceptBinary("7ed8031efba4497131f09609b33a386401e910f992672499bd0d410c63952385".into()),
            Self::Rollback,
            Self::RollbackAcceptDataLoss("20261028T230805Z".into()),
            Self::Uninstall,
            Self::Purge { install_id: "48831765147549701".into(), keep_backups: false },
            Self::Purge { install_id: "none".into(), keep_backups: true },
            Self::Doctor,
            Self::RotateMaster,
            Self::DropPrev,
            Self::Restore("20260927T031512Z".into()),
            Self::Token,
            Self::MirrorDir,
            Self::BoxBackup,
            Self::MediaInstall,
            Self::MediaUninstall,
            Self::MediaUpgrade,
            Self::MediaRollback,
            Self::MediaReconfigure { restart_now: false },
            Self::MediaReconfigure { restart_now: true },
            Self::MediaTurnCert,
            Self::MediaStatus,
            Self::MediaEnable,
            Self::MediaDisable,
            Self::MediaProbeRecord { udp: true, tcp: false, tls: true },
            Self::StageRecording,
            Self::RecordingInstall,
            Self::RecordingStatus,
            Self::RecordingPlan,
            Self::RecordingUpgrade,
            Self::RecordingSetModel,
            Self::RecordingUninstall,
        ];
        v.extend(SewSystemctl::ALL.into_iter().map(Self::Systemctl));
        v
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verb {
    // helper
    HelperVersion,
    HelperSelfUpdate,
    HelperSelfRollback,
    HelperLegacyRetire(Legacy),
    HelperAuditTail,
    /// `helper cli-refresh` (daemon, protocol 9, 0.46.3): replace a stale
    /// root-owned `/usr/local/bin/k2` with the K2 CLI compiled into this
    /// signed helper. No argv beyond the verb, no stdin: the bytes never
    /// come from the caller. Never a downgrade, never through a link, and
    /// only over a file that already is the K2 CLI.
    HelperCliRefresh,
    /// `helper hosted-claim-remove` (daemon, protocol 20,
    /// `namespaces.hostedclaim`): remove the hosted first-owner claim
    /// marker, [`crate::paths::HOSTED_CLAIM_MARKER`], once the claim is made.
    /// No argv beyond the verb, no stdin: it removes that one fixed file and
    /// nothing else, refuses a link or anything but a regular file owned by
    /// root, and answers `absent` when it is already gone.
    HelperHostedClaimRemove,
    // mail
    MailEnsureUser,
    MailMkdir(MkdirTarget),
    MailChown(ChownTarget),
    /// `mail tighten config|data|log` (protocol 17, `namespaces.mailmodes`):
    /// Stalwart's tree readable by Stalwart alone. Every directory ends at
    /// most `0750` and every regular file at most `0640`-style (`mode &
    /// 0o750`: no group write, nothing for others, no setuid/setgid/sticky).
    /// It only ever clears bits, never through a link, never on a
    /// hard-linked file another user owns. No argv beyond the target.
    MailTighten(ChownTarget),
    /// `mail store-state` (protocol 17, `namespaces.mailmodes`): whether
    /// `/etc/stalwart/config.json` and `/var/lib/stalwart/data` exist, read
    /// as root (the daemon user cannot see into the 0750 tree). Read-only.
    MailStoreState,
    MailRenderUnit,
    MailRenderDropin,
    MailInstallBin,
    MailSystemctl(MailSystemctl),
    MailRemove(RemoveTarget),
    MailUsage,
    MailSnapshotData,
    MailRestoreData,
    // pg
    PgSystemctl { op: PgOp, now: bool, unit: PgUnit },
    PgDaemonReload,
    PgInstallRamFence,
    /// `pg psql [--cluster <M>[-<name>]] -d <db> …`: `--cluster` (protocol
    /// 9) runs that major's own `psql` against its cluster's port as
    /// postgres. `<M>-<name>` (protocol 15, `namespaces.pgnamed`) is a named
    /// cluster the helper made ([`crate::pg_named`]); `name` is `None` for
    /// `<M>/main`, and never set without `cluster`.
    PgPsql { db: DbName, flags: PsqlFlags, cluster: Option<PgMajor>, name: Option<ClusterName> },
    /// `pg hba-app add|remove <app-id>` (protocol 6, AR17/AR38): one canned
    /// `host app_<id> app_<id> 127.0.0.1/32 scram-sha-256` line in a
    /// K2-owned block at the top of each cluster's `pg_hba.conf`, then a
    /// reload. The App's own database and role only; nothing else.
    PgHbaApp { add: bool, id: AppId },
    // pg, protocol 9 (`namespaces.pgmajor`, see `crate::pg_major`)
    /// `pg clusters` (open, read-only): `pg_lsclusters` rows (Sew's own
    /// Postgres never counted), each cluster's `start.conf`, the majors
    /// installed, the codename, K2's apt files, the shared slice, Sew.
    PgClusters,
    /// `pg add-major <M> [--dry-run]`: the `createcluster.d` drop-in, then
    /// (only when `postgresql-<M>` isn't installed) the compiled-in PGDG
    /// keyring, K2's deb822 source and pins, a simulated install that
    /// refuses any removal or change of an installed server, the install;
    /// every installed `postgresql-<n>` marked manual. `--dry-run` writes
    /// nothing and answers the plan.
    PgAddMajor { major: PgMajor, dry_run: bool },
    /// `pg ensure-cluster <M> [<port>]`: `<M>/main`, created when missing
    /// (`add-major <M>` first when its packages are missing, then
    /// `pg_createcluster`, start `auto`) on `<port>` or, without one, the
    /// first free port in K2's band; K2's cluster conf + RAM fence + the
    /// shared slice; then started. Answers the cluster (`major`, `name`,
    /// `port`, `dataDir`, `running`, `startConf`, `unit`). An existing
    /// cluster on another port than the one asked for is a refusal.
    PgEnsureCluster { major: PgMajor, port: Option<u16> },
    // pg, protocol 15 (`namespaces.pgnamed`, see `crate::pg_named`)
    /// `pg ensure-cluster <M>-<name> [<port>] [--wal-archive]`: a named
    /// cluster, created when the name is free on every major (no
    /// `pg_lsclusters` row, no data or config dir) on `<port>` or the first
    /// free band port (never 5432); K2's cluster conf, RAM fence and slice,
    /// with `--wal-archive` the canned archive conf and its spool; started,
    /// then recorded in [`crate::pg_named::NAMED_STATE`]. A name already
    /// recorded and matching what runs answers it again (`created:false`);
    /// any other existing name refuses (`name_taken`).
    PgEnsureNamed { major: PgMajor, name: ClusterName, port: Option<u16>, wal_archive: bool },
    /// `pg systemctl start|restart|stop|is-active <M>-<name>`: a named
    /// cluster the helper made (recorded and matching), never any other.
    PgNamedSystemctl { op: PgOp, major: PgMajor, name: ClusterName },
    // pg, protocol 18 (`namespaces.pgarchive`, 0.46.17)
    /// `pg wal-archive <M>-<name> on|off`: WAL archiving on an existing
    /// named cluster the helper made (recorded and matching). `on` makes
    /// the spool and writes the canned archive conf; `off` removes that
    /// conf and never touches the spool (what is there stays for a backup
    /// to ship). The record follows; a running cluster restarts
    /// (`archive_mode` needs one). Already in that state: answers it again,
    /// no write and no restart.
    PgNamedArchive { major: PgMajor, name: ClusterName, on: bool },
    // pg, protocol 19 (`namespaces.pgrestore`, see `crate::pg_restore`)
    /// `pg basebackup <M>-<name>`: a base backup of a named cluster the
    /// helper made, archiving and running, as postgres into
    /// [`crate::pg_restore::base_dir`]; the newest
    /// [`crate::pg_restore::BASE_KEEP`] stay.
    PgBaseBackup { major: PgMajor, name: ClusterName },
    /// `pg backups <M>-<name>` (open, read-only): the base backups and the
    /// spool's WAL (range, gap, newest), the window a restore can reach.
    PgBackups { major: PgMajor, name: ClusterName },
    /// `pg restore-to <M>-<name> <new> <YYYYMMDDTHHMMSSZ> [--drill]` (UTC):
    /// a NEW named cluster `<M>/<new>` from the newest base backup that
    /// ended at or before the time, its WAL replayed from the source's
    /// spool to the time, then promoted. Never in place; refused on a WAL
    /// gap or a time later than the newest WAL in the spool.
    PgRestoreTo { major: PgMajor, name: ClusterName, new_name: ClusterName, target: crate::pg_restore::UtcTime, drill: bool },
    /// `pg drop-drill <M>-<name>`: stop and remove a cluster `restore-to`
    /// made as a drill (or one whose restore failed); never any other.
    PgDropDrill { major: PgMajor, name: ClusterName },
    /// `pg start-conf <M> auto|manual` (`clusters tidy` sets an empty
    /// cluster `manual`; never a drop).
    PgStartConf { major: PgMajor, auto: bool },
    /// `pg install-slice` (open): `k2-postgres.slice` and the
    /// `postgresql@` drop-in that puts every cluster in it.
    PgInstallSlice,
    /// `pg copy-roles <from> <to>`, stdin [`crate::pg_major::CopyRolesRequest`]:
    /// recreate each role in the target cluster with the source's stored
    /// password (SCRAM verifier) and attributes. Any role already in the
    /// target with another verifier or other attributes refuses the whole
    /// call before any change. Verifiers never leave the helper.
    /// `--dry-run`: the same comparison, nothing created (a move's
    /// `--check`): names only.
    PgCopyRoles { from: PgMajor, to: PgMajor, dry_run: bool },
    /// `pg move-dump <from> <to> <db> <tag>`: `<to>`'s `pg_dump -Fc
    /// --no-subscriptions --no-publications` of `<db>` on `<from>`'s
    /// cluster, as postgres, into `MOVES_DIR/<db>-<tag>.dump`.
    /// `--schema-only` (protocol 10, `pgdual`): DDL only, for a live
    /// dual-run's target (PA25).
    PgMoveDump { from: PgMajor, to: PgMajor, db: DbName, tag: String, schema_only: bool },
    /// `pg move-restore <to> <db> <tag>`: `<to>`'s `pg_restore
    /// --exit-on-error` of that dump into `<db>` (which must exist) on
    /// `<to>`'s cluster, as postgres, with the temp-file and statement caps
    /// lifted for the session (V40).
    /// `--keep-force-off` (protocol 10, `pgdual`): FORCE RLS stays lifted
    /// (the apply worker writes as the owner) and the answer lists the
    /// tables that had it (`forcedOids`) for `pg force-rls` at the switch.
    PgMoveRestore { to: PgMajor, db: DbName, tag: String, keep_force_off: bool },
    /// `pg move-file-remove <db> <tag>`: that dump file (forget-old).
    PgMoveFileRemove { db: DbName, tag: String },
    /// `pg allow-conn <M> <db> on|quiesce|off` (a move's lock, §6.2):
    /// - `quiesce`: `CONNECTION LIMIT 0` and the database's sessions ended;
    ///   only superusers (the helper's own dump) still connect;
    /// - `off`: `ALLOW_CONNECTIONS false` (no one connects: the kept source
    ///   of a finished move) and the sessions ended;
    /// - `on`: `ALLOW_CONNECTIONS true`, `CONNECTION LIMIT -1`.
    PgAllowConn { major: PgMajor, db: DbName, mode: ConnMode },
    /// `pg drop-db <M> <db>`: `DROP DATABASE … WITH (FORCE)` on that
    /// cluster (forget-old; the daemon allows it for the owner only).
    PgDropDb { major: PgMajor, db: DbName },
    // pg, protocol 10 (`namespaces.pgdual`, see `crate::pg_dual`)
    /// `pg logical-conf <M> --wal-keep <MB> [--if-logical]` (daemon):
    /// `conf.d/97-k2-logical.conf` (`wal_level = logical`,
    /// `max_slot_wal_keep_size`) and the `pg_hba.conf` replication guard,
    /// then a reload. `--if-logical` refuses unless the running cluster is
    /// already logical (an agent's live move never changes `wal_level`).
    /// `pg logical-conf <M> --dry-run` (open): what is there now.
    /// `wal_keep_mb: None` = the dry run.
    PgLogicalConf { major: PgMajor, wal_keep_mb: Option<u32>, if_logical: bool },
    /// `pg force-rls <M> <db> on` (daemon), stdin [`crate::pg_dual::ForceOids`]:
    /// FORCE ROW LEVEL SECURITY back on exactly those tables of `<db>`.
    PgForceRls { major: PgMajor, db: DbName },
    /// `pg dual <op> <from> <to> <db> <id>` ([`crate::pg_dual::DualOp`]):
    /// canned SQL as postgres from validated names; `status` is open and
    /// read-only, the rest daemon-only. `<from>` < `<to>`; `<id>` is 12 hex.
    PgDual { op: crate::pg_dual::DualOp, from: PgMajor, to: PgMajor, db: DbName, id: String },
    // keep
    KeepStatus,
    KeepKekInit,
    KeepKekGet,
    KeepKekStage,
    KeepKekCommit,
    KeepKekAbort,
    KeepGenGet,
    KeepGenBump,
    // daemon (protocol 5, runtime stage H)
    /// Write the daemon unit's hand-off drop-in (`KillMode=process`,
    /// `NotifyAccess=main`, `ExecReload=` SIGUSR2, `OOMPolicy=continue`) and
    /// `daemon-reload`.
    DaemonHandoffDropinInstall,
    /// Remove it again and `daemon-reload`.
    DaemonHandoffDropinRemove,
    // apps (protocol 6, App runtime box prep; see `crate::apps`)
    AppsStatus,
    AppsEnsureUser,
    /// `apps ensure-process-user`: the `process` exception's own system
    /// user `k2appx` (never `k2app`, which owns every container's user
    /// namespace).
    AppsEnsureProcessUser,
    AppsSubid,
    AppsLinger(bool),
    AppsDelegate(bool),
    AppsIoCost(bool),
    AppsReservePorts(bool),
    /// `apps nft apply <gw> <px> <db>|per-app`: the `k2app` table. A band
    /// (`5432-5449`) renders `k2app_v5`, which admits every App UID to every
    /// cluster in it; `per-app` (protocol 15, `namespaces.pgnamed`) renders
    /// `k2app_v6`: no band-wide accept, each App reaches only the database
    /// ports its own rule names (`apps nft app … --db`).
    AppsNftApply { gw: PortRange, px: PortRange, db: NftDb },
    AppsNftRemove,
    /// `apps nft app <id> <gw-port> [<box-port>…]`: the App's own gateway
    /// port, matched on its cgroups (slice 3), plus its owner-approved box
    /// services' host loopback ports (0.46.0, at most
    /// [`crate::apps::MAX_BOX_SERVICES`], each [`crate::apps::box_port_ok`]).
    /// The list replaces the App's previous one (none = no box services).
    /// Re-run after each App start (nft resolves a cgroup path to an inode
    /// when the rule loads).
    ///
    /// `--db [<port>…]` (protocol 15, last): the App's database ports (its
    /// workspace's K2 clusters, in the band, at most
    /// [`crate::apps::MAX_DB_PORTS`]), kept for the `per-app` table. `None`
    /// = no `--db`: the ports recorded before stay.
    AppsNftApp { id: AppId, gw: u16, box_ports: Vec<u16>, db_ports: Option<Vec<u16>> },
    AppsNftAppRemove(AppId),
    /// Install (or update) `k2-app-engine` from a signed payload on stdin,
    /// its user unit for `k2app` and the socket dir (slice 3, S11).
    AppsInstallEngine,
    /// `apps logs <id> <deployment> <lines>` (daemon): the last lines of a
    /// guarded App's output from the journal. The engine sends it there
    /// (rate limited per unit, W §5.3), but k2app is a system user, so
    /// journald keeps its lines in the system journal, which only root
    /// (or the systemd-journal group, which k2app never gets) reads.
    AppsLogs { id: AppId, deployment: String, lines: u32 },
    /// `apps packages install` (open): the engine's distro packages, plus
    /// the fixed `apparmor` package (apt, pacman) where the kernel has
    /// AppArmor on but `apparmor_parser` is missing. Never a package name
    /// from argv.
    AppsPackagesInstall,
    AppsPackagesInstallYouki,
    AppsRuntime(OciRuntime),
    AppsProcessUnit(bool),
    /// `apps apparmor on|off`: load (or unload) the canned `k2-app`
    /// AppArmor profile, the engine's marker and the process template's
    /// `AppArmorProfile=` drop-in. A no-op where SELinux enforces or no
    /// MAC is on (the status says which).
    AppsApparmor(bool),
    AppsProcessStart(AppId),
    AppsProcessStop(AppId),
    /// `apps process purge <id>` (daemon): a stopped process App's state
    /// (`/var/lib/k2appx/<id>`) and its runtime caps drop-in.
    AppsProcessPurge(AppId),
    /// `apps process caps <id> <mem MiB> <rbps.wbps.riops.wiops>
    /// [<device>…]` (daemon): the per-instance runtime drop-in with the
    /// App's memory and disk ceilings and its device grants (enum tokens,
    /// at most [`crate::apps::MAX_DEVICES`]). `-` = no ceiling for a knob.
    /// `process start` refuses until it exists. The one verb allowed more
    /// than 8 tokens (6 + the devices).
    AppsProcessCaps { id: AppId, mem_mib: u64, io: IoMax, devices: Vec<String> },
    /// `Some(MemoryMin MiB)` = write; `None` = `off`.
    AppsCoresSlice(Option<u64>),
    /// `Some((MemoryMax MiB, TasksMax))` = write; `None` = `off`.
    AppsBudget(Option<(u64, u64)>),
    AppsUnprep,
    // engine sew (protocol 7, Sew S29 K11; see `crate::sew`)
    Sew(SewVerb),
    /// `apps podman install` (protocol 8, lane P): stdin is the pinned
    /// podman-static tarball for this arch (`crate::podman`); sha-gated.
    AppsPodmanInstall,
    /// `apps podman uninstall` (protocol 8): remove the bundle and its
    /// k2app-only config; refused while Apps run.
    AppsPodmanUninstall,
    // desktop (protocol 16, 0.46.12; see `crate::desktop`)
    /// `desktop packages install` (daemon): the Linux virtual desktop's
    /// distro packages (Xvfb, IceWM, a DejaVu font) from the closed list
    /// for the box's package manager ([`crate::desktop::DESKTOP_PACKAGES`]),
    /// on an Owner's yes. Never a package name from argv; the install is
    /// simulated first and refused if it would remove anything.
    DesktopPackagesInstall,
    /// `desktop x11-dir` (daemon, protocol 25, `namespaces.x11dir`): make
    /// `/tmp/.X11-unix` (root's, 1777) when it is missing, so Xvfb can
    /// start ([`crate::desktop::X11_SOCKET_DIR`]). Takes nothing: no path,
    /// no mode. A folder already right is `present`; a link, a file,
    /// another account's folder or a root folder with another mode is
    /// refused and left alone.
    DesktopX11Dir,
    // agents (protocol 19, Agent Isolation M1b, held from 0.46.17; see `crate::agent_cgroup`)
    /// `agents place <workspace id> <pid> <start time>` (daemon): make the agent's
    /// cgroup `<unit>/agents/a-<id>` root-owned and move `pid` (a process of
    /// the daemon's user, in its unit, waiting in the exec helper) into it,
    /// only while `pid` is still the process that started at `start` (field
    /// 22 of `/proc/<pid>/stat`, read by its parent at spawn).
    AgentsPlace { ws: crate::agent_cgroup::AgentWs, pid: u32, start: u64 },
    /// `agents check` (daemon, read-only): whether `agents place` would
    /// accept this caller (its registered system unit, the agents' leaf
    /// delegated to it). The daemon asks once at boot before it lets the
    /// helper place its sessions.
    AgentsCheck,
    /// Protocol 19 (Agent Isolation M2 B4, `namespaces.agentscope`; see
    /// `crate::agent_scope`): `agents scope|adopt|stop|stop-all|layout|setup|teardown`,
    /// one root-owned systemd scope per agent session in K2's agent slices.
    AgentScope(crate::agent_scope::ScopeVerb),
    /// Protocol 20 (Agent Isolation M2 nftables stage 1, `namespaces.agentnft`;
    /// see `crate::agent_nft`): `agents nft apply|remove|status`, the
    /// log-only `inet k2agents` table.
    AgentNft(crate::agent_nft::NftVerb),
    /// Protocol 23 (Agent Isolation kernel checks, experimental, off by
    /// default; `namespaces.agentbadge`; see `crate::agent_badge`):
    /// `agents badge enable|disable|status|load|check|allow`.
    AgentBadge(crate::agent_badge::BadgeVerb),
    /// Protocol 25 (`namespaces.exec`, `crate::rootexec`): `exec run` (one
    /// root command for an agent's `sudo`, the request on stdin) and
    /// `exec stop <id>`.
    Exec(crate::rootexec::ExecVerb),
    /// Protocol 25 (`namespaces.login`, `crate::login`): `login
    /// set-password` (stdin), `login sudo-rule on|off`, `login nopasswd
    /// on|off`, `login status`.
    Login(crate::login::LoginVerb),
    // front (protocol 8, 0.46.1 front443; see `crate::templates::front_socket_unit`)
    /// `front status` (open, read-only): whether the fixed
    /// `k2-front-443.socket` unit and each system daemon's `k2-front.conf`
    /// drop-in hold the canned bytes, and whether the socket is active.
    FrontStatus,
    /// `front install` (daemon): write the canned socket unit
    /// (`ListenStream=[::]:443`, `Service=` the caller's own unit from
    /// `daemon.toml`) and the daemon drop-in (`Sockets=`), `daemon-reload`,
    /// start the socket. The unit never comes from argv.
    FrontInstall,
    /// `front remove` (daemon): stop the socket, remove both files,
    /// `daemon-reload`.
    FrontRemove,
    /// `front http status` (open, read-only; protocol 12): the :80 socket
    /// unit and drop-ins, as `front status` for :443.
    FrontHttpStatus,
    /// `front http install` (daemon; protocol 12, 0.46.8): the canned
    /// `k2-front-80.socket` (`ListenStream=[::]:80`) and its daemon drop-in;
    /// refused while another program listens on :80.
    FrontHttpInstall,
    /// `front http remove` (daemon): stop the :80 socket, remove both files.
    FrontHttpRemove,
    // creds (protocol 10, 0.46.4; see `crate::creds`)
    /// `creds status` (open, read-only): systemd version, TPM2, the
    /// credentials and drop-ins K2 wrote.
    CredsStatus,
    /// `creds put <cred>` (daemon): stdin = the value (≤ 64 KiB) →
    /// `systemd-creds encrypt --name=<cred> --with-key=auto - -` →
    /// `/etc/credstore.encrypted/<cred>.cred` (0600, temp + fsync +
    /// rename). Never over a `.cred` K2 didn't write.
    CredsPut(String),
    /// `creds bind <unit> <cred>` (daemon): the canned drop-in
    /// `<unit>.d/k2-cred-<cred>.conf` (`LoadCredentialEncrypted=`), then
    /// `daemon-reload`. The unit must exist and not be on the deny list.
    CredsBind { unit: String, cred: String },
    /// `creds unbind <unit> <cred>` (daemon): remove that drop-in (only
    /// one K2 wrote), `daemon-reload`.
    CredsUnbind { unit: String, cred: String },
    /// `creds restart <unit>` (daemon): `systemctl try-restart <unit>`,
    /// only for a unit K2 bound a credential to.
    CredsRestart(String),
    /// `creds remove <cred>` (daemon): delete a K2-owned `.cred` that no
    /// K2 drop-in still loads.
    CredsRemove(String),
    // compliance (protocol 21, `namespaces.compliance`; see `crate::compliance`)
    /// `compliance nft-input-policy` (daemon, read-only, no lock): the input
    /// base chains' family, table, name, hook and policy from the fixed
    /// `nft -j list chains` (64 KiB cap, 5 s timeout, stderr discarded) and
    /// the legacy x_tables names. Takes no argument and no stdin.
    ComplianceNftInputPolicy,
}

use crate::apps::{bounded, AppId, IoMax, OciRuntime, PortRange, BUDGET_MEM_MIB, BUDGET_TASKS, CORES_MIN_MIB};
use crate::pg_major::{port_token, tag_ok, PgMajor};
use crate::pg_named::ClusterName;

/// The database part of `apps nft apply`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NftDb {
    /// Every App UID reaches the whole range (`k2app_v5`).
    Band(PortRange),
    /// Only each App's own database ports (`k2app_v6`, protocol 15).
    PerApp,
}

pub const NFT_DB_PER_APP: &str = "per-app";

impl NftDb {
    pub fn token(&self) -> String {
        match self {
            Self::Band(r) => r.token(),
            Self::PerApp => NFT_DB_PER_APP.into(),
        }
    }
}

/// The ports after `--db` in `apps nft app`: canonical band ports, no
/// repeats, at most [`crate::apps::MAX_DB_PORTS`] (none = no database).
pub fn parse_db_ports(ts: &[&str]) -> Option<Vec<u16>> {
    let mut v = Vec::new();
    for p in ts {
        let n: u16 = p.parse().ok()?;
        if n.to_string() != *p || !crate::pg_major::in_band(n) || v.contains(&n) {
            return None;
        }
        v.push(n);
    }
    (v.len() <= crate::apps::MAX_DB_PORTS).then_some(v)
}

const REFUSED: &str = "refused arguments";

fn on_off(t: &str) -> Option<bool> {
    match t {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

fn on_off_name(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}

/// Bytes no token may contain. Tokens are enum names and ids only, at most
/// `max` bytes (64; `creds` unit names: 128).
fn token_ok_len(t: &str, max: usize) -> bool {
    !t.is_empty()
        && t.len() <= max
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'@' | b'='))
}

fn mkdir_target(t: &str) -> Option<MkdirTarget> {
    Some(match t {
        "config" => MkdirTarget::Config,
        "data" => MkdirTarget::Data,
        "log" => MkdirTarget::Log,
        "dropin-dir" => MkdirTarget::DropinDir,
        _ => return None,
    })
}

fn chown_target(t: &str) -> Option<ChownTarget> {
    Some(match t {
        "config" => ChownTarget::Config,
        "data" => ChownTarget::Data,
        "log" => ChownTarget::Log,
        _ => return None,
    })
}

fn remove_target(t: &str) -> Option<RemoveTarget> {
    Some(match t {
        "unit" => RemoveTarget::Unit,
        "dropin-dir" => RemoveTarget::DropinDir,
        "bin" => RemoveTarget::Bin,
        "data" => RemoveTarget::Data,
        "log" => RemoveTarget::Log,
        "config" => RemoveTarget::Config,
        _ => return None,
    })
}

fn major(t: &str) -> Result<PgMajor, &'static str> {
    PgMajor::parse(t).ok_or(REFUSED)
}

fn db_name(t: &str) -> Result<DbName, &'static str> {
    DbName::parse(t).ok_or(REFUSED)
}

/// A tenant database: never `postgres` (the cluster's own) — the dual-run
/// verbs act on one K2 database only.
fn user_db(t: &str) -> Result<DbName, &'static str> {
    let d = db_name(t)?;
    if d.as_str() == "postgres" {
        return Err(REFUSED);
    }
    Ok(d)
}

/// `--wal-keep <MB>`: digits, no leading zero, inside
/// [`crate::pg_dual::WAL_KEEP_MB`].
fn wal_keep_token(t: &str) -> Result<u32, &'static str> {
    if t.is_empty() || t.len() > 5 || t.starts_with('0') || !t.bytes().all(|b| b.is_ascii_digit()) {
        return Err(REFUSED);
    }
    let mb: u32 = t.parse().map_err(|_| REFUSED)?;
    if crate::pg_dual::wal_keep_ok(mb) {
        Ok(mb)
    } else {
        Err(REFUSED)
    }
}

fn tag_token(t: &str) -> Result<String, &'static str> {
    if tag_ok(t) {
        Ok(t.to_string())
    } else {
        Err(REFUSED)
    }
}

fn cred_token(t: &str) -> Result<String, &'static str> {
    if crate::creds::cred_name_ok(t) {
        Ok(t.to_string())
    } else {
        Err(REFUSED)
    }
}

/// A unit name by its rule (no `@`, no stem ending in `-`). The allow and
/// deny lists are the helper's check (it reads them at call time), so
/// `unbind` can still remove a drop-in K2 wrote on a unit that left the
/// allow list later.
fn unit_token(t: &str) -> Result<String, &'static str> {
    if crate::creds::unit_name_ok(t) {
        Ok(t.to_string())
    } else {
        Err(REFUSED)
    }
}

fn pg_op(t: &str) -> Option<PgOp> {
    Some(match t {
        "start" => PgOp::Start,
        "restart" => PgOp::Restart,
        "enable" => PgOp::Enable,
        "stop" => PgOp::Stop,
        "disable" => PgOp::Disable,
        "is-active" => PgOp::IsActive,
        _ => return None,
    })
}

fn parse_psql(rest: &[&str]) -> Option<Verb> {
    let mut db: Option<DbName> = None;
    let mut flags = PsqlFlags::default();
    let mut cluster: Option<PgMajor> = None;
    let mut name: Option<ClusterName> = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i] {
            // Only first, so the canonical argv stays one spelling.
            "--cluster" if i == 0 => {
                let t = rest.get(1)?;
                match crate::pg_named::parse_ref(t) {
                    Some((m, n)) => {
                        cluster = Some(m);
                        name = Some(n);
                    }
                    None => cluster = Some(PgMajor::parse(t)?),
                }
                i += 2;
            }
            "-d" => {
                if db.is_some() {
                    return None;
                }
                db = Some(DbName::parse(rest.get(i + 1)?)?);
                i += 2;
            }
            "-v" => {
                if flags.on_error_stop || *rest.get(i + 1)? != "ON_ERROR_STOP=1" {
                    return None;
                }
                flags.on_error_stop = true;
                i += 2;
            }
            "-t" if !flags.tuples_only => {
                flags.tuples_only = true;
                i += 1;
            }
            "-A" if !flags.unaligned => {
                flags.unaligned = true;
                i += 1;
            }
            "-tA" if !flags.tuples_only && !flags.unaligned => {
                flags.tuples_only = true;
                flags.unaligned = true;
                i += 1;
            }
            _ => return None,
        }
    }
    Some(Verb::PgPsql { db: db?, flags, cluster, name })
}

impl Verb {
    /// Exact argv or a static refusal. Nothing is stripped.
    pub fn parse(args: &[&str]) -> Result<Verb, &'static str> {
        if args.is_empty() {
            return Err("empty argv");
        }
        // 8 tokens, except `apps process caps` (6 + its device grants) and
        // `pg psql --cluster <M>` with every flag (9; protocol 9).
        let max = if args.starts_with(&["apps", "process", "caps"]) {
            6 + crate::apps::MAX_DEVICES
        } else if args.starts_with(&["pg", "psql", "--cluster"]) {
            9
        } else if args.starts_with(&["agents", "scope"]) {
            // ws, id, pid, start, kind, then `mem=` and `cpu=` (protocol 19),
            // `devices` (22) and `badge` (23).
            11
        } else if args.starts_with(&["apps", "nft", "app"]) {
            // id, gateway, every box service, then `--db <port>…` (15).
            5 + crate::apps::MAX_BOX_SERVICES + 1 + crate::apps::MAX_DB_PORTS
        } else {
            8
        };
        // `creds` unit names may be up to 128 bytes (their own rule then
        // applies); every other token stays at 64.
        let tok_max = if args[0] == "creds" { crate::creds::UNIT_MAX } else { 64 };
        if args.len() > max || !args.iter().all(|a| token_ok_len(a, tok_max)) {
            return Err(REFUSED);
        }
        let v = match args {
            ["helper", "version"] => Verb::HelperVersion,
            ["helper", "self-update"] => Verb::HelperSelfUpdate,
            ["helper", "self-rollback"] => Verb::HelperSelfRollback,
            ["helper", "legacy-retire", "mail"] => Verb::HelperLegacyRetire(Legacy::Mail),
            ["helper", "legacy-retire", "pg"] => Verb::HelperLegacyRetire(Legacy::Pg),
            ["helper", "audit-tail"] => Verb::HelperAuditTail,
            ["helper", "cli-refresh"] => Verb::HelperCliRefresh,
            ["helper", "hosted-claim-remove"] => Verb::HelperHostedClaimRemove,

            ["mail", "ensure-user"] => Verb::MailEnsureUser,
            ["mail", "mkdir", t] => Verb::MailMkdir(mkdir_target(t).ok_or(REFUSED)?),
            ["mail", "chown", t] => Verb::MailChown(chown_target(t).ok_or(REFUSED)?),
            ["mail", "tighten", t] => Verb::MailTighten(chown_target(t).ok_or(REFUSED)?),
            ["mail", "store-state"] => Verb::MailStoreState,
            ["mail", "render-unit"] => Verb::MailRenderUnit,
            ["mail", "render-dropin"] => Verb::MailRenderDropin,
            ["mail", "install-bin"] => Verb::MailInstallBin,
            ["mail", "systemctl", "daemon-reload"] => {
                Verb::MailSystemctl(MailSystemctl::DaemonReload)
            }
            ["mail", "systemctl", "enable-now"] => Verb::MailSystemctl(MailSystemctl::EnableNow),
            ["mail", "systemctl", "restart"] => Verb::MailSystemctl(MailSystemctl::Restart),
            ["mail", "systemctl", "stop"] => Verb::MailSystemctl(MailSystemctl::Stop),
            ["mail", "systemctl", "disable-now"] => Verb::MailSystemctl(MailSystemctl::DisableNow),
            ["mail", "remove", t] => Verb::MailRemove(remove_target(t).ok_or(REFUSED)?),
            ["mail", "usage"] => Verb::MailUsage,
            ["mail", "snapshot-data"] => Verb::MailSnapshotData,
            ["mail", "restore-data"] => Verb::MailRestoreData,

            ["pg", "systemctl", "daemon-reload"] => Verb::PgDaemonReload,
            ["pg", "systemctl", op, r] if crate::pg_named::parse_ref(r).is_some() => {
                let op = pg_op(op).ok_or(REFUSED)?;
                if !matches!(op, PgOp::Start | PgOp::Restart | PgOp::Stop | PgOp::IsActive) {
                    return Err(REFUSED);
                }
                let (major, name) = crate::pg_named::parse_ref(r).ok_or(REFUSED)?;
                Verb::PgNamedSystemctl { op, major, name }
            }
            ["pg", "systemctl", op, unit] => {
                let op = pg_op(op).ok_or(REFUSED)?;
                Verb::PgSystemctl {
                    op,
                    now: false,
                    unit: PgUnit::parse(unit).ok_or(REFUSED)?,
                }
            }
            ["pg", "systemctl", op, "--now", unit] => {
                let op = pg_op(op).ok_or(REFUSED)?;
                if !matches!(op, PgOp::Enable | PgOp::Disable) {
                    return Err(REFUSED);
                }
                Verb::PgSystemctl {
                    op,
                    now: true,
                    unit: PgUnit::parse(unit).ok_or(REFUSED)?,
                }
            }
            ["pg", "install-ram-fence"] => Verb::PgInstallRamFence,
            ["pg", "psql", rest @ ..] => parse_psql(rest).ok_or(REFUSED)?,
            ["pg", "hba-app", op, id] => Verb::PgHbaApp {
                add: match *op {
                    "add" => true,
                    "remove" => false,
                    _ => return Err(REFUSED),
                },
                id: AppId::parse(id).ok_or(REFUSED)?,
            },
            ["pg", "clusters"] => Verb::PgClusters,
            ["pg", "add-major", m] => Verb::PgAddMajor { major: major(m)?, dry_run: false },
            ["pg", "add-major", m, "--dry-run"] => Verb::PgAddMajor { major: major(m)?, dry_run: true },
            ["pg", "ensure-cluster", r, rest @ ..] if crate::pg_named::parse_ref(r).is_some() => {
                let (major, name) = crate::pg_named::parse_ref(r).ok_or(REFUSED)?;
                let (port, wal_archive) = match rest {
                    [] => (None, false),
                    ["--wal-archive"] => (None, true),
                    [p] => (Some(port_token(p).ok_or(REFUSED)?), false),
                    [p, "--wal-archive"] => (Some(port_token(p).ok_or(REFUSED)?), true),
                    _ => return Err(REFUSED),
                };
                if port == Some(crate::pg_major::PRIMARY_PORT) {
                    return Err(REFUSED);
                }
                Verb::PgEnsureNamed { major, name, port, wal_archive }
            }
            ["pg", "basebackup", r] => {
                let (major, name) = crate::pg_named::parse_ref(r).ok_or(REFUSED)?;
                Verb::PgBaseBackup { major, name }
            }
            ["pg", "backups", r] => {
                let (major, name) = crate::pg_named::parse_ref(r).ok_or(REFUSED)?;
                Verb::PgBackups { major, name }
            }
            ["pg", "restore-to", r, new, t, rest @ ..] => {
                let (major, name) = crate::pg_named::parse_ref(r).ok_or(REFUSED)?;
                let new_name = ClusterName::parse(new).ok_or(REFUSED)?;
                if new_name == name {
                    return Err(REFUSED);
                }
                let target = crate::pg_restore::UtcTime::parse_stamp(t).ok_or(REFUSED)?;
                let drill = match rest {
                    [] => false,
                    ["--drill"] => true,
                    _ => return Err(REFUSED),
                };
                Verb::PgRestoreTo { major, name, new_name, target, drill }
            }
            ["pg", "drop-drill", r] => {
                let (major, name) = crate::pg_named::parse_ref(r).ok_or(REFUSED)?;
                Verb::PgDropDrill { major, name }
            }
            ["pg", "wal-archive", r, v] => {
                let (major, name) = crate::pg_named::parse_ref(r).ok_or(REFUSED)?;
                Verb::PgNamedArchive { major, name, on: on_off(v).ok_or(REFUSED)? }
            }
            ["pg", "ensure-cluster", m] => Verb::PgEnsureCluster { major: major(m)?, port: None },
            ["pg", "ensure-cluster", m, p] => Verb::PgEnsureCluster {
                major: major(m)?,
                port: Some(port_token(p).ok_or(REFUSED)?),
            },
            ["pg", "start-conf", m, c] => Verb::PgStartConf {
                major: major(m)?,
                auto: match *c {
                    "auto" => true,
                    "manual" => false,
                    _ => return Err(REFUSED),
                },
            },
            ["pg", "install-slice"] => Verb::PgInstallSlice,
            ["pg", "copy-roles", f, t, rest @ ..] => {
                let (from, to) = (major(f)?, major(t)?);
                if from == to {
                    return Err(REFUSED);
                }
                let dry_run = match rest {
                    [] => false,
                    ["--dry-run"] => true,
                    _ => return Err(REFUSED),
                };
                Verb::PgCopyRoles { from, to, dry_run }
            }
            ["pg", "move-dump", f, t, db, tag, rest @ ..] => {
                let (from, to) = (major(f)?, major(t)?);
                // Never an older pg_dump than the server it reads.
                if to < from {
                    return Err(REFUSED);
                }
                let schema_only = match rest {
                    [] => false,
                    ["--schema-only"] => true,
                    _ => return Err(REFUSED),
                };
                Verb::PgMoveDump { from, to, db: db_name(db)?, tag: tag_token(tag)?, schema_only }
            }
            ["pg", "move-restore", t, db, tag, rest @ ..] => {
                let keep_force_off = match rest {
                    [] => false,
                    ["--keep-force-off"] => true,
                    _ => return Err(REFUSED),
                };
                Verb::PgMoveRestore { to: major(t)?, db: db_name(db)?, tag: tag_token(tag)?, keep_force_off }
            }
            ["pg", "move-file-remove", db, tag] => {
                Verb::PgMoveFileRemove { db: db_name(db)?, tag: tag_token(tag)? }
            }
            ["pg", "allow-conn", m, db, t] => Verb::PgAllowConn {
                major: major(m)?,
                db: db_name(db)?,
                mode: ConnMode::parse(t).ok_or(REFUSED)?,
            },
            ["pg", "drop-db", m, db] => Verb::PgDropDb { major: major(m)?, db: db_name(db)? },
            ["pg", "logical-conf", m, "--dry-run"] => Verb::PgLogicalConf { major: major(m)?, wal_keep_mb: None, if_logical: false },
            ["pg", "logical-conf", m, "--wal-keep", mb, rest @ ..] => {
                let if_logical = match rest {
                    [] => false,
                    ["--if-logical"] => true,
                    _ => return Err(REFUSED),
                };
                let mb = wal_keep_token(mb)?;
                Verb::PgLogicalConf { major: major(m)?, wal_keep_mb: Some(mb), if_logical }
            }
            ["pg", "force-rls", m, db, "on"] => Verb::PgForceRls { major: major(m)?, db: user_db(db)? },
            ["pg", "dual", op, f, t, db, id] => {
                let (from, to) = (major(f)?, major(t)?);
                if to <= from {
                    return Err(REFUSED);
                }
                if !crate::pg_dual::dual_id_ok(id) {
                    return Err(REFUSED);
                }
                Verb::PgDual {
                    op: crate::pg_dual::DualOp::parse(op).ok_or(REFUSED)?,
                    from,
                    to,
                    db: user_db(db)?,
                    id: id.to_string(),
                }
            }

            ["keep", "status"] => Verb::KeepStatus,
            ["keep", "kek", "init"] => Verb::KeepKekInit,
            ["keep", "kek", "get"] => Verb::KeepKekGet,
            ["keep", "kek", "stage"] => Verb::KeepKekStage,
            ["keep", "kek", "commit"] => Verb::KeepKekCommit,
            ["keep", "kek", "abort"] => Verb::KeepKekAbort,
            ["keep", "gen", "get"] => Verb::KeepGenGet,
            ["keep", "gen", "bump"] => Verb::KeepGenBump,

            ["daemon", "handoff-dropin", "install"] => Verb::DaemonHandoffDropinInstall,
            ["daemon", "handoff-dropin", "remove"] => Verb::DaemonHandoffDropinRemove,

            ["apps", "status"] => Verb::AppsStatus,
            ["apps", "ensure-user"] => Verb::AppsEnsureUser,
            ["apps", "ensure-process-user"] => Verb::AppsEnsureProcessUser,
            ["apps", "subid"] => Verb::AppsSubid,
            ["apps", "linger", t] => Verb::AppsLinger(on_off(t).ok_or(REFUSED)?),
            ["apps", "delegate", t] => Verb::AppsDelegate(on_off(t).ok_or(REFUSED)?),
            ["apps", "io-cost", t] => Verb::AppsIoCost(on_off(t).ok_or(REFUSED)?),
            ["apps", "reserve-ports", t] => Verb::AppsReservePorts(on_off(t).ok_or(REFUSED)?),
            ["apps", "nft", "apply", gw, px, db] => Verb::AppsNftApply {
                gw: PortRange::parse(gw).ok_or(REFUSED)?,
                px: PortRange::parse(px).ok_or(REFUSED)?,
                db: if *db == NFT_DB_PER_APP { NftDb::PerApp } else { NftDb::Band(PortRange::parse(db).ok_or(REFUSED)?) },
            },
            ["apps", "nft", "remove"] => Verb::AppsNftRemove,
            ["apps", "nft", "app", id, port, rest @ ..] => {
                let gw = PortRange::parse(port).filter(|r| r.lo == r.hi).ok_or(REFUSED)?.lo;
                if !(crate::apps::GATEWAY_PORTS.lo..=crate::apps::GATEWAY_PORTS.hi).contains(&gw) {
                    return Err(REFUSED);
                }
                let (rest, db_ports) = match rest.iter().position(|t| *t == "--db") {
                    Some(i) => (&rest[..i], Some(parse_db_ports(&rest[i + 1..]).ok_or(REFUSED)?)),
                    None => (rest, None),
                };
                if rest.len() > crate::apps::MAX_BOX_SERVICES {
                    return Err(REFUSED);
                }
                let mut box_ports = Vec::with_capacity(rest.len());
                for t in rest {
                    // Canonical single ports only, each off the deny-list, no repeats.
                    let p = PortRange::parse(t).filter(|r| r.lo == r.hi && r.token() == *t).ok_or(REFUSED)?.lo;
                    if !crate::apps::box_port_ok(p) || box_ports.contains(&p) {
                        return Err(REFUSED);
                    }
                    box_ports.push(p);
                }
                Verb::AppsNftApp { id: AppId::parse(id).ok_or(REFUSED)?, gw, box_ports, db_ports }
            }
            ["apps", "nft", "app-remove", id] => Verb::AppsNftAppRemove(AppId::parse(id).ok_or(REFUSED)?),
            ["apps", "install-engine"] => Verb::AppsInstallEngine,
            ["apps", "logs", id, dep, n] => {
                if !crate::engine::deployment_ok(dep) {
                    return Err(REFUSED);
                }
                Verb::AppsLogs {
                    id: AppId::parse(id).ok_or(REFUSED)?,
                    deployment: dep.to_string(),
                    lines: bounded(n, (1, 5000)).ok_or(REFUSED)? as u32,
                }
            }
            ["apps", "packages", "install"] => Verb::AppsPackagesInstall,
            ["apps", "packages", "install-youki"] => Verb::AppsPackagesInstallYouki,
            ["apps", "runtime", r] => Verb::AppsRuntime(OciRuntime::parse(r).ok_or(REFUSED)?),
            ["apps", "process-unit", t] => Verb::AppsProcessUnit(on_off(t).ok_or(REFUSED)?),
            ["apps", "apparmor", t] => Verb::AppsApparmor(on_off(t).ok_or(REFUSED)?),
            ["apps", "process", "start", id] => {
                Verb::AppsProcessStart(AppId::parse(id).ok_or(REFUSED)?)
            }
            ["apps", "process", "stop", id] => Verb::AppsProcessStop(AppId::parse(id).ok_or(REFUSED)?),
            ["apps", "process", "purge", id] => Verb::AppsProcessPurge(AppId::parse(id).ok_or(REFUSED)?),
            ["apps", "process", "caps", id, mem, io, devs @ ..] => {
                if devs.len() > crate::apps::MAX_DEVICES {
                    return Err(REFUSED);
                }
                let mut devices: Vec<String> = Vec::with_capacity(devs.len());
                for d in devs.iter() {
                    if crate::apps::device(d).is_none() || devices.iter().any(|x| x == d) {
                        return Err(REFUSED);
                    }
                    devices.push(d.to_string());
                }
                Verb::AppsProcessCaps {
                    id: AppId::parse(id).ok_or(REFUSED)?,
                    mem_mib: bounded(mem, crate::apps::PROCESS_MEM_MIB).ok_or(REFUSED)?,
                    io: IoMax::from_token(io).ok_or(REFUSED)?,
                    devices,
                }
            }
            ["apps", "cores-slice", "off"] => Verb::AppsCoresSlice(None),
            ["apps", "cores-slice", n] => {
                Verb::AppsCoresSlice(Some(bounded(n, CORES_MIN_MIB).ok_or(REFUSED)?))
            }
            ["apps", "budget", "off"] => Verb::AppsBudget(None),
            ["apps", "budget", m, t] => Verb::AppsBudget(Some((
                bounded(m, BUDGET_MEM_MIB).ok_or(REFUSED)?,
                bounded(t, BUDGET_TASKS).ok_or(REFUSED)?,
            ))),
            ["apps", "unprep"] => Verb::AppsUnprep,
            ["engine", "sew", rest @ ..] => Verb::Sew(SewVerb::parse(rest).ok_or(REFUSED)?),
            ["apps", "podman", "install"] => Verb::AppsPodmanInstall,
            ["apps", "podman", "uninstall"] => Verb::AppsPodmanUninstall,
            ["desktop", "packages", "install"] => Verb::DesktopPackagesInstall,
            ["desktop", "x11-dir"] => Verb::DesktopX11Dir,
            ["agents", "check"] => Verb::AgentsCheck,
            ["agents", "place", ws, pid, start] => Verb::AgentsPlace {
                ws: crate::agent_cgroup::AgentWs::parse(ws).ok_or(REFUSED)?,
                pid: crate::agent_cgroup::pid_ok(pid).ok_or(REFUSED)?,
                start: crate::agent_cgroup::start_ok(start).ok_or(REFUSED)?,
            },
            ["agents", "nft", rest @ ..] => Verb::AgentNft(crate::agent_nft::NftVerb::parse(rest).ok_or(REFUSED)?),
            ["agents", "badge", rest @ ..] => Verb::AgentBadge(crate::agent_badge::BadgeVerb::parse(rest).ok_or(REFUSED)?),
            ["exec", rest @ ..] => Verb::Exec(crate::rootexec::ExecVerb::parse(rest).ok_or(REFUSED)?),
            ["login", rest @ ..] => Verb::Login(crate::login::LoginVerb::parse(rest).ok_or(REFUSED)?),
            ["agents", rest @ ..] => Verb::AgentScope(crate::agent_scope::ScopeVerb::parse(rest).ok_or(REFUSED)?),
            ["front", "status"] => Verb::FrontStatus,
            ["front", "install"] => Verb::FrontInstall,
            ["front", "remove"] => Verb::FrontRemove,
            ["front", "http", "status"] => Verb::FrontHttpStatus,
            ["front", "http", "install"] => Verb::FrontHttpInstall,
            ["front", "http", "remove"] => Verb::FrontHttpRemove,
            ["creds", "status"] => Verb::CredsStatus,
            ["creds", "put", c] => Verb::CredsPut(cred_token(c)?),
            ["creds", "bind", u, c] => Verb::CredsBind { unit: unit_token(u)?, cred: cred_token(c)? },
            ["creds", "unbind", u, c] => Verb::CredsUnbind { unit: unit_token(u)?, cred: cred_token(c)? },
            ["creds", "restart", u] => Verb::CredsRestart(unit_token(u)?),
            ["creds", "remove", c] => Verb::CredsRemove(cred_token(c)?),
            ["compliance", "nft-input-policy"] => Verb::ComplianceNftInputPolicy,
            _ => return Err(REFUSED),
        };
        Ok(v)
    }

    /// The canonical argv (`parse(argv())` round-trips).
    pub fn argv(&self) -> Vec<String> {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        match self {
            Verb::HelperVersion => s(&["helper", "version"]),
            Verb::HelperSelfUpdate => s(&["helper", "self-update"]),
            Verb::HelperSelfRollback => s(&["helper", "self-rollback"]),
            Verb::HelperLegacyRetire(Legacy::Mail) => s(&["helper", "legacy-retire", "mail"]),
            Verb::HelperLegacyRetire(Legacy::Pg) => s(&["helper", "legacy-retire", "pg"]),
            Verb::HelperAuditTail => s(&["helper", "audit-tail"]),
            Verb::HelperCliRefresh => s(&["helper", "cli-refresh"]),
            Verb::HelperHostedClaimRemove => s(&["helper", "hosted-claim-remove"]),
            Verb::MailEnsureUser => s(&["mail", "ensure-user"]),
            Verb::MailMkdir(t) => s(&[
                "mail",
                "mkdir",
                match t {
                    MkdirTarget::Config => "config",
                    MkdirTarget::Data => "data",
                    MkdirTarget::Log => "log",
                    MkdirTarget::DropinDir => "dropin-dir",
                },
            ]),
            Verb::MailChown(t) => s(&[
                "mail",
                "chown",
                match t {
                    ChownTarget::Config => "config",
                    ChownTarget::Data => "data",
                    ChownTarget::Log => "log",
                },
            ]),
            Verb::MailTighten(t) => s(&[
                "mail",
                "tighten",
                match t {
                    ChownTarget::Config => "config",
                    ChownTarget::Data => "data",
                    ChownTarget::Log => "log",
                },
            ]),
            Verb::MailStoreState => s(&["mail", "store-state"]),
            Verb::MailRenderUnit => s(&["mail", "render-unit"]),
            Verb::MailRenderDropin => s(&["mail", "render-dropin"]),
            Verb::MailInstallBin => s(&["mail", "install-bin"]),
            Verb::MailSystemctl(m) => s(&[
                "mail",
                "systemctl",
                match m {
                    MailSystemctl::DaemonReload => "daemon-reload",
                    MailSystemctl::EnableNow => "enable-now",
                    MailSystemctl::Restart => "restart",
                    MailSystemctl::Stop => "stop",
                    MailSystemctl::DisableNow => "disable-now",
                },
            ]),
            Verb::MailRemove(t) => s(&[
                "mail",
                "remove",
                match t {
                    RemoveTarget::Unit => "unit",
                    RemoveTarget::DropinDir => "dropin-dir",
                    RemoveTarget::Bin => "bin",
                    RemoveTarget::Data => "data",
                    RemoveTarget::Log => "log",
                    RemoveTarget::Config => "config",
                },
            ]),
            Verb::MailUsage => s(&["mail", "usage"]),
            Verb::MailSnapshotData => s(&["mail", "snapshot-data"]),
            Verb::MailRestoreData => s(&["mail", "restore-data"]),
            Verb::PgDaemonReload => s(&["pg", "systemctl", "daemon-reload"]),
            Verb::PgSystemctl { op, now, unit } => {
                let mut v = s(&["pg", "systemctl", pg_op_name(*op)]);
                if *now {
                    v.push("--now".into());
                }
                v.push(unit.as_str().into());
                v
            }
            Verb::PgInstallRamFence => s(&["pg", "install-ram-fence"]),
            Verb::PgPsql { db, flags, cluster, name } => {
                let mut v = s(&["pg", "psql"]);
                if let Some(m) = cluster {
                    v.push("--cluster".into());
                    v.push(match name {
                        Some(n) => crate::pg_named::ref_token(*m, n),
                        None => m.token(),
                    });
                }
                v.push("-d".into());
                v.push(db.as_str().into());
                if flags.on_error_stop {
                    v.push("-v".into());
                    v.push("ON_ERROR_STOP=1".into());
                }
                match (flags.tuples_only, flags.unaligned) {
                    (true, true) => v.push("-tA".into()),
                    (true, false) => v.push("-t".into()),
                    (false, true) => v.push("-A".into()),
                    (false, false) => {}
                }
                v
            }
            Verb::PgHbaApp { add, id } => s(&[
                "pg",
                "hba-app",
                if *add { "add" } else { "remove" },
                id.as_str(),
            ]),
            Verb::PgClusters => s(&["pg", "clusters"]),
            Verb::PgAddMajor { major, dry_run } => {
                let mut v = s(&["pg", "add-major", &major.token()]);
                if *dry_run {
                    v.push("--dry-run".into());
                }
                v
            }
            Verb::PgEnsureCluster { major, port } => {
                let mut v = s(&["pg", "ensure-cluster", &major.token()]);
                if let Some(p) = port {
                    v.push(p.to_string());
                }
                v
            }
            Verb::PgEnsureNamed { major, name, port, wal_archive } => {
                let mut v = s(&["pg", "ensure-cluster", &crate::pg_named::ref_token(*major, name)]);
                if let Some(p) = port {
                    v.push(p.to_string());
                }
                if *wal_archive {
                    v.push("--wal-archive".into());
                }
                v
            }
            Verb::PgNamedSystemctl { op, major, name } => {
                s(&["pg", "systemctl", pg_op_name(*op), &crate::pg_named::ref_token(*major, name)])
            }
            Verb::PgNamedArchive { major, name, on } => {
                s(&["pg", "wal-archive", &crate::pg_named::ref_token(*major, name), on_off_name(*on)])
            }
            Verb::PgBaseBackup { major, name } => s(&["pg", "basebackup", &crate::pg_named::ref_token(*major, name)]),
            Verb::PgBackups { major, name } => s(&["pg", "backups", &crate::pg_named::ref_token(*major, name)]),
            Verb::PgRestoreTo { major, name, new_name, target, drill } => {
                let mut v = s(&["pg", "restore-to", &crate::pg_named::ref_token(*major, name), new_name.as_str(), &target.stamp()]);
                if *drill {
                    v.push("--drill".into());
                }
                v
            }
            Verb::PgDropDrill { major, name } => s(&["pg", "drop-drill", &crate::pg_named::ref_token(*major, name)]),
            Verb::PgStartConf { major, auto } => {
                s(&["pg", "start-conf", &major.token(), if *auto { "auto" } else { "manual" }])
            }
            Verb::PgInstallSlice => s(&["pg", "install-slice"]),
            Verb::PgCopyRoles { from, to, dry_run } => {
                let mut v = s(&["pg", "copy-roles", &from.token(), &to.token()]);
                if *dry_run {
                    v.push("--dry-run".into());
                }
                v
            }
            Verb::PgMoveDump { from, to, db, tag, schema_only } => {
                let mut v = s(&["pg", "move-dump", &from.token(), &to.token(), db.as_str(), tag]);
                if *schema_only {
                    v.push("--schema-only".into());
                }
                v
            }
            Verb::PgMoveRestore { to, db, tag, keep_force_off } => {
                let mut v = s(&["pg", "move-restore", &to.token(), db.as_str(), tag]);
                if *keep_force_off {
                    v.push("--keep-force-off".into());
                }
                v
            }
            Verb::PgMoveFileRemove { db, tag } => s(&["pg", "move-file-remove", db.as_str(), tag]),
            Verb::PgAllowConn { major, db, mode } => {
                s(&["pg", "allow-conn", &major.token(), db.as_str(), mode.token()])
            }
            Verb::PgDropDb { major, db } => s(&["pg", "drop-db", &major.token(), db.as_str()]),
            Verb::PgLogicalConf { major, wal_keep_mb: None, .. } => s(&["pg", "logical-conf", &major.token(), "--dry-run"]),
            Verb::PgLogicalConf { major, wal_keep_mb: Some(mb), if_logical } => {
                let mut v = s(&["pg", "logical-conf", &major.token(), "--wal-keep", &mb.to_string()]);
                if *if_logical {
                    v.push("--if-logical".into());
                }
                v
            }
            Verb::PgForceRls { major, db } => s(&["pg", "force-rls", &major.token(), db.as_str(), "on"]),
            Verb::PgDual { op, from, to, db, id } => {
                s(&["pg", "dual", op.token(), &from.token(), &to.token(), db.as_str(), id])
            }
            Verb::KeepStatus => s(&["keep", "status"]),
            Verb::KeepKekInit => s(&["keep", "kek", "init"]),
            Verb::KeepKekGet => s(&["keep", "kek", "get"]),
            Verb::KeepKekStage => s(&["keep", "kek", "stage"]),
            Verb::KeepKekCommit => s(&["keep", "kek", "commit"]),
            Verb::KeepKekAbort => s(&["keep", "kek", "abort"]),
            Verb::KeepGenGet => s(&["keep", "gen", "get"]),
            Verb::KeepGenBump => s(&["keep", "gen", "bump"]),
            Verb::DaemonHandoffDropinInstall => s(&["daemon", "handoff-dropin", "install"]),
            Verb::DaemonHandoffDropinRemove => s(&["daemon", "handoff-dropin", "remove"]),
            Verb::AppsStatus => s(&["apps", "status"]),
            Verb::AppsEnsureUser => s(&["apps", "ensure-user"]),
            Verb::AppsEnsureProcessUser => s(&["apps", "ensure-process-user"]),
            Verb::AppsSubid => s(&["apps", "subid"]),
            Verb::AppsLinger(on) => s(&["apps", "linger", on_off_name(*on)]),
            Verb::AppsDelegate(on) => s(&["apps", "delegate", on_off_name(*on)]),
            Verb::AppsIoCost(on) => s(&["apps", "io-cost", on_off_name(*on)]),
            Verb::AppsReservePorts(on) => s(&["apps", "reserve-ports", on_off_name(*on)]),
            Verb::AppsNftApply { gw, px, db } => {
                s(&["apps", "nft", "apply", &gw.token(), &px.token(), &db.token()])
            }
            Verb::AppsNftRemove => s(&["apps", "nft", "remove"]),
            Verb::AppsNftApp { id, gw, box_ports, db_ports } => {
                let mut v = vec!["apps".to_string(), "nft".into(), "app".into(), id.as_str().into(), gw.to_string()];
                v.extend(box_ports.iter().map(u16::to_string));
                if let Some(d) = db_ports {
                    v.push("--db".into());
                    v.extend(d.iter().map(u16::to_string));
                }
                v
            }
            Verb::AppsNftAppRemove(id) => s(&["apps", "nft", "app-remove", id.as_str()]),
            Verb::AppsInstallEngine => s(&["apps", "install-engine"]),
            Verb::AppsLogs { id, deployment, lines } => {
                s(&["apps", "logs", id.as_str(), deployment, &lines.to_string()])
            }
            Verb::AppsPackagesInstall => s(&["apps", "packages", "install"]),
            Verb::AppsPackagesInstallYouki => s(&["apps", "packages", "install-youki"]),
            Verb::AppsRuntime(r) => s(&["apps", "runtime", r.as_str()]),
            Verb::AppsProcessUnit(on) => s(&["apps", "process-unit", on_off_name(*on)]),
            Verb::AppsApparmor(on) => s(&["apps", "apparmor", on_off_name(*on)]),
            Verb::AppsProcessStart(id) => s(&["apps", "process", "start", id.as_str()]),
            Verb::AppsProcessStop(id) => s(&["apps", "process", "stop", id.as_str()]),
            Verb::AppsProcessPurge(id) => s(&["apps", "process", "purge", id.as_str()]),
            Verb::AppsProcessCaps { id, mem_mib, io, devices } => {
                let mem = mem_mib.to_string();
                let t = io.token();
                let mut v = vec!["apps", "process", "caps", id.as_str(), mem.as_str(), t.as_str()];
                v.extend(devices.iter().map(String::as_str));
                s(&v)
            }
            Verb::AppsCoresSlice(None) => s(&["apps", "cores-slice", "off"]),
            Verb::AppsCoresSlice(Some(n)) => s(&["apps", "cores-slice", &n.to_string()]),
            Verb::AppsBudget(None) => s(&["apps", "budget", "off"]),
            Verb::AppsBudget(Some((m, t))) => {
                s(&["apps", "budget", &m.to_string(), &t.to_string()])
            }
            Verb::AppsUnprep => s(&["apps", "unprep"]),
            Verb::Sew(v) => {
                let mut a = s(&["engine", "sew"]);
                a.extend(v.tail());
                a
            }
            Verb::AppsPodmanInstall => s(&["apps", "podman", "install"]),
            Verb::AppsPodmanUninstall => s(&["apps", "podman", "uninstall"]),
            Verb::DesktopPackagesInstall => s(&["desktop", "packages", "install"]),
            Verb::DesktopX11Dir => s(&["desktop", "x11-dir"]),
            Verb::AgentsPlace { ws, pid, start } => s(&["agents", "place", ws.as_str(), &pid.to_string(), &start.to_string()]),
            Verb::AgentsCheck => s(&["agents", "check"]),
            Verb::AgentScope(v) => {
                let mut a = s(&["agents"]);
                a.extend(v.tail());
                a
            }
            Verb::AgentNft(v) => {
                let mut a = s(&["agents", "nft"]);
                a.extend(v.tail());
                a
            }
            Verb::AgentBadge(v) => {
                let mut a = s(&["agents", "badge"]);
                a.extend(v.tail());
                a
            }
            Verb::Exec(v) => {
                let mut a = s(&["exec"]);
                a.extend(v.tail());
                a
            }
            Verb::Login(v) => {
                let mut a = s(&["login"]);
                a.extend(v.tail());
                a
            }
            Verb::FrontStatus => s(&["front", "status"]),
            Verb::FrontInstall => s(&["front", "install"]),
            Verb::FrontRemove => s(&["front", "remove"]),
            Verb::FrontHttpStatus => s(&["front", "http", "status"]),
            Verb::FrontHttpInstall => s(&["front", "http", "install"]),
            Verb::FrontHttpRemove => s(&["front", "http", "remove"]),
            Verb::CredsStatus => s(&["creds", "status"]),
            Verb::CredsPut(c) => s(&["creds", "put", c]),
            Verb::CredsBind { unit, cred } => s(&["creds", "bind", unit, cred]),
            Verb::CredsUnbind { unit, cred } => s(&["creds", "unbind", unit, cred]),
            Verb::CredsRestart(u) => s(&["creds", "restart", u]),
            Verb::CredsRemove(c) => s(&["creds", "remove", c]),
            Verb::ComplianceNftInputPolicy => s(&["compliance", "nft-input-policy"]),
        }
    }

    /// `open` or `daemon` (§5.4, §7).
    pub fn class(&self) -> Class {
        use Class::*;
        match self {
            Verb::HelperVersion | Verb::HelperSelfUpdate | Verb::HelperAuditTail => Open,
            Verb::HelperSelfRollback | Verb::HelperLegacyRetire(_) => Daemon,
            // Root writes a file on every admin's PATH: only the daemon asks.
            Verb::HelperCliRefresh => Daemon,
            // Root removes a file in its own config folder: only the daemon,
            // after its claim, asks.
            Verb::HelperHostedClaimRemove => Daemon,

            Verb::MailEnsureUser
            | Verb::MailMkdir(_)
            | Verb::MailChown(_)
            // Only ever clears permission bits on Stalwart's own tree.
            | Verb::MailTighten(_)
            | Verb::MailStoreState
            | Verb::MailRenderDropin
            | Verb::MailInstallBin
            | Verb::MailUsage => Open,
            Verb::MailSystemctl(
                MailSystemctl::DaemonReload | MailSystemctl::EnableNow | MailSystemctl::Restart,
            ) => Open,
            Verb::MailSystemctl(MailSystemctl::Stop | MailSystemctl::DisableNow) => Daemon,
            Verb::MailRenderUnit
            | Verb::MailRemove(_)
            | Verb::MailSnapshotData
            | Verb::MailRestoreData => Daemon,

            Verb::PgDaemonReload | Verb::PgInstallRamFence => Open,
            Verb::PgSystemctl { op, .. } => match op {
                PgOp::Start | PgOp::Restart | PgOp::Enable | PgOp::IsActive => Open,
                PgOp::Stop | PgOp::Disable => Daemon,
            },
            Verb::PgPsql { .. } => Daemon,
            // Changes who may log in to Postgres: the daemon's call only.
            Verb::PgHbaApp { .. } => Daemon,
            // Reading and a dry run.
            Verb::PgClusters | Verb::PgAddMajor { dry_run: true, .. } => Open,
            // What base backups and WAL a named cluster has: reading only,
            // but it walks postgres-owned folders as root, so only the
            // daemon asks (review L6).
            // A cluster's boot setting and the shared slice override what
            // the owner chose: the daemon's call only (review #1 L3).
            Verb::PgInstallSlice | Verb::PgStartConf { auto: true, .. } => Daemon,
            // Packages and apt trust, a new cluster on a port, roles with
            // their passwords, a database's data, who may connect, a drop:
            // the daemon's call (the owner's or the toggle's, PRD §12).
            Verb::PgAddMajor { dry_run: false, .. }
            | Verb::PgEnsureCluster { .. }
            // A named cluster and its unit: the daemon's call (the owner's
            // or the Postgres-versions switch's, prd-named-pg-clusters-v1 §6).
            | Verb::PgEnsureNamed { .. }
            | Verb::PgNamedSystemctl { .. }
            // A named cluster's archive setting (protocol 18): the daemon's
            // call (the owner's or the Postgres-versions switch's).
            | Verb::PgNamedArchive { .. }
            // Point-in-time restore (protocol 19): a backup's disk, a new
            // cluster on a port, removing a drill: the daemon's call (the
            // owner's or the Postgres-versions switch's).
            | Verb::PgBaseBackup { .. }
            | Verb::PgBackups { .. }
            | Verb::PgRestoreTo { .. }
            | Verb::PgDropDrill { .. }
            | Verb::PgStartConf { auto: false, .. }
            | Verb::PgCopyRoles { .. }
            | Verb::PgMoveDump { .. }
            | Verb::PgMoveRestore { .. }
            | Verb::PgMoveFileRemove { .. }
            | Verb::PgAllowConn { .. }
            | Verb::PgDropDb { .. } => Daemon,
            // Live dual-run (protocol 10). Reading the drop-in: open.
            // `pg dual status` reads both clusters' catalogs per call, so
            // it is the daemon's alone (security review A-L3: no caller but
            // the daemon, whose loops pace it, can make root run it in a
            // loop). Writing the
            // `wal_level` drop-in (any later restart applies it, L25), a
            // replication role, a publication, a subscription, the DDL
            // freeze, FORCE RLS: the daemon's call only (the owner's for
            // `--prepare-live`, the daemon gate's otherwise).
            Verb::PgLogicalConf { wal_keep_mb: None, .. } => Open,
            Verb::PgLogicalConf { .. } | Verb::PgForceRls { .. } | Verb::PgDual { .. } => Daemon,

            Verb::KeepStatus | Verb::KeepGenGet => Open,
            Verb::KeepKekInit
            | Verb::KeepKekGet
            | Verb::KeepKekStage
            | Verb::KeepKekCommit
            | Verb::KeepKekAbort
            | Verb::KeepGenBump => Daemon,

            // Changes how systemd stops the daemon's own unit (what
            // survives a stop) and which process may name its main pid:
            // only the daemon itself may ask.
            Verb::DaemonHandoffDropinInstall | Verb::DaemonHandoffDropinRemove => Daemon,

            // apps: reading, tightening, or converging to the state box
            // prep sets anyway is open. Loosening, stopping, changing limits
            // or the OCI runtime away from the default is daemon-only, and
            // so is starting an App: only the daemon decides what runs as
            // k2app.
            Verb::AppsStatus
            | Verb::AppsEnsureUser
            | Verb::AppsEnsureProcessUser
            | Verb::AppsSubid
            | Verb::AppsLinger(true)
            | Verb::AppsDelegate(true)
            | Verb::AppsIoCost(true)
            | Verb::AppsReservePorts(true)
            | Verb::AppsPackagesInstall
            | Verb::AppsPackagesInstallYouki
            | Verb::AppsRuntime(OciRuntime::Crun)
            | Verb::AppsProcessUnit(true)
            | Verb::AppsApparmor(true) => Open,
            Verb::AppsLinger(false)
            | Verb::AppsDelegate(false)
            | Verb::AppsIoCost(false)
            | Verb::AppsReservePorts(false)
            | Verb::AppsNftRemove
            // Which App reaches which gateway port, and which engine binary
            // runs as k2app: the daemon's call (signature-gated as well).
            | Verb::AppsNftApp { .. }
            | Verb::AppsNftAppRemove(_)
            | Verb::AppsInstallEngine
            // An App's output is its owner's: the daemon decides who sees it.
            | Verb::AppsLogs { .. }
            | Verb::AppsRuntime(OciRuntime::Youki)
            | Verb::AppsProcessUnit(false)
            // Unloading the MAC profile loosens every App.
            | Verb::AppsApparmor(false)
            | Verb::AppsProcessStart(_)
            | Verb::AppsProcessStop(_)
            // Limits and device grants: the daemon decides (owner-approved).
            | Verb::AppsProcessCaps { .. }
            // Deletes an App's data.
            | Verb::AppsProcessPurge(_)
            | Verb::AppsCoresSlice(_)
            | Verb::AppsBudget(_)
            | Verb::AppsUnprep
            // Which Podman runs as k2app, like which engine: the daemon's
            // call (the owner opted in at box prep), sha-pinned as well.
            | Verb::AppsPodmanInstall
            // Takes Apps' container stack away.
            | Verb::AppsPodmanUninstall => Daemon,
            Verb::Sew(v) => v.class(),
            // Installs distro packages for the virtual desktop: only on an
            // Owner's yes, which the daemon checks (PRD §2.6), so only the
            // daemon may ask.
            Verb::DesktopPackagesInstall => Daemon,
            // Root makes a folder under /tmp: only when the daemon starts a
            // desktop and finds it missing.
            Verb::DesktopX11Dir => Daemon,
            // Moves a process between cgroups as root: only the daemon, for
            // the sessions it spawns.
            Verb::AgentsPlace { .. } | Verb::AgentsCheck => Daemon,
            Verb::AgentScope(v) => v.class(),
            Verb::AgentNft(v) => v.class(),
            Verb::AgentBadge(v) => v.class(),
            // Runs a command as root, or changes who may use sudo: only
            // the daemon itself may ask.
            Verb::Exec(v) => v.class(),
            Verb::Login(v) => v.class(),
            Verb::FrontStatus | Verb::FrontHttpStatus => Open,
            // Moves who owns the box's :443 onto the daemon's own unit (and
            // back): only the daemon itself may ask.
            Verb::FrontInstall | Verb::FrontRemove | Verb::FrontHttpInstall | Verb::FrontHttpRemove => Daemon,
            // Sets a credential a root unit reads, changes what a unit
            // loads, restarts a unit, deletes one: the daemon's call only
            // (owner/Admin + a vault confirm on the daemon side). Status
            // too: which root units load K2 credentials is not for agents
            // (review B-L4).
            Verb::CredsStatus
            | Verb::CredsPut(_)
            | Verb::CredsBind { .. }
            | Verb::CredsUnbind { .. }
            | Verb::CredsRestart(_)
            | Verb::CredsRemove(_) => Daemon,
            // Read-only, but root reads the box's firewall layout: only the
            // daemon's main process may ask, never an agent or a shell tab
            // through sudo (build pack §4.12, F-2). Never `Open`.
            Verb::ComplianceNftInputPolicy => Daemon,
            // Re-applying the canonical ranges is a tightening anyone may
            // ask for (boot, drift). Other ranges could open more loopback
            // ports to Apps: the daemon's call.
            // 0.46.11 (protocol 15): only the per-App table is a tightening
            // anyone may re-apply (it renders from the helper's own state).
            // The band form admits every App to every cluster in the band,
            // so on a box already on `per-app` it loosens: the daemon's
            // call, like any other range.
            Verb::AppsNftApply { gw, px, db } => {
                if (*gw, *px, *db) == (crate::apps::GATEWAY_PORTS, crate::apps::PROXY_PORTS, NftDb::PerApp) {
                    Open
                } else {
                    Daemon
                }
            }
        }
    }

    /// `Some(cap)` when the verb reads stdin (up to `cap` bytes); `None`
    /// when it takes none and stdin is never read.
    pub fn stdin_cap(&self) -> Option<usize> {
        match self {
            Verb::HelperSelfUpdate => Some(CAP_SELF_UPDATE),
            Verb::MailRenderUnit => Some(CAP_TEMPLATE),
            Verb::MailInstallBin => Some(CAP_INSTALL_BIN),
            Verb::AppsInstallEngine => Some(CAP_ENGINE),
            Verb::AppsPodmanInstall => Some(crate::podman::CAP_BUNDLE),
            Verb::PgPsql { .. } => Some(CAP_SQL),
            // Extra socket paths for the kernel checks (protocol 23), one a line.
            Verb::AgentBadge(crate::agent_badge::BadgeVerb::Allow { .. }) => Some(crate::agent_badge::ALLOW_STDIN_CAP),
            Verb::PgCopyRoles { .. } => Some(CAP_ROLES),
            // The database owner's login (review #1 H1): one small JSON object.
            Verb::PgMoveRestore { .. } => Some(CAP_MOVE_LOGIN),
            // The replication role's password (never argv, never audited).
            Verb::PgDual { op: crate::pg_dual::DualOp::SetupSource | crate::pg_dual::DualOp::Subscribe, .. } => {
                Some(crate::pg_dual::CAP_DUAL_SECRET)
            }
            Verb::PgForceRls { .. } => Some(crate::pg_dual::CAP_FORCE_OIDS),
            // The plaintext value; never in argv or the audit line.
            Verb::CredsPut(_) => Some(crate::creds::CAP_CRED),
            Verb::Sew(v) => v.stdin_cap(),
            // The request (protocol 25); the password (never argv, never audited).
            Verb::Exec(v) => v.stdin_cap(),
            Verb::Login(v) => v.stdin_cap(),
            _ => None,
        }
    }

    /// Mutating verbs take the global lock. Reads and `psql` don't (SQL
    /// concurrency is Postgres's job, and a 60 s statement must not starve
    /// a restart).
    pub fn takes_lock(&self) -> bool {
        if let Verb::Sew(v) = self {
            return !v.reads_only();
        }
        if let Verb::AgentScope(v) = self {
            return !v.reads_only();
        }
        if let Verb::AgentNft(v) = self {
            return !v.reads_only();
        }
        if let Verb::AgentBadge(v) = self {
            return !v.reads_only();
        }
        if let Verb::Exec(v) = self {
            return v.takes_lock();
        }
        if let Verb::Login(v) = self {
            return !v.reads_only();
        }
        !matches!(
            self,
            Verb::HelperVersion
                | Verb::HelperAuditTail
                | Verb::MailUsage
                | Verb::MailStoreState
                | Verb::PgPsql { .. }
                | Verb::PgClusters
                | Verb::PgAddMajor { dry_run: true, .. }
                // A dump or restore runs as long as the data takes, as
                // postgres (no root write); holding the pg lock for it would
                // make every restart "busy" (Postgres orders the SQL).
                | Verb::PgMoveDump { .. }
                | Verb::PgMoveRestore { .. }
                // A base backup or a restore runs as long as the data takes;
                // each takes the `pgrestore` lock for itself and the pg lock
                // only around its short root writes (the new cluster's
                // creation and record), so a restart is never "busy" for an
                // hour. A drop takes both the same way.
                | Verb::PgBaseBackup { .. }
                | Verb::PgBackups { .. }
                | Verb::PgRestoreTo { .. }
                | Verb::PgDropDrill { .. }
                | Verb::PgLogicalConf { wal_keep_mb: None, .. }
                | Verb::PgDual { op: crate::pg_dual::DualOp::Status, .. }
                | Verb::PgSystemctl {
                    op: PgOp::IsActive,
                    ..
                }
                | Verb::KeepStatus
                | Verb::KeepKekGet
                | Verb::KeepGenGet
                | Verb::AppsStatus
                | Verb::AppsLogs { .. }
                | Verb::FrontStatus
                | Verb::FrontHttpStatus
                | Verb::CredsStatus
                // Read-only and bounded (64 KiB, 5 s): never the global lock
                // (build pack §4.12), so it can't make a mutating verb busy.
                | Verb::ComplianceNftInputPolicy
        )
    }

    /// `helper version` is the one verb that runs without euid 0 (§5.3).
    pub fn needs_root(&self) -> bool {
        !matches!(self, Verb::HelperVersion)
    }

    /// Namespace + verb for the audit line (never ids from argv beyond the
    /// validated enum names).
    pub fn audit_name(&self) -> String {
        let v = self.argv();
        match self {
            // DB names are validated ids; keep them out of the audit verb
            // field anyway (the db goes in its own field).
            Verb::PgPsql { cluster: None, .. } => "pg psql".to_string(),
            Verb::PgPsql { cluster: Some(m), name: None, .. } => format!("pg psql --cluster {}", m.token()),
            Verb::PgPsql { cluster: Some(m), name: Some(n), .. } => {
                format!("pg psql --cluster {}", crate::pg_named::ref_token(*m, n))
            }
            // The db and tag go in their own fields.
            Verb::PgMoveDump { from, to, schema_only, .. } => {
                format!("pg move-dump {} {}{}", from.token(), to.token(), if *schema_only { " --schema-only" } else { "" })
            }
            Verb::PgMoveRestore { to, keep_force_off, .. } => {
                format!("pg move-restore {}{}", to.token(), if *keep_force_off { " --keep-force-off" } else { "" })
            }
            Verb::PgMoveFileRemove { .. } => "pg move-file-remove".to_string(),
            Verb::PgAllowConn { major, mode, .. } => {
                format!("pg allow-conn {} {}", major.token(), mode.token())
            }
            Verb::PgDropDb { major, .. } => format!("pg drop-db {}", major.token()),
            Verb::PgForceRls { major, .. } => format!("pg force-rls {}", major.token()),
            Verb::PgDual { op, from, to, .. } => format!("pg dual {} {} {}", op.token(), from.token(), to.token()),
            _ => v.join(" "),
        }
    }

    /// The namespace word.
    pub fn namespace(&self) -> &'static str {
        match self.argv()[0].as_str() {
            "helper" => "helper",
            "mail" => "mail",
            "pg" => "pg",
            "daemon" => "daemon",
            "apps" => "apps",
            "engine" => "sew",
            "front" => "front",
            "creds" => "creds",
            "desktop" => "desktop",
            "agents" => "agents",
            "compliance" => "compliance",
            "exec" => "exec",
            "login" => "login",
            _ => "keep",
        }
    }
}

fn pg_op_name(op: PgOp) -> &'static str {
    match op {
        PgOp::Start => "start",
        PgOp::Restart => "restart",
        PgOp::Enable => "enable",
        PgOp::Stop => "stop",
        PgOp::Disable => "disable",
        PgOp::IsActive => "is-active",
    }
}

/// Every verb the catalog has, one representative each (tests, docs).
pub fn catalog() -> Vec<Verb> {
    let unit = PgUnit::parse("postgresql").expect("unit");
    let db = DbName::parse("postgres").expect("db");
    let jobs = DbName::parse("ws_jobs").expect("db");
    let (m16, m17) = (PgMajor::new(16).expect("16"), PgMajor::new(17).expect("17"));
    let mut v = vec![
        Verb::HelperVersion,
        Verb::HelperSelfUpdate,
        Verb::HelperSelfRollback,
        Verb::HelperLegacyRetire(Legacy::Mail),
        Verb::HelperLegacyRetire(Legacy::Pg),
        Verb::HelperAuditTail,
        Verb::HelperCliRefresh,
        Verb::HelperHostedClaimRemove,
        Verb::MailEnsureUser,
        Verb::MailRenderUnit,
        Verb::MailRenderDropin,
        Verb::MailInstallBin,
        Verb::MailUsage,
        Verb::MailStoreState,
        Verb::MailSnapshotData,
        Verb::MailRestoreData,
        Verb::PgDaemonReload,
        Verb::PgInstallRamFence,
        Verb::PgPsql {
            db: db.clone(),
            flags: PsqlFlags {
                on_error_stop: true,
                tuples_only: true,
                unaligned: true,
            },
            cluster: None,
            name: None,
        },
        Verb::PgPsql {
            db: db.clone(),
            flags: PsqlFlags {
                on_error_stop: true,
                tuples_only: true,
                unaligned: true,
            },
            cluster: Some(m17),
            name: None,
        },
        Verb::PgPsql {
            db,
            flags: PsqlFlags {
                on_error_stop: true,
                tuples_only: true,
                unaligned: true,
            },
            cluster: Some(m17),
            name: Some(ClusterName::parse("feedback").expect("name")),
        },
        Verb::PgClusters,
        Verb::PgAddMajor { major: m17, dry_run: false },
        Verb::PgAddMajor { major: m17, dry_run: true },
        Verb::PgEnsureCluster { major: m17, port: Some(5433) },
        Verb::PgEnsureCluster { major: m17, port: None },
        Verb::PgEnsureNamed { major: m17, name: ClusterName::parse("feedback").expect("name"), port: Some(5434), wal_archive: true },
        Verb::PgEnsureNamed { major: m17, name: ClusterName::parse("feedback").expect("name"), port: None, wal_archive: false },
        Verb::PgEnsureNamed { major: m17, name: ClusterName::parse("feedback").expect("name"), port: None, wal_archive: true },
        Verb::PgEnsureNamed { major: m17, name: ClusterName::parse("feedback").expect("name"), port: Some(5434), wal_archive: false },
        Verb::PgNamedSystemctl { op: PgOp::Restart, major: m17, name: ClusterName::parse("feedback").expect("name") },
        Verb::PgNamedSystemctl { op: PgOp::IsActive, major: m17, name: ClusterName::parse("feedback").expect("name") },
        Verb::PgNamedArchive { major: m17, name: ClusterName::parse("feedback").expect("name"), on: true },
        Verb::PgNamedArchive { major: m17, name: ClusterName::parse("feedback").expect("name"), on: false },
        Verb::PgBaseBackup { major: m17, name: ClusterName::parse("feedback").expect("name") },
        Verb::PgBackups { major: m17, name: ClusterName::parse("feedback").expect("name") },
        Verb::PgRestoreTo {
            major: m17,
            name: ClusterName::parse("feedback").expect("name"),
            new_name: ClusterName::parse("fb_drill").expect("name"),
            target: crate::pg_restore::UtcTime::parse_stamp("20261122T101500Z").expect("time"),
            drill: true,
        },
        Verb::PgRestoreTo {
            major: m17,
            name: ClusterName::parse("feedback").expect("name"),
            new_name: ClusterName::parse("fb_restored").expect("name"),
            target: crate::pg_restore::UtcTime::parse_stamp("20261122T101500Z").expect("time"),
            drill: false,
        },
        Verb::PgDropDrill { major: m17, name: ClusterName::parse("fb_drill").expect("name") },
        Verb::PgStartConf { major: m16, auto: true },
        Verb::PgStartConf { major: m16, auto: false },
        Verb::PgInstallSlice,
        Verb::PgCopyRoles { from: m16, to: m17, dry_run: false },
        Verb::PgCopyRoles { from: m16, to: m17, dry_run: true },
        Verb::PgMoveDump { from: m16, to: m17, db: jobs.clone(), tag: "20261020T101500Z".into(), schema_only: false },
        Verb::PgMoveDump { from: m16, to: m17, db: jobs.clone(), tag: "20261020T101500Z".into(), schema_only: true },
        Verb::PgMoveRestore { to: m17, db: jobs.clone(), tag: "20261020T101500Z".into(), keep_force_off: false },
        Verb::PgMoveRestore { to: m17, db: jobs.clone(), tag: "20261020T101500Z".into(), keep_force_off: true },
        Verb::PgMoveFileRemove { db: jobs.clone(), tag: "20261020T101500Z".into() },
        Verb::PgAllowConn { major: m16, db: jobs.clone(), mode: ConnMode::Off },
        Verb::PgAllowConn { major: m16, db: jobs.clone(), mode: ConnMode::Quiesce },
        Verb::PgAllowConn { major: m16, db: jobs.clone(), mode: ConnMode::On },
        Verb::PgAllowConn { major: m16, db: jobs.clone(), mode: ConnMode::QuiesceRepl },
        Verb::PgLogicalConf { major: m16, wal_keep_mb: None, if_logical: false },
        Verb::PgLogicalConf { major: m16, wal_keep_mb: Some(2048), if_logical: false },
        Verb::PgLogicalConf { major: m16, wal_keep_mb: Some(8192), if_logical: true },
        Verb::PgForceRls { major: m17, db: jobs.clone() },
        Verb::PgDropDb { major: m16, db: jobs.clone() },
        Verb::PgHbaApp {
            add: true,
            id: AppId::parse("jobs").expect("id"),
        },
        Verb::PgDual { op: crate::pg_dual::DualOp::SetupSource, from: m16, to: m17, db: jobs.clone(), id: "0123456789ab".into() },
        Verb::PgDual { op: crate::pg_dual::DualOp::Subscribe, from: m16, to: m17, db: jobs.clone(), id: "0123456789ab".into() },
        Verb::PgDual { op: crate::pg_dual::DualOp::Detach, from: m16, to: m17, db: jobs.clone(), id: "0123456789ab".into() },
        Verb::PgDual { op: crate::pg_dual::DualOp::Teardown, from: m16, to: m17, db: jobs.clone(), id: "0123456789ab".into() },
        Verb::PgDual { op: crate::pg_dual::DualOp::Status, from: m16, to: m17, db: jobs, id: "0123456789ab".into() },
        Verb::PgHbaApp {
            add: false,
            id: AppId::parse("acme-skin").expect("id"),
        },
        Verb::KeepStatus,
        Verb::KeepKekInit,
        Verb::KeepKekGet,
        Verb::KeepKekStage,
        Verb::KeepKekCommit,
        Verb::KeepKekAbort,
        Verb::KeepGenGet,
        Verb::KeepGenBump,
        Verb::DaemonHandoffDropinInstall,
        Verb::DaemonHandoffDropinRemove,
        Verb::AppsStatus,
        Verb::AppsEnsureUser,
        Verb::AppsEnsureProcessUser,
        Verb::AppsSubid,
        Verb::AppsNftApply {
            gw: crate::apps::GATEWAY_PORTS,
            px: crate::apps::PROXY_PORTS,
            db: NftDb::Band(crate::apps::DB_PORTS),
        },
        Verb::AppsNftApply {
            gw: crate::apps::GATEWAY_PORTS,
            px: crate::apps::PROXY_PORTS,
            db: NftDb::PerApp,
        },
        Verb::AppsNftRemove,
        Verb::AppsNftApp {
            id: AppId::parse("acme-skin").expect("id"),
            gw: 38_601,
            box_ports: vec![],
            db_ports: None,
        },
        Verb::AppsNftApp {
            id: AppId::parse("hearth").expect("id"),
            gw: 38_602,
            box_ports: vec![8470, 7880],
            db_ports: None,
        },
        Verb::AppsNftApp {
            id: AppId::parse("feedback").expect("id"),
            gw: 38_603,
            box_ports: vec![8470, 7880, 8001, 8002, 8003, 8004, 8005, 8006],
            db_ports: Some(vec![5432, 5434]),
        },
        Verb::AppsNftApp {
            id: AppId::parse("notes").expect("id"),
            gw: 38_604,
            box_ports: vec![],
            db_ports: Some(vec![]),
        },
        Verb::AppsNftAppRemove(AppId::parse("acme-skin").expect("id")),
        Verb::AppsInstallEngine,
        Verb::AppsLogs {
            id: AppId::parse("jobs").expect("id"),
            deployment: "d-0123456789ab".into(),
            lines: 200,
        },
        Verb::AppsPackagesInstall,
        Verb::AppsPackagesInstallYouki,
        Verb::AppsRuntime(OciRuntime::Crun),
        Verb::AppsRuntime(OciRuntime::Youki),
        Verb::AppsProcessStart(AppId::parse("jobs").expect("id")),
        Verb::AppsProcessStop(AppId::parse("jobs").expect("id")),
        Verb::AppsProcessPurge(AppId::parse("jobs").expect("id")),
        Verb::AppsProcessCaps {
            id: AppId::parse("jobs").expect("id"),
            mem_mib: 512,
            io: crate::apps::IoMax::k2_default(),
            devices: vec![],
        },
        Verb::AppsProcessCaps {
            id: AppId::parse("gpu-job").expect("id"),
            mem_mib: 8192,
            io: crate::apps::IoMax::unlimited(),
            devices: vec!["dri-render128".into(), "nvidia0".into(), "nvidiactl".into()],
        },
        Verb::AppsCoresSlice(Some(768)),
        Verb::AppsCoresSlice(None),
        Verb::AppsBudget(Some((4096, 4096))),
        Verb::AppsBudget(None),
        Verb::AppsUnprep,
        Verb::AppsPodmanInstall,
        Verb::AppsPodmanUninstall,
        Verb::DesktopPackagesInstall,
        Verb::DesktopX11Dir,
        Verb::AgentsPlace { ws: crate::agent_cgroup::AgentWs::parse("ws-1").expect("ws"), pid: 4242, start: 123456 },
        Verb::AgentsCheck,
    ];
    v.extend(SewVerb::catalog().into_iter().map(Verb::Sew));
    v.extend(crate::agent_scope::ScopeVerb::catalog().into_iter().map(Verb::AgentScope));
    v.extend(crate::agent_nft::NftVerb::catalog().into_iter().map(Verb::AgentNft));
    v.extend(crate::agent_badge::BadgeVerb::catalog().into_iter().map(Verb::AgentBadge));
    v.extend(crate::rootexec::ExecVerb::catalog().into_iter().map(Verb::Exec));
    v.extend(crate::login::LoginVerb::catalog().into_iter().map(Verb::Login));
    v.extend([Verb::FrontStatus, Verb::FrontInstall, Verb::FrontRemove]);
    v.extend([Verb::FrontHttpStatus, Verb::FrontHttpInstall, Verb::FrontHttpRemove]);
    v.extend([
        Verb::CredsStatus,
        Verb::CredsPut("ingest_key".into()),
        Verb::CredsBind { unit: "k2-watch.service".into(), cred: "ingest_key".into() },
        Verb::CredsUnbind { unit: "k2-watch.service".into(), cred: "ingest_key".into() },
        Verb::CredsRestart("k2-watch.service".into()),
        Verb::CredsRemove("ingest_key".into()),
    ]);
    v.push(Verb::ComplianceNftInputPolicy);
    for on in [true, false] {
        v.push(Verb::AppsLinger(on));
        v.push(Verb::AppsDelegate(on));
        v.push(Verb::AppsIoCost(on));
        v.push(Verb::AppsReservePorts(on));
        v.push(Verb::AppsProcessUnit(on));
        v.push(Verb::AppsApparmor(on));
    }
    for t in [
        MkdirTarget::Config,
        MkdirTarget::Data,
        MkdirTarget::Log,
        MkdirTarget::DropinDir,
    ] {
        v.push(Verb::MailMkdir(t));
    }
    for t in [ChownTarget::Config, ChownTarget::Data, ChownTarget::Log] {
        v.push(Verb::MailChown(t));
        v.push(Verb::MailTighten(t));
    }
    for t in [
        RemoveTarget::Unit,
        RemoveTarget::DropinDir,
        RemoveTarget::Bin,
        RemoveTarget::Data,
        RemoveTarget::Log,
        RemoveTarget::Config,
    ] {
        v.push(Verb::MailRemove(t));
    }
    for m in [
        MailSystemctl::DaemonReload,
        MailSystemctl::EnableNow,
        MailSystemctl::Restart,
        MailSystemctl::Stop,
        MailSystemctl::DisableNow,
    ] {
        v.push(Verb::MailSystemctl(m));
    }
    for op in [
        PgOp::Start,
        PgOp::Restart,
        PgOp::Enable,
        PgOp::Stop,
        PgOp::Disable,
        PgOp::IsActive,
    ] {
        v.push(Verb::PgSystemctl {
            op,
            now: false,
            unit: unit.clone(),
        });
    }
    for op in [PgOp::Enable, PgOp::Disable] {
        v.push(Verb::PgSystemctl {
            op,
            now: true,
            unit: unit.clone(),
        });
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_catalog_verb_round_trips() {
        for v in catalog() {
            let argv = v.argv();
            let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
            assert_eq!(Verb::parse(&refs).as_ref(), Ok(&v), "{argv:?}");
        }
    }

    /// The class table, written out once more by hand (§7). A verb moving
    /// class must change this test on purpose.
    #[test]
    fn class_table() {
        let daemon: &[&[&str]] = &[
            &["helper", "self-rollback"],
            &["helper", "legacy-retire", "mail"],
            &["helper", "legacy-retire", "pg"],
            &["mail", "render-unit"],
            &["mail", "systemctl", "stop"],
            &["mail", "systemctl", "disable-now"],
            &["mail", "remove", "unit"],
            &["mail", "remove", "dropin-dir"],
            &["mail", "remove", "bin"],
            &["mail", "remove", "data"],
            &["mail", "remove", "log"],
            &["mail", "remove", "config"],
            &["mail", "snapshot-data"],
            &["mail", "restore-data"],
            &["pg", "systemctl", "stop", "postgresql"],
            &["pg", "systemctl", "disable", "--now", "postgresql"],
            &["pg", "systemctl", "disable", "postgresql"],
            &["pg", "psql", "-d", "postgres"],
            &["pg", "hba-app", "add", "jobs"],
            &["pg", "hba-app", "remove", "jobs"],
            &["keep", "kek", "init"],
            &["keep", "kek", "get"],
            &["keep", "kek", "stage"],
            &["keep", "kek", "commit"],
            &["keep", "kek", "abort"],
            &["keep", "gen", "bump"],
            &["daemon", "handoff-dropin", "install"],
            &["daemon", "handoff-dropin", "remove"],
            &["front", "install"],
            &["front", "remove"],
            &["front", "http", "install"],
            &["front", "http", "remove"],
            // Root writes a file on every admin's PATH (protocol 9).
            &["helper", "cli-refresh"],
            // Root removes the hosted-claim marker (protocol 20).
            &["helper", "hosted-claim-remove"],
            // A credential a root unit reads; what a unit loads (protocol 10).
            &["creds", "put", "ingest_key"],
            &["creds", "bind", "k2-watch.service", "ingest_key"],
            &["creds", "unbind", "k2-watch.service", "ingest_key"],
            &["creds", "restart", "k2-watch.service"],
            &["creds", "remove", "ingest_key"],
            &["creds", "status"],
            // Distro packages for the virtual desktop, on an Owner's yes
            // (protocol 16).
            &["desktop", "packages", "install"],
            // Root makes /tmp/.X11-unix (protocol 25).
            &["desktop", "x11-dir"],
            // Root reads the firewall layout for the report card (protocol
            // 21): the daemon's call only, never Open (build pack §4.12, F-2).
            &["compliance", "nft-input-policy"],
        ];
        let open: &[&[&str]] = &[
            &["front", "status"],
            &["front", "http", "status"],
            &["helper", "version"],
            &["helper", "self-update"],
            &["helper", "audit-tail"],
            &["mail", "ensure-user"],
            &["mail", "mkdir", "data"],
            &["mail", "chown", "data"],
            &["mail", "render-dropin"],
            &["mail", "install-bin"],
            &["mail", "systemctl", "daemon-reload"],
            &["mail", "systemctl", "enable-now"],
            &["mail", "systemctl", "restart"],
            &["mail", "usage"],
            &["pg", "systemctl", "daemon-reload"],
            &["pg", "systemctl", "start", "postgresql"],
            &["pg", "systemctl", "restart", "postgresql@16-main"],
            &["pg", "systemctl", "enable", "--now", "postgresql.service"],
            &["pg", "systemctl", "is-active", "postgresql"],
            &["pg", "install-ram-fence"],
            &["keep", "status"],
            &["keep", "gen", "get"],
        ];
        for a in daemon {
            assert_eq!(Verb::parse(a).unwrap().class(), Class::Daemon, "{a:?}");
        }
        for a in open {
            assert_eq!(Verb::parse(a).unwrap().class(), Class::Open, "{a:?}");
        }
    }

    #[test]
    fn attack_table_is_refused() {
        let rejects: &[&[&str]] = &[
            &[],
            &["helper"],
            &["helper", "version", "--json"],
            &["helper", "self-update", "/tmp/x"],
            &["helper", "legacy-retire", "all"],
            &["helper", "legacy-retire", "/etc/sudoers"],
            // cli-refresh takes nothing: no path, version, content or flag.
            &["helper", "cli-refresh", "--force"],
            &["helper", "cli-refresh", "/usr/local/bin/k2"],
            &["helper", "cli-refresh", "0.40.148"],
            &["helper", "cli-refresh", ""],
            // compliance nft-input-policy takes nothing: no family, table,
            // path, flag or `ruleset` (protocol 21).
            &["compliance"],
            &["compliance", "nft-input-policy", "ruleset"],
            &["compliance", "nft-input-policy", "--json"],
            &["compliance", "nft-input-policy", "inet"],
            &["compliance", "nft-input-policy", "/usr/sbin/nft"],
            &["compliance", "nft", "list", "ruleset"],
            &["compliance", "nft-list-ruleset"],
            // desktop packages install takes no package name, path or flag.
            &["desktop"],
            &["desktop", "packages"],
            &["desktop", "packages", "install", "xterm"],
            &["desktop", "packages", "install", "xvfb"],
            &["desktop", "packages", "install", "--yes"],
            &["desktop", "packages", "remove"],
            &["desktop", "packages", "install-youki"],
            // desktop x11-dir takes nothing: no path, mode or flag.
            &["desktop", "x11-dir", "/tmp/.X11-unix"],
            &["desktop", "x11-dir", "/etc"],
            &["desktop", "x11-dir", "1777"],
            &["desktop", "x11-dir", "--force"],
            &["desktop", "x11-dir", ""],
            &["desktop", "x11dir"],
            &["desktop", "x11_dir"],
            &["desktop", "x11-dir-remove"],
            &["helper", "cli-refresh", "--", "x"],
            &["helper", "cli_refresh"],
            // hosted-claim-remove takes nothing: no path, name or flag.
            &["helper", "hosted-claim-remove", "/etc/k2-root-helper/hosted-claim"],
            &["helper", "hosted-claim-remove", "/etc/passwd"],
            &["helper", "hosted-claim-remove", "hosted-claim"],
            &["helper", "hosted-claim-remove", "--force"],
            &["helper", "hosted-claim-remove", ""],
            &["helper", "hosted-claim"],
            &["helper", "hosted_claim_remove"],
            &["cli", "refresh"],
            // Paths are never tokens.
            &["mail", "mkdir", "/etc/stalwart"],
            &["mail", "mkdir", "../etc"],
            &["mail", "chown", "/var/lib/stalwart"],
            &["mail", "chown", "dropin-dir"],
            &["mail", "remove", "/"],
            &["mail", "remove", "data", "--force"],
            &["mail", "remove", "data/.."],
            // Meta characters.
            &["mail", "mkdir", "data;id"],
            &["mail", "mkdir", "data id"],
            &["mail", "mkdir", "data\n"],
            &["mail", "mkdir", "data|x"],
            &["mail", "mkdir", "data$(id)"],
            &["mail", "mkdir", ""],
            // Old (protocol 2) argv shapes are not root-helper argv.
            &["write", "/etc/systemd/system/stalwart.service"],
            &["mail", "write", "unit"],
            &["mail", "systemctl", "enable", "--now", "stalwart"],
            &["mail", "systemctl", "start"],
            &["mail", "systemctl", "kill"],
            &["mail", "systemctl", "restart", "k2-daemon"],
            &["mail", "snapshot-data", "/tmp"],
            &["mail", "restore-data", "/etc"],
            // pg units and flags.
            &["pg", "systemctl", "start", "k2-daemon"],
            &["pg", "systemctl", "start", "postgresql@x-main"],
            &["pg", "systemctl", "start", "postgresql@123-main"],
            &["pg", "systemctl", "start", "postgresql@16-main;id"],
            &["pg", "systemctl", "start", "--now", "postgresql"],
            &["pg", "systemctl", "restart", "--now", "postgresql"],
            &["pg", "systemctl", "enable", "postgresql", "--now"],
            &["pg", "systemctl", "mask", "postgresql"],
            &["pg", "psql"],
            &["pg", "psql", "-d"],
            &["pg", "psql", "-c", "select 1"],
            &["pg", "psql", "-d", "postgres", "-c", "x"],
            &["pg", "psql", "-d", "postgres", "-f", "/etc/shadow"],
            &["pg", "psql", "-d", "postgres", "-o", "/tmp/x"],
            &["pg", "psql", "-d", "postgres", "-h", "evil"],
            &["pg", "psql", "-d", "postgres", "-U", "root"],
            &["pg", "psql", "-d", "postgres", "-L", "/tmp/log"],
            &["pg", "psql", "-d", "postgres", "-v", "X=1"],
            &[
                "pg",
                "psql",
                "-d",
                "postgres",
                "-v",
                "ON_ERROR_STOP=1",
                "-v",
                "ON_ERROR_STOP=1",
            ],
            &["pg", "psql", "-d", "postgres", "-d", "ws_x"],
            &["pg", "psql", "-d", "template0"],
            &["pg", "psql", "-d", "template1"],
            &["pg", "psql", "-d", "Postgres"],
            &["pg", "psql", "-d", "a'b"],
            &["pg", "psql", "-d", "a b"],
            &["pg", "psql", "-d", "a;b"],
            &["pg", "psql", "-d", "postgres", "-tA", "-t"],
            // hba-app: an App id, never a db, role, address or method.
            &["pg", "hba-app"],
            &["pg", "hba-app", "add"],
            &["pg", "hba-app", "add", "app_jobs"],
            &["pg", "hba-app", "add", "jobs", "0.0.0.0/0"],
            &["pg", "hba-app", "add", "jobs", "trust"],
            &["pg", "hba-app", "add", "Jobs"],
            &["pg", "hba-app", "add", "a--b"],
            &["pg", "hba-app", "add", "jobs\nhost"],
            &["pg", "hba-app", "replace", "jobs"],
            &["pg", "hba-app", "add", "../pg_hba.conf"],
            // keep never takes a user, a path or a value.
            &["keep", "kek", "get", "k2"],
            &["keep", "kek", "rewrap"],
            &["keep", "gen", "set", "9"],
            &["keep", "status", "root"],
            // Unknown namespaces.
            &["cell", "prepare"],
            &["daemon", "update"],
            // The daemon namespace takes no unit, path or setting.
            &["daemon", "handoff-dropin"],
            &["daemon", "handoff-dropin", "install", "k2-daemon.service"],
            &["daemon", "handoff-dropin", "/etc/systemd/system/x.service.d"],
            &["daemon", "handoff-dropin", "KillMode=none"],
            &["daemon", "systemctl", "restart"],
            // front: no unit, port, path or address from argv, ever.
            &["front"],
            &["front", "install", "k2-daemon.service"],
            &["front", "install", "443"],
            &["front", "install", "8443"],
            &["front", "install", "/etc/systemd/system/k2-front-443.socket"],
            &["front", "install", "ListenStream=0.0.0.0:22"],
            &["front", "remove", "k2-daemon.service"],
            &["front", "status", "--all"],
            &["front", "enable"],
            &["front", "socket", "install"],
            &["front", "install\n"],
            &["front", "Install"],
            &["front", "http"],
            &["front", "http", "install", "80"],
            &["front", "http", "install", "k2-daemon.service"],
            &["front", "http", "enable"],
            &["front", "http", "remove", "--all"],
        ];
        for r in rejects {
            assert!(Verb::parse(r).is_err(), "expected refusal: {r:?}");
        }
        let too_long = "a".repeat(65);
        assert!(Verb::parse(&["pg", "psql", "-d", &too_long]).is_err());
    }

    /// The `apps` namespace (protocol 6): classes written out by hand.
    #[test]
    fn apps_class_table() {
        let open: &[&[&str]] = &[
            &["apps", "status"],
            &["apps", "ensure-user"],
            &["apps", "ensure-process-user"],
            &["apps", "subid"],
            &["apps", "linger", "on"],
            &["apps", "delegate", "on"],
            &["apps", "io-cost", "on"],
            &["apps", "reserve-ports", "on"],
            // 0.46.11: the per-App table renders from the helper's state.
            &["apps", "nft", "apply", "38600-38899", "38900-38999", "per-app"],
            &["apps", "packages", "install"],
            &["apps", "packages", "install-youki"],
            &["apps", "runtime", "crun"],
            &["apps", "process-unit", "on"],
            &["apps", "apparmor", "on"],
        ];
        let daemon: &[&[&str]] = &[
            &["apps", "linger", "off"],
            &["apps", "delegate", "off"],
            &["apps", "io-cost", "off"],
            &["apps", "reserve-ports", "off"],
            &["apps", "nft", "remove"],
            &["apps", "runtime", "youki"],
            &["apps", "process-unit", "off"],
            &["apps", "apparmor", "off"],
            &["apps", "process", "start", "jobs"],
            &["apps", "process", "stop", "jobs"],
            &["apps", "process", "purge", "jobs"],
            &["apps", "process", "caps", "jobs", "512", "-.41943040.-.2000"],
            &["apps", "process", "caps", "jobs", "512", "-.-.-.-", "dri-render128", "dri-card0", "nvidia0", "nvidiactl", "nvidia-uvm", "nvidia-uvm-tools", "nvidia-modeset", "nvidia1"],
            &["apps", "cores-slice", "768"],
            &["apps", "cores-slice", "off"],
            &["apps", "budget", "4096", "4096"],
            &["apps", "budget", "off"],
            &["apps", "unprep"],
            &["apps", "nft", "app", "jobs", "38600"],
            &["apps", "nft", "app", "hearth", "38602", "8470", "7880"],
            &["apps", "nft", "app", "hearth", "38602", "8470", "--db", "5432", "5434"],
            &["apps", "nft", "app", "jobs", "38600", "--db"],
            &["apps", "nft", "app-remove", "jobs"],
            &["apps", "install-engine"],
            &["apps", "logs", "jobs", "d-0123456789ab", "200"],
            &["apps", "podman", "install"],
            &["apps", "podman", "uninstall"],
            // 0.46.11: the band admits every App to every cluster in it,
            // which loosens a box already on `per-app`.
            &["apps", "nft", "apply", "38600-38899", "38900-38999", "5432-5449"],
            // Non-canonical ranges could widen what Apps reach.
            &["apps", "nft", "apply", "1024-2047", "38900-38999", "5432"],
            &["apps", "nft", "apply", "1024-2047", "38900-38999", "per-app"],
            &["apps", "nft", "apply", "38600-38899", "6379", "5432"],
            &["apps", "nft", "apply", "38600-38899", "38900-38999", "5433"],
            // The pre-0.46.3 single port is no longer the canonical band.
            &["apps", "nft", "apply", "38600-38899", "38900-38999", "5432"],
            &["apps", "nft", "apply", "38600-38899", "38900-38999", "5432-5460"],
        ];
        for a in open {
            assert_eq!(Verb::parse(a).unwrap().class(), Class::Open, "{a:?}");
        }
        for a in daemon {
            assert_eq!(Verb::parse(a).unwrap().class(), Class::Daemon, "{a:?}");
        }
        assert_eq!(Verb::parse(&["apps", "status"]).unwrap().namespace(), "apps");
        assert!(!Verb::AppsStatus.takes_lock());
        assert!(Verb::AppsStatus.needs_root());
        for v in catalog().into_iter().filter(|v| v.namespace() == "apps") {
            if v == Verb::AppsInstallEngine {
                assert_eq!(v.stdin_cap(), Some(CAP_ENGINE));
                continue;
            }
            if v == Verb::AppsPodmanInstall {
                assert_eq!(v.stdin_cap(), Some(crate::podman::CAP_BUNDLE));
                assert!(v.takes_lock());
                continue;
            }
            assert_eq!(v.stdin_cap(), None, "{v:?}: apps verbs read no stdin");
            if v != Verb::AppsStatus && !matches!(v, Verb::AppsLogs { .. }) {
                assert!(v.takes_lock(), "{v:?}");
            }
        }
    }

    /// Paths, users, units, names and free-form values never parse.
    #[test]
    fn apps_attack_table_is_refused() {
        let rejects: &[&[&str]] = &[
            &["apps"],
            &["apps", "status", "--json"],
            &["apps", "ensure-user", "root"],
            &["apps", "ensure-user", "k2"],
            &["apps", "ensure-user", "--uid", "0"],
            &["apps", "subid", "100000-165535"],
            &["apps", "subid", "k2app"],
            &["apps", "linger"],
            &["apps", "linger", "k2"],
            &["apps", "linger", "on", "k2"],
            &["apps", "linger", "ON"],
            &["apps", "delegate", "on", "cpu"],
            &["apps", "delegate", "Delegate=yes"],
            &["apps", "io-cost", "on", "8:0"],
            &["apps", "io-cost", "8:0"],
            &["apps", "reserve-ports", "1-65535"],
            &["apps", "reserve-ports", "on", "38600-38999"],
            // nft: ranges are bounded and exact.
            &["apps", "nft", "apply"],
            &["apps", "nft", "apply", "38600-38899", "38900-38999"],
            &["apps", "nft", "apply", "1-65535", "38900-38999", "5432"],
            &["apps", "nft", "apply", "22", "38900-38999", "5432"],
            &["apps", "nft", "apply", "38600-40000", "38900-38999", "5432"],
            &["apps", "nft", "apply", "38600-38899", "38900-38999", "5432;flush ruleset"],
            &["apps", "nft", "apply", "38600-38899", "38900-38999", "5432", "53"],
            &["apps", "nft", "flush"],
            &["apps", "nft", "remove", "k2app"],
            // packages: never a name.
            &["apps", "packages", "install", "podman"],
            &["apps", "packages", "install", "netcat"],
            &["apps", "packages", "remove"],
            &["apps", "packages", "install-youki", "/tmp/youki.deb"],
            // runtime: an enum, never a path.
            &["apps", "runtime", "/usr/bin/crun"],
            &["apps", "runtime", "runc"],
            &["apps", "runtime", "runsc"],
            &["apps", "runtime", "krun"],
            &["apps", "runtime"],
            // process: the App id is the regex and nothing else.
            &["apps", "process", "start"],
            &["apps", "process", "start", "../k2-daemon"],
            &["apps", "process", "start", "k2-daemon.service"],
            &["apps", "process", "start", "jobs.service"],
            &["apps", "process", "start", "Jobs"],
            &["apps", "process", "start", "1jobs"],
            &["apps", "process", "start", "jobs-"],
            &["apps", "process", "start", "a--b"],
            &["apps", "process", "start", "jobs@x"],
            &["apps", "process", "start", "jobs", "--now"],
            &["apps", "process", "restart", "jobs"],
            &["apps", "process", "kill", "jobs"],
            // caps: bounded numbers, `-`, and device tokens only.
            &["apps", "process", "caps", "jobs"],
            &["apps", "process", "caps", "jobs", "512"],
            &["apps", "process", "caps", "jobs", "512", "-.-.-"],
            &["apps", "process", "caps", "jobs", "512", "-", "-", "-", "-"],
            &["apps", "process", "caps", "jobs", "512M", "-.-.-.-"],
            &["apps", "process", "caps", "jobs", "63", "-.-.-.-"],
            &["apps", "process", "caps", "jobs", "512", "-.40M.-.-"],
            &["apps", "process", "caps", "jobs", "512", "-.1.-.-"],
            &["apps", "process", "caps", "jobs", "512", "-.-.-.infinity"],
            &["apps", "process", "caps", "jobs", "512", "-.-.-.-", "/dev/sda"],
            &["apps", "process", "caps", "jobs", "512", "-.-.-.-", "kvm"],
            &["apps", "process", "caps", "jobs", "512", "-.-.-.-", "dri-render128", "dri-render128"],
            &["apps", "process", "caps", "jobs", "512", "-.-.-.-", "nvidia0", "nvidia1", "nvidia2", "nvidia3", "nvidia4", "nvidia5", "nvidia6", "nvidia7", "nvidia8"],
            &["apps", "process", "caps", "../x", "512", "-.-.-.-"],
            // The longer argv is for caps only.
            &["apps", "process", "start", "jobs", "a", "b", "c", "d", "e", "f"],
            &["apps", "process", "purge", "../x"],
            &["apps", "process", "purge", "jobs", "--all"],
            &["apps", "ensure-process-user", "k2app"],
            &["apps", "ensure-process-user", "root"],
            &["apps", "process-unit", "on", "/etc/systemd/system/x.service"],
            // apparmor: on|off and nothing else (never a profile or a path).
            &["apps", "apparmor"],
            &["apps", "apparmor", "on", "k2-app"],
            &["apps", "apparmor", "/etc/apparmor.d/k2-app"],
            &["apps", "apparmor", "complain"],
            &["apps", "apparmor", "unconfined"],
            // numbers: bounded decimal, no units.
            &["apps", "cores-slice", "0"],
            &["apps", "cores-slice", "127"],
            &["apps", "cores-slice", "768M"],
            &["apps", "cores-slice", "0768"],
            &["apps", "cores-slice", "-1"],
            &["apps", "cores-slice", "99999999"],
            &["apps", "budget", "4096"],
            &["apps", "budget", "4096", "4096", "x"],
            &["apps", "budget", "100", "4096"],
            &["apps", "budget", "4096", "10"],
            &["apps", "budget", "4096", "100000"],
            &["apps", "budget", "infinity", "4096"],
            &["apps", "unprep", "--force"],
            &["apps", "install-podman"],
            &["apps", "kvm", "on"],
            // nft app: one App id and one port inside the gateway range.
            &["apps", "nft", "app", "jobs"],
            &["apps", "nft", "app", "jobs", "5432"],
            &["apps", "nft", "app", "jobs", "38900"],
            &["apps", "nft", "app", "jobs", "38600-38601"],
            &["apps", "nft", "app", "jobs", "22"],
            &["apps", "nft", "app", "../x", "38600"],
            &["apps", "nft", "app", "jobs", "38600", "accept"],
            // Box services: never the deny-list, never a range, no repeats,
            // at most eight.
            &["apps", "nft", "app", "jobs", "38600", "22"],
            &["apps", "nft", "app", "jobs", "38600", "5432"],
            &["apps", "nft", "app", "jobs", "38600", "38601"],
            &["apps", "nft", "app", "jobs", "38600", "38950"],
            &["apps", "nft", "app", "jobs", "38600", "2019"],
            &["apps", "nft", "app", "jobs", "38600", "8470-8471"],
            &["apps", "nft", "app", "jobs", "38600", "08470"],
            &["apps", "nft", "app", "jobs", "38600", "8470", "8470"],
            &["apps", "nft", "app", "jobs", "38600", "2001", "2002", "2003", "2004", "2005", "2006", "2007", "2008", "2009"],
            // --db (15): band ports only, canonical, no repeats, last, ≤ 8.
            &["apps", "nft", "app", "jobs", "38600", "--db", ""],
            &["apps", "nft", "app", "jobs", "38600", "--db", "5460"],
            &["apps", "nft", "app", "jobs", "38600", "--db", "5431"],
            &["apps", "nft", "app", "jobs", "38600", "--db", "05432"],
            &["apps", "nft", "app", "jobs", "38600", "--db", "5432", "5432"],
            &["apps", "nft", "app", "jobs", "38600", "--db", "5432-5449"],
            &["apps", "nft", "app", "jobs", "38600", "--db", "5432,5433"],
            &["apps", "nft", "app", "jobs", "38600", "--db", "5432", "5433", "5434", "5435", "5436", "5437", "5438", "5439", "5440"],
            &["apps", "nft", "app", "jobs", "38600", "--db", "5432", "8470"],
            &["apps", "nft", "app", "jobs", "38600", "--db", "5432", "--db", "5433"],
            &["apps", "nft", "app", "jobs", "38600", "--db", "all"],
            &["apps", "nft", "app", "jobs", "38600", "--db", "none"],
            &["apps", "nft", "app", "user.slice/x", "38600"],
            &["apps", "nft", "app-remove"],
            &["apps", "nft", "app-remove", "*"],
            // install-engine: never a path or a version.
            &["apps", "install-engine", "/tmp/k2-app-engine"],
            &["apps", "install-engine", "0.46.1"],
            // logs: an App id, a deployment id, a bounded count.
            &["apps", "logs", "jobs", "d-0123456789ab"],
            &["apps", "logs", "jobs", "d-0123456789ab", "0"],
            &["apps", "logs", "jobs", "d-0123456789ab", "5001"],
            &["apps", "logs", "jobs", "d-0123456789AB", "10"],
            &["apps", "logs", "jobs", "_UID=0", "10"],
            &["apps", "logs", "jobs", "k2-daemon.service", "10"],
            &["apps", "logs", "../x", "d-0123456789ab", "10"],
            &["apps", "logs", "jobs", "d-0123456789ab", "10", "--all"],
        ];
        for r in rejects {
            assert!(Verb::parse(r).is_err(), "expected refusal: {r:?}");
        }
        let long_id = format!("a{}", "b".repeat(32));
        assert!(Verb::parse(&["apps", "process", "start", &long_id]).is_err());
    }

    #[test]
    fn accepted_ids() {
        for db in ["postgres", "ws_abc_123", "myapp_test", &"a".repeat(63)] {
            assert!(Verb::parse(&["pg", "psql", "-d", db]).is_ok(), "{db}");
        }
        for unit in [
            "postgresql",
            "postgresql.service",
            "postgresql@1-main",
            "postgresql@16-main",
        ] {
            assert!(
                Verb::parse(&["pg", "systemctl", "restart", unit]).is_ok(),
                "{unit}"
            );
        }
        let v = Verb::parse(&["pg", "psql", "-tA", "-v", "ON_ERROR_STOP=1", "-d", "ws_x"]).unwrap();
        assert_eq!(
            v.argv(),
            vec!["pg", "psql", "-d", "ws_x", "-v", "ON_ERROR_STOP=1", "-tA"]
        );
    }

    /// `creds` (protocol 10): names by their own rule, never a path, a
    /// flag or an extra token; units up to 128 bytes, cred names up to 64.
    #[test]
    fn creds_argv_rules() {
        let long_unit = format!("{}.service", "a".repeat(120));
        for ok in [
            vec!["creds", "status"],
            vec!["creds", "put", "ingest_key"],
            vec!["creds", "put", "k2c.env"],
            vec!["creds", "bind", "k2-control-plane.service", "k2c.env"],
            vec!["creds", "bind", long_unit.as_str(), "x"],
            vec!["creds", "unbind", "foo-bar.service", "x"],
            vec!["creds", "restart", "k2-watch.service"],
            vec!["creds", "remove", "x"],
        ] {
            let v = Verb::parse(&ok).unwrap_or_else(|e| panic!("{ok:?}: {e}"));
            assert_eq!(v.namespace(), "creds");
            assert_eq!(v.argv(), ok.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        }
        let too_long_unit = format!("{}.service", "a".repeat(121));
        let long_cred = "a".repeat(65);
        for bad in [
            vec!["creds"],
            vec!["creds", "put"],
            vec!["creds", "put", "/etc/shadow"],
            vec!["creds", "put", "../x"],
            vec!["creds", "put", ".."],
            vec!["creds", "put", ".hidden"],
            vec!["creds", "put", "-x"],
            vec!["creds", "put", "a", "b"],
            vec!["creds", "put", long_cred.as_str()],
            vec!["creds", "put", "a@b"],
            vec!["creds", "bind", "k2-watch", "x"],
            vec!["creds", "bind", "k2-watch.socket", "x"],
            vec!["creds", "bind", "-x.service", "x"],
            vec!["creds", "bind", ".service", "x"],
            vec!["creds", "bind", too_long_unit.as_str(), "x"],
            vec!["creds", "bind", "k2-watch.service"],
            vec!["creds", "bind", "k2-watch.service", "x", "extra"],
            vec!["creds", "bind", "k2-watch.service", "ExecStart=/bin/sh"],
            vec!["creds", "restart", "k2-watch.service", "--now"],
            vec!["creds", "restart", "a b.service"],
            vec!["creds", "status", "--all"],
            vec!["creds", "bind", "foo@.service", "x"],
            vec!["creds", "bind", "foo@bar.service", "x"],
            vec!["creds", "bind", "k2-.service", "x"],
            vec!["creds", "put", "tmpfiles.extra"],
            vec!["creds", "put", "ssh.authorized_keys.root"],
            vec!["creds", "Put", "x"],
            vec!["creds", "put\n", "x"],
        ] {
            assert_eq!(Verb::parse(&bad), Err(REFUSED), "{bad:?}");
        }
        // The 128-byte allowance is for `creds` only.
        let long = "a".repeat(65);
        assert_eq!(Verb::parse(&["mail", "mkdir", long.as_str()]), Err(REFUSED));
        assert_eq!(Verb::parse(&["creds", "put", "v"]).unwrap().stdin_cap(), Some(crate::creds::CAP_CRED));
        assert_eq!(Verb::parse(&["creds", "bind", "a.service", "v"]).unwrap().stdin_cap(), None);
        assert!(!Verb::parse(&["creds", "status"]).unwrap().takes_lock());
        assert!(Verb::parse(&["creds", "put", "v"]).unwrap().takes_lock());
    }

    #[test]
    fn self_update_cap_follows_the_installed_helper() {
        assert_eq!(CAP_SELF_UPDATE, 32 * 1024 * 1024);
        assert_eq!(CAP_SELF_UPDATE_LEGACY, 8 * 1024 * 1024);
        // Every fielded helper up to 0.46.17 has the 8 MiB cap.
        for v in ["0.46.17", "0.46.16", "0.45.0", "0.40.124"] {
            assert_eq!(self_update_cap_of(Some(v)), CAP_SELF_UPDATE_LEGACY, "{v}");
        }
        for v in ["0.46.18", "0.46.19", "0.47.0", "1.0.0"] {
            assert_eq!(self_update_cap_of(Some(v)), CAP_SELF_UPDATE, "{v}");
        }
        // Can't tell: old.
        for v in [None, Some(""), Some("dev"), Some("0.47"), Some("0.47.0-rc1")] {
            assert_eq!(self_update_cap_of(v), CAP_SELF_UPDATE_LEGACY, "{v:?}");
        }
    }

    /// The release gate's numbers are these constants (it can't read Rust).
    #[test]
    fn release_size_gate_matches_the_legacy_cap() {
        let gate = include_str!("../../../scripts/lib/root-helper-size.sh");
        assert!(
            gate.contains(&format!("\nK2_ROOT_HELPER_FIELDED_CAP={CAP_SELF_UPDATE_LEGACY}\n")),
            "scripts/lib/root-helper-size.sh: K2_ROOT_HELPER_FIELDED_CAP must be {CAP_SELF_UPDATE_LEGACY}"
        );
        assert!(
            gate.contains(&format!("\nK2_ROOT_HELPER_SIG_ROOM={SELF_UPDATE_SIG_ROOM}\n")),
            "scripts/lib/root-helper-size.sh: K2_ROOT_HELPER_SIG_ROOM must be {SELF_UPDATE_SIG_ROOM}"
        );
    }

    #[test]
    fn stdin_caps_and_locks() {
        for v in catalog() {
            let cap = v.stdin_cap();
            match v {
                Verb::HelperSelfUpdate => assert_eq!(cap, Some(CAP_SELF_UPDATE)),
                Verb::MailRenderUnit => assert_eq!(cap, Some(CAP_TEMPLATE)),
                Verb::MailInstallBin => assert_eq!(cap, Some(CAP_INSTALL_BIN)),
                Verb::PgPsql { .. } => assert_eq!(cap, Some(CAP_SQL)),
                Verb::PgCopyRoles { .. } => assert_eq!(cap, Some(CAP_ROLES)),
                Verb::PgMoveRestore { .. } => assert_eq!(cap, Some(CAP_MOVE_LOGIN)),
                Verb::AppsInstallEngine => assert_eq!(cap, Some(CAP_ENGINE)),
                Verb::Sew(SewVerb::Stage | SewVerb::StageMedia) => assert_eq!(cap, Some(CAP_INSTALL_BIN)),
                Verb::Sew(SewVerb::StageRecording) => {
                    assert_eq!(cap, Some(crate::sew_recording::MAX_ASR_MODEL.max(CAP_INSTALL_BIN)), "a tarball or the model")
                }
                Verb::Sew(
                    SewVerb::RecordingInstall
                    | SewVerb::Install
                    | SewVerb::InstallReconfigure
                    | SewVerb::Config
                    | SewVerb::MirrorDir
                    | SewVerb::MediaInstall
                    | SewVerb::MediaReconfigure { .. }
                    | SewVerb::MediaTurnCert,
                ) => {
                    assert_eq!(cap, Some(CAP_SEW_JSON))
                }
                Verb::Sew(SewVerb::RotateMaster) => assert_eq!(cap, Some(CAP_SEW_KEY)),
                Verb::AppsPodmanInstall => assert_eq!(cap, Some(crate::podman::CAP_BUNDLE)),
                Verb::CredsPut(_) => assert_eq!(cap, Some(crate::creds::CAP_CRED)),
                Verb::PgDual { op: crate::pg_dual::DualOp::SetupSource | crate::pg_dual::DualOp::Subscribe, .. } => {
                    assert_eq!(cap, Some(crate::pg_dual::CAP_DUAL_SECRET))
                }
                Verb::PgForceRls { .. } => assert_eq!(cap, Some(crate::pg_dual::CAP_FORCE_OIDS)),
                Verb::AgentBadge(crate::agent_badge::BadgeVerb::Allow { .. }) => assert_eq!(cap, Some(crate::agent_badge::ALLOW_STDIN_CAP)),
                Verb::Exec(crate::rootexec::ExecVerb::Run) => assert_eq!(cap, Some(crate::rootexec::STDIN_CAP)),
                Verb::Login(crate::login::LoginVerb::SetPassword) => assert_eq!(cap, Some(crate::login::PASSWORD_STDIN_CAP)),
                _ => assert_eq!(cap, None, "{v:?} reads no stdin"),
            }
            if v.class() == Class::Daemon
                && !matches!(
                    v,
                    Verb::PgPsql { .. }
                        | Verb::KeepKekGet
                        | Verb::AppsLogs { .. }
                        | Verb::PgMoveDump { .. }
                        | Verb::PgMoveRestore { .. }
                        // Point-in-time restore (protocol 19): long runs that
                        // take the `pgrestore` lock themselves and the pg lock
                        // only around their root writes.
                        | Verb::PgBaseBackup { .. }
                        | Verb::PgBackups { .. }
                        | Verb::PgRestoreTo { .. }
                        | Verb::PgDropDrill { .. }
                        // Daemon-class only to keep targets from agents; read-only.
                        | Verb::CredsStatus
                        // Daemon-class so no other caller can loop it (A-L3);
                        // read-only, and the drain polls it mid cut-over.
                        | Verb::PgDual { op: crate::pg_dual::DualOp::Status, .. }
                        // Report only (its probe is refused or reported), and
                        // a running placement must not make it "busy".
                        | Verb::AgentScope(crate::agent_scope::ScopeVerb::Layout)
                        // Report only (protocol 20): it reads the table and
                        // the cgroups' inodes, and must not wait on an apply.
                        | Verb::AgentNft(crate::agent_nft::NftVerb::Status)
                        // Report only (protocol 23): the state and counters.
                        | Verb::AgentBadge(crate::agent_badge::BadgeVerb::Status)
                        // The report card's firewall read (protocol 21): read-only,
                        // bounded, never the global lock (build pack §4.12).
                        | Verb::ComplianceNftInputPolicy
                        // Protocol 25: a root command runs as long as its
                        // timeout and must not hold every other root step;
                        // the nonce file takes its own short lock.
                        | Verb::Exec(_)
                        // Report only.
                        | Verb::Login(crate::login::LoginVerb::Status)
                )
            {
                assert!(v.takes_lock(), "{v:?}");
            }
        }
        assert!(!Verb::HelperVersion.needs_root());
        assert!(catalog().iter().filter(|v| !v.needs_root()).count() == 1);
    }

    /// The several-majors verbs (protocol 9): classes, locks and stdin
    /// written out by hand. A verb moving class must change this on purpose.
    #[test]
    fn pgmajor_class_table() {
        let open: &[&[&str]] = &[&["pg", "clusters"], &["pg", "add-major", "17", "--dry-run"]];
        let daemon: &[&[&str]] = &[
            &["pg", "install-slice"],
            &["pg", "start-conf", "17", "auto"],
            &["pg", "add-major", "17"],
            &["pg", "add-major", "18"],
            &["pg", "ensure-cluster", "17", "5433"],
            &["pg", "ensure-cluster", "16", "5432"],
            &["pg", "ensure-cluster", "17"],
            &["pg", "start-conf", "16", "manual"],
            &["pg", "copy-roles", "16", "17"],
            // Reads verifiers server-side to compare: the daemon's call too.
            &["pg", "copy-roles", "16", "17", "--dry-run"],
            &["pg", "move-dump", "16", "17", "ws_jobs", "20261020T101500Z"],
            &["pg", "move-dump", "17", "17", "ws_jobs", "20261020T101500Z"],
            &["pg", "move-restore", "17", "ws_jobs", "20261020T101500Z"],
            &["pg", "move-file-remove", "ws_jobs", "20261020T101500Z"],
            &["pg", "allow-conn", "16", "ws_jobs", "off"],
            &["pg", "allow-conn", "16", "ws_jobs", "quiesce"],
            &["pg", "allow-conn", "16", "ws_jobs", "on"],
            &["pg", "drop-db", "16", "ws_jobs"],
            &["pg", "psql", "--cluster", "17", "-d", "ws_jobs", "-v", "ON_ERROR_STOP=1", "-tA"],
        ];
        for a in open {
            let v = Verb::parse(a).unwrap_or_else(|e| panic!("{a:?}: {e}"));
            assert_eq!(v.class(), Class::Open, "{a:?}");
            assert_eq!(v.namespace(), "pg");
        }
        for a in daemon {
            let v = Verb::parse(a).unwrap_or_else(|e| panic!("{a:?}: {e}"));
            assert_eq!(v.class(), Class::Daemon, "{a:?}");
        }
        let lockless = [
            &["pg", "clusters"][..],
            &["pg", "add-major", "17", "--dry-run"],
            &["pg", "move-dump", "16", "17", "ws_jobs", "20261020T101500Z"],
            &["pg", "move-restore", "17", "ws_jobs", "20261020T101500Z"],
            &["pg", "psql", "--cluster", "17", "-d", "ws_jobs"],
        ];
        for a in lockless {
            assert!(!Verb::parse(a).unwrap().takes_lock(), "{a:?}");
        }
        for a in [
            &["pg", "add-major", "17"][..],
            &["pg", "ensure-cluster", "17", "5433"],
            &["pg", "copy-roles", "16", "17"],
            &["pg", "allow-conn", "16", "ws_jobs", "off"],
            &["pg", "drop-db", "16", "ws_jobs"],
            &["pg", "install-slice"],
        ] {
            assert!(Verb::parse(a).unwrap().takes_lock(), "{a:?}");
        }
        assert_eq!(Verb::parse(&["pg", "copy-roles", "16", "17"]).unwrap().stdin_cap(), Some(CAP_ROLES));
        let v = Verb::parse(&["pg", "move-dump", "16", "17", "ws_jobs", "20261020T101500Z"]).unwrap();
        assert_eq!(v.audit_name(), "pg move-dump 16 17", "the db goes in its own audit field");
        let v = Verb::parse(&["pg", "psql", "--cluster", "17", "-d", "ws_jobs"]).unwrap();
        assert_eq!(v.audit_name(), "pg psql --cluster 17");
        assert_eq!(v.argv(), vec!["pg", "psql", "--cluster", "17", "-d", "ws_jobs"]);
    }

    /// The live dual-run verbs (protocol 10, `pgdual`): classes, locks,
    /// stdin and audit names written out by hand.
    #[test]
    fn pgdual_class_table() {
        let open: &[&[&str]] = &[
            &["pg", "logical-conf", "16", "--dry-run"],
        ];
        let daemon: &[&[&str]] = &[
            &["pg", "dual", "status", "16", "17", "ws_jobs", "0123456789ab"],
            &["pg", "logical-conf", "16", "--wal-keep", "2048"],
            &["pg", "logical-conf", "16", "--wal-keep", "8192", "--if-logical"],
            &["pg", "move-dump", "16", "17", "ws_jobs", "20261020T101500Z", "--schema-only"],
            &["pg", "move-restore", "17", "ws_jobs", "20261020T101500Z", "--keep-force-off"],
            &["pg", "force-rls", "17", "ws_jobs", "on"],
            &["pg", "allow-conn", "16", "ws_jobs", "quiesce-repl"],
            &["pg", "dual", "setup-source", "16", "17", "ws_jobs", "0123456789ab"],
            &["pg", "dual", "subscribe", "16", "17", "ws_jobs", "0123456789ab"],
            &["pg", "dual", "detach", "16", "17", "ws_jobs", "0123456789ab"],
            &["pg", "dual", "teardown", "16", "17", "ws_jobs", "0123456789ab"],
        ];
        for a in open {
            let v = Verb::parse(a).unwrap_or_else(|e| panic!("{a:?}: {e}"));
            assert_eq!(v.class(), Class::Open, "{a:?}");
            assert!(!v.takes_lock(), "{a:?}: reads never lock");
            assert_eq!(v.stdin_cap(), None);
            assert_eq!(v.argv(), a.iter().map(|x| x.to_string()).collect::<Vec<_>>(), "round trip");
        }
        for a in daemon {
            let v = Verb::parse(a).unwrap_or_else(|e| panic!("{a:?}: {e}"));
            assert_eq!(v.class(), Class::Daemon, "{a:?}");
            assert_eq!(v.argv(), a.iter().map(|x| x.to_string()).collect::<Vec<_>>(), "round trip");
            assert_eq!(v.namespace(), "pg");
        }
        let st = Verb::parse(&["pg", "dual", "status", "16", "17", "ws_jobs", "0123456789ab"]).unwrap();
        assert!(!st.takes_lock() && st.stdin_cap().is_none(), "the drain polls it during the cut-over");
        for a in [&["pg", "dual", "setup-source", "16", "17", "ws_jobs", "0123456789ab"][..], &["pg", "dual", "subscribe", "16", "17", "ws_jobs", "0123456789ab"]] {
            assert_eq!(Verb::parse(a).unwrap().stdin_cap(), Some(crate::pg_dual::CAP_DUAL_SECRET), "{a:?}");
        }
        for a in [&["pg", "dual", "detach", "16", "17", "ws_jobs", "0123456789ab"][..], &["pg", "dual", "teardown", "16", "17", "ws_jobs", "0123456789ab"]] {
            assert_eq!(Verb::parse(a).unwrap().stdin_cap(), None, "{a:?}");
            assert!(Verb::parse(a).unwrap().takes_lock());
        }
        let v = Verb::parse(&["pg", "dual", "setup-source", "16", "17", "ws_jobs", "0123456789ab"]).unwrap();
        assert_eq!(v.audit_name(), "pg dual setup-source 16 17", "the db and id go in their own fields");
        let v = Verb::parse(&["pg", "move-dump", "16", "17", "ws_jobs", "20261020T101500Z", "--schema-only"]).unwrap();
        assert_eq!(v.audit_name(), "pg move-dump 16 17 --schema-only");
        assert!(Verb::parse(&["pg", "logical-conf", "16", "--wal-keep", "2048"]).unwrap().takes_lock());
    }

    #[test]
    fn pgdual_attack_table_is_refused() {
        let rejects: &[&[&str]] = &[
            &["pg", "logical-conf", "16"],
            &["pg", "logical-conf", "16", "--wal-keep"],
            &["pg", "logical-conf", "16", "--wal-keep", "63"],
            &["pg", "logical-conf", "16", "--wal-keep", "8193"],
            &["pg", "logical-conf", "16", "--wal-keep", "02048"],
            &["pg", "logical-conf", "16", "--wal-keep", "2G"],
            &["pg", "logical-conf", "16", "--wal-keep", "2048", "--force"],
            &["pg", "logical-conf", "16", "--if-logical"],
            &["pg", "logical-conf", "16", "--dry-run", "--wal-keep", "64"],
            &["pg", "logical-conf", "15", "--dry-run"],
            &["pg", "logical-conf", "16", "wal_level=logical"],
            &["pg", "move-dump", "16", "17", "ws_jobs", "20261020T101500Z", "--data-only"],
            &["pg", "move-dump", "16", "17", "ws_jobs", "20261020T101500Z", "--schema-only", "--schema-only"],
            &["pg", "move-restore", "17", "ws_jobs", "20261020T101500Z", "--keep-force-off", "x"],
            &["pg", "move-restore", "17", "ws_jobs", "20261020T101500Z", "--keep-force"],
            &["pg", "force-rls", "17", "ws_jobs"],
            &["pg", "force-rls", "17", "ws_jobs", "off"],
            &["pg", "force-rls", "17", "postgres", "on"],
            &["pg", "force-rls", "17", "ws_jobs", "on", "16500"],
            &["pg", "allow-conn", "16", "ws_jobs", "quiesce_repl"],
            &["pg", "dual", "setup-source", "16", "17", "ws_jobs"],
            &["pg", "dual", "setup-source", "17", "16", "ws_jobs", "0123456789ab"],
            &["pg", "dual", "setup-source", "17", "17", "ws_jobs", "0123456789ab"],
            &["pg", "dual", "setup-source", "16", "17", "postgres", "0123456789ab"],
            &["pg", "dual", "setup-source", "16", "17", "template1", "0123456789ab"],
            &["pg", "dual", "setup-source", "16", "17", "ws_jobs", "0123456789AB"],
            &["pg", "dual", "setup-source", "16", "17", "ws_jobs", "0123456789a"],
            &["pg", "dual", "setup-source", "16", "17", "ws_jobs", "../../etc"],
            &["pg", "dual", "setup-source", "16", "17", "ws_jobs", "0123456789ab", "x"],
            &["pg", "dual", "refresh", "16", "17", "ws_jobs", "0123456789ab"],
            &["pg", "dual", "drop", "16", "17", "ws_jobs", "0123456789ab"],
            &["pg", "dual", "sql", "16", "17", "ws_jobs", "0123456789ab"],
            &["pg", "dual", "status", "16", "15", "ws_jobs", "0123456789ab"],
            &["pg", "dual", "status", "16", "17", "ws;jobs", "0123456789ab"],
        ];
        for r in rejects {
            assert!(Verb::parse(r).is_err(), "expected refusal: {r:?}");
        }
    }

    /// Majors outside the table, ports outside the band, paths, SQL,
    /// packages, users and flags never parse.
    #[test]
    fn pgmajor_attack_table_is_refused() {
        let rejects: &[&[&str]] = &[
            &["pg", "clusters", "--json"],
            &["pg", "clusters", "16"],
            &["pg", "add-major"],
            &["pg", "add-major", "15"],
            &["pg", "add-major", "19"],
            &["pg", "add-major", "017"],
            &["pg", "add-major", "17.1"],
            &["pg", "add-major", "latest"],
            &["pg", "add-major", "postgresql-17"],
            &["pg", "add-major", "17", "postgresql-17-pgvector"],
            &["pg", "add-major", "17", "--dry-run", "x"],
            &["pg", "add-major", "17", "-y"],
            &["pg", "add-major", "17", "noble"],
            &["pg", "add-major", "17", "http://evil/apt"],
            &["pg", "add-major", "17;id"],
            &["pg", "ensure-cluster"],
            &["pg", "ensure-cluster", "17", "5431"],
            &["pg", "ensure-cluster", "17", "5450"],
            &["pg", "ensure-cluster", "17", "22"],
            &["pg", "ensure-cluster", "17", "05433"],
            &["pg", "ensure-cluster", "17", "5433", "main"],
            &["pg", "ensure-cluster", "17", "5433-5440"],
            &["pg", "ensure-cluster", "17/main", "5433"],
            &["pg", "ensure-cluster", "17", "5433", "--datadir=/tmp"],
            &["pg", "start-conf", "17"],
            &["pg", "start-conf", "17", "disabled"],
            &["pg", "start-conf", "17", "auto", "now"],
            &["pg", "install-slice", "MemoryMax=100%"],
            &["pg", "copy-roles", "16"],
            &["pg", "copy-roles", "16", "16"],
            &["pg", "copy-roles", "16", "17", "ws_x_agent"],
            &["pg", "copy-roles", "16", "17", "--dry-run", "x"],
            &["pg", "copy-roles", "16", "17", "dry-run"],
            &["pg", "copy-roles", "16", "15"],
            &["pg", "move-dump", "16", "17", "ws_jobs"],
            &["pg", "move-dump", "17", "16", "ws_jobs", "20261020T101500Z"],
            &["pg", "move-dump", "16", "17", "template1", "20261020T101500Z"],
            &["pg", "move-dump", "16", "17", "ws_jobs", "/tmp/x.dump"],
            &["pg", "move-dump", "16", "17", "ws_jobs", "20261020T101500Z", "-Fp"],
            &["pg", "move-dump", "16", "17", "ws_jobs", "2026-10-20"],
            &["pg", "move-dump", "16", "17", "Ws_Jobs", "20261020T101500Z"],
            &["pg", "move-restore", "17", "ws_jobs", "20261020T101500Z", "--clean"],
            &["pg", "move-restore", "17", "ws_jobs", "../../etc/passwd"],
            &["pg", "move-restore", "17", "postgres;", "20261020T101500Z"],
            &["pg", "move-file-remove", "ws_jobs", "*"],
            &["pg", "move-file-remove", "ws_jobs"],
            &["pg", "allow-conn", "16", "ws_jobs"],
            &["pg", "allow-conn", "16", "ws_jobs", "true"],
            &["pg", "allow-conn", "16", "ws_jobs", "off", "terminate"],
            &["pg", "allow-conn", "16", "template0", "on"],
            &["pg", "drop-db", "16"],
            &["pg", "drop-db", "16", "template1"],
            &["pg", "drop-db", "16", "ws_jobs", "--force"],
            &["pg", "drop-db", "16", "a b"],
            &["pg", "drop-cluster", "16", "main"],
            &["pg", "remove-major", "16"],
            &["pg", "upgradecluster", "16", "main"],
            // psql --cluster: first, a table major, once.
            &["pg", "psql", "--cluster", "-d", "ws_jobs"],
            &["pg", "psql", "--cluster", "15", "-d", "ws_jobs"],
            &["pg", "psql", "--cluster", "17/main", "-d", "ws_jobs"],
            &["pg", "psql", "-d", "ws_jobs", "--cluster", "17"],
            &["pg", "psql", "--cluster", "17", "--cluster", "16", "-d", "ws_jobs"],
            &["pg", "psql", "--cluster", "17", "-d", "ws_jobs", "-p", "5433"],
            &["pg", "psql", "--cluster", "17", "-d", "ws_jobs", "-h", "/tmp"],
            // 9 tokens only for `--cluster` with every flag; never 10.
            &["pg", "psql", "--cluster", "17", "-d", "ws_jobs", "-v", "ON_ERROR_STOP=1", "-tA", "-t"],
            &["pg", "psql", "-d", "ws_jobs", "-v", "ON_ERROR_STOP=1", "-t", "-A", "-d"],
        ];
        for r in rejects {
            assert!(Verb::parse(r).is_err(), "expected refusal: {r:?}");
        }
    }

    /// `engine sew` (protocol 7): classes written out by hand. A verb
    /// moving class must change this test on purpose.
    #[test]
    fn sew_class_table() {
        let open: &[&[&str]] = &[
            &["engine", "sew", "status"],
            &["engine", "sew", "stage"],
            &["engine", "sew", "stage-media"],
            &["engine", "sew", "unstage"],
            &["engine", "sew", "install-bin"],
            &["engine", "sew", "doctor"],
            &["engine", "sew", "systemctl", "enable"],
            &["engine", "sew", "systemctl", "start-db"],
            &["engine", "sew", "systemctl", "start"],
            &["engine", "sew", "systemctl", "restart"],
            &["engine", "sew", "systemctl", "reset-failed"],
            &["engine", "sew", "media", "status"],
            &["engine", "sew", "box-backup"],
            // protocol 15: staging is pin-gated like stage-media; the reads are reads.
            &["engine", "sew", "recording", "stage"],
            &["engine", "sew", "recording", "status"],
            &["engine", "sew", "recording", "plan"],
        ];
        let daemon: &[&[&str]] = &[
            &["engine", "sew", "install"],
            &["engine", "sew", "config"],
            &["engine", "sew", "systemctl", "migrate"],
            &["engine", "sew", "systemctl", "stop"],
            &["engine", "sew", "systemctl", "disable-now"],
            &["engine", "sew", "upgrade"],
            &["engine", "sew", "upgrade", "accept-binary", "7ed8031efba4497131f09609b33a386401e910f992672499bd0d410c63952385"],
            &["engine", "sew", "rollback"],
            &["engine", "sew", "rollback", "accept-data-loss", "20261028T230805Z"],
            &["engine", "sew", "uninstall"],
            &["engine", "sew", "purge", "48831765147549701"],
            &["engine", "sew", "purge", "none", "keep-backups"],
            &["engine", "sew", "rotate-master"],
            &["engine", "sew", "drop-prev"],
            &["engine", "sew", "restore", "20260927T031512Z"],
            &["engine", "sew", "token"],
            &["engine", "sew", "mirror-dir"],
            &["engine", "sew", "install", "reconfigure"],
            &["engine", "sew", "media", "install"],
            &["engine", "sew", "media", "uninstall"],
            &["engine", "sew", "media", "upgrade"],
            &["engine", "sew", "media", "rollback"],
            &["engine", "sew", "media", "reconfigure"],
            &["engine", "sew", "media", "reconfigure", "restart-now"],
            &["engine", "sew", "media", "turn-cert"],
            &["engine", "sew", "media", "enable"],
            &["engine", "sew", "media", "disable"],
            &["engine", "sew", "media", "probe-record", "ok", "fail", "ok"],
            &["engine", "sew", "recording", "install"],
            &["engine", "sew", "recording", "upgrade"],
            &["engine", "sew", "recording", "set-model"],
            &["engine", "sew", "recording", "uninstall"],
        ];
        for a in open {
            let v = Verb::parse(a).unwrap_or_else(|e| panic!("{a:?}: {e}"));
            assert_eq!(v.class(), Class::Open, "{a:?}");
            assert_eq!(v.namespace(), "sew");
        }
        for a in daemon {
            let v = Verb::parse(a).unwrap_or_else(|e| panic!("{a:?}: {e}"));
            assert_eq!(v.class(), Class::Daemon, "{a:?}");
            assert!(v.takes_lock(), "{a:?}");
        }
        assert_eq!(open.len() + daemon.len(), SewVerb::catalog().len(), "every sew verb is in one table");
        for read in [
            &["engine", "sew", "status"][..],
            &["engine", "sew", "doctor"],
            &["engine", "sew", "media", "status"],
            &["engine", "sew", "box-backup"],
            &["engine", "sew", "recording", "status"],
            &["engine", "sew", "recording", "plan"],
        ] {
            assert!(!Verb::parse(read).unwrap().takes_lock(), "{read:?}");
        }
        assert!(Verb::parse(&["engine", "sew", "recording", "stage"]).unwrap().takes_lock());
        assert!(Verb::parse(&["engine", "sew", "stage"]).unwrap().takes_lock());
    }

    /// URLs, hosts, paths, keys, units, users and Sew flags never parse as
    /// `engine sew` argv: they come on stdin or not at all.
    #[test]
    fn sew_attack_table_is_refused() {
        let rejects: &[&[&str]] = &[
            &["engine"],
            &["engine", "sew"],
            &["engine", "stalwart", "status"],
            &["engine", "sew", "status", "--json"],
            &["engine", "sew", "install", "http://127.0.0.1:1/v1/chat/jwks"],
            &["engine", "sew", "install", "--provider", "standalone"],
            &["engine", "sew", "install", "--cred-mode", "plain"],
            &["engine", "sew", "stage", "/tmp/sew.tar.gz"],
            &["engine", "sew", "install-bin", "/tmp/sew"],
            &["engine", "sew", "config", "server.public_url"],
            &["engine", "sew", "config-set", "keys.mirror.path", "/mnt/x"],
            // box-backup reads two fixed files: never a caller path.
            &["engine", "sew", "box-backup", "/etc/k2-backup/env"],
            &["engine", "sew", "box-backup", "env"],
            &["engine", "sew", "box-backup", "--paths", "/etc/shadow"],
            // protocol 15: enum names only; the model and paths never ride argv.
            &["engine", "sew", "recording"],
            &["engine", "sew", "recording", "stage", "/tmp/sew-recorder.tar.gz"],
            &["engine", "sew", "recording", "install", "base-q8_0"],
            &["engine", "sew", "recording", "install", "--model", "auto"],
            &["engine", "sew", "recording", "install", "--i-am-k2"],
            &["engine", "sew", "recording", "enable"],
            &["engine", "sew", "recording", "disable"],
            // A real verb since protocol 20: still no name, path or flag after it.
            &["engine", "sew", "recording", "set-model", "base-q8_0"],
            &["engine", "sew", "recording", "set-model", "--model-file", "/tmp/m.gguf"],
            &["engine", "sew", "recording", "uninstall", "-y"],
            &["engine", "sew", "recording", "status", "--json"],
            &["engine", "sew", "systemctl", "start", "k2-daemon.service"],
            &["engine", "sew", "systemctl", "restart", "sew-db.service"],
            &["engine", "sew", "systemctl", "daemon-reexec"],
            &["engine", "sew", "systemctl", "edit"],
            &["engine", "sew", "systemctl", "start", "postgresql@16-main"],
            &["engine", "sew", "systemctl"],
            &["engine", "sew", "upgrade", "--accept-data-loss-since=x"],
            // item 12: the accept form takes exactly 64 lowercase hex, once.
            &["engine", "sew", "upgrade", "accept-binary"],
            &["engine", "sew", "upgrade", "accept-binary", "7ED8031EFBA4497131F09609B33A386401E910F992672499BD0D410C63952385"],
            &["engine", "sew", "upgrade", "accept-binary", "7ed8031efba4497131f09609b33a386401e910f992672499bd0d410c6395238"],
            &["engine", "sew", "upgrade", "accept-binary", "7ed8031efba4497131f09609b33a386401e910f992672499bd0d410c63952385a"],
            &["engine", "sew", "upgrade", "accept-binary", "zed8031efba4497131f09609b33a386401e910f992672499bd0d410c63952385"],
            &["engine", "sew", "upgrade", "--accept-binary", "7ed8031efba4497131f09609b33a386401e910f992672499bd0d410c63952385"],
            &["engine", "sew", "upgrade", "accept-binary", "7ed8031efba4497131f09609b33a386401e910f992672499bd0d410c63952385", "x"],
            &["engine", "sew", "upgrade", "accept-binary", "/usr/local/bin/sew"],
            &["engine", "sew", "rollback", "accept-binary", "7ed8031efba4497131f09609b33a386401e910f992672499bd0d410c63952385"],
            &["engine", "sew", "rollback", "--accept-data-loss-since=20260927T031512Z"],
            &["engine", "sew", "rollback", "accept-data-loss"],
            &["engine", "sew", "rollback", "accept-data-loss", "../etc"],
            &["engine", "sew", "rollback", "accept-data-loss", "x20261028T230805Z"],
            &["engine", "sew", "rollback", "accept-data-loss", "20261028T230805Z", "now"],
            &["engine", "sew", "uninstall", "--purge"],
            &["engine", "sew", "purge"],
            &["engine", "sew", "purge", "0"],
            &["engine", "sew", "purge", "01"],
            &["engine", "sew", "purge", "abc"],
            &["engine", "sew", "purge", "1", "keep"],
            &["engine", "sew", "purge", "1", "keep-backups", "x"],
            &["engine", "sew", "purge", "1;id"],
            &["engine", "sew", "purge", "--yes-delete-all-data=1"],
            &["engine", "sew", "restore"],
            &["engine", "sew", "restore", "/var/lib/sew/backups/x"],
            &["engine", "sew", "restore", ".."],
            &["engine", "sew", "restore", "x.tar"],
            &["engine", "sew", "restore", "20260927T031512Z", "--replace"],
            &["engine", "sew", "restore", "20260927T031512Z", "--no-safety-backup"],
            &["engine", "sew", "rotate-master", "--new-from", "-"],
            &["engine", "sew", "token", "k2"],
            &["engine", "sew", "media", "install", "wss://x.y"],
            &["engine", "sew", "media", "install", "--turn-cert", "/etc/shadow"],
            &["engine", "sew", "media"],
            // `media upgrade` takes no argv: the tarball is the staged pin,
            // the mode is fixed (`--now`).
            &["engine", "sew", "media", "upgrade", "--tarball", "/tmp/evil.tar.gz"],
            &["engine", "sew", "media", "upgrade", "--when-idle"],
            &["engine", "sew", "media", "upgrade", "--force"],
            &["engine", "sew", "media", "rollback", "0.1.2"],
            &["engine", "sew", "media", "rollback", "/var/lib/k2-root-helper/sew/kept/x.tar.gz"],
            &["engine", "sew", "upgrade", "--binary", "/tmp/evil"],
            &["engine", "sew", "media", "reconfigure", "wss://hearth.box.k2.dev"],
            &["engine", "sew", "media", "reconfigure", "--restart", "--now"],
            &["engine", "sew", "media", "reconfigure", "restart-now", "x"],
            &["engine", "sew", "media", "turn-cert", "/etc/shadow", "/etc/shadow"],
            &["engine", "sew", "media", "turn-cert", "--now"],
            &["engine", "sew", "media", "status", "--check"],
            &["engine", "sew", "media", "probe-record"],
            &["engine", "sew", "media", "probe-record", "ok", "ok"],
            &["engine", "sew", "media", "probe-record", "OK", "ok", "ok"],
            &["engine", "sew", "media", "probe-record", "ok", "ok", "ok", "--from"],
            &["engine", "sew", "mgmt-group", "add"],
            &["engine", "sew", "sysctl", "net.core.rmem_max=1"],
            &["engine", "sew", "status;id"],
            &["engine", "sew", "status id"],
            &["engine", "sew", ""],
        ];
        for r in rejects {
            assert!(Verb::parse(r).is_err(), "expected refusal: {r:?}");
        }
    }

    /// Named clusters (protocol 15): the canonical forms parse and are the
    /// daemon's; `<M>` alone stays `<M>/main`; nothing else gets through.
    #[test]
    fn named_cluster_verbs() {
        for a in [
            &["pg", "ensure-cluster", "17-feedback"][..],
            &["pg", "ensure-cluster", "17-feedback", "5434"],
            &["pg", "ensure-cluster", "17-feedback", "--wal-archive"],
            &["pg", "ensure-cluster", "17-feedback", "5434", "--wal-archive"],
            &["pg", "systemctl", "restart", "17-feedback"],
            &["pg", "systemctl", "start", "17-feedback"],
            &["pg", "systemctl", "stop", "17-feedback"],
            &["pg", "systemctl", "is-active", "17-feedback"],
            &["pg", "psql", "--cluster", "17-feedback", "-d", "feedback", "-v", "ON_ERROR_STOP=1", "-tA"],
        ] {
            let v = Verb::parse(a).unwrap_or_else(|e| panic!("{a:?}: {e}"));
            assert_eq!(v.class(), Class::Daemon, "{a:?}");
            assert_eq!(v.argv(), a.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "round trip");
        }
        // `<M>` alone is still `<M>/main`.
        assert!(matches!(Verb::parse(&["pg", "ensure-cluster", "17"]), Ok(Verb::PgEnsureCluster { .. })));
        assert!(matches!(
            Verb::parse(&["pg", "psql", "--cluster", "17", "-d", "x"]),
            Ok(Verb::PgPsql { name: None, cluster: Some(_), .. })
        ));
        assert!(Verb::parse(&["pg", "psql", "--cluster", "17-feedback", "-d", "x"]).unwrap().audit_name().ends_with("--cluster 17-feedback"));
        for r in [
            &["pg", "ensure-cluster", "17-main"][..],
            &["pg", "ensure-cluster", "17/feedback"],
            &["pg", "ensure-cluster", "17-k2-db"],
            &["pg", "ensure-cluster", "17-K2db"],
            &["pg", "ensure-cluster", "17-"],
            &["pg", "ensure-cluster", "-feedback"],
            &["pg", "ensure-cluster", "15-feedback"],
            &["pg", "ensure-cluster", "17-feedback", "5432"],
            &["pg", "ensure-cluster", "17-feedback", "5460"],
            &["pg", "ensure-cluster", "17-feedback", "05434"],
            &["pg", "ensure-cluster", "17-feedback", "--wal-archive", "5434"],
            &["pg", "ensure-cluster", "17-feedback", "5434", "--wal-archive", "x"],
            &["pg", "ensure-cluster", "17-feedback", "--archive-command", "rm"],
            &["pg", "ensure-cluster", "17-../main"],
            &["pg", "systemctl", "enable", "17-feedback"],
            &["pg", "systemctl", "disable", "17-feedback"],
            &["pg", "systemctl", "restart", "17-main"],
            &["pg", "systemctl", "restart", "17/feedback"],
            &["pg", "systemctl", "restart", "postgresql@17-k2db"],
            &["pg", "systemctl", "restart", "postgresql@17-feedback"],
            &["pg", "systemctl", "restart", "--now", "17-feedback"],
            &["pg", "psql", "--cluster", "17-main", "-d", "x"],
            &["pg", "psql", "--cluster", "17/feedback", "-d", "x"],
            &["pg", "psql", "--cluster", "17-Feedback", "-d", "x"],
            &["pg", "psql", "-d", "x", "--cluster", "17-feedback"],
        ] {
            assert!(Verb::parse(r).is_err(), "expected refusal: {r:?}");
        }
    }

    /// Point-in-time restore (protocol 19): named clusters only, a strict
    /// UTC time, a new name that isn't the source's, `--drill` last.
    #[test]
    fn restore_verbs() {
        for (a, class) in [
            (&["pg", "basebackup", "17-feedback"][..], Class::Daemon),
            (&["pg", "backups", "17-feedback"][..], Class::Daemon),
            (&["pg", "restore-to", "17-feedback", "fb_drill", "20261122T101500Z", "--drill"][..], Class::Daemon),
            (&["pg", "restore-to", "16-audit", "audit_old", "20260131T235959Z"][..], Class::Daemon),
            (&["pg", "drop-drill", "17-fb_drill"][..], Class::Daemon),
        ] {
            let v = Verb::parse(a).unwrap_or_else(|e| panic!("{a:?}: {e}"));
            assert_eq!(v.class(), class, "{a:?}");
            assert!(!v.takes_lock(), "{a:?}: long verbs take their own locks");
            assert_eq!(v.stdin_cap(), None, "{a:?}");
            assert_eq!(v.argv(), a.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "round trip");
        }
        for r in [
            &["pg", "basebackup", "17"][..],
            &["pg", "basebackup", "17-main"],
            &["pg", "basebackup", "17/feedback"],
            &["pg", "basebackup", "17-feedback", "--now"],
            &["pg", "backups"],
            &["pg", "restore-to", "17-feedback", "feedback", "20261122T101500Z"],
            &["pg", "restore-to", "17-feedback", "main", "20261122T101500Z"],
            &["pg", "restore-to", "17-feedback", "fb-x", "20261122T101500Z"],
            &["pg", "restore-to", "17-feedback", "fb_x", "2026-11-22T10:15:00Z"],
            &["pg", "restore-to", "17-feedback", "fb_x", "2026-11-22 10:15:00"],
            &["pg", "restore-to", "17-feedback", "fb_x", "2026-11-22T10:15:00+01:00"],
            &["pg", "restore-to", "17-feedback", "fb_x", "now"],
            &["pg", "restore-to", "17-feedback", "fb_x", "20261122T101500Z", "--in-place"],
            &["pg", "restore-to", "17-feedback", "fb_x", "20261122T101500Z", "--drill", "--drill"],
            &["pg", "restore-to", "17-feedback", "fb_x"],
            &["pg", "restore-to", "17", "fb_x", "20261122T101500Z"],
            &["pg", "drop-drill", "17"],
            &["pg", "drop-drill", "17-main"],
            &["pg", "drop-drill", "17-fb_drill", "--force"],
        ] {
            assert!(Verb::parse(r).is_err(), "expected refusal: {r:?}");
        }
    }

    /// `pg wal-archive` (protocol 18): a named cluster and on|off only, the
    /// daemon's; `<M>` alone (`<M>/main`) and anything else are refused.
    #[test]
    fn named_archive_verb() {
        for a in [&["pg", "wal-archive", "17-feedback", "on"][..], &["pg", "wal-archive", "16-audit", "off"]] {
            let v = Verb::parse(a).unwrap_or_else(|e| panic!("{a:?}: {e}"));
            assert_eq!(v.class(), Class::Daemon, "{a:?}");
            assert!(v.takes_lock(), "{a:?}");
            assert_eq!(v.stdin_cap(), None, "{a:?}");
            assert_eq!(v.argv(), a.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "round trip");
            assert_eq!(v.audit_name(), a.join(" "));
        }
        assert!(matches!(
            Verb::parse(&["pg", "wal-archive", "17-feedback", "off"]),
            Ok(Verb::PgNamedArchive { on: false, .. })
        ));
        for r in [
            &["pg", "wal-archive", "17-feedback"][..],
            &["pg", "wal-archive", "17-feedback", "yes"],
            &["pg", "wal-archive", "17-feedback", "ON"],
            &["pg", "wal-archive", "17-feedback", "1"],
            &["pg", "wal-archive", "17-feedback", ""],
            &["pg", "wal-archive", "17-feedback", "on", "off"],
            &["pg", "wal-archive", "17-feedback", "on", "--now"],
            &["pg", "wal-archive", "17", "on"],
            &["pg", "wal-archive", "17-main", "on"],
            &["pg", "wal-archive", "17/feedback", "on"],
            &["pg", "wal-archive", "17-Feedback", "on"],
            &["pg", "wal-archive", "15-feedback", "on"],
            &["pg", "wal-archive", "17-../main", "on"],
            &["pg", "wal-archive", "on", "17-feedback"],
            &["pg", "wal-archive"],
        ] {
            assert!(Verb::parse(r).is_err(), "expected refusal: {r:?}");
        }
    }
}
