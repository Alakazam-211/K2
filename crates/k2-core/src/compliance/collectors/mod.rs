//! The R0 collectors (build pack `build-k5-report-card-r0-v1` §4, build
//! items B-3a, B-3b, B-3c, B-3d, B-3e, B-3f, B-3g, B-3h, B-3i, B-3j).
//!
//! Every check id, source, pass / gap / unknown rule and fix line comes from
//! the pack's §4 catalogue. Control ideas come from the public AICPA Trust
//! Services Criteria named on each [`CheckDef`]; nothing here comes from a
//! compliance vendor.
//!
//! The daemon registers them with [`r0_collectors`]. What only the daemon
//! can read in-process (`/boot-status`, the cached update check, the vault
//! doctor, the tunnel's in-use flags) comes through [`DaemonReads`]; every
//! JSON body it hands over goes through a field allow-list here (R-10), and
//! nothing is ever read over HTTP with the owner token. The daemon user's
//! `sudo -n -l` (B-3h) and K2's card answers chain check (B-3i) come through
//! it too, so tests use doubles and never run a real `sudo`.
//!
//! The stretch OS reads (B-11: `patch.os`, `host.disk_encryption`,
//! `net.firewall`) run their fixed, cache-only commands and the root
//! helper's `compliance nft-input-policy` through it as well
//! ([`DaemonReads::os_command`], [`DaemonReads::nft_input_policy`],
//! [`DaemonReads::firewall_view`]), so tests fake every output. The backup
//! checks read unknown until `GET /cli/backup/status` exists.
//!
//! [`CheckDef`]: super::CheckDef

use std::sync::Arc;

use super::framework::Collector;

pub mod access;
pub mod agent_behaviour;
pub mod agent_tools;
pub mod agents;
mod agents_common;
pub mod availability;
pub mod backups;
pub mod change;
mod common;
pub mod encryption;
pub mod encryption_host;
pub mod logging;
pub mod os_reads;
pub mod patching;
pub mod patching_os;
mod plist_xml;
pub mod vendors;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_agents;
#[cfg(test)]
mod tests_chains;
#[cfg(test)]
mod tests_os;
#[cfg(test)]
mod tests_redaction;

pub use common::{
    sudo_list_in_daemon, tunnel_flags_in_daemon, DaemonReads, NoDaemonReads, SudoListOutput, SudoRequest, TunnelFlags,
    PRIVILEGE_COLLECTOR, SUDO_REQUEST,
};
pub use os_reads::{
    nft_input_policy_via_helper, os_command_in_daemon, NftFailure, NftRead, OsCommand, OsOutput, COMPLIANCE_MIN_PROTOCOL,
    NFT_INPUT_POLICY_ARGV,
};

/// Every R0 collector, in card order. The daemon calls this once and hands
/// the list to [`super::Engine::new`]; the vault reader, vault chain check,
/// fence source and owner mode come through [`super::RunEnv`].
pub fn r0_collectors(reads: Arc<dyn DaemonReads>) -> Vec<Arc<dyn Collector>> {
    vec![
        // B-3a Access
        Arc::new(access::Users),
        Arc::new(access::Mfa),
        Arc::new(access::Sso),
        Arc::new(access::AuthPolicy),
        Arc::new(access::UserEvents),
        Arc::new(access::Grants),
        // B-3b Change
        Arc::new(change::UpdateVerify::new(Arc::clone(&reads))),
        Arc::new(change::Packages::new(Arc::clone(&reads))),
        Arc::new(change::Deploys),
        // B-3c Logging
        Arc::new(logging::Chains::new(Arc::clone(&reads))),
        Arc::new(logging::Retention),
        // B-3d Backups (unknown until the source exists)
        Arc::new(backups::Snapshot),
        Arc::new(backups::Drills),
        // B-3e Patching
        Arc::new(patching::K2Version::new(Arc::clone(&reads))),
        // B-11 (stretch) Patching: OS updates, cache only
        Arc::new(patching_os::OsUpdates::new(Arc::clone(&reads))),
        // B-3f Encryption
        Arc::new(encryption::Tls::new(Arc::clone(&reads))),
        Arc::new(encryption::LanMode::new(Arc::clone(&reads))),
        Arc::new(encryption::VaultConfig::new(Arc::clone(&reads))),
        // B-11 (stretch) Encryption: disk and firewall
        Arc::new(encryption_host::DiskEncryption::new(Arc::clone(&reads))),
        Arc::new(encryption_host::Firewall::new(Arc::clone(&reads))),
        // B-3g Availability
        Arc::new(availability::Capacity),
        Arc::new(availability::Uptime::new(Arc::clone(&reads))),
        // B-3h Agents: set-up
        Arc::new(agents::Isolation),
        Arc::new(agents::Register),
        Arc::new(agents::PlaintextScan::new(Arc::clone(&reads))),
        Arc::new(agents::Privilege::new(Arc::clone(&reads))),
        // B-3i Agents: how agents use the software, what agents build
        Arc::new(agent_behaviour::Behaviour::new(Arc::clone(&reads))),
        Arc::new(agent_tools::BuiltTools),
        // B-3j Vendors
        Arc::new(vendors::Register),
    ]
}
