//! `install.takeover` (PRD bridge 18, T24): the build may take another
//! app's place on first launch and move the home. Off unless the brand
//! file turns it on, and only brand k5, read from this repo's own
//! `brand/k5`, may: every other brand, ours or not, is refused when it
//! does. scripts/brand/lint.py keeps the same rule and words
//! (`TAKEOVER_BRAND`, `TAKEOVER_REFUSED`). Part of `brand_file.rs` (the
//! build script reads it through that file).

/// The one brand whose file may turn `install.takeover` on.
pub const TAKEOVER_BRAND: &str = "k5";

/// Why a brand file that turns it on elsewhere is refused.
pub const TAKEOVER_REFUSED: &str = "install.takeover = true is only for brand k5 from this repo: no other build takes K2's place on first launch (leave it out or set it false)";

/// The home name a brand with the takeover on reaches its home by: the
/// name the move leaves as a link (`k2_client::home_move`). The move
/// renames `~/.k2` to `~/.k5` and links `~/.k2` to it, so through `.k2`
/// every program finds the moved home; a refused move boots on `~/.k2` as
/// it is; and nothing the build starts before the move makes a `~/.k5`
/// that the move would then refuse.
pub const TAKEOVER_HOME: &str = ".k2";

/// Why a brand file with the takeover on and another home is refused.
pub const TAKEOVER_HOME_REFUSED: &str = "install.takeover = true needs machine.home = \".k2\": the move renames ~/.k2 to ~/.k5 and leaves ~/.k2 as a link to it, so every program finds the home through .k2 and a refused move boots on ~/.k2 as it is, never on a fresh ~/.k5";

/// `Ok` unless `takeover` is on in a brand other than [`TAKEOVER_BRAND`]
/// read as ours (`ours`: from this repo's own `brand/<id>`), or with a
/// home other than [`TAKEOVER_HOME`].
pub fn check(takeover: bool, ours: bool, id: &str, home: &str) -> Result<(), String> {
    if takeover && !(ours && id == TAKEOVER_BRAND) {
        return Err(TAKEOVER_REFUSED.into());
    }
    if takeover && home != TAKEOVER_HOME {
        return Err(TAKEOVER_HOME_REFUSED.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::{default_file, refused, TempBrand, GOOD};
    use super::super::{load, parse};
    use super::*;
    use std::path::Path;

    /// Off in every brand this repo holds but k5, which spells it on; a
    /// file of any other brand that turns it on is refused, ours (brand
    /// k2) and not ours alike, and so is a brand that only takes k5's id.
    #[test]
    fn the_takeover_is_k5s_alone() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../brand");
        let read = |id: &str| load(&root.join(id).join("brand.toml"), &default_file()).unwrap_or_else(|e| panic!("{id}: {e}"));
        assert!(read("k5").fields.takeover, "brand/k5 sets install.takeover on");
        assert!(!read("k2").fields.takeover, "brand/k2: off");
        assert!(!read("xy").fields.takeover, "brand/xy, the partner stand-in: off");
        assert!(!read("k5-preview").fields.takeover, "brand/k5-preview: off");
        let k5_text = std::fs::read_to_string(root.join("k5/brand.toml")).expect("read brand/k5");
        assert!(k5_text.contains("\n[install]\ntakeover = true\n"), "brand/k5 spells it, not a default");
        // A partner-style brand (GOOD is one) with it on, and with it off.
        let on = format!("{GOOD}[install]\ntakeover = true\n");
        refused("takeover-partner", &on, TAKEOVER_REFUSED);
        let off = format!("{GOOD}[install]\ntakeover = false\n");
        let t = TempBrand::new("takeover-partner-off", Some(&off));
        assert!(!load(&t.file(), &default_file()).expect("off loads").fields.takeover);
        // Only k5's id, from a folder that is not brand/k5: refused.
        refused("takeover-k5-id", &on.replacen("id = \"ab\"", "id = \"k5\"", 1), TAKEOVER_REFUSED);
        // Our default brand may not turn it on either.
        let k2_on = format!("{}\n[install]\ntakeover = true\n", std::fs::read_to_string(default_file()).expect("read brand/k2"));
        assert_eq!(parse(&k2_on, None, &|_| true).expect_err("brand k2 with the takeover on"), TAKEOVER_REFUSED);
        // brand/k5 read as ours loads with it on; the same text as not ours
        // is refused (for what it leaves out first, or for the takeover).
        let base = load(&default_file(), &default_file()).expect("the default brand");
        assert!(parse(&k5_text, Some(&base), &|id| id == "k5").expect("brand/k5 as ours").fields.takeover);
        assert!(parse(&k5_text, Some(&base), &|_| false).is_err(), "brand/k5's text, not ours");
        // The rule alone.
        assert_eq!(check(false, false, "xy", ".xy"), Ok(()));
        assert_eq!(check(true, true, "k5", ".k2"), Ok(()));
        for (ours, id) in [(true, "k2"), (true, "k5-preview"), (false, "k5"), (false, "xy")] {
            assert_eq!(check(true, ours, id, ".k2"), Err(TAKEOVER_REFUSED.to_string()), "{id}, ours {ours}");
        }
    }

    /// brand/k5 reaches its home by `.k2`, the name the move leaves as a
    /// link; the same file with `.k5` (or any other home) is refused, in
    /// the rule's words, and so is the rule alone. A brand with the
    /// takeover off keeps its own home.
    #[test]
    fn the_takeover_brand_reaches_its_home_through_the_link() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../brand");
        let k5 = load(&root.join("k5/brand.toml"), &default_file()).unwrap_or_else(|e| panic!("brand/k5: {e}"));
        assert!(k5.fields.takeover);
        assert_eq!(k5.fields.home, TAKEOVER_HOME, "brand/k5's home is the link's name");
        let k5_text = std::fs::read_to_string(root.join("k5/brand.toml")).expect("read brand/k5");
        let line = "\n[machine]\nhome = \".k2\"\n";
        assert!(k5_text.contains(line), "brand/k5 spells its home");
        let base = load(&default_file(), &default_file()).expect("the default brand");
        for other in [".k5", ".k5-home"] {
            let text = k5_text.replacen(line, &format!("\n[machine]\nhome = {other:?}\n"), 1);
            assert_ne!(text, k5_text, "{other}: the home line was replaced");
            let err = parse(&text, Some(&base), &|id| id == "k5").map(|b| b.fields.home).expect_err(other);
            assert_eq!(err, TAKEOVER_HOME_REFUSED, "{other}");
            assert_eq!(check(true, true, "k5", other), Err(TAKEOVER_HOME_REFUSED.to_string()), "{other}");
        }
        assert_eq!(check(false, true, "k5-preview", ".k5-preview"), Ok(()));
        assert!(!load(&root.join("k5-preview/brand.toml"), &default_file()).expect("brand/k5-preview").fields.takeover);
    }
}
