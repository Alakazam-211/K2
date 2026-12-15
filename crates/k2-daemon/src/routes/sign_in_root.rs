//! Where `/` and `/account` on the tunnel go in `edge` sign-in mode, and
//! whether `/account` is served there (PRD connect-login-edge-only §4.1 G1;
//! 0.46.20: a partner box's own app edge and the use-the-app page). Moved
//! out of `dispatcher.rs` (the size ratchet); the dispatcher re-exports
//! [`app_web_root_location`] and [`tunnel_root_location_for`] and calls the
//! rest.

/// PRD connect-login-edge-only §4.1 G1: `https://<sub>.<app zone>/` for a
/// tunnel label (`hosts::app_host`: the brand file's `zones.app`,
/// `app.k2.dev` in brand k2, `app.k5.dev` in brand k5, the relays' edge),
/// or `None` when the label is unusable. The label must be `^[a-z0-9-]+$`
/// after trim + lowercase and must not be `app` / `www`. A box whose own
/// names are under our other zone goes to that zone's edge instead
/// ([`app_web_root_location_in`]).
pub fn app_web_root_location(subdomain: &str) -> Option<String> {
    let sub = usable_label(subdomain)?;
    Some(format!("https://{}/", k2_core::hosts::app_host(&sub)))
}

/// [`app_web_root_location`] for a box of ours whose own names are under
/// `box_zone` (the zone of its primary name, from its names list:
/// `tunnel::names::box_platform_zone`). A Mac switched from K2 to K5 keeps
/// its `<label>.k2.dev` name, and only labels enrolled in k5.dev have a
/// k5.dev name, so its sign-in edge is `<label>.app.k2.dev`, not the
/// brand's: for one of our platform zones (k2.dev, k5.dev) other than the
/// brand's box zone, `https://<sub>.app.<zone>/` (the edge
/// `routes::http::own_edge_authority` takes for that name). The brand's
/// own box zone, no zone, or any other zone: the brand's edge
/// ([`app_web_root_location`]). `box_zone` comes from this box's own
/// names, never from a request.
pub fn app_web_root_location_in(subdomain: &str, box_zone: Option<&str>) -> Option<String> {
    let sub = usable_label(subdomain)?;
    let zone = box_zone.map(|z| z.trim().trim_end_matches('.').to_ascii_lowercase());
    match zone {
        Some(z) if z != k2_core::hosts::PRIMARY_ZONE && k2_core::hosts::is_platform_zone(&z) => {
            Some(format!("https://{sub}.app.{z}/"))
        }
        _ => Some(format!("https://{}/", k2_core::hosts::app_host(&sub))),
    }
}

/// The tunnel label trimmed and lowercased, when it is `^[a-z0-9-]+$` and
/// not `app` / `www`.
fn usable_label(subdomain: &str) -> Option<String> {
    let sub = subdomain.trim().to_ascii_lowercase();
    if sub.is_empty()
        || sub == "app"
        || sub == "www"
        || !sub.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return None;
    }
    Some(sub)
}

/// Where `GET /` and `GET /account` on the tunnel go in `edge` sign-in
/// mode, per brand. Ours (k2, k5): the sign-in edge of the zone this box's
/// own names are under (`box_zone`, [`app_web_root_location_in`]): the
/// brand's, `https://<label>.<zones.app>/`, unless the box is under our
/// other zone (a K5 box that kept its `<label>.k2.dev` name signs in at
/// `<label>.app.k2.dev`). A brand that isn't ours has no sign-in edge of
/// ours (`box_zone` is not read). When the control plane
/// says an app edge serves its box's primary zone (`edge_zone`, the
/// names' `apps_edge`; 0.46.20), its own edge:
/// `https://<label>.app.<zone>/`, `/account` too. Without one: its box's
/// own page, `https://<its own host>/account` (`own_host` gives the box's
/// primary name for the label), and `/account` itself is served there,
/// never redirected (it says to use the app: no sign-in works there
/// without an edge). Never a k2.dev or k5.dev address for a brand that
/// isn't ours: an edge zone in one of our zones (or a malformed one) is
/// not used, and an own host in one of our zones gives `None` (the caller
/// answers 404). `None` too for an unusable label.
pub fn tunnel_root_location_for(
    ours: bool,
    subdomain: &str,
    own_host: &dyn Fn(&str) -> String,
    edge_zone: Option<&str>,
    box_zone: Option<&str>,
) -> Option<String> {
    if ours {
        return app_web_root_location_in(subdomain, box_zone);
    }
    let sub = usable_label(subdomain)?;
    if let Some(edge) = edge_zone.and_then(|z| partner_app_host(&sub, z)) {
        return Some(format!("https://{edge}/"));
    }
    let host = own_host(&sub).trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || host.contains(['/', '?', '#', '@', ' ', ':']) || k2_core::hosts::in_our_zones(&host) {
        return None;
    }
    Some(format!("https://{host}/account"))
}

/// A partner's app edge zone, trimmed and lowercased, when it is a DNS
/// zone of at least two labels (`a-z 0-9 -`, no label starting or ending
/// with `-`) and not one of ours.
fn partner_edge_zone_ok(zone: &str) -> Option<String> {
    let zone = zone.trim().trim_end_matches('.').to_ascii_lowercase();
    let labels_ok = zone.split('.').count() >= 2
        && zone.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        });
    (labels_ok && !k2_core::hosts::in_our_zones(&zone)).then_some(zone)
}

/// `<label>.app.<zone>` for a partner's app edge zone ([`partner_edge_zone_ok`]).
fn partner_app_host(label: &str, zone: &str) -> Option<String> {
    partner_edge_zone_ok(zone).map(|z| format!("{label}.app.{z}"))
}

/// Whether `/account` on the tunnel is the box's own page in `edge` mode
/// (served, not redirected): a brand that isn't ours, on a box with no app
/// edge of its own ([`partner_edge_zone`]).
pub(crate) fn account_served_in_edge_mode() -> bool {
    account_served_for(k2_core::brand::IS_OURS, partner_edge_zone().as_deref())
}

/// [`account_served_in_edge_mode`] on given facts: the same test as
/// [`tunnel_root_location_for`]'s edge rule.
fn account_served_for(ours: bool, edge_zone: Option<&str>) -> bool {
    !ours && edge_zone.and_then(partner_edge_zone_ok).is_none()
}

/// A brand that isn't ours: the zone of this box's primary name when an
/// app edge serves it (`k2_core::tunnel::names::primary_app_edge_zone`).
/// Ours: `None` (ours always has the brand's edge).
fn partner_edge_zone() -> Option<String> {
    if k2_core::brand::IS_OURS {
        return None;
    }
    let cfg = k2_core::tunnel::config::load().ok()?;
    k2_core::tunnel::names::primary_app_edge_zone(&cfg)
}

/// Ours: the zone this box's own names are under (k2.dev or k5.dev), the
/// stored names list loaded first (`tunnel::names::box_platform_zone`:
/// the held list's primary zone, else the build's). A brand that isn't
/// ours: `None` (not read).
fn own_box_zone() -> Option<String> {
    if !k2_core::brand::IS_OURS {
        return None;
    }
    k2_core::tunnel::names::ensure_loaded();
    k2_core::tunnel::names::box_platform_zone()
}

/// G1 redirect target from THIS daemon's configured tunnel subdomain and
/// names. Deliberately takes no request input: the Host header and every
/// other request field are attacker-controlled and never shape `Location`.
/// Also the reset links' origin (`login_reset_routes::sign_in_origin`) and
/// a private site's sign-in button ([`private_site_sign_in`]).
pub(crate) fn tunnel_root_redirect_location() -> Option<String> {
    let cfg = k2_core::tunnel::config::load().ok()?;
    let edge = if k2_core::brand::IS_OURS { None } else { k2_core::tunnel::names::primary_app_edge_zone(&cfg) };
    tunnel_root_location_for(
        k2_core::brand::IS_OURS,
        &cfg.subdomain,
        &|label| k2_core::tunnel::names::primary_host(&cfg, label),
        edge.as_deref(),
        own_box_zone().as_deref(),
    )
}

/// The private site a person is signing in to open (0.46.20): the value of
/// the FIRST `open=` in `query`, only when it is a site label as it stands
/// (1 to 63 of `a-z 0-9 -`, not percent-encoded). Anything else, a later
/// `open=` included, is dropped. It names a site, never a URL: the web
/// client asks this server for that site's one-time link.
pub fn open_param(query: &str) -> Option<String> {
    let value = query.split('&').find_map(|pair| pair.strip_prefix("open="))?;
    let ok = (1..=63).contains(&value.len())
        && value.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    ok.then(|| value.to_string())
}

/// `location` (built from config) carrying `?open=<label>` when the
/// request named a site ([`open_param`]) and `location` has no query.
pub fn with_open(location: String, query: &str) -> String {
    match open_param(query) {
        Some(label) if !location.contains(['?', '#']) => format!("{location}?open={label}"),
        _ => location,
    }
}

/// Where a private site's "Sign in" button goes (0.46.20): this server's
/// web client sign-in, carrying `?open=<label>`, built from config only.
/// `None` unless tunnel sign-in is in `edge` mode and the web client is
/// one an `open=` reaches (not a partner box's own `/account` page).
pub(crate) fn private_site_sign_in(label: &str) -> Option<String> {
    use k2_core::app_settings::ConnectLoginIngress as Mode;
    if k2_core::app_settings::load().connect_login_ingress() != Mode::Edge {
        return None;
    }
    sign_in_with_open(tunnel_root_redirect_location()?, label)
}

/// [`private_site_sign_in`] on a given sign-in location.
fn sign_in_with_open(location: String, label: &str) -> Option<String> {
    if location.ends_with("/account") {
        return None;
    }
    let carried = with_open(location.clone(), &format!("open={label}"));
    (carried != location).then_some(carried)
}

#[cfg(test)]
mod open_param_tests {
    #[test]
    fn the_sign_in_button_carries_the_sites_label_or_is_not_shown() {
        use super::sign_in_with_open;
        assert_eq!(
            sign_in_with_open("https://acme.app.example.test/".to_string(), "docs").as_deref(),
            Some("https://acme.app.example.test/?open=docs")
        );
        assert_eq!(sign_in_with_open("https://box.example.test/account".to_string(), "docs"), None, "a page an open= doesn't reach");
        assert_eq!(sign_in_with_open("https://acme.app.example.test/".to_string(), "Not A Label"), None);
    }

    use super::{open_param, with_open};

    #[test]
    fn only_one_label_shaped_open_survives() {
        assert_eq!(open_param("open=docs").as_deref(), Some("docs"));
        assert_eq!(open_param("token=x&open=my-site-2").as_deref(), Some("my-site-2"));
        // Two: the first, only if it is a label; the second never.
        assert_eq!(open_param("open=docs&open=evil").as_deref(), Some("docs"));
        assert_eq!(open_param("open=%2F%2Fevil&open=docs"), None);
        for junk in [
            "open=//evil",
            "open=%2F",
            "open=%2Fevil.example",
            "open=https://evil.example/",
            "open=Docs",
            "open=a.b",
            "open=",
            "open",
            "opener=docs",
            "xopen=docs",
            "open=docs/x",
            "open=docs?x",
            "open=docs#x",
            "open=do cs",
            "open=d%6Fcs",
        ] {
            assert_eq!(open_param(junk), None, "{junk:?}");
        }
        let long = format!("open={}", "a".repeat(64));
        assert_eq!(open_param(&long), None, "64 characters is too long");
        let max = "a".repeat(63);
        assert_eq!(open_param(&format!("open={max}")), Some(max));
        assert_eq!(open_param(&format!("open={}", "a".repeat(100_000))), None);
    }

    #[test]
    fn the_redirect_carries_only_the_label() {
        let loc = || "https://acme.app.example.test/".to_string();
        assert_eq!(with_open(loc(), "open=docs"), "https://acme.app.example.test/?open=docs");
        assert_eq!(with_open(loc(), "open=docs&open=//evil"), "https://acme.app.example.test/?open=docs");
        for junk in ["open=//evil", "open=%2F", "open=//e&x=1","", "next=/x"] {
            assert_eq!(with_open(loc(), junk), loc(), "{junk:?}");
        }
        let long = format!("open={}", "a".repeat(5000));
        assert_eq!(with_open(loc(), &long), loc());
        // A location that already has a query keeps it as it is.
        assert_eq!(with_open("https://h/account?x=1".to_string(), "open=docs"), "https://h/account?x=1");
    }
}

#[cfg(test)]
mod app_web_root_location_tests {
    use super::app_web_root_location;

    #[test]
    fn app_web_root_location_accepts_labels_and_rejects_everything_else() {
        let app = k2_core::hosts::APP_ZONE;
        assert_eq!(
            app_web_root_location("acme"),
            Some(format!("https://acme.{app}/"))
        );
        assert_eq!(
            app_web_root_location("  Z3-Thon9 \n"),
            Some(format!("https://z3-thon9.{app}/"))
        );
        // Brand k2 signs in through app.k2.dev; brand k5 (a <label>.k5.dev
        // box) through its own edge, app.k5.dev.
        if k2_core::brand::BRAND_ID == "k2" {
            assert_eq!(
                app_web_root_location("acme").as_deref(),
                Some("https://acme.app.k2.dev/")
            );
        }
        if k2_core::brand::BRAND_ID == "k5" {
            assert_eq!(
                app_web_root_location("acme").as_deref(),
                Some("https://acme.app.k5.dev/")
            );
        }
        if k2_core::brand::BRAND_ID == "xy" {
            assert_eq!(
                app_web_root_location("acme").as_deref(),
                Some("https://acme.app.desk.example.invalid/")
            );
        }
        for bad in [
            "", "   ", "app", "APP", "www", "evil.example", "a/b", "a b", "acme.k2.dev",
            "a_b", "a:1", "a@b", "ä",
        ] {
            assert_eq!(app_web_root_location(bad), None, "label {bad:?} must be refused");
        }
    }

    use super::{account_served_for, account_served_in_edge_mode, tunnel_root_location_for};

    /// The box's own primary name, as the names seam would give it.
    fn own(host: &'static str) -> impl Fn(&str) -> String {
        move |_label: &str| host.to_string()
    }

    /// Ours (k2, k5): `GET /` goes to the brand's sign-in edge,
    /// `<label>.<zones.app>`; the box's own host is never asked.
    #[test]
    fn brand_rule_root_redirect_ours_goes_to_the_brand_s_edge() {
        let never = |_: &str| -> String { panic!("ours never asks its own host") };
        assert_eq!(tunnel_root_location_for(true, "acme", &never, None, None), app_web_root_location("acme"));
        assert_eq!(tunnel_root_location_for(true, "app", &never, None, None), None);
        match k2_core::brand::BRAND_ID {
            // brand k2: acme.k2.dev signs in at acme.app.k2.dev, as before.
            "k2" => assert_eq!(
                tunnel_root_location_for(true, "acme", &never, None, None).as_deref(),
                Some("https://acme.app.k2.dev/")
            ),
            // brand k5: an acme.k5.dev box signs in through its own edge.
            "k5" => {
                assert_eq!(k2_core::hosts::box_host("acme"), "acme.k5.dev");
                assert_eq!(
                    tunnel_root_location_for(true, "acme", &never, None, None).as_deref(),
                    Some("https://acme.app.k5.dev/")
                );
            }
            _ => {}
        }
    }

    /// A brand that isn't ours (a partner's rehearsal box went to
    /// nwt8cq.app.k2.dev): `GET /` goes to its own host's sign-in page,
    /// never to an address under k2.dev or k5.dev, and `/account` is served
    /// there rather than redirected.
    #[test]
    fn brand_rule_root_redirect_a_partner_stays_on_its_own_host() {
        assert_eq!(
            tunnel_root_location_for(false, "nwt8cq", &own("nwt8cq.box.desk.example.invalid"), None, None).as_deref(),
            Some("https://nwt8cq.box.desk.example.invalid/account")
        );
        assert_eq!(
            tunnel_root_location_for(false, " NWT8CQ ", &own("NWT8CQ.Box.Desk.Example.Invalid."), None, None).as_deref(),
            Some("https://nwt8cq.box.desk.example.invalid/account")
        );
        for ours in ["nwt8cq.k2.dev", "nwt8cq.app.k2.dev", "nwt8cq.k5.dev", "k2.dev", "k5.dev"] {
            assert_eq!(tunnel_root_location_for(false, "nwt8cq", &own(ours), None, None), None, "{ours} is never a partner's");
        }
        for bad in ["", "evil.example/x", "a@b.example", "a b.example", "a.example:8443"] {
            assert_eq!(tunnel_root_location_for(false, "nwt8cq", &own(bad), None, None), None, "{bad:?}");
        }
        assert_eq!(tunnel_root_location_for(false, "app", &own("x.example"), None, None), None, "an unusable label");
        assert!(account_served_for(false, None), "a partner with no edge serves /account");
        assert!(!account_served_for(true, None), "ours redirects /account");
        assert_eq!(account_served_in_edge_mode(), !k2_core::brand::IS_OURS, "no names held in a test: no edge");
        if k2_core::brand::BRAND_ID == "xy" {
            // This build's own case: the box's built name is under its own
            // box zone, and the redirect goes there.
            let built = k2_core::hosts::box_host("nwt8cq");
            assert_eq!(built, "nwt8cq.box.desk.example.invalid");
            let got = tunnel_root_location_for(k2_core::brand::IS_OURS, "nwt8cq", &|l| k2_core::hosts::box_host(l), None, None);
            assert_eq!(got.as_deref(), Some("https://nwt8cq.box.desk.example.invalid/account"));
            assert!(account_served_in_edge_mode());
        }
    }

    /// 0.46.20: a partner box whose primary zone has an app edge
    /// (`apps_edge`) sends `/` and `/account` to `<label>.app.<zone>`, never
    /// asking its own host; an edge zone of ours or a malformed one is not
    /// used (the box stays on its own host's page). Ours never reads it.
    #[test]
    fn brand_rule_a_partner_with_an_app_edge_goes_to_its_edge() {
        let never = |_: &str| -> String { panic!("a partner with an edge never asks its own host") };
        assert_eq!(
            tunnel_root_location_for(false, "zoe", &never, Some("desk.example.invalid"), None).as_deref(),
            Some("https://zoe.app.desk.example.invalid/")
        );
        assert_eq!(
            tunnel_root_location_for(false, " ZOE ", &never, Some(" Desk.Example.Invalid. "), None).as_deref(),
            Some("https://zoe.app.desk.example.invalid/")
        );
        assert!(!account_served_for(false, Some("desk.example.invalid")), "with an edge, /account redirects");
        let own_page = own("zoe.desk.example.invalid");
        for bad in ["k2.dev", "app.k2.dev", "k5.dev", "x.k5.dev", "invalid", "", "a..b", "-a.example", "a-.example", "a_b.example", "a.example/x", "a.example:443", "a@b.example"] {
            assert_eq!(
                tunnel_root_location_for(false, "zoe", &own_page, Some(bad), None).as_deref(),
                Some("https://zoe.desk.example.invalid/account"),
                "{bad:?} is not a partner's edge zone"
            );
            assert!(account_served_for(false, Some(bad)), "{bad:?}: /account stays the box's own page");
        }
        assert_eq!(tunnel_root_location_for(false, "app", &never, Some("desk.example.invalid"), None), None, "an unusable label");
        assert_eq!(
            tunnel_root_location_for(true, "acme", &never, Some("desk.example.invalid"), None),
            app_web_root_location("acme"),
            "ours goes to the brand's edge whatever the names say"
        );
        assert!(!account_served_for(true, Some("desk.example.invalid")));
        let page = crate::connect_users_routes::use_the_app_page_html();
        assert!(page.contains(&format!("Use the {} app to sign in", k2_core::brand::PRODUCT_NAME)), "{page}");
        for absent in ["<form", "<input", "<script", "password"] {
            assert!(!page.to_ascii_lowercase().contains(absent), "the use-the-app page has no {absent}");
        }
    }

    use super::app_web_root_location_in;

    /// Ours signs in at the edge of the zone its own names are under: a
    /// box on `<label>.k2.dev` (a Mac switched from K2 to K5 keeps that
    /// name) at `<label>.app.k2.dev`, one on k5.dev at `<label>.app.k5.dev`,
    /// whichever brand of ours built it. The brand's own zone, none, or a
    /// zone that isn't one of ours: the brand's edge. An unusable label:
    /// `None`. A brand that isn't ours never reads the zone.
    #[test]
    fn brand_rule_ours_signs_in_at_the_edge_of_its_own_box_zone() {
        let never = |_: &str| -> String { panic!("ours never asks its own host") };
        let on_k2 = tunnel_root_location_for(true, "acme", &never, None, Some("k2.dev"));
        let on_k5 = tunnel_root_location_for(true, "acme", &never, None, Some("k5.dev"));
        if k2_core::brand::IS_OURS {
            assert_eq!(on_k2.as_deref(), Some("https://acme.app.k2.dev/"), "a k2.dev box");
            assert_eq!(on_k5.as_deref(), Some("https://acme.app.k5.dev/"), "a k5.dev box");
            assert_eq!(app_web_root_location_in(" Acme ", Some(" K2.Dev. ")).as_deref(), Some("https://acme.app.k2.dev/"));
            assert_eq!(app_web_root_location_in(" Acme ", Some("K5.DEV")).as_deref(), Some("https://acme.app.k5.dev/"));
        } else {
            // No platform zone in a brand that isn't ours: the brand's edge.
            assert_eq!(on_k2, app_web_root_location("acme"));
            assert_eq!(on_k5, app_web_root_location("acme"));
        }
        // The brand's own box zone or none: exactly the brand's edge.
        assert_eq!(app_web_root_location_in("acme", Some(k2_core::hosts::PRIMARY_ZONE)), app_web_root_location("acme"));
        assert_eq!(app_web_root_location_in("acme", None), app_web_root_location("acme"));
        assert_eq!(tunnel_root_location_for(true, "acme", &never, None, None), app_web_root_location("acme"));
        // A zone that isn't one of ours is never turned into an edge.
        for z in ["evil.example", "app.k2.dev", "app.k5.dev", "x.k5.dev", "k2.dev.evil.example", "k2.dev/x", "", "."] {
            assert_eq!(app_web_root_location_in("acme", Some(z)), app_web_root_location("acme"), "{z:?}");
        }
        // An unusable label, in any zone.
        for zone in [None, Some("k2.dev"), Some("k5.dev")] {
            for bad in ["", "  ", "app", "WWW", "evil.example", "a/b", "a@b", "acme.k2.dev"] {
                assert_eq!(tunnel_root_location_for(true, bad, &never, None, zone), None, "{bad:?} in {zone:?}");
            }
        }
        // A brand that isn't ours: the zone is not read.
        assert_eq!(
            tunnel_root_location_for(false, "zoe", &never, Some("desk.example.invalid"), Some("k2.dev")).as_deref(),
            Some("https://zoe.app.desk.example.invalid/")
        );
        assert_eq!(
            tunnel_root_location_for(false, "nwt8cq", &own("nwt8cq.box.desk.example.invalid"), None, Some("k2.dev")).as_deref(),
            Some("https://nwt8cq.box.desk.example.invalid/account")
        );
        assert_eq!(tunnel_root_location_for(false, "nwt8cq", &own("nwt8cq.k2.dev"), None, Some("k2.dev")), None);
    }

    /// The redirect from config, the reset links' origin and a private
    /// site's sign-in button follow the zone of the names list this box
    /// holds (never a request): with no list, the build's; a k2.dev list,
    /// app.k2.dev; a k5.dev list, app.k5.dev. A partner box is unchanged.
    #[test]
    fn brand_rule_the_redirect_reset_link_and_site_button_follow_the_held_zone() {
        let _home = crate::test_support::TempHome::new();
        k2_core::tunnel::names::reset_for_test();
        let cfg = k2_core::tunnel::config::TunnelConfig {
            token: "tok-sign-in-zone".to_string(),
            subdomain: "acme".to_string(),
            server_addr: "relay.example".to_string(),
            ..Default::default()
        };
        k2_core::tunnel::config::save(&cfg).expect("save tunnel.json");
        let check = |host: &str, what: &str| {
            assert_eq!(super::tunnel_root_redirect_location(), Some(format!("https://{host}/")), "{what}: the redirect");
            assert_eq!(crate::login_reset_routes::sign_in_origin(), Some(format!("https://{host}")), "{what}: the reset link");
            assert_eq!(super::private_site_sign_in("docs"), Some(format!("https://{host}/?open=docs")), "{what}: the site button");
        };
        if k2_core::brand::IS_OURS {
            check(&k2_core::hosts::app_host("acme"), "no list: the brand's edge");
            for (n, zone) in [(1u64, "k2.dev"), (2, "k5.dev"), (3, "k2.dev")] {
                let body = format!(
                    r#"{{"names":[{{"zone":"{zone}","fqdn":"acme.{zone}","features":{{"e2e":true}}}}],"primaryZone":"{zone}","namesVersion":{n},"namesStatus":"ok"}}"#
                );
                k2_core::tunnel::names::apply_json_for_test(&body, &cfg);
                assert_eq!(k2_core::tunnel::names::held_primary_zone().as_deref(), Some(zone), "the list is held");
                check(&format!("acme.app.{zone}"), zone);
            }
        } else {
            let own = k2_core::hosts::box_host("acme");
            assert_eq!(super::tunnel_root_redirect_location(), Some(format!("https://{own}/account")));
            assert_eq!(crate::login_reset_routes::sign_in_origin(), Some(format!("https://{own}")));
            assert_eq!(super::private_site_sign_in("docs"), None, "the box's own page: no open=");
        }
        k2_core::tunnel::names::reset_for_test();
    }
}
