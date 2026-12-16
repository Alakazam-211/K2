//! The sign-in service is named by the brand's login name (`LOGIN_NAME`,
//! the `{login}` slot), never as the product's name plus "Connect": a
//! partner brand's sign-in has a name of its own.

use std::fs;
use std::path::Path;

fn walk(dir: &Path, out: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(dir).expect("read the source folder") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            walk(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let text = fs::read_to_string(&path).expect("read a source file");
            out.push((path.display().to_string(), text));
        }
    }
}

/// The product's name, however a line spells it, then " Connect" as a
/// word of its own (not "Connected", "Connection").
const PRODUCT_THEN_CONNECT: [&str; 6] = ["{PRODUCT} Connect", "{product} Connect", "{PRODUCT_NAME} Connect", "{p} Connect", "{} Connect", "product_name!(), \" Connect"];

fn says_product_connect(line: &str, next: &str) -> bool {
    let whole_word = |at: usize, len: usize| !line[at + len..].starts_with(|c: char| c.is_alphanumeric());
    let one_line = PRODUCT_THEN_CONNECT.iter().any(|n| line.match_indices(n).any(|(at, _)| whole_word(at, n.len())));
    // `concat!(…, product_name!(),` with `" Connect …"` on the next line.
    let split = line.trim_end().ends_with("product_name!(),") && next.trim_start().strip_prefix("\" Connect").is_some_and(|r| !r.starts_with(|c: char| c.is_alphanumeric()));
    one_line || split
}

#[test]
fn guard_no_product_plus_connect_in_the_cli() {
    let mut files = Vec::new();
    walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    assert!(!files.is_empty(), "the source was read");
    let found: Vec<String> = files
        .iter()
        .flat_map(|(path, text)| {
            let lines: Vec<&str> = text.lines().collect();
            (0..lines.len())
                .filter(|&i| says_product_connect(lines[i], lines.get(i + 1).copied().unwrap_or("")))
                .map(|i| format!("{path}:{}: {}", i + 1, lines[i].trim()))
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(found.is_empty(), "name the sign-in with the brand's login name:\n{}", found.join("\n"));
}

/// The scan itself finds every spelling, so the guard above can't pass
/// for a reason of its own.
#[test]
fn guard_the_scan_finds_each_spelling() {
    for line in [
        "format!(\"{PRODUCT} Connect commands\")",
        "\"your {product} Connect host\"",
        "relay-only TURN through {PRODUCT_NAME} Connect, no public port",
        "\"not checked: no {p} Connect tunnel token\"",
        "o.out(&format!(\"{} Connect tunnel\", product_name!()));",
        "concat!(product_name!(), \" Connect\");",
    ] {
        assert!(says_product_connect(line, ""), "{line}");
    }
    assert!(says_product_connect("        product_name!(),", "        \" Connect user token.\\n\","));
    for line in ["\"{} Connected\"", "\"{PRODUCT} Connection refused\"", "\"{LOGIN} account\"", "\"K2 Connect\""] {
        assert!(!says_product_connect(line, ""), "{line}");
    }
    assert!(!says_product_connect("        product_name!(),", "        \" daemon\""));
}
