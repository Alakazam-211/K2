//! A live doc's file stays within its pack's live size limit ([`Pack::max_file_bytes`]), the
//! cap the pack's decode applies when the file opens. A change that would make the file the
//! doc writes back larger than the cap is refused with the cap's own code
//! ([`SessionError::LiveFileCap`], `MPC-E910`, exit 2), nothing applied and nothing already in
//! the doc dropped. A change that doesn't grow the file is never refused, so a doc already over
//! the cap (an outside save merged with live edits, a doc from before the rule) can still
//! shrink, and keeps what it holds. The same rule on either engine: every change the session
//! applies reaches [`check`] (`Session::apply_local`). An outside save is the person's file and
//! is never checked here: the pack's decode decides it, as at open.
//!
//! **What is measured** is what the write-back writes for this doc, never the text alone (a
//! file's byte-order mark and its line endings are bytes the text doesn't hold): the size is
//! `fixed + text bytes + (bytes per line break - 1) * line breaks`, where `fixed` (the BOM) and
//! the bytes per line break are the doc's own, read from the pack's encoding under the doc's
//! own codec settings (the settings its write-back passes, `Session::render`), once per
//! settings. A text pack's file holds one line-ending style (a file mixing them doesn't open
//! live), so that pair is the whole difference between the file and the text.
//!
//! **Kept incrementally:** the line breaks are counted from each change's removed and inserted
//! text, against a count kept for the live text it applies to; the whole text is counted only
//! when that count isn't the live text's (after a change made outside this path) and the doc is
//! large enough for the breaks to matter. Never an encode per change.

use std::sync::Weak;

use crate::doc::{Edit, Neutral};
use crate::schema::{Kind, Schema};
use crate::session::error::{Result, SessionError};
use crate::session::pack::Pack;
use crate::{SharedText, SharedTexts};

/// How the doc's file differs from its text in size, under one set of codec settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    /// Bytes the file holds whatever the text (a byte-order mark).
    fixed: usize,
    /// Bytes the file writes for one line break of the text (`\n`: 1; `\r\n`: 2).
    per_break: usize,
}

/// What the check keeps between changes, per session (never stored).
#[derive(Debug, Default)]
pub(in crate::session) struct FileCap {
    /// The file's shape for the codec settings it was read for; `None` inside when the pack
    /// can't encode under them (then nothing is checked: the write-back can't write either).
    shape: Option<(Vec<u8>, Option<Shape>)>,
    /// The line breaks in the live text this names. A weak handle keeps the text's allocation
    /// from being reused, so the count is only ever read for that same text, which is never
    /// written through (a change installs a new one).
    breaks: Option<(Weak<String>, usize)>,
}

impl FileCap {
    /// The line breaks of `text` when the kept count is that text's.
    fn breaks_of(&self, text: &SharedText) -> Option<usize> {
        match &self.breaks {
            Some((w, n)) if std::ptr::eq(w.as_ptr(), std::sync::Arc::as_ptr(text)) => Some(*n),
            _ => None,
        }
    }

    /// After a change applied: `breaks` line breaks in the doc's text root, as [`check`] gave
    /// them for the text the change made.
    pub(in crate::session) fn record(
        &mut self,
        schema: &Schema,
        texts: &SharedTexts,
        breaks: usize,
    ) {
        if let Some(t) = text_root(schema, texts) {
            self.breaks = Some((std::sync::Arc::downgrade(t), breaks));
        }
    }

    /// The file's shape under `codec` (probed once per settings, then kept).
    fn shape(&mut self, pack: &dyn Pack, root: &str, codec: &[u8]) -> Option<Shape> {
        if crate::beta_plant::planted("live-cap-measures-text") {
            return Some(Shape {
                fixed: 0,
                per_break: 1,
            });
        }
        match &self.shape {
            Some((c, s)) if c.as_slice() == codec => *s,
            _ => {
                let len = |t: &str| {
                    pack.encode(&[(root.to_owned(), Neutral::Text(t.to_owned()))], codec)
                        .map(|b| b.len())
                };
                let s = match (len(""), len("\n")) {
                    (Ok(a), Ok(b)) if b >= a => Some(Shape {
                        fixed: a,
                        per_break: b - a,
                    }),
                    _ => None,
                };
                self.shape = Some((codec.to_owned(), s));
                s
            }
        }
    }
}

/// The doc's one text root's text, for a pack whose schema is one text root.
fn text_root<'a>(schema: &Schema, texts: &'a SharedTexts) -> Option<&'a SharedText> {
    match schema.roots {
        [(root, Kind::Text)] => texts.iter().find(|(r, _)| r == root).map(|(_, t)| t),
        _ => None,
    }
}

fn count_breaks(b: &[u8]) -> usize {
    b.iter().filter(|&&c| c == b'\n').count()
}

/// Refuse `edits` (against `texts`, the doc's texts now, hunks on them) when they would make
/// the file the doc writes back under `codec` larger than `pack`'s live size limit
/// ([`Pack::max_file_bytes`]) and larger than it is: [`SessionError::LiveFileCap`]
/// (`MPC-E910`, exit 2), nothing applied. `Ok(Some(n))`: it passes, and the text it makes has
/// `n` line breaks (for [`FileCap::record`] once it is applied); `Ok(None)`: it passes, nothing
/// to keep.
pub(in crate::session) fn check(
    pack: &dyn Pack,
    schema: &Schema,
    codec: &[u8],
    texts: &SharedTexts,
    edits: &[Edit],
    cache: &mut FileCap,
) -> Result<Option<usize>> {
    let Some(cap) = pack.max_file_bytes() else {
        return Ok(None);
    };
    let [(root, Kind::Text)] = schema.roots else {
        return Ok(None);
    };
    if crate::beta_plant::planted("live-cap-skipped") {
        return Ok(None);
    }
    let Some(text) = text_root(schema, texts) else {
        return Ok(None);
    };
    let Some(shape) = cache.shape(pack, root, codec) else {
        return Ok(None);
    };
    let hunks: Vec<&crate::text::diff::Hunk> = edits
        .iter()
        .flat_map(|e| match e {
            Edit::Text { root: r, hunks } if r.as_str() == *root => hunks.as_slice(),
            _ => &[][..],
        })
        .collect();
    let bytes = text.as_bytes();
    let len_before = bytes.len() as i128;
    let len_after = hunks.iter().fold(len_before, |n, h| {
        n + h.insert.len() as i128 - (h.end as i128 - h.start as i128)
    });
    let fixed = shape.fixed as i128;
    let cap_i = cap as i128;
    // past the cap: larger than it (the plant: a doc at exactly the cap counted as past it)
    let at_cap_refused = crate::beta_plant::planted("live-cap-at-the-cap-refused");
    let past = |after: i128| after > cap_i || (at_cap_refused && after == cap_i);
    let refused = |after: i128| SessionError::LiveFileCap {
        limit: cap,
        would_be: usize::try_from(after).unwrap_or(usize::MAX),
    };
    // a line break of one byte in the file: the file is the text and the fixed bytes
    let extra = shape.per_break as i128 - 1;
    if extra == 0 {
        let (before, after) = (fixed + len_before, fixed + len_after);
        if past(after) && after > before {
            return Err(refused(after));
        }
        return Ok(None);
    }
    // otherwise the breaks matter, but not while the largest the file could be (every byte a
    // break) is within the cap, unless the kept count can be carried at no cost
    let kept = cache.breaks_of(text);
    let largest = fixed + len_after * (shape.per_break.max(1) as i128);
    if !past(largest) && kept.is_none() {
        return Ok(None);
    }
    let (mut removed, mut inserted) = (0i128, 0i128);
    for h in &hunks {
        removed += count_breaks(bytes.get(h.start..h.end).unwrap_or(&[])) as i128;
        inserted += count_breaks(h.insert.as_bytes()) as i128;
    }
    let breaks_before = kept.unwrap_or_else(|| count_breaks(bytes)) as i128;
    let breaks_after = (breaks_before - removed + inserted).max(0);
    let before = fixed + len_before + extra * breaks_before;
    let after = fixed + len_after + extra * breaks_after;
    if past(after) && after > before {
        return Err(refused(after));
    }
    Ok(Some(usize::try_from(breaks_after).unwrap_or(0)))
}
