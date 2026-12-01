//! The `cards=3` view (prd-permission-card-tiers-v1 §9.2, §10.2; S6, S7).
//!
//! `cards=3` is an opt-in superset of `cards=2`, served whatever the tier
//! switch says (clients key on the `/boot-status` feature `cards-v3`
//! alone). Every card doc additionally carries, at the top level:
//!
//! - `cardTier`: `general` | `admin`;
//! - `cardKind`: `choose` | `secret` | `accept` | `permission` | `k2_card` |
//!   `signature`, or a sample's kind;
//! - `shownSha256`: the hash of what the card shows (`card_audit`); clients
//!   only ECHO it with the answer, never compute it;
//! - `cardFor`: who the card is for (`{kind, id, name}`), or null (anyone
//!   who may answer on this Thread or room);
//! - `canAnswer`: this viewer may answer it now (re-checked at the tap),
//!   and when false `canAnswerWhy`: `not_for_you` | `admin_only` |
//!   `closed` | `answered`.
//!
//! A permission card's `choice.action.view` also gains `tier: "admin"`.
//!
//! **The stub.** An admin card shown to an App user, or to a person below
//! Admin, under `cards=3` is replaced by a stub with the same `id` (and the
//! item's `seq`) that names nothing: no agent text, setting, server or agent
//! name. Without `cards=3` every door is exactly as before (guests: dropped).

use k2_core::overlay::doc::OverlayDoc;
use k2_core::permission::card::Viewer;
use serde_json::{json, Value};

/// The opt-in level.
pub(crate) const CARDS_V3: u8 = 3;

/// The stub's words.
pub(crate) const STUB_WAITING: &str = "Waiting on an administrator.";
pub(crate) const STUB_DONE: &str = "An administrator answered this.";

/// The `kind` of a stub doc.
pub(crate) const STUB_KIND: &str = "card_stub";

/// Who is looking: a person (owner token or a login) or an App user.
#[derive(Clone, Copy)]
pub(crate) enum Looker<'a> {
    Person(&'a Viewer),
    Guest { pass: &'a k2_core::skin::SkinPass, room: &'a str },
}

/// `(tier, kind)` of a card doc; None for anything that isn't a card.
pub(crate) fn tier_kind(doc: &OverlayDoc) -> Option<(&'static str, String)> {
    if doc.kind == k2_core::overlay::approval::KIND {
        // Signatures stay admin-gated in this build.
        return Some(("admin", "signature".into()));
    }
    if let Some(c) = &doc.choice {
        return Some(match &c.action {
            Some(a) if a.id == k2_core::permission::CARD_ACTION_PERMISSION || a.id == k2_core::permission::CARD_ACTION_BATCH => {
                ("admin", "permission".into())
            }
            // The email approval card (§2.5): a general kind K2 presents.
            Some(a) if a.id == crate::mail::send_card::ACTION => ("general", crate::mail::send_card::KIND.into()),
            Some(_) => ("admin", "k2_card".into()),
            None => ("general", crate::card_sample::kind_of(c).unwrap_or_else(|| "choose".into())),
        });
    }
    if doc.secret.is_some() {
        return Some(("general", "secret".into()));
    }
    if doc.handoff.is_some() {
        return Some(("general", "accept".into()));
    }
    None
}

/// The card's own state on the clock `now`: `None` while pending, or why
/// it can't be answered.
fn closed_why_at(doc: &OverlayDoc, now: i64) -> Option<&'static str> {
    let status = doc
        .choice
        .as_ref()
        .map(|c| c.status.as_str())
        .or(doc.secret.as_ref().map(|s| s.status.as_str()))
        .or(doc.handoff.as_ref().map(|h| h.status.as_str()))
        .or(doc.approval.as_ref().map(|a| a.status.as_str()))
        .unwrap_or("pending");
    match status {
        "pending" | "waiting" if !doc.is_due(now) => None,
        "answered" | "set" | "landed" | "approved" | "declined" | "signed" => Some("answered"),
        _ => Some("closed"),
    }
}

fn is_admin(viewer: &Viewer) -> bool {
    match viewer {
        Viewer::OwnerToken => true,
        Viewer::Login { role, .. } => role == "owner" || role == "admin",
        _ => false,
    }
}

/// `(canAnswer, canAnswerWhy)` for this looker.
pub(crate) fn can_answer(doc: &OverlayDoc, tier: &str, kind: &str, looker: Looker<'_>) -> (bool, Option<&'static str>) {
    can_answer_at(doc, tier, kind, looker, k2_core::overlay::now_secs())
}

/// [`can_answer`] on a given clock.
pub(crate) fn can_answer_at(doc: &OverlayDoc, tier: &str, kind: &str, looker: Looker<'_>, now: i64) -> (bool, Option<&'static str>) {
    if let Some(why) = closed_why_at(doc, now) {
        return (false, Some(why));
    }
    // `--for`: one person (or a room's App users) answers it.
    if let Some(cf) = card_for_of(doc) {
        if !crate::card_for::matches(cf, looker) {
            return (false, Some("not_for_you"));
        }
    }
    // The email card: the Approvals route's floor (an owner or admin).
    if kind == crate::mail::send_card::KIND {
        return match looker {
            Looker::Person(v) if is_admin(v) => (true, None),
            _ => (false, Some("admin_only")),
        };
    }
    match (tier, looker) {
        ("admin", Looker::Person(v)) if is_admin(v) => (true, None),
        ("admin", _) => (false, Some("admin_only")),
        // The secret handoff accept is never an App user's (people only).
        (_, Looker::Guest { .. }) if kind == "accept" => (false, Some("not_for_you")),
        (_, Looker::Guest { pass, room }) => {
            if pass.has_cap_in_room(room, k2_core::skin::CAP_THREAD_POST) {
                (true, None)
            } else {
                (false, Some("not_for_you"))
            }
        }
        // Signatures are answered only by the asked login on its device;
        // the general kinds by anyone today's rules allow on the Thread.
        (_, Looker::Person(_)) => (true, None),
    }
}

/// Should this looker get the stub instead of the card? An admin card
/// for an App user, or for a person below Admin; the email card likewise
/// (its draft is the Approvals page's: an App user never sees it).
pub(crate) fn stubbed(doc: &OverlayDoc, looker: Looker<'_>) -> bool {
    match (tier_kind(doc), looker) {
        (Some(("admin", _)), Looker::Guest { .. }) => true,
        (Some(("admin", _)), Looker::Person(v)) => !is_admin(v),
        (Some((_, k)), Looker::Guest { .. }) if k == crate::mail::send_card::KIND => true,
        (Some((_, k)), Looker::Person(v)) if k == crate::mail::send_card::KIND => !is_admin(v),
        _ => false,
    }
}

/// Who a card is for (a choice's or a secret's `for`), if anyone.
pub(crate) fn card_for_of(doc: &OverlayDoc) -> Option<&k2_core::overlay::doc::CardFor> {
    doc.choice.as_ref().and_then(|c| c.card_for.as_ref()).or_else(|| doc.secret.as_ref().and_then(|s| s.card_for.as_ref()))
}

/// The stub doc: the same `id`, nothing that names anything.
pub(crate) fn stub(doc: &OverlayDoc) -> Value {
    stub_at(doc, k2_core::overlay::now_secs())
}

/// [`stub`] on a given clock.
pub(crate) fn stub_at(doc: &OverlayDoc, now: i64) -> Value {
    let done = closed_why_at(doc, now).is_some();
    json!({
        "id": doc.id,
        "kind": STUB_KIND,
        "cardTier": "admin",
        "state": if done { "done" } else { "waiting" },
        "text": if done { STUB_DONE } else { STUB_WAITING },
        "canAnswer": false,
        "canAnswerWhy": "admin_only",
        "required": "admin",
        "createdAt": doc.created_at,
    })
}

/// Add the `cards=3` fields to a serialized card doc (the stored doc
/// `doc` is the source of truth; `out` is its JSON, possibly already
/// projected for `cards=2`). Not a card: untouched.
pub(crate) fn decorate(out: &mut Value, doc: &OverlayDoc, looker: Looker<'_>) {
    decorate_at(out, doc, looker, k2_core::overlay::now_secs());
}

/// [`decorate`] on a given clock.
pub(crate) fn decorate_at(out: &mut Value, doc: &OverlayDoc, looker: Looker<'_>, now: i64) {
    let Some((tier, kind)) = tier_kind(doc) else { return };
    let (can, why) = can_answer_at(doc, tier, &kind, looker, now);
    let Some(o) = out.as_object_mut() else { return };
    o.insert("cardTier".into(), json!(tier));
    o.insert("cardKind".into(), json!(kind));
    o.insert("shownSha256".into(), json!(crate::card_audit::shown_of_doc(doc)));
    o.insert("cardFor".into(), json!(card_for_of(doc)));
    o.insert("canAnswer".into(), json!(can));
    if let Some(w) = why {
        o.insert("canAnswerWhy".into(), json!(w));
    }
    if kind == "permission" {
        if let Some(view) = o.get_mut("choice").and_then(|c| c.get_mut("action")).and_then(|a| a.get_mut("view")).and_then(Value::as_object_mut) {
            view.insert("tier".into(), json!("admin"));
        }
    }
}

/// The doc JSON a `cards=3` looker gets: the stub, or the decorated doc.
pub(crate) fn view(doc_json: Value, doc: &OverlayDoc, looker: Looker<'_>) -> Value {
    if stubbed(doc, looker) {
        return stub(doc);
    }
    let mut out = doc_json;
    decorate(&mut out, doc, looker);
    out
}

/// A page of serialized Thread items (`[{…, "doc": {…}}]`) for a `cards=3`
/// looker, given the stored items they came from (matched by `id`).
pub(crate) fn apply_items(items_json: &mut Value, items: &[&k2_core::overlay::OverlayItem], looker: Looker<'_>) {
    let Some(arr) = items_json.as_array_mut() else { return };
    for it in arr.iter_mut() {
        let Some(id) = it.get("id").and_then(Value::as_str).map(str::to_string) else { continue };
        let Some(stored) = items.iter().find(|i| i.id == id) else { continue };
        if let Some(d) = it.get_mut("doc") {
            let taken = std::mem::take(d);
            *d = view(taken, &stored.doc, looker);
        }
    }
}

#[cfg(test)]
#[path = "card_view_tests.rs"]
mod tests;
