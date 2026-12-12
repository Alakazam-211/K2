//! The empty deck's rows (`hooks::empty_doc`, `template::empty_deck`), as functions the test
//! file and the mutants both run: each returns its first failed check as an error that names
//! the row and the check.

use std::collections::BTreeMap;

use k2_mpc_base::index::IndexLimits;
use k2_mpc_opc::package::problems;
use k2_mpc_pptx::hooks::{self, HookError, EMPTY_DOC_OPTIONS};
use k2_mpc_pptx::index::draft;
use k2_mpc_pptx::template::{self, SlideSize, LAYOUT_ID, LAYOUT_NAME, MASTER_ID, SLIDE_ID};
use k2_mpc_pptx::verbs::{self, apply, Edit, LayoutSel};
use k2_mpc_pptx::Pptx;

use super::{entries, limits};

/// The host's options from pairs.
pub fn opts(kv: &[(&str, &str)]) -> BTreeMap<String, String> {
    kv.iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

/// The empty decks the rows and the checkers take: the default (16:9) and 4:3, by file name.
pub fn files() -> Vec<(String, Vec<u8>)> {
    [("empty-16x9", None), ("empty-4x3", Some("4:3"))]
        .into_iter()
        .map(|(name, size)| {
            let o = size.map_or_else(BTreeMap::new, |s| opts(&[("size", s)]));
            let bytes = hooks::empty_doc("pptx", &format!("{name}.pptx"), &o)
                .unwrap_or_else(|e| panic!("{name}: the empty deck: {e:?}"));
            (name.to_owned(), bytes)
        })
        .collect()
}

fn want(row: &str, ok: bool, what: impl std::fmt::Display) -> Result<(), String> {
    if ok {
        Ok(())
    } else {
        Err(format!("{row}: {what}"))
    }
}

/// empty_doc_reads_back: each size's empty deck opens through this pack's reader as one blank
/// slide (id 256, shown, no notes) on the one master's one layout (`Blank`), at the size asked
/// for; the package has no problem (every part typed, every relationship's target there), writes
/// back to its own bytes, and a second zip reader sees the same 14 entries; the structure index
/// holds the slide, the master and the layout and no shape; `slide list` shows one slide with no
/// shape; and the verbs work on it (a text box on the slide, a slide from the `Blank` layout).
pub fn row_reads_back() -> Result<(), String> {
    let row = "empty_doc_reads_back";
    let l = limits();
    for (size, o) in [
        (SlideSize::Wide, opts(&[])),
        (SlideSize::Wide, opts(&[("size", "16:9")])),
        (SlideSize::Standard, opts(&[("size", "4:3")])),
    ] {
        let at = size.word();
        let bytes = hooks::empty_doc("pptx", "deck.pptx", &o)
            .map_err(|e| format!("{row}: {at}: refused: {e:?}"))?;
        let p = Pptx::open(&bytes, &l).map_err(|e| format!("{row}: {at}: doesn't open: {e}"))?;
        let d = &p.deck;
        want(
            row,
            d.slides.len() == 1,
            format!("{at}: {} slides, want 1", d.slides.len()),
        )?;
        let s = &d.slides[0];
        want(
            row,
            s.id == SLIDE_ID && !s.hidden && s.notes.is_none(),
            format!("{at}: the slide is {s:?}"),
        )?;
        want(
            row,
            d.masters.len() == 1 && d.masters[0].layouts.len() == 1,
            format!("{at}: masters and layouts {:?}", d.masters),
        )?;
        let (m, lay) = (&d.masters[0], &d.masters[0].layouts[0]);
        want(
            row,
            m.id == Some(MASTER_ID)
                && lay.id == Some(LAYOUT_ID)
                && lay.name == LAYOUT_NAME
                && lay.kind.as_deref() == Some("blank"),
            format!("{at}: the master {:?} and layout {lay:?}", m.id),
        )?;
        want(
            row,
            s.layout.as_deref() == Some(lay.part.as_str()),
            format!(
                "{at}: the slide's layout is {:?}, want {}",
                s.layout, lay.part
            ),
        )?;
        want(
            row,
            d.size == Some(size.emu()) && !d.sections && d.notes_master.is_none(),
            format!(
                "{at}: size {:?} (want {:?}), sections {}, notes master {:?}",
                d.size,
                size.emu(),
                d.sections,
                d.notes_master
            ),
        )?;
        let parts: BTreeMap<String, (&str, &[u8])> = p
            .opc
            .parts
            .iter()
            .map(|(k, x)| (k.clone(), (x.name.as_str(), x.content.as_slice())))
            .collect();
        let found = problems(&parts, &l);
        want(
            row,
            found.is_empty(),
            format!("{at}: package problems {found:?}"),
        )?;
        want(
            row,
            p.encode().ok().as_deref() == Some(bytes.as_slice()),
            format!("{at}: the package doesn't write back to its own bytes"),
        )?;
        let names: Vec<String> = entries(&bytes).into_iter().map(|(n, _)| n).collect();
        want(
            row,
            names.len() == 14 && names[0] == "[Content_Types].xml",
            format!("{at}: the second zip reader sees {names:?}"),
        )?;
        let ix = draft(&p, &IndexLimits::new(100_000, 64, 64 << 20, 64 << 10), &l)
            .map_err(|e| format!("{row}: {at}: doesn't index: {e}"))?;
        let kinds: Vec<(String, String)> = ix
            .nodes
            .iter()
            .map(|n| (n.kind.clone(), n.key.clone().unwrap_or_default()))
            .collect();
        want(
            row,
            ix.attrs.get("slides").map(String::as_str) == Some("1")
                && kinds.iter().filter(|(k, _)| k == "slide").count() == 1
                && kinds.contains(&("slide".into(), format!("@sld:{SLIDE_ID}")))
                && kinds
                    .iter()
                    .all(|(k, _)| matches!(k.as_str(), "slide" | "master" | "layout")),
            format!("{at}: the index holds {kinds:?} ({:?})", ix.attrs),
        )?;
        let list = verbs::list(&bytes, &l).map_err(|e| format!("{row}: {at}: slide list: {e}"))?;
        want(
            row,
            list.len() == 1
                && list[0].shapes.is_empty()
                && list[0].title.is_empty()
                && list[0].layout.as_deref() == Some(LAYOUT_NAME),
            format!("{at}: slide list {list:?}"),
        )?;
        let boxed = apply(
            &bytes,
            &Edit::AddTextBox {
                slide: SLIDE_ID,
                at: (838_200, 838_200, 3_000_000, 500_000),
                text: "first".into(),
            },
            &l,
        )
        .map_err(|e| format!("{row}: {at}: shape add: {e}"))?;
        let after = verbs::list(&boxed.bytes, &l)
            .map_err(|e| format!("{row}: {at}: slide list after shape add: {e}"))?;
        want(
            row,
            after.len() == 1 && after[0].shapes.len() == 1,
            format!("{at}: after shape add {after:?}"),
        )?;
        let added = apply(
            &bytes,
            &Edit::AddSlide {
                layout: LayoutSel::Name(LAYOUT_NAME.into()),
                place: None,
            },
            &l,
        )
        .map_err(|e| format!("{row}: {at}: slide add: {e}"))?;
        let two = Pptx::open(&added.bytes, &l)
            .map_err(|e| format!("{row}: {at}: slide add's deck doesn't open: {e}"))?;
        want(
            row,
            two.deck.slides.len() == 2,
            format!("{at}: slide add gave {} slides", two.deck.slides.len()),
        )?;
    }
    println!("{row}: 16:9 (default and named) and 4:3: one blank slide each, indexed, verbs work");
    Ok(())
}

/// How a hook's answer reads in the table: `ok`, the code, `unsupported` or `unreadable`.
pub fn kind(r: &Result<Vec<u8>, HookError>) -> String {
    match r {
        Ok(_) => "ok".to_owned(),
        Err(HookError::Bad { code, .. }) => code.clone(),
        Err(HookError::Unreadable { .. }) => "unreadable".to_owned(),
        Err(HookError::Unsupported { .. }) => "unsupported".to_owned(),
    }
}

/// empty_doc_refusals: the same inputs give the same bytes (the name isn't written; the
/// default size is `16:9` and is the template's), another size other bytes; an unknown option
/// is `unknown_option`, another extension unsupported (any case of `pptx` is taken), a size the
/// pack doesn't make `bad_size`.
pub fn row_refusals() -> Result<(), String> {
    let row = "empty_doc_refusals";
    want(
        row,
        EMPTY_DOC_OPTIONS == ["size"],
        format!("the options are {EMPTY_DOC_OPTIONS:?}"),
    )?;
    let make = |name: &str, kv: &[(&str, &str)]| {
        hooks::empty_doc("pptx", name, &opts(kv)).map_err(|e| format!("{row}: refused: {e:?}"))
    };
    let a = make("a.pptx", &[])?;
    want(
        row,
        make("a.pptx", &[])? == a,
        "the same inputs, other bytes",
    )?;
    want(
        row,
        make("another name.pptx", &[])? == a,
        "the name changed the bytes",
    )?;
    want(
        row,
        make("a.pptx", &[("size", "16:9")])? == a,
        "16:9 named isn't the default",
    )?;
    want(
        row,
        template::empty_deck(SlideSize::Wide).ok().as_ref() == Some(&a),
        "the hook's deck isn't the template's",
    )?;
    want(
        row,
        make("a.pptx", &[("size", "4:3")])? != a,
        "4:3 gave the 16:9 bytes",
    )?;
    for (want_kind, ext, kv) in [
        ("unknown_option", "pptx", vec![("sizes", "4:3")]),
        (
            "unknown_option",
            "pptx",
            vec![("size", "4:3"), ("sheet", "A")],
        ),
        ("unsupported", "ppt", vec![]),
        ("unsupported", "potx", vec![]),
        ("unsupported", "xlsx", vec![]),
        ("unsupported", "", vec![]),
        ("bad_size", "pptx", vec![("size", "16:10")]),
        ("bad_size", "pptx", vec![("size", "")]),
        ("ok", "PPTX", vec![]),
        ("ok", "Pptx", vec![("size", "4:3")]),
    ] {
        let got = kind(&hooks::empty_doc(ext, "x", &opts(&kv)));
        want(
            row,
            got == want_kind,
            format!("{ext:?} {kv:?}: {got}, want {want_kind}"),
        )?;
    }
    println!("{row}: same inputs same bytes; 10 refusal cases as stated");
    Ok(())
}
