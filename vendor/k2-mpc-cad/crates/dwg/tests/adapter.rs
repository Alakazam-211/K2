//! The mapping between the standalone format reader and the drawing model: every refusal code
//! one for one, the multileader bounds the two share, and a multileader's content converted
//! field for field.

use std::collections::BTreeSet;

use k2_mpc_cad_model::error::NOT_FOUND;
use k2_mpc_dwg::drawing::model_mleader;
use k2_mpc_dwg::error::{from_format, mapped_codes, ALL};

/// Every code the format reader has maps to one code of the drawing model's, its offset, why
/// and next step kept: the same id, name and exit for each `DWG-E…` code, and the model's
/// address not found for a missing section. No two map to one, and every code of this crate's
/// list is reached.
#[test]
pub fn every_format_code_maps_one_for_one() {
    let mut mapped = BTreeSet::new();
    for f in dwg_format::error::ALL {
        let got = from_format(dwg_format::DwgError::new(f, "why", "next").at(7));
        assert_eq!(
            (got.offset, got.why.as_str(), got.next.as_str()),
            (Some(7), "why", "next"),
            "{}: its offset, why and next step",
            f.id
        );
        if f == dwg_format::error::SECTION_MISSING {
            assert_eq!(
                got.code, NOT_FOUND,
                "{}: the model's address not found",
                f.id
            );
        } else {
            assert_eq!(
                (got.code.id, got.code.name, got.code.exit),
                (f.id, f.name, f.exit),
                "{}: the same code",
                f.id
            );
            assert!(ALL.contains(&got.code), "{}: in this crate's list", f.id);
        }
        assert!(mapped.insert(got.code.id), "{}: two codes map to one", f.id);
    }
    let listed: BTreeSet<&str> = ALL.iter().map(|c| c.id).chain([NOT_FOUND.id]).collect();
    assert_eq!(mapped, listed, "every code of this crate's list is reached");
    assert_eq!(
        mapped_codes().count(),
        dwg_format::error::ALL.len(),
        "the table names each of the format reader's codes"
    );
}

/// The multileader bounds are the drawing model's: the format reader keeps the lines and points
/// the model keeps.
#[test]
pub fn leader_limits_equal_the_models() {
    assert_eq!(
        (
            dwg_format::leaders::LINES_MAX,
            dwg_format::leaders::POINTS_MAX
        ),
        (
            k2_mpc_cad_model::leader::LINES_MAX,
            k2_mpc_cad_model::leader::POINTS_MAX
        ),
        "the format reader's bounds against the model's"
    );
}

/// A multileader's content, every field set, converted to the drawing model's: each field the
/// same, and the model's outline and lines from it. The first is the content the format
/// reader's `multileaders_with_text` row reads from its bytes.
#[test]
pub fn multileader_content_converted_field_for_field() {
    use dwg_format::leaders::{Branch, Mleader};
    let read = Mleader {
        text: Some("Note\\Pline 2".into()),
        at: Some([11.0, 6.0]),
        attachment: Some(1),
        height: Some(2.5),
        leaders: vec![
            Branch {
                landing: Some([10.0, 5.0]),
                lines: vec![vec![[0.0, 0.0], [4.0, 3.0]], vec![[2.0, -1.0]]],
            },
            Branch {
                landing: Some([-10.0, 5.0]),
                lines: vec![vec![[-3.0, 0.0], [-6.0, 2.5]]],
            },
        ],
        dropped: 0,
        arrow_block: Some(0x77),
        arrow_size: Some(0.75),
    };
    let other = Mleader {
        text: None,
        at: None,
        attachment: Some(9),
        height: None,
        leaders: vec![Branch {
            landing: None,
            lines: vec![vec![[1.0, 2.0]]],
        }],
        dropped: 3,
        arrow_block: None,
        arrow_size: Some(1.5),
    };
    for m in [&read, &other] {
        let got = model_mleader(m);
        assert_eq!(got.text, m.text, "its text");
        assert_eq!(got.at, m.at, "where its text sits");
        assert_eq!(got.attachment, m.attachment, "its attachment");
        assert_eq!(got.height, m.height, "its height");
        assert_eq!(got.leaders.len(), m.leaders.len(), "its leaders");
        for (g, b) in got.leaders.iter().zip(&m.leaders) {
            assert_eq!(
                (g.landing, &g.lines),
                (b.landing, &b.lines),
                "a leader's landing and lines"
            );
        }
        assert_eq!(got.dropped, m.dropped, "what was dropped");
        assert_eq!(got.arrow_block, m.arrow_block, "its arrowhead block");
        assert_eq!(got.arrow_size, m.arrow_size, "its arrowhead size");
    }
    let model = model_mleader(&read);
    assert_eq!(
        model.first_line(),
        vec![[0.0, 0.0], [4.0, 3.0], [10.0, 5.0]],
        "the outline: the first leader's first line, then its landing"
    );
    assert_eq!(
        model.lines(),
        vec![
            vec![[0.0, 0.0], [4.0, 3.0], [10.0, 5.0]],
            vec![[2.0, -1.0], [10.0, 5.0]],
            vec![[-3.0, 0.0], [-6.0, 2.5], [-10.0, 5.0]],
        ],
        "every line, then its leader's landing"
    );
}
