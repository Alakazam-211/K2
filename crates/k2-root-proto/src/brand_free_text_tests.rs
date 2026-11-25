//! The text our root helper writes, stores or sends back names no product
//! and types no command, in any brand's build. k2-root-proto is built into
//! our root helper (our brand) and into a partner's daemon (the partner's
//! brand), so its canned texts must be the same bytes on both sides. Run in
//! the default build and with `K2_BRAND_DIR=brand/xy`.
//!
//! Program, unit, file, user and schema names (`k2-root-helper`, `k2app`,
//! `/run/k2`, `k2.actor_info()`, `$k2$`, `RuntimeDirectory=k2`) are names,
//! not words. A brand word is:
//! - a `K2` standing alone: not glued to a letter, digit or one of `_-./$@`
//!   (a `K2` after `=`, as in `Description=K2 cores`, is a word);
//! - a lowercase `k2` that types the command: not glued before, then
//!   whitespace, then one of the CLI's top-level verbs (the router's forms,
//!   `crates/k5-cli/tests/data/router_forms.tsv`);
//! - the build's own product name or sign-in name.

use crate::agent_scope::{self, Level};
use crate::apps::{self, Core, IoMax, OciRuntime};
use crate::words::{MARKS_WRITTEN, Words};
use crate::{agent_scope_policy, creds, engine, k2_auth, k2_db, pg_dual, pg_major, pg_named, podman, templates};

/// Every canned text the root helper writes or stores, in the form this
/// build renders (`Words::Neutral`, what the public fns return), or with
/// `w` for the old-form check.
fn renders(w: Words) -> Vec<(&'static str, String)> {
    let io = IoMax::k2_default();
    let svc = "k2-daemon.service";
    let pw = "a".repeat(64);
    let mut out: Vec<(&'static str, String)> = vec![
        ("templates::handoff_dropin", templates::handoff_dropin_in(w).to_string()),
        ("templates::front_socket_unit", templates::front_socket_unit_in(w, svc).unwrap()),
        ("templates::front_dropin", templates::front_dropin_in(w).to_string()),
        ("templates::front80_socket_unit", templates::front80_socket_unit_in(w, svc).unwrap()),
        ("templates::front80_dropin", templates::front80_dropin_in(w).to_string()),
        ("templates::pg_guc_conf", templates::pg_guc_conf_in(w).to_string()),
        ("apps::delegate_dropin", apps::delegate_dropin_in(w).to_string()),
        ("apps::budget_dropin", apps::budget_dropin_in(w, 2048, 512)),
        ("apps::cores_slice_unit", apps::cores_slice_unit_in(w, 1024)),
        ("apps::cores_dropin daemon", apps::cores_dropin_in(w, Core::Daemon).to_string()),
        ("apps::cores_dropin postgres", apps::cores_dropin_in(w, Core::Postgres).to_string()),
        ("apps::cores_dropin stalwart", apps::cores_dropin_in(w, Core::Stalwart).to_string()),
        ("apps::process_unit", apps::process_unit_in(w).to_string()),
        ("apps::sysctl_conf", apps::sysctl_conf_in(w)),
        ("apps::containers_conf crun", apps::containers_conf_in(w, OciRuntime::Crun)),
        ("apps::containers_conf youki", apps::containers_conf_in(w, OciRuntime::Youki)),
        ("apps::process_caps_dropin", apps::process_caps_dropin_in(w, 256, &io, &[])),
        ("apps::process_apparmor_dropin", apps::process_apparmor_dropin_in(w).to_string()),
        ("apps::apparmor_profile", apps::apparmor_profile_in(w).to_string()),
        ("engine::user_unit", engine::user_unit_in(w).to_string()),
        ("engine::tmpfiles_conf", engine::tmpfiles_conf_in(w, &["acme"])),
        ("pg_major::unattended_dropin", pg_major::unattended_dropin_in(w).to_string()),
        ("pg_major::pgdg_sources", pg_major::pgdg_sources_in(w, "noble").unwrap()),
        ("pg_major::pgdg_pref", pg_major::pgdg_pref_in(w, "noble").unwrap()),
        ("pg_major::createcluster_dropin", pg_major::createcluster_dropin_in(w).to_string()),
        ("pg_major::cluster_conf", pg_major::cluster_conf_in(w).to_string()),
        ("pg_major::slice_unit", pg_major::slice_unit_in(w).to_string()),
        ("pg_major::slice_dropin", pg_major::slice_dropin_in(w).to_string()),
        ("pg_named::wal_archive_conf", pg_named::wal_archive_conf_in(w, 17, "acmedb")),
        ("pg_dual::logical_conf", pg_dual::logical_conf_in(w, 2048)),
        ("podman::rootless_conf", podman::rootless_conf_in(w)),
        ("podman::generator_mark", podman::generator_mark_in(w).to_string()),
        ("podman::user_generator", podman::user_generator_in(w, 996)),
        ("podman::apparmor_userns_profiles", podman::apparmor_userns_profiles_in(w)),
        ("agent_scope_policy::bus_policy", agent_scope_policy::bus_policy_in(w, "svc-user").unwrap()),
        ("agent_scope_policy::delegate_dropin", agent_scope_policy::delegate_dropin_in(w).to_string()),
        ("creds::cred_dropin", creds::cred_dropin_in(w, "acme-token").unwrap()),
    ];
    for level in Level::ALL {
        out.push(("agent_scope::slice_unit", agent_scope::slice_unit_in(w, level)));
        out.push(("agent_scope::anchor_unit", agent_scope::anchor_unit_in(w, level, "/usr/bin/sleep").unwrap()));
    }
    if w == Words::Neutral {
        // Texts with no old form kept (nothing reads them back, or the old
        // form lives in its own const).
        out.extend([
            ("templates::systemd_unit", templates::systemd_unit(None)),
            ("templates::systemd_unit with a password", templates::systemd_unit(Some(&pw))),
            ("templates::hardening_dropin", templates::hardening_dropin().to_string()),
            ("apps::HBA_BEGIN", apps::HBA_BEGIN.to_string()),
            ("apps::HBA_END", apps::HBA_END.to_string()),
            ("agent_scope::SCOPE_DESCRIPTION", agent_scope::SCOPE_DESCRIPTION.to_string()),
            ("agent_scope::ADOPTED_DESCRIPTION", agent_scope::ADOPTED_DESCRIPTION.to_string()),
            ("k2_auth::AUTH_SCHEMA_MARK_NEUTRAL", k2_auth::AUTH_SCHEMA_MARK_NEUTRAL.to_string()),
            ("k2_db::INTERNAL_TABLE_OK_SQL", k2_db::INTERNAL_TABLE_OK_SQL.to_string()),
        ]);
    }
    out
}

/// A character that makes a `k2` part of a name.
fn glue(c: Option<u8>) -> bool {
    c.is_some_and(|c| c.is_ascii_alphanumeric() || b"_-./$@".contains(&c))
}

/// The CLI's top-level verbs: the first word of each router form.
fn verbs() -> std::collections::BTreeSet<&'static str> {
    let set: std::collections::BTreeSet<&'static str> = include_str!("../../k5-cli/tests/data/router_forms.tsv")
        .lines()
        .filter(|l| !l.starts_with('#') && !l.starts_with("form\t"))
        .filter_map(|l| l.split(['\t', ' ']).next())
        .filter(|w| w.starts_with(|c: char| c.is_ascii_lowercase()))
        .collect();
    assert!(set.contains("daemon") && set.contains("db") && set.len() > 50, "router verbs: {set:?}");
    set
}

/// The brand words in `text`, each with a little context.
fn brand_words(text: &str) -> Vec<String> {
    let b = text.as_bytes();
    let at = |i: usize| text[i.saturating_sub(20)..(i + 22).min(text.len())].to_string();
    let mut found = Vec::new();
    for (i, _) in text.match_indices("K2") {
        if !glue(i.checked_sub(1).map(|j| b[j])) && !glue(b.get(i + 2).copied()) {
            found.push(at(i));
        }
    }
    let verbs = verbs();
    for (i, _) in text.match_indices("k2") {
        let rest = &text[i + 2..];
        let word = rest.trim_start_matches([' ', '\t']);
        if glue(i.checked_sub(1).map(|j| b[j])) || word.len() == rest.len() {
            continue;
        }
        let end = word.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).unwrap_or(word.len());
        if verbs.contains(&word[..end]) {
            found.push(at(i));
        }
    }
    let product = k2_brand::PRODUCT_NAME;
    if product != "K2" {
        found.extend(text.match_indices(product).map(|(i, _)| at(i)));
    }
    let login = k2_brand::LOGIN_NAME;
    found.extend(text.match_indices(login).map(|(i, _)| at(i)));
    found
}

#[test]
fn root_text_names_no_brand() {
    let all = renders(Words::Neutral);
    assert!(all.len() >= 45, "only {} texts rendered", all.len());
    let mut bad = Vec::new();
    for (name, text) in &all {
        for hit in brand_words(text) {
            bad.push(format!("{name}: {hit:?}"));
        }
    }
    // The pg_hba block markers and the Podman generator mark are checked
    // above in their neutral render. What the helper WRITES for those two
    // is the old K2 form in our brand for now (words::MARKS_WRITTEN: an
    // older helper after a rollback must still find them) and the neutral
    // form in any other brand, checked here.
    let jobs = apps::AppId::parse("jobs").unwrap();
    let written = [
        ("apps::hba_edit new block", apps::hba_edit("local all postgres peer\n", true, &jobs).unwrap().unwrap()),
        ("podman::user_generator", podman::user_generator(996)),
    ];
    if k2_brand::IS_OURS {
        assert_eq!(MARKS_WRITTEN, Words::K2);
    } else {
        assert_eq!(MARKS_WRITTEN, Words::Neutral);
        for (name, text) in &written {
            for hit in brand_words(text) {
                bad.push(format!("{name} (written): {hit:?}"));
            }
        }
    }
    assert!(bad.is_empty(), "brand words in root text (product {:?}):\n{}", k2_brand::PRODUCT_NAME, bad.join("\n"));
}

/// The check finds what it looks for: every old K2 form that names the
/// product is caught, and names are not.
#[test]
fn the_brand_word_check_catches_the_old_forms_and_passes_names() {
    let old = renders(Words::K2);
    let caught = old.iter().filter(|(_, t)| !brand_words(t).is_empty()).count();
    assert!(caught >= 20, "only {caught} of {} old forms read as naming the product", old.len());
    assert!(!brand_words(templates::handoff_dropin_in(Words::K2)).is_empty());
    assert!(!brand_words("Description=K2 cores").is_empty());
    assert!(!brand_words("the K2's band").is_empty());
    assert!(!brand_words("run 'k2 db upgrade x --abort'").is_empty());
    // The boundary: a verb after k2 is the command; anything else is a name.
    assert!(!brand_words("k2 daemon status\n").is_empty());
    assert_eq!(brand_words("k2 RuntimeDirectory=k2\n"), Vec::<String>::new());
    // One name per line, as each stands in a file.
    for name in ["k2-root-helper", "k2app", "/run/k2", "RuntimeDirectory=k2", "k2.actor_info()", "$k2$", "50-k2.conf", "k2_repl_", "@k2/server"] {
        assert_eq!(brand_words(&format!("{name}\n")), Vec::<String>::new(), "{name}");
    }
}
