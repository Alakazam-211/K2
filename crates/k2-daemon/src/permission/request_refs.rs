//! A preset an agent asks for names only vault secrets its workspace has a
//! grant for.

use std::collections::HashMap;

use k2_core::db::schema::AgentPreset;
use k2_core::workspace::agent_resolve::preset_env;
use k2_vault::refs::VaultRef;
use serde_json::Value;

const PREFIX: &str = "k2v://";
/// How deep JSON inside a string is read (a preset's environment is one).
const MAX_NESTED: u8 = 8;

/// Why an allowed request can't run: a grant ended since it was asked.
pub(crate) const NO_LONGER: &str = "It names a vault secret this workspace may not use now: run your command again once it is shared.";

/// Every vault reference in `v`. A string that holds JSON is read as what
/// it says, however it is spelled; any other string by its text.
pub(crate) fn refs_in(v: &Value) -> Vec<String> {
    fn walk(v: &Value, nested: u8, out: &mut Vec<String>) {
        match v {
            Value::String(s) => {
                if nested < MAX_NESTED {
                    if let Ok(inner @ (Value::Object(_) | Value::Array(_) | Value::String(_))) = serde_json::from_str::<Value>(s) {
                        return walk(&inner, nested + 1, out);
                    }
                }
                for (at, _) in s.match_indices(PREFIX) {
                    let r: String = s[at..].chars().take_while(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | '\\' | ',' | '}' | ']' | ';' | '`')).collect();
                    if !out.contains(&r) {
                        out.push(r);
                    }
                }
            }
            Value::Array(a) => a.iter().for_each(|x| walk(x, nested, out)),
            Value::Object(m) => m.iter().for_each(|(k, x)| {
                walk(&Value::String(k.clone()), nested, out);
                walk(x, nested, out);
            }),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(v, 0, &mut out);
    out
}

/// Every vault reference named by a preset's command or environment.
/// The environment is read by the parser a start
/// reads it with ([`preset_env`]), and a reference is the whole value there.
pub(crate) fn preset_refs(command: &str, env: Option<&str>) -> Vec<String> {
    let mut out = refs_in(&Value::String(command.to_string()));
    let raw = env.unwrap_or("");
    match preset_env(raw) {
        Ok(set) => {
            for (k, v) in set {
                out.extend(refs_in(&Value::String(k)));
                if VaultRef::is_ref(&v) {
                    out.push(v.trim().to_string());
                } else {
                    out.extend(refs_in(&Value::String(v)));
                }
            }
        }
        // No start uses it. What it names still counts.
        Err(_) => out.extend(refs_in(&Value::String(raw.to_string()))),
    }
    let mut seen = std::collections::BTreeSet::new();
    out.retain(|r| seen.insert(r.clone()));
    out
}

/// Every reference in a preset write's body: its command and environment as
/// a start reads them, and any other text in it.
fn body_refs(body: &Value) -> Vec<String> {
    let text = |k: &str| body.get(k).and_then(Value::as_str);
    let mut out = preset_refs(text("command").unwrap_or(""), text("env"));
    let others: serde_json::Map<String, Value> = body.as_object().map(|m| m.iter().filter(|(k, v)| !(matches!(k.as_str(), "command" | "env") && v.is_string())).map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
    out.extend(refs_in(&if body.is_object() { Value::Object(others) } else { body.clone() }));
    out
}

/// A workspace id no workspace has: what it may use, every workspace may. A
/// preset starts agents in any of them.
pub(crate) const ANY_WORKSPACE: &str = "00000000-0000-0000-0000-000000000000";

/// Does this preset write hand out a vault secret not every workspace has a
/// grant for: one it names, or one the saved preset names, when the write
/// changes its command or environment? An Owner saves that one, so the card
/// asks an Owner; any other is an Admin's to save and to allow.
pub(crate) fn needs_owner(path: &str, body: Option<&Value>) -> bool {
    let Some(body) = body.filter(|_| path.starts_with("/cli/presets/")) else { return false };
    let text = |k: &str| body.get(k).and_then(Value::as_str);
    let mut named = body_refs(body);
    if let (Some(id), true) = (text("id"), path == "/cli/presets/update" && (text("command").is_some() || text("env").is_some())) {
        let saved = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            AgentPreset::get(&conn, id)
        };
        if let Ok(p) = saved {
            named.extend(preset_refs(text("command").unwrap_or(&p.command), text("env").or(p.env.as_deref())));
        }
    }
    named.iter().any(|r| !may_use(ANY_WORKSPACE, r))
}

/// May `workspace_id` use the secret `r` names? A reference that can't be
/// read, or a closed vault, counts as no.
pub(crate) fn may_use(workspace_id: &str, r: &str) -> bool {
    let Ok(vault) = crate::vault::get() else { return false };
    let Ok(sel) = crate::vault::selector_for_ref(r) else { return false };
    let who = k2_vault::Requester::Session { workspace_id: workspace_id.to_string(), session_id: None };
    vault.ref_would_resolve(&sel, &who).unwrap_or(false)
}

/// Why this request gets no card: a preset write naming a secret the asking
/// workspace may not use.
pub(crate) fn refusal(workspace_id: &str, path: &str, params: &HashMap<String, String>, body: Option<&Value>) -> Option<String> {
    if !path.starts_with("/cli/presets/") {
        return None;
    }
    let mut named: Vec<String> = body.map(body_refs).unwrap_or_default();
    for v in params.values() {
        named.extend(refs_in(&Value::String(v.clone())));
    }
    let closed = named.into_iter().find(|r| !may_use(workspace_id, r))?;
    Some(format!("This preset names {closed}, a vault secret this workspace has no grant for: ask for that secret first, or leave it out."))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// What is judged is what a start gets, however the text spells it.
    #[test]
    fn a_reference_is_read_as_a_start_reads_it() {
        for (raw, want) in [
            (r#"{"S":"k2v://server/ONE"}"#, "k2v://server/ONE"),
            (r#"{"S":"\u006b2v://server/ONE"}"#, "k2v://server/ONE"),
            (r#"{"S":"k2v:\/\/server\/ONE"}"#, "k2v://server/ONE"),
            (r#"{"S":"k2v://server/ONE\u005fTWO"}"#, "k2v://server/ONE_TWO"),
            (r#"{"S":" k2v://server/ONE@2 "}"#, "k2v://server/ONE@2"),
        ] {
            let used = preset_env(raw).expect("a preset's environment");
            assert_eq!(used["S"].trim(), want);
            assert_eq!(preset_refs("codex", Some(raw)), [want], "{raw}");
            assert_eq!(refs_in(&json!({ "label": "x", "env": raw })), [want], "{raw}");
            assert_eq!(refs_in(&json!({ "env": json!(raw).to_string() })), [want], "a string in a string: {raw}");
        }
        assert_eq!(preset_refs("run --key k2v://server/ONE", None), ["k2v://server/ONE"]);
        assert_eq!(preset_refs("codex", Some(r#"{"N":1,"S":"\u006b2v://server/ONE"}"#)), ["k2v://server/ONE"], "no start uses it");
        assert!(preset_refs("codex", Some(r#"{"URL":"https://example.test/a"}"#)).is_empty() && preset_refs("codex", Some("")).is_empty());
        // The bound: deeper than anything reads, and still an answer.
        let deep = (0..40).fold("k2v://server/ONE".to_string(), |s, _| if s.len() < 4096 { json!(s).to_string() } else { s });
        assert!(!refs_in(&json!(deep)).is_empty());
    }
}
