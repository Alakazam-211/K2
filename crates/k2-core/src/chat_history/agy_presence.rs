//! Which agy conversation a running agy is in, from the lock it holds.
//!
//! agy mints its own conversation id and never prints it, but while it runs
//! it keeps `~/.gemini/antigravity-cli/presence/<conversation id>.lock` open
//! (checked on macOS; unchecked on Linux and Windows). Read from the process
//! itself, so two agy chats in one folder are never mixed up.

use std::path::{Path, PathBuf};

use super::looks_like_uuid;

/// agy may run under a wrapper or K2's sandbox supervisor: how far below
/// the tab's own process to look.
const LEVELS: usize = 4;

/// The conversations whose presence lock `pid` holds, or its nearest
/// descendants that hold one. `None` when no process could be read (it is
/// gone, or this OS has no way to ask): that says nothing about locks.
pub fn agy_conversations_held(pid: i32) -> Option<Vec<String>> {
    let mut level = vec![pid];
    let mut readable = false;
    for _ in 0..LEVELS {
        let mut held: Vec<String> = Vec::new();
        for files in level.iter().filter_map(|p| open_files(*p)) {
            readable = true;
            held.extend(files.iter().filter_map(|f| presence_conversation(f)));
        }
        if !held.is_empty() {
            held.sort();
            held.dedup();
            return Some(held);
        }
        level = level.iter().flat_map(|p| child_pids(*p)).collect();
    }
    readable.then(Vec::new)
}

/// Does this machine's agy keep presence locks at all (an older one didn't)?
pub fn agy_keeps_presence_locks() -> bool {
    super::agy::agy_cli_dir().is_some_and(|d| d.join("presence").is_dir())
}

/// `…/antigravity-cli/presence/<id>.lock` → `<id>`.
fn presence_conversation(file: &Path) -> Option<String> {
    let dir = file.parent()?;
    if dir.file_name()? != "presence" || dir.parent()?.file_name()? != "antigravity-cli" {
        return None;
    }
    let id = file.file_name()?.to_str()?.strip_suffix(".lock")?;
    looks_like_uuid(id).then(|| id.to_string())
}

#[cfg(target_os = "macos")]
fn open_files(pid: i32) -> Option<Vec<PathBuf>> {
    crate::mac_proc::open_files(pid)
}

#[cfg(target_os = "macos")]
fn child_pids(pid: i32) -> Vec<i32> {
    crate::mac_proc::child_pids(pid)
}

#[cfg(target_os = "linux")]
fn open_files(pid: i32) -> Option<Vec<PathBuf>> {
    let fds = std::fs::read_dir(format!("/proc/{pid}/fd")).ok()?;
    Some(fds.flatten().filter_map(|e| std::fs::read_link(e.path()).ok()).collect())
}

#[cfg(target_os = "linux")]
fn child_pids(pid: i32) -> Vec<i32> {
    let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else { return Vec::new() };
    let lists = tasks.flatten().filter_map(|t| std::fs::read_to_string(t.path().join("children")).ok());
    lists.flat_map(|s| s.split_whitespace().filter_map(|p| p.parse().ok()).collect::<Vec<i32>>()).collect()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn open_files(_pid: i32) -> Option<Vec<PathBuf>> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn child_pids(_pid: i32) -> Vec<i32> {
    Vec::new()
}

#[cfg(test)]
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    const ID: &str = "9dd75581-8ba0-4c12-a3e7-c3a323f18e7a";

    /// `sh -c script` with `$1` = `dir`, once it has made `dir/ready`.
    fn shell(dir: &Path, script: &str) -> std::process::Child {
        let child = std::process::Command::new("/bin/sh")
            .args(["-c", script, "sh"])
            .arg(dir)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .expect("spawn sh");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !dir.join("ready").exists() {
            assert!(Instant::now() < deadline, "the shell never got ready");
            std::thread::sleep(Duration::from_millis(20));
        }
        std::fs::remove_file(dir.join("ready")).expect("remove ready");
        child
    }

    /// What `pid` holds, then end the shell (its stdin closes) and reap it.
    fn held_then_end(mut child: std::process::Child) -> Option<Vec<String>> {
        let held = agy_conversations_held(child.id() as i32);
        drop(child.stdin.take());
        child.wait().expect("reap");
        held
    }

    #[test]
    fn the_lock_of_the_process_or_its_child_names_the_conversation() {
        let home = std::env::temp_dir().join(format!("k2-agy-presence-{}", uuid::Uuid::new_v4()));
        let presence = home.join("antigravity-cli").join("presence");
        std::fs::create_dir_all(&presence).expect("presence dir");
        let lock = format!("\"$1/antigravity-cli/presence/{ID}.lock\"");

        let own = shell(&home, &format!("exec 9>{lock}; : > \"$1/ready\"; read -r _"));
        assert_eq!(held_then_end(own), Some(vec![ID.to_string()]), "its own lock");

        // A wrapper: only the child holds it.
        let wrapped = shell(&home, &format!("(exec 9>{lock}; : > \"$1/ready\"; read -r _) <&0; exit 0"));
        assert_eq!(held_then_end(wrapped), Some(vec![ID.to_string()]), "its child's lock");

        // The file is there and nobody has it open; another file is open.
        let none = shell(&home, "exec 9>\"$1/other.lock\"; : > \"$1/ready\"; read -r _");
        let pid = none.id() as i32;
        assert_eq!(held_then_end(none), Some(Vec::new()), "a lock file left behind is not held");
        assert_eq!(agy_conversations_held(pid), None, "a process that is gone");
        std::fs::remove_dir_all(&home).expect("remove the temp dir");
    }
}
