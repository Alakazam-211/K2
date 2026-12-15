use super::*;
use std::path::PathBuf;

/// A file of the repo, from its root.
pub(super) fn repo(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(rel)
}

/// The default brand's file, which every other brand's left-out
/// fields come from.
pub(super) fn default_file() -> PathBuf {
    repo("brand/k2/brand.toml")
}

/// A brand file in a folder of its own under the temp dir, removed
/// when dropped.
pub(super) struct TempBrand {
    dir: PathBuf,
}

impl TempBrand {
    pub(super) fn new(tag: &str, text: Option<&str>) -> TempBrand {
        let dir =
            std::env::temp_dir().join(format!("k2-brand-test-{}-{tag}", std::process::id()));
        if dir.exists() {
            std::fs::remove_dir_all(&dir).expect("clear an old test folder");
        }
        std::fs::create_dir_all(&dir).expect("make the test folder");
        if let Some(text) = text {
            std::fs::write(dir.join("brand.toml"), text).expect("write the test brand file");
        }
        TempBrand { dir }
    }

    pub(super) fn file(&self) -> PathBuf {
        self.dir.join("brand.toml")
    }
}

impl Drop for TempBrand {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The names a brand that isn't ours sets itself ([`SETS_ITS_OWN`]):
/// neutral values, for the test files.
macro_rules! own_names {
    () => {
        "company = \"Initech\"\nlogin = \"Initech Account\"\n"
    };
}

/// The other fields a brand that isn't ours sets itself
/// ([`SETS_ITS_OWN`], [`SETS_ON_PURPOSE`]), as whole tables: neutral
/// values, for the test files.
macro_rules! own_tables {
    () => {
        r#"[zones]
label = "box.ab.example.invalid"
app = "app.ab.example.invalid"
nameservers = ["ns1.example.invalid", "ns2.example.invalid"]
edge_keys = [{ kid = "ab-edge-app-test", pubkey = "Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y=" }]
[control]
connect = "https://connect.example.invalid"
cert = "https://cert.example.invalid/cert"
push = "https://push.example.invalid"
relay = "relay.example.invalid"
relay_list = "https://example.invalid/api/tunnel/relays"
web_api = "https://api.example.invalid"
[feeds]
daemon = "https://updates.example.invalid/ab/daemon-latest.json"
downloads = "https://updates.example.invalid/ab/download"
app_updates = ""
[package]
bundle_id = "invalid.example.ab.app"
update_feed = "https://updates.example.invalid/ab/latest.json"
[machine]
home = ".ab"
[update]
keys = [{ role = "primary", key_id = "25B77D84DA3C24B8", pubkey = "RWS4JDzahH23JaLG/sJZ6ECPc58g2hi5jkdAVvOH/XPJXUPnFf/6A99m" }]
[links]
site = "https://ab.example.invalid"
support_email = "help@ab.example.invalid"
contact_email = "hello@ab.example.invalid"
repo = "https://ab.example.invalid/source"
dashboard = ""
feedback = ""
[mail]
postal = false
[phone]
bundle_id = "invalid.example.ab"
team_id = "ABCDE12345"
push_topic = "invalid.example.ab"
"#
    };
}

/// GOOD's aliases line.
macro_rules! good_aliases {
    () => {
        "aliases = [{ name = \"abc\", mode = \"notice\" }, { name = \"ab1\", mode = \"silent\" }, { name = \"ab2\", mode = \"tombstone\" }]\n"
    };
}

/// A brand file that isn't ours: its names, its command, and the
/// fields such a brand must set; the rest left out.
pub(super) const GOOD: &str = concat!(
    "\nid = \"ab\"\nschema = 1\n[names]\nproduct = \"AB\"\n",
    own_names!(),
    "[cli]\nname = \"ab\"\n",
    good_aliases!(),
    own_tables!(),
);

/// `text`, a brand file with `names.product` and `[cli]`, given the
/// fields a brand that isn't ours sets itself (`own_names!` after the
/// product, `own_tables!` at the end).
fn partner(text: &str) -> String {
    let at = text
        .find("\nproduct = ")
        .expect("the file has names.product")
        + 1;
    let end = at + text[at..].find('\n').expect("the product's line ends") + 1;
    format!(
        "{}{}{}{}",
        &text[..end],
        own_names!(),
        &text[end..],
        own_tables!()
    )
}

/// `GOOD` with `from` replaced by `to` (once; it must be there).
fn good_with(from: &str, to: &str) -> String {
    assert!(GOOD.contains(from), "the good file holds {from:?}");
    GOOD.replacen(from, to, 1)
}

/// Loading `text` fails, and the message names the file and holds `want`.
pub(super) fn refused(tag: &str, text: &str, want: &str) {
    let t = TempBrand::new(tag, Some(text));
    let err = load(&t.file(), &default_file()).expect_err("the brand file is refused");
    assert!(
        err.starts_with(&format!("brand file {}: ", t.file().display())),
        "names the file: {err}"
    );
    assert!(err.contains(want), "{want:?} in: {err}");
}

#[test]
fn a_good_file_gives_the_expected_text() {
    let t = TempBrand::new("good", Some(GOOD));
    let text = render_names(&load(&t.file(), &default_file()).expect("the good file loads"));
    let want = r##"// Written by k2-brand's build script from the brand file. Do not edit.

/// The product's name as a literal, for `concat!` in a `const`.
#[macro_export]
macro_rules! product_name {
    () => {
        "AB"
    };
}

/// The command's name as a literal, for `concat!` in a `const`.
#[macro_export]
macro_rules! cli_name {
    () => {
        "ab"
    };
}

/// The name of the account people sign in with (`names.login`), as a
/// literal, for `concat!` in a `const`.
#[macro_export]
macro_rules! login_name {
    () => {
        "Initech Account"
    };
}

/// A helper program's file name, `<command>-<part>`, as a literal, for
/// `concat!` in a `const`: `helper_name!("agent")`.
#[macro_export]
macro_rules! helper_name {
    ($part:literal) => {
        concat!("ab", "-", $part)
    };
}

/// The product's name, as people read it.
pub const PRODUCT_NAME: &str = product_name!();

/// The command people and agents type.
pub const CLI_NAME: &str = cli_name!();

/// The account people sign in with, as people read it.
pub const LOGIN_NAME: &str = login_name!();

/// The brand's id: its folder under `brand/`.
pub const BRAND_ID: &str = "ab";

/// The brand is ours: k2 or k5, built from this repo's own `brand/<id>`
/// (crates/k2-brand/src/ours.rs). A brand that isn't ours set its own
/// value for every field that names us or reaches us.
pub const IS_OURS: bool = false;

/// Other names the command answers to.
pub const CLI_ALIASES: &[&str] = &["abc", "ab1", "ab2"];

/// The same names, in the same order, each with what it does.
pub const CLI_ALIAS_MODES: &[(&str, AliasMode)] = &[("abc", AliasMode::Notice), ("ab1", AliasMode::Silent), ("ab2", AliasMode::Tombstone)];

/// The brand file's `cli.no_bash`: this build carries no shell CLI
/// (`cli/k2`), no copy and no fallback; the k5 binary is the command.
pub const CLI_NO_BASH: bool = true;

/// First line of the PATH block an install writes into a shell startup
/// file: the product's name.
pub const PATH_BLOCK_BEGIN: &str = "# >>> AB CLI >>>";

/// Last line of the PATH block.
pub const PATH_BLOCK_END: &str = "# <<< AB CLI <<<";

/// Earlier forms of this build's own PATH block markers (begin, end): the
/// command in upper case, when that is not the product's form. An install
/// replaces such a block in place, and the undo removes it.
pub const PATH_BLOCK_EARLIER: &[(&str, &str)] = &[];

/// The fish startup file an install owns (the whole file is its block).
pub const FISH_CONF: &str = "ab-cli.fish";

/// The command's system-wide path: the Linux copy and the root helper's.
pub const SYSTEM_CLI_PATH: &str = "/usr/local/bin/ab";

/// The aliases this brand is retiring (mode notice or tombstone), with the
/// PATH block and fish file their installs left.
pub const RETIRED: &[RetiredName] = &[RetiredName { name: "abc", block_begin: "# >>> ABC CLI >>>", block_end: "# <<< ABC CLI <<<", fish_conf: "abc-cli.fish" }, RetiredName { name: "ab2", block_begin: "# >>> AB2 CLI >>>", block_end: "# <<< AB2 CLI <<<", fish_conf: "ab2-cli.fish" }];
"##;
    assert_eq!(text, want);
}

#[test]
fn no_aliases_gives_empty_lists() {
    for (tag, aliases) in [("empty", "aliases = []\n"), ("absent", "")] {
        let text = good_with(good_aliases!(), aliases);
        let t = TempBrand::new(tag, Some(&text));
        let out = render(&load(&t.file(), &default_file()).expect("loads"));
        assert!(
            out.contains("pub const CLI_ALIASES: &[&str] = &[];\n"),
            "{tag}: {out}"
        );
        assert!(
            out.contains("pub const CLI_ALIAS_MODES: &[(&str, AliasMode)] = &[];\n"),
            "{tag}: {out}"
        );
        assert!(
            out.contains("pub const RETIRED: &[RetiredName] = &[];\n"),
            "{tag}: {out}"
        );
    }
}

/// The default brand's install tokens are today's bytes: the lines in
/// people's shell startup files, the fish file's name, the system path
/// and the helper programs' names. A change to the generator that moves
/// one fails here.
#[test]
fn the_default_brand_gives_todays_install_tokens() {
    let file = default_file();
    let out = render(&load(&file, &file).expect("the default brand file loads"));
    for line in [
        "pub const PATH_BLOCK_BEGIN: &str = \"# >>> K2 CLI >>>\";\n",
        "pub const PATH_BLOCK_END: &str = \"# <<< K2 CLI <<<\";\n",
        "pub const FISH_CONF: &str = \"k2-cli.fish\";\n",
        "pub const SYSTEM_CLI_PATH: &str = \"/usr/local/bin/k2\";\n",
        // Its one alias is silent: nothing to take over.
        "pub const RETIRED: &[RetiredName] = &[];\n",
        // The product's form and the command's form are one text.
        "pub const PATH_BLOCK_EARLIER: &[(&str, &str)] = &[];\n",
        // Helper programs keep today's names (k2-ptyd, k2-daemon, ...).
        "        concat!(\"k2\", \"-\", $part)\n",
    ] {
        assert!(out.contains(line), "{line:?} in:\n{out}");
    }
    assert_eq!(
        install_tokens("k2"),
        InstallTokens {
            block_begin: "# >>> K2 CLI >>>".into(),
            block_end: "# <<< K2 CLI <<<".into(),
            fish_conf: "k2-cli.fish".into(),
        }
    );
    assert_eq!(system_cli_path("k2"), "/usr/local/bin/k2");
}

/// A `notice` or `tombstone` alias is listed under RETIRED with its
/// own tokens; a `silent` one is not.
#[test]
fn a_retiring_alias_is_listed_and_a_silent_one_is_not() {
    let text = "id = \"xy\"\nschema = 1\n[names]\nproduct = \"XY\"\n[cli]\nname = \"xy\"\n\
            aliases = [{ name = \"xyold\", mode = \"notice\" }, { name = \"xy2\", mode = \"silent\" }]\n";
    let text = &partner(text);
    let t = TempBrand::new("retired", Some(text));
    let out = render(&load(&t.file(), &default_file()).expect("loads"));
    let want = "pub const RETIRED: &[RetiredName] = &[RetiredName { name: \"xyold\", \
            block_begin: \"# >>> XYOLD CLI >>>\", block_end: \"# <<< XYOLD CLI <<<\", \
            fish_conf: \"xyold-cli.fish\" }];\n";
    assert!(out.contains(want), "{want:?} in:\n{out}");
    assert!(
        out.contains("pub const PATH_BLOCK_BEGIN: &str = \"# >>> XY CLI >>>\";\n"),
        "{out}"
    );
    assert!(
        out.contains("pub const FISH_CONF: &str = \"xy-cli.fish\";\n"),
        "{out}"
    );
    assert!(
        out.contains("pub const SYSTEM_CLI_PATH: &str = \"/usr/local/bin/xy\";\n"),
        "{out}"
    );
    let retired = out
        .lines()
        .find(|l| l.starts_with("pub const RETIRED"))
        .expect("a RETIRED line");
    assert!(
        !retired.contains("xy2"),
        "a silent alias is not retired: {retired}"
    );

    let tomb = TempBrand::new(
        "tombstone",
        Some(&text.replace("\"notice\"", "\"tombstone\"")),
    );
    let out = render(&load(&tomb.file(), &default_file()).expect("loads"));
    assert!(
        out.contains(want),
        "a tombstone alias is retired too:\n{out}"
    );
}

/// With a product and a command that are unrelated words, the PATH
/// markers carry the product, the files and paths the command, and the
/// command's upper-case form is listed as an earlier marker. A retired
/// alias keeps the form its old install wrote.
#[test]
fn the_markers_carry_the_product_and_the_old_form_is_earlier() {
    let text =
        "id = \"gd\"\nschema = 1\n[names]\nproduct = \"Globex Desk\"\n[cli]\nname = \"gd\"\n\
            aliases = [{ name = \"gdold\", mode = \"notice\" }]\n";
    let t = TempBrand::new("markers-apart", Some(&partner(text)));
    let out = render(&load(&t.file(), &default_file()).expect("loads"));
    for line in [
        "pub const PATH_BLOCK_BEGIN: &str = \"# >>> Globex Desk CLI >>>\";\n",
        "pub const PATH_BLOCK_END: &str = \"# <<< Globex Desk CLI <<<\";\n",
        "pub const PATH_BLOCK_EARLIER: &[(&str, &str)] = &[(\"# >>> GD CLI >>>\", \"# <<< GD CLI <<<\")];\n",
        "pub const FISH_CONF: &str = \"gd-cli.fish\";\n",
        "pub const SYSTEM_CLI_PATH: &str = \"/usr/local/bin/gd\";\n",
        "block_begin: \"# >>> GDOLD CLI >>>\", block_end: \"# <<< GDOLD CLI <<<\"",
    ] {
        assert!(out.contains(line), "{line:?} in:\n{out}");
    }
}

/// The forms, one by one: the product's markers as spelled; an earlier
/// form only when the command's upper case is other text.
#[test]
fn markers_and_earlier_forms() {
    assert_eq!(
        path_markers("Globex Desk"),
        (
            "# >>> Globex Desk CLI >>>".to_string(),
            "# <<< Globex Desk CLI <<<".to_string()
        )
    );
    assert_eq!(
        earlier_markers("Globex Desk", "gd"),
        vec![(
            "# >>> GD CLI >>>".to_string(),
            "# <<< GD CLI <<<".to_string()
        )]
    );
    for (product, name) in [("K2", "k2"), ("K5", "k5"), ("XY", "xy")] {
        assert_eq!(earlier_markers(product, name), Vec::new(), "{product}");
        assert_eq!(
            path_markers(product).0,
            install_tokens(name).block_begin,
            "{product}"
        );
    }
    // Case matters: a product spelled other than the upper-case
    // command is another marker.
    assert_eq!(earlier_markers("Xy", "xy").len(), 1);
}

/// The k5 brand's markers are the text a K5 install writes today.
#[test]
fn the_k5_brand_keeps_its_markers() {
    let file = repo("brand/k5/brand.toml");
    let out = render(&load(&file, &default_file()).expect("the k5 brand file loads"));
    for line in [
        "pub const PATH_BLOCK_BEGIN: &str = \"# >>> K5 CLI >>>\";\n",
        "pub const PATH_BLOCK_END: &str = \"# <<< K5 CLI <<<\";\n",
        "pub const PATH_BLOCK_EARLIER: &[(&str, &str)] = &[];\n",
    ] {
        assert!(out.contains(line), "{line:?} in:\n{out}");
    }
}

/// `cli.no_bash` is not taken from the default brand: left out it is
/// true (no shell CLI), and only an explicit `false` carries the shell.
#[test]
fn no_bash_left_out_is_true_and_false_must_be_said() {
    let out = |tag: &str, text: &str| {
        let t = TempBrand::new(tag, Some(text));
        render(&load(&t.file(), &default_file()).expect("loads"))
    };
    assert!(out("nb-absent", GOOD).contains("pub const CLI_NO_BASH: bool = true;\n"));
    let off = good_with("name = \"ab\"\n", "name = \"ab\"\nno_bash = false\n");
    assert!(out("nb-false", &off).contains("pub const CLI_NO_BASH: bool = false;\n"));
    let on = good_with("name = \"ab\"\n", "name = \"ab\"\nno_bash = true\n");
    assert!(out("nb-true", &on).contains("pub const CLI_NO_BASH: bool = true;\n"));
    for (tag, value) in [("nb-text", "\"false\""), ("nb-int", "0")] {
        refused(
            tag,
            &good_with(
                "name = \"ab\"\n",
                &format!("name = \"ab\"\nno_bash = {value}\n"),
            ),
            "cli.no_bash must be true or false",
        );
    }
}

/// A no-bash brand is never built for Windows; one that carries the
/// shell is, and no other target is refused.
#[test]
fn a_no_bash_brand_has_no_windows_build() {
    let xy = load(&repo("brand/xy/brand.toml"), &default_file()).expect("brand/xy loads");
    let k2 = load(&default_file(), &default_file()).expect("brand/k2 loads");
    let why = target_refusal(&xy, "windows").expect("xy on Windows is refused");
    assert!(why.contains("no Windows build of this brand"), "{why}");
    for os in ["linux", "macos"] {
        assert_eq!(target_refusal(&xy, os), None, "{os}");
    }
    for os in ["windows", "linux", "macos"] {
        assert_eq!(target_refusal(&k2, os), None, "{os}");
    }
}

/// Our two brands carry the shell CLI (until 0.48.0); the xy stand-in
/// for a partner carries none.
#[test]
fn our_brands_carry_the_shell_and_xy_does_not() {
    for (dir, want) in [("brand/k2", false), ("brand/k5", false), ("brand/xy", true)] {
        let file = repo(&format!("{dir}/brand.toml"));
        let b = load(&file, &default_file()).unwrap_or_else(|e| panic!("{dir}: {e}"));
        assert_eq!(b.no_bash, want, "{dir}");
        let text = std::fs::read_to_string(&file).expect("read the brand file");
        let doc: toml::Table = toml::from_str(&text).expect("TOML");
        assert!(
            doc["cli"].get("no_bash").is_some(),
            "{dir} spells cli.no_bash (it is not inherited)"
        );
    }
}

/// The product is in the marker lines, so it must be one line.
#[test]
fn a_product_with_a_control_character_is_refused() {
    for (tag, product) in [("nl", "A\\nB"), ("tab", "A\\tB")] {
        refused(
            &format!("product-{tag}"),
            &good_with(r#"product = "AB""#, &format!("product = \"{product}\"")),
            "must be one line with no control characters",
        );
    }
}

/// The software's name and the command's name are two values a brand
/// sets apart: neither is made from the other. A helper's name comes
/// from the command, never from the product.
#[test]
fn the_product_and_the_command_stay_apart() {
    let text =
        "id = \"gd\"\nschema = 1\n[names]\nproduct = \"Globex Desk\"\n[cli]\nname = \"gd\"\n";
    let t = TempBrand::new("apart", Some(&partner(text)));
    let out = render(&load(&t.file(), &default_file()).expect("loads"));
    for line in [
        "        \"Globex Desk\"\n",
        "        \"gd\"\n",
        "        concat!(\"gd\", \"-\", $part)\n",
    ] {
        assert!(out.contains(line), "{line:?} in:\n{out}");
    }
    let helper = out
        .lines()
        .find(|l| l.contains("concat!("))
        .expect("the helper_name line");
    assert!(!helper.contains("Globex"), "{helper}");
}

#[test]
fn strings_are_written_escaped_for_rust() {
    let t = TempBrand::new(
        "escape",
        Some(&good_with(
            r#"product = "AB""#,
            r#"product = "A \"B\" \\ C""#,
        )),
    );
    let out = render(&load(&t.file(), &default_file()).expect("loads"));
    assert!(
        out.contains(
            r#"        "A \"B\" \\ C"
"#
        ),
        "{out}"
    );
}

#[test]
fn a_missing_file_is_refused() {
    let t = TempBrand::new("missing", None);
    let err = load(&t.file(), &default_file()).expect_err("no file");
    assert!(
        err.starts_with(&format!("brand file {}: can't read it", t.file().display())),
        "{err}"
    );
    assert!(err.contains("K2_BRAND_DIR"), "{err}");
}

#[test]
fn a_schema_other_than_1_is_refused() {
    refused(
        "schema2",
        &good_with("schema = 1", "schema = 2"),
        "schema must be 1, not 2",
    );
    refused(
        "schema-text",
        &good_with("schema = 1", "schema = \"1\""),
        "schema must be 1, not \"1\"",
    );
    refused(
        "schema-none",
        &good_with("schema = 1", ""),
        "schema is missing; it must be 1",
    );
}

#[test]
fn a_name_of_the_wrong_shape_is_refused() {
    for (i, bad) in ["a", "Ab", "1ab", "a-b", "a_b", "abcdefghijklm", "ab "]
        .iter()
        .enumerate()
    {
        let want = format!("cli.name {bad:?} must match ^[a-z][a-z0-9]{{1,11}}$");
        refused(
            &format!("name-{i}"),
            &good_with(r#"name = "ab""#, &format!("name = {bad:?}")),
            &want,
        );
    }
    refused(
        "name-empty",
        &good_with(r#"name = "ab""#, r#"name = """#),
        "cli.name is empty",
    );
    refused(
        "name-int",
        &good_with(r#"name = "ab""#, "name = 7"),
        "cli.name must be a string",
    );
    refused(
        "name-none",
        &good_with("name = \"ab\"\n", ""),
        "cli.name is missing",
    );
}

#[test]
fn an_alias_of_the_wrong_shape_is_refused() {
    refused(
        "alias-shape",
        &good_with(r#"name = "abc""#, r#"name = "A-B""#),
        "cli.aliases[0].name \"A-B\" must match",
    );
    refused(
        "alias-long",
        &good_with(r#"name = "ab2""#, r#"name = "abcdefghijklm""#),
        "cli.aliases[2].name",
    );
    refused(
        "alias-none",
        &good_with(r#"name = "abc", "#, ""),
        "cli.aliases[0].name is missing",
    );
    refused(
        "alias-text",
        &good_with(r#"{ name = "ab1", mode = "silent" }"#, r#""ab1""#),
        "cli.aliases[1] must be a table",
    );
}

#[test]
fn an_alias_that_is_the_name_is_refused() {
    refused(
        "alias-is-name",
        &good_with(r#"name = "ab1""#, r#"name = "ab""#),
        "cli.aliases[1].name \"ab\" is cli.name itself",
    );
}

#[test]
fn an_alias_listed_twice_is_refused() {
    refused(
        "alias-twice",
        &good_with(r#"name = "ab2""#, r#"name = "abc""#),
        "cli.aliases[2].name \"abc\" is listed twice",
    );
}

#[test]
fn a_mode_other_than_the_three_is_refused() {
    refused(
        "mode-loud",
        &good_with(r#"mode = "silent""#, r#"mode = "loud""#),
        "cli.aliases[1].mode \"loud\" must be silent, notice or tombstone",
    );
    refused(
        "mode-case",
        &good_with(r#"mode = "notice""#, r#"mode = "Notice""#),
        "cli.aliases[0].mode \"Notice\"",
    );
    refused(
        "mode-none",
        &good_with(r#", mode = "tombstone""#, ""),
        "cli.aliases[2].mode is missing",
    );
}

#[test]
fn an_unknown_key_is_refused() {
    refused(
        "cli-key",
        &good_with("[cli]\n", "[cli]\nnmae = \"ab\"\n"),
        "[cli] holds a key it does not know: nmae",
    );
    refused(
        "alias-key",
        &good_with(r#"mode = "notice""#, r#"mode = "notice", why = "x""#),
        "cli.aliases[0] holds a key it does not know: why",
    );
}

#[test]
fn missing_tables_and_fields_are_refused() {
    refused(
        "no-cli",
        "id = \"ab\"\nschema = 1\n[names]\nproduct = \"AB\"\n",
        "[cli] is missing",
    );
    refused(
        "no-names",
        &good_with(concat!("[names]\nproduct = \"AB\"\n", own_names!()), ""),
        "[names] is missing",
    );
    refused(
        "no-product",
        &good_with("product = \"AB\"\n", ""),
        "names.product is missing",
    );
    refused("no-id", &good_with("id = \"ab\"\n", ""), "id is missing");
    refused("aliases-text", "id = \"ab\"\nschema = 1\n[names]\nproduct = \"AB\"\n[cli]\nname = \"ab\"\naliases = \"abc\"\n", "cli.aliases must be a list");
    refused("not-toml", "id = ", "not valid TOML");
}

#[test]
fn command_name_shape() {
    for good in ["ab", "k9", "a1b2", "abcdefghijkl"] {
        assert!(is_command_name(good), "{good}");
    }
    for bad in [
        "",
        "a",
        "1a",
        "Ab",
        "a-b",
        "a_b",
        "a b",
        "abcdefghijklm",
        "\u{e9}a",
    ] {
        assert!(!is_command_name(bad), "{bad}");
    }
}

/// Every brand folder in the repo holds a file this build can use, and
/// its id is its folder's name.
#[test]
fn every_brand_folder_in_the_repo_loads() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../brand");
    let mut seen = 0;
    for entry in std::fs::read_dir(&root).expect("the repo has a brand folder") {
        let dir = entry.expect("read a brand folder entry").path();
        if !dir.is_dir() {
            continue;
        }
        let brand =
            load(&dir.join("brand.toml"), &default_file()).unwrap_or_else(|e| panic!("{e}"));
        let folder = dir
            .file_name()
            .and_then(|n| n.to_str())
            .expect("a folder name");
        assert_eq!(brand.id, folder, "the id in {}", dir.display());
        seen += 1;
    }
    assert!(seen >= 1, "no brand folder under {}", root.display());
}

/// A brand file that sets every field, with neutral values.
const FULL: &str = r##"
id = "ab"
schema = 1
agent = { server_name = "Hub Helper", server_handle = "hubhelper" }
[names]
product = "Initech Hub"
short = "Hub"
company = "Initech"
lockup = "Hub, by Initech"
server = "Hub Box"
login = "Initech Account"
[cli]
name = "ab"
no_bash = true
[package]
bundle_id = "com.example.hub.desk"
update_feed = ""
url_scheme = "hubdesk"
[install]
agent_hooks = false
system_helpers = false
takeover = false
path_links = false
[machine]
home = ".hub"
binary_prefix = "hub"
unit_prefix = "hubd"
port_offset = 100
env_prefix = "HUB"
[zones]
label = "boxes.example.invalid"
app = "signin.example.invalid"
nameservers = ["ns1.example.invalid", "ns2.example.invalid", "ns3.example.invalid"]
edge_keys = [{ kid = "hub-edge-app-test", pubkey = "Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y=" }]
[control]
connect = "https://connect.example.invalid"
cert = "https://cert.example.invalid/cert"
push = "https://push.example.invalid"
relay = "relay.example.invalid"
relay_list = "https://example.invalid/api/tunnel/relays"
web_api = "https://api.example.invalid"
[feeds]
daemon = "https://updates.example.invalid/daemon-latest.json"
downloads = "https://updates.example.invalid/download"
app_updates = "https://apps.example.invalid"
[update]
keys = [
    { role = "primary", key_id = "25B77D84DA3C24B8", pubkey = "RWS4JDzahH23JaLG/sJZ6ECPc58g2hi5jkdAVvOH/XPJXUPnFf/6A99m" },
    { role = "backup", key_id = "437A6680B65F314B", pubkey = "RWRLMV+2gGZ6Q8yHeWW6I/DeKsDpzmn/FdSN6+8WfGpqDP+vMI0Slieq" },
]
[look]
icons = "assets/icons"
accent = "#3A6FF7"
[links]
site = "https://example.invalid"
support_email = "help@example.invalid"
contact_email = "hello@example.invalid"
repo = "https://example.invalid/source"
support_url = "https://example.invalid/support"
terms = "https://example.invalid/terms"
privacy = "https://example.invalid/privacy"
dashboard = ""
feedback = ""
[mail]
system_from = "noreply@example.invalid"
system_from_name = "Hub mail"
postal = false
[phone]
bundle_id = "com.example.hub"
team_id = "ABCDE12345"
push_topic = "com.example.hub.push"
[sew]
call_name = "Hub Calls"
"##;

/// `FULL` with `from` replaced by `to` (once; it must be there).
fn full_with(from: &str, to: &str) -> String {
    assert!(FULL.contains(from), "the full file holds {from:?}");
    FULL.replacen(from, to, 1)
}

/// The default brand's fields, read alone.
pub(super) fn default_fields() -> Fields {
    let file = default_file();
    load(&file, &file)
        .expect("the default brand file loads")
        .fields
}

/// Every field a brand may set is read as set, the machine names and
/// the app's ids included.
#[test]
fn the_reader_takes_every_field() {
    let t = TempBrand::new("full", Some(FULL));
    let b = load(&t.file(), &default_file()).expect("the full file loads");
    let s = |v: &str| v.to_string();
    let want = Fields {
        short: s("Hub"),
        company: s("Initech"),
        lockup: s("Hub, by Initech"),
        server: s("Hub Box"),
        login: s("Initech Account"),
        label_zone: s("boxes.example.invalid"),
        app_zone: s("signin.example.invalid"),
        nameservers: vec![s("ns1.example.invalid"), s("ns2.example.invalid"), s("ns3.example.invalid")],
        edge_keys: vec![(s("hub-edge-app-test"), s("Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y="))],
        claim_keys: Vec::new(),
        reserved: Vec::new(),
        account_db: Vec::new(),
        account_db_anon_key: None,
        connect: s("https://connect.example.invalid"),
        cert: s("https://cert.example.invalid/cert"),
        push: s("https://push.example.invalid"),
        relay: s("relay.example.invalid"),
        relay_list: s("https://example.invalid/api/tunnel/relays"),
        web_api: s("https://api.example.invalid"),
        daemon_feed: s("https://updates.example.invalid/daemon-latest.json"),
        downloads: s("https://updates.example.invalid/download"),
        app_updates: Some(s("https://apps.example.invalid")),
        home: s(".hub"),
        binary_prefix: s("hub"),
        unit_prefix: s("hubd"),
        port_offset: 100,
        env_prefix: Some(s("HUB")),
        bundle_id: s("com.example.hub.desk"),
        update_feed: None,
        url_scheme: Some(s("hubdesk")),
        agent_hooks: false,
        system_helpers: false,
        takeover: false,
        path_links: false,
        icons: Some(s("assets/icons")),
        accent: Some(s("#3A6FF7")),
        site: s("https://example.invalid"),
        support_email: s("help@example.invalid"),
        contact_email: s("hello@example.invalid"),
        repo: s("https://example.invalid/source"),
        support_url: Some(s("https://example.invalid/support")),
        terms: Some(s("https://example.invalid/terms")),
        privacy: Some(s("https://example.invalid/privacy")),
        dashboard: None,
        feedback: None,
        system_from: s("noreply@example.invalid"),
        system_from_name: s("Hub mail"),
        postal: false,
        postal_code: None,
        phone_bundle_id: s("com.example.hub"),
        phone_team_id: s("ABCDE12345"),
        push_topic: s("com.example.hub.push"),
        sew_call_name: s("Hub Calls"),
        agent: Agent { server_name: s("Hub Helper"), server_handle: s("hubhelper") },
    };
    assert_eq!(b.fields, want);
    let out = render(&b);
    for line in [
        "    pub const SHORT: &str = \"Hub\";\n",
        "    pub const LABEL: &str = \"boxes.example.invalid\";\n",
        "    pub const APP: &str = \"signin.example.invalid\";\n",
        "    pub const NAMESERVERS: &[&str] = &[\"ns1.example.invalid\", \"ns2.example.invalid\", \"ns3.example.invalid\"];\n",
        "    pub const EDGE_KEYS: &[crate::EdgeKey] = &[crate::EdgeKey { kid: \"hub-edge-app-test\", pubkey: \"Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y=\" }];\n",
        "    pub const APP_UPDATES: Option<&str> = Some(\"https://apps.example.invalid\");\n",
        "    pub const SITE_HOST: &str = \"example.invalid\";\n",
        "macro_rules! box_zone {\n    () => {\n        \"boxes.example.invalid\"\n    };\n}\n",
        "macro_rules! app_zone {\n    () => {\n        \"signin.example.invalid\"\n    };\n}\n",
        "macro_rules! site_host {\n    () => {\n        \"example.invalid\"\n    };\n}\n",
        "    pub const CONNECT: &str = \"https://connect.example.invalid\";\n",
        "    pub const RELAY_HOST: &str = \"relay.example.invalid\";\n",
        "    pub const DAEMON: &str = \"https://updates.example.invalid/daemon-latest.json\";\n",
        "    pub const ICONS: Option<&str> = Some(\"assets/icons\");\n",
        "    pub const ACCENT: Option<&str> = Some(\"#3A6FF7\");\n",
        "    pub const CONTACT_EMAIL: &str = \"hello@example.invalid\";\n",
        "    pub const REPO: &str = \"https://example.invalid/source\";\n",
        "    pub const SUPPORT_URL: Option<&str> = Some(\"https://example.invalid/support\");\n",
        "    pub const DASHBOARD: Option<&str> = None;\n",
        "    pub const FEEDBACK: Option<&str> = None;\n",
        "    pub const POSTAL: bool = false;\n",
        "    pub const PUSH_TOPIC: &str = \"com.example.hub.push\";\n",
        "    pub const CALL_NAME: &str = \"Hub Calls\";\n",
        "    pub const HOME_DIR_NAME: &str = \".hub\";\n",
        "    pub const UNIT_PREFIX: &str = \"hubd\";\n",
        "    pub const PORT_OFFSET: u16 = 100;\n",
        "    pub const ENV_PREFIX: &str = \"HUB\";\n",
        "pub const CLI_NO_BASH: bool = true;\n",
        "    pub const APP: &str = \"com.example.hub.desk\";\n",
        "    pub const PREFIX: &str = \"com.example.hub.desk\";\n",
        "    pub const DAEMON: &str = \"com.example.hub.desk.daemon\";\n",
        "    pub const LAUNCHD_DAEMON: &str = \"com.example.hub.desk.daemon\";\n",
        "    pub const KEYCHAIN_VAULT: &str = \"com.example.hub.desk.vault\";\n",
        "    pub const URL_SCHEME: Option<&str> = Some(\"hubdesk\");\n",
        "    pub const WIN_RUN_VALUE: &str = \"Initech Hub Daemon\";\n",
        "    pub const UPDATE_FEED: Option<&str> = None;\n",
        "    pub const AUTO_UPDATE: bool = false;\n",
        "    pub const AGENT_HOOKS: bool = false;\n",
        "    pub const SYSTEM_HELPERS: bool = false;\n",
        "    pub const TAKEOVER: bool = false;\n",
        "    pub const PATH_LINKS: bool = false;\n",
        "    pub const SERVER_FALLBACK_HANDLE: &str = \"hubhelper5\";\n",
    ] {
        assert!(out.contains(line), "{line:?} in:\n{out}");
    }
    // The names part is still the first thing written.
    assert!(out.starts_with(&render_names(&b)), "{out}");
}

/// A field a brand leaves out is the default brand's, except the ones
/// made from the brand's own names. GOOD isn't ours, so it sets the
/// fields of SETS_ITS_OWN and SETS_ON_PURPOSE; the rest are left out.
#[test]
fn a_left_out_field_is_the_default_brands_or_made_from_the_names() {
    let base = default_fields();
    let t = TempBrand::new("left-out", Some(GOOD));
    let got = load(&t.file(), &default_file()).expect("loads").fields;
    let s = |v: &str| v.to_string();
    let want = Fields {
        short: s("AB"),
        company: s("Initech"),
        lockup: s("AB by Initech"),
        server: s("AB Server"),
        login: s("Initech Account"),
        label_zone: s("box.ab.example.invalid"),
        app_zone: s("app.ab.example.invalid"),
        nameservers: vec![s("ns1.example.invalid"), s("ns2.example.invalid")],
        edge_keys: vec![(s("ab-edge-app-test"), s("Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y="))],
        claim_keys: Vec::new(),
        reserved: Vec::new(),
        account_db: Vec::new(),
        account_db_anon_key: None,
        connect: s("https://connect.example.invalid"),
        cert: s("https://cert.example.invalid/cert"),
        push: s("https://push.example.invalid"),
        relay: s("relay.example.invalid"),
        relay_list: s("https://example.invalid/api/tunnel/relays"),
        web_api: s("https://api.example.invalid"),
        daemon_feed: s("https://updates.example.invalid/ab/daemon-latest.json"),
        downloads: s("https://updates.example.invalid/ab/download"),
        app_updates: None,
        update_feed: Some(s("https://updates.example.invalid/ab/latest.json")),
        bundle_id: s("invalid.example.ab.app"),
        home: s(".ab"),
        site: s("https://ab.example.invalid"),
        support_email: s("help@ab.example.invalid"),
        contact_email: s("hello@ab.example.invalid"),
        repo: s("https://ab.example.invalid/source"),
        dashboard: None,
        feedback: None,
        system_from_name: s("AB"),
        postal: false,
        phone_bundle_id: s("invalid.example.ab"),
        phone_team_id: s("ABCDE12345"),
        push_topic: s("invalid.example.ab"),
        sew_call_name: s("AB"),
        agent: Agent { server_name: s(agent_file::NEUTRAL_SERVER_AGENT), server_handle: s(agent_file::NEUTRAL_SERVER_HANDLE) },
        ..base.clone()
    };
    assert_eq!(got, want);
    // Left out, so the default brand's: the program and unit names,
    // the other links, the sender. (Its home and its control endpoints
    // are its own: a brand that isn't ours sets them.)
    assert_eq!(
        (&got.binary_prefix, &got.terms, &got.system_from),
        (&base.binary_prefix, &base.terms, &base.system_from)
    );
    // System mail comes from each box's own server name by default.
    assert_eq!(base.system_from, format!("noreply@{SERVER_SLOT}"));
    let t = TempBrand::new(
        "own-from",
        Some(&good_with(
            "[mail]\n",
            "[mail]\nsystem_from = \"hello@{server}\"\n",
        )),
    );
    assert_eq!(
        load(&t.file(), &default_file())
            .expect("loads")
            .fields
            .system_from,
        "hello@{server}"
    );
    // An empty link is none, and stays none: it is not the default's.
    assert!(base.dashboard.is_some() && base.feedback.is_some());
    assert_eq!((got.dashboard, got.feedback), (None, None));
}

/// The default brand's file is where every left-out field comes from,
/// so it must spell each one; a gap in it stops every brand's build
/// and says it was the default brand's file. A gap in its [control]
/// is refused by the all-or-none rule, naming the key; a gap anywhere
/// else by the field's own missing line.
#[test]
fn the_default_brand_file_spells_every_field() {
    let text = std::fs::read_to_string(default_file()).expect("read brand/k2");
    let mut gaps = Vec::new();
    for k in CONTROL_KEYS {
        let want =
            format!("[control] leaves out {k}: a brand that sets [control] sets all six");
        gaps.push((k.to_string(), want));
    }
    for (key, field) in [
        ("daemon", "feeds.daemon"),
        ("app_updates", "feeds.app_updates"),
        ("app", "zones.app"),
        ("nameservers", "zones.nameservers"),
        ("edge_keys", "zones.edge_keys"),
        ("contact_email", "links.contact_email"),
        ("repo", "links.repo"),
    ] {
        let want = format!("{field} is missing; the default brand file spells every field");
        gaps.push((key.to_string(), want));
    }
    for (key, want) in gaps {
        let gap: String = text
            .lines()
            .filter(|l| !l.starts_with(&format!("{key} = ")))
            .map(|l| format!("{l}\n"))
            .collect();
        assert_eq!(
            gap.lines().count() + 1,
            text.lines().count(),
            "brand/k2 has one {key} line to take out"
        );
        let t = TempBrand::new(&format!("default-gap-{key}"), Some(&gap));
        let err = load(&t.file(), &t.file()).expect_err("a default with a gap");
        assert!(err.contains(&want), "{key}: {err}");
        let other = TempBrand::new(&format!("on-a-gap-{key}"), Some(GOOD));
        let err = load(&other.file(), &t.file()).expect_err("a brand on a default with a gap");
        assert!(err.ends_with("(the default brand file)"), "{key}: {err}");
        assert!(err.contains(&want), "{key}: {err}");
    }
}

/// Each shape refused, naming the field.
#[test]
fn a_field_of_the_wrong_shape_is_refused() {
    for (i, (from, to, want)) in [
        ("label = \"boxes.example.invalid\"", "label = \"Boxes.Example\"", "zones.label \"Boxes.Example\" must be a domain name"),
        ("label = \"boxes.example.invalid\"", "label = \"example\"", "zones.label \"example\" must be a domain name"),
        ("label = \"boxes.example.invalid\"", "label = \"boxes.example.invalid\"\ninternal = true", "[zones] holds a key it does not know: internal"),
        ("app = \"signin.example.invalid\"", "app = \"Signin\"", "zones.app \"Signin\" must be a domain name"),
        ("app = \"signin.example.invalid\"", "app = \"boxes.example.invalid\"", "zones.app \"boxes.example.invalid\" is zones.label: the sign-in edge's zone is a zone of its own"),
        ("\"ns2.example.invalid\", \"ns3.example.invalid\"]", "]", "zones.nameservers must be a list of two or more domain names"),
        ("\"ns2.example.invalid\", \"ns3.example.invalid\"]", "\"ns1.example.invalid\"]", "zones.nameservers lists ns1.example.invalid twice"),
        ("\"ns2.example.invalid\", \"ns3.example.invalid\"]", "\"NS2\"]", "zones.nameservers[1] \"NS2\" must be a domain name"),
        ("\"ns2.example.invalid\", \"ns3.example.invalid\"]", "7]", "zones.nameservers[1] must be a string"),
        ("edge_keys = [{ kid = \"hub-edge-app-test\", pubkey = \"Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y=\" }]", "edge_keys = []", "zones.edge_keys must be a list of { kid, pubkey } tables, at least one"),
        ("pubkey = \"Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y=\"", "pubkey = \"Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5\"", "zones.edge_keys[0].pubkey is not an Ed25519 public key: standard base64 of 32 bytes"),
        ("pubkey = \"Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y=\"", "pubkey = \"RWS4JDzahH23JaLG/sJZ6ECPc58g2hi5jkdAVvOH/XPJXUPnFf/6A99m\"", "zones.edge_keys[0].pubkey is not an Ed25519 public key"),
        ("kid = \"hub-edge-app-test\"", "kid = \"hub edge\"", "zones.edge_keys[0].kid \"hub edge\" must be 1 to 64 letters, digits, dots, dashes and underscores"),
        ("kid = \"hub-edge-app-test\",", "kid = \"hub-edge-app-test\", why = \"x\",", "zones.edge_keys[0] holds a key it does not know: why"),
        ("F91Y=\" }]", "F91Y=\" }, { kid = \"hub-edge-app-test\", pubkey = \"7gwQ5YtbNB3Qqyp/Ozb5s2X0Y7wbSoiylc2vi95qkZo=\" }]", "zones.edge_keys lists the kid hub-edge-app-test twice"),
        ("F91Y=\" }]", "F91Y=\" }, { kid = \"hub-2\", pubkey = \"Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y=\" }]", "zones.edge_keys lists one key twice (hub-edge-app-test and hub-2)"),
        ("app_updates = \"https://apps.example.invalid\"", "app_updates = \"http://apps.example.invalid\"", "feeds.app_updates \"http://apps.example.invalid\" must be an https URL"),
        ("connect = \"https://connect.example.invalid\"", "connect = \"http://connect.example.invalid\"", "control.connect \"http://connect.example.invalid\" must be an https URL"),
        ("connect = \"https://connect.example.invalid\"", "connect = \"https://connect.example.invalid/a b\"", "control.connect \"https://connect.example.invalid/a b\" must be an https URL"),
        ("connect = \"https://connect.example.invalid\"", "connect = \"https://connect.example.invalid:8443\"", "must be an https URL"),
        ("relay = \"relay.example.invalid\"", "relay = \"relay\"", "control.relay \"relay\" must be a domain name"),
        ("daemon = \"https://updates.example.invalid/daemon-latest.json\"", "daemon = \"\"", "feeds.daemon is empty"),
        ("key_id = \"25B77D84DA3C24B8\"", "key_id = \"0000000000000000\"", "update.keys[0].key_id \"0000000000000000\" is not the pubkey's key id (25B77D84DA3C24B8)"),
        ("pubkey = \"RWS4JDzahH23JaLG/sJZ6ECPc58g2hi5jkdAVvOH/XPJXUPnFf/6A99m\"", "pubkey = \"RWnotakey\"", "update.keys[0].pubkey is not a minisign public key line"),
        ("role = \"primary\"", "role = \"spare\"", "update.keys[0].role \"spare\" must be primary or backup"),
        ("role = \"primary\"", "role = \"backup\"", "update.keys must start with a primary key"),
        ("key_id = \"437A6680B65F314B\", pubkey = \"RWRLMV+2gGZ6Q8yHeWW6I/DeKsDpzmn/FdSN6+8WfGpqDP+vMI0Slieq\"", "key_id = \"25B77D84DA3C24B8\", pubkey = \"RWS4JDzahH23JaLG/sJZ6ECPc58g2hi5jkdAVvOH/XPJXUPnFf/6A99m\"", "update.keys lists 25B77D84DA3C24B8 twice"),
        ("role = \"primary\", key_id", "role = \"primary\", why = \"x\", key_id", "update.keys[0] holds a key it does not know: why"),
        ("accent = \"#3A6FF7\"", "accent = \"blue\"", "look.accent \"blue\" must be a colour in hex"),
        ("accent = \"#3A6FF7\"", "accent = \"#3A6FF\"", "look.accent \"#3A6FF\" must be a colour in hex"),
        ("icons = \"assets/icons\"", "icons = \"/abs/icons\"", "look.icons \"/abs/icons\" must be a folder from the brand folder"),
        ("icons = \"assets/icons\"", "icons = \"assets//icons\"", "look.icons \"assets//icons\" must be a folder"),
        ("support_email = \"help@example.invalid\"", "support_email = \"help\"", "links.support_email \"help\" must be an email address"),
        ("contact_email = \"hello@example.invalid\"", "contact_email = \"hello\"", "links.contact_email \"hello\" must be an email address"),
        ("contact_email = \"hello@example.invalid\"", "contact_email = \"\"", "links.contact_email is empty"),
        ("repo = \"https://example.invalid/source\"", "repo = \"http://example.invalid/source\"", "links.repo \"http://example.invalid/source\" must be an https URL"),
        ("repo = \"https://example.invalid/source\"", "repo = \"git@example.invalid:source\"", "links.repo \"git@example.invalid:source\" must be an https URL"),
        ("terms = \"https://example.invalid/terms\"", "terms = \"http://example.invalid/terms\"", "links.terms \"http://example.invalid/terms\" must be an https URL"),
        ("dashboard = \"\"", "dashboard = 7", "links.dashboard must be a string (\"\" for none)"),
        ("site = \"https://example.invalid\"", "site = \"\"", "links.site is empty"),
        ("system_from = \"noreply@example.invalid\"", "system_from = \"noreply\"", "mail.system_from \"noreply\" must be an email address"),
        ("system_from = \"noreply@example.invalid\"", "system_from = \"noreply@{box}\"", "mail.system_from \"noreply@{box}\" must be an email address"),
        ("system_from = \"noreply@example.invalid\"", "system_from = \"no reply@{server}\"", "mail.system_from \"no reply@{server}\" must be an email address: <name>@{server} or <name>@<domain>"),
        ("postal = false", "postal = 0", "mail.postal must be true or false"),
        ("bundle_id = \"com.example.hub\"", "bundle_id = \"Com.Example\"", "phone.bundle_id \"Com.Example\" must be a reverse-DNS id"),
        ("team_id = \"ABCDE12345\"", "team_id = \"abc\"", "phone.team_id \"abc\" must be an Apple team id"),
        ("short = \"Hub\"", "short = \" Hub\"", "names.short \" Hub\" must be one line of 1 to 40 characters"),
        ("short = \"Hub\"", "short = \"Hub\\nTwo\"", "names.short \"Hub\\nTwo\" must be one line"),
        ("call_name = \"Hub Calls\"", "call_name = \"\"", "sew.call_name is empty"),
        ("[sew]", "[sounds]", "a top-level key or table this build does not know: sounds"),
        ("site = ", "website = ", "[links] holds a key it does not know: website"),
    ]
    .iter()
    .enumerate()
    {
        refused(&format!("shape-{i}"), &full_with(from, to), want);
    }
    for (tag, text, want) in [
        (
            "rh-table",
            format!("{GOOD}[root_helper]\nkeys = []\n"),
            "root_helper: ",
        ),
        (
            "rh-key",
            good_with("[update]\n", "[update]\nroot_helper = []\n"),
            "update.root_helper: ",
        ),
        (
            "rh-top",
            format!("root_helper_keys = []\n{GOOD}"),
            "root_helper_keys: ",
        ),
    ] {
        refused(tag, &text, &format!("{want}{ROOT_HELPER_REFUSED}"));
    }
    assert!(ROOT_HELPER_REFUSED.contains("signed only by K5's release keys"));
    refused(
        "look-text",
        &format!("look = \"blue\"\n{GOOD}"),
        "[look] must be a table",
    );
}

/// A brand may name its own machine names now that the code reads
/// them from the brand; one with its own home must also have its own
/// app id (else two homes would share launchd labels and keychain
/// items). Shapes are still checked.
#[test]
fn a_machine_name_of_its_own_needs_ids_of_its_own() {
    let base = default_fields();
    for (i, (key, other, want)) in [
        (
            "home",
            "\"gy\"",
            "machine.home \"gy\" must be a dot and a name".to_string(),
        ),
        (
            "unit_prefix",
            "\"Gy\"",
            "machine.unit_prefix \"Gy\" must match".to_string(),
        ),
        (
            "tag",
            "\"gy\"",
            "[machine] holds a key it does not know: tag".to_string(),
        ),
        (
            "port_offset",
            "2",
            "machine.port_offset 2 must be 0 or 4 to 120".to_string(),
        ),
        (
            "port_offset",
            "121",
            "machine.port_offset 121 must be 0 or 4 to 120".to_string(),
        ),
        (
            "port_offset",
            "\"100\"",
            "machine.port_offset must be a whole number".to_string(),
        ),
        (
            "home",
            "\".gy\"",
            format!(
                "package.bundle_id {:?} makes the default brand's ids (dev.k2.*) while machine.home \".gy\" is its own",
                base.bundle_id
            ),
        ),
    ]
    .iter()
    .enumerate()
    {
        let text = if *key == "home" {
            good_setting("machine.home", Some(other))
        } else {
            good_with("[machine]\nhome = \".ab\"\n", &format!("[machine]\nhome = \".ab\"\n{key} = {other}\n"))
        };
        let text = if want.contains("makes the default brand's ids") {
            text.replacen("bundle_id = \"invalid.example.ab.app\"", &format!("bundle_id = {:?}", base.bundle_id), 1)
        } else {
            text
        };
        refused(&format!("machine-{i}"), &text, want);
    }
    // A bundle id that only adds to ours still makes our prefix
    // (dev.k2.app and dev.k2 give the same labels): refused too.
    refused(
        "machine-k2-prefix",
        &good_setting("machine.home", Some("\".gy\"")).replacen("bundle_id = \"invalid.example.ab.app\"", "bundle_id = \"dev.k2\"", 1),
        "makes the default brand's ids (dev.k2.*)",
    );
    // Its own home with its own ids loads, every machine name its own.
    let t = TempBrand::new(
        "machine-own",
        Some(
            &good_with("[machine]\nhome = \".ab\"\n", "[machine]\nhome = \".gy\"\nbinary_prefix = \"gy\"\nunit_prefix = \"gyd\"\nport_offset = 4\n")
                .replacen("bundle_id = \"invalid.example.ab.app\"", "bundle_id = \"com.example.gy\"", 1),
        ),
    );
    let f = load(&t.file(), &default_file()).expect("loads").fields;
    assert_eq!(
        (f.home.as_str(), f.binary_prefix.as_str(), f.unit_prefix.as_str(), f.port_offset),
        (".gy", "gy", "gyd", 4)
    );
    // A brand that isn't ours may not keep the default's home with
    // the default's ids either: both are ours (SETS_ITS_OWN).
    refused(
        "machine-same",
        &good_setting("machine.home", Some(&format!("{:?}", base.home)))
            .replacen("bundle_id = \"invalid.example.ab.app\"", &format!("bundle_id = {:?}", base.bundle_id), 1),
        &format!("package.bundle_id is the default brand's own value {:?}", base.bundle_id),
    );
}

/// The left-out settings have their fixed defaults: no URL scheme, no port
/// offset, the bash hand-off on, every install switch on but the takeover.
#[test]
fn the_left_out_settings_are_todays() {
    for f in [
        default_fields(),
        load(&TempBrand::new("settings", Some(GOOD)).file(), &default_file())
            .expect("loads")
            .fields,
    ] {
        assert_eq!(f.url_scheme, None);
        assert_eq!(f.port_offset, 0);
        assert_eq!(f.env_prefix, None);
        assert!(f.agent_hooks && f.system_helpers && !f.takeover && f.path_links);
    }
    for (i, (from, to, want)) in [
        ("no_bash = true", "no_bash = 1", "cli.no_bash must be true or false"),
        ("url_scheme = \"hubdesk\"", "url_scheme = \"hub-desk\"", "package.url_scheme \"hub-desk\" must be a URL scheme"),
        ("url_scheme = \"hubdesk\"", "url_scheme = \"Hub\"", "package.url_scheme \"Hub\" must be a URL scheme"),
        ("update_feed = \"\"", "update_feed = \"http://x.example.invalid/l.json\"", "package.update_feed \"http://x.example.invalid/l.json\" must be an https URL"),
        ("bundle_id = \"com.example.hub.desk\"", "bundle_id = \"Hub\"", "package.bundle_id \"Hub\" must be a reverse-DNS id"),
        ("takeover = false", "takeover = \"no\"", "install.takeover must be true or false"),
        ("path_links = false", "path_links = 0", "install.path_links must be true or false"),
        ("env_prefix = \"HUB\"", "env_prefix = \"hub\"", "machine.env_prefix \"hub\" must match"),
        ("env_prefix = \"HUB\"", "env_prefix = \"K2\"", "machine.env_prefix \"K2\" is one of the registry's own prefixes"),
        ("env_prefix = \"HUB\"", "env_prefix = \"K2SO\"", "machine.env_prefix \"K2SO\" is one of the registry's own prefixes"),
        ("takeover = false", "takeover = false\nroot = false", "[install] holds a key it does not know: root"),
        ("url_scheme = ", "scheme = ", "[package] holds a key it does not know: scheme"),
    ]
    .iter()
    .enumerate()
    {
        refused(&format!("setting-{i}"), &full_with(from, to), want);
    }
    // `[install]` may not name the root helper either.
    refused(
        "install-rh",
        &format!("{GOOD}[install]\nroot_helper = false\n"),
        &format!("install.root_helper: {ROOT_HELPER_REFUSED}"),
    );
}

/// brand/k2's ids are today's, byte for byte: every bundle id, launchd
/// label, keychain service and path the code spelled before they came
/// from the brand. A change to the generator that moves one fails here.
#[test]
fn the_default_brand_gives_todays_ids() {
    let file = default_file();
    let b = load(&file, &file).expect("the default brand file loads");
    let ids = Ids::from_bundle(&b.fields.bundle_id);
    let s = |v: &[(&str, &str)]| -> Vec<(String, String)> {
        v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    };
    assert_eq!(
        ids,
        Ids {
            app: "dev.k2.app".into(),
            prefix: "dev.k2".into(),
            helpers: s(&[
                ("daemon", "dev.k2.app.daemon"),
                ("screen", "dev.k2.app.screen"),
                ("ptyd", "dev.k2.app.ptyd"),
                ("export", "dev.k2.app.export"),
                ("deckrender", "dev.k2.app.deckrender"),
                ("scenerender", "dev.k2.app.scenerender"),
                ("cli", "dev.k2.app.k5-cli"),
            ]),
            launchd: s(&[
                ("daemon", "dev.k2.daemon"),
                ("menubar", "dev.k2.menubar"),
                ("heartbeat", "dev.k2.heartbeat"),
                ("deskd", "dev.k2.deskd"),
                ("claude-auth", "dev.k2.claude-auth"),
            ]),
            keychain: s(&[
                ("vault", "dev.k2.vault"),
                ("connect.account", "dev.k2.connect.account"),
                ("connect.host-token", "dev.k2.connect.host-token"),
                ("connect.host-password", "dev.k2.connect.host-password"),
                ("voice.device", "dev.k2.voice.device"),
            ]),
            power_helper: "dev.k2.power-helper".into(),
            power_helper_path: "/Library/PrivilegedHelperTools/dev.k2.power-helper".into(),
            power_hold_state_path: "/var/run/dev.k2.power-helper.hold".into(),
            power_sudoers_path: "/etc/sudoers.d/dev-k2-power".into(),
        }
    );
    let out = render(&b);
    for line in [
        "    pub const APP: &str = \"dev.k2.app\";\n",
        "    pub const DAEMON: &str = \"dev.k2.app.daemon\";\n",
        "    pub const CLI: &str = \"dev.k2.app.k5-cli\";\n",
        "    pub const DAEMON_APP: &str = \"K2 Daemon.app\";\n",
        "    pub const SCREEN_APP: &str = \"K2 Screen.app\";\n",
        "    pub const LAUNCHD_CLAUDE_AUTH: &str = \"dev.k2.claude-auth\";\n",
        "    pub const KEYCHAIN_CONNECT_HOST_TOKEN: &str = \"dev.k2.connect.host-token\";\n",
        "    pub const URL_SCHEME: Option<&str> = None;\n",
        "    pub const WIN_RUN_VALUE: &str = \"K2 Daemon\";\n",
        "    pub const K2SO_LEGACY: bool = true;\n",
        "    pub const PORT_OFFSET: u16 = 0;\n",
        "    pub const ENV_PREFIX: &str = \"\";\n",
        "pub const CLI_NO_BASH: bool = false;\n",
        "    pub const UPDATE_FEED: Option<&str> = Some(\"https://github.com/AlakazamLabs/K5/releases/download/k2-feed/latest.json\");\n",
        "    pub const AUTO_UPDATE: bool = true;\n",
        "    pub const AGENT_HOOKS: bool = true;\n",
        "    pub const SYSTEM_HELPERS: bool = true;\n",
        "    pub const TAKEOVER: bool = false;\n",
        "    pub const PATH_LINKS: bool = true;\n",
        "    pub const HOME_DIR_NAME: &str = \".k2\";\n",
        "    pub const BINARY_PREFIX: &str = \"k2\";\n",
        "    pub const UNIT_PREFIX: &str = \"k2\";\n",
    ] {
        assert!(out.contains(line), "{line:?} in:\n{out}");
    }
}

/// The preview brand and the k5 brand never make one of k2's ids, and
/// the preview never makes one of k5's: no label, keychain service,
/// helper id or path is shared, so the three install side by side.
/// K5 is a new app: brand/k5's own bundle id is dev.k5.app.
#[test]
fn other_brands_never_make_k2s_ids() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../brand");
    let read = |id: &str| {
        load(&root.join(id).join("brand.toml"), &default_file())
            .unwrap_or_else(|e| panic!("{e}"))
            .fields
    };
    let k2 = Ids::from_bundle(&read("k2").bundle_id);
    let preview_fields = read("k5-preview");
    let preview = Ids::from_bundle(&preview_fields.bundle_id);
    let k5_real = read("k5");
    let k5 = Ids::from_bundle(&k5_real.bundle_id);
    let shared = |a: &Ids, b: &Ids| -> Vec<String> {
        let theirs = b.all();
        a.all().into_iter().filter(|x| theirs.contains(x)).map(str::to_string).collect()
    };
    assert_eq!(shared(&preview, &k2), Vec::<String>::new(), "preview vs k2");
    assert_eq!(shared(&k5, &k2), Vec::<String>::new(), "k5 (dev.k5.app) vs k2");
    assert_eq!(shared(&preview, &k5), Vec::<String>::new(), "preview vs k5");
    // No label or service of one is a prefix of another's: a sweep
    // that matched by prefix would still not reach across.
    for (a, b) in [(&preview, &k2), (&k5, &k2), (&preview, &k5), (&k5, &preview)] {
        for x in a.launchd.iter().chain(&a.keychain).map(|(_, v)| v) {
            for y in b.launchd.iter().chain(&b.keychain).map(|(_, v)| v) {
                assert!(!y.starts_with(&format!("{x}.")), "{y} starts with {x}.");
            }
        }
    }
    assert_eq!(preview_fields.bundle_id, "dev.k5.preview.app");
    // Each of our brands keeps its helper ids apart from its launchd
    // labels (the daemon helper's bundle id is never its job's label).
    for (name, ids) in [("k2", &k2), ("k5", &k5), ("k5-preview", &preview)] {
        for (_, label) in &ids.launchd {
            assert!(!ids.helpers.iter().any(|(_, h)| h == label), "{name}: {label} is a helper id and a launchd label");
        }
    }
    assert_eq!(
        preview.helpers.iter().find(|(p, _)| p == "daemon").map(|(_, id)| id.as_str()),
        Some("dev.k5.preview.app.daemon")
    );
    assert_eq!(
        preview.launchd.iter().find(|(p, _)| p == "daemon").map(|(_, id)| id.as_str()),
        Some("dev.k5.preview.daemon")
    );
    assert_ne!(preview_fields.home, read("k2").home);
    assert_ne!(preview_fields.home, ".k5", "the debut's takeover refuses an existing ~/.k5");
    assert_eq!(k5_real.bundle_id, "dev.k5.app", "K5 is a new app with its own bundle id");
    assert_eq!(k5.app, "dev.k5.app");
    assert_eq!(
        k5.helpers.iter().find(|(p, _)| p == "daemon").map(|(_, id)| id.as_str()),
        Some("dev.k5.app.daemon")
    );
}

/// K5's own feeds are never K2's: the app manifest, the daemon manifest
/// and the downloads are K5's own, on dl.k5.dev, so a K2 app never reads
/// a K5 manifest. Each keeps the release host's path shape (GitHub's,
/// under /k5), so moving a feed is a change of host only (K2's two
/// manifests are on its fixed k2-feed tag since 0.46.20).
#[test]
fn k5s_feeds_are_its_own_and_keep_the_release_paths() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../brand");
    let k5 = load(&root.join("k5/brand.toml"), &default_file())
        .unwrap_or_else(|e| panic!("{e}"))
        .fields;
    let k2 = default_fields();
    let app = |f: &Fields| f.update_feed.clone().expect("an update feed");
    for (what, mine, theirs) in [
        ("feeds.daemon", k5.daemon_feed.clone(), k2.daemon_feed.clone()),
        ("feeds.downloads", k5.downloads.clone(), k2.downloads.clone()),
        ("package.update_feed", app(&k5), app(&k2)),
    ] {
        assert_ne!(mine, theirs, "{what}: K5's is its own");
        let path = mine.strip_prefix("https://dl.k5.dev/k5").unwrap_or_else(|| panic!("{what} {mine} is on dl.k5.dev/k5"));
        let k2_path = theirs
            .strip_prefix("https://github.com/AlakazamLabs/K5")
            .unwrap_or_else(|| panic!("{what} {theirs} is on K2's release repo"));
        if what == "feeds.downloads" {
            assert_eq!(path, k2_path, "{what}: the same path, another host");
            continue;
        }
        // 0.46.20: K2's two manifests are on its fixed k2-feed tag, never
        // releases/latest (K5 is released from the same repo); K5's keep
        // the latest path on its own host. Same file name.
        let file = path.strip_prefix("/releases/latest/download/").unwrap_or_else(|| panic!("{what}: {path}"));
        assert_eq!(k2_path, format!("/releases/download/k2-feed/{file}"), "{what}: K2's is on k2-feed");
    }
}

/// brand/k5-preview: its own home, ids, scheme and ports; the bash
/// hand-off, the updater, the hooks, the helpers and the takeover off.
#[test]
fn the_preview_brand_is_side_by_side() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../brand");
    let b = load(&root.join("k5-preview/brand.toml"), &default_file()).unwrap_or_else(|e| panic!("{e}"));
    let f = &b.fields;
    assert_eq!(b.id, "k5-preview");
    assert_eq!(f.home, ".k5-preview");
    assert_eq!(f.url_scheme.as_deref(), Some("k5preview"));
    assert_eq!(f.update_feed, None);
    assert!(b.no_bash);
    assert!(!f.agent_hooks && !f.system_helpers && !f.takeover && !f.path_links);
    assert!(f.port_offset > 0);
    assert_eq!(f.env_prefix.as_deref(), Some("K5P"), "its own names for what a session hands its programs");
    assert!(b.aliases.is_empty(), "an alias would take another brand's command");
    let k2 = default_fields();
    assert_ne!(b.cli_name, "k2");
    assert_ne!(b.cli_name, "k5");
    assert_ne!(f.home, k2.home);
}

#[test]
fn domain_and_url_shapes() {
    for good in [
        "example.invalid",
        "a.b.example.invalid",
        "x-1.example.invalid",
        "k9.dev",
    ] {
        assert!(is_domain(good), "{good}");
    }
    for bad in [
        "",
        "example",
        "Example.invalid",
        "-a.example.invalid",
        "a-.example.invalid",
        "a..invalid",
        "a.invalid.",
        "a.in1",
        "a b.invalid",
        "\u{e9}.invalid",
    ] {
        assert!(!is_domain(bad), "{bad}");
    }
    for good in [
        "https://example.invalid",
        "https://example.invalid/",
        "https://a.example.invalid/x/y.json",
        "https://example.invalid/a?b=c",
    ] {
        assert!(is_https_url(good), "{good}");
    }
    for bad in [
        "http://example.invalid",
        "https://",
        "https://example",
        "https://example.invalid:443",
        "https://example.invalid/a b",
        "https://example.invalid/\"",
        "ftp://example.invalid",
        " https://example.invalid",
    ] {
        assert!(!is_https_url(bad), "{bad}");
    }
}

/// The key id reader agrees with the ids B9's readers checked for the
/// default brand's update keys, and refuses what is not a key line.
#[test]
fn minisign_key_ids_are_read_as_minisign_prints_them() {
    let doc: toml::Table =
        toml::from_str(&std::fs::read_to_string(default_file()).expect("read")).expect("toml");
    let keys = doc["update"]["keys"].as_array().expect("update.keys");
    assert!(!keys.is_empty());
    for k in keys {
        let pubkey = k["pubkey"].as_str().expect("pubkey");
        let key_id = k["key_id"].as_str().expect("key_id");
        assert_eq!(minisign_key_id(pubkey).as_deref(), Some(key_id), "{pubkey}");
    }
    for bad in [
        "",
        "RWS",
        "RWS4JDzahH23JaLG/sJZ6ECPc58g2hi5jkdAVvOH/XPJXUPnFf/6A99",
        "!WS4JDzahH23JaLG/sJZ6ECPc58g2hi5jkdAVvOH/XPJXUPnFf/6A99m",
        "AAAAJDzahH23JaLG/sJZ6ECPc58g2hi5jkdAVvOH/XPJXUPnFf/6A99m",
    ] {
        assert_eq!(minisign_key_id(bad), None, "{bad}");
    }
}

/// `pub const NAME: &str = "...";` in a repo file, as written.
fn rust_const(file: &str, name: &str) -> String {
    let text =
        std::fs::read_to_string(repo(file)).unwrap_or_else(|e| panic!("read {file}: {e}"));
    let head = format!("pub const {name}: &str = \"");
    let line = text
        .lines()
        .find(|l| l.starts_with(&head))
        .unwrap_or_else(|| panic!("no one-line {head}...\"; in {file}"));
    line[head.len()..]
        .strip_suffix("\";")
        .unwrap_or_else(|| panic!("{file}: {line}"))
        .to_string()
}

/// Drift: the default brand's phone app is the one the daemon's pair
/// page and the approver name today (`<team>.<bundle id>`), and its
/// push topic is the bundle id (an APNs topic is the app's bundle id).
#[test]
fn the_default_brands_phone_app_is_todays() {
    let f = default_fields();
    let app = format!("{}.{}", f.phone_team_id, f.phone_bundle_id);
    assert_eq!(
        rust_const("crates/k2-daemon/src/pair_page.rs", "COMPANION_APP_ID"),
        app
    );
    assert_eq!(
        rust_const("crates/k2-approve/src/attest.rs", "K2_PHONE_APP_ID"),
        app
    );
    assert_eq!(f.push_topic, f.phone_bundle_id);
}

/// The distributor template's example brand is a file this build uses.
#[test]
fn the_distributor_templates_brand_loads() {
    let b = load(
        &repo("templates/distributor/brand/brand.toml"),
        &default_file(),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let base = default_fields();
    for (what, mine, ours) in [
        ("names.company", &b.fields.company, &base.company),
        ("names.login", &b.fields.login, &base.login),
        ("zones.label", &b.fields.label_zone, &base.label_zone),
        ("zones.app", &b.fields.app_zone, &base.app_zone),
        ("links.site", &b.fields.site, &base.site),
        (
            "links.support_email",
            &b.fields.support_email,
            &base.support_email,
        ),
        (
            "links.contact_email",
            &b.fields.contact_email,
            &base.contact_email,
        ),
        ("links.repo", &b.fields.repo, &base.repo),
        ("feeds.daemon", &b.fields.daemon_feed, &base.daemon_feed),
    ] {
        assert_ne!(mine, ours, "the template sets its own {what}");
    }
}

/// `GOOD` with the line that sets `field` (`table.key`) taken out, or
/// set to `value` (as TOML) when given.
fn good_setting(field: &str, value: Option<&str>) -> String {
    let (table, key) = field.split_once('.').expect("table.key");
    let head = format!("{key} = ");
    let at = GOOD.find(&format!("[{table}]\n")).unwrap_or_else(|| panic!("GOOD has [{table}]"));
    let body = &GOOD[at..];
    let end = body[1..].find("\n[").map(|e| e + 2).unwrap_or(body.len());
    let in_table = &body[..end];
    let line = in_table
        .lines()
        .find(|l| l.starts_with(&head))
        .unwrap_or_else(|| panic!("GOOD sets {field}"));
    assert_eq!(
        in_table.lines().filter(|l| l.starts_with(&head)).count(),
        1,
        "GOOD has one {key} line in [{table}]"
    );
    let to = value.map(|v| format!("{key} = {v}\n")).unwrap_or_default();
    let line_at = at + in_table.find(&format!("{line}\n")).expect("the line");
    format!("{}{}{}", &GOOD[..line_at], to, &GOOD[line_at + line.len() + 1..])
}

/// `GOOD` with one whole `[table]` taken out.
fn good_without(table: &str) -> String {
    let at = GOOD.find(&format!("[{table}]\n")).unwrap_or_else(|| panic!("GOOD has [{table}]"));
    let end = GOOD[at + 1..].find("\n[").map(|e| at + e + 2).unwrap_or(GOOD.len());
    format!("{}{}", &GOOD[..at], &GOOD[end..])
}

/// A brand that isn't ours leaves out none of the fields that name us
/// or reach us: each one left out is refused, naming it. Left out, a
/// partner's build would show our company, our sign-in name, our site
/// or our support address, or take our updates.
#[test]
fn a_brand_not_ours_sets_each_field_that_names_us() {
    let t = TempBrand::new("not-ours-whole", Some(GOOD));
    let b = load(&t.file(), &default_file()).expect("GOOD sets every field it must");
    assert!(!b.ours, "a brand in the temp dir is not ours");
    for (i, field) in SETS_ITS_OWN.iter().enumerate() {
        refused(
            &format!("not-ours-missing-{i}"),
            &good_setting(field, None),
            &format!("{field} is missing: a brand that isn't ours sets its own (the default brand's would show ours)"),
        );
    }
    for (i, field) in SETS_ON_PURPOSE.iter().enumerate() {
        // [control] is all six or none: control.connect is left out
        // with its table (a table without it is refused for that).
        let text = if *field == "control.connect" { good_without("control") } else { good_setting(field, None) };
        refused(
            &format!("not-ours-unset-{i}"),
            &text,
            &format!("{field} is missing: a brand that isn't ours sets it on purpose (the default brand's is ours)"),
        );
    }
    // A whole table left out is named by its first field.
    let at = GOOD.find("[phone]\n").expect("GOOD has [phone]");
    refused(
        "not-ours-no-phone",
        &GOOD[..at],
        "phone.bundle_id is missing: a brand that isn't ours sets it on purpose",
    );
}

/// brand/xy (a partner's stand-in) sets its own bundle id and home, and
/// is refused without either, naming the field.
#[test]
fn a_partner_brand_sets_its_own_bundle_id_and_home() {
    let xy_text = std::fs::read_to_string(repo("brand/xy/brand.toml")).expect("read brand/xy");
    let xy = load(&repo("brand/xy/brand.toml"), &default_file()).expect("brand/xy loads");
    let base = default_fields();
    assert_ne!(xy.fields.bundle_id, base.bundle_id);
    assert_ne!(xy.fields.home, base.home);
    for (field, line) in [
        ("package.bundle_id", format!("bundle_id = {:?}\n", xy.fields.bundle_id)),
        ("machine.home", format!("home = {:?}\n", xy.fields.home)),
    ] {
        assert_eq!(xy_text.matches(&line).count(), 1, "brand/xy spells {field} once");
        refused(
            &format!("xy-without-{field}"),
            &xy_text.replacen(&line, "", 1),
            &format!("{field} is missing: a brand that isn't ours sets its own"),
        );
    }
}

/// A brand that isn't ours may not set a field of SETS_ITS_OWN to the
/// default brand's own value, nor carry one of its update keys. The
/// fields of SETS_ON_PURPOSE may be ours when the brand writes them.
#[test]
fn a_brand_not_ours_may_not_take_our_values() {
    let text = std::fs::read_to_string(default_file()).expect("read brand/k2");
    let doc: toml::Table = toml::from_str(&text).expect("brand/k2 is TOML");
    let ours = |field: &str| -> String {
        let (table, key) = field.split_once('.').expect("table.key");
        doc[table][key]
            .as_str()
            .unwrap_or_else(|| panic!("brand/k2 spells {field}"))
            .to_string()
    };
    for (i, field) in SETS_ITS_OWN.iter().enumerate() {
        // Lists, below. Our app zone is refused by the password rule
        // first (xy_with_a_k2_dev_app_zone_is_refused).
        if ["update.keys", "zones.edge_keys", "zones.app"].contains(field) {
            continue;
        }
        let v = ours(field);
        assert!(!v.is_empty(), "brand/k2's {field} is a value of ours");
        // Our bundle id with a home of its own is refused for sharing
        // our ids (parse_fields) before this check: give it our home too.
        let text = good_setting(field, Some(&format!("{v:?}")));
        let text = if *field == "package.bundle_id" {
            text.replacen("home = \".ab\"", &format!("home = {:?}", ours("machine.home")), 1)
        } else {
            text
        };
        refused(
            &format!("not-ours-ours-{i}"),
            &text,
            &format!("{field} is the default brand's own value {v:?}: a brand that isn't ours sets its own"),
        );
    }
    let keys = doc["update"]["keys"]
        .as_array()
        .expect("brand/k2's update.keys");
    assert!(!keys.is_empty());
    for (i, k) in keys.iter().enumerate() {
        let (id, line) = (
            k["key_id"].as_str().expect("key_id"),
            k["pubkey"].as_str().expect("pubkey"),
        );
        refused(
            &format!("not-ours-key-{i}"),
            &good_setting(
                "update.keys",
                Some(&format!(
                    "[{{ role = \"primary\", key_id = \"{id}\", pubkey = \"{line}\" }}]"
                )),
            ),
            &format!("update.keys holds the default brand's own update key {id}: a brand that isn't ours sets its own"),
        );
    }
    // "" is no link: not ours. GOOD's dashboard and feedback are "".
    assert!(GOOD.contains("dashboard = \"\"\n") && GOOD.contains("feedback = \"\"\n"));
    // The phone app and Postal may be ours, written on purpose.
    let mut text = good_setting("mail.postal", Some("true"));
    let phone_at = text.find("[phone]\n").expect("GOOD has [phone]");
    for key in ["bundle_id", "team_id", "push_topic"] {
        let line = text[phone_at..]
            .lines()
            .find(|l| l.starts_with(&format!("{key} = ")))
            .expect("GOOD sets the phone")
            .to_string();
        let (head, tail) = text.split_at(phone_at);
        text = format!(
            "{head}{}",
            tail.replacen(&line, &format!("{key} = {:?}", ours(&format!("phone.{key}"))), 1)
        );
    }
    let t = TempBrand::new("not-ours-our-phone", Some(&text));
    let f = load(&t.file(), &default_file())
        .expect("our phone app and Postal, written on purpose, load")
        .fields;
    let base = default_fields();
    assert_eq!(
        (
            &f.phone_bundle_id,
            &f.phone_team_id,
            &f.push_topic,
            f.postal
        ),
        (
            &base.phone_bundle_id,
            &base.phone_team_id,
            &base.push_topic,
            true
        )
    );
}

/// Ours is brand k2 or k5 in this repo's own brand/<id>. A copy of
/// brand/k2 in a folder named k2 elsewhere is not ours: it is held to
/// the rule of a brand that isn't ours, so it may not leave a field
/// out, nor keep our values.
#[test]
fn a_copy_of_our_brand_elsewhere_is_not_ours() {
    let root = repo("");
    assert!(ours::is_ours("k2", &repo("brand/k2"), &root));
    assert!(ours::is_ours("k5", &repo("brand/k5"), &root));
    assert!(!ours::is_ours("xy", &repo("brand/xy"), &root));
    assert!(
        !ours::is_ours("k5", &repo("brand/k2"), &root),
        "the id and the folder agree"
    );
    let t = TempBrand::new("copy-k2", None);
    let dir = t.dir.join("brand").join("k2");
    std::fs::create_dir_all(&dir).expect("make the copy's folder");
    assert!(
        !ours::is_ours("k2", &dir, &root),
        "a folder named k2 outside the repo's brand/"
    );
    let text = std::fs::read_to_string(default_file()).expect("read brand/k2");
    let file = dir.join("brand.toml");
    let err_of = |text: &str| -> String {
        std::fs::write(&file, text).expect("write the copy");
        load(&file, &default_file()).expect_err("a copy of brand/k2 elsewhere is refused")
    };
    // The password rule is named first: our sign-in zone is ours.
    let err = err_of(&text);
    let app = default_fields().app_zone;
    assert!(
        err.contains(&format!("zones.app {app:?} is k2.dev or a name under it: a password is typed on the sign-in edge")),
        "{err}"
    );
    // With a sign-in zone of its own, our bundle id is named next.
    let err = err_of(&text.replacen(&format!("app = {app:?}"), "app = \"app.copy.example.invalid\"", 1));
    let bundle = default_fields().bundle_id;
    assert!(
        err.contains(&format!("package.bundle_id is the default brand's own value {bundle:?}: a brand that isn't ours sets its own")),
        "{err}"
    );
    let gap: String = text
        .lines()
        .filter(|l| !l.starts_with("login = "))
        .map(|l| format!("{l}\n"))
        .collect();
    assert_eq!(
        gap.lines().count() + 1,
        text.lines().count(),
        "brand/k2 has one login line"
    );
    let err = err_of(&gap);
    assert!(
        err.contains("names.login is missing: a brand that isn't ours sets its own (the default brand's would show ours)"),
        "{err}"
    );
}

/// Ours load unchanged and are ours; brand/xy is not ours and loads,
/// with its own values for every field that names us.
#[test]
fn ours_load_as_ours_and_brand_xy_as_its_own() {
    let file = default_file();
    let k2 = load(&file, &file).expect("brand/k2 loads");
    assert!(k2.ours);
    assert!(render_names(&k2).contains("pub const IS_OURS: bool = true;\n"));
    let k5 = load(&repo("brand/k5/brand.toml"), &file).expect("brand/k5 loads");
    assert!(k5.ours);
    assert_eq!(
        k5.fields.company,
        default_fields().company,
        "brand/k5 keeps our names"
    );
    let xy = load(&repo("brand/xy/brand.toml"), &file).expect("brand/xy loads");
    assert!(!xy.ours);
    assert!(render_names(&xy).contains("pub const IS_OURS: bool = false;\n"));
    let base = default_fields();
    for (what, mine, ours) in [
        ("names.company", &xy.fields.company, &base.company),
        ("names.login", &xy.fields.login, &base.login),
        ("zones.label", &xy.fields.label_zone, &base.label_zone),
        ("zones.app", &xy.fields.app_zone, &base.app_zone),
        ("links.site", &xy.fields.site, &base.site),
        (
            "links.support_email",
            &xy.fields.support_email,
            &base.support_email,
        ),
        (
            "links.contact_email",
            &xy.fields.contact_email,
            &base.contact_email,
        ),
        ("links.repo", &xy.fields.repo, &base.repo),
        ("feeds.daemon", &xy.fields.daemon_feed, &base.daemon_feed),
        ("feeds.downloads", &xy.fields.downloads, &base.downloads),
    ] {
        assert_ne!(mine, ours, "brand/xy sets its own {what}");
    }
}

/// `[control]` is all six or none: a brand that sets one control
/// endpoint sets them all (K2's ruling), so ours and a brand's are
/// never mixed. Each one left out is named.
#[test]
fn a_partial_control_table_is_refused() {
    for (i, key) in CONTROL_KEYS.iter().enumerate() {
        let line = FULL
            .lines()
            .find(|l| l.starts_with(&format!("{key} = ")))
            .unwrap_or_else(|| panic!("FULL sets control.{key}"));
        refused(
            &format!("control-partial-{i}"),
            &full_with(&format!("{line}\n"), ""),
            &format!("[control] leaves out {key}: a brand that sets [control] sets all six"),
        );
    }
    refused(
        "control-empty",
        &format!("{}[control]\n", good_without("control")),
        "[control] leaves out relay, relay_list, connect, cert, push, web_api",
    );
}

/// brand/k5 (ours) sets [control] to our six control addresses under
/// k5.dev (0.47.6): each is the default brand's, the one
/// `the_service_addresses_are_what_they_were` (k2-client's hosts module)
/// spells out, with k2.dev made k5.dev. brand/k5-preview (ours) still
/// leaves [control] out and resolves to the default brand's.
#[test]
fn brand_k5_s_control_is_ours_under_k5_dev() {
    let f = load(&repo("brand/k5/brand.toml"), &default_file())
        .expect("brand/k5 loads")
        .fields;
    let hosts =
        std::fs::read_to_string(repo("crates/k2-client/src/hosts.rs")).expect("read hosts.rs");
    let spelled = |name: &str| -> String {
        let head = format!("assert_eq!({name}, \"");
        let line = hosts
            .lines()
            .map(str::trim)
            .find(|l| l.starts_with(&head))
            .unwrap_or_else(|| panic!("hosts.rs spells out {name}"));
        line[head.len()..]
            .strip_suffix("\");")
            .unwrap_or_else(|| panic!("{line}"))
            .to_string()
    };
    let in_k5 = |s: String| s.replace("//k2.dev", "//k5.dev").replace(".k2.dev", ".k5.dev");
    assert_eq!(
        [&f.relay, &f.relay_list, &f.connect, &f.cert, &f.push, &f.web_api].map(String::as_str),
        [
            in_k5(spelled("RELAY_HOST")),
            in_k5(spelled("RELAY_LIST_URL")),
            in_k5(spelled("CONNECT_BASE")),
            in_k5(spelled("CERT_BROKER_URL")),
            in_k5(spelled("PUSH_GATEWAY_URL")),
            in_k5(spelled("WEB_API_BASE")),
        ]
        .each_ref()
        .map(String::as_str)
    );
    assert!(f.connect.ends_with(".k5.dev") && f.relay.ends_with(".k5.dev"), "{} {}", f.connect, f.relay);
    let preview = std::fs::read_to_string(repo("brand/k5-preview/brand.toml")).expect("read brand/k5-preview");
    let doc: toml::Table = toml::from_str(&preview).expect("brand/k5-preview is TOML");
    assert!(doc.get("control").is_none(), "brand/k5-preview leaves [control] out");
    let p = load(&repo("brand/k5-preview/brand.toml"), &default_file())
        .expect("brand/k5-preview loads")
        .fields;
    let base = default_fields();
    assert_eq!(
        (&p.relay, &p.relay_list, &p.connect, &p.cert, &p.push, &p.web_api),
        (&base.relay, &base.relay_list, &base.connect, &base.cert, &base.push, &base.web_api)
    );
}

#[test]
fn resolve_brand_dir_normalizes_relative_and_absolute_spellings() {
    use std::ffi::OsStr;
    let root = repo("");
    let want_k2 = resolve_brand_dir(None, &root).expect("default brand/k2 resolves");
    assert_eq!(
        resolve_brand_dir(Some(OsStr::new("")), &root).expect("empty K2_BRAND_DIR"),
        want_k2
    );
    assert_eq!(
        resolve_brand_dir(Some(OsStr::new("brand/k2")), &root).expect("brand/k2"),
        want_k2
    );

    let want_k5 = resolve_brand_dir(Some(OsStr::new("brand/k5")), &root).expect("brand/k5");
    assert_eq!(
        resolve_brand_dir(Some(OsStr::new("./brand/k5/")), &root).expect("./brand/k5/"),
        want_k5
    );
    assert_eq!(
        resolve_brand_dir(Some(root.join("brand/k5").as_os_str()), &root).expect("abs brand/k5"),
        want_k5
    );
    let canon_k5 = root.join("brand/k5").canonicalize().expect("brand/k5 exists");
    assert_eq!(
        resolve_brand_dir(Some(canon_k5.as_os_str()), &root).expect("canon brand/k5"),
        want_k5
    );

    let outside = TempBrand::new("outside-dir", None);
    let outside_dir = outside.file().parent().expect("parent").to_path_buf();
    let resolved_outside =
        resolve_brand_dir(Some(outside_dir.as_os_str()), &root).expect("outside dir resolves");
    assert_eq!(
        resolved_outside.canonicalize().expect("canon resolved"),
        outside_dir.canonicalize().expect("canonical outside dir")
    );
}

#[test]
fn resolve_brand_dir_fails_on_missing_leaf_directory() {
    let root = repo("");
    let missing = root.join("brand/nonexistent-brand");
    let err = resolve_brand_dir(Some(missing.as_os_str()), &root)
        .expect_err("missing brand folder must fail loudly");
    assert!(err.contains("K2_BRAND_DIR"), "{err}");
}

// On Windows, GetFullPathNameW collapses `nonexistent\..` lexically before
// touching disk; the missing-intermediate-parent check is Unix-specific.
#[cfg(unix)]
#[test]
fn resolve_brand_dir_fails_on_missing_intermediate_component() {
    let root = repo("");
    let missing = root.join("brand/nonexistent-parent/../k5");
    let err = resolve_brand_dir(Some(missing.as_os_str()), &root)
        .expect_err("missing intermediate path component must fail instead of folding to brand/k5");
    assert!(err.contains("K2_BRAND_DIR"), "{err}");

    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let watch = rerun_if_changed_path(&missing.join("brand.toml"), &manifest, &root);
    assert_ne!(
        watch,
        PathBuf::from("../../brand/k5/brand.toml"),
        "missing component must not fold to in-repo brand/k5 watch path"
    );
}

#[cfg(unix)]
#[test]
fn resolve_brand_dir_follows_symlink_parent_instead_of_lexical_folding() {
    let scratch = TempBrand::new("symlink-parent", None);
    let base = scratch.file().parent().expect("scratch parent").to_path_buf();
    let fake_repo = base.join("repo");
    let fake_manifest = fake_repo.join("crates/k2-brand");
    let partners = base.join("partners");
    std::fs::create_dir_all(fake_repo.join("brand/k5")).expect("in-repo k5");
    std::fs::create_dir_all(&fake_manifest).expect("fake manifest");
    std::fs::create_dir_all(partners.join("current")).expect("partner current");
    std::fs::create_dir_all(partners.join("k5")).expect("partner k5");
    std::fs::write(fake_repo.join("brand/k5/brand.toml"), "id = \"k5\"\n").expect("in-repo toml");
    std::fs::write(partners.join("k5/brand.toml"), "id = \"k5\"\n").expect("partner toml");

    std::os::unix::fs::symlink(partners.join("current"), fake_repo.join("brand/link"))
        .expect("create symlink parent");

    // OS resolves `brand/link/../k5` via `link -> partners/current`, so its parent
    // is `partners`, yielding `partners/k5` (NOT `repo/brand/k5`).
    let through_link = fake_repo.join("brand/link/../k5");
    let resolved = resolve_brand_dir(Some(through_link.as_os_str()), &fake_repo)
        .expect("symlink-parent path resolves");
    let want_partner = partners.join("k5").canonicalize().expect("canon partner k5");
    let in_repo_k5 = fake_repo
        .join("brand/k5")
        .canonicalize()
        .expect("canon in-repo k5");
    assert_eq!(resolved, want_partner);
    assert_ne!(resolved, in_repo_k5);
    assert!(
        !ours::is_ours("k5", &resolved, &fake_repo),
        "symlink-parent external brand must never be treated as our in-repo brand"
    );

    let watch = rerun_if_changed_path(&resolved.join("brand.toml"), &fake_manifest, &fake_repo);
    assert_eq!(
        watch,
        want_partner.join("brand.toml"),
        "rerun watch must point at the resolved external brand file, not ../../brand/k5/brand.toml"
    );

    // Symlink-traversing selectors (both symlinked parent and symlinked dir)
    // emit the raw selector and SYMLINK_FORCE_REEVAL_WATCH so repointing a
    // symlink to an older-mtime file still re-evaluates build.rs.
    assert!(brand_path::selector_traverses_symlink(
        Some(through_link.as_os_str()),
        &resolved,
        &fake_repo
    ));
    let watches = brand_path::brand_watch_paths(
        Some(through_link.as_os_str()),
        &resolved,
        &resolved.join("brand.toml"),
        &fake_manifest,
        &fake_repo,
    );
    assert!(
        watches.contains(&PathBuf::from(brand_path::SYMLINK_FORCE_REEVAL_WATCH)),
        "symlink-parent selector must emit force-reeval watch: {watches:?}"
    );
    assert!(
        watches.contains(&through_link),
        "symlink-parent selector must watch original selector: {watches:?}"
    );

    // Symlinked brand dir (`brand/current -> brand/k5`) also triggers force-reeval.
    std::os::unix::fs::symlink(fake_repo.join("brand/k5"), fake_repo.join("brand/current"))
        .expect("create symlink dir");
    let dir_sel = std::ffi::OsStr::new("brand/current");
    let dir_res = resolve_brand_dir(Some(dir_sel), &fake_repo).expect("resolve symlink dir");
    assert!(brand_path::selector_traverses_symlink(
        Some(dir_sel),
        &dir_res,
        &fake_repo
    ));
    let dir_watches = brand_path::brand_watch_paths(
        Some(dir_sel),
        &dir_res,
        &dir_res.join("brand.toml"),
        &fake_manifest,
        &fake_repo,
    );
    assert!(
        dir_watches.contains(&PathBuf::from(brand_path::SYMLINK_FORCE_REEVAL_WATCH)),
        "symlink dir selector must emit force-reeval watch: {dir_watches:?}"
    );

    // Symlinked `brand.toml` inside a real directory also triggers force-reeval.
    let real_dir = fake_repo.join("brand/real-with-link");
    std::fs::create_dir_all(&real_dir).expect("create real dir");
    std::os::unix::fs::symlink(
        partners.join("k5/brand.toml"),
        real_dir.join("brand.toml"),
    )
    .expect("create symlinked brand.toml");
    let real_sel = std::ffi::OsStr::new("brand/real-with-link");
    let real_res = resolve_brand_dir(Some(real_sel), &fake_repo).expect("resolve real dir");
    assert!(
        brand_path::selector_traverses_symlink(Some(real_sel), &real_res, &fake_repo),
        "symlinked brand.toml inside real dir must trigger force-reeval"
    );
}

#[test]
fn normal_non_symlink_selectors_emit_single_manifest_relative_watch() {
    use std::ffi::OsStr;
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest
        .parent()
        .and_then(Path::parent)
        .expect("crates/k2-brand");

    for raw in [
        None,
        Some(OsStr::new("brand/k5")),
        Some(OsStr::new("./brand/k5/")),
    ] {
        let dir = resolve_brand_dir(raw, root).expect("resolve normal brand dir");
        assert!(
            !brand_path::selector_traverses_symlink(raw, &dir, root),
            "normal selector {raw:?} must not trigger symlink force-reeval"
        );
        let watches = brand_path::brand_watch_paths(
            raw,
            &dir,
            &dir.join("brand.toml"),
            &manifest,
            root,
        );
        assert_eq!(watches.len(), 1, "normal selector {raw:?} watches only resolved file: {watches:?}");
        assert!(
            !watches.contains(&PathBuf::from(brand_path::SYMLINK_FORCE_REEVAL_WATCH)),
            "{watches:?}"
        );
    }

    // Absolute in-repo spelling also avoids force-reeval.
    let abs_k5 = root.join("brand/k5");
    let dir = resolve_brand_dir(Some(abs_k5.as_os_str()), root).expect("resolve abs k5");
    assert!(!brand_path::selector_traverses_symlink(
        Some(abs_k5.as_os_str()),
        &dir,
        root
    ));
}

#[test]
fn rerun_if_changed_path_is_manifest_relative_inside_workspace() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest
        .parent()
        .and_then(Path::parent)
        .expect("crates/k2-brand");

    assert_eq!(
        rerun_if_changed_path(&manifest.join("data/names-vectors.json"), &manifest, root),
        PathBuf::from("data/names-vectors.json")
    );
    assert_eq!(
        rerun_if_changed_path(&root.join("brand/k5/brand.toml"), &manifest, root),
        PathBuf::from("../../brand/k5/brand.toml")
    );
    assert_eq!(
        rerun_if_changed_path(&root.join("resources/tray-icon.png"), &manifest, root),
        PathBuf::from("../../resources/tray-icon.png")
    );

    let outside = TempBrand::new("outside-rerun", Some("schema = 1\n"));
    let outside_file = outside.file();
    assert_eq!(
        rerun_if_changed_path(&outside_file, &manifest, root)
            .canonicalize()
            .expect("canon rerun"),
        outside_file.canonicalize().expect("canonical outside file")
    );
}

#[test]
fn strip_verbatim_prefix_handles_safe_and_unsafe_windows_paths() {
    assert_eq!(
        brand_path::strip_verbatim_prefix_str(r"\\?\C:\repo\brand\k5"),
        Some(r"C:\repo\brand\k5")
    );
    assert_eq!(
        brand_path::strip_verbatim_prefix_str(r"\\?\UNC\server\share\brand\k5"),
        None
    );
    assert_eq!(
        brand_path::strip_verbatim_prefix_str(r"\\?\C:\repo\brand\..\k5"),
        None
    );
    assert_eq!(
        brand_path::strip_verbatim_prefix_str(r"\\?\C:\repo/brand\k5"),
        None
    );
    assert_eq!(
        brand_path::strip_verbatim_prefix_str(r"\\?\C:\repo\CON\k5"),
        None
    );
    assert_eq!(
        brand_path::strip_verbatim_prefix_str(r"\\?\C:\repo\com1.txt\k5"),
        None
    );
    assert_eq!(
        brand_path::strip_verbatim_prefix_str(r"\\?\C:\repo\trailing.\k5"),
        None
    );
    let long = format!(r"\\?\C:\{}", "a".repeat(250));
    assert_eq!(brand_path::strip_verbatim_prefix_str(&long), None);
}

#[test]
fn write_if_changed_skips_identical_rewrites() {
    let t = TempBrand::new("idempotent-write", None);
    let out = t.file().with_file_name("brand.rs");
    assert!(write_if_changed(&out, b"pub const X: &str = \"a\";\n").expect("first write"));
    let mtime_first = std::fs::metadata(&out)
        .expect("meta after first write")
        .modified()
        .expect("mtime");
    std::thread::sleep(std::time::Duration::from_millis(20));
    assert!(!write_if_changed(&out, b"pub const X: &str = \"a\";\n").expect("second write"));
    let mtime_second = std::fs::metadata(&out)
        .expect("meta after second write")
        .modified()
        .expect("mtime");
    assert_eq!(mtime_first, mtime_second, "identical bytes must not bump mtime");

    assert!(write_if_changed(&out, b"pub const X: &str = \"b\";\n").expect("changed write"));
    assert_eq!(
        std::fs::read(&out).expect("read updated"),
        b"pub const X: &str = \"b\";\n"
    );
}
