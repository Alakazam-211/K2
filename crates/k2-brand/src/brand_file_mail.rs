//! `[mail]`: system mail and Postal. `mail.postal_code` is the brand's
//! code on the Postal network: a partner's boxes have addresses
//! `handle::label.<code>.postal.bot`; a brand with none (ours, `""`) keeps
//! `handle::label.postal.bot`. The code comes only from here, never from
//! an agent or a person; the Postal plane registers it.

use super::*;

/// The resolved `[mail]` table.
pub(super) struct Mail {
    pub system_from: String,
    pub system_from_name: String,
    pub postal: bool,
    pub postal_code: Option<String>,
}

/// Codes no brand may take: postal-sdk's `RESERVED_CODES` and its
/// `RESERVED_LABELS` (labels and codes are one namespace), as the SDK at
/// the pin in crates/k2-core/Cargo.toml lists them. k2-core's test
/// `the_brand_code_rule_is_the_sdks` holds the two lists equal.
const RESERVED_POSTAL_CODES: &[&str] = &[
    "k2", "k5", "postal", "bot", "dev", "test", "example", "invalid", "local", "localhost", "brand", "www", "api", "app", "admin",
    "dashboard", "account", "billing", "k2c", "connect", "mail", "smtp", "ns1", "ns2", "status", "help", "support", "blog", "docs",
    "k2-relay-probe", "cert", "relay", "edge", "frps", "db", "db-staging", "supabase", "dl", "postalbot", "frp", "acme", "probe",
];

/// `[mail]` from `doc`, each field the brand's own or `base`'s.
pub(super) fn get_mail(doc: &toml::Table, product: &str, base: Option<&Fields>) -> Result<Mail, String> {
    let system_from = inherit(get_str(doc, "mail", "system_from", check_system_from)?, base.map(|f| &f.system_from), "mail.system_from")?;
    let system_from_name = get_str(doc, "mail", "system_from_name", check_name)?.unwrap_or_else(|| product.to_string());
    let postal = inherit(get_bool(doc, "mail", "postal")?, base.map(|f| &f.postal), "mail.postal")?;
    let postal_code =
        inherit(get_opt(doc, "mail", "postal_code", check_postal_code)?, base.map(|f| &f.postal_code), "mail.postal_code")?;
    if let (Some(code), false) = (&postal_code, postal) {
        return Err(format!(
            "mail.postal_code {code:?} is set while mail.postal is false: a brand whose boxes don't join Postal has no Postal code (set it to \"\")"
        ));
    }
    Ok(Mail { system_from, system_from_name, postal, postal_code })
}

/// An email address whose domain is a domain or [`SERVER_SLOT`].
fn check_system_from(v: &str, field: &str) -> Result<(), String> {
    match v.split_once('@') {
        Some((local, SERVER_SLOT)) => check_email(&format!("{local}@server.invalid"), field)
            .map_err(|_| format!("{field} {v:?} must be an email address: <name>@{SERVER_SLOT} or <name>@<domain>")),
        _ => check_email(v, field),
    }
}

/// Is `c` a Postal brand code: 2 to 16 of a-z 0-9, a letter first, not
/// reserved ([`RESERVED_POSTAL_CODES`])? postal-sdk's `is_code`, the rule
/// every Postal address is parsed by.
fn is_postal_code(c: &str) -> bool {
    let b = c.as_bytes();
    (2..=16).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b.iter().all(|x| x.is_ascii_lowercase() || x.is_ascii_digit())
        && !RESERVED_POSTAL_CODES.contains(&c)
}

fn check_postal_code(v: &str, field: &str) -> Result<(), String> {
    if RESERVED_POSTAL_CODES.contains(&v) {
        return Err(format!("{field} {v:?} is reserved on the Postal network: pick another code"));
    }
    if !is_postal_code(v) {
        return Err(format!("{field} {v:?} must be a Postal code: 2 to 16 of a-z 0-9, a letter first (\"\" for none)"));
    }
    Ok(())
}

/// The generated `mail::POSTAL_CODE`, written right after `POSTAL`.
pub(super) fn render(f: &Fields) -> String {
    let code = match &f.postal_code {
        Some(c) => format!("Some({c:?})"),
        None => "None".to_string(),
    };
    format!(
        "\n    /// The brand's Postal code: its boxes' addresses are\n    /// `handle::label.<code>.postal.bot`. None: `handle::label.postal.bot`.\n    pub const POSTAL_CODE: Option<&str> = {code};"
    )
}

#[cfg(test)]
mod tests {
    use super::super::tests::{default_file, refused, repo, TempBrand};
    use super::*;

    /// brand/xy's own file with its `[mail]` `postal` line replaced by `with`.
    fn xy_mail(with: &str) -> String {
        let xy = std::fs::read_to_string(repo("brand/xy/brand.toml")).expect("read brand/xy");
        let line = "postal = false\npostal_code = \"\"\n";
        assert_eq!(xy.matches(line).count(), 1, "brand/xy says no Postal and no code, once");
        xy.replacen(line, with, 1)
    }

    /// Ours and brand/xy have no code; a partner with Postal on sets one,
    /// and the build writes it.
    #[test]
    fn a_partner_code_is_read_and_written() {
        let base = load(&default_file(), &default_file()).expect("brand/k2 loads").fields;
        assert_eq!((base.postal, base.postal_code.as_deref()), (true, None), "ours: Postal on, the short form");
        assert!(render(&base).ends_with("pub const POSTAL_CODE: Option<&str> = None;"), "{}", render(&base));
        let xy = load(&repo("brand/xy/brand.toml"), &default_file()).expect("brand/xy loads").fields;
        assert_eq!((xy.postal, xy.postal_code), (false, None));
        let t = TempBrand::new("mail-code", Some(&xy_mail("postal = true\npostal_code = \"zz9\"\n")));
        let f = load(&t.file(), &default_file()).expect("a partner with a code loads").fields;
        assert_eq!((f.postal, f.postal_code.as_deref()), (true, Some("zz9")));
        assert!(render(&f).ends_with("pub const POSTAL_CODE: Option<&str> = Some(\"zz9\");"), "{}", render(&f));
        // Left out, it is the default brand's: none.
        let t = TempBrand::new("mail-code-out", Some(&xy_mail("postal = true\n")));
        assert_eq!(load(&t.file(), &default_file()).expect("loads").fields.postal_code, None);
        // The whole generated file carries it after POSTAL.
        let out = super::super::render(&load(&TempBrand::new("mail-code-render", Some(&xy_mail("postal = true\npostal_code = \"zz9\"\n"))).file(), &default_file()).expect("loads"));
        assert!(out.contains("    pub const POSTAL: bool = true;\n    /// The brand's Postal code"), "{out}");
        assert!(out.contains("    pub const POSTAL_CODE: Option<&str> = Some(\"zz9\");\n"), "{out}");
    }

    /// A code with Postal off is a config error; a code of the wrong shape
    /// or a reserved one is refused, naming the field.
    #[test]
    fn a_bad_postal_code_is_refused() {
        refused("mail-code-off", &xy_mail("postal = false\npostal_code = \"zz9\"\n"), "mail.postal_code \"zz9\" is set while mail.postal is false");
        for (i, (code, want)) in [
            ("z", "must be a Postal code"),
            ("9zz", "must be a Postal code"),
            ("zz-9", "must be a Postal code"),
            ("ZZ9", "must be a Postal code"),
            ("abcdefghijklmnopq", "must be a Postal code"),
            ("k5", "is reserved on the Postal network"),
            ("postal", "is reserved on the Postal network"),
            ("cert", "is reserved on the Postal network"),
            ("www", "is reserved on the Postal network"),
        ]
        .iter()
        .enumerate()
        {
            refused(&format!("mail-code-bad-{i}"), &xy_mail(&format!("postal = true\npostal_code = \"{code}\"\n")), &format!("mail.postal_code \"{code}\" {want}"));
        }
        refused("mail-code-type", &xy_mail("postal = true\npostal_code = 7\n"), "mail.postal_code must be a string");
        assert!(is_postal_code("zz9") && is_postal_code(&"a".repeat(16)) && !is_postal_code(&"a".repeat(17)));
    }

    /// scripts/brand/lint.py refuses the same reserved codes.
    #[test]
    fn the_lint_reserves_the_same_codes() {
        let lint = std::fs::read_to_string(repo("scripts/brand/lint.py")).expect("read the lint");
        let line = lint.lines().find(|l| l.starts_with("RESERVED_POSTAL_CODES = (")).expect("the lint's one-line list");
        let quoted: Vec<String> = RESERVED_POSTAL_CODES.iter().map(|c| format!("{c:?}")).collect();
        assert_eq!(line, format!("RESERVED_POSTAL_CODES = ({})", quoted.join(", ")));
    }

    /// The system sender's rule moved here with `[mail]`.
    #[test]
    fn the_system_sender_takes_the_server_slot_or_a_domain() {
        assert!(check_system_from("noreply@{server}", "mail.system_from").is_ok());
        assert!(check_system_from("hello@example.invalid", "mail.system_from").is_ok());
        let e = check_system_from("bad name@{server}", "mail.system_from").expect_err("refused");
        assert!(e.contains("<name>@{server} or <name>@<domain>"), "{e}");
    }
}
