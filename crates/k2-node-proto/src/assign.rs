//! Share a node by assigning it (prd-compute-share-by-assign-v1 §5.7–§5.9).
//!
//! The node's owner signs an **offer statement** in person with the
//! node-admin approval key (the key the node's root already pins). After
//! the partner accepts, the owner server sends `servers.assign` carrying
//! that statement; the root executor takes the statement's signature as the
//! Privileged approval, at remote admin `policy` (Q1), when every check in
//! [`check_assign`] and the executor's own checks pass.
//!
//! **What the signature covers:** `signed_bytes(DOMAIN_ASSIGN, [canonical
//! JSON of the statement])`. The domain is separate from every other use
//! of the approval key (a command, a plan, a seat), so no other signature
//! of that key reads as an assign, and an assign never reads as anything
//! else. The statement names this node's full key, the owner server's full
//! key, the partner's host and full key, the trust, the full limits, the
//! share's length, its Priority word, the offer's expiry and a one-time id.
//!
//! `servers.max` (the owner's optional cap on servers, §9) is here too: its
//! cap lives in the node's `queue.toml`, never in `servers.toml` (a new key
//! there would break a rolled-back node; vs-live V2).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::admin::{code, AdminRefusal, ApprovalKey, CLOCK_SKEW_SECS};
use crate::share::{valid_fp, JobClass, Network, ShareLimits, Trust, MAX_SLOTS};

/// The approval key's domain for an assign statement.
pub const DOMAIN_ASSIGN: &str = "k2-node-assign-v1";
/// Statement version.
pub const ASSIGN_V: u32 = 1;
/// Offer feature: this node takes `servers.assign` and `servers.max`.
pub const FEATURE_SERVERS_ASSIGN: &str = "servers-assign";
pub const VERB_ASSIGN: &str = "servers.assign";
pub const VERB_MAX: &str = "servers.max";
/// An offer is good for at most this long after the owner approved it.
pub const MAX_VALID_SECS: i64 = 30 * 24 * 3600;
/// The default offer life (7 days).
pub const DEFAULT_VALID_SECS: i64 = 7 * 24 * 3600;
/// The longest share an offer may give (the `servers.add` range).
pub const MAX_FOR_SECS: i64 = 366 * 24 * 3600;

/// Refusal codes of the assign path (besides the admin codes it reuses:
/// `remote_admin_off`, `wrong_node`, `replayed`, `bad_args`).
pub mod codes {
    pub const BAD_SIGNATURE: &str = "bad_signature";
    pub const OFFER_EXPIRED: &str = "offer_expired";
}

/// The partner as the owner signed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AssignServer {
    /// Its host as this owner server paired it (`partner.k2.dev`).
    pub host: String,
    /// Its compute (controller) key, full 64 hex, from `hello/1`.
    pub controller_fp: String,
}

/// `ShareLimits` as the signed statement carries it: the same fields,
/// none unknown (the Steward's round-2 note).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictLimits {
    weight: u32,
    top_class: JobClass,
    gate: bool,
    exclusive: bool,
    max_running: u32,
    max_queued: u32,
    cpu_hours_day: u32,
    max_job_secs: u64,
    max_cpus: u32,
    max_mem_gb: u32,
    disk_gb: u32,
    network: Network,
}

fn strict_limits<'de, D: serde::Deserializer<'de>>(d: D) -> Result<ShareLimits, D::Error> {
    let l = StrictLimits::deserialize(d)?;
    Ok(ShareLimits {
        weight: l.weight,
        top_class: l.top_class,
        gate: l.gate,
        exclusive: l.exclusive,
        max_running: l.max_running,
        max_queued: l.max_queued,
        cpu_hours_day: l.cpu_hours_day,
        max_job_secs: l.max_job_secs,
        max_cpus: l.max_cpus,
        max_mem_gb: l.max_mem_gb,
        disk_gb: l.disk_gb,
        network: l.network,
    })
}

/// Is `sent` (the statement as it came) exactly the canonical form of what
/// parsed? The primary gate: the signature is checked over the parsed
/// form's bytes, so any field a second reader could see differently must
/// fail here.
pub fn sent_is_canonical(st: &AssignStatement, sent: &Value) -> Result<bool, String> {
    Ok(st.canonical()? == crate::canonical::to_vec(sent)?)
}

/// The owner's signed offer (§5.7). Canonical JSON is what is signed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AssignStatement {
    /// Always [`DOMAIN_ASSIGN`] (also inside the signed bytes).
    pub domain: String,
    pub v: u32,
    /// 128 random bits, 32 lowercase hex: used once per node.
    pub assign_id: String,
    /// The node's full key.
    pub node_fp: String,
    /// The owner server's full compute key (root's pinned controller).
    pub owner_fp: String,
    pub server: AssignServer,
    pub trust: Trust,
    /// The full share (never overrides). Read strictly: a field the node
    /// doesn't know is refused here (a second layer under the canonical
    /// check), while `ShareLimits` itself stays lenient for mirror rows
    /// and views that must skip newer fields.
    #[serde(deserialize_with = "strict_limits")]
    pub limits: ShareLimits,
    /// 0 = no end date, else the share's length.
    pub for_secs: i64,
    /// Does the partner's Priority count here? `false` unless the owner set it.
    pub priority: bool,
    /// The offer's expiry (unix secs), at most [`MAX_VALID_SECS`] after `approved_at`.
    pub valid_until: i64,
    pub approved_at: i64,
}

impl AssignStatement {
    pub fn canonical(&self) -> Result<Vec<u8>, String> {
        crate::canonical::to_vec(self)
    }

    /// The bytes the approval key signs.
    pub fn message(&self) -> Result<Vec<u8>, String> {
        Ok(message_of(&self.canonical()?))
    }

    /// Shape checks (both ends: the owner before it signs, the node before
    /// it trusts anything). Never reads the clock.
    pub fn check_shape(&self) -> Result<(), String> {
        if self.domain != DOMAIN_ASSIGN || self.v != ASSIGN_V {
            return Err("not a v1 assign statement".into());
        }
        if !valid_assign_id(&self.assign_id) {
            return Err("assignId is 32 lowercase hex".into());
        }
        if !valid_fp(&self.node_fp) || !valid_fp(&self.owner_fp) || !valid_fp(&self.server.controller_fp) {
            return Err("nodeFp, ownerFp and server.controllerFp are full 64-hex keys".into());
        }
        if self.server.controller_fp == self.owner_fp {
            return Err("the partner is the owner server itself".into());
        }
        if !valid_host(&self.server.host) {
            return Err("server.host is a plain host name".into());
        }
        if self.for_secs != 0 && !(3600..=MAX_FOR_SECS).contains(&self.for_secs) {
            return Err("forSecs is 1 h to 366 days, or 0 for no end date".into());
        }
        if self.valid_until <= self.approved_at || self.valid_until - self.approved_at > MAX_VALID_SECS {
            return Err("validUntil is after approvedAt and at most 30 days later".into());
        }
        self.limits.validate()
    }
}

/// `signed_bytes(DOMAIN_ASSIGN, [canonical])`.
pub fn message_of(canonical: &[u8]) -> Vec<u8> {
    crate::crypto::signed_bytes(DOMAIN_ASSIGN, &[canonical])
}

/// 32 lowercase hex.
pub fn valid_assign_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A plain DNS host: 1–253 of `a-z 0-9 - .`, labels 1–63, no leading or
/// trailing dot or dash. Lowercase only (the owner lowercases it).
pub fn valid_host(h: &str) -> bool {
    (1..=253).contains(&h.len())
        && h.split('.').all(|l| {
            (1..=63).contains(&l.len())
                && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && !l.starts_with('-')
                && !l.ends_with('-')
        })
}

/// `servers.assign` arguments (§5.8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssignArgs {
    pub statement: AssignStatement,
    /// base64 of the raw 64-byte Ed25519 signature over [`AssignStatement::message`].
    pub sig: String,
    /// `https://<server.host>` exactly.
    pub url: String,
    /// The partner's fresh enrol code's binding (a credential, 10 minutes).
    pub code_binding: String,
    /// The code's 16-hex key prefix: must be `server.controllerFp`'s first 16.
    pub code_prefix: String,
}

impl AssignArgs {
    /// The URL the node dials for this statement.
    pub fn url_for(host: &str) -> String {
        format!("https://{host}")
    }
}

/// Parse and check `servers.assign` arguments, without keys or clock
/// (both ends; PRD §5.9 checks 6 and 9).
pub fn check_args(args: &Value) -> Result<AssignArgs, AdminRefusal> {
    let bad = |m: String| AdminRefusal::new(code::BAD_ARGS, m);
    let a: AssignArgs = serde_json::from_value(args.clone()).map_err(|e| bad(format!("{VERB_ASSIGN}: {e}")))?;
    // One reading of the signed bytes only: the statement as sent must be
    // exactly the canonical form of what parsed (no extra or reordered
    // fields a second reader might see differently).
    let sent = args.get("statement").ok_or_else(|| bad(format!("{VERB_ASSIGN}: statement is required")))?;
    if !sent_is_canonical(&a.statement, sent).map_err(bad)? {
        return Err(bad(format!("{VERB_ASSIGN}: statement is not in its canonical form")));
    }
    a.statement.check_shape().map_err(|e| bad(format!("{VERB_ASSIGN}: {e}")))?;
    if a.url != AssignArgs::url_for(&a.statement.server.host) {
        return Err(bad(format!("{VERB_ASSIGN}: url must be https://<the statement's host>")));
    }
    if a.code_binding.is_empty() || a.code_binding.len() > 128 || !a.code_binding.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(bad(format!("{VERB_ASSIGN}: code_binding is required")));
    }
    if a.code_prefix.len() != 16 || !a.statement.server.controller_fp.starts_with(&a.code_prefix) {
        return Err(bad(format!("{VERB_ASSIGN}: the enrol code names another server than the statement")));
    }
    Ok(a)
}

/// The statement's signature by one of `keys` (PRD §5.9 check 2). Returns
/// the fingerprint of the key that verified.
pub fn verify_sig(a: &AssignArgs, keys: &[ApprovalKey]) -> Result<String, AdminRefusal> {
    if keys.is_empty() {
        return Err(AdminRefusal::new(code::NOT_CONFIGURED, "no approval key is pinned on this node"));
    }
    let sig = crate::crypto::unb64(&a.sig).map_err(|_| AdminRefusal::new(codes::BAD_SIGNATURE, "the offer's signature is not base64"))?;
    let msg = a.statement.message().map_err(|e| AdminRefusal::new(code::BAD_ARGS, e))?;
    keys.iter()
        .find(|k| k.verify(&msg, &sig))
        .map(|k| k.fingerprint())
        .ok_or_else(|| AdminRefusal::new(codes::BAD_SIGNATURE, "the offer isn't signed by the owner's approval key pinned here"))
}

/// PRD §5.9 checks 2–4, in order: the signature, this owner and this node,
/// the offer's expiry. `owner_fp` is root's pinned controller; `node_fp`
/// this node's key.
pub fn check_assign(a: &AssignArgs, keys: &[ApprovalKey], owner_fp: &str, node_fp: &str, now: i64) -> Result<String, AdminRefusal> {
    let key = verify_sig(a, keys)?;
    let s = &a.statement;
    if !crate::crypto::ct_eq(s.owner_fp.as_bytes(), owner_fp.as_bytes()) {
        return Err(AdminRefusal::new(code::WRONG_NODE, "the offer was made by another owner server than the one pinned here"));
    }
    if !crate::crypto::ct_eq(s.node_fp.as_bytes(), node_fp.as_bytes()) {
        return Err(AdminRefusal::new(code::WRONG_NODE, "the offer is for another node"));
    }
    if now > s.valid_until + CLOCK_SKEW_SECS {
        return Err(AdminRefusal::new(codes::OFFER_EXPIRED, "the offer expired"));
    }
    if s.approved_at > now + CLOCK_SKEW_SECS {
        return Err(AdminRefusal::new(code::NOT_YET_VALID, "the offer was approved in the future (check clocks)"));
    }
    Ok(key)
}

/// `servers.max`: `max` = the owner's cap on servers (owner included,
/// 1–8), or `null` = no cap. Operate when it lowers the cap; the executor
/// re-classes raising it or clearing it as Privileged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaxArgs {
    pub max: Option<u8>,
}

pub fn check_max_args(args: &Value) -> Result<MaxArgs, AdminRefusal> {
    let a: MaxArgs = serde_json::from_value(args.clone()).map_err(|e| AdminRefusal::new(code::BAD_ARGS, format!("{VERB_MAX}: {e}")))?;
    if a.max.is_some_and(|m| !(1..=MAX_SLOTS).contains(&m)) {
        return Err(AdminRefusal::new(code::BAD_ARGS, format!("{VERB_MAX}: max is 1–{MAX_SLOTS}, or null for no cap")));
    }
    Ok(a)
}

/// Does going from cap `from` to `to` widen (raise or clear it)? `None` = no cap.
pub fn max_widens(from: Option<u8>, to: Option<u8>) -> bool {
    match (from, to) {
        (_, None) => from.is_some(),
        (None, Some(_)) => false,
        (Some(a), Some(b)) => b > a,
    }
}

/// The effective cap: the owner's explicit cap (from `queue.toml`) wins;
/// else the value in `servers.toml`, except that `3` (the pre-0.46.20
/// default `owner_file` wrote) means no cap (vs-live V2). `None` = every
/// slot ([`MAX_SLOTS`]).
pub fn effective_cap(explicit: Option<u8>, file: u8) -> Option<u8> {
    if let Some(c) = explicit {
        return (c < MAX_SLOTS).then_some(c);
    }
    (file != LEGACY_DEFAULT_MAX && file < MAX_SLOTS).then_some(file)
}

/// What `owner_file` wrote before 0.46.20 (and what a missing key meant).
pub const LEGACY_DEFAULT_MAX: u8 = 3;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admin::ApprovalSigner;

    fn fp(c: char) -> String {
        std::iter::repeat_n(c, 64).collect()
    }

    pub(crate) fn statement() -> AssignStatement {
        AssignStatement {
            domain: DOMAIN_ASSIGN.into(),
            v: ASSIGN_V,
            assign_id: "0123456789abcdef0123456789abcdef".into(),
            node_fp: fp('a'),
            owner_fp: fp('b'),
            server: AssignServer { host: "partner.k2.dev".into(), controller_fp: fp('c') },
            trust: Trust::Team,
            limits: ShareLimits::new_server(Trust::Team, false),
            for_secs: 7 * 86400,
            priority: false,
            valid_until: 1_000_000 + DEFAULT_VALID_SECS,
            approved_at: 1_000_000,
        }
    }

    fn args(s: &AssignStatement, signer: &ApprovalSigner) -> AssignArgs {
        AssignArgs {
            statement: s.clone(),
            sig: crate::crypto::b64(&signer.sign(&s.message().unwrap())),
            url: "https://partner.k2.dev".into(),
            code_binding: "abc".into(),
            code_prefix: fp('c')[..16].into(),
        }
    }

    #[test]
    fn signs_and_verifies() {
        let k = ApprovalSigner::generate().unwrap();
        let a = args(&statement(), &k);
        let v = serde_json::to_value(&a).unwrap();
        let back = check_args(&v).unwrap();
        assert_eq!(check_assign(&back, &[k.public()], &fp('b'), &fp('a'), 1_000_100).unwrap(), k.public().fingerprint());
    }

    #[test]
    fn every_field_is_covered() {
        let k = ApprovalSigner::generate().unwrap();
        let good = args(&statement(), &k);
        type Change = Box<dyn Fn(&mut AssignStatement)>;
        let changes: Vec<Change> = vec![
            Box::new(|s| s.assign_id = "f".repeat(32)),
            Box::new(|s| s.node_fp = fp('d')),
            Box::new(|s| s.owner_fp = fp('e')),
            Box::new(|s| s.server.host = "evil.k2.dev".into()),
            Box::new(|s| s.server.controller_fp = fp('f')),
            Box::new(|s| s.trust = Trust::Own),
            Box::new(|s| s.limits.max_running += 1),
            Box::new(|s| s.limits.network = crate::share::Network::On),
            Box::new(|s| s.for_secs = 0),
            Box::new(|s| s.priority = true),
            Box::new(|s| s.valid_until += 1),
            Box::new(|s| s.approved_at += 1),
        ];
        for (i, ch) in changes.iter().enumerate() {
            let mut a = good.clone();
            ch(&mut a.statement);
            let r = verify_sig(&a, &[k.public()]).unwrap_err();
            assert_eq!(r.code, codes::BAD_SIGNATURE, "change {i} must break the signature");
        }
    }

    #[test]
    fn domain_separation() {
        let k = ApprovalSigner::generate().unwrap();
        let s = statement();
        let body = s.canonical().unwrap();
        // A command-owner, plan-owner or seat signature over the same bytes
        // never reads as an assign.
        for other in [crate::admin::owner_message(&body), crate::admin::owner_plan_message(&body), crate::crypto::signed_bytes(crate::ci::DOMAIN_NODE_SEAT, &[&body])] {
            let mut a = args(&s, &k);
            a.sig = crate::crypto::b64(&k.sign(&other));
            assert_eq!(verify_sig(&a, &[k.public()]).unwrap_err().code, codes::BAD_SIGNATURE);
        }
        // Another approval key: refused.
        let other = ApprovalSigner::generate().unwrap();
        assert_eq!(verify_sig(&args(&s, &other), &[k.public()]).unwrap_err().code, codes::BAD_SIGNATURE);
        assert_eq!(verify_sig(&args(&s, &k), &[]).unwrap_err().code, code::NOT_CONFIGURED);
    }

    #[test]
    fn owner_node_and_time() {
        let k = ApprovalSigner::generate().unwrap();
        let a = args(&statement(), &k);
        let keys = [k.public()];
        assert_eq!(check_assign(&a, &keys, &fp('9'), &fp('a'), 1_000_100).unwrap_err().code, code::WRONG_NODE, "another owner");
        assert_eq!(check_assign(&a, &keys, &fp('b'), &fp('9'), 1_000_100).unwrap_err().code, code::WRONG_NODE, "another node");
        let late = a.statement.valid_until + CLOCK_SKEW_SECS + 1;
        assert_eq!(check_assign(&a, &keys, &fp('b'), &fp('a'), late).unwrap_err().code, codes::OFFER_EXPIRED);
        assert!(check_assign(&a, &keys, &fp('b'), &fp('a'), late - 1).is_ok(), "inside the skew");
        assert_eq!(check_assign(&a, &keys, &fp('b'), &fp('a'), 1_000_000 - CLOCK_SKEW_SECS - 1).unwrap_err().code, code::NOT_YET_VALID);
    }

    #[test]
    fn args_checks() {
        let k = ApprovalSigner::generate().unwrap();
        let good = serde_json::to_value(args(&statement(), &k)).unwrap();
        assert!(check_args(&good).is_ok());
        let bad = |f: &dyn Fn(&mut Value)| {
            let mut v = good.clone();
            f(&mut v);
            check_args(&v).unwrap_err().code
        };
        assert_eq!(bad(&|v| v["url"] = "https://evil.k2.dev".into()), code::BAD_ARGS, "url must be the statement's host");
        assert_eq!(bad(&|v| v["url"] = "http://partner.k2.dev".into()), code::BAD_ARGS);
        assert_eq!(bad(&|v| v["code_prefix"] = "1111111111111111".into()), code::BAD_ARGS, "the code names another key");
        assert_eq!(bad(&|v| v["code_binding"] = "".into()), code::BAD_ARGS);
        assert_eq!(bad(&|v| v["statement"]["extra"] = 1.into()), code::BAD_ARGS, "unknown statement field");
        // An unknown field inside `limits`: refused (strict type and
        // canonical check; each layer alone is tested below).
        assert_eq!(bad(&|v| v["statement"]["limits"]["extra"] = 1.into()), code::BAD_ARGS, "a second reading of the statement");
        assert_eq!(bad(&|v| v["extra"] = 1.into()), code::BAD_ARGS, "unknown arg");
        assert_eq!(bad(&|v| v["statement"]["forSecs"] = 60.into()), code::BAD_ARGS, "for too short");
        assert_eq!(bad(&|v| v["statement"]["validUntil"] = (1_000_000 + MAX_VALID_SECS + 1).into()), code::BAD_ARGS, "offer over 30 days");
        assert_eq!(bad(&|v| v["statement"]["domain"] = "k2-node-admin-v1/owner".into()), code::BAD_ARGS);
        assert_eq!(bad(&|v| v["statement"]["server"]["host"] = "Partner.k2.dev".into()), code::BAD_ARGS);
        assert_eq!(bad(&|v| v["statement"]["server"]["controllerFp"] = fp('b').into()), code::BAD_ARGS, "partner = owner");
        assert_eq!(bad(&|v| v["statement"]["limits"]["max_running"] = 0.into()), code::BAD_ARGS, "limits validate");
    }

    /// S4: the signed form, pinned byte for byte (canonical JSON: keys in
    /// byte order, no whitespace, integers and ASCII strings only), and its
    /// Ed25519 signature for a fixed seed. A serde or struct change that
    /// moves the form fails here first. (Bytes and signature made outside
    /// Rust, with Python's json and OpenSSL.)
    #[test]
    fn golden_statement_bytes_and_signature() {
        const GOLDEN: &str = r#"{"approvedAt":1000000,"assignId":"0123456789abcdef0123456789abcdef","domain":"k2-node-assign-v1","forSecs":604800,"limits":{"cpu_hours_day":8,"disk_gb":40,"exclusive":false,"gate":false,"max_cpus":4,"max_job_secs":7200,"max_mem_gb":8,"max_queued":10,"max_running":1,"network":"no-lan","top_class":"interactive","weight":1},"nodeFp":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","ownerFp":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","priority":false,"server":{"controllerFp":"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc","host":"partner.k2.dev"},"trust":"team","v":1,"validUntil":1604800}"#;
        const SIG: &str = "UxC1AxXtWFgqnct2oEWF6znpUsqeGg1DKQEMlbzgWpCdnzOoBCJcoGEKqSUcxtgx56L3SqKwWu91n8L+WeRvDA==";
        let s = statement();
        assert_eq!(String::from_utf8(s.canonical().unwrap()).unwrap(), GOLDEN);
        let k = ApprovalSigner::from_seed(&[7u8; 32]).unwrap();
        let sig = k.sign(&s.message().unwrap());
        assert_eq!(crate::crypto::b64(&sig), SIG);
        assert!(k.public().verify(&message_of(GOLDEN.as_bytes()), &sig));
    }

    /// A statement can't reach the executor in a second reading: the
    /// command body that carries it must be canonical bytes (keys out of
    /// order or extra whitespace: refused before anything is parsed).
    #[test]
    fn a_non_canonical_statement_never_reaches_the_executor() {
        let ctl = crate::crypto::SigningKey::generate().unwrap();
        let k = ApprovalSigner::generate().unwrap();
        let args = serde_json::to_value(args(&statement(), &k)).unwrap();
        let cmd = crate::admin::Command {
            v: crate::admin::ADMIN_V,
            cmd_id: "c1".into(),
            node_fp: fp('a'),
            controller_fp: ctl.fingerprint(),
            class: crate::admin::Class::Privileged,
            verb: VERB_ASSIGN.into(),
            args,
            plan: None,
            proposed_by: "t".into(),
            approved_by: None,
            approved_via: None,
            request_id: None,
            iat: 1,
            exp: 2,
            nonce: crate::admin::new_nonce().unwrap(),
        };
        let good = crate::admin::sign_controller(&ctl, &cmd).unwrap();
        assert!(crate::admin::open(good.to_json().unwrap().as_bytes(), ctl.spki_der()).is_ok());
        let canon = String::from_utf8(cmd.canonical().unwrap()).unwrap();
        for bad in [canon.replacen("{", "{ ", 1), canon.replace(r#""assignId":"0123456789abcdef0123456789abcdef","domain":"k2-node-assign-v1""#, r#""domain":"k2-node-assign-v1","assignId":"0123456789abcdef0123456789abcdef""#)] {
            assert_ne!(bad, canon);
            let sig_c = ctl.sign_domain(crate::admin::DOMAIN_CMD_CONTROLLER, &[bad.as_bytes()]).unwrap();
            let env = crate::admin::SignedCommand { body_b64: crate::crypto::b64(bad.as_bytes()), sig_c, sig_o: None, plan_b64: None };
            assert_eq!(crate::admin::open(env.to_json().unwrap().as_bytes(), ctl.spki_der()).unwrap_err().code, code::MALFORMED, "{bad}");
        }
    }

    /// The two layers under a second reading, each on its own: the strict
    /// limits type refuses an unknown field, and the canonical check finds
    /// the sent bytes differ from the parsed form's.
    #[test]
    fn each_layer_refuses_a_second_reading() {
        let s = statement();
        let mut sent = serde_json::to_value(&s).unwrap();
        assert!(sent_is_canonical(&s, &sent).unwrap());
        sent["limits"]["extra"] = 1.into();
        assert!(serde_json::from_value::<AssignStatement>(sent.clone()).is_err(), "the strict limits type");
        assert!(!sent_is_canonical(&s, &sent).unwrap(), "the canonical check");
        // ShareLimits itself stays lenient (mirror rows and views).
        assert!(serde_json::from_value::<ShareLimits>(sent["limits"].clone()).is_ok());
    }

    #[test]
    fn caps() {
        assert_eq!(effective_cap(None, 3), None, "the old default reads as no cap");
        assert_eq!(effective_cap(None, 5), Some(5), "a hand-set cap stays");
        assert_eq!(effective_cap(None, 8), None);
        assert_eq!(effective_cap(Some(3), 3), Some(3), "the owner's explicit 3 stays 3");
        assert_eq!(effective_cap(Some(8), 3), None);
        assert!(max_widens(Some(3), Some(4)) && max_widens(Some(3), None));
        assert!(!max_widens(Some(4), Some(3)) && !max_widens(None, Some(5)) && !max_widens(None, None));
        assert!(check_max_args(&serde_json::json!({"max": 0})).is_err());
        assert!(check_max_args(&serde_json::json!({"max": 9})).is_err());
        assert_eq!(check_max_args(&serde_json::json!({"max": null})).unwrap().max, None);
    }
}
