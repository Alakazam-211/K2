//! The work-tree patch (`k2 compute run --dirty`) against git
//! itself: the patch K2 writes on gix, applied with `git apply --binary`
//! to a fresh checkout of HEAD (as the node applies it), gives exactly the
//! tree the source's work tree holds.

use super::*;
use crate::git_fixture::{self as fx, write};
use std::path::Path;

const BIG: u64 = 64 * 1024 * 1024;

/// git's base85 decode (`decode_85` + the per-line length byte), for the
/// round trip below.
fn decode_literal(text: &str) -> (usize, Vec<u8>) {
    let mut lines = text.lines();
    let size: usize = lines.next().and_then(|l| l.strip_prefix("literal ")).expect("literal line").parse().expect("size");
    let mut packed = Vec::new();
    for l in lines.take_while(|l| !l.is_empty()) {
        let b = l.as_bytes();
        let n = if b[0] <= b'Z' { (b[0] - b'A' + 1) as usize } else { (b[0] - b'a' + 27) as usize };
        let mut out = Vec::new();
        for group in b[1..].chunks(5) {
            let mut acc: u64 = 0;
            for c in group {
                acc = acc * 85 + EN85.iter().position(|x| x == c).expect("a base85 char") as u64;
            }
            out.extend_from_slice(&(acc as u32).to_be_bytes());
        }
        out.truncate(n);
        packed.extend(out);
    }
    let mut data = Vec::new();
    use std::io::Read;
    flate2::read::ZlibDecoder::new(packed.as_slice()).read_to_end(&mut data).expect("inflate");
    (size, data)
}

#[test]
fn base85_and_binary_literals_round_trip() {
    // Every literal decodes (git's way) back to what it carries, whatever
    // the line lengths: empty, one byte, a line's 52, one past it, many.
    let big: Vec<u8> = (0..5000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
    let cases: [&[u8]; 5] = [b"", b"\0", &[7u8; 52], &[9u8; 53], &big];
    for data in cases {
        let mut out = Vec::new();
        binary_literal(&mut out, data).expect("literal");
        let text = String::from_utf8(out).expect("ascii");
        assert!(text.ends_with("\n\n"), "{text:?}");
        assert_eq!(decode_literal(&text), (data.len(), data.to_vec()), "{text}");
    }
    assert_eq!(encode_85(&[0, 0, 0, 0]), b"00000");
    assert_eq!(encode_85(&[0xff, 0xff, 0xff, 0xff]), b"|NsC0");
    assert_eq!(quoted("a/", "plain name.txt"), "a/plain name.txt");
    assert_eq!(quoted("b/", "tab\there\"q\\"), "\"b/tab\\there\\\"q\\\\\"");
}

/// Apply `patch` to a fresh detached checkout of `src`'s HEAD; return it.
fn applied(src: &Path, patch: &[u8], tag: &str) -> std::path::PathBuf {
    let dst = fx::tmp(tag).join("wt");
    fx::git(src, &["worktree", "add", "-q", "--detach", dst.to_str().expect("utf8"), "HEAD"]);
    let file = fx::tmp(&format!("{tag}-patch")).join("patch.diff");
    std::fs::write(&file, patch).expect("write patch");
    if !patch.is_empty() {
        fx::git(&dst, &["apply", "--binary", "--whitespace=nowarn", file.to_str().expect("utf8")]);
    }
    dst
}

/// The tree `git add -A` would commit in `dir` (its own index).
fn tree_of(dir: &Path) -> String {
    fx::git(dir, &["add", "-A"]);
    fx::git(dir, &["write-tree"])
}

#[test]
fn the_patch_applies_to_head_and_gives_the_work_tree() {
    let d = fx::init("patch-oracle");
    write(&d, "a.txt", "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\n");
    write(&d, "nonl.txt", "first\nlast without newline");
    write(&d, "del.txt", "going away\n");
    write(&d, "bin.dat", [0u8, 1, 2, 3, 255, 0, 9]);
    write(&d, "crlf.txt", "a\r\nb\r\n");
    write(&d, "empty.txt", "");
    write(&d, "becomes-empty.txt", "something\n");
    write(&d, "sub dir/name with space.txt", "x\n");
    write(&d, "staged-then-edited.txt", "v1\n");
    #[cfg(unix)]
    {
        write(&d, "tab\tname.txt", "t\n");
        write(&d, "run.sh", "#!/bin/sh\necho hi\n");
        write(&d, "typechange", "a file first\n");
        crate::test_env::symlink("a.txt", d.join("link")).expect("symlink");
    }
    fx::commit_all(&d, "base");

    write(&d, "a.txt", "one\ntwo\nthree\nFOUR\nfive\nsix\nseven\neight\nnine\nten\neleven\n");
    write(&d, "nonl.txt", "first\nchanged, still no newline");
    std::fs::remove_file(d.join("del.txt")).expect("rm");
    write(&d, "bin.dat", [0u8, 1, 2, 3, 254, 0, 9, 10]);
    write(&d, "crlf.txt", "a\r\nB\r\nc\r\n");
    write(&d, "empty.txt", "now has text\n");
    write(&d, "becomes-empty.txt", "");
    write(&d, "sub dir/name with space.txt", "y\n");
    write(&d, "new.txt", "brand new\n");
    write(&d, "new.bin", [0u8, 0, 7]);
    write(&d, "new-empty.txt", "");
    fx::git(&d, &["add", "--", "new.txt", "new.bin", "new-empty.txt"]);
    write(&d, "staged-then-edited.txt", "v2\n");
    fx::git(&d, &["add", "--", "staged-then-edited.txt"]);
    write(&d, "staged-then-edited.txt", "v3\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        write(&d, "tab\tname.txt", "T\n");
        std::fs::set_permissions(d.join("run.sh"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        std::fs::remove_file(d.join("typechange")).expect("rm");
        crate::test_env::symlink("nonl.txt", d.join("typechange")).expect("symlink");
        std::fs::remove_file(d.join("link")).expect("rm link");
        crate::test_env::symlink("bin.dat", d.join("link")).expect("relink");
    }

    let repo = crate::gitx::discover(&d).expect("repo");
    let patch = worktree_patch(&repo, BIG).expect("patch");
    let text = String::from_utf8_lossy(&patch).to_string();
    assert!(text.contains("+FOUR") && text.contains("GIT binary patch") && text.contains("deleted file mode"), "{text}");
    #[cfg(unix)]
    assert!(text.contains("old mode 100644\nnew mode 100755"), "{text}");

    let dst = applied(&d, &patch, "patch-oracle-dst");
    assert_eq!(tree_of(&dst), tree_of(&d), "the patched checkout matches the work tree\n{text}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dst.join("run.sh")).expect("run.sh").permissions().mode();
        assert!(mode & 0o111 != 0, "the exec bit came across");
        assert_eq!(std::fs::read_link(dst.join("typechange")).expect("now a link"), Path::new("nonl.txt"));
    }
}

#[test]
fn a_clean_tree_has_an_empty_patch_and_the_cap_holds() {
    let d = fx::init("patch-clean");
    write(&d, "a.txt", "a\n");
    fx::commit_all(&d, "base");
    let repo = crate::gitx::discover(&d).expect("repo");
    assert!(worktree_patch(&repo, BIG).expect("patch").is_empty());
    write(&d, "a.txt", "a much longer line than the cap allows\n");
    let e = worktree_patch(&repo, 8).expect_err("over the cap");
    assert!(e.contains("over"), "{e}");
}
