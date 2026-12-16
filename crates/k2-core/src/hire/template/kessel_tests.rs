//! Kessel knows how the product runs (0.47.6): its starter notes, its
//! charter and the shared block, rendered in brand k2, brand k5 and a
//! partner's brand (brand/xy), whatever this build's brand is; and every
//! command they and the `study updates` page name is one the CLI has.
//! Real files only: the embedded template, the brand files, the CLI's
//! catalog (`src/shared/cli-catalog.generated.json`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::apply::{charter_with, AnswerPlan};
use super::render::{render, BRAND_VARS};
use super::*;

/// The notes Kessel ships, by file name. All but the last are facts the
/// product gives every Kessel (not starter notes it fills), which is why
/// `tests::every_builtin_template_loads` lets them hold body text.
pub(super) const NOTES: &[&str] = &[
    "How updates work.md",
    "Getting help.md",
    "Signing in from elsewhere.md",
    "Your phone.md",
    "Where your data lives.md",
    "Backups.md",
    "About my person.md",
];

/// The brands each Kessel text is rendered in.
const BRANDS: &[&str] = &["k2", "k5", "xy", "xy-nomail"];

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn kessel() -> Template {
    resolve("kessel").expect("kessel loads")
}

/// One brand's names, read from its brand file.
struct Brand {
    id: String,
    product: String,
    agent: String,
    values: Vec<(&'static str, String)>,
}

fn brand(id: &str) -> Brand {
    // `xy-nomail`: brand/xy with no support address (a partner may leave
    // `links.support_email` empty).
    if id == "xy-nomail" {
        let mut b = brand("xy");
        b.id = id.to_string();
        for (k, v) in b.values.iter_mut() {
            if *k == "support_email" {
                v.clear();
            }
        }
        return b;
    }
    let path = repo().join("brand").join(id).join("brand.toml");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let t: toml::Value = toml::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let get = |sec: &str, key: &str| t.get(sec).and_then(|s| s.get(key)).and_then(|v| v.as_str()).map(str::to_string);
    let product = get("names", "product").expect("names.product");
    let cli = get("cli", "name").expect("cli.name");
    let company = get("names", "company").expect("names.company");
    let takeover = t.get("install").and_then(|s| s.get("takeover")).and_then(|v| v.as_bool()).unwrap_or(false);
    // Our brands are the ones this repo ships for us; xy stands in for a
    // partner's.
    let ours = id != "xy";
    let home = if takeover { ".k5".to_string() } else { get("machine", "home").expect("machine.home") };
    let repo_url = get("links", "repo").expect("links.repo");
    let values = vec![
        ("product", product.clone()),
        ("cli", cli),
        ("home", home),
        ("support_email", get("links", "support_email").expect("links.support_email")),
        ("hosted_by", if ours { company } else { String::new() }),
        ("test_releases", if ours { format!("{}/releases", repo_url.trim_end_matches('/')) } else { String::new() }),
        // The beta channel is brand k5's alone (k2_client::update_channel).
        ("beta", if id == "k5" { "Get beta updates".to_string() } else { String::new() }),
        ("moved_from", if takeover { "K2".to_string() } else { String::new() }),
    ];
    assert_eq!(values.iter().map(|(k, _)| *k).collect::<Vec<_>>(), BRAND_VARS, "one value per brand placeholder");
    let agent = get("agent", "server_name").unwrap_or_else(|| if ours { "Kessel" } else { "Server Assistant" }.to_string());
    Brand { id: id.to_string(), product, agent, values }
}

fn value<'a>(b: &'a Brand, k: &str) -> &'a str {
    b.values.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str()).expect("a brand value")
}

fn vars(b: &Brand) -> BTreeMap<String, String> {
    let mut v: BTreeMap<String, String> = b.values.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
    v.insert("name".into(), b.agent.clone());
    v.insert("person".into(), "Sam Lee".into());
    v.insert("open_questions".into(), String::new());
    v
}

/// A rendered line with where it came from.
struct Line {
    /// The `## ` heading it is under ("" before the first).
    section: String,
    /// It came from a line naming `{{moved_from}}`.
    moved: bool,
    text: String,
}

/// `text` rendered in `b`'s names, line by line (render drops whole lines
/// only, so this is the rendered text, line for line).
fn lines(text: &str, b: &Brand) -> Vec<Line> {
    let v = vars(b);
    let mut section = String::new();
    let mut out = Vec::new();
    for src in text.split_inclusive('\n') {
        let r = render(src, &v);
        if r.is_empty() {
            continue;
        }
        if let Some(h) = r.strip_prefix("## ") {
            section = h.trim().to_string();
        }
        out.push(Line { section: section.clone(), moved: src.contains("{{moved_from}}"), text: r.trim_end().to_string() });
    }
    out
}

/// Every Kessel text in `b`'s names: the charter (ROLE.md and the shared
/// block, as a hire writes them) and each note, `(name, lines)`.
fn texts(b: &Brand) -> Vec<(String, Vec<Line>)> {
    let t = kessel();
    let answers = BTreeMap::new();
    let plan = AnswerPlan::new(&t, &answers, &BTreeSet::new());
    let charter = charter_with(&t, &vars(b), &plan, &b.values);
    let mut out = vec![("ROLE.md".to_string(), lines(&charter, b))];
    for (id, body) in t.wiki_notes() {
        out.push((id.clone(), lines(body, b)));
    }
    out
}

/// `name` in `text` as a word of its own: not inside a longer word, a
/// path or a file name (`~/.k2`, `k2-agents`, `K2_HOME`).
fn names_word(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + name.len()..].chars().next();
        let joins = |c: char| c.is_alphanumeric() || "_-./~\\".contains(c);
        !before.is_some_and(joins) && !after.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-')
    })
}

#[test]
fn kessel_ships_its_notes_and_the_wiki_index() {
    let t = kessel();
    for n in NOTES {
        assert!(t.files.contains_key(&format!("wiki/{n}")), "kessel has no wiki/{n}");
    }
    assert!(t.meta.version >= 3, "the notes came in version 3");
    assert!(t.meta.context.catalog.iter().any(|c| c == "wiki:index"), "the wiki's index is always in view");
    let role = t.role_md();
    assert!(role.contains("read its note and the `{{cli}} study` page the note names"), "{role}");
    assert!(role.contains("Never tell anyone to download {{product}} by hand unless [[How updates work]] says"), "{role}");
}

#[test]
fn kessel_reads_its_own_brand_in_k2_k5_and_a_partner_build() {
    let all: Vec<Brand> = BRANDS.iter().map(|id| brand(id)).collect();
    for b in &all {
        let cmd = value(b, "cli");
        let others: Vec<&str> = all.iter().filter(|o| o.id != b.id && o.product != b.product).map(|o| o.product.as_str()).collect();
        let texts = texts(b);
        for (name, ls) in &texts {
            let whole: String = ls.iter().map(|l| format!("{}\n", l.text)).collect();
            assert!(!whole.contains("{{"), "{} {name}: a placeholder is left:\n{whole}", b.id);
            for l in ls {
                // No other brand's product, but the product this build
                // takes the place of, on the lines about that move.
                for o in &others {
                    if names_word(&l.text, o) {
                        assert!(
                            l.moved && *o == value(b, "moved_from"),
                            "{} {name}: names {o}: {}",
                            b.id,
                            l.text
                        );
                    }
                }
                // GitHub only where the note says when to download by hand.
                if l.text.to_ascii_lowercase().contains("github") {
                    assert!(
                        name == "How updates work.md" && l.section == "Downloading by hand",
                        "{} {name}: GitHub outside the hand-download lines: {}",
                        b.id,
                        l.text
                    );
                }
            }
            if name != "ROLE.md" && name != "About my person.md" {
                let last = ls.last().map(|l| l.text.as_str()).unwrap_or_default();
                assert!(last.starts_with("Commands: ") && last.contains(&format!("`{cmd} ")), "{} {name}: ends with its commands: {last}", b.id);
                assert!(
                    NOTES.iter().any(|n| n != name && whole.contains(&format!("[[{}]]", n.trim_end_matches(".md")))),
                    "{} {name}: links no other note",
                    b.id
                );
            }
        }
        let update = texts.iter().find(|(n, _)| n == "How updates work.md").map(|(_, l)| l).expect("the update note");
        let update: String = update.iter().map(|l| format!("{}\n", l.text)).collect();
        assert!(update.contains("The desktop app updates itself."), "{}: {update}", b.id);
        assert!(update.contains(&format!("`{cmd} update --app` only checks")), "{}: {update}", b.id);
        assert!(update.contains(&format!("`{cmd} study updates`")), "{}: {update}", b.id);
        let help = texts.iter().find(|(n, _)| n == "Getting help.md").map(|(_, l)| l).expect("the help note");
        let help: String = help.iter().map(|l| format!("{}\n", l.text)).collect();
        assert!(help.contains(&format!("`{cmd} send-feedback")) && help.contains(value(b, "support_email")), "{}: {help}", b.id);
        assert_eq!(help.contains("write to"), !value(b, "support_email").is_empty(), "{}: {help}", b.id);
        let role: String = texts[0].1.iter().map(|l| format!("{}\n", l.text)).collect();
        assert!(role.contains(&format!("You are {}, {}'s own agent.", b.agent, b.product)), "{}: {role}", b.id);
        match b.id.as_str() {
            // The move from K2 is K5's alone, and only K5 has beta updates.
            "k5" => {
                assert!(update.contains("Moving from K2: a K2 app on 0.46.21 or later shows \"K5 is ready\""), "{update}");
                assert!(update.contains("Get beta updates"), "{update}");
            }
            id => {
                assert!(!update.contains("Moving from"), "{id}: {update}");
                assert!(!update.contains("beta"), "{id}: {update}");
            }
        }
        if b.id.starts_with("xy") {
            let every: String = texts.iter().flat_map(|(_, l)| l.iter().map(|l| format!("{}\n", l.text))).collect();
            for ours in ["K2", "K5", "Kessel", "Alakazam", "github", "GitHub"] {
                assert!(!names_word(&every, ours), "the partner's Kessel names {ours}:\n{every}");
            }
            assert!(every.contains("Globex Desk"), "{every}");
        }
    }
}

/// Stands in another brand's server agent name for this test thread, and
/// takes it back when dropped (also when the test panics).
struct PartnerName;

impl PartnerName {
    fn set(name: &str) -> PartnerName {
        super::SERVER_AGENT_FOR_TEST.with(|c| *c.borrow_mut() = Some(name.to_string()));
        PartnerName
    }
}

impl Drop for PartnerName {
    fn drop(&mut self) {
        super::SERVER_AGENT_FOR_TEST.with(|c| *c.borrow_mut() = None);
    }
}

/// One rendered Kessel text in `b`'s names.
fn rendered(b: &Brand, file: &str) -> String {
    let all = texts(b);
    let ls = all.iter().find(|(n, _)| n == file).map(|(_, l)| l).unwrap_or_else(|| panic!("no {file}"));
    ls.iter().map(|l| format!("{}\n", l.text)).collect()
}

/// A line an empty brand value drops leaves no gap, and no heading with
/// nothing under it (a partner with no support address, for one).
#[test]
fn kessel_texts_leave_no_gap_or_empty_heading_in_any_brand() {
    for id in BRANDS {
        let b = brand(id);
        for (name, ls) in texts(&b) {
            let whole: String = ls.iter().map(|l| format!("{}\n", l.text)).collect();
            assert!(!whole.contains("\n\n\n"), "{id} {name}: a gap where a line was dropped:\n{whole}");
            // ("About my person" is headings only: the agent fills it.)
            if name == "About my person.md" {
                continue;
            }
            for (i, l) in ls.iter().enumerate() {
                if l.text.starts_with("## ") {
                    let next = ls[i + 1..].iter().find(|n| !n.text.is_empty()).map(|n| n.text.as_str()).unwrap_or_default();
                    assert!(
                        !(next.is_empty() || next.starts_with('#') || next.starts_with("See also") || next.starts_with("Commands:")),
                        "{id} {name}: the heading {:?} is left with nothing under it",
                        l.text
                    );
                }
            }
        }
    }
}

/// A server's Member gets a sign-in in Settings → Admin Access (User
/// Access is App guests).
#[test]
fn kessel_sends_a_member_s_sign_in_to_admin_access() {
    for id in BRANDS {
        let note = rendered(&brand(id), "Signing in from elsewhere.md");
        assert!(note.contains("Settings → Admin Access → Add person") && !note.contains("User Access"), "{id}: {note}");
    }
}

/// Test releases: each line stands alone (none refers back to a line
/// another brand drops, as brand k2 drops the beta setting's), and where
/// the beta setting exists the note leads with it.
#[test]
fn kessel_test_release_lines_stand_alone_and_lead_with_the_setting() {
    for id in BRANDS {
        let b = brand(id);
        let update = rendered(&b, "How updates work.md");
        for bad in ["by hand from there", "the first one", "After that"] {
            assert!(!update.contains(bad), "{id}: {bad:?} in the update note:\n{update}");
        }
        let first = update.lines().find(|l| l.to_ascii_lowercase().contains("test release"));
        match value(&b, "beta") {
            "" => assert!(first.is_none() || first.is_some_and(|l| !l.contains("first")), "{id}: {first:?}"),
            beta => assert!(first.is_some_and(|l| l.contains(beta)), "{id}: the first test-release line leads with {beta}: {first:?}"),
        }
    }
}

/// This build's brand placeholders are the brand file's (the matrix above
/// reads the files the same way).
#[test]
fn this_build_fills_the_brand_values_from_its_brand_file() {
    let id = crate::brand::BRAND_ID;
    if !["k2", "k5", "xy"].contains(&id) {
        return;
    }
    assert_eq!(super::render::brand_values(), brand(id).values, "brand {id}");
}

/// The words after the command's name in `text` (`k2 update --app` →
/// `["update"]`): each run of lower-case words, flags and placeholders
/// left out.
fn commands(text: &str, cmd: &str) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let lead = format!("{cmd} ");
    for (i, _) in text.match_indices(&lead) {
        if text[..i].chars().next_back().is_some_and(|c| !(c.is_whitespace() || c == '`' || c == '(')) {
            continue;
        }
        let mut words = Vec::new();
        for w in text[i + lead.len()..].split(' ') {
            let end = w.trim_end_matches(['.', ',', ':', ';', '`', ')']);
            let ok = !end.is_empty()
                && end.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                && end.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
            if !ok {
                break;
            }
            words.push(end.to_string());
            if end.len() != w.len() {
                break;
            }
        }
        if !words.is_empty() {
            out.push(words);
        }
    }
    out
}

/// The CLI's commands (brand k2's catalog, `src/shared/cli-catalog.generated.json`):
/// each name with what its usage and its help file say, and the study
/// topics.
fn catalog() -> (BTreeMap<String, String>, BTreeSet<String>) {
    let path = repo().join("src/shared/cli-catalog.generated.json");
    let catalog: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))).expect("the catalog is JSON");
    let mut names = BTreeMap::new();
    for c in catalog["k2"]["commands"].as_array().expect("commands") {
        let Some(name) = c["name"].as_str() else { continue };
        let help = repo().join("cli/text/help").join(format!("{}.txt", name.replace(' ', "/")));
        let text = format!("{}\n{}", c["usage"].as_str().unwrap_or_default(), std::fs::read_to_string(help).unwrap_or_default());
        names.insert(name.to_string(), text);
    }
    let topics: BTreeSet<String> = catalog["study"].as_array().expect("study").iter().filter_map(|s| s["id"].as_str().map(str::to_string)).collect();
    (names, topics)
}

/// Whether `words` (after the command's name) are a command of the CLI:
/// the longest run of them that is a catalog command, and the word after
/// it, if any, one that command's usage or help names as a word (a
/// subcommand such as `daemon install`), never a made-up one.
fn command_known(names: &BTreeMap<String, String>, words: &[String]) -> bool {
    let Some(n) = (1..=words.len()).rev().find(|n| names.contains_key(&words[..*n].join(" "))) else {
        return false;
    };
    let Some(next) = words.get(n) else { return true };
    let text = &names[&words[..n].join(" ")];
    text.split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')).any(|w| w == next)
}

#[test]
fn kessel_command_check_takes_real_verb_forms_only() {
    let (names, _) = catalog();
    let w = |s: &str| s.split(' ').map(str::to_string).collect::<Vec<_>>();
    for real in ["daemon install", "update", "send-feedback settings", "thread secret", "users phones", "llm tokens list"] {
        assert!(command_known(&names, &w(real)), "k2 {real} is a command");
    }
    for made_up in ["daemon bogus", "users bogus", "send-feedback frobnicate", "update now"] {
        assert!(!command_known(&names, &w(made_up)), "k2 {made_up} is no command");
    }
}

/// Every command the `study updates` page and Kessel's texts name is one
/// the CLI has, and every `study <topic>` a page it has: a renamed or
/// dropped command fails here.
#[test]
fn every_command_kessel_and_the_updates_page_name_exists() {
    let (names, topics) = catalog();
    assert!(topics.contains("updates"), "the updates page is in the catalog");
    let mut texts: Vec<(String, String)> = Vec::new();
    for f in ["updates.txt", "_updates-ours.txt"] {
        let p = repo().join("cli/text/study").join(f);
        texts.push((f.to_string(), std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))));
    }
    // The catalog is brand k2's: Kessel's texts in brand k2's names.
    let k2 = brand("k2");
    for (name, ls) in self::texts(&k2) {
        texts.push((name, ls.iter().map(|l| format!("{}\n", l.text)).collect()));
    }
    let mut seen = 0;
    for (name, text) in &texts {
        for words in commands(text, "k2") {
            seen += 1;
            // `study <topic>`: the topic is checked against the pages below.
            let verb = if words[0] == "study" { &words[..1] } else { &words[..] };
            let known = command_known(&names, verb);
            assert!(known, "{name}: `k2 {}` is no command of the CLI", words.join(" "));
            if words[0] == "study" {
                if let Some(t) = words.get(1) {
                    assert!(topics.contains(t), "{name}: `k2 study {t}` is no study page");
                }
            }
        }
    }
    assert!(seen > 20, "the check read the commands ({seen})");
}

#[test]
fn kessel_commands_reader_reads_words_and_stops_at_flags() {
    assert_eq!(commands("run `k2 update --app` now", "k2"), vec![vec!["update".to_string()]]);
    assert_eq!(commands("see k2 study server-move.", "k2"), vec![vec!["study".to_string(), "server-move".to_string()]]);
    assert_eq!(commands("~/.k2 and k2-agents and K2 docs", "k2"), Vec::<Vec<String>>::new());
    assert!(names_word("a K2 app", "K2") && !names_word("~/.k2 and ~/k2-agents", "k2") && !names_word("K2_HOME", "K2"));
}

/// A Kessel an older version hired (no notes, an older charter, an index
/// of the agent's own) gets the new notes, a line in its index for each,
/// and the new charter; a note the agent edited gets its `.proposed`; the
/// rest of the index stays exactly as it was.
#[test]
fn an_older_kessel_gets_the_notes_and_their_index_lines_on_upgrade() {
    use super::format::sha256_text;
    use crate::hire::HireCaller;
    use crate::skills::version::{SKILL_BEGIN_MARKER, SKILL_END_MARKER};
    use std::fs;

    let home = crate::test_env::TempHome::new();
    crate::db::init_for_tests();
    let tag = &uuid::Uuid::new_v4().simple().to_string()[..10];
    let path = home.path().join("agents").join(format!("kessel-{tag}")).to_string_lossy().into_owned();
    let r = ApplyRequest { path: Some(path.clone()), name: Some("Kessel".into()), ..ApplyRequest::new("kessel") };
    apply(&r, &HireCaller::Owner).expect("hire");
    let wiki = Path::new(&path).join(".k2/wiki");
    for n in NOTES {
        assert!(wiki.join(n).is_file(), "a hire writes {n}");
    }

    // Make it what an older version left.
    let mut l = lock::read(&path).unwrap().expect("lock");
    l.version = 2;
    for n in NOTES.iter().filter(|n| **n != "Getting help.md") {
        fs::remove_file(wiki.join(n)).unwrap();
        l.files.remove(&format!(".k2/wiki/{n}"));
    }
    // A note the old version wrote, and the agent changed since.
    let help = wiki.join("Getting help.md");
    let written = fs::read_to_string(&help).unwrap();
    let edited = format!("{written}\nMy own line.\n");
    fs::write(&help, &edited).unwrap();
    // The agent's own index: it already links Getting help.
    let index = "# _Index\n\nEntry: [[Home]]\n\n- [[Getting help]]: how to get help\n- [[Something of mine]]\n";
    fs::write(wiki.join("_Index.md"), index).unwrap();
    // An older charter, as the old version wrote it.
    let role_path = crate::workspace::agent_identity::workspace_agent_path(&path).join(crate::workspace::agent_identity::PERSONA_MD_NAME);
    let role = fs::read_to_string(&role_path).unwrap();
    let (b, e) = (role.find(SKILL_BEGIN_MARKER).unwrap() + SKILL_BEGIN_MARKER.len() + 1, role.find(SKILL_END_MARKER).unwrap());
    let old = "You are Kessel. An older charter.\n";
    fs::write(&role_path, format!("{}{old}{}", &role[..b], &role[e..])).unwrap();
    l.files.insert(".k2/agent/ROLE.md".into(), sha256_text(old));
    lock::write(&path, &l).unwrap();

    let rep = upgrade(&path, None, "test", false, false).expect("upgrade");
    let to = kessel().meta.version;
    assert_eq!((rep.from, rep.to), (2, to));
    let status = |target: &str| rep.rows.iter().find(|x| x.target == target).map(|x| x.status);
    for n in NOTES.iter().filter(|n| **n != "Getting help.md") {
        assert_eq!(status(&format!(".k2/wiki/{n}")), Some("add"), "{n}: {:?}", rep.rows);
        assert!(wiki.join(n).is_file(), "{n} written");
    }
    // The edited note is kept; the new text is beside it.
    assert_eq!(status(".k2/wiki/Getting help.md"), Some("keep"), "{:?}", rep.rows);
    assert_eq!(fs::read_to_string(&help).unwrap(), edited);
    assert_eq!(fs::read_to_string(wiki.join("Getting help.md.proposed")).unwrap(), written);
    // The index: the agent's text, then one line for each new note.
    let now = fs::read_to_string(wiki.join("_Index.md")).unwrap();
    let added = now.strip_prefix(index).unwrap_or_else(|| panic!("the agent's index was changed:\n{now}"));
    let want: String = NOTES
        .iter()
        .filter(|n| **n != "Getting help.md")
        .map(|n| format!("- [[{}]] (from the {} template)\n", n.trim_end_matches(".md"), crate::brand::SERVER_AGENT_NAME))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let got: BTreeSet<&str> = added.split_inclusive('\n').collect();
    assert_eq!(got.into_iter().collect::<String>(), want, "one line for each new note:\n{now}");
    assert_eq!(status(".k2/wiki/_Index.md"), Some("add"), "{:?}", rep.rows);
    // The charter was the old version's: replaced.
    assert_eq!(rep.rows.iter().find(|x| x.step == "role").map(|x| x.status), Some("replace"), "{:?}", rep.rows);
    assert!(fs::read_to_string(&role_path).unwrap().contains("works: read your notes first"));
    assert_eq!(lock::read(&path).unwrap().unwrap().version, to);

    // Done once: a second pass writes nothing.
    let again = upgrade(&path, None, "test", false, false).expect("again");
    assert!(!again.changed, "{:?}", again.rows);
    assert_eq!(fs::read_to_string(wiki.join("_Index.md")).unwrap(), now);
}

/// A partner's build names its server agent its own way: the index line a
/// hire writes, the line an upgrade adds and the upgrade's inbox note use
/// that name, never "Kessel" (the template's own name in ours). This build
/// stands in the partner's name for this test only.
#[test]
fn a_partner_s_server_agent_is_never_called_kessel_in_its_index_or_inbox() {
    use crate::hire::HireCaller;
    use std::fs;

    let partner = "Server Assistant";
    let _partner = PartnerName::set(partner);
    let home = crate::test_env::TempHome::new();
    crate::db::init_for_tests();
    let tag = &uuid::Uuid::new_v4().simple().to_string()[..10];
    let path = home.path().join("agents").join(format!("assistant-{tag}")).to_string_lossy().into_owned();
    let r = ApplyRequest { path: Some(path.clone()), name: Some(partner.into()), ..ApplyRequest::new("kessel") };
    apply(&r, &HireCaller::Owner).expect("hire");
    let wiki = Path::new(&path).join(".k2/wiki");
    let index = fs::read_to_string(wiki.join("_Index.md")).unwrap();
    assert!(index.contains(&format!("From the {partner} template")), "{index}");
    assert!(!index.contains("Kessel"), "after the hire:\n{index}");

    // An older version's Kessel: one note it didn't have yet.
    let mut l = lock::read(&path).unwrap().expect("lock");
    l.version = 2;
    fs::remove_file(wiki.join("Backups.md")).unwrap();
    l.files.remove(".k2/wiki/Backups.md");
    fs::write(wiki.join("_Index.md"), "# _Index\n").unwrap();
    lock::write(&path, &l).unwrap();
    let rep = upgrade(&path, None, "test", false, false).expect("upgrade");
    let index = fs::read_to_string(wiki.join("_Index.md")).unwrap();
    assert!(index.contains(&format!("- [[Backups]] (from the {partner} template)")), "{index}");
    assert!(!index.contains("Kessel"), "after the upgrade:\n{index}");
    let note = rep.note.expect("an upgrade note");
    assert!(note.contains(&format!("Your {partner} template went 2 → ")) && !note.contains("Kessel"), "{note}");
    let inbox = crate::workspace_dot_dir(Path::new(&path)).join("inbox");
    let mut read = 0;
    for e in fs::read_dir(&inbox).unwrap_or_else(|e| panic!("{}: {e}", inbox.display())) {
        let p = e.unwrap().path();
        if p.is_file() {
            let text = fs::read_to_string(&p).unwrap_or_default();
            assert!(!text.contains("Kessel"), "{}: {text}", p.display());
            read += 1;
        }
    }
    assert!(read > 0, "the upgrade wrote its inbox note");
}

// ── the wiki index: never replaced, only appended to ───────────────────

/// A Kessel the previous version hired, missing one note (Backups), with
/// `index` as its wiki's index (None: no index file). `(home, workspace)`.
fn older_kessel(index: Option<&[u8]>) -> (crate::test_env::TempHome, String) {
    use crate::hire::HireCaller;
    use std::fs;
    let home = crate::test_env::TempHome::new();
    crate::db::init_for_tests();
    let tag = &uuid::Uuid::new_v4().simple().to_string()[..10];
    let path = home.path().join("agents").join(format!("kessel-{tag}")).to_string_lossy().into_owned();
    let r = ApplyRequest { path: Some(path.clone()), name: Some("Kessel".into()), ..ApplyRequest::new("kessel") };
    apply(&r, &HireCaller::Owner).expect("hire");
    let wiki = Path::new(&path).join(".k2/wiki");
    let mut l = lock::read(&path).unwrap().expect("lock");
    l.version = 2;
    fs::remove_file(wiki.join("Backups.md")).unwrap();
    l.files.remove(".k2/wiki/Backups.md");
    lock::write(&path, &l).unwrap();
    let idx = wiki.join("_Index.md");
    match index {
        Some(bytes) => fs::write(&idx, bytes).unwrap(),
        None => fs::remove_file(&idx).unwrap(),
    }
    (home, path)
}

fn index_row(rep: &UpgradeReport) -> Option<&super::upgrade::UpRow> {
    rep.rows.iter().find(|r| r.target == ".k2/wiki/_Index.md")
}

/// An index that isn't UTF-8 text is left byte for byte, and the report
/// says why.
#[test]
fn an_upgrade_leaves_an_index_it_can_t_read_as_it_is() {
    let bytes: &[u8] = b"# _Index\n\n- caf\xe9 [[Mine]]\n";
    let (_home, path) = older_kessel(Some(bytes));
    let rep = upgrade(&path, None, "test", false, false).expect("the upgrade still runs");
    let idx = Path::new(&path).join(".k2/wiki/_Index.md");
    assert_eq!(std::fs::read(&idx).unwrap(), bytes, "the index was changed");
    let row = index_row(&rep).unwrap_or_else(|| panic!("no index row: {:?}", rep.rows));
    assert!(row.reason.as_deref().is_some_and(|r| r.starts_with("left as it is: ")), "{row:?}");
    assert!(Path::new(&path).join(".k2/wiki/Backups.md").is_file(), "the note itself is still added");
    let note = rep.note.as_deref().expect("an upgrade note");
    assert!(note.contains("_Index.md") && note.contains("it isn't UTF-8 text"), "the note doesn't say why: {note}");
}

/// A symlinked index stays a symlink, and the file it points to is not
/// changed.
#[cfg(unix)]
#[test]
fn an_upgrade_leaves_a_symlinked_index_and_its_target_alone() {
    let (home, path) = older_kessel(Some(b"x"));
    let target = home.path().join("elsewhere-index.md");
    std::fs::write(&target, "# Elsewhere\n").unwrap();
    let idx = Path::new(&path).join(".k2/wiki/_Index.md");
    std::fs::remove_file(&idx).unwrap();
    std::os::unix::fs::symlink(&target, &idx).unwrap();
    let rep = upgrade(&path, None, "test", false, false).expect("the upgrade still runs");
    assert!(std::fs::symlink_metadata(&idx).unwrap().file_type().is_symlink(), "the index is no longer a symlink");
    assert_eq!(std::fs::read_link(&idx).unwrap(), target);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "# Elsewhere\n", "the link's target was changed");
    let row = index_row(&rep).unwrap_or_else(|| panic!("no index row: {:?}", rep.rows));
    assert!(row.reason.as_deref().is_some_and(|r| r.starts_with("left as it is: ")), "{row:?}");
}

/// No index at all: the seed index and a line for the new note.
#[test]
fn an_upgrade_seeds_a_missing_index_with_the_new_lines() {
    let (_home, path) = older_kessel(None);
    upgrade(&path, None, "test", false, false).expect("upgrade");
    let idx = std::fs::read_to_string(Path::new(&path).join(".k2/wiki/_Index.md")).unwrap();
    let line = format!("- [[Backups]] (from the {} template)\n", crate::brand::SERVER_AGENT_NAME);
    assert_eq!(idx, format!("{}{line}", crate::wiki::SEED_INDEX_MD));
}

/// The index couldn't be read when the notes were added; once it can, a
/// later pass (the start pass, or a re-run) adds the lines it owes, once.
#[test]
fn a_later_pass_adds_the_lines_an_unreadable_index_missed_once() {
    let (_home, path) = older_kessel(Some(b"\xff\xfe"));
    upgrade(&path, None, "test", false, false).expect("upgrade");
    let idx = Path::new(&path).join(".k2/wiki/_Index.md");
    assert_eq!(std::fs::read(&idx).unwrap(), b"\xff\xfe");
    std::fs::write(&idx, "# _Index\n\nmine\n").unwrap();
    upgrade_at_start(&path).expect("start pass").expect("has a template");
    let line = format!("- [[Backups]] (from the {} template)\n", crate::brand::SERVER_AGENT_NAME);
    assert_eq!(std::fs::read_to_string(&idx).unwrap(), format!("# _Index\n\nmine\n{line}"), "the owed line, once");
    let agents = std::fs::read_to_string(crate::workspace_dot_dir(Path::new(&path)).join("AGENTS.md")).unwrap_or_default();
    assert!(agents.contains(line.trim_end()), "the agent's context doesn't have the index line yet:\n{agents}");
    let again = upgrade_at_start(&path).expect("again").expect("has a template");
    assert!(!again.changed, "{:?}", again.rows);
    assert_eq!(std::fs::read_to_string(&idx).unwrap(), format!("# _Index\n\nmine\n{line}"), "nothing more");
}

/// A note the person deleted after it was owed is never put back in the
/// index.
#[test]
fn a_note_deleted_before_the_retry_gets_no_index_line() {
    let (_home, path) = older_kessel(Some(b"\xff"));
    upgrade(&path, None, "test", false, false).expect("upgrade");
    std::fs::remove_file(Path::new(&path).join(".k2/wiki/Backups.md")).unwrap();
    let idx = Path::new(&path).join(".k2/wiki/_Index.md");
    std::fs::write(&idx, "# _Index\n").unwrap();
    upgrade_at_start(&path).expect("start pass");
    assert_eq!(std::fs::read_to_string(&idx).unwrap(), "# _Index\n");
}

/// A first hire into a folder whose index can't be read leaves it byte
/// for byte (the notes are still written); once it can be read, the start
/// pass adds their lines.
#[test]
fn a_hire_leaves_an_unreadable_index_and_a_later_pass_adds_its_lines() {
    use crate::hire::HireCaller;
    let home = crate::test_env::TempHome::new();
    crate::db::init_for_tests();
    let tag = &uuid::Uuid::new_v4().simple().to_string()[..10];
    let path = home.path().join("agents").join(format!("kessel-{tag}")).to_string_lossy().into_owned();
    let wiki = Path::new(&path).join(".k2/wiki");
    std::fs::create_dir_all(&wiki).unwrap();
    let bytes: &[u8] = b"# mine \xe9\n";
    std::fs::write(wiki.join("_Index.md"), bytes).unwrap();
    let r = ApplyRequest { path: Some(path.clone()), name: Some("Kessel".into()), ..ApplyRequest::new("kessel") };
    let out = apply(&r, &HireCaller::Owner).expect("hire");
    assert_eq!(std::fs::read(wiki.join("_Index.md")).unwrap(), bytes, "the hire changed the index");
    let row = out.rows.iter().find(|x| x.step == "wiki-index").unwrap_or_else(|| panic!("{:?}", out.rows));
    assert!(row.reason.as_deref().is_some_and(|r| r.starts_with("left as it is: ")), "{row:?}");
    assert!(wiki.join("Backups.md").is_file(), "the notes are still written");
    std::fs::write(wiki.join("_Index.md"), "# mine\n").unwrap();
    upgrade_at_start(&path).expect("start pass");
    let idx = std::fs::read_to_string(wiki.join("_Index.md")).unwrap();
    assert!(idx.starts_with("# mine\n") && idx.contains("[[Backups]]") && idx.contains("[[About my person]]"), "{idx}");
}

/// What the hire API shows of the kessel template (the hire's template,
/// the list and picker card, `show`) names it by the brand's name for its
/// server agent: a partner's build never says "Kessel"; brand k2 and k5
/// still do. Its id stays `kessel`.
#[test]
fn the_hire_api_shows_the_kessel_template_by_the_brand_s_agent_name() {
    use crate::hire::HireCaller;
    let ours = super::shown_name(&kessel());
    assert_eq!(ours, crate::brand::SERVER_AGENT_NAME);
    if ["k2", "k5"].contains(&crate::brand::BRAND_ID) {
        assert_eq!(ours, "Kessel", "brand k2 and k5 keep the name");
    }

    let partner = "Server Assistant";
    let _partner = PartnerName::set(partner);
    let t = kessel();
    let r = TemplateRef::of(&t);
    assert_eq!((r.id.as_str(), r.name.as_str()), ("kessel", partner));
    let card = t.summary_json();
    assert_eq!((card["id"].as_str(), card["name"].as_str()), (Some("kessel"), Some(partner)), "{card}");
    let listed = list_json(true).expect("list");
    let entry = listed["templates"].as_array().expect("templates").iter().find(|x| x["id"] == "kessel").expect("kessel listed").clone();
    assert_eq!(entry["name"].as_str(), Some(partner), "{entry}");
    let shown = show_json("kessel", false).expect("show");
    assert_eq!(shown["template"]["name"].as_str(), Some(partner), "{shown}");

    let home = crate::test_env::TempHome::new();
    crate::db::init_for_tests();
    let tag = &uuid::Uuid::new_v4().simple().to_string()[..10];
    let path = home.path().join("agents").join(format!("assistant-{tag}")).to_string_lossy().into_owned();
    let req = ApplyRequest { path: Some(path), name: Some(partner.into()), ..ApplyRequest::new("kessel") };
    let out = apply(&req, &HireCaller::Owner).expect("hire");
    let json = serde_json::to_string(&out.template).expect("json");
    assert!(json.contains(partner) && !json.contains("Kessel"), "{json}");
}

// ── upgrades never write over the person's own files, and use the wiki's
//    approved place ─────────────────────────────────────────────────────

/// A Kessel hired now, then made to look as the previous version left it:
/// version 2, and none of `drop` (note ids) written by the template.
fn kessel_at_v2(drop: &[&str]) -> (crate::test_env::TempHome, String) {
    use crate::hire::HireCaller;
    let home = crate::test_env::TempHome::new();
    crate::db::init_for_tests();
    let tag = &uuid::Uuid::new_v4().simple().to_string()[..10];
    let path = home.path().join("agents").join(format!("kessel-{tag}")).to_string_lossy().into_owned();
    let r = ApplyRequest { path: Some(path.clone()), name: Some("Kessel".into()), ..ApplyRequest::new("kessel") };
    apply(&r, &HireCaller::Owner).expect("hire");
    let wiki = Path::new(&path).join(".k2/wiki");
    let mut l = lock::read(&path).unwrap().expect("lock");
    l.version = 2;
    for n in drop {
        std::fs::remove_file(wiki.join(n)).unwrap();
        l.files.remove(&format!(".k2/wiki/{n}"));
    }
    lock::write(&path, &l).unwrap();
    std::fs::write(wiki.join("_Index.md"), "# _Index\n").unwrap();
    (home, path)
}

/// The person's own files under a new note's name are left exactly as they
/// are (one isn't UTF-8 text, one is a link); the template claims neither
/// (no checksum, no index line). A note that is really missing is added,
/// once.
#[cfg(unix)]
#[test]
fn an_upgrade_never_writes_over_the_person_s_own_file_under_a_new_note_s_name() {
    let (home, path) = kessel_at_v2(&["Backups.md", "Getting help.md", "Your phone.md"]);
    let wiki = Path::new(&path).join(".k2/wiki");
    let mine: &[u8] = b"# my backups \xe9\n";
    std::fs::write(wiki.join("Backups.md"), mine).unwrap();
    let target = home.path().join("my-help.md");
    std::fs::write(&target, "# my help\n").unwrap();
    std::os::unix::fs::symlink(&target, wiki.join("Getting help.md")).unwrap();

    let rep = upgrade(&path, None, "test", false, false).expect("upgrade");
    assert_eq!(std::fs::read(wiki.join("Backups.md")).unwrap(), mine, "the person's Backups.md was changed");
    assert!(std::fs::symlink_metadata(wiki.join("Getting help.md")).unwrap().file_type().is_symlink(), "the link was replaced");
    assert_eq!(std::fs::read_link(wiki.join("Getting help.md")).unwrap(), target);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "# my help\n", "the link's target was changed");
    for n in ["Backups.md", "Getting help.md"] {
        let row = rep.rows.iter().find(|r| r.target == format!(".k2/wiki/{n}")).unwrap_or_else(|| panic!("no row for {n}: {:?}", rep.rows));
        assert!(row.reason.as_deref().is_some_and(|r| r.starts_with("left as it is: ")), "{n}: {row:?}");
    }
    let l = lock::read(&path).unwrap().unwrap();
    for n in ["Backups.md", "Getting help.md"] {
        assert!(!l.files.contains_key(&format!(".k2/wiki/{n}")), "the template claims {n}");
        assert!(!l.index_owed.iter().any(|o| o == n), "an index line is owed for {n}");
    }
    let idx = std::fs::read_to_string(wiki.join("_Index.md")).unwrap();
    assert!(!idx.contains("[[Backups]]") && !idx.contains("[[Getting help]]"), "{idx}");
    assert!(wiki.join("Your phone.md").is_file(), "the missing note is added");
    assert!(l.files.contains_key(".k2/wiki/Your phone.md"));
    assert_eq!(idx.matches("[[Your phone]]").count(), 1, "{idx}");
    let again = upgrade_at_start(&path).expect("again").expect("has a template");
    assert!(!again.changed, "{:?}", again.rows);
    assert_eq!(std::fs::read_to_string(wiki.join("_Index.md")).unwrap(), idx);
}

/// Move `<ws>/.k2/wiki` to `<home>/<name>` and leave a link in its place.
#[cfg(unix)]
fn link_wiki(home: &crate::test_env::TempHome, path: &str, name: &str) -> std::path::PathBuf {
    let wiki = Path::new(path).join(".k2/wiki");
    let away = home.path().join(name);
    std::fs::rename(&wiki, &away).unwrap();
    std::os::unix::fs::symlink(&away, &wiki).unwrap();
    away
}

/// A linked wiki the owner approved: the upgrade writes the new note and
/// its index line in the link's target.
#[cfg(unix)]
#[test]
fn an_upgrade_writes_in_an_approved_linked_wiki() {
    let (home, path) = kessel_at_v2(&["Backups.md"]);
    let away = link_wiki(&home, &path, "shared-wiki");
    crate::wiki::location::approve(Path::new(&path)).expect("approve");
    upgrade(&path, None, "test", false, false).expect("upgrade");
    assert!(away.join("Backups.md").is_file(), "the note lands in the approved target");
    assert!(std::fs::read_to_string(away.join("_Index.md")).unwrap().contains("[[Backups]]"));
    assert!(std::fs::symlink_metadata(Path::new(&path).join(".k2/wiki")).unwrap().file_type().is_symlink());
}

/// A linked wiki no one approved: nothing is written through the link, the
/// report says why, and the index lines already owed stay owed.
#[cfg(unix)]
#[test]
fn an_upgrade_writes_nothing_through_an_unapproved_linked_wiki() {
    let (home, path) = kessel_at_v2(&["Backups.md"]);
    let mut l = lock::read(&path).unwrap().unwrap();
    l.index_owed = vec!["Getting help.md".into()];
    lock::write(&path, &l).unwrap();
    let away = link_wiki(&home, &path, "someone-elses-wiki");
    let before: BTreeSet<String> = std::fs::read_dir(&away).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    let index_before = std::fs::read(away.join("_Index.md")).unwrap();
    let rep = upgrade(&path, None, "test", false, false).expect("the upgrade still runs");
    let after: BTreeSet<String> = std::fs::read_dir(&away).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(before, after, "a file was written through the link");
    assert_eq!(std::fs::read(away.join("_Index.md")).unwrap(), index_before);
    assert!(
        rep.rows.iter().any(|r| r.target.starts_with(".k2/wiki/") && r.reason.as_deref().is_some_and(|x| x.starts_with("left as it is: "))),
        "{:?}",
        rep.rows
    );
    let l = lock::read(&path).unwrap().unwrap();
    assert!(l.index_owed.iter().any(|o| o == "Getting help.md"), "the owed line was dropped: {:?}", l.index_owed);
    assert!(!l.files.contains_key(".k2/wiki/Backups.md"), "the template claims a note it didn't write");
}

/// A note the index owes a line for that can't be looked at (here a folder
/// in its place) is not taken as deleted: the line stays owed.
#[test]
fn an_owed_line_stays_owed_while_its_note_can_t_be_looked_at() {
    let (_home, path) = older_kessel(Some(b"\xff"));
    upgrade(&path, None, "test", false, false).expect("upgrade");
    let wiki = Path::new(&path).join(".k2/wiki");
    std::fs::remove_file(wiki.join("Backups.md")).unwrap();
    std::fs::create_dir(wiki.join("Backups.md")).unwrap();
    std::fs::write(wiki.join("_Index.md"), "# _Index\n").unwrap();
    upgrade_at_start(&path).expect("start pass");
    assert_eq!(std::fs::read_to_string(wiki.join("_Index.md")).unwrap(), "# _Index\n");
    let l = lock::read(&path).unwrap().unwrap();
    assert!(l.index_owed.iter().any(|o| o == "Backups.md"), "{:?}", l.index_owed);
}

/// The index write fails part way (a full disk): the person's index is
/// left whole and reported, the lines stay owed, and a later pass adds
/// each template link exactly once.
#[test]
fn a_failed_index_write_keeps_the_person_s_index_and_a_retry_adds_each_link_once() {
    let mine = "# _Index\n\n- [[My own note]] my own words\n";
    let (_home, path) = older_kessel(Some(mine.as_bytes()));
    let idx = Path::new(&path).join(".k2/wiki/_Index.md");
    {
        let _fail = crate::confined_fs::FailStagedWrite::after(3);
        let rep = upgrade(&path, None, "test", false, false).expect("the upgrade still runs");
        let row = index_row(&rep).unwrap_or_else(|| panic!("no index row: {:?}", rep.rows));
        assert!(row.reason.as_deref().is_some_and(|r| r.starts_with("left as it is: ")), "{row:?}");
    }
    assert_eq!(std::fs::read_to_string(&idx).unwrap(), mine, "the person's index was cut");
    let l = lock::read(&path).unwrap().unwrap();
    assert!(l.index_owed.iter().any(|n| n == "Backups.md"), "{:?}", l.index_owed);
    upgrade_at_start(&path).expect("start pass").expect("has a template");
    let line = format!("- [[Backups]] (from the {} template)\n", crate::brand::SERVER_AGENT_NAME);
    let now = std::fs::read_to_string(&idx).unwrap();
    assert_eq!(now, format!("{mine}{line}"));
    assert_eq!(now.matches("[[Backups]]").count(), 1);
    let again = upgrade_at_start(&path).expect("again").expect("has a template");
    assert!(!again.changed, "{:?}", again.rows);
    assert_eq!(std::fs::read_to_string(&idx).unwrap(), now);
}

/// A note too big to be one of ours is not read whole: the wiki reports
/// it instead of loading it.
#[test]
fn the_template_wiki_reads_no_note_past_the_size_cap() {
    let home = crate::test_env::TempHome::new();
    let ws = home.path().join("agents").join(format!("cap-{}", &uuid::Uuid::new_v4().simple().to_string()[..10]));
    std::fs::create_dir_all(ws.join(".k2/wiki")).unwrap();
    let big = vec![b'x'; crate::wiki::MAX_NOTE_BYTES as usize + 1];
    std::fs::write(ws.join(".k2/wiki/Big.md"), &big).unwrap();
    std::fs::write(ws.join(".k2/wiki/Small.md"), b"# small\n").unwrap();
    let w = crate::wiki::TemplateWiki::of(&ws).expect("the wiki");
    assert!(matches!(w.entry("Small.md"), crate::wiki::TemplateEntry::File(b) if b == b"# small\n"));
    match w.entry("Big.md") {
        crate::wiki::TemplateEntry::Other(why) => assert!(why.contains("too big"), "{why}"),
        crate::wiki::TemplateEntry::File(b) => panic!("read {} bytes past the cap", b.len()),
        crate::wiki::TemplateEntry::Missing => panic!("a file that is there reads as missing"),
    }
}
