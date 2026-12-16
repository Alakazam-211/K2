//! K2 Mail — the daemon-side email-server family (prd-email-server-v1).
//!
//! K2 does NOT implement SMTP. The daemon installs, configures, and
//! supervises **Stalwart** (Rust all-in-one mail server, AGPL-3.0
//! Community) as a **sidecar process**. The boundary rules below are
//! LICENSE rules as much as architecture rules (PRD §4, pre-mortem #2)
//! — every slice built on this module must keep them:
//!
//! 1. **Stalwart SERVER code is never linked, vendored, or patched.**
//!    No stalwart-mail crate in any Cargo.toml, no copied source file,
//!    ever. Communication is EXCLUSIVELY Stalwart's public HTTP
//!    management API ([`jmap`]) + systemd ([`supervisor`]). If the
//!    mgmt API can't do something, that's a feature gap to design
//!    around — not a reason to reach into their code. (The rule is
//!    about the AGPL server: `mail-parser`, a standalone
//!    Apache-2.0/MIT LIBRARY that happens to share an author, is
//!    linked for S9's RFC 822 parsing and is fine.)
//! 2. **Binaries come from the Alakazam fork at install time.** The
//!    supervisor downloads the PINNED tarball from Alakazam-211/stalwart
//!    GitHub releases (sha256-verified); K2 does not rebuild Stalwart.
//! 3. **K2-relevant state lives in K2's DB.** Agent↔address ownership,
//!    approvals, caps, doctor history → the `mail_*` tables (migration
//!    0075). Stalwart holds only what a mail server holds: domains,
//!    accounts, messages, DKIM keys. Never mirror Stalwart state we
//!    don't need; never store K2 governance state in Stalwart.
//! 4. **The mgmt API endpoint is DISCOVERED, never hardcoded.** Read
//!    the JMAP session document at `/jmap/session` (live-verified on
//!    v0.16.10 — `/.well-known/jmap` is empty there) and REBASE the
//!    served urls onto the loopback base (normal mode serves absolute
//!    urls on the mail hostname).
//! 5. **Linux-only at runtime, compiled everywhere.** The whole module
//!    compiles + unit-tests on macOS; [`supervisor::mail_supported`]
//!    (a RUNTIME `cfg!` check) is the single capability gate the
//!    routes and the Mac UI read (pre-mortem #15).
//!
//! Module map (PRD §4):
//! - [`supervisor`] — install / bootstrap / health / upgrade /
//!   disable / uninstall of the Stalwart sidecar (S1). The ONLY module
//!   that knows Stalwart exists as a process.
//! - [`upgrade`] — `k2 hostmail upgrade` (calendars S1): explicit,
//!   owner-only Stalwart upgrade to the pin with snapshot + rollback
//!   through the root helper. Never automatic.
//! - [`preflight`] — the §5.1 read-only checklist (S1); pure logic
//!   over an injected environment trait.
//! - [`sysops`] — every fs/systemd/download/journald effect behind one
//!   trait (S1) so the whole install flow unit-tests as a sequence.
//! - [`secrets`] — the 0600-file secret store behind the
//!   `mail_server.*_secret_ref` columns (S1).
//! - [`jmap`] — the typed client for Stalwart's management API.
//! - [`domains`] — S2 domain onboarding: zone-file parsing, the DNS
//!   record table, SPF split-config, add/remove/list/show ops (behind
//!   the `DomainEngine` trait so tests never touch a network).
//! - [`calendar`] — `k2 calendar` (calendars S3): agent calendar
//!   read/write on hosted inboxes over JMAP for Calendars, gated by the
//!   `k2 mail access` levels (read = read, draft = write without email).
//! - [`calendar_share`] — calendars S4: `k2 hostmail group` and calendar
//!   create/rename/share/unshare/shares/sharing (mail-manage surface;
//!   an agent never widens its own access).
//! - [`app_password`] — extra labeled secrets on a minted User
//!   (`x:AppPassword`); mail_manage extra-gate like quota; lookup is
//!   password-rotate (any active hosted row).
//! - [`addresses`] — S3 agent address minting: local-part rule, caps
//!   (ACTIVE-counted, §11.1.5), idempotent `--id`, retire-with-
//!   retention, Stalwart account lifecycle behind the `AddressEngine`
//!   trait (compensating destroy on late mint failure — no orphans).
//! - [`dns_verify`] — S2 DNS verification: the `DnsResolver` trait
//!   (production: hickory system resolver; tests: canned answers),
//!   per-record Valid/Missing/Wrong classification with expected-vs-
//!   live diffs, and the background re-verification poller
//!   (`dns_verify::spawn`, registered in main.rs next to the other
//!   background loops).
//! - [`messages`] — S4 read + wait ops: the §17.5 provider seam
//!   (`backend_for_address` + the `ReadBackend` trait — routes never
//!   assume local Stalwart), §8.1 message shaping with the untrusted-
//!   content markers, the HTML-strip fallback, auth-verdict parsing,
//!   workspace-jailed attachment output paths, and the §8.2 wait loop
//!   with an injected clock/poller.
//! - [`send`] — S5 outbound ops: the D4 fail-closed gate
//!   (off/approval/on), the `mail_outbound` audit-then-maybe-submit
//!   pipeline (pre-mortem #11: no row, no send), always-on rate limits,
//!   send-mode enforcement (receive-only refusal + use-time relay
//!   validation), §8.4 reply guardrails, approve/deny transitions, the
//!   `--wait` decision poll — all behind `OutboundStore`/
//!   `SubmitBackend` traits with injected fakes/clocks in tests.
//! - [`fwd_message`] — `k2 mail forward-message`: compose one existing
//!   message as a new governed send (not mailbox forwarding).
//! - [`doctor`] — S6 deliverability doctor: the MiaB-style check table
//!   (PTR/FCrDNS, outbound-25 with provider coaching, DNSBLs, the
//!   open-relay self-test, STARTTLS/cert, disk, per-domain DNS
//!   posture via `dns_verify`), persisted `mail_doctor_runs` history,
//!   and the `direct_send_gate` that locks direct mode on a failing
//!   grade. Probes behind the `DoctorEnv` trait (+ the shared
//!   `DnsResolver`) — no real network in tests.
//! - [`config`] — S6 owner config surface: per-domain send mode
//!   (doctor-gated `direct`, relay-route push/clear through jmap's
//!   single ⚠ LIVE-BOX #7 function), kind-agnostic relay-config CRUD
//!   (secrets only ever as refs), and the D4/D6 gating settings
//!   (per-workspace + global).
//! - [`external`] — S9 external assistant inboxes (PRD §17.5): the
//!   user's OWN accounts (Gmail app-password, Fastmail, company IMAP)
//!   bound to exactly ONE workspace; agents READ them through the
//!   §17.5 seam and save reply DRAFTS into the account's real Drafts
//!   folder. No send path exists. Everything behind the `ImapOps`
//!   trait; credentials in the vault under `ext-inbox-<row-id>`.
//! - [`external_imap`] — the production `ImapOps`: the `imap` crate
//!   over rustls (verification always on), the ONLY module speaking
//!   IMAP wire protocol. Its module header lists the ⚠ LIVE-BOX
//!   functions (SPECIAL-USE-in-plain-LIST variance, SEARCH charset).
//! - `routes_*` — per-concern `/cli/mail/*` handlers, dispatched by
//!   the thin `crate::mail_routes` shim so later slices don't collide:
//!   [`routes_server`] (status/enable/disable/uninstall/config/doctor),
//!   [`routes_domains`], [`routes_addresses`], [`routes_messages`],
//!   [`routes_send`], [`routes_external`] (external CRUD + draft).

pub mod access;
pub mod acl;
pub mod addresses;
pub mod agent_creds;
pub mod alias;
pub mod app_password;
pub mod bans;
pub mod calendar;
pub mod calendar_event;
pub mod calendar_google;
pub mod calendar_graph;
pub mod calendar_link;
pub mod calendar_link_routes;
pub mod calendar_provider;
pub mod calendar_share;
pub mod capabilities;
pub mod catchall;
pub mod cert_names;
pub mod cert_owner;
// 0.46.1: re-order the mail certificate when the live one is self-signed,
// expired or does not cover the mail host (backoff in renewal.json).
pub mod cert_trigger;
pub mod autoconfig;
// S8 B1: backup mode choice + churn observer + plan (no backups run yet).
pub mod backup;
pub mod config;
pub mod dav;
// 0.45.1 field fixes: the Stalwart settings K2 owns (mx route v4Only,
// DANE on old Stalwart, cert-name lock + one guarded ACME retry, the 3
// spam rules), healed by one reconcile at boot / enable / upgrade.
pub mod defaults;
pub mod dns_verify;
/// A linked draft K2 can find again by its Message-ID (feedback 02acfcbc).
pub mod draft_track;
pub mod doctor;
pub mod domains;
pub mod external;
pub mod external_imap;
pub mod external_smtp;
pub mod forward;
/// Outside forwards: webhook outcomes, caps, auto-pause, the box brake.
pub mod forward_outcomes;
/// Outside forwards: rows → Sieve (prd-hostmail-external-forwarding-v1).
pub mod forward_sync;
/// Outside forwards: the destination's confirm link.
pub mod forward_verify;
pub mod front_listener;
pub mod graph;
pub mod hostmail_auth;
pub mod footer;
pub mod hosted;
pub mod identity;
pub mod imap_listeners;
pub mod imap_tls;
pub mod import;
pub mod jmap;
pub mod email_summary;
pub mod lists;
/// OA0 (0.46.11): people's mailboxes through a named workspace, and the
/// mailbox access log (`mail_reader_audit`, 0284).
pub mod mailbox_guard;
pub mod messages;
pub mod oauth;
pub mod oauth_config;
pub mod ooo;
pub mod preflight;
pub mod profile;
pub mod queue;
pub mod raw_read;
pub mod quota;
pub mod ptr;
pub mod dkim;
pub mod dmarc;
pub mod routes_access;
pub mod routes_addresses;
pub mod routes_domains;
pub mod routes_external;
pub mod routes_link_oauth;
pub mod routes_messages;
pub mod routes_oauth_config;
/// The mail reader (prd-ocmail-admin-in-k2-v1 OA1–OA9): a person's tool for
/// opening this server's inboxes, peek only, every access logged.
pub mod routes_reader;
/// `GET /cli/mail/reader/presence`: does this server have mail (hosting on,
/// any linked inbox), so the client shows the Mail tab only then.
pub mod reader_presence;
pub mod routes_send;
pub mod routes_server;
pub mod schedule;
/// Agents hear that mail arrived, on the inboxes someone chose.
pub mod watch;
pub mod windows_zones;
pub mod secrets;
pub mod fwd_message;
// Drafted replies K2 tracks (the reader shows them on their thread; 0292).
pub mod drafts;
// A draft save asked twice answers one draft (idempotency keys, 0321).
pub mod draft_keys;
// `k2 mail draft delete`: an agent deletes a draft it saved (0.46.17).
pub mod draft_delete;
// Linked inboxes that need a person to re-link, and why (0.46.17).
pub mod relink;
// Per-inbox IMAP session cap and provider-throttle cool-down (0.46.17).
pub mod imap_guard;
#[cfg(test)]
mod fake_jmap;
// OA0 (0.46.11): people's mailboxes through a named workspace, end to end.
#[cfg(test)]
mod mailbox_guard_tests;
#[cfg(test)]
mod calendar_link_tests;
// The mail reader, end to end (OA1–OA9).
#[cfg(test)]
mod reader_tests;
// Does this server have mail (the Mail tab's rule), end to end.
#[cfg(test)]
mod reader_presence_tests;
// Drafted replies in the reader: at the top of the thread, edit, send, discard.
#[cfg(test)]
mod reader_drafts_tests;
// `--reply-all` / `--cc` / `--bcc` on hosted reply drafts and replies.
#[cfg(test)]
mod reply_all_tests;
// The per-inbox IMAP session cap and cool-down against a stub server.
#[cfg(test)]
mod imap_guard_tests;
pub mod send;
// The email approval card (send_confirm, 0.46.20).
pub mod send_card;
// `--reply-all` / `--cc` / `--bcc` on reply drafts and replies (0.46.15).
pub mod reply_all;
pub mod submit;
pub mod sieve_user;
// 0.46.6: mailboxes can't write their own Sieve; enotify off; leftover
// user scripts recorded then removed (boot / enable / upgrade); audit.
pub mod sieve_lockdown;
// 0.46.6: mailboxes can't mint their own API keys (sysApiKeyCreate off at
// mint + boot/upgrade); a password rotation revokes the mailbox's keys.
pub mod api_key_lockdown;
// Live probe against a real Stalwart (ignored; root on the probe box).
// Unix only: it sets file modes, and hosted mail is a Linux server's.
#[cfg(all(test, unix))]
mod sieve_lockdown_live;
pub mod spam;
pub mod helper;
pub mod supervisor;
pub mod sysops;
pub mod upgrade;

/// Serializes every test that touches the SINGLETON `mail_server` row
/// (the process-global shared test DB makes concurrent row writers
/// race — the tree has been bitten by exactly this class of flake).
/// Every test that inserts/updates/deletes `mail_server` MUST hold
/// this guard for its whole body.
/// Takes the shared env lock FIRST (`k2_core::test_env::serial`), so a
/// test may combine it with `TempHome` / `EnvVar` in either order.
///
/// READERS too: a test that reaches [`domains::server_info`] (every
/// `engine_from_db` handler) without this guard can pick up another
/// test's row, and with it that test's mock Stalwart, stealing one of its
/// scripted replies (the `dkim` rotate flake). [`assert_mail_server_reader_locked`]
/// makes that a deterministic failure instead of an order-dependent one.
///
/// Re-entrant on the holding thread (a test that holds it may call a
/// helper that takes it again).
#[cfg(test)]
pub(crate) fn mail_server_test_lock() -> MailServerTestGuard {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let serial = if MAIL_LOCK_DEPTH.with(|d| d.get()) > 0 {
        None
    } else {
        Some(k2_core::test_env::serial(&LOCK))
    };
    MAIL_LOCK_DEPTH.with(|d| d.set(d.get() + 1));
    MailServerTestGuard { _serial: serial, _not_send: std::marker::PhantomData }
}

#[cfg(test)]
thread_local! {
    /// How many [`MailServerTestGuard`]s THIS thread holds (the guard is
    /// `!Send`, so it is always released on the thread that took it).
    static MAIL_LOCK_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Guard from [`mail_server_test_lock`]: the env lock + the mail lock, and
/// a per-thread mark that the singleton row is this test's to read.
#[cfg(test)]
#[must_use = "bind the guard for the test's duration"]
pub(crate) struct MailServerTestGuard {
    _serial: Option<k2_core::test_env::SerialGuard>,
    _not_send: std::marker::PhantomData<*const ()>,
}

#[cfg(test)]
impl Drop for MailServerTestGuard {
    fn drop(&mut self) {
        MAIL_LOCK_DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
    }
}

/// Test builds only: fail loudly when a libtest test thread reads the
/// singleton `mail_server` row without [`mail_server_test_lock`].
/// libtest names each test's thread after the test path (`a::b::test`);
/// threads a test spawns (unnamed, or `tokio-runtime-worker`) are not
/// checked: their test holds the guard on its own thread.
#[cfg(test)]
pub(crate) fn assert_mail_server_reader_locked() {
    let me = std::thread::current();
    let Some(name) = me.name() else { return };
    if !name.contains("::") {
        return;
    }
    assert!(
        MAIL_LOCK_DEPTH.with(|d| d.get()) > 0,
        "test `{name}` reads the singleton mail_server row without \
         crate::mail::mail_server_test_lock(): a parallel test's row (and its mock \
         Stalwart) can leak in. Hold the guard for the whole test."
    );
}

/// Deletes the singleton `mail_server` row on drop — even when the test
/// panics, so a failed assertion never leaves a row the next test trips
/// over. Declare it AFTER [`mail_server_test_lock`]'s guard.
#[cfg(test)]
pub(crate) struct MailServerRowCleanup;

#[cfg(test)]
impl Drop for MailServerRowCleanup {
    fn drop(&mut self) {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = conn.execute("DELETE FROM mail_server WHERE id = 1", []);
    }
}
