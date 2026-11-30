//! `look.mark` and `look.favicons`: the web renderer's logo (the top-left
//! menu button) and its folder of browser-tab icons. scripts/brand-values.mjs
//! reads them and checks the files themselves (their kind, size and
//! contents, as scripts/brand/lint.py does); this reader checks their
//! paths' shape and keeps neither. Both are optional and never inherited.

use super::*;

/// The two fields' shapes, when the file sets them.
pub(super) fn check_web_look(doc: &toml::Table) -> Result<(), String> {
    get_str(doc, "look", "mark", check_mark_path)?;
    get_str(doc, "look", "favicons", check_inside_path)?;
    Ok(())
}

/// A path inside the brand folder: relative, parts split by `/`, no `.`
/// or `..` part.
fn check_inside_path(v: &str, field: &str) -> Result<(), String> {
    check_rel_path(v, field)?;
    if v.split('/').any(|p| p == "." || p == "..") {
        return Err(format!("{field} {v:?} must be inside the brand folder (no . or .. part)"));
    }
    Ok(())
}

/// `look.mark`: an `.svg` or `.png` file inside the brand folder.
fn check_mark_path(v: &str, field: &str) -> Result<(), String> {
    check_inside_path(v, field)?;
    if !(v.ends_with(".svg") || v.ends_with(".png")) {
        return Err(format!("{field} {v:?} must be an .svg or a .png file"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::{default_file, refused, repo, TempBrand};
    use super::*;

    /// brand/xy's own file with `extra` after its accent line.
    fn xy_look(extra: &str) -> String {
        let xy = std::fs::read_to_string(repo("brand/xy/brand.toml")).expect("read brand/xy");
        let accent = "accent = \"#3A6FF7\"\n";
        assert_eq!(xy.matches(accent).count(), 1, "brand/xy holds its accent once");
        xy.replacen(accent, &format!("{accent}{extra}"), 1)
    }

    /// A mark and a favicons folder load; the reader keeps neither, so the
    /// fields are brand/xy's own.
    #[test]
    fn a_mark_and_favicons_load() {
        let plain = TempBrand::new("look-plain", Some(&xy_look("")));
        let with = TempBrand::new("look-mark", Some(&xy_look("mark = \"icons/mark.svg\"\nfavicons = \"icons/favicons\"\n")));
        let a = load(&plain.file(), &default_file()).expect("brand/xy loads");
        let b = load(&with.file(), &default_file()).expect("a mark and favicons load");
        assert_eq!(a.fields, b.fields);
    }

    /// A path out of the brand folder, an absolute one, or a mark that is
    /// not an .svg or a .png is refused, naming the field.
    #[test]
    fn a_mark_or_favicons_of_the_wrong_shape_is_refused() {
        for (i, (extra, want)) in [
            ("mark = \"../mark.svg\"", "look.mark \"../mark.svg\" must be inside the brand folder"),
            ("mark = \"/mark.svg\"", "look.mark \"/mark.svg\" must be a folder from the brand folder"),
            ("mark = \"icons/mark.jpg\"", "look.mark \"icons/mark.jpg\" must be an .svg or a .png file"),
            ("favicons = \"icons/../..\"", "look.favicons \"icons/../..\" must be inside the brand folder"),
        ]
        .iter()
        .enumerate()
        {
            refused(&format!("look-shape-{i}"), &xy_look(&format!("{extra}\n")), want);
        }
    }
}
