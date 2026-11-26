//! The mutant list, read as data from `tools/sweep/mutants.json`.
//!
//! The file holds `blocks`, each a run of rows for one group, in the order the sweep takes them; a
//! group's rows are its blocks' rows, in order. A row is `[name, path, find, replace]`: `find`
//! must occur exactly once in `path`; or `[name, path, find, replace, nth]`: `find` must occur
//! more than `nth` times, and the `nth` (0-based) is replaced. A row in `BOTH` is `[name, [[path,
//! find, replace], ...], vector]`: every edit must apply, each `find` exactly once, and the named
//! vector must be in the failure text. A string among the rows is a note, for the reader only.
//! `equivalent` lists the survivors that don't fail the sweep, with why; `expect_abort` the only
//! rows that may end in a signal, counted apart.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::Value;

/// The groups, in the order a full sweep takes their rows.
pub const GROUPS: &[&str] = &[
    "MUT",
    "NUM_RUST",
    "NUM_JS",
    "PROP",
    "SCRIPT",
    "VERB",
    "BOTH",
    "FID",
    "MERGE",
    "HEADER",
    "BRIDGE_ROWS",
    "BRIDGE_FACTS",
    "BRIDGE_ARGS",
    "BRIDGE_SCRIPTS",
    "BRIDGE_PARSE",
    "BRIDGE_RUN",
];

/// A run of a group's rows: the group, and the rows from..to (`END`: to its end).
pub type Slice = (&'static str, usize, usize);

const END: usize = usize::MAX;
const BRIDGE: &[Slice] = &[
    ("BRIDGE_ROWS", 0, END),
    ("BRIDGE_FACTS", 0, END),
    ("BRIDGE_ARGS", 0, END),
    ("BRIDGE_SCRIPTS", 0, END),
    ("BRIDGE_PARSE", 0, END),
    ("BRIDGE_RUN", 0, END),
];
const FORMAT: &[Slice] = &[
    ("MUT", 0, END),
    ("NUM_RUST", 0, END),
    ("NUM_JS", 0, END),
    ("PROP", 0, END),
    ("SCRIPT", 0, END),
];

/// A name, or a part of the list: each a run of groups, or of a group's rows (`from..to`). The
/// whole list can take longer than one job may run, so `@part1`, `@part2` and `@part3` share it
/// out: a run stops unless they add up to the whole of it, with no overlap.
pub const PARTS: &[(&str, &[Slice])] = &[
    ("@format", FORMAT),
    ("@verbs", &[("VERB", 0, END)]),
    ("@both", &[("BOTH", 0, END)]),
    ("@fidelity", &[("FID", 0, END)]),
    ("@merge", &[("MERGE", 0, END)]),
    ("@header", &[("HEADER", 0, END)]),
    (
        "@bridge-rows",
        &[
            ("BRIDGE_ROWS", 0, END),
            ("BRIDGE_FACTS", 0, END),
            ("BRIDGE_ARGS", 0, END),
            ("BRIDGE_SCRIPTS", 0, END),
        ],
    ),
    ("@bridge-report", &[("BRIDGE_ROWS", 0, END)]),
    ("@bridge-report-a", &[("BRIDGE_ROWS", 0, 60)]),
    ("@bridge-report-b", &[("BRIDGE_ROWS", 60, END)]),
    (
        "@bridge-pack",
        &[
            ("BRIDGE_FACTS", 0, END),
            ("BRIDGE_ARGS", 0, END),
            ("BRIDGE_SCRIPTS", 0, END),
        ],
    ),
    ("@bridge-parse", &[("BRIDGE_PARSE", 0, END)]),
    ("@bridge-run", &[("BRIDGE_RUN", 0, END)]),
    ("@bridge", BRIDGE),
    ("@part1", FORMAT),
    (
        "@part2",
        &[
            ("VERB", 0, END),
            ("BOTH", 0, END),
            ("FID", 0, END),
            ("MERGE", 0, END),
            ("HEADER", 0, END),
        ],
    ),
    ("@part3", BRIDGE),
];

/// One edit: `old` becomes `new` in `path`, a path from the repo root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub path: String,
    pub old: String,
    pub new: String,
}

/// One mutant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// One edit, at the only match or, with `nth`, at the `nth` (0-based).
    One {
        name: String,
        edit: Edit,
        nth: Option<usize>,
    },
    /// Edits that all apply, and the vector the failure text must name.
    Both {
        name: String,
        edits: Vec<Edit>,
        want: String,
    },
}

impl Row {
    pub fn name(&self) -> &str {
        match self {
            Row::One { name, .. } | Row::Both { name, .. } => name,
        }
    }

    pub fn edits(&self) -> Vec<&Edit> {
        match self {
            Row::One { edit, .. } => vec![edit],
            Row::Both { edits, .. } => edits.iter().collect(),
        }
    }
}

/// The mutant list.
#[derive(Clone, Debug, Default)]
pub struct List {
    groups: BTreeMap<String, Vec<Row>>,
    pub equivalent: BTreeMap<String, String>,
    pub expect_abort: BTreeMap<String, String>,
}

/// Where the list is: beside this crate's manifest.
pub fn default_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("mutants.json")
}

fn text<'a>(v: &'a Value, what: &str) -> Result<&'a str, String> {
    v.as_str()
        .ok_or_else(|| format!("{what}: wanted text, found {v}"))
}

fn fields(path: &Value, old: &Value, new: &Value, what: &str) -> Result<Edit, String> {
    Ok(Edit {
        path: text(path, what)?.to_string(),
        old: text(old, what)?.to_string(),
        new: text(new, what)?.to_string(),
    })
}

fn edit(v: &Value, what: &str) -> Result<Edit, String> {
    match v.as_array().map(Vec::as_slice) {
        Some([path, old, new]) => fields(path, old, new, what),
        _ => Err(format!(
            "{what}: an edit is [path, find, replace], found {v}"
        )),
    }
}

fn reasons(v: &Value, what: &str) -> Result<BTreeMap<String, String>, String> {
    let Some(m) = v.as_object() else {
        return Err(format!("{what}: wanted an object of name: why"));
    };
    m.iter()
        .map(|(k, v)| Ok((k.clone(), text(v, what)?.to_string())))
        .collect()
}

impl List {
    /// Read the list from a file.
    pub fn load(path: &Path) -> Result<List, String> {
        let raw = std::fs::read_to_string(path)
            .map_err(|e| format!("the mutant list {}: {e}", path.display()))?;
        List::parse(&raw).map_err(|e| format!("the mutant list {}: {e}", path.display()))
    }

    /// Read the list from its text.
    pub fn parse(raw: &str) -> Result<List, String> {
        let v: Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
        let mut list = List {
            equivalent: reasons(&v["equivalent"], "equivalent")?,
            expect_abort: reasons(&v["expect_abort"], "expect_abort")?,
            ..List::default()
        };
        let Some(blocks) = v["blocks"].as_array() else {
            return Err("no blocks".to_string());
        };
        for block in blocks {
            let group = text(&block["group"], "a block's group")?;
            if !GROUPS.contains(&group) {
                return Err(format!("a block for no group the sweep runs: {group}"));
            }
            let Some(rows) = block["rows"].as_array() else {
                return Err(format!("a {group} block has no rows"));
            };
            let into = list.groups.entry(group.to_string()).or_default();
            for row in rows {
                if row.is_string() {
                    continue;
                }
                let what = format!("a {group} row");
                let row = match (group, row.as_array().map(Vec::as_slice)) {
                    ("BOTH", Some([name, edits, want])) => Row::Both {
                        name: text(name, &what)?.to_string(),
                        edits: edits
                            .as_array()
                            .ok_or_else(|| format!("{what}: wanted a list of edits"))?
                            .iter()
                            .map(|e| edit(e, &what))
                            .collect::<Result<_, _>>()?,
                        want: text(want, &what)?.to_string(),
                    },
                    ("BOTH", _) => {
                        return Err(format!("{what} is [name, [edits], vector], found {row}"))
                    }
                    (_, Some([name, path, old, new])) => Row::One {
                        name: text(name, &what)?.to_string(),
                        edit: fields(path, old, new, &what)?,
                        nth: None,
                    },
                    (_, Some([name, path, old, new, nth])) => Row::One {
                        name: text(name, &what)?.to_string(),
                        edit: fields(path, old, new, &what)?,
                        nth: Some(
                            nth.as_u64()
                                .ok_or_else(|| format!("{what}: nth is a count, found {nth}"))?
                                as usize,
                        ),
                    },
                    _ => {
                        return Err(format!(
                            "{what} is [name, path, find, replace(, nth)], found {row}"
                        ))
                    }
                };
                into.push(row);
            }
        }
        Ok(list)
    }

    /// A group's rows, in order.
    pub fn group(&self, group: &str) -> &[Row] {
        self.groups.get(group).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Every row, group by group in [`GROUPS`] order.
    pub fn all(&self) -> Vec<&Row> {
        GROUPS.iter().flat_map(|g| self.group(g)).collect()
    }

    /// A part's rows, or none for a name that isn't a part.
    pub fn part(&self, name: &str) -> Option<Vec<&Row>> {
        let (_, slices) = PARTS.iter().find(|(n, _)| *n == name)?;
        let mut rows = Vec::new();
        for (group, from, to) in slices.iter() {
            let all = self.group(group);
            let to = (*to).min(all.len());
            let from = (*from).min(to);
            rows.extend(all[from..to].iter());
        }
        Some(rows)
    }

    /// `parts: @part1=N @part2=N @part3=N whole=N` when the three parts add up to the whole list
    /// with no overlap; else why not.
    pub fn parts_line(&self) -> Result<String, String> {
        let whole: BTreeSet<&str> = self.all().iter().map(|r| r.name()).collect();
        let parts: Vec<Vec<&str>> = ["@part1", "@part2", "@part3"]
            .iter()
            .map(|p| {
                self.part(p)
                    .unwrap_or_default()
                    .iter()
                    .map(|r| r.name())
                    .collect()
            })
            .collect();
        let seen: Vec<&str> = parts.iter().flatten().copied().collect();
        let distinct: BTreeSet<&str> = seen.iter().copied().collect();
        let sizes: Vec<String> = parts.iter().map(|p| p.len().to_string()).collect();
        if seen.len() != distinct.len() || distinct != whole || seen.len() != whole.len() {
            return Err(format!(
                "the parts do not add up: {} of {}",
                sizes.join("+"),
                whole.len()
            ));
        }
        Ok(format!(
            "parts: @part1={} @part2={} @part3={} whole={}",
            parts[0].len(),
            parts[1].len(),
            parts[2].len(),
            whole.len()
        ))
    }

    /// Whether two rows share a name.
    pub fn names_shared(&self) -> bool {
        let all = self.all();
        let names: BTreeSet<&str> = all.iter().map(|r| r.name()).collect();
        names.len() != all.len()
    }
}
