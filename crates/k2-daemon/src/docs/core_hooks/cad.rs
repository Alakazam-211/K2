//! The CAD core's hooks (`.dxf`, 0.47.1): K2's adapter over K2 Cores'
//! std-only functions, `k2_mpc_dxf::hooks::{empty_doc, render}` (k2-mpc-cad
//! main 8caa34f, to be vendored as v0.5.0).
//!
//! - `doc new plan.dxf [--opt units=mm] [--opt layers=WALLS:1,DOORS]`: the
//!   pack's template (DXF 2018, the units, layer `0` and the starting
//!   layers; deterministic). Its options are `units` and `layers`; any other
//!   is its `unknown_option` (400).
//! - `doc view plan.dxf --out view.svg [--region box:…] [--layers …]`: the
//!   pack's `draw::view_svg` of model space. **SVG only for now**: the pack
//!   has no rasterizer yet, so [`CoreHooks::render_formats`] is SVG and a
//!   `.png` is refused before the render with plain words
//!   (`render_format_unsupported`: "plan.dxf renders as SVG for now").
//!
//! The pack's refusals map one to one: `Bad{code,message}` (400, exit 2),
//! `Unreadable{message}` (422, exit 4); its `Unsupported{message}` is ours
//! `Unsupported` for a format it doesn't draw, else `Unreadable` with its
//! message (a binary DXF).
//!
//! With the `cad-hooks` feature this compiles against the vendored pack and
//! is listed in `BUILT_IN`. Without it (until the vendor bump), tests build
//! it against [`pack`], a stand-in with the pack's exact names and shapes.

use super::{CoreHooks, EmptyDocOpts, HookError, RenderFormat, RenderOpts, Rendered};

#[cfg(feature = "cad-hooks")]
use k2_mpc_dxf::hooks as pack;

/// A stand-in for `k2_mpc_dxf::hooks` with its names and signatures (the
/// pack's own tests pin its output; these pin the adapter around it).
#[cfg(not(feature = "cad-hooks"))]
pub mod pack {
    use std::collections::BTreeMap;

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum HookError {
        Bad { code: String, message: String },
        Unreadable { message: String },
        Unsupported { message: String },
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum RenderFormat {
        Png,
        Svg,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct RenderRequest {
        pub format: RenderFormat,
        pub region: Option<String>,
        pub layers: Vec<String>,
        pub max_px: u32,
        pub version: u64,
    }

    pub const EMPTY_DOC_OPTIONS: [&str; 2] = ["units", "layers"];

    pub fn empty_doc(ext: &str, name: &str, opts: &BTreeMap<String, String>) -> Result<Vec<u8>, HookError> {
        let _ = name;
        if !ext.eq_ignore_ascii_case("dxf") {
            return Err(HookError::Unsupported { message: format!("the CAD pack makes .dxf files, not .{ext}") });
        }
        if let Some(k) = opts.keys().find(|k| !EMPTY_DOC_OPTIONS.contains(&k.as_str())) {
            return Err(HookError::Bad { code: "unknown_option".into(), message: format!("no option {k:?}") });
        }
        let units = opts.get("units").map_or("mm", String::as_str);
        Ok(format!("0\nSECTION\n2\nHEADER\n9\n$INSUNITS\n70\n{units}\n0\nENDSEC\n0\nEOF\n").into_bytes())
    }

    pub fn render(bytes: &[u8], req: &RenderRequest) -> Result<Vec<u8>, HookError> {
        if !bytes.windows(7).any(|w| w == b"SECTION") {
            return Err(HookError::Unreadable { message: "not code/value pairs".into() });
        }
        if req.max_px == 0 || req.max_px > 4096 {
            return Err(HookError::Bad { code: "bad_max_px".into(), message: format!("max_px {}", req.max_px) });
        }
        if let Some(r) = &req.region {
            if !r.starts_with("box:") {
                return Err(HookError::Bad { code: "bad_region".into(), message: format!("{r:?}") });
            }
        }
        if req.format == RenderFormat::Png {
            return Err(HookError::Unsupported { message: "the CAD pack renders SVG; PNG waits for a rasterizer".into() });
        }
        Ok(format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" data-version=\"{}\" data-region=\"{}\" data-layers=\"{}\"></svg>",
            req.version,
            req.region.as_deref().unwrap_or(""),
            req.layers.join(",")
        )
        .into_bytes())
    }
}

/// The CAD core's hooks.
pub struct Cad;

/// The one instance `BUILT_IN` lists.
pub static CAD: Cad = Cad;

/// The pack's refusal as ours (`asked`: the format a render asked for).
fn error_of(e: pack::HookError, asked: Option<RenderFormat>) -> HookError {
    match e {
        pack::HookError::Bad { code, message } => HookError::Bad { code, message },
        pack::HookError::Unreadable { message } => HookError::Unreadable { message },
        pack::HookError::Unsupported { .. } if asked.is_some_and(|f| !CAD.render_formats().contains(&f)) => HookError::Unsupported,
        pack::HookError::Unsupported { message } => HookError::Unreadable { message },
    }
}

fn format_of(f: RenderFormat) -> pack::RenderFormat {
    match f {
        RenderFormat::Png => pack::RenderFormat::Png,
        RenderFormat::Svg => pack::RenderFormat::Svg,
    }
}

impl CoreHooks for Cad {
    fn core(&self) -> &'static str {
        k2_core::docs_cores::CAD
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["dxf"]
    }

    fn empty_doc(&self, opts: &EmptyDocOpts) -> Result<Vec<u8>, HookError> {
        pack::empty_doc(&opts.ext, &opts.name, &opts.options).map_err(|e| error_of(e, None))
    }

    fn render(&self, doc: &[u8], opts: &RenderOpts) -> Result<Rendered, HookError> {
        let req = pack::RenderRequest {
            format: format_of(opts.format),
            region: opts.region.clone(),
            layers: opts.layers.clone(),
            max_px: opts.max_px,
            version: opts.version,
        };
        let bytes = pack::render(doc, &req).map_err(|e| error_of(e, Some(opts.format)))?;
        match opts.format {
            RenderFormat::Png => Ok(Rendered::Png(bytes)),
            RenderFormat::Svg => String::from_utf8(bytes)
                .map(Rendered::Svg)
                .map_err(|_| HookError::Unreadable { message: "the CAD pack's SVG isn't UTF-8".into() }),
        }
    }

    fn renders(&self) -> bool {
        true
    }

    /// SVG only until the pack has a rasterizer.
    fn render_formats(&self) -> &'static [RenderFormat] {
        &[RenderFormat::Svg]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn new_opts(options: &[(&str, &str)]) -> EmptyDocOpts {
        EmptyDocOpts {
            ext: "dxf".into(),
            name: "plan.dxf".into(),
            options: options.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<BTreeMap<_, _>>(),
        }
    }

    fn view(format: RenderFormat, region: Option<&str>) -> RenderOpts {
        RenderOpts { format, region: region.map(str::to_string), layers: vec!["WALLS".into()], max_px: 800, version: 7 }
    }

    #[test]
    fn it_serves_dxf_for_the_cad_core_and_draws_svg_only() {
        assert_eq!((CAD.core(), CAD.extensions()), (k2_core::docs_cores::CAD, &["dxf"][..]));
        assert!(CAD.renders());
        assert_eq!(CAD.render_formats(), &[RenderFormat::Svg], "PNG waits for the pack's rasterizer");
    }

    #[test]
    fn a_new_drawing_is_the_packs_and_deterministic() {
        let a = CAD.empty_doc(&new_opts(&[("units", "m")])).expect("an empty drawing");
        assert_eq!(a, CAD.empty_doc(&new_opts(&[("units", "m")])).expect("again"), "deterministic");
        let text = String::from_utf8(a).expect("a DXF is text");
        assert!(text.contains("SECTION") && text.trim_end().ends_with("EOF"), "a DXF: {text}");
        match CAD.empty_doc(&new_opts(&[("colour", "red")])) {
            Err(HookError::Bad { code, .. }) => assert_eq!(code, "unknown_option"),
            other => panic!("an option the pack doesn't take: {other:?}"),
        }
    }

    #[test]
    fn a_render_is_the_packs_svg_and_png_is_ours_unsupported() {
        let doc = CAD.empty_doc(&new_opts(&[])).expect("an empty drawing");
        let svg = CAD.render(&doc, &view(RenderFormat::Svg, Some("box:0,0,10,5"))).expect("an SVG");
        assert!(super::super::check_rendered(&svg).is_ok(), "{svg:?}");
        assert!(matches!(&svg, Rendered::Svg(s) if s.starts_with("<svg")), "{svg:?}");
        assert_eq!(CAD.render(&doc, &view(RenderFormat::Png, None)), Err(HookError::Unsupported), "PNG: the format refusal, not a crash");
        match CAD.render(&doc, &view(RenderFormat::Svg, Some("page 3"))) {
            Err(HookError::Bad { code, .. }) => assert_eq!(code, "bad_region"),
            other => panic!("a region the pack doesn't take: {other:?}"),
        }
        match CAD.render(b"not a drawing", &view(RenderFormat::Svg, None)) {
            Err(HookError::Unreadable { .. }) => {}
            other => panic!("bytes that don't read: {other:?}"),
        }
    }

    #[test]
    fn the_packs_refusals_map_one_to_one() {
        let bad = pack::HookError::Bad { code: "name_taken".into(), message: "m".into() };
        assert_eq!(error_of(bad, None), HookError::Bad { code: "name_taken".into(), message: "m".into() });
        assert_eq!(error_of(pack::HookError::Unreadable { message: "m".into() }, None), HookError::Unreadable { message: "m".into() });
        let uns = || pack::HookError::Unsupported { message: "binary DXF".into() };
        assert_eq!(error_of(uns(), Some(RenderFormat::Png)), HookError::Unsupported, "a format it doesn't draw");
        assert_eq!(error_of(uns(), Some(RenderFormat::Svg)), HookError::Unreadable { message: "binary DXF".into() }, "a file it can't draw");
        assert_eq!(error_of(uns(), None), HookError::Unreadable { message: "binary DXF".into() });
    }
}
