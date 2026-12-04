//! Every prefix of a secret K2 issues or carries: the one list each
//! redaction and secret check reads (tool lines, App request paths, App
//! refusal lines, the product-feedback scrub, secret paths, permission
//! cards). Lists that *accept* or *allow* a token (the voice signalling
//! door's bearers, what a vault handoff refuses to carry) stay narrow and
//! are checked against this one in their tests.
//!
//! A new kind of token gets its prefix here, and every one of those lists
//! covers it at once. Not here: prefixes that name something public or
//! non-secret (`k2pk_` publishable keys, `k2v_ph_` vault placeholders,
//! `k2d_`, `k2ch_`, `k2cb_`, `k2hca_`, `k2mcb_` idempotency keys).

/// Each prefix once. No prefix starts another (`k2sk_` and `k2skn_` differ
/// at the fourth byte), so the order is free.
pub const ALL: &[&str] = &[
    // App passes and keys: an App user's pass, an API key, a device's
    // refresh token, a pending pass that only sets the password.
    "k2skn_",
    "k2sk_",
    "k2skr_",
    "k2vrf_",
    // Sign-in door: the one-time code, set-password and invite tokens, a
    // login's password reset link, the Connect change-password ticket.
    "k2lgn_",
    "k2chg_",
    "k2inv_",
    "k2pr_",
    "k2pct_",
    // Remote-session grants, hosted-session tokens.
    "k2rs_",
    "k2hs_",
    // File transfers: upload and download tokens.
    "k2up_",
    "k2dn_",
    // K2 Connect's control-plane token (`k2c_pd_` included), an App's
    // download-host token, K2 Web's download stats token.
    "k2c_",
    "k2dl_",
    "k2dlr_",
    // Vault confirm tokens, the chat-pass handoff code, a desktop ticket,
    // a stream token, email-verify confirm and stop links, the outbound
    // `k2pp_` key agent templates refuse.
    "k2vc_",
    "k2sho_",
    "k2dt_",
    "k2st_",
    "k2ev_",
    "k2es_",
    "k2pp_",
    // Coming with SSO and MFA (0.47.x): reserved now so every list
    // already covers them.
    "k2mfa_",
    "k2sso_",
    // Sew, K2's chat engine: a member's session and a call credential.
    // Sew mints them; K2 holds them and passes them on (Home chat, the
    // voice signalling door).
    "sews_",
    "sewcc_",
];

/// The characters a secret sits behind inside one word: a path or query
/// (`/x?t=<tok>&u=…#<tok>`), a `key:value` or list (`id:<tok>`,
/// `a,<tok>`), JSON with no spaces (`{"t":"<tok>"}`). A list that matches
/// prefixes word by word also checks each piece between these.
pub const JOINS: &[char] = &['/', '?', '&', '#', '=', ':', ',', ';', '"', '\'', '{', '}', '[', ']', '(', ')', '<', '>', '`'];

/// Does `s` start with a K2 secret prefix? Returns it.
pub fn prefix_of(s: &str) -> Option<&'static str> {
    ALL.iter().copied().find(|p| s.starts_with(p))
}

/// A sample secret for `prefix` that only a prefix rule catches: 12
/// lowercase hex characters, too short and too plain for a list's
/// long-token, entropy or hex rules. For the tests that each list redacts
/// every prefix.
pub fn sample(prefix: &str) -> String {
    format!("{prefix}deadbeef1234")
}

/// A sample secret for `prefix` in the shape most K2 secrets have: 43
/// base62 characters (for lists that match K2 tokens by that shape).
pub fn sample_43(prefix: &str) -> String {
    format!("{prefix}{}", "a1B2c3D4e5".repeat(4) + "xYz")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_prefix_once_shaped_k2_and_none_starts_another() {
        for (i, p) in ALL.iter().enumerate() {
            let head = if p.starts_with("k2") { "k2" } else { "sew" };
            assert!(p.starts_with(head) && p.ends_with('_') && p.len() > head.len() + 1, "{p}: k2… or Sew's sew…");
            assert!(p[head.len()..p.len() - 1].bytes().all(|b| b.is_ascii_lowercase()), "{p}: lowercase letters before _");
            assert!(!p.contains(JOINS), "{p}: a join character would split the token");
            for (j, q) in ALL.iter().enumerate() {
                if i != j {
                    assert!(!q.starts_with(p), "{p} starts {q}: a list matching the first would miss the rest");
                }
            }
        }
    }

    #[test]
    fn the_coming_sso_and_mfa_prefixes_are_listed() {
        assert!(ALL.contains(&"k2mfa_") && ALL.contains(&"k2sso_"));
    }

    #[test]
    fn prefix_of_names_the_prefix_and_sample_carries_it() {
        for p in ALL {
            assert_eq!(prefix_of(&sample(p)), Some(*p));
            let long = sample_43(p);
            assert_eq!(long.len(), p.len() + 43);
            assert_eq!(prefix_of(&long), Some(*p));
        }
        assert_eq!(prefix_of("k2d_0123"), None);
        assert_eq!(prefix_of("k2pk_0123"), None);
        assert_eq!(prefix_of("task-list"), None);
    }
}
