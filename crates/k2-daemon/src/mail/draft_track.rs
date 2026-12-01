//! A linked draft K2 can find again (feedback 02acfcbc, 0.46.20): the
//! Message-ID K2 stamps on each draft it saves, and the APPEND that looks
//! for it when the server's answer is lost. Moved out of `mail::external`
//! as is (that file's size limit); `mail::external` re-exports these.

use crate::mail::external::{record_check, resolved_drafts_folder, ExtError, ImapOps};
use k2_core::db::schema::MailExternalInbox;

/// The Message-ID K2 stamps on a linked draft it saves: one per K2 draft
/// record (`d_<hex>` → `<k2d.<hex>@<the inbox's domain>>`), so the draft
/// can be found in the mailbox again when the APPEND's answer is lost, and
/// a second APPEND of the same record carries the same id (feedback
/// 02acfcbc). Nothing secret: the draft id is random.
pub fn draft_message_id(draft_id: &str, address: &str) -> String {
    let hex = draft_id.strip_prefix("d_").unwrap_or(draft_id);
    let domain = address.rsplit_once('@').map(|(_, d)| d).filter(|d| !d.is_empty()).unwrap_or("localhost");
    format!("<k2d.{hex}@{domain}>")
}

/// `rfc822` with a `Message-ID:` header first. Refuses an id that could
/// break the header (a line break, a space, no angle brackets).
pub fn with_message_id(rfc822: &[u8], message_id: &str) -> Result<Vec<u8>, String> {
    let ok = message_id.starts_with('<')
        && message_id.ends_with('>')
        && message_id.bytes().all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\');
    if !ok {
        return Err("a draft's Message-ID must be <local@domain>".to_string());
    }
    let mut out = format!("Message-ID: {message_id}\r\n").into_bytes();
    out.extend_from_slice(rfc822);
    Ok(out)
}

/// What a tracked APPEND (one stamped with K2's Message-ID) came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackedAppend {
    /// Saved; where, when the server said or a search found it.
    Saved { uid_token: Option<String> },
    /// The APPEND failed and a search right after found no copy: nothing
    /// landed.
    NotSaved(String),
    /// The APPEND's answer didn't come back (or failed) and the mailbox
    /// couldn't be searched: the draft may or may not be there.
    Unconfirmed(String),
}

/// APPEND a draft stamped with `message_id`; when the server doesn't say
/// where it went, or the APPEND fails (a lost answer, a dropped
/// connection: the copy may have landed anyway, feedback 02acfcbc), look
/// for that Message-ID in the folder before answering.
pub fn append_tracked(
    ops: &dyn ImapOps,
    inbox: &MailExternalInbox,
    password: &str,
    folder: &str,
    rfc822: &[u8],
    message_id: &str,
) -> TrackedAppend {
    match ops.append_draft_uid(inbox, password, folder, rfc822) {
        Ok(Some(uid)) => {
            record_check(&inbox.id, Ok(()));
            TrackedAppend::Saved { uid_token: Some(uid) }
        }
        Ok(None) => {
            record_check(&inbox.id, Ok(()));
            let uid_token = ops
                .find_by_message_id(inbox, password, folder, message_id)
                .ok()
                .and_then(|found| found.into_iter().next());
            TrackedAppend::Saved { uid_token }
        }
        Err(e) => {
            record_check(&inbox.id, Err(&e));
            match ops.find_by_message_id(inbox, password, folder, message_id) {
                Ok(found) if !found.is_empty() => TrackedAppend::Saved { uid_token: found.into_iter().next() },
                Ok(_) => TrackedAppend::NotSaved(format!("draft APPEND failed: {e}")),
                Err(e2) => TrackedAppend::Unconfirmed(format!("draft APPEND failed: {e}; the check for it failed too: {e2}")),
            }
        }
    }
}

/// Every copy of a draft K2 stamped with `message_id` in the inbox's
/// Drafts folder (uid tokens).
pub fn locate_draft(
    ops: &dyn ImapOps,
    inbox: &MailExternalInbox,
    password: &str,
    message_id: &str,
) -> Result<Vec<String>, String> {
    let words = |e: ExtError| match e {
        ExtError::Usage(h) | ExtError::NotFound(h) | ExtError::Exists(h) | ExtError::Engine(h) => h,
    };
    let folder = resolved_drafts_folder(ops, inbox, password).map_err(words)?;
    ops.find_by_message_id(inbox, password, &folder, message_id)
}
