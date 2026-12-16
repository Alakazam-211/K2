//! The menu bar / tray icon a build compiles in (`k2_brand::tray::ICON_PNG`,
//! used by src-tauri's tray and the k2-menubar helper): a 44x44 PNG drawn
//! as a macOS template image (black on clear; the system tints it).
//!
//! A brand with `look.icons` has its own, in that folder:
//! `menubar/<id>-template-blocks-22@2x.png` (brand/k5:
//! `icons/menubar/k5-template-blocks-22@2x.png`, the blocks-only mark at
//! the menu bar's 22 pt). A brand without the field (brand/k2) has the
//! app's own, `resources/tray-icon.png`, byte for byte. The build script
//! checks the file (it must be there, a PNG, 44x44) and stops the build
//! when it isn't: never K2's tray icon under another brand.

use super::*;
use std::path::PathBuf;

/// The tray icon's size in pixels: the menu bar's 22 pt at 2x.
pub const TRAY_ICON_PX: u32 = 44;

/// The tray icon file for `brand`, read from `brand_dir` (the folder
/// that holds its brand.toml) and `root` (the workspace root).
pub fn tray_icon_file(brand: &Brand, brand_dir: &Path, root: &Path) -> PathBuf {
    match &brand.fields.icons {
        Some(icons) => icons
            .split(['/', '\\'])
            .filter(|s| !s.is_empty())
            .fold(brand_dir.to_path_buf(), |p, seg| p.join(seg))
            .join("menubar")
            .join(format!("{}-template-blocks-22@2x.png", brand.id)),
        None => root.join("resources").join("tray-icon.png"),
    }
}

/// Why the tray icon file at `path` can't be built in, or None: it must
/// be a PNG of [`TRAY_ICON_PX`] square.
pub fn tray_icon_problem(path: &Path) -> Option<String> {
    let data = match std::fs::read(path) {
        Ok(d) => d,
        Err(e) => {
            return Some(format!(
                "the tray icon {} can't be read ({e})",
                path.display()
            ))
        }
    };
    let magic: &[u8] = b"\x89PNG\r\n\x1a\n";
    if data.len() < 24 || &data[..8] != magic || &data[12..16] != b"IHDR" {
        return Some(format!("the tray icon {} is not a PNG", path.display()));
    }
    let w = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
    let h = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
    if w != TRAY_ICON_PX || h != TRAY_ICON_PX {
        return Some(format!(
            "the tray icon {} is {w}x{h}, not {TRAY_ICON_PX}x{TRAY_ICON_PX}",
            path.display()
        ));
    }
    None
}

/// The `tray` module the build script appends to `$OUT_DIR/brand.rs`: the
/// icon's bytes, `include_bytes!` of the file at `path` (absolute). Err
/// when the path is not UTF-8 (`include_bytes!` takes a string literal).
pub fn render_tray(path: &Path) -> Result<String, String> {
    let p = path
        .to_str()
        .ok_or_else(|| format!("the tray icon's path {} is not UTF-8", path.display()))?;
    Ok(format!(
        "/// The menu bar / tray icon: a {px}x{px} macOS template PNG (the\n\
         /// brand's own from `look.icons`, else `resources/tray-icon.png`).\n\
         pub mod tray {{\n    \
         /// The icon's PNG bytes.\n    \
         pub const ICON_PNG: &[u8] = include_bytes!({p:?});\n\
         }}\n",
        px = TRAY_ICON_PX
    ))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{default_file, repo, TempBrand};
    use super::*;

    fn root() -> PathBuf {
        repo("")
    }

    #[test]
    fn brand_k2_has_the_apps_own_tray_icon() {
        let k2 = load(&default_file(), &default_file()).expect("brand/k2 loads");
        let f = tray_icon_file(&k2, &repo("brand/k2"), &root());
        assert_eq!(f, root().join("resources").join("tray-icon.png"));
        assert_eq!(tray_icon_problem(&f), None);
    }

    #[test]
    fn brand_k5_has_its_own_blocks_only_menu_bar_icon() {
        let k5 = load(&repo("brand/k5/brand.toml"), &default_file()).expect("brand/k5 loads");
        let f = tray_icon_file(&k5, &repo("brand/k5"), &root());
        assert_eq!(
            f,
            repo("brand/k5")
                .join("icons")
                .join("menubar")
                .join("k5-template-blocks-22@2x.png")
        );
        assert_eq!(tray_icon_problem(&f), None);
        let k2 = std::fs::read(root().join("resources").join("tray-icon.png"))
            .expect("read K2's tray icon");
        assert_ne!(
            std::fs::read(&f).expect("read K5's tray icon"),
            k2,
            "brand k5 compiles in K2's tray icon"
        );
    }

    #[test]
    fn a_missing_or_wrong_tray_icon_is_named() {
        let t = TempBrand::new("tray-icon", None);
        let gone = t.file().with_file_name("none.png");
        let why = tray_icon_problem(&gone).expect("a missing file is refused");
        assert!(why.contains("can't be read"), "{why}");
        let big = repo("brand/k5/icons/32x32.png");
        let why = tray_icon_problem(&big).expect("a 32x32 file is refused");
        assert!(why.ends_with("is 32x32, not 44x44"), "{why}");
        let text = t.file().with_file_name("not.png");
        std::fs::write(&text, "not a png at all, just some words").expect("write a non-PNG");
        let why = tray_icon_problem(&text).expect("a non-PNG is refused");
        assert!(why.ends_with("is not a PNG"), "{why}");
    }

    #[test]
    fn the_tray_module_includes_the_file_by_its_path() {
        let f = root().join("resources").join("tray-icon.png");
        let m = render_tray(&f).expect("a UTF-8 path renders");
        assert!(m.contains("pub mod tray {"), "{m}");
        assert!(
            m.contains(&format!(
                "pub const ICON_PNG: &[u8] = include_bytes!({:?});",
                f.to_str().unwrap()
            )),
            "{m}"
        );
    }
}
