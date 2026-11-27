//! The brand file's host rules: the shapes of `zones.nameservers`,
//! `zones.edge_keys` and `zones.reserved`, the shared reserved list, and
//! what a brand that isn't ours may not do with its zones, its site and its
//! mail (`brand_file.rs` calls these; the build script and this crate's
//! tests both use them).

use super::*;

#[path = "reserved.rs"]
mod reserved;

/// The control plane's canonical names vectors (one copy in this repo,
/// data/names-vectors.json): its `reservedLabels` is the shared reserved
/// list. Refreshed only by copying the control plane's file whole.
const NAMES_VECTORS: &str = include_str!("../data/names-vectors.json");

/// The shared reserved list: `reservedLabels` of [`NAMES_VECTORS`].
pub fn shared_reserved() -> Result<Vec<String>, String> {
    let doc: serde_json::Value = serde_json::from_str(NAMES_VECTORS)
        .map_err(|e| format!("crates/k2-brand/data/names-vectors.json is not JSON: {e}"))?;
    let list = doc["reservedLabels"]
        .as_array()
        .ok_or("crates/k2-brand/data/names-vectors.json has no reservedLabels list")?;
    list.iter()
        .map(|v| v.as_str().map(str::to_string).ok_or_else(|| format!("reservedLabels holds {v}, not a string")))
        .collect()
}

/// Whether `label` is reserved for a brand whose own extras are `extras`:
/// the shared list and the control plane's rules (`reserved.rs`).
pub fn label_is_reserved_with(label: &str, extras: &[&str]) -> Result<bool, String> {
    let shared = shared_reserved()?;
    let shared: Vec<&str> = shared.iter().map(String::as_str).collect();
    Ok(reserved::reserved_in(label, &shared, extras))
}

/// Labels the shared control plane itself writes directly under a
/// partner's box zone, whatever the brand: `edge.<zone>`, which every
/// server's name points at. A partner that already uses one stops before
/// go-live until another name is picked with it.
pub const ZONE_OWN_LABELS: &[&str] = &["edge"];

/// `zones.reserved`: the brand's own extra labels (the names it already
/// uses in its box zone), each one lower-case DNS label, none twice, none
/// already reserved by the shared list or its rules. Left out: none. Never
/// inherited.
pub(super) fn get_reserved(doc: &toml::Table) -> Result<Vec<String>, String> {
    let list = "zones.reserved";
    let Some(t) = opt_table(doc, "zones")? else {
        return Ok(Vec::new());
    };
    let items = match t.get("reserved") {
        None => return Ok(Vec::new()),
        Some(toml::Value::Array(a)) => a,
        Some(_) => return Err(format!("{list} must be a list of labels ([\"shop\"]; empty: none)")),
    };
    let mut out: Vec<String> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let toml::Value::String(v) = item else {
            return Err(format!("{list}[{i}] must be a string: one label"));
        };
        if ZONE_OWN_LABELS.contains(&v.as_str()) {
            return Err(format!(
                "{list}[{i}] {v:?} is a name the control plane writes in every partner zone ({v}.<zone>, which every server's name points at): go-live stops until another name is picked with the control plane"
            ));
        }
        if label_is_reserved_with(v, &[])? {
            return Err(format!(
                "{list}[{i}] {v:?} is already reserved (the control plane's list, or its rules: the apex, a leading _, fewer than 3 characters, all digits, turn-): leave it out; the list holds only labels that are new"
            ));
        }
        if !is_label(v) {
            return Err(format!(
                "{list}[{i}] {v:?} must be one DNS label in lower case: 1 to 63 of a-z, 0-9 and -, not starting or ending with -"
            ));
        }
        if out.contains(v) {
            return Err(format!("{list} lists {v} twice"));
        }
        out.push(v.clone());
    }
    Ok(out)
}

/// One DNS label in lower case: 1 to 63 of a-z, 0-9 and `-`, not starting
/// or ending with `-`.
fn is_label(v: &str) -> bool {
    (1..=63).contains(&v.len())
        && v.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        && !v.starts_with('-')
        && !v.ends_with('-')
}

/// The label of `host` when it is exactly one label under `zone`.
fn one_label_under<'a>(host: &'a str, zone: &str) -> Option<&'a str> {
    host.strip_suffix(zone)
        .and_then(|rest| rest.strip_suffix('.'))
        .filter(|l| !l.is_empty() && !l.contains('.'))
}
#[path = "brand_file_anon_key.rs"]
pub mod anon_key;
use anon_key::{has_anon_role, NOT_ANON};

/// The zones that are ours. A brand that isn't ours names no box, sign-in
/// edge, site or mail under them (k2-client's `hosts::ZONES` holds the
/// same two).
pub const OUR_ZONES: &[&str] = &["k2.dev", "k5.dev"];

/// `host` is `zone` or a name under it (bytes as given; brand values are
/// in lower case).
pub(super) fn at_or_under(host: &str, zone: &str) -> bool {
    host == zone || host.strip_suffix(zone).is_some_and(|rest| rest.ends_with('.'))
}

/// The zone of ours that `host` is or is under, if any.
pub(super) fn our_zone_of(host: &str) -> Option<&'static str> {
    OUR_ZONES.iter().copied().find(|z| at_or_under(host, z))
}

/// The host of an https URL (`links.site`): what is between `https://`
/// and the first `/`.
pub fn url_host(url: &str) -> &str {
    let rest = url.strip_prefix("https://").unwrap_or(url);
    rest.split('/').next().unwrap_or(rest)
}

/// The password rule, for a brand that isn't ours: a password is typed on
/// the sign-in edge, so its zone is under the brand's own domain, never
/// one of ours.
pub(super) fn check_app_zone(app: &str) -> Result<(), String> {
    match our_zone_of(app) {
        Some(z) => Err(format!(
            "zones.app {app:?} is {z} or a name under it: a password is typed on the sign-in edge, so a brand that isn't ours puts its app zone under its own domain, never k2.dev or k5.dev"
        )),
        None => Ok(()),
    }
}

/// The box zone rules, for a brand that isn't ours: its boxes are named
/// under its own domain, never ours. Its site and its mail are never its
/// sign-in edge's zone nor a name under it, never ours, and inside its box
/// zone only the zone itself or one reserved label under it (a name no
/// server can take). The sign-in zone is a zone of its own outside the box
/// zone, or one reserved label under it. A label the brand lists as its own
/// (`zones.reserved`) is never the sign-in zone nor a host of its
/// nameservers or `[control]`: those are names the brand already uses.
pub(super) fn check_box_zones(f: &Fields) -> Result<(), String> {
    let label = f.label_zone.as_str();
    if let Some(z) = our_zone_of(label) {
        return Err(format!(
            "zones.label {label:?} is {z} or a name under it: a brand that isn't ours names its boxes under its own domain, never k2.dev or k5.dev"
        ));
    }
    let extras: Vec<&str> = f.reserved.iter().map(String::as_str).collect();
    let reserved = |l: &str| label_is_reserved_with(l, &extras);
    let mut hosts: Vec<(String, &str)> = vec![("zones.app".to_string(), f.app_zone.as_str())];
    hosts.extend(f.nameservers.iter().map(|n| ("zones.nameservers".to_string(), n.as_str())));
    hosts.push(("control.relay".to_string(), f.relay.as_str()));
    for (field, url) in [("connect", &f.connect), ("cert", &f.cert), ("push", &f.push), ("relay_list", &f.relay_list), ("web_api", &f.web_api)] {
        hosts.push((format!("control.{field}'s host"), url_host(url)));
    }
    for (what, host) in &hosts {
        if let Some(l) = one_label_under(host, label).filter(|l| extras.contains(l)) {
            return Err(format!(
                "{what} {host:?} is {l:?} under zones.label, a label zones.reserved lists as the brand's own existing name: the control plane never serves a name the brand already uses"
            ));
        }
    }
    let app = f.app_zone.as_str();
    // `edge.<zone>` (and any other name the control plane writes itself) is
    // its own record: never the brand's sign-in zone, site or mail.
    let own_record = |what: &str, host: &str| match one_label_under(host, label).filter(|l| ZONE_OWN_LABELS.contains(l)) {
        Some(l) => Err(format!(
            "{what} {host:?} is {l:?} under zones.label {label:?}, a name the control plane writes itself ({l}.<zone>, which every server's name points at): never the brand's site, mail or sign-in zone"
        )),
        None => Ok(()),
    };
    own_record("zones.app", app)?;
    if at_or_under(app, label) &&!matches!(one_label_under(app, label).map(reserved), Some(Ok(true))) {
        return Err(format!(
            "zones.app {app:?} is under zones.label {label:?} but is not one reserved label under it: a server could take that name, and its names would be sign-in hosts. Put the sign-in zone outside the box zone, or at one reserved label under it (app.{label})"
        ));
    }
    let mut names = vec![("links.site's host".to_string(), url_host(&f.site))];
    for (field, addr) in [
        ("links.support_email", &f.support_email),
        ("links.contact_email", &f.contact_email),
        ("mail.system_from", &f.system_from),
    ] {
        // `{server}` is each box's own name, under the box zone on
        // purpose: SPF, DKIM and DMARC go on it.
        match addr.rsplit_once('@') {
            Some((_, SERVER_SLOT)) | None => {}
            Some((_, domain)) => names.push((format!("{field}'s domain"), domain)),
        }
    }
    for (what, name) in names {
        if at_or_under(name, app) {
            return Err(format!(
                "{what} {name:?} is zones.app {app:?} or a name under it: the brand's site and mail never share a name with its boxes or its sign-in edge, whose zones hold its customers' names"
            ));
        }
        own_record(what.as_str(), name)?;
        if name != label && at_or_under(name, label) {
            match one_label_under(name, label) {
                Some(l) if reserved(l)? => {}
                Some(l) => return Err(format!(
                    "{what} {name:?} is {l:?} under zones.label {label:?}, a label a server could take: the brand's site and mail are the zone itself, one reserved label under it, or outside it. If the brand already uses {l:?}, list it in zones.reserved"
                )),
                None => return Err(format!(
                    "{what} {name:?} is more than one label under zones.label {label:?}, where a server's own names are: the brand's site and mail are the zone itself, one reserved label under it, or outside it"
                )),
            }
        }
        if let Some(z) = our_zone_of(name) {
            return Err(format!(
                "{what} {name:?} is {z} or a name under it: a brand that isn't ours has its site and mail under its own domain"
            ));
        }
    }
    Ok(())
}

/// Our brands hold no claim keys (our servers' first owner comes from our
/// dashboard's keys) and no reserved extras (the shared list is ours).
pub(super) fn check_ours_hold_none(ours: bool, f: &Fields) -> Result<(), String> {
    if ours && !f.reserved.is_empty() {
        return Err(format!(
            "zones.reserved lists {} label(s): our brands hold none (the control plane's list is ours)",
            f.reserved.len()
        ));
    }
    check_ours_claim_keys(ours, f)
}

/// `[zones]` as the generated module, and the control plane's reserved
/// labels as `RESERVED_LABELS`, for `render`.
pub(super) fn render_zones(f: &Fields) -> String {
    let list = |v: &[String]| v.iter().map(|n| format!("{n:?}")).collect::<Vec<_>>().join(", ");
    let shared = shared_reserved().expect("the reader read the names vectors");
    format!(
        "/// The control plane's reserved labels (`reservedLabels` of its names
/// vectors, crates/k2-brand/data/names-vectors.json): no server takes one.
/// [`label_is_reserved`] adds the control plane's rules and this brand's
/// own extras ([`zones::RESERVED`]).
pub const RESERVED_LABELS: &[&str] = &[{shared}];

/// `[zones]`: where boxes are named.
pub mod zones {{
    /// The zone a box's name is under, `<label>.<zone>`, until the
    /// enrolment answer names it.
    pub const LABEL: &str = {label:?};
    /// The sign-in edge's zone, `<label>.<app>`: where a password is
    /// typed. A zone of its own, beside the box zone.
    pub const APP: &str = {app:?};
    /// The nameservers that serve the brand's zones.
    pub const NAMESERVERS: &[&str] = &[{nameservers}];
    /// The sign-in edge's public keys: the trust root for password logins.
    /// A box takes a password login only when the edge signed it with one
    /// of these. Each private half is generated on the machine where the
    /// edge runs (our relays, for a brand that isn't ours), one key per app
    /// zone, and is never in a repo, a CI log, a command's arguments or a
    /// message; only the edge proxy's user can read it, and its custody is
    /// recorded. A rotation adds the new kid first and removes the old one
    /// after.
    pub const EDGE_KEYS: &[crate::EdgeKey] = &[{edge_keys}];
    /// The brand's own extra reserved labels (`zones.reserved`: names it
    /// already uses in its box zone). None in ours.
    pub const RESERVED: &[&str] = &[{reserved}];
    /// Whether the box zone is our first zone, k2.dev: the one zone with
    /// servers older than the reserved-label rule (brand k2). Brand k5's
    /// k5.dev, and a partner's zone, are not.
    pub const FIRST_ZONE: bool = {first};
}}
",
        first = f.label_zone == OUR_ZONES[0],
        shared = list(&shared),
        label = f.label_zone,
        app = f.app_zone,
        nameservers = list(&f.nameservers),
        edge_keys = key_list_literal(&f.edge_keys),
        reserved = list(&f.reserved),
    )
}

/// Whether `s` names k2.dev: the name itself or a name under it, anywhere
/// in the text, in any case. `notk2.dev` and `k2.dev.example.com` do not.
pub fn names_k2_dev(s: &str) -> bool {
    const ZONE: &str = "k2.dev";
    let low = s.to_ascii_lowercase();
    let b = low.as_bytes();
    let name_char = |c: u8| c.is_ascii_alphanumeric() || c == b'-';
    let mut from = 0;
    while let Some(i) = low[from..].find(ZONE) {
        let at = from + i;
        let end = at + ZONE.len();
        let starts = at == 0 || !name_char(b[at - 1]);
        let ends = match b.get(end) {
            None => true,
            Some(&b'.') => !b.get(end + 1).is_some_and(|&c| name_char(c)),
            Some(&c) => !name_char(c),
        };
        if starts && ends {
            return true;
        }
        from = at + 1;
    }
    false
}

/// A brand that isn't ours names k2.dev nowhere in its file: not in
/// `[control]`, its feeds, its links, its zones (the nameservers too) or
/// its mail. k5.dev may stay where it means our shared services: the
/// `[control]` twins and the nameservers (the zone, site and mail rules
/// keep it out of the rest). The first value that names k2.dev is named.
pub(super) fn check_no_k2_dev(doc: &toml::Table) -> Result<(), String> {
    fn walk(path: &str, v: &toml::Value) -> Option<(String, String)> {
        match v {
            toml::Value::String(s) if names_k2_dev(s) => Some((path.to_string(), s.clone())),
            toml::Value::Array(a) => a
                .iter()
                .enumerate()
                .find_map(|(i, x)| walk(&format!("{path}[{i}]"), x)),
            toml::Value::Table(t) => t.iter().find_map(|(k, x)| walk(&format!("{path}.{k}"), x)),
            _ => None,
        }
    }
    match doc.iter().find_map(|(k, v)| walk(k, v)) {
        Some((field, value)) => Err(format!(
            "{field} {value:?} names k2.dev: a brand that isn't ours names k2.dev nowhere in its file (its [control] may be our shared services' k5.dev twins, and its nameservers ours under k5.dev)"
        )),
        None => Ok(()),
    }
}

/// `zones.nameservers`, when set: two or more domain names, none twice.
pub(super) fn get_nameservers(doc: &toml::Table) -> Result<Option<Vec<String>>, String> {
    let list = "zones.nameservers";
    let Some(t) = opt_table(doc, "zones")? else {
        return Ok(None);
    };
    let items = match t.get("nameservers") {
        None => return Ok(None),
        Some(toml::Value::Array(a)) if a.len() >= 2 => a,
        Some(_) => {
            return Err(format!(
                "{list} must be a list of two or more domain names in lower case ([\"ns1.example.invalid\", \"ns2.example.invalid\"])"
            ))
        }
    };
    let mut out: Vec<String> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let f = format!("{list}[{i}]");
        let toml::Value::String(v) = item else {
            return Err(format!("{f} must be a string: a domain name"));
        };
        check_domain(v, &f)?;
        if out.contains(v) {
            return Err(format!("{list} lists {v} twice"));
        }
        out.push(v.clone());
    }
    Ok(Some(out))
}

/// An edge key's kid, as an edge signature names it: 1 to 64 letters,
/// digits, dots, dashes and underscores.
pub fn is_edge_kid(v: &str) -> bool {
    (1..=64).contains(&v.len())
        && v.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
}

/// `zones.edge_keys`, when set: a list of `{ kid, pubkey }`, each pubkey an
/// Ed25519 public key (standard base64 of 32 bytes), no kid and no key
/// twice, at least one. As (kid, pubkey).
pub(super) fn get_edge_keys(doc: &toml::Table) -> Result<Option<Vec<(String, String)>>, String> {
    get_kid_keys(doc, "zones", "edge_keys", false)
}

/// `[control]`: all six or none (K2's ruling: a brand never mixes our
/// control endpoints with its own).
pub(super) const CONTROL_KEYS: &[&str] = &["relay", "relay_list", "connect", "cert", "push", "web_api"];

/// `[control]`, when set, holds all six keys (K2's ruling: a brand never
/// mixes our control endpoints with its own). Checked before the fields a
/// brand that isn't ours must set, so a table with a key left out is named
/// for that.
pub(super) fn check_control_whole(doc: &toml::Table) -> Result<(), String> {
    if let Some(t) = opt_table(doc, "control")? {
        let missing: Vec<&str> = CONTROL_KEYS
            .iter()
            .copied()
            .filter(|k| !t.contains_key(*k))
            .collect();
        if !missing.is_empty() {
            return Err(format!(
                "[control] leaves out {}: a brand that sets [control] sets all six ({}), or leaves the table out for ours",
                missing.join(", "),
                CONTROL_KEYS.join(", ")
            ));
        }
    }
    Ok(())
}

/// The keys `[control]` may hold: the six endpoints, `claim_keys`,
/// `account_db` and `account_db_anon_key` (not among the six: each may be
/// left out).
pub(super) const CONTROL_TABLE_KEYS: &[&str] = &[
    "relay", "relay_list", "connect", "cert", "push", "web_api", "claim_keys", "account_db", "account_db_anon_key",
];

/// Whether `v` is an https origin: `https://<domain>[:<port>]`, the domain
/// in lower case, nothing after it (no path, no `/` at the end).
pub fn is_origin(v: &str) -> bool {
    let Some(rest) = v.strip_prefix("https://") else {
        return false;
    };
    let (host, port) = match rest.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (rest, None),
    };
    let port_ok = port.is_none_or(|p| !p.starts_with('0') && p.parse::<u16>().is_ok_and(|n| n > 0));
    is_domain(host) && port_ok
}

/// `control.account_db`: the account database bases this build may use,
/// exact https origins ([`is_origin`]), none twice. The first is the
/// default account server; a relay list may serve any of them and no
/// other. Our brands take the default brand's when they leave it out. A
/// brand that isn't ours lists its own or none, never inherited, and none
/// turns the account database off (no account server, nothing to sign in
/// to). It may list our shared one under k5.dev, which it then names on
/// purpose; never another of the default brand's, and nothing under
/// k2.dev, so one of ours never arrives by a relay list or a default.
///
/// With the bases comes their anon key ([`get_anon_key`]).
pub(super) fn get_account_db(
    doc: &toml::Table,
    ours: bool,
    base: Option<&Fields>,
) -> Result<(Vec<String>, Option<String>), String> {
    const F: &str = "control.account_db";
    let own = match opt_table(doc, "control")?.and_then(|t| t.get("account_db")) {
        None => None,
        Some(toml::Value::Array(items)) => {
            let mut out: Vec<String> = Vec::new();
            for (i, item) in items.iter().enumerate() {
                let toml::Value::String(v) = item else {
                    return Err(format!("{F}[{i}] must be a string: an https origin"));
                };
                if !is_origin(v) {
                    return Err(format!(
                        "{F}[{i}] {v:?} must be an https origin: https://<domain>[:<port>], in lower case, with nothing after it"
                    ));
                }
                if out.contains(v) {
                    return Err(format!("{F} lists {v} twice"));
                }
                out.push(v.clone());
            }
            Some(out)
        }
        Some(_) => return Err(format!("{F} must be a list of https origins (empty: no account server)")),
    };
    let list = match (own, base) {
        (Some(list), _) => list,
        (None, Some(b)) if ours => b.account_db.clone(),
        (None, Some(_)) => Vec::new(),
        (None, None) => return Err(format!("{F} is missing; the default brand file spells every field")),
    };
    Ok((list, get_anon_key(doc, ours, base)?))
}

/// Whether `v` has the shape of an account server's public anon key: a JWT,
/// three dot-separated base64url parts, at most 4096 characters.
pub fn is_anon_key(v: &str) -> bool {
    let b64url = |p: &str| !p.is_empty() && p.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'));
    v.len() <= 4096 && v.split('.').count() == 3 && v.split('.').all(b64url)
}

/// `control.account_db_anon_key`: the public anon key the account server
/// (every base of `control.account_db`) takes in its `apikey` header. One
/// key for all the bases: they are one account database, its tokens signed
/// with one secret. Our brands take the default brand's when they leave it
/// out; a brand that isn't ours names its own or none, never inherited, and
/// with none no `apikey` is sent at all.
fn get_anon_key(doc: &toml::Table, ours: bool, base: Option<&Fields>) -> Result<Option<String>, String> {
    const F: &str = "control.account_db_anon_key";
    match opt_table(doc, "control")?.and_then(|t| t.get("account_db_anon_key")) {
        Some(toml::Value::String(v)) if is_anon_key(v) && !has_anon_role(v) => Err(format!("{F}: {NOT_ANON}")),
        Some(toml::Value::String(v)) if is_anon_key(v) => Ok(Some(v.clone())),
        Some(_) => Err(format!(
            "{F} must be an anon key: a JWT, three base64url parts joined by dots (leave it out for none)"
        )),
        None => match base {
            Some(b) if ours => Ok(b.account_db_anon_key.clone()),
            Some(_) => Ok(None),
            None => Err(format!("{F} is missing; the default brand file spells every field")),
        },
    }
}

/// A brand that isn't ours lists no account database under k2.dev and
/// none of the default brand's (`base`) but our shared one under k5.dev.
/// Checked after the other rules for such a brand, so the password rule is
/// still named first.
pub(super) fn check_account_db_not_ours(f: &Fields, base: &Fields) -> Result<(), String> {
    const F: &str = "control.account_db";
    for v in &f.account_db {
        let host = url_host(v).split(':').next().unwrap_or_default();
        if names_k2_dev(v) {
            return Err(format!(
                "{F} lists {v}, which names k2.dev: a brand that isn't ours lists its own account database, or our shared one under k5.dev"
            ));
        }
        if base.account_db.contains(v) && our_zone_of(host) != Some("k5.dev") {
            return Err(format!(
                "{F} lists {v}, the default brand's own account database: a brand that isn't ours lists its own, or our shared one under k5.dev"
            ));
        }
    }
    if f.account_db_anon_key.is_some() && f.account_db_anon_key == base.account_db_anon_key {
        return Err(
            "control.account_db_anon_key is the default brand's own anon key: a brand that isn't ours names its own account server's key, or none (left out: no apikey is sent)"
                .to_string(),
        );
    }
    Ok(())
}

/// The rule for `control.claim_keys`, in the refusals that name it and in
/// scripts/brand/lint.py (the same text).
pub const CLAIM_KEYS_RULE: &str = "control.claim_keys are the keys the shared control plane signs a server's first-owner claim with, for a brand that isn't ours: a server makes its first owner login only from a claim signed by one of these keys over its own full name. Empty, there is no claim door. Each private half is sealed (a TPM2 or a KMS) where the control plane signs; it is never in an env var, a plain file the service user can read, a repo, a CI log, a command's arguments or a message. Its custody is recorded: who generated it, where, and how it rotates. A rotation adds the new kid first and removes the old one after; a revoked kid is refused through the edge-key revocation list. Each key is the brand's own: never one of our dashboard or sign-in edge keys, never the brand's own sign-in edge key, never another brand's. Our brands hold none";

/// Our brands hold no claim keys: our servers' first owner comes from our
/// dashboard's keys.
fn check_ours_claim_keys(ours: bool, f: &Fields) -> Result<(), String> {
    if ours && !f.claim_keys.is_empty() {
        return Err(format!(
            "control.claim_keys lists {} key(s): our brands hold none (our servers' first owner comes from our dashboard's keys). {CLAIM_KEYS_RULE}",
            f.claim_keys.len()
        ));
    }
    Ok(())
}

/// Our brands name their boxes under one of our zones, exactly: k2.dev
/// (brand k2) or k5.dev (brand k5, our second zone). That zone is the
/// brand's platform zone (k2-client's `hosts::PLATFORM_ZONE`), where our
/// control plane names its boxes and the legacy certificate path issues,
/// so it is never a name under ours or anyone else's domain.
pub(super) fn check_ours_label(ours: bool, f: &Fields) -> Result<(), String> {
    if ours && !OUR_ZONES.contains(&f.label_zone.as_str()) {
        return Err(format!(
            "zones.label {:?} is not one of our zones: an our-brand box is named under k2.dev or k5.dev, its platform zone",
            f.label_zone
        ));
    }
    Ok(())
}

/// A list of (kid, pubkey) as the generated `&[crate::EdgeKey]` literal's
/// items.
pub(super) fn key_list_literal(keys: &[(String, String)]) -> String {
    keys.iter()
        .map(|(kid, pubkey)| format!("crate::EdgeKey {{ kid: {kid:?}, pubkey: {pubkey:?} }}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `control.claim_keys`, when set: the same shape as `zones.edge_keys`,
/// and the list may be empty (no first-owner claim door).
/// [`CLAIM_KEYS_RULE`] says what they are and how they are kept.
pub(super) fn get_claim_keys(doc: &toml::Table) -> Result<Option<Vec<(String, String)>>, String> {
    get_kid_keys(doc, "control", "claim_keys", true)
}

/// The kid prefixes of our own edge and dashboard keys
/// (`k2-edge-app-…`, `k2-edge-dash-…`, and the k5 twins'): a claim key
/// never takes one.
pub const OUR_KID_PREFIXES: &[&str] = &["k2-edge-", "k5-edge-"];

/// Our dashboard's public keys (k2-core's `edge_attest::BAKED_KEYS`, the
/// `k2-edge-dash-…` rows; its test checks the two lists agree). A claim key
/// is never one of them.
pub const OUR_DASHBOARD_PUBKEYS: &[&str] = &["FYeIcpLWpX6Wdc5NquR99Syc6hShaYsppFF9hMiaKVs="];

/// The claim keys' own rules, in every brand: no kid of ours, none of our
/// dashboard's keys, and none of the sign-in edge's keys (this brand's
/// own, `edge`, or the default brand's, `base_edge`), by kid or by key: the
/// sign-in edge's key never signs a claim.
pub(super) fn check_claim_keys(
    claim: &[(String, String)],
    edge: &[(String, String)],
    base_edge: &[(String, String)],
) -> Result<(), String> {
    for (kid, pubkey) in claim {
        if let Some(p) = OUR_KID_PREFIXES.iter().find(|p| kid.starts_with(*p)) {
            return Err(format!(
                "control.claim_keys holds the kid {kid}, which starts with {p}, a kid of ours: {CLAIM_KEYS_RULE}"
            ));
        }
        if OUR_DASHBOARD_PUBKEYS.contains(&pubkey.as_str()) {
            return Err(format!(
                "control.claim_keys holds {kid}, whose key is our dashboard's: {CLAIM_KEYS_RULE}"
            ));
        }
        for (whose, list) in [("this brand's", edge), ("the default brand's", base_edge)] {
            if let Some((id, _)) = list.iter().find(|(k, p)| k == kid || p == pubkey) {
                return Err(format!(
                    "control.claim_keys holds {kid}, which is {whose} sign-in edge key {id} (by its kid or its key): the sign-in edge's key never signs a claim. {CLAIM_KEYS_RULE}"
                ));
            }
        }
    }
    Ok(())
}

/// `[table] key` as a list of `{ kid, pubkey }` (see [`get_edge_keys`]);
/// `may_be_empty`: an empty list is allowed.
fn get_kid_keys(
    doc: &toml::Table,
    table: &str,
    key: &str,
    may_be_empty: bool,
) -> Result<Option<Vec<(String, String)>>, String> {
    let list = format!("{table}.{key}");
    let Some(t) = opt_table(doc, table)? else {
        return Ok(None);
    };
    let items = match t.get(key) {
        None => return Ok(None),
        Some(toml::Value::Array(a)) if may_be_empty || !a.is_empty() => a,
        Some(_) if may_be_empty => {
            return Err(format!("{list} must be a list of {{ kid, pubkey }} tables (empty: none)"))
        }
        Some(_) => {
            return Err(format!(
                "{list} must be a list of {{ kid, pubkey }} tables, at least one"
            ))
        }
    };
    let mut seen: Vec<(String, String)> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let f = format!("{list}[{i}]");
        let toml::Value::Table(k) = item else {
            return Err(format!("{f} must be a table: {{ kid, pubkey }}"));
        };
        if let Some(bad) = k.keys().find(|x| !EDGE_KEY_KEYS.contains(&x.as_str())) {
            return Err(format!(
                "{f} holds a key it does not know: {bad} (it knows kid and pubkey)"
            ));
        }
        let kid = text_field(k, "kid", &format!("{f}.kid"))?;
        let pubkey = text_field(k, "pubkey", &format!("{f}.pubkey"))?;
        if !is_edge_kid(&kid) {
            return Err(format!(
                "{f}.kid {kid:?} must be 1 to 64 letters, digits, dots, dashes and underscores (the kid an edge signature names)"
            ));
        }
        if base64_decode(&pubkey).map(|raw| raw.len()) != Some(32) {
            return Err(format!(
                "{f}.pubkey is not an Ed25519 public key: standard base64 of 32 bytes"
            ));
        }
        if seen.iter().any(|(id, _)| *id == kid) {
            return Err(format!("{list} lists the kid {kid} twice"));
        }
        if let Some((other, _)) = seen.iter().find(|(_, p)| *p == pubkey) {
            return Err(format!(
                "{list} lists one key twice ({other} and {kid}): every kid has its own key"
            ));
        }
        seen.push((kid, pubkey));
    }
    Ok(Some(seen))
}
