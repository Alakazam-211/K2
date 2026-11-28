//! The anon key's role (`control.account_db_anon_key`): the key a brand
//! file names is compiled into every public build of that brand, so it must
//! be the account server's PUBLIC anon key, never its service_role key. A
//! JWT's payload (its second dot-separated part, base64url without padding,
//! a JSON object) names the role; only `"role": "anon"` is taken.
//! scripts/brand/lint.py checks the same, with the same words.
//!
//! No JSON crate: the build script has only toml, so a small strict reader
//! here reads the payload's top-level string fields. It refuses any key
//! named twice in one object (readers differ on which wins) and any `\u`
//! sequence, so what it reads is what every reader reads.

use super::super::base64_decode;

/// The refusal for a key whose payload does not carry the anon role.
pub const NOT_ANON: &str = "this is not an anon key; never put a service_role key in a brand file";

/// Whether the JWT `key`'s payload is a JSON object with exactly one `role`,
/// the string `anon`. A payload that does not decode, is not a JSON object,
/// has no such role, or names any key twice in one object (JSON readers
/// differ on which duplicate wins; many take the last): false.
pub fn has_anon_role(key: &str) -> bool {
    let Some(payload) = key.split('.').nth(1) else {
        return false;
    };
    if payload.is_empty() || payload.contains('=') {
        return false;
    }
    let mut padded: String = payload
        .chars()
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            c => c,
        })
        .collect();
    while !padded.len().is_multiple_of(4) {
        padded.push('=');
    }
    let Some(bytes) = base64_decode(&padded) else {
        return false;
    };
    let Some(fields) = top_level_strings(&bytes) else {
        return false;
    };
    let mut roles = fields.iter().filter(|(k, _)| k == "role");
    matches!((roles.next(), roles.next()), (Some((_, Some(v))), None) if v == "anon")
}

/// The top-level fields of a JSON object: each name, and its value when
/// that is a string. `None` when `json` is not exactly one JSON object, or
/// an object in it names a key twice.
fn top_level_strings(json: &[u8]) -> Option<Vec<(String, Option<String>)>> {
    let mut p = Reader { b: json, i: 0 };
    p.ws();
    let fields = p.object(true)?;
    p.ws();
    (p.i == p.b.len()).then_some(fields)
}

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn eat(&mut self, c: u8) -> Option<()> {
        (self.peek() == Some(c)).then(|| self.i += 1)
    }

    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }

    /// One value; `Some(Some(text))` for a string.
    fn value(&mut self) -> Option<Option<String>> {
        self.ws();
        match self.peek()? {
            b'"' => self.string().map(Some),
            b'{' => self.object(false).map(|_| None),
            b'[' => {
                self.i += 1;
                self.ws();
                if self.eat(b']').is_none() {
                    loop {
                        self.value()?;
                        self.ws();
                        if self.eat(b',').is_none() {
                            self.eat(b']')?;
                            break;
                        }
                    }
                }
                Some(None)
            }
            b't' => self.word(b"true"),
            b'f' => self.word(b"false"),
            b'n' => self.word(b"null"),
            _ => self.number(),
        }
    }

    fn word(&mut self, w: &[u8]) -> Option<Option<String>> {
        self.b[self.i..].starts_with(w).then(|| {
            self.i += w.len();
            None
        })
    }

    fn number(&mut self) -> Option<Option<String>> {
        let start = self.i;
        self.eat(b'-');
        let digits = |r: &mut Self| {
            let s = r.i;
            while matches!(r.peek(), Some(b'0'..=b'9')) {
                r.i += 1;
            }
            (r.i > s).then_some(())
        };
        digits(self)?;
        if self.eat(b'.').is_some() {
            digits(self)?;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.i += 1;
            }
            digits(self)?;
        }
        (self.i > start).then_some(None)
    }

    /// A string, its backslash sequences read as JSON reads them. A `\u` sequence is
    /// refused: a key's payload has no need of one, and refusing it means a
    /// name compares here exactly as any other reader decodes it.
    fn string(&mut self) -> Option<String> {
        self.eat(b'"')?;
        let mut out = Vec::new();
        loop {
            let c = self.peek()?;
            self.i += 1;
            match c {
                b'"' => return String::from_utf8(out).ok(),
                b'\\' => {
                    let e = self.peek()?;
                    self.i += 1;
                    out.push(match e {
                        b'"' | b'\\' | b'/' => e,
                        b'b' => 0x08,
                        b'f' => 0x0c,
                        b'n' => b'\n',
                        b'r' => b'\r',
                        b't' => b'\t',
                        _ => return None,
                    });
                }
                0..=0x1f => return None,
                _ => out.push(c),
            }
        }
    }

    /// An object; with `keep`, its fields (name, string value). `None` when
    /// it names a key twice.
    fn object(&mut self, keep: bool) -> Option<Vec<(String, Option<String>)>> {
        self.eat(b'{')?;
        let mut fields = Vec::new();
        let mut names: Vec<String> = Vec::new();
        self.ws();
        if self.eat(b'}').is_some() {
            return Some(fields);
        }
        loop {
            self.ws();
            let name = self.string()?;
            if names.contains(&name) {
                return None;
            }
            names.push(name.clone());
            self.ws();
            self.eat(b':')?;
            let v = self.value()?;
            if keep {
                fields.push((name, v));
            }
            self.ws();
            if self.eat(b',').is_none() {
                self.eat(b'}')?;
                return Some(fields);
            }
        }
    }
}
