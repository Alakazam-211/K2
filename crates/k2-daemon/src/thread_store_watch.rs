//! The owner hears when Threads refuse calls: the disk under the Thread
//! store is full or failing, or its file is damaged
//! (`k2_core::overlay::store::trouble`).
//!
//! - **Status.** `GET /health` says `degraded` instead of `ok`; `GET
//!   /status` and the full `/boot-status` carry `threadStore: {state,
//!   since, diskFull, detail}`. All three are unchanged while Threads work.
//! - **The notice** ([`Watch`], its own thread, headless): one priority-1
//!   ticket for the Owner and Admin logins, with a phone push, on the rails
//!   the disk watch uses (`disk_watch::file_server_ticket`), once the
//!   trouble lasted [`GRACE`] (a damaged file: at once). It closes by itself
//!   when Threads work again. A full disk can refuse the ticket too: it is
//!   tried again every minute, and filed afterwards, in the past tense, if
//!   the trouble ended first.

use std::time::Duration;

use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::overlay::store::{self, Fault, Phase};
use serde_json::json;

const TICK: Duration = Duration::from_secs(10);
/// A trouble shorter than this ends without a ticket.
pub const GRACE: Duration = Duration::from_secs(10);
/// Between two tries at a ticket that could not be filed.
const RETRY: Duration = Duration::from_secs(60);
/// The tickets' "agent" name.
const NOTICE_FROM: &str = "Threads";

// ── status ───────────────────────────────────────────────────────────

/// `threadStore` in status answers; `None` while Threads work.
pub fn trouble_json() -> Option<serde_json::Value> {
    store::trouble().map(|t| {
        json!({ "state": t.state(), "since": t.since_ms, "diskFull": t.disk_full, "detail": t.sentence() })
    })
}

/// The `/health` body.
pub fn health_body() -> &'static str {
    match store::trouble() {
        None => r#"{"status":"ok"}"#,
        Some(_) => r#"{"status":"degraded"}"#,
    }
}

/// `,"threadStore":{…}` for the hand-written `/status` body, or nothing.
pub fn status_member() -> String {
    trouble_json().map(|t| format!(r#","threadStore":{t}"#)).unwrap_or_default()
}

// ── the notice ───────────────────────────────────────────────────────

/// Where the tickets go. The daemon's is [`Live`]; tests record.
pub trait Tickets {
    fn file(&self, title: &str, body: &str) -> Result<(), String>;
    /// Titles and ids of this watch's open tickets.
    fn open(&self) -> Result<Vec<(String, String)>, String>;
    fn close(&self, id: &str, note: &str) -> Result<(), String>;
}

struct Live;

impl Tickets for Live {
    fn file(&self, title: &str, body: &str) -> Result<(), String> {
        crate::apps::disk_watch::file_server_ticket(NOTICE_FROM, title, body, 1).map(|_| ())
    }
    fn open(&self) -> Result<Vec<(String, String)>, String> {
        let on = k2_core::db::AUDIT_SENTINEL_IDS[0];
        Ok(k2_core::feedback::list_for_project(on, &k2_core::feedback::ListFilter::Open)?
            .into_iter()
            .filter(|i| i.agent_name == NOTICE_FROM)
            .map(|i| (i.title, i.id))
            .collect())
    }
    fn close(&self, id: &str, note: &str) -> Result<(), String> {
        crate::feedback_routes::close_notice(id, NOTICE_FROM, note).map(|_| ())
    }
}

fn damaged(f: &Fault) -> bool {
    matches!(f.phase, Phase::Damaged(_))
}

fn title_of(f: &Fault, host: &str) -> String {
    if damaged(f) {
        format!("Threads are off on {host}: the Thread store is damaged")
    } else if f.disk_full {
        format!("Threads can't be saved on {host}: the disk is full")
    } else {
        format!("Threads can't be saved on {host}: the disk fails")
    }
}

fn body_of(f: &Fault) -> String {
    let refused = "New messages and cards are refused, and whoever sends one is told that nothing was saved.";
    if let Phase::Damaged(why) = &f.phase {
        return format!(
            "{PRODUCT_NAME} can't read its Thread store, `k2-threads.redb` in its home folder ({why}). {refused} The \
             file was kept as it is and no new one was made, so nothing in it is overwritten.\n\nTo get Threads back: \
             stop {PRODUCT_NAME}, put a good copy of the file back (from a backup), and start {PRODUCT_NAME}. Keep \
             the damaged file."
        );
    }
    let fix = if f.disk_full {
        format!("Free some space (`{CLI_NAME} app resources` shows what uses the most).")
    } else {
        "Check the server's disk.".to_string()
    };
    format!(
        "The disk refused a write to the Thread store ({}). {refused} Nothing saved before is lost.\n\n{fix} \
         {PRODUCT_NAME} then takes messages again by itself, without a restart, and closes this ticket.",
        f.cause
    )
}

/// The notice's state between ticks.
#[derive(Default)]
pub struct Watch {
    /// The trouble of the last tick, and how long it had lasted.
    last: Option<(Fault, Duration)>,
    /// The title filed (or found open) for the trouble at hand.
    told: Option<String>,
    not_before: Option<Duration>,
    /// This watch's tickets are closed, as far as it knows.
    closed: bool,
}

impl Watch {
    /// One look. `clock` is any clock that only goes forward. `works` asks
    /// the store itself, before a ticket left by an earlier run is closed.
    pub fn tick(
        &mut self,
        now: Option<Fault>,
        clock: Duration,
        host: &str,
        tickets: &dyn Tickets,
        works: &dyn Fn() -> bool,
    ) {
        if self.not_before.is_some_and(|at| clock < at) {
            return;
        }
        let res = match now {
            Some(f) => self.during(f, host, tickets),
            None => self.after(host, tickets, works),
        };
        self.not_before = res.err().map(|e| {
            k2_core::log_debug!("[threads] WARN the owner's notice: {e}; trying again in {} s", RETRY.as_secs());
            clock + RETRY
        });
    }

    fn during(&mut self, f: Fault, host: &str, tickets: &dyn Tickets) -> Result<(), String> {
        let ms = chrono::Utc::now().timestamp_millis().saturating_sub(f.since_ms);
        let lasted = Duration::from_millis(ms.max(0) as u64);
        let title = title_of(&f, host);
        let body = body_of(&f);
        let due = lasted >= GRACE || damaged(&f);
        self.last = Some((f, lasted));
        if !due || self.told.as_ref() == Some(&title) {
            return Ok(());
        }
        self.closed = false;
        // One left open by an earlier run says the same.
        if !tickets.open()?.iter().any(|(t, _)| *t == title) {
            tickets.file(&title, &body)?;
        }
        self.told = Some(title);
        Ok(())
    }

    fn after(&mut self, host: &str, tickets: &dyn Tickets, works: &dyn Fn() -> bool) -> Result<(), String> {
        if let Some((f, lasted)) = &self.last {
            if self.told.is_none() && *lasted >= GRACE {
                // No trouble is not yet a store that works: a daemon that
                // handed the store off has none either.
                if !works() {
                    return Ok(());
                }
                let (title, body) = past(f, *lasted, host);
                tickets.file(&title, &body)?;
                // An earlier run's ticket may still say it goes on.
                self.closed = false;
            }
            self.last = None;
            self.told = None;
        }
        if self.closed {
            return Ok(());
        }
        // One in the past tense stays: it is the owner's to close.
        let open: Vec<_> = tickets.open()?.into_iter().filter(|(t, _)| !t.starts_with(PAST)).collect();
        if !open.is_empty() && !works() {
            return Ok(());
        }
        for (_, id) in open {
            tickets.close(&id, "Threads work again: messages are saved, and everything saved before is there.")?;
        }
        self.closed = true;
        Ok(())
    }
}

/// How a ticket filed after the trouble begins.
const PAST: &str = "Threads were paused";

fn past(f: &Fault, lasted: Duration, host: &str) -> (String, String) {
    let min = lasted.as_secs().div_ceil(60);
    let why = if f.disk_full { "the disk was full" } else { "the disk failed" };
    (
        format!("{PAST} for about {min} min on {host}: {why}"),
        format!(
            "The disk refused a write to the Thread store ({}). New messages and cards sent in that time were \
             refused, and whoever sent one was told that nothing was saved. Threads work again and nothing saved \
             before is lost.",
            f.cause
        ),
    )
}

/// The watch's thread (one call, from `disk_watch::spawn`).
pub fn spawn() {
    let _ = std::thread::Builder::new().name("thread-store-watch".into()).spawn(|| {
        let start = std::time::Instant::now();
        let mut watch = Watch::default();
        loop {
            std::thread::sleep(TICK);
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let host = crate::apps::disk_watch::host();
                let works = || store::client_id_get("").is_ok() && store::trouble().is_none();
                watch.tick(store::trouble(), start.elapsed(), &host, &Live, &works);
            }));
            if res.is_err() {
                k2_core::log_debug!("[threads] a look at the Thread store panicked; the next one runs in {} s", TICK.as_secs());
            }
        }
    });
}

#[cfg(test)]
#[path = "thread_store_watch_tests.rs"]
mod tests;
