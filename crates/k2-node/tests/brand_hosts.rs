//! The host golden for k2-node: which controller host an enrol ticket for
//! the label `alex` accepts, one `name<TAB>value` line each for this
//! build's brand, compared with `tests/data/brand-hosts/<brand id>.txt`.
//! crates/k2-client/tests/brand_hosts.rs says what the goldens are for.
//!
//!   cargo nextest run -p k2-node --test brand_hosts
//!   K2_BRAND_DIR=brand/xy cargo nextest run -p k2-node --test brand_hosts
//!
//! The enrol host is built inside `enroll::ticket_url_ok`, so the golden
//! asks it about `https://alex.<zone>` for each zone we hold and the
//! brand's own. A brand with no golden fails. `BRAND_HOSTS_BLESS=1` writes
//! the golden for the brand being built instead of comparing; read the
//! diff before committing it.

use std::path::PathBuf;

use k2_node::enroll::ticket_url_ok;

/// The sample label the derived hosts are built for.
const LABEL: &str = "alex";

fn dump() -> String {
    let mut rows: Vec<(String, String)> = vec![
        ("brand.BRAND_ID".into(), k2_brand::BRAND_ID.into()),
        ("k2_brand.zones.LABEL".into(), k2_brand::zones::LABEL.into()),
    ];
    let mut zones: Vec<&str> = vec!["k2.dev", "k5.dev"];
    if !zones.contains(&k2_brand::zones::LABEL) {
        zones.push(k2_brand::zones::LABEL);
    }
    for z in zones {
        let url = format!("https://{LABEL}.{z}");
        rows.push((format!("node.enroll.ticket_url_ok({url}, {LABEL})"), ticket_url_ok(&url, LABEL).to_string()));
    }
    // A dotted controller name is the whole host.
    let full = "alex.example.com";
    let url = format!("https://{full}");
    rows.push((format!("node.enroll.ticket_url_ok({url}, {full})"), ticket_url_ok(&url, full).to_string()));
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
        .join(format!("{}.txt", k2_brand::BRAND_ID));
    let have = dump();
    if std::env::var("BRAND_HOSTS_BLESS").as_deref() == Ok("1") {
        std::fs::write(&path, &have).unwrap_or_else(|e| panic!("can't write {}: {e}", path.display()));
        eprintln!("brand_hosts: wrote {}", path.display());
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "no host golden for brand {} at {} ({e}); write it with BRAND_HOSTS_BLESS=1 and review it",
            k2_brand::BRAND_ID,
            path.display()
        )
    });
    assert!(
        have == want,
        "the host values for brand {} are not {} (- golden, + this build):\n{}\nthis build's values:\n{have}",
        k2_brand::BRAND_ID,
        path.display(),
        line_diff(&want, &have)
    );
}
