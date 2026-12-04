//! The hire's placement steps (0.47.1, prd-hire-placement-v1): the
//! shell's `_AGENT_HIRE_PLACE_PY` (`cli/src/agent.sh`), which its block
//! execs on one of its own lines, so the block's line numbers (the ones
//! its tracebacks name) stay as they were. None of it raises on what the
//! daemon answers.
//!
//! - `--home-group`: one of the person's Home groups (an agent's passport:
//!   the server owner's, while its hire switch is on), checked at plan
//!   time (`GET /cli/agents/home-groups`) and placed after the hire's focus
//!   group (`POST /cli/agents/home-groups/add`).
//! - A dry run tells the hirer what to ask its person first: a focus group
//!   (unless the daemon says focus groups are off) and a Home group, each
//!   only when its flag wasn't given.

use super::super::{obj, py_strip, s};
use super::emit::step_failed_on;
use super::plan::core_error;
use super::{act, Hire, R};
use crate::exit::Exit;
use crate::out::json::Value;
use crate::out::py;
use crate::out::pylib::ops;

/// Any line: nothing here raises, so no traceback names it.
const LINE: u32 = 0;

/// `hire_place_resolve()`: `(wanted_home, focus_groups_on)`.
pub fn resolve(h: &mut Hire) -> R<()> {
    let sel = py_strip(&h.a.home_group).to_string();
    if sel.is_empty() {
        return Ok(());
    }
    let hg = h.get("/cli/agents/home-groups", vec![])?;
    if !matches!(hg, Value::Object(_)) {
        return Err(h.fail(
            s("daemon_error"),
            s("cannot list Home groups: unexpected response"),
            Exit::Error,
        ));
    }
    let groups = act::get(&hg, "groups").cloned();
    if act::get(&hg, "error").is_some_and(py::truthy) || !matches!(groups, Some(Value::Array(_))) {
        h.note_permission(&hg);
        let (code, hint) = core_error(&hg, LINE)?;
        let exit = if ops::py_eq(&code, &s("home_group_needs_person")) {
            Exit::Refused
        } else {
            Exit::Error
        };
        return Err(h.fail(
            code,
            s(&format!("cannot list Home groups: {}", py::str_of(&hint))),
            exit,
        ));
    }
    if let Some(Value::Bool(on)) = act::get(&hg, "focusGroupsOn") {
        h.focus_groups_on = Some(*on);
    }
    let Some(Value::Array(list)) = groups else {
        return Ok(());
    };
    let homes: Vec<Value> = list
        .into_iter()
        .filter(|g| matches!(g, Value::Object(_)))
        .collect();
    let nm = |g: &Value| py::str_of(&super::or(act::get(g, "name"), s("")));
    if homes.is_empty() {
        return Err(h.fail(
            s("no_home_groups"),
            s("there are no Home groups yet: your person makes one on Home, then hire with --home-group"),
            Exit::NotFound,
        ));
    }
    let low = sel.to_lowercase();
    let mut hits: Vec<&Value> = homes
        .iter()
        .filter(|g| {
            act::get(g, "id").is_some_and(|v| ops::py_eq(v, &s(&sel)))
                || nm(*g).to_lowercase() == low
        })
        .collect();
    if hits.is_empty() {
        hits = homes
            .iter()
            .filter(|g| nm(*g).to_lowercase().starts_with(&low))
            .collect();
    }
    let named = |g: &Value| {
        let n = nm(g);
        if n.is_empty() {
            "?".to_string()
        } else {
            n
        }
    };
    if hits.is_empty() {
        let all: Vec<String> = homes.iter().map(named).collect();
        return Err(h.fail(
            s("not_found"),
            s(&format!(
                "no Home group matches {}: there are {} (ask your person which)",
                py::repr(&s(&sel)),
                all.join(", ")
            )),
            Exit::NotFound,
        ));
    }
    if hits.len() > 1 {
        let mut names: Vec<String> = hits.iter().map(|g| named(*g)).collect();
        names.sort();
        return Err(h.fail(
            s("ambiguous"),
            s(&format!(
                "{} matches more than one Home group: {} (pass the name in full)",
                py::repr(&s(&sel)),
                names.join(", ")
            )),
            Exit::NotFound,
        ));
    }
    let id = py::str_of(&super::or(act::get(hits[0], "id"), s("")));
    let name = {
        let n = nm(hits[0]);
        if n.is_empty() {
            sel.clone()
        } else {
            n
        }
    };
    h.wanted_home = Some((id, name));
    Ok(())
}

/// `hire_place_plan(actions)`: the step, after the focus group's.
pub fn plan(h: &Hire, actions: &mut Vec<Value>) {
    if let Some((id, name)) = &h.wanted_home {
        actions.push(obj(vec![
            ("step", s("place-home-group")),
            ("group", s(name)),
            ("homeGroupId", s(id)),
            ("status", s("pending")),
        ]));
    }
}

/// `hire_place_seen(resp)`: the hire core's dry run says whether focus
/// groups are on (when the Home groups didn't already).
pub fn seen(h: &mut Hire, resp: &Value) {
    if h.focus_groups_on.is_none() {
        if let (Value::Object(_), Some(Value::Bool(on))) = (resp, act::get(resp, "focusGroupsOn")) {
            h.focus_groups_on = Some(*on);
        }
    }
}

/// `hire_place_asks()`.
pub fn asks(h: &Hire) -> Vec<&'static str> {
    let mut out = Vec::new();
    if !h.a.dry_run {
        return out;
    }
    if py_strip(&h.a.focus_group).is_empty() && h.focus_groups_on != Some(false) {
        out.push("focus-group");
    }
    if py_strip(&h.a.home_group).is_empty() {
        out.push("home-group");
    }
    out
}

/// `hire_place_ask(out)`: the dry run's `ask` in the JSON.
pub fn ask_json(h: &Hire, out: &mut Value) {
    let which = asks(h);
    if !which.is_empty() {
        act::set(out, "ask", Value::Array(which.into_iter().map(s).collect()));
    }
}

/// `hire_place_ask_line()`: the dry run's line under its first.
pub fn ask_line(h: &Hire) -> Option<String> {
    let which = asks(h);
    if which.is_empty() {
        return None;
    }
    let word = |w: &str| match w {
        "focus-group" if h.focus_groups_on.is_none() => {
            "which focus group (if focus groups are on)"
        }
        "focus-group" => "which focus group",
        _ => "which Home group",
    };
    Some(format!(
        "  ask your person: {}? Then {}.\n",
        which
            .iter()
            .map(|w| word(*w))
            .collect::<Vec<_>>()
            .join(" and "),
        which
            .iter()
            .map(|w| format!("--{w} <group>"))
            .collect::<Vec<_>>()
            .join(" ")
    ))
}

/// `hire_place_apply()`: after the focus group, before the connections.
pub fn apply(h: &mut Hire) -> R<()> {
    let Some(i) = h
        .one("place-home-group")
        .filter(|&i| act::pending(&h.actions[i]))
    else {
        return Ok(());
    };
    let group = act::get(&h.actions[i], "homeGroupId")
        .cloned()
        .unwrap_or(Value::Null);
    let mut resp = h.post_json(
        "/cli/agents/home-groups/add",
        &obj(vec![("workspace", s(&h.path)), ("group", group)]),
    )?;
    if !matches!(resp, Value::Object(_)) {
        resp = obj(vec![("error", s("unexpected response"))]);
    }
    if act::get(&resp, "error").is_some_and(py::truthy)
        || !act::get(&resp, "ok").is_some_and(py::truthy)
    {
        h.note_permission(&resp);
        let (code, hint) = core_error(&resp, LINE)?;
        let exit = if ops::py_eq(&code, &s("home_group_needs_person")) {
            Some(3)
        } else if ops::py_eq(&code, &s("not_found")) || ops::py_eq(&code, &s("no_home_groups")) {
            Some(4)
        } else {
            None
        };
        step_failed_on(
            &mut h.actions[i],
            code,
            s(&format!("home-group failed: {}", py::str_of(&hint))),
            exit,
        );
    } else if matches!(act::get(&resp, "changed"), Some(Value::Bool(false))) {
        act::set(&mut h.actions[i], "status", s("skipped"));
        act::set(&mut h.actions[i], "reason", s("already there"));
    } else {
        act::set(&mut h.actions[i], "status", s("done"));
        h.changed = true;
    }
    Ok(())
}
