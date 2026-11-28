//! `[agent]`: the server's own agent, the one that runs a server's setup
//! and hires a person's Chief of Staff (Kessel in ours). Its default name
//! and the handle (and folder name) a new one gets: our brands spell
//! Kessel and kessel (brand/k2; k5 inherits them); a brand that isn't ours
//! names its own, or gets [`NEUTRAL_SERVER_AGENT`] and
//! [`NEUTRAL_SERVER_HANDLE`], and never ours. Only a new agent takes the
//! handle: one already made keeps its own (the seat names its workspace
//! by id). scripts/brand/lint.py checks the same.

use super::*;

/// The keys `[agent]` may hold.
pub const TABLE_KEYS: &[&str] = &["server_name", "server_handle"];

/// What a brand that isn't ours calls the server's own agent when its file
/// leaves `agent.server_name` out: a plain description, never our agent's
/// name (Kessel).
pub const NEUTRAL_SERVER_AGENT: &str = "Server Assistant";

/// Its handle when the file leaves `agent.server_handle` out: never ours
/// (kessel).
pub const NEUTRAL_SERVER_HANDLE: &str = "assistant";

/// `[agent]`, resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    /// `agent.server_name`: the agent's default name.
    pub server_name: String,
    /// `agent.server_handle`: a new one's handle and folder name, its
    /// address in messages.
    pub server_handle: String,
}

/// The brand file's `[agent]`, each key the default brand's (`base`) when
/// the file leaves it out.
pub(super) fn get_agent(doc: &toml::Table, base: Option<&Agent>) -> Result<Agent, String> {
    Ok(Agent {
        server_name: inherit(
            get_str(doc, "agent", "server_name", check_name)?,
            base.map(|a| &a.server_name),
            "agent.server_name",
        )?,
        server_handle: inherit(
            get_str(doc, "agent", "server_handle", check_prefix)?,
            base.map(|a| &a.server_handle),
            "agent.server_handle",
        )?,
    })
}

/// A brand that isn't ours and leaves a key out gets the neutral value,
/// never ours (which it would otherwise take from the default brand).
pub(super) fn neutral_for_partner(doc: &toml::Table, ours: bool, has_base: bool, agent: &mut Agent) {
    if ours || !has_base {
        return;
    }
    if !is_set(doc, "agent.server_name") {
        agent.server_name = NEUTRAL_SERVER_AGENT.to_string();
    }
    if !is_set(doc, "agent.server_handle") {
        agent.server_handle = NEUTRAL_SERVER_HANDLE.to_string();
    }
}

/// A brand that isn't ours names neither the default brand's agent nor its
/// handle.
pub(super) fn check_not_ours(mine: &Agent, theirs: &Agent) -> Result<(), String> {
    for (field, m, t) in [
        ("agent.server_name", &mine.server_name, &theirs.server_name),
        ("agent.server_handle", &mine.server_handle, &theirs.server_handle),
    ] {
        if m == t {
            return Err(format!(
                "{field} is the default brand's own value {m:?}: a brand that isn't ours sets its own"
            ));
        }
    }
    Ok(())
}

/// The `agent` module of the rendered brand: the name, the handle and the
/// handle a new one gets while another workspace holds that one.
pub(super) fn render(a: &Agent) -> String {
    format!(
        "
/// `[agent]`: the server's own agent.
pub mod agent {{
    /// Its default name (Kessel in ours).
    pub const SERVER_NAME: &str = {name:?};
    /// A new one's handle and folder name (kessel in ours).
    pub const SERVER_HANDLE: &str = {handle:?};
    /// The handle it gets while another workspace holds that one.
    pub const SERVER_FALLBACK_HANDLE: &str = {fallback:?};
}}
",
        name = a.server_name,
        handle = a.server_handle,
        fallback = format!("{}5", a.server_handle),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> toml::Table {
        toml::from_str(text).expect("TOML")
    }

    fn ours() -> Agent {
        Agent { server_name: "Kessel".into(), server_handle: "kessel".into() }
    }

    #[test]
    fn a_partner_that_leaves_the_agent_out_gets_the_neutral_one_never_ours() {
        let empty = doc("");
        let mut a = get_agent(&empty, Some(&ours())).expect("inherits");
        assert_eq!(a, ours(), "read alone, a left-out key is the default brand's");
        neutral_for_partner(&empty, false, true, &mut a);
        assert_eq!((a.server_name.as_str(), a.server_handle.as_str()), (NEUTRAL_SERVER_AGENT, NEUTRAL_SERVER_HANDLE));
        let mut kept = ours();
        neutral_for_partner(&empty, true, true, &mut kept);
        assert_eq!(kept, ours(), "our brands keep Kessel");
        let named = doc("[agent]\nserver_name = \"Hub Helper\"\n");
        let mut b = get_agent(&named, Some(&ours())).expect("reads");
        neutral_for_partner(&named, false, true, &mut b);
        assert_eq!((b.server_name.as_str(), b.server_handle.as_str()), ("Hub Helper", NEUTRAL_SERVER_HANDLE));
    }

    #[test]
    fn ours_is_refused_for_a_partner_and_a_bad_handle_is_refused() {
        let e = check_not_ours(&Agent { server_name: "Hub".into(), server_handle: "kessel".into() }, &ours()).unwrap_err();
        assert!(e.starts_with("agent.server_handle is the default brand's own value \"kessel\""), "{e}");
        let e = check_not_ours(&ours(), &ours()).unwrap_err();
        assert!(e.starts_with("agent.server_name is the default brand's own value \"Kessel\""), "{e}");
        assert!(check_not_ours(&Agent { server_name: "Hub".into(), server_handle: "hub".into() }, &ours()).is_ok());
        let bad = doc("[agent]\nserver_handle = \"Hub Helper\"\n");
        assert!(get_agent(&bad, Some(&ours())).unwrap_err().contains("agent.server_handle"));
        assert!(get_agent(&doc(""), None).unwrap_err().contains("agent.server_name is missing"));
    }

    #[test]
    fn the_rendered_module_names_the_agent_its_handle_and_the_fallback() {
        let out = render(&Agent { server_name: "Hub Helper".into(), server_handle: "hubhelper".into() });
        for line in [
            "pub mod agent {\n",
            "    pub const SERVER_NAME: &str = \"Hub Helper\";\n",
            "    pub const SERVER_HANDLE: &str = \"hubhelper\";\n",
            "    pub const SERVER_FALLBACK_HANDLE: &str = \"hubhelper5\";\n",
        ] {
            assert!(out.contains(line), "{line:?} in:\n{out}");
        }
    }
}
