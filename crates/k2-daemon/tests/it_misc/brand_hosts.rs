//! The host golden for the values k2-client can't reach: k2-core's, the
//! daemon's and the vault's, one `name<TAB>value` line each for this
//! build's brand, compared with `tests/data/brand-hosts/<brand id>.txt`.
//! k2-client's own values have their golden in
//! crates/k2-client/tests/brand_hosts.rs, which says what the goldens are
//! for.
//!
//!   cargo nextest run -p k2-daemon --test it_misc -E 'test(brand_hosts::)'
//!   K2_BRAND_DIR=brand/xy cargo nextest run -p k2-daemon --test it_misc -E 'test(brand_hosts::)'
//!
//! A brand with no golden fails. `BRAND_HOSTS_BLESS=1` writes the golden
//! for the brand being built instead of comparing; read the diff before
//! committing it.
//!
//! The vault keeps its list of our shared suffixes private, so the golden
//! asks the vault how many labels the public suffix of each of our zones
//! (`hosts::ZONES`) and its `app.` name has: a name on that list is a
//! suffix of its own.

use std::path::PathBuf;

use k2_core::{brand, hosts};

/// The sample label the derived hosts are built for.
const LABEL: &str = "zoe";

fn opt(v: Option<&str>) -> String {
    v.map_or_else(|| "(none)".to_string(), str::to_string)
}

fn dump() -> String {
    let version = env!("CARGO_PKG_VERSION");
    let ua = k2_daemon::egress::USER_AGENT;
    assert_eq!(ua.matches(version).count(), 1, "the User-Agent {ua:?} carries the version {version} once");
    let mut rows: Vec<(String, String)> = vec![
        ("brand.BRAND_ID".into(), brand::BRAND_ID.into()),
        ("core.tunnel.config.SUBDOMAIN_HOST".into(), k2_core::tunnel::config::SUBDOMAIN_HOST.into()),
        (format!("core.tunnel.render.voice_turn_host({LABEL})"), opt(k2_core::tunnel::render::voice_turn_host(LABEL).as_deref())),
        (
            format!("core.federation.dial.resolve_peer_base_url({LABEL}, \"\")"),
            k2_core::federation::dial::resolve_peer_base_url(LABEL, ""),
        ),
        (format!("daemon.sew.voice.turn_host({LABEL})"), opt(k2_daemon::sew::voice::turn_host(LABEL).as_deref())),
        (format!("daemon.sew.voice.default_voice_url({LABEL})"), k2_daemon::sew::voice::default_voice_url(LABEL)),
        (
            format!("daemon.routes.dispatcher.app_web_root_location({LABEL})"),
            k2_daemon::routes::dispatcher::app_web_root_location(LABEL)
                .unwrap_or_else(|| panic!("no app web root for the label {LABEL}")),
        ),
        (
            format!("daemon.routes.dispatcher.tunnel_root_location_for(IS_OURS, {LABEL}, box_host)"),
            k2_daemon::routes::dispatcher::tunnel_root_location_for(brand::IS_OURS, LABEL, &|l| hosts::box_host(l), None, None)
                .unwrap_or_else(|| panic!("no tunnel root for the label {LABEL}")),
        ),
        ("daemon.domains.acme.ACME_NAMESERVERS".into(), k2_daemon::domains::acme::ACME_NAMESERVERS.join(",")),
        ("daemon.egress.USER_AGENT".into(), ua.replace(version, "<version>")),
    ];
    // Each of our zones and its `app.` name.
    for z in hosts::ZONES {
        for name in [z.to_string(), format!("app.{z}")] {
            let n = k2_vault::hosts::public_suffix_labels(&name);
            rows.push((format!("vault.hosts.public_suffix_labels({name})"), n.to_string()));
        }
    }
    // The services and release files the brand names (each a line, after
    // the zones'), with this version as <version>.
    rows.extend(vec![
        ("core.product_feedback.DEFAULT_ENDPOINT".into(), opt(k2_core::product_feedback::DEFAULT_ENDPOINT)),
        ("core.product_feedback.has_service()".into(), k2_core::product_feedback::has_service().to_string()),
        ("core.app_updates.DL_BASE".into(), opt(k2_core::app_updates::DL_BASE)),
        ("daemon.apps.relay_claims.UPGRADE_URL".into(), opt(k2_daemon::apps::relay_claims::UPGRADE_URL)),
        (
            "daemon.apps.engine_install.release_url(x86_64)".into(),
            k2_daemon::apps::engine_install::release_url("x86_64").replace(version, "<version>"),
        ),
        (
            "daemon.root_helper.install_command_for(<version>, zoe, k2-daemon.service, system)".into(),
            k2_daemon::root_helper::install_command_for("<version>", "zoe", "k2-daemon.service", "system"),
        ),
        (
            "daemon.mail.helper.install_command_for(<version>)".into(),
            k2_daemon::mail::helper::install_command_for("<version>"),
        ),
        (
            "daemon.compute_local.node_release_url(x86_64)".into(),
            k2_daemon::compute_local::node_release_url("x86_64").replace(version, "<version>"),
        ),
        ("root_proto.podman.MIRROR_BASES".into(), k2_root_proto::podman::MIRROR_BASES.join(",")),
    ]);
    // The Connect rules a brand that isn't ours follows: the air-gap
    // refusal, a full peer host dialed as given, the names list's tenant
    // zone, and the legacy tunnel certificate (asked with no list held).
    rows.extend(vec![
        ("core.federation.dial.AIRGAP_CONNECT_REFUSE".into(), k2_core::federation::dial::AIRGAP_CONNECT_REFUSE.into()),
        (
            "core.federation.dial.resolve_peer_base_url(zoe.k2.dev, \"\")".into(),
            k2_core::federation::dial::resolve_peer_base_url("zoe.k2.dev", ""),
        ),
        ("core.tunnel.names.TENANT_ZONE".into(), opt(k2_core::tunnel::names::TENANT_ZONE)),
        (
            "core.tunnel.zone_certs.needs_platform_cert_in(off, no list)".into(),
            k2_core::tunnel::zone_certs::needs_platform_cert_in(k2_core::tunnel::names::Mode::Off, None).to_string(),
        ),
        (
            "core.tunnel.cert_broker.legacy_cert_refusal()".into(),
            opt(k2_core::tunnel::cert_broker::legacy_cert_refusal()),
        ),
        ("core.edge_attest.claim_keys() kids".into(), {
            let mut kids: Vec<String> = k2_core::edge_attest::claim_keys().into_keys().collect();
            kids.sort();
            if kids.is_empty() {
                "(none)".to_string()
            } else {
                kids.join(",")
            }
        }),
    ]);
    let mut out = String::new();
    for (name, value) in rows {
        assert!(!name.contains(['\t', '\n']) && !value.contains(['\t', '\n']), "{name:?} {value:?}");
        out.push_str(&format!("{name}\t{value}\n"));
    }
    out
}

/// The lines only one side has (`-` the golden's, `+` this build's).
fn line_diff(want: &str, have: &str) -> String {
    let w: Vec<&str> = want.lines().collect();
    let h: Vec<&str> = have.lines().collect();
    let mut diff = String::new();
    for l in w.iter().filter(|l| !h.contains(*l)) {
        diff.push_str(&format!("- {l}\n"));
    }
    for l in h.iter().filter(|l| !w.contains(*l)) {
        diff.push_str(&format!("+ {l}\n"));
    }
    if diff.is_empty() {
        diff.push_str("(the same lines in another order, or another line ending)\n");
    }
    diff
}

#[test]
fn brand_hosts_match_the_golden() {
    // resolve_peer_base_url asks whether air-gap is on; the env answers
    // first, so no settings file is read.
    std::env::set_var(k2_core::airgap::ENV_VAR, "0");
    // The compiled-in values, not an override.
    std::env::remove_var(k2_core::product_feedback::ENDPOINT_ENV);
    std::env::remove_var("K2_NODE_RELEASE_BASE");
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/brand-hosts")
        .join(format!("{}.txt", brand::BRAND_ID));
    let have = dump();
    if std::env::var("BRAND_HOSTS_BLESS").as_deref() == Ok("1") {
        std::fs::write(&path, &have).unwrap_or_else(|e| panic!("can't write {}: {e}", path.display()));
        eprintln!("brand_hosts: wrote {}", path.display());
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "no host golden for brand {} at {} ({e}); write it with BRAND_HOSTS_BLESS=1 and review it",
            brand::BRAND_ID,
            path.display()
        )
    });
    assert!(
        have == want,
        "the host values for brand {} are not {} (- golden, + this build):\n{}\nthis build's values:\n{have}",
        brand::BRAND_ID,
        path.display(),
        line_diff(&want, &have)
    );
}
