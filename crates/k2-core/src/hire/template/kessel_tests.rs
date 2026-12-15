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
const BRANDS: &[&str] = &["k2", "k5", "xy"];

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
        if b.id == "xy" {
            let every: String = texts.iter().flat_map(|(_, l)| l.iter().map(|l| format!("{}\n", l.text))).collect();
            for ours in ["K2", "K5", "Kessel", "Alakazam", "github", "GitHub"] {
                assert!(!names_word(&every, ours), "the partner's Kessel names {ours}:\n{every}");
            }
            assert!(every.contains("Globex Desk"), "{every}");
        }
    }
}

/// This build's brand placeholders are the brand file's (the matrix above
/// reads the files the same way).
#[test]
fn this_build_fills_the_brand_values_from_its_brand_file() {
    let id = crate::brand::BRAND_ID;
    if !BRANDS.contains(&id) {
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

/// Every command the `study updates` page and Kessel's texts name is one
/// the CLI has, and every `study <topic>` a page it has: a renamed or
/// dropped command fails here.
#[test]
fn every_command_kessel_and_the_updates_page_name_exists() {
    let path = repo().join("src/shared/cli-catalog.generated.json");
    let catalog: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))).expect("the catalog is JSON");
    let names: BTreeSet<String> = catalog["k2"]["commands"].as_array().expect("commands").iter().filter_map(|c| c["name"].as_str().map(str::to_string)).collect();
    let topics: BTreeSet<String> = catalog["study"].as_array().expect("study").iter().filter_map(|s| s["id"].as_str().map(str::to_string)).collect();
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
            let known = (1..=words.len()).rev().any(|n| names.contains(&words[..n].join(" ")));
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
        .map(|n| format!("- [[{}]] (from the Kessel template)\n", n.trim_end_matches(".md")))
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
