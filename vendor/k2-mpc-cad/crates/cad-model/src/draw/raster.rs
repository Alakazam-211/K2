//! Pixels for [`super::render::raster`]: an RGB picture, anti-aliased strokes, arcs as chords,
//! and a stroke font of our own for text. Pure: no I/O, no clock, no fonts read.
//!
//! **The same bytes on every platform.** Geometry arrives as `f64` and is worked only with the
//! operations IEEE 754 rounds exactly (`+`, `-`, `*`, `/`, `sqrt`, and `floor`, `ceil`, `round`,
//! which are exact), never a maths library's `sin`, `cos`, `atan`, `hypot` or `powf`, whose last
//! bits differ between platforms: [`sin_cos`] and [`atan`] here are polynomials of those
//! operations alone. Rust never fuses a multiply and an add on its own, and x86_64 and aarch64
//! both compute `f64` in IEEE double, so each step rounds the same. Each segment, once clipped
//! to the picture, is turned to fixed point (1/256 of a pixel) and drawn with integers alone.

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, TAU};

/// An RGB picture, 8 bits a channel, rows top to bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
}

impl Image {
    /// A picture `width` by `height` (each at least 1) in one colour.
    ///
    /// # Panics
    /// When a side is 0.
    pub fn new(width: u32, height: u32, fill: [u8; 3]) -> Image {
        assert!(width > 0 && height > 0, "a picture has pixels");
        let n = width as usize * height as usize;
        let mut rgb = Vec::with_capacity(n * 3);
        for _ in 0..n {
            rgb.extend_from_slice(&fill);
        }
        Image { width, height, rgb }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// The pixels, three bytes each, row after row.
    pub fn rgb(&self) -> &[u8] {
        &self.rgb
    }

    /// The pixel at column `x`, row `y`.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 3]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let i = (y as usize * self.width as usize + x as usize) * 3;
        Some([self.rgb[i], self.rgb[i + 1], self.rgb[i + 2]])
    }
}

// ---------------------------------------------------------------------------------------------
// maths of exactly rounded operations

/// `pi/2` in two parts: the first exact in 33 bits, so `k * PIO2_HI` is exact for the `k` met.
const PIO2_HI: f64 = 1.570_796_326_734_125_6;
const PIO2_LO: f64 = 6.077_100_506_506_192e-11;

/// The sine and cosine of `x` (radians), from exactly rounded operations alone: `x` less the
/// nearest multiple of `pi/2`, then Taylor polynomials to the 15th power on what's left (at most
/// `pi/4`). Within 1e-15 of the true values for the angles a drawing holds.
pub fn sin_cos(x: f64) -> (f64, f64) {
    if !x.is_finite() {
        return (0.0, 1.0);
    }
    let k = (x / FRAC_PI_2).round();
    let r = (x - k * PIO2_HI) - k * PIO2_LO;
    let r2 = r * r;
    let s = r
        * (1.0
            - r2 / 6.0
                * (1.0
                    - r2 / 20.0
                        * (1.0
                            - r2 / 42.0
                                * (1.0
                                    - r2 / 72.0
                                        * (1.0
                                            - r2 / 110.0
                                                * (1.0 - r2 / 156.0 * (1.0 - r2 / 210.0)))))));
    let c = 1.0
        - r2 / 2.0
            * (1.0
                - r2 / 12.0
                    * (1.0
                        - r2 / 30.0
                            * (1.0
                                - r2 / 56.0
                                    * (1.0
                                        - r2 / 90.0 * (1.0 - r2 / 132.0 * (1.0 - r2 / 182.0))))));
    // the quadrant: k modulo 4 (a k past i64's range saturates, the same on every platform)
    match (k as i64).rem_euclid(4) {
        0 => (s, c),
        1 => (c, -s),
        2 => (-s, -c),
        _ => (-c, s),
    }
}

/// The arctangent of `x` (radians), from exactly rounded operations alone: by symmetry to
/// `[0, 1]`, then by `atan(x) = pi/4 + atan((x - 1) / (x + 1))` to at most `tan(pi/8)`, then its
/// series to the 49th power.
pub fn atan(x: f64) -> f64 {
    if x.is_nan() {
        return 0.0;
    }
    if x < 0.0 {
        return -atan(-x);
    }
    if x > 1.0 {
        return FRAC_PI_2 - atan(1.0 / x);
    }
    let (base, t) = if x > 0.414_213_562_373_095_1 {
        (FRAC_PI_4, (x - 1.0) / (x + 1.0))
    } else {
        (0.0, x)
    };
    let t2 = t * t;
    // t (1 - t^2 (1/3 - t^2 (1/5 - ...))): the series in Horner form, from its last term
    let mut sum = 0.0;
    for k in (0..=24u32).rev() {
        sum = 1.0 / f64::from(2 * k + 1) - t2 * sum;
    }
    base + t * sum
}

/// The chords for an arc of radius `rp` pixels through `sweep` radians: each chord within about
/// 0.2 of a pixel of the arc, from 1 to 4096 of them.
pub fn arc_steps(rp: f64, sweep: f64) -> usize {
    let rp = rp.abs();
    let sweep = sweep.abs();
    if rp.is_nan() || rp <= 0.0 || !sweep.is_finite() {
        return 1;
    }
    // an angle step a with rp (1 - cos(a/2)) = 0.2: a = sqrt(1.6 / rp), near enough
    let step = (1.6 / rp).sqrt();
    let n = (sweep / step).ceil();
    if n.is_nan() || n < 1.0 {
        1
    } else if n > 4096.0 {
        4096
    } else {
        n as usize
    }
}

/// A full turn's sweep for an arc from `a0` to `a1` (radians, counter-clockwise): in `(0, 2pi]`,
/// a sweep of nothing a full turn.
pub fn sweep(a0: f64, a1: f64) -> f64 {
    let mut sw = a1 - a0;
    sw -= (sw / TAU).floor() * TAU;
    if sw.is_nan() || sw <= 0.0 || sw > TAU {
        TAU
    } else {
        sw
    }
}

// ---------------------------------------------------------------------------------------------
// strokes

/// One pixel in fixed point.
const ONE: i64 = 256;
/// A stroke's half width, in 1/256 of a pixel: 0.8 pixel. A pixel's coverage falls from full to
/// none over the pixel either side of that edge, so a stroke reads about 1.6 pixels wide.
pub const HALF_WIDTH: i64 = 205;
/// How far a stroke's coverage reaches from its centre line, in 1/256 of a pixel.
const REACH: i64 = HALF_WIDTH + ONE / 2;
/// How far past the picture's edge a segment is kept before it is clipped, in pixels.
const MARGIN: f64 = 4.0;

/// A picture being drawn: strokes cover pixels, then [`Canvas::paint`] lays one colour over the
/// pixels they cover, by how much. An entity's strokes share one coverage, the most of any of
/// its strokes, so where its own strokes meet they aren't drawn twice.
pub struct Canvas {
    img: Image,
    cov: Vec<u8>,
    touched: Vec<u32>,
}

impl Canvas {
    pub fn new(width: u32, height: u32, background: [u8; 3]) -> Canvas {
        let img = Image::new(width, height, background);
        let n = width as usize * height as usize;
        Canvas {
            img,
            cov: vec![0; n],
            touched: Vec::new(),
        }
    }

    pub fn width(&self) -> u32 {
        self.img.width
    }

    pub fn height(&self) -> u32 {
        self.img.height
    }

    /// The polyline through `pts` (pixels, y down): each segment in turn; one point is a dot.
    pub fn stroke(&mut self, pts: &[[f64; 2]]) {
        match pts {
            [] => {}
            [p] => self.segment(*p, *p),
            _ => {
                for w in pts.windows(2) {
                    self.segment(w[0], w[1]);
                }
            }
        }
    }

    /// The segment from `a` to `b` (pixels): clipped to the picture and a margin, then covered.
    pub fn segment(&mut self, a: [f64; 2], b: [f64; 2]) {
        let hi = [
            f64::from(self.img.width) + MARGIN,
            f64::from(self.img.height) + MARGIN,
        ];
        let Some((a, b)) = clip(a, b, [-MARGIN, -MARGIN], hi) else {
            return;
        };
        self.cover(fixed(a), fixed(b));
    }

    /// Lays `rgb` over every pixel covered since the last paint, by its coverage, and clears it.
    pub fn paint(&mut self, rgb: [u8; 3]) {
        for &i in &self.touched {
            let i = i as usize;
            let a = u32::from(self.cov[i]);
            self.cov[i] = 0;
            for (ch, &want) in rgb.iter().enumerate() {
                let o = &mut self.img.rgb[i * 3 + ch];
                *o = ((u32::from(*o) * (255 - a) + u32::from(want) * a + 127) / 255) as u8;
            }
        }
        self.touched.clear();
    }

    /// Clears the coverage since the last paint, painting nothing.
    pub fn discard(&mut self) {
        for &i in &self.touched {
            self.cov[i as usize] = 0;
        }
        self.touched.clear();
    }

    pub fn into_image(self) -> Image {
        self.img
    }

    /// Covers the pixels near the segment `a`-`b` (fixed point): along its longer axis, a
    /// column (or row) at a time, the few pixels across it.
    fn cover(&mut self, a: (i64, i64), b: (i64, i64)) {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let (w, h) = (i64::from(self.img.width), i64::from(self.img.height));
        // across the segment: its reach, stretched by up to sqrt(2) for its slope, and a pixel
        let ext = REACH * 3 / 2 + ONE;
        if dx == 0 && dy == 0 {
            for py in span(a.1 - REACH, a.1 + REACH, h) {
                for px in span(a.0 - REACH, a.0 + REACH, w) {
                    self.pixel(px, py, a, b);
                }
            }
        } else if dx.abs() >= dy.abs() {
            let (lo, hi) = (a.0.min(b.0), a.0.max(b.0));
            for px in span(lo - REACH, hi + REACH, w) {
                let xc = (px * ONE + ONE / 2).clamp(lo, hi);
                let yc = a.1 + (xc - a.0) * dy / dx;
                for py in span(yc - ext, yc + ext, h) {
                    self.pixel(px, py, a, b);
                }
            }
        } else {
            let (lo, hi) = (a.1.min(b.1), a.1.max(b.1));
            for py in span(lo - REACH, hi + REACH, h) {
                let yc = (py * ONE + ONE / 2).clamp(lo, hi);
                let xc = a.0 + (yc - a.1) * dx / dy;
                for px in span(xc - ext, xc + ext, w) {
                    self.pixel(px, py, a, b);
                }
            }
        }
    }

    /// Covers pixel `(px, py)` by its centre's distance from the segment `a`-`b`.
    fn pixel(&mut self, px: i64, py: i64, a: (i64, i64), b: (i64, i64)) {
        let p = (px * ONE + ONE / 2, py * ONE + ONE / 2);
        let d2 = dist2(p, a, b);
        if d2 >= i128::from(REACH * REACH) {
            return;
        }
        let d = isqrt(d2 as u64) as i64;
        let c = (REACH - d).clamp(0, ONE);
        let c = ((c * 255 + ONE / 2) / ONE) as u8;
        let i = (py * i64::from(self.img.width) + px) as usize;
        if c > self.cov[i] {
            if self.cov[i] == 0 {
                self.touched.push(i as u32);
            }
            self.cov[i] = c;
        }
    }
}

/// The pixels whose index is from `lo`'s to `hi`'s (fixed point), within `0..n`.
fn span(lo: i64, hi: i64, n: i64) -> std::ops::Range<i64> {
    let a = (lo >> 8).max(0);
    let b = ((hi >> 8) + 1).min(n);
    a..b.max(a)
}

/// A point in pixels as fixed point (1/256 of a pixel), rounded.
fn fixed(p: [f64; 2]) -> (i64, i64) {
    ((p[0] * 256.0).round() as i64, (p[1] * 256.0).round() as i64)
}

/// The square of the distance from `p` to the segment `a`-`b`, fixed point squared.
fn dist2(p: (i64, i64), a: (i64, i64), b: (i64, i64)) -> i128 {
    let (dx, dy) = (i128::from(b.0 - a.0), i128::from(b.1 - a.1));
    let (ux, uy) = (i128::from(p.0 - a.0), i128::from(p.1 - a.1));
    let num = ux * dx + uy * dy;
    let den = dx * dx + dy * dy;
    if num <= 0 || den == 0 {
        return ux * ux + uy * uy;
    }
    if num >= den {
        let (vx, vy) = (i128::from(p.0 - b.0), i128::from(p.1 - b.1));
        return vx * vx + vy * vy;
    }
    let cross = ux * dy - uy * dx;
    cross * cross / den
}

/// The integer square root of `n`, rounded down.
fn isqrt(n: u64) -> u64 {
    let mut rem = n;
    let mut root = 0u64;
    let mut bit = 1u64 << 62;
    while bit > n {
        bit >>= 2;
    }
    while bit != 0 {
        if rem >= root + bit {
            rem -= root + bit;
            root = (root >> 1) + bit;
        } else {
            root >>= 1;
        }
        bit >>= 2;
    }
    root
}

/// The part of the segment `a`-`b` inside the box `lo`-`hi` (Liang and Barsky's clip), or
/// `None` when none of it is, or a coordinate isn't finite.
fn clip(a: [f64; 2], b: [f64; 2], lo: [f64; 2], hi: [f64; 2]) -> Option<([f64; 2], [f64; 2])> {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    if !(dx.is_finite() && dy.is_finite() && a[0].is_finite() && a[1].is_finite()) {
        return None;
    }
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (p, q) in [
        (-dx, a[0] - lo[0]),
        (dx, hi[0] - a[0]),
        (-dy, a[1] - lo[1]),
        (dy, hi[1] - a[1]),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return None;
                }
                if r > t0 {
                    t0 = r;
                }
            } else {
                if r < t0 {
                    return None;
                }
                if r < t1 {
                    t1 = r;
                }
            }
        }
    }
    let at = |t: f64| [a[0] + t * dx, a[1] + t * dy];
    Some((
        if t0 > 0.0 { at(t0) } else { a },
        if t1 < 1.0 { at(t1) } else { b },
    ))
}

// ---------------------------------------------------------------------------------------------
// the stroke font

/// A glyph's advance, in font units: four wide, two between.
pub const ADVANCE: f64 = 6.0;
/// The capital height, in font units, over the baseline.
pub const CAP: f64 = 6.0;

/// A character's strokes, in font units: `x` from 0 to 4, `y` from 0 to 9 with the baseline at
/// 2, the x-height at 6 and the capitals' top at 8. Points are two digits (`x` then `y`)
/// separated by spaces, strokes by `|`; a stroke of one point is a dot. Our own design: straight
/// strokes on a small grid, curves as their corners. A character outside printable ASCII is a
/// box.
pub fn glyph(c: char) -> &'static str {
    match c {
        ' ' => "",
        '!' => "28 24|22",
        '"' => "18 16|38 36",
        '#' => "18 12|38 32|06 46|04 44",
        '$' => "47 38 18 07 06 15 35 44 43 32 12 03|29 21",
        '%' => "08 18 17 07 08|48 02|33 43 42 32 33",
        '&' => "42 06 07 18 28 37 36 03 12 22 44",
        '\'' => "28 26",
        '(' => "38 16 14 32",
        ')' => "18 36 34 12",
        '*' => "27 23|06 44|04 46",
        '+' => "27 23|05 45",
        ',' => "23 22 11",
        '-' => "05 45",
        '.' => "22",
        '/' => "48 02",
        '0' => "18 07 03 12 32 43 47 38 18|13 37",
        '1' => "17 28 22|12 32",
        '2' => "07 18 38 47 46 02 42",
        '3' => "07 18 38 47 46 35 15|35 44 43 32 12 03",
        '4' => "32 38 04 44",
        '5' => "48 08 05 35 44 43 32 12 03",
        '6' => "38 18 07 03 12 32 43 44 35 05",
        '7' => "08 48 12",
        '8' => "15 06 07 18 38 47 46 35 15 04 03 12 32 43 44 35",
        '9' => "45 15 06 07 18 38 47 43 32 12",
        ':' => "25|22",
        ';' => "25|23 22 11",
        '<' => "47 05 43",
        '=' => "06 46|04 44",
        '>' => "07 45 03",
        '?' => "07 18 38 47 46 35 25 24|22",
        '@' => "33 36 26 15 14 23 33 43 47 38 18 07 03 12 42",
        'A' => "02 28 42|15 35",
        'B' => "02 08 38 47 46 35 05|35 44 43 32 02",
        'C' => "47 38 18 07 03 12 32 43",
        'D' => "02 08 28 46 44 22 02",
        'E' => "48 08 02 42|05 35",
        'F' => "48 08 02|05 35",
        'G' => "47 38 18 07 03 12 32 43 45 25",
        'H' => "08 02|48 42|05 45",
        'I' => "18 38|28 22|12 32",
        'J' => "48 43 32 12 03",
        'K' => "08 02|48 05 42",
        'L' => "08 02 42",
        'M' => "02 08 25 48 42",
        'N' => "02 08 42 48",
        'O' => "18 07 03 12 32 43 47 38 18",
        'P' => "02 08 38 47 46 35 05",
        'Q' => "18 07 03 12 32 43 47 38 18|24 41",
        'R' => "02 08 38 47 46 35 05|25 42",
        'S' => "47 38 18 07 06 15 35 44 43 32 12 03",
        'T' => "08 48|28 22",
        'U' => "08 03 12 32 43 48",
        'V' => "08 22 48",
        'W' => "08 12 25 32 48",
        'X' => "08 42|48 02",
        'Y' => "08 25 48|25 22",
        'Z' => "08 48 02 42",
        '[' => "39 19 11 31",
        '\\' => "08 42",
        ']' => "19 39 31 11",
        '^' => "06 28 46",
        '_' => "01 41",
        '`' => "18 27",
        'a' => "06 36 45 42|44 14 03 12 32 43",
        'b' => "08 02|05 16 36 45 43 32 12 03",
        'c' => "45 36 16 05 03 12 32 43",
        'd' => "48 42|45 36 16 05 03 12 32 43",
        'e' => "04 44 45 36 16 05 03 12 32 43",
        'f' => "47 38 28 17 12|06 36",
        'g' => "46 41 30 10 01|45 36 16 05 03 12 32 43",
        'h' => "08 02|05 16 36 45 42",
        'i' => "16 26 22|28",
        'j' => "36 31 20 10 01|38",
        'k' => "08 02|46 04 42",
        'l' => "18 28 23 32",
        'm' => "06 02|05 16 25 22|25 36 45 42",
        'n' => "06 02|05 16 36 45 42",
        'o' => "16 05 03 12 32 43 45 36 16",
        'p' => "06 00|05 16 36 45 43 32 12 03",
        'q' => "46 40|45 36 16 05 03 12 32 43",
        'r' => "06 02|04 26 46",
        's' => "46 16 05 14 34 43 32 02",
        't' => "18 13 22 32|06 36",
        'u' => "06 03 12 32 43|46 42",
        'v' => "06 22 46",
        'w' => "06 12 24 32 46",
        'x' => "06 42|46 02",
        'y' => "06 03 12 32 43|46 41 30 10 01",
        'z' => "06 46 02 42",
        '{' => "39 28 26 15 24 22 31",
        '|' => "29 21",
        '}' => "19 28 26 35 24 22 11",
        '~' => "05 16 25 34 45",
        _ => "02 08 48 42 02",
    }
}

/// `text`'s strokes in font units, laid out from the origin along the baseline: each character
/// [`ADVANCE`] after the one before, a control character skipped; `y` up from the baseline.
/// Also the text's width (the last glyph's right edge; 0 for none).
pub fn text_strokes(text: &str) -> (Vec<Vec<[f64; 2]>>, f64) {
    let mut out = Vec::new();
    let mut n = 0u32;
    for c in text.chars().filter(|c| !c.is_control()) {
        let x0 = f64::from(n) * ADVANCE;
        for stroke in glyph(c).split('|').filter(|s| !s.is_empty()) {
            let pts: Vec<[f64; 2]> = stroke
                .split(' ')
                .filter_map(|p| match p.as_bytes() {
                    [x, y] if x.is_ascii_digit() && y.is_ascii_digit() => {
                        Some([x0 + f64::from(x - b'0'), f64::from(y - b'0') - 2.0])
                    }
                    _ => None,
                })
                .collect();
            out.push(pts);
        }
        n += 1;
    }
    let width = if n == 0 {
        0.0
    } else {
        f64::from(n) * ADVANCE - 2.0
    };
    (out, width)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maths_agree_with_the_library_closely() {
        // the library's values only bound ours: ours are the ones drawn
        for i in -40..=40 {
            let x = f64::from(i) * 0.37;
            let (s, c) = sin_cos(x);
            assert!((s - x.sin()).abs() < 1e-14, "sin {x}");
            assert!((c - x.cos()).abs() < 1e-14, "cos {x}");
            assert!((atan(x) - x.atan()).abs() < 1e-14, "atan {x}");
        }
        assert_eq!(isqrt(0), 0);
        assert_eq!(isqrt(110_888), 332);
        assert_eq!(isqrt(110_889), 333);
    }

    #[test]
    fn every_glyph_reads() {
        for c in (0x20u8..0x7f).map(char::from) {
            for stroke in glyph(c).split('|').filter(|s| !s.is_empty()) {
                for p in stroke.split(' ') {
                    let b = p.as_bytes();
                    assert!(
                        b.len() == 2
                            && b[0] <= b'4'
                            && b[0].is_ascii_digit()
                            && b[1].is_ascii_digit(),
                        "glyph {c:?}: point {p:?}"
                    );
                }
            }
        }
    }
}
