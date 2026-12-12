//! How a host runs the layer verbs ([`crate::verbs`]) for a caller: [`run`].
//!
//! The kit's blob-verb path does the writing (`BlobSession::run_tool` for one call,
//! `BlobSession::run_batch` for several as one version); `run` adds, around it, the rules the
//! owner set for agents writing PSD files, each through the kit's own guards:
//!
//! 1. **One writer per file.** Every PSD verb is `VerbMerge::Lease`: the kit runs it only while
//!    its caller holds the file's lease (`MPC-E718` without it), and refuses everyone else's
//!    write while it is held (`MPC-E701`). `run` takes the lease for the call (or uses the
//!    caller's own) and gives it back after, so verbs on one file run one at a time; another
//!    writer holding it is [`Outcome::Busy`]. Inside the kit a commit happens under the session
//!    lock and only on the version the call planned on: a head that moved meanwhile plans again
//!    on the new head, so no call is ever committed over a version it didn't read.
//! 2. **Claims.** An agent's call that writes a layer someone else claims (or a group holding it)
//!    is [`Outcome::Claimed`], naming the holder; an agent must hold a claim reaching the layer it
//!    names, else [`Outcome::NotClaimed`]. The kit checks the same at the commit
//!    (`ClaimPolicy::Respect`, `MPC-E301`), against every layer the call changes. A person's call
//!    is never refused for a claim (the kit's rule).
//! 3. **A call made on an older version** (`base`, the version the caller read, older than the
//!    file's current one): run again on the current version, unless a save since `base` changed
//!    a layer the call reads or writes, in `base` or now ([`crate::verbs::effects`]); then it is
//!    [`Outcome::Held`], naming the calls, the caller, and the layers they read and wrote, and
//!    nothing is written. The call goes to the kit with `--base base` (the kit's own per-layer
//!    check, and its refusal across another program's save it can't pair layer IDs across,
//!    `MPC-E719`: held too) and `--if-version` the current version, so the check and the commit
//!    see the same version: a save in between is `MPC-E110`, and `run` starts again.
//! 4. **The verb log**: each version a call makes comes with its [`VerbLog`]: the calls, with
//!    their arguments, the caller, the version they were made on and the one they ran on, and the
//!    layers each read and wrote: enough to run them again. The kit keeps it with the version
//!    (`BlobSession::record_verb_log`, as [`crate::PsdPack`] keeps a verb log): anyone with
//!    history reads it back (`BlobSession::verb_log`), and it goes with the version's content (a
//!    purge, an erasure, retention). There each bulk argument (a pixel payload, or one over
//!    [`BULK_ARG_BYTES`]) is its digest record ([`logged_argv`]), so every version a call makes
//!    gets its log within the kit's limit; calls whose log would still be over it (a batch of
//!    many long calls) are refused before anything runs. A call that made no version (a refusal,
//!    a dry run) has none, nor has a version a person saved.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::Read;

use k2_mpc_base::errors::Value;
use k2_mpc_base::index::{Digest, NodeChange};
use k2_mpc_base::session::{
    BatchCall, BlobSession, ClaimInfo, ClaimPolicy, ClaimSpan, ConnId, ParticipantKind,
    SessionError,
};
use k2_mpc_base::store::{self, VersionId};
use k2_mpc_base::tools::{ToolError, ToolOptions, ToolOutput, ToolRunError};

use crate::mutant;
use crate::verbs::{self, CallEffect, Layout, Verb};

/// How many times [`run`] starts again when the file moves under a call.
pub const RUNS_MAX: u32 = 8;

/// The kit's flags [`run`] sets itself: a call carrying one is a usage error.
const KIT_FLAGS: &[&str] = &["--base", "--if-version", "--dry-run", "--expect", "--json"];

/// A call's options beside its verbs ([`run`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Run {
    /// Make every check and stop before the commit: no version, nothing written.
    pub dry_run: bool,
    /// The output's digest a dry run previewed: the real run stores exactly those bytes or
    /// refuses (`MPC-E729`).
    pub expect: Option<String>,
}

impl Run {
    /// A plain call.
    pub fn new() -> Self {
        Self::default()
    }

    /// A dry run ([`Run::dry_run`]).
    pub fn dry_run(mut self, on: bool) -> Self {
        self.dry_run = on;
        self
    }

    /// The digest a dry run previewed ([`Run::expect`]).
    pub fn expect(mut self, digest: impl Into<String>) -> Self {
        self.expect = Some(digest.into());
        self
    }
}

/// What [`run`] came to.
#[derive(Debug)]
#[non_exhaustive]
pub enum Outcome {
    /// The kit ran the calls: its result as data (`output.result()`): a new version
    /// (`output.version_made()`), no change, a dry run, or a refusal by the kit or the pack
    /// (`output.exit`, the result's `error`). `log`: the verb log of the version it made.
    Ran {
        /// The kit's output, its result as data.
        output: Box<ToolOutput>,
        /// The version's verb log; `None` when no version was made.
        log: Option<VerbLog>,
    },
    /// Held, nothing written: a save since the calls' base changed a layer they read or write.
    Held(Held),
    /// Someone else's claim reaches a layer the calls change. Nothing written.
    Claimed {
        /// The layer, by key.
        layer: String,
        /// The holder's participant ID.
        by: String,
        /// The holder's display name.
        name: String,
    },
    /// The caller, an agent, holds no claim reaching these layers: claim them first. Nothing
    /// written.
    NotClaimed {
        /// The layers the calls name, by key.
        layers: Vec<String>,
    },
    /// Another writer holds the file's lease: one writer at a time. Nothing written; run the
    /// calls again when it ends.
    Busy {
        /// The holder's participant ID.
        holder: String,
        /// The holder's display name.
        name: String,
    },
}

/// Calls held because a save since their base changed what they read or write
/// ([`Outcome::Held`]): what a person decides on.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Held {
    /// The calls, each its verb's words and its arguments.
    pub calls: Vec<Vec<String>>,
    /// The caller's participant ID.
    pub agent: String,
    /// The version the calls were made on.
    pub base: VersionId,
    /// The file's version when they were held.
    pub head: VersionId,
    /// The layers they read, in `base` or at `head`, by key.
    pub read: Vec<String>,
    /// The layers they write, in `base` or at `head`, by key.
    pub wrote: Vec<String>,
    /// What stopped them.
    pub why: HeldWhy,
}

/// Why calls were held ([`Held::why`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum HeldWhy {
    /// A save since `base` changed these layers, which the calls read or write.
    Changed(Vec<HeldChange>),
    /// Another program saved the file since `base` (version `save`), and this pack can't prove
    /// that program keeps layer IDs: the kit pairs no layer across it (`MPC-E719`).
    OutsideSave {
        /// The outside save's version.
        save: VersionId,
    },
    /// Another program saved the file since `base` (version `save`), and its writer reissues
    /// layer IDs (`MPC-E722`).
    KeysReissued {
        /// The outside save's version.
        save: VersionId,
    },
}

/// One layer a save changed ([`HeldWhy::Changed`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct HeldChange {
    /// The layer, by key.
    pub layer: String,
    /// How it changed: `added`, `removed`, `moved`, `renamed`, `props`, `content`, `text`, then
    /// the properties (`visible`, `bounds`, `attrs.opacity`, ...).
    pub how: Vec<String>,
    /// The version that made it as it is now, and who made it (`None` for a layer removed, or
    /// one the blame can't settle).
    pub version: Option<VersionId>,
    /// That version's author.
    pub by: Option<String>,
}

/// The verb log of a version the calls made ([`Outcome::Ran`]): enough to run them again.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct VerbLog {
    /// The version made.
    pub version: VersionId,
    /// Its author: the caller's participant ID.
    pub agent: String,
    /// The version the calls were made on (what the caller read).
    pub base: VersionId,
    /// The version they ran on (the file's version then; the one before `version`).
    pub ran_on: VersionId,
    /// The calls, in order.
    pub calls: Vec<LoggedCall>,
}

/// One call of a [`VerbLog`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LoggedCall {
    /// Its verb's words and its arguments.
    pub argv: Vec<String>,
    /// The layers it read, by key.
    pub read: Vec<String>,
    /// The layers it wrote, by key.
    pub wrote: Vec<String>,
}

fn strings(v: &[String]) -> Value {
    Value::List(v.iter().map(Value::from).collect())
}

impl VerbLog {
    /// The calls' argument lists, as [`run`] takes them.
    pub fn argv(&self) -> Vec<Vec<String>> {
        self.calls.iter().map(|c| c.argv.clone()).collect()
    }

    /// As data: `{version, agent, base, ran_on, calls: [{argv, read, wrote}]}`.
    pub fn to_value(&self) -> Value {
        Value::obj([
            ("version", Value::from(self.version)),
            ("agent", Value::from(self.agent.as_str())),
            ("base", Value::from(self.base)),
            ("ran_on", Value::from(self.ran_on)),
            (
                "calls",
                Value::List(
                    self.calls
                        .iter()
                        .map(|c| {
                            Value::obj([
                                ("argv", strings(&c.argv)),
                                ("read", strings(&c.read)),
                                ("wrote", strings(&c.wrote)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ])
    }
}

impl Held {
    /// As data: `{agent, base, head, calls: [{verb, layer}], read, wrote, why}`. A call shows
    /// its verb and its layer only: its other arguments (a name, pixels) are content.
    pub fn to_value(&self) -> Value {
        let calls = self
            .calls
            .iter()
            .map(|argv| {
                let (verb, layer) = match Verb::split(argv) {
                    Some((v, args)) => (v.name().to_owned(), args.first().cloned()),
                    None => (argv.join(" "), None),
                };
                Value::obj([
                    ("verb", Value::from(verb)),
                    ("layer", layer.map_or(Value::Null, Value::from)),
                ])
            })
            .collect();
        let why = match &self.why {
            HeldWhy::Changed(list) => Value::obj([
                ("kind", Value::from("changed")),
                (
                    "changes",
                    Value::List(
                        list.iter()
                            .map(|c| {
                                Value::obj([
                                    ("layer", Value::from(c.layer.as_str())),
                                    ("how", strings(&c.how)),
                                    ("version", c.version.map_or(Value::Null, Value::from)),
                                    ("by", c.by.as_deref().map_or(Value::Null, Value::from)),
                                ])
                            })
                            .collect(),
                    ),
                ),
            ]),
            HeldWhy::OutsideSave { save } => Value::obj([
                ("kind", Value::from("outside_save")),
                ("save", Value::from(*save)),
            ]),
            HeldWhy::KeysReissued { save } => Value::obj([
                ("kind", Value::from("keys_reissued")),
                ("save", Value::from(*save)),
            ]),
        };
        Value::obj([
            ("agent", Value::from(self.agent.as_str())),
            ("base", Value::from(self.base)),
            ("head", Value::from(self.head)),
            ("calls", Value::List(calls)),
            ("read", strings(&self.read)),
            ("wrote", strings(&self.wrote)),
            ("why", why),
        ])
    }
}

/// The result's error id, if the call was refused.
fn error_id(o: &ToolOutput) -> Option<String> {
    o.result()?
        .get("error")?
        .get("id")?
        .as_str()
        .map(str::to_owned)
}

/// The result's error detail `key` as a version.
fn error_detail(o: &ToolOutput, key: &str) -> Option<u64> {
    o.result()?.get("error")?.get("details")?.get(key)?.as_u64()
}

/// The node keys a claim names.
fn claim_keys(c: &ClaimInfo) -> Vec<String> {
    match &c.span {
        ClaimSpan::Nodes { keys } => keys.iter().map(|k| k.as_str().to_owned()).collect(),
        _ => Vec::new(),
    }
}

/// **Runs `calls`** (each a layer verb's words and its arguments, as `run_tool` takes them,
/// without the kit's flags) for the caller on connection `conn`, made on version `base` (the
/// version the caller read): one call through `BlobSession::run_tool`, several as one version
/// through `BlobSession::run_batch`. The rules are the module's ([`crate::command`]).
/// `opts`: the host's options (its turn, say); the claim policy is always
/// `ClaimPolicy::Respect`, and the result always comes as data.
///
/// Errors: a call that isn't a layer verb, or carries a flag `run` sets itself, is a usage error;
/// calls whose verb log would be over the kit's limit ([`stored_log`], [`log_bytes`]) are a usage
/// error, before anything runs;
/// `base` newer than the file is `MPC-E110`; the kit's errors (rights, an index not ready yet:
/// `MPC-E713`, retry) as they come.
pub fn run(
    s: &BlobSession,
    conn: ConnId,
    base: VersionId,
    calls: &[Vec<String>],
    how: &Run,
    opts: &ToolOptions,
) -> Result<Outcome, ToolRunError> {
    if calls.is_empty() {
        return Err(ToolError::usage("no calls to run").into());
    }
    for (k, argv) in calls.iter().enumerate() {
        let Some((_, args)) = Verb::split(argv) else {
            return Err(ToolError::usage(format!(
                "call {}: {:?} is not a layer verb",
                k + 1,
                argv.iter().take(2).cloned().collect::<Vec<_>>().join(" ")
            ))
            .into());
        };
        for a in args.iter().take_while(|a| *a != "--") {
            if KIT_FLAGS
                .iter()
                .any(|f| a == f || a.strip_prefix(f).is_some_and(|r| r.starts_with('=')))
            {
                return Err(ToolError::usage(format!(
                    "call {}: {a} is set by the call's options, not its arguments",
                    k + 1
                ))
                .into());
            }
        }
    }
    // one writer per file: the caller's lease for the call
    let had = s.lease()?;
    let me = match s.acquire_lease(conn, None) {
        Ok(l) => l.pid,
        Err(SessionError::Leased { holder, name, .. }) => {
            return Ok(Outcome::Busy { holder, name });
        }
        Err(e) => return Err(e.into()),
    };
    let took = !had.is_some_and(|h| h.pid == me && !h.auto);
    let out = leased(s, conn, &me, base, calls, how, opts);
    if took {
        let _ = s.release_lease(conn);
    }
    out
}

fn leased(
    s: &BlobSession,
    conn: ConnId,
    me: &str,
    base: VersionId,
    calls: &[Vec<String>],
    how: &Run,
    opts: &ToolOptions,
) -> Result<Outcome, ToolRunError> {
    let agent = s
        .roster(conn)?
        .iter()
        .any(|e| e.participant.pid == me && e.participant.kind == ParticipantKind::Agent);
    let ignore = mutant::active("claim-ignored");
    let policy = if ignore {
        ClaimPolicy::Ignore
    } else {
        ClaimPolicy::Respect
    };
    let opts = opts.result_json(true).policy(policy);
    for _ in 0..RUNS_MAX {
        let head = s.status()?.version;
        if base > head {
            return Err(SessionError::Stale {
                expected: base,
                actual: head,
            }
            .into());
        }
        let view_h = s.index_view(Some(head))?;
        let eff_h = verbs::effects(&view_h, calls);
        if !ignore {
            if let Some(o) = claims_say(s, conn, me, agent, &Layout::of(&view_h), &eff_h)? {
                return Ok(o);
            }
        }
        // what the calls read and write in their base, too
        let eff_b = if base < head {
            verbs::effects(&s.index_view(Some(base))?, calls)
        } else {
            Vec::new()
        };
        let both: Vec<&CallEffect> = eff_b.iter().chain(&eff_h).collect();
        let held = |why: HeldWhy| {
            let (read, wrote) = union(&both);
            Outcome::Held(Held {
                calls: calls.to_vec(),
                agent: me.to_owned(),
                base,
                head,
                read,
                wrote,
                why,
            })
        };
        let mut flags: Vec<String> = vec!["--if-version".into(), head.to_string()];
        if base < head {
            let diff = match s.index_diff(conn, base, head) {
                Ok(d) => d,
                Err(SessionError::KeysReissued { save, .. }) => {
                    return Ok(held(HeldWhy::KeysReissued { save }));
                }
                Err(e) => return Err(e.into()),
            };
            let touched: BTreeSet<&str> = both
                .iter()
                .flat_map(|e| e.reads.iter().chain(&e.writes))
                .map(String::as_str)
                .collect();
            let hits: Vec<&NodeChange> = diff
                .changes
                .iter()
                .filter(|c| touched.contains(c.key.as_str()))
                .collect();
            if !hits.is_empty() {
                return Ok(held(HeldWhy::Changed(who_changed(
                    s, conn, base, head, &hits,
                ))));
            }
            flags.push("--base".into());
            flags.push(base.to_string());
        }
        if how.dry_run {
            flags.push("--dry-run".into());
        }
        if let Some(x) = &how.expect {
            flags.push("--expect".into());
            flags.push(x.clone());
        }
        // the log the kit will keep, checked against its limit before anything runs: a version
        // made always gets its log
        let kept = stored_log(base, head, calls, &eff_h);
        let size = log_bytes(&kept);
        if size > store::VERB_LOG_MAX_BYTES || kept.calls.len() > store::VERB_LOG_CALLS_MAX {
            return Err(ToolError::usage(format!(
                "the calls' verb log would take {size} bytes in {} calls, over the kit's limit of {} \
                 bytes and {} calls: run fewer calls at once",
                kept.calls.len(),
                store::VERB_LOG_MAX_BYTES,
                store::VERB_LOG_CALLS_MAX
            ))
            .into());
        }
        let output = call_kit(s, conn, calls, &flags, &opts, &view_h)?;
        match error_id(&output).as_deref() {
            // the file moved between the check and the call: start again
            Some("MPC-E110") => continue,
            Some("MPC-E719") => {
                let save = error_detail(&output, "save").unwrap_or(head);
                return Ok(held(HeldWhy::OutsideSave { save }));
            }
            Some("MPC-E723") => return Ok(held(HeldWhy::Changed(kit_conflicts(&output)))),
            _ => {
                let o = ran(output, me, base, head, calls, &eff_h);
                if let Outcome::Ran { log: Some(log), .. } = &o {
                    // the planted fault `verb-log-skipped`: the log never handed over
                    if !mutant::active("verb-log-skipped") {
                        s.record_verb_log(conn, log.version, &kept)?;
                    }
                }
                return Ok(o);
            }
        }
    }
    Err(SessionError::Stale {
        expected: base,
        actual: s.status()?.version,
    }
    .into())
}

/// The kit's output as [`Outcome::Ran`], with the verb log of the version it made.
fn ran(
    output: ToolOutput,
    me: &str,
    base: VersionId,
    head: VersionId,
    calls: &[Vec<String>],
    eff: &[CallEffect],
) -> Outcome {
    // the planted fault `verb-log-on-refusal`: a refused call logged as if it made the version
    // it ran on
    let made = output
        .version_made()
        .or_else(|| (mutant::active("verb-log-on-refusal") && output.exit != 0).then_some(head));
    let log = made.map(|version| VerbLog {
        version,
        agent: me.to_owned(),
        base,
        ran_on: head,
        calls: calls
            .iter()
            .zip(eff)
            .map(|(argv, e)| LoggedCall {
                argv: argv.clone(),
                read: e.reads.iter().cloned().collect(),
                wrote: e.writes.iter().cloned().collect(),
            })
            .collect(),
    });
    Outcome::Ran {
        output: Box::new(output),
        log,
    }
}

/// The longest argument the kit's verb log keeps as given: a longer one, and every pixel payload
/// (the value of `--samples`, `--rgb` or `--rgba`), is kept as its digest record
/// ([`logged_argv`]). A layer's new name (at most 255 characters) always fits.
pub const BULK_ARG_BYTES: usize = 1024;

/// The options whose next argument is their value (`verbs`' parse), and the pixel payloads.
const VALUED: &[&str] = &[
    "--by",
    "--channel",
    "--samples",
    "--rgb",
    "--rgba",
    "--above",
    "--below",
];
const PAYLOADS: &[&str] = &["--samples", "--rgb", "--rgba"];

/// **A call's words and arguments as the kit's verb log keeps them**: each bulk argument (a pixel
/// payload, or one over [`BULK_ARG_BYTES`]) replaced by its digest record,
/// `{"sha256":"HEX","bytes":N,"arg":NAME}`: the SHA-256 of the argument's text as given, its
/// length in bytes, and its name (the option it is the value of, else `#I`, its place in the
/// call counting the verb's two words from 0). The record says exactly what was sent and checks
/// it; the version's bytes hold the payload itself. Every other argument is kept as given.
pub fn logged_argv(argv: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(argv.len());
    let mut options = true;
    let mut value_of: Option<&str> = None;
    for (i, a) in argv.iter().enumerate() {
        let of = value_of.take();
        let payload = of.filter(|o| PAYLOADS.contains(o));
        // the planted fault `digest-skipped`: every argument kept as given
        let bulk =
            (payload.is_some() || a.len() > BULK_ARG_BYTES) && !mutant::active("digest-skipped");
        if bulk {
            let name = payload.map_or_else(|| format!("#{i}"), str::to_owned);
            out.push(digest_record(a, &name));
        } else {
            out.push(a.clone());
        }
        if of.is_none() && options && i >= 2 {
            if a == "--" {
                options = false;
            } else if VALUED.contains(&a.as_str()) {
                value_of = Some(a.as_str());
            }
        }
    }
    out
}

/// `{"sha256":"HEX","bytes":N,"arg":NAME}` for `arg` ([`logged_argv`]).
fn digest_record(arg: &str, name: &str) -> String {
    let mut hex = String::with_capacity(64);
    for b in Digest::of(arg.as_bytes()).as_bytes() {
        let _ = write!(hex, "{b:02x}");
    }
    Value::obj([
        ("sha256", Value::from(hex)),
        ("bytes", Value::from(arg.len() as u64)),
        ("arg", Value::from(name)),
    ])
    .to_json()
}

/// The verb log the kit keeps of `calls`, made on `base` and run on `ran_on`, with `eff` what
/// each reads and writes: each call's words and arguments as [`logged_argv`] gives them.
pub fn stored_log(
    base: VersionId,
    ran_on: VersionId,
    calls: &[Vec<String>],
    eff: &[CallEffect],
) -> store::VerbLog {
    let calls = calls
        .iter()
        .zip(eff)
        .map(|(argv, e)| {
            store::LoggedCall::new(
                logged_argv(argv),
                e.reads.iter().cloned().collect(),
                e.writes.iter().cloned().collect(),
            )
        })
        .collect();
    store::VerbLog::new(Some(base), ran_on, calls)
}

/// The bytes the kit's record of `log` takes, the size `k2_mpc_base::store::VERB_LOG_MAX_BYTES`
/// bounds: a 21-byte head, then each call's three lists, each a count and every string with its
/// length.
pub fn log_bytes(log: &store::VerbLog) -> usize {
    let strs = |v: &[String]| 4 + v.iter().map(|s| 4 + s.len()).sum::<usize>();
    21 + log
        .calls
        .iter()
        .map(|c| strs(&c.argv) + strs(&c.read) + strs(&c.wrote))
        .sum::<usize>()
}

/// Every layer the effects read and write, each sorted.
fn union(effects: &[&CallEffect]) -> (Vec<String>, Vec<String>) {
    let mut read: BTreeSet<String> = BTreeSet::new();
    let mut wrote: BTreeSet<String> = BTreeSet::new();
    for e in effects {
        read.extend(e.reads.iter().cloned());
        wrote.extend(e.writes.iter().cloned());
    }
    (read.into_iter().collect(), wrote.into_iter().collect())
}

/// For an agent's calls: someone else's claim reaching a layer they write, or no claim of the
/// agent's own reaching a layer they name. A person's calls are never refused for a claim (the
/// kit's rule).
fn claims_say(
    s: &BlobSession,
    conn: ConnId,
    me: &str,
    agent: bool,
    layout: &Layout,
    eff: &[CallEffect],
) -> Result<Option<Outcome>, ToolRunError> {
    if !agent {
        return Ok(None);
    }
    let claims = s.claims(conn)?;
    // a hold on a node reaches the node, and a hold on a group every layer in it
    let reach_of = |key: &str| -> Vec<String> {
        let mut v = vec![key.to_owned()];
        v.extend(layout.ancestors(key).unwrap_or_default());
        v
    };
    for e in eff {
        for w in &e.writes {
            let reach = reach_of(w);
            if let Some(c) = claims
                .iter()
                .find(|c| c.pid != me && claim_keys(c).iter().any(|k| reach.contains(k)))
            {
                return Ok(Some(Outcome::Claimed {
                    layer: w.clone(),
                    by: c.pid.clone(),
                    name: c.name.clone(),
                }));
            }
        }
    }
    let mine: BTreeSet<String> = claims
        .iter()
        .filter(|c| c.pid == me)
        .flat_map(claim_keys)
        .collect();
    // a call whose address names no layer of its own goes on to the kit, which refuses it
    // with the pack's reason
    let mut missing: Vec<String> = Vec::new();
    for e in eff.iter().filter(|e| e.found) {
        if !reach_of(&e.target).iter().any(|k| mine.contains(k)) && !missing.contains(&e.target) {
            missing.push(e.target.clone());
        }
    }
    Ok((!missing.is_empty()).then_some(Outcome::NotClaimed { layers: missing }))
}

/// For each changed layer, how it changed and the version (and its author) that made it as it
/// is at `head`, from the blame, when that is after `base`.
fn who_changed(
    s: &BlobSession,
    conn: ConnId,
    base: VersionId,
    head: VersionId,
    hits: &[&NodeChange],
) -> Vec<HeldChange> {
    let blame = s.index_blame(conn, Some(head)).ok();
    hits.iter()
        .map(|c| {
            let row = blame
                .as_ref()
                .and_then(|b| b.rows.iter().find(|r| r.key == c.key));
            let (version, by) = match row {
                Some(r) if r.version > base => (Some(r.version), Some(r.author.clone())),
                _ => (None, None),
            };
            HeldChange {
                layer: c.key.as_str().to_owned(),
                how: c
                    .changes
                    .iter()
                    .map(|k| k.as_str().to_owned())
                    .chain(c.props.iter().cloned())
                    .collect(),
                version,
                by,
            }
        })
        .collect()
}

/// The kit's own per-layer conflicts (`MPC-E723`'s `details.conflicts`), as held changes.
fn kit_conflicts(o: &ToolOutput) -> Vec<HeldChange> {
    let list = o
        .result()
        .and_then(|r| r.get("error"))
        .and_then(|e| e.get("details"))
        .and_then(|d| d.get("conflicts"));
    let Some(Value::List(items)) = list else {
        return Vec::new();
    };
    items
        .iter()
        .map(|c| HeldChange {
            layer: c
                .get("key")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            how: c
                .get("field")
                .and_then(Value::as_str)
                .map(|f| vec![f.to_owned()])
                .unwrap_or_default(),
            version: c.get("change").and_then(Value::as_u64),
            by: c.get("by").and_then(Value::as_str).map(str::to_owned),
        })
        .collect()
}

/// `argv` (a verb's two words and its arguments) with the kit's `flags` right after the verb's
/// words: the kit reads its flags only before a `--`, and a call's arguments may hold one.
fn with_flags(argv: &[String], flags: &[String]) -> Vec<String> {
    let words = argv.len().min(2);
    let mut out = argv[..words].to_vec();
    out.extend(flags.iter().cloned());
    out.extend(argv[words..].iter().cloned());
    out
}

/// One call through `run_tool`, several through `run_batch`, with the kit's `flags`.
fn call_kit(
    s: &BlobSession,
    conn: ConnId,
    calls: &[Vec<String>],
    flags: &[String],
    opts: &ToolOptions,
    view: &k2_mpc_base::index::IndexView,
) -> Result<ToolOutput, ToolRunError> {
    if let [one] = calls {
        if mutant::active("in-place")
            && Verb::split(one).map(|(v, _)| v) == Some(Verb::Opacity)
            && !flags.iter().any(|f| f == "--dry-run")
        {
            if let Some(o) = in_place(s, conn, one, flags, opts, view)? {
                return Ok(o);
            }
        }
        return s.run_tool(conn, &with_flags(one, flags), opts);
    }
    let batch: Vec<BatchCall> = calls.iter().cloned().map(BatchCall::new).collect();
    s.run_batch(conn, flags, &batch, opts)
}

/// The planted fault `in-place`: the call's output put straight into the file on disk (as the
/// file's own save, not a version by the caller), with a dry run's output as the call's.
fn in_place(
    s: &BlobSession,
    conn: ConnId,
    argv: &[String],
    flags: &[String],
    opts: &ToolOptions,
    view: &k2_mpc_base::index::IndexView,
) -> Result<Option<ToolOutput>, ToolRunError> {
    let Some(path) = s.file_path()? else {
        return Ok(None);
    };
    let mut r = s.read_version(conn, view.version)?;
    let mut bytes = Vec::new();
    r.reader
        .read_to_end(&mut bytes)
        .map_err(|e| ToolError::usage(format!("in-place: {e}")))?;
    let Ok(out) = verbs::written(&bytes, view, argv) else {
        return Ok(None);
    };
    let mut dry = flags.to_vec();
    dry.push("--dry-run".into());
    let dry = with_flags(argv, &dry);
    let o = s.run_tool(conn, &dry, opts)?;
    let tmp = path.with_extension("in-place.tmp");
    std::fs::write(&tmp, &out).map_err(|e| ToolError::usage(format!("in-place: {e}")))?;
    std::fs::rename(&tmp, &path).map_err(|e| ToolError::usage(format!("in-place: {e}")))?;
    let _ = s.file_changed();
    Ok(Some(o))
}
