//! What the person sees, worked out from the bytes alone (PRD §5).
//!
//! The phone's native approval screen must produce exactly these lines for
//! every valid fixture (`fixtures/sa1/payloads/valid/*.txt`). The device adds
//! its own line about which device and check will sign; that line is not
//! part of the shared text.

use crate::payload::{BodyValue, Payload};
use crate::time::display_utc;

/// The line every kind without built-in wording starts with.
pub const UNKNOWN_KIND_LINE: &str = "K2 has no built-in wording for this kind. Every field is shown below.";

/// The screen text, one line per entry. Lines are joined with "\n".
pub fn lines(p: &Payload) -> Vec<String> {
    let mut out = Vec::new();
    match p.kind.as_str() {
        "k2.release" => release(p, &mut out),
        crate::payload::AGENT_ACCESS_KIND => out.push(agent_access_line(p)),
        _ => generic(p, &mut out),
    }
    out.push(String::new());
    out.push(format!("Who will act: {}", p.rp));
    out.push(format!("Asked: {}", p.approver));
    out.push(format!("Answer by: {}", display_utc(&p.answer_by)));
    out
}

/// The screen text as one string ending in a newline.
pub fn text(p: &Payload) -> String {
    let mut s = lines(p).join("\n");
    s.push('\n');
    s
}

/// The reason the phone gives its Face ID (or biometric) prompt, from the
/// bytes alone, for the kinds that have one. Not part of the screen text.
pub fn prompt_reason(p: &Payload) -> Option<String> {
    match p.kind.as_str() {
        crate::payload::AGENT_ACCESS_KIND => Some(format!("Turn ON a permission for {}", body_str(p, "agent"))),
        _ => None,
    }
}

fn body_str(p: &Payload, f: &str) -> String {
    match p.body_field(f) {
        Some(BodyValue::Str(s)) => s.clone(),
        _ => String::new(),
    }
}

/// k2.agent.access: one line, every word from the signed body (shape is
/// checked by payload::check_known first).
fn agent_access_line(p: &Payload) -> String {
    format!(
        "Turn ON {} for {} in {} on {}",
        body_str(p, "label"),
        body_str(p, "agent"),
        body_str(p, "workspace"),
        body_str(p, "server_name")
    )
}

fn release(p: &Payload, out: &mut Vec<String>) {
    // Shape is checked by payload::check_known before anything is shown.
    let s = |f: &str| match p.body_field(f) {
        Some(BodyValue::Str(s)) => s.clone(),
        _ => String::new(),
    };
    let yes = |f: &str| matches!(p.body_field(f), Some(BodyValue::Bool(true)));
    let assets = match p.body_field("assets") {
        Some(BodyValue::List(l)) => l.join(", "),
        _ => String::new(),
    };
    if yes("replacement") {
        let old = s("replaces_base");
        if old.is_empty() {
            out.push(format!("RE-APPROVE for new code: an earlier approval of {} was never used.", s("version")));
        } else {
            out.push(format!("RE-APPROVE for new code: the earlier approval for base commit {old} was never used."));
        }
    }
    let re = if yes("reapproval") { "RE-APPROVE: " } else { "" };
    out.push(format!("{re}Approve K2 release {} at base commit {}.", s("version"), s("base_commit")));
    out.push(format!("Sign: {assets}."));
    out.push(if yes("windows") { "Windows setup: yes, with no independent check.".to_string() } else { "Windows setup: no.".to_string() });
    // v2: Windows code signing (the ac slot), in the publisher's name.
    if p.kind_v == 2 {
        let n = |f: &str| match p.body_field(f) {
            Some(BodyValue::Int(n)) => *n,
            _ => 0,
        };
        let each = match n("ac_max_per_role") {
            1 => "once".to_string(),
            2 => "twice".to_string(),
            k => format!("{k} times"),
        };
        out.push(format!(
            "Windows programs: up to {}, signed as {}, each at most {each} ({} have no independent check).",
            n("ac_files"),
            s("ac_subject"),
            s("ac_unchecked")
        ));
    }
    out.push(format!("Signing stays open until {}.", display_utc(&s("session_until"))));
}

fn generic(p: &Payload, out: &mut Vec<String>) {
    out.push(UNKNOWN_KIND_LINE.to_string());
    out.push(format!("Kind: {} (version {})", p.kind, p.kind_v));
    let mut fields: Vec<&(String, BodyValue)> = p.body.iter().collect();
    // Sorted by name (byte order): readers that lose the written order agree.
    fields.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    for (k, v) in fields {
        match v {
            BodyValue::Str(s) => out.push(format!("{k}: {s}")),
            BodyValue::Int(n) => out.push(format!("{k}: {n}")),
            BodyValue::Bool(b) => out.push(format!("{k}: {b}")),
            BodyValue::List(l) if l.is_empty() => out.push(format!("{k}: (none)")),
            BodyValue::List(l) => {
                out.push(format!("{k}:"));
                for it in l {
                    out.push(format!("  - {it}"));
                }
            }
        }
    }
}
