//! A node name from a machine's hostname (0.47.1, compute join links).
//!
//! Real machines are called `Alexs-MacBook_Pro.local` or
//! `DESKTOP-AB12CD`; a node name is 1–32 of `a-z 0-9 -`. One rule, used
//! by the server (which also adds a suffix when the name is taken), by
//! k2-node before it asks to join, and mirrored by `join.sh`:
//!
//! - the domain part dropped, as `hostname -s` does: everything from the
//!   first `.` (`Box_A.local` and `Box_A` are the same machine name);
//! - ASCII letters lowercased;
//! - `_` and whitespace become `-`;
//! - anything else that isn't `a-z 0-9 -` is dropped;
//! - runs of `-` become one, none at either end;
//! - at most [`NAME_MAX`] characters.
//!
//! The result may be empty (`"!!!"`, `"日本"`); the caller picks a
//! fallback.

/// The longest node name.
pub const NAME_MAX: usize = 32;

/// `hostname` as a node name (may be empty). See the module docs.
pub fn from_hostname(hostname: &str) -> String {
    let short = hostname.split('.').next().unwrap_or("");
    let mut out = String::with_capacity(short.len().min(64));
    for c in short.chars() {
        let c = c.to_ascii_lowercase();
        let keep = if c.is_ascii_lowercase() || c.is_ascii_digit() {
            Some(c)
        } else if c == '-' || c == '_' || c.is_whitespace() {
            Some('-')
        } else {
            None
        };
        match keep {
            Some('-') if out.is_empty() || out.ends_with('-') => {}
            Some(k) => out.push(k),
            None => {}
        }
    }
    fit(&out, NAME_MAX)
}

/// `name` cut to `max` characters with no `-` at the end (ASCII in, so
/// bytes are characters).
pub fn fit(name: &str, max: usize) -> String {
    let cut: String = name.chars().take(max).collect();
    cut.trim_matches('-').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_hostnames_become_node_names() {
        assert_eq!(from_hostname("Box_A"), "box-a");
        assert_eq!(from_hostname("Alexs-MacBook_Pro.local"), "alexs-macbook-pro");
        assert_eq!(from_hostname("DESKTOP-AB12CD"), "desktop-ab12cd");
        assert_eq!(from_hostname("Alex's MacBook Pro"), "alexs-macbook-pro");
        assert_eq!(from_hostname("  build07--vin.  "), "build07-vin");
        assert_eq!(from_hostname("_.-"), "");
        assert_eq!(from_hostname(".local"), "");
        assert_eq!(from_hostname("!!!"), "");
        assert_eq!(from_hostname("日本"), "");
        assert_eq!(from_hostname("café-01"), "caf-01");
        assert_eq!(from_hostname(&"a".repeat(40)), "a".repeat(32));
        // Cut at 32 never leaves a trailing '-'.
        let s = format!("{}_b", "a".repeat(31));
        assert_eq!(from_hostname(&s), "a".repeat(31));
    }

    /// One rule everywhere: the domain part goes first, as `hostname -s`
    /// does, so a Mac's `Box_A.local` and the script's `Box_A` agree.
    #[test]
    fn the_domain_part_is_dropped_like_hostname_s() {
        assert_eq!(from_hostname("Box_A.local"), from_hostname("Box_A"));
        assert_eq!(from_hostname("Box_A.local"), "box-a");
        assert_eq!(from_hostname("build-01.corp.example.com"), "build-01");
        assert_eq!(from_hostname("DESKTOP-AB12CD.lan"), "desktop-ab12cd");
    }
}
