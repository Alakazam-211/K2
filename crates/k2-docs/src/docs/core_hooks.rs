//! Pack hooks for agent live docs (0.47.2, `prd-agent-live-docs-v1`): what a
//! multiplayer core gives `k5 doc new` and `k5 doc view`.
//!
//! A core that wants either verb implements [`CoreHooks`] and is listed in
//! [`BUILT_IN`]. K2 Cores gives std-only functions (the CAD pack's
//! `k2_mpc_dxf::hooks`) and K2 writes the adapter ([`cad`]); this file has
//! the hook point and, under `cfg(test)`, a test core. Both hooks are **pure**: bytes in,
//! bytes out, no I/O, no clock, no randomness, and the same input gives the
//! same output (the daemon may cache by input). They run on the daemon's
//! request thread under [`RENDER_BUDGET`]-sized inputs; a hook that needs
//! more than a second on a big drawing should say so in its own docs.
//!
//! | Hook | Called by | When the type has none |
//! |---|---|---|
//! | [`CoreHooks::empty_doc`] | `POST /cli/docs/new` | an empty file (0 bytes) |
//! | [`CoreHooks::render`] | `GET /cli/docs/render` | `422 no_renderer` (exit 4), naming the types that have one |
//!
//! **Dependencies:** permissive licences only (MIT, Apache-2.0, BSD, ISC,
//! Zlib), as the rest of the daemon (`deny.toml`).

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

/// What `k5 doc new <file> [--type T] [--opt k=v]…` asks a core for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmptyDocOpts {
    /// The new file's extension, lower case, no dot (`"dxf"`).
    pub ext: String,
    /// The new file's name without its folder (`"house.dxf"`), for a title.
    pub name: String,
    /// `--opt key=value` pairs as typed (keys trimmed). A core reads the
    /// keys it knows and refuses any other with [`HookError::Bad`]
    /// (`code: "unknown_option"`), so a typo is never silently ignored.
    pub options: BTreeMap<String, String>,
}

/// The image `k5 doc view --out` asks for (from `--out`'s extension).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderFormat {
    Png,
    Svg,
}

impl RenderFormat {
    pub fn parse(s: &str) -> Option<RenderFormat> {
        match s.trim().to_ascii_lowercase().as_str() {
            "png" => Some(RenderFormat::Png),
            "svg" => Some(RenderFormat::Svg),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            RenderFormat::Png => "png",
            RenderFormat::Svg => "svg",
        }
    }
}

/// What `k5 doc view` asks a core to draw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderOpts {
    pub format: RenderFormat,
    /// What to show: `--region` as typed, or with `--as <person>` the
    /// region that person's tab publishes in presence (for a drawing,
    /// `box:<minX>,<minY>,<maxX>,<maxY>` in model units, see
    /// [`VIEWPORT_BOX`]; a text doc's view is `lines:<first>-<last>`).
    /// `None`: the whole doc. The core parses it; a form it doesn't take is
    /// [`HookError::Bad`] (`code: "bad_region"`).
    pub region: Option<String>,
    /// `--layers a,b`: draw only these (a core without layers ignores it).
    /// Empty: as the doc shows them.
    pub layers: Vec<String>,
    /// The PNG's longer side, in pixels ([`DEFAULT_MAX_PX`], at most
    /// [`MAX_PX`]). An SVG's viewBox is the region's; it may ignore this.
    pub max_px: u32,
    /// The doc's version these bytes are (for a caption; never a lookup).
    pub version: u64,
}

/// A rendered view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rendered {
    /// PNG bytes (starts with the PNG signature; K2 checks).
    Png(Vec<u8>),
    /// An SVG document (starts with `<svg` or `<?xml`; K2 checks).
    Svg(String),
}

/// Why a hook said no.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookError {
    /// The core has no such hook ([`CoreHooks::render`]'s default).
    Unsupported,
    /// The request is wrong (an option, a region, a layer): `400`, exit 2.
    /// `code` is snake_case (`unknown_option`, `bad_region`,
    /// `unknown_layer`); `message` says what to change.
    Bad { code: String, message: String },
    /// The doc's bytes don't read: `422`, exit 4.
    Unreadable { message: String },
    /// The bytes are a kind of the file type the core doesn't draw (a
    /// binary DXF): `422 unsupported`, exit 4 (0.47.6).
    UnsupportedFile { message: String },
}

/// One core's hooks.
pub trait CoreHooks: Send + Sync {
    /// The core's id (`k2_core::docs_cores::CAD`): the hooks run only while
    /// that core is on, through the docs gate.
    fn core(&self) -> &'static str;

    /// The extensions it serves, lower case, no dot (`&["dxf"]`).
    fn extensions(&self) -> &'static [&'static str];

    /// The bytes of a new, empty doc of this type. Pure and deterministic.
    fn empty_doc(&self, opts: &EmptyDocOpts) -> Result<Vec<u8>, HookError> {
        let _ = opts;
        Ok(Vec::new())
    }

    /// Draw `doc` (the doc's current version, whole) as `opts` asks. Pure
    /// and deterministic.
    fn render(&self, doc: &[u8], opts: &RenderOpts) -> Result<Rendered, HookError> {
        let _ = (doc, opts);
        Err(HookError::Unsupported)
    }

    /// Whether [`CoreHooks::render`] is implemented (for the `no_renderer`
    /// refusal's list of types that have one).
    fn renders(&self) -> bool {
        false
    }

    /// The formats [`CoreHooks::render`] draws. Another one is refused
    /// before the render (`422 render_format_unsupported`, naming these),
    /// so a core that draws SVG only (no rasterizer of its own yet)
    /// says so in plain words.
    fn render_formats(&self) -> &'static [RenderFormat] {
        &[RenderFormat::Png, RenderFormat::Svg]
    }
}

/// The PNG's longer side when `--max-px` isn't given.
pub const DEFAULT_MAX_PX: u32 = 1600;
/// The largest `--max-px`.
pub const MAX_PX: u32 = 4096;
/// The largest image a render may answer (it rides as base64 JSON).
pub const MAX_RENDER_BYTES: usize = 16 << 20;
/// The largest doc a render reads (the any-file cap).
pub const RENDER_BUDGET: u64 = super::BLOB_MAX_BYTES;

/// The region form a drawing tab publishes in presence (its viewport in
/// model units): `box:<minX>,<minY>,<maxX>,<maxY>`.
pub const VIEWPORT_BOX: &str = "box:";

/// The CAD core's hooks (`.dxf`): K2 Cores' `k2_mpc_dxf::hooks`, with the
/// `cad-hooks` feature (a default feature of this crate since 0.47.6, so
/// every build has them); a test build without it uses a stand-in with the
/// same functions.
#[cfg(any(test, feature = "cad-hooks"))]
pub mod cad;

/// The cores K2 ships hooks for.
#[cfg(feature = "cad-hooks")]
static BUILT_IN: &[&dyn CoreHooks] = &[&cad::CAD];
#[cfg(not(feature = "cad-hooks"))]
static BUILT_IN: &[&dyn CoreHooks] = &[];

fn extra() -> &'static Mutex<Vec<&'static dyn CoreHooks>> {
    static EXTRA: OnceLock<Mutex<Vec<&'static dyn CoreHooks>>> = OnceLock::new();
    EXTRA.get_or_init(|| Mutex::new(Vec::new()))
}

/// Add a core's hooks (tests; a core registered twice is listed once).
pub fn register(h: &'static dyn CoreHooks) {
    let mut v = extra().lock().unwrap_or_else(|e| e.into_inner());
    if !v.iter().any(|x| x.core() == h.core() && x.extensions() == h.extensions()) {
        v.push(h);
    }
}

fn all() -> Vec<&'static dyn CoreHooks> {
    let mut v: Vec<&'static dyn CoreHooks> = BUILT_IN.to_vec();
    v.extend(extra().lock().unwrap_or_else(|e| e.into_inner()).iter().copied());
    v
}

/// A path's extension, lower case, no dot (`""` when it has none).
pub fn ext_of(rel: &str) -> String {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// The hooks for a file, by its extension.
pub fn for_path(rel: &str) -> Option<&'static dyn CoreHooks> {
    let ext = ext_of(rel);
    if ext.is_empty() {
        return None;
    }
    all().into_iter().find(|h| h.extensions().iter().any(|e| e.eq_ignore_ascii_case(&ext)))
}

/// The extensions that have a renderer, sorted (for `no_renderer`).
pub fn rendered_types() -> Vec<String> {
    let mut v: Vec<String> =
        all().into_iter().filter(|h| h.renders()).flat_map(|h| h.extensions().iter().map(|e| format!(".{e}"))).collect();
    v.sort();
    v.dedup();
    v
}

/// The checks K2 makes on what a core's render answered.
pub fn check_rendered(r: &Rendered) -> Result<(), String> {
    match r {
        Rendered::Png(b) if !b.starts_with(b"\x89PNG\r\n\x1a\n") => Err("the core's renderer answered bytes that aren't a PNG".into()),
        Rendered::Png(b) if b.len() > MAX_RENDER_BYTES => Err(format!("the PNG is over {} MiB: ask for a smaller --max-px or --region", MAX_RENDER_BYTES >> 20)),
        Rendered::Svg(s) if !(s.trim_start().starts_with("<svg") || s.trim_start().starts_with("<?xml")) => {
            Err("the core's renderer answered text that isn't an SVG".into())
        }
        Rendered::Svg(s) if s.len() > MAX_RENDER_BYTES => Err(format!("the SVG is over {} MiB: ask for a --region", MAX_RENDER_BYTES >> 20)),
        _ => Ok(()),
    }
}

/// A test core (`.k2tc`, served by the any-file core): its empty doc names
/// its options; its render draws the region's size so a test can see which
/// region it was given.
#[cfg(test)]
pub mod test_core {
    use super::*;

    pub struct TestCore;

    pub static TEST_CORE: TestCore = TestCore;

    /// Register the test core (idempotent).
    pub fn install() {
        register(&TEST_CORE);
    }

    /// `box:x0,y0,x1,y1` → its width and height, else 64 x 32.
    pub fn size_of(region: Option<&str>) -> Result<(u32, u32), HookError> {
        let Some(r) = region else { return Ok((64, 32)) };
        let Some(b) = r.strip_prefix(VIEWPORT_BOX) else {
            return Err(HookError::Bad { code: "bad_region".into(), message: format!("{r:?}: the test core takes box:x0,y0,x1,y1") });
        };
        let n: Vec<f64> = b.split(',').map(|x| x.trim().parse::<f64>()).collect::<Result<_, _>>().map_err(|_| HookError::Bad {
            code: "bad_region".into(),
            message: format!("{r:?}: four numbers"),
        })?;
        if n.len() != 4 {
            return Err(HookError::Bad { code: "bad_region".into(), message: format!("{r:?}: four numbers") });
        }
        let w = (n[2] - n[0]).abs().round().clamp(1.0, 4096.0) as u32;
        let h = (n[3] - n[1]).abs().round().clamp(1.0, 4096.0) as u32;
        Ok((w, h))
    }

    impl CoreHooks for TestCore {
        fn core(&self) -> &'static str {
            k2_core::docs_cores::ANY_FILE
        }
        fn extensions(&self) -> &'static [&'static str] {
            &["k2tc"]
        }
        fn empty_doc(&self, opts: &EmptyDocOpts) -> Result<Vec<u8>, HookError> {
            let mut out = format!("K2TC 1 {}\n", opts.name);
            for (k, v) in &opts.options {
                if k != "units" {
                    return Err(HookError::Bad { code: "unknown_option".into(), message: format!("the test core takes units=, not {k}=") });
                }
                out.push_str(&format!("{k}={v}\n"));
            }
            Ok(out.into_bytes())
        }
        fn render(&self, doc: &[u8], opts: &RenderOpts) -> Result<Rendered, HookError> {
            if !doc.starts_with(b"K2TC 1") {
                return Err(HookError::Unreadable { message: "not a K2TC 1 file".into() });
            }
            let (w, h) = size_of(opts.region.as_deref())?;
            let layers = opts.layers.join(",");
            match opts.format {
                RenderFormat::Svg => Ok(Rendered::Svg(format!(
                    "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" data-version=\"{}\" data-layers=\"{layers}\"></svg>",
                    opts.version
                ))),
                RenderFormat::Png => {
                    let img = image::RgbaImage::from_pixel(w, h, image::Rgba([255, 255, 255, 255]));
                    let mut out = std::io::Cursor::new(Vec::new());
                    image::DynamicImage::ImageRgba8(img)
                        .write_to(&mut out, image::ImageFormat::Png)
                        .map_err(|e| HookError::Unreadable { message: e.to_string() })?;
                    Ok(Rendered::Png(out.into_inner()))
                }
            }
        }
        fn renders(&self) -> bool {
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hooks_are_found_by_extension_only() {
        test_core::install();
        assert!(for_path("plans/a.k2tc").is_some());
        assert!(for_path("plans/A.K2TC").is_some(), "extensions match in any case");
        assert!(for_path("plans/a.md").is_none(), "no hook: an empty file");
        assert!(for_path("plans/.k2tc").is_none(), "a dotfile has no extension");
        assert!(rendered_types().contains(&".k2tc".to_string()));
    }

    #[test]
    fn the_test_core_is_deterministic() {
        let o = EmptyDocOpts { ext: "k2tc".into(), name: "a.k2tc".into(), options: [("units".to_string(), "mm".to_string())].into() };
        let a = test_core::TEST_CORE.empty_doc(&o).expect("empty doc");
        assert_eq!(a, test_core::TEST_CORE.empty_doc(&o).expect("again"));
        assert_eq!(a, b"K2TC 1 a.k2tc\nunits=mm\n");
        let bad = EmptyDocOpts { options: [("colour".to_string(), "red".to_string())].into(), ..o };
        assert!(matches!(test_core::TEST_CORE.empty_doc(&bad), Err(HookError::Bad { code, .. }) if code == "unknown_option"));
    }

    #[test]
    fn a_render_must_be_what_it_says() {
        assert!(check_rendered(&Rendered::Png(b"\x89PNG\r\n\x1a\nrest".to_vec())).is_ok());
        assert!(check_rendered(&Rendered::Png(b"GIF89a".to_vec())).is_err());
        assert!(check_rendered(&Rendered::Svg("<svg/>".into())).is_ok());
        assert!(check_rendered(&Rendered::Svg("hello".into())).is_err());
    }
}
