//! A brand's name written into bash so bash reads it back as itself.
//!
//! The shell CLI's copy for a brand (`bridge::shell_for`) puts the brand's
//! sign-in name where `K2 Connect` stood: in single quotes, double quotes,
//! a heredoc, a comment, a Python string inside a single-quoted `-c`. A
//! name like `O'Brien Account` closes a single-quoted string there, and
//! the copy no longer parses. So the name goes in quoted for the place it
//! lands: [`places`] reads bash's quoting enough to say where each mark
//! is, and [`quote`] writes the name for that place.
//!
//! `scripts/brand/shell_words.py`'s `places`, `shell_quote` and
//! `fill_login` are the twins, rule for rule; the tests hold the copies the
//! two make to the same bytes.

/// Where in bash a name lands, by the quoting open there.
/// `shell_words.py`'s `CODE` ... `HEREDOC_RAW`, the same order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Code: the top level, `$(...)`, backticks, `${...}`.
    Code,
    /// `'...'`.
    Single,
    /// `$'...'`.
    Ansi,
    /// `"..."`.
    Double,
    /// After a `#` that starts a word, to the line's end.
    Comment,
    /// A heredoc whose delimiter is bare: `$`, backticks and `\` work.
    Heredoc,
    /// A heredoc whose delimiter is quoted: every byte as it is.
    HeredocRaw,
}

/// A character a name may hold and go in as it is, in any place: letters,
/// digits, space and `.,-_:/@+=%`, or any character past ASCII.
fn plain(c: char) -> bool {
    c.is_ascii_alphanumeric() || " .,-_:/@+=%".contains(c) || !c.is_ascii()
}

/// What ends a word in bash code.
fn separator(c: char) -> bool {
    " \t\n;&|()<>".contains(c)
}

/// `name` written so bash reads it back as itself at `place`: in single
/// quotes a `'` closes, adds `\'` and opens again; in `$'...'` and double
/// quotes, and in a heredoc that expands, a backslash before each
/// character that is special there; in code, a backslash before every
/// character but the plain ones; in a comment or a heredoc that doesn't
/// expand, as it is.
pub fn quote(name: &str, place: Place) -> String {
    let escape = |special: &str| name.chars().fold(String::new(), |mut s, c| {
        if special.contains(c) {
            s.push('\\');
        }
        s.push(c);
        s
    });
    match place {
        Place::Single => name.replace('\'', "'\\''"),
        Place::Ansi => escape("\\'"),
        Place::Double => escape("\\\"$`"),
        Place::Heredoc => escape("\\$`"),
        Place::Comment | Place::HeredocRaw => name.to_string(),
        Place::Code => name.chars().fold(String::new(), |mut s, c| {
            if !plain(c) {
                s.push('\\');
            }
            s.push(c);
            s
        }),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Code,
    /// `$(`.
    Sub,
    /// `$((`.
    Arith,
    /// A backtick.
    Bq,
    /// `${`.
    Brace,
    /// A `${` in double quotes: a `'` in it is a letter.
    DBrace,
    Single,
    Ansi,
    Double,
}

struct Frame {
    kind: Kind,
    /// Parens (`Sub`, `Arith`) or braces (`Brace`, `DBrace`) open.
    depth: u32,
    /// `case`s open (in a `Sub`, a pattern's `)` doesn't close it).
    cases: u32,
}

fn frame(kind: Kind) -> Frame {
    Frame { kind, depth: 0, cases: 0 }
}

fn starts(t: &[char], i: usize, s: &str) -> bool {
    let mut j = i;
    for c in s.chars() {
        if t.get(j) != Some(&c) {
            return false;
        }
        j += 1;
    }
    true
}

/// Where each `mark` in `text` (a bash script) lands, in order. A small
/// reader of bash's quoting, enough for `cli/k2`: quotes, `$'...'`,
/// `$(...)` (a case's patterns inside one too), `$((...))`, backticks,
/// `${...}`, comments and heredocs.
pub fn places(text: &str, mark: char) -> Vec<Place> {
    let t: Vec<char> = text.chars().collect();
    let n = t.len();
    let mut out = Vec::new();
    let mut stack = vec![frame(Kind::Code)];
    // Heredocs opened on this line: delimiter, `<<-`, quoted.
    let mut pending: Vec<(String, bool, bool)> = Vec::new();
    let mut word = String::new();
    let mut i = 0;
    let quoted = |k: Kind| match k {
        Kind::Single => Place::Single,
        Kind::Ansi => Place::Ansi,
        // A `${...}` in double quotes is read as the quotes are.
        Kind::Double | Kind::DBrace => Place::Double,
        _ => Place::Code,
    };
    while i < n {
        let c = t[i];
        let k = stack.last().expect("the top level stays").kind;
        if c == mark {
            out.push(quoted(k));
            word.push(c);
            i += 1;
            continue;
        }
        if k == Kind::Single {
            if c == '\'' {
                stack.pop();
            }
            i += 1;
            continue;
        }
        if k == Kind::Ansi || k == Kind::Double {
            if c == '\\' {
                if t.get(i + 1) == Some(&mark) {
                    out.push(quoted(k));
                }
                i += 2;
                continue;
            }
            if k == Kind::Ansi {
                if c == '\'' {
                    stack.pop();
                }
                i += 1;
                continue;
            }
            if c == '"' {
                stack.pop();
            } else if c == '`' {
                stack.push(frame(Kind::Bq));
            } else if starts(&t, i, "$((") {
                stack.push(frame(Kind::Arith));
                i += 3;
                continue;
            } else if starts(&t, i, "$(") {
                stack.push(frame(Kind::Sub));
                i += 2;
                continue;
            } else if starts(&t, i, "${") {
                stack.push(frame(Kind::DBrace));
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        // Code: the top level, `$(...)`, `$((...))`, backticks, `${...}`.
        let lines_code = matches!(k, Kind::Code | Kind::Sub | Kind::Bq);
        if separator(c) {
            let f = stack.last_mut().expect("a frame");
            if word == "case" {
                f.cases += 1;
            } else if word == "esac" && f.cases > 0 {
                f.cases -= 1;
            }
            word.clear();
        }
        if c == '\\' {
            if t.get(i + 1) == Some(&mark) {
                out.push(Place::Code);
            }
            word.push(c);
            i += 2;
            continue;
        }
        if c == '\n' && !pending.is_empty() && lines_code {
            i += 1;
            for (delim, strip, raw) in pending.drain(..) {
                while i < n {
                    let e = t[i..].iter().position(|&x| x == '\n').map_or(n, |p| i + p);
                    let line: String = t[i..e].iter().collect();
                    i = e + 1;
                    let check = if strip { line.trim_start_matches('\t') } else { line.as_str() };
                    if check == delim {
                        break;
                    }
                    let place = if raw { Place::HeredocRaw } else { Place::Heredoc };
                    out.extend(std::iter::repeat(place).take(line.matches(mark).count()));
                }
            }
            continue;
        }
        if c == '#' && lines_code && (i == 0 || separator(t[i - 1])) {
            let e = t[i..].iter().position(|&x| x == '\n').map_or(n, |p| i + p);
            out.extend(std::iter::repeat(Place::Comment).take(t[i..e].iter().filter(|&&x| x == mark).count()));
            i = e;
            continue;
        }
        let f = stack.last_mut().expect("a frame");
        if c == '\'' && k != Kind::DBrace {
            stack.push(frame(Kind::Single));
        } else if starts(&t, i, "$'") && k != Kind::DBrace {
            stack.push(frame(Kind::Ansi));
            i += 2;
            continue;
        } else if c == '"' {
            stack.push(frame(Kind::Double));
        } else if c == '`' {
            if k == Kind::Bq {
                stack.pop();
            } else {
                stack.push(frame(Kind::Bq));
            }
        } else if starts(&t, i, "$((") {
            stack.push(frame(Kind::Arith));
            i += 3;
            continue;
        } else if starts(&t, i, "$(") {
            stack.push(frame(Kind::Sub));
            i += 2;
            continue;
        } else if starts(&t, i, "${") {
            stack.push(frame(Kind::Brace));
            i += 2;
            continue;
        } else if c == '(' && matches!(k, Kind::Sub | Kind::Arith) {
            f.depth += 1;
        } else if c == ')' && matches!(k, Kind::Sub | Kind::Arith) {
            if f.depth > 0 {
                f.depth -= 1;
            } else if !(k == Kind::Sub && f.cases > 0) {
                stack.pop();
            }
        } else if c == '{' && matches!(k, Kind::Brace | Kind::DBrace) {
            f.depth += 1;
        } else if c == '}' && matches!(k, Kind::Brace | Kind::DBrace) {
            if f.depth > 0 {
                f.depth -= 1;
            } else {
                stack.pop();
            }
        } else if starts(&t, i, "<<") && !starts(&t, i, "<<<") && (i == 0 || t[i - 1] != '<') && lines_code {
            let mut j = i + 2;
            let strip = t.get(j) == Some(&'-');
            if strip {
                j += 1;
            }
            while j < n && (t[j] == ' ' || t[j] == '\t') {
                j += 1;
            }
            let s = j;
            while j < n && !separator(t[j]) {
                j += 1;
            }
            let w: String = t[s..j].iter().collect();
            let delim: String = w.chars().filter(|&x| x != '\'' && x != '"' && x != '\\').collect();
            if !delim.is_empty() {
                let raw = delim != w;
                pending.push((delim, strip, raw));
                word.clear();
                i = j;
                continue;
            }
        }
        if !separator(c) {
            word.push(c);
        }
        i += 1;
    }
    out
}

/// `text` with each `mark` the name, quoted for where it lands ([`places`],
/// [`quote`]). A name of plain characters goes in as it is everywhere.
pub fn fill(text: &str, mark: char, name: &str) -> String {
    if name.chars().all(plain) {
        return text.replace(mark, name);
    }
    let mut at = places(text, mark).into_iter();
    let mut parts = text.split(mark);
    let mut out = parts.next().unwrap_or("").to_string();
    for p in parts {
        out.push_str(&quote(name, at.next().unwrap_or(Place::Code)));
        out.push_str(p);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: char = '\u{E003}';

    #[test]
    fn guard_each_place_is_read() {
        let text = "echo 'a M' \"b M\" M $'M' # M\ncat <<EOF\nM\nEOF\ncat <<-'X'\n\tM\n\tX\nx=$(case a in a) echo \"M\";; esac; echo M)\ny=\"${z:-it's M}\"\n".replace('M', &M.to_string());
        assert_eq!(
            places(&text, M),
            [Place::Single, Place::Double, Place::Code, Place::Ansi, Place::Comment, Place::Heredoc, Place::HeredocRaw, Place::Double, Place::Code, Place::Double]
        );
    }

    #[test]
    fn guard_the_name_is_quoted_for_each_place() {
        let n = "O'Brien \"$x\" `y` \\z";
        assert_eq!(quote(n, Place::Single), "O'\\''Brien \"$x\" `y` \\z");
        assert_eq!(quote(n, Place::Double), "O'Brien \\\"\\$x\\\" \\`y\\` \\\\z");
        assert_eq!(quote(n, Place::Heredoc), "O'Brien \"\\$x\" \\`y\\` \\\\z");
        assert_eq!(quote(n, Place::Ansi), "O\\'Brien \"$x\" `y` \\\\z");
        assert_eq!(quote(n, Place::Code), "O\\'Brien \\\"\\$x\\\" \\`y\\` \\\\z");
        assert_eq!(quote(n, Place::Comment), n);
        assert_eq!(quote(n, Place::HeredocRaw), n);
        // A plain name goes in as it is, in every place.
        assert_eq!(fill(&format!("echo '{M}' \"{M}\""), M, "Acme Account"), "echo 'Acme Account' \"Acme Account\"");
    }
}
