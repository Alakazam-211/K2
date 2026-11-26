//! The kind of participant that made each live change (`docs/SESSIONS.md`, "Author kinds").
//!
//! Two additive per-doc tables, **without a format bump** (the terms of `change_turns`,
//! `turns.rs`):
//!
//! - `change_author_kinds`: `(doc, seq)` → the kind of the participant that made a live change
//!   (record version 1);
//! - `demoted_author_kinds`: `(doc, n)` → the same for row `n` of a demoted doc's live log
//!   (`demoted.rs`), which the demotion carries over from the text doc's rows.
//!
//! **Read and carried; recorded behind a switch.** This kit reads both tables, a rewrite copies
//! them, a doc delete erases them, every open removes the rows of docs an older kit deleted
//! (`sweep_orphans`), and a demotion carries each change's kind to its live-log row. A session
//! records a change's kind only with its internal switch on (`Config::record_author_kinds`,
//! off by default; a later release turns it on). So a store this build writes by default holds
//! neither table, and the previous release rewrites, purges and erases it as before.
//!
//! Each table is created lazily by its first row, in that change's (or that demotion's) own
//! transaction, so a row never disagrees with its change. A store without the table, or a
//! change without its row, reads as "kind unknown" (`None`), never guessed. A row of another
//! version, or with a code this kit doesn't know (a later kit's), reads as unknown too, never
//! as damage.
//!
//! **Erasure and purge leave the rows.** A row holds a kind code and nothing else: no pid, no
//! content, nothing that links one doc's changes to another's. An erasure renames the author to
//! a pseudonym and the kind stays. (A turn, by contrast, is removed by an erasure, because the
//! host's turn ids link an agent's run across docs: `turns.rs`.)
//!
//! **An older kit** reads and writes a store holding either table as before (its changes get no
//! rows, and read as unknown here). It refuses a rewrite, and so a purge or an erasure, before
//! changing anything (`StoreError::NewerData`, `MPC-E502`; never a silent drop), and leaves the
//! rows of a doc it deletes, which every open here removes.

use redb::{TableDefinition, WriteTransaction};

use super::turns::ReadTurns;
use super::{DocId, StoreError};

/// `(doc, seq)` → the author kind of a live change (record version 1).
pub(super) const CHANGE_AUTHOR_KINDS: TableDefinition<(u64, u64), &[u8]> =
    TableDefinition::new("change_author_kinds");
/// `(doc, n)` → the author kind of row `n` of a demoted doc's live log (record version 1).
pub(super) const DEMOTED_AUTHOR_KINDS: TableDefinition<(u64, u64), &[u8]> =
    TableDefinition::new("demoted_author_kinds");

/// The rows' layout version.
const RECORD_VERSION: u8 = 1;

/// What kind of participant made a change: the author's kind as the host stamped it when the
/// author joined (the session's `ParticipantKind`), or one of the kit's own writers. It is the
/// kind of the participant that made the change: an agent acting for a person is an
/// [`AuthorKind::Agent`], whoever it acts for.
///
/// Where a change's kind isn't known (a change made before kinds were recorded, or by a kit
/// that doesn't record them), [`super::ChangeInfo::author_kind`] is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AuthorKind {
    Person,
    Agent,
    /// A guest acting through an App.
    App,
    /// The file changed outside the kit (`kit:external`, logged `via: "disk"`), or a
    /// participant the host stamped as such.
    External,
    /// A participant the host stamped as a restore. (A person's restore is a
    /// [`AuthorKind::Person`]'s change of kind `restore`.)
    Restore,
    /// The doc's import (`kit:import`), or a participant the host stamped as such.
    Import,
    /// One of the kit's own system writers (`kit:merge`).
    System,
}

impl AuthorKind {
    /// Its name: `person`, `agent`, `app`, `external`, `restore`, `import` or `system`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Person => "person",
            Self::Agent => "agent",
            Self::App => "app",
            Self::External => "external",
            Self::Restore => "restore",
            Self::Import => "import",
            Self::System => "system",
        }
    }

    /// Its stored code (record version 1). 0 and 8 to 255 are never written.
    pub(super) fn code(self) -> u8 {
        match self {
            Self::Person => 1,
            Self::Agent => 2,
            Self::App => 3,
            Self::External => 4,
            Self::Restore => 5,
            Self::Import => 6,
            Self::System => 7,
        }
    }

    /// The kind stored as `c`; `None` for a code this kit doesn't know.
    pub(super) fn from_code(c: u8) -> Option<Self> {
        Some(match c {
            1 => Self::Person,
            2 => Self::Agent,
            3 => Self::App,
            4 => Self::External,
            5 => Self::Restore,
            6 => Self::Import,
            7 => Self::System,
            _ => return None,
        })
    }
}

/// A row: its version, then the kind's code.
pub(super) fn enc_kind(k: AuthorKind) -> [u8; 2] {
    [RECORD_VERSION, k.code()]
}

/// `None` for a row this kit can't read (another version, an unknown code, another length):
/// read as unknown, never as damage.
pub(super) fn dec_kind(b: &[u8]) -> Option<AuthorKind> {
    match b {
        [RECORD_VERSION, c] => AuthorKind::from_code(*c),
        _ => None,
    }
}

/// Write `(id, n)`'s kind into `table` in `w`, the change's (or the demotion's) own
/// transaction, creating the table with its first row. No kind writes nothing.
pub(super) fn put_in(
    w: &WriteTransaction,
    table: TableDefinition<(u64, u64), &[u8]>,
    id: DocId,
    n: u64,
    kind: Option<AuthorKind>,
) -> Result<(), StoreError> {
    if let Some(k) = kind {
        w.open_table(table)?
            .insert((id, n), enc_kind(k).as_slice())?;
    }
    Ok(())
}

/// The kind of `(id, n)` in a table [`super::turns::open_read`] gave.
pub(super) fn get(t: &ReadTurns, id: DocId, n: u64) -> Result<Option<AuthorKind>, StoreError> {
    let Some(t) = t else {
        return Ok(None);
    };
    Ok(t.get((id, n))?.and_then(|v| dec_kind(v.value())))
}

/// Test builds only: the plant `kind-not-recorded` (`MPC_STORE_PLANT`): a change's author kind
/// is not written with it (as before this kit recorded kinds). It says so on stderr once, so a
/// planted run's log shows the plant was reached.
#[cfg(test)]
pub(super) fn planted_kind_not_recorded() -> bool {
    static NOTED: std::sync::Once = std::sync::Once::new();
    let on = std::env::var("MPC_STORE_PLANT").as_deref() == Ok("kind-not-recorded");
    if on {
        NOTED.call_once(|| {
            eprintln!("mpc-store-plant: plant installed and reached: kind-not-recorded")
        });
    }
    on
}

/// Outside test builds: nothing is planted.
#[cfg(not(test))]
#[inline]
pub(super) fn planted_kind_not_recorded() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The row layout, version 1, is frozen: `[1, code]`, the seven kinds' codes 1 to 7. Any
    /// other version, code or length reads as unknown (`None`), never as an error.
    #[test]
    fn change_author_kinds_v1_layout_is_frozen() {
        let all = [
            (AuthorKind::Person, [1u8, 1], "person"),
            (AuthorKind::Agent, [1, 2], "agent"),
            (AuthorKind::App, [1, 3], "app"),
            (AuthorKind::External, [1, 4], "external"),
            (AuthorKind::Restore, [1, 5], "restore"),
            (AuthorKind::Import, [1, 6], "import"),
            (AuthorKind::System, [1, 7], "system"),
        ];
        for (k, bytes, name) in all {
            assert_eq!(enc_kind(k), bytes, "{k:?}'s row");
            assert_eq!(dec_kind(&bytes), Some(k), "{k:?} decodes back");
            assert_eq!(k.as_str(), name);
        }
        for unknown in [
            &[1u8, 0][..],
            &[1, 8],
            &[1, 255],
            &[2, 1],
            &[0, 1],
            &[1, 1, 0],
            &[1],
            &[],
        ] {
            assert_eq!(dec_kind(unknown), None, "{unknown:?} reads as unknown");
        }
    }
}
