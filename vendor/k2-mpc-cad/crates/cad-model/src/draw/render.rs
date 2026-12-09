//! A picture of a drawing, for an agent to see its work: the entities `draw page` returns
//! (`cad.drawing.page/1`, already resolved: colour, visibility, placed text) rendered to SVG
//! ([`svg()`]) or to pixels ([`raster()`], which [`super::png::encode`] writes as a PNG file).
//! A pure function of the pages and the options: no clock, no fonts read, no I/O, so the same
//! version gives the same bytes.
//!
//! What it draws: lines, polylines (a bulge as a circular arc), circles, arcs, paths (a tilted
//! frame's, a spline's), single-line text with its height, rotation and alignment; each in its
//! resolved colour, the foreground colour (7) light on the dark background; an entity whose
//! layer is off or frozen, or that is invisible, isn't drawn. What it doesn't draw yet: block
//! references, multiline text, hatches, dimensions, leaders, images, ellipses, points; each is
//! counted in the SVG picture's closing comment.
//!
//! In SVG, numbers are written with two decimals in the picture's pixels: the plan's y is turned
//! to go down the page, and an arc's sweep turned with it.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use k2_mpc_base::errors::Value;

use super::raster::{self, Canvas, Image};
use crate::error::{CadError, USAGE};

/// What [`svg()`] and [`raster()`] draw.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderOpts {
    /// The plan's window, `[x1, y1, x2, y2]` in the drawing's units; `None`: every drawn
    /// entity's box.
    pub region: Option<[f64; 4]>,
    /// Only these layers (case-insensitive); `None`: every layer.
    pub layers: Option<Vec<String>>,
    /// The picture's width in pixels (its height follows the window's shape); with
    /// `long_side`, its longer side.
    pub width: u32,
    /// `width` is the longer side, the window taller than wide or not.
    pub long_side: bool,
    /// A line of text in the picture's lower left corner (a version, say).
    pub caption: Option<String>,
}

impl Default for RenderOpts {
    fn default() -> Self {
        RenderOpts {
            region: None,
            layers: None,
            width: 1600,
            long_side: false,
            caption: None,
        }
    }
}

/// The widest and tallest picture, in pixels.
pub const RENDER_PX_MAX: u32 = 16_384;

/// The widest and tallest picture in pixels [`raster()`] draws.
pub const RASTER_PX_MAX: u32 = 4096;

/// The background, and the foreground colour (colour 7) on it.
const BACKGROUND: &str = "#141414";
pub const BACKGROUND_RGB: [u8; 3] = [0x14, 0x14, 0x14];
const FOREGROUND: [u8; 3] = [255, 255, 255];
/// The caption's colour.
pub const CAPTION_RGB: [u8; 3] = [0x9a, 0x9a, 0x9a];
/// The margin around the window, in pixels.
const PAD: f64 = 16.0;

fn f(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64).filter(|x| x.is_finite())
}

fn p2(v: Option<&Value>) -> Option<[f64; 2]> {
    match v {
        Some(Value::List(l)) if l.len() == 2 => Some([f(l.first())?, f(l.get(1))?]),
        _ => None,
    }
}

fn bbox(v: Option<&Value>) -> Option<[f64; 4]> {
    match v {
        Some(Value::List(l)) if l.len() == 4 => {
            Some([f(l.first())?, f(l.get(1))?, f(l.get(2))?, f(l.get(3))?])
        }
        _ => None,
    }
}

/// An entity's colour: its resolved rgb, the foreground for colour 7 or by block.
fn rgb_of(e: &Value) -> [u8; 3] {
    let st = e.get("style");
    let fg = matches!(st.and_then(|s| s.get("fg")), Some(Value::Bool(true)));
    match st.and_then(|s| s.get("rgb")) {
        Some(Value::List(l)) if l.len() == 3 && !fg => {
            let c: Vec<u8> = l
                .iter()
                .map(|x| x.as_u64().unwrap_or(255).min(255) as u8)
                .collect();
            [c[0], c[1], c[2]]
        }
        _ => FOREGROUND,
    }
}

/// An entity's colour as SVG writes it.
fn colour(e: &Value) -> String {
    let rgb = rgb_of(e);
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

/// Text for the picture: `&`, `<`, `>` and quotes escaped, control characters dropped.
fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            c if c.is_control() => {}
            c => o.push(c),
        }
    }
    o
}

/// The plan to the picture: scale, and the window's left and top.
struct Frame {
    s: f64,
    x0: f64,
    y1: f64,
}

impl Frame {
    fn x(&self, x: f64) -> f64 {
        (x - self.x0) * self.s + PAD
    }
    fn y(&self, y: f64) -> f64 {
        (self.y1 - y) * self.s + PAD
    }
    fn pt(&self, p: [f64; 2]) -> String {
        format!("{} {}", n2(self.x(p[0])), n2(self.y(p[1])))
    }
}

/// A number with two decimals, `-0.00` as `0.00`.
fn n2(x: f64) -> String {
    let s = format!("{x:.2}");
    if s == "-0.00" {
        "0.00".into()
    } else {
        s
    }
}

/// One polyline segment from `a` to `b` with bulge `bulge`: a line, or an arc (the bulge is the
/// tangent of a quarter of its angle, counter-clockwise when positive).
fn seg(fr: &Frame, a: [f64; 2], b: [f64; 2], bulge: f64) -> String {
    if bulge == 0.0 || (a[0] == b[0] && a[1] == b[1]) {
        return format!(" L {}", fr.pt(b));
    }
    let chord = (b[0] - a[0]).hypot(b[1] - a[1]);
    let k = bulge.abs();
    let r = chord * (1.0 + k * k) / (4.0 * k) * fr.s;
    let large = u8::from(k > 1.0);
    // counter-clockwise on the plan is clockwise on the page: SVG's sweep 0
    let sweep = u8::from(bulge < 0.0);
    format!(" A {} {} 0 {large} {sweep} {}", n2(r), n2(r), fr.pt(b))
}

/// What one entity draws, or `None` when the renderer doesn't draw its shape.
fn shape(fr: &Frame, kind: &str, g: &Value, stroke: &str) -> Option<String> {
    let line = |d: String| {
        format!("<path d=\"{d}\" fill=\"none\" stroke=\"{stroke}\" stroke-width=\"1\"/>\n")
    };
    if let (Some(a), Some(b)) = (p2(g.get("p1")), p2(g.get("p2"))) {
        return Some(line(format!("M {} L {}", fr.pt(a), fr.pt(b))));
    }
    if let Some(Value::List(vs)) = g.get("verts") {
        let pts: Vec<([f64; 2], f64)> = vs
            .iter()
            .filter_map(|v| Some((p2(v.get("p"))?, f(v.get("bulge")).unwrap_or(0.0))))
            .collect();
        let (first, _) = *pts.first()?;
        let mut d = format!("M {}", fr.pt(first));
        for w in pts.windows(2) {
            d.push_str(&seg(fr, w[0].0, w[1].0, w[0].1));
        }
        if matches!(g.get("closed"), Some(Value::Bool(true))) && pts.len() > 1 {
            let (last, b) = pts[pts.len() - 1];
            d.push_str(&seg(fr, last, first, b));
            d.push_str(" Z");
        }
        return Some(line(d));
    }
    if let (Some(c), Some(r)) = (p2(g.get("centre")), f(g.get("r"))) {
        if g.get("major").is_some() {
            return None;
        }
        let rp = r * fr.s;
        return match (f(g.get("a0")), f(g.get("a1"))) {
            (Some(a0), Some(a1)) => {
                let mut sw = (a1 - a0).rem_euclid(std::f64::consts::TAU);
                if sw == 0.0 {
                    sw = std::f64::consts::TAU;
                }
                let at = |a: f64| [c[0] + r * a.cos(), c[1] + r * a.sin()];
                let large = u8::from(sw > std::f64::consts::PI);
                Some(line(format!(
                    "M {} A {} {} 0 {large} 0 {}",
                    fr.pt(at(a0)),
                    n2(rp),
                    n2(rp),
                    fr.pt(at(a1))
                )))
            }
            _ => Some(format!(
                "<circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"none\" stroke=\"{stroke}\" stroke-width=\"1\"/>\n",
                n2(fr.x(c[0])),
                n2(fr.y(c[1])),
                n2(rp)
            )),
        };
    }
    if let Some(Value::List(ps)) = g.get("path") {
        let pts: Vec<[f64; 2]> = ps.iter().filter_map(|p| p2(Some(p))).collect();
        let first = *pts.first()?;
        let mut d = format!("M {}", fr.pt(first));
        for p in &pts[1..] {
            d.push_str(&format!(" L {}", fr.pt(*p)));
        }
        if matches!(g.get("closed"), Some(Value::Bool(true))) {
            d.push_str(" Z");
        }
        return Some(line(d));
    }
    if kind != "MTEXT" {
        if let (Some(at), Some(h), Some(text)) = (
            p2(g.get("anchor")),
            f(g.get("height")),
            g.get("plain").and_then(Value::as_str),
        ) {
            let rot = f(g.get("rotation")).unwrap_or(0.0).to_degrees();
            let al = g.get("align");
            let anchor = match al.and_then(|a| a.get("h")).and_then(Value::as_str) {
                Some("center" | "middle") => "middle",
                Some("right") => "end",
                _ => "start",
            };
            let base = match al.and_then(|a| a.get("v")).and_then(Value::as_str) {
                Some("top") => "hanging",
                Some("middle") => "central",
                _ => "alphabetic",
            };
            let (x, y) = (n2(fr.x(at[0])), n2(fr.y(at[1])));
            return Some(format!(
                "<text x=\"{x}\" y=\"{y}\" font-size=\"{}\" fill=\"{stroke}\" font-family=\"sans-serif\" text-anchor=\"{anchor}\" dominant-baseline=\"{base}\" transform=\"rotate({} {x} {y})\">{}</text>\n",
                n2(h * fr.s),
                n2(-rot),
                esc(text)
            ));
        }
    }
    None
}

/// What [`svg()`] and [`raster()`] share: the entities drawn, the window and the picture's frame.
struct Layout<'a> {
    shown: Vec<&'a Value>,
    window: [f64; 4],
    /// A window was asked for: an entity whose box is outside it isn't drawn.
    region: bool,
    fr: Frame,
    width: f64,
    height: f64,
}

impl Layout<'_> {
    /// Whether `e`'s box is outside the window asked for.
    fn outside(&self, e: &Value) -> bool {
        let w = self.window;
        match (bbox(e.get("bbox")), self.region) {
            (Some(b), true) => b[2] < w[0] || b[0] > w[2] || b[3] < w[1] || b[1] > w[3],
            _ => false,
        }
    }
}

/// The entities `pages` draws for `opts`, the window and the picture's size and frame.
fn layout<'a>(pages: &'a [Value], opts: &RenderOpts) -> Result<Layout<'a>, CadError> {
    let mut ents: Vec<&Value> = Vec::new();
    for p in pages {
        if p.get("schema").and_then(Value::as_str) != Some("cad.drawing.page/1") {
            return Err(CadError::new(
                USAGE,
                "a page that isn't draw page's data",
                "give the data of `draw page` (cad.drawing.page/1)",
            ));
        }
        if let Some(Value::List(l)) = p.get("entities") {
            ents.extend(l.iter());
        }
    }
    let wanted = |e: &Value| {
        let layer = e.get("layer").and_then(Value::as_str).unwrap_or("");
        let on_list = opts
            .layers
            .as_ref()
            .is_none_or(|ls| ls.iter().any(|l| l.eq_ignore_ascii_case(layer)));
        let visible = !matches!(e.get("visible"), Some(Value::Bool(false)));
        on_list && visible && e.get("geom").is_some()
    };
    let shown: Vec<&Value> = ents.into_iter().filter(|e| wanted(e)).collect();
    let window = match opts.region {
        Some(r) => [
            r[0].min(r[2]),
            r[1].min(r[3]),
            r[0].max(r[2]),
            r[1].max(r[3]),
        ],
        None => {
            let mut w: Option<[f64; 4]> = None;
            for b in shown.iter().filter_map(|e| bbox(e.get("bbox"))) {
                w = Some(match w {
                    None => b,
                    Some(a) => [
                        a[0].min(b[0]),
                        a[1].min(b[1]),
                        a[2].max(b[2]),
                        a[3].max(b[3]),
                    ],
                });
            }
            w.unwrap_or([0.0, 0.0, 1.0, 1.0])
        }
    };
    if !window.iter().all(|x| x.is_finite()) {
        return Err(CadError::new(
            USAGE,
            "the window isn't four numbers",
            "give the region as x1,y1,x2,y2",
        ));
    }
    let (ww, wh) = (window[2] - window[0], window[3] - window[1]);
    let span = ww.max(wh);
    let (ww, wh) = if span > 0.0 {
        (ww.max(span * 1e-3), wh.max(span * 1e-3))
    } else {
        (1.0, 1.0)
    };
    let inner = (f64::from(opts.width) - 2.0 * PAD).max(1.0);
    // the scale: the width across, or the longer side along the window's longer side
    let s = if opts.long_side && wh > ww {
        inner / wh
    } else {
        inner / ww
    };
    let width = (ww * s + 2.0 * PAD)
        .round()
        .clamp(1.0, f64::from(RENDER_PX_MAX));
    let height = (wh * s + 2.0 * PAD)
        .round()
        .clamp(1.0, f64::from(RENDER_PX_MAX));
    let fr = Frame {
        s,
        x0: window[0],
        y1: window[1] + wh,
    };
    Ok(Layout {
        shown,
        window,
        region: opts.region.is_some(),
        fr,
        width,
        height,
    })
}

/// The entities of `pages` (each `draw page`'s data, in order) as an SVG picture (module docs).
/// Refuses (`CAD-E004`) a page that isn't `cad.drawing.page/1`, a width outside 1 to
/// [`RENDER_PX_MAX`], or an empty or unreadable window.
pub fn svg(pages: &[Value], opts: &RenderOpts) -> Result<String, CadError> {
    if opts.width == 0 || opts.width > RENDER_PX_MAX {
        return Err(CadError::new(
            USAGE,
            format!("a picture {} pixels wide", opts.width),
            format!("give a width from 1 to {RENDER_PX_MAX}"),
        ));
    }
    let lay = layout(pages, opts)?;
    let (width, height) = (lay.width, lay.height);
    let mut body = String::new();
    let mut drawn = 0usize;
    let mut skipped: BTreeMap<String, usize> = BTreeMap::new();
    for e in &lay.shown {
        if lay.outside(e) {
            continue;
        }
        let kind = e.get("kind").and_then(Value::as_str).unwrap_or("?");
        let g = e.get("geom").unwrap_or(&Value::Null);
        match shape(&lay.fr, kind, g, &colour(e)) {
            Some(svg) => {
                body.push_str(&svg);
                drawn += 1;
            }
            None => *skipped.entry(kind.to_owned()).or_default() += 1,
        }
    }
    let mut out = String::new();
    let _ = writeln!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"0 0 {} {}\">",
        width, height, width, height
    );
    let _ = writeln!(
        out,
        "<rect x=\"0\" y=\"0\" width=\"{}\" height=\"{}\" fill=\"{BACKGROUND}\"/>",
        width, height
    );
    out.push_str(&body);
    if let Some(c) = &opts.caption {
        let _ = writeln!(
            out,
            "<text x=\"{}\" y=\"{}\" font-size=\"12.00\" fill=\"#9a9a9a\" font-family=\"sans-serif\">{}</text>",
            n2(PAD / 2.0),
            n2(height - PAD / 2.0),
            esc(c)
        );
    }
    let not: Vec<String> = skipped.iter().map(|(k, n)| format!("{k} {n}")).collect();
    let _ = writeln!(
        out,
        "<!-- drawn {drawn}; not drawn by this renderer: {} -->",
        if not.is_empty() {
            "none".to_owned()
        } else {
            esc(&not.join(", ")).replace("--", "- -")
        }
    );
    out.push_str("</svg>\n");
    Ok(out)
}

/// The caption's font unit in pixels: capitals 9 pixels tall.
const CAPTION_UNIT: f64 = 1.5;

/// The points of a polyline segment from `a` to `b` with bulge `bulge` after `a`, onto `out`
/// (the plan's units): `b` alone for a straight one; for an arc, its chords at most about 0.2
/// pixel off at scale `s`. The arc's centre and sweep come from the bulge without a maths
/// library: the centre is the chord's midpoint plus its left normal times `(1 - b^2) / (4b)`,
/// the sweep `4 atan(b)`.
fn bulge_pts(a: [f64; 2], b: [f64; 2], bulge: f64, s: f64, out: &mut Vec<[f64; 2]>) {
    if bulge == 0.0 || (a[0] == b[0] && a[1] == b[1]) {
        out.push(b);
        return;
    }
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let k = (1.0 - bulge * bulge) / (4.0 * bulge);
    let c = [(a[0] + b[0]) / 2.0 - dy * k, (a[1] + b[1]) / 2.0 + dx * k];
    let theta = 4.0 * raster::atan(bulge);
    let (vx, vy) = (a[0] - c[0], a[1] - c[1]);
    let n = raster::arc_steps((vx * vx + vy * vy).sqrt() * s, theta);
    for i in 1..n {
        let (sn, cs) = raster::sin_cos(theta * i as f64 / n as f64);
        out.push([c[0] + vx * cs - vy * sn, c[1] + vx * sn + vy * cs]);
    }
    out.push(b);
}

/// What one entity draws on `cv`, as [`shape`] draws it in SVG; `false` when the renderer
/// doesn't draw its shape. Text is in our stroke font ([`raster::glyph`]), its capitals the
/// text's height.
fn raster_shape(cv: &mut Canvas, fr: &Frame, kind: &str, g: &Value) -> bool {
    let px = |p: [f64; 2]| [fr.x(p[0]), fr.y(p[1])];
    if let (Some(a), Some(b)) = (p2(g.get("p1")), p2(g.get("p2"))) {
        cv.stroke(&[px(a), px(b)]);
        return true;
    }
    if let Some(Value::List(vs)) = g.get("verts") {
        let pts: Vec<([f64; 2], f64)> = vs
            .iter()
            .filter_map(|v| Some((p2(v.get("p"))?, f(v.get("bulge")).unwrap_or(0.0))))
            .collect();
        let Some(&(first, _)) = pts.first() else {
            return false;
        };
        let mut plan = vec![first];
        for w in pts.windows(2) {
            bulge_pts(w[0].0, w[1].0, w[0].1, fr.s, &mut plan);
        }
        if matches!(g.get("closed"), Some(Value::Bool(true))) && pts.len() > 1 {
            let (last, b) = pts[pts.len() - 1];
            bulge_pts(last, first, b, fr.s, &mut plan);
        }
        let line: Vec<[f64; 2]> = plan.into_iter().map(px).collect();
        cv.stroke(&line);
        return true;
    }
    if let (Some(c), Some(r)) = (p2(g.get("centre")), f(g.get("r"))) {
        if g.get("major").is_some() {
            return false;
        }
        let (a0, sw) = match (f(g.get("a0")), f(g.get("a1"))) {
            (Some(a0), Some(a1)) => (a0, raster::sweep(a0, a1)),
            _ => (0.0, std::f64::consts::TAU),
        };
        let n = raster::arc_steps(r * fr.s, sw);
        let line: Vec<[f64; 2]> = (0..=n)
            .map(|i| {
                let (sn, cs) = raster::sin_cos(a0 + sw * i as f64 / n as f64);
                px([c[0] + r * cs, c[1] + r * sn])
            })
            .collect();
        cv.stroke(&line);
        return true;
    }
    if let Some(Value::List(ps)) = g.get("path") {
        let mut line: Vec<[f64; 2]> = ps.iter().filter_map(|p| p2(Some(p))).map(px).collect();
        let Some(&first) = line.first() else {
            return false;
        };
        if matches!(g.get("closed"), Some(Value::Bool(true))) {
            line.push(first);
        }
        cv.stroke(&line);
        return true;
    }
    if kind != "MTEXT" {
        if let (Some(at), Some(h), Some(text)) = (
            p2(g.get("anchor")),
            f(g.get("height")),
            g.get("plain").and_then(Value::as_str),
        ) {
            let (sn, cs) = raster::sin_cos(f(g.get("rotation")).unwrap_or(0.0));
            let al = g.get("align");
            let (strokes, w) = raster::text_strokes(text);
            let dx = match al.and_then(|a| a.get("h")).and_then(Value::as_str) {
                Some("center" | "middle") => -w / 2.0,
                Some("right") => -w,
                _ => 0.0,
            };
            let dy = match al.and_then(|a| a.get("v")).and_then(Value::as_str) {
                Some("top") => -raster::CAP,
                Some("middle") => -raster::CAP / 2.0,
                _ => 0.0,
            };
            let k = h / raster::CAP;
            for st in strokes {
                let line: Vec<[f64; 2]> = st
                    .iter()
                    .map(|p| {
                        let (u, v) = ((p[0] + dx) * k, (p[1] + dy) * k);
                        px([at[0] + u * cs - v * sn, at[1] + u * sn + v * cs])
                    })
                    .collect();
                cv.stroke(&line);
            }
            return true;
        }
    }
    false
}

/// The entities of `pages` (each `draw page`'s data, in order) as pixels: what [`svg()`] draws,
/// on the same background in the same colours, its window, size and caption the same; each
/// stroke anti-aliased, about 1.6 pixels wide; text in our own stroke font, its capitals the
/// text's height (the module docs of [`super::raster`]). A pure function of the pages and
/// the options, the same bytes on every platform. Refuses (`CAD-E004`) what [`svg()`] refuses, and
/// a picture wider or taller than [`RASTER_PX_MAX`].
pub fn raster(pages: &[Value], opts: &RenderOpts) -> Result<Image, CadError> {
    let too_big = |w: f64, h: f64| {
        CadError::new(
            USAGE,
            format!("a picture {w} by {h} pixels"),
            format!("give a width from 1 to {RASTER_PX_MAX}, as the longer side"),
        )
    };
    if opts.width == 0 || opts.width > RASTER_PX_MAX {
        return Err(too_big(f64::from(opts.width), f64::from(opts.width)));
    }
    let lay = layout(pages, opts)?;
    let max = f64::from(RASTER_PX_MAX);
    if lay.width > max || lay.height > max {
        return Err(too_big(lay.width, lay.height));
    }
    let mut cv = Canvas::new(lay.width as u32, lay.height as u32, BACKGROUND_RGB);
    for e in &lay.shown {
        if lay.outside(e) {
            continue;
        }
        let kind = e.get("kind").and_then(Value::as_str).unwrap_or("?");
        let g = e.get("geom").unwrap_or(&Value::Null);
        if raster_shape(&mut cv, &lay.fr, kind, g) {
            cv.paint(rgb_of(e));
        } else {
            cv.discard();
        }
    }
    if let Some(c) = &opts.caption {
        // the baseline through the middle of the row SVG puts it on, a pixel's centre
        let (x0, y0) = (PAD / 2.0 + 0.5, lay.height - PAD / 2.0 + 0.5);
        for st in raster::text_strokes(c).0 {
            let line: Vec<[f64; 2]> = st
                .iter()
                .map(|p| [x0 + p[0] * CAPTION_UNIT, y0 - p[1] * CAPTION_UNIT])
                .collect();
            cv.stroke(&line);
        }
        cv.paint(CAPTION_RGB);
    }
    Ok(cv.into_image())
}
