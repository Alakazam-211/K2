//! Overlay threads + chatter (prd-overlay-threads-v1 S1+S3).
//!
//! Catalog (rusqlite) keys named `conversation_id` — handle
//! `conversation_key` or pinned `workspace_sessions.session_id`, never
//! `v2_session_map`. Documents live in redb: one `docs/{id}` body,
//! collection tables store `seq → id` pointers only.

pub mod approval;
pub mod attachments;
pub mod card_echo;
pub mod card_meta;
pub mod catalog;
pub mod doc;
pub mod doc_meta;
pub mod link_preview;
pub mod options;
pub mod project;
pub mod store;
mod store_slot;
mod card_error;
pub mod summary;
pub mod thumbs;
pub mod ticket;
pub mod transfer;
pub mod vault;

use parking_lot::Mutex;
use rusqlite::Connection;

use crate::product_name;

pub use doc::{CardAction, ChoiceBody, ChoiceOption, CLOSED_DISMISSED, CLOSED_WITHDRAWN, CLOSE_REASON_MAX_CHARS, CollectedMeta, DesignOrigin, HandoffCardBody, ImportedMeta, OverlayDoc, OverlayItem, OverlayLink, PostAuthor, ReplyTo, SecretBody, SecretInject, SecretProposal, ThreadChangedFile, ThreadChanges, NoticeAction, SystemNotice, ThreadContext, THREAD_CHANGES_MAX_FILES, WidgetOrigin, WidgetPlacementClaim};
pub use card_error::CardError;
pub use approval::{mark_approval, post_approval, ApprovalCardBody};
pub use attachments::ThreadAttachment;
pub use options::{check_ask_caps, parse_ask_options, parse_options_value, split_ask_options, split_options_csv, AskOptions};
pub use store::{ClientIdHit, ExtTxn, OverlayPage, SeqRemap, ThreadDelta};
pub use transfer::IMPORTED_READ_ONLY;

static WRITE: Mutex<()> = Mutex::new(());

/// Write a **collected** conversation (lines K2 gathers from an outside
/// agent product, e.g. a local Grok Bot at `gb:<name>`) in one redb
/// transaction under the overlay write lock: dedupe index, in-place
/// updates, appends and the collector's cursor commit together or not at
/// all. These conversations have no workspace: nothing here wakes an
/// agent, injects into a PTY, pushes a notification or federates.
pub fn collected_write<R>(
    conversation_id: &str,
    f: impl FnOnce(&mut ExtTxn<'_>) -> Result<R, String>,
) -> Result<R, String> {
    let _guard = WRITE.lock();
    store::ext_write(conversation_id, f)
}

/// A collected conversation's cursor JSON (see [`collected_write`]).
pub fn collected_state(conversation_id: &str) -> Result<Option<Vec<u8>>, String> {
    store::ext_state(conversation_id)
}

/// A conversation's Thread + Chatter moved to a new key (Codex/Hermes
/// adoption: the pane key → the provider's conversation id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationMove {
    pub project_id: String,
    pub from: String,
    pub to: String,
    /// Thread rows moved from `from`.
    pub thread_moved: usize,
    /// Thread rows now under `to` (moved + any already there).
    pub thread_total: usize,
    pub chatter_moved: usize,
    pub chatter_total: usize,
}

/// Called after every [`move_conversation`] that moved something. The
/// daemon registers one that tells live Thread views to follow the new
/// key and moves the open Thread turn; k2-core alone has no event bus.
static MOVE_LISTENER: std::sync::OnceLock<fn(&ConversationMove)> = std::sync::OnceLock::new();

/// Register the move listener (first call wins; later calls no-op).
pub fn set_move_listener(f: fn(&ConversationMove)) {
    let _ = MOVE_LISTENER.set(f);
}

/// Called by [`follow_conversation`] when a conversation's key changed but
/// its Thread had nothing to move: `(from, to)`. The daemon registers one
/// that tells live Thread views on `from` to follow `to`.
static REKEY_LISTENER: std::sync::OnceLock<fn(&str, &str)> = std::sync::OnceLock::new();

/// Register the rekey listener (first call wins; later calls no-op).
pub fn set_rekey_listener(f: fn(&str, &str)) {
    let _ = REKEY_LISTENER.set(f);
}

/// A conversation is known by a new key from now on (a chat's pane key →
/// the id its AI tool minted): [`move_conversation`], and when its Thread
/// had nothing to move (a fresh chat whose Thread was opened but never
/// written), the rekey listener still fires, so a view already open on
/// `from` follows `to`. Without it that view stayed on the empty `from`
/// while the first message and the reply landed under `to`.
pub fn follow_conversation(
    conn: &Connection,
    from: &str,
    to: &str,
) -> Result<Option<ConversationMove>, String> {
    let moved = move_conversation(conn, from, to)?;
    let (f, t) = (from.trim(), to.trim());
    if moved.is_none() && !f.is_empty() && !t.is_empty() && f != t {
        if let Some(listener) = REKEY_LISTENER.get() {
            listener(f, t);
        }
    }
    Ok(moved)
}

/// Move the Thread (and Chatter) of conversation `from` to `to`: the
/// catalog row and the redb `seq → id` pointers, merged by doc id with
/// any rows already under `to` and renumbered after them in time order
/// (see [`store::move_conversation`]). One redb transaction plus one
/// SQLite savepoint, under the overlay write lock, so a concurrent post
/// can neither be lost nor land twice. Hold the shared DB lock (`conn`)
/// across the key change that made `to` the address's conversation, so
/// no post resolves in between.
///
/// `Ok(None)` when there is nothing to move (`from` has no catalog row,
/// or the keys are equal / empty). Calls the move listener on success.
pub fn move_conversation(
    conn: &Connection,
    from: &str,
    to: &str,
) -> Result<Option<ConversationMove>, String> {
    let from = from.trim();
    let to = to.trim();
    if from.is_empty() || to.is_empty() || from == to {
        return Ok(None);
    }
    let moved = {
        let _guard = WRITE.lock();
        let Some((project_id, _, _)) = catalog::get(conn, from)? else {
            return Ok(None);
        };
        conn.execute_batch("SAVEPOINT overlay_move")
            .map_err(|e| format!("overlay move savepoint: {e}"))?;
        let res = store::move_conversation(from, to, |thread, chatter| {
            catalog::apply_move(
                conn,
                from,
                to,
                &project_id,
                thread.total as i64,
                chatter.total as i64,
            )?;
            // The move renumbered the Thread: every person's read cursor
            // follows it in the same savepoint (thread-read-v1).
            crate::read_state::remap_thread_move(conn, from, to, &thread.remap, false)
        });
        match res {
            Ok((thread, chatter)) => {
                conn.execute_batch("RELEASE overlay_move")
                    .map_err(|e| format!("overlay move release: {e}"))?;
                ConversationMove {
                    project_id,
                    from: from.to_string(),
                    to: to.to_string(),
                    thread_moved: thread.moved,
                    thread_total: thread.total,
                    chatter_moved: chatter.moved,
                    chatter_total: chatter.total,
                }
            }
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK TO overlay_move; RELEASE overlay_move");
                return Err(e);
            }
        }
    };
    if let Some(f) = MOVE_LISTENER.get() {
        f(&moved);
    }
    Ok(Some(moved))
}

/// Split a conversation two workspaces shared (TR20, fork tabs): move the
/// Thread/Chatter docs `take` accepts from `from` to `to` (catalog row in
/// `to_project_id`), under the overlay write lock in one redb transaction
/// plus one SQLite savepoint. `from`'s catalog row and its remaining
/// rows' seqs are left as they are. Fires no move listener: no client is
/// on `to` yet. `Ok(None)` when nothing matched.
pub fn split_conversation(
    conn: &Connection,
    from: &str,
    to: &str,
    to_project_id: &str,
    take: &dyn Fn(&OverlayDoc) -> bool,
) -> Result<Option<ConversationMove>, String> {
    let from = from.trim();
    let to = to.trim();
    if from.is_empty() || to.is_empty() || from == to {
        return Ok(None);
    }
    let _guard = WRITE.lock();
    if catalog::get(conn, from)?.is_none() {
        return Ok(None);
    }
    conn.execute_batch("SAVEPOINT overlay_split")
        .map_err(|e| format!("overlay split savepoint: {e}"))?;
    let res = store::split_conversation(from, to, take, |thread, chatter| {
        if thread.moved == 0 && chatter.moved == 0 {
            return Ok(());
        }
        catalog::ensure_conversation(conn, to, to_project_id)?;
        conn.execute(
            "UPDATE overlay_conversations \
             SET last_thread_seq = MAX(last_thread_seq, ?2), last_chatter_seq = MAX(last_chatter_seq, ?3) \
             WHERE conversation_id = ?1",
            rusqlite::params![to, thread.total as i64, chatter.total as i64],
        )
        .map_err(|e| format!("overlay catalog split: {e}"))?;
        // `to` inherits each person's read state for the rows it took
        // (thread-read-v1); `from` keeps its seqs and cursors.
        crate::read_state::remap_thread_move(conn, from, to, &thread.remap, true)
    });
    match res {
        Ok((thread, chatter)) => {
            conn.execute_batch("RELEASE overlay_split")
                .map_err(|e| format!("overlay split release: {e}"))?;
            if thread.moved == 0 && chatter.moved == 0 {
                return Ok(None);
            }
            Ok(Some(ConversationMove {
                project_id: to_project_id.to_string(),
                from: from.to_string(),
                to: to.to_string(),
                thread_moved: thread.moved,
                thread_total: thread.total,
                chatter_moved: chatter.moved,
                chatter_total: chatter.total,
            }))
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK TO overlay_split; RELEASE overlay_split");
            Err(e)
        }
    }
}

/// Post overlay text onto the Thread collection only (not Chatter).
pub fn post_thread(
    conn: &Connection,
    conversation_id: &str,
    project_id: &str,
    from: &str,
    to: &str,
    body: &str,
    via: &str,
) -> Result<(OverlayItem, Vec<OverlayLink>), String> {
    post_thread_with_origin(conn, conversation_id, project_id, from, to, body, via, None, None)
}

/// [`post_thread`], recording the Garden widget that sent the post for the
/// person (prd-zen-user-widgets-v2 UWB12a) on the doc as `widget`, and the
/// person who sent it (the caller's credential, never the body) as `author`.
#[allow(clippy::too_many_arguments)]
pub fn post_thread_with_origin(
    conn: &Connection,
    conversation_id: &str,
    project_id: &str,
    from: &str,
    to: &str,
    body: &str,
    via: &str,
    widget: Option<WidgetOrigin>,
    author: Option<PostAuthor>,
) -> Result<(OverlayItem, Vec<OverlayLink>), String> {
    post_thread_with_attachments(conn, conversation_id, project_id, from, to, body, via, widget, author, Vec::new(), None)
}

/// [`post_thread_with_origin`] with file objects (0.46.1,
/// `thread-attachments-v1`). `attachments` must come from
/// [`attachments::snapshot_all`] (the daemon's checks); this only stores
/// them. `context` (thread-context-v1) is the Board context line the daemon
/// already checked (origin, gate, text); stored as its own field, never in
/// the body, its text redacted like the body.
#[allow(clippy::too_many_arguments)]
pub fn post_thread_with_attachments(
    conn: &Connection,
    conversation_id: &str,
    project_id: &str,
    from: &str,
    to: &str,
    body: &str,
    via: &str,
    widget: Option<WidgetOrigin>,
    author: Option<PostAuthor>,
    attachments: Vec<ThreadAttachment>,
    context: Option<ThreadContext>,
) -> Result<(OverlayItem, Vec<OverlayLink>), String> {
    match post_thread_keyed(
        conn, conversation_id, project_id, from, to, body, via, widget, author, attachments, context, None, PostExtras::default(),
    )? {
        ThreadPost::Posted(item, links) => Ok((item, links)),
        ThreadPost::Duplicate(_) => Err("overlay post: a keyless post found a client key".to_string()),
    }
}

/// post-idempotency-v1 (0.46.8): a Thread post's client key. `key` is
/// `{ns}/{client_msg_id}` (the namespace from the sender's credential).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientMsgKey {
    pub key: String,
    pub client_msg_id: String,
    /// What the sender sent (text + files), hashed: a repeat whose body
    /// differs is answered `mismatch:true` (the first write still wins).
    pub body_hash: String,
    pub at_ms: i64,
}

/// What [`post_thread_keyed`] did.
// A one-shot return value matched at once by the caller; boxing the post
// would add an allocation per Thread post for nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum ThreadPost {
    Posted(OverlayItem, Vec<OverlayLink>),
    /// The client key was already kept: nothing was written. The caller
    /// finds the stored post under ITS resolved conversation (the doc may
    /// have moved since; a doc that isn't there is a key reused in another
    /// chat).
    Duplicate(store::ClientIdHit),
}

/// The client key's stored post, if the key is still kept (a read-only
/// look before the caller does any work; [`post_thread_keyed`] checks
/// again under the write lock, which is what makes the first write win).
pub fn client_msg_lookup(key: &str) -> Result<Option<store::ClientIdHit>, String> {
    store::client_id_get(key)
}

/// Drop the client keys written before `before_ms` (the daemon's sweep).
pub fn sweep_client_msg_ids(before_ms: i64) -> Result<usize, String> {
    let _guard = WRITE.lock();
    store::sweep_client_ids(before_ms)
}

/// [`post_thread_with_attachments`] with an optional client key
/// (post-idempotency-v1): under the overlay write lock, a key already kept
/// returns [`ThreadPost::Duplicate`] and writes nothing (no seq is taken);
/// otherwise the key is written in the post's own redb transaction.
/// `reply_to` (thread-reply-to-v1) is the target the daemon already found
/// in this Thread; it is stored as the doc's `replyTo`.
#[allow(clippy::too_many_arguments)]
pub fn post_thread_keyed(
    conn: &Connection,
    conversation_id: &str,
    project_id: &str,
    from: &str,
    to: &str,
    body: &str,
    via: &str,
    widget: Option<WidgetOrigin>,
    author: Option<PostAuthor>,
    attachments: Vec<ThreadAttachment>,
    context: Option<ThreadContext>,
    client: Option<&ClientMsgKey>,
    extras: PostExtras,
) -> Result<ThreadPost, String> {
    refuse_system_author(author.as_ref())?;
    let _guard = WRITE.lock();
    if let Some(c) = client {
        if let Some(hit) = store::client_id_get(&c.key)? {
            return Ok(ThreadPost::Duplicate(hit));
        }
    }
    let seq = catalog::next_thread_seq(conn, conversation_id, project_id)?;
    let id = uuid::Uuid::new_v4().to_string();
    let mut doc = OverlayDoc::text(
        id.clone(),
        from.trim().to_string(),
        to.trim().to_string(),
        body.to_string(),
        via,
    );
    doc.widget = widget;
    doc.author = author;
    doc.attachments = attachments;
    doc.context = context.map(|mut c| {
        c.text = crate::redaction::redact(&c.text);
        c
    });
    doc.client_msg_id = client.map(|c| c.client_msg_id.clone());
    doc.reply_to = extras.reply_to;
    // link-preview-v1: the picture is stored only when its bytes are the
    // ones the ref names; otherwise the preview rides without `image`.
    let (preview, image) = match extras.link_preview {
        Some(mut p) => {
            let image = match (&p.image, extras.link_preview_image) {
                (Some(img), Some(bytes)) if img.reference == link_preview::ref_for(&bytes) => Some(bytes),
                _ => None,
            };
            if image.is_none() {
                p.image = None;
            }
            (Some(p), image)
        }
        None => (None, None),
    };
    doc.link_preview = preview;
    let write = client.map(|c| store::ClientIdWrite { key: &c.key, at_ms: c.at_ms, body_hash: &c.body_hash });
    let extras = store::CommitExtras { client: write, image: image.as_deref(), ..Default::default() };
    store::commit_write_with(&doc, Some((conversation_id, seq)), &[], None, extras)?;
    let item = OverlayItem {
        collection: "thread".to_string(),
        seq,
        id: id.clone(),
        doc,
        conversation_id: Some(conversation_id.to_string()),
    };
    let links = vec![OverlayLink {
        collection: "thread",
        conversation_id: Some(conversation_id.to_string()),
        seq,
        id,
    }];
    Ok(ThreadPost::Posted(item, links))
}

/// The optional parts of a Thread post ([`post_thread_keyed`]).
#[derive(Debug, Clone, Default)]
pub struct PostExtras {
    /// thread-reply-to-v1: the target the daemon already found in this
    /// Thread; stored as the doc's `replyTo`.
    pub reply_to: Option<ReplyTo>,
    /// link-preview-v1: the cleaned preview (the daemon checked D5).
    pub link_preview: Option<link_preview::LinkPreview>,
    /// Its picture's JPEG, stored in the post's own write when the bytes
    /// hash to `link_preview.image.ref`.
    pub link_preview_image: Option<Vec<u8>>,
}

/// link-preview-v1: a message's picture bytes (`None` when it has none).
pub fn link_preview_image(doc_id: &str) -> Result<Option<Vec<u8>>, String> {
    store::link_preview_image(doc_id)
}

/// link-preview-v1: drop picture rows whose message is gone or deleted
/// (the daemon's sweep). Returns how many went.
pub fn sweep_link_preview_images() -> Result<usize, String> {
    let _guard = WRITE.lock();
    store::sweep_link_preview_images()
}

/// The refusal when a post door hands the core K2's own stamp
/// (thread-system-notice-v1): only [`post_system_notice`] writes it.
pub const SYSTEM_AUTHOR_REFUSED: &str = concat!("only ", product_name!(), " itself posts as ", product_name!(), " (system)");

/// Belt for every post funnel a person, agent or App guest reaches: the
/// `system` stamp never comes from a caller. The doors stamp the
/// credential, so this only fires on a bug.
fn refuse_system_author(author: Option<&PostAuthor>) -> Result<(), String> {
    match author {
        Some(a) if a.is_system() => Err(SYSTEM_AUTHOR_REFUSED.to_string()),
        _ => Ok(()),
    }
}

/// K2's own line on a Thread (thread-system-notice-v1): from `k2`, the
/// `system` stamp, `notice` on the doc, `body` as K2 wrote it. No inject,
/// no wake, no push (the caller posts nothing else).
///
/// `resend`: the delivery to send again when a person presses "Send
/// again" (the daemon's own JSON, never served to a client). It is kept
/// beside the doc under the same write lock, and the notice gets the
/// `resend` button first, with `{thread: to, doc: <this id>}`.
#[allow(clippy::too_many_arguments)]
pub fn post_system_notice(
    conn: &Connection,
    conversation_id: &str,
    project_id: &str,
    to: &str,
    body: &str,
    via: &str,
    mut notice: SystemNotice,
    resend: Option<&str>,
) -> Result<(OverlayItem, Vec<OverlayLink>), String> {
    let _guard = WRITE.lock();
    let seq = catalog::next_thread_seq(conn, conversation_id, project_id)?;
    let id = uuid::Uuid::new_v4().to_string();
    let to = to.trim().to_string();
    notice.actions.retain(|a| a.id != doc::NOTICE_ACTION_RESEND);
    if resend.is_some() {
        notice.actions.insert(0, NoticeAction::resend(&to, &id));
    }
    let doc = OverlayDoc::system_text(id.clone(), to, body.to_string(), via, notice);
    let extras = store::CommitExtras { resend, ..Default::default() };
    store::commit_write_with(&doc, Some((conversation_id, seq)), &[], None, extras)?;
    Ok(item_and_thread_link(conversation_id, seq, id, doc))
}

/// Refusals [`claim_notice_resend`] returns (the daemon maps them).
pub const NOTICE_NOT_FOUND: &str = "notice not found";
/// The doc has no "Send again" (not a K2 notice, or a notice of another
/// kind), or what it would send is gone.
pub const NOTICE_NOT_RESENDABLE: &str = "this notice has nothing to send again";

/// What [`claim_notice_resend`] found.
#[derive(Debug, Clone)]
pub enum ResendClaim {
    /// First press: the notice now shows it done (`doneAt`, `doneBy`), and
    /// `job` is the delivery to queue again (the daemon's JSON).
    Claimed { item: OverlayItem, job: String },
    /// Pressed before: nothing changed. `done_at` is when.
    Already { item: OverlayItem, done_at: i64 },
}

/// The delivery a notice's "Send again" would send, without claiming it
/// (the daemon checks it before [`claim_notice_resend`]).
pub fn notice_resend_job(notice_id: &str) -> Result<Option<String>, String> {
    store::notice_resend_get(notice_id)
}

/// "Send again" on K2's notice `notice_id` in `conversation_id`, once:
/// under the overlay write lock, the first press marks the button done and
/// takes the kept delivery (one store write that also notes the change for
/// delta readers); every later press is [`ResendClaim::Already`].
pub fn claim_notice_resend(conversation_id: &str, notice_id: &str, by: PostAuthor) -> Result<ResendClaim, String> {
    let _guard = WRITE.lock();
    let seq = store::thread_seq_of(conversation_id, notice_id)?.ok_or_else(|| NOTICE_NOT_FOUND.to_string())?;
    let mut doc = store::get_doc(notice_id)?.ok_or_else(|| NOTICE_NOT_FOUND.to_string())?;
    if !doc.by_system() {
        return Err(NOTICE_NOT_RESENDABLE.to_string());
    }
    let item = |doc: OverlayDoc| OverlayItem {
        collection: "thread".to_string(),
        seq,
        id: notice_id.to_string(),
        doc,
        conversation_id: Some(conversation_id.to_string()),
    };
    let Some(action) = doc
        .system_notice
        .as_mut()
        .and_then(|n| n.actions.iter_mut().find(|a| a.id == doc::NOTICE_ACTION_RESEND))
    else {
        return Err(NOTICE_NOT_RESENDABLE.to_string());
    };
    if let Some(at) = action.done_at {
        return Ok(ResendClaim::Already { item: item(doc), done_at: at });
    }
    let job = store::notice_resend_get(notice_id)?.ok_or_else(|| NOTICE_NOT_RESENDABLE.to_string())?;
    action.done_at = Some(doc::now_secs());
    action.done_by = Some(by);
    store::put_notice_doc_resent(conversation_id, seq, &doc)?;
    Ok(ResendClaim::Claimed { item: item(doc), job })
}

/// A person's Design-notes post (prd-browser-design-mode-v1 D-A10): one
/// Thread text item carrying `design`, otherwise exactly
/// [`post_thread_with_origin`].
#[allow(clippy::too_many_arguments)]
pub fn post_thread_design(
    conn: &Connection,
    conversation_id: &str,
    project_id: &str,
    from: &str,
    to: &str,
    body: &str,
    via: &str,
    design: DesignOrigin,
    author: Option<PostAuthor>,
) -> Result<(OverlayItem, Vec<OverlayLink>), String> {
    refuse_system_author(author.as_ref())?;
    let _guard = WRITE.lock();
    let seq = catalog::next_thread_seq(conn, conversation_id, project_id)?;
    let id = uuid::Uuid::new_v4().to_string();
    let mut doc = OverlayDoc::text(
        id.clone(),
        from.trim().to_string(),
        to.trim().to_string(),
        body.to_string(),
        via,
    );
    doc.design = Some(design);
    doc.author = author;
    store::commit_write(&doc, Some((conversation_id, seq)), &[], None)?;
    let item = OverlayItem {
        collection: "thread".to_string(),
        seq,
        id: id.clone(),
        doc,
        conversation_id: Some(conversation_id.to_string()),
    };
    let links = vec![OverlayLink {
        collection: "thread",
        conversation_id: Some(conversation_id.to_string()),
        seq,
        id,
    }];
    Ok((item, links))
}

/// The cards waiting on a person in one conversation (or, `None`, every
/// conversation), as `(conversation, card id)`: pending choice / secret
/// cards whose time has not passed (`now`, unix seconds). thread-read-v1
/// `waiting`: reading never clears it, only an answer, a dismiss/void or
/// the card's expiry.
pub fn waiting_cards(conversation_id: Option<&str>, now: i64) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for (conv, card) in store::pending_cards(conversation_id)? {
        match store::get_doc(&card)? {
            Some(doc) if store::is_waiting_card(&doc) && !doc.is_due(now) => out.push((conv, card)),
            _ => {}
        }
    }
    Ok(out)
}

/// Fill the read-state facts (`doc_meta`, speed pass P6) of docs written
/// before this build, on one background thread: a batch per write
/// transaction, a short pause between batches so posts are never held
/// up. Counts are exact meanwhile (a doc with no row is read the old
/// way); this only makes them cheap. Returns at once; a store that was
/// walked already costs one read. Called by the daemon after `ready`.
pub fn spawn_doc_meta_backfill() {
    let spawned = std::thread::Builder::new().name("k2-doc-meta-backfill".into()).spawn(|| {
        let started = std::time::Instant::now();
        let mut steps = 0u64;
        loop {
            match store::backfill_doc_meta_step(DOC_META_BACKFILL_BATCH) {
                Ok(true) => {
                    if steps > 0 {
                        crate::log_debug!("[overlay] doc_meta backfill done: {steps} batches in {:?}", started.elapsed());
                    }
                    return;
                }
                Ok(false) => {
                    steps += 1;
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(e) => {
                    crate::log_debug!("[overlay] WARN doc_meta backfill stopped (counts stay exact, read the old way): {e}");
                    return;
                }
            }
        }
    });
    if let Err(e) = spawned {
        crate::log_debug!("[overlay] WARN doc_meta backfill thread: {e}");
    }
}

/// Docs per backfill write transaction.
const DOC_META_BACKFILL_BATCH: usize = 500;

/// True when this Thread doc is a card waiting on a person now.
pub fn is_waiting_now(doc: &OverlayDoc, now: i64) -> bool {
    store::is_waiting_card(doc) && !doc.is_due(now)
}

/// One overlay document by id, whatever conversation it sits in (None when
/// there is no such doc). Callers check it belongs where they expect.
pub fn get_doc(id: &str) -> Result<Option<OverlayDoc>, String> {
    store::get_doc(id)
}

/// `doc_id` read only when it is on `conversation_id`'s Thread (else
/// `None`, even when the id exists elsewhere).
pub fn get_thread_doc(conversation_id: &str, doc_id: &str) -> Result<Option<OverlayDoc>, String> {
    if store::thread_seq_of(conversation_id, doc_id)?.is_none() {
        return Ok(None);
    }
    store::get_doc(doc_id)
}

/// One Thread item of this conversation by id (None when it is not there).
pub fn find_thread_item(conversation_id: &str, id: &str) -> Result<Option<OverlayItem>, String> {
    Ok(store::read_thread(conversation_id, 0)?.into_iter().find(|i| i.id == id))
}

/// How long a choice card stays open by default (a
/// card is not an open gate forever). Same as a vault secret request.
pub const DEFAULT_CARD_EXPIRY_SECS: i64 = 7 * 24 * 60 * 60;

/// Unix seconds now (card times).
pub fn now_secs() -> i64 {
    doc::now_secs()
}

/// Post a choice card onto Thread. Returns immediately; card is `pending`.
/// `expires_at` (unix seconds): when the daemon's sweep expires it if it
/// is still pending; None keeps it open until answered or voided.
#[allow(clippy::too_many_arguments)]
pub fn post_choice(
    conn: &Connection,
    conversation_id: &str,
    project_id: &str,
    from: &str,
    to: &str,
    prompt: &str,
    options: Vec<String>,
    allow_custom: bool,
    expires_at: Option<i64>,
) -> Result<(OverlayItem, Vec<OverlayLink>), String> {
    post_choice_with_action(conn, conversation_id, project_id, from, to, prompt, options, allow_custom, expires_at, None)
}

/// [`post_choice`] stamped with who asked (`thread/ask`, 0.46.13): the
/// caller's credential, never the body. K2's own cards keep none. `meta`:
/// the asker's map (0.46.17), already checked ([`card_meta::check`]).
#[allow(clippy::too_many_arguments)]
pub fn post_choice_by(
    conn: &Connection,
    conversation_id: &str,
    project_id: &str,
    from: &str,
    to: &str,
    prompt: &str,
    options: Vec<String>,
    allow_custom: bool,
    expires_at: Option<i64>,
    author: Option<PostAuthor>,
    meta: Option<card_meta::CardMeta>,
) -> Result<(OverlayItem, Vec<OverlayLink>), String> {
    post_choice_inner(conn, conversation_id, project_id, from, to, prompt, options, allow_custom, expires_at, None, author, meta, ChoiceExtra::default()).map_err(String::from)
}

/// [`post_choice_by`] for one person (`k2 thread ask --for`), checked by
/// the daemon first.
#[allow(clippy::too_many_arguments)]
pub fn post_choice_for(
    conn: &Connection,
    conversation_id: &str,
    project_id: &str,
    from: &str,
    to: &str,
    prompt: &str,
    options: Vec<String>,
    allow_custom: bool,
    expires_at: Option<i64>,
    author: Option<PostAuthor>,
    meta: Option<card_meta::CardMeta>,
    card_for: Option<doc::CardFor>,
) -> Result<(OverlayItem, Vec<OverlayLink>), CardError> {
    post_choice_inner(conn, conversation_id, project_id, from, to, prompt, options, allow_custom, expires_at, None, author, meta, ChoiceExtra { card_for, ..Default::default() })
}

/// The daemon-only parts of a choice card ([`post_choice_inner`]).
#[derive(Default)]
struct ChoiceExtra {
    origin: Option<String>,
    general: Option<serde_json::Value>,
    card_for: Option<doc::CardFor>,
}

/// [`post_choice_with_action`] that also carries a general kind's drawing
/// hints (`choice.general`, prd-permission-card-tiers-v1 §2.5): K2's own
/// general action cards (the email approval card, `send_confirm`). The
/// prompt stays complete without them.
#[allow(clippy::too_many_arguments)]
pub fn post_choice_with_action_general(
    conn: &Connection,
    conversation_id: &str,
    project_id: &str,
    from: &str,
    to: &str,
    prompt: &str,
    options: Vec<String>,
    expires_at: Option<i64>,
    action: CardAction,
    general: serde_json::Value,
) -> Result<(OverlayItem, Vec<OverlayLink>), String> {
    let extra = ChoiceExtra { general: Some(general), ..ChoiceExtra::default() };
    post_choice_inner(conn, conversation_id, project_id, from, to, prompt, options, false, expires_at, Some(action), None, None, extra).map_err(String::from)
}

/// [`post_choice_by`] with the daemon's own tags (never from a request
/// body): `origin` (`sample`, `harness_approval`) and `general` (the
/// reserved kinds' drawing hints). No custom answer.
#[allow(clippy::too_many_arguments)]
pub fn post_choice_tagged(
    conn: &Connection,
    conversation_id: &str,
    project_id: &str,
    from: &str,
    to: &str,
    prompt: &str,
    options: Vec<String>,
    expires_at: Option<i64>,
    author: Option<PostAuthor>,
    origin: Option<String>,
    general: Option<serde_json::Value>,
) -> Result<(OverlayItem, Vec<OverlayLink>), CardError> {
    post_choice_inner(conn, conversation_id, project_id, from, to, prompt, options, false, expires_at, None, author, None, ChoiceExtra { origin, general, card_for: None })
}

/// [`post_choice`] with an action (0.46.3, agents present settings cards):
/// K2 runs `action` when a person taps an option (the daemon's answer route
/// refuses agents, K2 terminals, widgets and guests for it).
#[allow(clippy::too_many_arguments)]
pub fn post_choice_with_action(
    conn: &Connection,
    conversation_id: &str,
    project_id: &str,
    from: &str,
    to: &str,
    prompt: &str,
    options: Vec<String>,
    allow_custom: bool,
    expires_at: Option<i64>,
    action: Option<CardAction>,
) -> Result<(OverlayItem, Vec<OverlayLink>), String> {
    post_choice_inner(conn, conversation_id, project_id, from, to, prompt, options, allow_custom, expires_at, action, None, None, ChoiceExtra::default()).map_err(String::from)
}

#[allow(clippy::too_many_arguments)]
fn post_choice_inner(
    conn: &Connection,
    conversation_id: &str,
    project_id: &str,
    from: &str,
    to: &str,
    prompt: &str,
    options: Vec<String>,
    allow_custom: bool,
    expires_at: Option<i64>,
    action: Option<CardAction>,
    author: Option<PostAuthor>,
    meta: Option<card_meta::CardMeta>,
    extra: ChoiceExtra,
) -> Result<(OverlayItem, Vec<OverlayLink>), CardError> {
    let prompt = prompt.trim();
    if prompt.is_empty() {
        return Err(CardError::refused("ask prompt must not be empty"));
    }
    if options.is_empty() {
        return Err(CardError::refused("ask requires at least one option"));
    }
    refuse_system_author(author.as_ref()).map_err(CardError::Refused)?;
    let _guard = WRITE.lock();
    let seq = catalog::next_thread_seq(conn, conversation_id, project_id).map_err(CardError::Store)?;
    let id = uuid::Uuid::new_v4().to_string();
    let mut doc = OverlayDoc::choice(
        id.clone(),
        from.trim().to_string(),
        to.trim().to_string(),
        prompt.to_string(),
        options,
        allow_custom,
    );
    // Permission cards are `via: "permission"` (phone contract §17.2);
    // every other card (keep-as-mine included) keeps `via: "card"`.
    if action
        .as_ref()
        .is_some_and(|a| a.id == crate::permission::CARD_ACTION_PERMISSION || a.id == crate::permission::CARD_ACTION_BATCH)
    {
        doc.via = Some(crate::permission::DOC_VIA.to_string());
    }
    if let Some(c) = doc.choice.as_mut() {
        c.expires_at = expires_at;
        c.action = action;
        c.meta = meta;
        c.origin = extra.origin;
        c.general = extra.general;
        c.card_for = extra.card_for;
    }
    doc.author = author;
    let extras = store::CommitExtras { card_expires_at: expires_at, ..Default::default() };
    store::commit_write_with(&doc, Some((conversation_id, seq)), &[], None, extras).map_err(CardError::Store)?;
    Ok(item_and_thread_link(conversation_id, seq, id, doc))
}

/// Post a secret card onto Thread. Value is not stored in the document.
/// `expires_at`: the vault request's expiry (7 days), shown on the card
/// and swept like a choice card's (the vault expires its request too).
#[allow(clippy::too_many_arguments)]
pub fn post_secret(
    conn: &Connection,
    conversation_id: &str,
    project_id: &str,
    from: &str,
    to: &str,
    name: &str,
    prompt: Option<&str>,
    proposal: SecretProposal,
    expires_at: Option<i64>,
) -> Result<(OverlayItem, Vec<OverlayLink>), String> {
    post_secret_by(conn, conversation_id, project_id, from, to, name, prompt, proposal, expires_at, None).map_err(String::from)
}

/// [`post_secret`] stamped with who asked (`thread/secret`, 0.46.13): the
/// caller's credential, never the body. K2's own cards keep none.
#[allow(clippy::too_many_arguments)]
pub fn post_secret_by(
    conn: &Connection,
    conversation_id: &str,
    project_id: &str,
    from: &str,
    to: &str,
    name: &str,
    prompt: Option<&str>,
    proposal: SecretProposal,
    expires_at: Option<i64>,
    author: Option<PostAuthor>,
) -> Result<(OverlayItem, Vec<OverlayLink>), CardError> {
    vault::validate_name(name).map_err(CardError::Refused)?;
    refuse_system_author(author.as_ref()).map_err(CardError::Refused)?;
    let _guard = WRITE.lock();
    let seq = catalog::next_thread_seq(conn, conversation_id, project_id).map_err(CardError::Store)?;
    let id = uuid::Uuid::new_v4().to_string();
    let prompt = prompt
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut doc = OverlayDoc::secret_card(
        id.clone(),
        from.trim().to_string(),
        to.trim().to_string(),
        name.trim().to_string(),
        prompt,
        proposal,
    );
    if let Some(s) = doc.secret.as_mut() {
        s.expires_at = expires_at;
    }
    doc.author = author;
    let extras = store::CommitExtras { card_expires_at: expires_at, ..Default::default() };
    store::commit_write_with(&doc, Some((conversation_id, seq)), &[], None, extras).map_err(CardError::Store)?;
    Ok(item_and_thread_link(conversation_id, seq, id, doc))
}

/// Post a `handoff` card onto Thread (prd-agent-secret-handoff-v1 §10.1).
/// Holds names and the delivery id only. The vault owns its expiry (7
/// days), so no overlay expiry entry is indexed; the daemon closes the
/// card with [`mark_handoff`].
pub fn post_handoff(
    conn: &Connection,
    conversation_id: &str,
    project_id: &str,
    from: &str,
    to: &str,
    body: &str,
    card: HandoffCardBody,
) -> Result<(OverlayItem, Vec<OverlayLink>), String> {
    vault::validate_name(&card.name)?;
    let _guard = WRITE.lock();
    let seq = catalog::next_thread_seq(conn, conversation_id, project_id)?;
    let id = uuid::Uuid::new_v4().to_string();
    let doc = OverlayDoc::handoff_card(id.clone(), from.trim().to_string(), to.trim().to_string(), body.to_string(), card);
    store::commit_write(&doc, Some((conversation_id, seq)), &[], None)?;
    Ok(item_and_thread_link(conversation_id, seq, id, doc))
}

/// Post K2's changed-files card for one turn onto Thread (workbench-v1
/// B7): kind `changes`, `body` the plain summary. No inject, no wake, no
/// push (the caller posts nothing else).
pub fn post_changes(
    conn: &Connection,
    conversation_id: &str,
    project_id: &str,
    from: &str,
    to: &str,
    body: &str,
    changes: ThreadChanges,
) -> Result<(OverlayItem, Vec<OverlayLink>), String> {
    let _guard = WRITE.lock();
    let seq = catalog::next_thread_seq(conn, conversation_id, project_id)?;
    let id = uuid::Uuid::new_v4().to_string();
    let doc = OverlayDoc::changes_card(id.clone(), from.trim().to_string(), to.trim().to_string(), body.to_string(), changes);
    store::commit_write(&doc, Some((conversation_id, seq)), &[], None)?;
    Ok(item_and_thread_link(conversation_id, seq, id, doc))
}

/// A mail notice on a Thread (0.46.11). From `k2`, no inject, no wake: the
/// session line is delivered separately.
pub fn post_notice(
    conn: &Connection,
    conversation_id: &str,
    project_id: &str,
    to: &str,
    body: &str,
    notice: doc::ThreadNotice,
) -> Result<(OverlayItem, Vec<OverlayLink>), String> {
    let _guard = WRITE.lock();
    let seq = catalog::next_thread_seq(conn, conversation_id, project_id)?;
    let id = uuid::Uuid::new_v4().to_string();
    let doc = OverlayDoc::mail_notice_card(id.clone(), to.trim().to_string(), body.to_string(), notice);
    store::commit_write(&doc, Some((conversation_id, seq)), &[], None)?;
    Ok(item_and_thread_link(conversation_id, seq, id, doc))
}

/// A retried mail notice landed: the card shows delivered.
pub fn mark_notice_delivered(conversation_id: &str, card_id: &str) -> Result<OverlayItem, String> {
    let _guard = WRITE.lock();
    let item = thread_item(conversation_id, card_id)?;
    let mut doc = item.doc;
    if let Some(n) = doc.notice.as_mut() {
        n.delivered = true;
        n.reason = None;
    }
    store::put_card_doc(conversation_id, item.seq, &doc)?;
    Ok(OverlayItem { doc, ..item })
}

/// Close a pending `handoff` card: `landed` (with the `k2v://` reference),
/// `declined` or `expired`. `by` is the person who decided (None for the
/// expiry sweep). Never takes a value.
pub fn mark_handoff(
    conversation_id: &str,
    card_id: &str,
    status: &str,
    reference: Option<String>,
    by: Option<PostAuthor>,
) -> Result<CardCallback, String> {
    let _guard = WRITE.lock();
    let item = thread_item(conversation_id, card_id)?;
    let mut doc = item.doc;
    if !doc.is_pending_handoff() {
        return Err(CARD_NOT_PENDING.to_string());
    }
    let name = doc.handoff.as_ref().map(|h| h.name.clone()).unwrap_or_default();
    if let Some(h) = doc.handoff.as_mut() {
        h.status = status.to_string();
        h.reference = reference;
        h.answered_by = by;
        h.answered_at = Some(doc::now_secs());
    }
    store::put_card_doc(conversation_id, item.seq, &doc)?;
    Ok(CardCallback {
        conversation_id: conversation_id.to_string(),
        doc_id: doc.id.clone(),
        seq: item.seq,
        doc,
        inject_line: format!("secret {name} {status}"),
    })
}

fn item_and_thread_link(
    conversation_id: &str,
    seq: i64,
    id: String,
    doc: OverlayDoc,
) -> (OverlayItem, Vec<OverlayLink>) {
    let item = OverlayItem {
        collection: "thread".to_string(),
        seq,
        id: id.clone(),
        doc,
        conversation_id: Some(conversation_id.to_string()),
    };
    let links = vec![OverlayLink {
        collection: "thread",
        conversation_id: Some(conversation_id.to_string()),
        seq,
        id,
    }];
    (item, links)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardCallback {
    pub conversation_id: String,
    pub doc_id: String,
    pub seq: i64,
    pub doc: OverlayDoc,
    /// Short line AFTER `[thread:<addr>] ` — never contains secret bytes.
    pub inject_line: String,
}

/// Error text for answering or voiding a card that is no longer pending
/// (answered, set, voided or expired). Routes map it to 409
/// `card_not_pending`; a stored answer is never overwritten.
pub const CARD_NOT_PENDING: &str = "card is not pending";

/// The action on `card_id` in this conversation (any status), or None for a
/// card without one.
pub fn card_action(conversation_id: &str, card_id: &str) -> Result<Option<CardAction>, CardError> {
    Ok(thread_item(conversation_id, card_id)?.doc.choice.and_then(|c| c.action))
}

/// Store what an answered action card's action did (`result`, with the
/// `message` clients show under the chosen option). The card must already
/// be answered and carry an action.
pub fn record_action_result(conversation_id: &str, card_id: &str, result: serde_json::Value) -> Result<CardCallback, CardError> {
    let _guard = WRITE.lock();
    let item = thread_item(conversation_id, card_id)?;
    let mut doc = item.doc;
    let choice = doc.choice.as_mut().ok_or_else(|| CardError::refused("not a choice card"))?;
    if choice.status != "answered" {
        return Err(CardError::refused("the card isn't answered"));
    }
    let action = choice.action.as_mut().ok_or_else(|| CardError::refused("the card has no action"))?;
    action.result = Some(result);
    store::put_card_doc(conversation_id, item.seq, &doc).map_err(CardError::Store)?;
    Ok(CardCallback { conversation_id: conversation_id.to_string(), doc_id: doc.id.clone(), seq: item.seq, doc, inject_line: String::new() })
}

/// Rewrite a **pending** action card's `action.view` (permission cards,
/// prd-agent-settings-cards-v1 rev 3.1 §4.1, vs-live C11): notes, guest
/// counts, `applying`, the switch-off close. Same id, same seq; the daemon
/// then publishes the card frame. Refused (`CARD_NOT_PENDING`) once the card
/// is answered, voided or expired, and for a card without an action.
pub fn update_action_view(conversation_id: &str, card_id: &str, view: serde_json::Value) -> Result<CardCallback, String> {
    let _guard = WRITE.lock();
    let item = thread_item(conversation_id, card_id)?;
    let mut doc = item.doc;
    let choice = doc.choice.as_mut().ok_or("not a choice card")?;
    if choice.status != "pending" {
        return Err(CARD_NOT_PENDING.to_string());
    }
    let action = choice.action.as_mut().ok_or("the card has no action")?;
    action.view = Some(view);
    store::put_card_doc(conversation_id, item.seq, &doc)?;
    Ok(CardCallback { conversation_id: conversation_id.to_string(), doc_id: doc.id.clone(), seq: item.seq, doc, inject_line: String::new() })
}

/// Permission cards (rev 3.1 §4.5, §17.9; lane A1): rewrite a **pending**
/// action card in place — prompt, options and action (id, params, dedupe,
/// view) — keeping its id, seq, expiry and status. A single permission card
/// becomes a batch this way when a second request joins it, so clients
/// upsert the same doc. Refused (`CARD_NOT_PENDING`) once the card closed.
pub fn rewrite_pending_action_card(
    conversation_id: &str,
    card_id: &str,
    prompt: &str,
    options: Vec<String>,
    action: CardAction,
) -> Result<CardCallback, String> {
    let prompt = prompt.trim();
    if prompt.is_empty() || options.is_empty() {
        return Err("a card needs a prompt and at least one option".to_string());
    }
    let _guard = WRITE.lock();
    let item = thread_item(conversation_id, card_id)?;
    let mut doc = item.doc;
    if doc.is_due(doc::now_secs()) {
        return Err(CARD_NOT_PENDING.to_string());
    }
    let choice = doc.choice.as_mut().ok_or("not a choice card")?;
    if choice.status != "pending" {
        return Err(CARD_NOT_PENDING.to_string());
    }
    if choice.action.is_none() {
        return Err("the card has no action".to_string());
    }
    choice.prompt = prompt.to_string();
    choice.options = options.into_iter().map(|label| ChoiceOption { label }).collect();
    choice.action = Some(action);
    doc.body = Some(prompt.to_string());
    store::put_card_doc(conversation_id, item.seq, &doc)?;
    Ok(CardCallback { conversation_id: conversation_id.to_string(), doc_id: doc.id.clone(), seq: item.seq, doc, inject_line: String::new() })
}

/// Permission cards (rev 3.1 §6.2, §17.3; lane A1): answer a **pending**
/// action card with a label the daemon already validated (`Allow`, `Deny`,
/// `Close` on an already-done card, `Allow all`…). Unlike [`answer_card`]
/// the label need not be one of the stored options: the options a person
/// sees are projected per viewer (`Close` exists only in the projection).
/// No inject line: the daemon sends the `[permission:]` turn itself.
pub fn close_action_card(conversation_id: &str, card_id: &str, answer: &str, by: Option<PostAuthor>) -> Result<CardCallback, CardError> {
    let answer = answer.trim();
    if answer.is_empty() {
        return Err(CardError::refused("answer required"));
    }
    let _guard = WRITE.lock();
    let item = thread_item(conversation_id, card_id)?;
    let mut doc = item.doc;
    if doc.imported.is_some() {
        return Err(CardError::refused(IMPORTED_READ_ONLY));
    }
    if doc.is_due(doc::now_secs()) || !doc.is_pending_choice() {
        return Err(CardError::refused(CARD_NOT_PENDING));
    }
    let choice = doc.choice.as_mut().expect("pending choice");
    if choice.action.is_none() {
        return Err(CardError::refused("the card has no action"));
    }
    choice.status = "answered".to_string();
    choice.answer = Some(answer.to_string());
    choice.answered_by = by;
    choice.answered_at = Some(doc::now_secs());
    store::put_card_doc(conversation_id, item.seq, &doc).map_err(CardError::Store)?;
    Ok(CardCallback { conversation_id: conversation_id.to_string(), doc_id: doc.id.clone(), seq: item.seq, doc, inject_line: String::new() })
}

/// Rewrite a **closed** action card's prompt (answered, voided or expired):
/// the email approval card keeps only its header and the decision once it
/// is decided, never the message's text (prd-permission-card-tiers-v1
/// §2.5, the Steward's ruling B). Same id, same seq; the daemon publishes
/// the frame. Refused while the card still waits.
pub fn shrink_closed_action_card(conversation_id: &str, card_id: &str, prompt: &str) -> Result<CardCallback, String> {
    let _guard = WRITE.lock();
    let item = thread_item(conversation_id, card_id)?;
    let mut doc = item.doc;
    if doc.is_pending_choice() && !doc.is_due(doc::now_secs()) {
        return Err("the card still waits".to_string());
    }
    let choice = doc.choice.as_mut().ok_or("not a choice card")?;
    if choice.action.is_none() {
        return Err("the card has no action".to_string());
    }
    choice.prompt = prompt.to_string();
    store::put_card_doc(conversation_id, item.seq, &doc)?;
    Ok(CardCallback { conversation_id: conversation_id.to_string(), doc_id: doc.id.clone(), seq: item.seq, doc, inject_line: String::new() })
}

/// Permission cards (rev 3.1 §6.2, §17.2.4; lane A1): store the outcome on
/// an action card in **any** status — `result` (when given) and the
/// daemon-written `view` — so a closed card (answered, expired, voided)
/// still shows who decided, the state line and "Turn off again". Same id,
/// same seq; the daemon publishes the frame.
pub fn record_action_outcome(
    conversation_id: &str,
    card_id: &str,
    result: Option<serde_json::Value>,
    view: serde_json::Value,
) -> Result<CardCallback, String> {
    let _guard = WRITE.lock();
    let item = thread_item(conversation_id, card_id)?;
    let mut doc = item.doc;
    let choice = doc.choice.as_mut().ok_or("not a choice card")?;
    let action = choice.action.as_mut().ok_or("the card has no action")?;
    if result.is_some() {
        action.result = result;
    }
    action.view = Some(view);
    store::put_card_doc(conversation_id, item.seq, &doc)?;
    Ok(CardCallback { conversation_id: conversation_id.to_string(), doc_id: doc.id.clone(), seq: item.seq, doc, inject_line: String::new() })
}

/// The pending action cards in this conversation for `action_id` with this
/// `dedupe` key (not yet due), newest last.
pub fn pending_action_cards(conversation_id: &str, action_id: &str, dedupe: &str, now: i64) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for (_, card) in waiting_cards(Some(conversation_id), now)? {
        let Some(doc) = store::get_doc(&card)? else { continue };
        let hit = doc.choice.as_ref().and_then(|c| c.action.as_ref()).is_some_and(|a| a.id == action_id && a.dedupe == dedupe);
        if hit {
            out.push(card);
        }
    }
    Ok(out)
}

/// Whether `card_id` in this conversation is a secret card (any status).
pub fn card_is_secret(conversation_id: &str, card_id: &str) -> Result<bool, CardError> {
    Ok(thread_item(conversation_id, card_id)?.doc.secret.is_some())
}

/// Tap an option (or custom) / submit a secret. `by` is who tapped (the
/// caller's credential; None for an agent's own answer), stored on the
/// card as `answeredBy` with `answeredAt`.
pub fn answer_card(
    conversation_id: &str,
    project_id: &str,
    card_id: &str,
    choice_answer: Option<&str>,
    secret_bytes: Option<&[u8]>,
    by: Option<PostAuthor>,
) -> Result<CardCallback, CardError> {
    let _guard = WRITE.lock();
    let item = thread_item(conversation_id, card_id)?;
    let mut doc = item.doc;
    if doc.imported.is_some() {
        return Err(CardError::refused(IMPORTED_READ_ONLY));
    }
    if doc.is_due(doc::now_secs()) {
        // Past its time: the sweep (or [`expire_if_due`]) closes it.
        return Err(CardError::refused(CARD_NOT_PENDING));
    }
    let inject_line = if doc.is_pending_choice() {
        let answer = choice_answer
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| CardError::refused("answer required"))?;
        let choice = doc.choice.as_mut().expect("pending choice");
        let in_options = choice.options.iter().any(|o| o.label == answer);
        if !in_options && !choice.allow_custom {
            return Err(CardError::refused(format!("'{answer}' is not an option on this card")));
        }
        choice.status = "answered".to_string();
        choice.answer = Some(answer.to_string());
        choice.answered_by = by;
        choice.answered_at = Some(doc::now_secs());
        card_echo::choice_answer_line(item.seq, &choice.prompt, answer)
    } else if doc.is_pending_secret() {
        // K2 vault (prd-k2-vault-v1 §10.1): the daemon stores the value in
        // the vault and then calls [`mark_secret`]. Nothing here writes a
        // value anywhere.
        let _ = (project_id, secret_bytes);
        return Err(CardError::refused(concat!("secret cards are answered through the ", product_name!(), " vault")));
    } else {
        return Err(CardError::refused(CARD_NOT_PENDING));
    };
    store::put_card_doc(conversation_id, item.seq, &doc).map_err(CardError::Store)?;
    Ok(CardCallback {
        conversation_id: conversation_id.to_string(),
        doc_id: doc.id.clone(),
        seq: item.seq,
        doc,
        inject_line,
    })
}

/// After the vault stored a secret card's value (or the person declined):
/// mark the card `set` / `voided` with the reference. Never takes a value.
/// `by`: the person who answered (`answeredBy`), None for the daemon.
pub fn mark_secret(
    conversation_id: &str,
    card_id: &str,
    status: &str,
    reference: Option<String>,
    inject_line: String,
    by: Option<PostAuthor>,
) -> Result<CardCallback, CardError> {
    let _guard = WRITE.lock();
    let item = thread_item(conversation_id, card_id)?;
    let mut doc = item.doc;
    if !doc.is_pending_secret() {
        return Err(CardError::refused("card is not pending"));
    }
    if let Some(s) = doc.secret.as_mut() {
        s.status = status.to_string();
        s.reference = reference;
        s.answered_by = by;
        s.answered_at = Some(doc::now_secs());
    }
    store::put_card_doc(conversation_id, item.seq, &doc).map_err(CardError::Store)?;
    Ok(CardCallback {
        conversation_id: conversation_id.to_string(),
        doc_id: doc.id.clone(),
        seq: item.seq,
        doc,
        inject_line,
    })
}

/// The daemon's own close of a pending card (a newer card replaced it, a
/// permission-cards switch turned off, a request withdrawn by the daemon):
/// `voided` with no `closedAs`. `by`: who, when a person did it.
pub fn void_card(
    conversation_id: &str,
    project_id: &str,
    card_id: &str,
    by: Option<PostAuthor>,
) -> Result<CardCallback, String> {
    close_card_as(conversation_id, project_id, card_id, by, None, None).map_err(String::from)
}

/// Close a pending choice or secret card as `voided`, stamped with how
/// (prd-popup-close-and-card-dismiss-v1 B1): `closed_as` is
/// [`doc::CLOSED_DISMISSED`] (a person it was for), [`doc::CLOSED_WITHDRAWN`]
/// (the agent that asked) or None (the daemon's own close). `reason` is one
/// line (callers check its length). The inject line names the card, so the
/// agent knows which question closed and why.
pub fn close_card_as(
    conversation_id: &str,
    _project_id: &str,
    card_id: &str,
    by: Option<PostAuthor>,
    closed_as: Option<&str>,
    reason: Option<&str>,
) -> Result<CardCallback, CardError> {
    let _guard = WRITE.lock();
    let item = thread_item(conversation_id, card_id)?;
    let mut doc = item.doc;
    let at = Some(doc::now_secs());
    if doc.imported.is_some() {
        return Err(CardError::refused(IMPORTED_READ_ONLY));
    }
    if doc.is_due(doc::now_secs()) {
        return Err(CardError::refused(CARD_NOT_PENDING));
    }
    let reason = closed_as.and(reason).map(str::trim).filter(|r| !r.is_empty());
    let why = reason.map(|r| format!(": \"{r}\"")).unwrap_or_default();
    let inject_line = if doc.is_pending_choice() {
        if let Some(c) = doc.choice.as_mut() {
            c.status = "voided".to_string();
            c.answer = None;
            c.answered_by = by;
            c.answered_at = at;
            c.closed_as = closed_as.map(str::to_string);
            c.close_reason = reason.map(str::to_string);
        }
        match closed_as {
            Some(doc::CLOSED_DISMISSED) => format!("dismissed card {card_id} without answering{why}"),
            Some(doc::CLOSED_WITHDRAWN) => format!("withdrew card {card_id}{why}"),
            _ => "card voided".to_string(),
        }
    } else if doc.is_pending_secret() {
        // A pending card never wrote a value, so voiding it deletes
        // nothing: a stored value under the same name belongs to an
        // earlier, answered card and must survive.
        let name = doc.secret.as_ref().expect("pending secret").name.clone();
        if let Some(s) = doc.secret.as_mut() {
            s.status = "voided".to_string();
            s.answered_by = by;
            s.answered_at = at;
            s.closed_as = closed_as.map(str::to_string);
            s.close_reason = reason.map(str::to_string);
        }
        match closed_as {
            Some(doc::CLOSED_DISMISSED) => format!("dismissed the secret card for {name} ({card_id}); nothing was saved{why}"),
            Some(doc::CLOSED_WITHDRAWN) => format!("withdrew the secret card for {name} ({card_id}){why}"),
            _ => format!("secret {name} declined"),
        }
    } else {
        return Err(CardError::refused(CARD_NOT_PENDING));
    };
    store::put_card_doc(conversation_id, item.seq, &doc).map_err(CardError::Store)?;
    Ok(CardCallback {
        conversation_id: conversation_id.to_string(),
        doc_id: doc.id.clone(),
        seq: item.seq,
        doc,
        inject_line,
    })
}

/// Stamp an already-`voided` choice card with how it closed: a permission
/// card whose requests a person dismissed or the agent withdrew closes
/// through the permission refresh, then this records how, who and why.
/// Same id, same seq; the caller publishes the frame.
pub fn stamp_voided_card(
    conversation_id: &str,
    card_id: &str,
    closed_as: &str,
    by: Option<PostAuthor>,
    reason: Option<&str>,
) -> Result<CardCallback, String> {
    let _guard = WRITE.lock();
    let item = thread_item(conversation_id, card_id)?;
    let mut doc = item.doc;
    let choice = doc.choice.as_mut().ok_or("not a choice card")?;
    if choice.status != "voided" {
        return Err("the card isn't closed".to_string());
    }
    choice.closed_as = Some(closed_as.to_string());
    choice.close_reason = reason.map(str::trim).filter(|r| !r.is_empty()).map(str::to_string);
    if by.is_some() {
        choice.answered_by = by;
    }
    store::put_card_doc(conversation_id, item.seq, &doc)?;
    Ok(CardCallback { conversation_id: conversation_id.to_string(), doc_id: doc.id.clone(), seq: item.seq, doc, inject_line: String::new() })
}

/// Close a pending card as `expired` (its time passed, or its vault
/// request expired). Not a person's act: `answeredBy` stays empty.
pub fn expire_card(conversation_id: &str, card_id: &str) -> Result<CardCallback, String> {
    let _guard = WRITE.lock();
    expire_locked(conversation_id, card_id)
}

fn expire_locked(conversation_id: &str, card_id: &str) -> Result<CardCallback, String> {
    let item = thread_item(conversation_id, card_id)?;
    let mut doc = item.doc;
    let at = Some(doc::now_secs());
    let inject_line = if doc.is_pending_choice() {
        let c = doc.choice.as_mut().expect("pending choice");
        c.status = "expired".to_string();
        c.answered_at = at;
        "card expired".to_string()
    } else if doc.is_pending_secret() {
        let s = doc.secret.as_mut().expect("pending secret");
        s.status = "expired".to_string();
        s.answered_at = at;
        format!("secret {} request expired", s.name)
    } else {
        return Err(CARD_NOT_PENDING.to_string());
    };
    store::put_card_doc(conversation_id, item.seq, &doc)?;
    Ok(CardCallback {
        conversation_id: conversation_id.to_string(),
        doc_id: doc.id.clone(),
        seq: item.seq,
        doc,
        inject_line,
    })
}

/// Check-on-touch: a pending card past its `expiresAt` turns `expired`
/// now (the sweep may not have run yet). `Some` when it did.
pub fn expire_if_due(conversation_id: &str, card_id: &str, now: i64) -> Result<Option<CardCallback>, String> {
    let _guard = WRITE.lock();
    let item = thread_item(conversation_id, card_id)?;
    if !item.doc.is_due(now) {
        return Ok(None);
    }
    expire_locked(conversation_id, card_id).map(Some)
}

/// The daemon's sweep: every pending card whose `expiresAt` is `<= now`
/// turns `expired`. Walks the expiry index only. Entries for
/// cards that closed earlier, or whose doc is gone, are dropped.
pub fn expire_due_cards(now: i64) -> Result<Vec<CardCallback>, String> {
    let _guard = WRITE.lock();
    let due = store::due_card_expiries(now)?;
    let mut out = Vec::new();
    let mut done = Vec::with_capacity(due.len());
    for (key, card, conversation) in due {
        match thread_item(&conversation, &card) {
            Ok(item) if item.doc.is_due(now) => {
                out.push(expire_locked(&conversation, &card)?);
            }
            Ok(_) => {}
            Err(e) => crate::log_debug!("[overlay] expiry entry for {card} in {conversation}: {e}"),
        }
        done.push(key);
    }
    store::remove_card_expiries(&done)?;
    Ok(out)
}

fn thread_item(conversation_id: &str, card_id: &str) -> Result<OverlayItem, CardError> {
    store::read_thread(conversation_id, 0).map_err(CardError::Store)?
        .into_iter()
        .find(|i| i.id == card_id)
        .ok_or_else(|| CardError::refused(format!("card not found: {card_id}")))
}

/// thread-message-delete-v1: which message a delete names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageRef {
    Id(String),
    Seq(i64),
}

/// Refusals [`delete_thread_message`] returns (the daemon maps them).
pub const DELETE_NOT_FOUND: &str = "message not found";
/// Only a person's own post ([`OverlayDoc::by_person`], kind `text`) can
/// be deleted: an agent's post (the `agent` author, or none on an older
/// row), a card, a notice or a collected line can't.
pub const DELETE_NOT_A_PERSONS_MESSAGE: &str = "not a person's message";

/// A message after [`delete_thread_message`]: the stored tombstone, and
/// (on the first delete only) the doc as it was, so the daemon can clean
/// what lived outside the store (uploaded files, thumbnails, compose
/// history) and tell the agent when it was sent. `before` is None when the
/// message was already deleted (a delete is idempotent).
#[derive(Debug, Clone)]
pub struct DeletedMessage {
    pub conversation_id: String,
    pub seq: i64,
    pub doc: OverlayDoc,
    pub before: Option<OverlayDoc>,
}

/// Find a Thread message in `conversation_id` by id or seq.
pub fn find_thread_message(conversation_id: &str, which: &MessageRef) -> Result<Option<OverlayItem>, String> {
    let (id, seq) = match which {
        MessageRef::Id(id) => match store::thread_seq_of(conversation_id, id)? {
            Some(seq) => (id.clone(), seq),
            None => return Ok(None),
        },
        MessageRef::Seq(seq) => match store::thread_id_at(conversation_id, *seq)? {
            Some(id) => (id, *seq),
            None => return Ok(None),
        },
    };
    Ok(store::get_doc(&id)?.map(|doc| OverlayItem {
        collection: "thread".to_string(),
        seq,
        id,
        doc,
        conversation_id: Some(conversation_id.to_string()),
    }))
}

/// thread-message-delete-v1 (0.46.11: a user who enters something
/// sensitive into a Thread needs a way to delete the
/// sensitive message): replace a person's post with a tombstone
/// ([`OverlayDoc::tombstone`]) in one write that also notes the change for
/// delta readers. The one `docs/{id}` body is what every collection points
/// at, so a Chatter or ChatterLog pointer to it reads the tombstone too.
/// The seq stays. `may` is the caller's author check, run on the stored doc
/// under the write lock. Deleting a deleted message changes nothing.
pub fn delete_thread_message(
    conversation_id: &str,
    which: &MessageRef,
    by: PostAuthor,
    may: impl FnOnce(&OverlayDoc) -> Result<(), String>,
) -> Result<DeletedMessage, String> {
    let _guard = WRITE.lock();
    let item = find_thread_message(conversation_id, which)?.ok_or_else(|| DELETE_NOT_FOUND.to_string())?;
    if item.doc.imported.is_some() {
        return Err(IMPORTED_READ_ONLY.to_string());
    }
    if !item.doc.by_person() || item.doc.kind != "text" || item.doc.external.is_some() {
        return Err(DELETE_NOT_A_PERSONS_MESSAGE.to_string());
    }
    may(&item.doc)?;
    if item.doc.deleted {
        return Ok(DeletedMessage { conversation_id: conversation_id.to_string(), seq: item.seq, doc: item.doc, before: None });
    }
    let doc = item.doc.tombstone(doc::now_secs(), by);
    store::put_card_doc(conversation_id, item.seq, &doc)?;
    Ok(DeletedMessage { conversation_id: conversation_id.to_string(), seq: item.seq, doc, before: Some(item.doc) })
}

/// thread-delivery-state-v1: what a person's message says about its
/// delivery (`None`: it is in the agent's terminal, nothing to say). The
/// changed item, or `None` when nothing changed: the same state, a deleted
/// message, or one that has already ended ([`doc::DocDelivery::is_final`]).
pub fn set_delivery(conversation_id: &str, doc_id: &str, delivery: Option<doc::DocDelivery>) -> Result<Option<OverlayItem>, String> {
    let _guard = WRITE.lock();
    let item = find_thread_message(conversation_id, &MessageRef::Id(doc_id.to_string()))?.ok_or_else(|| DELETE_NOT_FOUND.to_string())?;
    let mut doc = item.doc;
    let state = |d: &Option<doc::DocDelivery>| d.as_ref().map(|d| d.state.clone());
    if doc.deleted || doc.delivery.as_ref().is_some_and(doc::DocDelivery::is_final) || state(&doc.delivery) == state(&delivery) {
        return Ok(None);
    }
    doc.delivery = delivery;
    store::put_card_doc(conversation_id, item.seq, &doc)?;
    Ok(Some(OverlayItem { doc, ..item }))
}

/// Snapshot JSON must never contain these secret bytes.
pub fn snapshot_contains_secret(items: &[OverlayItem], secret: &str) -> bool {
    let blob = serde_json::to_string(items).unwrap_or_default();
    blob.contains(secret)
}

/// Record a `k2 msg` / `k2 talk` / inject sibling as chatter.
///
/// One `docs/{id}`. Chatter pointers on the recipient mailbox and, when
/// `sender_conversation_id` is a distinct local conversation, the sender
/// mailbox. Always a ChatterLog pointer. Never a Thread pointer.
///
/// `delivery_id` is the `m_…` id of the live message's `msg_deliveries`
/// receipt, when the send wrote one; the doc keeps only the id.
#[allow(clippy::too_many_arguments)]
pub fn record_chatter(
    conn: &Connection,
    recipient_conversation_id: &str,
    recipient_project_id: &str,
    sender_conversation_id: Option<(&str, &str)>,
    from: &str,
    to: &str,
    body: &str,
    via: &str,
    inject: &str,
    delivery_id: Option<&str>,
) -> Result<(OverlayDoc, Vec<OverlayLink>), String> {
    record_chatter_with_summary(
        conn,
        recipient_conversation_id,
        recipient_project_id,
        sender_conversation_id,
        from,
        to,
        body,
        via,
        inject,
        delivery_id,
        None,
        ChatterSenderMeta::default(),
    )
}

/// What a Chatter doc keeps about its sender beside `from`: the value as
/// sent when `from` is the name the daemon shows in its place
/// ([`OverlayDoc::from_raw`]), `system` on a note the daemon wrote itself
/// ([`OverlayDoc::sender_kind`]), and the API key that sent it
/// ([`OverlayDoc::api_key_id`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChatterSenderMeta<'a> {
    pub from_raw: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub api_key_id: Option<&'a str>,
}

/// [`record_chatter`] with the sender's one-line summary (`k2 msg
/// --summary`); without one the doc carries the derived line. `sender`
/// is what the doc keeps about its sender beside `from`.
#[allow(clippy::too_many_arguments)]
pub fn record_chatter_with_summary(
    conn: &Connection,
    recipient_conversation_id: &str,
    recipient_project_id: &str,
    sender_conversation_id: Option<(&str, &str)>,
    from: &str,
    to: &str,
    body: &str,
    via: &str,
    inject: &str,
    delivery_id: Option<&str>,
    sender_summary: Option<&str>,
    sender: ChatterSenderMeta<'_>,
) -> Result<(OverlayDoc, Vec<OverlayLink>), String> {
    let _guard = WRITE.lock();
    let to_seq = catalog::next_chatter_seq(conn, recipient_conversation_id, recipient_project_id)?;
    let mut chatter_keys: Vec<(String, i64)> =
        vec![(recipient_conversation_id.to_string(), to_seq)];
    let mut links = vec![OverlayLink {
        collection: "chatter",
        conversation_id: Some(recipient_conversation_id.to_string()),
        seq: to_seq,
        id: String::new(),
    }];
    if let Some((from_conv, from_project)) = sender_conversation_id {
        if from_conv != recipient_conversation_id {
            let from_seq = catalog::next_chatter_seq(conn, from_conv, from_project)?;
            chatter_keys.push((from_conv.to_string(), from_seq));
            links.push(OverlayLink {
                collection: "chatter",
                conversation_id: Some(from_conv.to_string()),
                seq: from_seq,
                id: String::new(),
            });
        }
    }
    let log_seq = catalog::next_chatterlog_seq(conn)?;
    let id = uuid::Uuid::new_v4().to_string();
    for link in &mut links {
        link.id = id.clone();
    }
    links.push(OverlayLink {
        collection: "chatterlog",
        conversation_id: None,
        seq: log_seq,
        id: id.clone(),
    });
    let mut doc = OverlayDoc::chatter(
        id,
        from.trim().to_string(),
        to.trim().to_string(),
        body.to_string(),
        via,
        inject,
    );
    doc.delivery_id = delivery_id.map(str::trim).filter(|d| !d.is_empty()).map(str::to_string);
    doc.from_raw = sender.from_raw.map(str::to_string);
    doc.sender_kind = sender.kind.map(str::to_string);
    doc.api_key_id = sender.api_key_id.map(str::to_string);
    summary::apply(&mut doc, sender_summary);
    store::commit_write(&doc, None, &chatter_keys, Some(log_seq))?;
    Ok((doc, links))
}

pub fn read_thread(conversation_id: &str, since_seq: i64) -> Result<Vec<OverlayItem>, String> {
    store::read_thread(conversation_id, since_seq)
}

pub fn read_chatter(conversation_id: &str, since_seq: i64) -> Result<Vec<OverlayItem>, String> {
    store::read_chatter(conversation_id, since_seq).map(with_summaries)
}

/// Chatter docs from before the summary field get the derived line.
fn with_summaries(mut items: Vec<OverlayItem>) -> Vec<OverlayItem> {
    for i in &mut items {
        summary::fill_derived(&mut i.doc);
    }
    items
}

/// Newest `limit` items with `seq > since_seq` (if set) and `seq < before_seq`
/// (if set), ascending seq. `limit == 0` is unbounded.
pub fn read_thread_page(
    conversation_id: &str,
    since_seq: Option<i64>,
    before_seq: Option<i64>,
    limit: usize,
) -> Result<OverlayPage, String> {
    store::read_thread_page(conversation_id, since_seq, before_seq, limit)
}

/// thread-delta-v1: items with `seq > after_seq` OLDEST first (at most
/// `limit`, `0` = all; `has_more` when newer ones remain), plus the items
/// at or below `after_seq` that changed in place or left since (see
/// [`ThreadDelta`]).
pub fn read_thread_delta(conversation_id: &str, after_seq: i64, limit: usize) -> Result<ThreadDelta, String> {
    store::read_thread_delta(conversation_id, after_seq, limit)
}

pub fn read_chatter_page(
    conversation_id: &str,
    since_seq: Option<i64>,
    before_seq: Option<i64>,
    limit: usize,
) -> Result<OverlayPage, String> {
    store::read_chatter_page(conversation_id, since_seq, before_seq, limit).map(|mut p| {
        p.items = with_summaries(p.items);
        p
    })
}

pub fn read_chatterlog(since_seq: i64) -> Result<Vec<OverlayItem>, String> {
    store::read_chatterlog(since_seq).map(with_summaries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    fn conn() -> std::sync::Arc<crate::db::DbLock> {
        crate::db::init_for_tests()
    }

    fn seed_project(handle: &str) -> String {
        let dbh = conn();
        let c = dbh.lock();
        let id = uuid::Uuid::new_v4().to_string();
        let path = format!("/tmp/overlay-{handle}-{id}");
        c.execute(
            "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
            params![id, handle, path],
        )
        .expect("seed project");
        id
    }

    #[test]
    fn thread_post_then_read_has_from_and_seq() {
        let project_id = seed_project("ovl-thread");
        let conv = uuid::Uuid::new_v4().to_string();
        let dbh = conn();
        let c = dbh.lock();
        let (item, links) = post_thread(&c, &conv, &project_id, "k2", "ovl-thread", "hi", "thread")
            .expect("post_thread");
        assert_eq!(item.seq, 1, "first thread seq must be 1, got {}", item.seq);
        assert_eq!(
            item.doc.from, "k2",
            "from must be stamped, got {:?}",
            item.doc.from
        );
        assert_eq!(item.doc.kind, "text");
        assert_eq!(item.doc.body.as_deref(), Some("hi"));
        assert_eq!(links.len(), 1, "thread write links Thread only: {links:?}");
        assert_eq!(links[0].collection, "thread");

        let items = read_thread(&conv, 0).expect("read_thread");
        assert_eq!(items.len(), 1, "read must show the post, got {items:?}");
        assert_eq!(items[0].seq, 1);
        assert_eq!(items[0].doc.from, "k2");
        assert_eq!(items[0].doc.body.as_deref(), Some("hi"));
        assert_eq!(
            items[0].conversation_id.as_deref(),
            Some(conv.as_str()),
            "catalog/read keyed by named conversation_id, not v2_session_map"
        );

        let (project, last_thread, last_chatter) =
            catalog::get(&c, &conv).expect("catalog get").expect("row");
        assert_eq!(project, project_id, "catalog project_id");
        assert_eq!(last_thread, 1);
        assert_eq!(last_chatter, 0, "thread write must not bump chatter seq");
    }

    /// workbench-v1 B7: a changes card is a Thread item that keeps its
    /// `changes` through the store, the read and the delta.
    #[test]
    fn changes_card_round_trips_through_the_thread_store() {
        let project_id = seed_project("ovl-changes");
        let conv = uuid::Uuid::new_v4().to_string();
        let dbh = conn();
        let c = dbh.lock();
        let changes = ThreadChanges {
            files: vec![ThreadChangedFile {
                file: "src/a.rs".into(),
                old_file: None,
                status: "modified".into(),
                additions: Some(3),
                deletions: Some(1),
            }],
            total: 1,
            additions: 3,
            deletions: 1,
            commits: 1,
            from: Some("aaaaaaa".into()),
            to: Some("bbbbbbb".into()),
            branch: Some("k2/fix".into()),
            truncated: false,
        };
        let (item, links) = post_changes(&c, &conv, &project_id, "k2", "ovl-changes/fix", "Changed 1 file", changes.clone())
            .expect("post_changes");
        assert_eq!(links.len(), 1, "Thread only: {links:?}");
        assert_eq!(item.doc.kind, "changes");
        assert_eq!(item.doc.from, "k2");
        let items = read_thread(&conv, 0).expect("read_thread");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].doc.kind, "changes");
        assert_eq!(items[0].doc.body.as_deref(), Some("Changed 1 file"));
        assert_eq!(items[0].doc.changes.as_ref(), Some(&changes));
        let delta = read_thread_delta(&conv, 0, 50).expect("delta");
        assert_eq!(delta.items.len(), 1);
        assert_eq!(delta.items[0].doc.changes.as_ref(), Some(&changes));
        let s = serde_json::to_value(&delta.items[0]).expect("json").to_string();
        assert!(s.contains("\"changes\"") && s.contains("src/a.rs"), "{s}");
    }

    #[test]
    fn chatter_one_doc_links_mailboxes_and_log_not_thread() {
        let project_id = seed_project("ovl-chatter");
        let reviewer = uuid::Uuid::new_v4().to_string();
        let sender = uuid::Uuid::new_v4().to_string();
        let dbh = conn();
        let c = dbh.lock();
        crate::workspace_session_handles::allocate_ordinal(&c, &project_id, &reviewer)
            .expect("handle reviewer");
        let (doc, links) = record_chatter(
            &c,
            &reviewer,
            &project_id,
            Some((sender.as_str(), project_id.as_str())),
            "sales",
            "sales/reviewer",
            "ping",
            "msg",
            "accepted",
            None,
        )
        .expect("record_chatter");

        assert_eq!(doc.kind, "chatter");
        assert_eq!(
            doc.via.as_deref(),
            Some("msg"),
            "via must be msg, got {:?}",
            doc.via
        );
        assert!(
            store::debug_doc_exists(&doc.id).expect("doc exists"),
            "exactly one docs/{{id}} body must exist"
        );
        let (thread_n, chatter_n, log_n) =
            store::debug_pointer_count(&doc.id).expect("pointer count");
        assert_eq!(
            thread_n, 0,
            "A2A must not auto-link Thread, got {thread_n} thread pointers"
        );
        assert_eq!(
            chatter_n, 2,
            "Chatter links on reviewer + sender, got {chatter_n} (links={links:?})"
        );
        assert_eq!(
            log_n, 1,
            "ChatterLog must have exactly one pointer, got {log_n}"
        );

        let thread_items = read_thread(&reviewer, 0).expect("read thread");
        assert!(
            thread_items.is_empty(),
            "GET thread must not contain the ping, got {thread_items:?}"
        );
        let chatter_items = read_chatter(&reviewer, 0).expect("read chatter");
        assert_eq!(
            chatter_items.len(),
            1,
            "reviewer mailbox: {chatter_items:?}"
        );
        assert_eq!(chatter_items[0].doc.body.as_deref(), Some("ping"));
        let sender_box = read_chatter(&sender, 0).expect("sender mailbox");
        assert_eq!(sender_box.len(), 1, "sender mailbox: {sender_box:?}");
        assert_eq!(sender_box[0].id, doc.id, "same doc id, not a second body");
        let log = read_chatterlog(0).expect("chatterlog");
        assert!(
            log.iter().any(|i| i.id == doc.id),
            "chatterlog must contain ping id {}; log={log:?}",
            doc.id
        );
    }

    #[test]
    fn talk_stamps_via_talk() {
        let project_id = seed_project("ovl-talk");
        let conv = uuid::Uuid::new_v4().to_string();
        let dbh = conn();
        let c = dbh.lock();
        let (doc, _) = record_chatter(
            &c,
            &conv,
            &project_id,
            None,
            "sales",
            "sales/reviewer",
            "hello via talk",
            "talk",
            "accepted",
            None,
        )
        .expect("talk chatter");
        assert_eq!(
            doc.via.as_deref(),
            Some("talk"),
            "via: talk must be stamped or talk vanishes into msg; got {:?}",
            doc.via
        );
        let items = read_chatter(&conv, 0).expect("read");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].doc.via.as_deref(), Some("talk"));
    }

    #[test]
    fn chatter_keeps_the_delivery_id_and_only_the_id() {
        let project_id = seed_project("ovl-delivery");
        let conv = uuid::Uuid::new_v4().to_string();
        let dbh = conn();
        let c = dbh.lock();
        let (doc, _) = record_chatter(
            &c,
            &conv,
            &project_id,
            None,
            "sales",
            "sales/reviewer",
            "with receipt",
            "msg",
            "accepted",
            Some("m_7Qx2Ab9cDe"),
        )
        .expect("chatter with id");
        assert_eq!(doc.delivery_id.as_deref(), Some("m_7Qx2Ab9cDe"));
        let items = read_chatter(&conv, 0).expect("read");
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].doc.delivery_id.as_deref(), Some("m_7Qx2Ab9cDe"));
        let wire = serde_json::to_value(&items[0].doc).expect("doc json");
        assert_eq!(wire["deliveryId"], "m_7Qx2Ab9cDe", "{wire}");
        assert_eq!(wire["from"], "sales", "the doc keeps its own from, not the receipt's: {wire}");
        assert!(wire.get("actor").is_none() && wire.get("sender").is_none(), "no receipt fields copied: {wire}");

        let (plain, _) = record_chatter(
            &c,
            &conv,
            &project_id,
            None,
            "sales",
            "sales/reviewer",
            "no receipt",
            "msg",
            "accepted",
            None,
        )
        .expect("chatter without id");
        assert_eq!(plain.delivery_id, None);
        let items = read_chatter(&conv, 0).expect("read");
        assert_eq!(items.len(), 2, "{items:?}");
        assert_eq!(items[1].doc.delivery_id, None);
        let wire = serde_json::to_value(&items[1].doc).expect("doc json");
        assert!(wire.get("deliveryId").is_none(), "absent, not null: {wire}");
    }

    #[test]
    fn chatter_doc_from_before_delivery_id_still_reads() {
        let old = serde_json::json!({
            "id": "d1",
            "kind": "chatter",
            "from": "sales",
            "to": "sales/reviewer",
            "created_at": 1,
            "body": "old",
            "via": "msg",
            "inject": "accepted",
        });
        let doc: OverlayDoc = serde_json::from_value(old).expect("old chatter doc parses");
        assert_eq!(doc.delivery_id, None);
        assert_eq!(doc.body.as_deref(), Some("old"));
        let back = serde_json::to_value(&doc).expect("json");
        assert!(back.get("deliveryId").is_none(), "{back}");
    }

    #[test]
    fn catalog_row_uses_named_conversation_id_not_agent_name() {
        let project_id = seed_project("ovl-named");
        let session_id = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
        let dbh = conn();
        let c = dbh.lock();
        crate::db::schema::WorkspaceSession::upsert(
            &c,
            &format!("ws-row-{project_id}"),
            &project_id,
            None,
            Some(session_id),
            "claude",
            "system",
            "running",
        )
        .expect("pin");
        post_thread(
            &c,
            session_id,
            &project_id,
            "k2",
            "ovl-named",
            "pinned",
            "thread",
        )
        .expect("post");
        let row = catalog::get(&c, session_id)
            .expect("get")
            .expect("catalog row for pinned session_id");
        assert_eq!(row.0, project_id);
        assert!(
            catalog::get(&c, "tab-not-a-conversation")
                .expect("get missing")
                .is_none(),
            "must not key overlay on v2_session_map agent_name"
        );
    }

    #[test]
    fn ask_pending_then_tap_go_marks_answered() {
        let project_id = seed_project("ovl-ask");
        let conv = uuid::Uuid::new_v4().to_string();
        let dbh = conn();
        let c = dbh.lock();
        let (item, links) = post_choice(
            &c,
            &conv,
            &project_id,
            "k2",
            "ovl-ask",
            "Ship it?",
            vec!["Go".to_string(), "Stop".to_string()],
            false,
            None,
        )
        .expect("post_choice");
        assert_eq!(item.doc.kind, "choice", "{item:?}");
        let choice = item.doc.choice.as_ref().expect("choice body");
        assert_eq!(choice.status, "pending", "{choice:?}");
        assert_eq!(choice.options[0].label, "Go", "first option is primary");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].collection, "thread");

        let cb = answer_card(&conv, &project_id, &item.id, Some("Go"), None, Some(PostAuthor::guest("g1"))).expect("tap Go");
        assert_eq!(cb.doc.choice.as_ref().expect("choice").status, "answered");
        assert_eq!(
            cb.doc.choice.as_ref().expect("choice").answer.as_deref(),
            Some("Go")
        );
        assert_eq!(cb.inject_line, format!("chose \"Go\" on card #{} (\"Ship it?\")", item.seq), "the answer names its card");
        let answered = cb.doc.choice.as_ref().expect("choice");
        assert_eq!(answered.answered_by, Some(PostAuthor::guest("g1")), "who tapped is on the card");
        assert!(answered.answered_at.is_some_and(|t| t > 0), "when they tapped: {answered:?}");
        let items = read_thread(&conv, 0).expect("read");
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].doc.choice.as_ref().expect("choice").status,
            "answered",
            "tap must mark answered; got {:?}",
            items[0].doc.choice
        );
    }

    #[test]
    fn secret_cards_take_no_value_here_and_mark_set_with_a_reference() {
        let project_id = seed_project("ovl-sec");
        let conv = uuid::Uuid::new_v4().to_string();
        let dbh = conn();
        let c = dbh.lock();
        let (item, _) = post_secret(
            &c,
            &conv,
            &project_id,
            "k2",
            "ovl-sec",
            "API_TOKEN",
            Some("Paste the Grok token"),
            SecretProposal {
                scope: Some("workspace".into()),
                hosts: vec!["https://api.x.ai:443".into()],
                delivery: Some("fetch".into()),
                kind: Some("api_key".into()),
                ..Default::default()
            },
            None,
        )
        .expect("post_secret");
        assert_eq!(item.doc.kind, "secret");
        let sb = item.doc.secret.as_ref().expect("secret");
        assert_eq!(sb.status, "pending");
        assert_eq!(sb.hosts, vec!["https://api.x.ai:443".to_string()]);
        let secret_bytes = b"s3cr3t-NEVER-IN-REDB-xyz";
        let refused = answer_card(&conv, &project_id, &item.id, None, Some(secret_bytes.as_slice()), None);
        assert!(refused.is_err(), "values go to the K2 vault, never through here");
        assert!(!vault::exists(&project_id, "API_TOKEN"), "nothing written to the old folder");
        let cb = mark_secret(&conv, &item.id, "set", Some("k2v://ws/ovl-sec/API_TOKEN".into()), "secret API_TOKEN set".into(), Some(PostAuthor::user("alice")))
            .expect("mark set");
        assert_eq!(cb.doc.secret.as_ref().expect("secret").status, "set");
        assert_eq!(cb.doc.secret.as_ref().expect("secret").reference.as_deref(), Some("k2v://ws/ovl-sec/API_TOKEN"));
        assert_eq!(cb.doc.secret.as_ref().expect("secret").answered_by, Some(PostAuthor::user("alice")));
        assert!(mark_secret(&conv, &item.id, "set", None, "again".into(), None).is_err(), "no second answer");
        let items = read_thread(&conv, 0).expect("read");
        assert!(
            !snapshot_contains_secret(&items, "s3cr3t-NEVER-IN-REDB-xyz"),
            "thread JSON must not contain secret: {items:?}"
        );
        assert!(
            !store::debug_docs_contain("s3cr3t-NEVER-IN-REDB-xyz").expect("scan"),
            "redb docs must not contain secret bytes"
        );
        let home = crate::paths::k2_home().join("thread-secrets");
        assert!(
            !vault::vault_root().starts_with(&home),
            "tests must not write production ~/.k2/thread-secrets; vault_root={:?}",
            vault::vault_root()
        );

        let conv2 = uuid::Uuid::new_v4().to_string();
        let (pending, _) = post_secret(
            &c,
            &conv2,
            &project_id,
            "k2",
            "ovl-sec",
            "OTHER_TOKEN",
            None,
            SecretProposal::default(),
            None,
        )
        .expect("pending");
        let voided = void_card(&conv2, &project_id, &pending.id, Some(PostAuthor::owner())).expect("void");
        assert_eq!(voided.doc.secret.as_ref().expect("s").status, "voided");
        assert!(
            !vault::exists(&project_id, "OTHER_TOKEN"),
            "dismiss/void must leave vault empty"
        );
    }

    /// An answered secret card is final (K2 vault model: the value lives in
    /// the vault, the card only records `set` + the reference): a second
    /// mark is refused, a void after the answer is refused with
    /// [`CARD_NOT_PENDING`], no path here takes a value, and voiding a
    /// later same-name card leaves the first card `set`.
    #[test]
    fn answered_secret_card_is_never_overwritten_or_deleted() {
        let project_id = seed_project("ovl-final");
        let conv = uuid::Uuid::new_v4().to_string();
        let dbh = conn();
        let c = dbh.lock();
        let (first, _) = post_secret(
            &c, &conv, &project_id, "k2", "ovl-final", "FINAL_TOKEN", None, SecretProposal::default(), None,
        )
        .expect("post first");
        assert!(card_is_secret(&conv, &first.id).expect("kind"), "secret card");
        answer_card(&conv, &project_id, &first.id, None, Some(b"human-value".as_slice()), None)
            .expect_err("values never go through answer_card");
        mark_secret(&conv, &first.id, "set", Some("k2v://ws/ovl-final/FINAL_TOKEN".into()), "set".into(), None)
            .expect("first answer");

        let again = mark_secret(&conv, &first.id, "set", Some("k2v://ws/ovl-final/OTHER".into()), "set".into(), None)
            .expect_err("second answer must be refused");
        assert_eq!(again, "card is not pending");
        let void_after = void_card(&conv, &project_id, &first.id, None)
            .expect_err("voiding an answered card must be refused");
        assert_eq!(void_after, CARD_NOT_PENDING);

        let (second, _) = post_secret(
            &c, &conv, &project_id, "k2", "ovl-final", "FINAL_TOKEN", None, SecretProposal::default(), None,
        )
        .expect("post same-name card");
        void_card(&conv, &project_id, &second.id, None).expect("void pending same-name card");
        let (third, _) = post_secret(
            &c, &conv, &project_id, "k2", "ovl-final", "FINAL_TOKEN", None, SecretProposal::default(), None,
        )
        .expect("post third");
        void_card(&conv, &project_id, &third.id, None).expect("void third");
        let first_now = thread_item(&conv, &first.id).expect("first card");
        let sb = first_now.doc.secret.as_ref().expect("secret body");
        assert_eq!(sb.status, "set", "the first answer stays set");
        assert_eq!(sb.reference.as_deref(), Some("k2v://ws/ovl-final/FINAL_TOKEN"));
        assert!(!vault::exists(&project_id, "FINAL_TOKEN"), "nothing written to the old folder");
    }

    /// A card can carry a time frame. The sweep turns a
    /// due pending card `expired` (index only, never a docs scan), leaves
    /// a card with time left or no time frame open, refuses answers after
    /// its time, and follows a conversation move.
    #[test]
    fn choice_cards_expire_on_the_sweep_and_refuse_late_answers() {
        let project_id = seed_project("ovl-exp");
        let conv = uuid::Uuid::new_v4().to_string();
        let dbh = conn();
        let c = dbh.lock();
        let now = now_secs();
        let ask = |prompt: &str, exp: Option<i64>| {
            post_choice(&c, &conv, &project_id, "k2", "ovl-exp", prompt, vec!["Go".into(), "Stop".into()], false, exp)
                .expect("post_choice")
                .0
        };
        let due = ask("due", Some(now - 5));
        let later = ask("later", Some(now + 3_600));
        let open = ask("open", None);
        assert_eq!(due.doc.choice.as_ref().expect("c").expires_at, Some(now - 5), "stored on the card");
        assert_eq!(open.doc.choice.as_ref().expect("c").expires_at, None, "--no-expiry stores none");

        // Past its time, the card refuses an answer and a void even before the sweep.
        assert_eq!(answer_card(&conv, &project_id, &due.id, Some("Go"), None, None).expect_err("late"), CARD_NOT_PENDING);
        assert_eq!(void_card(&conv, &project_id, &due.id, None).expect_err("late void"), CARD_NOT_PENDING);

        let swept = expire_due_cards(now).expect("sweep");
        let ids: Vec<&str> = swept.iter().filter(|cb| cb.conversation_id == conv).map(|cb| cb.doc_id.as_str()).collect();
        assert_eq!(ids, vec![due.id.as_str()], "only the due card: {swept:?}");
        let cb = swept.iter().find(|cb| cb.doc_id == due.id).expect("due cb");
        assert_eq!(cb.doc.choice.as_ref().expect("c").status, "expired");
        assert!(cb.doc.choice.as_ref().expect("c").answered_at.is_some());
        assert_eq!(cb.doc.choice.as_ref().expect("c").answered_by, None, "expiry is nobody's act");
        assert_eq!(cb.inject_line, "card expired");
        assert!(
            expire_due_cards(now).expect("again").iter().all(|cb| cb.doc_id != due.id),
            "a swept card is not swept twice"
        );
        let status = |id: &str| thread_item(&conv, id).expect("card").doc.choice.expect("c").status;
        assert_eq!(status(&due.id), "expired");
        assert_eq!(status(&later.id), "pending", "time left: still open");
        assert_eq!(status(&open.id), "pending", "no time frame: open");

        // An answered card's entry is dropped quietly when its time comes.
        answer_card(&conv, &project_id, &later.id, Some("Go"), None, None).expect("answer in time");
        assert!(expire_due_cards(now + 3_600).expect("later sweep").iter().all(|cb| cb.doc_id != later.id));
        assert_eq!(status(&later.id), "answered");

        // check-on-touch expires a due card without the sweep.
        let touch = ask("touch", Some(now - 1));
        let hit = expire_if_due(&conv, &touch.id, now).expect("touch").expect("expired now");
        assert_eq!(hit.doc.choice.as_ref().expect("c").status, "expired");
        assert!(expire_if_due(&conv, &open.id, now).expect("open").is_none());

        // The index follows a conversation move.
        let moving = ask("moving", Some(now - 2));
        let to = uuid::Uuid::new_v4().to_string();
        move_conversation(&c, &conv, &to).expect("move").expect("moved");
        let moved = expire_due_cards(now).expect("sweep after move");
        let cb = moved.iter().find(|cb| cb.doc_id == moving.id).expect("moved card swept");
        assert_eq!(cb.conversation_id, to, "the frame names the new conversation");
    }

    #[test]
    fn expire_card_closes_a_pending_secret_card_once() {
        let project_id = seed_project("ovl-exps");
        let conv = uuid::Uuid::new_v4().to_string();
        let dbh = conn();
        let c = dbh.lock();
        let (item, _) = post_secret(&c, &conv, &project_id, "k2", "ovl-exps", "OLD_TOKEN", None, SecretProposal::default(), Some(now_secs() + 60))
            .expect("secret");
        assert_eq!(item.doc.secret.as_ref().expect("s").expires_at.map(|t| t > 0), Some(true));
        assert!(expire_if_due(&conv, &item.id, now_secs()).expect("not yet").is_none(), "time left");
        let cb = expire_card(&conv, &item.id).expect("expire");
        assert_eq!(cb.doc.secret.as_ref().expect("s").status, "expired");
        assert_eq!(cb.inject_line, "secret OLD_TOKEN request expired");
        assert_eq!(expire_card(&conv, &item.id).expect_err("once"), CARD_NOT_PENDING);
        assert!(mark_secret(&conv, &item.id, "set", None, "late".into(), None).is_err(), "no answer after expiry");
    }

    #[test]
    fn thread_page_newest_50_then_older_before_seq() {
        let project_id = seed_project("ovl-page-t");
        let conv = uuid::Uuid::new_v4().to_string();
        let dbh = conn();
        let c = dbh.lock();
        for i in 1..=60 {
            post_thread(
                &c,
                &conv,
                &project_id,
                "k2",
                "ovl-page-t",
                &format!("t{i}"),
                "thread",
            )
            .expect("post");
        }
        let page = read_thread_page(&conv, None, None, 50).expect("page");
        assert_eq!(
            page.items.len(),
            50,
            "newest 50, got {:?}",
            page.items.len()
        );
        assert_eq!(page.items[0].seq, 11, "tail starts at seq 11");
        assert_eq!(page.items[49].seq, 60);
        assert!(
            page.items.windows(2).all(|w| w[0].seq < w[1].seq),
            "page must be ascending seq"
        );
        assert!(page.has_more, "60 items, page of 50 must set has_more");

        let older = read_thread_page(&conv, None, Some(11), 50).expect("older");
        assert_eq!(
            older.items.len(),
            10,
            "seq 1..=10, got {}",
            older.items.len()
        );
        assert_eq!(older.items[0].seq, 1);
        assert_eq!(older.items[9].seq, 10);
        assert!(!older.has_more, "no items below seq 1: {older:?}");

        let all = read_thread(&conv, 0).expect("unbounded helper");
        assert_eq!(all.len(), 60, "read_thread(_, 0) stays unbounded");

        let unbounded = read_thread_page(&conv, None, None, 0).expect("limit 0");
        assert_eq!(unbounded.items.len(), 60);
        assert!(!unbounded.has_more);
    }

    #[test]
    fn chatter_page_newest_50_then_older_before_seq() {
        let project_id = seed_project("ovl-page-c");
        let conv = uuid::Uuid::new_v4().to_string();
        let dbh = conn();
        let c = dbh.lock();
        for i in 1..=60 {
            record_chatter(
                &c,
                &conv,
                &project_id,
                None,
                "sales",
                "sales/reviewer",
                &format!("c{i}"),
                "msg",
                "accepted",
                None,
            )
            .expect("chatter");
        }
        let page = read_chatter_page(&conv, None, None, 50).expect("page");
        assert_eq!(page.items.len(), 50);
        assert_eq!(page.items[0].seq, 11);
        assert_eq!(page.items[49].seq, 60);
        assert!(page.has_more);

        let older = read_chatter_page(&conv, None, Some(11), 50).expect("older");
        assert_eq!(older.items.len(), 10);
        assert_eq!(older.items[0].seq, 1);
        assert_eq!(older.items[9].seq, 10);
        assert!(!older.has_more);

        let all = read_chatter(&conv, 0).expect("unbounded helper");
        assert_eq!(all.len(), 60);
    }

    fn bodies(items: &[OverlayItem]) -> Vec<String> {
        items
            .iter()
            .map(|i| i.doc.body.clone().expect("text body"))
            .collect()
    }

    /// S6 (prd-thread-survives-tab-rename-v1 Side finding A): the pane
    /// key's Thread moves to the provider id. A reply that raced in under
    /// the provider id is merged by time, nothing is lost or duplicated,
    /// and seqs are renumbered 1..n with the next post after them.
    /// A permission card moves with its Thread, so its request must too: an
    /// answer on the new key looks the request up by that key.
    #[test]
    fn move_conversation_takes_the_permission_requests_along() {
        let project_id = seed_project("ovl-move-req");
        let from = uuid::Uuid::new_v4().to_string();
        let to = uuid::Uuid::new_v4().to_string();
        let dbh = conn();
        let c = dbh.lock();
        post_thread(&c, &from, &project_id, "rosita", "ovl-move/1", "first", "compose").expect("post");
        let rid = format!("pr_{}", uuid::Uuid::new_v4().simple());
        c.execute(
            "INSERT INTO permission_requests (id, workspace_id, conversation_id, card_id, action, params_hash, text_hash, why, floor, created_at, expires_at) \
             VALUES (?1, ?2, ?3, 'c1', 'chat.refresh', 'h', 't', 'w', 'admin', 1, 2)",
            rusqlite::params![rid, project_id, from],
        )
        .expect("request");

        move_conversation(&c, &from, &to).expect("move").expect("something moved");

        let now: String = c
            .query_row("SELECT conversation_id FROM permission_requests WHERE id = ?1", rusqlite::params![rid], |r| r.get(0))
            .expect("read");
        assert_eq!(now, to);
    }

    #[test]
    fn move_conversation_merges_raced_reply_in_time_order_without_duplicates() {
        let project_id = seed_project("ovl-move");
        let pane = format!("pane-{}", uuid::Uuid::new_v4());
        let provider = uuid::Uuid::new_v4().to_string();
        let dbh = conn();
        let c = dbh.lock();

        let (first, _) = post_thread(&c, &pane, &project_id, "rosita", "ovl-move/1", "first", "compose")
            .expect("first");
        let (second, _) = post_thread(&c, &pane, &project_id, "rosita", "ovl-move/1", "second", "compose")
            .expect("second");
        record_chatter(&c, &pane, &project_id, None, "sales", "ovl-move/1", "ping", "msg", "accepted", None)
            .expect("chatter");
        // The agent's reply raced in under the provider id (same second as
        // the pane rows: a tie keeps the pane rows first).
        post_thread(&c, &provider, &project_id, "ovl-move/1", "ovl-move/1", "reply", "thread")
            .expect("raced reply");
        // An older doc under the provider id sorts by time, not by key.
        let early_id = uuid::Uuid::new_v4().to_string();
        let mut early = OverlayDoc::text(
            early_id.clone(),
            "ovl-move/1".into(),
            "ovl-move/1".into(),
            "early".into(),
            "thread",
        );
        early.created_at = first.doc.created_at - 100;
        let early_seq = catalog::next_thread_seq(&c, &provider, &project_id).expect("seq");
        store::commit_write(&early, Some((provider.as_str(), early_seq)), &[], None).expect("early");
        // The same doc linked under both keys must come out once.
        let dup_seq = catalog::next_thread_seq(&c, &provider, &project_id).expect("seq");
        store::link_thread(&provider, dup_seq, &second.id).expect("dup link");

        let mv = move_conversation(&c, &pane, &provider)
            .expect("move")
            .expect("something moved");
        assert_eq!(mv.from, pane);
        assert_eq!(mv.to, provider);
        assert_eq!(mv.project_id, project_id);
        assert_eq!(mv.thread_moved, 2, "{mv:?}");
        assert_eq!(mv.thread_total, 4, "first, second, reply, early (dup dropped): {mv:?}");
        assert_eq!(mv.chatter_moved, 1, "{mv:?}");
        assert_eq!(mv.chatter_total, 1, "{mv:?}");

        let items = read_thread(&provider, 0).expect("read provider");
        assert_eq!(bodies(&items), ["early", "first", "second", "reply"], "{items:?}");
        let seqs: Vec<i64> = items.iter().map(|i| i.seq).collect();
        assert_eq!(seqs, [1, 2, 3, 4], "renumbered after the move: {items:?}");
        assert_eq!(items[1].id, first.id, "doc ids are kept");
        assert_eq!(items[2].id, second.id);
        let (thread_n, _, _) = store::debug_pointer_count(&second.id).expect("count");
        assert_eq!(thread_n, 1, "one pointer per doc after the merge");
        assert!(read_thread(&pane, 0).expect("read pane").is_empty(), "nothing left on the pane key");
        let chatter = read_chatter(&provider, 0).expect("chatter");
        assert_eq!(chatter.len(), 1, "{chatter:?}");
        assert_eq!(chatter[0].doc.body.as_deref(), Some("ping"));
        assert!(read_chatter(&pane, 0).expect("pane chatter").is_empty());

        assert!(catalog::get(&c, &pane).expect("get").is_none(), "pane catalog row must go");
        let (proj, last_thread, last_chatter) =
            catalog::get(&c, &provider).expect("get").expect("provider row");
        assert_eq!(proj, project_id);
        assert_eq!(last_thread, 4, "last seq = the merged count (above the old 3)");
        assert_eq!(last_chatter, 1);

        let (next, _) = post_thread(&c, &provider, &project_id, "rosita", "ovl-move/1", "next", "compose")
            .expect("next");
        assert_eq!(next.seq, 5, "the next post lands after the moved rows");
        assert_eq!(
            bodies(&read_thread(&provider, 0).expect("read")),
            ["early", "first", "second", "reply", "next"]
        );

        // Idempotent: a second move (the stamp runs again) is a no-op.
        assert!(move_conversation(&c, &pane, &provider).expect("again").is_none());
        assert_eq!(read_thread(&provider, 0).expect("read").len(), 5);
    }

    /// The real adoption door: `stamp_session_id` on a Codex tab keyed on
    /// its pane moves the Thread with the handle, so `ws/1` still shows
    /// the first message. A Claude-style tab (id known at launch) is
    /// untouched.
    #[test]
    fn stamp_session_id_moves_pane_keyed_thread_with_the_handle() {
        let project_id = seed_project("ovl-stamp");
        let dbh = conn();
        let c = dbh.lock();
        let pane = format!("pane{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let agent = format!("tab-{pane}");
        c.execute(
            "INSERT INTO workspace_tab_sessions (project_id, pane_group_id, agent_name, command, last_seen_at) \
             VALUES (?1, ?2, ?3, 'codex', unixepoch())",
            params![project_id, pane, agent],
        )
        .expect("codex tab");
        let handle = crate::workspace_session_handles::ensure_sidecar_handle(
            &c, &project_id, &agent, Some("codex"), None, &pane,
        )
        .expect("handle")
        .expect("a codex tab is a sidecar");
        assert_eq!(
            crate::workspace_session_handles::resolve_handle(&c, &project_id, &handle).expect("resolve"),
            pane,
            "before discovery the Thread key is the pane"
        );
        post_thread(&c, &pane, &project_id, "rosita", "ovl-stamp/1", "hello codex", "compose")
            .expect("first message");
        c.execute(
            "INSERT INTO llm_session_logins (session_key, tool, conversation_id, account_id, home, recorded_at) \
             VALUES (?1, 'codex', '', 'acct-1', '/slot', 1)",
            params![agent],
        )
        .expect("fresh spawn login");

        let codex_id = uuid::Uuid::new_v4().to_string();
        crate::db::schema::WorkspaceTabSession::stamp_session_id(&c, &project_id, &pane, &codex_id)
            .expect("stamp");
        assert_eq!(
            crate::workspace_session_handles::resolve_handle(&c, &project_id, &handle).expect("resolve"),
            codex_id,
            "the handle follows the provider id"
        );
        post_thread(&c, &codex_id, &project_id, "ovl-stamp/1", "ovl-stamp/1", "hi from codex", "thread")
            .expect("reply");
        assert_eq!(
            bodies(&read_thread(&codex_id, 0).expect("read")),
            ["hello codex", "hi from codex"],
            "the address shows the first message and the reply"
        );
        assert!(read_thread(&pane, 0).expect("pane").is_empty());
        let login: Option<String> = c
            .query_row(
                "SELECT account_id FROM llm_session_logins WHERE session_key = ?1 AND tool = 'codex' AND conversation_id = ?2",
                params![agent, codex_id],
                |r| r.get(0),
            )
            .expect("login recorded under the adopted id");
        assert_eq!(login.as_deref(), Some("acct-1"));

        // Re-stamping the same id is a no-op (no duplicates).
        crate::db::schema::WorkspaceTabSession::stamp_session_id(&c, &project_id, &pane, &codex_id)
            .expect("stamp again");
        assert_eq!(read_thread(&codex_id, 0).expect("read").len(), 2);

        // Claude/Grok: keyed on the provider id from launch. Stamping does
        // not touch its Thread (nothing under its pane key).
        let cpane = format!("pane{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let cagent = format!("tab-{cpane}");
        let claude_id = uuid::Uuid::new_v4().to_string();
        c.execute(
            "INSERT INTO workspace_tab_sessions (project_id, pane_group_id, agent_name, session_id, command, last_seen_at) \
             VALUES (?1, ?2, ?3, ?4, 'claude', unixepoch())",
            params![project_id, cpane, cagent, claude_id],
        )
        .expect("claude tab");
        crate::workspace_session_handles::ensure_sidecar_handle(
            &c, &project_id, &cagent, Some("claude"), Some(&claude_id), &cpane,
        )
        .expect("claude handle");
        post_thread(&c, &claude_id, &project_id, "rosita", "ovl-stamp/2", "to claude", "compose")
            .expect("claude post");
        crate::db::schema::WorkspaceTabSession::stamp_session_id(&c, &project_id, &cpane, &claude_id)
            .expect("claude stamp");
        let claude_items = read_thread(&claude_id, 0).expect("claude read");
        assert_eq!(bodies(&claude_items), ["to claude"]);
        assert_eq!(claude_items[0].seq, 1);
        assert!(catalog::get(&c, &cpane).expect("get").is_none());
    }

    #[test]
    fn empty_conv_page_is_empty_no_has_more() {
        let conv = uuid::Uuid::new_v4().to_string();
        let thread = read_thread_page(&conv, None, None, 50).expect("thread empty");
        assert!(thread.items.is_empty(), "{thread:?}");
        assert!(!thread.has_more);
        let chatter = read_chatter_page(&conv, None, None, 50).expect("chatter empty");
        assert!(chatter.items.is_empty(), "{chatter:?}");
        assert!(!chatter.has_more);
    }

    // ── thread-delta-v1 ────────────────────────────────────────────────

    fn seqs(items: &[OverlayItem]) -> Vec<i64> {
        items.iter().map(|i| i.seq).collect()
    }

    fn card_status(item: &OverlayItem) -> String {
        item.doc.choice.as_ref().expect("a choice card").status.clone()
    }

    #[test]
    fn delta_pages_forward_and_carries_card_changes_marked_at_or_after_the_cursor() {
        let project_id = seed_project("ovl-delta");
        let conv = uuid::Uuid::new_v4().to_string();
        let dbh = conn();
        let c = dbh.lock();
        for i in 1..=3 {
            post_thread(&c, &conv, &project_id, "k2", "ovl-delta", &format!("m{i}"), "thread").expect("post");
        }
        let opts = || vec!["Go".to_string(), "Stop".to_string()];
        let (a, _) = post_choice(&c, &conv, &project_id, "k2", "ovl-delta", "A?", opts(), false, None).expect("card a");
        let (b, _) = post_choice(&c, &conv, &project_id, "k2", "ovl-delta", "B?", opts(), false, None).expect("card b");
        assert_eq!((a.seq, b.seq), (4, 5));

        // Forward pages, oldest first; has_more = newer items remain.
        let d = read_thread_delta(&conv, 0, 2).expect("delta");
        assert_eq!((seqs(&d.items), d.has_more), (vec![1, 2], true));
        let d = read_thread_delta(&conv, 2, 2).expect("delta");
        assert_eq!((seqs(&d.items), d.has_more), (vec![3, 4], true));
        let d = read_thread_delta(&conv, 4, 2).expect("delta");
        assert_eq!((seqs(&d.items), d.has_more), (vec![5], false));
        let d = read_thread_delta(&conv, 5, 2).expect("delta");
        assert!(d.items.is_empty() && !d.has_more && d.changed.is_empty() && d.removed.is_empty(), "{d:?}");
        let d = read_thread_delta(&conv, 0, 0).expect("delta all");
        assert_eq!((seqs(&d.items), d.has_more), (vec![1, 2, 3, 4, 5], false), "limit 0 = all");

        // A reader holding 1..=5 sees card A's answer in `changed`.
        answer_card(&conv, &project_id, &a.id, Some("Go"), None, None).expect("answer a");
        let d = read_thread_delta(&conv, 5, 25).expect("delta");
        assert!(d.items.is_empty(), "{d:?}");
        assert_eq!(seqs(&d.changed), vec![4]);
        assert_eq!(d.changed[0].id, a.id);
        assert_eq!(card_status(&d.changed[0]), "answered");
        assert_eq!(d.changed[0].doc.choice.as_ref().expect("choice").answer.as_deref(), Some("Go"));

        // Then B is voided (`k2 thread void`): both changes, seq order.
        void_card(&conv, &project_id, &b.id, None).expect("void b");
        let d = read_thread_delta(&conv, 5, 25).expect("delta");
        assert_eq!(seqs(&d.changed), vec![4, 5]);
        assert_eq!(card_status(&d.changed[1]), "voided");

        // A reader whose cursor is 4 gets B in `items` (current state),
        // never twice; A (seq 4 <= 4) comes back in `changed`.
        let d = read_thread_delta(&conv, 4, 25).expect("delta");
        assert_eq!(seqs(&d.items), vec![5]);
        assert_eq!(card_status(&d.items[0]), "voided");
        assert_eq!(seqs(&d.changed), vec![4]);

        // After a new post the reader holds 1..=6, fetched after both
        // changes: nothing is re-sent.
        post_thread(&c, &conv, &project_id, "k2", "ovl-delta", "m6", "thread").expect("post 6");
        let d = read_thread_delta(&conv, 6, 25).expect("delta");
        assert!(d.items.is_empty() && d.changed.is_empty(), "changes marked below the cursor were seen: {d:?}");
        // A change made while the reader's cursor is the newest seq is
        // marked with that seq: found (never lost at the boundary).
        let (cc, _) = post_choice(&c, &conv, &project_id, "k2", "ovl-delta", "C?", opts(), false, None).expect("card c");
        let d = read_thread_delta(&conv, cc.seq, 25).expect("delta");
        assert!(d.changed.is_empty(), "{d:?}");
        expire_card(&conv, &cc.id).expect("expire c");
        let d = read_thread_delta(&conv, cc.seq, 25).expect("delta");
        assert_eq!(seqs(&d.changed), vec![cc.seq]);
        assert_eq!(card_status(&d.changed[0]), "expired");

        // The newest-N page is unchanged by the change log.
        let page = read_thread_page(&conv, None, None, 2).expect("page");
        assert_eq!((seqs(&page.items), page.has_more), (vec![6, 7], true));
    }

    #[test]
    fn delta_reports_rows_a_split_took_and_a_move_starts_over() {
        let project_id = seed_project("ovl-delta-split");
        let from = uuid::Uuid::new_v4().to_string();
        let to = uuid::Uuid::new_v4().to_string();
        let dbh = conn();
        let c = dbh.lock();
        let mut ids = Vec::new();
        for i in 1..=4 {
            let body = format!("{}-{i}", if i % 2 == 0 { "fork" } else { "keep" });
            let (it, _) = post_thread(&c, &from, &project_id, "k2", "ovl-delta", &body, "thread").expect("post");
            ids.push(it.id);
        }
        // A reader holds 1..=4 of `from`; the fork's rows (2, 4) move out.
        let take = |d: &OverlayDoc| d.body.as_deref().is_some_and(|b| b.starts_with("fork-"));
        split_conversation(&c, &from, &to, &project_id, &take).expect("split").expect("moved");
        let d = read_thread_delta(&from, 4, 25).expect("delta");
        assert!(d.items.is_empty() && d.changed.is_empty(), "{d:?}");
        assert_eq!(d.removed, vec![(2, ids[1].clone()), (4, ids[3].clone())]);
        // A reader that only held 1..=2 learns 2 left; 4 never reaches it.
        let d = read_thread_delta(&from, 2, 25).expect("delta");
        assert_eq!(seqs(&d.items), vec![3]);
        assert_eq!(d.removed, vec![(2, ids[1].clone())]);
        // The fork's new conversation is renumbered and has no history.
        let d = read_thread_delta(&to, 0, 25).expect("delta");
        assert_eq!(seqs(&d.items), vec![1, 2]);
        assert!(d.changed.is_empty() && d.removed.is_empty(), "{d:?}");

        // A move renumbers under a new conversation id: the old key's
        // change rows go (a reader sees the new conversation_id and reloads).
        let moved_to = uuid::Uuid::new_v4().to_string();
        move_conversation(&c, &from, &moved_to).expect("move").expect("moved");
        let d = read_thread_delta(&from, 0, 25).expect("delta");
        assert!(d.items.is_empty() && d.changed.is_empty() && d.removed.is_empty(), "{d:?}");
        let d = read_thread_delta(&moved_to, 0, 25).expect("delta");
        assert_eq!(seqs(&d.items), vec![1, 2]);
        assert!(d.removed.is_empty(), "{d:?}");
    }

    fn client_key(id: &str, at_ms: i64, hash: &str) -> ClientMsgKey {
        ClientMsgKey { key: format!("p:core-test/{id}"), client_msg_id: id.to_string(), body_hash: hash.to_string(), at_ms }
    }

    fn post_keyed(c: &Connection, conv: &str, project_id: &str, body: &str, k: &ClientMsgKey) -> ThreadPost {
        post_thread_keyed(c, conv, project_id, "owner", "ovl-idem", body, "compose", None, None, Vec::new(), None, Some(k), PostExtras::default())
            .expect("keyed post")
    }

    /// post-idempotency-v1: the first keyed post is stored with its id
    /// echoed; a repeat writes nothing (no seq taken) and names the first
    /// doc, also after the conversation moved.
    #[test]
    fn keyed_post_stores_once_and_follows_a_move() {
        let project_id = seed_project("ovl-idem");
        let conv = uuid::Uuid::new_v4().to_string();
        let dbh = conn();
        let c = dbh.lock();
        let id = format!("cm-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let k = client_key(&id, chrono::Utc::now().timestamp_millis(), "h1");
        let first = match post_keyed(&c, &conv, &project_id, "hello", &k) {
            ThreadPost::Posted(item, _) => item,
            ThreadPost::Duplicate(h) => panic!("first post must store, got duplicate {h:?}"),
        };
        assert_eq!(first.doc.client_msg_id.as_deref(), Some(id.as_str()), "the id is echoed on the doc");
        let json = serde_json::to_value(&first.doc).expect("doc json");
        assert_eq!(json["clientMsgId"], serde_json::json!(id), "wire name is clientMsgId: {json}");

        let hit = match post_keyed(&c, &conv, &project_id, "hello again", &k) {
            ThreadPost::Duplicate(h) => h,
            ThreadPost::Posted(item, _) => panic!("repeat must not store, stored {item:?}"),
        };
        assert_eq!(hit.doc_id, first.id);
        assert_eq!(hit.conversation_id, conv);
        assert_eq!(hit.body_hash, "h1", "the FIRST body's hash is kept");
        assert_eq!(read_thread(&conv, 0).expect("read").len(), 1, "one item only");
        let (_, last_thread, _) = catalog::get(&c, &conv).expect("catalog").expect("row");
        assert_eq!(last_thread, 1, "a duplicate takes no seq");

        // Another sender's namespace with the same id is a new post.
        let other = ClientMsgKey { key: format!("p:core-other/{id}"), ..k.clone() };
        assert!(
            matches!(post_keyed(&c, &conv, &project_id, "x", &other), ThreadPost::Posted(..)),
            "another sender's same id posts"
        );

        // After a move the key still finds the doc, on the new key.
        let to = uuid::Uuid::new_v4().to_string();
        move_conversation(&c, &conv, &to).expect("move").expect("moved");
        let hit = client_msg_lookup(&k.key).expect("lookup").expect("still kept");
        assert_eq!(hit.doc_id, first.id);
        assert!(store::thread_seq_of(&to, &hit.doc_id).expect("seq of").is_some(), "the doc is on the moved conversation");
        assert!(store::thread_seq_of(&conv, &hit.doc_id).expect("seq of").is_none(), "and no longer on the old key");
    }

    /// Several threads posting the same key at once: exactly one item.
    #[test]
    fn keyed_post_first_write_wins_under_concurrency() {
        let project_id = seed_project("ovl-idem-race");
        let conv = uuid::Uuid::new_v4().to_string();
        let id = format!("race-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let k = client_key(&id, chrono::Utc::now().timestamp_millis(), "h");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
        let handles: Vec<_> = (0..4)
            .map(|i| {
                let (conv, project_id, k, barrier) = (conv.clone(), project_id.clone(), k.clone(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    let dbh = conn();
                    let c = dbh.lock();
                    matches!(post_keyed(&c, &conv, &project_id, &format!("racer {i}"), &k), ThreadPost::Posted(..))
                })
            })
            .collect();
        let stored = handles.into_iter().map(|h| h.join().expect("racer")).filter(|p| *p).count();
        assert_eq!(stored, 1, "exactly one racer stores");
        assert_eq!(read_thread(&conv, 0).expect("read").len(), 1, "one item only");
    }

    /// The store refuses a second write of a kept key even without the
    /// caller's check (the in-transaction backstop), writing nothing.
    #[test]
    fn commit_write_keyed_refuses_a_kept_key() {
        let id = format!("bk-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let k = client_key(&id, chrono::Utc::now().timestamp_millis(), "h");
        let conv = uuid::Uuid::new_v4().to_string();
        let doc = |n: &str| OverlayDoc::text(uuid::Uuid::new_v4().to_string(), "k2".into(), "x".into(), n.into(), "thread");
        let w = || store::ClientIdWrite { key: &k.key, at_ms: k.at_ms, body_hash: "h" };
        store::commit_write_keyed(&doc("one"), Some((conv.as_str(), 1)), &[], None, Some(w())).expect("first write");
        let second = doc("two");
        let err = store::commit_write_keyed(&second, Some((conv.as_str(), 2)), &[], None, Some(w())).expect_err("second write refused");
        assert_eq!(err, store::CLIENT_ID_TAKEN);
        assert!(store::get_doc(&second.id).expect("get").is_none(), "the refused doc was not written");
        assert_eq!(read_thread(&conv, 0).expect("read").len(), 1);
    }

    /// The sweep drops keys older than its cutoff (and only those); a
    /// swept key posts again. These keys are written at an injected time
    /// in 1970, so the sweep never touches another test's keys.
    #[test]
    fn client_key_sweep_frees_old_keys_only() {
        let project_id = seed_project("ovl-idem-sweep");
        let conv = uuid::Uuid::new_v4().to_string();
        let dbh = conn();
        let c = dbh.lock();
        let hour = 3_600_000i64;
        let base = 1_000_000 + (uuid::Uuid::new_v4().as_u128() % 1_000_000) as i64;
        let old = client_key(&format!("old-{}", &uuid::Uuid::new_v4().to_string()[..8]), base, "h");
        let young = client_key(&format!("young-{}", &uuid::Uuid::new_v4().to_string()[..8]), base + 2 * hour, "h");
        assert!(matches!(post_keyed(&c, &conv, &project_id, "a", &old), ThreadPost::Posted(..)));
        assert!(matches!(post_keyed(&c, &conv, &project_id, "b", &young), ThreadPost::Posted(..)));
        // The daemon sweeps with `before = now - 24 h`.
        sweep_client_msg_ids(base + 23 * hour - 24 * hour).expect("sweep at 23 h");
        assert!(client_msg_lookup(&old.key).expect("lookup").is_some(), "kept at 23 h");
        let n = sweep_client_msg_ids(base + 25 * hour - 24 * hour).expect("sweep at 25 h");
        assert!(n >= 1, "the old key is swept, got {n}");
        assert!(client_msg_lookup(&old.key).expect("lookup").is_none(), "swept after 25 h");
        assert!(client_msg_lookup(&young.key).expect("lookup").is_some(), "the younger key stays");
        assert!(matches!(post_keyed(&c, &conv, &project_id, "a", &old), ThreadPost::Posted(..)), "a swept key posts again");
        assert_eq!(read_thread(&conv, 0).expect("read").len(), 3);
    }
}

/// thread-message-delete-v1 (0.46.11): a person deletes a sensitive post.
#[cfg(test)]
mod delete_tests {
    use super::*;

    fn conn() -> std::sync::Arc<crate::db::DbLock> {
        crate::db::init_for_tests()
    }

    fn seed(handle: &str) -> (String, String) {
        let dbh = conn();
        let c = dbh.lock();
        let id = uuid::Uuid::new_v4().to_string();
        c.execute(
            "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
            rusqlite::params![id, handle, format!("/tmp/overlay-del-{handle}-{id}")],
        )
        .expect("seed project");
        (id, uuid::Uuid::new_v4().to_string())
    }

    fn person_post(project_id: &str, conv: &str, body: &str, author: PostAuthor) -> OverlayItem {
        let dbh = conn();
        let c = dbh.lock();
        let att = ThreadAttachment {
            kind: attachments::KIND_FILE.into(),
            path: ".k2/downloads/ledger-keys.txt".into(),
            name: "ledger-keys.txt".into(),
            size: 12,
            mime: "text/plain".into(),
            modified_at: 1,
            sha256: None,
            line: None,
            line_end: None,
            workspace: None,
        };
        let (item, _) = post_thread_with_attachments(&c, conv, project_id, "ada", "ledger", body, "compose", None, Some(author), vec![att], None)
            .expect("post");
        item
    }

    /// The author deletes: the body and attachments are gone from the store
    /// (no doc holds the text), the seq and id stay, the delta read reports
    /// the change, and a second delete is a no-op.
    #[test]
    fn a_persons_delete_leaves_a_tombstone_and_no_text_in_the_store() {
        let (project_id, conv) = seed("ovl-del");
        let secret = format!("hunter2-{}", uuid::Uuid::new_v4());
        let item = person_post(&project_id, &conv, &format!("my password is {secret}"), PostAuthor::user("ada"));
        assert!(store::debug_docs_contain(&secret).expect("scan"), "the post is stored before the delete");
        let later = {
            let dbh = conn();
            let c = dbh.lock();
            post_thread(&c, &conv, &project_id, "ledger", "ada", "noted", "thread").expect("agent reply").0
        };

        let d = delete_thread_message(&conv, &MessageRef::Seq(item.seq), PostAuthor::user("ada"), |_| Ok(())).expect("delete");
        assert!(d.before.is_some(), "the first delete returns the doc as it was");
        assert_eq!((d.seq, d.doc.id.as_str()), (item.seq, item.id.as_str()));
        assert!(!store::debug_docs_contain(&secret).expect("scan"), "no doc holds the deleted text");
        let att_marker = format!("\"id\":\"{}\"", item.id);
        let stored = serde_json::to_string(&get_doc(&item.id).expect("get").expect("doc")).expect("json");
        assert!(stored.contains(&att_marker) && !stored.contains("ledger-keys.txt"), "the tombstone holds no attachment: {stored}");

        let items = read_thread(&conv, 0).expect("read");
        assert_eq!(items.iter().map(|i| i.seq).collect::<Vec<_>>(), vec![item.seq, later.seq], "the order stays");
        let t = &items[0].doc;
        assert!(t.deleted, "{t:?}");
        assert_eq!(t.body, None);
        assert!(t.attachments.is_empty());
        assert_eq!(t.deleted_by, Some(PostAuthor::user("ada")));
        assert!(t.deleted_at.is_some());
        assert_eq!(t.author, Some(PostAuthor::user("ada")), "whose message it was stays");
        let wire = serde_json::to_value(t).expect("json");
        assert_eq!(wire["deleted"], true, "{wire}");
        assert!(wire["deletedAt"].is_i64() && wire["deletedBy"]["login"] == "ada", "{wire}");
        assert!(wire.get("body").is_none() && wire.get("attachments").is_none(), "{wire}");

        let delta = read_thread_delta(&conv, later.seq, 50).expect("delta");
        assert!(delta.changed.iter().any(|i| i.id == item.id && i.doc.deleted), "a reader after it gets the tombstone: {:?}", delta.changed);

        let again = delete_thread_message(&conv, &MessageRef::Id(item.id.clone()), PostAuthor::user("ada"), |_| Ok(())).expect("again");
        assert!(again.before.is_none() && again.doc.deleted, "deleting twice is fine and changes nothing");
    }

    /// Only a person's own text post: an agent's post is refused, the
    /// caller's author check runs on the stored doc and its refusal changes
    /// nothing, and a seq or id that isn't there is not found.
    #[test]
    fn agent_posts_refusals_and_unknown_messages_change_nothing() {
        let (project_id, conv) = seed("ovl-del2");
        let item = person_post(&project_id, &conv, "keep this", PostAuthor::owner());
        let agent = {
            let dbh = conn();
            let c = dbh.lock();
            post_thread(&c, &conv, &project_id, "ledger", "ada", "agent words", "thread").expect("agent").0
        };
        let e = delete_thread_message(&conv, &MessageRef::Id(agent.id.clone()), PostAuthor::owner(), |_| Ok(())).expect_err("agent post");
        assert_eq!(e, DELETE_NOT_A_PERSONS_MESSAGE);
        let e = delete_thread_message(&conv, &MessageRef::Seq(item.seq), PostAuthor::user("eve"), |d| {
            assert_eq!(d.body.as_deref(), Some("keep this"), "the check sees the stored doc");
            Err("only the person who sent it can delete it".to_string())
        })
        .expect_err("not the author");
        assert_eq!(e, "only the person who sent it can delete it");
        assert_eq!(get_doc(&item.id).expect("get").expect("doc").body.as_deref(), Some("keep this"), "a refusal changes nothing");
        assert_eq!(delete_thread_message(&conv, &MessageRef::Seq(99), PostAuthor::owner(), |_| Ok(())).expect_err("seq"), DELETE_NOT_FOUND);
        assert_eq!(delete_thread_message(&conv, &MessageRef::Id("nope".into()), PostAuthor::owner(), |_| Ok(())).expect_err("id"), DELETE_NOT_FOUND);
        let other = uuid::Uuid::new_v4().to_string();
        assert_eq!(
            delete_thread_message(&other, &MessageRef::Id(item.id.clone()), PostAuthor::owner(), |_| Ok(())).expect_err("other conversation"),
            DELETE_NOT_FOUND,
            "an id from another Thread is not found here"
        );
    }
}

#[cfg(test)]
#[path = "system_notice_tests.rs"]
mod system_notice_tests;

#[cfg(test)]
mod link_preview_store_tests {
    //! link-preview-v1 (§5.2): the picture is written in the post's own
    //! transaction only when its bytes are the ones the ref names, and it
    //! goes with the message (delete), with the Thread (purge) and in the
    //! orphan sweep.
    use super::*;

    fn seed() -> (String, String) {
        let dbh = crate::db::init_for_tests();
        let c = dbh.lock();
        let id = uuid::Uuid::new_v4().to_string();
        c.execute(
            "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
            rusqlite::params![id, format!("lp-{}", &id[..8]), format!("/tmp/overlay-lp-{id}")],
        )
        .expect("seed project");
        (id, uuid::Uuid::new_v4().to_string())
    }

    fn post(project_id: &str, conv: &str, jpeg: Option<Vec<u8>>, reference: &str) -> OverlayItem {
        let mut preview = link_preview::LinkPreview::build("https://example.com/p", None, Some("P"), None, None).expect("preview");
        preview.image = Some(link_preview::LinkPreviewImage { reference: reference.into(), width: 4, height: 4, mime: "image/jpeg".into() });
        let dbh = crate::db::init_for_tests();
        let c = dbh.lock();
        let extras = PostExtras { link_preview: Some(preview), link_preview_image: jpeg, ..Default::default() };
        match post_thread_keyed(&c, conv, project_id, "ada", "ledger", "https://example.com/p", "compose", None, Some(PostAuthor::user("ada")), Vec::new(), None, None, extras)
            .expect("post")
        {
            ThreadPost::Posted(item, _) => item,
            ThreadPost::Duplicate(_) => panic!("no key, no duplicate"),
        }
    }

    #[test]
    fn the_picture_is_stored_only_when_the_ref_names_its_bytes() {
        let (pid, conv) = seed();
        let jpeg = b"\xFF\xD8\xFFone".to_vec();
        let good = post(&pid, &conv, Some(jpeg.clone()), &link_preview::ref_for(&jpeg));
        assert_eq!(link_preview_image(&good.id).expect("read"), Some(jpeg.clone()));
        assert!(good.doc.link_preview.as_ref().expect("lp").image.is_some());
        let wrong = post(&pid, &conv, Some(b"other bytes".to_vec()), &link_preview::ref_for(&jpeg));
        assert_eq!(link_preview_image(&wrong.id).expect("read"), None);
        let lp = get_doc(&wrong.id).expect("get").expect("doc").link_preview.expect("text rides");
        assert!(lp.image.is_none(), "a ref with no matching bytes is dropped");
        let none = post(&pid, &conv, None, &link_preview::ref_for(&jpeg));
        assert_eq!(link_preview_image(&none.id).expect("read"), None);
    }

    #[test]
    fn delete_purge_and_sweep_remove_the_picture() {
        let (pid, conv) = seed();
        let jpeg = b"\xFF\xD8\xFFtwo".to_vec();
        let r = link_preview::ref_for(&jpeg);
        let a = post(&pid, &conv, Some(jpeg.clone()), &r);
        let d = delete_thread_message(&conv, &MessageRef::Id(a.id.clone()), PostAuthor::user("ada"), |_| Ok(())).expect("delete");
        assert!(d.doc.link_preview.is_none(), "the tombstone drops the preview");
        assert_eq!(link_preview_image(&a.id).expect("read"), None, "gone in the delete's write");

        let b = post(&pid, &conv, Some(jpeg.clone()), &r);
        let c = post(&pid, &conv, Some(jpeg.clone()), &r);
        // An orphan: the doc rewritten without its preview behind the
        // store's back. The sweep takes it; a live one stays.
        let mut bare = get_doc(&b.id).expect("get").expect("doc");
        bare.link_preview = None;
        store::put_doc(&bare).expect("put");
        assert!(sweep_link_preview_images().expect("sweep") >= 1);
        assert_eq!(link_preview_image(&b.id).expect("read"), None);
        assert_eq!(link_preview_image(&c.id).expect("read"), Some(jpeg.clone()));

        store::purge_thread(&conv).expect("purge");
        assert_eq!(link_preview_image(&c.id).expect("read"), None, "the Thread's purge takes its pictures");
    }

    #[test]
    fn a_doc_without_a_preview_serializes_as_before_and_old_docs_parse() {
        let d = OverlayDoc::text("i".into(), "a".into(), "b".into(), "hi".into(), "compose");
        assert!(!serde_json::to_string(&d).expect("json").contains("linkPreview"));
        let old = r#"{"id":"i","kind":"text","from":"a","to":"b","created_at":1,"body":"hi","via":"compose"}"#;
        assert_eq!(serde_json::from_str::<OverlayDoc>(old).expect("old").link_preview, None);
        let with = r#"{"id":"i","kind":"text","from":"a","to":"b","created_at":1,"body":"https://x.test/","via":"compose","linkPreview":{"url":"https://x.test/","title":"T"}}"#;
        assert_eq!(serde_json::from_str::<OverlayDoc>(with).expect("new").link_preview.expect("lp").title.as_deref(), Some("T"));
    }
}
