//! Rewrite chosen string values inside a JSON text and keep every other
//! byte as it was: key order, spacing, numbers' spelling and the strings
//! not rewritten. (`serde_json::Value` would sort the keys, so a blind
//! parse and re-serialise would change unrelated keys.)

/// One step of a value's place in the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seg {
    Key(String),
    Index(usize),
}

/// Call `f` with every string VALUE (not keys) and its place; where it
/// answers a different string, that value is replaced. `Ok(None)` when
/// nothing changed; `Err` when `raw` is not one JSON value.
pub fn rewrite_strings(raw: &str, f: &mut dyn FnMut(&[Seg], &str) -> Option<String>) -> Result<Option<String>, String> {
    let mut s = Scan { raw, b: raw.as_bytes(), i: 0, out: String::new(), last: 0, changed: false, path: Vec::new() };
    s.ws();
    s.value(f)?;
    s.ws();
    if s.i != s.b.len() {
        return Err(format!("json: trailing bytes at {}", s.i));
    }
    if !s.changed {
        return Ok(None);
    }
    s.out.push_str(&raw[s.last..]);
    Ok(Some(s.out))
}

struct Scan<'a> {
    raw: &'a str,
    b: &'a [u8],
    i: usize,
    out: String,
    last: usize,
    changed: bool,
    path: Vec<Seg>,
}

impl Scan<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn bad(&self, what: &str) -> String {
        format!("json: {what} at {}", self.i)
    }

    /// One string token; returns its decoded text. `i` ends after it.
    fn string(&mut self) -> Result<String, String> {
        let start = self.i;
        if self.peek() != Some(b'"') {
            return Err(self.bad("a string expected"));
        }
        self.i += 1;
        loop {
            match self.peek() {
                None => return Err(self.bad("an unterminated string")),
                Some(b'\\') => self.i += 2,
                Some(b'"') => {
                    self.i += 1;
                    break;
                }
                Some(_) => self.i += 1,
            }
        }
        if self.i > self.b.len() {
            return Err(self.bad("an unterminated string"));
        }
        serde_json::from_str::<String>(&self.raw[start..self.i]).map_err(|e| format!("json string at {start}: {e}"))
    }

    fn value(&mut self, f: &mut dyn FnMut(&[Seg], &str) -> Option<String>) -> Result<(), String> {
        self.ws();
        match self.peek() {
            Some(b'{') => {
                self.i += 1;
                self.ws();
                if self.peek() == Some(b'}') {
                    self.i += 1;
                    return Ok(());
                }
                loop {
                    self.ws();
                    let k = self.string()?;
                    self.ws();
                    if self.peek() != Some(b':') {
                        return Err(self.bad("':' expected"));
                    }
                    self.i += 1;
                    self.path.push(Seg::Key(k));
                    self.value(f)?;
                    self.path.pop();
                    self.ws();
                    match self.peek() {
                        Some(b',') => self.i += 1,
                        Some(b'}') => {
                            self.i += 1;
                            return Ok(());
                        }
                        _ => return Err(self.bad("',' or '}' expected")),
                    }
                }
            }
            Some(b'[') => {
                self.i += 1;
                self.ws();
                if self.peek() == Some(b']') {
                    self.i += 1;
                    return Ok(());
                }
                let mut n = 0usize;
                loop {
                    self.path.push(Seg::Index(n));
                    self.value(f)?;
                    self.path.pop();
                    n += 1;
                    self.ws();
                    match self.peek() {
                        Some(b',') => self.i += 1,
                        Some(b']') => {
                            self.i += 1;
                            return Ok(());
                        }
                        _ => return Err(self.bad("',' or ']' expected")),
                    }
                }
            }
            Some(b'"') => {
                let start = self.i;
                let v = self.string()?;
                if let Some(n) = f(&self.path, &v) {
                    if n != v {
                        self.out.push_str(&self.raw[self.last..start]);
                        self.out.push_str(&serde_json::to_string(&n).map_err(|e| format!("json: {e}"))?);
                        self.last = self.i;
                        self.changed = true;
                    }
                }
                Ok(())
            }
            Some(_) => {
                let s = self.i;
                while let Some(c) = self.peek() {
                    if matches!(c, b',' | b']' | b'}' | b' ' | b'\t' | b'\n' | b'\r') {
                        break;
                    }
                    self.i += 1;
                }
                if self.i == s {
                    return Err(self.bad("a value expected"));
                }
                Ok(())
            }
            None => Err(self.bad("a value expected")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn up(raw: &str) -> Option<String> {
        rewrite_strings(raw, &mut |path, v| {
            matches!(path.last(), Some(Seg::Key(k)) if k == "filePath").then(|| v.replace("/.k2/", "/.k5/"))
        })
        .expect("valid json")
    }

    #[test]
    fn only_the_named_values_change_and_every_other_byte_stays() {
        let raw = r#"{ "z": 1.50e3, "panes":[{"filePath":"/w/.k2/a.md","cwd":"/w/.k2/x"} ,{"kind":"term"}], "a":"/w/.k2/b", "u":"é" }"#;
        let got = up(raw).expect("changed");
        assert_eq!(got, raw.replacen(r#""/w/.k2/a.md""#, r#""/w/.k5/a.md""#, 1));
        assert_eq!(up(&got), None, "a second pass changes nothing");
        assert_eq!(up(r#"{"filePath":"/w/.k5/a"}"#), None);
        assert_eq!(up("[]"), None);
        assert_eq!(up("null"), None);
    }

    #[test]
    fn places_are_keys_and_indexes() {
        let mut seen = Vec::new();
        rewrite_strings(r#"{"a":[{"b":"x"}, "y"], "k":"v"}"#, &mut |p, v| {
            seen.push((p.to_vec(), v.to_string()));
            None
        })
        .unwrap();
        assert_eq!(
            seen,
            vec![
                (vec![Seg::Key("a".into()), Seg::Index(0), Seg::Key("b".into())], "x".to_string()),
                (vec![Seg::Key("a".into()), Seg::Index(1)], "y".to_string()),
                (vec![Seg::Key("k".into())], "v".to_string()),
            ]
        );
    }

    #[test]
    fn escapes_decode_and_encode() {
        let raw = r#"{"filePath":"/w/.k2/a \"q\" \\ b"}"#;
        let got = up(raw).unwrap();
        let v: serde_json::Value = serde_json::from_str(&got).unwrap();
        assert_eq!(v["filePath"], "/w/.k5/a \"q\" \\ b");
    }

    #[test]
    fn broken_json_is_an_error() {
        for bad in [r#"{"a":"#, r#"{"a" 1}"#, r#"["x""#, r#"{"a":1} x"#, ""] {
            assert!(rewrite_strings(bad, &mut |_, _| None).is_err(), "{bad:?}");
        }
    }
}
