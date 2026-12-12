//! [`Session::run_tool`]: a verb on a live doc, as one call.

use super::error::ToolRunError;
use super::fence::Fence;
use super::{exit, EditOutput, Kind, Tool, ToolDoc, ToolError};
use crate::errors::{ids, ErrorReport};
use crate::session::Shown;
use crate::session::{
    ClaimPolicy, ConnId, EditResult, EditWithError, ForEdit, Notes, Session, VerbRefused,
};
use crate::store::Seq;

/// What [`Session::run_tool`] produced. The host prints `stdout` as is, `stderr_summary`
/// on stderr, the fence around read output when it chooses to (`--fence`/`--no-fence`),
/// and exits with `exit`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ToolOutput {
    /// The tool's output, byte-exact (for an edit verb: `patch`'s report, exact `replace`'s
    /// refusal report or `--all` count, else empty).
    pub stdout: Vec<u8>,
    /// One line for stderr: `notes.md v1842` after a read, `edited notes.md lines 12–18
    /// (+3 −1) · v1843` after an edit (the host adds who it was), `no change to notes.md ·
    /// v1842`, or `nothing applied to notes.md · v1842`.
    pub stderr_summary: String,
    pub exit: u8,
    /// The version read, or the version after the edit.
    pub version: Seq,
    /// The applied change (edit verbs that changed something).
    pub changed: Option<EditResult>,
    /// For read verbs: the fence to print on stderr around `stdout` (see [`Fence`]).
    pub fence: Option<Fence>,
    /// Heads-up notes on the lines this call touched (amendment 13): print
    /// `notes.to_string()` on **stderr** (one `note: ` line each), or serialise them for
    /// `--presence json`. Never part of `stdout`.
    pub notes: Notes,
    /// What `--for-edit` did (read verbs that asked for it). Boxed: it is rare and large.
    pub for_edit: Option<Box<ForEdit>>,
    /// When an edit verb's "no" is a refusal (exit 1: a patch that didn't apply, an exact
    /// `replace` that matched nothing or more than once, a pack verb that applied nothing,
    /// `patch --partial`'s rejects): its id and details, for `--json`. `stderr_summary` then
    /// ends with the id, `(MPC-E125)`. `None` for reads (grep's "no match" is an answer,
    /// not a refusal) and for edits that applied cleanly.
    pub refusal: Option<ErrorReport>,
    /// Warnings about the call itself, for **stderr** (one `note: ` line each), never part of
    /// `stdout`: an agent's edit by position with no version, applied in
    /// [`PositionalMode::Warn`] ([`positional_note`]). Empty for most calls.
    pub warnings: Warnings,
    /// The call's result as data and its parts ([`ToolOutput::result`]). Boxed: only with a
    /// result asked for.
    pub(crate) result: Option<Box<super::ResultData>>,
}

/// The warning a pack's structured read verb gives when the doc's file can't be rendered at the
/// version it read (`ReadHead::render_failed`): the read is the doc's; the file still holds what
/// was last synced, and the doc can't be written back until the change it can't write is undone.
fn unrendered_note(name: &str, e: &crate::session::SessionError) -> String {
    format!(
        "note: {name} can't be written back at this version ({}: {e}); this read is the doc's, \
         the file holds what was last synced",
        crate::errors::Refusal::report(e).id()
    )
}

/// What a structured edit verb named and touched, kept for a refusal's frame on the keyed
/// watch ([`Session::run_structured`]).
#[derive(Default)]
struct Addressed {
    unit: Option<String>,
    touched: Vec<(String, crate::elem::Key)>,
    /// What the verb said its agent is looking at and where its playhead is.
    viewing: Option<String>,
    time: Option<crate::session::TimePosition>,
}

/// [`ToolOutput::warnings`]: `note: ` lines for stderr about the call itself. Boxed, as it is
/// almost always empty (a [`ToolOutput`] stays small).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Warnings(Option<Box<Lines>>);

/// [`Warnings`]' lines, once there is one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Lines(Vec<String>);

impl Warnings {
    /// The lines, each starting `note: `.
    pub fn lines(&self) -> &[String] {
        match self.0.as_deref() {
            Some(l) => &l.0,
            None => &[],
        }
    }
    pub fn is_empty(&self) -> bool {
        self.lines().is_empty()
    }
}

impl Extend<String> for Warnings {
    fn extend<I: IntoIterator<Item = String>>(&mut self, iter: I) {
        let mut it = iter.into_iter().peekable();
        if it.peek().is_some() {
            self.0.get_or_insert_with(Box::default).0.extend(it);
        }
    }
}

impl PartialEq<Vec<String>> for Warnings {
    fn eq(&self, other: &Vec<String>) -> bool {
        self.lines() == other.as_slice()
    }
}

/// What an agent's edit by position with no version does (R-1, R-2): an edit
/// verb's line or range (`--lines`, `--line`, `--after`, `--at`, `--range`, a `sed -i` line
/// address) or a pack verb's positional address (`--nth K`, [`super::PackVerb::positional`])
/// counts positions in some version, and an agent's edit names that version with
/// `--if-version` (a grid edit: `--if-version` or `--base`). People act on what they see:
/// their edits are never checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PositionalMode {
    /// Apply it on the live doc as before, and add a warning ([`ToolOutput::warnings`],
    /// [`positional_note`]) naming `positional_needs_version`. This release's default.
    Warn,
    /// Refuse it: `MPC-E171 positional_needs_version`, exit 2 ([`ToolError::Address`]),
    /// nothing applied.
    Refuse,
}

/// The mode [`ToolOptions::default`] uses: [`PositionalMode::Warn`] for this one release
/// (the compatibility window); the next release flips it to
/// [`PositionalMode::Refuse`]. A host may choose either with [`ToolOptions::positional`].
pub const POSITIONAL_DEFAULT: PositionalMode = PositionalMode::Warn;

impl Default for PositionalMode {
    fn default() -> Self {
        POSITIONAL_DEFAULT
    }
}

/// The warning [`PositionalMode::Warn`] adds, for `address` (`--lines 3,4`, `--nth 2`): one
/// `note: ` line that names the refusal it becomes and no host.
pub fn positional_note(address: &str) -> String {
    format!(
        "note: {address} is a position, and this edit names no version: it applied to the \
         live text; a later release refuses it (positional_needs_version, {}). Pass \
         --if-version with the version you read, or name the target by key.",
        ids::POSITIONAL_NEEDS_VERSION.id
    )
}

/// The refusal [`PositionalMode::Refuse`] gives for `address` in `verb`.
fn positional_refusal(verb: &str, address: &str) -> ToolError {
    ToolError::address(
        ErrorReport::new(
            &ids::POSITIONAL_NEEDS_VERSION,
            format!(
                "{address} is a position; an agent's edit by position names the version it \
                 read (--if-version V); nothing applied"
            ),
        )
        .with("verb", verb)
        .with("address", address),
    )
}

/// The host's choices for one [`Session::run_tool_with`] (or
/// [`crate::session::BlobSession::run_tool`]) call. `#[non_exhaustive]`: start from
/// [`ToolOptions::default`] (or `new`) and use the setters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ToolOptions {
    /// What an edit verb does about others' claims (default [`ClaimPolicy::Ignore`]).
    pub policy: ClaimPolicy,
    /// What an agent's edit by position with no version does (default
    /// [`POSITIONAL_DEFAULT`]).
    pub positional: PositionalMode,
    /// The most bytes one page of a structure read returns (default
    /// [`crate::index::READ_BUDGET`], at least [`crate::index::READ_BUDGET_MIN`]). Terminal
    /// verbs (`cat`, `sed`...) ignore it.
    pub read_budget: usize,
    /// Structure reads print their page as compact JSON (the host's own `--json`, which its
    /// CLI may consume before the verb sees it); the verb's `--json` does the same. The page
    /// and its cursor are the same either way.
    pub json: bool,
    /// The host-given turn of this call ([`crate::turn`]; default `None`): stored on the
    /// change an edit verb makes and carried on its events. Read verbs ignore it.
    pub turn: Option<crate::turn::Turn>,
    /// The call's result as data ([`super::RESULT_SCHEMA`], [`ToolOutput::result`]): `stdout`
    /// is then that result's JSON, one line, with the verb's own output inside it. Default
    /// off: text. A pack verb's `--json` turns it on for its call.
    pub result_json: bool,
}

impl Default for ToolOptions {
    fn default() -> Self {
        ToolOptions {
            policy: ClaimPolicy::default(),
            positional: PositionalMode::default(),
            read_budget: crate::index::READ_BUDGET,
            json: false,
            turn: None,
            result_json: false,
        }
    }
}

impl ToolOptions {
    pub fn new() -> Self {
        Self::default()
    }

    /// The read budget for structure reads, in bytes of the page's compact JSON; raised to
    /// [`crate::index::READ_BUDGET_MIN`] if smaller.
    pub fn read_budget(mut self, bytes: usize) -> Self {
        self.read_budget = bytes.max(crate::index::READ_BUDGET_MIN);
        self
    }

    /// Print structure reads as JSON ([`ToolOptions::json`]).
    pub fn json(mut self, json: bool) -> Self {
        self.json = json;
        self
    }

    /// The claim policy for an edit verb (`--respect-claims`: [`ClaimPolicy::Respect`]).
    pub fn policy(mut self, policy: ClaimPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// What an agent's edit by position with no version does ([`PositionalMode`]).
    pub fn positional(mut self, mode: PositionalMode) -> Self {
        self.positional = mode;
        self
    }

    /// The host-given turn of this call ([`crate::session::EditOptions::turn`]): every
    /// change an edit verb makes carries it. The kit never invents one.
    pub fn turn(mut self, turn: crate::turn::Turn) -> Self {
        self.turn = Some(turn);
        self
    }

    /// Return the call's result as data ([`ToolOptions::result_json`]).
    pub fn result_json(mut self, on: bool) -> Self {
        self.result_json = on;
        self
    }
}

impl ToolOutput {
    /// **The call's result as data** (schema [`super::RESULT_SCHEMA`]) when the call asked for
    /// it ([`ToolOptions::result_json`], or a pack verb's `--json`); `stdout` is then its JSON.
    /// `None` for a call in text.
    pub fn result(&self) -> Option<&crate::errors::Value> {
        self.result.as_deref().and_then(|r| r.value.as_ref())
    }

    /// **The version this call made**, if it made one: an edit's new version (a live doc's change,
    /// or a blob doc's verb, `docs/SESSIONS.md`, "Verbs on a blob doc"); `None` for a read, a
    /// refusal, a dry run and an edit that changed nothing. A host tells its clients about a
    /// tier-0 doc's new version from it, as from a write's `BlobWriteResult` (the kit has no
    /// event for one).
    pub fn version_made(&self) -> Option<Seq> {
        if let Some(b) = self.result.as_deref().and_then(|r| r.blob.as_deref()) {
            let hidden = plant_on!(
                crate::differential::tier0_verb_mutant()
                    == Some(crate::differential::Tier0VerbMutant::VersionMadeHidden)
            );
            return if hidden { None } else { b.after };
        }
        self.changed.as_ref().map(|c| c.version)
    }

    /// **The call that reads the next page** of a paged read: what a pack's read verb gave
    /// ([`super::StructOutput::next_page`] on a live doc, [`crate::session::BlobVerbOut::next_page`]
    /// on a blob doc), in text and with the result asked for alike, so a host can print its own
    /// paging hint (`more: ...`) after the verb's output. `None` on a read's last page, on a read
    /// that doesn't page, and on every other call. With the result asked for, it is the
    /// result's `page.next` too.
    pub fn next_call(&self) -> Option<super::NextCall<'_>> {
        let (verb, args) = self.result.as_deref()?.next_page.as_ref()?;
        Some(super::NextCall {
            verb,
            args: args.as_slice(),
        })
    }

    /// The units the call's change wrote, by address and field, when the call asked for its
    /// result (at most [`super::UNITS_MAX`]); empty otherwise.
    pub fn changed_units(&self) -> &[super::ChangedUnit] {
        self.result
            .as_deref()
            .map_or(&[], |r| r.capture.units.as_slice())
    }
}

/// Whether the result is planted as written though the call didn't ask for it (test-only).
fn planted_json_leaks() -> bool {
    plant_on!(
        crate::differential::ergo_mutant()
            == Some(crate::differential::ErgoMutant::JsonLeaksToText)
    )
}

/// Whether a structured read's next call is planted as dropped in text (test-only).
fn planted_next_call_dropped_in_text() -> bool {
    plant_on!(
        crate::differential::ergo_mutant()
            == Some(crate::differential::ErgoMutant::NextCallDroppedInText)
    )
}

/// A structured read's result parts: every one with the result asked for; in text only the next
/// page's call ([`ToolOutput::next_call`]), which a host prints its own way (`None` without
/// one, so a call in text stays as small as before).
fn read_parts(parts: Option<Box<super::ResultData>>, json: bool) -> Option<Box<super::ResultData>> {
    let parts = parts?;
    if json {
        return Some(parts);
    }
    if planted_next_call_dropped_in_text() {
        return None;
    }
    let next_page = parts.next_page?;
    Some(Box::new(super::ResultData {
        next_page: Some(next_page),
        ..Default::default()
    }))
}

/// `argv` without the kit's `--json` when its verb is a pack verb that doesn't take `--json`
/// itself ([`super::PackVerb::takes_json`]; options end at `--`), and whether it was there.
fn take_result_flag(verb: Option<super::PackVerb>, argv: &[String]) -> (Vec<String>, bool) {
    let Some(v) = verb.filter(|v| !v.json_is_its_own()) else {
        return (argv.to_vec(), false);
    };
    let words = v.words().min(argv.len());
    let mut out: Vec<String> = argv[..words].to_vec();
    let mut found = false;
    let mut it = argv[words..].iter();
    while let Some(a) = it.next() {
        if a == "--" {
            out.push(a.clone());
            out.extend(it.cloned());
            break;
        }
        if a == "--json" {
            found = true;
        } else {
            out.push(a.clone());
        }
    }
    (out, found)
}

/// What an edit verb is checked against under the session lock: the host's claim policy and
/// the caller's `--if-version`.
#[derive(Clone, Copy)]
struct Guard {
    policy: ClaimPolicy,
    if_version: Option<Seq>,
    turn: Option<crate::turn::Turn>,
    /// The pack verb's id when a pack's own verb runs ([`crate::store::ChangeInfo::verb`]);
    /// `None` for the kit's tools.
    verb: Option<&'static str>,
    /// The call asked for its result ([`ToolOptions::result_json`]).
    result: bool,
}

enum Stop {
    Tool(ToolError),
    /// The tool computed nothing to apply (a failed all-or-nothing patch, `--dry-run`).
    NoApply,
}

impl Session {
    /// Run a tool verb (`argv[0]` is the verb, without the doc path) on `root` through
    /// `conn`. See `crate::tools` for the verbs and `docs/SESSIONS.md` ("Tools").
    ///
    /// - **Read verbs** need read. They read the live doc as [`Session::read`] does
    ///   (recording a read base, so `write --base` from the returned version works, and
    ///   "contributors since last read"), run the tool on it under the same lock, and set
    ///   the connection's viewing range for line-ranged reads (`head`, `tail`, `view`,
    ///   `sed -n 'a,bp'`). The output carries a [`Fence`].
    /// - **Edit verbs** need edit and run through [`Session::edit_with`]: the tool computes
    ///   on the live text and the result applies as one atomic change (or nothing does).
    ///   The caret moves to the end of the last hunk.
    /// - **The pack's own verbs** ([`crate::session::Pack::verbs`], e.g. Markdown's
    ///   `replace-section`): a verb no kit tool has is looked up there and runs as an edit
    ///   verb, the same way (amendment 6). A kit verb's name always means the kit's verb.
    ///
    /// A refused tool ([`ToolError`], exit 2) or session ([`crate::session::SessionError`])
    /// applies nothing. A tool's "no" (grep found nothing, a patch failed) is not an error:
    /// it is `exit: 1` in the output.
    pub fn run_tool(
        &self,
        conn: ConnId,
        root: &str,
        argv: &[String],
        stdin: &[u8],
    ) -> Result<ToolOutput, ToolRunError> {
        self.run_tool_with(conn, root, argv, stdin, &ToolOptions::default())
    }

    /// [`Session::run_tool`] with the host's options: the claim policy for edit verbs
    /// ([`ToolOptions::policy`]; under [`ClaimPolicy::Respect`] an agent's edit touching
    /// another participant's live claim exits 5 with nothing applied, and a person is never
    /// refused). Read verbs ignore the policy. `run_tool` is this with the defaults.
    ///
    /// An App viewer sees the others by handle in everything the output carries: the
    /// fence's contributors, a `--for-edit` claim or conflict (or the refusal it carries), the
    /// hidden-cell writes' deleters, a refusal naming someone, and the attributions a grid verb
    /// prints (`cell get --json`'s author, a deleted element's "by" line). Notes are lensed
    /// where they are made.
    ///
    /// **The call's result as data** ([`ToolOptions::result_json`], or `--json` on a pack verb
    /// that doesn't take it itself, [`super::PackVerb::takes_json`]): `stdout` is the result's
    /// JSON ([`ToolOutput::result`], [`super::RESULT_SCHEMA`]) and every outcome is `Ok`: a
    /// refusal the call would return as an error is the result's `error`, with its exit, and
    /// [`ToolOutput::refusal`].
    pub fn run_tool_with(
        &self,
        conn: ConnId,
        root: &str,
        argv: &[String],
        stdin: &[u8],
        opts: &ToolOptions,
    ) -> Result<ToolOutput, ToolRunError> {
        prof!("tools.run_tool");
        let verb = self.pack_verb_for(argv);
        let (argv, flag) = take_result_flag(verb, argv);
        let opts = &ToolOptions {
            result_json: opts.result_json || flag,
            ..*opts
        };
        let out = self.run_tool_inner(conn, root, &argv, stdin, opts);
        prof!("tools.as_seen");
        let out = self.tool_output_as_seen(conn, out);
        if !opts.result_json && !planted_json_leaks() {
            return out;
        }
        // the call's result: every outcome is one object, a refusal's with its exit
        let (name, kind, args) = match verb {
            Some(v) => (
                v.name().to_owned(),
                Some(kind_word(v.kind())),
                argv.get(v.words()..).unwrap_or(&[]),
            ),
            None => (
                crate::parity::verb_form(&argv),
                super::Tool::parse(&argv).ok().map(|t| kind_word(t.kind())),
                argv.get(1..).unwrap_or(&[]),
            ),
        };
        let call = super::result::Call {
            verb: name,
            kind,
            args,
            pack: Some(self.pack()),
            dry_run: false,
        };
        Ok(with_result(&call, out, || {
            self.status().map(|s| s.version).unwrap_or_default()
        }))
    }

    fn run_tool_inner(
        &self,
        conn: ConnId,
        root: &str,
        argv: &[String],
        stdin: &[u8],
        opts: &ToolOptions,
    ) -> Result<ToolOutput, ToolRunError> {
        if let Some(v) = self.pack_verb_for(argv) {
            if v.is_structured() {
                return self.run_structured(conn, v, &argv[v.words()..], stdin, opts);
            }
        }
        let verb = crate::parity::verb_form(argv);
        if let Some(v) = argv.first().and_then(|n| self.pack_verb(n)) {
            let (if_version, args) = super::args::take_if_version(&argv[1..])?;
            let warning = match v.positional_in(&args) {
                Some(a) => self.positional_check(conn, &verb, &a, if_version, None, opts)?,
                None => None,
            };
            let edit = v.parse(&args)?;
            let name = self.key()?.path;
            let doc = name.clone();
            let guard = Guard {
                policy: opts.policy,
                turn: opts.turn,
                verb: Some(v.name()),
                if_version,
                result: opts.result_json,
            };
            let mut out = self.run_edit(conn, root, &name, guard, &verb, move |live| {
                edit(&doc, live, stdin)
            })?;
            out.warnings.extend(warning);
            if out.exit != exit::OK && out.changed.is_none() && out.refusal.is_none() {
                let first = String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .next()
                    .filter(|l| !l.trim().is_empty())
                    .map_or_else(|| format!("{verb}: nothing applied"), str::to_owned);
                let r = ErrorReport::new(&ids::PACK_VERB_NO, first).with("verb", verb.as_str());
                out.stderr_summary = format!("{} ({})", out.stderr_summary, r.id());
                out.refusal = Some(r);
            }
            return Ok(out);
        }
        let tool = Tool::parse(argv)?;
        let name = self.key()?.path;
        if tool.kind() == Kind::Edit && self.is_table() {
            return self.run_table_text_edit(conn, &tool, stdin, opts, &verb);
        }
        match tool.kind() {
            Kind::Read => {
                let ids = tool.ids();
                if ids && !self.is_table() {
                    return Err(ToolError::usage(format!(
                        "--ids shows each line's row key; {name} has no rows"
                    ))
                    .into());
                }
                let (read, out, notes, for_edit) =
                    self.read_with(conn, root, &verb, tool.for_edit(), ids, |r, text, map| {
                        let doc = ToolDoc {
                            name: &name,
                            text,
                            bytes: &r.bytes,
                        };
                        let out = tool.read(&doc, stdin).and_then(|o| match map {
                            Some(m) if ids => o.with_ids(m, text),
                            _ if ids => Err(ToolError::usage(
                                "--ids: the doc's format has no line map for its rows",
                            )),
                            _ => Ok(o),
                        });
                        let shown = out.as_ref().map_or(
                            Shown {
                                refused: true,
                                ..Shown::default()
                            },
                            |o| Shown {
                                view: o.view,
                                touched: o.touched,
                                refused: false,
                            },
                        );
                        (out, shown)
                    })?;
                let out = out?;
                let fence = Fence::new(
                    &name,
                    read.version,
                    read.contributors_since_last_read,
                    &out.stdout,
                );
                Ok(ToolOutput {
                    stdout: out.stdout,
                    stderr_summary: format!("{name} v{}", read.version),
                    exit: out.exit,
                    version: read.version,
                    changed: None,
                    fence: Some(fence),
                    notes,
                    for_edit: for_edit.map(Box::new),
                    refusal: None,
                    warnings: Warnings::default(),
                    result: None,
                })
            }
            Kind::Edit => {
                let warning = match tool.positional() {
                    Some(a) => {
                        self.positional_check(conn, &verb, &a, tool.if_version(), None, opts)?
                    }
                    None => None,
                };
                let guard = Guard {
                    policy: opts.policy,
                    turn: opts.turn,
                    verb: None,
                    if_version: tool.if_version(),
                    result: opts.result_json,
                };
                let mut out = self.run_edit(conn, root, &name, guard, &verb, |live| {
                    tool.edit(&name, live, stdin)
                })?;
                out.warnings.extend(warning);
                Ok(out)
            }
        }
    }

    /// A pack's structured verb: a read runs on a View of the live doc under the lock (a
    /// read base is recorded, as for `cat`); an edit computes its ops on the View inside
    /// [`Session::edit_ops_with`] and they apply as one change, by key, with `--if-version`,
    /// `--base` and the claim policy. `args` are the arguments after the verb's words.
    fn run_structured(
        &self,
        conn: ConnId,
        v: super::PackVerb,
        args: &[String],
        stdin: &[u8],
        opts: &ToolOptions,
    ) -> Result<ToolOutput, ToolRunError> {
        let name = self.key()?.path;
        let verb = v.name();
        if v.kind() == Kind::Read {
            let (if_version, base, args) = super::args::take_guards(args)?;
            if if_version.is_some() || base.is_some() {
                return Err(super::if_version_on_read(verb).into());
            }
            let (for_edit, args) = super::take_for_edit(&args)?;
            let f = v.parse_structured(&args)?;
            let (pack, codec) = {
                prof!("verb.pack_and_codec");
                self.pack_and_codec()?
            };
            let (read, out, notes, for_edit) =
                self.read_view_with(conn, verb, for_edit, |view, hist| {
                    let ctx = super::VerbCtx::new(view, stdin, pack.as_ref(), &codec)
                        .with_history(hist)
                        .with_json(opts.result_json);
                    let out = f(&ctx);
                    let shown = out.as_ref().ok().and_then(|o| o.shown.clone());
                    let refused = out.is_err();
                    (out, shown, refused)
                })?;
            let out = out?;
            if !out.edits.is_empty() {
                return Err(ToolError::usage(format!(
                    "{verb} is a read verb: it may not edit (a pack bug)"
                ))
                .into());
            }
            let fence = Fence::new(
                &name,
                read.version,
                read.contributors_since_last_read,
                &out.stdout,
            );
            let refusal = pack_refusal(out.pack_refusal.as_deref(), verb)
                .or_else(|| structured_refusal(pack.as_ref(), verb, out.exit, &out.stdout));
            let mut summary = format!("{name} v{}", read.version);
            if let Some(r) = &refusal {
                summary = format!("{summary} ({})", r.id());
            }
            if refusal.is_none() && out.exit == exit::OK {
                self.verb_view_time(conn, out.viewing.as_deref(), out.time.as_ref());
            }
            // the file can't be rendered at this version: the read is the doc's all the same
            let mut warnings = Warnings::default();
            warnings.extend(
                read.render_failed
                    .as_ref()
                    .map(|e| unrendered_note(&name, e)),
            );
            return Ok(ToolOutput {
                stdout: out.stdout,
                stderr_summary: summary,
                exit: out.exit,
                version: read.version,
                changed: None,
                fence: Some(fence),
                notes,
                for_edit: for_edit.map(Box::new),
                refusal,
                warnings,
                result: read_parts(out.result, opts.result_json),
            });
        }
        let mut seen = Addressed::default();
        let out = self.run_structured_edit(conn, v, args, stdin, opts, &mut seen);
        let refusal = match &out {
            Ok(o) => o.refusal.as_ref().map(|r| (r.id(), None)),
            Err(e) => Some((e.report().id(), Some(e))),
        };
        if let Some((code, err)) = refusal {
            let mut r = VerbRefused::new(conn, verb, opts.turn, code);
            r.unit = seen.unit;
            r.touched = seen.touched;
            if let Some(ToolRunError::Session(e)) = err {
                r = r.held_by(e);
            }
            self.watch_refused(r);
        }
        out
    }

    /// [`Session::run_structured`]'s edit verbs. `seen`: the unit the verb named and the
    /// elements its edits touched, for a refusal's frame on the keyed watch.
    fn run_structured_edit(
        &self,
        conn: ConnId,
        v: super::PackVerb,
        args: &[String],
        stdin: &[u8],
        opts: &ToolOptions,
        seen: &mut Addressed,
    ) -> Result<ToolOutput, ToolRunError> {
        let name = self.key()?.path;
        let verb = v.name();
        let (if_version, base, args) = super::args::take_guards(args)?;
        // positional addresses (#N, LN) count in the version named: under --base, the base's
        // table (R-1); under --if-version the live one is that version
        let at_base = v.positional_in(&args).is_some();
        let f = v.parse_structured(&args)?;
        let (pack, codec) = {
            prof!("verb.pack_and_codec");
            self.pack_and_codec()?
        };
        let mut eo = crate::session::EditOptions::new().policy(opts.policy);
        eo.if_version = if_version;
        eo.base = base;
        eo.turn = opts.turn;
        // the change records the pack verb that made it
        eo.verb = Some(v.name());
        let mut report: Option<(Vec<u8>, u8)> = None;
        let mut own: Option<&'static crate::errors::ErrorEntry> = None;
        let mut packs: Option<Box<super::PackRefusal>> = None;
        let mut parts: Option<Box<super::ResultData>> = None;
        let mut capture = super::Capture::default();
        let want = opts.result_json.then_some(&mut capture);
        let res = self.edit_ops_verb(conn, &eo, verb, at_base, want, |view, at, hist| {
            let ctx = super::VerbCtx::new(view, stdin, pack.as_ref(), &codec)
                .with_history(hist)
                .with_json(opts.result_json);
            let ctx = match at {
                Some(at) => ctx.with_positions_at(at),
                None => ctx,
            };
            let o = f(&ctx)?;
            seen.unit = o.unit;
            seen.viewing = o.viewing;
            seen.time = o.time;
            seen.touched = VerbRefused::touched_of(pack.as_ref(), &o.edits);
            report = Some((o.stdout, o.exit));
            own = o.refusal;
            packs = o.pack_refusal;
            parts = o.result;
            Ok::<_, ToolError>((o.edits, o.cells))
        });
        let (mut changed, notes) = match res {
            Ok(r) => r,
            Err(EditWithError::Compute(e)) => return Err(e.into()),
            Err(EditWithError::Session(e)) => return Err(e.into()),
        };
        // the verb's own view and playhead are the change's ([`crate::session::ViewAt`])
        if let Some(v) = changed.as_mut().and_then(|c| c.view.as_mut()) {
            if let Some(a) = seen
                .viewing
                .as_deref()
                .and_then(crate::session::view_address_ok)
            {
                v.address = Some(a);
            }
            v.time = seen.time.clone();
        }
        let (stdout, exit) = report.unwrap_or((Vec::new(), exit::OK));
        let (version, mut summary) = match &changed {
            Some(c) => (
                c.version,
                format!("edited {name} ({}) · v{}", elems_text(&c.elems), c.version),
            ),
            None => {
                prof!("verb.status");
                let v = self.status()?.version;
                (v, format!("no change to {name} · v{v}"))
            }
        };
        let refusal = match (&changed, own) {
            (Some(_), _) => None,
            // a refusal with its own id (MPC-E806, MPC-E807): its exit is the entry's
            (None, Some(entry)) => {
                let line = String::from_utf8_lossy(&stdout).trim_end().to_owned();
                Some(ErrorReport::new(entry, line).with("verb", verb))
            }
            // a pack's, by its registered id; else as its exit and text say
            (None, None) => pack_refusal(packs.as_deref(), verb)
                .or_else(|| structured_refusal(pack.as_ref(), verb, exit, &stdout)),
        };
        if let Some(r) = &refusal {
            summary = format!("{summary} ({})", r.id());
        }
        if refusal.is_none() && exit == exit::OK {
            self.verb_view_time(conn, seen.viewing.as_deref(), seen.time.as_ref());
        }
        let result = opts.result_json.then(|| {
            let mut r = parts.unwrap_or_default();
            r.capture = capture;
            r
        });
        Ok(ToolOutput {
            stdout,
            stderr_summary: summary,
            exit,
            version,
            changed,
            fence: None,
            notes,
            for_edit: None,
            refusal,
            warnings: Warnings::default(),
            result,
        })
    }

    /// A text edit verb on a table (contract §3.2, §2.9): it runs on the doc's rendering
    /// (the pack's encoding of the live view) under the session lock; its result is
    /// reconciled into grid ops by key against that view ([`crate::session::Pack::reconcile`])
    /// and they apply as one change through [`Session::edit_ops_with`] (`--if-version`, the
    /// claim policy, notes). A result that isn't valid in the doc's format is exit 2 with the
    /// pack's reason, and nothing applies.
    fn run_table_text_edit(
        &self,
        conn: ConnId,
        tool: &Tool,
        stdin: &[u8],
        opts: &ToolOptions,
        verb: &str,
    ) -> Result<ToolOutput, ToolRunError> {
        let name = self.key()?.path;
        let (pack, codec) = self.pack_and_codec()?;
        let mut eo = crate::session::EditOptions::new().policy(opts.policy);
        eo.if_version = tool.if_version();
        eo.turn = opts.turn;
        let mut report: Option<EditOutput> = None;
        let mut applied = true;
        let mut capture = super::Capture::default();
        let want = opts.result_json.then_some(&mut capture);
        let res = self.edit_ops_verb(conn, &eo, verb, false, want, |view, _, _| {
            let bytes = pack
                .encode(&view.content(), &codec)
                .map_err(|e| ToolError::usage(format!("the doc can't be rendered: {}", e.0)))?;
            let text = String::from_utf8(bytes)
                .map_err(|_| ToolError::usage("the doc's rendering is not UTF-8"))?;
            let mut o = tool.edit(&name, &text, stdin)?;
            let new = o.text.take();
            report = Some(o);
            let Some(new) = new else {
                applied = false;
                return Ok((Vec::new(), None));
            };
            if new == text {
                return Ok((Vec::new(), None));
            }
            let rec = pack.reconcile(view, new.as_bytes(), &codec).map_err(|d| {
                let way_forward = if d.code == "mixed_line_endings" {
                    format!("; {}", tool.mixed_endings_way_forward())
                } else {
                    String::new()
                };
                ToolError::usage(format!(
                    "the result is not a valid table in the doc's format: {} ({}); nothing applied{way_forward}",
                    d.message, d.code
                ))
            })?;
            Ok::<_, ToolError>((rec.edits, None))
        });
        let (changed, notes) = match res {
            Ok(r) => r,
            Err(EditWithError::Compute(e)) => return Err(e.into()),
            Err(EditWithError::Session(e)) => return Err(e.into()),
        };
        let mut report = report.unwrap_or(EditOutput {
            text: None,
            stdout: Vec::new(),
            exit: exit::OK,
            refusal: None,
        });
        let refusal = report.refusal.take().filter(|_| report.exit != exit::OK);
        let (version, summary) = match &changed {
            Some(c) => (
                c.version,
                format!("edited {name} ({}) · v{}", elems_text(&c.elems), c.version),
            ),
            None => {
                let v = self.status()?.version;
                let what = if applied {
                    "no change to"
                } else {
                    "nothing applied to"
                };
                (v, format!("{what} {name} · v{v}"))
            }
        };
        let summary = match &refusal {
            Some(r) => format!("{summary} ({})", r.id()),
            None => summary,
        };
        let result = opts.result_json.then(|| {
            Box::new(super::ResultData {
                capture,
                ..Default::default()
            })
        });
        Ok(ToolOutput {
            stdout: report.stdout,
            stderr_summary: summary,
            exit: report.exit,
            version,
            changed,
            fence: None,
            notes,
            for_edit: None,
            refusal,
            warnings: Warnings::default(),
            result,
        })
    }

    /// An edit verb (the kit's or a pack's): `f` computes on the live text inside
    /// `edit_with`, and its text applies as one change (`None`: nothing applies).
    fn run_edit(
        &self,
        conn: ConnId,
        root: &str,
        name: &str,
        guard: Guard,
        verb: &str,
        f: impl FnOnce(&str) -> Result<EditOutput, ToolError>,
    ) -> Result<ToolOutput, ToolRunError> {
        let mut report: Option<EditOutput> = None;
        let mut base: Option<Seq> = None;
        let res = self.edit_with_impl(
            conn,
            root,
            guard.policy,
            guard.if_version,
            Some(verb),
            None,
            guard.turn,
            guard.verb,
            guard.result.then_some(&mut base),
            false,
            |live| {
                let mut o = f(live).map_err(Stop::Tool)?;
                let text = o.text.take();
                report = Some(o);
                text.ok_or(Stop::NoApply)
            },
        );
        let (changed, notes, applied) = match res {
            Ok((c, n)) => (c, n, true),
            Err(EditWithError::Compute(Stop::NoApply)) => (None, Notes::default(), false),
            Err(EditWithError::Compute(Stop::Tool(e))) => return Err(e.into()),
            Err(EditWithError::Session(e)) => return Err(e.into()),
        };
        let mut report = report.unwrap_or(EditOutput {
            text: None,
            stdout: Vec::new(),
            exit: exit::OK,
            refusal: None,
        });
        let refusal = report.refusal.take().filter(|_| report.exit != exit::OK);
        let (version, mut summary) = match &changed {
            Some(c) => (c.version, edited(name, c)),
            None => {
                let v = self.status()?.version;
                let what = if applied {
                    "no change to"
                } else {
                    "nothing applied to"
                };
                (v, format!("{what} {name} · v{v}"))
            }
        };
        if let Some(r) = &refusal {
            summary = format!("{summary} ({})", r.id());
        }
        let result = guard.result.then(|| {
            Box::new(super::ResultData {
                capture: super::Capture {
                    base,
                    ..Default::default()
                },
                ..Default::default()
            })
        });
        Ok(ToolOutput {
            stdout: report.stdout,
            stderr_summary: summary,
            exit: report.exit,
            version,
            changed,
            fence: None,
            notes,
            for_edit: None,
            refusal,
            warnings: Warnings::default(),
            result,
        })
    }

    /// The version check for an edit with a positional `address`: a person's, or one naming its version
    /// (`if_version`, `base`), goes ahead; an agent's with neither is refused
    /// ([`PositionalMode::Refuse`]) or goes ahead with a warning ([`PositionalMode::Warn`]).
    fn positional_check(
        &self,
        conn: ConnId,
        verb: &str,
        address: &str,
        if_version: Option<Seq>,
        base: Option<Seq>,
        opts: &ToolOptions,
    ) -> Result<Option<String>, ToolError> {
        if if_version.is_some() || base.is_some() || !self.is_agent(conn) {
            return Ok(None);
        }
        match opts.positional {
            PositionalMode::Refuse => Err(positional_refusal(verb, address)),
            PositionalMode::Warn => Ok(Some(positional_note(address))),
        }
    }
}

/// `read` or `edit`.
fn kind_word(k: Kind) -> &'static str {
    match k {
        Kind::Read => "read",
        Kind::Edit => "edit",
    }
}

/// `out` with its result built and written as its stdout (one line of JSON): an error becomes
/// an output with its exit, its report as the refusal, and `version` (the doc's version now).
pub(crate) fn with_result(
    call: &super::result::Call<'_>,
    out: Result<ToolOutput, ToolRunError>,
    version: impl FnOnce() -> Seq,
) -> ToolOutput {
    let (mut o, err) = match out {
        Ok(o) => (o, false),
        Err(e) => {
            let r = crate::errors::Refusal::report(&e);
            (
                ToolOutput {
                    stdout: Vec::new(),
                    stderr_summary: r.plain(),
                    exit: e.exit(),
                    version: version(),
                    changed: None,
                    fence: None,
                    notes: Notes::default(),
                    for_edit: None,
                    refusal: Some(r),
                    warnings: Warnings::default(),
                    result: None,
                },
                true,
            )
        }
    };
    let v = super::result::value(call, &o, err);
    o.stdout = format!("{}\n", v.to_json()).into_bytes();
    // the fence wraps text a host prints; the result is data
    o.fence = None;
    o.result.get_or_insert_with(Box::default).value = Some(v);
    o
}

/// Whether a pack's refusals are planted as dropped (test-only): neither its registered entry
/// nor the text form makes a report.
fn planted_refusal_dropped() -> bool {
    plant_on!(
        crate::differential::ergo_mutant() == Some(crate::differential::ErgoMutant::RefusalDropped)
    )
}

/// The report of a pack's refusal by its registered id ([`super::StructOutput::refused`]).
fn pack_refusal(r: Option<&super::PackRefusal>, verb: &str) -> Option<ErrorReport> {
    if planted_refusal_dropped() {
        return None;
    }
    r.map(|r| r.report(verb))
}

/// The refusal a structured verb's "no" is (the grid verbs' exits, CSV contract §3.3):
/// exit 4 (an unknown or deleted row, column or cell) is `MPC-E805 no_element`, exit 1 the
/// pack verb's "no" (`MPC-E127`); its first stdout line is the message. Exit 2 is a pack's
/// refusal when stdout says so in the text form ([`text_refusal`]); otherwise it, and exit 0,
/// are none (a usage error is already a [`ToolError`]).
fn structured_refusal(
    pack: &dyn crate::session::Pack,
    verb: &str,
    code: u8,
    stdout: &[u8],
) -> Option<ErrorReport> {
    let entry = match code {
        exit::NOT_FOUND => &ids::NO_ELEMENT,
        exit::NO => &ids::PACK_VERB_NO,
        exit::USAGE => return text_refusal(pack, verb, code, stdout),
        _ => return None,
    };
    let first = String::from_utf8_lossy(stdout)
        .lines()
        .next()
        .filter(|l| !l.trim().is_empty())
        .map_or_else(|| format!("{verb}: nothing applied"), str::to_owned);
    Some(
        ErrorReport::new(entry, first.clone())
            .with("verb", verb)
            .with("line", first),
    )
}

/// **The stop-gap for a pack's refusal in text**: stdout's first line is
/// `refused: <code>: <why>` (a code of lowercase letters, digits and `_`), its next line may be
/// `next: <next>`. The report is the pack's entry named `<code>` when it registers one with this
/// exit ([`crate::session::Pack::errors`]), else `MPC-E823 pack_refused`; the message is
/// `<why>`, the details `code`, `next` (when there is one) and `verb`. Anything else is none.
fn text_refusal(
    pack: &dyn crate::session::Pack,
    verb: &str,
    code: u8,
    stdout: &[u8],
) -> Option<ErrorReport> {
    if planted_refusal_dropped() {
        return None;
    }
    let text = std::str::from_utf8(stdout).ok()?;
    let mut lines = text.lines();
    let (name, why) = lines.next()?.strip_prefix("refused: ")?.split_once(": ")?;
    let ok = !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if !ok {
        return None;
    }
    let next = lines.next().and_then(|l| l.strip_prefix("next: "));
    let entry = pack
        .errors()
        .iter()
        .find(|e| e.name == name && e.exit == code)
        .unwrap_or(&ids::PACK_REFUSED);
    let mut r = ErrorReport::new(entry, why).with("code", name);
    if let Some(n) = next {
        r = r.with("next", n);
    }
    Some(r.with("verb", verb))
}

/// A structured change's counts, one clause per root: `rows +1 −0 ~2, cells set 3`.
pub(crate) fn elems_text(elems: &[crate::store::ElemCounts]) -> String {
    let mut parts = Vec::new();
    for e in elems.iter().filter(|e| !e.is_empty()) {
        let mut p = Vec::new();
        if e.inserted > 0 {
            p.push(format!("+{}", e.inserted));
        }
        if e.deleted > 0 {
            p.push(format!("−{}", e.deleted));
        }
        if e.moved > 0 {
            p.push(format!("moved {}", e.moved));
        }
        if e.restored > 0 {
            p.push(format!("restored {}", e.restored));
        }
        if e.set > 0 {
            p.push(format!("set {}", e.set));
        }
        if e.dropped > 0 {
            p.push(format!("dropped {}", e.dropped));
        }
        parts.push(format!("{} {}", e.root, p.join(" ")));
    }
    if parts.is_empty() {
        "no element changed".to_owned()
    } else {
        parts.join(", ")
    }
}

fn edited(name: &str, c: &EditResult) -> String {
    let first = c.changed.iter().map(|r| r.first).min().unwrap_or(1);
    let last = c.changed.iter().map(|r| r.last).max().unwrap_or(first);
    let lines = if first == last {
        format!("line {first}")
    } else {
        format!("lines {first}–{last}")
    };
    format!(
        "edited {name} {lines} (+{} −{}) · v{}",
        c.lines_added, c.lines_removed, c.version
    )
}
