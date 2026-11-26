//! `helper hosted-claim-remove` (protocol 20, `namespaces.hostedclaim`):
//! the hosted first-owner claim marker removed once the daemon's claim is
//! made.
//!
//! The provisioner writes [`HOSTED_CLAIM_MARKER`] as root (0600, in this
//! helper's root-owned config folder) on a hosted server; the daemon opens
//! its first-owner claim only while it is there, and can't remove it
//! itself. After a claim the daemon asks for this verb, so the claim's door
//! stays shut by the marker's absence as well as by the daemon's own burn
//! record.
//!
//! No argv beyond the verb and no stdin: it removes that one compiled-in
//! file and nothing else. The folder is opened without following a link
//! and must be root-owned with no group or other write (so nobody else can
//! swap the entry between the check and the unlink); the marker must be a
//! regular file owned by root (a link, a folder or another user's file is
//! refused and left alone). Already absent is success (`absent`).

use std::ffi::OsStr;

use k2_root_proto::paths::HOSTED_CLAIM_MARKER;

use crate::ctx::{Ctx, Fail, HResult, KindStr};
use crate::fsx::{self, Kind};
use crate::mail::split;

fn answer(result: &str) -> serde_json::Value {
    serde_json::json!({ "result": result })
}

/// Remove the marker: `{"result": "removed"}` or `{"result": "absent"}`.
pub fn remove(ctx: &Ctx) -> HResult<serde_json::Value> {
    let (parent, name) = split(HOSTED_CLAIM_MARKER);
    let name = OsStr::new(name);
    let d = match ctx.dir(parent) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(answer("absent")),
        Err(e) => return Err(Fail::state(format!("marker folder: {}", e.kind_str()))),
    };
    let st = d.stat_self().map_err(|e| Fail::io_err("stat marker folder", e))?;
    check_folder(st.st_uid, fsx::mode(&st), ctx.root_uid)?;
    let Some(m) = d.lstat(name).map_err(|e| Fail::io_err("stat marker", e))? else {
        return Ok(answer("absent"));
    };
    check_marker(fsx::kind_of(fsx::mode(&m)), m.st_uid, ctx.root_uid)?;
    match d.unlink(name) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(answer("absent")),
        Err(e) => return Err(Fail::io_err("remove marker", e)),
    }
    d.fsync().map_err(|e| Fail::io_err("fsync marker folder", e))?;
    Ok(answer("removed"))
}

/// The marker's folder: root's, no group or other write.
pub(crate) fn check_folder(uid: u32, mode: u32, root_uid: u32) -> HResult<()> {
    if uid != root_uid {
        return Err(Fail::state("refused: marker folder is not root-owned"));
    }
    if mode & 0o022 != 0 {
        return Err(Fail::state("refused: marker folder is group/other-writable"));
    }
    Ok(())
}

/// The marker itself: a regular file (never a link) owned by root.
pub(crate) fn check_marker(kind: Kind, uid: u32, root_uid: u32) -> HResult<()> {
    match kind {
        Kind::File => {}
        Kind::Symlink => return Err(Fail::state("refused: marker is a symlink")),
        _ => return Err(Fail::state("refused: marker is not a regular file")),
    }
    if uid != root_uid {
        return Err(Fail::state("refused: marker is not owned by root"));
    }
    Ok(())
}
