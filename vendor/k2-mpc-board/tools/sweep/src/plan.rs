//! What the sweep runs: the control runs, and for each group (or the rows of a group whose names
//! start with a prefix) the tests that must catch its mutants and how a failure is read.

use std::collections::BTreeMap;

use crate::list::List;

/// How a failing run is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Read {
    /// A cargo test log: a catch is a failure at a line the catch rule counts. `under` is the
    /// folder of the workspace that ran, from the repo root (`bridge/`), or empty.
    Rust { under: &'static str },
    /// A script's or a checker's own output: a catch is its `FAILED <case>: ...` line.
    Script,
}

/// One step of a sweep: the rows of `group` whose names start with `prefix`, against the tests
/// named `tests`. With `build`, the tests are built first, and a mutant they don't build with is
/// BUILD-FAILED.
#[derive(Clone, Copy, Debug)]
pub struct Run {
    pub group: &'static str,
    pub prefix: &'static str,
    pub tests: &'static str,
    pub build: bool,
    pub read: Read,
}

const fn rust(group: &'static str, tests: &'static str, under: &'static str) -> Run {
    Run {
        group,
        prefix: "",
        tests,
        build: true,
        read: Read::Rust { under },
    }
}

const fn script(group: &'static str, prefix: &'static str, tests: &'static str) -> Run {
    Run {
        group,
        prefix,
        tests,
        build: false,
        read: Read::Script,
    }
}

/// The steps, in order. The catch rule's own mutants (`catch-`, `brcatch-`) are read from its
/// self-test's FAILED lines, and that test is built first.
pub const PLAN: &[Run] = &[
    rust("MUT", "rust", ""),
    rust("NUM_RUST", "rust", ""),
    script("NUM_JS", "", "js"),
    rust("PROP", "property", ""),
    rust("VERB", "verbs", ""),
    rust("BOTH", "vector", ""),
    rust("FID", "fidelity", ""),
    rust("MERGE", "merge", ""),
    rust("HEADER", "header", ""),
    rust("BRIDGE_ROWS", "bridge", "bridge/"),
    rust("BRIDGE_FACTS", "facts", ""),
    rust("BRIDGE_ARGS", "args", ""),
    script("BRIDGE_SCRIPTS", "brnokit-", "no-kit"),
    script("BRIDGE_SCRIPTS", "brlic-", "licences"),
    Run {
        build: true,
        ..script("BRIDGE_SCRIPTS", "brcatch-", "catch")
    },
    rust("BRIDGE_PARSE", "bridge", "bridge/"),
    rust("BRIDGE_RUN", "bridge", "bridge/"),
    script("SCRIPT", "forms-", "scripts"),
    script("SCRIPT", "licences-", "licences"),
    Run {
        build: true,
        ..script("SCRIPT", "catch-", "catch")
    },
    script("SCRIPT", "credit-tree-", "credit"),
    script("SCRIPT", "credit-self-", "credit-self"),
];

/// The control runs, in order: each must pass with no mutant before any mutant runs.
pub const CONTROLS: &[&str] = &[
    "rust",
    "property",
    "verbs",
    "fidelity",
    "merge",
    "header",
    "js",
    "scripts",
    "catch",
    "credit",
    "credit-self",
    "bridge",
    "facts",
    "no-kit",
    "args",
    "licences",
];

fn cargo_test(rest: &[&str]) -> Vec<String> {
    ["cargo", "test", "-q", "--locked"]
        .iter()
        .chain(rest)
        .chain(&["--no-fail-fast"])
        .map(|s| s.to_string())
        .collect()
}

fn words(w: &[&str]) -> Vec<String> {
    w.iter().map(|s| s.to_string()).collect()
}

/// The command for the tests named `tests`, run from the repo root. The catch rule's self-test
/// builds this crate in a target folder of its own (`self-test` under the usual one), apart from
/// the sweep's own binary.
pub fn command(tests: &str) -> Vec<String> {
    match tests {
        "rust" => cargo_test(&[
            "--lib", "--test", "vectors", "--test", "package", "--test", "numbers", "--test", "ops",
        ]),
        "property" => cargo_test(&["--test", "decoder_property"]),
        "verbs" => cargo_test(&[
            "--test", "file", "--test", "verbs", "--test", "arrange", "--test", "parity", "--test",
            "merge", "--test", "host_cli",
        ]),
        "fidelity" => cargo_test(&["--test", "fidelity"]),
        "merge" => cargo_test(&["--test", "merge"]),
        "header" => cargo_test(&["--test", "header"]),
        "vector" => cargo_test(&["--test", "vectors", "every_vector_holds"]),
        "js" => words(&["node", "vectors/check.mjs"]),
        "scripts" => words(&["sh", "scripts/test-host-forms.sh"]),
        "licences" => words(&["sh", "scripts/test-licences.sh"]),
        "credit" => words(&["sh", "scripts/check-credit.sh"]),
        "credit-self" => words(&["sh", "scripts/test-credit.sh"]),
        "catch" => {
            let target = std::env::var("CARGO_TARGET_DIR")
                .ok()
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "tools/sweep/target".to_string());
            let target = format!("{target}/self-test");
            cargo_test(&[
                "--manifest-path",
                "tools/sweep/Cargo.toml",
                "--target-dir",
                &target,
            ])
        }
        "bridge" => cargo_test(&["--manifest-path", "bridge/Cargo.toml"]),
        "facts" => cargo_test(&["--test", "facts"]),
        "no-kit" => words(&["sh", "scripts/test-no-kit.sh"]),
        "args" => cargo_test(&["--test", "args", "--test", "group_refusals", "--lib"]),
        other => panic!("no tests named {other}"),
    }
}

/// The rows no step reaches, and those two steps reach: each must be reached once.
pub fn unrouted(list: &List) -> Vec<String> {
    let mut reached: BTreeMap<&str, usize> = BTreeMap::new();
    for run in PLAN {
        for row in list.group(run.group) {
            if row.name().starts_with(run.prefix) {
                *reached.entry(row.name()).or_default() += 1;
            }
        }
    }
    list.all()
        .iter()
        .map(|r| r.name())
        .filter(|n| reached.get(n) != Some(&1))
        .map(str::to_string)
        .collect()
}
