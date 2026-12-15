//! Node admin, the node side (prd-k2-node-admin-v1): the root executor
//! (`k2-node admin serve`) and the unprivileged node's courier role.
//!
//! **Agents propose, owners approve, the node checks.** The executor is
//! the only privileged code; it trusts nothing it receives until the
//! controller signature (and, for privileged verbs, the owner approval
//! signature) check out against keys root pinned at the machine. The
//! wire is `k2_node_proto::admin` (SSOT; `.k2/prds/node-admin-wire-v1.md`).
//!
//! - [`config`]: `admin.toml` (level, pinned controller, approval keys).
//! - [`store`]: root-owned nonce store + hash-chained audit log.
//! - [`exec`]: the ordered checks and the verb dispatch.
//! - [`server`]: the local Unix socket, peer check, framing, client.
//! - [`policy`]: remote policy show/set/narrow and the widen classifier (S3).
//! - [`update`]: signed self-update, health gate, rollback (S5).
//! - [`courier`]: the node relaying admin frames to the executor.
//! - [`servers`]: `servers.toml` (node sharing): the `servers.*` verbs.
//! - [`owner`]: `servers.owner`, moving the owner server (step file, drain).
//! - [`units`]: systemd/launchd files for the executor.
//! - [`service`]: the node's own plist, rewritten when this build's differs.
//! - [`netns`]: a job's own network namespace with dummy interfaces (0.46.14).

pub mod apparmor;
pub mod cli;
pub mod config;
pub mod courier;
pub mod exec;
pub mod fdpass;
pub mod gpu;
pub mod health;
pub mod housekeeping;
pub mod jobpool;
pub mod jobs;
/// 0.47.6: what a `jobs.kill` stop says about the job's end.
pub mod kill_note;
#[cfg(target_os = "macos")]
pub mod launchd;
pub mod netns;
pub mod owner;
pub mod policy;
pub mod server;
pub mod servers;
pub mod service;
pub mod store;
pub mod tenants;
pub mod units;
pub mod update;
/// The `microvm` wall's ask and plan, root side (pool PRD S2; no KVM yet).
pub mod vm;
/// A pool VM's jail and disks, root side (no-follow, fd-relative).
pub mod vmdisk;
/// The `microvm` wall's job ops, root side (one VM lock; release; recovery).
pub mod vmops;
/// The pool home's signed job grant, root side (PRD §7.2 [K5-15]).
pub mod vmgrant;
/// The signed guest image, root side (T12).
pub mod vmimage;
/// The pool VM's ids (two uids and a private gid each), root side.
pub mod vmlease;
/// The microVM's nftables rules, root side (pure; pool PRD §7.4, step 8f).
pub mod vmnet;
/// The microVM's network, root wiring (tap, tables, forwarding, Ready).
pub mod vmnethost;
/// The per-VM disk quota (XFS project + VMM user quota), root side.
pub mod vmquota;

#[cfg(test)]
pub mod tests;
#[cfg(test)]
mod assign_tests;
