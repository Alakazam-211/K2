//! `--back-to-k2` and the kernel checks for agents (root-helper protocol
//! 23, `agents_badge`): K5's root helper may have loaded BPF LSM programs
//! and pinned them under /sys/fs/bpf. A root helper from before those
//! checks (K2 0.46.19 and older: protocols 19 and 21) can't unload them,
//! and its K2 daemon can't keep them, so before the move back puts such a
//! helper in place of K5's, it runs the installed helper's root-only
//! `badge-unload`, as the helper's own rollback does
//! (`k2-root-helper/src/core.rs`, `unload_for_rollback`). Best effort: the
//! move back goes on whatever the unload says, and says what happened.
//!
//! `badge-unload` from a root shell also records the owner's "off": after
//! a later move to K5 the checks stay off until the owner turns them on.

use super::{exec, Ctx, PRODUCT};
use k2_root_proto::agent_badge::{MIN_PROTOCOL, ROOT_UNLOAD_ARG};
use std::path::Path;

/// A root helper's protocol from its build marker (read, never run).
pub(super) fn protocol_of(bytes: &[u8]) -> Option<u32> {
    k2_root_proto::version::find_markers(bytes).ok()?.first().map(|m| m.protocol)
}

/// Whether putting `restoring` back over `installed` needs the kernel
/// checks unloaded first: the installed helper knows them and the one
/// going back doesn't (a helper with no readable marker counts as not
/// knowing them).
pub(super) fn unload_first(installed: Option<&[u8]>, restoring: &[u8]) -> bool {
    let knows = |p: Option<u32>| p.is_some_and(|p| p >= MIN_PROTOCOL);
    installed.is_some_and(|b| knows(protocol_of(b))) && !knows(protocol_of(restoring))
}

/// Runs the installed helper's `badge-unload` (argv only, as root): the
/// line to say.
pub(super) fn unload(ctx: &Ctx, helper: &Path) -> String {
    let r = exec(ctx, helper, &[ROOT_UNLOAD_ARG]);
    if r.ok {
        format!(
            "Took the kernel checks for agents off first ({} {ROOT_UNLOAD_ARG}): the root helper going back doesn't know them. After a later move to {PRODUCT} they stay off until the owner turns them on.",
            helper.display()
        )
    } else {
        format!(
            "Couldn't take the kernel checks for agents off first ({}); the move back goes on. If they were on, run, as root, before the root helper is replaced again: {} {ROOT_UNLOAD_ARG}",
            r.why(),
            helper.display()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn helper(proto: u32) -> Vec<u8> {
        format!("\x7fELF..K2_ROOT_HELPER_BUILD v=0.47.6 proto={proto} arch=x86_64;..").into_bytes()
    }

    #[test]
    fn only_a_helper_that_knows_the_checks_over_one_that_doesnt() {
        assert_eq!(MIN_PROTOCOL, 23);
        assert!(unload_first(Some(&helper(26)), &helper(19)), "K5's over 0.46.18's");
        assert!(unload_first(Some(&helper(26)), &helper(21)), "K5's over 0.46.19's");
        assert!(unload_first(Some(&helper(23)), b"old root helper, no marker"), "no marker: doesn't know them");
        assert!(!unload_first(Some(&helper(26)), &helper(23)), "the one going back knows them");
        assert!(!unload_first(Some(&helper(21)), &helper(19)), "the installed one never loaded them");
        assert!(!unload_first(None, &helper(19)), "nothing installed");
        assert_eq!(protocol_of(&helper(26)), Some(26));
        assert_eq!(protocol_of(b"nothing"), None);
    }
}
