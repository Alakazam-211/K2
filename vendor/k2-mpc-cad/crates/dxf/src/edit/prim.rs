//! The drawn shapes of `entity add`: `rect`, `door` and `stair`. Each is one plan, so one
//! version and one undo step, of one or more plain entities.
//!
//! - **rect** `--from x,y --to x,y [--rotate DEG]`: one closed LWPOLYLINE. Its corners are
//!   `from`, `(to.x, from.y)`, `to` and `(from.x, to.y)`, turned about `from` by `--rotate`.
//! - **door** `--hinge x,y --width W --wall DEG --swing left|right [--open DEG]`: an ARC (the
//!   swing) and a LINE (the open leaf). `--wall` is the direction from the hinge to the latch
//!   jamb. `left` opens counter-clockwise, so the leaf is at `wall + open`; `right` opens
//!   clockwise, at `wall − open`. The arc is centred on the hinge with radius W and runs
//!   counter-clockwise between the two. `--open` is 90 when left out, above 0 and at most 180.
//!   The hinge, the wall and the swing have no default: a door drawn the wrong way round is
//!   wrong, not close.
//! - **stair** `--from x,y --to x,y --width W --treads N [--no-arrow]`: a closed outline W wide
//!   along the run, N−1 tread lines across it at even steps, and an arrow: a two-point shaft
//!   from `from` to `to` and a three-point head at `to`, its size a quarter of the smaller of W
//!   and the run. That is N+2 entities, or N without the arrow. N is 1 to 200.
//!
//! Handles are consecutive from the input's highest + 1, and `$HANDSEED` is raised once past
//! the last. Points stay decimal on the call's numbers where they can (`num::add`); a turn that
//! isn't a quarter, and a stair's offsets, are computed in `f64` (a stair takes a square root,
//! never a sine) and written as the shortest decimal that reads back.

use k2_mpc_cad_model::args::{self, Spec};

use super::check::{Intent, Want};
use super::ops::{number, origin, point, raise_seed, shift, New};
use super::write::Writer;
use super::xform::{noise_eps, turn_vector};
use super::{num, Cx, Out};
use crate::error::{CadError, VALUE_NOT_WRITABLE};
use crate::{handle, mutant};

pub(super) const ADD_RECT: Spec = Spec {
    verb: "entity add rect",
    valued: &[
        "--unit", "--origin", "--layer", "--color", "--ltype", "--in", "--from", "--to", "--rotate",
    ],
    bare: &[],
    words: true,
};
pub(super) const ADD_DOOR: Spec = Spec {
    verb: "entity add door",
    valued: &[
        "--unit", "--origin", "--layer", "--color", "--ltype", "--in", "--hinge", "--width",
        "--wall", "--swing", "--open",
    ],
    bare: &[],
    words: true,
};
pub(super) const ADD_STAIR: Spec = Spec {
    verb: "entity add stair",
    valued: &[
        "--unit", "--origin", "--layer", "--color", "--ltype", "--in", "--from", "--to", "--width",
        "--treads",
    ],
    bare: &["--no-arrow"],
    words: true,
};

/// The most treads a stair takes.
const TREADS_MAX: u32 = 200;

/// A plan point: its x and y as written.
type Pt = (String, String);

/// One entity to write: its type, its subclass, and its pairs past the subclass marker.
struct Shape {
    kind: &'static str,
    sub: &'static str,
    body: Vec<(i32, Vec<u8>)>,
}

fn line(a: &Pt, b: &Pt) -> Shape {
    let mut body = Vec::new();
    for (k, p) in [(10, a), (11, b)] {
        body.push((k, p.0.clone().into_bytes()));
        body.push((k + 10, p.1.clone().into_bytes()));
        body.push((k + 20, b"0.0".to_vec()));
    }
    Shape {
        kind: "LINE",
        sub: "AcDbLine",
        body,
    }
}

fn lwpoly(cx: &Cx<'_, '_>, pts: &[Pt], closed: bool) -> Shape {
    let mut body = vec![
        (90, cx.int(pts.len() as i64)),
        (70, cx.int(i64::from(closed))),
    ];
    for p in pts {
        body.push((10, p.0.clone().into_bytes()));
        body.push((20, p.1.clone().into_bytes()));
    }
    Shape {
        kind: "LWPOLYLINE",
        sub: "AcDbPolyline",
        body,
    }
}

fn need<'a>(sp: &Spec, a: &'a args::Args, flag: &str, what: &str) -> Result<&'a str, CadError> {
    a.get(flag)
        .ok_or_else(|| args::usage(sp, format!("{} needs {flag} {what}", sp.verb)))
}

/// A required plan point flag, `x,y` (a `z` other than 0 is refused).
fn flat(sp: &Spec, a: &args::Args, flag: &str) -> Result<Pt, CadError> {
    let p = point(sp, flag, need(sp, a, flag, "x,y")?)?;
    let [x, y, z] = shift(origin(sp, a)?.as_ref(), p)?;
    if z != "0.0" {
        return Err(args::usage(sp, format!("{flag} takes x,y (a plan point)")));
    }
    Ok((x, y))
}

/// A required size flag: a number above 0.
fn size(sp: &Spec, a: &args::Args, flag: &str) -> Result<f64, CadError> {
    let v = number(sp, flag, need(sp, a, flag, "W")?)?;
    if v > 0.0 {
        Ok(v)
    } else {
        Err(args::usage(sp, format!("{flag} takes a number above 0")))
    }
}

fn unwritable() -> CadError {
    CadError::new(
        VALUE_NOT_WRITABLE,
        "a point of the shape isn't one the verb can write (not finite)",
        "smaller numbers",
    )
}

/// `p + (x, y)`, decimal on `p`'s numbers.
fn at(p: &Pt, x: f64, y: f64) -> Result<Pt, CadError> {
    let x = num::add(&p.0, &num::fmt_f64(x)).ok_or_else(unwritable)?;
    let y = num::add(&p.1, &num::fmt_f64(y)).ok_or_else(unwritable)?;
    Ok((x, y))
}

/// `p + v`, `v` turned by `deg`: exact for quarter turns.
fn turned(p: &Pt, v: (&str, &str), deg: &str, eps: f64) -> Result<Pt, CadError> {
    let (x, y) = turn_vector(v.0, v.1, deg, eps).ok_or_else(unwritable)?;
    let x = num::add(&p.0, &x).ok_or_else(unwritable)?;
    let y = num::add(&p.1, &y).ok_or_else(unwritable)?;
    Ok((x, y))
}

/// The noise floor of a shape `extent` across: the drawing's, or the shape's own when larger.
fn eps_for(cx: &Cx<'_, '_>, extent: f64) -> f64 {
    noise_eps(cx.doc).max(1e-12 * extent)
}

fn rect(cx: &Cx<'_, '_>, sp: &Spec, a: &args::Args) -> Result<Vec<Shape>, CadError> {
    let (f, t) = (flat(sp, a, "--from")?, flat(sp, a, "--to")?);
    let v = |s: &str| num::parse(s).unwrap_or(0.0);
    let (dx, dy) = (v(&t.0) - v(&f.0), v(&t.1) - v(&f.1));
    if dx == 0.0 || dy == 0.0 {
        return Err(args::usage(
            sp,
            "--from and --to differ in x and in y (a rect has a width and a height)",
        ));
    }
    let deg = a.get("--rotate").unwrap_or("0");
    let turn = num::turn(deg).ok_or_else(|| args::usage(sp, "--rotate takes degrees"))?;
    let corners = [
        (t.0.clone(), f.1.clone()),
        t.clone(),
        (f.0.clone(), t.1.clone()),
    ];
    let mut pts = vec![f.clone()];
    if num::parse(&turn) == Some(0.0) {
        pts.extend(corners);
    } else {
        let eps = eps_for(cx, dx.abs().max(dy.abs()));
        for c in &corners {
            let rx = num::sub(&c.0, &f.0).ok_or_else(unwritable)?;
            let ry = num::sub(&c.1, &f.1).ok_or_else(unwritable)?;
            pts.push(turned(&f, (&rx, &ry), &turn, eps)?);
        }
    }
    Ok(vec![lwpoly(cx, &pts, !mutant::active("RectOpen"))])
}

fn door(cx: &Cx<'_, '_>, sp: &Spec, a: &args::Args) -> Result<Vec<Shape>, CadError> {
    let hinge = flat(sp, a, "--hinge")?;
    let w = size(sp, a, "--width")?;
    let degrees = || args::usage(sp, "--wall takes degrees");
    let wall = num::turn(need(sp, a, "--wall", "DEG")?).ok_or_else(degrees)?;
    let left = match need(sp, a, "--swing", "left|right")? {
        "left" => true,
        "right" => false,
        _ => return Err(args::usage(sp, "--swing takes left or right")),
    };
    let left = left != mutant::active("DoorSwingMirrored");
    let open = a.get("--open").unwrap_or("90");
    let o = number(sp, "--open", open)?;
    if !(o > 0.0 && o <= 180.0) {
        return Err(args::usage(sp, "--open takes DEG above 0, at most 180"));
    }
    let leaf = if left {
        num::add(&wall, open)
    } else {
        num::sub(&wall, open)
    };
    let leaf = leaf.and_then(|p| num::turn(&p)).ok_or_else(unwritable)?;
    // an arc runs counter-clockwise: from the wall to the leaf when it opens that way
    let (a0, a1) = if left { (&wall, &leaf) } else { (&leaf, &wall) };
    let deg = |d: &str| num::fmt_f64(num::parse(d).unwrap_or(0.0)).into_bytes();
    let wt = num::fmt_f64(w);
    let arc = Shape {
        kind: "ARC",
        sub: "AcDbCircle",
        body: vec![
            (10, hinge.0.clone().into_bytes()),
            (20, hinge.1.clone().into_bytes()),
            (30, b"0.0".to_vec()),
            (40, wt.clone().into_bytes()),
            (100, b"AcDbArc".to_vec()),
            (50, deg(a0)),
            (51, deg(a1)),
        ],
    };
    let end = turned(&hinge, (&wt, "0.0"), &leaf, eps_for(cx, w))?;
    Ok(vec![arc, line(&hinge, &end)])
}

fn stair(cx: &Cx<'_, '_>, sp: &Spec, a: &args::Args) -> Result<Vec<Shape>, CadError> {
    let (f, t) = (flat(sp, a, "--from")?, flat(sp, a, "--to")?);
    let w = size(sp, a, "--width")?;
    let n: u32 = need(sp, a, "--treads", "N")?
        .parse()
        .ok()
        .filter(|n| (1..=TREADS_MAX).contains(n))
        .ok_or_else(|| args::usage(sp, format!("--treads takes 1 to {TREADS_MAX}")))?;
    let v = |s: &str| num::parse(s).unwrap_or(0.0);
    let (dx, dy) = (v(&t.0) - v(&f.0), v(&t.1) - v(&f.1));
    // a square root, correctly rounded everywhere, so the same call gives the same bytes
    let run = (dx * dx + dy * dy).sqrt();
    if !(run > 0.0 && run.is_finite()) {
        return Err(args::usage(sp, "a stair's --from and --to differ"));
    }
    let (ux, uy) = (dx / run, dy / run);
    // half the width across the run, to its left: the run's direction turned +90°
    let (ox, oy) = (-uy * w / 2.0, ux * w / 2.0);
    let outline = [
        at(&f, -ox, -oy)?,
        at(&t, -ox, -oy)?,
        at(&t, ox, oy)?,
        at(&f, ox, oy)?,
    ];
    let mut out = vec![lwpoly(cx, &outline, true)];
    let last = if mutant::active("StairTreadOffByOne") {
        n
    } else {
        n - 1
    };
    for k in 1..=last {
        let (k, n) = (f64::from(k), f64::from(n));
        let p = at(&f, dx * k / n, dy * k / n)?;
        out.push(line(&at(&p, -ox, -oy)?, &at(&p, ox, oy)?));
    }
    if !a.has("--no-arrow") {
        let s = w.min(run) / 4.0;
        // back from the tip by s, and s/2 to either side
        let barb = |side: f64| {
            let (bx, by) = (-ux - side * uy / 2.0, -uy + side * ux / 2.0);
            at(&t, bx * s, by * s)
        };
        out.push(lwpoly(cx, &[f.clone(), t.clone()], false));
        out.push(lwpoly(cx, &[barb(1.0)?, t.clone(), barb(-1.0)?], false));
    }
    Ok(out)
}

/// `kinds` as the result names them: runs of one kind counted (`ARC, LINE`; `LWPOLYLINE,
/// 3 LINE, LWPOLYLINE, LWPOLYLINE`).
fn kinds_word(kinds: &[&str]) -> String {
    let mut runs: Vec<(usize, &str)> = Vec::new();
    for &k in kinds {
        match runs.last_mut() {
            Some((n, last)) if *last == k => *n += 1,
            _ => runs.push((1, k)),
        }
    }
    let mut out = Vec::new();
    for (n, k) in runs {
        out.push(match n {
            1 => k.to_owned(),
            _ => format!("{n} {k}"),
        });
    }
    out.join(", ")
}

/// Writes the shape `sp` names, before pair `before`, each entity on `nw`'s layer and space.
#[allow(clippy::too_many_arguments)]
pub(super) fn add(
    cx: &Cx<'_, '_>,
    w: &mut Writer<'_, '_>,
    it: &mut Intent,
    out: &mut Out,
    sp: &Spec,
    a: &args::Args,
    nw: &New,
    before: usize,
) -> Result<(), CadError> {
    let (word, shapes) = match sp.verb {
        "entity add rect" => ("rect", rect(cx, sp, a)?),
        "entity add door" => ("door", door(cx, sp, a)?),
        _ => ("stair", stair(cx, sp, a)?),
    };
    let first = cx.hmax + 1;
    let last = first + shapes.len() as u64 - 1;
    let mut pairs = Vec::new();
    let mut names = Vec::new();
    for (h, s) in (first..).zip(&shapes) {
        pairs.extend(nw.head(cx, h, s.kind, s.sub));
        pairs.extend(s.body.iter().cloned());
        it.wants.push(Want::Layer {
            h,
            name: nw.layer.clone(),
        });
        // the plant: the shape's last entity left out of what the plan says it created
        if !(mutant::active("CreatedUndeclared") && h == last) {
            it.created.insert(h);
        }
        names.push(handle::key(h));
    }
    w.insert_before(before, &pairs);
    raise_seed(cx, w, it, out, last);
    let kinds: Vec<&str> = shapes.iter().map(|s| s.kind).collect();
    out.word = "added";
    let list = names.join(" ");
    out.stdout = format!("added {list} ({word}: {})", kinds_word(&kinds));
    out.viewing = names.first().cloned();
    Ok(())
}
