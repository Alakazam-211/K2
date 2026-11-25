//! Which words a canned text uses.
//!
//! This crate is built into the root helper and into the daemon, and a
//! daemon of one brand can run beside a root helper of another. So the
//! texts the helper writes to disk (unit files, drop-ins, config headers,
//! markers) name no product: they say "the daemon", "the root helper",
//! "this box". Older helpers wrote the same files with the product's name
//! in them ([`Words::K2`]), and those files stay on boxes across updates.
//! Every reader that compares a canned text accepts both forms through
//! [`ours`], so a file in the old words reads as current, never as drift.
//! The old form of each text is frozen in code and pinned byte for byte by
//! a golden file under `tests/fixtures/k2-forms/`.

/// The words a canned text is rendered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Words {
    /// No product name: what every writer uses (but see [`MARKS_WRITTEN`]).
    Neutral,
    /// The old form, with K2 in it, as older helpers wrote it. Read only,
    /// except for the marks in [`MARKS_WRITTEN`].
    K2,
}

impl Words {
    /// Every form a reader accepts, the current one first.
    pub const BOTH: [Words; 2] = [Words::Neutral, Words::K2];
}

/// The words this build writes for the two marks an older helper finds by
/// their exact text: the pg_hba block's BEGIN and END lines and the Podman
/// generator's mark line. An older helper that meets the neutral form (after
/// a rollback of the helper) takes the file as not its own: it nests a
/// second pg_hba block inside the first, or refuses the generator as
/// foreign. So our brand keeps writing the old form for one more release,
/// while every reader takes both; a later release, once every helper in the
/// field reads both, writes the neutral form. Any other brand has no older
/// helper to roll back to and writes the neutral form from the start.
pub const MARKS_WRITTEN: Words = if k2_brand::IS_OURS { Words::K2 } else { Words::Neutral };

/// `true` when `found` is `render` in either form.
pub fn ours<T: AsRef<[u8]>>(found: &[u8], render: impl Fn(Words) -> T) -> bool {
    Words::BOTH.iter().any(|w| render(*w).as_ref() == found)
}

/// One golden file of the old forms (`tests/fixtures/k2-forms/<name>`).
#[cfg(test)]
pub(crate) fn k2_form(name: &str) -> String {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/k2-forms").join(name);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ours_takes_either_form_and_nothing_else() {
        let r = |w: Words| match w {
            Words::Neutral => "# The root helper's file.\nx = 1\n",
            Words::K2 => "# K2's file.\nx = 1\n",
        };
        assert!(ours(b"# The root helper's file.\nx = 1\n", r));
        assert!(ours(b"# K2's file.\nx = 1\n", r));
        assert!(!ours(b"# K2's file.\nx = 2\n", r));
        assert!(!ours(b"", r));
    }
}
