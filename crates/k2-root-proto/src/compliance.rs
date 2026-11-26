//! The `compliance` namespace (protocol 20, `namespaces.compliance`): one
//! read-only op for the SOC 2 report card's Linux firewall line (build pack
//! `build-k5-report-card-r0-v1` §4.12, §4.6 `encryption.firewall`).
//!
//! `compliance nft-input-policy` takes no argument and no stdin. As root it
//! runs exactly [`NFT`] [`NFT_ARGS`] (`nft -j list chains`, never `list
//! ruleset`: sets can be many MB), reads at most [`NFT_MAX_BYTES`] of its
//! stdout, kills it after [`NFT_TIMEOUT_MS`], discards its stderr, and
//! parses the chains here ([`input_chains`]). It also reads the two fixed
//! legacy x_tables files ([`LEGACY_IPV4`], [`LEGACY_IPV6`]) for table names
//! only ([`legacy_names`]). The reply is:
//!
//! `{"chains": [{"family", "table", "chain", "hook", "policy"}], "legacy":
//! {"ipv4": [...], "ipv6": [...]}, "bytes": <n>}`
//!
//! Only base chains with `hook: input` in the `ip`, `ip6` and `inet`
//! families are kept; never sets, elements or rules (R-8). The family is
//! returned so the card can require `drop` in every family (an IPv4 drop
//! next to an IPv6 accept never passes).
//!
//! Class `daemon` (never `open`: any process running as the daemon's user
//! could call an `open` verb through sudo, F-2). It takes no lock.

use serde::Serialize;
use serde_json::Value;

/// The one program the op runs (the same `nft` the `apps` namespace uses).
pub const NFT: &str = crate::apps::NFT;
/// Its fixed argv. Nothing from the caller ever reaches it.
pub const NFT_ARGS: &[&str] = &["-j", "list", "chains"];
/// The cap on bytes read from `nft`'s stdout. Past it the helper stops
/// reading, kills `nft` and answers [`ERR_TRUNCATED`].
pub const NFT_MAX_BYTES: usize = 64 * 1024;
/// The helper kills its own `nft` child after this (the daemon's
/// kill-on-drop kills only the non-root `sudo`, not the root child).
pub const NFT_TIMEOUT_MS: u64 = 5_000;
/// The legacy x_tables IPv4 table list (exists only while the legacy
/// modules are loaded; read without running iptables or loading a module).
pub const LEGACY_IPV4: &str = "/proc/net/ip_tables_names";
/// The legacy x_tables IPv6 table list.
pub const LEGACY_IPV6: &str = "/proc/net/ip6_tables_names";
/// Bytes read from each legacy file (a handful of table names).
pub const LEGACY_MAX_BYTES: usize = 4096;
/// The families whose input base chains count.
pub const FAMILIES: &[&str] = &["ip", "ip6", "inet"];
/// The one line the helper logs when `nft` wrote anything to stderr. None
/// of the stderr bytes are ever kept, returned or logged (C-f).
pub const STDERR_LINE: &str = "nft wrote to stderr; discarded";
/// That line as the helper's journal entry (one JSON object, like every
/// other helper line, so `helper audit-tail` shows it).
pub const STDERR_LOG_LINE: &str =
    r#"{"ns":"compliance","verb":"compliance nft-input-policy","note":"nft wrote to stderr; discarded"}"#;
/// At most this many input chains are returned.
pub const MAX_CHAINS: usize = 256;
/// Table and chain names longer than this, or with other characters than
/// nft identifiers use, are returned as [`NAME_REDACTED`].
pub const MAX_NAME: usize = 64;
/// What a name that isn't a plain nft identifier is returned as.
pub const NAME_REDACTED: &str = "(name not shown)";

/// The op's fixed refusals. The daemon matches these words; it never keeps
/// the text (R-9).
pub const ERR_TRUNCATED: &str = "nft-input-policy: truncated (nft output over 64 KiB)";
pub const ERR_TIMEOUT: &str = "nft-input-policy: timed out (nft killed)";
pub const ERR_NFT_MISSING: &str = "nft-input-policy: nft not installed";
pub const ERR_NFT_FAILED: &str = "nft-input-policy: nft failed";
pub const ERR_PARSE: &str = "nft-input-policy: nft output not readable";

/// One input base chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InputChain {
    /// `ip`, `ip6` or `inet`.
    pub family: String,
    pub table: String,
    pub chain: String,
    /// Always `input`.
    pub hook: String,
    /// `drop`, `accept` (also when nft printed none: its default), or
    /// `other`.
    pub policy: String,
}

/// A table or chain name as returned: an nft identifier, else
/// [`NAME_REDACTED`].
pub fn name_token(v: Option<&Value>) -> String {
    match v.and_then(Value::as_str) {
        Some(s)
            if !s.is_empty()
                && s.len() <= MAX_NAME
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'/')) =>
        {
            s.to_string()
        }
        _ => NAME_REDACTED.to_string(),
    }
}

/// The input base chains in `nft -j list chains` output. Every other
/// object (metainfo, regular chains, other hooks and families, and any
/// table, set or rule object) is skipped unread. `Err` when the bytes
/// aren't nft's JSON.
pub fn input_chains(bytes: &[u8]) -> Result<Vec<InputChain>, &'static str> {
    let v: Value = serde_json::from_slice(bytes).map_err(|_| "not json")?;
    let items = v.get("nftables").and_then(Value::as_array).ok_or("no nftables array")?;
    let mut out = Vec::new();
    for it in items {
        let Some(c) = it.get("chain").filter(|c| c.is_object()) else {
            continue;
        };
        if c.get("hook").and_then(Value::as_str) != Some("input") {
            continue;
        }
        let Some(family) = c.get("family").and_then(Value::as_str).filter(|f| FAMILIES.contains(f)) else {
            continue;
        };
        let policy = match c.get("policy").and_then(Value::as_str) {
            Some("drop") => "drop",
            // nft's default for a base chain is accept.
            Some("accept") | None => "accept",
            Some(_) => "other",
        };
        if out.len() == MAX_CHAINS {
            return Err("too many input chains");
        }
        out.push(InputChain {
            family: family.to_string(),
            table: name_token(c.get("table")),
            chain: name_token(c.get("name")),
            hook: "input".to_string(),
            policy: policy.to_string(),
        });
    }
    Ok(out)
}

/// Table names in a legacy `/proc/net/ip*_tables_names` file: one per
/// line; anything that isn't a short lowercase name is skipped.
pub fn legacy_names(bytes: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && l.len() <= 32 && l.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
        .take(16)
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chain(family: &str, table: &str, name: &str, hook: Option<&str>, policy: Option<&str>) -> Value {
        let mut c = serde_json::json!({"family": family, "table": table, "name": name, "handle": 1});
        if let Some(h) = hook {
            c["type"] = "filter".into();
            c["hook"] = h.into();
            c["prio"] = 0.into();
        }
        if let Some(p) = policy {
            c["policy"] = p.into();
        }
        serde_json::json!({"chain": c})
    }

    fn doc(items: Vec<Value>) -> Vec<u8> {
        let mut all = vec![serde_json::json!({"metainfo": {"version": "1.0.9", "json_schema_version": 1}})];
        all.extend(items);
        serde_json::to_vec(&serde_json::json!({"nftables": all})).unwrap()
    }

    #[test]
    fn the_argv_is_exactly_nft_j_list_chains() {
        assert_eq!(NFT, "/usr/sbin/nft");
        assert_eq!(NFT_ARGS, &["-j", "list", "chains"]);
        assert!(!NFT_ARGS.contains(&"ruleset"));
        assert_eq!(NFT_MAX_BYTES, 65_536);
        assert_eq!(LEGACY_IPV4, "/proc/net/ip_tables_names");
        assert_eq!(LEGACY_IPV6, "/proc/net/ip6_tables_names");
        assert!(STDERR_LOG_LINE.contains(STDERR_LINE));
        assert!(serde_json::from_str::<Value>(STDERR_LOG_LINE).is_ok());
    }

    /// Only input base chains in ip, ip6 and inet; the family is kept.
    #[test]
    fn only_input_base_chains_in_ip_families_are_kept() {
        let bytes = doc(vec![
            chain("inet", "filter", "input", Some("input"), Some("drop")),
            chain("inet", "filter", "forward", Some("forward"), Some("drop")),
            chain("inet", "k2app", "output", Some("output"), Some("accept")),
            chain("inet", "filter", "my_rules", None, None),
            chain("ip6", "filter", "INPUT", Some("input"), Some("accept")),
            chain("ip", "filter", "INPUT", Some("input"), Some("drop")),
            chain("bridge", "filter", "input", Some("input"), Some("accept")),
            chain("netdev", "filter", "ingress", Some("ingress"), Some("accept")),
        ]);
        let got = input_chains(&bytes).unwrap();
        let fam: Vec<(&str, &str, &str)> =
            got.iter().map(|c| (c.family.as_str(), c.chain.as_str(), c.policy.as_str())).collect();
        assert_eq!(fam, vec![("inet", "input", "drop"), ("ip6", "INPUT", "accept"), ("ip", "INPUT", "drop")]);
        assert!(got.iter().all(|c| c.hook == "input"));
    }

    /// A missing policy is nft's default (accept); an unknown one is
    /// `other`; never read as drop.
    #[test]
    fn a_missing_policy_is_accept() {
        let got = input_chains(&doc(vec![
            chain("inet", "filter", "input", Some("input"), None),
            chain("ip", "filter", "input", Some("input"), Some("weird")),
        ]))
        .unwrap();
        assert_eq!(got[0].policy, "accept");
        assert_eq!(got[1].policy, "other");
    }

    /// Set objects and their elements (and rules) are never read into the
    /// reply; odd names are not echoed.
    #[test]
    fn sets_elements_and_odd_names_never_come_back() {
        let canary = "ghp_setelementcanary0000000000000000000";
        let mut items = vec![chain("inet", "filter", "input", Some("input"), Some("drop"))];
        items.push(serde_json::json!({"set": {"family": "inet", "table": "filter", "name": "allow", "elem": [canary]}}));
        items.push(serde_json::json!({"rule": {"family": "inet", "table": "filter", "chain": "input", "expr": [{"match": {"right": canary}}]}}));
        items.push(chain("ip", &format!("t {canary}"), "input", Some("input"), Some("drop")));
        let got = input_chains(&doc(items)).unwrap();
        let text = serde_json::to_string(&got).unwrap();
        assert!(!text.contains(canary), "{text}");
        assert_eq!(got[1].table, NAME_REDACTED);
    }

    #[test]
    fn not_nft_json_is_an_error() {
        assert!(input_chains(b"Error: Could not process rule").is_err());
        assert!(input_chains(b"{\"other\": []}").is_err());
        assert_eq!(input_chains(&doc(vec![])).unwrap(), Vec::<InputChain>::new());
    }

    #[test]
    fn legacy_names_are_table_names_only() {
        assert_eq!(legacy_names(b"filter\nnat\n"), vec!["filter", "nat"]);
        assert_eq!(legacy_names(b"filter\n<script>\nmangle"), vec!["filter", "mangle"]);
        assert!(legacy_names(b"").is_empty());
    }
}
