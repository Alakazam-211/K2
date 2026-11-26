//! `targets` against the targets checks as they were before the tools binary: the kit's
//! tools/check-targets.sh (the part runner) and a pack's scripts/check-targets.sh (the part
//! scripts), their inline Python run with each row's settings over the row's tree, from
//! tests/data/targets/targets.tsv (generated twice, byte-equal, in a job). The exit
//! code, stdout and stderr are the old check's, byte for byte, but for the rows that met a
//! difference between the two shapes, which now read as one (the table's second comment line
//! names them); a pack's md5 line is pinned apart, from tests/data/targets/md5.tsv. Each
//! behaviour the shapes share has a row in each shape below.

mod common;
use common::*;

const TABLE: &str = include_str!("data/targets/targets.tsv");
const MD5: &str = include_str!("data/targets/md5.tsv");
const FLOOR: usize = 400;
const MD5_FLOOR: usize = 6;

#[test]
fn every_stand_in_tree_judges_as_the_old_check() {
    let rows = rows(TABLE);
    let mut wrong = Vec::new();
    for r in &rows {
        let (case, shape, extra, parts, key, landing) = (
            &r[0],
            &r[1],
            unescape(&r[2]),
            unescape(&r[3]),
            unescape(&r[4]),
            &r[5],
        );
        let (old_code, old_out, old_err) = (&r[6], unescape(&r[7]), unescape(&r[8]));
        let t = Temp::new("targets");
        let root = t.path().join("root");
        std::fs::create_dir(&root).unwrap();
        for f in &r[9..] {
            let (p, c) = f.split_once('=').expect("PATH=CONTENT");
            let full = root.join(unescape(p));
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(&full, unescape(c)).unwrap();
        }
        let mut args: Vec<String> = vec!["targets".into(), "root".into()];
        match shape.as_str() {
            "kit" => args.extend(
                [
                    "--runner",
                    "tools/tests/full.sh",
                    "--rows",
                    "tools/targets.txt",
                ]
                .map(String::from),
            ),
            "pack" => {
                args.extend(["--rows", "scripts/targets.txt"].map(String::from));
                for p in parts.split_whitespace() {
                    args.extend(["--part".to_string(), p.to_string()]);
                }
            }
            other => panic!("{case}: no shape {other}"),
        }
        for e in extra.split_whitespace() {
            args.extend(["--extra".to_string(), e.to_string()]);
        }
        if !key.is_empty() {
            args.extend(["--fuzz-key".to_string(), key.clone()]);
        }
        if landing != "-" {
            args.extend(["--landing".to_string(), unescape(landing)]);
        }
        let argv: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = run(&argv, b"", &[], t.path());
        let want_code: i32 = old_code.parse().unwrap();
        let (got_out, got_err) = (text(&out.stdout), text(&out.stderr));
        if out.code != want_code || got_out != old_out || got_err != old_err {
            wrong.push(format!(
                "{case}: want exit {want_code} {old_out:?} {old_err:?}, got exit {} {got_out:?} {got_err:?}",
                out.code
            ));
        }
    }
    report("targets.tsv", rows.len(), FLOOR, wrong);
}

#[test]
fn every_md5_line_is_the_old_checks() {
    // a template row may start with `#!`: only `# ` lines are the table's comments
    let rows: Vec<Vec<String>> = MD5
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with("# "))
        .map(|l| l.split('\t').map(str::to_string).collect())
        .collect();
    let mut wrong = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        let (tmpl, st, line) = (unescape(&r[0]), &r[1], unescape(&r[2]));
        let t = Temp::new("targets-md5");
        let root = t.path().join("root");
        std::fs::create_dir_all(root.join("scripts")).unwrap();
        std::fs::write(root.join("Cargo.toml"), "[workspace]\nmembers = []\n").unwrap();
        std::fs::write(root.join("scripts/targets.txt"), "").unwrap();
        std::fs::write(t.path().join("check-targets.sh"), &tmpl).unwrap();
        if st != "-" {
            std::fs::write(t.path().join("test-check-targets.sh"), unescape(st)).unwrap();
        }
        let out = run(
            &[
                "targets",
                "root",
                "--rows",
                "scripts/targets.txt",
                "--template",
                "check-targets.sh",
                "--self-test",
                "test-check-targets.sh",
            ],
            b"",
            &[],
            t.path(),
        );
        let got = text(&out.stdout);
        let second = got.lines().nth(1).unwrap_or("").to_string();
        if out.code != 0 || second != line {
            wrong.push(format!(
                "row {i}: want {line:?}, got exit {} {got:?}",
                out.code
            ));
        }
    }
    report("md5.tsv", rows.len(), MD5_FLOOR, wrong);
}

#[test]
fn the_first_member_is_its_folder_and_package() {
    let t = Temp::new("targets-first");
    let root = t.path().join("root");
    for (p, c) in [
        (
            "Cargo.toml",
            "[workspace]\nmembers = [\"crates/*\", \"tools/x\"]\n",
        ),
        ("crates/b/Cargo.toml", "[package]\nname = \"pk-b\"\n"),
        ("crates/a/Cargo.toml", "[package]\nname = \"pk-a\"\n"),
        ("tools/x/Cargo.toml", "[package]\nname = \"pk-x\"\n"),
    ] {
        let full = root.join(p);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, c).unwrap();
    }
    let out = run(&["targets", "root", "--first-member"], b"", &[], t.path());
    assert_eq!(
        (out.code, text(&out.stdout)),
        (0, "crates/a pk-a\n".to_string()),
        "{}",
        text(&out.stderr)
    );
}

// ---- the behaviours the two shapes share --------------------------------------------------
//
// Each one in both shapes: the kit's part runner (`--runner`: the part is an arm of
// tools/tests/full.sh) and a pack's part scripts (`--part`: the part is scripts/check.sh), with
// one part, `check`, running the case's command.

#[derive(Clone, Copy, Debug)]
enum Shape {
    Kit,
    Pack,
}

const WS: &str = "[workspace]\nmembers = [\"crates/*\"]\nresolver = \"2\"\n";
const PK_A: &str = "[package]\nname = \"pk-a\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const PK_B: &str = "[package]\nname = \"pk-b\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const PK_X: &str =
    "[package]\nname = \"pk-x\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n";
const LIB: &str = "pub fn f() {}\n";
/// The rows of pk-a's and pk-b's libs and doc examples, each run by part `check`.
const BOTH_RUN: &str = "pk-a|lib|pk_a||check
pk-a|doctest|pk_a||check
pk-b|lib|pk_b||check
pk-b|doctest|pk_b||check
";
const KINDS: [&str; 8] = [
    "new",
    "stale",
    "unselected",
    "feature",
    "ignore",
    "pending",
    "format",
    "unreadable",
];

/// What the check says of a workspace of crates/a (pk-a) and crates/b (pk-b), each a lib with
/// no doc examples, with `files` on top (a path given again replaces the stand-in's), in
/// `shape`, with `rows` as its targets list, `cmd` as part `check`'s command and `extra` as its
/// `--extra` manifests: the exit code, the findings (`check-targets: KIND: WHAT`, the targets
/// list's path written `{tp}`) and the whole output.
fn judge(
    shape: Shape,
    cmd: &str,
    rows: &str,
    files: &[(&str, &str)],
    extra: &[&str],
) -> (i32, Vec<String>, String) {
    let (tp, part_file, part_text) = match shape {
        Shape::Kit => (
            "tools/targets.txt",
            "tools/tests/full.sh",
            format!(
                "#!/bin/sh\nset -eu\ncase ${{PART:-all}} in\n  check)\n    {cmd}\n    ;;\nesac\n"
            ),
        ),
        Shape::Pack => (
            "scripts/targets.txt",
            "scripts/check.sh",
            format!("#!/bin/sh\nset -eu\n{cmd}\n"),
        ),
    };
    let mut all: Vec<(String, String)> = vec![
        ("Cargo.toml".into(), WS.into()),
        ("crates/a/Cargo.toml".into(), PK_A.into()),
        ("crates/a/src/lib.rs".into(), LIB.into()),
        ("crates/b/Cargo.toml".into(), PK_B.into()),
        ("crates/b/src/lib.rs".into(), LIB.into()),
        (tp.into(), rows.into()),
        (part_file.into(), part_text),
    ];
    for (p, c) in files {
        all.retain(|(q, _)| q != p);
        all.push((p.to_string(), c.to_string()));
    }
    let t = Temp::new("targets-shared");
    let root = t.path().join("root");
    for (p, c) in &all {
        let full = root.join(p);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, c).unwrap();
    }
    let mut args: Vec<String> = ["targets", "root", "--rows", tp].map(String::from).to_vec();
    match shape {
        Shape::Kit => args.extend(["--runner".to_string(), part_file.to_string()]),
        Shape::Pack => args.extend(["--part".to_string(), format!("check={part_file}")]),
    }
    for e in extra {
        args.extend(["--extra".to_string(), e.to_string()]);
    }
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = run(&argv, b"", &[], t.path());
    let all_out = format!("{}{}", text(&out.stdout), text(&out.stderr));
    let found = all_out
        .lines()
        .filter(|l| {
            KINDS
                .iter()
                .any(|k| l.starts_with(&format!("check-targets: {k}: ")))
        })
        .map(|l| l.replace(tp, "{tp}"))
        .collect();
    (out.code, found, all_out)
}

macro_rules! in_both_shapes {
    ($($kit:ident, $pack:ident => $case:ident;)*) => {$(
        #[test]
        fn $kit() {
            $case(Shape::Kit)
        }
        #[test]
        fn $pack() {
            $case(Shape::Pack)
        }
    )*};
}

in_both_shapes! {
    exclude_is_read_kit, exclude_is_read_pack => exclude_is_read;
    no_default_features_is_read_kit, no_default_features_is_read_pack => no_default_features_is_read;
    root_manifest_is_read_kit, root_manifest_is_read_pack => root_manifest_is_read;
    dependency_without_defaults_kit, dependency_without_defaults_pack => dependency_without_defaults;
    one_line_doc_attribute_kit, one_line_doc_attribute_pack => one_line_doc_attribute;
    should_tags_as_rustdoc_kit, should_tags_as_rustdoc_pack => should_tags_as_rustdoc;
    excluded_feature_row_kit, excluded_feature_row_pack => excluded_feature_row;
    extra_manifest_with_package_kit, extra_manifest_with_package_pack => extra_manifest_with_package;
}

/// `--exclude pk-b`: the part doesn't run pk-b's targets.
fn exclude_is_read(shape: Shape) {
    let cmd = "cargo test --workspace --exclude pk-b";
    let (code, found, out) = judge(shape, cmd, BOTH_RUN, &[], &[]);
    let want = [
        "check-targets: unselected: {tp}:3: pk-b|lib|pk_b||check (part check doesn't run it with no features)",
        "check-targets: unselected: {tp}:4: pk-b|doctest|pk_b||check (part check doesn't run it with no features)",
    ];
    assert_eq!(
        (code, found),
        (1, want.map(String::from).to_vec()),
        "{shape:?}: --exclude must be read\n{out}"
    );
}

/// `--no-default-features`: the part doesn't turn on pk-a's default feature `fa`.
fn no_default_features_is_read(shape: Shape) {
    let rows = "pk-a|lib|pk_a||check
pk-a|doctest|pk_a||check
pk-a|feature|default||product: the default set
pk-a|feature|fa||check
pk-b|lib|pk_b||excluded: not this part's
pk-b|doctest|pk_b||excluded: no doc examples
";
    let a = format!("{PK_A}\n[features]\ndefault = [\"fa\"]\nfa = []\n");
    let cmd = "cargo test -p pk-a --no-default-features";
    let (code, found, out) = judge(shape, cmd, rows, &[("crates/a/Cargo.toml", &a)], &[]);
    let want =
        ["check-targets: feature: {tp}:4: pk-a|feature|fa||check (part check doesn't enable it)"];
    assert_eq!(
        (code, found),
        (1, want.map(String::from).to_vec()),
        "{shape:?}: --no-default-features must be read\n{out}"
    );
}

/// `--manifest-path Cargo.toml` at a workspace root: the part runs every member.
fn root_manifest_is_read(shape: Shape) {
    let cmd = "cargo test --manifest-path Cargo.toml";
    let (code, found, out) = judge(shape, cmd, BOTH_RUN, &[], &[]);
    assert_eq!(
        (code, found),
        (0, Vec::<String>::new()),
        "{shape:?}: a root manifest must select the workspace's members\n{out}"
    );
}

/// pk-a takes pk-b with `default-features = false`: pk-b's default feature `bd` isn't on.
fn dependency_without_defaults(shape: Shape) {
    let rows = "pk-a|lib|pk_a||check
pk-a|doctest|pk_a||check
pk-b|lib|pk_b||excluded: built as pk-a's dependency only
pk-b|doctest|pk_b||excluded: no doc examples
pk-b|feature|bd||check
pk-b|feature|default||product: the default set
";
    let a =
        format!("{PK_A}\n[dependencies]\npk-b = {{ path = \"../b\", default-features = false }}\n");
    let b = format!("{PK_B}\n[features]\ndefault = [\"bd\"]\nbd = []\n");
    let files = [
        ("crates/a/Cargo.toml", a.as_str()),
        ("crates/b/Cargo.toml", b.as_str()),
    ];
    let (code, found, out) = judge(shape, "cargo test -p pk-a", rows, &files, &[]);
    let want =
        ["check-targets: feature: {tp}:5: pk-b|feature|bd||check (part check doesn't enable it)"];
    assert_eq!(
        (code, found),
        (1, want.map(String::from).to_vec()),
        "{shape:?}: a dependency's default-features = false must be kept\n{out}"
    );
}

/// `#![doc = "..."]` ending on its line, with no code fence and no included file: no doc
/// example.
fn one_line_doc_attribute(shape: Shape) {
    let rows = "pk-a|lib|pk_a||check
pk-a|doctest|pk_a||excluded: no doc examples
pk-b|lib|pk_b||check
pk-b|doctest|pk_b||check
";
    let lib = "#![doc = \"The a crate.\"]\npub fn f() {}\n";
    let cmd = "cargo test --workspace";
    let (code, found, out) = judge(shape, cmd, rows, &[("crates/a/src/lib.rs", lib)], &[]);
    assert_eq!(
        (code, found),
        (0, Vec::<String>::new()),
        "{shape:?}: a one-line doc attribute is no doc example\n{out}"
    );
}

/// A fence tagged `should_fail` (a `should_` tag other than rustdoc's own expected-failure tag):
/// rustdoc reads an unknown tag as another language, so the block isn't a doc example.
fn should_tags_as_rustdoc(shape: Shape) {
    let rows = "pk-a|lib|pk_a||check
pk-a|doctest|pk_a||excluded: no doc examples
pk-b|lib|pk_b||check
pk-b|doctest|pk_b||check
";
    let lib = "//! The a crate.\n//!\n//! ```should_fail\n//! not Rust to rustdoc\n//! ```\npub fn f() {}\n";
    let cmd = "cargo test --workspace";
    let (code, found, out) = judge(shape, cmd, rows, &[("crates/a/src/lib.rs", lib)], &[]);
    assert_eq!(
        (code, found),
        (0, Vec::<String>::new()),
        "{shape:?}: a should_fail fence is no doc example\n{out}"
    );
}

/// A feature row `excluded: REASON`: no part needs to enable the feature.
fn excluded_feature_row(shape: Shape) {
    let rows = format!("{BOTH_RUN}pk-a|feature|fa||excluded: no part tests it\n");
    let a = format!("{PK_A}\n[features]\nfa = []\n");
    let cmd = "cargo test --workspace";
    let (code, found, out) = judge(shape, cmd, &rows, &[("crates/a/Cargo.toml", &a)], &[]);
    assert_eq!(
        (code, found),
        (0, Vec::<String>::new()),
        "{shape:?}: an excluded feature row needs no part\n{out}"
    );
}

/// `--extra PATH?PACKAGE`: PATH is read when it's there; when it isn't (a crate a release cut
/// leaves out), PACKAGE's rows are set aside.
fn extra_manifest_with_package(shape: Shape) {
    let rows = format!(
        "{BOTH_RUN}pk-x|lib|pk_x||check\npk-x|doctest|pk_x||check\npk-gone|lib|pk_gone||check\n"
    );
    let cmd = "cargo test --workspace\n    cargo test --manifest-path tools/x/Cargo.toml";
    let files = [("tools/x/Cargo.toml", PK_X), ("tools/x/src/lib.rs", LIB)];
    let extra = ["tools/x/Cargo.toml?pk-x", "tools/gone/Cargo.toml?pk-gone"];
    let (code, found, out) = judge(shape, cmd, &rows, &files, &extra);
    assert_eq!(
        (code, found),
        (0, Vec::<String>::new()),
        "{shape:?}: an extra manifest PATH?PACKAGE must be read\n{out}"
    );
}
