//! The zones K2 boxes are named under, in one place.
//!
//! Every box that uses K2 Connect answers at `<label>.<zone>`, the brand
//! file's `zones.label` (`k2.dev` in ours), and its Apps and services at
//! names under that; the sign-in edge answers at `<label>.<app zone>`
//! (`zones.app`). Code that builds such a name, or asks whether a host is
//! one of ours, goes through here, so a second zone is a change to this
//! file and not to every caller. `scripts/garden/zone-gate.py` keeps new
//! `k2.dev` literals out of the rest of the Rust code.
//!
//! Nothing here reads settings or the network. The service addresses
//! below are the compiled-in defaults; the modules that use them keep
//! their own names for them and their own env overrides.

/// The zones that are ours in every brand: the start of [`ZONES`].
const OUR_ZONES: [&str; 2] = ["k2.dev", "k5.dev"];

/// Our first zone, k2.dev: the one the shared control plane's services
/// assume when a request names no zone (the cert broker's default; its
/// TURN modes serve it alone).
pub const FIRST_ZONE: &str = OUR_ZONES[0];

/// This brand's box zone and sign-in edge zone, in that order.
const BRAND_ZONES: [&str; 2] = [k2_brand::zones::LABEL, k2_brand::zones::APP];

/// `host` is `zone` or a name under it, bytes as given, in a `const`.
const fn is_or_under(host: &str, zone: &str) -> bool {
    let (h, z) = (host.as_bytes(), zone.as_bytes());
    if h.len() < z.len() {
        return false;
    }
    let off = h.len() - z.len();
    if off > 0 && h[off - 1] != b'.' {
        return false;
    }
    let mut i = 0;
    while i < z.len() {
        if h[off + i] != z[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Whether the brand zone at `at` in [`BRAND_ZONES`] is one of
/// [`OUR_ZONES`] or under one, or under a brand zone before it.
const fn covered(at: usize) -> bool {
    let z = BRAND_ZONES[at];
    let mut i = 0;
    while i < OUR_ZONES.len() {
        if is_or_under(z, OUR_ZONES[i]) {
            return true;
        }
        i += 1;
    }
    let mut j = 0;
    while j < at {
        if is_or_under(z, BRAND_ZONES[j]) {
            return true;
        }
        j += 1;
    }
    false
}

const fn zone_count() -> usize {
    let mut n = OUR_ZONES.len();
    let mut i = 0;
    while i < BRAND_ZONES.len() {
        if !covered(i) {
            n += 1;
        }
        i += 1;
    }
    n
}

const ZONE_COUNT: usize = zone_count();

const fn zone_list() -> [&'static str; ZONE_COUNT] {
    let mut out = [""; ZONE_COUNT];
    let mut n = 0;
    while n < OUR_ZONES.len() {
        out[n] = OUR_ZONES[n];
        n += 1;
    }
    let mut i = 0;
    while i < BRAND_ZONES.len() {
        if !covered(i) {
            out[n] = BRAND_ZONES[i];
            n += 1;
        }
        i += 1;
    }
    out
}

const ZONE_LIST: [&str; ZONE_COUNT] = zone_list();

/// Every zone whose names are ours: what [`in_zone`], [`under_zone`] and
/// [`label_of`] ask about. `k2.dev` and `k5.dev` in every brand, then the
/// brand's box zone and sign-in edge zone, each when it is not under one
/// before it (ours: the first two alone). A zone goes on this list before
/// anything is served under it, so that a name in it is never taken for
/// someone else's domain: `k5.dev` is here for that reason in every brand,
/// and brand k5's boxes answer under it (its `zones.label`).
///
/// Who should ask these: a check that REFUSES our own names (as a custom
/// domain, a mail domain, a name to issue a certificate for here). Those
/// fail closed when the list grows. Code that ACCEPTS a host because it
/// is ours (the Origin check, routing by host, a peer's address) uses
/// [`ZONE_SUFFIX`], the primary zone, until serving a second zone is
/// built on purpose: a longer list must never widen what is let in.
pub const ZONES: &[&str] = &ZONE_LIST;

/// The zone a box's own name is built under: what [`box_host`] uses. The
/// brand file's `zones.label`.
pub const PRIMARY_ZONE: &str = k2_brand::zones::LABEL;

/// The primary zone, under its older name.
pub const ZONE: &str = PRIMARY_ZONE;

/// The primary zone as a suffix, with its dot.
pub const ZONE_SUFFIX: &str = concat!(".", k2_brand::box_zone!());

/// The platform zone: the zone of the names our control plane gives a box
/// that may also bind a label of its own, and of the legacy tunnel
/// certificate. When the brand is ours, its box zone (`zones.label`):
/// `k2.dev` in brand k2, `k5.dev` in brand k5 (our second zone). None for
/// a brand that isn't ours, whose boxes always take their names from the
/// control plane (the names seam's per-zone path) and never bind a label.
pub const PLATFORM_ZONE: Option<&str> = if k2_brand::IS_OURS { Some(PRIMARY_ZONE) } else { None };

/// Whether `zone` is exactly one of [`OUR_ZONES`], in a `const`.
const fn is_one_of_ours(zone: &str) -> bool {
    let mut i = 0;
    while i < OUR_ZONES.len() {
        if zone.len() == OUR_ZONES[i].len() && is_or_under(zone, OUR_ZONES[i]) {
            return true;
        }
        i += 1;
    }
    false
}

// An our-brand box zone is one of our zones, never a name under one or
// anyone else's domain: it is the platform zone, and the legacy
// certificate path issues for it.
const _: () = assert!(
    !k2_brand::IS_OURS || is_one_of_ours(PRIMARY_ZONE),
    "an our-brand zones.label is k2.dev or k5.dev"
);

/// Whether two strings are the same bytes, in a `const`.
const fn same_str(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Our zone that is not this brand's box zone: `k5.dev` in brand k2,
/// `k2.dev` in brand k5. Read only in our brands.
const OTHER_OUR_ZONE: &str = if same_str(PRIMARY_ZONE, OUR_ZONES[0]) { OUR_ZONES[1] } else { OUR_ZONES[0] };

/// [`OTHER_OUR_ZONE`] with its dot.
const OTHER_OUR_ZONE_SUFFIX: &str = if same_str(PRIMARY_ZONE, OUR_ZONES[0]) { ".k5.dev" } else { ".k2.dev" };

const _: () = assert!(
    OTHER_OUR_ZONE_SUFFIX.len() == OTHER_OUR_ZONE.len() + 1 && is_or_under(OTHER_OUR_ZONE_SUFFIX, OTHER_OUR_ZONE)
);

const OUR_BOX_ZONES: [&str; 2] = [PRIMARY_ZONE, OTHER_OUR_ZONE];
const OUR_BOX_ZONE_SUFFIXES: [&str; 2] = [ZONE_SUFFIX, OTHER_OUR_ZONE_SUFFIX];
const PARTNER_BOX_ZONES: [&str; 1] = [PRIMARY_ZONE];
const PARTNER_BOX_ZONE_SUFFIXES: [&str; 1] = [ZONE_SUFFIX];

/// The zones a box's name may be under, this brand's box zone first. In
/// our brands both of ours (`k2.dev` and `k5.dev`): servers move between
/// them during the rename, and a K5 box upgraded from K2 keeps its k2.dev
/// names. In a brand that isn't ours, its own box zone alone.
pub const BOX_NAME_ZONES: &[&str] = if k2_brand::IS_OURS { &OUR_BOX_ZONES } else { &PARTNER_BOX_ZONES };

/// [`BOX_NAME_ZONES`] with their dots, in the same order.
pub const BOX_NAME_ZONE_SUFFIXES: &[&str] =
    if k2_brand::IS_OURS { &OUR_BOX_ZONE_SUFFIXES } else { &PARTNER_BOX_ZONE_SUFFIXES };

/// Our platform zones: in our brands both of ours, the brand's box zone
/// ([`PLATFORM_ZONE`]) first; none in a brand that isn't ours. A partner's
/// zone never is one.
pub const PLATFORM_ZONES: &[&str] = if k2_brand::IS_OURS { &OUR_BOX_ZONES } else { &[] };

/// Whether `zone` is one of [`PLATFORM_ZONES`]: k2.dev or k5.dev in our
/// brands (either brand), never in a brand that isn't ours. Asks whose a
/// box's names are (ours, or a provider's). The zone a box's own names are
/// under (its certificate, broker zone and TURN host) is
/// `k2_core::tunnel::names::box_platform_zone`: its held list's when that
/// is one of these, else [`PLATFORM_ZONE`].
pub fn is_platform_zone(zone: &str) -> bool {
    PLATFORM_ZONES.contains(&zone)
}

/// Whether `zone` is [`PLATFORM_ZONE`], the zone this build names its
/// boxes under: the one built names (`box_host`) use. Our other zone is
/// not: a box whose names are there has no built name that works, so its
/// names switch is on by itself (`names::mode_for`).
pub fn is_built_platform_zone(zone: &str) -> bool {
    PLATFORM_ZONE == Some(zone)
}

/// The suffix of the [`BOX_NAME_ZONES`] zone `host` ends with (ASCII
/// case-insensitive, dot included): `.k5.dev` for `x.K5.dev`. None when it
/// ends with none of them.
pub fn box_zone_suffix_of(host: &str) -> Option<&'static str> {
    BOX_NAME_ZONE_SUFFIXES.iter().copied().find(|z| strip_suffix_any_case(host, z).is_some())
}

/// `host` less `suffix` at its end, ASCII case-insensitive.
fn strip_suffix_any_case<'a>(host: &'a str, suffix: &str) -> Option<&'a str> {
    let at = host.len().checked_sub(suffix.len())?;
    (host.is_char_boundary(at) && host[at..].eq_ignore_ascii_case(suffix)).then(|| &host[..at])
}

/// A Connect host's bare label: `host` less its [`BOX_NAME_ZONES`] zone,
/// that zone taken off as many times as it is there, in any case
/// (`x.k5.dev.k5.dev` and `x.K5.DEV` are `x`), and the suffix that was
/// taken off, or this build's ([`ZONE_SUFFIX`]) when the host is under
/// none of them (then the label is the host as given).
pub fn split_box_label(host: &str) -> (&str, &'static str) {
    let Some(z) = box_zone_suffix_of(host) else {
        return (host, ZONE_SUFFIX);
    };
    let mut b = host;
    while let Some(rest) = strip_suffix_any_case(b, z) {
        b = rest;
    }
    (b, z)
}

/// The keys a Connect host's session token may be stored under, in order:
/// the host as given, then, for a host in this build's zone (or a bare
/// label), its bare label and the label in this build's zone; for a host
/// in our other zone, only the label in that zone. A bare key means this
/// build's zone alone, so a token never crosses zones: `x.k5.dev` never
/// reads (or forgets) the token saved for `x` or `x.k2.dev` in a K2 build.
pub fn token_host_keys(host: &str) -> Vec<String> {
    let (bare, z) = split_box_label(host);
    if z == ZONE_SUFFIX {
        vec![host.to_string(), bare.to_string(), format!("{bare}{z}")]
    } else {
        vec![host.to_string(), format!("{bare}{z}")]
    }
}

/// A paired server's label, the one identity it has in every one of
/// [`BOX_NAME_ZONES`]: `host` trimmed and lowercased, a box zone (typed
/// once or more) taken off, or a bare label as typed. In our brands `x`,
/// `x.k2.dev` and `x.K5.dev` are all `x`: a server's label is the same
/// server in both our zones (a K5 box that took over a K2 install lists
/// its peers in k5.dev while every saved address says k2.dev). In a brand
/// that isn't ours, its own zone alone. `None` for anything else (an IP, a
/// LAN `host:port`, a name in another zone, a URL) and for a label not in
/// Connect shape, so nothing outside our zones ever aliases. For matching
/// a typed address to a peer only: a saved token never crosses zones
/// ([`token_host_keys`]).
pub fn box_label_any_zone(host: &str) -> Option<String> {
    let mut h = host.trim().to_ascii_lowercase();
    if let Some(z) = box_zone_suffix_of(&h) {
        while let Some(rest) = strip_suffix_any_case(&h, z) {
            h = rest.to_string();
        }
    }
    let b = h.as_bytes();
    let shaped = !b.is_empty()
        && b.len() <= 63
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
        && b[0] != b'-'
        && b[b.len() - 1] != b'-';
    shaped.then_some(h)
}

/// Whether `a` and `b` name one server by its label in any of
/// [`BOX_NAME_ZONES`] ([`box_label_any_zone`]).
pub fn same_box_label(a: &str, b: &str) -> bool {
    matches!((box_label_any_zone(a), box_label_any_zone(b)), (Some(x), Some(y)) if x == y)
}

/// The nameservers that serve the brand's zones (`zones.nameservers`, two
/// or more): where a DNS-01 challenge is looked for first.
pub const NAMESERVERS: &[&str] = k2_brand::zones::NAMESERVERS;

/// [`NAMESERVERS`] in a sentence, short: `ns1/ns2.k2.dev` when each is one
/// label under the same parent, else [`nameservers_listed`].
pub fn nameservers_short() -> String {
    nameservers_short_of(NAMESERVERS)
}

/// [`NAMESERVERS`] in a sentence, each in full: `ns1.k2.dev and
/// ns2.k2.dev` (more: `a, b and c`).
pub fn nameservers_listed() -> String {
    nameservers_listed_of(NAMESERVERS)
}

fn nameservers_short_of(list: &[&str]) -> String {
    let split: Vec<(&str, &str)> = list.iter().filter_map(|ns| ns.split_once('.')).collect();
    let parent = split.first().map(|(_, p)| *p);
    match parent {
        Some(p) if split.len() == list.len() && split.iter().all(|(_, q)| *q == p) => {
            let firsts: Vec<&str> = split.iter().map(|(f, _)| *f).collect();
            format!("{}.{p}", firsts.join("/"))
        }
        _ => nameservers_listed_of(list),
    }
}

fn nameservers_listed_of(list: &[&str]) -> String {
    match list {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// One public key a signature names by its kid (`k2_brand::EdgeKey`).
pub use k2_brand::EdgeKey;

/// The sign-in edge's public keys (`zones.edge_keys`).
pub const EDGE_KEYS: &[EdgeKey] = k2_brand::zones::EDGE_KEYS;

/// The keys the shared control plane signs a first-owner claim with
/// (`control.claim_keys`): none in ours, and none means no claim door.
/// `k2_core::edge_attest::claim_keys` is the only reader.
pub const CLAIM_KEYS: &[EdgeKey] = k2_brand::control::CLAIM_KEYS;

/// The sign-in edge's zone (`zones.app`), where a password is typed.
pub const APP_ZONE: &str = k2_brand::zones::APP;

/// The brand's own extra reserved labels (`zones.reserved`: names it
/// already uses in its box zone): none in ours. `brand::label_is_reserved`
/// asks them with the control plane's list and rules.
pub const RESERVED_EXTRAS: &[&str] = k2_brand::zones::RESERVED;

/// `<label>.<zone>`: the label under the primary zone. The label is used
/// as given: no trimming, no case change, and a label that already
/// carries the zone gets it again.
pub fn box_host(label: impl std::fmt::Display) -> String {
    format!("{label}{ZONE_SUFFIX}")
}

/// `<label>.<app zone>`: the label's sign-in edge host, the label used as
/// [`box_host`] uses it.
pub fn app_host(label: impl std::fmt::Display) -> String {
    format!("{label}{WEB_APP_HOST_SUFFIX}")
}

/// `turn-<label>.<zone>`: the label's TURN host.
pub fn turn_host(label: impl std::fmt::Display) -> String {
    format!("turn-{label}{ZONE_SUFFIX}")
}

/// `voice.<label>.<zone>`: the label's voice host, a name under the box's
/// own.
pub fn voice_host(label: impl std::fmt::Display) -> String {
    format!("voice.{label}{ZONE_SUFFIX}")
}

/// What is left of `host` when the dot and name of one of our zones is
/// taken off its end: `acme` for `acme.k2.dev`, `app.acme` for
/// `app.acme.k2.dev`. `None` when the host is not under a zone of ours
/// (the bare zone itself is not under it). Compares bytes as given: a
/// caller that wants any case lowers the host first.
pub fn label_of(host: &str) -> Option<&str> {
    ZONES.iter().find_map(|zone| host.strip_suffix(zone).and_then(|rest| rest.strip_suffix('.')))
}

/// Whether `host` is a name under one of our zones (not the bare zone).
pub fn under_zone(host: &str) -> bool {
    label_of(host).is_some()
}

/// Whether `host` is k2.dev or k5.dev, or a name under one: our own two
/// zones alone, never a brand's zone of its own (which [`in_zone`] also
/// holds). For a brand that isn't ours, a host here is never its own.
/// Bytes as given: a caller that wants any case lowers the host first.
pub fn in_our_zones(host: &str) -> bool {
    OUR_ZONES.iter().any(|z| is_or_under(host, z))
}

/// Whether `host` is one of our zones or a name under one. Compares
/// bytes as given: a caller that wants any case lowers the host first.
pub fn in_zone(host: &str) -> bool {
    ZONES.contains(&host) || under_zone(host)
}

// ── K2's own services ────────────────────────────────────────────────
// These are fixed hosts, not names under a box's label. They do not
// follow ZONE: if boxes ever answer under a second zone, these stay.
// The control endpoints come from the brand file's [control] table, which
// is ours unless a brand sets its own (the test below spells them out);
// the rest from its feeds and links, where none turns the service off.

/// The default relay a tunnel dials.
pub const RELAY_HOST: &str = k2_brand::control::RELAY_HOST;
/// The list of relays (K2 Web serves it).
pub const RELAY_LIST_URL: &str = k2_brand::control::RELAY_LIST;
/// K2 Connect's control plane.
pub const CONNECT_BASE: &str = k2_brand::control::CONNECT;
/// The certificate broker's endpoint.
pub const CERT_BROKER_URL: &str = k2_brand::control::CERT;
/// The push gateway.
pub const PUSH_GATEWAY_URL: &str = k2_brand::control::PUSH;
/// The download host for App updates (`feeds.app_updates`). None: the
/// brand hosts no App updates.
pub const DL_BASE: Option<&str> = k2_brand::feeds::APP_UPDATES;
/// Where product feedback is sent (`links.feedback`). None: the brand
/// takes no product feedback.
pub const FEEDBACK_ENDPOINT: Option<&str> = k2_brand::links::FEEDBACK;
/// The website's API base (`/api/dns/*` lives there).
pub const WEB_API_BASE: &str = k2_brand::control::WEB_API;
/// Where a person upgrades their plan (`links.dashboard`). None: the
/// brand has no dashboard, and a hint names none.
pub const DASHBOARD_URL: Option<&str> = k2_brand::links::DASHBOARD;

/// The certificate broker's host, for text: [`CERT_BROKER_URL`] less its
/// scheme and path (`cert.k2.dev` in ours).
pub fn cert_broker_host() -> &'static str {
    let rest = CERT_BROKER_URL.split_once("://").map_or(CERT_BROKER_URL, |(_, r)| r);
    rest.split(['/', ':']).next().unwrap_or(rest)
}

/// A hint's link to the dashboard: `before`, [`DASHBOARD_URL`] and `after`,
/// or nothing when the brand has no dashboard (the hint then names none).
pub fn dashboard_link(before: &str, after: &str) -> String {
    DASHBOARD_URL.map(|u| format!("{before}{u}{after}")).unwrap_or_default()
}
/// The account database bases (`control.account_db`): the first is the
/// default account server, and the relay list may serve only these
/// (`account_db::ALLOWED_SERVED`). Exact origins. Ours: the Supabase
/// project, then db.k5.dev and db.k2.dev; none in a brand that lists none.
pub const ACCOUNT_DB: &[&str] = k2_brand::control::ACCOUNT_DB;
/// Their public anon key (`control.account_db_anon_key`), sent as `apikey`.
/// None (a brand that names none): no apikey is sent.
pub const ACCOUNT_DB_ANON_KEY: Option<&str> = k2_brand::control::ACCOUNT_DB_ANON_KEY;
/// What an App's edge-terminated web host ends with (`<sub>.<app zone>`).
pub const WEB_APP_HOST_SUFFIX: &str = concat!(".", k2_brand::app_zone!());

/// Whether `host` (lowercase, port stripped) names a sign-in edge: it holds
/// this brand's [`WEB_APP_HOST_SUFFIX`] or `.app.<zone>` for any zone a
/// box's name may be under ([`BOX_NAME_ZONES`]): a K5 box that kept its
/// k2.dev name is reached through `<label>.app.k2.dev`. For the web
/// client's markers and refusals: it only ever makes a request count as
/// the web client, never lets one in.
pub fn mentions_web_app_zone(host: &str) -> bool {
    host.contains(WEB_APP_HOST_SUFFIX) || BOX_NAME_ZONES.iter().any(|z| host.contains(&format!(".app.{z}")))
}

// ── The twins of the control endpoints ─────────────────────────────
// The same service under our other zone: the same paths, auth and
// answers. A brand whose control endpoints are on k2.dev (brand k2) has
// k5.dev twins; one whose endpoints are on k5.dev (brand k5) has k2.dev
// twins, its way back while k2.dev still serves them. They are tried only
// after the endpoint in use fails to connect (or answers a redirect),
// only when that endpoint is the compiled-in one (an override is used
// alone, as before), and only as [`twins_to_try`] says: a k5.dev twin with
// the control-host fallback switch on (`k2_core::control_hosts`); a
// k2.dev twin with no switch until [`K2_DEV_TRUST_ENDS_UNIX`], and never
// after it. A brand that isn't ours has no twins: its control endpoints
// are its own. Box names do not move: [`PRIMARY_ZONE`] stays.

/// Whether this build's brand is ours (k2 or k5): only ours has twins.
const OURS: bool = k2_brand::IS_OURS;

/// Whether this build's control endpoints are on k5.dev (brand k5's
/// `[control]`): then its twins are the k2.dev ones.
const CONTROL_IN_K5: bool = OURS && is_or_under(RELAY_HOST, OUR_ZONES[1]);

/// When our builds stop trusting k2.dev for machine calls: 2027-04-15
/// 00:00 UTC, about five weeks before the name lapses (registry expiry
/// 2027-05-24). From then on a k2.dev twin is never tried, and a relay
/// list may no longer name a k2.dev account database
/// (`account_db::served_allowed`), so an updated box sends no token to
/// k2.dev whoever holds the name.
pub const K2_DEV_TRUST_ENDS_UNIX: i64 = 1_807_747_200;

/// Whether k2.dev is still trusted for machine calls at `now_unix`.
pub fn k2_dev_trusted_at(now_unix: i64) -> bool {
    now_unix < K2_DEV_TRUST_ENDS_UNIX
}

/// [`k2_dev_trusted_at`] now (this computer's clock, [`unix_now`]).
pub fn k2_dev_trusted_now() -> bool {
    k2_dev_trusted_at(unix_now())
}

/// Overrides the clock [`unix_now`] reads, in debug builds only (tests):
/// seconds since the epoch. A release build never reads it.
pub const NOW_ENV: &str = "K2_TEST_NOW_UNIX";

/// This computer's clock in seconds since the epoch, as the k2.dev trust
/// end reads it. A clock that reads before the epoch (or can't be read)
/// is `i64::MAX`: past every cutoff, so k2.dev is never trusted on a
/// broken clock (fails closed). Debug builds take [`NOW_ENV`] first.
pub fn unix_now() -> i64 {
    if cfg!(debug_assertions) {
        if let Some(t) = std::env::var(NOW_ENV).ok().and_then(|v| v.trim().parse::<i64>().ok()) {
            return t;
        }
    }
    unix_now_from(std::time::SystemTime::now())
}

/// [`unix_now`] for a given clock reading.
pub fn unix_now_from(now: std::time::SystemTime) -> i64 {
    now.duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(i64::MAX)
}

/// Whether `url_or_host` (an `https://[user@]host[:port][/path]` URL or a
/// bare host, a trailing `.` allowed) is k2.dev or a name under it, in any
/// case.
pub fn names_k2_dev(url_or_host: &str) -> bool {
    let rest = url_or_host.split_once("://").map_or(url_or_host, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = authority.split(':').next().unwrap_or(authority).trim_end_matches('.').to_ascii_lowercase();
    is_or_under(&host, FIRST_ZONE)
}

/// K2 Connect's control plane, after [`CONNECT_BASE`].
pub const CONNECT_FALLBACKS: &[&str] = if !OURS {
    &[]
} else if CONTROL_IN_K5 {
    &["https://connect.k2.dev"]
} else {
    &["https://connect.k5.dev"]
};
/// The certificate broker's endpoint, after [`CERT_BROKER_URL`].
pub const CERT_BROKER_FALLBACKS: &[&str] = if !OURS {
    &[]
} else if CONTROL_IN_K5 {
    &["https://cert.k2.dev/cert"]
} else {
    &["https://cert.k5.dev/cert"]
};
/// The push gateway, after [`PUSH_GATEWAY_URL`].
pub const PUSH_GATEWAY_FALLBACKS: &[&str] = if !OURS {
    &[]
} else if CONTROL_IN_K5 {
    &["https://push.k2.dev"]
} else {
    &["https://push.k5.dev"]
};
/// The default relay, after [`RELAY_HOST`] (the same port).
pub const RELAY_HOST_FALLBACKS: &[&str] = if !OURS {
    &[]
} else if CONTROL_IN_K5 {
    &["relay.k2.dev"]
} else {
    &["relay.k5.dev"]
};
/// The list of relays, after [`RELAY_LIST_URL`].
pub const RELAY_LIST_FALLBACKS: &[&str] = if !OURS {
    &[]
} else if CONTROL_IN_K5 {
    &["https://k2.dev/api/tunnel/relays"]
} else {
    &["https://k5.dev/api/tunnel/relays"]
};
/// The website's API base (`/api/dns/*`, `/api/postal/v1`), after
/// [`WEB_API_BASE`].
pub const WEB_API_FALLBACKS: &[&str] = if !OURS {
    &[]
} else if CONTROL_IN_K5 {
    &["https://k2.dev"]
} else {
    &["https://k5.dev"]
};

/// Which of `fallbacks` may be tried at `now_unix`, in order: a twin
/// under k2.dev with no switch while k2.dev is trusted
/// ([`k2_dev_trusted_at`]) and never after; any other twin only with
/// `switch_on`.
pub fn twins_to_try<'a>(fallbacks: &[&'a str], switch_on: bool, now_unix: i64) -> Vec<&'a str> {
    fallbacks
        .iter()
        .copied()
        .filter(|t| if names_k2_dev(t) { k2_dev_trusted_at(now_unix) } else { switch_on })
        .collect()
}

/// The endpoints to try, in order. `endpoint` is the one in use (an
/// override, or the compiled-in `default`); a `/` at its end is ignored
/// when the two are compared. An endpoint that isn't `default`:
/// `[endpoint]` alone, as before. The default: `endpoint`, then each of
/// `fallbacks` that [`twins_to_try`] allows now.
pub fn in_order(endpoint: &str, default: &str, fallbacks: &[&str], switch_on: bool) -> Vec<String> {
    in_order_at(endpoint, default, fallbacks, switch_on, unix_now())
}

/// [`in_order`] as of `now_unix`.
pub fn in_order_at(endpoint: &str, default: &str, fallbacks: &[&str], switch_on: bool, now_unix: i64) -> Vec<String> {
    let mut out = vec![endpoint.to_string()];
    if endpoint.trim_end_matches('/') == default.trim_end_matches('/') {
        out.extend(twins_to_try(fallbacks, switch_on, now_unix).into_iter().map(str::to_string));
    }
    out
}

// Every test holds in any brand: the relations always, the literal values
// only when the build is brand k2 (`BRAND_ID == "k2"`). The host golden
// (tests/brand_hosts.rs) holds each brand's values.
#[cfg(test)]
mod tests {
    use super::*;

    /// Whether this is brand k2, the default build.
    fn k2() -> bool {
        k2_brand::BRAND_ID == "k2"
    }

    #[test]
    fn the_zone_and_its_suffix_agree() {
        assert_eq!(ZONE, PRIMARY_ZONE);
        assert_eq!(PRIMARY_ZONE, k2_brand::zones::LABEL);
        assert_eq!(ZONE_SUFFIX, format!(".{ZONE}"));
        assert_eq!(APP_ZONE, k2_brand::zones::APP);
        assert_eq!(WEB_APP_HOST_SUFFIX, format!(".{APP_ZONE}"));
        assert_ne!(APP_ZONE, ZONE, "the sign-in edge's zone is its own");
        if k2() {
            assert_eq!(ZONE, "k2.dev");
            assert_eq!(ZONE_SUFFIX, ".k2.dev");
            assert_eq!(WEB_APP_HOST_SUFFIX, ".app.k2.dev");
        }
    }

    /// k2.dev and k5.dev are ours in every brand, first; the brand's own
    /// zones follow when they are not under them. Names are built under
    /// the brand's box zone. Adding a zone to ZONES changes what counts as
    /// ours and nothing about how a box's name is built.
    #[test]
    fn the_zones_are_ours_then_the_brands_and_names_are_built_under_its_box_zone() {
        assert_eq!(&ZONES[..2], &["k2.dev", "k5.dev"]);
        for z in [PRIMARY_ZONE, APP_ZONE] {
            assert!(in_zone(z), "{z} is a zone of ours");
            let listed = ZONES.contains(&z);
            let under = ZONES.iter().any(|o| *o != z && z.ends_with(&format!(".{o}")));
            assert!(listed != under, "{z}: listed once, or under a listed zone, not both");
        }
        for (i, z) in ZONES.iter().enumerate() {
            assert!(!ZONES[..i].contains(z), "{z} is listed twice");
        }
        assert_eq!(box_host("acme"), format!("acme.{PRIMARY_ZONE}"));
        if k2_brand::IS_OURS {
            assert_eq!(ZONES, &["k2.dev", "k5.dev"]);
        }
        if k2() {
            assert_eq!(PRIMARY_ZONE, "k2.dev");
            assert_eq!(ZONES[0], PRIMARY_ZONE);
            assert_eq!(box_host("acme"), "acme.k2.dev");
        }
    }

    /// The nameservers in a sentence: one parent gives the short form, and
    /// ours read as before.
    #[test]
    fn the_nameservers_read_short_when_they_share_a_parent() {
        assert_eq!(nameservers_short_of(&["ns1.k2.dev", "ns2.k2.dev"]), "ns1/ns2.k2.dev");
        assert_eq!(nameservers_short_of(&["ns1.k5.dev", "ns2.k5.dev"]), "ns1/ns2.k5.dev");
        assert_eq!(nameservers_short_of(&["a.x.example", "b.y.example"]), "a.x.example and b.y.example");
        assert_eq!(nameservers_listed_of(&["ns1.k2.dev", "ns2.k2.dev"]), "ns1.k2.dev and ns2.k2.dev");
        assert_eq!(nameservers_listed_of(&["a.example", "b.example", "c.example"]), "a.example, b.example and c.example");
        assert_eq!(nameservers_short(), nameservers_short_of(NAMESERVERS));
        if k2() {
            assert_eq!(nameservers_short(), "ns1/ns2.k2.dev");
            assert_eq!(nameservers_listed(), "ns1.k2.dev and ns2.k2.dev");
        }
    }

    /// The const helper's rule is `strip_suffix` with a dot before it, or
    /// the zone itself.
    #[test]
    fn is_or_under_is_the_zone_or_a_dotted_name_under_it() {
        for (host, zone, want) in [
            ("k2.dev", "k2.dev", true),
            ("app.k2.dev", "k2.dev", true),
            ("x.app.k2.dev", "k2.dev", true),
            ("notk2.dev", "k2.dev", false),
            ("k2.dev.example", "k2.dev", false),
            ("2.dev", "k2.dev", false),
            ("app.desk.example.invalid", "box.desk.example.invalid", false),
            ("", "k2.dev", false),
        ] {
            assert_eq!(is_or_under(host, zone), want, "{host} {zone}");
        }
    }

    /// Ours has both of our zones as platform zones, its box zone first
    /// (k2.dev then k5.dev in brand k2, k5.dev then k2.dev in brand k5); the
    /// built platform zone is the box zone alone. A brand that isn't ours
    /// has none, so no zone is ever its platform zone, its own included.
    #[test]
    fn brand_rule_both_of_our_zones_are_platform_zones_in_ours_and_none_in_a_partner_s() {
        if k2_brand::IS_OURS {
            assert_eq!(PLATFORM_ZONE, Some(PRIMARY_ZONE));
            assert!(OUR_ZONES.contains(&PRIMARY_ZONE), "{PRIMARY_ZONE}");
            assert_eq!(PLATFORM_ZONES.len(), 2);
            assert_eq!(PLATFORM_ZONES[0], PRIMARY_ZONE, "this brand's zone first");
            for z in OUR_ZONES {
                assert!(is_platform_zone(z), "{z}: both of ours");
                assert!(PLATFORM_ZONES.contains(&z));
            }
            assert!(is_built_platform_zone(PRIMARY_ZONE));
            for z in OUR_ZONES.iter().filter(|z| **z != PRIMARY_ZONE) {
                assert!(!is_built_platform_zone(z), "{z}: names are built under the box zone alone");
            }
            assert_eq!(BOX_NAME_ZONES, PLATFORM_ZONES);
        } else {
            assert_eq!(PLATFORM_ZONE, None);
            assert!(PLATFORM_ZONES.is_empty());
            for z in ZONES {
                assert!(!is_platform_zone(z), "{z}");
                assert!(!is_built_platform_zone(z), "{z}");
            }
            assert_eq!(BOX_NAME_ZONES, &[PRIMARY_ZONE]);
        }
        for z in ["partner.example", "k2.dev.example", "app.k2.dev", "app.k5.dev", "", APP_ZONE] {
            assert!(!is_platform_zone(z), "{z:?} is never a platform zone");
            assert!(!is_built_platform_zone(z), "{z:?}");
        }
        for (z, s) in BOX_NAME_ZONES.iter().zip(BOX_NAME_ZONE_SUFFIXES) {
            assert_eq!(*s, format!(".{z}"));
        }
        match k2_brand::BRAND_ID {
            "k2" => {
                assert_eq!(PLATFORM_ZONES, &["k2.dev", "k5.dev"]);
                assert_eq!(PLATFORM_ZONE, Some("k2.dev"));
                assert!(is_platform_zone("k5.dev"), "a k2 box takes k5.dev names as ours");
            }
            "k5" => {
                assert_eq!(PLATFORM_ZONES, &["k5.dev", "k2.dev"]);
                assert_eq!(PLATFORM_ZONE, Some("k5.dev"));
                assert!(is_platform_zone("k2.dev"), "a K5 box upgraded from K2 keeps its k2.dev names as ours");
            }
            "xy" => assert!(!is_platform_zone("box.desk.example.invalid"), "a partner's own zone is never a platform zone"),
            _ => {}
        }
    }

    /// A Connect host's bare label and token keys: each of this build's box
    /// zones is taken off (doubled too, either case); a bare label keeps
    /// this build's zone. Brand k2 reads a k2.dev host as it always did.
    #[test]
    fn brand_rule_a_host_s_bare_label_drops_whichever_box_zone_it_is_under() {
        for (z, s) in BOX_NAME_ZONES.iter().zip(BOX_NAME_ZONE_SUFFIXES) {
            let up = s.to_uppercase();
            assert_eq!(box_zone_suffix_of(&format!("x.{z}")), Some(*s));
            assert_eq!(split_box_label(&format!("x.{z}")), ("x", *s));
            assert_eq!(split_box_label(&format!("x{s}{s}{s}")), ("x", *s), "doubled {z}");
            assert_eq!(split_box_label(&format!("x{up}")), ("x", *s), "upper {z}");
            let keys = token_host_keys(&format!("x.{z}"));
            if *s == ZONE_SUFFIX {
                assert_eq!(keys, [format!("x.{z}"), "x".to_string(), format!("x.{z}")]);
            } else {
                assert_eq!(keys, [format!("x.{z}"), format!("x.{z}")], "{z}: never the bare (this zone's) key");
            }
        }
        assert_eq!(split_box_label("x"), ("x", ZONE_SUFFIX));
        assert_eq!(token_host_keys("x"), ["x".to_string(), "x".into(), format!("x{ZONE_SUFFIX}")]);
        assert_eq!(split_box_label("x.example.com"), ("x.example.com", ZONE_SUFFIX));
        assert_eq!(box_zone_suffix_of("xk2.dev"), None, "a dot before the zone");
        assert_eq!(box_zone_suffix_of(""), None);
        match k2_brand::BRAND_ID {
            "k2" => {
                assert_eq!(token_host_keys("cyberdyne.k2.dev"), ["cyberdyne.k2.dev", "cyberdyne", "cyberdyne.k2.dev"]);
                assert_eq!(token_host_keys("cyberdyne"), ["cyberdyne", "cyberdyne", "cyberdyne.k2.dev"]);
                assert_eq!(token_host_keys("cyberdyne.k5.dev"), ["cyberdyne.k5.dev", "cyberdyne.k5.dev"]);
                assert_eq!(token_host_keys("CYBERDYNE.K5.DEV.k5.dev"), ["CYBERDYNE.K5.DEV.k5.dev", "CYBERDYNE.k5.dev"]);
            }
            "k5" => {
                assert_eq!(token_host_keys("cyberdyne.k5.dev"), ["cyberdyne.k5.dev", "cyberdyne", "cyberdyne.k5.dev"]);
                assert_eq!(token_host_keys("cyberdyne"), ["cyberdyne", "cyberdyne", "cyberdyne.k5.dev"]);
                assert_eq!(token_host_keys("cyberdyne.k2.dev"), ["cyberdyne.k2.dev", "cyberdyne.k2.dev"]);
            }
            "xy" => {
                assert_eq!(split_box_label("x.k2.dev"), ("x.k2.dev", ".box.desk.example.invalid"), "ours are not a partner's");
                assert_eq!(split_box_label("x.box.desk.example.invalid"), ("x", ".box.desk.example.invalid"));
            }
            _ => {}
        }
    }

    /// A server's label is one identity in every box zone of the brand: in
    /// ours `peer`, `peer.k2.dev` and `peer.k5.dev` (any case, doubled) are
    /// one server; another label, an IP, a LAN `host:port`, a URL or a
    /// name in another zone never is. A brand that isn't ours aliases only
    /// its own zone with the bare label, never ours.
    #[test]
    fn brand_rule_a_server_label_is_one_identity_in_every_box_zone() {
        for z in BOX_NAME_ZONES {
            assert_eq!(box_label_any_zone(&format!("peer.{z}")).as_deref(), Some("peer"), "{z}");
            assert_eq!(box_label_any_zone(&format!(" PEER.{z}.{z} ")).as_deref(), Some("peer"), "{z}");
            assert!(same_box_label(&format!("peer.{z}"), "peer"), "{z}");
            assert!(!same_box_label(&format!("peer.{z}"), &format!("other.{z}")), "{z}");
            for y in BOX_NAME_ZONES {
                assert!(same_box_label(&format!("peer.{z}"), &format!("peer.{y}")), "{z} {y}");
            }
        }
        assert_eq!(box_label_any_zone("peer").as_deref(), Some("peer"));
        for h in ["", "-peer", "peer.example.com", "10.0.0.5", "box:8443", "https://peer.example", "a.b.c"] {
            assert_eq!(box_label_any_zone(h), None, "{h:?}");
        }
        assert!(!same_box_label("", ""), "nothing is no label");
        let ours = ["k2.dev", "k5.dev"];
        if k2_brand::IS_OURS {
            for z in ours {
                assert_eq!(box_label_any_zone(&format!("peer.{z}")).as_deref(), Some("peer"), "{z}");
            }
            assert!(same_box_label("peer.k2.dev", "peer.k5.dev"));
            assert!(same_box_label("peer.K5.DEV", "peer.k2.dev.k2.dev"));
            assert!(!same_box_label("peer.k2.dev", "other.k5.dev"));
        } else {
            for z in ours {
                assert_eq!(box_label_any_zone(&format!("peer.{z}")), None, "{z}: not a partner's zone");
                assert!(!same_box_label(&format!("peer.{z}"), "peer"), "{z}");
            }
            assert!(!same_box_label("peer.k2.dev", "peer.k5.dev"));
        }
    }

    /// Our two zones alone, in every brand: a brand's own zone is not one.
    #[test]
    fn in_our_zones_is_k2_dev_and_k5_dev_alone() {
        for yes in ["k2.dev", "acme.k2.dev", "acme.app.k2.dev", "k5.dev", "acme.k5.dev", "acme.app.k5.dev"] {
            assert!(in_our_zones(yes), "{yes}");
        }
        for no in ["notk2.dev", "k5.dev.example", "box.desk.example.invalid", "acme.box.desk.example.invalid", ""] {
            assert!(!in_our_zones(no), "{no}");
        }
        if !k2_brand::IS_OURS {
            assert!(!in_our_zones(&box_host("acme")), "a partner's own box name is not ours");
            assert!(in_zone(&box_host("acme")), "though in_zone holds its zone for refusals");
        }
    }

    /// The const check behind the compile-time guard: exactly one of our
    /// zones, never a name under one, a longer name or someone else's.
    #[test]
    fn is_one_of_ours_is_exactly_k2_dev_or_k5_dev() {
        assert!(is_one_of_ours("k2.dev") && is_one_of_ours("k5.dev"));
        for no in ["app.k2.dev", "box.k5.dev", "notk2.dev", "k2.dev.example", "k5.devx", "desk.example.invalid", ""] {
            assert!(!is_one_of_ours(no), "{no}");
        }
    }

    /// Brand k5 (our second zone): a box is named, served and certified
    /// under k5.dev, and signs in through its own edge at app.k5.dev.
    #[test]
    fn brand_k5_names_its_boxes_under_k5_dev() {
        if k2_brand::BRAND_ID != "k5" {
            return;
        }
        assert_eq!(PRIMARY_ZONE, "k5.dev");
        assert_eq!(ZONE_SUFFIX, ".k5.dev");
        assert_eq!(box_host("acme"), "acme.k5.dev");
        assert_eq!(turn_host("acme"), "turn-acme.k5.dev");
        assert_eq!(voice_host("acme"), "voice.acme.k5.dev");
        assert_eq!(APP_ZONE, "app.k5.dev");
        assert_eq!(app_host("acme"), "acme.app.k5.dev");
        assert_eq!(ZONES, &["k2.dev", "k5.dev"]);
        assert!(EDGE_KEYS.iter().all(|k| !k.kid.starts_with("k2-edge-")), "never K2's edge key: {EDGE_KEYS:?}");
    }

    /// The derived hosts, built from the zones.
    #[test]
    fn the_label_s_hosts_are_built_from_the_zones() {
        assert_eq!(app_host("acme"), format!("acme.{APP_ZONE}"));
        assert_eq!(turn_host("acme"), format!("turn-acme.{PRIMARY_ZONE}"));
        assert_eq!(voice_host("acme"), format!("voice.acme.{PRIMARY_ZONE}"));
        assert_eq!(NAMESERVERS, k2_brand::zones::NAMESERVERS);
        assert!(NAMESERVERS.len() >= 2);
        if k2() {
            assert_eq!(app_host("acme"), "acme.app.k2.dev");
            assert_eq!(turn_host("acme"), "turn-acme.k2.dev");
            assert_eq!(voice_host("acme"), "voice.acme.k2.dev");
            assert_eq!(NAMESERVERS, &["ns1.k2.dev", "ns2.k2.dev"]);
        }
    }

    /// A k5.dev name is ours for the checks that refuse our own names.
    #[test]
    fn k5_dev_names_are_in_a_zone_of_ours() {
        assert!(in_zone("k5.dev"));
        assert!(in_zone("acme.k5.dev"));
        assert!(in_zone("app.acme.k5.dev"));
        assert!(under_zone("acme.k5.dev"));
        assert!(!under_zone("k5.dev"), "the bare zone is not under itself");
        assert_eq!(label_of("acme.k5.dev"), Some("acme"));
        assert_eq!(label_of("app.acme.k5.dev"), Some("app.acme"));
        assert_eq!(label_of("k5.dev"), None);
        assert!(!in_zone("notk5.dev"), "a name that only ends in the letters is not in the zone");
        assert!(!in_zone("k5.dev.example.com"));
        assert!(!in_zone("ACME.K5.DEV"), "bytes as given: the caller lowers first");
        assert!(!in_zone("acme.k5.dev."), "a trailing dot is the caller's to trim");
    }

    /// The brand's own zones are ours too, for the same checks.
    #[test]
    fn the_brand_s_zones_are_in_a_zone_of_ours() {
        for z in [PRIMARY_ZONE, APP_ZONE] {
            assert!(in_zone(z), "{z}");
            assert!(in_zone(&format!("acme.{z}")), "{z}");
            assert!(!in_zone(&format!("{z}x")), "{z}: a name that only starts with the letters");
            assert!(!in_zone(&format!("{z}.example.com")), "{z}");
        }
        assert_eq!(label_of(&box_host("acme")), Some("acme"));
        assert_eq!(label_of(&box_host("app.acme")), Some("app.acme"));
    }

    /// For a name that does not end in k5.dev or a brand zone, label_of is
    /// `strip_suffix(".k2.dev")`, case for case.
    #[test]
    fn label_of_takes_the_zone_off_the_end() {
        for host in [
            "acme.k2.dev", "app.acme.k2.dev", "k2.dev", ".k2.dev", "notk2.dev", "k2.dev.example.com",
            "ACME.K2.DEV", "acme.k2.dev.k2.dev", "acme.k2.dev.", "", "acme", "10.0.0.5:38471.k2.dev",
        ] {
            assert_eq!(label_of(host), host.strip_suffix(".k2.dev"), "{host}");
            assert_eq!(under_zone(host), host.ends_with(".k2.dev"), "{host}");
            assert_eq!(in_zone(host), host == "k2.dev" || host.ends_with(".k2.dev"), "{host}");
        }
        assert_eq!(label_of("acme.k2.dev"), Some("acme"));
        assert_eq!(label_of("app.acme.k2.dev"), Some("app.acme"));
        assert_eq!(label_of("k2.dev"), None);
        assert_eq!(label_of("notk2.dev"), None);
    }

    /// The service addresses are the brand file's, in any brand.
    #[test]
    fn the_service_addresses_are_the_brand_file_s() {
        assert_eq!(RELAY_HOST, k2_brand::control::RELAY_HOST);
        assert_eq!(RELAY_LIST_URL, k2_brand::control::RELAY_LIST);
        assert_eq!(CONNECT_BASE, k2_brand::control::CONNECT);
        assert_eq!(CERT_BROKER_URL, k2_brand::control::CERT);
        assert_eq!(PUSH_GATEWAY_URL, k2_brand::control::PUSH);
        assert_eq!(WEB_API_BASE, k2_brand::control::WEB_API);
        assert_eq!(DL_BASE, k2_brand::feeds::APP_UPDATES);
        assert_eq!(FEEDBACK_ENDPOINT, k2_brand::links::FEEDBACK);
        assert_eq!(DASHBOARD_URL, k2_brand::links::DASHBOARD);
    }

    /// The compiled-in service addresses of brand k2, spelled out: a
    /// change to one of them is a change every running daemon makes on its
    /// next update.
    #[test]
    fn the_service_addresses_are_what_they_were() {
        assert!(CERT_BROKER_URL.contains(cert_broker_host()) && !cert_broker_host().contains('/'));
        if !k2() {
            return;
        }
        assert_eq!(cert_broker_host(), "cert.k2.dev");
        assert_eq!(RELAY_HOST, "relay.k2.dev");
        assert_eq!(RELAY_LIST_URL, "https://k2.dev/api/tunnel/relays");
        assert_eq!(CONNECT_BASE, "https://connect.k2.dev");
        assert_eq!(CERT_BROKER_URL, "https://cert.k2.dev/cert");
        assert_eq!(PUSH_GATEWAY_URL, "https://push.k2.dev");
        assert_eq!(DL_BASE, Some("https://dl.k2.dev"));
        assert_eq!(FEEDBACK_ENDPOINT, Some("https://feedback.akzm.k2.dev"));
        assert_eq!(WEB_API_BASE, "https://k2.dev");
        assert_eq!(DASHBOARD_URL, Some("https://k2.dev/dashboard"));
        assert_eq!(WEB_APP_HOST_SUFFIX, ".app.k2.dev");
        assert_eq!(dashboard_link(": see ", "."), ": see https://k2.dev/dashboard.");
    }

    /// The dashboard link is the URL between its words, or nothing at all.
    #[test]
    fn a_hint_s_dashboard_link_is_dropped_when_there_is_none() {
        match DASHBOARD_URL {
            Some(u) => assert_eq!(dashboard_link(" (", ")"), format!(" ({u})")),
            None => assert_eq!(dashboard_link(" (", ")"), ""),
        }
        if k2_brand::BRAND_ID == "xy" {
            assert_eq!(DASHBOARD_URL, None, "brand/xy has no dashboard");
        }
    }

    /// The twins, spelled out for ours: the other of our zones, each tried
    /// after the endpoint in use, never before it. Brand k2's are on
    /// k5.dev; brand k5's control endpoints are on k5.dev and its twins on
    /// k2.dev. A brand that isn't ours has none.
    #[test]
    fn the_twins_are_the_other_zone_and_come_after() {
        let all = [
            CONNECT_FALLBACKS,
            CERT_BROKER_FALLBACKS,
            PUSH_GATEWAY_FALLBACKS,
            RELAY_HOST_FALLBACKS,
            RELAY_LIST_FALLBACKS,
            WEB_API_FALLBACKS,
        ];
        if !k2_brand::IS_OURS {
            assert!(all.iter().all(|f| f.is_empty()), "a brand that isn't ours has no twins: {all:?}");
            return;
        }
        let (zone, twin) = if CONTROL_IN_K5 { ("k5.dev", "k2.dev") } else { ("k2.dev", "k5.dev") };
        let pairs = [
            (CONNECT_BASE, CONNECT_FALLBACKS, format!("https://connect.{zone}"), format!("https://connect.{twin}")),
            (CERT_BROKER_URL, CERT_BROKER_FALLBACKS, format!("https://cert.{zone}/cert"), format!("https://cert.{twin}/cert")),
            (PUSH_GATEWAY_URL, PUSH_GATEWAY_FALLBACKS, format!("https://push.{zone}"), format!("https://push.{twin}")),
            (RELAY_HOST, RELAY_HOST_FALLBACKS, format!("relay.{zone}"), format!("relay.{twin}")),
            (RELAY_LIST_URL, RELAY_LIST_FALLBACKS, format!("https://{zone}/api/tunnel/relays"), format!("https://{twin}/api/tunnel/relays")),
            (WEB_API_BASE, WEB_API_FALLBACKS, format!("https://{zone}"), format!("https://{twin}")),
        ];
        for (ep, twins, want_ep, want_twin) in pairs {
            assert_eq!(ep, want_ep);
            assert_eq!(twins, [want_twin.as_str()], "{ep}");
            assert_eq!(in_order_at(ep, ep, twins, true, 0), [want_ep, want_twin], "{ep}");
        }
        assert_eq!(CONTROL_IN_K5, k2_brand::BRAND_ID == "k5", "brand k5's control endpoints are on k5.dev, brand k2's on k2.dev");
    }

    /// The k2.dev sunset: a k2.dev twin is tried with no switch until
    /// K2_DEV_TRUST_ENDS_UNIX and never from then on; a k5.dev twin only
    /// with the switch, before and after.
    #[test]
    fn a_k2_dev_twin_needs_no_switch_and_ends_at_the_sunset() {
        let before = K2_DEV_TRUST_ENDS_UNIX - 1;
        let at = K2_DEV_TRUST_ENDS_UNIX;
        let k2 = &["https://connect.k2.dev"][..];
        let k5 = &["https://connect.k5.dev"][..];
        assert_eq!(twins_to_try(k2, false, before), ["https://connect.k2.dev"]);
        assert_eq!(twins_to_try(k2, true, before), ["https://connect.k2.dev"]);
        assert!(twins_to_try(k2, true, at).is_empty(), "never after the sunset, switch or not");
        assert!(twins_to_try(k2, false, at + 86_400 * 365).is_empty());
        assert!(twins_to_try(k5, false, before).is_empty(), "a k5.dev twin waits for the switch");
        assert_eq!(twins_to_try(k5, true, at), ["https://connect.k5.dev"]);
        assert_eq!(in_order_at("https://connect.k5.dev", "https://connect.k5.dev", k2, false, before), ["https://connect.k5.dev", "https://connect.k2.dev"]);
        assert_eq!(in_order_at("https://connect.k5.dev", "https://connect.k5.dev", k2, false, at), ["https://connect.k5.dev"]);
        assert!(k2_dev_trusted_at(before) && !k2_dev_trusted_at(at));
        // A clock before the epoch is past every cutoff (fails closed).
        let before_epoch = std::time::UNIX_EPOCH - std::time::Duration::from_secs(60);
        assert_eq!(unix_now_from(before_epoch), i64::MAX);
        assert!(!k2_dev_trusted_at(unix_now_from(before_epoch)));
        assert_eq!(unix_now_from(std::time::UNIX_EPOCH + std::time::Duration::from_secs(5)), 5);
        for yes in ["k2.dev", "https://k2.dev", "https://k2.dev/api/tunnel/relays", "relay.k2.dev", "https://DB.K2.DEV:443", "https://cert.k2.dev/cert", "relay.k2.dev.", "https://user@db.k2.dev/", "https://a:b@connect.k2.dev.:443/x"] {
            assert!(names_k2_dev(yes), "{yes}");
        }
        for no in ["k5.dev", "https://notk2.dev", "https://k2.dev.example.com", "https://connect.k5.dev", "relay.k5.dev", "", "https://k2.dev@evil.example/"] {
            assert!(!names_k2_dev(no), "{no}");
        }
    }

    /// Not the compiled-in endpoint: alone, whatever the switch. The
    /// default: the twins [`twins_to_try`] allows, in order.
    #[test]
    fn in_order_adds_the_twins_only_to_the_default_with_the_switch_on() {
        let (default, twins) = ("https://connect.example", &["https://connect.example.net"][..]);
        for ep in [default, "https://connect.example/", "http://127.0.0.1:9", "https://staging.example"] {
            assert_eq!(in_order(ep, default, twins, false), [ep], "{ep}");
        }
        assert_eq!(
            in_order("https://connect.example/", default, twins, true),
            ["https://connect.example/", "https://connect.example.net"],
            "the endpoint as given comes first, its slash kept"
        );
        assert_eq!(in_order("http://127.0.0.1:9", default, twins, true), ["http://127.0.0.1:9"]);
        assert_eq!(in_order("https://staging.example", default, twins, true), ["https://staging.example"]);
        assert_eq!(in_order("a", "a", &["b", "c"], true), ["a", "b", "c"], "the order is kept");
        assert_eq!(in_order_at(CONNECT_BASE, CONNECT_BASE, CONNECT_FALLBACKS, true, 0).len(), 1 + CONNECT_FALLBACKS.len());
    }

    /// Drift: the brand file's fields and the consts here hold the same
    /// values, in any brand.
    #[test]
    fn brand_file_fields_are_these_consts() {
        assert_eq!(k2_brand::zones::LABEL, PRIMARY_ZONE);
        assert_eq!(k2_brand::zones::APP, APP_ZONE);
        assert_eq!(k2_brand::links::DASHBOARD, DASHBOARD_URL);
        assert_eq!(k2_brand::links::FEEDBACK, FEEDBACK_ENDPOINT);
        assert_eq!(k2_brand::feeds::APP_UPDATES, DL_BASE);
        assert_eq!(k2_brand::box_zone!(), PRIMARY_ZONE);
        assert_eq!(k2_brand::app_zone!(), APP_ZONE);
    }

    #[test]
    fn box_host_adds_the_zone_and_nothing_else() {
        assert_eq!(box_host("acme"), format!("acme{ZONE_SUFFIX}"));
        assert_eq!(box_host(String::from("app.acme")), format!("app.acme{ZONE_SUFFIX}"));
        assert_eq!(box_host(&String::from("Acme")), format!("Acme{ZONE_SUFFIX}"));
        assert_eq!(box_host(box_host("acme")), format!("acme{ZONE_SUFFIX}{ZONE_SUFFIX}"));
        assert_eq!(box_host(""), ZONE_SUFFIX);
        if k2() {
            assert_eq!(box_host("acme"), "acme.k2.dev");
            assert_eq!(box_host("acme.k2.dev"), "acme.k2.dev.k2.dev");
            assert_eq!(box_host(""), ".k2.dev");
        }
    }

    #[test]
    fn in_zone_is_the_zone_or_a_name_under_it() {
        assert!(in_zone("k2.dev"));
        assert!(in_zone("acme.k2.dev"));
        assert!(in_zone("app.acme.k2.dev"));
        assert!(!in_zone("notk2.dev"), "a name that only ends in the letters is not in the zone");
        assert!(!in_zone("k2.dev.example.com"));
        assert!(!in_zone("ACME.K2.DEV"), "bytes as given: the caller lowers first");
        assert!(!in_zone(""));
    }
}
