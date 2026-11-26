//! Text and lists written as the sweep's lines have always shown them: a list of strings as
//! `['a', 'b']`, each string quoted and escaped the way Python's `repr` writes one.

/// One string, quoted: single quotes unless it holds one and no double quote.
pub fn text(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// A list of strings: `[]`, `['a']`, `['a', 'b']`.
pub fn list<S: AsRef<str>>(items: &[S]) -> String {
    let each: Vec<String> = items.iter().map(|s| text(s.as_ref())).collect();
    format!("[{}]", each.join(", "))
}
