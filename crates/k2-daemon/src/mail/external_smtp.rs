//! LINKED-inbox SEND over SMTP submission (prd-email-server-v1 §17.5 —
//! the opt-in send path that complements the S9 read/draft backend).
//!
//! A workspace granted the 'send' level on a LINKED inbox may send FROM
//! that external account: K2 submits the composed message to the
//! account's own SMTP server, authenticated with the SAME vaulted
//! app-password used for IMAP (`ext-inbox-<row-id>` — never a column,
//! never logged). This is the ONLY module that speaks SMTP wire
//! protocol; everything above talks to the [`SmtpOps`] trait, so ops +
//! routes unit-test with fakes and a scripted loopback mock (127.0.0.1
//! ephemeral port, plaintext — the production path's TLS is rustls-with-
//! verification and is deliberately not mockable, exactly like the IMAP
//! client).
//!
//! GOVERNANCE: the route layer applies the workspace `mail_agent_send`
//! gate (E4 / [`crate::mail::send::allow_linked_send`]) before calling
//! into this module. The access layer's `can_send` decides *whether* a
//! workspace may send FROM a linked inbox (effective level == 'send');
//! this module only performs the submission once both checks have
//! passed.
//!
//! ⚠ LIVE-BOX functions (genuinely-uncertain live-server behavior —
//! verify against real providers on a live box before trusting edge
//! cases):
//!   1. [`derive_smtp_route`] — the provider/IMAP-host → SMTP submission
//!      server mapping. Gmail REQUIRES the envelope/From to match the
//!      authenticated user (we always send From = the linked address);
//!      submission-port + STARTTLS-vs-implicit-TLS conventions vary by
//!      provider and by generic `imap.<domain>` hosts. An explicit
//!      `--smtp-host/--smtp-port/--smtp-tls` override sidesteps the whole
//!      guess for a non-conforming host.
//!   2. [`RealSmtpOps::submit`] — the live lettre-over-rustls submission
//!      (AUTH mechanism selection, STARTTLS upgrade, SUBMISSION vs SMTP
//!      port behavior) can only be exercised against a real provider;
//!      the loopback mock covers the plaintext conversation shape.
//!
//! Error strings surface transport/server text only — never the
//! password, never the message body (pre-mortem #16, mirrored from the
//! IMAP path).

use crate::mail::addresses;
use crate::mail::external::{self, ExtError, ImapOps, TLS_IMPLICIT, TLS_STARTTLS};
use crate::mail::jmap::MailAddr;
use crate::mail::oauth::{self, OauthProvider, ReqwestHttp};
use crate::mail::secrets::{FileSecretStore, SecretStore};
use k2_core::db::schema::MailExternalInbox;

use lettre::address::Envelope;
use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, Message, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::transport::smtp::{SmtpTransport, SmtpTransportBuilder};
use lettre::{Address, Transport};

// ── The derived submission route ─────────────────────────────────────────

/// SMTP transport security. Implicit TLS wraps the socket from byte one
/// (submission port 465); STARTTLS upgrades a plaintext connection
/// (submission port 587). Plaintext-forever is never a variant — TLS is
/// not optional (the loopback mock's plaintext transport is test-only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtpSecurity {
    ImplicitTls,
    StartTls,
}

/// A resolved SMTP submission target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmtpRoute {
    pub host: String,
    pub port: u16,
    pub security: SmtpSecurity,
}

/// How an SMTP submission authenticates (issue #31.1).
///
/// `Password` = the vaulted app-password over lettre's default
/// PLAIN/LOGIN negotiation — byte-for-byte the pre-OAuth path.
/// `Xoauth2` = a freshly-minted OAuth access token driven over the SASL
/// XOAUTH2 mechanism. Gmail's `https://mail.google.com/` scope already
/// authorizes SMTP submission, so an `auth_kind='oauth'` inbox has (and
/// needs) NO app-password — the previous PLAIN path returned Gmail's
/// `535 BadCredentials`. Neither the password nor the access token is
/// ever logged.
pub enum SmtpAuth {
    Password(String),
    Xoauth2 { access_token: String },
}

/// Redacting Debug — the variant is visible, the secret NEVER is (this
/// type carries an app-password or a Bearer token; pre-mortem #16).
impl std::fmt::Debug for SmtpAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SmtpAuth::Password(_) => f.write_str("SmtpAuth::Password(<redacted>)"),
            SmtpAuth::Xoauth2 { .. } => f.write_str("SmtpAuth::Xoauth2 { access_token: <redacted> }"),
        }
    }
}

fn smtp_err(what: &str, e: impl std::fmt::Display) -> String {
    format!("{what}: {e}")
}

/// The default submission port for a security kind.
fn default_port(security: SmtpSecurity) -> u16 {
    match security {
        SmtpSecurity::ImplicitTls => 465,
        SmtpSecurity::StartTls => 587,
    }
}

// ── ⚠ LIVE-BOX #1: provider/IMAP-host → SMTP submission server ──────────

/// Resolve the SMTP submission route for a linked inbox: an explicit
/// override (any of `smtp_host`/`smtp_port`/`smtp_tls`) wins field-by-
/// field over the provider derivation.
///
/// Derivation table (from the IMAP host, case-insensitive):
///   imap.gmail.com                    → smtp.gmail.com:587 STARTTLS
///   outlook.office365.com             → smtp.office365.com:587 STARTTLS
///   imap-mail.outlook.com             → smtp.office365.com:587 STARTTLS
///   imap.fastmail.com                 → smtp.fastmail.com:465 implicit-TLS
///   imap.<domain> (generic)           → smtp.<domain>:587 STARTTLS
///   <anything else>                   → <same host>:587 STARTTLS
pub fn derive_smtp_route(inbox: &MailExternalInbox) -> Result<SmtpRoute, String> {
    // Base derivation from the IMAP host / known providers.
    let imap_host = inbox.host.trim().to_ascii_lowercase();
    let (mut host, mut security) = match imap_host.as_str() {
        "imap.gmail.com" => ("smtp.gmail.com".to_string(), SmtpSecurity::StartTls),
        "outlook.office365.com" | "imap-mail.outlook.com" => {
            ("smtp.office365.com".to_string(), SmtpSecurity::StartTls)
        }
        "imap.fastmail.com" => ("smtp.fastmail.com".to_string(), SmtpSecurity::ImplicitTls),
        other => {
            let derived = other
                .strip_prefix("imap.")
                .map(|rest| format!("smtp.{rest}"))
                .unwrap_or_else(|| other.to_string());
            (derived, SmtpSecurity::StartTls)
        }
    };
    let mut port = default_port(security);

    // Field-by-field explicit overrides (validated at add time; a stored
    // value that somehow drifted is a loud error, never a silent guess).
    if let Some(h) = inbox.smtp_host.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        host = h.to_ascii_lowercase();
    }
    if let Some(t) = inbox.smtp_tls.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        security = match t {
            TLS_IMPLICIT => SmtpSecurity::ImplicitTls,
            TLS_STARTTLS => SmtpSecurity::StartTls,
            other => return Err(format!("stored smtp_tls '{other}' is not implicit-tls/starttls")),
        };
        // A tls override without an explicit port re-defaults the port.
        port = default_port(security);
    }
    if let Some(p) = inbox.smtp_port {
        if !(1..=65535).contains(&p) {
            return Err(format!("stored smtp_port {p} is out of range"));
        }
        port = p as u16;
    }
    if host.is_empty() {
        return Err("could not resolve an SMTP host for this inbox".to_string());
    }
    Ok(SmtpRoute { host, port, security })
}

// ── The SMTP effect seam (production: RealSmtpOps) ──────────────────────

/// The one SMTP submission effect, behind a trait so the ops/routes
/// test with fakes. `recipients` = every envelope recipient (to + cc);
/// `from` = the envelope MAIL FROM (always the linked address, so a
/// provider that pins From to the authenticated user is satisfied).
pub trait SmtpOps: Send + Sync {
    fn submit(
        &self,
        route: &SmtpRoute,
        username: &str,
        auth: &SmtpAuth,
        from: &str,
        recipients: &[String],
        rfc822: &[u8],
    ) -> Result<(), String>;
}

/// Build the RFC 5321 envelope (validates the addresses). The recipient
/// list may ride the error text (recipients aren't secret to the
/// caller); the password never does.
fn build_envelope(from: &str, recipients: &[String]) -> Result<Envelope, String> {
    let from_addr: Address = from.parse().map_err(|e| smtp_err("from address", e))?;
    let mut to = Vec::with_capacity(recipients.len());
    for r in recipients {
        to.push(r.parse::<Address>().map_err(|e| smtp_err("recipient address", e))?);
    }
    Envelope::new(Some(from_addr), to).map_err(|e| smtp_err("envelope", e))
}

/// Finish a transport off a prepared builder and submit the raw message.
/// Shared by production (TLS builders) and the test loopback (plaintext
/// builder) so the send_raw wiring is exercised identically.
fn submit_with_builder(
    builder: SmtpTransportBuilder,
    port: u16,
    username: &str,
    auth: &SmtpAuth,
    envelope: &Envelope,
    rfc822: &[u8],
) -> Result<(), String> {
    // The secret (app-password OR OAuth access token) rides ONLY the SASL
    // exchange and is never logged. XOAUTH2 pins the mechanism explicitly
    // (lettre's `Credentials.secret` becomes the Bearer token); the
    // password path keeps lettre's default PLAIN/LOGIN negotiation,
    // byte-for-byte unchanged.
    let (secret, mechanism) = match auth {
        SmtpAuth::Password(p) => (p.clone(), None),
        SmtpAuth::Xoauth2 { access_token } => (access_token.clone(), Some(Mechanism::Xoauth2)),
    };
    let creds = Credentials::new(username.to_string(), secret);
    let mut builder = builder.port(port).credentials(creds);
    if let Some(m) = mechanism {
        builder = builder.authentication(vec![m]);
    }
    let mailer = builder.build();
    mailer
        .send_raw(envelope, rfc822)
        .map(|_| ())
        .map_err(|e| smtp_err("SMTP submit", e))
}

/// Test-only: the production `send_raw` wiring over a PLAINTEXT loopback
/// transport (a scripted mock can't terminate TLS). Email Notifications'
/// relay tests (E12) drive their loopback SMTP mock through this; nothing
/// in a non-test build can reach it.
#[cfg(test)]
pub(crate) fn submit_plaintext_for_test(
    host: &str,
    port: u16,
    username: &str,
    password: &str,
    from: &str,
    recipients: &[String],
    rfc822: &[u8],
) -> Result<(), String> {
    let envelope = build_envelope(from, recipients)?;
    let builder = SmtpTransport::builder_dangerous(host);
    submit_with_builder(builder, port, username, &SmtpAuth::Password(password.to_string()), &envelope, rfc822)
}

/// Production [`SmtpOps`] — lettre over rustls. TLS verification is
/// ALWAYS on: `relay`/`starttls_relay` build a rustls-backed transport
/// against the platform root store; there is no code path that relaxes
/// it (`builder_dangerous` is `#[cfg(test)]`-only, below).
pub struct RealSmtpOps;

impl SmtpOps for RealSmtpOps {
    fn submit(
        &self,
        route: &SmtpRoute,
        username: &str,
        auth: &SmtpAuth,
        from: &str,
        recipients: &[String],
        rfc822: &[u8],
    ) -> Result<(), String> {
        let envelope = build_envelope(from, recipients)?;
        let builder = match route.security {
            SmtpSecurity::ImplicitTls => {
                SmtpTransport::relay(&route.host).map_err(|e| smtp_err("tls relay setup", e))?
            }
            SmtpSecurity::StartTls => SmtpTransport::starttls_relay(&route.host)
                .map_err(|e| smtp_err("starttls relay setup", e))?,
        };
        submit_with_builder(builder, route.port, username, auth, &envelope, rfc822)
    }
}

// ── OAuth vs app-password: the SMTP auth decision (mirrors external_imap::login) ──

/// What a linked SMTP submission actually sent — enough for the route to
/// record an outbox audit row (issue #31.5). Never carries the body (the
/// route holds the text separately for the 0600 body file).
pub struct LinkedReceipt {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub subject: String,
    /// The attachment filenames (basenames only — never paths, never
    /// bytes) that rode this submission, so the outbox trail can show
    /// what was attached (issue #31.5 follow-up). Empty = none.
    pub attachments: Vec<String>,
}

/// Resolve the SMTP authentication for a linked inbox from its already-
/// read O1 auth columns. A `password` row keeps the vaulted app-password
/// (unchanged). An `auth_kind='oauth'` row mints a FRESH Gmail access
/// token (the SAME O1 engine the IMAP login uses — refreshing within
/// skew, persisting the new expiry) and drives XOAUTH2. Only Gmail rides
/// SMTP — Microsoft is Graph-only (O3), so a non-Gmail oauth provider is
/// a loud config error, never a silent password fallthrough. The access
/// token is NEVER logged or placed in an error. `secrets`/`http`/`now`
/// are injected so this is unit-testable without a vault or network.
fn resolve_smtp_auth(
    inbox: &MailExternalInbox,
    password: &str,
    fields: &external::OauthFields,
    secrets: &dyn SecretStore,
    http: &dyn oauth::HttpClient,
    now: i64,
) -> Result<SmtpAuth, String> {
    if fields.auth_kind != external::AUTH_OAUTH {
        return Ok(SmtpAuth::Password(password.to_string()));
    }
    let provider_str = fields.provider.as_deref().unwrap_or("");
    let provider = OauthProvider::from_str(provider_str).ok_or_else(|| {
        format!(
            "inbox {} is oauth but its provider '{provider_str}' is not recognized — re-link \
             this inbox",
            inbox.id
        )
    })?;
    if provider != OauthProvider::Gmail {
        // Microsoft (and any future non-IMAP/SMTP vendor) is served over
        // Graph (O3). Fail loud rather than attempt an SMTP login the
        // vendor won't honor — never a silent password fallthrough.
        return Err(format!(
            "provider '{provider_str}' does not use SMTP — Microsoft mail is sent over Graph, \
             not this XOAUTH2 path"
        ));
    }
    // MCS1: the linking client mints it; expiry + scopes persist inside.
    let access_token = external::fresh_access_token(
        &inbox.id,
        provider,
        fields.token_expires_at,
        secrets,
        http,
        now,
    )?;
    Ok(SmtpAuth::Xoauth2 { access_token })
}

/// Production wrapper: read the row's O1 auth columns, then resolve the
/// SMTP auth against the real vault + HTTP client + wall clock.
fn smtp_auth_for(inbox: &MailExternalInbox, password: &str) -> Result<SmtpAuth, String> {
    let fields = external::read_oauth_fields(&inbox.id)?;
    let secrets = FileSecretStore::default();
    let http = ReqwestHttp::default();
    let now = chrono::Utc::now().timestamp();
    resolve_smtp_auth(inbox, password, &fields, &secrets, &http, now)
}

// ── Orchestration: compose + submit (fresh send / threaded reply) ───────

/// The SMTP envelope recipient list (RCPT TO) over header + blind lists,
/// in order, duplicates collapsed (case-insensitive). Blind lists live
/// HERE only — never in the composed headers.
fn envelope_recipients(lists: &[&[String]]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    lists
        .iter()
        .flat_map(|l| l.iter())
        .filter(|a| seen.insert(a.to_ascii_lowercase()))
        .cloned()
        .collect()
}

fn as_mailaddrs(emails: &[String]) -> Vec<MailAddr> {
    emails.iter().map(|e| MailAddr { name: None, email: e.clone() }).collect()
}

// ── Attachments (LINKED send/reply) ─────────────────────────────────────

/// One outbound attachment the daemon read from the sender workspace
/// (`k2 mail send --attach <path>`). The route resolves the path
/// workspace-relative + enforces the count/size caps BEFORE building
/// this; `content_type` is already derived (fallback
/// `application/octet-stream`). The raw bytes are NEVER logged or shown
/// in Debug (pre-mortem #16 — mirrors the SmtpAuth redaction).
pub struct OutAttachment {
    pub filename: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
    /// The content scan read all of it (shown to an approver).
    pub scanned: bool,
}

impl std::fmt::Debug for OutAttachment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutAttachment")
            .field("filename", &self.filename)
            .field("content_type", &self.content_type)
            .field("bytes", &format_args!("<{} bytes redacted>", self.bytes.len()))
            .finish()
    }
}

/// Ensure a Message-ID / In-Reply-To value carries its angle brackets
/// (the manual single-part composer wraps with `bracketed`; lettre's
/// header types store the value verbatim, so we bracket before handing
/// it over — no double-bracketing).
fn ensure_brackets(id: &str) -> String {
    let t = id.trim();
    if t.starts_with('<') && t.ends_with('>') {
        t.to_string()
    } else {
        format!("<{t}>")
    }
}

fn mailbox_of(name: Option<&str>, email: &str) -> Result<Mailbox, String> {
    let addr: Address = email.parse().map_err(|e| smtp_err("message address", e))?;
    Ok(Mailbox::new(external::clean_name(name), addr))
}

/// Compose an outgoing RFC 822 **multipart/mixed** message for a LINKED
/// SMTP submission that carries attachments (the zero-attachment path
/// stays on the byte-for-byte-unchanged single-part
/// [`external::compose_outgoing_rfc822`]). Built with lettre's message
/// builder: the text body is the first `SinglePart`, then one
/// [`Attachment`] part per file (Content-Disposition: attachment,
/// filename = the basename, Content-Type parsed from the derived type —
/// lettre base64-transfer-encodes the raw bytes). `date`/`message_id`
/// are injected (no clock/RNG in a pure fn). Header-injection safety
/// rides lettre's `Mailbox`/`Address` parsing (CR/LF are rejected).
#[allow(clippy::too_many_arguments)]
fn compose_outgoing_multipart(
    inbox: &MailExternalInbox,
    to: &[MailAddr],
    cc: &[MailAddr],
    subject: &str,
    body: &str,
    date: std::time::SystemTime,
    message_id: &str,
    in_reply_to: Option<&str>,
    references: Option<&str>,
    attachments: &[OutAttachment],
) -> Result<Vec<u8>, String> {
    if to.is_empty() {
        return Err("an outgoing message needs at least one recipient".to_string());
    }
    if attachments.is_empty() {
        return Err("compose_outgoing_multipart called with no attachments".to_string());
    }
    let mut builder = Message::builder()
        .from(mailbox_of(inbox.display_name.as_deref(), &inbox.email_address)?)
        .date(date)
        .subject(subject)
        .message_id(Some(ensure_brackets(message_id)));
    for a in to {
        builder = builder.to(mailbox_of(a.name.as_deref(), &a.email)?);
    }
    for a in cc {
        builder = builder.cc(mailbox_of(a.name.as_deref(), &a.email)?);
    }
    if let Some(irt) = in_reply_to.filter(|s| !s.trim().is_empty()) {
        builder = builder.in_reply_to(ensure_brackets(irt));
    }
    if let Some(refs) = references.filter(|s| !s.trim().is_empty()) {
        builder = builder.references(refs.to_string());
    }
    // multipart/mixed: the text body first, then one attachment part each.
    let mut mp = MultiPart::mixed().singlepart(SinglePart::plain(body.to_string()));
    for a in attachments {
        let ct = ContentType::parse(&a.content_type).unwrap_or_else(|_| {
            ContentType::parse("application/octet-stream").expect("octet-stream is a valid type")
        });
        mp = mp.singlepart(Attachment::new(a.filename.clone()).body(a.bytes.clone(), ct));
    }
    let msg = builder.multipart(mp).map_err(|e| smtp_err("compose multipart", e))?;
    Ok(msg.formatted())
}

/// Send a FRESH message FROM a linked inbox (`k2 mail send` on a linked
/// address). Recipients arrive already normalized + capped from the
/// route. Composes the RFC 822 (From = the linked account, a real
/// Message-ID) and submits over SMTP. Stamps the row's health either
/// way (mirrors the draft path). `bcc` = blind copies: added to the SMTP
/// envelope ONLY (RCPT TO) — the composed message carries no Bcc header,
/// so To/Cc recipients never see them.
#[allow(clippy::too_many_arguments)]
pub fn send_linked_message(
    smtp: &dyn SmtpOps,
    inbox: &MailExternalInbox,
    password: &str,
    to: &[String],
    cc: &[String],
    bcc: &[String],
    subject: &str,
    body: &str,
    attachments: &[OutAttachment],
) -> Result<LinkedReceipt, ExtError> {
    send_linked_message_threaded(smtp, inbox, password, to, cc, bcc, subject, body, attachments, None, None)
}

/// [`send_linked_message`] carrying a reply's In-Reply-To/References (a
/// person sending a drafted reply from the mail reader, with the recipients
/// they chose), so it lands in its thread.
#[allow(clippy::too_many_arguments)]
pub fn send_linked_message_threaded(
    smtp: &dyn SmtpOps,
    inbox: &MailExternalInbox,
    password: &str,
    to: &[String],
    cc: &[String],
    bcc: &[String],
    subject: &str,
    body: &str,
    attachments: &[OutAttachment],
    in_reply_to: Option<&str>,
    references: Option<&str>,
) -> Result<LinkedReceipt, ExtError> {
    let route = derive_smtp_route(inbox).map_err(ExtError::Engine)?;
    // Password vs OAuth-XOAUTH2 (issue #31.1) — a stale/rejected token is
    // inbox-health news, so a failed mint stamps the row like a bad dial.
    let auth = match smtp_auth_for(inbox, password) {
        Ok(a) => a,
        Err(e) => {
            external::record_check(&inbox.id, Err(e.as_str()));
            return Err(ExtError::Engine(e));
        }
    };
    let to_addrs = as_mailaddrs(to);
    let cc_addrs = as_mailaddrs(cc);
    let now = chrono::Utc::now();
    let mid = external::new_message_id(&inbox.email_address);
    // Zero attachments = the unchanged single-part body; attachments =
    // a lettre multipart/mixed (never force multipart when there are none).
    let rfc822 = if attachments.is_empty() {
        external::compose_outgoing_rfc822(
            inbox,
            &to_addrs,
            &cc_addrs,
            subject,
            body,
            &now.to_rfc2822(),
            &mid,
            in_reply_to,
            references,
        )
        .map_err(ExtError::Engine)?
    } else {
        compose_outgoing_multipart(
            inbox,
            &to_addrs,
            &cc_addrs,
            subject,
            body,
            now.into(),
            &mid,
            in_reply_to,
            references,
            attachments,
        )
        .map_err(ExtError::Engine)?
    };
    let recipients = envelope_recipients(&[to, cc, bcc]);
    let result = smtp.submit(&route, &inbox.username, &auth, &inbox.email_address, &recipients, &rfc822);
    external::record_check(&inbox.id, result.as_ref().map(|_| ()).map_err(|e| e.as_str()));
    result
        .map(|()| LinkedReceipt {
            to: to.to_vec(),
            cc: cc.to_vec(),
            subject: subject.to_string(),
            attachments: attachments.iter().map(|a| a.filename.clone()).collect(),
        })
        .map_err(|e| ExtError::Engine(format!("SMTP send failed: {e}")))
}

/// Send a THREADED reply FROM a linked inbox (`k2 mail reply` on a
/// message living in that linked inbox). Fetches the source over IMAP,
/// extracts the reply context, locks the recipient to the source
/// sender, reuses the hosted `reply_subject`/`build_out_references`
/// guardrail helpers for the Subject/References, then submits over SMTP.
/// Returns the recipient it sent to. Health is stamped on the row.
/// `bcc` (`--bcc` and the owner's always-BCC policy) rides the envelope
/// only. `to` / `cc` are the reply's planned recipients
/// ([`crate::mail::reply_all::plan`]: `--reply-all`, `--cc`); the locked
/// recipient is re-read from the source here and always comes first, so
/// `to` only adds people beyond it.
#[allow(clippy::too_many_arguments)]
pub fn send_linked_reply(
    imap: &dyn ImapOps,
    smtp: &dyn SmtpOps,
    inbox: &MailExternalInbox,
    password: &str,
    source_uid_token: &str,
    body: &str,
    attachments: &[OutAttachment],
    to: &[String],
    cc: &[String],
    bcc: &[String],
) -> Result<LinkedReceipt, ExtError> {
    let route = derive_smtp_route(inbox).map_err(ExtError::Engine)?;
    let src_raw = imap
        .fetch_raw(inbox, password, source_uid_token)
        .map_err(|e| {
            external::record_check(&inbox.id, Err(&e));
            ExtError::Engine(e)
        })?
        .ok_or_else(|| {
            // Unknown UID / stale UIDVALIDITY — the masked shape the
            // route already uses for every not-yours/not-there case.
            ExtError::NotFound("the source message is no longer on the server".to_string())
        })?;
    let src = external::draft_source_from_raw(&src_raw.raw).map_err(ExtError::Engine)?;
    let Some(reply_to) = src.reply_to.clone() else {
        return Err(ExtError::Usage(
            "the source message has no sender address to reply to".to_string(),
        ));
    };
    // Punycode-normalize the locked recipient (pre-mortem #14).
    let recipient = addresses::normalize_address(&reply_to.email).map_err(|_| {
        ExtError::Usage(format!(
            "the source sender's address ('{}') is not a replyable address",
            reply_to.email
        ))
    })?;
    let subject = crate::mail::send::reply_subject(&src.subject);
    let references = crate::mail::send::build_out_references(
        src.references.as_deref(),
        src.message_id.as_deref(),
    );
    let to_addr = MailAddr { name: reply_to.name.clone(), email: recipient.clone() };
    // The locked recipient first, then whoever else the reply copies.
    let mut to_list = vec![recipient.clone()];
    for a in to {
        if !to_list.iter().any(|t| t.eq_ignore_ascii_case(a)) {
            to_list.push(a.clone());
        }
    }
    let cc_list: Vec<String> = cc
        .iter()
        .filter(|a| !to_list.iter().any(|t| t.eq_ignore_ascii_case(a)))
        .cloned()
        .collect();
    let mut to_addrs = vec![to_addr];
    to_addrs.extend(as_mailaddrs(&to_list[1..]));
    let cc_addrs = as_mailaddrs(&cc_list);
    let now = chrono::Utc::now();
    let mid = external::new_message_id(&inbox.email_address);
    let to_slice = to_addrs.as_slice();
    // Zero attachments = the unchanged single-part reply; attachments =
    // a lettre multipart/mixed carrying the SAME threading headers.
    let rfc822 = if attachments.is_empty() {
        external::compose_outgoing_rfc822(
            inbox,
            to_slice,
            &cc_addrs,
            &subject,
            body,
            &now.to_rfc2822(),
            &mid,
            src.message_id.as_deref(),
            references.as_deref(),
        )
        .map_err(ExtError::Engine)?
    } else {
        compose_outgoing_multipart(
            inbox,
            to_slice,
            &cc_addrs,
            &subject,
            body,
            now.into(),
            &mid,
            src.message_id.as_deref(),
            references.as_deref(),
            attachments,
        )
        .map_err(ExtError::Engine)?
    };
    // Password vs OAuth-XOAUTH2 (issue #31.1), same as the fresh-send path.
    let auth = match smtp_auth_for(inbox, password) {
        Ok(a) => a,
        Err(e) => {
            external::record_check(&inbox.id, Err(e.as_str()));
            return Err(ExtError::Engine(e));
        }
    };
    let recipients = envelope_recipients(&[&to_list, &cc_list, bcc]);
    let result = smtp.submit(&route, &inbox.username, &auth, &inbox.email_address, &recipients, &rfc822);
    external::record_check(&inbox.id, result.as_ref().map(|_| ()).map_err(|e| e.as_str()));
    result
        .map(|()| LinkedReceipt {
            to: to_list,
            cc: cc_list,
            subject,
            attachments: attachments.iter().map(|a| a.filename.clone()).collect(),
        })
        .map_err(|e| ExtError::Engine(format!("SMTP send failed: {e}")))
}

// ──────────────────────────────────────────────────────────────────────
// Inline unit tests — pure derivation table + a SCRIPTED LOOPBACK SMTP
// MOCK for the AUTH/MAIL/RCPT/DATA conversation (127.0.0.1 ephemeral
// port, no real network, no TLS — production TLS is rustls-with-
// verification and is deliberately not mockable). No real mail is ever
// sent (house rules).
// ──────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD as B64;
    use base64::Engine as _;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    fn inbox_with(host: &str, smtp_host: Option<&str>, smtp_port: Option<i64>, smtp_tls: Option<&str>) -> MailExternalInbox {
        let mut ib = external::tests::test_inbox("X1", "p1", "rosita@example.com");
        ib.host = host.to_string();
        ib.smtp_host = smtp_host.map(str::to_string);
        ib.smtp_port = smtp_port;
        ib.smtp_tls = smtp_tls.map(str::to_string);
        ib
    }

    // ── derivation table (the deterministic core) ──

    /// Records the envelope recipients + the raw RFC 822 bytes a linked
    /// submission would hand SMTP (no network — house rules).
    #[derive(Default)]
    struct RecordingSmtp {
        seen: std::sync::Mutex<Vec<(Vec<String>, Vec<u8>)>>,
    }

    impl SmtpOps for RecordingSmtp {
        fn submit(
            &self,
            _route: &SmtpRoute,
            _username: &str,
            _auth: &SmtpAuth,
            _from: &str,
            recipients: &[String],
            rfc822: &[u8],
        ) -> Result<(), String> {
            self.seen.lock().unwrap().push((recipients.to_vec(), rfc822.to_vec()));
            Ok(())
        }
    }

    /// A real BCC on linked/BYO SMTP: the blind copies are RCPT TO
    /// recipients, and the message bytes (single-part AND multipart)
    /// carry no Bcc header and no trace of the address.
    #[test]
    fn linked_send_puts_bcc_in_the_envelope_never_the_headers() {
        // No DB row → password auth (read_oauth_fields' missing-row rule).
        let inbox = external::tests::test_inbox(
            &uuid::Uuid::new_v4().to_string(),
            "p-bcc",
            "me@example.com",
        );
        let smtp = RecordingSmtp::default();
        let to = vec!["cust@dest.example".to_string()];
        let cc = vec!["cc@dest.example".to_string()];
        let bcc = vec!["boss@shop.example".to_string(), "owner@shop.example".to_string()];
        let att = OutAttachment {
            scanned: false, filename: "a.txt".to_string(),
            content_type: "text/plain".to_string(),
            bytes: b"x".to_vec(),
        };
        for attachments in [Vec::new(), vec![att]] {
            send_linked_message(
                &smtp, &inbox, "pw", &to, &cc, &bcc, "Quote", "hello", &attachments,
            )
            .expect("recorded submit");
        }
        let seen = smtp.seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        for (rcpt, raw) in seen.iter() {
            assert_eq!(
                rcpt,
                &vec![
                    "cust@dest.example".to_string(),
                    "cc@dest.example".to_string(),
                    "boss@shop.example".to_string(),
                    "owner@shop.example".to_string(),
                ],
                "envelope = to + cc + bcc"
            );
            let text = String::from_utf8_lossy(raw);
            assert!(!text.to_ascii_lowercase().contains("bcc:"), "Bcc header: {text}");
            assert!(!text.contains("boss@shop.example"), "bcc leaked: {text}");
            assert!(!text.contains("owner@shop.example"), "bcc leaked: {text}");
            assert!(text.contains("cust@dest.example"), "{text}");
            assert!(text.contains("cc@dest.example"), "{text}");
        }
    }

    /// The attachment path builds its headers with lettre, whose header
    /// values RFC 2047-encode a CR or LF: a line break in a thread id, a
    /// subject or a filename stays inside its own header.
    #[test]
    fn multipart_send_keeps_line_breaks_inside_their_header() {
        let inbox = external::tests::test_inbox("X1", "p1", "alice@example.com");
        let att = OutAttachment {
            scanned: false,
            filename: "a\r\nBcc: attacker@evil.example.txt".to_string(),
            content_type: "text/plain".to_string(),
            bytes: b"x".to_vec(),
        };
        let raw = compose_outgoing_multipart(
            &inbox,
            &[MailAddr { name: None, email: "pat@dest.example".into() }],
            &[],
            "hi\r\nBcc: attacker@evil.example",
            "body",
            std::time::SystemTime::UNIX_EPOCH,
            "<mid-1@example.com>",
            Some("<a@b\rBcc: attacker@evil.example>"),
            Some("<z@y>\r\nBcc: attacker@evil.example"),
            &[att],
        )
        .expect("composes");
        let text = String::from_utf8(raw).expect("ASCII wire form");
        assert!(!text.contains("\rBcc"), "{text}");
        assert!(!text.contains("\nBcc"), "{text}");
        let parsed = mail_parser::MessageParser::default().parse(text.as_bytes()).expect("parses back");
        assert!(parsed.bcc().is_none(), "no Bcc header: {text}");
    }

    fn one_attachment() -> OutAttachment {
        OutAttachment {
            scanned: false,
            filename: "notes.txt".to_string(),
            content_type: "text/plain".to_string(),
            bytes: b"x".to_vec(),
        }
    }

    /// Every byte of a composed message is printable ASCII, a tab, or half
    /// of a CRLF. Panics with the offset of the first that isn't.
    fn assert_no_raw_control_bytes(raw: &[u8]) {
        for (i, &b) in raw.iter().enumerate() {
            let ok = match b {
                b'\t' | 0x20..=0x7e => true,
                b'\r' => raw.get(i + 1) == Some(&b'\n'),
                b'\n' => i > 0 && raw[i - 1] == b'\r',
                _ => false,
            };
            assert!(ok, "raw byte {b:#04x} at offset {i}: {}", String::from_utf8_lossy(raw));
        }
    }

    /// lettre 0.11.26 encodes the other control characters in header values
    /// too: 0.11.24 wrote VT, FF, the C0 separators and DEL as they were, and
    /// some readers split lines on them. A reply's subject and thread ids
    /// come from the source message, which anyone can send, so none of them
    /// may reach the wire raw. Fails on lettre 0.11.24 (the subject's VT).
    #[test]
    fn multipart_send_writes_no_raw_control_characters_in_headers() {
        let inbox = external::tests::test_inbox("X1", "p1", "rosita@example.com");
        let hostile = "hi\u{b}Bcc: attacker@evil.example\u{c}\u{1c}\u{1d}\u{1e}\u{1f}\u{7f}x";
        let mut att = one_attachment();
        att.filename = format!("{hostile}.txt");
        let in_reply_to = format!("<a@b{hostile}>");
        let references = format!("<z@y> <q@r{hostile}>");
        let raw = compose_outgoing_multipart(
            &inbox,
            &[MailAddr { name: Some(hostile.to_string()), email: "pat@dest.example".into() }],
            &[],
            hostile,
            "body",
            std::time::SystemTime::UNIX_EPOCH,
            "<mid-1@example.com>",
            Some(&in_reply_to),
            Some(&references),
            &[att],
        )
        .expect("composes");
        assert_no_raw_control_bytes(&raw);
        let parsed = mail_parser::MessageParser::default().parse(raw.as_slice()).expect("parses back");
        assert!(parsed.bcc().is_none(), "no Bcc header: {}", String::from_utf8_lossy(&raw));
    }

    /// A reply with an attachment (lettre) and one without (K2's own header
    /// writer) carry the same subject and display name for the same source.
    /// CR and LF aside: K2's writer turns them into spaces, lettre encodes them.
    /// In a name, both drop a NUL (lettre lost that recipient) and write a
    /// tab as a space.
    #[test]
    fn both_send_paths_write_the_same_subject_and_name() {
        let inbox = external::tests::test_inbox("X1", "p1", "rosita@example.com");
        let mut texts: Vec<String> = (0u32..=0x9f)
            .filter_map(char::from_u32)
            .filter(|c| c.is_control() && !matches!(c, '\r' | '\n'))
            .map(|c| format!("Hi{c}there you"))
            .collect();
        texts.extend(["Quarterly numbers", "Überweisung für Zoë", "Launch 🚀 today", "日本語の件名"].map(String::from));
        for text in texts {
            let to = [
                MailAddr { name: Some(text.clone()), email: "pat@dest.example".into() },
                MailAddr { name: None, email: "lee@dest.example".into() },
            ];
            let mid = "<mid-1@example.com>";
            let date = "Thu, 01 Jan 1970 00:00:00 +0000";
            let without = external::compose_outgoing_rfc822(&inbox, &to, &[], &text, "ok", date, mid, None, None)
                .expect("composes");
            assert_no_raw_control_bytes(&without);
            let with = compose_outgoing_multipart(
                &inbox, &to, &[], &text, "ok", std::time::SystemTime::UNIX_EPOCH, mid, None, None, &[one_attachment()],
            )
            .expect("composes");
            assert_no_raw_control_bytes(&with);
            for raw in [&with, &without] {
                let back = mail_parser::MessageParser::default().parse(raw.as_slice()).expect("parses back");
                assert_eq!(back.subject(), Some(text.as_str()));
                let to: Vec<_> = back.to().expect("a To header").iter().collect();
                assert_eq!(to.len(), 2, "both recipients are shown: {text:?}");
                assert_eq!(to[0].name.as_deref(), Some(text.replace('\0', "").replace('\t', " ").as_str()));
            }
        }
    }

    /// A CR or LF in an address is refused, in the headers and in the SMTP
    /// envelope (RCPT TO), so it can't add a header or an SMTP command. lettre's
    /// `Address` refused these before 0.11.26 too: this pins it.
    #[test]
    fn a_line_break_in_an_address_is_refused() {
        for bad in [
            "pat@dest.example\r\nBcc: attacker@evil.example",
            "pat@dest.example\nRCPT TO:<attacker@evil.example>",
            "pat\r@dest.example",
            "pat@dest.example\r",
        ] {
            assert!(mailbox_of(None, bad).is_err(), "header address {bad:?} was accepted");
            assert!(
                build_envelope("rosita@example.com", &[bad.to_string()]).is_err(),
                "envelope recipient {bad:?} was accepted"
            );
            assert!(build_envelope(bad, &["pat@dest.example".to_string()]).is_err(), "envelope sender {bad:?} was accepted");
            let inbox = external::tests::test_inbox("X1", "p1", "rosita@example.com");
            let err = compose_outgoing_multipart(
                &inbox,
                &[MailAddr { name: None, email: bad.to_string() }],
                &[],
                "hi",
                "body",
                std::time::SystemTime::UNIX_EPOCH,
                "<mid-1@example.com>",
                None,
                None,
                &[one_attachment()],
            )
            .expect_err("a recipient with a line break is refused");
            assert!(err.contains("message address"), "{err}");
        }
    }

    /// lettre 0.11.26 (RUSTSEC-2026-0666): converting a String body's LF line
    /// endings to CRLF took time quadratic in the number of lines (seconds of
    /// CPU per MB of line feeds on 0.11.24). The attachment path hands an
    /// agent's or person's text body (up to send::MAX_MESSAGE_BYTES) to
    /// `SinglePart::plain`, so 1 MiB of bare line feeds must compose at once.
    /// Fails on lettre 0.11.24.
    #[test]
    fn multipart_send_converts_a_body_of_line_feeds_in_linear_time() {
        let inbox = external::tests::test_inbox("X1", "p1", "rosita@example.com");
        let body = "\n".repeat(1024 * 1024);
        let start = std::time::Instant::now();
        let raw = compose_outgoing_multipart(
            &inbox,
            &[MailAddr { name: None, email: "pat@dest.example".into() }],
            &[],
            "hi",
            &body,
            std::time::SystemTime::UNIX_EPOCH,
            "<mid-1@example.com>",
            None,
            None,
            &[one_attachment()],
        )
        .expect("composes");
        let took = start.elapsed();
        assert!(took < std::time::Duration::from_secs(2), "1 MiB of line feeds took {took:?} to compose");
        let crlfs = raw.windows(2).filter(|w| w == b"\r\n").count();
        assert!(crlfs >= 1024 * 1024, "every line feed became a CRLF ({crlfs})");
    }

    #[test]
    fn derive_smtp_route_covers_providers_generic_and_overrides() {
        let g = derive_smtp_route(&inbox_with("imap.gmail.com", None, None, None)).unwrap();
        assert_eq!(g, SmtpRoute { host: "smtp.gmail.com".into(), port: 587, security: SmtpSecurity::StartTls });

        let o = derive_smtp_route(&inbox_with("outlook.office365.com", None, None, None)).unwrap();
        assert_eq!(o.host, "smtp.office365.com");
        assert_eq!((o.port, o.security), (587, SmtpSecurity::StartTls));
        let o2 = derive_smtp_route(&inbox_with("imap-mail.outlook.com", None, None, None)).unwrap();
        assert_eq!(o2.host, "smtp.office365.com");

        let f = derive_smtp_route(&inbox_with("imap.fastmail.com", None, None, None)).unwrap();
        assert_eq!(f, SmtpRoute { host: "smtp.fastmail.com".into(), port: 465, security: SmtpSecurity::ImplicitTls });

        // Generic imap.<domain> → smtp.<domain>:587 STARTTLS.
        let generic = derive_smtp_route(&inbox_with("IMAP.Corp.Example", None, None, None)).unwrap();
        assert_eq!(generic, SmtpRoute { host: "smtp.corp.example".into(), port: 587, security: SmtpSecurity::StartTls });

        // Non-imap.* host falls through to itself.
        let weird = derive_smtp_route(&inbox_with("mail.corp.example", None, None, None)).unwrap();
        assert_eq!(weird.host, "mail.corp.example");

        // Explicit host override wins; a tls override re-defaults the port.
        let ov = derive_smtp_route(&inbox_with("imap.gmail.com", Some("smtp.relay.example"), None, Some("implicit-tls"))).unwrap();
        assert_eq!(ov, SmtpRoute { host: "smtp.relay.example".into(), port: 465, security: SmtpSecurity::ImplicitTls });

        // Explicit port wins over the tls default.
        let ov2 = derive_smtp_route(&inbox_with("imap.gmail.com", None, Some(2525), Some("starttls"))).unwrap();
        assert_eq!((ov2.host.as_str(), ov2.port, ov2.security), ("smtp.gmail.com", 2525, SmtpSecurity::StartTls));
    }

    // ── the scripted loopback SMTP mock ──

    /// A minimal scripted SMTP server: greets, EHLO(AUTH PLAIN), accepts
    /// AUTH, MAIL/RCPT/DATA, then QUIT. Returns the lines it saw + the
    /// DATA payload. Panics (test failure) on protocol surprises.
    #[allow(clippy::type_complexity)]
    fn spawn_smtp_mock() -> (u16, std::thread::JoinHandle<(Vec<String>, Vec<u8>)>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(10)))
                .expect("read timeout");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut w = stream;
            let mut seen: Vec<String> = Vec::new();
            let mut data: Vec<u8> = Vec::new();
            w.write_all(b"220 mock ESMTP ready\r\n").unwrap();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                let trimmed = line.trim_end().to_string();
                seen.push(trimmed.clone());
                let verb = trimmed.split_whitespace().next().unwrap_or("").to_ascii_uppercase();
                match verb.as_str() {
                    "EHLO" | "HELO" => {
                        // Advertise PLAIN (app-password path) AND XOAUTH2
                        // (OAuth path, #31.1) — lettre only sends a
                        // mechanism the server offers.
                        w.write_all(b"250-mock greets you\r\n250 AUTH PLAIN LOGIN XOAUTH2\r\n")
                            .unwrap();
                    }
                    "AUTH" => {
                        w.write_all(b"235 2.7.0 Authentication successful\r\n").unwrap();
                    }
                    "MAIL" => {
                        w.write_all(b"250 2.1.0 OK\r\n").unwrap();
                    }
                    "RCPT" => {
                        w.write_all(b"250 2.1.5 OK\r\n").unwrap();
                    }
                    "DATA" => {
                        w.write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n").unwrap();
                        // Read message body until a bare `.` line.
                        loop {
                            let mut dl = String::new();
                            if reader.read_line(&mut dl).unwrap_or(0) == 0 {
                                break;
                            }
                            if dl == ".\r\n" || dl.trim_end() == "." {
                                break;
                            }
                            data.extend_from_slice(dl.as_bytes());
                        }
                        w.write_all(b"250 2.0.0 OK queued\r\n").unwrap();
                    }
                    "QUIT" => {
                        w.write_all(b"221 2.0.0 Bye\r\n").unwrap();
                        break;
                    }
                    "RSET" => {
                        w.write_all(b"250 2.0.0 OK\r\n").unwrap();
                    }
                    other => panic!("mock got unexpected command '{other}': {trimmed}"),
                }
            }
            (seen, data)
        });
        (port, handle)
    }

    /// Test-only plaintext submit against the loopback mock: the exact
    /// production `send_raw` wiring, minus TLS (the mock can't terminate
    /// TLS; the point is the SMTP conversation, not the handshake).
    fn submit_plaintext(
        host: &str,
        port: u16,
        username: &str,
        auth: &SmtpAuth,
        from: &str,
        recipients: &[String],
        rfc822: &[u8],
    ) -> Result<(), String> {
        let envelope = build_envelope(from, recipients)?;
        let builder = SmtpTransport::builder_dangerous(host);
        submit_with_builder(builder, port, username, auth, &envelope, rfc822)
    }

    #[test]
    fn loopback_mock_auth_mail_rcpt_data_and_password_only_in_auth() {
        let (port, handle) = spawn_smtp_mock();
        let inbox = inbox_with("imap.example.com", None, None, None);
        let rfc822 = external::compose_outgoing_rfc822(
            &inbox,
            &[MailAddr { name: Some("Pat".into()), email: "pat@dest.example".into() }],
            &[],
            "Hello there",
            "the body of the message",
            "Thu, 09 Jul 2026 08:00:00 +0000",
            "<mid-1@example.com>",
            None,
            None,
        )
        .expect("compose");
        submit_plaintext(
            "127.0.0.1",
            port,
            "rosita@example.com",
            &SmtpAuth::Password("app-password".to_string()),
            "rosita@example.com",
            &["pat@dest.example".to_string()],
            &rfc822,
        )
        .expect("submit over loopback");

        let (seen, data) = handle.join().expect("mock thread");
        assert!(seen.iter().any(|l| l.starts_with("MAIL FROM:")), "{seen:?}");
        assert!(
            seen.iter().any(|l| l.to_uppercase().contains("RCPT TO:") && l.contains("pat@dest.example")),
            "{seen:?}"
        );
        assert!(seen.iter().any(|l| l.starts_with("DATA")), "{seen:?}");
        // The DATA payload is the composed message.
        let body = String::from_utf8_lossy(&data);
        assert!(body.contains("From: \"Rosita\" <rosita@example.com>"), "{body}");
        assert!(body.contains("To: \"Pat\" <pat@dest.example>"), "{body}");
        assert!(body.contains("Subject: Hello there"), "{body}");
        // The password rides ONLY the AUTH line, base64-wrapped — it
        // never appears verbatim anywhere on the wire.
        assert!(!seen.iter().any(|l| l.contains("app-password")), "plaintext password leaked: {seen:?}");
        let auth = seen.iter().find(|l| l.starts_with("AUTH PLAIN")).expect("AUTH line");
        let b64 = auth.trim_start_matches("AUTH PLAIN").trim();
        let decoded = B64.decode(b64).expect("base64 auth");
        assert!(
            String::from_utf8_lossy(&decoded).contains("app-password"),
            "AUTH PLAIN must carry the app-password"
        );
    }

    // ── #31.1: OAuth XOAUTH2 SMTP send (no real Gmail, no real network) ─────

    const TEST_ACCESS_TOKEN: &str = "ya29.SENTINEL-ACCESS-TOKEN-do-not-leak";

    /// The OAuth send path drives the SASL XOAUTH2 mechanism (never PLAIN)
    /// and the server sees the byte-exact `user=..^Aauth=Bearer <token>^A^A`
    /// string — with NO app-password anywhere on the wire.
    #[test]
    fn loopback_mock_xoauth2_mechanism_carries_the_token_and_no_app_password() {
        let (port, handle) = spawn_smtp_mock();
        let inbox = inbox_with("imap.gmail.com", None, None, None);
        let rfc822 = external::compose_outgoing_rfc822(
            &inbox,
            &[MailAddr { name: None, email: "pat@dest.example".into() }],
            &[],
            "Hi via OAuth",
            "the body",
            "Thu, 09 Jul 2026 08:00:00 +0000",
            "<mid-oauth@gmail.com>",
            None,
            None,
        )
        .expect("compose");
        submit_plaintext(
            "127.0.0.1",
            port,
            "rosita@gmail.com",
            &SmtpAuth::Xoauth2 { access_token: TEST_ACCESS_TOKEN.to_string() },
            "rosita@gmail.com",
            &["pat@dest.example".to_string()],
            &rfc822,
        )
        .expect("xoauth2 submit over loopback");

        let (seen, _data) = handle.join().expect("mock thread");
        // The client authenticated with XOAUTH2, not PLAIN.
        assert!(
            !seen.iter().any(|l| l.starts_with("AUTH PLAIN")),
            "OAuth send must NOT use PLAIN: {seen:?}"
        );
        let auth = seen
            .iter()
            .find(|l| l.starts_with("AUTH XOAUTH2"))
            .expect("an AUTH XOAUTH2 line");
        let b64 = auth.trim_start_matches("AUTH XOAUTH2").trim();
        let decoded = String::from_utf8(B64.decode(b64).expect("base64 sasl")).expect("utf8");
        assert_eq!(
            decoded,
            format!("user=rosita@gmail.com\x01auth=Bearer {TEST_ACCESS_TOKEN}\x01\x01"),
            "the server must see the byte-exact XOAUTH2 SASL string with our token"
        );
        // No app-password rides an oauth send.
        assert!(!seen.iter().any(|l| l.contains("app-password")), "{seen:?}");
    }

    // ── #31.1: the auth DECISION (password vs Gmail-XOAUTH2) ───────────────

    /// In-memory vault fake (no filesystem) + a canned Tokens seed helper.
    #[derive(Default)]
    struct MemStore {
        map: std::sync::Mutex<std::collections::HashMap<String, String>>,
    }
    impl SecretStore for MemStore {
        fn store(&self, kind: &str, secret: &str) -> Result<String, String> {
            let key = format!("mem_{kind}_{}", self.map.lock().unwrap().len());
            self.map.lock().unwrap().insert(key.clone(), secret.to_string());
            Ok(key)
        }
        fn resolve(&self, sref: &str) -> Result<Option<String>, String> {
            Ok(self.map.lock().unwrap().get(sref).cloned())
        }
        fn delete(&self, sref: &str) -> Result<(), String> {
            self.map.lock().unwrap().remove(sref);
            Ok(())
        }
        fn store_exact(&self, key: &str, secret: &str) -> Result<(), String> {
            self.map.lock().unwrap().insert(key.to_string(), secret.to_string());
            Ok(())
        }
    }

    /// HTTP fake that MUST NOT be dialed (a fresh token needs no refresh;
    /// a password/non-Gmail row never mints a token). Any call = test fail.
    struct NoHttp;
    impl oauth::HttpClient for NoHttp {
        fn post_form(
            &self,
            _url: &str,
            _form: &[(&str, &str)],
        ) -> Result<oauth::HttpResponse, oauth::OauthError> {
            panic!("token endpoint must not be called in this test");
        }
    }

    fn oauth_fields(auth_kind: &str, provider: Option<&str>, exp: Option<i64>) -> external::OauthFields {
        external::OauthFields {
            auth_kind: auth_kind.to_string(),
            provider: provider.map(str::to_string),
            token_expires_at: exp,
        }
    }

    /// A `password` row keeps the vaulted app-password — no token mint, no
    /// vault/network touch.
    #[test]
    fn resolve_smtp_auth_password_row_uses_the_app_password() {
        let inbox = inbox_with("imap.example.com", None, None, None);
        let fields = oauth_fields("password", None, None);
        let auth = resolve_smtp_auth(&inbox, "app-password", &fields, &MemStore::default(), &NoHttp, 0)
            .expect("password auth");
        match auth {
            SmtpAuth::Password(p) => assert_eq!(p, "app-password"),
            SmtpAuth::Xoauth2 { .. } => panic!("password row must not mint a token"),
        }
    }

    /// A Gmail `oauth` row with a still-fresh token mints XOAUTH2 from the
    /// VAULTED access token — needing NO app-password, dialing NO endpoint.
    #[test]
    fn resolve_smtp_auth_oauth_gmail_uses_xoauth2_without_app_password() {
        let mut inbox = inbox_with("imap.gmail.com", None, None, None);
        inbox.id = "oauth-row-1".to_string();
        let store = MemStore::default();
        let seed = oauth::Tokens {
            access_token: "AT-FRESH".into(),
            refresh_token: Some("RT-1".into()),
            scope: Some("https://mail.google.com/".into()),
            token_type: "Bearer".into(),
            expires_in: 3600,
            id_token: None,
        };
        // Store at now=0 → absolute expiry 3600.
        oauth::store_tokens(&store, &inbox.id, &seed, 0).expect("seed vault");
        // now=100 is well within the 3600 expiry (minus 60s skew) → reuse.
        let fields = oauth_fields("oauth", Some("gmail"), Some(3600));
        let auth = resolve_smtp_auth(&inbox, "", &fields, &store, &NoHttp, 100).expect("xoauth2 auth");
        match auth {
            SmtpAuth::Xoauth2 { access_token } => assert_eq!(access_token, "AT-FRESH"),
            SmtpAuth::Password(_) => panic!("oauth row must mint a token, not use a password"),
        }
    }

    /// A non-Gmail oauth provider on the SMTP path is a LOUD config error
    /// (Microsoft is Graph-only), never a silent password fallthrough — and
    /// no token/secret rides the error.
    #[test]
    fn resolve_smtp_auth_rejects_non_gmail_oauth_provider() {
        let inbox = inbox_with("outlook.office365.com", None, None, None);
        let fields = oauth_fields("oauth", Some("microsoft"), None);
        let err = resolve_smtp_auth(&inbox, "", &fields, &MemStore::default(), &NoHttp, 0)
            .expect_err("microsoft must be refused on SMTP");
        assert!(err.contains("Graph"), "must point at Graph: {err}");
        assert!(!err.contains("Bearer") && !err.contains("AT-"), "no token in the error: {err}");
    }

    // ── attachments: the lettre multipart/mixed composer ───────────────────

    fn att(filename: &str, content_type: &str, bytes: &[u8]) -> OutAttachment {
        OutAttachment {
            scanned: false, filename: filename.to_string(),
            content_type: content_type.to_string(),
            bytes: bytes.to_vec(),
        }
    }

    /// A send with ONE attachment composes a multipart/mixed whose parts
    /// include the text body AND an attachment part with the right
    /// filename, content-type, and (base64-encoded) bytes.
    #[test]
    fn compose_multipart_has_body_and_attachment_part() {
        let inbox = inbox_with("imap.example.com", None, None, None);
        // Binary bytes (high bits / NUL) force lettre's base64 transfer
        // encoding — proving raw bytes survive intact, not just clean ASCII.
        let bytes: &[u8] = &[0xDE, 0xAD, 0xBE, 0xEF, 0x00, 0xFF, 0x10];
        let rfc822 = compose_outgoing_multipart(
            &inbox,
            &[MailAddr { name: Some("Pat".into()), email: "pat@dest.example".into() }],
            &[],
            "With a file",
            "the body text",
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000),
            "<mid-att@example.com>",
            None,
            None,
            &[att("report.pdf", "application/pdf", bytes)],
        )
        .expect("compose multipart");
        let msg = String::from_utf8_lossy(&rfc822);

        // The envelope is a multipart/mixed wrapper.
        assert!(msg.contains("multipart/mixed"), "{msg}");
        // The text body part survives.
        assert!(msg.contains("text/plain"), "{msg}");
        assert!(msg.contains("the body text"), "{msg}");
        // The attachment part: filename, content-type, disposition.
        assert!(msg.contains("application/pdf"), "{msg}");
        assert!(
            msg.contains("Content-Disposition: attachment") && msg.contains("report.pdf"),
            "attachment disposition + filename: {msg}"
        );
        // The binary bytes ride as base64 (lettre's transfer encoding).
        assert!(msg.contains("Content-Transfer-Encoding: base64"), "{msg}");
        let want_b64 = B64.encode(bytes);
        assert!(msg.contains(&want_b64), "attachment bytes base64 missing: {msg}");
        // The headers still stamp our Message-ID + From/To.
        assert!(msg.contains("Message-ID: <mid-att@example.com>"), "{msg}");
        assert!(msg.contains("pat@dest.example"), "{msg}");
    }

    /// Multiple attachments each become their own part; a reply-style
    /// compose carries the In-Reply-To/References threading headers.
    #[test]
    fn compose_multipart_reply_threads_and_carries_multiple_attachments() {
        let inbox = inbox_with("imap.example.com", None, None, None);
        let a1: &[u8] = &[0x01, 0x02, 0xFE, 0xFF];
        let a2: &[u8] = &[0x00, 0x80, 0x81, 0x7F];
        let rfc822 = compose_outgoing_multipart(
            &inbox,
            &[MailAddr { name: None, email: "boss@dest.example".into() }],
            &[],
            "Re: hello",
            "replying with files",
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000),
            "<reply-mid@example.com>",
            Some("orig@sender.example"),
            Some("<a@x> <b@y>"),
            &[att("a.dat", "application/octet-stream", a1), att("b.bin", "application/octet-stream", a2)],
        )
        .expect("compose reply multipart");
        let msg = String::from_utf8_lossy(&rfc822);

        assert!(msg.contains("In-Reply-To: <orig@sender.example>"), "{msg}");
        assert!(msg.contains("References: <a@x> <b@y>"), "{msg}");
        assert!(msg.contains("a.dat") && msg.contains("b.bin"), "both filenames: {msg}");
        assert!(msg.contains(&B64.encode(a1)) && msg.contains(&B64.encode(a2)), "both bodies: {msg}");
        // An unknown content-type still parses (fallback never panics).
        assert!(msg.contains("application/octet-stream"), "{msg}");
    }

    /// Linked send/reply WITH attachments (lettre's multipart composer):
    /// the text part decodes to the input line for line — no hard wrap —
    /// and no wire line exceeds 998 octets.
    #[test]
    fn compose_multipart_send_and_reply_keep_paragraphs_exactly() {
        let inbox = inbox_with("imap.example.com", None, None, None);
        let body = external::tests::fidelity_body();
        let to = [MailAddr { name: None, email: "pat@dest.example".into() }];
        let date = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let files = [att("a.dat", "application/octet-stream", &[0x00, 0xFF])];
        let send = compose_outgoing_multipart(
            &inbox, &to, &[], "Plan", &body, date, "<m1@example.com>", None, None, &files,
        )
        .expect("send multipart");
        external::tests::assert_body_fidelity(&send, &body);
        let reply = compose_outgoing_multipart(
            &inbox, &to, &[], "Re: Plan", &body, date, "<m2@example.com>",
            Some("orig@sender.example"), Some("<orig@sender.example>"), &files,
        )
        .expect("reply multipart");
        external::tests::assert_body_fidelity(&reply, &body);
    }

    /// The composed multipart survives an end-to-end SMTP DATA round-trip
    /// over the loopback mock (the attachment's base64 arrives intact).
    #[test]
    fn multipart_message_rides_the_smtp_data_intact() {
        let (port, handle) = spawn_smtp_mock();
        let inbox = inbox_with("imap.example.com", None, None, None);
        let bytes: &[u8] = &[0xCA, 0xFE, 0xBA, 0xBE, 0x00, 0xFF];
        let rfc822 = compose_outgoing_multipart(
            &inbox,
            &[MailAddr { name: None, email: "pat@dest.example".into() }],
            &[],
            "wire test",
            "body over wire",
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000),
            "<wire-mid@example.com>",
            None,
            None,
            &[att("doc.bin", "application/octet-stream", bytes)],
        )
        .expect("compose");
        submit_plaintext(
            "127.0.0.1",
            port,
            "rosita@example.com",
            &SmtpAuth::Password("app-password".to_string()),
            "rosita@example.com",
            &["pat@dest.example".to_string()],
            &rfc822,
        )
        .expect("submit multipart over loopback");

        let (seen, data) = handle.join().expect("mock thread");
        assert!(seen.iter().any(|l| l.starts_with("DATA")), "{seen:?}");
        let body = String::from_utf8_lossy(&data);
        assert!(body.contains("multipart/mixed"), "{body}");
        assert!(body.contains("doc.bin"), "{body}");
        assert!(body.contains(&B64.encode(bytes)), "attachment base64 lost over the wire: {body}");
    }
}
