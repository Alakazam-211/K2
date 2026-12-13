//! Which folder of the server's service user is its home: `~/.k2`, or K5's
//! own `~/.k5`.
//!
//! K5 on a computer that never had K2 keeps its home in `~/.k5` and leaves
//! `~/.k2` as a link to it; a home K2 moved to K5 looks the same. The
//! helper named `~/.k2` only and never follows a link, so it found neither
//! a session's hook socket (the extra kernel checks then went off for every
//! agent of the server) nor, with the link gone, the owner-reset socket.
//!
//! The answer is one of the two names compiled in here, looked up under the
//! home the password database gives the service user. Nothing comes from the
//! environment, an argument or a request, and no link is followed: a link
//! is only read, to see that it is the one K5 makes.
//!
//! It only ever gains an answer:
//!
//! 1. `~/.k2` is a real folder of the service user: `.k2`, without a look at
//!    `~/.k5`. A server that works today can't be changed by anything that
//!    appears beside it.
//! 2. `~/.k2` is absent, or is the service user's link whose text is this
//!    home's `~/.k5`: `.k5`, when that is a real folder of the service user.
//! 3. Anything else: `.k2`, and the caller finds there what it found before.
//!
//! It never fails, so it gives no new reason to refuse (a refusal unloads
//! the kernel checks for every agent). What the caller then takes from the
//! folder, a socket, has its own checks, unchanged.

use std::ffi::OsStr;

use crate::ctx::Ctx;
use crate::fsx::{self, Dir, Kind};

/// The two names a home has. Fixed: no other is ever looked at.
pub const K2_DIR: &str = ".k2";
pub const K5_DIR: &str = ".k5";

/// What is at `name` in `user_home`, when it is `uid`'s own (the entry
/// itself: a link is not followed). `Missing` only when nothing is there.
fn own(user_home: &Dir, name: &str, uid: u32) -> Option<Kind> {
    match user_home.lstat(OsStr::new(name)) {
        Ok(None) => Some(Kind::Missing),
        Ok(Some(st)) if st.st_uid == uid => Some(fsx::kind_of(fsx::mode(&st))),
        _ => None,
    }
}

/// The name of the server's home under `home`, the service user's home from
/// the password database (see the module docs).
pub fn name_in(ctx: &Ctx, home: &str, uid: u32) -> &'static str {
    let Ok(dir) = ctx.dir(home) else { return K2_DIR };
    let k2_is_away = match own(&dir, K2_DIR, uid) {
        Some(Kind::Missing) => true,
        Some(Kind::Symlink) => dir
            .read_link(OsStr::new(K2_DIR))
            .is_ok_and(|to| to == OsStr::new(K5_DIR) || to == OsStr::new(&format!("{}/{K5_DIR}", home.trim_end_matches('/')))),
        _ => false,
    };
    if k2_is_away && own(&dir, K5_DIR, uid) == Some(Kind::Dir) {
        K5_DIR
    } else {
        K2_DIR
    }
}

#[cfg(test)]
#[path = "server_home_tests.rs"]
mod tests;
