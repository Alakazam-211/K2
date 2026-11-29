//! Image transforms for the storage door (`/render/image`, PRD §10).
//!
//! Supabase Storage renders through imgproxy; this is the same contract
//! in the daemon, with the pure-Rust `image` crate:
//!
//! ```text
//! GET|HEAD /storage/v1/render/image/public/<bucket>/<path>?width=&height=&resize=&quality=&format=
//! GET|HEAD /storage/v1/render/image/authenticated/<bucket>/<path>?…   as the caller (the object's RLS)
//! GET|HEAD /storage/v1/render/image/sign/<bucket>/<path>?token=       the token's own transform
//! ```
//!
//! **The options** are storage-api v1.98.5's (`transformationOptionsSchema`),
//! checked in its order with its words: `width`, `height` (integers,
//! `>= 0`; 0 is "not given"; clamped to 1..[`MAX_DIM`]), `resize`
//! (`cover` default, `contain`, `fill`), `quality` (20..100, default 80,
//! JPEG only), `format` (`origin`, `webp`; `avif` is refused, see below),
//! `gravity` with `x_offset`/`y_offset` (`fp` needs both in 0..1).
//!
//! **The geometry** is imgproxy's: `cover` scales to cover the box and
//! crops by gravity (centre by default), `contain` scales to fit inside it,
//! `fill` stretches to it; with one side given the other follows the
//! source's aspect. Nothing is enlarged (imgproxy's `enlarge: false`): a
//! box bigger than the source shrinks to the source's scale, keeping its
//! own aspect. EXIF orientation is applied first, as imgproxy does.
//!
//! **Output**: the source's own format (JPEG at `quality`, PNG, WebP, GIF;
//! BMP, TIFF and ICO sources come out as PNG), or WebP when
//! `format=webp` (the `image` crate's WebP encoder is lossless, so
//! `quality` doesn't apply to it). A GIF's first frame only (imgproxy's
//! default `IMGPROXY_MAX_ANIMATION_FRAMES=1`).
//!
//! **What isn't done**, each a clear refusal and never the full image
//! served as if it were the rendering: `format=avif` and `gravity=sm`
//! (K2's `NotSupported`), and sources the crate can't read (HEIC, AVIF,
//! SVG, RAW, a non-image): storage-api's own "The source image is invalid
//! or unsupported for rendering".
//!
//! **Caps** ([`MAX_SRC_BYTES`], [`MAX_SRC_PIXELS`], Supabase's own
//! published limits, and [`MAX_DECODE_BYTES`] for the decoded pixels):
//! checked from the file size and the image header before anything is
//! decoded; width and height are each at most 65536 too. A GIF's first
//! frame only is ever decoded. The resize works in at most
//! [`MAX_WORK_BYTES`] (past it, an area-average downscale that needs no
//! working copy), so one render holds at most about 512 MiB. Decoding,
//! resizing and encoding run in `spawn_blocking`, at most [`render_slots`]
//! at once ([`in_slot`]); a request that can't get a slot within
//! [`PERMIT_WAIT`] is storage-api's "Too many requests", and one whose
//! rendering takes longer than [`RENDER_TIMEOUT`] is refused (504) while
//! the render keeps its slot until it ends.
//!
//! **Only stored objects** are read: the door hands this module an object
//! version's bytes after its own access check; nothing here fetches a URL.
//!
//! **The cache**: each rendering is kept beside its object version
//! (`ByteStore::render_dir`), named by [`cache_key`] (the normalised
//! options). Versions are write-once, so a cached rendering is never
//! stale, and it is deleted with the version's bytes. At most
//! [`MAX_RENDERS_PER_VERSION`] are kept per version and only while the
//! disk guard allows: past that a rendering is served, not kept.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::storage_bytes::{hex, ByteStore};
use super::storage_err::{SResult, StorageError};

/// The largest width or height asked for (Supabase's published limit,
/// `IMAGE_TRANSFORMATION_LIMIT_MAX_SIZE`).
pub const MAX_DIM: u32 = 2500;
/// imgproxy's default quality (`IMGPROXY_QUALITY`).
pub const DEFAULT_QUALITY: u8 = 80;
/// The largest source file rendered (Supabase: 25 MB).
pub const MAX_SRC_BYTES: u64 = 25 * 1024 * 1024;
/// The largest source resolution rendered (Supabase: 50 MP).
pub const MAX_SRC_PIXELS: u64 = 50_000_000;
/// Renderings kept per object version; more are served, not kept.
pub const MAX_RENDERS_PER_VERSION: usize = 24;
/// How long a request waits for a render slot.
pub const PERMIT_WAIT: Duration = Duration::from_secs(15);
/// The decoded pixels of one source at most (from the header, before
/// decoding): a 50 MP RGBA picture fits, a 16-bit one that size doesn't.
pub const MAX_DECODE_BYTES: u64 = 256 * 1024 * 1024;
/// The resize's working copy at most (the `image` crate resizes through
/// an f32 RGBA copy of `source width x new height`); past it the render
/// downscales by area average, which needs none.
pub const MAX_WORK_BYTES: u64 = 256 * 1024 * 1024;
/// How long a request waits for its rendering once it has a slot.
pub const RENDER_TIMEOUT: Duration = Duration::from_secs(30);

// ── storage-api's words ──────────────────────────────────────────────

pub const MSG_INVALID_SOURCE: &str = "The source image is invalid or unsupported for rendering";
pub const MSG_TOO_MANY_PIXELS: &str = "The source image resolution is too large to process";
pub const MSG_TOO_BIG_FILE: &str = "The source image file is too large to process";
pub const MSG_CONTENT_ENCODED: &str = "Cannot transform a content-encoded object";
pub const MSG_TIMEOUT: &str = "The image took too long to render";

/// storage-api's `ImageProcessingError(status, message)`: code
/// `InvalidRequest` below 500, `InternalError` from 500.
pub fn processing(status: u16, message: &str) -> StorageError {
    let code = if status > 499 { "InternalError" } else { "InvalidRequest" };
    StorageError::new(status, code, code, message)
}

// ── the options ──────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resize {
    Cover,
    Contain,
    Fill,
}

impl Resize {
    fn parse(s: &str) -> Option<Resize> {
        match s {
            "cover" => Some(Resize::Cover),
            "contain" => Some(Resize::Contain),
            "fill" => Some(Resize::Fill),
            _ => None,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Resize::Cover => "cover",
            Resize::Contain => "contain",
            Resize::Fill => "fill",
        }
    }
    /// imgproxy's `resizing_type` (storage-api's `formatResizeType`).
    fn imgproxy(self) -> &'static str {
        match self {
            Resize::Cover => "fill",
            Resize::Contain => "fit",
            Resize::Fill => "force",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutFormat {
    Origin,
    Webp,
    Avif,
}

impl OutFormat {
    fn parse(s: &str) -> Option<OutFormat> {
        match s {
            "origin" => Some(OutFormat::Origin),
            "webp" => Some(OutFormat::Webp),
            "avif" => Some(OutFormat::Avif),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            OutFormat::Origin => "origin",
            OutFormat::Webp => "webp",
            OutFormat::Avif => "avif",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gravity {
    North,
    South,
    East,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
    Center,
    Smart,
    FocusPoint,
}

impl Gravity {
    const ALL: [(&'static str, Gravity); 11] = [
        ("no", Gravity::North),
        ("so", Gravity::South),
        ("ea", Gravity::East),
        ("we", Gravity::West),
        ("noea", Gravity::NorthEast),
        ("nowe", Gravity::NorthWest),
        ("soea", Gravity::SouthEast),
        ("sowe", Gravity::SouthWest),
        ("ce", Gravity::Center),
        ("sm", Gravity::Smart),
        ("fp", Gravity::FocusPoint),
    ];
    fn parse(s: &str) -> Option<Gravity> {
        Self::ALL.iter().find(|(n, _)| *n == s).map(|(_, g)| *g)
    }
    fn name(self) -> &'static str {
        Self::ALL.iter().find(|(_, g)| *g == self).map(|(n, _)| *n).unwrap_or("ce")
    }
}

/// One transform. `width`/`height` 0 = not given (storage-api treats 0
/// as absent).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Transform {
    pub width: u32,
    pub height: u32,
    pub resize: Option<Resize>,
    pub format: Option<OutFormat>,
    pub quality: Option<u8>,
    pub gravity: Option<Gravity>,
    pub x_offset: Option<f64>,
    pub y_offset: Option<f64>,
}

/// Where the options come from, for the error's words (fastify's
/// `querystring/width must be integer`, `body/transform/width …`).
enum Src<'a> {
    Query(&'a HashMap<String, String>),
    Body(&'a Map<String, Value>),
}

impl Src<'_> {
    fn prefix(&self) -> &'static str {
        match self {
            Src::Query(_) => "querystring",
            Src::Body(_) => "body/transform",
        }
    }

    fn bad(&self, key: &str, what: &str) -> StorageError {
        StorageError::invalid_request(format!("{}/{key} {what}", self.prefix()))
    }

    /// An integer, coerced from a string as fastify's validator does.
    fn int(&self, key: &str) -> SResult<Option<i64>> {
        let bad = || self.bad(key, "must be integer");
        match self {
            Src::Query(q) => match q.get(key) {
                None => Ok(None),
                Some(v) => int_text(v).map(Some).ok_or_else(bad),
            },
            Src::Body(m) => match m.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::Number(n)) => match n.as_i64() {
                    Some(i) => Ok(Some(i)),
                    None => n.as_f64().filter(|f| f.is_finite() && f.fract() == 0.0 && f.abs() < 9.0e15).map(|f| Some(f as i64)).ok_or_else(bad),
                },
                Some(Value::String(s)) => int_text(s).map(Some).ok_or_else(bad),
                Some(_) => Err(bad()),
            },
        }
    }

    fn num(&self, key: &str) -> SResult<Option<f64>> {
        let bad = || self.bad(key, "must be number");
        match self {
            Src::Query(q) => match q.get(key) {
                None => Ok(None),
                Some(v) => v.trim().parse::<f64>().ok().filter(|f| f.is_finite()).map(Some).ok_or_else(bad),
            },
            Src::Body(m) => match m.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::Number(n)) => n.as_f64().filter(|f| f.is_finite()).map(Some).ok_or_else(bad),
                Some(Value::String(s)) => s.trim().parse::<f64>().ok().filter(|f| f.is_finite()).map(Some).ok_or_else(bad),
                Some(_) => Err(bad()),
            },
        }
    }

    fn text(&self, key: &str) -> SResult<Option<String>> {
        match self {
            Src::Query(q) => Ok(q.get(key).cloned()),
            Src::Body(m) => match m.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(s)) => Ok(Some(s.clone())),
                Some(Value::Number(n)) => Ok(Some(n.to_string())),
                Some(Value::Bool(b)) => Ok(Some(b.to_string())),
                Some(_) => Err(self.bad(key, "must be string")),
            },
        }
    }
}

/// `"100"` → 100; `"1.5"`, `"x"` → None.
fn int_text(s: &str) -> Option<i64> {
    let t = s.trim();
    if let Ok(i) = t.parse::<i64>() {
        return Some(i);
    }
    t.parse::<f64>().ok().filter(|f| f.is_finite() && f.fract() == 0.0 && f.abs() < 9.0e15).map(|f| f as i64)
}

impl Transform {
    /// The options from a render request's query.
    pub fn from_query(q: &HashMap<String, String>) -> SResult<Transform> {
        Self::from_src(&Src::Query(q))
    }

    /// The options from `createSignedUrl`'s `transform` body field.
    pub fn from_body(m: &Map<String, Value>) -> SResult<Transform> {
        Self::from_src(&Src::Body(m))
    }

    /// storage-api's schema, in its property order (the first failure is
    /// the answer, as fastify reports it).
    fn from_src(src: &Src<'_>) -> SResult<Transform> {
        let mut t = Transform::default();
        let dim = |key: &str| -> SResult<u32> {
            match src.int(key)? {
                None => Ok(0),
                Some(i) if i < 0 => Err(src.bad(key, "must be >= 0")),
                Some(i) => Ok(u32::try_from(i).unwrap_or(u32::MAX)),
            }
        };
        t.height = dim("height")?;
        t.width = dim("width")?;
        let allowed = |key: &str| src.bad(key, "must be equal to one of the allowed values");
        if let Some(r) = src.text("resize")? {
            t.resize = Some(Resize::parse(&r).ok_or_else(|| allowed("resize"))?);
        }
        if let Some(f) = src.text("format")? {
            t.format = Some(OutFormat::parse(&f).ok_or_else(|| allowed("format"))?);
        }
        if let Some(q) = src.int("quality")? {
            if q < 20 {
                return Err(src.bad("quality", "must be >= 20"));
            }
            if q > 100 {
                return Err(src.bad("quality", "must be <= 100"));
            }
            t.quality = Some(q as u8);
        }
        if let Some(g) = src.text("gravity")? {
            t.gravity = Some(Gravity::parse(&g).ok_or_else(|| allowed("gravity"))?);
        }
        t.x_offset = src.num("x_offset")?;
        t.y_offset = src.num("y_offset")?;
        if t.gravity == Some(Gravity::FocusPoint) {
            for (key, v) in [("x_offset", t.x_offset), ("y_offset", t.y_offset)] {
                match v {
                    None => return Err(StorageError::invalid_request(format!("{} must have required property '{key}'", src.prefix()))),
                    Some(f) if f < 0.0 => return Err(src.bad(key, "must be >= 0")),
                    Some(f) if f > 1.0 => return Err(src.bad(key, "must be <= 1")),
                    Some(_) => {}
                }
            }
        }
        Ok(t)
    }

    /// The asked width and height, clamped (0 stays "not given").
    pub fn dims(&self) -> (u32, u32) {
        let c = |v: u32| if v == 0 { 0 } else { v.clamp(1, MAX_DIM) };
        (c(self.width), c(self.height))
    }

    pub fn resize_or_default(&self) -> Resize {
        self.resize.unwrap_or(Resize::Cover)
    }

    pub fn quality_or_default(&self) -> u8 {
        self.quality.unwrap_or(DEFAULT_QUALITY)
    }

    /// storage-api's `applyTransformation`: imgproxy's segments
    /// (`keep_original` false: the `X-Transformations` header) or the
    /// signed token's string (`keep_original` true: `resize:<name>`).
    /// `format` is never in the token's string (it has its own claim).
    pub fn segments(&self, keep_original: bool) -> Vec<String> {
        let mut out = Vec::new();
        let (w, h) = self.dims();
        if h > 0 {
            out.push(format!("height:{h}"));
        }
        if w > 0 {
            out.push(format!("width:{w}"));
        }
        if w > 0 || h > 0 {
            if keep_original {
                out.push(format!("resize:{}", self.resize_or_default().name()));
            } else {
                out.push(format!("resizing_type:{}", self.resize_or_default().imgproxy()));
            }
        }
        if let Some(q) = self.quality {
            out.push(format!("quality:{q}"));
        }
        if !keep_original {
            if let Some(f) = self.format.filter(|f| *f != OutFormat::Origin) {
                out.push(format!("format:{}", f.name()));
            }
        }
        match self.gravity {
            None => {}
            Some(Gravity::Smart) => out.push("gravity:sm".into()),
            Some(Gravity::FocusPoint) => {
                out.push(format!("gravity:fp:{}:{}", self.x_offset.unwrap_or(0.5), self.y_offset.unwrap_or(0.5)));
            }
            Some(g) if self.x_offset.is_none() && self.y_offset.is_none() => out.push(format!("gravity:{}", g.name())),
            Some(g) => out.push(format!("gravity:{}:{}:{}", g.name(), self.x_offset.unwrap_or(0.0), self.y_offset.unwrap_or(0.0))),
        }
        out
    }

    /// The signed token's claims: `(transformations, format)`, as
    /// storage-api's `getSignedURL` makes them.
    pub fn token_claims(&self) -> (Option<String>, Option<String>) {
        let t = self.segments(true).join(",");
        ((!t.is_empty()).then_some(t), self.format.map(|f| f.name().to_string()))
    }

    /// Back from a token (storage-api's `setTransformationsFromString`,
    /// with the `format` claim restored). Lenient as theirs: unknown or
    /// empty parts are skipped. The values were checked when signed.
    pub fn from_token(transformations: &str, format: Option<&str>) -> Transform {
        let mut t = Transform::default();
        for part in transformations.split(',') {
            let mut it = part.split(':');
            let (Some(name), Some(value)) = (it.next(), it.next()) else { continue };
            if value.is_empty() {
                continue;
            }
            let (xo, yo) = (it.next(), it.next());
            match name {
                "height" => t.height = int_text(value).map_or(0, |v| u32::try_from(v.max(0)).unwrap_or(u32::MAX)),
                "width" => t.width = int_text(value).map_or(0, |v| u32::try_from(v.max(0)).unwrap_or(u32::MAX)),
                "resize" => t.resize = Resize::parse(value),
                "format" => t.format = OutFormat::parse(value),
                "quality" => t.quality = int_text(value).map(|q| q.clamp(20, 100) as u8),
                "gravity" => {
                    t.gravity = Gravity::parse(value);
                    t.x_offset = xo.and_then(|x| x.parse::<f64>().ok()).filter(|f| f.is_finite());
                    t.y_offset = yo.and_then(|y| y.parse::<f64>().ok()).filter(|f| f.is_finite());
                }
                _ => {}
            }
        }
        if let Some(f) = format.and_then(OutFormat::parse) {
            t.format = Some(f);
        }
        t
    }

    /// What this door can't render: refused before any work, by name.
    pub fn check_supported(&self) -> SResult<()> {
        if self.format == Some(OutFormat::Avif) {
            return Err(StorageError::unsupported("AVIF output (format=avif)"));
        }
        if self.gravity == Some(Gravity::Smart) {
            return Err(StorageError::unsupported("smart gravity (gravity=sm)"));
        }
        Ok(())
    }

    /// `Vary: Accept` goes out unless the format is pinned to `origin`
    /// (storage-api's `formatFollowsAccept`).
    pub fn follows_accept(&self) -> bool {
        self.format != Some(OutFormat::Origin)
    }
}

// ── the geometry ─────────────────────────────────────────────────────

/// Resize to `scaled`, then crop `(x, y, w, h)` out of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    pub scaled: (u32, u32),
    pub crop: Option<(u32, u32, u32, u32)>,
}

fn scale(src: (u32, u32), sx: f64, sy: f64) -> (u32, u32) {
    let r = |v: u32, s: f64| ((v as f64 * s).round() as u32).max(1);
    (r(src.0, sx), r(src.1, sy))
}

/// imgproxy's geometry for a source of `src` (after EXIF orientation).
pub fn plan(src: (u32, u32), t: &Transform) -> Plan {
    let src = (src.0.max(1), src.1.max(1));
    let (tw, th) = t.dims();
    if tw == 0 && th == 0 {
        return Plan { scaled: src, crop: None };
    }
    let wr = tw as f64 / src.0 as f64;
    let hr = th as f64 / src.1 as f64;
    if tw == 0 || th == 0 {
        // One side given: the other follows the source's aspect, whatever
        // the resize mode.
        let s = (if tw > 0 { wr } else { hr }).min(1.0);
        return Plan { scaled: scale(src, s, s), crop: None };
    }
    match t.resize_or_default() {
        Resize::Contain => {
            let s = wr.min(hr).min(1.0);
            Plan { scaled: scale(src, s, s), crop: None }
        }
        Resize::Fill => {
            // No side is enlarged: the box keeps its aspect and shrinks
            // until the larger scale is 1.
            let m = wr.max(hr);
            let (sx, sy) = if m > 1.0 { (wr / m, hr / m) } else { (wr, hr) };
            Plan { scaled: scale(src, sx, sy), crop: None }
        }
        Resize::Cover => {
            let s = wr.max(hr);
            let (s, bw, bh) = if s > 1.0 { (1.0, tw as f64 / s, th as f64 / s) } else { (s, tw as f64, th as f64) };
            let scaled = scale(src, s, s);
            let bw = (bw.round() as u32).clamp(1, scaled.0);
            let bh = (bh.round() as u32).clamp(1, scaled.1);
            if (bw, bh) == scaled {
                return Plan { scaled, crop: None };
            }
            let (x, y) = position(scaled, (bw, bh), t);
            Plan { scaled, crop: Some((x, y, bw, bh)) }
        }
    }
}

/// imgproxy's `calcPosition`: where an `inner` box sits in `outer`.
/// Offsets under 1 are a share of the outer side, 1 and over are pixels.
fn position(outer: (u32, u32), inner: (u32, u32), t: &Transform) -> (u32, u32) {
    let (w, h) = (outer.0 as i64, outer.1 as i64);
    let (iw, ih) = (inner.0 as i64, inner.1 as i64);
    let g = t.gravity.unwrap_or(Gravity::Center);
    let (left, top) = if g == Gravity::FocusPoint {
        let px = (t.x_offset.unwrap_or(0.5) * w as f64).round() as i64;
        let py = (t.y_offset.unwrap_or(0.5) * h as f64).round() as i64;
        (px - iw / 2, py - ih / 2)
    } else {
        let off = |o: Option<f64>, side: i64| -> i64 {
            match o {
                None => 0,
                Some(v) if v.abs() < 1.0 => (v * side as f64).round() as i64,
                Some(v) => v.round() as i64,
            }
        };
        let (ox, oy) = (off(t.x_offset, w), off(t.y_offset, h));
        let mut left = (w - iw + 1) / 2 + ox;
        let mut top = (h - ih + 1) / 2 + oy;
        if matches!(g, Gravity::North | Gravity::NorthEast | Gravity::NorthWest) {
            top = oy;
        }
        if matches!(g, Gravity::East | Gravity::NorthEast | Gravity::SouthEast) {
            left = w - iw - ox;
        }
        if matches!(g, Gravity::South | Gravity::SouthEast | Gravity::SouthWest) {
            top = h - ih - oy;
        }
        if matches!(g, Gravity::West | Gravity::NorthWest | Gravity::SouthWest) {
            left = ox;
        }
        (left, top)
    };
    (left.clamp(0, (w - iw).max(0)) as u32, top.clamp(0, (h - ih).max(0)) as u32)
}

// ── decode, resize, encode ───────────────────────────────────────────

/// A finished rendering.
#[derive(Debug)]
pub struct Rendered {
    pub bytes: Vec<u8>,
    pub format: ImageFormat,
}

impl Rendered {
    pub fn mime(&self) -> &'static str {
        self.format.to_mime_type()
    }
}

/// The formats read here (the `image` features k2-daemon builds with).
fn readable(f: ImageFormat) -> bool {
    matches!(f, ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP | ImageFormat::Gif | ImageFormat::Bmp | ImageFormat::Tiff | ImageFormat::Ico)
}

/// The output format for a source format and the asked `format`.
pub fn out_format(src: ImageFormat, t: &Transform) -> ImageFormat {
    if t.format == Some(OutFormat::Webp) {
        return ImageFormat::WebP;
    }
    match src {
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP | ImageFormat::Gif => src,
        _ => ImageFormat::Png,
    }
}

fn decode_error(e: &image::ImageError) -> StorageError {
    match e {
        image::ImageError::Limits(_) => processing(400, MSG_TOO_MANY_PIXELS),
        _ => processing(400, MSG_INVALID_SOURCE),
    }
}

/// The source's format and stored size (before EXIF orientation) from
/// its header, without decoding it: `None` when it isn't an image this
/// door reads.
pub fn probe(src: &[u8]) -> Option<(ImageFormat, (u32, u32))> {
    let reader = ImageReader::new(Cursor::new(src)).with_guessed_format().ok()?;
    let fmt = reader.format().filter(|f| readable(*f))?;
    let dims = reader.into_dimensions().ok()?;
    Some((fmt, dims))
}

/// Render `src` (the object's bytes) with `t`. Blocking: call it from
/// `spawn_blocking`, holding a render slot ([`in_slot`]).
pub fn render(src: &[u8], t: &Transform) -> SResult<Rendered> {
    t.check_supported()?;
    if src.len() as u64 > MAX_SRC_BYTES {
        return Err(processing(400, MSG_TOO_BIG_FILE));
    }
    let mut reader = ImageReader::new(Cursor::new(src)).with_guessed_format().map_err(|_| processing(400, MSG_INVALID_SOURCE))?;
    let fmt = reader.format().filter(|f| readable(*f)).ok_or_else(|| processing(400, MSG_INVALID_SOURCE))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(1 << 16);
    limits.max_image_height = Some(1 << 16);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|e| decode_error(&e))?;
    let (w, h) = decoder.dimensions();
    // The pixel and memory caps from the header, before a byte is decoded.
    if u64::from(w) * u64::from(h) > MAX_SRC_PIXELS || decoder.total_bytes() > MAX_DECODE_BYTES {
        return Err(processing(400, MSG_TOO_MANY_PIXELS));
    }
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| decode_error(&e))?;
    img.apply_orientation(orientation);
    let p = plan((img.width(), img.height()), t);
    if p.scaled != (img.width(), img.height()) {
        img = if fits_work((img.width(), img.height()), p.scaled) {
            img.resize_exact(p.scaled.0, p.scaled.1, FilterType::Lanczos3)
        } else {
            img.thumbnail_exact(p.scaled.0, p.scaled.1)
        };
    }
    if let Some((x, y, cw, ch)) = p.crop {
        img = img.crop_imm(x, y, cw, ch);
    }
    let out_fmt = out_format(fmt, t);
    let mut bytes = Vec::new();
    let written = match out_fmt {
        ImageFormat::Jpeg => img.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, t.quality_or_default())),
        other => img.write_to(Cursor::new(&mut bytes), other),
    };
    written.map_err(|e| {
        k2_core::log_debug!("[storage] render encode: {e}");
        processing(500, "Internal error")
    })?;
    Ok(Rendered { bytes, format: out_fmt })
}

/// Does a Lanczos resize from `src` to `scaled` fit [`MAX_WORK_BYTES`]?
/// (`image` resizes height first into an f32 RGBA copy of
/// `src width x scaled height`, 16 bytes a pixel.)
pub fn fits_work(src: (u32, u32), scaled: (u32, u32)) -> bool {
    u64::from(src.0) * u64::from(scaled.1) * 16 <= MAX_WORK_BYTES
}

// ── slots ────────────────────────────────────────────────────────────

/// Renders that may run at once: half the cores, 1 to 4.
pub fn render_slots() -> usize {
    std::thread::available_parallelism().map(|n| (n.get() / 2).clamp(1, 4)).unwrap_or(1)
}

fn slots() -> &'static tokio::sync::Semaphore {
    static S: OnceLock<tokio::sync::Semaphore> = OnceLock::new();
    S.get_or_init(|| tokio::sync::Semaphore::new(render_slots()))
}

/// A render slot, or storage-api's "Too many requests" after
/// [`PERMIT_WAIT`].
async fn permit_of(slots: &'static tokio::sync::Semaphore) -> SResult<tokio::sync::SemaphorePermit<'static>> {
    match tokio::time::timeout(PERMIT_WAIT, slots.acquire()).await {
        Ok(Ok(p)) => Ok(p),
        Ok(Err(_)) => Err(processing(500, "Internal error")),
        Err(_) => Err(processing(429, "Too many requests")),
    }
}

/// Run `work` (a render) in a render slot off the async threads, waiting
/// at most `wait` for its answer. The slot goes with the work, not the
/// wait: a render past its time keeps its slot until it ends (a blocking
/// render can't be stopped), so slow renders never run past the slots.
pub async fn in_slot<F>(wait: Duration, work: F) -> SResult<Rendered>
where
    F: FnOnce() -> SResult<Rendered> + Send + 'static,
{
    in_slot_of(slots(), wait, work).await
}

/// [`in_slot`] with its slots named (tests count them).
pub(crate) async fn in_slot_of<F>(slots: &'static tokio::sync::Semaphore, wait: Duration, work: F) -> SResult<Rendered>
where
    F: FnOnce() -> SResult<Rendered> + Send + 'static,
{
    let slot = permit_of(slots).await?;
    let job = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        work()
    });
    match tokio::time::timeout(wait, job).await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => Err(StorageError::internal(format!("worker: {e}"))),
        Err(_) => Err(processing(504, MSG_TIMEOUT)),
    }
}

// ── the cache ────────────────────────────────────────────────────────

/// The name of a rendering: the normalised options, so `?width=100` and
/// `?width=100&quality=80&resize=cover` share one file. The object's id
/// and version are the folder ([`ByteStore::render_dir`]).
pub fn cache_key(t: &Transform) -> String {
    let (w, h) = t.dims();
    let mut n = format!("v1|w={w}|h={h}");
    if w > 0 || h > 0 {
        n.push_str(&format!("|r={}", t.resize_or_default().name()));
    }
    n.push_str(&format!("|q={}|f={}", t.quality_or_default(), t.format.unwrap_or(OutFormat::Origin).name()));
    match t.gravity {
        None | Some(Gravity::Center) if t.x_offset.is_none() && t.y_offset.is_none() => {}
        g => n.push_str(&format!("|g={}:{:?}:{:?}", g.unwrap_or(Gravity::Center).name(), t.x_offset, t.y_offset)),
    }
    hex(&Sha256::digest(n.as_bytes()))[..32].to_string()
}

fn ext(f: ImageFormat) -> Option<&'static str> {
    Some(match f {
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Png => "png",
        ImageFormat::WebP => "webp",
        ImageFormat::Gif => "gif",
        _ => return None,
    })
}

fn format_of_ext(e: &str) -> Option<ImageFormat> {
    Some(match e {
        "jpg" => ImageFormat::Jpeg,
        "png" => ImageFormat::Png,
        "webp" => ImageFormat::WebP,
        "gif" => ImageFormat::Gif,
        _ => return None,
    })
}

/// A kept rendering of `(id, version)` under `key`: its path and format.
pub fn cached(store: &ByteStore, id: &str, version: &str, key: &str) -> Option<(PathBuf, ImageFormat)> {
    let dir = store.render_dir(id, version)?;
    for e in std::fs::read_dir(&dir).ok()?.flatten() {
        let name = e.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some((k, x)) = name.split_once('.') else { continue };
        if k == key {
            if let Some(f) = format_of_ext(x) {
                return Some((e.path(), f));
            }
        }
    }
    None
}

/// Keep a rendering (best effort: past [`MAX_RENDERS_PER_VERSION`] or the
/// disk guard it is served and not kept). Written in `tmp/`, renamed in.
/// The object's bytes must still be there: a rendering never goes in after
/// its version was swept.
pub fn keep(store: &ByteStore, id: &str, version: &str, key: &str, r: &Rendered) -> Option<PathBuf> {
    let dir = store.render_dir(id, version)?;
    let x = ext(r.format)?;
    if !store.has(id, version) {
        return None;
    }
    let count = std::fs::read_dir(&dir).map(|d| d.flatten().count()).unwrap_or(0);
    if count >= MAX_RENDERS_PER_VERSION {
        return None;
    }
    store.space_ok(r.bytes.len() as u64).ok()?;
    std::fs::create_dir_all(&dir).ok()?;
    std::fs::create_dir_all(store.tmp_dir()).ok()?;
    let tmp = store.tmp_dir().join(format!("{}.render", uuid::Uuid::new_v4()));
    let dest = dir.join(format!("{key}.{x}"));
    let placed = std::fs::write(&tmp, &r.bytes).and_then(|_| std::fs::rename(&tmp, &dest));
    if let Err(e) = placed {
        let _ = std::fs::remove_file(&tmp);
        k2_core::log_debug!("[storage] keep rendering {id}/{version}: {e}");
        return None;
    }
    Some(dest)
}

#[cfg(test)]
#[path = "storage_render_tests.rs"]
mod tests;
