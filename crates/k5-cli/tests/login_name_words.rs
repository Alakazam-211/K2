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

#[test]
fn guard_no_product_plus_connect_in_the_cli() {
    let mut files = Vec::new();
    walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    assert!(!files.is_empty(), "the source was read");
    let found: Vec<String> = files
        .iter()
        .flat_map(|(path, text)| {
            text.lines()
                .enumerate()
                .filter(|(_, line)| line.contains("{PRODUCT} Connect") || line.contains("{product} Connect"))
                .map(move |(i, line)| format!("{path}:{}: {}", i + 1, line.trim()))
        })
        .collect();
    assert!(found.is_empty(), "name the sign-in with the brand's login name:\n{}", found.join("\n"));
}
