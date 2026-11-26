//! The host golden: every host value this crate holds for this build's
//! brand, one `name<TAB>value` line each, compared with
//! `tests/data/brand-hosts/<brand id>.txt`.
//!
//! A later change that makes these values follow the brand file must
//! leave brand k2's golden byte for byte as it is, and changes another
//! brand's golden on purpose, where a reviewer sees it. The test builds
//! for the brand in `K2_BRAND_DIR` (brand/k2 when unset), so run it once
//! per brand:
//!
//!   cargo nextest run -p k2-client --test brand_hosts
//!   K2_BRAND_DIR=brand/xy cargo nextest run -p k2-client --test brand_hosts
//!
//! A brand with no golden fails. `BRAND_HOSTS_BLESS=1` writes the golden
//! for the brand being built instead of comparing; read the diff before
//! committing it.
//!
//! k2-core's, the daemon's and the vault's values have their golden in
//! crates/k2-daemon (tests/it_misc/brand_hosts.rs), k2-node's in
//! crates/k2-node/tests/brand_hosts.rs, and the renderer's in
//! src/renderer/lib/brand-hosts.test.ts.

use std::path::PathBuf;

use k2_client::{brand, hosts};

/// The sample label the derived hosts are built for.
const LABEL: &str = "alex";

fn list(v: &[&str]) -> String {
    if v.is_empty() {
        "(empty)".to_string()
    } else {
        v.join(",")
    }
}

fn opt(v: Option<&str>) -> String {
    v.map_or_else(|| "(none)".to_string(), str::to_string)
}

fn dump() -> String {
    let rows: Vec<(String, String)> = vec![
        ("brand.BRAND_ID".into(), brand::BRAND_ID.into()),
        ("brand.IS_OURS".into(), brand::IS_OURS.to_string()),
        ("k2_brand.zones.LABEL".into(), k2_brand::zones::LABEL.into()),
        ("hosts.ZONES".into(), list(hosts::ZONES)),
        ("hosts.PRIMARY_ZONE".into(), hosts::PRIMARY_ZONE.into()),
        ("hosts.ZONE".into(), hosts::ZONE.into()),
        ("hosts.ZONE_SUFFIX".into(), hosts::ZONE_SUFFIX.into()),
        (format!("hosts.box_host({LABEL})"), hosts::box_host(LABEL)),
        ("hosts.WEB_APP_HOST_SUFFIX".into(), hosts::WEB_APP_HOST_SUFFIX.into()),
        (format!("app host: {LABEL} + hosts.WEB_APP_HOST_SUFFIX"), format!("{LABEL}{}", hosts::WEB_APP_HOST_SUFFIX)),
        ("hosts.RELAY_HOST".into(), hosts::RELAY_HOST.into()),
        ("hosts.RELAY_LIST_URL".into(), hosts::RELAY_LIST_URL.into()),
        ("hosts.CONNECT_BASE".into(), hosts::CONNECT_BASE.into()),
        ("hosts.CERT_BROKER_URL".into(), hosts::CERT_BROKER_URL.into()),
        ("hosts.PUSH_GATEWAY_URL".into(), hosts::PUSH_GATEWAY_URL.into()),
        ("hosts.WEB_API_BASE".into(), hosts::WEB_API_BASE.into()),
        ("hosts.DL_BASE".into(), hosts::DL_BASE.into()),
        ("hosts.FEEDBACK_ENDPOINT".into(), hosts::FEEDBACK_ENDPOINT.into()),
        ("hosts.DASHBOARD_URL".into(), hosts::DASHBOARD_URL.into()),
        ("hosts.CONNECT_FALLBACKS".into(), list(hosts::CONNECT_FALLBACKS)),
        ("hosts.CERT_BROKER_FALLBACKS".into(), list(hosts::CERT_BROKER_FALLBACKS)),
        ("hosts.PUSH_GATEWAY_FALLBACKS".into(), list(hosts::PUSH_GATEWAY_FALLBACKS)),
        ("hosts.RELAY_HOST_FALLBACKS".into(), list(hosts::RELAY_HOST_FALLBACKS)),
        ("brand.INFRA_ZONE".into(), brand::INFRA_ZONE.into()),
        ("brand.HOSTED_ZONES".into(), list(brand::HOSTED_ZONES)),
        ("brand.PUBLIC_SITE".into(), brand::PUBLIC_SITE.into()),
        ("k2_brand.links.DASHBOARD".into(), opt(k2_brand::links::DASHBOARD)),
        ("k2_brand.links.FEEDBACK".into(), opt(k2_brand::links::FEEDBACK)),
    ];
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
