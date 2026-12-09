//! The pack's hooks for a host's document commands: a new empty drawing ([`empty_doc`]) and a
//! picture of a version ([`render`]). Plain functions of their inputs: no I/O, no clock, no
//! randomness, so the same inputs give the same bytes. Each refuses with a [`HookError`] of one
//! of three kinds: a bad request ([`HookError::Bad`], with a stable snake-case code), bytes that
//! don't read ([`HookError::Unreadable`]), or what the pack doesn't do
//! ([`HookError::Unsupported`]).

use std::collections::BTreeMap;

use k2_mpc_cad_model::draw::png;
use k2_mpc_cad_model::draw::render::RenderOpts;

use crate::error::CadError;
use crate::template::{EmptyDoc, NewLayer};

/// Why a hook refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookError {
    /// The request can't be met as asked: `code` is stable snake case (`unknown_option`,
    /// `bad_region`, `name_taken`, …), `message` says why and what to do.
    Bad { code: String, message: String },
    /// The bytes don't read as a drawing of this format.
    Unreadable { message: String },
    /// The pack doesn't do this (another file type, a binary DXF).
    Unsupported { message: String },
}

impl HookError {
    fn bad(code: &str, message: impl Into<String>) -> HookError {
        HookError::Bad {
            code: code.to_owned(),
            message: message.into(),
        }
    }
}

impl From<CadError> for HookError {
    /// A refusal by its code: a binary DXF is unsupported; a file that isn't code/value pairs, or
    /// is over the reader's bounds, is unreadable; any other is a bad request under the code's
    /// name.
    fn from(e: CadError) -> Self {
        let message = format!("{}; {}", e.why, e.next);
        match e.code.id {
            "DXF-E001" => HookError::Unsupported { message },
            "DXF-E002" | "DXF-E003" => HookError::Unreadable { message },
            _ => HookError::Bad {
                code: e.code.name.to_owned(),
                message,
            },
        }
    }
}

/// The options [`empty_doc`] takes.
pub const EMPTY_DOC_OPTIONS: [&str; 2] = ["units", "layers"];

/// A new, empty drawing for a file of extension `ext` named `name` (the name isn't written into
/// it), with `opts` from the host's `--opt k=v`:
/// - `units`: `mm`, `m`, `in`, `ft` or another unit word `drawing info` gives (default `mm`);
/// - `layers`: starting layers beside `0`, comma-separated, each `NAME[:COLOUR[:LTYPE]]`
///   (colour 1 to 255, default 7; linetype `Continuous` or `DASHED`; a layer name never holds a
///   comma or a colon).
///
/// Refuses an extension other than `dxf` (unsupported), a key it doesn't know
/// (`unknown_option`), and what [`crate::template::empty_doc`] refuses, by its code's name
/// (`usage`, `name_invalid`, `name_taken`, `table_entry_missing`).
pub fn empty_doc(
    ext: &str,
    name: &str,
    opts: &BTreeMap<String, String>,
) -> Result<Vec<u8>, HookError> {
    let _ = name;
    if !ext.eq_ignore_ascii_case("dxf") {
        return Err(HookError::Unsupported {
            message: format!("the CAD pack makes .dxf files, not .{ext}"),
        });
    }
    if let Some(k) = opts
        .keys()
        .find(|k| !EMPTY_DOC_OPTIONS.contains(&k.as_str()))
    {
        return Err(HookError::bad(
            "unknown_option",
            format!(
                "no option {k:?}; the options are {}",
                EMPTY_DOC_OPTIONS.join(", ")
            ),
        ));
    }
    let mut doc = EmptyDoc::new(opts.get("units").map_or("mm", String::as_str));
    if let Some(list) = opts.get("layers") {
        for entry in list.split(',').filter(|e| !e.trim().is_empty()) {
            let mut parts = entry.splitn(3, ':');
            let lname = parts.next().unwrap_or("").to_owned();
            let color = match parts.next() {
                None => 7,
                Some(c) => c.trim().parse::<i64>().map_err(|_| {
                    HookError::bad(
                        "usage",
                        format!("layer {lname:?}: its colour isn't a number from 1 to 255"),
                    )
                })?,
            };
            let ltype = parts.next().unwrap_or("Continuous").trim().to_owned();
            doc = doc.layer(NewLayer {
                name: lname,
                color,
                ltype,
            });
        }
    }
    Ok(crate::template::empty_doc(&doc)?)
}

/// What [`render`] makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderFormat {
    Png,
    Svg,
}

/// The options [`render`] takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderRequest {
    pub format: RenderFormat,
    /// `box:minX,minY,maxX,maxY` in the drawing's units; `None`: the whole drawing.
    pub region: Option<String>,
    /// Only these layers; empty: as the drawing shows them.
    pub layers: Vec<String>,
    /// The picture's longer side in pixels: 1 to [`RENDER_MAX_PX`].
    pub max_px: u32,
    /// The version pictured, for the caption only.
    pub version: u64,
}

impl RenderRequest {
    /// An SVG of the whole drawing, [`RENDER_DEFAULT_PX`] on its longer side.
    pub fn svg(version: u64) -> RenderRequest {
        RenderRequest {
            format: RenderFormat::Svg,
            region: None,
            layers: Vec::new(),
            max_px: RENDER_DEFAULT_PX,
            version,
        }
    }

    /// A PNG of the whole drawing, [`RENDER_DEFAULT_PX`] on its longer side.
    pub fn png(version: u64) -> RenderRequest {
        RenderRequest {
            format: RenderFormat::Png,
            ..RenderRequest::svg(version)
        }
    }
}

/// A picture's longer side by default, and at most.
pub const RENDER_DEFAULT_PX: u32 = 1600;
pub const RENDER_MAX_PX: u32 = 4096;
/// The largest picture [`render`] returns.
pub const RENDER_MAX_BYTES: usize = 16 << 20;

/// `box:minX,minY,maxX,maxY` as a window; `bad_region` otherwise.
fn region_of(r: &str) -> Result<[f64; 4], HookError> {
    let bad = || {
        HookError::bad(
            "bad_region",
            format!("{r:?} isn't box:minX,minY,maxX,maxY (four numbers, each min below its max)"),
        )
    };
    let nums: Vec<f64> = r
        .strip_prefix("box:")
        .ok_or_else(bad)?
        .split(',')
        .map(|x| x.trim().parse::<f64>().map_err(|_| bad()))
        .collect::<Result<_, _>>()?;
    match nums.as_slice() {
        [a, b, c, d] if [a, b, c, d].iter().all(|x| x.is_finite()) && a < c && b < d => {
            Ok([*a, *b, *c, *d])
        }
        _ => Err(bad()),
    }
}

/// A picture of the drawing `bytes` (a whole version) as asked: its model space, as `draw
/// page` resolves it, with the version in its caption; SVG by
/// [`k2_mpc_cad_model::draw::render::svg`] (its bytes start `<svg`), PNG by
/// [`k2_mpc_cad_model::draw::render::raster`] and [`k2_mpc_cad_model::draw::png::encode`] (RGB,
/// the same picture in pixels). Refuses a bad region (`bad_region`), a size outside 1 to
/// [`RENDER_MAX_PX`] (`bad_max_px`), a picture over [`RENDER_MAX_BYTES`] (`too_large`: ask for
/// a region, fewer layers or fewer pixels; a PNG is refused as soon as its encoding passes the
/// limit), and bytes that don't read.
pub fn render(bytes: &[u8], req: &RenderRequest) -> Result<Vec<u8>, HookError> {
    render_within(bytes, req, RENDER_MAX_BYTES)
}

/// [`render`] with a host's own byte limit, `max_bytes`, for the picture (`too_large` past it).
pub fn render_within(
    bytes: &[u8],
    req: &RenderRequest,
    max_bytes: usize,
) -> Result<Vec<u8>, HookError> {
    if req.max_px == 0 || req.max_px > RENDER_MAX_PX {
        return Err(HookError::bad(
            "bad_max_px",
            format!("max_px {} isn't 1 to {RENDER_MAX_PX}", req.max_px),
        ));
    }
    let region = req.region.as_deref().map(region_of).transpose()?;
    let opts = RenderOpts {
        region,
        layers: (!req.layers.is_empty()).then(|| req.layers.clone()),
        width: req.max_px,
        long_side: true,
        caption: Some(format!("version {}", req.version)),
    };
    let too_large = |what: String| {
        HookError::bad(
            "too_large",
            format!("{what}, over {max_bytes}: ask for a region, fewer layers or a smaller max_px"),
        )
    };
    match req.format {
        RenderFormat::Png => {
            let img = crate::draw::view_raster(bytes, &opts)?;
            png::encode(&img, max_bytes).map_err(|_| {
                too_large(format!(
                    "the picture ({} by {} pixels) is more bytes",
                    img.width(),
                    img.height()
                ))
            })
        }
        RenderFormat::Svg => {
            let svg = crate::draw::view_svg(bytes, &opts)?;
            if svg.len() > max_bytes {
                return Err(too_large(format!("the picture is {} bytes", svg.len())));
            }
            Ok(svg.into_bytes())
        }
    }
}
