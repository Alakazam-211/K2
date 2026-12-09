//! The parity framework on the kit's own verbs, with a plain-text pack: every
//! row through the harness, and negative controls proving it fails loudly.

use std::sync::Arc;
use std::time::Instant;

use k2_mpc_base::parity::{
    self, Case, Failure, Output, ParityRow, PersonAction, Registry, RowStatus, Step, Tier,
};
use k2_mpc_base::session::{Pack, TextFilePack};

fn pack() -> Arc<dyn Pack> {
    Arc::new(TextFilePack::new("text", 4 << 20))
}

/// A plain-text pack's parity list: the kit's verbs only. An exhaustive `match`, as every
/// pack writes it.
fn row(a: PersonAction) -> ParityRow {
    use PersonAction as P;
    match a {
        P::Open => ParityRow::live(a, &["open"]),
        P::Close => ParityRow::live(a, &["leave"]),
        P::ReadAll => ParityRow::live(a, &["cat", "wc"]),
        P::ViewRange => ParityRow::live(a, &["head", "tail", "sed", "view"]),
        P::Find => ParityRow::live(a, &["grep"]),
        P::Who => ParityRow::live(a, &["who", "activity"]),
        P::Follow => ParityRow::live(a, &["follow"]),
        P::Caret => ParityRow::live(a, &["cursor", "claim", "claim --renew", "claim --release"]),
        P::Type => ParityRow::live(a, &["insert"]),
        P::TypeOver => ParityRow::live(a, &["replace"]),
        P::Delete => ParityRow::live(a, &["delete", "sed -i"]),
        P::FindReplace => ParityRow::live(a, &["sed -i", "replace"]),
        P::Paste => ParityRow::live(a, &["patch", "apply", "append"]),
        P::Rewrite => ParityRow::live(a, &["write"]),
        P::Format => ParityRow::live(a, &["insert", "replace", "sed -i"]),
        P::Undo => ParityRow::live(a, &["undo", "redo", "undo --drop"]),
        P::Saved => ParityRow::live(a, &["status", "flush"]),
        P::Watch => ParityRow::live(a, &["watch", "tail -f"]),
        P::History => ParityRow::live(a, &["log", "diff --version", "show --version", "diff"]),
        P::Restore => ParityRow::live(a, &["restore", "version --name"]),
        P::Rename => ParityRow::live(a, &["mv"]),
        P::Blame => ParityRow::live(a, &["blame"]),
        P::Annotate => ParityRow::deferred(
            a,
            &[
                "comment", "reply", "resolve", "suggest", "accept", "reject", "comments",
            ],
            "later",
            "the annotation layer",
        ),
        P::Export => ParityRow::live(a, &["export", "export --version"]),
        P::WhyOff => ParityRow::live(a, &["status"]),
        P::UndoPartial => ParityRow::live(a, &["undo --partial"]),
        P::Mention => ParityRow::deferred(a, &["comment"], "later", "the annotation layer"),
        P::Purge => ParityRow::deferred(a, &["purge"], "the purge verb", "redaction is not built"),
        P::Approve => ParityRow::live(a, &["approve", "decline"]),
        P::Pending => ParityRow::live(a, &["log --pending"]),
        P::Revert => ParityRow::live(a, &["revert"]),
        P::SwitchEngine => ParityRow::live(
            a,
            &[
                "engine_info",
                "switch_to_native",
                "switch_to_standard",
                "confirm_switch",
                "revert_switch",
            ],
        ),
        // tier 0 only: a text doc merges; the text list has no rows for these
        P::Lease | P::ReleaseLease | P::BreakLease => ParityRow::not_applicable(
            a,
            &[],
            &["lease", "lease --renew", "lease --release", "lease --break"],
            "text docs merge; leases are tier 0's",
        ),
        // grid docs only: a text list has no rows for these
        P::RowInsert
        | P::RowMove
        | P::RowDelete
        | P::ColInsert
        | P::ColMove
        | P::ColDelete
        | P::ColRename
        | P::Sort
        | P::RestoreElement
        | P::DropDeleted => ParityRow::not_applicable(
            a,
            &[],
            &[
                "row insert",
                "row move",
                "row delete",
                "row restore",
                "col insert",
                "col move",
                "col delete",
                "col restore",
                "col rename",
                "sort",
                "rows drop-deleted",
            ],
            "a text doc has no rows or columns",
        ),
    }
}

/// The text actions' rows.
fn rows() -> Vec<ParityRow> {
    PersonAction::for_tier(Tier::Text).map(row).collect()
}

/// The host's keys for the parity worlds' native docs (a build with the native engine): per
/// doc, from its native id under a master of this test's (a host's key service).
#[cfg(feature = "native")]
struct HostKeys;

#[cfg(feature = "native")]
impl k2_mpc_base::session::NativeKeysFor for HostKeys {
    fn keys(
        &self,
        _: &k2_mpc_base::store::DocKey,
        id: &k2_mpc_base::NativeDocId,
    ) -> Option<k2_mpc_base::NativeKeys> {
        // two distinct values per doc, each from its id under a tag of this host's
        let at = |tag: u8| {
            let mut k = [tag; 32];
            for (i, b) in id.bytes().iter().enumerate() {
                k[i % 32] ^= b.rotate_left(i as u32 % 8);
            }
            k
        };
        Some(k2_mpc_base::NativeKeys::new(at(0x5a), at(0xc3)))
    }
}

#[test]
fn agent_parity_text_pack() {
    // a doc's engine switch to the native engine runs in both worlds under the host's keys
    #[cfg(feature = "native")]
    parity::set_native_keys(Arc::new(HostKeys));
    let t = Instant::now();
    let report = parity::check(pack(), &rows(), &Registry::kit(), &[])
        .unwrap_or_else(|f| panic!("{}", parity::render(&f)));
    let live = rows()
        .iter()
        .filter(|r| r.status == RowStatus::Live)
        .count();
    assert_eq!(
        live, 29,
        "rows live (Export live since the exports work; P45, a doc's engine)"
    );
    assert_eq!(report.not_applicable.len(), 0);
    assert_eq!(report.deferred.len(), 3);
    assert_eq!(
        report
            .matched
            .iter()
            .filter(|m| m.0 == PersonAction::Blame)
            .count(),
        3,
        "the blame row's cases"
    );
    assert!(report.matched.len() >= 45, "{} cases", report.matched.len());
    eprintln!(
        "agent parity: {} cases matched over {live} live rows in {:?}",
        report.matched.len(),
        t.elapsed()
    );
}

/// Every kit verb serves an action, and the list and the registry agree.
#[test]
fn registry_covers_actions() {
    let r = Registry::kit();
    for spec in r.verbs() {
        assert!(!spec.serves.is_empty(), "{}", spec.name);
    }
    for a in PersonAction::ALL {
        let row = row(*a);
        if row.status == RowStatus::Live {
            assert!(r.serving(*a).count() > 0, "{a}: no verb serves it");
        }
    }
}

fn list_failures(rows: &[ParityRow], registry: &Registry) -> Vec<Failure> {
    let f = parity::check_list(rows, registry, &[]);
    assert!(
        !f.is_empty(),
        "the negative control passed: the harness can't catch its failure"
    );
    f
}

/// Negative control: a verb removed from the registry is reported missing, from the list
/// and from the agent path.
#[test]
fn a_removed_verb_is_reported_missing() {
    let reg = Registry::kit().without("undo --partial");
    let f = list_failures(&rows(), &reg);
    assert_eq!(
        f,
        vec![Failure::MissingVerb {
            action: PersonAction::UndoPartial,
            verb: "undo --partial".into(),
            at: "parity list",
        }],
        "{}",
        parity::render(&f)
    );
    let case = parity::kit_cases(PersonAction::UndoPartial)[0];
    let f = parity::run_case(&pack(), &reg, &case);
    assert_eq!(
        f,
        vec![Failure::MissingVerb {
            action: PersonAction::UndoPartial,
            verb: "undo --partial".into(),
            at: "agent path",
        }],
        "{}",
        parity::render(&f)
    );
    // and the same case passes with the full registry
    let ok = parity::run_case(&pack(), &Registry::kit(), &case);
    assert!(ok.is_empty(), "{}", parity::render(&ok));
}

/// Negative control: an agent path that behaves differently is a mismatch, naming the
/// field.
#[test]
fn a_different_behaviour_is_a_mismatch() {
    fn person(p: &mut parity::Person<'_>) -> Result<Step, String> {
        let at = p.text()?.len();
        p.type_at(at, at, "x\n").map_err(|e| e.to_string())?;
        Ok(Step::done())
    }
    fn agent(a: &mut parity::Agent<'_>) -> Result<Step, String> {
        // appends something else
        a.verb(&["append"], b"y\n")?;
        Ok(Step::done())
    }
    let bad = Case::new(
        PersonAction::Paste,
        "append",
        "planted difference",
        person,
        agent,
    );
    let f = parity::run_case(&pack(), &Registry::kit(), &bad);
    assert_eq!(f.len(), 1, "{}", parity::render(&f));
    let Failure::Mismatch { case, diffs } = &f[0] else {
        panic!("{}", parity::render(&f));
    };
    assert!(case.contains("planted difference"));
    assert!(diffs.iter().any(|d| d.starts_with("text:")), "{diffs:?}");
}

/// Negative control: an unlisted action, an N/A verb that exists, and a listed verb with no
/// case each fail.
#[test]
fn the_list_is_checked_both_ways() {
    let mut r = rows();
    r.retain(|x| x.action != PersonAction::Find);
    r.iter_mut()
        .find(|x| x.action == PersonAction::Export)
        .unwrap()
        .absent = &["cat"];
    let f = list_failures(&r, &Registry::kit());
    let s = parity::render(&f);
    assert!(f.contains(&Failure::MissingRow(PersonAction::Find)), "{s}");
    assert!(
        f.iter().any(|x| matches!(x, Failure::UnexpectedVerb { action: PersonAction::Export, verb, .. } if verb == "cat")),
        "{s}"
    );
    assert!(
        f.iter().any(|x| matches!(x, Failure::VerbNotListed { action: PersonAction::Find, verb, .. } if verb == "grep")),
        "{s}"
    );

    // a pack verb listed with no case
    let mut r = rows();
    r.iter_mut()
        .find(|x| x.action == PersonAction::Follow)
        .unwrap()
        .verbs = &["follow", "who"];
    let f = list_failures(&r, &Registry::kit());
    assert!(
        f.iter().any(|x| matches!(x, Failure::VerbDoesNotServe { action: PersonAction::Follow, verb } if verb == "who")),
        "{}",
        parity::render(&f)
    );
}

/// Negative control: a deferred row whose verb now exists must be made live. Blame is
/// the row that flipped (v0.3.0): kept deferred now that `blame` is registered and has cases,
/// the list fails both ways.
#[test]
fn a_landed_deferred_verb_fails() {
    let mut r = rows();
    let i = r
        .iter()
        .position(|x| x.action == PersonAction::Blame)
        .unwrap();
    r[i] = ParityRow::deferred(
        PersonAction::Blame,
        &["blame"],
        "C7b",
        "blame lands with its UI",
    );
    let f = list_failures(&r, &Registry::kit());
    let s = parity::render(&f);
    assert!(
        f.iter().any(|x| matches!(x, Failure::UnexpectedVerb { action: PersonAction::Blame, verb, .. } if verb == "blame")),
        "{s}"
    );
    assert!(
        f.contains(&Failure::StaleDeferral(PersonAction::Blame)),
        "{s}"
    );
    assert!(
        f.iter().any(|x| matches!(x, Failure::VerbNotListed { action: PersonAction::Blame, verb } if verb == "blame")),
        "{s}"
    );
    // a still-deferred row that names a registered verb fails too
    let mut r = rows();
    r.iter_mut()
        .find(|x| x.action == PersonAction::Purge)
        .unwrap()
        .absent = &["log"];
    let f = list_failures(&r, &Registry::kit());
    assert!(
        f.iter().any(|x| matches!(x, Failure::UnexpectedVerb { action: PersonAction::Purge, verb, .. } if verb == "log")),
        "{}",
        parity::render(&f)
    );
    // and a row deferred while the kit has cases for it
    let mut r = rows();
    let i = r
        .iter()
        .position(|x| x.action == PersonAction::Find)
        .unwrap();
    r[i] = ParityRow::deferred(PersonAction::Find, &[], "later", "test");
    let f = list_failures(&r, &Registry::kit());
    assert!(
        f.contains(&Failure::StaleDeferral(PersonAction::Find)),
        "{}",
        parity::render(&f)
    );
    // without the verb in the registry, the deferred blame row is consistent again
    let mut r = rows();
    let i = r
        .iter()
        .position(|x| x.action == PersonAction::Blame)
        .unwrap();
    r[i] = ParityRow::deferred(PersonAction::Blame, &["blame"], "C7b", "test");
    let f = parity::check_list(&r, &Registry::kit().without("blame"), &[]);
    assert_eq!(
        f,
        vec![Failure::StaleDeferral(PersonAction::Blame)],
        "{}",
        parity::render(&f)
    );
}

#[test]
fn output_value_is_debug() {
    assert_eq!(Output::value(3), Output::Value("3".into()));
}

/// Tier-aware: a text list needs no rows for tier-0 actions (the leases), but may carry them;
/// a live lease row in a text list fails (the text registry has no lease verbs), and the
/// text harness refuses a tier-0 registry.
#[test]
fn a_text_list_needs_no_tier0_rows() {
    let f = parity::check_list(&rows(), &Registry::kit(), &[]);
    assert!(f.is_empty(), "{}", parity::render(&f));
    assert!(!rows().iter().any(|r| r.action == PersonAction::Lease));
    // every row, the N/A lease rows too, is still consistent
    let all: Vec<ParityRow> = PersonAction::ALL.iter().map(|a| row(*a)).collect();
    let f = parity::check_list(&all, &Registry::kit(), &[]);
    assert!(f.is_empty(), "{}", parity::render(&f));
    // a text action's row is still required
    let mut r = rows();
    r.retain(|x| x.action != PersonAction::Revert);
    assert_eq!(
        parity::check_list(&r, &Registry::kit(), &[]),
        vec![
            Failure::MissingRow(PersonAction::Revert),
            Failure::VerbNotListed {
                action: PersonAction::Revert,
                verb: "revert".into()
            }
        ]
    );
    // a text list claiming the lease live fails
    let mut r = rows();
    r.push(ParityRow::live(PersonAction::Lease, &["lease"]));
    let f = parity::check_list(&r, &Registry::kit(), &[]);
    assert!(
        f.contains(&Failure::MissingVerb {
            action: PersonAction::Lease,
            verb: "lease".into(),
            at: "parity list"
        }),
        "{}",
        parity::render(&f)
    );
    // the text harness refuses a tier-0 registry
    let f = parity::check_list(&rows(), &Registry::for_tier(Tier::Blob), &[]);
    assert!(
        matches!(&f[..], [Failure::Registry(m)] if m.contains("Blob")),
        "{}",
        parity::render(&f)
    );
    assert!(parity::check(pack(), &rows(), &Registry::for_tier(Tier::Blob), &[]).is_err());
}
