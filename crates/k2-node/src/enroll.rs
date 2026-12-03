//! Enrollment by code (§7.2 manual path, CN1).
//!
//! The owner gives the node `ABCDE-FGHJK.0123456789abcdef`: a one-time
//! code plus the first 16 hex of the controller's fingerprint. The node
//! sends only the code's binding hash and its public key; the controller
//! answers with its key, a fresh nonce and a signature over the node's
//! fingerprint. The node refuses any controller whose fingerprint doesn't
//! start with the prefix, then both sides show the same SAS.

use std::collections::BTreeMap;

use k2_node_proto::crypto::{self, SigningKey};
use k2_node_proto::frames::{self, EnrollProof, EnrollRequest, HandshakeFrame, Refused, HANDSHAKE_SECS, PROTOCOL};
use k2_node_proto::pairing::{self, EnrollString};
use tokio_tungstenite::tungstenite::Message;

use crate::identity::Pin;
use crate::node::NODE_VERSION;
use crate::session::{parse_hs, recv_text, send_hs};

/// Node names: `mini-1`, `laptop-a`.
pub fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 32
        && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && n.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
}

/// How the node proves the owner sent it.
#[derive(Debug, Clone)]
pub enum Credential {
    /// `ABCDE-FGHJK.0123456789abcdef` from `k2 compute node add`.
    Code(EnrollString),
    /// A control-plane ticket (one-click, same Connect account).
    Ticket(k2_node_proto::ticket::Ticket),
    /// A code's binding and fingerprint prefix, without the code: how the
    /// node enrols with a second server (`servers.add` carries only the
    /// binding, V79; prd-compute-shared-queue-v1 §4.1). `fp` (0.46.20, a
    /// share by assign): the server's full key, which must match exactly.
    Binding { binding: String, fp_prefix: String, fp: Option<String> },
}

impl Credential {
    fn binding(&self) -> String {
        match self {
            Credential::Code(e) => pairing::code_binding(&e.code),
            Credential::Ticket(t) => t.binding(),
            Credential::Binding { binding, .. } => binding.clone(),
        }
    }

    /// The fingerprint prefix the server's key must start with (the code
    /// paths; a ticket names its host instead).
    fn fp_prefix(&self) -> Option<&str> {
        match self {
            Credential::Code(e) => Some(&e.controller_fp_prefix),
            Credential::Binding { fp_prefix, .. } => Some(fp_prefix),
            Credential::Ticket(_) => None,
        }
    }
}

/// The host a ticket's controller answers at: a full host as given, or a
/// bare label under this brand's box zone (`zones.label`), lowercase.
pub fn ticket_host(controller_sub: &str) -> String {
    let sub = controller_sub.to_ascii_lowercase();
    if sub.contains('.') {
        sub
    } else {
        format!("{sub}.{}", k2_brand::zones::LABEL)
    }
}

/// A ticket names its controller by subdomain; the URL we dial must be
/// exactly that host over https (web TLS proves the host; there is no
/// fingerprint prefix on this path). In a brand that isn't ours a bare
/// label that is reserved (`k2_brand::label_is_reserved`: the brand's
/// site, mail and other names no server takes) is never a controller.
pub fn ticket_url_ok(url: &str, controller_sub: &str) -> bool {
    let bare = controller_sub.to_ascii_lowercase();
    if k2_brand::REFUSES_RESERVED_LABELS && !bare.contains('.') && k2_brand::label_is_reserved(&bare) {
        return false;
    }
    let Some(rest) = url.trim_end_matches('/').strip_prefix("https://") else { return false };
    let host = rest.split(['/', ':']).next().unwrap_or("").to_ascii_lowercase();
    host == ticket_host(controller_sub) && !rest.contains('@')
}

pub struct Enrolled {
    pub pin: Pin,
    /// Display form (`482 913`).
    pub sas: String,
    /// The server's word for the node now: `pending` (waits for the
    /// owner), or `active` (a seat, a share, a pre-approved join link).
    pub state: String,
}

/// Run the enroll exchange on an open socket.
pub async fn enroll_on<S>(
    ws: &mut S,
    key: &SigningKey,
    controller_base: &str,
    cred: &Credential,
    name: &str,
    labels: &BTreeMap<String, String>,
    now: i64,
) -> Result<Enrolled, String>
where
    S: futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
        + futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + Unpin,
{
    enroll_shared(ws, key, controller_base, cred, name, labels, now, None).await
}

/// [`enroll_on`] for a second server on a shared node: `shared_by` is the
/// owner server's label (`EnrollRequest.shared_by`, protocol 3; an old
/// server ignores it). `None` sends today's frame exactly.
#[allow(clippy::too_many_arguments)]
pub async fn enroll_shared<S>(
    ws: &mut S,
    key: &SigningKey,
    controller_base: &str,
    cred: &Credential,
    name: &str,
    labels: &BTreeMap<String, String>,
    now: i64,
    shared_by: Option<&str>,
) -> Result<Enrolled, String>
where
    S: futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
        + futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + Unpin,
{
    // A hostname (`Box_A`, `DESKTOP-AB12CD`) becomes a node name by the
    // server's own rule (k2_node_proto::names); the server may still add
    // a suffix, and the name it gives back is the one kept.
    let derived;
    let name = if valid_name(name) {
        name
    } else {
        derived = k2_node_proto::names::from_hostname(name);
        if !valid_name(&derived) {
            return Err(format!("node name {name:?}: use 1-32 of a-z, 0-9 and -"));
        }
        derived.as_str()
    };
    let binding = cred.binding();
    let node_fp = key.fingerprint();
    let ticket = match cred {
        Credential::Code(_) | Credential::Binding { .. } => None,
        Credential::Ticket(t) => {
            if t.node_fp != node_fp {
                return Err(format!(
                    "the ticket was made for node key {}…, but this node's key is {}…; ask for a new ticket",
                    t.node_fp.get(..16).unwrap_or(""),
                    &node_fp[..16]
                ));
            }
            if t.node_name != name {
                return Err(format!("the ticket names this node {:?}, not {name:?}", t.node_name));
            }
            if !ticket_url_ok(controller_base, &t.controller_sub) {
                return Err(format!(
                    "the ticket is for {}; dial https://{} (got {controller_base})",
                    t.controller_sub,
                    ticket_host(&t.controller_sub)
                ));
            }
            Some(t.encode()?)
        }
    };
    let fut = async {
        send_hs(ws, &HandshakeFrame::EnrollRequest(EnrollRequest {
            shared_by: shared_by.map(str::to_string),
            code_binding: binding.clone(),
            node_public_key_pem: key.spki_pem(),
            name: name.to_string(),
            labels: labels.clone(),
            protocol: PROTOCOL,
            node_version: NODE_VERSION.to_string(),
            ticket: ticket.clone(),
        }))
        .await?;
        let ch = match parse_hs(&recv_text(ws).await?)? {
            HandshakeFrame::EnrollChallenge(c) => c,
            HandshakeFrame::Refused(r) => return Err(refused_msg(&r)),
            other => return Err(format!("protocol_error: expected enroll_challenge, got {other:?}")),
        };
        let controller_fp = crypto::fingerprint_of_spki_pem(&ch.controller_public_key_pem)?;
        if let Some(prefix) = cred.fp_prefix() {
            let ok = match cred {
                Credential::Code(enroll) => enroll.matches_controller(&controller_fp),
                // A share by assign: the owner signed the partner's full
                // key; a key that only shares its prefix is refused (U4).
                Credential::Binding { fp: Some(full), .. } => crypto::ct_eq(full.as_bytes(), controller_fp.as_bytes()),
                _ => !prefix.is_empty() && controller_fp.len() == 64 && controller_fp.starts_with(prefix),
            };
            if !ok {
                let _ = send_hs(ws, &HandshakeFrame::Refused(Refused {
                    code: "controller_mismatch".into(),
                    message: "controller fingerprint doesn't match the enroll string".into(),
                }))
                .await;
                return Err(format!(
                    "this controller's fingerprint starts with {}, not {} as the enroll string says. Refusing: \
                     something between this machine and the controller may be impersonating it.",
                    &controller_fp[..16],
                    prefix
                ));
            }
        }
        let spki = crypto::pem_decode("PUBLIC KEY", &ch.controller_public_key_pem)?;
        if !crypto::verify_domain(
            &spki,
            frames::DOMAIN_ENROLL_CONTROLLER,
            &[node_fp.as_bytes(), ch.enroll_nonce.as_bytes(), binding.as_bytes(), controller_fp.as_bytes()],
            &ch.sig,
        ) {
            let _ = send_hs(ws, &HandshakeFrame::Refused(Refused { code: "bad_signature".into(), message: "enroll signature is bad".into() })).await;
            return Err("the controller's enroll signature doesn't verify for this node's key; refusing".into());
        }
        let sig = key.sign_domain(
            frames::DOMAIN_ENROLL_NODE,
            &[controller_fp.as_bytes(), ch.enroll_nonce.as_bytes(), binding.as_bytes(), node_fp.as_bytes()],
        )?;
        send_hs(ws, &HandshakeFrame::EnrollProof(EnrollProof { sig })).await?;
        let done = match parse_hs(&recv_text(ws).await?)? {
            HandshakeFrame::EnrollDone(d) => d,
            HandshakeFrame::Refused(r) => return Err(refused_msg(&r)),
            other => return Err(format!("protocol_error: expected enroll_done, got {other:?}")),
        };
        if done.node_id != ch.node_id {
            return Err("protocol_error: node id changed during enrollment".into());
        }
        let sas = pairing::display_sas(&pairing::compute_sas(&controller_fp, &node_fp, &ch.enroll_nonce, &binding));
        let state = done.state.clone();
        let pin = Pin {
            controller_fp,
            controller_public_key_pem: ch.controller_public_key_pem.clone(),
            routes: vec![controller_base.trim_end_matches('/').to_string()],
            node_id: done.node_id,
            name: done.name,
            enrolled_at: now,
            sas: sas.clone(),
            revoked: false,
            revoked_reason: None,
            labels: labels.clone(),
            confirmed: false,
        };
        Ok(Enrolled { pin, sas, state })
    };
    match tokio::time::timeout(std::time::Duration::from_secs(HANDSHAKE_SECS * 2), fut).await {
        Err(_) => Err("enrollment timed out".into()),
        Ok(r) => r,
    }
}

fn refused_msg(r: &Refused) -> String {
    let hint = match r.code.as_str() {
        "code_invalid" => " (wrong or used code: mint a new one with `k2 compute node add` on the controller)",
        "code_locked" => " (too many wrong codes: mint a new one on the controller)",
        "name_taken" => " (pick another --name)",
        "already_enrolled" => " (that server still has this node from before, e.g. after a revoke: on that server run `k2 compute node remove <node>` for its old entry; the node retries on its own)",
        "compute_off" => " (compute nodes are off on the controller: K2_COMPUTE)",
        "ticket_invalid" => " (the one-click ticket was refused: get a new one, or use an enroll code)",
        "ticket_unsupported" => " (this controller doesn't take one-click tickets yet: use an enroll code)",
        _ => "",
    };
    format!("controller refused: {}: {}{hint}", r.code, r.message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(valid_name("mini-1"));
        assert!(valid_name("laptop-a"));
        assert!(!valid_name("-x"));
        assert!(!valid_name("Mini"));
        assert!(!valid_name(""));
        assert!(!valid_name(&"a".repeat(33)));
    }

    #[test]
    fn ticket_urls_must_be_the_ticket_host_over_https() {
        // Under this build's box zone (k2.dev in brand k2, k5.dev in k5),
        // with a label any server can take.
        let z = k2_brand::zones::LABEL;
        assert!(ticket_url_ok(&format!("https://zoe.{z}"), "zoe"));
        assert!(ticket_url_ok(&format!("https://Zoe.{z}/"), "zoe"));
        assert!(ticket_url_ok("https://box.example.com:443", "box.example.com"));
        assert!(!ticket_url_ok(&format!("http://zoe.{z}"), "zoe"));
        assert!(!ticket_url_ok(&format!("https://evil.{z}"), "zoe"));
        assert!(!ticket_url_ok(&format!("https://zoe.{z}.evil.com"), "zoe"));
        assert!(!ticket_url_ok(&format!("https://x@zoe.{z}"), "zoe"));
        assert!(!ticket_url_ok("https://192.168.1.5:38471", "zoe"));
        if k2_brand::BRAND_ID == "k2" {
            assert!(ticket_url_ok("https://acme.k2.dev", "acme"), "brand k2 keeps k2.dev's older labels");
        }
        if k2_brand::BRAND_ID == "k5" {
            assert!(!ticket_url_ok("https://zoe.k2.dev", "zoe"), "a k5 node's bare label is under k5.dev");
            assert!(!ticket_url_ok("https://acme.k5.dev", "acme"), "acme is reserved under k5.dev");
        }
    }

    /// A brand that isn't ours never takes a reserved bare label (its site,
    /// its mail, a label it lists as its own) as a ticket's controller; ours
    /// do, as before. A full host is checked as given in every brand.
    #[test]
    fn brand_rule_enrol_refuses_a_reserved_controller_label() {
        let zone = k2_brand::zones::LABEL;
        let mut reserved = vec!["www", "mail", "edge", "b1", "42"];
        reserved.extend(k2_brand::zones::RESERVED.iter().copied());
        for l in reserved {
            let url = format!("https://{l}.{zone}");
            assert_eq!(ticket_url_ok(&url, l), !k2_brand::REFUSES_RESERVED_LABELS, "{l}");
            assert_eq!(ticket_url_ok(&url, &l.to_ascii_uppercase()), !k2_brand::REFUSES_RESERVED_LABELS, "{l} in capitals");
            assert!(ticket_url_ok(&url, &format!("{l}.{zone}")), "{l} as a full host");
        }
        assert!(ticket_url_ok(&format!("https://box1.{zone}"), "box1"));
    }
}
