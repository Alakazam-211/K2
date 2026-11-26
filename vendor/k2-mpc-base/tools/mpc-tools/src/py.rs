//! Python's text habits that the ported tools kept, so their outputs stay the same.

/// Python's `str.isspace()` (and `\s` in its regular expressions): Unicode whitespace, plus
/// the four separators U+001C to U+001F, which Unicode does not count as whitespace.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Python's `str.strip()` with no argument.
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// Python's `str.split()` with no argument: runs of whitespace separate, none are empty.
pub fn split(s: &str) -> Vec<&str> {
    s.split(is_space).filter(|w| !w.is_empty()).collect()
}

/// What Python's text-mode read gives: `\r\n` and a lone `\r` both become `\n`.
pub fn universal_newlines(s: &str) -> String {
    if !s.contains('\r') {
        return s.to_string();
    }
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// Bytes decoded as Python's `errors="replace"` does, then read in text mode.
pub fn read_text_lossy(bytes: &[u8]) -> String {
    universal_newlines(&String::from_utf8_lossy(bytes))
}

/// Python's `str.splitlines()`: lines end at `\n`, `\r\n`, `\r`, `\v`, `\f`, U+001C to
/// U+001E, U+0085, U+2028 and U+2029, and no empty line follows a last ending.
pub fn splitlines(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let ends = matches!(
            c,
            '\n' | '\r'
                | '\u{b}'
                | '\u{c}'
                | '\u{1c}'
                | '\u{1d}'
                | '\u{1e}'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        );
        if ends {
            out.push(&s[start..i]);
            let mut next = i + c.len_utf8();
            if c == '\r' {
                if let Some((j, '\n')) = it.peek().copied() {
                    it.next();
                    next = j + 1;
                }
            }
            start = next;
        }
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// Python's `str.rstrip()` with no argument.
pub fn rstrip(s: &str) -> &str {
    s.trim_end_matches(is_space)
}

/// Python's `os.path.normpath` on a POSIX path.
pub fn normpath(p: &str) -> String {
    if p.is_empty() {
        return ".".to_string();
    }
    let initial = if p.starts_with("//") && !p.starts_with("///") {
        2
    } else if p.starts_with('/') {
        1
    } else {
        0
    };
    let mut comps: Vec<&str> = Vec::new();
    for c in p.split('/') {
        if c.is_empty() || c == "." {
            continue;
        }
        if c != ".." || (initial == 0 && comps.is_empty()) || comps.last() == Some(&"..") {
            comps.push(c);
        } else if !comps.is_empty() {
            comps.pop();
        }
    }
    let s = "/".repeat(initial) + &comps.join("/");
    if s.is_empty() {
        ".".to_string()
    } else {
        s
    }
}

/// Python's `os.path.relpath(path, start)` on POSIX paths, relative ones taken from `cwd`.
pub fn relpath(path: &str, start: &str, cwd: &str) -> String {
    let abs = |p: &str| {
        if p.starts_with('/') {
            normpath(p)
        } else {
            normpath(&format!("{cwd}/{p}"))
        }
    };
    let (p, s) = (abs(path), abs(start));
    let pc: Vec<&str> = p.split('/').filter(|c| !c.is_empty()).collect();
    let sc: Vec<&str> = s.split('/').filter(|c| !c.is_empty()).collect();
    let common = pc.iter().zip(&sc).take_while(|(a, b)| a == b).count();
    let mut rel: Vec<&str> = vec![".."; sc.len() - common];
    rel.extend_from_slice(&pc[common..]);
    if rel.is_empty() {
        ".".to_string()
    } else {
        rel.join("/")
    }
}

/// Python's `shlex.split(s)` (POSIX mode, no comments): `None` on an unclosed quote or a
/// trailing backslash, where Python raises.
pub fn shlex_split(s: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            ' ' | '\t' | '\n' | '\r' => {
                if in_word {
                    out.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            '\'' => {
                in_word = true;
                loop {
                    match it.next()? {
                        '\'' => break,
                        x => cur.push(x),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match it.next()? {
                        '"' => break,
                        '\\' => {
                            let x = it.next()?;
                            if !matches!(x, '\\' | '"') {
                                cur.push('\\');
                            }
                            cur.push(x);
                        }
                        x => cur.push(x),
                    }
                }
            }
            '\\' => {
                in_word = true;
                cur.push(it.next()?);
            }
            x => {
                in_word = true;
                cur.push(x);
            }
        }
    }
    if in_word {
        out.push(cur);
    }
    Some(out)
}

/// Python's `repr` of a str.
pub fn repr_str(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::new();
    out.push(q);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

/// Python's `repr` of bytes: `b'..'`.
pub fn repr_bytes(b: &[u8]) -> String {
    let q = if b.contains(&b'\'') && !b.contains(&b'"') {
        b'"'
    } else {
        b'\''
    };
    let mut out = String::from("b");
    out.push(q as char);
    for &c in b {
        match c {
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            c if c == q => {
                out.push('\\');
                out.push(c as char);
            }
            0x20..=0x7e => out.push(c as char),
            c => out.push_str(&format!("\\x{c:02x}")),
        }
    }
    out.push(q as char);
    out
}

/// Python's `int(s)` on ASCII digits: spaces around, a sign, `_` between digits.
pub fn int(s: &str) -> Option<i128> {
    let t = strip(s);
    let (neg, body) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    if body.is_empty()
        || body.starts_with('_')
        || body.ends_with('_')
        || body.contains("__")
        || !body.bytes().all(|b| b.is_ascii_digit() || b == b'_')
    {
        return None;
    }
    let n: i128 = body.replace('_', "").parse().ok()?;
    Some(if neg { -n } else { n })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spaces_as_python_counts_them() {
        for c in [
            ' ', '\t', '\n', '\u{b}', '\u{c}', '\r', '\u{1c}', '\u{1f}', '\u{85}', '\u{a0}',
            '\u{3000}',
        ] {
            assert!(is_space(c), "{c:?} is whitespace to Python");
        }
        for c in ['a', '_', '\u{200b}', '\u{feff}', '\u{1b}'] {
            assert!(!is_space(c), "{c:?} is not whitespace to Python");
        }
    }

    #[test]
    fn newlines_and_splits() {
        assert_eq!(universal_newlines("a\r\nb\rc\n"), "a\nb\nc\n");
        assert_eq!(split("  a \u{a0}b\tc  "), vec!["a", "b", "c"]);
        assert_eq!(strip("\u{1c} x \n"), "x");
        assert_eq!(
            splitlines("a\nb\r\nc\rd\u{2028}e\n"),
            vec!["a", "b", "c", "d", "e"]
        );
        assert_eq!(splitlines("a\n\nb"), vec!["a", "", "b"]);
        assert!(splitlines("").is_empty());
    }

    #[test]
    fn paths_as_python() {
        for (p, want) in [
            ("../b", "../b"),
            ("../b/", "../b"),
            ("./../b", "../b"),
            ("../b/../b", "../b"),
            ("../../b", "../../b"),
            ("b", "b"),
            ("", "."),
            ("a/..", "."),
            ("//a", "//a"),
            ("///a", "/a"),
            ("/../a", "/a"),
        ] {
            assert_eq!(normpath(p), want, "{p}");
        }
        assert_eq!(relpath("/a/b/c.qnt", "/a/b", "/x"), "c.qnt");
        assert_eq!(relpath("/a/c.qnt", "/a/b/d", "/x"), "../../c.qnt");
        assert_eq!(relpath("/a/b", "/a/b", "/x"), ".");
        assert_eq!(relpath("?", "/x", "/x"), "?");
        assert_eq!(relpath("y/z", "/x", "/x"), "y/z");
    }

    #[test]
    fn shlex_and_repr_as_python() {
        let s = |x: &str| shlex_split(x).map(|v| v.join("|"));
        assert_eq!(s("npx quint").as_deref(), Some("npx|quint"));
        assert_eq!(
            s("sh '/a b/r.sh' quint").as_deref(),
            Some("sh|/a b/r.sh|quint")
        );
        assert_eq!(s("a\\ b \"c \\\" d\" ''").as_deref(), Some("a b|c \" d|"));
        assert_eq!(s("  ").as_deref(), Some(""));
        assert_eq!(s("'open"), None);
        assert_eq!(repr_str("x"), "'x'");
        assert_eq!(repr_str("it's"), "\"it's\"");
        assert_eq!(repr_str("a'\""), "'a\\'\"'");
    }

    #[test]
    fn ints_as_python_reads_them() {
        assert_eq!(int(" 3 "), Some(3));
        assert_eq!(int("+1_0"), Some(10));
        assert_eq!(int("-2"), Some(-2));
        assert_eq!(int("1__0"), None);
        assert_eq!(int("x"), None);
        assert_eq!(int(""), None);
    }

    #[test]
    fn bytes_as_python_prints_them() {
        assert_eq!(repr_bytes(b""), "b''");
        assert_eq!(repr_bytes(b"a\n\t\\"), "b'a\\n\\t\\\\'");
        assert_eq!(repr_bytes(b"it's"), "b\"it's\"");
        assert_eq!(repr_bytes(b"'\""), "b'\\'\"'");
        assert_eq!(repr_bytes("\u{e9}".as_bytes()), "b'\\xc3\\xa9'");
        assert_eq!(repr_bytes(&[0x7f, 0x1b]), "b'\\x7f\\x1b'");
    }
}
