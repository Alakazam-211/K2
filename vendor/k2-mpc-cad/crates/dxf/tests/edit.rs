//! The edit verbs, plan by plan: what each writes and nothing else, in the file's style, its
//! numbers exact, its new handles safe, its refusals typed; and the self-check refusing what
//! doesn't read back. Each row builds its drawing with the generator and reads the output with
//! the pack's own reader; the referee (ezdxf, a test checker) reads the same outputs in its own
//! job (`cad-measure edits`).

mod png_read;

use k2_mpc_dxf::edit::check::{self_check, Intent};
use k2_mpc_dxf::edit::{self, Planned};
use k2_mpc_dxf::testgen::{self, splice_attrib, splice_object, splice_value, Ent, Eol, Ver};
use k2_mpc_dxf::{convert, structure, token, CadError, Limits};

fn plan(bytes: &[u8], verb: &str, args: &[&str]) -> Result<Planned, CadError> {
    edit::plan(bytes, verb, args)
}

/// The plan, or the row's failure naming the refusal.
fn landed(row: &str, bytes: &[u8], verb: &str, args: &[&str]) -> Planned {
    match plan(bytes, verb, args) {
        Ok(p) => p,
        Err(e) => panic!("{row}: {verb} {args:?} was refused: {e}"),
    }
}

fn refused_id(bytes: &[u8], verb: &str, args: &[&str]) -> String {
    match plan(bytes, verb, args) {
        Ok(p) => format!("landed ({} spans)", p.spans.len()),
        Err(e) => k2_mpc_dxf::pack::pack_id(e.code.id),
    }
}

/// A count of the plan's data (`plan.<k>`).
fn plan_count(p: &Planned, k: &str) -> usize {
    p.data
        .get("plan")
        .and_then(|v| v.get(k))
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as usize
}

/// Each pair of `bytes`: (code, value bytes, value range, start).
fn pairs(bytes: &[u8]) -> Vec<(i32, Vec<u8>, std::ops::Range<usize>, usize)> {
    let t = token::tokenize(bytes, &Limits::default()).expect("the output reads");
    t.pairs
        .iter()
        .enumerate()
        .map(|(i, p)| (p.code, t.value(i).to_vec(), p.value_range(), p.start()))
        .collect()
}

/// The pairs of the entity with handle `h` (its followers included), as (code, value).
fn entity_pairs(bytes: &[u8], h: u64) -> Vec<(i32, String)> {
    let l = Limits::default();
    let s = structure::walk(token::tokenize(bytes, &l).unwrap(), &l).unwrap();
    let e = s
        .entities
        .iter()
        .find(|e| {
            (e.head.first + 1..e.head.end)
                .find(|&i| s.tok.pairs[i].code == 5)
                .and_then(|i| k2_mpc_dxf::handle::parse(s.tok.value(i)))
                == Some(h)
        })
        .unwrap_or_else(|| panic!("no entity @h:{h:X}"));
    let end = e.followers.last().map_or(e.head.end, |f| f.end);
    (e.head.first..end)
        .map(|i| (s.tok.pairs[i].code, s.tok.text(i).into_owned()))
        .collect()
}

fn values(p: &[(i32, String)], code: i32) -> Vec<String> {
    p.iter()
        .filter(|(c, _)| *c == code)
        .map(|(_, v)| v.clone())
        .collect()
}

/// The edit sampler in each style the format allows.
fn variants() -> Vec<(String, testgen::Built)> {
    let mut out = Vec::new();
    for v in [
        Ver::R2000,
        Ver::R2004,
        Ver::R2007,
        Ver::R2010,
        Ver::R2013,
        Ver::R2018,
    ] {
        for (eol, pad) in [(Eol::Lf, false), (Eol::CrLf, true), (Eol::Mixed, false)] {
            let mut s = testgen::edit_sampler(v);
            s.opts.eol = eol;
            s.opts.pad = pad;
            s.opts.comments = pad;
            s.opts.bom = eol == Eol::CrLf;
            s.opts.lower_handles = eol == Eol::Mixed;
            out.push((format!("{}-{eol:?}-pad{pad}", v.acadver()), s.build()));
        }
    }
    out
}

/// One call of each verb on a built sampler.
fn calls(b: &testgen::Built) -> Vec<(&'static str, Vec<String>)> {
    let a = |l: &str| b.addr(l);
    vec![
        (
            "entity move",
            vec![
                a("wall"),
                a("dev"),
                a("lw"),
                "--by".into(),
                "1.5,-2".into(),
                "--unit".into(),
                "mm".into(),
            ],
        ),
        (
            "entity set",
            vec![
                a("wall"),
                a("lamp"),
                "--color".into(),
                "3".into(),
                "--ltype".into(),
                "CONTINUOUS".into(),
            ],
        ),
        (
            "attrib set",
            vec![
                a("dev"),
                "--tag".into(),
                "DEVICE".into(),
                "--value".into(),
                "CAM-07".into(),
            ],
        ),
        (
            "entity add",
            vec![
                "line".into(),
                "--from".into(),
                "0,0".into(),
                "--to".into(),
                "3,4".into(),
                "--unit".into(),
                "mm".into(),
                "--layer".into(),
                "A-WALL".into(),
            ],
        ),
        ("entity delete", vec![a("arc"), a("lamp")]),
        (
            "entity rotate",
            vec![
                a("wall"),
                a("dev"),
                a("room"),
                a("arc"),
                "--by".into(),
                "90".into(),
                "--about".into(),
                "1,1".into(),
                "--unit".into(),
                "mm".into(),
            ],
        ),
        (
            "entity scale",
            vec![
                a("lamp"),
                a("dev"),
                a("lw"),
                "--factor".into(),
                "1.5".into(),
                "--about".into(),
                "0,0".into(),
                "--unit".into(),
                "mm".into(),
            ],
        ),
        (
            "block insert",
            vec![
                "--block".into(),
                "TAGGED".into(),
                "--at".into(),
                "100,50".into(),
                "--rotate".into(),
                "90".into(),
                "--scale".into(),
                "2".into(),
                "--attr".into(),
                "DEVICE=CAM-50".into(),
                "--unit".into(),
                "mm".into(),
                "--layer".into(),
                "E-DEV".into(),
            ],
        ),
        (
            "text set",
            vec![a("room"), "--value".into(), "ROOM 202".into()],
        ),
        (
            "entity add",
            vec![
                "arc".into(),
                "--center".into(),
                "2,3".into(),
                "--radius".into(),
                "1.5".into(),
                "--start".into(),
                "0".into(),
                "--end".into(),
                "90".into(),
                "--unit".into(),
                "mm".into(),
            ],
        ),
        (
            "layer add",
            vec![
                "A-DOOR".into(),
                "--color".into(),
                "4".into(),
                "--lineweight".into(),
                "25".into(),
            ],
        ),
        (
            "layer set",
            vec![
                "A-WALL".into(),
                "--color".into(),
                "6".into(),
                "--off".into(),
                "--lock".into(),
                "--lineweight".into(),
                "50".into(),
            ],
        ),
        ("layer rename", vec!["ANNO".into(), "ANNOTATION".into()]),
    ]
}

/// untouched_units_exact: every verb on every style of the sampler plans only value lines,
/// whole-pair inserts at a pair's start and whole-pair removals; the output reads, with the
/// pair count the plan says. Plant: `SpanCoversCodeLine`.
#[test]
pub fn untouched_units_exact() {
    let mut planned = 0;
    for (name, b) in variants() {
        let before = pairs(&b.bytes);
        let values: Vec<std::ops::Range<usize>> = before.iter().map(|p| p.2.clone()).collect();
        let starts: std::collections::BTreeSet<usize> = before.iter().map(|p| p.3).collect();
        for (verb, args) in calls(&b) {
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            let p = landed("untouched_units_exact", &b.bytes, verb, &refs);
            for sp in &p.spans {
                let ok = if sp.lo == sp.hi {
                    starts.contains(&sp.lo) || sp.lo == b.bytes.len()
                } else if sp.with.is_empty() {
                    starts.contains(&sp.lo)
                        && (starts.iter().any(|s| *s == sp.hi) || sp.hi == b.bytes.len())
                } else {
                    values.iter().any(|r| r.start == sp.lo && r.end == sp.hi)
                };
                assert!(
                    ok,
                    "untouched_units_exact: {name}: {verb}: a range at {}..{} is neither a value \
                     line, a whole-pair insert nor a whole-pair removal",
                    sp.lo, sp.hi
                );
            }
            let after = pairs(&p.output);
            let ins = plan_count(&p, "pairs_inserted");
            let rem = plan_count(&p, "pairs_removed");
            assert_eq!(
                after.len() + rem,
                before.len() + ins,
                "untouched_units_exact: {name}: {verb}: the pair count"
            );
            planned += 1;
        }
    }
    println!("untouched_units_exact: {planned} plans over 18 styles");
}

/// style_kept: in a CRLF file with padded codes, every pair a verb writes ends its lines with
/// CRLF and pads its code. Plant: `EditStyleLeaks`.
#[test]
pub fn style_kept() {
    let mut s = testgen::edit_sampler(Ver::R2018);
    s.opts.eol = Eol::CrLf;
    s.opts.pad = true;
    let b = s.build();
    let mut written = 0;
    for (verb, args) in calls(&b) {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let p = landed("style_kept", &b.bytes, verb, &refs);
        for sp in p.spans.iter().filter(|sp| sp.lo == sp.hi) {
            let text = &sp.with;
            for (k, c) in text.iter().enumerate() {
                if *c == b'\n' {
                    assert!(
                        k > 0 && text[k - 1] == b'\r',
                        "style_kept: {verb}: a written line ends with LF alone"
                    );
                }
            }
            let first = text.split(|c| *c == b'\r').next().unwrap_or_default();
            let code = String::from_utf8_lossy(first.trim_ascii());
            assert!(
                first == format!("{code:>3}").as_bytes(),
                "style_kept: {verb}: a written code isn't padded as the file's are"
            );
            written += 1;
        }
    }
    assert!(written >= 2, "style_kept: inserts were written ({written})");
    println!("style_kept: {written} inserts in the file's style");
}

/// move_decimal_exact: a move adds in decimal on the file's own tokens: 1.1 + 0.1 is 1.2, 10.0
/// + 0.1 is 10.1, a coordinate moved by 0 keeps its token. Plant: `FloatDriftOnMove`.
#[test]
pub fn move_decimal_exact() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let p = landed(
        "move_decimal_exact",
        &b.bytes,
        "entity move",
        &[&b.addr("wall"), "--by", "0.1,0", "--unit", "mm"],
    );
    let e = entity_pairs(&p.output, b.handle("wall"));
    assert_eq!(
        (values(&e, 10), values(&e, 11)),
        (vec!["1.2".to_owned()], vec!["10.1".to_owned()]),
        "move_decimal_exact: the x values"
    );
    assert_eq!(
        (values(&e, 20), values(&e, 21)),
        (vec!["0.0".to_owned()], vec!["0.0".to_owned()]),
        "move_decimal_exact: y moved by 0 keeps its token"
    );
    println!("move_decimal_exact: 1.1 + 0.1 = 1.2, 10.0 + 0.1 = 10.1");
}

/// point_table: a move moves each kind's points and nothing else: an ellipse's major axis (a
/// vector) and a circle's radius stay, every vertex of a polyline moves, a block reference's
/// attributes move with it. Plants: `VectorMovedAsPoint`, `AttribsLeftBehind`.
#[test]
pub fn point_table() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let targets = ["ellipse", "lamp", "lw", "poly", "dev", "room", "note"];
    let mut args: Vec<String> = targets.iter().map(|l| b.addr(l)).collect();
    args.extend(["--by".into(), "10,5".into(), "--unit".into(), "mm".into()]);
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let p = landed("point_table", &b.bytes, "entity move", &refs);
    let el = entity_pairs(&p.output, b.handle("ellipse"));
    assert_eq!(
        (
            values(&el, 10),
            values(&el, 20),
            values(&el, 11),
            values(&el, 21)
        ),
        (
            vec!["15.0".to_owned()],
            vec!["10.0".to_owned()],
            vec!["2.0".to_owned()],
            vec!["1.0".to_owned()]
        ),
        "point_table: an ellipse's centre moves, its major axis doesn't"
    );
    let c = entity_pairs(&p.output, b.handle("lamp"));
    assert_eq!(
        (values(&c, 10), values(&c, 40)),
        (vec!["30.0".to_owned()], vec!["2.0".to_owned()]),
        "point_table: a circle's centre moves, its radius doesn't"
    );
    let lw = entity_pairs(&p.output, b.handle("lw"));
    assert_eq!(
        values(&lw, 10),
        vec!["10.0", "20.0", "20.0"],
        "point_table: every vertex moves"
    );
    let poly = entity_pairs(&p.output, b.handle("poly"));
    assert_eq!(
        values(&poly, 10),
        vec!["0.0", "10.0", "14.0", "14.0"],
        "point_table: a polyline's own 10 holds its elevation and stays; its vertices move"
    );
    let dev = entity_pairs(&p.output, b.handle("dev"));
    assert_eq!(
        values(&dev, 10),
        vec!["40.0", "40.0", "40.0"],
        "point_table: a block reference and its two attributes move together"
    );
    let note = entity_pairs(&p.output, b.handle("note"));
    assert_eq!(
        values(&note, 10),
        vec!["11.0"],
        "point_table: a multiline text's insertion point moves"
    );
    println!("point_table: 7 kinds moved by 10,5");
}

/// attrib_value_written: an attribute's value by tag, written as the file writes text: in a
/// 2000 file (code page 1252) `é` is its byte and a character the page lacks is `\U+XXXX`; in a
/// 2018 file, UTF-8. Either reads back the same. Plant: `CodepageIgnored`.
#[test]
pub fn attrib_value_written() {
    let value = "Caf\u{e9} \u{2116}5";
    for (v, want) in [
        (Ver::R2000, b"Caf\xe9 \\U+21165".to_vec()),
        (Ver::R2018, value.as_bytes().to_vec()),
    ] {
        let b = testgen::edit_sampler(v).build();
        let p = landed(
            "attrib_value_written",
            &b.bytes,
            "attrib set",
            &[&b.addr("dev"), "--tag", "LABEL", "--value", value],
        );
        let got: Vec<Vec<u8>> = p.spans.iter().map(|s| s.with.clone()).collect();
        assert_eq!(
            got,
            vec![want],
            "attrib_value_written: {}: the value line as written",
            v.acadver()
        );
        let read = k2_mpc_dxf::verbs::run(&p.output, "block show", &[&b.addr("dev"), "--attribs"])
            .expect("block show reads");
        assert!(
            read.data.to_json().contains("Caf\u{e9} \u{2116}5"),
            "attrib_value_written: {}: it reads back: {}",
            v.acadver(),
            read.data.to_json()
        );
    }
    println!("attrib_value_written: 2 versions");
}

/// set_props: a colour number replaces the true colour (`420` removed); a linetype goes in its
/// place in the common group (after the layer, before the colour). Plants: `TrueColourLeft`,
/// `PairOrderIgnored`.
#[test]
pub fn set_props() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let p = landed(
        "set_props",
        &b.bytes,
        "entity set",
        &[&b.addr("red"), "--color", "3"],
    );
    let e = entity_pairs(&p.output, b.handle("red"));
    assert_eq!(
        (values(&e, 62), values(&e, 420)),
        (vec!["3".to_owned()], Vec::<String>::new()),
        "set_props: a colour number replaces the true colour"
    );
    let p = landed(
        "set_props",
        &b.bytes,
        "entity set",
        &[&b.addr("red"), "--ltype", "CONTINUOUS"],
    );
    let codes: Vec<i32> = entity_pairs(&p.output, b.handle("red"))
        .iter()
        .map(|(c, _)| *c)
        .filter(|c| [8, 6, 62, 420].contains(c))
        .collect();
    assert_eq!(
        codes,
        vec![8, 6, 62, 420],
        "set_props: the linetype goes after the layer, before the colour"
    );
    println!("set_props: 2 changes");
}

/// adds_mint_above_hmax: a new entity's handle is above every handle owned or pointed at (a
/// dangling pointer included), and `$HANDSEED` is raised past it. Plants: `HmaxOwnedOnly`,
/// `HandseedLeft`.
#[test]
pub fn adds_mint_above_hmax() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    // an object pointing at a handle above every one owned
    let bytes = splice_object(
        &b.bytes,
        &[
            (0, "XRECORD"),
            (5, "E00"),
            (330, "C"),
            (100, "AcDbXrecord"),
            (340, "FF0"),
        ],
    );
    let p = plan(
        &bytes,
        "entity add",
        &[
            "text", "--at", "1,2", "--height", "2.5", "--value", "NEW", "--unit", "mm",
        ],
    );
    assert!(
        p.is_ok(),
        "adds_mint_above_hmax: the add lands: {:?}",
        p.as_ref().err()
    );
    let p = p.unwrap();
    assert_eq!(
        p.created,
        vec!["@h:FF1".to_owned()],
        "adds_mint_above_hmax: the handle is above the dangling pointer"
    );
    let seed = k2_mpc_dxf::verbs::run(&p.output, "header get", &["$HANDSEED"]).unwrap();
    assert!(
        seed.stdout.contains("\t5\tFF2"),
        "adds_mint_above_hmax: $HANDSEED raised past it: {}",
        seed.stdout
    );
    println!("adds_mint_above_hmax: @h:FF1, $HANDSEED FF2");
}

/// The drawings `handles_never_reused` runs on: the sampler with `$HANDSEED` as the generator
/// writes it, with none (a writer that leaves it out), and with a stale one (set back to `11`,
/// below every handle, after the first add: another program's save).
fn seed_cases() -> Vec<(&'static str, Vec<u8>, bool)> {
    let b = testgen::edit_sampler(Ver::R2018).build();
    vec![
        ("seeded", b.bytes.clone(), false),
        (
            "no $HANDSEED",
            testgen::splice_header_drop(&b.bytes, "$HANDSEED"),
            false,
        ),
        ("stale $HANDSEED", b.bytes, true),
    ]
}

/// `entity add line` at `x`, in millimetres.
fn line_at(x: &str) -> Vec<String> {
    vec![
        "line".to_owned(),
        "--from".to_owned(),
        format!("{x},0"),
        "--to".to_owned(),
        format!("{x},5"),
        "--unit".to_owned(),
        "mm".to_owned(),
    ]
}

/// `v` as `&str`s.
fn words(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}

/// The one handle a plan created.
fn created_handle(p: &Planned) -> Result<u64, String> {
    match p.created.as_slice() {
        [k] => k2_mpc_dxf::handle::from_addr(k).ok_or_else(|| format!("created key {k}")),
        other => Err(format!("{} entities created", other.len())),
    }
}

/// One case of `handles_never_reused`: add (the top handle), delete it, add again; the deleted
/// handle, the new one and the output's `$HANDSEED`, or the refusal that stopped it.
fn reuse_case(bytes: &[u8], stale: bool) -> Result<(u64, u64, Option<u64>), String> {
    let refused = |step: &str, e: CadError| format!("{step} refused: {e}");
    let first = plan(bytes, "entity add", &words(&line_at("1"))).map_err(|e| refused("add", e))?;
    let top = created_handle(&first)?;
    let mut out = first.output;
    if stale {
        out = testgen::splice_header_value(&out, "$HANDSEED", "11");
    }
    let addr = k2_mpc_dxf::handle::key(top);
    let gone = plan(&out, "entity delete", &[addr.as_str()]).map_err(|e| refused("delete", e))?;
    let again = plan(&gone.output, "entity add", &words(&line_at("2")))
        .map_err(|e| refused("second add", e))?;
    let new = created_handle(&again)?;
    Ok((top, new, doc_of(&again.output).handseed))
}

/// handles_never_reused: a new handle is above every handle the drawing has had, a deleted one
/// included. The highest entity (added first, so it holds the top handle) is deleted, then an
/// add mints above it, in a drawing with `$HANDSEED`, with none, and with a stale one; the
/// output's `$HANDSEED` ends above the new handle. (An agent's `@h:` read before the delete
/// must never name the new entity.) Plants: `SeedNotInserted`, `DeleteSeedLeft`.
#[test]
pub fn handles_never_reused() {
    let (mut seen, mut bad) = (Vec::new(), Vec::new());
    for (label, bytes, stale) in seed_cases() {
        let got = match reuse_case(&bytes, stale) {
            Ok((top, new, seed)) => {
                let got =
                    format!("{label}: deleted @h:{top:X}, minted @h:{new:X}, $HANDSEED {seed:X?}");
                if new <= top || !seed.is_some_and(|s| s > new) {
                    bad.push(got.clone());
                }
                got
            }
            Err(why) => {
                bad.push(format!("{label}: {why}"));
                format!("{label}: {why}")
            }
        };
        seen.push(got);
    }
    println!("handles_never_reused: {seen:?}");
    assert!(
        bad.is_empty(),
        "handles_never_reused: a handle the drawing has had was minted again, or $HANDSEED \
         isn't above it: {bad:?}"
    );
}

/// delete_cleans_known_refs: a delete takes the entity's followers (attributes, the end marker)
/// and its row of the draw-order table with it; another object pointing at it refuses the
/// delete (`DXF-E027`). Plants: `FollowersLeft`, `SortentsLeft`.
#[test]
pub fn delete_cleans_known_refs() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let p = plan(
        &b.bytes,
        "entity delete",
        &[&b.addr("dev"), &b.addr("lamp")],
    );
    assert!(
        p.is_ok(),
        "delete_cleans_known_refs: the delete lands: {:?}",
        p.as_ref().err()
    );
    let p = p.unwrap();
    let after = pairs(&p.output);
    let has = |code: i32, v: &str| after.iter().any(|x| x.0 == code && x.1 == v.as_bytes());
    assert!(
        !has(331, "A00"),
        "delete_cleans_known_refs: the draw-order row of the lamp is gone"
    );
    let attribs = after
        .iter()
        .filter(|x| x.0 == 0 && x.1 == b"ATTRIB")
        .count();
    let before = pairs(&b.bytes)
        .iter()
        .filter(|x| x.0 == 0 && x.1 == b"ATTRIB")
        .count();
    assert_eq!(
        attribs,
        before - 2,
        "delete_cleans_known_refs: the reference's two attributes went with it"
    );
    let pointed = splice_object(
        &b.bytes,
        &[
            (0, "XRECORD"),
            (5, "E00"),
            (330, "C"),
            (100, "AcDbXrecord"),
            (340, &format!("{:X}", b.handle("wall"))),
        ],
    );
    assert_eq!(
        refused_id(&pointed, "entity delete", &[&b.addr("wall")]),
        "DXF-E027",
        "delete_cleans_known_refs: a pointer the pack can't mend refuses"
    );
    println!("delete_cleans_known_refs: 2 deleted, 1 refused");
}

/// self_check_catches: the self-check refuses an output where a unit outside the plan changed
/// (b), where the pair count is off (a), and where a pointer still names what was removed (e).
/// Plant: `SelfCheckSkipped`.
#[test]
pub fn self_check_catches() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let wall = b.handle("wall");
    let lamp = b.handle("lamp");
    let mv = landed(
        "self_check_catches",
        &b.bytes,
        "entity move",
        &[&b.addr("wall"), "--by", "1,0", "--unit", "mm"],
    );
    let intent = Intent {
        changed: [wall].into(),
        hmax: 0,
        ..Intent::default()
    };
    let mut caught = Vec::new();
    // (b): the lamp's radius changed too
    let stray = splice_value(&mv.output, lamp, 40, "9.0");
    caught.push(("b", self_check(&b.bytes, &stray, &intent, 0, 0)));
    // (a): a pair the plan didn't insert
    let extra = testgen::splice_insert(&mv.output, wall, 8, 999, "a comment");
    caught.push(("a", self_check(&b.bytes, &extra, &intent, 0, 0)));
    // (e): the lamp cut, its draw-order row left
    let cut = testgen::splice_delete(&b.bytes, lamp);
    let removed = Intent {
        removed: [lamp].into(),
        ..Intent::default()
    };
    let pairs_cut = pairs(&b.bytes).len() - pairs(&cut).len();
    caught.push(("e", self_check(&b.bytes, &cut, &removed, 0, pairs_cut)));
    for (check, r) in &caught {
        match r {
            Err(e) => assert!(
                e.code.id == "DXF-E090" && e.why.contains(&format!("({check})")),
                "self_check_catches: ({check}) refused as itself: {e}"
            ),
            Ok(()) => panic!("self_check_catches: ({check}) wasn't caught"),
        }
    }
    assert!(
        self_check(&b.bytes, &mv.output, &intent, 0, 0).is_ok(),
        "self_check_catches: the honest move passes"
    );
    println!("self_check_catches: 3 caught, the honest move passes");
}

/// honest_edits_land: every entity the rules allow takes each verb: a move, a colour, a delete,
/// a turn and a scale (a dynamic block's reference and an entity on a frozen layer included),
/// both references' attributes, the texts' values, and a reference of each block a reference can
/// name (one whose annotative mark is off included). Plants: `DynblockAttribRefused`,
/// `LockedReadAsFrozen`, `AnnotativeReadLoose`.
#[test]
pub fn honest_edits_land() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let honest = [
        "wall", "red", "lamp", "arc", "lw", "poly", "room", "note", "ellipse", "dev", "dyn",
        "twice", "frozen", "title",
    ];
    let mut landed_n = 0;
    for l in honest {
        let a = b.addr(l);
        for (verb, args) in [
            (
                "entity move",
                vec![a.as_str(), "--by", "1,1", "--unit", "mm"],
            ),
            ("entity set", vec![a.as_str(), "--color", "2"]),
            ("entity delete", vec![a.as_str()]),
            (
                "entity rotate",
                vec![a.as_str(), "--by", "30", "--about", "0,0", "--unit", "mm"],
            ),
            (
                "entity scale",
                vec![
                    a.as_str(),
                    "--factor",
                    "2",
                    "--about",
                    "0,0",
                    "--unit",
                    "mm",
                ],
            ),
        ] {
            landed("honest_edits_land", &b.bytes, verb, &args);
            landed_n += 1;
        }
    }
    for l in ["dev", "dyn"] {
        landed(
            "honest_edits_land",
            &b.bytes,
            "attrib set",
            &[&b.addr(l), "--tag", "DEVICE", "--value", "CAM-99"],
        );
        landed_n += 1;
    }
    landed(
        "honest_edits_land",
        &b.bytes,
        "attrib set",
        &[
            &b.addr("twice"),
            "--tag",
            "DEVICE",
            "--nth",
            "2",
            "--value",
            "C",
        ],
    );
    for kind in [
        vec!["line", "--from", "0,0", "--to", "1,1"],
        vec![
            "polyline",
            "--points",
            "0,0;1,0;1,1",
            "--closed",
            "--bulges",
            "0,0.5,0",
        ],
        vec![
            "text", "--at", "5,5", "--height", "1", "--value", "X", "--align", "center",
        ],
    ] {
        let mut a = kind.clone();
        a.extend(["--unit", "mm", "--layer", "FROZEN"]);
        landed("honest_edits_land", &b.bytes, "entity add", &a);
        landed_n += 1;
    }
    for l in ["room", "title"] {
        landed(
            "honest_edits_land",
            &b.bytes,
            "text set",
            &[&b.addr(l), "--value", "NEW"],
        );
        landed_n += 1;
    }
    for block in ["TAGGED", "PLAINMARK", "DEV"] {
        landed(
            "honest_edits_land",
            &b.bytes,
            "block insert",
            &[
                "--block", block, "--at", "1,1", "--unit", "mm", "--layer", "FROZEN",
            ],
        );
        landed_n += 1;
    }
    println!("honest_edits_land: {} edits land", landed_n + 1);
}

/// refusals_named: each refusal comes with its own id, and nothing is planned; the verbs that
/// turn, scale, insert and set a text too (a block that is missing, an external reference, a layout, anonymous, annotative or
/// dynamic; an attribute a reference can't set; a text set on what isn't a single-line text).
/// Plants: `ProxyWritten`, `AnnotativeIgnored`.
#[test]
pub fn refusals_named() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let mv = |l: &str| {
        vec![
            b.addr(l),
            "--by".into(),
            "1,0".into(),
            "--unit".into(),
            "mm".into(),
        ]
    };
    let field = {
        let bytes = splice_attrib(
            &b.bytes,
            b.handle("dev"),
            "DEVICE",
            &[(102, "{ACAD_XDICTIONARY"), (360, "E00"), (102, "}")],
        );
        let attrib = {
            let l = Limits::default();
            let s = structure::walk(token::tokenize(&bytes, &l).unwrap(), &l).unwrap();
            let d = convert::doc(&s);
            let i = d
                .entities
                .iter()
                .position(|e| e.handle == Some(b.handle("dev")))
                .unwrap();
            d.entities[i].extra.as_ref().unwrap().attribs[0]
                .handle
                .unwrap()
        };
        splice_object(
            &bytes,
            &[
                (0, "DICTIONARY"),
                (5, "E00"),
                (330, &format!("{attrib:X}")),
                (100, "AcDbDictionary"),
                (3, "ACAD_FIELD"),
                (360, "E01"),
            ],
        )
    };
    let multiline = splice_attrib(
        &b.bytes,
        b.handle("dev"),
        "LABEL",
        &[(101, "Embedded Object")],
    );
    let r12 = testgen::sampler(Ver::R12).build();
    let no_handle = testgen::Spec::new(Ver::R2018)
        .model(Ent::line([0.0, 0.0], [1.0, 0.0]).label("a"))
        .model(Ent::line([0.0, 1.0], [1.0, 1.0]).no_handle())
        .build();
    let s = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect::<Vec<String>>();
    let ins = |block: &str, more: &[&str]| {
        let mut v = s(&["--block", block, "--at", "0,0", "--unit", "mm"]);
        v.extend(s(more));
        v
    };
    let cases: Vec<(&str, &[u8], &str, Vec<String>)> = vec![
        ("DXF-E043", &b.bytes, "entity move", mv("proxy")),
        ("DXF-E045", &b.bytes, "entity move", mv("locked")),
        ("DXF-E042", &b.bytes, "entity move", mv("xrefline")),
        ("DXF-E044", &b.bytes, "entity move", mv("in-dyn")),
        ("DXF-E044", &b.bytes, "entity move", mv("in-dyn-def")),
        ("DXF-E046", &b.bytes, "entity move", mv("in-block")),
        (
            "DXF-E047",
            &b.bytes,
            "attrib set",
            s(&[&b.addr("dev"), "--tag", "NOPE", "--value", "x"]),
        ),
        (
            "DXF-E011",
            &b.bytes,
            "attrib set",
            s(&[&b.addr("twice"), "--tag", "DEVICE", "--value", "x"]),
        ),
        (
            "DXF-E048",
            &field,
            "attrib set",
            s(&[&b.addr("dev"), "--tag", "DEVICE", "--value", "x"]),
        ),
        (
            "DXF-E049",
            &multiline,
            "attrib set",
            s(&[&b.addr("dev"), "--tag", "DEVICE", "--value", "x"]),
        ),
        (
            "DXF-E040",
            &r12.bytes,
            "entity move",
            s(&["@h:1", "--by", "1,0", "--unit", "mm"]),
        ),
        (
            "DXF-E041",
            &no_handle.bytes,
            "entity move",
            s(&[&no_handle.addr("a"), "--by", "1,0", "--unit", "mm"]),
        ),
        // the verbs that write `$HANDSEED` (an add, a delete) never reach a file without handles:
        // R12, or one whose entities have none, is refused before any plan
        ("DXF-E040", &r12.bytes, "entity add", line_at("1")),
        ("DXF-E040", &r12.bytes, "entity delete", s(&["@h:1"])),
        ("DXF-E041", &no_handle.bytes, "entity add", line_at("1")),
        (
            "DXF-E041",
            &no_handle.bytes,
            "entity delete",
            s(&[&no_handle.addr("a")]),
        ),
        (
            "DXF-E022",
            &b.bytes,
            "entity move",
            s(&[&b.addr("wall"), "--by", "1,0", "--unit", "in"]),
        ),
        (
            "DXF-E020",
            &b.bytes,
            "entity set",
            s(&[&b.addr("wall"), "--layer", "NO-SUCH"]),
        ),
        (
            "DXF-E045",
            &b.bytes,
            "entity set",
            s(&[&b.addr("wall"), "--layer", "LOCKED"]),
        ),
        (
            "DXF-E053",
            &b.bytes,
            "entity set",
            s(&[&b.addr("wall"), "--ltype", "NO-SUCH"]),
        ),
        (
            "DXF-E054",
            &b.bytes,
            "attrib set",
            s(&[&b.addr("dev"), "--tag", "DEVICE", "--value", "two\nlines"]),
        ),
        ("DXF-E010", &b.bytes, "entity delete", s(&["@h:FFFFF"])),
        (
            "DXF-E043",
            &b.bytes,
            "entity rotate",
            s(&[
                &b.addr("proxy"),
                "--by",
                "90",
                "--about",
                "0,0",
                "--unit",
                "mm",
            ]),
        ),
        (
            "DXF-E045",
            &b.bytes,
            "entity scale",
            s(&[
                &b.addr("locked"),
                "--factor",
                "2",
                "--about",
                "0,0",
                "--unit",
                "mm",
            ]),
        ),
        (
            "DXF-E022",
            &b.bytes,
            "entity rotate",
            s(&[
                &b.addr("wall"),
                "--by",
                "90",
                "--about",
                "0,0",
                "--unit",
                "in",
            ]),
        ),
        (
            "DXF-E021",
            &b.bytes,
            "text set",
            s(&[&b.addr("note"), "--value", "x"]),
        ),
        (
            "DXF-E021",
            &b.bytes,
            "text set",
            s(&[&b.addr("dev"), "--value", "x"]),
        ),
        (
            "DXF-E054",
            &b.bytes,
            "text set",
            s(&[&b.addr("room"), "--value", "a\nb\u{7}"]),
        ),
        ("DXF-E051", &b.bytes, "block insert", ins("NO-SUCH", &[])),
        ("DXF-E051", &b.bytes, "block insert", ins("BACK", &[])),
        (
            "DXF-E051",
            &b.bytes,
            "block insert",
            ins("*Model_Space", &[]),
        ),
        ("DXF-E051", &b.bytes, "block insert", ins("*U7", &[])),
        ("DXF-E051", &b.bytes, "block insert", ins("ANNOBLK", &[])),
        ("DXF-E043", &b.bytes, "block insert", ins("PROXYBLK", &[])),
        ("DXF-E044", &b.bytes, "block insert", ins("DYN", &[])),
        (
            "DXF-E047",
            &b.bytes,
            "block insert",
            ins("TAGGED", &["--attr", "NOPE=1"]),
        ),
        (
            "DXF-E047",
            &b.bytes,
            "block insert",
            ins("TAGGED", &["--attr", "MAKER=X"]),
        ),
        (
            "DXF-E045",
            &b.bytes,
            "block insert",
            ins("TAGGED", &["--layer", "LOCKED"]),
        ),
    ];
    let mut n = 0;
    for (want, bytes, verb, args) in &cases {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        assert_eq!(
            refused_id(bytes, verb, &refs),
            *want,
            "refusals_named: {verb} {args:?}"
        );
        n += 1;
    }
    println!("refusals_named: {n} refusals, each by its own id");
}

/// The model of `bytes`, read as the index reads it.
fn doc_of(bytes: &[u8]) -> k2_mpc_dxf::Doc {
    let l = Limits::default();
    convert::doc(&structure::walk(token::tokenize(bytes, &l).unwrap(), &l).unwrap())
}

fn num(v: &str) -> f64 {
    v.trim().parse().unwrap_or(f64::NAN)
}

/// rotate_turns_points_and_angles: a quarter turn about a point is exact on the file's tokens
/// (a line's ends, an ellipse's major axis turned as a vector); the angles of an arc, a text and
/// a block reference with its attributes gain the turn (written in where the entity had none,
/// put in [0, 360)); a turn of 30 degrees reads back within a unit in the last place. Plants:
/// `QuarterTurnInFloat`, `AngleNotTurned`.
#[test]
pub fn rotate_turns_points_and_angles() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let targets = ["wall", "ellipse", "arc", "room", "dev"];
    let mut args: Vec<String> = targets.iter().map(|l| b.addr(l)).collect();
    args.extend(
        ["--by", "90", "--about", "1,1", "--unit", "mm"]
            .iter()
            .map(|x| (*x).to_owned()),
    );
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let p = landed(
        "rotate_turns_points_and_angles",
        &b.bytes,
        "entity rotate",
        &refs,
    );
    let wall = entity_pairs(&p.output, b.handle("wall"));
    assert_eq!(
        (
            values(&wall, 10),
            values(&wall, 20),
            values(&wall, 11),
            values(&wall, 21)
        ),
        (
            vec!["2.0".to_owned()],
            vec!["1.1".to_owned()],
            vec!["2.0".to_owned()],
            vec!["10.0".to_owned()]
        ),
        "rotate_turns_points_and_angles: a quarter turn about 1,1 is exact"
    );
    let el = entity_pairs(&p.output, b.handle("ellipse"));
    assert_eq!(
        (values(&el, 11), values(&el, 21)),
        (vec!["-1.0".to_owned()], vec!["2.0".to_owned()]),
        "rotate_turns_points_and_angles: the major axis turns as a vector"
    );
    let arc = entity_pairs(&p.output, b.handle("arc"));
    let ang =
        |v: &[(i32, String)], c: i32| values(v, c).iter().map(|x| num(x)).collect::<Vec<f64>>();
    assert_eq!(
        (ang(&arc, 50), ang(&arc, 51)),
        (vec![90.0], vec![270.0]),
        "rotate_turns_points_and_angles: an arc's ends turn"
    );
    let room = entity_pairs(&p.output, b.handle("room"));
    assert_eq!(
        ang(&room, 50),
        vec![90.0],
        "rotate_turns_points_and_angles: a text gains its rotation"
    );
    let dev = entity_pairs(&p.output, b.handle("dev"));
    assert_eq!(
        ang(&dev, 50),
        vec![90.0, 90.0, 90.0],
        "rotate_turns_points_and_angles: a block reference and its two attributes turn"
    );
    // any other angle, in f64
    let p = landed(
        "rotate_turns_points_and_angles",
        &b.bytes,
        "entity rotate",
        &[
            &b.addr("lamp"),
            "--by",
            "30",
            "--about",
            "0,0",
            "--unit",
            "mm",
        ],
    );
    let lamp = entity_pairs(&p.output, b.handle("lamp"));
    let (sin, cos) = 30f64.to_radians().sin_cos();
    let want = [20.0 * cos - 20.0 * sin, 20.0 * sin + 20.0 * cos];
    let got = [num(&values(&lamp, 10)[0]), num(&values(&lamp, 20)[0])];
    assert!(
        (got[0] - want[0]).abs() < 1e-12 && (got[1] - want[1]).abs() < 1e-12,
        "rotate_turns_points_and_angles: 30 degrees: {got:?}, expected {want:?}"
    );
    println!("rotate_turns_points_and_angles: 5 kinds a quarter turn, 1 by 30");
}

/// scale_sizes_and_points: a scale about a point moves points from it by the factor and scales
/// sizes (a circle's radius, a text's height, a block reference's scales written in, its
/// attributes' heights), exactly in decimal (3.0 by 0.1 is 0.3). Plants: `ScaleAboutOrigin`,
/// `SizesLeft`, `ScaleInFloat`.
#[test]
pub fn scale_sizes_and_points() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let p = landed(
        "scale_sizes_and_points",
        &b.bytes,
        "entity scale",
        &[
            &b.addr("lamp"),
            &b.addr("room"),
            &b.addr("dev"),
            "--factor",
            "2",
            "--about",
            "10,10",
            "--unit",
            "mm",
        ],
    );
    let lamp = entity_pairs(&p.output, b.handle("lamp"));
    assert_eq!(
        (values(&lamp, 10), values(&lamp, 20), values(&lamp, 40)),
        (
            vec!["30.0".to_owned()],
            vec!["30.0".to_owned()],
            vec!["4.0".to_owned()]
        ),
        "scale_sizes_and_points: a circle's centre from 10,10 and its radius"
    );
    let room = entity_pairs(&p.output, b.handle("room"));
    assert_eq!(
        (values(&room, 10), values(&room, 40)),
        (vec!["-8.0".to_owned()], vec!["5.0".to_owned()]),
        "scale_sizes_and_points: a text's point and height"
    );
    let dev = entity_pairs(&p.output, b.handle("dev"));
    assert_eq!(
        (values(&dev, 41), values(&dev, 42), values(&dev, 43)),
        (
            vec!["2".to_owned()],
            vec!["2".to_owned()],
            vec!["2".to_owned()]
        ),
        "scale_sizes_and_points: a block reference's scales written in"
    );
    let p = landed(
        "scale_sizes_and_points",
        &b.bytes,
        "entity scale",
        &[
            &b.addr("poly"),
            "--factor",
            "0.1",
            "--about",
            "0,0",
            "--unit",
            "mm",
        ],
    );
    let poly = entity_pairs(&p.output, b.handle("poly"));
    assert_eq!(
        values(&poly, 20),
        vec!["0.0", "0.0", "0.0", "0.3"],
        "scale_sizes_and_points: 3.0 by 0.1 is 0.3, in decimal"
    );
    println!("scale_sizes_and_points: 4 kinds by 2 about 10,10, a polyline by 0.1");
}

/// block_insert_places_attribs: a reference of a block with attribute definitions is written
/// with an attribute per settable definition (a constant one has none), each placed as the
/// reference places its block (`Doc::place`), its height scaled and its rotation turned, its
/// value the call's or the default, on the reference's layer when the definition is on `0`; the
/// block record's list of references gains it; `$HANDSEED` is past every new handle. Plants:
/// `AttribsUnplaced`, `ConstantAttdefWritten`, `BlkrefsLeft`.
#[test]
pub fn block_insert_places_attribs() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let p = landed(
        "block_insert_places_attribs",
        &b.bytes,
        "block insert",
        &[
            "--block",
            "TAGGED",
            "--at",
            "100,50",
            "--rotate",
            "90",
            "--scale",
            "2",
            "--attr",
            "DEVICE=CAM-50",
            "--unit",
            "mm",
            "--layer",
            "E-DEV",
        ],
    );
    assert_eq!(
        p.created.len(),
        1,
        "block_insert_places_attribs: one reference"
    );
    let h = k2_mpc_dxf::handle::from_addr(&p.created[0]).unwrap();
    let d = doc_of(&p.output);
    let i = d.entities.iter().position(|e| e.handle == Some(h)).unwrap();
    let e = &d.entities[i];
    let atts = &e.extra.as_ref().expect("its attributes").attribs;
    let got: Vec<(&str, &str)> = atts.iter().map(|a| (&*a.tag, &*a.value)).collect();
    assert_eq!(
        got,
        vec![("DEVICE", "CAM-50"), ("LABEL", "L")],
        "block_insert_places_attribs: one attribute per settable definition"
    );
    // each where Doc::place puts its definition's point
    for (a, def) in atts.iter().zip([[1.0, 1.5], [1.0, 0.5]]) {
        let want = d.place(i, def).unwrap();
        let at = a.at.unwrap();
        assert!(
            (at[0] - want[0]).abs() < 1e-9 && (at[1] - want[1]).abs() < 1e-9,
            "block_insert_places_attribs: {} at {at:?}, placed {want:?}",
            a.tag
        );
    }
    let pairs = entity_pairs(&p.output, h);
    assert_eq!(
        (values(&pairs, 40), values(&pairs, 50), values(&pairs, 8)),
        (
            vec!["0.50".to_owned(), "0.50".to_owned()],
            vec!["90".to_owned(), "90".to_owned(), "90".to_owned()],
            vec![
                "E-DEV".to_owned(),
                "E-DEV".to_owned(),
                "ANNO".to_owned(),
                "E-DEV".to_owned()
            ]
        ),
        "block_insert_places_attribs: heights, rotations, layers (the reference, its \
         attributes, its end)"
    );
    let all = pairs_of(&p.output);
    let key = format!("{h:X}");
    let listed = all
        .windows(2)
        .any(|w| w[0].0 == 331 && w[0].1 == key && w[1].0 == 102 && w[1].1 == "}");
    assert!(
        listed,
        "block_insert_places_attribs: the block record lists the new reference"
    );
    let seed = k2_mpc_dxf::verbs::run(&p.output, "header get", &["$HANDSEED"]).unwrap();
    assert!(
        seed.stdout.contains(&format!("\t5\t{:X}", h + 4)),
        "block_insert_places_attribs: $HANDSEED past the reference, 2 attributes and its end: {}",
        seed.stdout
    );
    println!("block_insert_places_attribs: @h:{key}, 2 attributes placed");
}

fn pairs_of(bytes: &[u8]) -> Vec<(i32, String)> {
    let t = token::tokenize(bytes, &Limits::default()).unwrap();
    (0..t.pairs.len())
        .map(|i| (t.pairs[i].code, t.text(i).trim().to_owned()))
        .collect()
}

/// text_set_written: a single-line text's value, written as the file writes text (a 2000 file's
/// code page, `\U+` for what it lacks; UTF-8 from 2007), reads back as given.
#[test]
pub fn text_set_written() {
    let value = "Caf\u{e9} \u{2116}5";
    for (v, want) in [
        (Ver::R2000, b"Caf\xe9 \\U+21165".to_vec()),
        (Ver::R2018, value.as_bytes().to_vec()),
    ] {
        let b = testgen::edit_sampler(v).build();
        let p = landed(
            "text_set_written",
            &b.bytes,
            "text set",
            &[&b.addr("room"), "--value", value],
        );
        let got: Vec<Vec<u8>> = p.spans.iter().map(|s| s.with.clone()).collect();
        assert_eq!(got, vec![want], "text_set_written: {}", v.acadver());
        let d = doc_of(&p.output);
        let room = d
            .entities
            .iter()
            .find(|e| e.handle == Some(b.handle("room")))
            .unwrap();
        assert_eq!(
            room.text.as_deref(),
            Some(value),
            "text_set_written: {} reads back",
            v.acadver()
        );
    }
    println!("text_set_written: 2 versions");
}

/// rotate_noise_snapped: a turn by an angle that isn't a quarter is computed in `f64`; a
/// coordinate that comes out zero but for the sine's and cosine's last bits (a text at 1,1 turned
/// 45 degrees about the origin: x is 1.1e-16) is written 0.0, so the bytes are the same on every
/// platform. Plant: `RotateNoiseKept`.
#[test]
pub fn rotate_noise_snapped() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let p = landed(
        "rotate_noise_snapped",
        &b.bytes,
        "entity rotate",
        &[
            &b.addr("room"),
            "--by",
            "45",
            "--about",
            "0,0",
            "--unit",
            "mm",
        ],
    );
    let room = entity_pairs(&p.output, b.handle("room"));
    assert_eq!(
        values(&room, 10),
        vec!["0.0".to_owned()],
        "rotate_noise_snapped: x at the noise of 45 degrees is 0.0"
    );
    let y = num(&values(&room, 20)[0]);
    assert!(
        (y - std::f64::consts::SQRT_2).abs() < 1e-12,
        "rotate_noise_snapped: y is sqrt 2: {y}"
    );
    println!("rotate_noise_snapped: x 0.0, y {y}");
}

/// `bytes` with `$CLAYER` set to `layer` (our own splice of its value line).
fn with_clayer(bytes: &[u8], layer: &str) -> Vec<u8> {
    let t = token::tokenize(bytes, &Limits::default()).unwrap();
    let i = (0..t.pairs.len())
        .find(|&i| t.pairs[i].code == 9 && t.text(i).trim() == "$CLAYER")
        .expect("the drawing has $CLAYER");
    let r = t.pairs[i + 1].value_range();
    [&bytes[..r.start], layer.as_bytes(), &bytes[r.end..]].concat()
}

fn draw_header(bytes: &[u8]) -> k2_mpc_base::errors::Value {
    k2_mpc_dxf::verbs::run(bytes, "draw header", &["--version", "1"])
        .expect("draw header reads")
        .data
}

/// header_blocks_match_block_insert: the draw header's blocks say what `block insert` does with
/// each: for every named block of the drawing's own, `dynamic: true` exactly when block insert
/// refuses it as dynamic (`DXF-E044`) and `annotative: true` exactly when it refuses it as
/// annotative (`DXF-E051`, annotative); and a block's `attdefs` are its attribute definitions in
/// the file's order (tag, default, constant, prompt). Plant: `HeaderDynamicMissed`.
#[test]
pub fn header_blocks_match_block_insert() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let h = draw_header(&b.bytes);
    let blocks = match h.get("blocks") {
        Some(k2_mpc_base::errors::Value::List(l)) => l.clone(),
        _ => panic!("header_blocks_match_block_insert: no blocks"),
    };
    let mut checked = 0;
    for blk in &blocks {
        let name = blk.get("name").and_then(|v| v.as_str()).unwrap().to_owned();
        let flag = |k: &str| match blk.get(k) {
            Some(k2_mpc_base::errors::Value::Bool(x)) => *x,
            other => panic!("header_blocks_match_block_insert: {name}: {k} is {other:?}"),
        };
        let (dynamic, annotative) = (flag("dynamic"), flag("annotative"));
        if flag("anon") || flag("xref") {
            continue;
        }
        let r = plan(
            &b.bytes,
            "block insert",
            &["--block", &name, "--at", "0,0", "--unit", "mm"],
        );
        let (code, why) = match &r {
            Ok(_) => (String::new(), String::new()),
            Err(e) => (k2_mpc_dxf::pack::pack_id(e.code.id), e.why.clone()),
        };
        assert_eq!(
            (dynamic, annotative),
            (
                code == "DXF-E044",
                code == "DXF-E051" && why.contains("annotative")
            ),
            "header_blocks_match_block_insert: {name}: block insert gives {code} {why}"
        );
        checked += 1;
    }
    let tagged = blocks
        .iter()
        .find(|x| x.get("name").and_then(|v| v.as_str()) == Some("TAGGED"))
        .unwrap();
    let defs: Vec<(String, String, bool, String)> = match tagged.get("attdefs") {
        Some(k2_mpc_base::errors::Value::List(l)) => l
            .iter()
            .map(|d| {
                let s = |k: &str| d.get(k).and_then(|v| v.as_str()).unwrap_or("").to_owned();
                let c = matches!(
                    d.get("constant"),
                    Some(k2_mpc_base::errors::Value::Bool(true))
                );
                (s("tag"), s("default"), c, s("prompt"))
            })
            .collect(),
        other => panic!("header_blocks_match_block_insert: TAGGED's attdefs: {other:?}"),
    };
    let want = |t: &str, d: &str, c: bool| (t.to_owned(), d.to_owned(), c, t.to_owned());
    assert_eq!(
        defs,
        vec![
            want("DEVICE", "CAM-00", false),
            want("LABEL", "L", false),
            want("MAKER", "ACME", true)
        ],
        "header_blocks_match_block_insert: TAGGED's attribute definitions"
    );
    assert!(
        checked >= 5,
        "header_blocks_match_block_insert: {checked} blocks"
    );
    println!(
        "header_blocks_match_block_insert: {checked} blocks, the flags as block insert judges"
    );
}

/// entity_add_lands_on_current_layer: the draw header's `current_layer` is the drawing's
/// `$CLAYER` by the layers list's address, and an add or an insert that names no layer lands on
/// it. Plant: `CurrentLayerAsZero`.
#[test]
pub fn entity_add_lands_on_current_layer() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let bytes = with_clayer(&b.bytes, "E-DEV");
    let h = draw_header(&bytes);
    let layers = match h.get("layers") {
        Some(k2_mpc_base::errors::Value::List(l)) => l.clone(),
        _ => panic!("no layers"),
    };
    let edev = layers
        .iter()
        .find(|l| l.get("name").and_then(|v| v.as_str()) == Some("E-DEV"))
        .and_then(|l| l.get("handle"))
        .and_then(|v| v.as_str())
        .unwrap()
        .to_owned();
    assert_eq!(
        h.get("current_layer").and_then(|v| v.as_str()),
        Some(edev.as_str()),
        "entity_add_lands_on_current_layer: the header's current layer"
    );
    let add = landed(
        "entity_add_lands_on_current_layer",
        &bytes,
        "entity add",
        &["line", "--from", "0,0", "--to", "1,1", "--unit", "mm"],
    );
    let ins = landed(
        "entity_add_lands_on_current_layer",
        &bytes,
        "block insert",
        &["--block", "TAGGED", "--at", "0,0", "--unit", "mm"],
    );
    for (what, p) in [("entity add", &add), ("block insert", &ins)] {
        let h = k2_mpc_dxf::handle::from_addr(&p.created[0]).unwrap();
        let d = doc_of(&p.output);
        let e = d.entities.iter().find(|e| e.handle == Some(h)).unwrap();
        assert_eq!(
            &*e.layer, "E-DEV",
            "entity_add_lands_on_current_layer: {what} with no --layer"
        );
    }
    println!("entity_add_lands_on_current_layer: {edev}, both land on it");
}

/// The layer named `name` of `bytes` (case-insensitive).
fn layer_of(bytes: &[u8], name: &str) -> k2_mpc_dxf::Doc {
    let d = doc_of(bytes);
    assert!(
        d.layer_named(name).is_some(),
        "the drawing has no layer {name}"
    );
    d
}

/// The `70` count the LAYER table's head states.
fn layer_count_stated(bytes: &[u8]) -> usize {
    let l = Limits::default();
    let s = structure::walk(token::tokenize(bytes, &l).unwrap(), &l).unwrap();
    let t = s.table("LAYER").expect("a layer table");
    (t.head.first + 1..t.head.end)
        .find(|&i| s.tok.pairs[i].code == 70)
        .map(|i| s.text(i).trim().parse().unwrap())
        .expect("the table states its count")
}

/// layer_add_then_draw: `layer add` writes a new layer record after the table's last, its
/// handle above every handle and `$HANDSEED` past it, the table's count one more; its colour,
/// linetype (as the table spells it) and lineweight read back; then an entity added on it lands
/// there, and a circle and an arc too.
#[test]
pub fn layer_add_then_draw() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let before = doc_of(&b.bytes);
    let n = layer_count_stated(&b.bytes);
    let p = landed(
        "layer_add_then_draw",
        &b.bytes,
        "layer add",
        &[
            "A-DOOR",
            "--color",
            "4",
            "--ltype",
            "continuous",
            "--lineweight",
            "25",
        ],
    );
    let d = layer_of(&p.output, "A-DOOR");
    let l = &d.layers[d.layer_named("A-DOOR").unwrap()];
    let h = l.handle.expect("the new layer has a handle");
    assert_eq!(
        (
            l.color,
            l.ltype.as_deref(),
            l.lw.as_deref().map(str::trim),
            l.frozen,
            l.locked
        ),
        (Some(4), Some("CONTINUOUS"), Some("25"), false, false),
        "layer_add_then_draw: the new layer's facts"
    );
    assert!(
        h > before.hmax.unwrap() && d.handseed.unwrap() > h,
        "layer_add_then_draw: the handle {h:X} is above every handle and $HANDSEED past it"
    );
    assert_eq!(
        d.layers.last().map(|x| x.name.as_str()),
        Some("A-DOOR"),
        "layer_add_then_draw: after the table's last record"
    );
    assert_eq!(
        layer_count_stated(&p.output),
        n + 1,
        "layer_add_then_draw: the table's count"
    );
    assert_eq!(
        p.created,
        vec![k2_mpc_dxf::handle::key(h)],
        "layer_add_then_draw: the new layer declared"
    );
    let rows = p
        .data
        .get("tables")
        .map(|v| v.to_json())
        .unwrap_or_default();
    assert!(
        rows.contains("\"added\"") && rows.contains("A-DOOR"),
        "layer_add_then_draw: the table row: {rows}"
    );
    // draw on it: a line, a circle, an arc
    let mut bytes = p.output.clone();
    let shapes: [&[&str]; 3] = [
        &["line", "--from", "0,0", "--to", "3,0"],
        &["circle", "--center", "1,1", "--radius", "0.5"],
        &[
            "arc", "--center", "2,2", "--radius", "1", "--start", "0", "--end", "180",
        ],
    ];
    for shape in shapes {
        let mut args = shape.to_vec();
        args.extend(["--unit", "mm", "--layer", "A-DOOR"]);
        let q = landed("layer_add_then_draw", &bytes, "entity add", &args);
        let e = k2_mpc_dxf::handle::from_addr(&q.created[0]).unwrap();
        let d = doc_of(&q.output);
        let ent = d.entities.iter().find(|x| x.handle == Some(e)).unwrap();
        assert_eq!(
            (&*ent.layer, &*ent.kind),
            ("A-DOOR", shape[0].to_ascii_uppercase().as_str()),
            "layer_add_then_draw: {} on the new layer",
            shape[0]
        );
        bytes = q.output;
    }
    println!("layer_add_then_draw: A-DOOR @h:{h:X}, a line, a circle and an arc on it");
}

/// entity_add_circle_and_arc: a circle's centre and radius, and an arc's with its angles in
/// degrees, are written as given; a radius of 0 or less, and an arc without its angles, refuse
/// as usage.
#[test]
pub fn entity_add_circle_and_arc() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let c = landed(
        "entity_add_circle_and_arc",
        &b.bytes,
        "entity add",
        &[
            "circle", "--center", "5,6", "--radius", "2.5", "--unit", "mm",
        ],
    );
    let h = k2_mpc_dxf::handle::from_addr(&c.created[0]).unwrap();
    let e = entity_pairs(&c.output, h);
    assert_eq!(
        (
            values(&e, 0),
            values(&e, 10),
            values(&e, 20),
            values(&e, 40)
        ),
        (
            vec!["CIRCLE".to_owned()],
            vec!["5.0".to_owned()],
            vec!["6.0".to_owned()],
            vec!["2.5".to_owned()]
        ),
        "entity_add_circle_and_arc: the circle"
    );
    let a = landed(
        "entity_add_circle_and_arc",
        &b.bytes,
        "entity add",
        &[
            "arc", "--center", "1,2", "--radius", "3", "--start", "45", "--end", "270", "--unit",
            "mm",
        ],
    );
    let h = k2_mpc_dxf::handle::from_addr(&a.created[0]).unwrap();
    let e = entity_pairs(&a.output, h);
    assert_eq!(
        (
            values(&e, 0),
            values(&e, 40),
            values(&e, 50),
            values(&e, 51)
        ),
        (
            vec!["ARC".to_owned()],
            vec!["3.0".to_owned()],
            vec!["45.0".to_owned()],
            vec!["270.0".to_owned()]
        ),
        "entity_add_circle_and_arc: the arc"
    );
    assert_eq!(
        values(&e, 100),
        vec!["AcDbEntity", "AcDbCircle", "AcDbArc"],
        "entity_add_circle_and_arc: the arc's classes in order"
    );
    for args in [
        &["circle", "--center", "0,0", "--radius", "0", "--unit", "mm"][..],
        &[
            "circle", "--center", "0,0", "--radius", "-1", "--unit", "mm",
        ][..],
        &["arc", "--center", "0,0", "--radius", "1", "--unit", "mm"][..],
        &["circle", "--radius", "1", "--unit", "mm"][..],
    ] {
        assert_eq!(
            refused_id(&b.bytes, "entity add", args),
            "DXF-E004",
            "entity_add_circle_and_arc: {args:?}"
        );
    }
    println!("entity_add_circle_and_arc: a circle and an arc, 4 refusals");
}

/// The value of header variable `name` (its first pair) in `bytes`.
fn header_value(bytes: &[u8], name: &str) -> Option<String> {
    let l = Limits::default();
    let s = structure::walk(token::tokenize(bytes, &l).unwrap(), &l).unwrap();
    let v = s.header.iter().find(|v| v.name == name)?;
    Some(s.text(v.first + 1).trim().to_owned())
}

/// layer_set_round_trips: each fact `layer set` writes reads back, and back again: colour (a
/// true colour dropped with it), linetype, lineweight, off and on (the colour's sign, its size
/// kept), frozen and thawed, locked and unlocked; the other facts of the layer and every other
/// layer stay as they were. Plant: `LayerTrueColourLeft`.
#[test]
pub fn layer_set_round_trips() {
    let mut s = testgen::edit_sampler(Ver::R2018);
    s.draw.linetypes.push(("DASHED".into(), vec![0.5, -0.25]));
    s.draw
        .layer_pairs
        .push(("A-WALL".into(), vec![(420, "123456".into())]));
    let b = s.build();
    let fact = |bytes: &[u8]| {
        let d = doc_of(bytes);
        let l = d.layers[d.layer_named("A-WALL").unwrap()].clone();
        (
            l.color,
            l.ltype.clone(),
            l.lw.as_deref().map(|x| x.trim().to_owned()),
            l.frozen,
            l.locked,
        )
    };
    let others = |bytes: &[u8]| {
        doc_of(bytes)
            .layers
            .iter()
            .filter(|l| l.name != "A-WALL")
            .map(|l| (l.name.clone(), l.record))
            .collect::<Vec<_>>()
    };
    type Facts<'a> = (Option<i64>, Option<&'a str>, Option<&'a str>, bool, bool);
    let steps: Vec<(&[&str], Facts)> = vec![
        (
            &["--color", "5"][..],
            (Some(5), Some("CONTINUOUS"), Some("-3"), false, false),
        ),
        (
            &["--ltype", "dashed"][..],
            (Some(5), Some("DASHED"), Some("-3"), false, false),
        ),
        (
            &["--lineweight", "35"][..],
            (Some(5), Some("DASHED"), Some("35"), false, false),
        ),
        (
            &["--off"][..],
            (Some(-5), Some("DASHED"), Some("35"), false, false),
        ),
        (
            &["--on"][..],
            (Some(5), Some("DASHED"), Some("35"), false, false),
        ),
        (
            &["--freeze", "--lock"][..],
            (Some(5), Some("DASHED"), Some("35"), true, true),
        ),
        (
            &["--thaw"][..],
            (Some(5), Some("DASHED"), Some("35"), false, true),
        ),
        (
            &["--unlock", "--lineweight", "default"][..],
            (Some(5), Some("DASHED"), Some("-3"), false, false),
        ),
        (
            &["--off", "--color", "2"][..],
            (Some(-2), Some("DASHED"), Some("-3"), false, false),
        ),
    ];
    let mut bytes = b.bytes.clone();
    let rest = others(&bytes);
    for (args, want) in &steps {
        let mut a = vec!["A-WALL"];
        a.extend_from_slice(args);
        let p = landed("layer_set_round_trips", &bytes, "layer set", &a);
        let got = fact(&p.output);
        assert_eq!(
            (got.0, got.1.as_deref(), got.2.as_deref(), got.3, got.4),
            *want,
            "layer_set_round_trips: layer set A-WALL {args:?}"
        );
        assert_eq!(
            others(&p.output),
            rest,
            "layer_set_round_trips: {args:?}: the other layers"
        );
        let entry: Vec<(i32, String)> = pairs_of(&p.output)
            .into_iter()
            .filter(|(c, _)| *c == 420)
            .collect();
        assert!(
            entry.iter().all(|(_, v)| v != "123456"),
            "layer_set_round_trips: {args:?}: the layer's true colour is left: {entry:?}"
        );
        bytes = p.output;
    }
    println!(
        "layer_set_round_trips: {} steps, each read back",
        steps.len()
    );
}

/// layer_rename_moves_every_reference: `layer rename` writes the record's name and every
/// reference to the old name: entities in model and paper space and in block definitions (a
/// block reference's attributes too), a `1003` in an entity's extension data, a block
/// definition's own layer and `$CLAYER`; no `8` or `1003` names the old name after; the
/// entities on other layers keep their bytes; and the drawing reads on (an entity set to the new
/// name lands). Plant: `LayerRefMissedInBlocks`.
#[test]
pub fn layer_rename_moves_every_reference() {
    let s = testgen::edit_sampler(Ver::R2018)
        .block(
            "EBLK",
            [0.0, 0.0],
            vec![Ent::circle([0.0, 0.0], 1.0).on("E-DEV").label("eblk")],
        )
        .model(
            Ent::line([0.0, 9.0], [1.0, 9.0])
                .on("A-WALL")
                .xdata("K2TEST", &[(1003, "E-DEV"), (1000, "E-DEV")])
                .label("xd"),
        );
    let b = s.build();
    let bytes = with_clayer(&b.bytes, "E-DEV");
    let p = landed(
        "layer_rename_moves_every_reference",
        &bytes,
        "layer rename",
        &["e-dev", "E-DEVICE"],
    );
    let d = doc_of(&p.output);
    assert!(
        d.layer_named("E-DEVICE").is_some() && d.layer_named("E-DEV").is_none(),
        "layer_rename_moves_every_reference: the record's name"
    );
    for l in ["lamp", "dev", "dyn", "twice", "eblk"] {
        let e = d
            .entities
            .iter()
            .find(|e| e.handle == Some(b.handle(l)))
            .unwrap();
        assert_eq!(
            &*e.layer, "E-DEVICE",
            "layer_rename_moves_every_reference: {l}"
        );
    }
    let left: Vec<(i32, String)> = pairs_of(&p.output)
        .into_iter()
        .filter(|(c, v)| matches!(c, 8 | 1003) && v.trim().eq_ignore_ascii_case("E-DEV"))
        .collect();
    assert!(
        left.is_empty(),
        "layer_rename_moves_every_reference: references left: {left:?}"
    );
    let xd = entity_pairs(&p.output, b.handle("xd"));
    assert_eq!(
        (values(&xd, 1003), values(&xd, 1000), values(&xd, 8)),
        (
            vec!["E-DEVICE".to_owned()],
            vec!["E-DEV".to_owned()],
            vec!["A-WALL".to_owned()]
        ),
        "layer_rename_moves_every_reference: a 1003 is a layer name, a 1000 a string"
    );
    assert_eq!(
        header_value(&p.output, "$CLAYER").as_deref(),
        Some("E-DEVICE"),
        "layer_rename_moves_every_reference: $CLAYER"
    );
    for l in ["wall", "red", "arc", "room", "proxy"] {
        assert_eq!(
            entity_pairs(&p.output, b.handle(l)),
            entity_pairs(&bytes, b.handle(l)),
            "layer_rename_moves_every_reference: {l} kept its bytes"
        );
    }
    let rows = p
        .data
        .get("tables")
        .map(|v| v.to_json())
        .unwrap_or_default();
    assert!(
        rows.contains("\"renamed\"") && rows.contains("\"E-DEV\""),
        "layer_rename_moves_every_reference: the table row: {rows}"
    );
    landed(
        "layer_rename_moves_every_reference",
        &p.output,
        "entity set",
        &[&b.addr("wall"), "--layer", "E-DEVICE"],
    );
    println!(
        "layer_rename_moves_every_reference: {} spans, no reference left",
        p.spans.len()
    );
}

/// layer_refusals: each layer verb refuses what it can't do exactly, by its own id, and plans
/// nothing: a name taken (`DXF-E030`), a name the format doesn't allow (`DXF-E035`), one the
/// code page can't hold (`DXF-E033`), layers `0` and `Defpoints` and an external reference's
/// renamed (`DXF-E031`), the current layer frozen (`DXF-E034`), a layer missing (`DXF-E020`), an
/// external reference's layer changed (`DXF-E042`), a linetype missing (`DXF-E053`), a
/// reference the pack can't write (`DXF-E032`), and usage (`DXF-E004`).
#[test]
pub fn layer_refusals() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let r2000 = testgen::edit_sampler(Ver::R2000).build();
    let current = with_clayer(&b.bytes, "ANNO");
    let in_object = splice_object(
        &b.bytes,
        &[
            (0, "XRECORD"),
            (5, "F00"),
            (330, "0"),
            (100, "AcDbXrecord"),
            (8, "E-DEV"),
        ],
    );
    let cases: Vec<(&str, &Vec<u8>, &str, Vec<&str>)> = vec![
        ("DXF-E030", &b.bytes, "layer add", vec!["a-wall"]),
        ("DXF-E030", &b.bytes, "layer rename", vec!["A-WALL", "anno"]),
        ("DXF-E035", &b.bytes, "layer add", vec!["A<B"]),
        ("DXF-E035", &b.bytes, "layer add", vec!["A,B"]),
        ("DXF-E035", &b.bytes, "layer add", vec![" A"]),
        ("DXF-E035", &b.bytes, "layer rename", vec!["A-WALL", "A*"]),
        ("DXF-E033", &r2000.bytes, "layer add", vec!["\u{3a9}-WALL"]),
        ("DXF-E031", &b.bytes, "layer rename", vec!["0", "ZERO"]),
        (
            "DXF-E031",
            &b.bytes,
            "layer rename",
            vec!["A-WALL", "Defpoints"],
        ),
        (
            "DXF-E031",
            &b.bytes,
            "layer rename",
            vec!["BACK|WALLS", "WALLS"],
        ),
        ("DXF-E034", &b.bytes, "layer set", vec!["0", "--freeze"]),
        ("DXF-E034", &current, "layer set", vec!["anno", "--freeze"]),
        (
            "DXF-E020",
            &b.bytes,
            "layer set",
            vec!["NOPE", "--color", "1"],
        ),
        ("DXF-E020", &b.bytes, "layer rename", vec!["NOPE", "X"]),
        ("DXF-E020", &b.bytes, "layer set", vec!["@h:FFFF", "--on"]),
        (
            "DXF-E042",
            &b.bytes,
            "layer set",
            vec!["BACK|WALLS", "--color", "1"],
        ),
        (
            "DXF-E053",
            &b.bytes,
            "layer add",
            vec!["A-X", "--ltype", "NOPE"],
        ),
        (
            "DXF-E053",
            &b.bytes,
            "layer set",
            vec!["A-WALL", "--ltype", "NOPE"],
        ),
        (
            "DXF-E032",
            &in_object,
            "layer rename",
            vec!["E-DEV", "E-DEVICE"],
        ),
        (
            "DXF-E004",
            &b.bytes,
            "layer set",
            vec!["A-WALL", "--on", "--off"],
        ),
        ("DXF-E004", &b.bytes, "layer set", vec!["A-WALL"]),
        (
            "DXF-E004",
            &b.bytes,
            "layer add",
            vec!["A-X", "--color", "0"],
        ),
        (
            "DXF-E004",
            &b.bytes,
            "layer add",
            vec!["A-X", "--color", "256"],
        ),
        (
            "DXF-E004",
            &b.bytes,
            "layer add",
            vec!["A-X", "--lineweight", "7"],
        ),
        (
            "DXF-E004",
            &b.bytes,
            "layer add",
            vec!["A-X", "--ltype", "bylayer"],
        ),
        ("DXF-E004", &b.bytes, "layer add", vec!["A-X", "A-Y"]),
        ("DXF-E004", &b.bytes, "layer rename", vec!["A-WALL"]),
    ];
    let mut n = 0;
    for (want, bytes, verb, args) in &cases {
        assert_eq!(
            refused_id(bytes, verb, args),
            *want,
            "layer_refusals: {verb} {args:?}"
        );
        n += 1;
    }
    // what lands beside them: the current layer turned off, a name in the code page, a rename
    // of a name's case
    landed("layer_refusals", &current, "layer set", &["ANNO", "--off"]);
    let accented = landed("layer_refusals", &r2000.bytes, "layer add", &["\u{e9}TAGE"]);
    assert!(
        accented
            .output
            .windows(5)
            .any(|w| w == [0xE9, b'T', b'A', b'G', b'E']),
        "layer_refusals: the name in code page 1252"
    );
    let case = landed(
        "layer_refusals",
        &b.bytes,
        "layer rename",
        &["anno", "Anno"],
    );
    assert!(
        doc_of(&case.output).layers.iter().any(|l| l.name == "Anno"),
        "layer_refusals: a rename of the name's case"
    );
    println!("layer_refusals: {n} refusals, each by its own id; 3 beside them land");
}

/// empty_doc_golden: the empty drawing reads back as asked (DXF 2018, `$INSUNITS`, layer `0`
/// and the layers asked for with their colours and linetypes, `Standard` text style, model and
/// paper space), every table, record, block and object with a handle, `$HANDSEED` above them;
/// `check` finds nothing; the same options give the same bytes, other options other bytes; bad
/// options refuse by id; and a drawing made from it by the edit verbs (a layer, a line, a circle,
/// an arc, a text) reads back and still checks clean.
#[test]
pub fn empty_doc_golden() {
    use k2_mpc_dxf::template::{empty_doc, empty_doc_args, EmptyDoc, NewLayer};
    let opts = EmptyDoc::new("mm")
        .layer(NewLayer::new("A-WALL", 1))
        .layer(NewLayer {
            name: "A-DOOR".into(),
            color: 4,
            ltype: "dashed".into(),
        });
    let bytes = empty_doc(&opts).expect("the empty drawing");
    assert_eq!(
        empty_doc(&opts).unwrap(),
        bytes,
        "empty_doc_golden: the same options, the same bytes"
    );
    assert_ne!(
        empty_doc(&EmptyDoc::new("in")).unwrap(),
        bytes,
        "empty_doc_golden: other options, other bytes"
    );
    let d = doc_of(&bytes);
    assert_eq!(
        (
            d.version.as_str(),
            d.units.insunits,
            d.units.word,
            d.handles
        ),
        ("AC1032", Some(4), "mm", "on"),
        "empty_doc_golden: version, units, handles"
    );
    let layers: Vec<(String, Option<i64>, Option<String>)> = d
        .layers
        .iter()
        .map(|l| (l.name.clone(), l.color, l.ltype.clone()))
        .collect();
    let want = |n: &str, c: i64, t: &str| (n.to_owned(), Some(c), Some(t.to_owned()));
    assert_eq!(
        layers,
        vec![
            want("0", 7, "Continuous"),
            want("A-WALL", 1, "Continuous"),
            want("A-DOOR", 4, "DASHED")
        ],
        "empty_doc_golden: the layers"
    );
    // every table, record, block unit and object has its own handle, each once
    let l = Limits::default();
    let s = structure::walk(token::tokenize(&bytes, &l).unwrap(), &l).unwrap();
    let own = |u: &k2_mpc_dxf::structure::Unit| {
        (u.first + 1..u.end)
            .find(|&i| matches!(s.tok.pairs[i].code, 5 | 105))
            .and_then(|i| k2_mpc_dxf::handle::parse(s.tok.value(i)))
    };
    let mut units: Vec<&k2_mpc_dxf::structure::Unit> = Vec::new();
    for t in &s.tables {
        units.push(&t.head);
        units.extend(&t.entries);
    }
    for blk in &s.blocks {
        units.push(&blk.head);
        units.extend(blk.endblk.as_ref());
    }
    units.extend(&s.objects);
    let mut seen = std::collections::BTreeSet::new();
    for u in &units {
        let h = own(u)
            .unwrap_or_else(|| panic!("empty_doc_golden: a {} without a handle", s.text(u.first)));
        assert!(seen.insert(h), "empty_doc_golden: handle {h:X} twice");
    }
    assert!(
        d.handseed.unwrap() > *seen.iter().max().unwrap(),
        "empty_doc_golden: $HANDSEED above every handle"
    );
    assert!(units.len() >= 30, "empty_doc_golden: {} units", units.len());
    let clean = |bytes: &[u8], what: &str| {
        let o = k2_mpc_dxf::verbs::run(bytes, "check", &[]).expect("check reads it");
        let findings = o
            .data
            .get("findings")
            .map(|v| v.to_json())
            .unwrap_or_default();
        assert_eq!(findings, "[]", "empty_doc_golden: {what}: check's findings");
    };
    clean(&bytes, "the empty drawing");
    let mut drawn = bytes.clone();
    for (verb, args) in [
        ("layer add", vec!["E-DEV", "--color", "3"]),
        (
            "entity add",
            vec![
                "line", "--from", "0,0", "--to", "4000,0", "--unit", "mm", "--layer", "A-WALL",
            ],
        ),
        (
            "entity add",
            vec![
                "circle", "--center", "500,500", "--radius", "150", "--unit", "mm", "--layer",
                "E-DEV",
            ],
        ),
        (
            "entity add",
            vec![
                "arc", "--center", "900,0", "--radius", "900", "--start", "0", "--end", "90",
                "--unit", "mm", "--layer", "A-DOOR",
            ],
        ),
        (
            "entity add",
            vec![
                "text", "--at", "100,100", "--height", "250", "--value", "KITCHEN", "--unit", "mm",
            ],
        ),
    ] {
        drawn = landed("empty_doc_golden", &drawn, verb, &args).output;
    }
    let d = doc_of(&drawn);
    let kinds: Vec<(&str, &str)> = d.entities.iter().map(|e| (&*e.kind, &*e.layer)).collect();
    assert_eq!(
        kinds,
        vec![
            ("LINE", "A-WALL"),
            ("CIRCLE", "E-DEV"),
            ("ARC", "A-DOOR"),
            ("TEXT", "0")
        ],
        "empty_doc_golden: drawn and read back"
    );
    clean(&drawn, "the drawing made from it");
    for (want, args) in [
        ("DXF-E004", vec!["--units", "furlong"]),
        ("DXF-E004", vec!["--layer", "A"]),
        (
            "DXF-E030",
            vec!["--units", "m", "--layer", "A", "--layer", "a"],
        ),
        ("DXF-E030", vec!["--units", "m", "--layer", "0"]),
        ("DXF-E035", vec!["--units", "m", "--layer", "A*"]),
        ("DXF-E004", vec!["--units", "m", "--layer", "A,300"]),
        ("DXF-E053", vec!["--units", "m", "--layer", "A,1,HIDDEN"]),
    ] {
        let got = match empty_doc_args(&args) {
            Ok(_) => "landed".to_owned(),
            Err(e) => k2_mpc_dxf::pack::pack_id(e.code.id),
        };
        assert_eq!(got, want, "empty_doc_golden: {args:?}");
    }
    assert_eq!(
        empty_doc_args(&[
            "--units",
            "mm",
            "--layer",
            "A-WALL,1",
            "--layer",
            "A-DOOR,4,dashed"
        ])
        .unwrap(),
        bytes,
        "empty_doc_golden: the words give the options' bytes"
    );
    println!(
        "empty_doc_golden: {} bytes, {} units with handles, check clean before and after drawing",
        bytes.len(),
        units.len()
    );
}

/// render_svg_golden: a drawing built from the empty drawing by the verbs renders to the SVG
/// pinned in `tests/golden/render-basic.svg`, byte for byte (a line in its layer's colour, a
/// polyline with a half-circle bulge, a circle, an arc, a rotated text in the foreground colour
/// escaped); a layer turned off and a layer frozen draw nothing; the same version gives the same
/// bytes; a list of layers draws those alone; a bad width refuses.
#[test]
pub fn render_svg_golden() {
    use k2_mpc_cad_model::draw::render::RenderOpts;
    use k2_mpc_dxf::draw::view_svg;
    use k2_mpc_dxf::template::{empty_doc, EmptyDoc, NewLayer};
    let mut bytes = empty_doc(
        &EmptyDoc::new("mm")
            .layer(NewLayer::new("A-WALL", 1))
            .layer(NewLayer::new("E-DEV", 3))
            .layer(NewLayer::new("OFF", 4))
            .layer(NewLayer::new("ICE", 5)),
    )
    .unwrap();
    let calls: [(&str, &[&str]); 9] = [
        (
            "entity add",
            &[
                "line", "--from", "0,0", "--to", "100,0", "--layer", "A-WALL",
            ],
        ),
        (
            "entity add",
            &[
                "polyline",
                "--points",
                "0,50;20,50",
                "--bulges",
                "1,0",
                "--layer",
                "A-WALL",
            ],
        ),
        (
            "entity add",
            &[
                "circle", "--center", "50,50", "--radius", "10", "--layer", "E-DEV",
            ],
        ),
        (
            "entity add",
            &[
                "arc", "--center", "50,50", "--radius", "25", "--start", "0", "--end", "90",
                "--layer", "E-DEV",
            ],
        ),
        (
            "entity add",
            &[
                "text", "--at", "10,90", "--height", "5", "--value", "A<&>B", "--rotate", "90",
            ],
        ),
        (
            "entity add",
            &["line", "--from", "0,10", "--to", "100,10", "--layer", "OFF"],
        ),
        (
            "entity add",
            &["line", "--from", "0,20", "--to", "100,20", "--layer", "ICE"],
        ),
        ("layer set", &["OFF", "--off"]),
        ("layer set", &["ICE", "--freeze"]),
    ];
    for (verb, args) in calls {
        let mut a = args.to_vec();
        if verb == "entity add" {
            a.extend(["--unit", "mm"]);
        }
        bytes = landed("render_svg_golden", &bytes, verb, &a).output;
    }
    let opts = RenderOpts {
        region: Some([0.0, 0.0, 100.0, 100.0]),
        layers: None,
        width: 232,
        ..RenderOpts::default()
    };
    let svg = view_svg(&bytes, &opts).expect("render_svg_golden: the picture");
    println!("render_svg_golden: the picture:\n{svg}");
    assert_eq!(
        view_svg(&bytes, &opts).unwrap(),
        svg,
        "render_svg_golden: the same version, the same bytes"
    );
    for want in [
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"232\" height=\"232\" viewBox=\"0 0 232 232\">",
        "<path d=\"M 16.00 216.00 L 216.00 216.00\" fill=\"none\" stroke=\"#ff0000\" stroke-width=\"1\"/>",
        "<path d=\"M 16.00 116.00 A 20.00 20.00 0 0 0 56.00 116.00\" fill=\"none\" stroke=\"#ff0000\" stroke-width=\"1\"/>",
        "<circle cx=\"116.00\" cy=\"116.00\" r=\"20.00\" fill=\"none\" stroke=\"#00ff00\" stroke-width=\"1\"/>",
        "<path d=\"M 166.00 116.00 A 50.00 50.00 0 0 0 116.00 66.00\" fill=\"none\" stroke=\"#00ff00\" stroke-width=\"1\"/>",
        "font-size=\"10.00\" fill=\"#ffffff\"",
        "transform=\"rotate(-90.00 36.00 36.00)\">A&lt;&amp;&gt;B</text>",
        "<!-- drawn 5; not drawn by this renderer: none -->",
    ] {
        assert!(svg.contains(want), "render_svg_golden: missing {want}");
    }
    assert!(
        !svg.contains("196.00") && !svg.contains("176.00"),
        "render_svg_golden: the lines on the layers off and frozen are drawn"
    );
    let golden = include_str!("golden/render-basic.svg");
    assert_eq!(svg, golden, "render_svg_golden: the pinned picture");
    let walls = view_svg(
        &bytes,
        &RenderOpts {
            layers: Some(vec!["a-wall".into()]),
            ..opts.clone()
        },
    )
    .unwrap();
    assert!(
        walls.contains("<!-- drawn 2;") && !walls.contains("<circle"),
        "render_svg_golden: one layer"
    );
    let bad = view_svg(&bytes, &RenderOpts { width: 0, ..opts }).map(|_| ());
    assert_eq!(
        bad.map_err(|e| k2_mpc_dxf::pack::pack_id(e.code.id)),
        Err("DXF-E004".to_owned()),
        "render_svg_golden: a width of 0"
    );
}

/// hooks_map_requests: the host's hooks take their requests as given and refuse in three kinds:
/// an empty drawing from `units` and `layers` options is `template::empty_doc`'s, an unknown
/// option `unknown_option`, another extension unsupported; a picture is an SVG with its version
/// in the caption, the same bytes twice, a region in the wrong form `bad_region`, a size out of
/// range `bad_max_px`, a PNG a PNG file, bytes that aren't a drawing unreadable.
#[test]
pub fn hooks_map_requests() {
    use k2_mpc_dxf::hooks::{self, HookError, RenderFormat, RenderRequest};
    use k2_mpc_dxf::template::{empty_doc, EmptyDoc, NewLayer};
    use std::collections::BTreeMap;
    let opt = |kv: &[(&str, &str)]| -> BTreeMap<String, String> {
        kv.iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    };
    let bytes = hooks::empty_doc(
        "dxf",
        "plan.dxf",
        &opt(&[
            ("units", "ft"),
            ("layers", "A-WALL:1,A-DOOR:4:dashed,NOTES"),
        ]),
    )
    .expect("hooks_map_requests: the empty drawing");
    let want = empty_doc(
        &EmptyDoc::new("ft")
            .layer(NewLayer::new("A-WALL", 1))
            .layer(NewLayer {
                name: "A-DOOR".into(),
                color: 4,
                ltype: "dashed".into(),
            })
            .layer(NewLayer::new("NOTES", 7)),
    )
    .unwrap();
    assert_eq!(
        bytes, want,
        "hooks_map_requests: the options as the template's"
    );
    let kind = |r: Result<Vec<u8>, HookError>| match r {
        Ok(_) => "ok".to_owned(),
        Err(HookError::Bad { code, .. }) => code,
        Err(HookError::Unreadable { .. }) => "unreadable".to_owned(),
        Err(HookError::Unsupported { .. }) => "unsupported".to_owned(),
    };
    for (want, ext, kv) in [
        ("unknown_option", "dxf", vec![("unit", "mm")]),
        ("unsupported", "dwg", vec![]),
        ("usage", "dxf", vec![("units", "furlong")]),
        ("name_taken", "dxf", vec![("layers", "A,a")]),
        ("name_invalid", "dxf", vec![("layers", "A*")]),
        ("table_entry_missing", "dxf", vec![("layers", "A:1:HIDDEN")]),
        ("usage", "dxf", vec![("layers", "A:red")]),
        ("ok", "DXF", vec![]),
    ] {
        assert_eq!(
            kind(hooks::empty_doc(ext, "x", &opt(&kv))),
            want,
            "hooks_map_requests: empty_doc {ext} {kv:?}"
        );
    }
    let drawn = landed(
        "hooks_map_requests",
        &bytes,
        "entity add",
        &[
            "line", "--from", "0,0", "--to", "10,20", "--unit", "ft", "--layer", "A-WALL",
        ],
    )
    .output;
    let req = RenderRequest::svg(7);
    let svg = hooks::render(&drawn, &req).expect("hooks_map_requests: the picture");
    let text = String::from_utf8(svg.clone()).unwrap();
    assert!(
        text.starts_with("<svg") && text.contains(">version 7</text>"),
        "hooks_map_requests: an SVG with its caption: {text}"
    );
    assert!(
        text.contains("height=\"1600\""),
        "hooks_map_requests: the longer side is max_px: {text}"
    );
    assert_eq!(
        hooks::render(&drawn, &req).unwrap(),
        svg,
        "hooks_map_requests: the same version, the same bytes"
    );
    let with = |f: &dyn Fn(&mut RenderRequest)| {
        let mut r = RenderRequest::svg(7);
        f(&mut r);
        kind(hooks::render(&drawn, &r))
    };
    assert_eq!(with(&|r| r.region = Some("box:0,0,10,20".into())), "ok");
    for bad in [
        "0,0,10,20",
        "box:0,0,10",
        "box:0,0,x,1",
        "box:5,0,1,1",
        "box:0,0,0,0",
    ] {
        assert_eq!(
            with(&|r| r.region = Some(bad.into())),
            "bad_region",
            "hooks_map_requests: region {bad}"
        );
    }
    assert_eq!(with(&|r| r.max_px = 0), "bad_max_px");
    assert_eq!(with(&|r| r.max_px = 4097), "bad_max_px");
    assert_eq!(
        with(&|r| r.format = RenderFormat::Png),
        "ok",
        "hooks_map_requests: a PNG"
    );
    assert_eq!(
        kind(hooks::render(b"not a drawing at all", &req)),
        "unreadable",
        "hooks_map_requests: bytes that aren't pairs"
    );
    println!("hooks_map_requests: both hooks, each refusal by its kind");
}

/// The drawing the PNG rows picture, built from the empty drawing by the verbs: on `A-WALL`
/// (colour 1, red) a line along y = 5.25 and a polyline with a half-circle bulge; on `E-DEV`
/// (colour 3, green) a circle about (50.25, 50.25) of radius 10 and an arc; a rotated text in the
/// foreground colour; a line on `OFF` (turned off) along y = 30.25 and one on `ICE` (frozen)
/// along y = 20.25. In the window 0,0 to 100,100 at 232 pixels (2 pixels a unit, a margin of 16),
/// each of those lines runs through the middle of a row of pixels: 205, 155 and 175.
fn png_drawing(row: &str) -> Vec<u8> {
    use k2_mpc_dxf::template::{empty_doc, EmptyDoc, NewLayer};
    let mut bytes = empty_doc(
        &EmptyDoc::new("mm")
            .layer(NewLayer::new("A-WALL", 1))
            .layer(NewLayer::new("E-DEV", 3))
            .layer(NewLayer::new("OFF", 4))
            .layer(NewLayer::new("ICE", 5)),
    )
    .unwrap();
    let calls: [(&str, &[&str]); 9] = [
        (
            "entity add",
            &[
                "line", "--from", "10,5.25", "--to", "90,5.25", "--layer", "A-WALL",
            ],
        ),
        (
            "entity add",
            &[
                "polyline",
                "--points",
                "0,50;20,50",
                "--bulges",
                "1,0",
                "--layer",
                "A-WALL",
            ],
        ),
        (
            "entity add",
            &[
                "circle",
                "--center",
                "50.25,50.25",
                "--radius",
                "10",
                "--layer",
                "E-DEV",
            ],
        ),
        (
            "entity add",
            &[
                "arc", "--center", "50,50", "--radius", "25", "--start", "0", "--end", "90",
                "--layer", "E-DEV",
            ],
        ),
        (
            "entity add",
            &[
                "text", "--at", "10,90", "--height", "5", "--value", "A<&>B", "--rotate", "90",
            ],
        ),
        (
            "entity add",
            &[
                "line",
                "--from",
                "0,30.25",
                "--to",
                "100,30.25",
                "--layer",
                "OFF",
            ],
        ),
        (
            "entity add",
            &[
                "line",
                "--from",
                "0,20.25",
                "--to",
                "100,20.25",
                "--layer",
                "ICE",
            ],
        ),
        ("layer set", &["OFF", "--off"]),
        ("layer set", &["ICE", "--freeze"]),
    ];
    for (verb, args) in calls {
        let mut a = args.to_vec();
        if verb == "entity add" {
            a.extend(["--unit", "mm"]);
        }
        bytes = landed(row, &bytes, verb, &a).output;
    }
    bytes
}

/// A PNG request for [`png_drawing`]: the window 0,0 to 100,100 at `max_px`.
fn png_request(max_px: u32) -> k2_mpc_dxf::hooks::RenderRequest {
    k2_mpc_dxf::hooks::RenderRequest {
        region: Some("box:0,0,100,100".into()),
        max_px,
        ..k2_mpc_dxf::hooks::RenderRequest::png(7)
    }
}

/// FNV-1a, 64 bits: a golden's hash.
fn fnv64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// render_png_golden: the PNG of [`png_drawing`] is pinned by its bytes' hash at two sizes (the
/// window at 232 pixels, the whole drawing at 640), the same bytes twice. The pixels are computed
/// with exactly rounded arithmetic and integers alone, so the hashes are the same on every
/// platform.
#[test]
pub fn render_png_golden() {
    use k2_mpc_dxf::hooks::{self, RenderRequest};
    let bytes = png_drawing("render_png_golden");
    let small = hooks::render(&bytes, &png_request(232)).expect("render_png_golden: 232");
    let whole = hooks::render(
        &bytes,
        &RenderRequest {
            max_px: 640,
            ..RenderRequest::png(7)
        },
    )
    .expect("render_png_golden: 640");
    println!(
        "render_png_golden: 232: {} bytes, fnv {:016x}; 640: {} bytes, fnv {:016x}",
        small.len(),
        fnv64(&small),
        whole.len(),
        fnv64(&whole)
    );
    assert_eq!(
        hooks::render(&bytes, &png_request(232)).unwrap(),
        small,
        "render_png_golden: the same version, the same bytes"
    );
    assert_eq!(
        (small.len(), fnv64(&small)),
        (6986, 0xc680_25fa_0bd8_d4dc),
        "render_png_golden: the pinned picture at 232"
    );
    assert_eq!(
        (whole.len(), fnv64(&whole)),
        (22386, 0x8f6a_90a6_0c9c_164c),
        "render_png_golden: the pinned picture at 640"
    );
}

/// render_png_structure: a PNG starts with its signature, its header first (RGB, 8 bits, not
/// interlaced), its end last, every chunk's CRC right; its width and height are max_px along the
/// window's longer side and the window's shape across it (a window twice as wide as tall, twice
/// as tall as wide, square), and max_px along the whole drawing's longer side without one.
#[test]
pub fn render_png_structure() {
    use k2_mpc_dxf::hooks::{self, RenderRequest};
    let bytes = png_drawing("render_png_structure");
    let size = |png: &[u8]| {
        let cs = png_read::chunks(png);
        assert_eq!(&cs[0].0, b"IHDR", "render_png_structure: the header first");
        assert_eq!(
            &cs[0].1[8..],
            &[8, 2, 0, 0, 0],
            "render_png_structure: RGB, 8 bits, not interlaced"
        );
        assert_eq!(
            cs.last().map(|c| (&c.0, c.1.len())),
            Some((b"IEND", 0)),
            "render_png_structure: the end last"
        );
        let be = |i: usize| u32::from_be_bytes(cs[0].1[i..i + 4].try_into().unwrap());
        (be(0), be(4))
    };
    for (region, max_px, want) in [
        ("box:0,0,200,100", 400, (400, 216)),
        ("box:0,0,100,200", 400, (216, 400)),
        ("box:-50,-50,50,50", 232, (232, 232)),
    ] {
        let req = RenderRequest {
            region: Some(region.into()),
            max_px,
            ..RenderRequest::png(1)
        };
        let png = hooks::render(&bytes, &req).expect("render_png_structure: the picture");
        assert_eq!(
            &png[..8],
            b"\x89PNG\r\n\x1a\n",
            "render_png_structure: the signature"
        );
        assert_eq!(
            size(&png),
            want,
            "render_png_structure: {region} at {max_px}"
        );
    }
    let whole = hooks::render(&bytes, &RenderRequest::png(1)).unwrap();
    let (w, h) = size(&whole);
    assert_eq!(
        w.max(h),
        1600,
        "render_png_structure: the whole drawing's longer side ({w} by {h})"
    );
}

/// render_png_pixels: the PNG read back by the rows' own reader (`png_read`, inflate included)
/// holds what the drawing draws: the background where nothing is; the red line's row in its
/// layer's red at full strength, the rows beside it partly (anti-aliased); the green circle's
/// rightmost point green; white text; the grey caption; the rows of the line on the layer off
/// and the line on the layer frozen all background. With `layers` E-DEV alone, the red line is
/// gone and the circle stays.
#[test]
pub fn render_png_pixels() {
    use k2_mpc_dxf::hooks::{self, RenderRequest};
    let bytes = png_drawing("render_png_pixels");
    let img = png_read::decode(&hooks::render(&bytes, &png_request(232)).unwrap());
    assert_eq!(
        (img.width, img.height),
        (232, 232),
        "render_png_pixels: the size"
    );
    let bg = [0x14, 0x14, 0x14];
    assert_eq!(img.at(5, 5), bg, "render_png_pixels: the background");
    assert_eq!(img.at(220, 20), bg, "render_png_pixels: the background");
    assert_eq!(
        img.at(116, 205),
        [255, 0, 0],
        "render_png_pixels: the line in its layer's colour"
    );
    for y in [204, 206] {
        let p = img.at(116, y);
        assert!(
            p[0] > 0x14 && p[0] < 255 && p[1] < 0x14 && p[1] == p[2],
            "render_png_pixels: row {y} beside the line partly red: {p:?}"
        );
    }
    assert_eq!(
        img.at(136, 115),
        [0, 255, 0],
        "render_png_pixels: the circle in its layer's colour"
    );
    let count = |want: [u8; 3], xs: std::ops::Range<u32>, ys: std::ops::Range<u32>| {
        ys.flat_map(|y| xs.clone().map(move |x| (x, y)))
            .filter(|&(x, y)| img.at(x, y) == want)
            .count()
    };
    assert!(
        count([255, 255, 255], 20..40, 0..40) > 0,
        "render_png_pixels: the text in the foreground colour"
    );
    assert!(
        count([0x9a, 0x9a, 0x9a], 0..100, 210..232) > 0,
        "render_png_pixels: the caption"
    );
    for (y, layer) in [(155, "off"), (175, "frozen")] {
        let lit: Vec<u32> = (0..232).filter(|&x| img.at(x, y) != bg).collect();
        assert!(
            lit.is_empty(),
            "render_png_pixels: the line on the layer {layer} drew row {y} at {lit:?}"
        );
    }
    let dev = png_read::decode(
        &hooks::render(
            &bytes,
            &RenderRequest {
                layers: vec!["e-dev".into()],
                ..png_request(232)
            },
        )
        .unwrap(),
    );
    assert_eq!(
        (dev.at(116, 205), dev.at(136, 115)),
        (bg, [0, 255, 0]),
        "render_png_pixels: E-DEV alone"
    );
}

/// render_png_refusals: a PNG request refuses as an SVG's does, a region in the wrong form
/// `bad_region` and a size out of range `bad_max_px`, bytes that aren't a drawing unreadable;
/// and a picture over the host's byte limit `too_large`: at a limit of its own length it's the
/// same picture, a byte under it is refused, and so is a limit too small for any PNG.
#[test]
pub fn render_png_refusals() {
    use k2_mpc_dxf::hooks::{self, HookError, RenderRequest};
    let bytes = png_drawing("render_png_refusals");
    let kind = |r: Result<Vec<u8>, HookError>| match r {
        Ok(_) => "ok".to_owned(),
        Err(HookError::Bad { code, .. }) => code,
        Err(HookError::Unreadable { .. }) => "unreadable".to_owned(),
        Err(HookError::Unsupported { .. }) => "unsupported".to_owned(),
    };
    for bad in ["0,0,10,20", "box:5,0,1,1", "box:0,0,0,0", "box:0,0,1,inf"] {
        let req = RenderRequest {
            region: Some(bad.into()),
            ..png_request(232)
        };
        assert_eq!(
            kind(hooks::render(&bytes, &req)),
            "bad_region",
            "render_png_refusals: region {bad}"
        );
    }
    for px in [0, 4097, u32::MAX] {
        assert_eq!(
            kind(hooks::render(&bytes, &png_request(px))),
            "bad_max_px",
            "render_png_refusals: max_px {px}"
        );
    }
    assert_eq!(
        kind(hooks::render(b"not a drawing at all", &png_request(232))),
        "unreadable",
        "render_png_refusals: bytes that aren't pairs"
    );
    let png = hooks::render(&bytes, &png_request(232)).unwrap();
    assert_eq!(
        hooks::render_within(&bytes, &png_request(232), png.len()).ok(),
        Some(png.clone()),
        "render_png_refusals: a limit of the picture's own length"
    );
    for limit in [png.len() - 1, 100, 0] {
        assert_eq!(
            kind(hooks::render_within(&bytes, &png_request(232), limit)),
            "too_large",
            "render_png_refusals: a limit of {limit} bytes"
        );
    }
}

/// render_png_largest: at the largest size (4096 pixels on the longer side) the PNG is within the
/// host's limit (16 MiB) and reads back at that size, the line in its colour.
#[test]
pub fn render_png_largest() {
    use k2_mpc_dxf::hooks::{self, RENDER_MAX_BYTES};
    let bytes = png_drawing("render_png_largest");
    let png = match hooks::render(&bytes, &png_request(4096)) {
        Ok(p) => p,
        Err(e) => panic!("render_png_largest: refused at 4096: {e:?}"),
    };
    println!("render_png_largest: {} bytes", png.len());
    assert!(
        png.len() <= RENDER_MAX_BYTES,
        "render_png_largest: {} bytes",
        png.len()
    );
    let img = png_read::decode(&png);
    assert_eq!(
        (img.width, img.height),
        (4096, 4096),
        "render_png_largest: the size"
    );
    // the window's scale: (4096 - 32) / 100 pixels a unit; the line at y = 5.25, x = 50
    let s = (4096.0 - 32.0) / 100.0;
    let (x, y) = ((50.0 * s + 16.0) as u32, ((100.0 - 5.25) * s + 16.0) as u32);
    assert_eq!(
        img.at(x, y),
        [255, 0, 0],
        "render_png_largest: the line at {x},{y}"
    );
}

/// unit_default_from_insunits: a geometry verb with `--unit` left out takes the drawing's own
/// unit, from `$INSUNITS` only (never `$MEASUREMENT`), or drawing units when it names none (0,
/// absent, a code no table names). Nothing is converted, so the plan is byte for byte the plan
/// with the right `--unit`; its data says the unit (`given` false) and so does its line.
/// Plant: `UnitFromMeasurement`, caught at the `in` drawing whose `$MEASUREMENT` is metric.
#[test]
pub fn unit_default_from_insunits() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let (wall, header) = (b.addr("wall"), testgen::splice_header_value);
    let cases: Vec<(&str, Vec<u8>, &str, &str, &str)> = vec![
        (
            "$INSUNITS 4",
            b.bytes.clone(),
            "mm",
            "4",
            "units=mm from $INSUNITS",
        ),
        (
            "$INSUNITS 1, $MEASUREMENT metric",
            header(&b.bytes, "$INSUNITS", "1"),
            "in",
            "1",
            "units=in from $INSUNITS",
        ),
        (
            "$INSUNITS 0",
            header(&b.bytes, "$INSUNITS", "0"),
            "drawing",
            "0",
            "units=drawing (unitless)",
        ),
        (
            "no $INSUNITS",
            testgen::splice_header_drop(&b.bytes, "$INSUNITS"),
            "drawing",
            "null",
            "units=drawing (unitless)",
        ),
        (
            "$INSUNITS 99",
            header(&b.bytes, "$INSUNITS", "99"),
            "drawing",
            "99",
            "units=drawing ($INSUNITS 99 names no unit)",
        ),
    ];
    let calls: Vec<(&str, String)> = vec![
        ("entity add", "line --from 1,1 --to 4,5".to_owned()),
        ("entity move", format!("{wall} --by 1,0")),
        ("entity rotate", format!("{wall} --by 90 --about 0,0")),
        ("entity scale", format!("{wall} --factor 2 --about 0,0")),
        ("block insert", "--block DEV --at 1,1".to_owned()),
    ];
    let mut bad = Vec::new();
    let mut planned = 0;
    for (name, bytes, word, code, note) in &cases {
        let want = [format!("\"{word}\""), (*code).to_owned()];
        for (verb, line) in &calls {
            let args: Vec<&str> = line.split_whitespace().collect();
            let mut given = args.clone();
            given.extend(["--unit", *word]);
            let (left, right) = match (plan(bytes, verb, &args), plan(bytes, verb, &given)) {
                (Ok(l), Ok(r)) => (l, r),
                (l, r) => {
                    let why = [l.err(), r.err()].map(|x| x.map(|e| e.to_string()));
                    bad.push(format!("{name}: {verb}: refused {why:?}"));
                    continue;
                }
            };
            planned += 1;
            let (l, r) = (unit_of(&left), unit_of(&right));
            if left.output != right.output {
                bad.push(format!("{name}: {verb}: the bytes differ"));
            }
            if l[..2] != want || r[..2] != want || l[2] != "false" || r[2] != "true" {
                bad.push(format!("{name}: {verb}: unit {l:?} / {r:?}"));
            }
            let (got, given_line) = (left.stdout.trim_end(), right.stdout.as_str());
            if !got.ends_with(&format!("; {note}")) || given_line.contains("units=") {
                bad.push(format!("{name}: {verb}: {got:?} / {given_line:?}"));
            }
        }
    }
    assert!(bad.is_empty(), "unit_default_from_insunits: {bad:?}");
    println!("unit_default_from_insunits: {planned} verbs with --unit left out, 5 drawings");
}

/// A plan's `unit`: its `word`, `insunits` and `given`, each as JSON ("" when missing).
fn unit_of(p: &Planned) -> [String; 3] {
    ["word", "insunits", "given"].map(|k| {
        p.data
            .get("unit")
            .and_then(|u| u.get(k))
            .map_or_else(String::new, |v| v.to_json())
    })
}

/// text_set_rotate: `--rotate` replaces a text's `50` in place, or writes one in after its value
/// when it has none (450 written as 90); the angle it already has (390 for 30, 0 for none) is no
/// change; with `--value` both land. After each, exactly one `50`, and its points (`10`, `11`)
/// as they were. Plant: `TextRotateAppends` (a second `50`), caught at "exactly one".
#[test]
pub fn text_set_rotate() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let (room, h) = (b.addr("room"), b.handle("room"));
    let with50 = testgen::splice_insert(&b.bytes, h, 1, 50, "30");
    let mut bad = Vec::new();
    let mut check = |name: &str, bytes: &[u8], args: &[&str], want: &[&str], changes: bool| {
        let mut a = vec![room.as_str()];
        a.extend_from_slice(args);
        let Ok(p) = plan(bytes, "text set", &a) else {
            bad.push(format!("{name}: refused"));
            return;
        };
        let (before, after) = (entity_pairs(bytes, h), entity_pairs(&p.output, h));
        let same_points = [10, 20, 11, 21]
            .iter()
            .all(|&c| values(&before, c) == values(&after, c));
        let value_ok = args[0] != "--value" || values(&after, 1) == [args[1]];
        if values(&after, 50) != want || p.spans.is_empty() == changes || !same_points || !value_ok
        {
            bad.push(format!(
                "{name}: 50 {:?}, {} spans",
                values(&after, 50),
                p.spans.len()
            ));
        }
    };
    check(
        "no 50, --rotate 450 writes 90",
        &b.bytes,
        &["--rotate", "450"],
        &["90"],
        true,
    );
    check(
        "a 50 of 30, --rotate 90 replaces it",
        &with50,
        &["--rotate", "90"],
        &["90"],
        true,
    );
    check(
        "a 50 of 30, --rotate 30 is no change",
        &with50,
        &["--rotate", "30"],
        &["30"],
        false,
    );
    check(
        "a 50 of 30, --rotate 390 is no change",
        &with50,
        &["--rotate", "390"],
        &["30"],
        false,
    );
    check(
        "no 50, --rotate 0 is no change",
        &b.bytes,
        &["--rotate", "0"],
        &[],
        false,
    );
    check(
        "no 50, --value and --rotate 45 both land",
        &b.bytes,
        &["--value", "NEW", "--rotate", "45"],
        &["45"],
        true,
    );
    assert!(bad.is_empty(), "text_set_rotate: {bad:?}");
    println!("text_set_rotate: 6 cases, one 50 each, the points kept");
}

/// text_set_rotate_refuses_fit: aligned (`72` 3) and fit (`72` 5) text take their angle from
/// their two points: `--rotate` is refused (`DXF-E021`), its next step `entity rotate`. Plant:
/// `TextRotateIgnoresFit`.
#[test]
pub fn text_set_rotate_refuses_fit() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let (room, h) = (b.addr("room"), b.handle("room"));
    let mut got = Vec::new();
    for fit in ["3", "5"] {
        let bytes = testgen::splice_insert(&b.bytes, h, 1, 72, fit);
        let why = match plan(&bytes, "text set", &[&room, "--rotate", "90"]) {
            Ok(p) => format!("landed ({} spans)", p.spans.len()),
            Err(e) => format!("{} {}", k2_mpc_dxf::pack::pack_id(e.code.id), e.next),
        };
        got.push(why);
    }
    assert!(
        got.iter().all(|g| g.starts_with("DXF-E021 `entity rotate")),
        "text_set_rotate_refuses_fit: {got:?}"
    );
    println!("text_set_rotate_refuses_fit: {got:?}");
}

/// A drawing with nothing in it but its tables: the shapes' rows draw on it.
fn blank() -> Vec<u8> {
    use k2_mpc_dxf::template::{empty_doc, EmptyDoc, NewLayer};
    let opts = EmptyDoc::new("mm").layer(NewLayer::new("A-WALL", 1));
    empty_doc(&opts).expect("the empty drawing")
}

/// The entities a plan added, in order, each its pairs.
fn added(p: &Planned) -> Vec<Vec<(i32, String)>> {
    let key = |k: &String| k2_mpc_dxf::handle::from_addr(k).expect("a created key");
    p.created
        .iter()
        .map(|k| entity_pairs(&p.output, key(k)))
        .collect()
}

/// The one value of `code` in an entity's pairs, as a number.
fn one(e: &[(i32, String)], code: i32) -> f64 {
    num(&values(e, code).concat())
}

/// An entity's points of codes `x` and `x + 10`, as numbers.
fn points(e: &[(i32, String)], x: i32) -> Vec<(f64, f64)> {
    let ys = values(e, x + 10);
    values(e, x)
        .iter()
        .zip(&ys)
        .map(|(a, b)| (num(a), num(b)))
        .collect()
}

/// Whether two lists of points are the same to 1e-9.
fn near(a: &[(f64, f64)], b: &[(f64, f64)]) -> bool {
    let close = |p: f64, q: f64| (p - q).abs() < 1e-9;
    let same = |(p, q): (&(f64, f64), &(f64, f64))| close(p.0, q.0) && close(p.1, q.1);
    a.len() == b.len() && a.iter().zip(b).all(same)
}

/// `x,y` as numbers.
fn xy(s: &str) -> (f64, f64) {
    let (x, y) = s.split_once(',').expect("x,y");
    (num(x), num(y))
}

/// add_rect_geometry: `entity add rect` is one closed LWPOLYLINE, its corners `from`,
/// `(to.x, from.y)`, `to` and `(from.x, to.y)` turned about `from` by `--rotate` (a quarter turn
/// exact, 30 degrees to 1e-9); a rect with no width or no height is refused. Plant: `RectOpen`
/// (the closed flag 0).
#[test]
pub fn add_rect_geometry() {
    let bytes = blank();
    let add = |a: &[&str]| match plan(&bytes, "entity add", a) {
        Ok(p) => p,
        Err(e) => panic!("add_rect_geometry: {a:?} refused: {e}"),
    };
    let (c, s) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
    let t30 = |x: f64, y: f64| (1.0 + x * c - y * s, 2.0 + x * s + y * c);
    let plain = vec![(1.0, 2.0), (5.0, 2.0), (5.0, 4.0), (1.0, 4.0)];
    let quarter = vec![(1.0, 2.0), (1.0, 6.0), (-1.0, 6.0), (-1.0, 2.0)];
    let thirty = vec![(1.0, 2.0), t30(4.0, 0.0), t30(4.0, 2.0), t30(0.0, 2.0)];
    let cases = [(None, plain), (Some("90"), quarter), (Some("30"), thirty)];
    for (rotate, want) in &cases {
        let mut a = vec!["rect", "--from", "1,2", "--to", "5,4"];
        if let Some(r) = rotate {
            a.extend(["--rotate", *r]);
        }
        let p = add(&a);
        let e = added(&p);
        assert_eq!(e.len(), 1, "add_rect_geometry: {rotate:?}: one entity");
        let r = &e[0];
        let shape = (values(r, 0).concat(), one(r, 90), one(r, 70));
        assert_eq!(
            shape,
            ("LWPOLYLINE".to_owned(), 4.0, 1.0),
            "add_rect_geometry: {rotate:?}: kind, count, closed"
        );
        let got = points(r, 10);
        assert!(near(&got, want), "add_rect_geometry: {rotate:?}: {got:?}");
    }
    for to in ["1,9", "9,2"] {
        let a = ["rect", "--from", "1,2", "--to", to];
        let id = refused_id(&bytes, "entity add", &a);
        assert_eq!(id, "DXF-E004", "add_rect_geometry: --to {to}");
    }
    println!("add_rect_geometry: 3 rects and 2 refusals");
}

/// add_door_swing: `entity add door` is an ARC centred on the hinge with radius W, then the
/// leaf LINE from the hinge. `left` puts the leaf at `wall + open` and the arc runs from the
/// wall to it; `right` puts it at `wall − open` and the arc runs from it to the wall: walls of
/// 0, 90 and 225 degrees, both swings, and an `--open` of 30, to 1e-9. The hinge, the wall and
/// the swing have no default; a swing is left or right; an opening is above 0 and at most 180.
/// Plant: `DoorSwingMirrored`.
#[test]
pub fn add_door_swing() {
    let bytes = blank();
    let add = |a: &[&str]| match plan(&bytes, "entity add", a) {
        Ok(p) => p,
        Err(e) => panic!("add_door_swing: {a:?} refused: {e}"),
    };
    let mut n = 0;
    let cases = [("0", "90"), ("90", "90"), ("225", "90"), ("90", "30")];
    for (wall, open) in cases {
        for swing in ["left", "right"] {
            let mut a = vec!["door", "--hinge", "10,20", "--width", "90"];
            a.extend(["--wall", wall, "--swing", swing, "--open", open]);
            let p = add(&a);
            let e = added(&p);
            let kinds: Vec<String> = e.iter().map(|x| values(x, 0).concat()).collect();
            assert_eq!(kinds, ["ARC", "LINE"], "add_door_swing: {a:?}");
            let (t, o) = (num(wall), num(open));
            let left = swing == "left";
            let leaf = if left { t + o } else { t - o };
            let (a0, a1) = if left { (t, leaf) } else { (leaf, t) };
            let deg = |x: f64| x.rem_euclid(360.0);
            let arc = &e[0];
            let ends = (one(arc, 50), one(arc, 51));
            let arc_ok = near(&[ends], &[(deg(a0), deg(a1))]);
            assert!(arc_ok, "add_door_swing: {a:?}: arc {ends:?}");
            let centre_ok = near(&points(arc, 10), &[(10.0, 20.0)]) && one(arc, 40) == 90.0;
            assert!(centre_ok, "add_door_swing: {a:?}: centre");
            let line = &e[1];
            let (s, c) = leaf.to_radians().sin_cos();
            let tip = (10.0 + 90.0 * c, 20.0 + 90.0 * s);
            let got = (points(line, 10), points(line, 11));
            let leaf_ok = near(&got.0, &[(10.0, 20.0)]) && near(&got.1, &[tip]);
            assert!(leaf_ok, "add_door_swing: {a:?}: leaf {got:?}, want {tip:?}");
            n += 1;
        }
    }
    let full = ["--hinge", "0,0", "--wall", "0", "--swing", "left"];
    let mut bad: Vec<Vec<&str>> = Vec::new();
    for k in 0..3 {
        // one of the three left out
        bad.push([&full[..2 * k], &full[2 * k + 2..]].concat());
    }
    let mut up = full.to_vec();
    up[5] = "up";
    bad.push(up);
    for open in ["0", "181"] {
        bad.push([&full[..], &["--open", open][..]].concat());
    }
    for extra in &bad {
        let mut a = vec!["door", "--width", "9"];
        a.extend_from_slice(extra);
        let id = refused_id(&bytes, "entity add", &a);
        assert_eq!(id, "DXF-E004", "add_door_swing: {a:?}");
    }
    println!("add_door_swing: {n} doors, {} refusals", bad.len());
}

/// add_stair_counts: `entity add stair` is a closed outline W wide along the run, N−1 tread
/// lines across it at even steps of the run, and an arrow (a shaft from `from` to `to` and a
/// three-point head whose tip is `to`, its size a quarter of the smaller of W and the run);
/// `--no-arrow` leaves the arrow out. Along an axis and on a slant (a 3-4-5 run), to 1e-9. 1 to
/// 200 treads and a run, or refused. Plant: `StairTreadOffByOne` (N treads).
#[test]
pub fn add_stair_counts() {
    let bytes = blank();
    let add = |a: &[&str]| match plan(&bytes, "entity add", a) {
        Ok(p) => p,
        Err(e) => panic!("add_stair_counts: {a:?} refused: {e}"),
    };
    let runs = [("0,0", "300,0", 6), ("10,10", "310,410", 4)];
    for (from, to, n) in runs {
        let treads = n.to_string();
        let mut a = vec!["stair", "--from", from, "--to", to, "--width", "100"];
        a.extend(["--treads", treads.as_str()]);
        let p = add(&a);
        let e = added(&p);
        let kinds: Vec<String> = e.iter().map(|x| values(x, 0).concat()).collect();
        let lines = kinds.iter().filter(|k| *k == "LINE").count();
        let shape = (e.len(), lines, kinds[0].as_str());
        let want = (n + 2, n - 1, "LWPOLYLINE");
        assert_eq!(shape, want, "add_stair_counts: {a:?}: counts");
        let (f, t) = (xy(from), xy(to));
        let (dx, dy) = (t.0 - f.0, t.1 - f.1);
        let run = (dx * dx + dy * dy).sqrt();
        let (ux, uy) = (dx / run, dy / run);
        let (ox, oy) = (-uy * 50.0, ux * 50.0);
        let outline = [
            (f.0 - ox, f.1 - oy),
            (t.0 - ox, t.1 - oy),
            (t.0 + ox, t.1 + oy),
            (f.0 + ox, f.1 + oy),
        ];
        let outline_ok = one(&e[0], 70) == 1.0 && near(&points(&e[0], 10), &outline);
        assert!(outline_ok, "add_stair_counts: {to}: outline");
        for (k, tread) in e.iter().enumerate().take(n).skip(1) {
            let step = k as f64 / n as f64;
            let c = (f.0 + dx * step, f.1 + dy * step);
            let ends = (points(tread, 10), points(tread, 11));
            let (lo, hi) = ([(c.0 - ox, c.1 - oy)], [(c.0 + ox, c.1 + oy)]);
            let ok = near(&ends.0, &lo) && near(&ends.1, &hi);
            assert!(ok, "add_stair_counts: {to}: tread {k}: {ends:?}");
        }
        let s = 100f64.min(run) / 4.0;
        let back = (t.0 - ux * s, t.1 - uy * s);
        let side = (-uy * s / 2.0, ux * s / 2.0);
        let tip = [
            (back.0 + side.0, back.1 + side.1),
            t,
            (back.0 - side.0, back.1 - side.1),
        ];
        let (shaft, head) = (points(&e[n], 10), points(&e[n + 1], 10));
        let arrow_ok = near(&shaft, &[f, t]) && near(&head, &tip);
        assert!(arrow_ok, "add_stair_counts: {to}: arrow {shaft:?} {head:?}");
    }
    let mut a = vec!["stair", "--from", "0,0", "--to", "0,90"];
    a.extend(["--width", "40", "--treads", "3", "--no-arrow"]);
    let p = add(&a);
    assert_eq!(added(&p).len(), 3, "add_stair_counts: --no-arrow");
    for (to, treads) in [("0,90", "0"), ("0,90", "201"), ("0,0", "3")] {
        let mut a = vec!["stair", "--from", "0,0", "--to", to];
        a.extend(["--width", "40", "--treads", treads]);
        let id = refused_id(&bytes, "entity add", &a);
        assert_eq!(id, "DXF-E004", "add_stair_counts: {a:?}");
    }
    println!("add_stair_counts: 2 runs, --no-arrow and 3 refusals");
}

/// primitives_golden: a rect (plain and turned a quarter), a door of each swing and a stair
/// (with and without its arrow) on an empty drawing, byte for byte: each call's line and the
/// pairs it adds, and the drawing rendered through the pack's SVG render. Quarter angles only,
/// so every number is an exact decimal on every platform. `GOLDEN_WRITE=1` writes the files (in
/// a job, at the commit that adds the shapes).
#[test]
pub fn primitives_golden() {
    use k2_mpc_cad_model::draw::render::RenderOpts;
    use k2_mpc_dxf::draw::view_svg;
    use k2_mpc_dxf::template::{empty_doc, EmptyDoc, NewLayer};
    let opts = EmptyDoc::new("mm")
        .layer(NewLayer::new("A-WALL", 1))
        .layer(NewLayer::new("A-DOOR", 4))
        .layer(NewLayer::new("A-STAIR", 3));
    let mut bytes = empty_doc(&opts).expect("the empty drawing");
    let calls = [
        "rect --from 0,0 --to 400,300 --layer A-WALL",
        "rect --from 500,0 --to 600,50 --rotate 90",
        "door --hinge 100,0 --width 90 --wall 0 --swing left --layer A-DOOR",
        "door --hinge 300,300 --width 80 --wall 180 --swing right --layer A-DOOR",
        "stair --from 450,100 --to 450,400 --width 100 --treads 5 --layer A-STAIR",
        "stair --from 0,400 --to 300,400 --width 60 --treads 3 --no-arrow",
    ];
    let mut text = String::new();
    for call in calls {
        let a: Vec<&str> = call.split(' ').collect();
        let p = match plan(&bytes, "entity add", &a) {
            Ok(p) => p,
            Err(e) => panic!("primitives_golden: {call} refused: {e}"),
        };
        text.push_str(&format!("entity add {call}\n{}\n", p.stdout));
        for e in added(&p) {
            for (code, v) in e {
                text.push_str(&format!("{code:>4} {v}\n"));
            }
        }
        bytes = p.output;
    }
    let render = RenderOpts {
        region: Some([-100.0, -100.0, 800.0, 500.0]),
        layers: None,
        width: 450,
        ..RenderOpts::default()
    };
    let svg = view_svg(&bytes, &render).expect("primitives_golden: the picture");
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let write = std::env::var("GOLDEN_WRITE").as_deref() == Ok("1");
    let files = [("primitives-pairs.txt", text), ("primitives.svg", svg)];
    for (name, got) in &files {
        let path = dir.join(name);
        if write {
            std::fs::write(&path, got).unwrap();
            println!("primitives_golden: wrote {name}");
            continue;
        }
        let want = std::fs::read_to_string(&path)
            .unwrap_or_else(|_| panic!("no golden {}: write it at this commit", path.display()));
        assert!(*got == want, "primitives_golden: {name} differs");
    }
    println!("primitives_golden: 6 shapes, pairs and picture byte for byte");
}

/// origin_shifts_inputs_only: `--origin 100,50` is added to each point a call takes and to
/// nothing else. Each plan with it is byte for byte the plan with its points shifted by hand (a
/// line, a polyline, a circle, a text, a rect, a door, a stair, a block, the centre of a turn
/// and of a scale), with the origin echoed in its data; a move's `--by` is the same with it and
/// without. Stored coordinates are offset once: a line added with it reads back at the shifted
/// points, its plan's bounds are those points, and a move of it with the origin goes by `--by`
/// alone. Plant: `OriginOnDelta`.
#[test]
pub fn origin_shifts_inputs_only() {
    let b = testgen::edit_sampler(Ver::R2018).build();
    let wall = b.addr("wall");
    let given = [
        "entity add line --from 1,2 --to 3,4".to_owned(),
        "entity add polyline --points 0,0;5,0;5,5".to_owned(),
        "entity add circle --center 2,2 --radius 1".to_owned(),
        "entity add text --at 1,1 --height 2 --value A".to_owned(),
        "entity add rect --from 0,0 --to 4,3 --rotate 90".to_owned(),
        "entity add door --hinge 1,1 --width 9 --wall 0 --swing left".to_owned(),
        "entity add stair --from 0,0 --to 0,30 --width 10 --treads 3".to_owned(),
        "block insert --block TAGGED --at 2,2".to_owned(),
        format!("entity rotate {wall} --by 90 --about 1,1"),
        format!("entity scale {wall} --factor 2 --about 1,1"),
    ];
    let by_hand = [
        "entity add line --from 101,52 --to 103,54".to_owned(),
        "entity add polyline --points 100,50;105,50;105,55".to_owned(),
        "entity add circle --center 102,52 --radius 1".to_owned(),
        "entity add text --at 101,51 --height 2 --value A".to_owned(),
        "entity add rect --from 100,50 --to 104,53 --rotate 90".to_owned(),
        "entity add door --hinge 101,51 --width 9 --wall 0 --swing left".to_owned(),
        "entity add stair --from 100,50 --to 100,80 --width 10 --treads 3".to_owned(),
        "block insert --block TAGGED --at 102.0,52.0".to_owned(),
        format!("entity rotate {wall} --by 90 --about 101.0,51.0"),
        format!("entity scale {wall} --factor 2 --about 101.0,51.0"),
    ];
    for (g, h) in given.iter().zip(&by_hand) {
        let mut a: Vec<&str> = g.split(' ').collect();
        a.extend(["--origin", "100,50"]);
        let verb = a[..2].join(" ");
        let with = match plan(&b.bytes, &verb, &a[2..]) {
            Ok(p) => p,
            Err(e) => panic!("origin_shifts_inputs_only: {g}: {e}"),
        };
        let hand: Vec<&str> = h.split(' ').collect();
        let want = match plan(&b.bytes, &verb, &hand[2..]) {
            Ok(p) => p,
            Err(e) => panic!("origin_shifts_inputs_only: {h}: {e}"),
        };
        let same = with.output == want.output;
        assert!(same, "origin_shifts_inputs_only: {g}");
        let echo = with.data.to_json().contains(r#""origin":[100,50]"#);
        assert!(echo, "origin_shifts_inputs_only: {g}: data");
    }
    // a move's --by is a delta: never past the origin
    let moved = |extra: &[&str]| {
        let mut a = vec![wall.as_str(), "--by", "1,0"];
        a.extend_from_slice(extra);
        match plan(&b.bytes, "entity move", &a) {
            Ok(p) => p.output,
            Err(e) => panic!("origin_shifts_inputs_only: entity move: {e}"),
        }
    };
    let same = moved(&["--origin", "100,50"]) == moved(&[]);
    assert!(same, "origin_shifts_inputs_only: --by, never shifted");
    // offset once: stored, read and moved
    let mut add = vec!["line", "--from", "1,2", "--to", "3,4"];
    add.extend(["--origin", "100,50"]);
    let p = match plan(&b.bytes, "entity add", &add) {
        Ok(p) => p,
        Err(e) => panic!("origin_shifts_inputs_only: the line: {e}"),
    };
    let h = k2_mpc_dxf::handle::from_addr(&p.created.concat()).expect("the new line");
    let e = entity_pairs(&p.output, h);
    let stored = (points(&e, 10), points(&e, 11));
    let once = near(&stored.0, &[(101.0, 52.0)]) && near(&stored.1, &[(103.0, 54.0)]);
    assert!(once, "origin_shifts_inputs_only: stored {stored:?}");
    let data = p.data.to_json();
    let bounds = data.contains(r#""bbox_after":[101,52,103,54]"#);
    assert!(bounds, "origin_shifts_inputs_only: the plan's data {data}");
    let key = k2_mpc_dxf::handle::key(h);
    let mv = [key.as_str(), "--by", "1,0", "--origin", "100,50"];
    let q = match plan(&p.output, "entity move", &mv) {
        Ok(q) => q,
        Err(e) => panic!("origin_shifts_inputs_only: the move: {e}"),
    };
    let after = points(&entity_pairs(&q.output, h), 10);
    let ok = near(&after, &[(102.0, 52.0)]);
    assert!(ok, "origin_shifts_inputs_only: moved to {after:?}");
    println!("origin_shifts_inputs_only: 10 calls shifted by hand, --by not, stored once");
}

/// Five lines and circles about the window -1,-1,21,11, by their addresses: a line and a circle
/// wholly inside, a line and a circle across its edge, a line outside it.
fn window_fixture(row: &str) -> (Vec<u8>, Vec<String>) {
    let mut bytes = blank();
    let mut keys = Vec::new();
    for call in [
        "line --from 0,0 --to 10,0",
        "circle --center 5,5 --radius 2",
        "line --from 15,5 --to 30,5",
        "circle --center 20,10 --radius 3",
        "line --from 40,40 --to 50,40",
    ] {
        let a: Vec<&str> = call.split(' ').collect();
        let p = landed(row, &bytes, "entity add", &a);
        keys.extend(p.created);
        bytes = p.output;
    }
    (bytes, keys)
}

/// The fixture's addresses `keys` no longer in `bytes`, in order.
fn gone(bytes: &[u8], keys: &[String]) -> Vec<String> {
    let doc = doc_of(bytes);
    let left: Vec<u64> = doc.entities.iter().filter_map(|e| e.handle).collect();
    let key = |k: &String| k2_mpc_dxf::handle::from_addr(k).expect("a fixture key");
    let gone = keys.iter().filter(|k| !left.contains(&key(k)));
    gone.cloned().collect()
}

/// delete_window_matches_find: a selector delete removes what `entity find` lists for the same
/// flags, and that is the set by hand: a window takes what lies wholly inside, a crossing what
/// touches, `--kind` keeps its kind, a window given past `--origin` is the window it names.
/// Plant: `WindowAsCrossing` (the one function both resolve through).
#[test]
pub fn delete_window_matches_find() {
    let (bytes, keys) = window_fixture("delete_window_matches_find");
    let win = ["--window", "-1,-1,21,11"];
    let cross = ["--crossing", "-1,-1,21,11"];
    let circles = ["--window", "-1,-1,21,11", "--kind", "CIRCLE"];
    let past = ["--window", "-101,-51,-79,-39", "--origin", "100,50"];
    let cases: [(&[&str], &[&str], &[usize]); 4] = [
        (&win, &win, &[0, 1]),
        (&cross, &cross, &[0, 1, 2, 3]),
        (&circles, &circles, &[1]),
        (&past, &win, &[0, 1]),
    ];
    for (flags, find, want) in cases {
        let want: Vec<String> = want.iter().map(|&k| keys[k].clone()).collect();
        let n = want.len().to_string();
        let mut a = flags.to_vec();
        a.extend(["--count", n.as_str()]);
        let p = match plan(&bytes, "entity delete", &a) {
            Ok(p) => p,
            Err(e) => panic!("delete_window_matches_find: {a:?}: {e}"),
        };
        let got = gone(&p.output, &keys);
        assert_eq!(got, want, "delete_window_matches_find: {flags:?}: deleted");
        let o = match k2_mpc_dxf::verbs::run(&bytes, "entity find", find) {
            Ok(o) => o,
            Err(e) => panic!("delete_window_matches_find: find {find:?}: {e}"),
        };
        let rows = o.stdout.lines().map(|l| l.split('\t').next().unwrap_or(""));
        let found: Vec<String> = rows.map(str::to_owned).collect();
        assert_eq!(found, want, "delete_window_matches_find: {flags:?}: find");
    }
    println!("delete_window_matches_find: 4 selectors, each find's rows and the set by hand");
}

/// delete_window_count: a selector delete needs `--count N` and lands only when it matches N
/// (`DXF-E055` otherwise, nothing planned), so a count taken before the drawing changed is
/// refused; a selector with addresses, without a window or crossing, or without a count is
/// refused as usage. Plant: `CountUnchecked`.
#[test]
pub fn delete_window_count() {
    let (bytes, keys) = window_fixture("delete_window_count");
    let call = |b: &[u8], n: &str| {
        let a = ["--window", "-1,-1,21,11", "--count", n];
        refused_id(b, "entity delete", &a)
    };
    let off = [call(&bytes, "1"), call(&bytes, "3")];
    assert_eq!(
        off,
        ["DXF-E055", "DXF-E055"],
        "delete_window_count: count off by one"
    );
    let exact = call(&bytes, "2");
    assert!(
        exact.starts_with("landed"),
        "delete_window_count: count 2: {exact}"
    );
    // the count was taken; then a line is drawn inside the window
    let more = ["line", "--from", "1,1", "--to", "2,2"];
    let later = landed("delete_window_count", &bytes, "entity add", &more).output;
    let a = ["--window", "-1,-1,21,11", "--count", "2"];
    let why = match plan(&later, "entity delete", &a) {
        Ok(p) => format!("landed ({} spans)", p.spans.len()),
        Err(e) => format!("{} {}", k2_mpc_dxf::pack::pack_id(e.code.id), e.why),
    };
    assert_eq!(
        why, "DXF-E055 expected 2, matched 3",
        "delete_window_count: stale count"
    );
    let both = [keys[0].as_str(), "--window", "-1,-1,21,11", "--count", "1"];
    let usage = [
        refused_id(&bytes, "entity delete", &["--window", "-1,-1,21,11"]),
        refused_id(
            &bytes,
            "entity delete",
            &["--window", "-1,-1,21,11", "--count", "0"],
        ),
        refused_id(&bytes, "entity delete", &["--layer", "0", "--count", "2"]),
        refused_id(&bytes, "entity delete", &both),
    ];
    assert_eq!(usage, ["DXF-E004"; 4], "delete_window_count: usage");
    println!("delete_window_count: off by one and stale refused, exact lands, 4 usages refused");
}
