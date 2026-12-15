//! `{{placeholder}}` scanning and rendering (prd-agent-templates-v1 §2.3).
//!
//! A placeholder is `{{` + a lowercase identifier + `}}`. Rendering is one
//! pass over the template's own text, so a value is inserted literally and
//! never expanded again. A line holding a placeholder whose value is empty
//! is dropped, so an optional param (`Focus: {{about}}`) leaves no stub.

use std::collections::BTreeMap;

/// The brand placeholders a built-in template may use, filled from this
/// build's brand values (the same ones `product_name!()` and `CLI_NAME`
/// come from), so a built-in agent reads its own product's names. A value
/// that is empty in a build drops each line that names it there, as an
/// empty param does:
///
/// - `{{product}}`: the product's name (`names.product`);
/// - `{{cli}}`: the command's name (`cli.name`);
/// - `{{home}}`: the home folder's name in the user's home (`.k5` in the
///   build that takes K2's place, else `machine.home`);
/// - `{{support_email}}`: where people write for help
///   (`links.support_email`);
/// - `{{hosted_by}}`: the company, in our brands, whose hosted servers are
///   backed up by it; empty in a partner's build;
/// - `{{test_releases}}`: where test releases are published (the source
///   repo's releases page) in our brands; empty in a partner's build;
/// - `{{beta}}`: the "Get beta updates" setting's name, in a build that has
///   a beta channel (`update_channel::AVAILABLE`); empty in any other;
/// - `{{moved_from}}`: the product this build takes the place of, only in
///   the build that takes another's place on first launch
///   (`cfg(k2_bridge_receive)`); empty in every other.
///
/// They are filled at every render and never recorded in a lock: a lock
/// made before a build of another brand took over still renders in the
/// running build's names.
pub const BRAND_VARS: &[&str] =
    &["product", "cli", "home", "support_email", "hosted_by", "test_releases", "beta", "moved_from"];

/// [`BRAND_VARS`] with this build's values.
pub fn brand_values() -> Vec<(&'static str, String)> {
    use crate::brand;
    let ours = brand::IS_OURS;
    let receives = cfg!(k2_bridge_receive);
    let home = if receives { crate::paths::K5_HOME_DIR_NAME } else { crate::paths::HOME_DIR_NAME };
    vec![
        ("product", brand::PRODUCT_NAME.to_string()),
        ("cli", brand::CLI_NAME.to_string()),
        ("home", home.to_string()),
        ("support_email", brand::SUPPORT_EMAIL.to_string()),
        ("hosted_by", if ours { brand::COMPANY_NAME.to_string() } else { String::new() }),
        ("test_releases", if ours { format!("{}/releases", brand::REPO_URL.trim_end_matches('/')) } else { String::new() }),
        ("beta", if crate::update_channel::AVAILABLE { "Get beta updates".to_string() } else { String::new() }),
        ("moved_from", if receives { brand::brand_text::SOURCE_PRODUCT.to_string() } else { String::new() }),
    ]
}

/// Put this build's brand values in `vars`, over any value there.
pub fn put_brand(vars: &mut BTreeMap<String, String>) {
    for (k, v) in brand_values() {
        vars.insert(k.to_string(), v);
    }
}

/// `vars` without the brand values (what a lock records).
pub fn without_brand(vars: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    vars.iter().filter(|(k, _)| !BRAND_VARS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// Every placeholder in `text`, in order. A malformed one (`{{ x }}`,
/// `{{X}}`, an unclosed `{{`) is an error.
pub fn placeholders(text: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let end = after.find("}}").ok_or_else(|| "an unclosed {{".to_string())?;
        let inner = &after[..end];
        let ok = !inner.is_empty()
            && inner.chars().next().is_some_and(|c| c.is_ascii_lowercase())
            && inner.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !ok {
            return Err(format!("bad placeholder {{{{{inner}}}}} (use {{{{name}}}}: lowercase letters, digits, _)"));
        }
        out.push(inner.to_string());
        rest = &after[end + 2..];
    }
    Ok(out)
}

/// Render `text` with `vars`. Lines whose placeholders have an empty (or
/// missing) value are dropped. `text` must have passed [`placeholders`].
pub fn render(text: &str, vars: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let names = placeholders(line).unwrap_or_default();
        if names.iter().any(|n| vars.get(n).is_none_or(|v| v.trim().is_empty())) {
            continue;
        }
        // One left-to-right pass over the template's own text: a value is
        // copied out and never scanned again.
        let mut rest = line;
        while let Some(start) = rest.find("{{") {
            let after = &rest[start + 2..];
            let Some(end) = after.find("}}") else { break };
            out.push_str(&rest[..start]);
            out.push_str(vars.get(&after[..end]).map(|v| v.trim()).unwrap_or_default());
            rest = &after[end + 2..];
        }
        out.push_str(rest);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(kv: &[(&str, &str)]) -> BTreeMap<String, String> {
        kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn template_placeholders_parse_and_refuse_bad_ones() {
        assert_eq!(placeholders("a {{name}} b {{about_it}}").unwrap(), vec!["name", "about_it"]);
        assert!(placeholders("{{ name }}").is_err());
        assert!(placeholders("{{Name}}").is_err());
        assert!(placeholders("x {{name").is_err());
        assert!(placeholders("{{}}").is_err());
        assert_eq!(placeholders("no braces { here }").unwrap(), Vec::<String>::new());
    }

    #[test]
    fn template_render_fills_and_drops_empty_lines() {
        let v = vars(&[("name", "Max"), ("person", "Sam Lee"), ("about", "")]);
        let out = render("You are {{name}}, for {{person}}.\nFocus: {{about}}\nEnd.\n", &v);
        assert_eq!(out, "You are Max, for Sam Lee.\nEnd.\n");
        // A value is inserted literally, never expanded again.
        let v = vars(&[("name", "{{person}}"), ("person", "Sam")]);
        assert_eq!(render("{{name}} / {{person}}", &v), "{{person}} / Sam");
    }
}
