//! `apply` (prd-agent-templates-v1 §3): one function, idempotent.
//!
//! Every step looks first and writes only what's missing. Nothing the
//! agent has (its ROLE.md, a note, a layer, a skill, a heartbeat, its tool)
//! is ever replaced. A dry run walks the same steps and writes nothing, so
//! its rows are the daemon's own truth for the review screen.
//!
//! Row statuses: `write` (dry run: would write), `done` (written), `skip`
//! (already there), `yours` (the agent's own file, kept). Permission rows
//! (the permissions step, T3, [`super::permissions`]): `grant` (dry run:
//! would turn on), `done` (turned on), `card` (asked of a person on a
//! permission card), `refused` (with a `hint`: who can turn it on, and
//! how), `skip` (already on), `declined` (unticked at hire), and `suggest`
//! (no decision here: the door grants its own set).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Serialize;

use super::super::converge::{self, ConvergeAuthority, ConvergeRequest};
use super::super::steps;
use super::super::{HireCaller, HireError};
use super::format::{is_heading, sha256_text, Fills, Question, Template};
use super::lock::{self, TemplateLock, LOCK_REL};
use super::render::render;

/// `apply`'s input. [`ApplyRequest::new`] fills the defaults.
#[derive(Debug, Clone, Default)]
pub struct ApplyRequest {
    /// Template id or alias (`writer`, `worker`, `kessel`).
    pub template: String,
    /// Declared `[params]` (`about`); `person` overrides the hirer's name.
    pub params: BTreeMap<String, String>,
    /// Answers to the template's `[[questions]]`, by question id. The
    /// agent asks its person the ones left out on its first start.
    pub answers: BTreeMap<String, String>,
    /// The folder. `None`: `<hire root>/<handle>`.
    pub path: Option<String>,
    /// Display name; the handle seed when `handle` is unset.
    pub name: Option<String>,
    /// Folder / handle seed (`kessel`).
    pub handle: Option<String>,
    /// Preset id. `None`: the template's `[agent] tool` (when not `default`).
    pub tool: Option<String>,
    pub model: Option<String>,
    pub dry_run: bool,
    /// The hire door's other fields (CLI `k2 agent hire`).
    pub db_access: Option<String>,
    pub no_wiki: bool,
    pub no_agents_md: bool,
    pub fanout: bool,
    /// The new folder does not become a git repository (`--no-git`, the
    /// sheet's box unticked). Default: it does ([`crate::hire::git_init`]).
    pub no_git: bool,
    /// Suggested permissions the person unticked on the Review step (action
    /// ids, or `permission-cards`). Empty: every suggestion is decided.
    pub declined: Vec<String>,
    /// Suggestions a person names again on a re-apply, past a decline
    /// recorded at an earlier hire (`--allow`).
    pub allowed: Vec<String>,
    /// The door grants its own starter set (the first-run routes): the
    /// permission rows stay `suggest` and nothing is granted here.
    pub permissions_by_door: bool,
}

impl ApplyRequest {
    pub fn new(template: &str) -> Self {
        Self { template: template.to_string(), ..Default::default() }
    }
}

/// One step's line in the plan / report.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Row {
    pub step: &'static str,
    pub target: String,
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// A refused permission: who can turn it on, and how.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

fn row(step: &'static str, target: impl Into<String>, status: &'static str, reason: Option<&str>) -> Row {
    Row { step, target: target.into(), status, reason: reason.map(str::to_string), hint: None }
}

/// The `git` row (0.46.19) from the converge step's report: `write` (dry
/// run: would make the repo), `done`, or `skip` with why.
fn git_row(path: &str, step: &converge::StepReport) -> Row {
    let status = match step.status {
        "pending" => "write",
        "done" => "done",
        _ => "skip",
    };
    // The review says it in words ("left off" for the sheet's unticked box).
    let reason = match (status, step.reason.as_deref()) {
        ("skip", Some(crate::hire::git_init::NO_GIT)) => Some("left off"),
        ("skip", r) => r,
        _ => None,
    };
    row("git", path, status, reason)
}

/// The permissions part (T3, [`super::permissions`]).
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PermissionPlan {
    /// The template turns on "Can ask for permission cards".
    pub cards: bool,
    pub suggested: Vec<String>,
    /// On for this agent through its template, this apply or an earlier
    /// one (a dry run: what this apply would turn on).
    pub granted: Vec<String>,
    /// Asked of a person on a card, this apply or an earlier one (a dry
    /// run: what this apply would ask).
    pub carded: Vec<String>,
    /// Cards waiting for the agent's first start (it has no Thread yet).
    pub cards_pending: Vec<String>,
    /// Couldn't be given or asked for: each with who can turn it on.
    pub refused: Vec<super::permissions::Refusal>,
    /// Unticked at hire.
    pub declined: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TemplateRef {
    pub id: String,
    pub version: u32,
    pub hash: String,
    pub kind: &'static str,
    pub name: String,
    pub origin: &'static str,
    pub author: String,
}

impl TemplateRef {
    pub fn of(t: &Template) -> Self {
        Self {
            id: t.meta.id.clone(),
            version: t.meta.version,
            hash: t.hash.clone(),
            kind: t.meta.kind.as_str(),
            name: super::shown_name(t),
            origin: t.origin.as_str(),
            author: t.meta.author.clone(),
        }
    }
}

/// One `[[questions]]` entry after apply: was it answered at hire?
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct QuestionState {
    pub id: String,
    pub ask: String,
    pub fills: String,
    pub answered: bool,
}

/// The template's own steps on one workspace.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceOutcome {
    pub template: TemplateRef,
    pub rows: Vec<Row>,
    pub changed: bool,
    /// ROLE.md was written by this call (`write-persona: done`).
    pub wrote_role: bool,
    /// The rendered charter (the K2:MANAGED block's body): the review's
    /// preview.
    pub charter: String,
    pub permissions: PermissionPlan,
    /// The rendered `[hello] brief`, only on the first create (the door
    /// launches the agent and delivers it).
    pub hello: Option<String>,
    /// The template's questions, each marked answered or still open.
    pub questions: Vec<QuestionState>,
}

/// What [`apply`] returns.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyReport {
    pub path: String,
    /// Empty in a dry run of a new folder.
    pub workspace_id: String,
    pub handle: String,
    pub name: String,
    /// Registered by this call (a dry run: would be).
    pub created: bool,
    pub changed: bool,
    pub dry_run: bool,
    pub template: TemplateRef,
    /// The converge steps (`create-dir`, `register-workspace`,
    /// `write-persona`, …), as `/cli/agents/hire` reports them.
    pub steps: Vec<converge::StepReport>,
    /// The template's rows (folder and register first).
    pub rows: Vec<Row>,
    pub charter: String,
    pub permissions: PermissionPlan,
    pub hello: Option<String>,
    /// The template's questions: answered at hire, or open (the agent
    /// asks its person on its first start).
    pub questions: Vec<QuestionState>,
}

impl ApplyReport {
    pub fn to_json(&self) -> serde_json::Value {
        let mut v = serde_json::to_value(self).unwrap_or_default();
        v["ok"] = serde_json::json!(true);
        v
    }
}

/// The input to [`workspace_steps`].
pub struct StepInput<'a> {
    pub tpl: &'a Template,
    /// From [`super::bind_params`] (declared params + `person`).
    pub vars: &'a BTreeMap<String, String>,
    /// From [`super::bind_answers`] (question id → answer).
    pub answers: &'a BTreeMap<String, String>,
    pub path: &'a str,
    pub caller: &'a HireCaller,
    /// `{{name}}` and the ROLE.md heading.
    pub display_name: String,
    /// This call registered the workspace (the hello goes out once).
    pub created: bool,
    /// False only in a dry run of a folder that isn't a workspace yet.
    pub registered: bool,
    pub dry_run: bool,
    pub no_wiki: bool,
    /// The hirer picked a tool / model: the template's suggestion stays out.
    pub tool_chosen: bool,
    pub model_chosen: bool,
    /// Suggested permissions the person unticked ([`ApplyRequest::declined`]).
    pub declined: &'a [String],
    /// [`ApplyRequest::allowed`].
    pub allowed: &'a [String],
    /// [`ApplyRequest::permissions_by_door`].
    pub permissions_by_door: bool,
}

/// One template per agent: a lock naming another id is a conflict.
pub fn check_lock(path: &str, tpl: &Template) -> Result<Option<TemplateLock>, HireError> {
    let l = lock::read(path)?;
    if let Some(l) = l.as_ref() {
        if l.id != tpl.meta.id {
            return Err(HireError::new(
                409,
                "template_conflict",
                format!(
                    "{path} was made from the '{}' template; an agent has one template (switching templates is not built yet)",
                    l.id
                ),
            ));
        }
    }
    Ok(l)
}

fn agent_type_for(role: &str) -> &'static str {
    // AT12: the lead keeps today's manager type; the rest are templates.
    if role == "lead" || role == "manager" { "manager" } else { "agent-template" }
}

/// Where this apply puts each hire answer, and what stays open.
#[derive(Debug, Default)]
pub struct AnswerPlan<'a> {
    /// `fills = "role"` (and wiki answers whose note this apply won't
    /// write): the "What I know about my work" section.
    pub role: Vec<(&'a Question, &'a str)>,
    /// Note file id → `(heading, answer)` in question order.
    pub wiki: BTreeMap<String, Vec<(Option<String>, &'a str)>>,
    /// Unanswered questions, in order.
    pub open: Vec<&'a Question>,
    /// Who answered, for the ROLE.md line (`None`: whoever hired you).
    pub by_agent: Option<String>,
}

impl<'a> AnswerPlan<'a> {
    /// `notes_written`: the note file ids this apply writes. An answer for
    /// a note it doesn't write (present already, or `--no-wiki`) goes into
    /// ROLE.md instead, so no answer is lost.
    pub fn new(tpl: &'a Template, answers: &'a BTreeMap<String, String>, notes_written: &BTreeSet<String>) -> Self {
        let mut plan = AnswerPlan::default();
        for q in &tpl.meta.questions {
            let Some(a) = answers.get(&q.id).map(String::as_str) else {
                plan.open.push(q);
                continue;
            };
            match Fills::parse(&q.fills) {
                Ok(Fills::Wiki(note, heading)) if notes_written.contains(&note) => {
                    plan.wiki.entry(note).or_default().push((heading, a));
                }
                _ => plan.role.push((q, a)),
            }
        }
        plan
    }

    /// `{{open_questions}}`: the open asks on one line (empty: none open).
    pub fn open_line(&self) -> String {
        self.open.iter().map(|q| format!("\"{}\"", q.ask.trim())).collect::<Vec<_>>().join("; ")
    }

    pub fn states(&self, tpl: &Template) -> Vec<QuestionState> {
        tpl.meta
            .questions
            .iter()
            .map(|q| QuestionState {
                id: q.id.clone(),
                ask: q.ask.clone(),
                fills: q.fills.clone(),
                answered: !self.open.iter().any(|o| o.id == q.id),
            })
            .collect()
    }
}

/// An answer as a list item's body: later lines indented under it.
fn list_body(a: &str) -> String {
    a.lines().map(str::trim_end).collect::<Vec<_>>().join("\n  ")
}

/// Put each answer under its heading in a starter note (after any text
/// already there), or at the end when the heading is missing or unnamed.
pub fn fill_note(text: &str, entries: &[(Option<String>, &str)]) -> String {
    if entries.is_empty() {
        return text.to_string();
    }
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    for (heading, answer) in entries {
        let body: Vec<String> = answer.lines().map(|l| l.trim_end().to_string()).collect();
        let at_heading = heading.as_deref().and_then(|h| lines.iter().position(|l| is_heading(l, h)));
        let (start, end) = match at_heading {
            Some(i) => (i + 1, lines[i + 1..].iter().position(|l| l.starts_with('#')).map_or(lines.len(), |k| i + 1 + k)),
            None => (0, lines.len()),
        };
        let mut at = end;
        while at > start && lines[at - 1].trim().is_empty() {
            at -= 1;
        }
        let mut insert = vec![String::new()];
        insert.extend(body);
        if at < lines.len() && !lines[at].trim().is_empty() {
            insert.push(String::new());
        }
        drop(lines.splice(at..at, insert));
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// The K2:MANAGED block's body: the charter, what the hire answered, the
/// first-conversation block (templates with questions), then the shared
/// block.
pub fn charter(tpl: &Template, vars: &BTreeMap<String, String>, plan: &AnswerPlan<'_>) -> String {
    charter_with(tpl, vars, plan, &super::render::brand_values())
}

/// [`charter`] with the shared blocks in `brand`'s names (tests render
/// another brand's with it).
pub(crate) fn charter_with(tpl: &Template, vars: &BTreeMap<String, String>, plan: &AnswerPlan<'_>, brand: &[(&'static str, String)]) -> String {
    let mut out = render(tpl.role_md(), vars).trim_end().to_string();
    out.push('\n');
    // The shared blocks are this product's own text: they always get the
    // brand's names, whoever wrote the template.
    let mut ours = vars.clone();
    for (k, v) in brand {
        ours.insert(k.to_string(), v.clone());
    }
    if !plan.role.is_empty() {
        out.push_str("\n## What I know about my work\n\n");
        match plan.by_agent.as_deref() {
            Some(a) => out.push_str(&format!(
                "Answered when you were hired, by {a} (the agent that hired you). Check anything that looks off with your person.\n\n"
            )),
            None => out.push_str("Answered when you were hired. If an answer says it's unsure, check it with your person.\n\n"),
        }
        for (q, a) in &plan.role {
            out.push_str(&format!("- **{}** {}\n", q.ask.trim(), list_body(a)));
        }
    }
    if !tpl.meta.questions.is_empty() {
        out.push('\n');
        out.push_str(render(super::AGENT_TEMPLATE_FIRST_CONVERSATION, &ours).trim_end());
        out.push('\n');
        if !plan.wiki.is_empty() {
            let links: Vec<String> = plan.wiki.keys().map(|n| format!("[[{}]]", n.trim_end_matches(".md"))).collect();
            out.push_str(&format!("\nAnswered at hire, in your wiki: {}.\n", links.join(", ")));
        }
        if plan.open.is_empty() {
            out.push_str("\nStill open from your hire: nothing. Every question was answered.\n");
        } else {
            out.push_str("\nStill open from your hire:\n\n");
            for q in &plan.open {
                out.push_str(&format!("- {}\n", q.ask.trim()));
            }
        }
    }
    if tpl.meta.shared_block {
        out.push('\n');
        out.push_str(render(super::AGENT_TEMPLATE_SHARED_BLOCK, &ours).trim_end());
        out.push('\n');
    }
    out
}

/// The line under "## Your notes" in a ROLE.md: what the person writes
/// below it is theirs. It names no product, so a person sees the same line
/// in every brand's build.
pub(crate) const ROLE_YOURS_LINE: &str =
    "_Yours: what you write below this line is never changed._";

/// The line ROLE.md files were written with before [`ROLE_YOURS_LINE`]. It
/// stays in those files (it sits in the person's part, which is never
/// rewritten) and is still read as the same line, in every brand.
pub(crate) const ROLE_YOURS_LINE_OLD: &str = "_Yours: K2 never changes anything below this line._";

/// The ROLE.md body under the generated frontmatter.
pub(crate) fn role_body(display_name: &str, charter: &str) -> String {
    format!(
        "# Persona — {display_name}\n\n{}\n{charter}{}\n\n## Your notes\n\n{ROLE_YOURS_LINE}\n",
        crate::skills::version::SKILL_BEGIN_MARKER,
        crate::skills::version::SKILL_END_MARKER,
    )
}

fn exists(path: &str, rel: &str) -> bool {
    Path::new(path).join(rel).exists()
}

/// The template's own steps on a workspace (converge has made and
/// registered it, unless this is a dry run of a new folder).
pub fn workspace_steps(inp: &StepInput<'_>) -> Result<WorkspaceOutcome, HireError> {
    let t = inp.tpl;
    let dry = inp.dry_run;
    let wrote: &'static str = if dry { "write" } else { "done" };
    let prev = check_lock(inp.path, t)?;
    let mut files: BTreeMap<String, String> = prev.as_ref().map(|l| l.files.clone()).unwrap_or_default();
    let mut rows = Vec::new();
    let mut vars = inp.vars.clone();
    vars.insert("name".into(), inp.display_name.clone());
    vars.entry("person".into()).or_insert_with(|| super::person_for(inp.caller));
    if t.origin == super::format::Origin::Builtin {
        super::render::put_brand(&mut vars);
    }

    // Hire answers: into the starter notes this apply writes, the rest
    // into ROLE.md; the open ones go to the first conversation.
    let notes_written: BTreeSet<String> = if inp.no_wiki {
        BTreeSet::new()
    } else {
        t.wiki_notes().into_iter().map(|(id, _)| id).filter(|id| !exists(inp.path, &format!(".k2/wiki/{id}"))).collect()
    };
    let mut plan = AnswerPlan::new(t, inp.answers, &notes_written);
    if !plan.role.is_empty() {
        plan.by_agent = hirer_agent_name(inp.caller);
    }
    vars.insert("open_questions".into(), plan.open_line());

    // ROLE.md: written only when the agent has none.
    let charter = charter(t, &vars, &plan);
    let role_rel = ".k2/agent/ROLE.md";
    let agent_dir = crate::workspace::agent_identity::workspace_agent_path(inp.path);
    let mut wrote_role = false;
    if crate::workspace::agent_identity::persona_present_in(&agent_dir) {
        if files.contains_key(role_rel) {
            rows.push(row("role", role_rel, "skip", Some("written by this template")));
        } else {
            rows.push(row("role", role_rel, "yours", Some("the agent's own ROLE.md; kept")));
        }
    } else {
        if !dry {
            let role = t.role();
            crate::workspace::agent::create(
                inp.path.to_string(),
                steps::technical_agent_name(inp.path),
                role.clone(),
                Some(role_body(&inp.display_name, &charter)),
                Some(agent_type_for(&role).to_string()),
            )
            .map_err(|e| HireError::internal(format!("persona: {e}")))?;
            files.insert(role_rel.into(), sha256_text(&charter));
            wrote_role = true;
        }
        rows.push(row("role", role_rel, wrote, None));
    }

    // Wiki starters: only the missing ones (AT3).
    let mut written_notes: Vec<String> = Vec::new();
    let mut owed_index: Vec<String> = Vec::new();
    for (id, body) in t.wiki_notes() {
        let rel = format!(".k2/wiki/{id}");
        if inp.no_wiki {
            rows.push(row("wiki", rel, "skip", Some("--no-wiki")));
            continue;
        }
        if exists(inp.path, &rel) {
            rows.push(row("wiki", rel, "skip", Some("present")));
            continue;
        }
        let text = fill_note(&render(body, &vars), plan.wiki.get(&id).map(Vec::as_slice).unwrap_or_default());
        if !dry {
            crate::wiki::write_note_as(Path::new(inp.path), &id, &text, crate::wiki::NoteWriter::Template).map_err(HireError::usage)?;
            files.insert(rel.clone(), sha256_text(&text));
        }
        written_notes.push(id.trim_end_matches(".md").to_string());
        rows.push(row("wiki", rel, wrote, None));
    }
    if !written_notes.is_empty() {
        let idx_rel = ".k2/wiki/_Index.md";
        // Only a missing index or the untouched seed is written; one that
        // can't be safely read (a symlink, not UTF-8, unreadable) is left as
        // it is, and the lock owes its lines to a later pass.
        let wiki = crate::wiki::TemplateWiki::of(Path::new(inp.path));
        // A dry run of a new folder has no wiki yet: as if none.
        let current = if dry && !Path::new(inp.path).exists() {
            super::upgrade::IndexRead::Missing
        } else {
            super::upgrade::read_index(&wiki)
        };
        let untouched = match &current {
            super::upgrade::IndexRead::Missing => true,
            super::upgrade::IndexRead::Text(c) => c == crate::wiki::SEED_INDEX_MD,
            super::upgrade::IndexRead::Leave(_) => false,
        };
        if let super::upgrade::IndexRead::Leave(why) = &current {
            owed_index.extend(written_notes.iter().map(|n| format!("{n}.md")));
            let reason = format!("left as it is: {why}; the lines are added once it can be read");
            rows.push(row("wiki-index", idx_rel, "skip", Some(reason.as_str())));
        } else if untouched {
            if !dry {
                let links = written_notes.iter().map(|n| format!("[[{n}]]")).collect::<Vec<_>>().join(" · ");
                let text = format!("{}- From the {} template: {links}\n", crate::wiki::SEED_INDEX_MD, super::shown_name(t));
                let w = wiki.as_ref().map_err(|e| HireError::internal(format!("{idx_rel}: {e}")))?;
                super::upgrade::write_index(w, &current, &text).map_err(|e| HireError::internal(format!("{idx_rel}: {e}")))?;
                files.insert(idx_rel.into(), sha256_text(&text));
            }
            rows.push(row("wiki-index", idx_rel, wrote, None));
        } else {
            rows.push(row("wiki-index", idx_rel, "skip", Some("edited by the agent; left alone")));
        }
    }

    // Catalog layers: a duplicate is a no-op.
    let stacked: Vec<(String, String)> = if inp.registered {
        crate::workspace::context_layers::list_layers(inp.path)
            .map_err(steps::ctx_err)?
            .into_iter()
            .map(|l| (l.source, l.path))
            .collect()
    } else {
        Vec::new()
    };
    for id in &t.meta.context.catalog {
        let e = crate::workspace::context_layers::resolve_catalog_entry(id).map_err(steps::ctx_err)?;
        if stacked.iter().any(|(s, p)| *s == e.source || *p == e.path) {
            rows.push(row("catalog", id.clone(), "skip", Some("stacked")));
            continue;
        }
        if dry {
            rows.push(row("catalog", id.clone(), "write", None));
            continue;
        }
        let added = steps::add_context(inp.path, std::slice::from_ref(id))?;
        rows.push(row("catalog", id.clone(), if added { "done" } else { "skip" }, (!added).then_some("stacked")));
    }
    // AT10: a static pack the template stacked is K2's text while the agent
    // leaves it alone, so the upgrade can refresh it by checksum.
    if !dry {
        for id in &t.meta.context.catalog {
            let Ok(e) = crate::workspace::context_layers::resolve_catalog_entry(id) else { continue };
            let Some(body) = crate::workspace::context_layers::static_pack_body(&e.source) else { continue };
            if !files.contains_key(&e.path) && std::fs::read_to_string(Path::new(inp.path).join(&e.path)).is_ok_and(|t| t == body) {
                files.insert(e.path.clone(), sha256_text(body));
            }
        }
    }

    // The template's own layers: written only if missing (AT2).
    for (label, md) in t.layers() {
        let rel = format!(".k2/context/{label}.md");
        if exists(inp.path, &rel) {
            rows.push(row("layer", rel, "skip", Some("present")));
            continue;
        }
        let text = render(md, &vars);
        if !dry {
            steps::add_inline_layer(inp.path, &label, &text)?;
            files.insert(rel.clone(), sha256_text(&text));
        }
        rows.push(row("layer", rel, wrote, None));
    }

    // Skills: an existing name is skipped (AT21).
    for (name, body) in t.skills() {
        let dir = crate::workspace::agent_identity::skill_dir(inp.path, &name);
        let rel = dir
            .strip_prefix(inp.path)
            .map(|p| format!("{}/SKILL.md", p.to_string_lossy()))
            .unwrap_or_else(|_| format!(".k2/skills/{name}/SKILL.md"));
        if dir.exists() {
            rows.push(row("skill", name, "skip", Some("a skill with this name exists")));
            continue;
        }
        let text = render(body, &vars);
        if !dry {
            steps::write_skills(inp.path, &[super::super::recipe::SkillIn { name: name.clone(), body: text.clone() }])?;
            files.insert(rel, sha256_text(&text));
        }
        rows.push(row("skill", name, wrote, None));
    }

    // Heartbeats: an existing name is skipped (AT20).
    let have: Vec<String> = if inp.registered {
        crate::heartbeats::k2_heartbeat_list(inp.path.to_string())
            .map_err(|e| HireError::internal(format!("heartbeats: {e}")))?
            .into_iter()
            .map(|h| h.name)
            .collect()
    } else {
        Vec::new()
    };
    for hb in &t.meta.heartbeats {
        if have.contains(&hb.name) {
            rows.push(row("heartbeat", hb.name.clone(), "skip", Some("a heartbeat with this name exists")));
            continue;
        }
        if !dry {
            let mut hb = hb.clone();
            hb.instructions = hb.instructions.as_deref().map(|i| render(i, &vars));
            steps::add_heartbeats(inp.path, &[hb])?;
        }
        rows.push(row("heartbeat", hb.name.clone(), wrote, None));
    }

    // Tool and model: the template's suggestion only when the hirer chose
    // none and the workspace has none (AT15).
    for (step, field, chosen, want) in [
        ("tool", "default_agent", inp.tool_chosen, t.meta.agent.tool.as_deref()),
        ("model", "default_model", inp.model_chosen, t.meta.agent.model.as_deref()),
    ] {
        let want = want.map(str::trim).filter(|s| !s.is_empty() && *s != "default");
        let Some(want) = want else {
            if step == "tool" && !chosen {
                rows.push(row(step, "default", "skip", Some("the server default")));
            }
            continue;
        };
        if chosen {
            rows.push(row(step, want, "skip", Some("the hirer chose one")));
            continue;
        }
        let current = if inp.registered { steps::current_setting(inp.path, field) } else { None };
        if current.as_deref().is_some_and(|c| !c.trim().is_empty()) {
            rows.push(row(step, want, "skip", Some("already set")));
            continue;
        }
        if !dry {
            steps::set_setting(inp.path, field, want)?;
        }
        rows.push(row(step, want, wrote, None));
    }

    // Permissions (T3): the hirer's reach decides each suggestion. Never
    // turns one off; never asks twice on a card. What was asked or declined
    // before is the daemon's record (`hire::permission_records`); the lock's
    // lists below are a copy for people to read, never read back.
    let suggested = t.suggested();
    let shown = super::shown_name(t);
    let step_in = super::permissions::StepIn {
        caller: inp.caller,
        path: inp.path,
        template_name: &shown,
        cards: t.meta.permissions.cards,
        suggested: &suggested,
        declined: inp.declined,
        allowed: inp.allowed,
        dry_run: dry,
    };
    let decided = if inp.permissions_by_door {
        super::permissions::suggest_only(&step_in, Some("granted by the route that made this agent"))
    } else {
        super::permissions::run(&step_in)?
    };
    let union = |before: Vec<String>, now: &[String]| {
        let mut v = before;
        for x in now {
            if !v.contains(x) {
                v.push(x.clone());
            }
        }
        v
    };
    let permissions = PermissionPlan {
        cards: t.meta.permissions.cards,
        suggested: suggested.clone(),
        granted: union(prev.as_ref().map(|l| l.granted.clone()).unwrap_or_default(), &decided.granted),
        carded: union(prev.as_ref().map(|l| l.carded.clone()).unwrap_or_default(), &decided.carded),
        cards_pending: decided.cards_pending.clone(),
        refused: decided.refused.clone(),
        declined: decided.rows.iter().filter(|r| r.status == "declined").map(|r| r.target.clone()).collect(),
    };
    for d in decided.rows {
        rows.push(Row { step: "permission", target: d.target, status: d.status, reason: d.reason, hint: d.hint });
    }

    // The hello, rendered on the first create only. It is kept in the lock
    // until something starts the agent and sends it (T9).
    let hello_text = match t.meta.hello.as_ref() {
        Some(h) if inp.created => Some(render(&h.brief, &vars).trim().to_string()).filter(|s| !s.is_empty()),
        _ => None,
    };

    // The lock: rewritten only when what it records changed.
    let next = TemplateLock {
        id: t.meta.id.clone(),
        version: t.meta.version,
        hash: t.hash.clone(),
        applied_at: super::super::now_secs(),
        by: inp.caller.actor(),
        catalog: t.meta.context.catalog.clone(),
        suggested: permissions.suggested.clone(),
        granted: permissions.granted.clone(),
        carded: permissions.carded.clone(),
        kept: prev.as_ref().map(|l| l.kept.clone()).unwrap_or_default(),
        files,
        // What the text was rendered with: the first apply's, kept after.
        // The brand's values are this build's at every render, never kept.
        vars: prev.as_ref().map(|l| l.vars.clone()).unwrap_or_else(|| {
            if t.origin == super::format::Origin::Builtin { super::render::without_brand(&vars) } else { vars.clone() }
        }),
        answers: prev.as_ref().map(|l| l.answers.clone()).unwrap_or_else(|| inp.answers.clone()),
        // A first create (a new workspace, also one made again in a folder
        // this template made before): its hello waits here for the agent's
        // first start. After: as it was (pending, or sent).
        hello_pending: match prev.as_ref() {
            Some(l) if !inp.created => l.hello_pending.clone(),
            _ => hello_text.clone(),
        },
        hello_sent_at: match prev.as_ref() {
            Some(l) if !inp.created => l.hello_sent_at,
            _ => None,
        },
        index_owed: {
            let mut owed = prev.as_ref().map(|l| l.index_owed.clone()).unwrap_or_default();
            for n in owed_index {
                if !owed.contains(&n) {
                    owed.push(n);
                }
            }
            owed
        },
    };
    // A hello this first create puts in the lock: its sha256 goes in the
    // daemon's record (under the new workspace), the only proof at the first
    // start that K2 wrote it.
    let fresh_hello = prev.is_none() || inp.created;
    if let (false, true, Some(h)) = (dry, fresh_hello, next.hello_pending.as_deref()) {
        let ws = converge::lookup_project_row(inp.path)
            .map(|(_, r)| r.id)
            .ok_or_else(|| HireError::internal(format!("{}: not registered; the hello can't be recorded", inp.path)))?;
        let db = crate::db::shared();
        let conn = db.lock();
        super::hello_record::record(&conn, &ws, h, super::super::now_secs()).map_err(HireError::internal)?;
    }
    let lock_changed = prev.as_ref().is_none_or(|p| !p.same_content(&next));
    let wrote_something = rows.iter().any(|r| r.status == "done");
    if lock_changed || (wrote_something && !dry) {
        if !dry {
            lock::write(inp.path, &next)?;
        }
        rows.push(row("lock", LOCK_REL, wrote, prev.is_some().then_some("updated")));
    } else {
        rows.push(row("lock", LOCK_REL, "skip", Some("up to date")));
    }

    // Hello: on the first create only.
    let hello = match t.meta.hello.as_ref() {
        Some(_) if inp.created => {
            rows.push(row("hello", "thread", wrote, None));
            hello_text
        }
        Some(_) => {
            let why = if prev.as_ref().is_some_and(|l| l.hello_pending.is_some()) {
                "not sent yet: it goes when the agent first starts"
            } else {
                "sent once already (or this agent predates it)"
            };
            rows.push(row("hello", "thread", "skip", Some(why)));
            None
        }
        None => None,
    };

    let changed = rows.iter().any(|r| r.status == "done");
    let questions = plan.states(t);
    Ok(WorkspaceOutcome {
        template: TemplateRef::of(t),
        rows,
        changed,
        wrote_role,
        charter,
        permissions,
        hello: if dry { None } else { hello },
        questions,
    })
}

/// The hiring agent's handle (or name), when an agent hires (`None` when
/// its workspace can't be found: the line then names no one).
pub(crate) fn hirer_agent_name(caller: &HireCaller) -> Option<String> {
    let HireCaller::Agent { workspace_id } = caller else { return None };
    let db = crate::db::shared();
    let conn = db.lock();
    let handle: Option<String> = conn
        .query_row(
            "SELECT COALESCE(NULLIF(handle, ''), name) FROM projects WHERE id = ?1",
            rusqlite::params![workspace_id],
            |r| r.get(0),
        )
        .ok();
    handle.filter(|h| !h.trim().is_empty())
}

fn folder_free(path: &str, tpl: &Template) -> Result<(), HireError> {
    let p = Path::new(path);
    if !p.exists() {
        return Ok(());
    }
    if let Some(l) = lock::read(path)? {
        if l.id == tpl.meta.id {
            return Ok(()); // a re-run of this same hire
        }
    }
    let empty = std::fs::read_dir(p).map(|mut d| d.next().is_none()).unwrap_or(false);
    if empty && converge::lookup_project_row(path).is_none() {
        return Ok(());
    }
    Err(HireError::new(
        409,
        "folder_exists",
        format!("{path} already exists; pass it as <dir> to make it a {} agent, or pick another --name", super::shown_name(tpl)),
    ))
}

/// Where a hire with no `<dir>` goes: `<root>/<slug of handle|name|id>`.
fn default_path(req: &ApplyRequest, tpl: &Template, auth: &ConvergeAuthority) -> Result<String, HireError> {
    let seed = req
        .handle
        .as_deref()
        .or(req.name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&tpl.meta.id);
    let slug = crate::workspace_session_handles::slugify_address_token(seed)
        .map_err(|e| HireError::usage(format!("handle '{seed}': {e}")))?;
    let root = match auth.new_workspace_root.clone() {
        Some(r) => r,
        None => super::super::root::hire_root()?,
    };
    let path = root.join(&slug).to_string_lossy().into_owned();
    if auth.create_only {
        return converge::create_only_path(&path);
    }
    folder_free(&path, tpl)?;
    Ok(path)
}

/// Apply with no extra limits (the owner, a person, an agent on its own
/// box). See [`apply_with`].
pub fn apply(req: &ApplyRequest, caller: &HireCaller) -> Result<ApplyReport, HireError> {
    apply_with(req, caller, &ConvergeAuthority::unrestricted())
}

/// The one front door (§3): resolve the template, check the caller and the
/// params, pick the folder, then converge (folder, register, wiki seed, the
/// template's steps, name, tool, DB access). A dry run writes nothing.
pub fn apply_with(req: &ApplyRequest, caller: &HireCaller, auth: &ConvergeAuthority) -> Result<ApplyReport, HireError> {
    let tpl = super::resolve(&req.template)?;
    super::check_caller(&tpl, caller)?;
    let vars = super::bind_params(&tpl, &req.params, caller)?;
    let answers = super::bind_answers(&tpl, &req.answers)?;
    let declined = super::permissions::clean_declined(&req.declined);
    super::permissions::check_declined(&tpl, &declined)?;
    let allowed = super::permissions::clean_declined(&req.allowed);
    super::permissions::check_allowed(&tpl, &allowed, &declined)?;
    // An agent's hire only ever creates: the path is checked (and a dry
    // run refused) the same way the real hire checks it.
    let path = match req.path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) if auth.create_only => converge::create_only_path(p)?,
        Some(p) => converge::expand_hire_path(p)?,
        None => default_path(req, &tpl, auth)?,
    };
    // A registered workspace is named by its row's own spelling from here
    // on (a row made as `/var/…` and asked for as `/private/var/…`, macOS's
    // fixed system aliases), so the steps that look the path up exactly
    // find it.
    let path = match converge::lookup_project_row(&path) {
        Some((stored, _)) => stored,
        None => path,
    };
    // A new workspace inside a hire root: no other user can change a
    // folder on the way to the root (converge checks it again).
    if let Some(root) = auth.new_workspace_root.as_deref() {
        if auth.create_only || converge::lookup_project_row(&path).is_none() {
            super::super::root::check_root_safe(root)?;
        }
    }
    // A key's template hire makes a new workspace only, inside its
    // root; the dry run says so too, and converge checks both again.
    if auth.new_only {
        converge::check_new_folder(caller, &path)?;
    }
    if auth.create_only || converge::lookup_project_row(&path).is_none() {
        converge::check_new_workspace_root(&path, auth)?;
    }
    check_lock(&path, &tpl)?;
    steps::check_preset(req.tool.as_deref())?;
    // The dry run answers as the hire would.
    converge::check_db_access(caller, req.db_access.as_deref(), auth.max_db)?;
    let name = req.name.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);

    if req.dry_run {
        let existing = converge::lookup_project_row(&path);
        let basename = Path::new(&path).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let display = name.clone().unwrap_or_else(|| match &existing {
            Some(_) => {
                let d = crate::workspace::display::agent_display_name(&path);
                if d.is_empty() { basename.clone() } else { d }
            }
            None => basename.clone(),
        });
        let mut rows = vec![
            if Path::new(&path).exists() {
                row("folder", path.clone(), "skip", Some("exists"))
            } else {
                row("folder", path.clone(), "write", None)
            },
            if existing.is_some() {
                row("register", path.clone(), "skip", Some("already registered"))
            } else {
                row("register", path.clone(), "write", None)
            },
            git_row(&path, &crate::hire::git_init::plan(&path, req.no_git, existing.is_none())),
        ];
        let out = workspace_steps(&StepInput {
            tpl: &tpl,
            vars: &vars,
            answers: &answers,
            path: &path,
            caller,
            display_name: display.clone(),
            created: existing.is_none(),
            registered: existing.is_some(),
            dry_run: true,
            no_wiki: req.no_wiki,
            tool_chosen: req.tool.as_deref().is_some_and(|s| !s.trim().is_empty()),
            model_chosen: req.model.as_deref().is_some_and(|s| !s.trim().is_empty()),
            declined: &declined,
            allowed: &allowed,
            permissions_by_door: req.permissions_by_door,
        })?;
        rows.extend(out.rows);
        let (ws_id, handle) = match &existing {
            Some((_, r)) => (r.id.clone(), r.handle.clone().unwrap_or_else(|| basename.clone())),
            None => (String::new(), basename.clone()),
        };
        return Ok(ApplyReport {
            path,
            workspace_id: ws_id,
            handle,
            name: display,
            created: existing.is_none(),
            changed: false,
            dry_run: true,
            template: out.template,
            steps: Vec::new(),
            rows,
            charter: out.charter,
            permissions: out.permissions,
            hello: None,
            questions: out.questions,
        });
    }

    let creq = ConvergeRequest {
        path: path.clone(),
        name,
        preset: req.tool.clone(),
        template: Some(tpl.meta.id.clone()),
        params: Some(req.params.clone()),
        answers: Some(req.answers.clone()),
        default_model: req.model.clone(),
        db_access: req.db_access.clone(),
        no_wiki: Some(req.no_wiki),
        no_agents_md: Some(req.no_agents_md),
        fanout: Some(req.fanout),
        git: Some(!req.no_git),
        decline_permissions: Some(declined),
        allow_permissions: Some(allowed),
        permissions_by_door: req.permissions_by_door,
        ..Default::default()
    };
    // A hire with no <dir> goes under the hire root: a root that isn't
    // there yet is made the way the daemon makes one (the server user's,
    // 0700), never left to the umask.
    if req.path.as_deref().map(str::trim).filter(|s| !s.is_empty()).is_none() {
        if let Some(parent) = Path::new(&path).parent() {
            super::super::root::ensure_root(parent)?;
        }
    }
    let out = converge::converge(&creq, caller, auth)?;
    let applied = out
        .template
        .clone()
        .ok_or_else(|| HireError::internal("converge ran without the template step"))?;
    let mut rows = vec![
        row("folder", out.path.clone(), if out.steps.iter().any(|s| s.step == "create-dir" && s.status == "done") { "done" } else { "skip" }, None),
        row("register", out.path.clone(), if out.created { "done" } else { "skip" }, None),
    ];
    if let Some(git) = out.steps.iter().find(|s| s.step == crate::hire::git_init::STEP) {
        rows.push(git_row(&out.path, git));
    }
    rows.extend(applied.rows);
    Ok(ApplyReport {
        path: out.path,
        workspace_id: out.id,
        handle: out.handle,
        name: out.name,
        created: out.created,
        changed: out.changed,
        dry_run: false,
        template: applied.template,
        steps: out.steps,
        rows,
        charter: applied.charter,
        permissions: applied.permissions,
        hello: applied.hello,
        questions: applied.questions,
    })
}
