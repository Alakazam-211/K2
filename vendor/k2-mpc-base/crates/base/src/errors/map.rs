//! Every refusal to its id: one exhaustive `match` per error type, so a new variant doesn't
//! compile until it has an id. Details are structured values, never prose; the message is
//! the error's own wording.

use super::ids as r;
use super::{ErrorEntry, ErrorReport, Refusal, Value, SALT_MADE_WHY};
use crate::blob::BlobError;
use crate::doc::DocError;
use crate::index::IndexJobError;
use crate::session::{
    ConflictKind, ConflictRegion, Declined, KeyedLimit, Need, PackError, SessionError, UndoOutcome,
    WriteOutcome,
};
use crate::store::StoreError;
use crate::text::diff::HunkError;
use crate::text::merge::Conflict;
use crate::tools::{ToolError, ToolRunError};

fn rep(entry: &'static ErrorEntry, message: impl Into<String>) -> ErrorReport {
    ErrorReport::new(entry, message)
}

/// A right's name in details (`need`).
pub(crate) fn need_word(n: Need) -> &'static str {
    match n {
        Need::Read => "read",
        Need::Edit => "edit",
        Need::History => "history",
        Need::Approver => "approver",
        Need::Owner => "owner",
        Need::AuthorOrOwner => "author_or_owner",
        Need::Comment => "comment",
    }
}

impl Refusal for SessionError {
    fn report(&self) -> ErrorReport {
        use SessionError as S;
        let msg = self.to_string();
        match self {
            S::Forbidden { need } => rep(
                match need {
                    Need::Read => &r::FORBIDDEN_READ,
                    Need::Edit => &r::FORBIDDEN_EDIT,
                    Need::History => &r::FORBIDDEN_HISTORY,
                    Need::Approver => &r::FORBIDDEN_APPROVER,
                    Need::Owner => &r::FORBIDDEN_OWNER,
                    Need::AuthorOrOwner => &r::FORBIDDEN_AUTHOR_OR_OWNER,
                    Need::Comment => &r::FORBIDDEN_COMMENT,
                },
                msg,
            )
            .with("need", need_word(*need)),
            S::NotJoined { conn } => rep(&r::NOT_JOINED, msg).with("conn", conn.to_string()),
            S::Watching { max } => rep(&r::WATCHING, msg).with("max", *max as u64),
            S::WritersFull { count, max } => rep(&r::WRITERS_DOC_CAP, msg)
                .with("count", *count)
                .with("max", *max),
            S::BaseExpired { base } => rep(&r::BASE_EXPIRED, msg).with("base", *base),
            S::OpenedUnknown { version } => rep(&r::OPENED_UNKNOWN, msg).with("version", *version),
            S::OpenedGone { version } => rep(&r::OPENED_GONE, msg).with("version", *version),
            S::OpenedNoFile => rep(&r::OPENED_NO_FILE, msg),
            S::Stale { expected, actual } => rep(&r::STALE, msg)
                .with("expected", *expected)
                .with("actual", *actual),
            S::RateLimited { retry_after_ms } => {
                rep(&r::RATE_LIMITED, msg).with("retry_after_ms", *retry_after_ms)
            }
            S::Declined(d) => declined(d, msg),
            S::NotFound(key) => rep(&r::NO_DOC, msg).with(
                "key",
                Value::obj([
                    ("space", Value::from(&key.space)),
                    ("path", Value::from(&key.path)),
                ]),
            ),
            S::PackMismatch { stored, pack } => rep(&r::PACK_MISMATCH, msg)
                .with("stored", stored)
                .with("pack", pack),
            S::EngineMismatch {
                stored,
                stored_format,
                engine,
                engine_format,
            } => rep(&r::ENGINE_MISMATCH, msg)
                .with("stored", stored)
                .with("stored_format", *stored_format)
                .with("engine", engine)
                .with("engine_format", *engine_format),
            S::NativeEngineMissing {
                stored,
                stored_format,
            } => rep(&r::NATIVE_ENGINE_MISSING, msg)
                .with("stored", stored)
                .with("stored_format", *stored_format),
            S::NativeBetaOff => rep(&r::NATIVE_BETA_OFF, msg),
            S::EngineSwitchBusy { why } => rep(&r::ENGINE_SWITCH_BUSY, msg).with("why", why),
            S::EngineSwitchMismatch { check, root } => {
                let r = rep(&r::ENGINE_SWITCH_MISMATCH, msg).with("check", check.as_str());
                match root {
                    Some(root) => r.with("root", root),
                    None => r,
                }
            }
            S::EngineSwitchPending => rep(&r::ENGINE_SWITCH_PENDING, msg),
            S::EngineSwitchNonePending => rep(&r::ENGINE_SWITCH_NONE_PENDING, msg),
            S::EngineSwitchNeedsEngine {
                stored,
                stored_format,
            } => rep(&r::ENGINE_SWITCH_NEEDS_ENGINE, msg)
                .with("stored", stored)
                .with("stored_format", *stored_format),
            S::EngineSwitchBetaOff => rep(&r::ENGINE_SWITCH_BETA_OFF, msg),
            S::NativeTextCap { limit, would_be } => rep(&r::NATIVE_TEXT_CAP, msg)
                .with("limit", *limit)
                .with("would_be", *would_be),
            S::LiveFileCap { limit, would_be } => rep(&r::LIVE_FILE_CAP, msg)
                .with("limit", *limit)
                .with("would_be", *would_be),
            S::NativeNoTier0 { verb } => rep(&r::NATIVE_NO_TIER0, msg).with("verb", *verb),
            S::BadParticipant(_) => rep(&r::BAD_PARTICIPANT, msg),
            S::BadPosition(_) => rep(&r::BAD_POSITION, msg),
            S::BadEdit(_) => rep(&r::BAD_EDIT, msg),
            S::NoApproval { seq } => rep(&r::NO_APPROVAL, msg).with("seq", *seq),
            S::BadApproval(_) => rep(&r::BAD_APPROVAL, msg),
            S::BadPath(_) => rep(&r::BAD_PATH, msg),
            S::Held { reason } => rep(&r::HELD_BACKLOG, msg).with("reason", *reason),
            S::RevertTooOld { seq } => rep(&r::REVERT_TOO_OLD, msg).with("seq", *seq),
            S::NoSuchChange(n) => rep(&r::NO_SUCH_CHANGE, msg).with("seq", *n),
            S::VersionNoCarrier { version } => {
                rep(&r::VERSION_NO_CARRIER, msg).with("version", *version)
            }
            S::Disk(_) => rep(&r::DISK, msg),
            S::SaveMismatch { size, file_size } => rep(&r::SAVE_MISMATCH, msg)
                .with("size", *size)
                .with("file_size", *file_size),
            S::SaveTicketInvalid => rep(&r::SAVE_TICKET_INVALID, msg),
            S::UnknownElem { root, key, dropped } => {
                let r = rep(&r::NO_ELEMENT, msg)
                    .with("verb", "edit")
                    .with("root", *root)
                    .with("key", key);
                match dropped {
                    Some(d) => r
                        .with("dropped_in", d.change)
                        .with("dropped_by", d.by.as_str()),
                    None => r,
                }
            }
            S::Leased {
                holder,
                name,
                expires_ms,
            } => rep(&r::LEASED, msg)
                .with("holder", holder)
                .with("name", name)
                .with("expires_ms", *expires_ms),
            S::NoLease => rep(&r::NO_LEASE, msg),
            S::IndexUnsupported => rep(&r::INDEX_UNSUPPORTED, msg),
            S::NotIndexed { version, why } => rep(&r::NOT_INDEXED, msg)
                .with("version", *version)
                .with("why", why.to_string()),
            S::IndexPending {
                version,
                retry_after_ms,
            } => rep(&r::INDEX_PENDING, msg)
                .with("version", *version)
                .with("retry_after_ms", *retry_after_ms),
            S::AgentWriteRefused => rep(&r::AGENT_WRITE_REFUSED, msg),
            S::NeedsLease { verb, ttl_ms } => rep(&r::NEEDS_LEASE, msg)
                .with("verb", verb)
                .with("ttl_ms", *ttl_ms),
            S::KeysReissued {
                save,
                safe_from,
                to,
            } => rep(&r::KEYS_REISSUED, msg)
                .with("save", *save)
                .with("safe_from", *safe_from)
                .with("to", *to),
            S::BaseAcrossUnprovenSave {
                save,
                base,
                head,
                addresses,
            } => rep(&r::BASE_ACROSS_UNPROVEN_SAVE, msg)
                .with("save", *save)
                .with("base", *base)
                .with("head", *head)
                .with(
                    "addresses",
                    Value::list(addresses.iter().map(String::as_str)),
                ),
            S::BaseMoved {
                base,
                head,
                addresses,
                conflicts,
            } => rep(&r::BASE_MOVED, msg)
                .with("base", *base)
                .with("head", *head)
                .with(
                    "addresses",
                    Value::list(addresses.iter().map(String::as_str)),
                )
                .with(
                    "conflicts",
                    Value::List(
                        conflicts
                            .iter()
                            .map(|c| {
                                Value::obj([
                                    ("address", Value::from(c.address.as_str())),
                                    ("root", Value::from("index")),
                                    ("key", Value::from(c.key.as_str())),
                                    ("field", Value::from(c.field.as_str())),
                                    ("by", Value::from(c.by.as_str())),
                                    ("change", Value::from(c.change)),
                                ])
                            })
                            .collect(),
                    ),
                ),
            S::RevertConflict {
                version,
                head,
                addresses,
                conflicts,
            } => rep(&r::REVERT_CONFLICT, msg)
                .with("version", *version)
                .with("head", *head)
                .with(
                    "addresses",
                    Value::list(addresses.iter().map(String::as_str)),
                )
                .with(
                    "conflicts",
                    Value::List(
                        conflicts
                            .iter()
                            .map(|c| {
                                Value::obj([
                                    ("address", Value::from(c.address.as_str())),
                                    ("root", Value::from("index")),
                                    ("key", Value::from(c.key.as_str())),
                                    ("field", Value::from(c.field.as_str())),
                                    ("by", Value::from(c.by.as_str())),
                                    ("change", Value::from(c.change)),
                                ])
                            })
                            .collect(),
                    ),
                ),
            S::RevertUnsupported { version, why } => rep(&r::REVERT_UNSUPPORTED, msg)
                .with("version", *version)
                .with("before", version.saturating_sub(1))
                .with("why", why),
            S::BaseWeakKey { head, keys } => rep(&r::BASE_WEAK_KEY, msg)
                .with("head", *head)
                .with("keys", Value::list(keys.iter().map(String::as_str))),
            S::BadPlan { why } => rep(&r::BAD_PLAN, msg).with("why", why),
            S::Strayed { keys } => rep(&r::STRAYED, msg).with(
                "keys",
                Value::List(keys.iter().map(|k| Value::from(k.as_str())).collect()),
            ),
            S::OutputUnreadable { why } => rep(&r::OUTPUT_UNREADABLE, msg).with("why", why),
            S::HoldUnindexable { why, holders } => {
                rep(&r::HOLD_UNINDEXABLE, msg).with("why", why).with(
                    "holders",
                    Value::List(holders.iter().map(|h| Value::from(h.as_str())).collect()),
                )
            }
            S::VerbTooLarge { what, size, limit } => rep(&r::VERB_TOO_LARGE, msg)
                .with("what", *what)
                .with("size", *size)
                .with("limit", *limit),
            S::NotAsPreviewed { expected, actual } => rep(&r::NOT_AS_PREVIEWED, msg)
                .with("expected", expected)
                .with("actual", actual),
            S::NoAnnotation { thread, comment } => {
                let out = rep(&r::NO_ANNOTATION, msg).with("thread", thread.to_string());
                match comment {
                    Some(n) => out.with("comment", u64::from(*n)),
                    None => out,
                }
            }
            S::BadAnnotation(why) => rep(&r::BAD_ANNOTATION, msg).with("why", why),
            S::AnnotationCap { what, limit } => rep(&r::ANNOTATION_CAP, msg)
                .with("what", *what)
                .with("limit", *limit),
            S::NotCommentAuthor { thread, comment } => rep(&r::FORBIDDEN_COMMENT_AUTHOR, msg)
                .with("thread", thread.to_string())
                .with("comment", u64::from(*comment)),
            S::Claimed {
                id,
                by,
                name,
                lines,
                remaining_ms,
                note,
            } => rep(&r::CLAIMED, msg)
                .with("claim", id.to_string())
                .with("by", by)
                .with("name", name)
                .with("lines", *lines)
                .with("remaining_ms", *remaining_ms)
                .with("note", note.clone()),
            S::ElemsClaimed(c) => rep(&r::CLAIMED, msg)
                .with("claim", c.id.to_string())
                .with("by", &c.by)
                .with("name", &c.name)
                .with("root", &c.root)
                .with(
                    "keys",
                    Value::List(c.keys.iter().map(|k| Value::from(k.as_str())).collect()),
                )
                .with("remaining_ms", c.remaining_ms)
                .with("note", c.note.clone()),
            S::NodesClaimed(c) => rep(&r::CLAIMED, msg)
                .with("claim", c.id.to_string())
                .with("by", &c.by)
                .with("name", &c.name)
                .with(
                    "nodes",
                    Value::List(c.keys.iter().map(|k| Value::from(k.as_str())).collect()),
                )
                .with("remaining_ms", c.remaining_ms)
                .with("note", c.note.clone()),
            S::IndexRead(r) => (**r).clone(),
            S::NoClaim(id) => rep(&r::NO_CLAIM, msg).with("claim", id.map(|i| i.to_string())),
            S::ClaimContended {
                id,
                waiters,
                remaining_ms,
            } => rep(&r::CLAIM_CONTENDED, msg)
                .with("claim", id.to_string())
                .with("waiters", *waiters)
                .with("remaining_ms", *remaining_ms),
            S::BadClaim(m) => bad_claim(m, msg),
            S::SelectionTooLarge { len, max } => rep(&r::SELECTION_TOO_LARGE, msg)
                .with("len", *len as u64)
                .with("max", *max as u64),
            S::Blob(e) => blob(e, msg),
            S::NoBlobStore => rep(&r::NO_BLOB_STORE, msg),
            S::Doc(e) => doc(e, msg),
            S::Store(e) => store(e, msg),
            S::Pack(_) => rep(&r::PACK_ERROR, msg),
            S::PairingMismatch { reason } => rep(&r::PAIRING_MISMATCH, msg).with("reason", reason),
            S::Unloaded => rep(&r::UNLOADED, msg),
            S::Released => rep(&r::RELEASED, msg),
            S::Deleted => rep(&r::DELETED, msg),
            S::Closed { reason } => rep(&r::CLOSED, msg).with("reason", *reason),
            S::Broken(_) => rep(&r::BROKEN, msg),
            S::NeedsBase => rep(&r::NEEDS_BASE, msg),
            S::KeyNotOwn { root, key, tag } => rep(&r::KEY_NOT_OWN, msg)
                .with("root", root)
                .with("key", key)
                .with("tag", tag),
            S::BlobRefUnknown { root, key, blob } => rep(&r::BLOB_REF_UNKNOWN, msg)
                .with("root", root)
                .with("key", key)
                .with("blob", blob),
            S::LinesUnknown { address } => {
                rep(&r::LINE_ADDRESS_UNKNOWN, msg).with("address", address)
            }
            S::KeySpaceFull { prefix, tag } => rep(&r::KEY_SPACE_FULL, msg)
                .with("prefix", prefix)
                .with("tag", tag),
            S::PackRefused(p) => rep(&r::PACK_REFUSED, msg)
                .with("code", p.code)
                .with("reason", p.message.as_str()),
            S::BaseUnrendered { base } => rep(&r::BASE_UNRENDERED, msg).with("base", *base),
            S::KeyedAtLimit {
                limit,
                would_be,
                from,
            } => rep(&r::KEYED_AT_LIMIT, msg)
                .with("what", "elements and fields")
                .with("limit", *limit)
                .with("would_be", *would_be)
                .with("limit_source", from.as_str()),
            S::AtLimit {
                what,
                limit,
                would_be,
            } => rep(
                // a keyed doc that isn't a table has its own row (its limit, its next step);
                // the kit refuses it with `KeyedAtLimit`, a host's own `AtLimit` lands here
                if *what == "elements and fields" {
                    &r::KEYED_AT_LIMIT
                } else {
                    &r::AT_LIMIT
                },
                msg,
            )
            .with("what", *what)
            .with("limit", *limit)
            .with("would_be", *would_be),
            S::FacetConflict(cs) => rep(&r::FACET_CONFLICT, msg)
                .with("count", cs.len())
                .with(
                    "where",
                    cs.iter()
                        .map(|c| c.to_string())
                        .collect::<Vec<_>>()
                        .join("; "),
                )
                .with(
                    "conflicts",
                    Value::list(cs.iter().map(|c| {
                        Value::obj([
                            ("root", Value::from(&c.root)),
                            ("key", Value::from(&c.key)),
                            ("facet", Value::from(facet_word(c.facet))),
                            ("by", c.by.clone().map_or(Value::Null, Value::from)),
                            ("change", Value::from(c.change)),
                            ("now", Value::from(&c.now)),
                        ])
                    })),
                ),
        }
    }
}

/// A grid facet's name in details (`facet`).
fn facet_word(f: crate::elem::Facet) -> &'static str {
    use crate::elem::Facet;
    match f {
        Facet::Value => "value",
        Facet::Position => "position",
        Facet::Existence => "existence",
    }
}

/// `BadClaim` carries prose; its three caps have their own ids (limits), told apart by the
/// fixed wording `claims.rs` gives them (the reachability test pins each).
fn bad_claim(m: &str, msg: String) -> ErrorReport {
    let count = || {
        m.split(|c: char| !c.is_ascii_digit())
            .find(|s| !s.is_empty())
            .and_then(|s| s.parse::<u64>().ok())
    };
    if m.starts_with("this doc has ") && m.ends_with("live claims (the most)") {
        rep(&r::CLAIMS_DOC_CAP, msg).with("count", count())
    } else if m.starts_with("you hold ") && m.ends_with("claims here (the most); release one") {
        rep(&r::CLAIMS_PARTICIPANT_CAP, msg).with("count", count())
    } else if m.contains(" already waiting for ") {
        rep(&r::CLAIM_WAITERS_CAP, msg).with("count", count())
    } else {
        rep(&r::BAD_CLAIM, msg)
    }
}

fn declined(d: &Declined, msg: String) -> ErrorReport {
    let entry = match d.code {
        "too_large" => &r::DECLINED_TOO_LARGE,
        "live_too_large" => &r::DECLINED_LIVE_TOO_LARGE,
        "not_utf8" => &r::DECLINED_NOT_UTF8,
        "binary" => &r::DECLINED_BINARY,
        "mixed_line_endings" => &r::DECLINED_MIXED_EOL,
        "declined" => &r::DECLINED_OFF,
        "unreadable" => &r::DECLINED_UNREADABLE,
        "hard_linked" => &r::DECLINED_HARD_LINKED,
        _ => &r::DECLINED_PACK,
    };
    let report = rep(entry, msg).with("code", d.code);
    // the kit's own `live_too_large` names the limit that applied and where it came from, in
    // its fixed wording (`KeyedLimit::phrase`), read back here
    match KeyedLimit::from_decline(&d.message) {
        Some(k) if d.code == "live_too_large" => report
            .with("limit", k.limit)
            .with("limit_source", k.source.as_str()),
        _ => report,
    }
}

fn store(e: &StoreError, msg: String) -> ErrorReport {
    use StoreError as S;
    match e {
        S::Db(_) => rep(&r::STORE_FAILED, msg),
        S::Newer { found } => rep(&r::STORE_NEWER, msg)
            .with("found", *found)
            .with("max", crate::store::STORE_FORMAT_READ),
        S::NeverWritten { found } => rep(&r::STORE_CORRUPT, msg)
            .with("found", *found)
            .with("what", "a store format no kit writes"),
        S::UnknownFeatures { found, unknown } => rep(&r::STORE_NEWER, msg)
            .with("found", *found)
            .with("max", crate::store::STORE_FORMAT_READ)
            .with(
                "features",
                Value::List(
                    crate::store::feature_names(*unknown)
                        .into_iter()
                        .map(Value::from)
                        .collect(),
                ),
            ),
        S::NativeWithoutEngine => rep(&r::STORE_NEWER, msg)
            .with("found", crate::store::STORE_FORMAT_FEATURES)
            .with("max", crate::store::STORE_FORMAT_READ)
            .with(
                "features",
                Value::List(
                    crate::store::feature_names(crate::store::FEATURE_NATIVE)
                        .into_iter()
                        .map(Value::from)
                        .collect(),
                ),
            ),
        S::RewriteNewer { found } => rep(&r::STORE_NEWER, msg)
            .with("found", *found)
            .with("max", crate::store::STORE_FORMAT_READ),
        S::ForeignEngine {
            stored,
            stored_format,
        } => rep(&r::ENGINE_MISMATCH, msg)
            .with("stored", stored)
            .with("stored_format", *stored_format)
            .with("engine", crate::engine::ENGINE_NAME)
            .with("engine_format", crate::engine::ENGINE_FORMAT),
        S::NativeEngineMissing {
            stored,
            stored_format,
        } => rep(&r::NATIVE_ENGINE_MISSING, msg)
            .with("stored", stored)
            .with("stored_format", *stored_format),
        S::NonceReused { doc } => rep(&r::STORE_NONCE_REUSED, msg).with("doc", *doc),
        S::SwitchPending { doc } => rep(&r::ENGINE_SWITCH_PENDING, msg).with("doc", *doc),
        S::SwitchNonePending { doc } => rep(&r::ENGINE_SWITCH_NONE_PENDING, msg).with("doc", *doc),
        S::SwitchSaltMade { doc } => rep(&r::ENGINE_SWITCH_BUSY, msg)
            .with("doc", *doc)
            .with("why", SALT_MADE_WHY),
        S::SwitchNeedsEngine {
            doc,
            stored,
            stored_format,
        } => rep(&r::ENGINE_SWITCH_NEEDS_ENGINE, msg)
            .with("doc", *doc)
            .with("stored", stored)
            .with("stored_format", *stored_format),
        S::PurgeDocOpen { doc } => rep(&r::PURGE_DOC_OPEN, msg).with("doc", *doc),
        S::CutPendingRecords { doc, changes } => rep(&r::CUT_PENDING_RECORDS, msg)
            .with("doc", *doc)
            .with("changes", *changes),
        S::CutDocOpen { doc } => rep(&r::CUT_DOC_OPEN, msg).with("doc", *doc),
        S::NativeSnapshotRefused {
            doc,
            stored,
            stored_format,
        } => rep(&r::ENGINE_MISMATCH, msg)
            .with("doc", *doc)
            .with("stored", stored)
            .with("stored_format", *stored_format)
            .with("engine", crate::engine::ENGINE_NAME)
            .with("engine_format", crate::engine::ENGINE_FORMAT),
        S::EntryEngineRefused {
            doc,
            entry,
            stored,
            stored_format,
        } => rep(&r::ENTRY_ENGINE_REFUSED, msg)
            .with("doc", *doc)
            .with("entry", *entry)
            .with("stored", stored)
            .with("stored_format", *stored_format),
        S::EngineStampRefused {
            doc,
            entry,
            asked,
            asked_format,
        } => rep(&r::ENTRY_ENGINE_REFUSED, msg)
            .with("doc", *doc)
            .with("entry", *entry)
            .with("asked", asked)
            .with("asked_format", *asked_format),
        S::NativeFormatUnread {
            stored,
            found,
            oldest,
            newest,
        } => rep(&r::ENGINE_MISMATCH, msg)
            .with("stored", stored)
            .with("stored_format", *found)
            .with("engine", stored)
            .with("engine_format", *newest)
            .with("oldest", *oldest)
            .with("newest", *newest),
        S::NewerData { table } => rep(&r::STORE_NEWER, msg).with("table", table.as_str()),
        S::MarksLost(d) => rep(&r::BASE_EXPIRED, msg).with("doc", *d),
        S::Corrupt(what) => rep(&r::STORE_CORRUPT, msg).with("what", *what),
        S::ClockOverflow(clock) => rep(&r::STORE_FAILED, msg).with("clock", *clock),
        S::NoDoc(d) => rep(&r::STORE_NO_DOC, msg).with("doc", *d),
        S::KeyTaken(k) => rep(&r::PATH_TAKEN, msg).with(
            "key",
            Value::obj([
                ("space", Value::from(&k.space)),
                ("path", Value::from(&k.path)),
            ]),
        ),
        S::NoVersion(d, v) => rep(&r::STORE_NO_VERSION, msg)
            .with("doc", *d)
            .with("version", *v),
        S::Locked => rep(&r::STORE_LOCKED, msg),
        S::Recovering => rep(&r::STORE_RECOVERING, msg),
        S::NamedVersion(d, v) => rep(&r::NAMED_VERSION, msg)
            .with("doc", *d)
            .with("version", *v),
        S::KeyChange => rep(&r::KEY_CHANGE, msg),
        S::NoApproval(d, s) => rep(&r::STORE_NO_APPROVAL, msg)
            .with("doc", *d)
            .with("seq", *s),
        S::LogMoved(d, want, found) => rep(&r::LOG_MOVED, msg)
            .with("doc", *d)
            .with("expected", *want)
            .with("found", *found),
        S::NoBlobSpace => rep(&r::NO_BLOB_SPACE, msg),
        S::NoBlob(b) => rep(&r::NO_BLOB, msg).with("blob", b),
        S::BlobRefUnknown(b) => rep(&r::BLOB_REF_UNKNOWN, msg).with("blob", b),
        S::CurrentVersion(d, v) => rep(&r::PURGE_CURRENT, msg)
            .with("doc", *d)
            .with("version", *v),
        S::NoRandom(_) => rep(&r::NO_RANDOM, msg),
        S::PurgedVersion(d, v) => rep(&r::PURGED_VERSION, msg)
            .with("doc", *d)
            .with("version", *v),
        S::ChunkGone | S::ChunkedPurge => rep(&r::STORE_FAILED, msg),
    }
}

fn blob(e: &BlobError, msg: String) -> ErrorReport {
    use BlobError as B;
    match e {
        B::TooLarge { limit } => rep(&r::BLOB_TOO_LARGE, msg).with("limit", *limit),
        B::NotFound(b) => rep(&r::BLOB_NOT_FOUND, msg).with("blob", b),
        B::Damaged(b) => rep(&r::BLOB_DAMAGED, msg).with("blob", b),
        B::Io(_) => rep(&r::BLOB_IO, msg),
        B::Store(s) => store(s, msg),
        B::NoRandom(_) => rep(&r::BLOB_NO_RANDOM, msg),
        B::CacheKeyDestroyed { generation } => {
            rep(&r::CACHE_KEY_DESTROYED, msg).with("generation", *generation)
        }
    }
}

fn doc(e: &DocError, msg: String) -> ErrorReport {
    use DocError as D;
    match e {
        D::Decode(_) => rep(&r::DECODE, msg),
        D::ForeignClient { allowed, found } => rep(&r::FOREIGN_CLIENT, msg)
            .with("allowed", *allowed)
            .with("found", *found),
        D::MissingDeps { client, from, have } => rep(&r::MISSING_DEPS, msg)
            .with("client", *client)
            .with("from", *from)
            .with("have", *have),
        D::Pending => rep(&r::PENDING_DEPS, msg),
        D::Apply(_) => rep(&r::APPLY_FAILED, msg),
        D::Panic => rep(&r::ENGINE_PANIC, msg),
        D::Load(_) => rep(&r::LOAD_FAILED, msg),
        D::Unaccepted => rep(&r::UNACCEPTED, msg),
        D::Quarantined => rep(&r::QUARANTINED, msg),
        D::BadClient(c) => rep(&r::BAD_CLIENT, msg).with("client", *c),
        D::NoRoot { schema, root } => rep(&r::NO_ROOT, msg)
            .with("schema", *schema)
            .with("root", root),
        D::WrongKind {
            root,
            wanted,
            actual,
        } => rep(&r::WRONG_KIND, msg)
            .with("root", root)
            .with("wanted", format!("{wanted:?}"))
            .with("actual", format!("{actual:?}")),
        D::Unsupported(k) => rep(&r::UNSUPPORTED_KIND, msg).with("kind", format!("{k:?}")),
        D::RootKindNotNative { root, kind } => rep(&r::ROOT_KIND_NOT_NATIVE, msg)
            .with("root", root)
            .with("kind", format!("{kind:?}")),
        D::Hunk(h) => {
            let (why, index) = match h {
                HunkError::Order { index } => ("order", index),
                HunkError::Range { index } => ("range", index),
                HunkError::Empty { index } => ("empty", index),
            };
            rep(&r::BAD_HUNK, msg)
                .with("hunk", *index)
                .with("problem", why)
        }
        D::RootName(name) => rep(&r::BAD_ROOT_NAME, msg).with("root", name),
        D::Op {
            root,
            index,
            refusal,
        } => rep(&r::OP_REFUSED, msg)
            .with("root", root)
            .with("op", *index)
            .with("problem", op_refusal_word(refusal)),
        D::Malformed(_) => rep(&r::MALFORMED_DOC, msg),
        // one meaning, one host-visible id (the kit's, with the engine's code beside it)
        #[cfg(feature = "native")]
        D::Engine {
            code,
            kit,
            next_step,
            details,
            ..
        } => {
            let report = match kit {
                Some(k) => doc(k, msg).with("engine_code", *code),
                None => {
                    let report = ErrorReport::engine(code, msg);
                    // a code the registry doesn't list: the engine's own next step beside it
                    match next_step {
                        Some(n) if report.id() == r::ENGINE_UNLISTED.id => {
                            report.with("engine_next_step", *n)
                        }
                        _ => report,
                    }
                }
            };
            details
                .iter()
                .fold(report, |report, (k, v)| report.with(k, v.clone()))
        }
        D::ReplicaLagging => rep(&r::REPLICA_LAGGING, msg),
        D::VectorNeedsParts { entries } => {
            rep(&r::VECTOR_NEEDS_PARTS, msg).with("entries", *entries)
        }
        D::NeedsStateTransfer => rep(&r::NEEDS_STATE_TRANSFER, msg),
        D::NativeOneReplica => rep(&r::NATIVE_ONE_REPLICA, msg),
        D::NativeNoYjs => rep(&r::NATIVE_NO_YJS, msg),
        D::NativeEquivocation { agent, seq } => rep(&r::NATIVE_EQUIVOCATION, msg)
            .with("agent", *agent)
            .with("seq", *seq),
    }
}

/// A structured op's refusal, by name in details (`problem`).
fn op_refusal_word(r: &crate::elem::OpRefusal) -> &'static str {
    use crate::elem::OpRefusal as O;
    match r {
        O::UnknownKey(_) => "unknown_key",
        O::KeyExists(_) => "key_exists",
        O::SelfAnchor(_) => "self_anchor",
        O::NotDeleted(_) => "not_deleted",
        O::BadMapKey(_) => "bad_map_key",
        O::KeyReusedConcurrently(_) => "key_reused_concurrently",
        O::AnchorRemovedConcurrently(_) => "anchor_removed_concurrently",
    }
}

impl Refusal for DocError {
    fn report(&self) -> ErrorReport {
        doc(self, self.to_string())
    }
}

impl Refusal for StoreError {
    fn report(&self) -> ErrorReport {
        store(self, self.to_string())
    }
}

impl Refusal for BlobError {
    fn report(&self) -> ErrorReport {
        blob(self, self.to_string())
    }
}

impl Refusal for IndexJobError {
    fn report(&self) -> ErrorReport {
        let msg = self.to_string();
        match self {
            IndexJobError::Stale { version, reason } => rep(&r::INDEX_STALE, msg)
                .with("version", *version)
                .with("reason", *reason),
            IndexJobError::BadResult(_) => rep(&r::INDEX_BAD_RESULT, msg),
            IndexJobError::Blob(e) => blob(e, msg),
            IndexJobError::Store(e) => store(e, msg),
        }
    }
}

impl Refusal for Declined {
    /// A file a pack declined (`DiskCheck::Declined`, or a host's own open): the message is
    /// the decline as it reads (`reason (code)`).
    fn report(&self) -> ErrorReport {
        declined(self, format!("live editing is off: {self}"))
    }
}

impl Refusal for PackError {
    fn report(&self) -> ErrorReport {
        rep(&r::PACK_ERROR, self.to_string())
    }
}

impl Refusal for ToolError {
    fn report(&self) -> ErrorReport {
        let msg = self.to_string();
        match self {
            ToolError::Unsupported { flag, .. } => {
                rep(&r::TOOL_UNSUPPORTED, msg).with("flag", flag)
            }
            ToolError::Refused { what, .. } => rep(&r::TOOL_REFUSED, msg).with("what", what),
            ToolError::Usage(_) => rep(&r::TOOL_USAGE, msg),
            ToolError::Limit(_) => rep(&r::TOOL_LIMIT, msg),
            ToolError::Address(r) => (**r).clone(),
        }
    }
}

impl Refusal for ToolRunError {
    fn report(&self) -> ErrorReport {
        match self {
            ToolRunError::Tool(e) => e.report(),
            ToolRunError::Session(e) => e.report(),
        }
    }
}

impl ToolRunError {
    /// [`Refusal::report`]: the id, details and plain text a host prints.
    pub fn report(&self) -> ErrorReport {
        Refusal::report(self)
    }
}

impl SessionError {
    /// [`Refusal::report`]: the id, details and plain text a host prints.
    pub fn report(&self) -> ErrorReport {
        Refusal::report(self)
    }
}

impl ToolError {
    /// [`Refusal::report`].
    pub fn report(&self) -> ErrorReport {
        Refusal::report(self)
    }
}

/// `lines a–b` (or `line a`) for each region, joined with `, `.
fn where_lines(lines: impl Iterator<Item = (usize, usize)>) -> String {
    lines
        .map(crate::session::pair_text)
        .collect::<Vec<_>>()
        .join(", ")
}

fn kind_word(k: ConflictKind) -> &'static str {
    match k {
        ConflictKind::Overlap => "overlap",
        ConflictKind::Taint => "taint",
        ConflictKind::Erased => "erased",
    }
}

fn regions(cs: &[ConflictRegion]) -> Value {
    Value::List(
        cs.iter()
            .map(|c| {
                let mut o = vec![
                    ("root", Value::from(&c.root)),
                    ("lines", Value::from(c.lines)),
                    ("kind", Value::from(kind_word(c.kind))),
                    ("base", Value::from(&c.base)),
                    ("ours", Value::from(&c.ours)),
                    ("theirs", Value::from(&c.theirs)),
                ];
                // a structured doc's element: its key and why it conflicts
                if let Some(k) = &c.key {
                    o.push(("key", Value::from(k)));
                }
                if let Some(w) = &c.why {
                    o.push(("why", Value::from(w)));
                }
                Value::obj(o)
            })
            .collect(),
    )
}

impl UndoOutcome {
    /// The refusal this outcome is, if any (it exits 1, or it undid nothing for a reason the
    /// caller must know): a conflict, a blocked step, regions `--partial` skipped, history
    /// lost or cleared by a purge. `None` when it applied cleanly, dropped a step, or there
    /// was nothing to undo.
    pub fn refusal(&self) -> Option<ErrorReport> {
        Some(match self {
            UndoOutcome::Conflicts { step, conflicts } => {
                let w = where_lines(conflicts.iter().map(|c| c.lines));
                rep(
                    &r::UNDO_CONFLICT,
                    format!(
                        "step {step} conflicts in {} region(s) at {w}; nothing applied",
                        conflicts.len()
                    ),
                )
                .with("step", *step)
                .with("conflicts", regions(conflicts))
            }
            UndoOutcome::Blocked { conflicts } => {
                let w = where_lines(conflicts.iter().map(|c| c.lines));
                rep(
                    &r::UNDO_BLOCKED,
                    format!(
                        "every region of the top step conflicts ({} at {w}); nothing applied",
                        conflicts.len()
                    ),
                )
                .with("conflicts", regions(conflicts))
            }
            UndoOutcome::Applied {
                steps,
                result,
                skipped,
                blocked,
            } if !skipped.is_empty() || blocked.is_some() => {
                let all: Vec<&ConflictRegion> =
                    skipped.iter().chain(blocked.iter().flatten()).collect();
                let w = where_lines(all.iter().map(|c| c.lines));
                rep(
                    &r::UNDO_SKIPPED,
                    format!(
                        "undid {steps} step(s); {} region(s) were left alone because others \
                         changed them: {w}",
                        all.len()
                    ),
                )
                .with("steps", *steps)
                .with("version", result.version)
                .with("skipped", regions(skipped))
                .with("blocked", blocked.as_deref().map(regions))
            }
            UndoOutcome::HistoryLost => rep(
                &r::HISTORY_LOST,
                "nothing to undo: your undo history was lost when the doc reloaded",
            ),
            UndoOutcome::ClearedByPurge => rep(
                &r::CLEARED_BY_PURGE,
                "nothing to undo: a purge cleared the undo history",
            ),
            _ => return None,
        })
    }
}

fn write_conflicts(cs: &[Conflict]) -> Value {
    Value::List(
        cs.iter()
            .map(|c| {
                Value::obj([
                    ("lines", Value::from(c.lines)),
                    ("your_lines", Value::from(c.ours_lines)),
                    ("current_lines", Value::from(c.theirs_lines)),
                    ("base", Value::from(&c.base_text)),
                    ("ours", Value::from(&c.ours)),
                    ("theirs", Value::from(&c.theirs)),
                ])
            })
            .collect(),
    )
}

impl WriteOutcome {
    /// The refusal this outcome is (`write --base` from version `base`): a conflict (exit 1)
    /// or an expired base (exit 8). `None` when it applied. A conflict names its lines in
    /// the writer's text and in the current text; [`WriteOutcome::refusal_at`] also names
    /// the current version, for the retry.
    pub fn refusal(&self, base: crate::store::Seq) -> Option<ErrorReport> {
        self.refusal_with(base, None)
    }

    /// [`WriteOutcome::refusal`] with the doc's current version (v0.9.7.1): a conflict says
    /// to read that version and write again with it as `--base`, and `details.current` has
    /// it.
    pub fn refusal_at(
        &self,
        base: crate::store::Seq,
        current: crate::store::Seq,
    ) -> Option<ErrorReport> {
        self.refusal_with(base, Some(current))
    }

    fn refusal_with(
        &self,
        base: crate::store::Seq,
        current: Option<crate::store::Seq>,
    ) -> Option<ErrorReport> {
        Some(match self {
            WriteOutcome::Applied(_) => return None,
            WriteOutcome::Conflicts(cs) => {
                let yours = where_lines(cs.iter().map(|c| c.ours_lines));
                let now = where_lines(cs.iter().map(|c| c.theirs_lines));
                let retry = match current {
                    Some(v) => format!(
                        "read the current text again (cat; it is version {v}), redo your \
                         change on it, then write --base {v}"
                    ),
                    None => "read the current text again (cat), redo your change on it, then \
                             write --base with the version cat reports"
                        .to_owned(),
                };
                let at = current.map_or(String::new(), |v| format!(" of version {v}"));
                rep(
                    &r::WRITE_CONFLICT,
                    format!(
                        "your write touches lines someone else changed since version {base}: \
                         {} region(s), your {yours} (now {now}{at}); nothing applied. To \
                         retry: {retry}",
                        cs.len()
                    ),
                )
                .with("base", base)
                .with("current", current)
                .with("conflicts", write_conflicts(cs))
            }
            WriteOutcome::BaseExpired => rep(
                &r::BASE_EXPIRED,
                format!("base version {base} is unknown or no longer cached; nothing applied"),
            )
            .with("base", base),
        })
    }
}
