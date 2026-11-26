//! A patch of the work tree against HEAD on gix: what `git diff
//! --binary HEAD` gave `k2 compute run --dirty`, without running git.
//!
//! git's own diff of the work tree cleans every changed file through the
//! repository's filters, and a repository's config can name the filter
//! program. This one reads the work tree through [`crate::gitx`] (filter
//! and diff drivers removed; the built-in eol/ident conversion still
//! applies), so no program runs. The output is a patch `git apply
//! --binary` takes, as the node applies it: full object ids on every
//! `index` line, unified hunks for text, a `GIT binary patch` literal
//! (zlib + git's base85) for binary files, mode changes, new and deleted
//! files, and a file that changed type as a deletion then an addition.
//! Submodules are left out (the node's `git apply` skips them without an
//! index anyway).

use std::io::Write;

use super::diff::{self, ChangeKind, FileChange, LineKind, Side, WorktreeReader};
use super::EntryKind;

/// git's base85 alphabet (`base85.c`).
const EN85: &[u8; 85] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz!#$%&()*+-;<=>?@^_`{|}~";

/// git's base85 of `data` (a partial last group padded with zeros, as
/// `encode_85` does).
pub fn encode_85(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len().div_ceil(4) * 5);
    for chunk in data.chunks(4) {
        let mut acc: u32 = 0;
        for (i, b) in chunk.iter().enumerate() {
            acc |= (*b as u32) << (24 - 8 * i);
        }
        let mut group = [0u8; 5];
        for g in group.iter_mut().rev() {
            *g = EN85[(acc % 85) as usize];
            acc /= 85;
        }
        out.extend_from_slice(&group);
    }
    out
}

/// One `literal <size>` hunk of a git binary patch, as `diff.c` writes it.
fn binary_literal(out: &mut Vec<u8>, data: &[u8]) -> Result<(), String> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(data).map_err(|e| format!("compress: {e}"))?;
    let packed = z.finish().map_err(|e| format!("compress: {e}"))?;
    out.extend_from_slice(format!("literal {}\n", data.len()).as_bytes());
    for chunk in packed.chunks(52) {
        let n = chunk.len() as u8;
        out.push(if n <= 26 { b'A' + n - 1 } else { b'a' + n - 27 });
        out.extend_from_slice(&encode_85(chunk));
        out.push(b'\n');
    }
    out.push(b'\n');
    Ok(())
}

/// A path as git writes it after `a/` or `b/`: C-quoted when it holds a
/// quote, a backslash or a control character (other characters stay as
/// they are).
fn quoted(prefix: &str, path: &str) -> String {
    let needs = path.chars().any(|c| c == '"' || c == '\\' || (c as u32) < 0x20 || c as u32 == 0x7f);
    if !needs {
        return format!("{prefix}{path}");
    }
    let mut s = String::from("\"");
    s.push_str(prefix);
    for c in path.chars() {
        match c {
            '"' => s.push_str("\\\""),
            '\\' => s.push_str("\\\\"),
            '\n' => s.push_str("\\n"),
            '\t' => s.push_str("\\t"),
            '\r' => s.push_str("\\r"),
            '\u{7}' => s.push_str("\\a"),
            '\u{8}' => s.push_str("\\b"),
            '\u{b}' => s.push_str("\\v"),
            '\u{c}' => s.push_str("\\f"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => s.push_str(&format!("\\{:03o}", c as u32)),
            c => s.push(c),
        }
    }
    s.push('"');
    s
}

fn mode_of(k: EntryKind) -> &'static str {
    match k {
        EntryKind::Executable => "100755",
        EntryKind::Link => "120000",
        EntryKind::Commit => "160000",
        EntryKind::Tree => "040000",
        EntryKind::Blob => "100644",
    }
}

const ZERO_ID: &str = "0000000000000000000000000000000000000000";

/// One side as git would store it.
struct Got {
    kind: EntryKind,
    id: gix::ObjectId,
    bytes: Vec<u8>,
}

fn side(repo: &gix::Repository, reader: &mut WorktreeReader<'_>, path: &str, s: &Side) -> Result<Option<Got>, String> {
    let kind = match s {
        Side::Absent => return Ok(None),
        Side::Object { kind, .. } | Side::Worktree { kind } => *kind,
    };
    let (id, bytes) = match s {
        Side::Object { id, .. } => (*id, super::blob_bytes(repo, *id).ok_or_else(|| format!("read {path} from the repository"))?),
        _ => {
            let bytes = reader.bytes(path, None).ok_or_else(|| format!("read {path}"))?;
            (super::hash_blob(&bytes).ok_or_else(|| format!("hash {path}"))?, bytes)
        }
    };
    Ok(Some(Got { kind, id, bytes }))
}

fn text_body(out: &mut Vec<u8>, path: &str, old: Option<&Got>, new: Option<&Got>) {
    let a = old.map(|g| g.bytes.as_slice()).unwrap_or_default();
    let b = new.map(|g| g.bytes.as_slice()).unwrap_or_default();
    let hunks = diff::hunks(a, b, 3);
    if hunks.is_empty() {
        return;
    }
    // git ends a name with a space in it with a tab here (for GNU patch).
    let tab = if path.contains(' ') { "\t" } else { "" };
    let from = if old.is_some() { format!("{}{tab}", quoted("a/", path)) } else { "/dev/null".to_string() };
    let to = if new.is_some() { format!("{}{tab}", quoted("b/", path)) } else { "/dev/null".to_string() };
    out.extend_from_slice(format!("--- {from}\n+++ {to}\n").as_bytes());
    let range = |start: u32, count: u32| if count == 1 { format!("{start}") } else { format!("{start},{count}") };
    for h in hunks {
        out.extend_from_slice(format!("@@ -{} +{} @@\n", range(h.old_start, h.old_count), range(h.new_start, h.new_count)).as_bytes());
        for l in h.lines {
            out.push(match l.kind {
                LineKind::Context => b' ',
                LineKind::Add => b'+',
                LineKind::Remove => b'-',
            });
            out.extend_from_slice(&l.content);
            if !l.content.ends_with(b"\n") {
                out.extend_from_slice(b"\n\\ No newline at end of file\n");
            }
        }
    }
}

/// One `diff --git` block for `path` from `old` to `new` (nothing when
/// both are absent; the same kind family when both are present).
fn file_block(out: &mut Vec<u8>, path: &str, old: Option<&Got>, new: Option<&Got>) -> Result<(), String> {
    let (old_id, new_id) = match (old, new) {
        (None, None) => return Ok(()),
        (Some(o), Some(n)) if o.kind == n.kind && o.id == n.id => return Ok(()),
        _ => (
            old.map(|g| g.id.to_string()).unwrap_or_else(|| ZERO_ID.to_string()),
            new.map(|g| g.id.to_string()).unwrap_or_else(|| ZERO_ID.to_string()),
        ),
    };
    out.extend_from_slice(format!("diff --git {} {}\n", quoted("a/", path), quoted("b/", path)).as_bytes());
    match (old, new) {
        (None, Some(n)) => out.extend_from_slice(format!("new file mode {}\nindex {old_id}..{new_id}\n", mode_of(n.kind)).as_bytes()),
        (Some(o), None) => out.extend_from_slice(format!("deleted file mode {}\nindex {old_id}..{new_id}\n", mode_of(o.kind)).as_bytes()),
        (Some(o), Some(n)) if o.kind != n.kind => {
            out.extend_from_slice(format!("old mode {}\nnew mode {}\n", mode_of(o.kind), mode_of(n.kind)).as_bytes());
            if o.id == n.id {
                return Ok(());
            }
            out.extend_from_slice(format!("index {old_id}..{new_id}\n").as_bytes());
        }
        (Some(_), Some(n)) => out.extend_from_slice(format!("index {old_id}..{new_id} {}\n", mode_of(n.kind)).as_bytes()),
        (None, None) => unreachable!("returned above"),
    }
    let binary = old.is_some_and(|g| diff::is_binary(&g.bytes)) || new.is_some_and(|g| diff::is_binary(&g.bytes));
    if binary {
        out.extend_from_slice(b"GIT binary patch\n");
        binary_literal(out, new.map(|g| g.bytes.as_slice()).unwrap_or_default())?;
        binary_literal(out, old.map(|g| g.bytes.as_slice()).unwrap_or_default())?;
    } else {
        text_body(out, path, old, new);
    }
    Ok(())
}

/// The changes [`worktree_patch`] carries: tracked files that differ from
/// HEAD in the work tree (staged or not), submodules left out. Sorted by
/// path.
pub fn worktree_changes(repo: &gix::Repository) -> Result<Vec<FileChange>, String> {
    let head = super::head_tree_id(repo);
    let changes = diff::tree_to_worktree(repo, head, false)?;
    let sub = |s: &Side| matches!(s, Side::Object { kind: EntryKind::Commit, .. } | Side::Worktree { kind: EntryKind::Commit });
    Ok(changes.into_iter().filter(|c| !sub(&c.old) && !sub(&c.new)).collect())
}

/// `git diff --binary HEAD` of `repo`'s work tree (see the module docs).
/// Refuses once the patch is over `cap` bytes.
pub fn worktree_patch(repo: &gix::Repository, cap: u64) -> Result<Vec<u8>, String> {
    let mut reader = WorktreeReader::new(repo).ok_or("bare repository")?;
    let mut out = Vec::new();
    for c in worktree_changes(repo)? {
        let old_path = c.old_path.clone().unwrap_or_else(|| c.path.clone());
        let old = side(repo, &mut reader, &old_path, &c.old)?;
        // A folder where the file was: the file is deleted (what is in the
        // folder rides as untracked files).
        let new = match c.new {
            Side::Worktree { kind: EntryKind::Tree } => None,
            ref s => side(repo, &mut reader, &c.path, s)?,
        };
        let typechange =
            c.kind == ChangeKind::Typechange || matches!((&old, &new), (Some(o), Some(n)) if o.kind.is_typechange(n.kind));
        if typechange {
            file_block(&mut out, &c.path, old.as_ref(), None)?;
            file_block(&mut out, &c.path, None, new.as_ref())?;
        } else {
            file_block(&mut out, &c.path, old.as_ref(), new.as_ref())?;
        }
        if out.len() as u64 > cap {
            return Err(format!("the working-tree changes are over {} MB", cap >> 20));
        }
    }
    Ok(out)
}

#[cfg(test)]
#[path = "patch_tests.rs"]
mod tests;
