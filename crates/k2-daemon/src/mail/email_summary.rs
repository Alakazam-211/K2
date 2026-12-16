//! The summary of one message every backend lists ([`EmailSummary`]),
//! and the hosted (JMAP) half of the every-folder search (0.47.6): the
//! summaries with the mailboxes each message is in, and the naming of
//! those mailboxes. Out of `jmap.rs`, which may only get smaller
//! (`scripts/garden/ratchet.sh`).

use super::jmap::{
    parse_email_summaries, MailAddr, MailboxInfo, StalwartClient, SUMMARY_PROPERTIES,
};

/// Envelope-level view of one message (the summaries list + the wait
/// loop's match candidates).
#[derive(Debug, Clone)]
pub struct EmailSummary {
    pub id: String,
    pub thread_id: Option<String>,
    pub from: Vec<MailAddr>,
    pub to: Vec<MailAddr>,
    pub subject: String,
    /// RFC 8621 `receivedAt` (UTCDate, always `Z`).
    pub received_at: String,
    pub unread: bool,
    pub has_attachment: bool,
    /// The folder it was found in, set only by the every-folder search
    /// (`MailFolder::All`): a path (`Inbox/Quotes`), a mailbox name, or
    /// [`FOLDER_NOT_FOUND`] when the server named a folder K5 can't find.
    /// `None` in a one-folder read (the folder is the one asked for).
    pub folder: Option<String>,
}

/// An every-folder search result whose folder K5 couldn't name (the
/// server named a folder that isn't in the folder list it reads): said,
/// never left out, so it can't pass for a one-folder read.
pub const FOLDER_NOT_FOUND: &str = "(folder not found)";

impl StalwartClient {
    /// The summaries for `ids`, each with the ids of the mailboxes it is
    /// in (`mailboxIds`, sorted), for the every-folder search.
    pub fn email_get_summaries_in_mailboxes(
        &self,
        account_id: &str,
        ids: &[String],
    ) -> Result<Vec<(EmailSummary, Vec<String>)>, String> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut props: Vec<&str> = SUMMARY_PROPERTIES.to_vec();
        props.push("mailboxIds");
        let args = self.mail_call(
            account_id,
            "Email/get",
            serde_json::json!({ "ids": ids, "properties": props }),
        )?;
        let summaries = parse_email_summaries(&args)?;
        let boxes = parse_mailbox_ids(&args);
        Ok(summaries.into_iter().zip(boxes).collect())
    }
}

/// Each `Email/get` list entry's mailbox ids (`mailboxIds` keys set to
/// `true`), sorted, in list order. Pure.
pub fn parse_mailbox_ids(args: &serde_json::Value) -> Vec<Vec<String>> {
    args.get("list")
        .and_then(|v| v.as_array())
        .map(|list| {
            list.iter()
                .map(|e| {
                    let mut ids: Vec<String> = e
                        .get("mailboxIds")
                        .and_then(|m| m.as_object())
                        .map(|m| {
                            m.iter()
                                .filter(|(_, on)| on.as_bool() == Some(true))
                                .map(|(id, _)| id.clone())
                                .collect()
                        })
                        .unwrap_or_default();
                    ids.sort();
                    ids
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Name each result's folder: the first of its mailboxes (in id order)
/// that the mailbox list knows; [`FOLDER_NOT_FOUND`] when none is
/// known. Pure.
pub fn name_found_in(rows: Vec<(EmailSummary, Vec<String>)>, boxes: &[MailboxInfo]) -> Vec<EmailSummary> {
    rows.into_iter()
        .map(|(mut s, ids)| {
            let name = ids.iter().find_map(|id| boxes.iter().find(|b| &b.id == id).map(|b| b.name.clone()));
            s.folder = Some(name.unwrap_or_else(|| FOLDER_NOT_FOUND.to_string()));
            s
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mailbox(id: &str, name: &str) -> MailboxInfo {
        MailboxInfo { id: id.to_string(), name: name.to_string(), role: None }
    }

    #[test]
    fn a_result_is_named_by_the_first_mailbox_that_resolves() {
        let s = |id: &str| EmailSummary {
            id: id.to_string(),
            thread_id: None,
            from: vec![],
            to: vec![],
            subject: String::new(),
            received_at: String::new(),
            unread: false,
            has_attachment: false,
            folder: None,
        };
        let boxes = [mailbox("mb-quotes", "Quotes")];
        let out = name_found_in(
            vec![
                // The lowest id is gone; the next one names it.
                (s("M1"), vec!["mb-a-gone".to_string(), "mb-quotes".to_string()]),
                // None of its mailboxes is known: said, not dropped.
                (s("M2"), vec!["mb-gone".to_string()]),
                (s("M3"), vec![]),
            ],
            &boxes,
        );
        assert_eq!(out[0].folder.as_deref(), Some("Quotes"));
        assert_eq!(out[1].folder.as_deref(), Some(FOLDER_NOT_FOUND));
        assert_eq!(out[2].folder.as_deref(), Some(FOLDER_NOT_FOUND));
    }
}
