//! Whether the K5 Admin Agent's server switch reads on, as the shell CLI
//! asks before the study list, the usage and the list as JSON
//! (`_admin_agent_study_on` and `_admin_agents_listed`,
//! `cli/src/admin-agent.sh`): while it does, they name the `admin-agent`
//! topic ([`TOPIC`]), after the cards-only and the bridge's topics.
//!
//! The shell's rule, for a page:
//!
//! - No passport (`SCOPED_TOKEN`): off, and nothing is asked.
//! - A passport and `HOOK_SOCK` a socket (`[ -S ]`): one `GET
//!   /boot-status` on the cell socket, with no credential (its curl config
//!   is empty there).
//! - Else, a port: the same GET over TCP, `$TOKEN` as Bearer (the
//!   passport, unless an open verb in a session took the owner token
//!   from disk: then the page goes to the shell).
//! - Else off, nothing asked.
//!
//! One try, connect 1 s, at most 1 s, after the permission cards probe
//! ([`crate::cards`]), which picks its channel the same way: [`ask`] is
//! [`cards::ask`], with its rules for when the page goes to the shell
//! instead, decided before anything is sent. On only when the body (of
//! any status: the shell's curl has no `-f` and reads no status) is what
//! the shell's Python reads as a JSON object whose `"features"` is a list
//! holding the string `"admin-agents-v1"` ([`FEATURE`]); anything else is
//! off and prints nothing: no answer in time, a close, a reset, an empty
//! or non-JSON body. The shell asks it once a command.
//!
//! With no `python3` the shell's probe can't read any answer, so it is
//! always off there; the binary's own probe reads the answer itself, as
//! the cards probe does ([`crate::python::NATIVE_WITHOUT_PYTHON3`]).

use crate::cards::{self, Ask, Decode, Reader};
use crate::offline::{Env, Prelude};
use crate::out::json::Value;
use crate::transport::Auth;
use std::path::Path;

/// With a passport, the study list, the usage and the list as JSON ask
/// the daemon whether the switch reads on, after the cards. True: the
/// binary asks the same way and prints the page for both answers. False:
/// the shell answers them.
pub const STUDY_NATIVE: bool = true;

/// The word in `/boot-status`'s `features` that says the switch reads on.
pub const FEATURE: &str = "admin-agents-v1";

/// The topic's id (`_study_topic_ids_all`). Its page is the shell's
/// (`cli/text/study/_admin-agent.txt`, a file the binary doesn't serve as
/// a topic), so `study admin-agent` goes to the shell.
pub const TOPIC: &str = "admin-agent";

/// Its title (`_study_title`).
pub const TITLE: &str = "An agent that manages your other agents' permissions";

/// Its line in the list: after the whole list, the usage lines at its end
/// included (`_study_catalog_all`'s last `echo`).
pub const CATALOG_LINE: &str =
    "  admin-agent         An agent that manages your other agents' permissions";

/// Its line in the usage, after the cards' and the bridge's
/// (`_study_usage_all`).
pub const USAGE_LINE: &str = "  admin-agent";

/// What the shell's probe will do in `env`, or `None`: the page goes to
/// the shell. Decide it before the cards probe is sent (a re-minted
/// passport that answer may write is not the one the shell holds).
pub fn ask(env: &Env, p: &Prelude, would_refuse: impl FnOnce() -> bool) -> Option<Ask> {
    let settings = cards::shell_settings(env, Path::new("/"))?;
    let Auth::Passport { sock, .. } = &settings.auth else {
        return Some(Ask::Off);
    };
    // The Codex tab gate holds the cards' answer, not this one: the
    // shell's.
    if crate::codex_gate::held() {
        return None;
    }
    let socket = sock
        .as_deref()
        .is_some_and(crate::transport::client::is_socket);
    // Over TCP the shell sends `$TOKEN`, which an open verb in a session
    // (`_cli_apply_auth_for_verb`) sets to the owner token it read from
    // disk: never sent from here.
    if !socket && settings.session && !settings.no_owner_fallback && owner_on_disk(&settings.home) {
        return None;
    }
    cards::ask(env, p, would_refuse)
}

/// Either owner token file is in the K2 home (the shell reads the first
/// readable one).
fn owner_on_disk(home: &Path) -> bool {
    ["heartbeat.token", "daemon.token"]
        .iter()
        .any(|f| home.join(f).exists())
}

/// Sends the request, if there is one, and reads the answer.
pub fn listed(ask: Ask) -> bool {
    listed_feature(ask, FEATURE)
}

/// [`listed`] for another feature of the same answer (`_card_tiers_listed`
/// sends the same request and reads it the same way).
pub fn listed_feature(ask: Ask, feature: &str) -> bool {
    match ask {
        Ask::Off => false,
        Ask::Request { mut client, reader } => match client.admin_agents_boot() {
            Ok(r) => match reader {
                Reader::Python(decode) => lists_feature(&r.body, decode, feature),
                Reader::ShellWithout => false,
                Reader::Own => lists_feature(&r.body, Decode::Lossy, feature),
            },
            Err(_) => false,
        },
    }
}

/// The shell's Python on the body: a `dict` whose `"features"` is a
/// `list` with [`FEATURE`] in it.
pub fn lists(body: &[u8], decode: Decode) -> bool {
    lists_feature(body, decode, FEATURE)
}

/// [`lists`] for `feature`.
pub fn lists_feature(body: &[u8], decode: Decode, feature: &str) -> bool {
    cards::object(body, decode).is_some_and(|o| match cards::get(&o, "features") {
        Some(Value::Array(items)) => items
            .iter()
            .any(|v| matches!(v, Value::Str(s) if s.as_str() == Some(feature))),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(file: &str) -> String {
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../cli/src")
            .join(file);
        std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
    }

    #[test]
    fn on_only_for_the_feature_in_a_features_list() {
        let on = |b: &str| lists(b.as_bytes(), Decode::Strict);
        assert!(on(r#"{"features":["admin-agents-v1"]}"#));
        assert!(on(
            r#"{"ok":true,"features":["send-once","admin-agents-v1"],"x":[NaN]}"#
        ));
        assert!(on(r#"{"features":"x","features":["admin\u002dagents-v1"]}"#));
        for off in [
            "",
            "{}",
            r#"{"features":[]}"#,
            r#"{"features":"admin-agents-v1"}"#,
            r#"{"features":{"admin-agents-v1":true}}"#,
            r#"{"features":["admin-agents-v2"]}"#,
            r#"{"features":[["admin-agents-v1"]]}"#,
            r#"{"Features":["admin-agents-v1"]}"#,
            r#"[{"features":["admin-agents-v1"]}]"#,
            r#"{"features":["admin-agents-v1"]}x"#,
            "admin-agents-v1",
        ] {
            assert!(!on(off), "{off:?}");
        }
        assert!(lists(
            b"{\"features\":[\0\"admin-agents-v1\"]}",
            Decode::Strict
        ));
    }

    /// The lines are the shell's: its title, its catalog and usage lines,
    /// and the probe's rule.
    #[test]
    fn the_lines_are_the_shell_s() {
        let index = src("study-index.sh");
        for line in [
            format!("        {TOPIC}) echo \"{TITLE}\" ;;\n"),
            "    if _admin_agent_study_on; then ids=\"$ids admin-agent\"; fi\n".to_string(),
            format!("    if _admin_agent_study_on; then\n        echo \"{USAGE_LINE}\"\n    fi\n}}\n"),
            format!("    }}\n    if _admin_agent_study_on; then\n        echo \"{CATALOG_LINE}\"\n    fi\n}}\n"),
        ] {
            assert!(index.contains(&line), "no {line:?} in study-index.sh");
        }
        let admin = src("admin-agent.sh");
        for line in [
            "    [ -n \"${SCOPED_TOKEN:-}\" ] && _admin_agents_listed\n",
            "sys.exit(0 if isinstance(f, list) and \"admin-agents-v1\" in f else 1)\n",
        ] {
            assert!(admin.contains(line), "no {line:?} in admin-agent.sh");
        }
        assert!(
            crate::text::study(TOPIC).is_none(),
            "the page is the shell's"
        );
    }
}
