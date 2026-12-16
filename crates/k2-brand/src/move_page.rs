//! The study page about K5's in-place move of a K2 server
//! (`daemon install --from-k2`, `cli/text/study/server-move.txt`), as each
//! brand's build prints it.
//!
//! Its prose names two products on purpose: K2, the server's product
//! before the move, and K5, after it; and `~/.k2`, the K2 home the move
//! keeps in place. [`crate::brand_text::rename_prose`] spells both names
//! as the brand's product and `~/.k2` as the brand's home, which in K5's
//! build reads "from K5 to K5" and "K5 keeps K5's ~/.k5": the opposite of
//! what the move does. So:
//!
//! - the build that receives the move (brand k5, [`crate::bridge::RECEIVE`])
//!   prints the page as written, but for the command's name and the slots;
//! - the default brand's build (K2, [`crate::bridge::SERVE`]) prints it as
//!   written, as every page;
//! - any other brand's build has no such move (its `--from-k2` refuses) and
//!   prints [`ELSEWHERE`] in the page's place, which names no product.
//!
//! k5-cli's build script embeds the pages by this rule, and its tests check
//! the embedded pages by it.

/// The study pages this rule is for, by key.
pub const PAGES: &[&str] = &["server-move"];

/// What a build with no move from K2 prints in a move page's place (the
/// default brand's spelling of the command; the build rewrites it).
pub const ELSEWHERE: &str = "k2 study server-move — moving a server from another product, in place

This build doesn't move a server from another product: daemon install
--from-k2 refuses here, and changes nothing.
";

/// How a build prints a move page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spelled {
    /// As written: only the command's name rewritten and the slots filled,
    /// no names renamed in the prose.
    AsWritten,
    /// [`ELSEWHERE`] in its place (renamed as any page).
    Elsewhere,
}

/// How this build prints the study page `key`: `None` for every page but
/// a move page (those are renamed as usual).
pub fn spelled(key: &str) -> Option<Spelled> {
    spelled_for(key, crate::bridge::RECEIVE, crate::bridge::SERVE)
}

/// [`spelled`] for a build that receives the move (`receive`) or serves
/// it (`serve`, the default brand).
pub fn spelled_for(key: &str, receive: bool, serve: bool) -> Option<Spelled> {
    if !PAGES.contains(&key) {
        return None;
    }
    Some(if receive || serve { Spelled::AsWritten } else { Spelled::Elsewhere })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_move_page_and_by_brand() {
        assert_eq!(spelled_for("box-move", true, false), None);
        assert_eq!(spelled_for("errors", false, false), None);
        assert_eq!(spelled_for("server-move", true, false), Some(Spelled::AsWritten), "K5's build");
        assert_eq!(spelled_for("server-move", false, true), Some(Spelled::AsWritten), "K2's build");
        assert_eq!(spelled_for("server-move", false, false), Some(Spelled::Elsewhere), "a partner's build");
        assert_eq!(spelled("server-move").is_some(), true);
    }

    /// The stand-in names no product, no zone and no home: a partner's
    /// build prints only its own names.
    #[test]
    fn the_stand_in_names_no_product() {
        for name in ["K2", "K5", "k2.dev", "k5.dev", "~/.k2", "Alakazam"] {
            assert!(!ELSEWHERE.contains(name), "{name} in the stand-in");
        }
        assert!(ELSEWHERE.starts_with("k2 study server-move — "));
        assert!(ELSEWHERE.contains("refuses here, and changes nothing."));
    }
}
