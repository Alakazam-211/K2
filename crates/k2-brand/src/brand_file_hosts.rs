//! The brand file's host rules: the shapes of `zones.nameservers` and
//! `zones.edge_keys`, and what a brand that isn't ours may not do with its
//! zones, its site and its mail (`brand_file.rs` calls these; the build
//! script and this crate's tests both use them).

use super::*;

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
/// under its own domain; its site and its mail are never its box zone or
/// its sign-in edge's zone, nor a name under either (those zones hold its
/// customers' names), nor one of ours.
pub(super) fn check_box_zones(f: &Fields) -> Result<(), String> {
    if let Some(z) = our_zone_of(&f.label_zone) {
        return Err(format!(
            "zones.label {:?} is {z} or a name under it: a brand that isn't ours names its boxes under its own domain, never k2.dev or k5.dev",
            f.label_zone
        ));
    }
    let zones = [("zones.label", f.label_zone.as_str()), ("zones.app", f.app_zone.as_str())];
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
        for (field, zone) in zones {
            if at_or_under(name, zone) {
                return Err(format!(
                    "{what} {name:?} is {field} {zone:?} or a name under it: the brand's site and mail never share a name with its boxes or its sign-in edge, whose zones hold its customers' names"
                ));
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
/// twice. As (kid, pubkey).
pub(super) fn get_edge_keys(doc: &toml::Table) -> Result<Option<Vec<(String, String)>>, String> {
    let list = "zones.edge_keys";
    let Some(t) = opt_table(doc, "zones")? else {
        return Ok(None);
    };
    let items = match t.get("edge_keys") {
        None => return Ok(None),
        Some(toml::Value::Array(a)) if !a.is_empty() => a,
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
