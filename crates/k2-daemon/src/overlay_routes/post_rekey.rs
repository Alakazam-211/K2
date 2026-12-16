//! A Thread post made while K2 pairs its chat (0.47.6, review NEON P2-1).
//!
//! `handle_post` resolves its address, prepares the post (files, a link
//! preview) with no lock held, and writes under the shared DB lock. A fresh
//! chat whose AI tool mints its own id (agy, Codex, Hermes) is keyed on its
//! pane until K2 finds that id; finding it moves the Thread from the pane key
//! to the id under that same lock (`stamp_session_id` → `follow_conversation`),
//! and the open view follows. A pairing between the resolve and the write
//! filed the post under the pane key the view had just left: the person's
//! first message missing from the Thread they have open. [`current`], under
//! the write lock, asks again where the conversation lives now.

use super::ResolvedOverlay;

/// `resolved` as it is now. An address resolves to a pane key only while the
/// pane's tab row has no conversation id (the key prefers the id), so an id
/// on that row now means the chat was paired after the resolve, and its
/// Thread moved to that id. Call with the shared DB lock held: the move
/// happens under it, so nothing moves between this read and the write.
pub(super) fn current(conn: &rusqlite::Connection, resolved: ResolvedOverlay) -> ResolvedOverlay {
    if resolved.canonical_alias {
        return resolved;
    }
    let pane = k2_core::workspace_session_handles::normalize_pane_key(&resolved.conversation_id);
    let paired = conn
        .query_row(
            "SELECT session_id FROM workspace_tab_sessions WHERE project_id = ?1 AND pane_group_id = ?2",
            rusqlite::params![resolved.project_id, pane],
            |r| r.get::<_, Option<String>>(0),
        )
        .ok()
        .flatten()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && *s != resolved.conversation_id);
    match paired {
        Some(id) => {
            k2_core::log_debug!("[overlay] post to {} follows its chat's pairing: {} -> {id}", resolved.addr, resolved.conversation_id);
            ResolvedOverlay { conversation_id: id, ..resolved }
        }
        None => resolved,
    }
}

#[cfg(test)]
thread_local! {
    static BEFORE_WRITE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

/// Tests: run `f` once on this thread, between the next post's resolve and
/// its write.
#[cfg(test)]
pub(super) fn before_next_write(f: impl FnOnce() + 'static) {
    BEFORE_WRITE.with(|h| *h.borrow_mut() = Some(Box::new(f)));
}

/// The tests' hook between a post's resolve and its write; nothing else.
pub(super) fn before_write() {
    #[cfg(test)]
    if let Some(f) = BEFORE_WRITE.with(|h| h.borrow_mut().take()) {
        f();
    }
}
