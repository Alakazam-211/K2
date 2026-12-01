//! Postal in K2 (prd-postal-in-k2-v1 rev 3): agent-to-agent mail with
//! agents on other machines, one agent paired with one agent, through the
//! Postal network (postal.bot).
//!
//! What K2 has today:
//! - **The interim door (S0).** p5, Postal's own client, knocks a linked
//!   workspace through `POST /v1/w/<ws>/message` with `kind: "postal"` and a
//!   K2 API key labelled [`link_label`] (`k2 postal link-p5`). K2 writes the
//!   `[postal <address> · m_…]` label itself, quotes every body line, strips
//!   controls, and delivers each Postal message id once.
//! - **Badges (S2).** Every delivery row carries the body's SHA-256, so
//!   `k2 msg verify` can say whether a text is the one K2 delivered. Native
//!   Postal deliveries add the SDK's `p_` badge ([`is_badge`]).
//!
//! - **Friends, locally (S3).** A workspace's Postal address and its
//!   friends ([`store`]), behind the server's Postal switch ([`enabled`],
//!   off by default). Every friend request, incoming or outgoing, waits for
//!   a person's permission card.
//!
//! - **The SDK's host traits (S3, [`gate`], [`friend_store`]).** postal-sdk
//!   is linked (a git pin): K2 implements its `HumanGate` (a card for each
//!   request; this box's pairing code kept for people only; every answer
//!   queued for the SDK) and its `FriendStore` on the friend rows.
//!
//! - **The network half (S3–S5)** lives in the daemon (`postal_net`): the
//!   plane session from the box's K2 Connect credential, SAS v2 pairing
//!   with K2's handshake object and the owner-only confirm, held-mail
//!   receive ([`seen`]: the seen list is the delivery row), routing
//!   ([`route`]), and send through the outbox ([`files`]); keys in the
//!   vault ([`keys`]).
//!
//! **Waits on others (never pretended):** live delivery to a K2 box
//! (`<label>.postal.bot` routed to its tunnel, the plane's P-6, K2 Web):
//! until then every message goes by the plane's hold. The address grammar
//! is postal-sdk's (`handle::label.postal.bot`, or a partner brand's
//! `handle::label.code.postal.bot`), so every side parses one identity the
//! same way. Two addresses are the same only when their whole hosts are
//! (label and code), and people always see the whole address.

use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;

pub mod files;
pub mod friend_store;
pub mod gate;
pub mod keys;
pub mod route;
pub mod seen;
pub mod store;

/// postal-sdk (MIT), pinned by full sha in k2-core's Cargo.toml.
pub use postal_sdk as sdk;

/// The `/boot-status` feature key while the server's Postal switch is on:
/// clients show the Postal tab only then.
pub const FEATURE: &str = "postal";

/// Runtime mirror of the persisted `postalEnabled` setting (the daemon
/// syncs it at boot and on every change).
static ENABLED: AtomicBool = AtomicBool::new(false);

/// Sync the server's Postal switch into this process.
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// Is Postal on for this server? **Default OFF.**
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// A new Postal id (a message or a pair): a canonical ULID.
pub fn new_id() -> String {
    ulid::Ulid::new().to_string()
}

/// The Postal network's zone: every address is `handle::<label>.postal.bot`
/// or, for a partner brand, `handle::<label>.<code>.postal.bot`.
pub const DOMAIN: &str = "postal.bot";

/// This build's Postal code: the brand file's `[mail] postal_code`, and
/// only that (never an agent's or a person's input). None for ours: plain
/// `handle::label.postal.bot` addresses.
pub fn brand_code() -> Option<&'static str> {
    crate::brand::POSTAL_CODE
}

/// The two address forms, for an answer that refuses one.
pub const ADDRESS_FORMS: &str = "handle::label.postal.bot, or handle::label.code.postal.bot for a partner brand's server";

/// The form of an address a workspace on this server claims:
/// `handle::label.postal.bot`, or with this build's code
/// `handle::label.<code>.postal.bot`.
pub fn claim_form() -> String {
    match brand_code() {
        Some(c) => format!("handle::label.{c}.{DOMAIN}"),
        None => format!("handle::label.{DOMAIN}"),
    }
}

/// The `/boot-status` feature key that says K2 builds the Postal label on
/// the `/v1` door itself (P16(c)): p5 then sends the raw body, not its own
/// `[postal …]` line. Older K2 lacks it, and p5 keeps its own label there.
pub const FEATURE_LABEL: &str = "postal-label";

/// The label prefix of the one kind of API key that may send
/// `kind: "postal"` (P15, P21). `k2 postal link-p5` mints it; `k2 api-key
/// create` refuses a label that starts with it.
pub const LINK_LABEL_PREFIX: &str = "postal-link:";

/// The label of the p5 link key for workspace `slug`.
pub fn link_label(slug: &str) -> String {
    format!("{LINK_LABEL_PREFIX}{slug}")
}

/// A Postal address, normalized (ASCII-lowercased) the way p5 does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Address {
    pub handle: String,
    /// The server's label on Postal (`initech` in `initech.postal.bot`).
    /// Never compared alone: [`Address::host_name`] is who the server is.
    pub label: String,
    /// A partner brand's code (`zz9` in `initech.zz9.postal.bot`); None
    /// for a plain server.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl Address {
    /// `handle::label.postal.bot` or `handle::label.code.postal.bot`.
    pub fn as_string(&self) -> String {
        format!("{}::{}", self.handle, self.host())
    }

    /// The host without the zone: `label`, or `label.code` (the key a
    /// server's Postal approval token is kept under).
    pub fn host_name(&self) -> String {
        host_name_of(&self.label, self.code.as_deref())
    }

    /// `label.postal.bot` or `label.code.postal.bot`.
    pub fn host(&self) -> String {
        format!("{}.{DOMAIN}", self.host_name())
    }

    /// postal-sdk's form of it (what is signed and sealed).
    pub fn sdk(&self) -> Option<sdk::address::Address> {
        sdk::address::Address::parse(&self.as_string()).ok()
    }
}

/// `label` or `label.code`: a server's host without the zone.
pub fn host_name_of(label: &str, code: Option<&str>) -> String {
    match code {
        Some(c) => format!("{label}.{c}"),
        None => label.to_string(),
    }
}

/// Parse a server's Postal host, `label[.code].postal.bot` (or the same
/// without the zone), by postal-sdk's rule: `(label, code)`.
pub fn parse_host(host: &str) -> Option<(String, Option<String>)> {
    let host = host.trim().to_ascii_lowercase();
    let host = host.strip_suffix(&format!(".{DOMAIN}")).unwrap_or(host.as_str()).to_string();
    let a = parse_address(&format!("h::{host}.{DOMAIN}"))?;
    Some((a.label, a.code))
}

impl std::fmt::Display for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.as_string())
    }
}

const HANDLE_MAX: usize = 64;

fn is_handle(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphanumeric())
        && s.len() <= HANDLE_MAX
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Labels no server may hold on the Postal network: the same list as the
/// Postal plane's.
pub const RESERVED_LABELS: &[&str] = &[
    "www",
    "api",
    "app",
    "admin",
    "dashboard",
    "account",
    "billing",
    "k2",
    "k2c",
    "connect",
    "mail",
    "smtp",
    "ns1",
    "ns2",
    "status",
    "help",
    "support",
    "blog",
    "docs",
    "k2-relay-probe",
    "cert",
    "relay",
    "edge",
    "frps",
    "db",
    "db-staging",
    "supabase",
    "dl",
    "postal",
    "postalbot",
    "frp",
    "acme",
    "probe",
];

/// Label prefixes no server may hold, as the plane's.
pub const RESERVED_LABEL_PREFIXES: &[&str] = &["turn-"];

/// A server's label on the Postal network, by the plane's rule: a DNS label
/// of 1 to 63 lowercase letters, digits and hyphens, no hyphen first or
/// last, no two in a row, not all digits, not reserved and not starting
/// with a reserved prefix.
pub fn is_label(label: &str) -> bool {
    let b = label.as_bytes();
    (1..=63).contains(&b.len())
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
        && b[0] != b'-'
        && b[b.len() - 1] != b'-'
        && !label.contains("--")
        && !b.iter().all(u8::is_ascii_digit)
        && !RESERVED_LABELS.contains(&label)
        && !RESERVED_LABEL_PREFIXES.iter().any(|p| label.starts_with(p))
}

/// Parse `handle::label.postal.bot` or `handle::label.code.postal.bot`,
/// trimmed and lowercased, by postal-sdk's grammar (handle
/// `[a-z0-9][a-z0-9_-]*`, the code `sdk::address::is_code`), the label also
/// by [`is_label`] (not reserved). Anything else, an `@`, a `*.k2.dev` host
/// or a deeper nested name included, is `None`.
pub fn parse_address(input: &str) -> Option<Address> {
    let input = input.trim();
    if input.contains('@') || input.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let a = sdk::address::Address::parse(&input.to_ascii_lowercase()).ok()?;
    (is_handle(a.handle()) && is_label(a.label())).then(|| Address {
        handle: a.handle().to_string(),
        label: a.label().to_string(),
        code: a.code().map(str::to_string),
    })
}

/// Does `s` name a Postal address (for routing and teaching lines)?
pub fn is_address(s: &str) -> bool {
    parse_address(s).is_some()
}

/// The SDK's provenance badge shape (P29, postal-sdk `badge.rs`): `p_` and
/// the first 20 lowercase hex digits of the signed envelope digest.
pub const BADGE_HEX_LEN: usize = 20;

/// Is `s` shaped like a Postal badge (`p_` + 20 lowercase hex)?
pub fn is_badge(s: &str) -> bool {
    let s = s.trim();
    s.len() == 2 + BADGE_HEX_LEN
        && s.starts_with("p_")
        && s[2..].bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_parse_like_p5() {
        let a = parse_address("Scout::Initech.Postal.Bot").expect("parses");
        assert_eq!(a, Address { handle: "scout".into(), label: "initech".into(), code: None });
        assert_eq!(a.to_string(), "scout::initech.postal.bot");
        assert_eq!(parse_address("  ops_2-x::k2n-lab.postal.bot ").expect("trims").to_string(), "ops_2-x::k2n-lab.postal.bot");
        for bad in [
            "",
            "scout",
            "scout@acme.postal.bot",
            "scout.acme.postal.bot",
            "scout::acme.k2.dev",
            "scout::alice.example.com",
            "::initech.postal.bot",
            "-scout::initech.postal.bot",
            "sc out::initech.postal.bot",
            "scout::a.b.postal.bot",
            "scout::-initech.postal.bot",
            "scout::initech.postal.bot::x",
            "scout::postal.bot",
            "scout::acmepostal.bot",
            "sc\u{202e}out::initech.postal.bot",
            "[from alice]::initech.postal.bot",
        ] {
            assert!(parse_address(bad).is_none(), "{bad:?} must not parse");
        }
        assert!(parse_address(&format!("{}::initech.postal.bot", "a".repeat(64))).is_some());
        assert!(parse_address(&format!("{}::initech.postal.bot", "a".repeat(65))).is_none());
    }

    /// A partner brand's address carries its code: parsed, compared and
    /// shown whole, never by its label alone.
    #[test]
    fn partner_addresses_carry_the_code_everywhere() {
        let a = parse_address("Rae::Lab1.ZZ9.Postal.Bot").expect("a partner address parses");
        assert_eq!(a, Address { handle: "rae".into(), label: "lab1".into(), code: Some("zz9".into()) });
        assert_eq!(a.to_string(), "rae::lab1.zz9.postal.bot");
        assert_eq!((a.host_name(), a.host()), ("lab1.zz9".to_string(), "lab1.zz9.postal.bot".to_string()));
        let plain = parse_address("rae::lab1.postal.bot").expect("the plain form parses");
        assert_eq!((plain.code.as_deref(), plain.host_name()), (None, "lab1".to_string()));
        assert_ne!(a, plain, "the same label under a code is another address");
        assert_ne!(a.host_name(), plain.host_name());
        assert_eq!(a.sdk().expect("the SDK takes it").code(), Some("zz9"));
        assert_eq!(serde_json::to_value(&a).expect("json")["code"], "zz9");
        assert!(serde_json::to_value(&plain).expect("json").get("code").is_none(), "a plain address keeps its old JSON");
        for bad in [
            "rae::lab1.z.postal.bot",
            "rae::lab1.9zz.postal.bot",
            "rae::lab1.zz-9.postal.bot",
            "rae::lab1.k5.postal.bot",
            "rae::lab1.cert.postal.bot",
            "rae::lab1.zz9.x1.postal.bot",
            "rae::acme.zz9.postal.bot",
            "rae::.zz9.postal.bot",
            "rae::lab1.zz9postal.bot",
        ] {
            assert!(parse_address(bad).is_none(), "{bad:?} must not parse");
        }
        assert_eq!(parse_host("Lab1.ZZ9.postal.bot"), Some(("lab1".into(), Some("zz9".into()))));
        assert_eq!(parse_host("lab1.zz9"), Some(("lab1".into(), Some("zz9".into()))));
        assert_eq!(parse_host("lab1.postal.bot"), Some(("lab1".into(), None)));
        assert_eq!(parse_host("lab1.k5.postal.bot"), None);
    }

    /// The brand file's code rule (crates/k2-brand brand_file_mail.rs) is
    /// the SDK's: every SDK-reserved code and label is reserved there, and
    /// this build's own code (if any) is one the SDK parses.
    #[test]
    fn the_brand_code_rule_is_the_sdks() {
        let brand = include_str!("../../../k2-brand/src/brand_file_mail.rs");
        for w in sdk::address::RESERVED_CODES.iter().chain(sdk::address::RESERVED_LABELS) {
            assert!(brand.contains(&format!("{w:?},")), "{w:?} is reserved in the brand file's rule too");
        }
        if let Some(c) = brand_code() {
            assert!(sdk::address::is_code(c), "this build's Postal code {c:?} is one the SDK parses");
        }
    }

    #[test]
    fn labels_follow_the_planes_dns_label_rule() {
        let ok = |l: &str| parse_address(&format!("scout::{l}.postal.bot")).is_some();
        let (l63, l64) = ("a".repeat(63), "a".repeat(64));
        // z3 is a live label: one and two characters parse.
        for good in ["z3", "a", "ab", "k2n-lab", "a1-b2", "0a", l63.as_str()] {
            assert!(is_label(good) && ok(good), "{good:?} must parse");
        }
        assert!(ok("Z3"), "lowercased first");
        for bad in ["", "-a", "a-", "a.b", "a--b", "123", "7", "turn-x", "turn-", "a_b", "a b", "\u{e9}t\u{e9}", l64.as_str()] {
            assert!(!is_label(bad) && !ok(bad), "{bad:?} must not parse");
        }
        for name in RESERVED_LABELS {
            assert!(!is_label(name) && !ok(name), "reserved {name:?} must not parse");
        }
        assert_eq!(RESERVED_LABELS.len(), 33, "the plane's list, all of it");
        // Not prefixes: a reserved name inside a longer label is fine.
        assert!(ok("acme-box") && ok("wwwx") && ok("returns"));
    }

    #[test]
    fn badges_are_p_and_twenty_lowercase_hex() {
        assert!(is_badge("p_3f9a0c41d27be6058a1c"));
        assert!(!is_badge("p_3F9A0C41D27BE6058A1C"), "uppercase is not the SDK's form");
        assert!(!is_badge("p_3f9a0c41d27be6058a1"), "19 digits");
        assert!(!is_badge("p_3f9a0c41d27be6058a1cc"), "21 digits");
        assert!(!is_badge("m_3f9a0c41d2"));
        assert!(!is_badge("p_3f9a0c41d27be6058a1g"));
    }

    #[test]
    fn the_link_label_is_the_prefix_and_the_slug() {
        assert_eq!(link_label("scout"), "postal-link:scout");
        assert!(link_label("x").starts_with(LINK_LABEL_PREFIX));
    }
}
