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

/// `Ok` unless `takeover` is on in a brand other than [`TAKEOVER_BRAND`]
/// read as ours (`ours`: from this repo's own `brand/<id>`).
pub fn check(takeover: bool, ours: bool, id: &str) -> Result<(), String> {
    if takeover && !(ours && id == TAKEOVER_BRAND) {
        return Err(TAKEOVER_REFUSED.into());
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
        assert_eq!(check(false, false, "xy"), Ok(()));
        assert_eq!(check(true, true, "k5"), Ok(()));
        for (ours, id) in [(true, "k2"), (true, "k5-preview"), (false, "k5"), (false, "xy")] {
            assert_eq!(check(true, ours, id), Err(TAKEOVER_REFUSED.to_string()), "{id}, ours {ours}");
        }
    }
}
