//! `k2-root-proto` — the shared contract between the K2 daemon and
//! `/usr/local/libexec/k2-root-helper` (`prd-k2-root-helper-v1` §5.1).
//!
//! The helper is the only root door K2 has on a Linux box. Everything both
//! sides must agree on lives here, and nothing else does:
//!
//! - [`paths`]: every fixed path (helper, sudoers, config, state, keep
//!   store, Stalwart, Postgres, legacy helpers). Never redirected at
//!   runtime: there is no env var and no argv path.
//! - [`stalwart`]: the Stalwart pin + previous sha256 per arch.
//! - [`templates`]: the canned bytes the helper renders (Stalwart unit +
//!   hardening drop-in, Postgres RAM fence).
//! - [`verbs`]: the verb catalog — argv codec, `open`/`daemon` class,
//!   per-verb stdin caps, exit codes.
//! - [`version`]: `PROTOCOL`, the min-protocol constants, the build
//!   marker, semver compare, the `helper version` JSON shape.
//! - [`keys`]: the helper signing public keys (separate from the app
//!   updater key, RH7) plus the test key.
//! - [`sig`]: the trusted-comment format and the one signed-build check
//!   both sides run (the helper before installing, the daemon before
//!   spending a root call).
//! - [`apps`]: the App runtime's box prep (protocol 6): the `k2app` user,
//!   its subordinate ids, slice names, port ranges, and the canned unit,
//!   drop-in, sysctl and nftables bytes the helper renders.
//! - [`podman`]: K2's pinned Podman 5 bundle for boxes whose distro ships
//!   Podman < 5 (protocol 8): the sha256 table, the K2 prefix, which
//!   `podman`/`crun` k2app runs, and the k2app-only config bytes.
//! - [`caller`]: `daemon.toml` and the "is this the daemon's main
//!   process" match, shared by the helper and `k2-app-engine` (AR25).
//! - [`engine`]: `k2-app-engine`'s socket wire, paths, validators and its
//!   signed builds (root-helper key, like `k2-node`; S11).
//! - [`node_build`]: the same key and check for signed `k2-node` builds
//!   (prd-k2-node-admin-v1 §8.1: node updates are root-class code).
//! - [`cli`]: which `/usr/local/bin/k2` is the K2 CLI and its version
//!   (`helper cli-refresh`, protocol 9).
//! - [`sew`]: Sew on K2 (protocol 7): the Sew pin table, Sew's fixed paths
//!   and the stdin-JSON validators of the `engine sew` verbs.
//! - [`pg_major`]: Postgres majors side by side (0.46.3): the supported /
//!   preview / layout majors, EOL dates, the Debian layout of a major and
//!   K2's port band 5432–5449; and (protocol 9, `namespaces.pgmajor`)
//!   the helper's canned apt and cluster files and shared parsers.
//! - [`creds`]: systemd encrypted credentials for units K2 doesn't run
//!   (protocol 10, `namespaces.creds`, `k2 vault systemd-cred`): the cred
//!   and unit name rules, the exact deny list of K2's own units, the fixed
//!   paths and the canned drop-in.
//! - [`box_backup`]: what the box's own backup client (`k2-backup`,
//!   restic) is set to carry (protocol 13, `namespaces.sewboxbackup`): its
//!   fixed config paths and the read-only facts the helper answers.
//! - [`sew_recording`]: Sew's recorder and transcriber sidecars and the
//!   speech model (protocol 15, `namespaces.sewrecording`): the staging
//!   paths, the model pin, the install input and Sew's recording argv.
//! - [`words`]: the canned texts the helper writes name no product; the
//!   old K2 form of each still reads as ours.
//! - [`compliance`]: the SOC 2 report card's one root read (protocol 21,
//!   `namespaces.compliance`): `compliance nft-input-policy`'s fixed argv,
//!   caps and the input-chain parser the helper runs.
//! - [`owner_reset`]: the root owner reset (protocol 24,
//!   `namespaces.ownerreset`): the root-only entry's argv, the attestation
//!   and the wire to the daemon's socket, and the agents-slice rule.
//! - [`sudo`]: `sudo` typed in an agent's session (protocol 25): sudo's
//!   options and what counts as an install, shared by the CLI, the daemon
//!   and the helper.
//! - [`rootexec`]: `exec run` / `exec stop` (protocol 25,
//!   `namespaces.exec`): one root command for an agent, its request,
//!   nonce, scope, caps and answer.
//! - [`login`]: the server login (protocol 25, `namespaces.login`): the
//!   user's password, the owner's sudo rule and the agents' no-password
//!   drop-in.

pub mod apps;
pub mod box_backup;
pub mod caller;
pub mod cli;
pub mod compliance;
pub mod creds;
pub mod agent_badge;
pub mod agent_cgroup;
pub mod agent_devices;
pub mod agent_scope;
pub mod agent_scope_policy;
/// The log-only per-agent nftables table (protocol 20, `namespaces.agentnft`).
pub mod agent_nft;
pub mod desktop;
pub mod engine;
pub mod k2_auth;
pub mod k2_db;
pub mod keys;
pub mod login;
pub mod rootexec;
pub mod sudo;
pub mod node_build;
/// The root owner reset (protocol 24, `namespaces.ownerreset`).
pub mod owner_reset;
pub mod paths;
pub mod pg_major;
pub mod pg_named;
/// Point-in-time restore of named clusters (protocol 19, `namespaces.pgrestore`).
pub mod pg_restore;
/// Live dual-run of one database (protocol 10, `namespaces.pgdual`).
pub mod pg_dual;
pub mod sew;
pub mod sew_recording;
pub mod podman;
pub mod sig;
pub mod stalwart;
pub mod templates;
pub mod verbs;
pub mod vmm;
pub mod version;
pub mod words;

#[cfg(test)]
mod brand_free_text_tests;

#[cfg(feature = "test-signer")]
pub mod testsign;

pub use verbs::{Class, Verb};
pub use version::PROTOCOL;
