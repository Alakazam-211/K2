use super::fixtures::{spawned_by, thread_id, write_rollout};
use super::*;

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// A temp HOME (under the crate's one env lock) with a Codex sessions
/// folder and a workspace folder.
struct Bed {
    home: crate::test_env::TempHome,
    sessions: PathBuf,
    cwd: String,
}

impl Bed {
    fn new() -> Self {
        let home = crate::test_env::TempHome::new();
        let sessions = home.path().join(".codex").join("sessions");
        std::fs::create_dir_all(&sessions).expect("sessions dir");
        let ws = home.path().join("ws");
        std::fs::create_dir_all(&ws).expect("ws dir");
        let cwd = dunce::canonicalize(&ws).expect("canonical ws").to_string_lossy().into_owned();
        Self { home, sessions, cwd }
    }
}

#[test]
fn thread_ids_are_uuidv7_only() {
    let id = thread_id(1_765_000_000_123, 7);
    assert_eq!(thread_id_ms(&id), Some(1_765_000_000_123));
    assert_eq!(thread_id_ms(&id.to_uppercase()), Some(1_765_000_000_123));
    for bad in [
        "",
        "conv-codex-parent",
        "019a-codex",
        "11111111-2222-4333-8444-555555555555", // a UUIDv4
        "0192000-aaaa-7000-8000-0000000000001",
        "01920000-aaaa-7000-8000-00000000000g",
        "01920000aaaa-7000-8000-0000000000001-",
        "../../../etc/passwd-aaaa-7000-8000-0",
    ] {
        assert_eq!(thread_id_ms(bad), None, "{bad}");
    }
}

#[test]
fn a_rollout_is_found_by_the_name_codex_gives_it() {
    let id = thread_id(1_765_000_000_123, 1);
    assert!(names_thread(&format!("rollout-2025-12-06T05-46-40-{id}.jsonl"), &id));
    assert!(names_thread(&format!("rollout-2025-12-06T05-46-40-{id}_{}.jsonl", thread_id(1, 2)), &id), "a reverted thread");
    assert!(!names_thread(&format!("rollout-2025-12-06T05-46-40-{id}.jsonl.zst"), &id));
    assert!(!names_thread(&format!("rollout-2025-12-06T05-46-40-{id}x.jsonl"), &id));
    assert!(!names_thread(&format!("rollout-{id}.jsonl"), &id));
    assert!(!names_thread(&format!("rollout-synthetic-{id}.jsonl"), &id));
}

/// P0-1: going from a tab's saved id to the conversation that started it
/// lists only the id's day folders and reads only the files named for the
/// ids it follows, never every rollout. A second launch of the same tab
/// does no disk work at all, and an id that isn't a Codex thread id none
/// ever.
#[test]
fn the_lookup_reads_only_the_ids_own_files() {
    let bed = Bed::new();
    let t = now_ms();
    let parent = thread_id(t, 1);
    let child = thread_id(t + 1, 2);
    let p_path = write_rollout(&bed.sessions, &parent, &bed.cwd, serde_json::json!("cli"));
    write_rollout(&bed.sessions, &child, &bed.cwd, spawned_by(&parent));
    // Many other rollouts, in other day folders and in the same one.
    for n in 0..40u64 {
        let other = thread_id(t - 86_400_000 * (2 + n as i64 % 20), 100 + n);
        write_rollout(&bed.sessions, &other, &bed.cwd, serde_json::json!("cli"));
    }
    for n in 0..5u64 {
        write_rollout(&bed.sessions, &thread_id(t + 10 + n as i64, 200 + n), &bed.cwd, serde_json::json!("cli"));
    }
    // A copy of the child's header in another day folder, under another
    // name and newer, naming another parent: a walk of every rollout
    // that keeps the newest header for the id lands on it.
    let stray = thread_id(t - 86_400_000 * 30, 300);
    let decoy = write_rollout(&bed.sessions, &stray, &bed.cwd, spawned_by(&thread_id(t, 999)));
    let text = std::fs::read_to_string(&decoy).expect("read decoy");
    std::fs::write(&decoy, text.replace(&stray, &child)).expect("rewrite decoy");
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
    std::fs::OpenOptions::new().write(true).open(&decoy).expect("open decoy").set_modified(later).expect("mtime");

    let (dirs, heads) = (dir_reads(), header_reads());
    let root = root_of_id(&child, &bed.cwd).expect("the child leads back to its parent");
    assert_eq!(root, Root { id: parent.clone(), path: p_path });
    assert!(dir_reads() - dirs <= 4, "listed {} day folders", dir_reads() - dirs);
    assert_eq!(header_reads() - heads, 2, "read the child's and the parent's headers only");

    let (dirs, heads) = (dir_reads(), header_reads());
    assert_eq!(root_of_id(&child, &bed.cwd).map(|r| r.id), Some(parent.clone()));
    assert_eq!((dir_reads() - dirs, header_reads() - heads), (0, 0), "the second launch reads nothing");

    // A healthy tab: its own header once, then nothing.
    let (dirs, heads) = (dir_reads(), header_reads());
    assert_eq!(root_of_id(&parent, &bed.cwd), None);
    assert_eq!(header_reads() - heads, 1);
    assert!(dir_reads() - dirs <= 4);
    let (dirs, heads) = (dir_reads(), header_reads());
    assert_eq!(root_of_id(&parent, &bed.cwd), None);
    assert_eq!((dir_reads() - dirs, header_reads() - heads), (0, 0));

    // Not a Codex thread id: never looked up.
    let (dirs, heads) = (dir_reads(), header_reads());
    assert_eq!(root_of_id("conv-codex-parent", &bed.cwd), None);
    assert_eq!((dir_reads() - dirs, header_reads() - heads), (0, 0));
    drop(bed.home);
}

/// P0-1: a first line longer than the cap is not read as a header.
#[test]
fn an_oversized_header_is_not_read() {
    let bed = Bed::new();
    let t = now_ms();
    let parent = thread_id(t, 11);
    let child = thread_id(t + 1, 12);
    write_rollout(&bed.sessions, &parent, &bed.cwd, serde_json::json!("cli"));
    let path = write_rollout(&bed.sessions, &child, &bed.cwd, spawned_by(&parent));
    let text = std::fs::read_to_string(&path).expect("read");
    let big = "x".repeat(MAX_HEADER_BYTES as usize);
    std::fs::write(&path, text.replacen("\"originator\"", &format!("\"pad\":\"{big}\",\"originator\""), 1)).expect("pad");
    assert_eq!(header_payload(&path), None);
    assert_eq!(root_of_rollout(&path, &bed.cwd), None);
    drop(bed.home);
}

/// P1-2: the conversation a subagent leads back to is in the tab's own
/// folder: not any folder when the tab has none, not another folder of the
/// same project.
#[test]
fn the_parent_must_be_in_the_tabs_own_folder() {
    let bed = Bed::new();
    let t = now_ms();
    let parent = thread_id(t, 81);
    let child = thread_id(t + 1, 82);
    write_rollout(&bed.sessions, &parent, &bed.cwd, serde_json::json!("cli"));
    write_rollout(&bed.sessions, &child, &bed.cwd, spawned_by(&parent));
    assert_eq!(root_of_id(&child, "").map(|r| r.id), None, "no folder");
    assert_eq!(root_of_id(&child, &bed.cwd).map(|r| r.id), Some(parent.clone()));
    assert_eq!(root_of_id(&child, &format!("{}/", bed.cwd)).map(|r| r.id), Some(parent), "a trailing slash is the same folder");

    let worktree = format!("{}/.worktrees/wt-1", bed.cwd);
    let parent = thread_id(t + 2, 83);
    let child = thread_id(t + 3, 84);
    write_rollout(&bed.sessions, &parent, &worktree, serde_json::json!("cli"));
    write_rollout(&bed.sessions, &child, &bed.cwd, spawned_by(&parent));
    assert_eq!(root_of_id(&child, &bed.cwd), None, "another folder of the project");
    drop(bed.home);
}

/// P1-1: a subagent a subagent spawned names its own parent. The lookup
/// follows the chain to the conversation at the top, and never lands on a
/// subagent: a chain that breaks (a missing, malformed or other-folder
/// parent), loops, or runs deeper than MAX_DEPTH leads nowhere.
#[test]
fn a_chain_of_subagents_leads_to_the_conversation_at_the_top() {
    let bed = Bed::new();
    let t = now_ms();
    let root = thread_id(t, 91);
    let sub1 = thread_id(t + 1, 92);
    let sub2 = thread_id(t + 2, 93);
    let root_path = write_rollout(&bed.sessions, &root, &bed.cwd, serde_json::json!("cli"));
    write_rollout(&bed.sessions, &sub1, &bed.cwd, spawned_by(&root));
    let sub2_path = write_rollout(&bed.sessions, &sub2, &bed.cwd, spawned_by(&sub1));
    assert_eq!(root_of_id(&sub2, &bed.cwd), Some(Root { id: root.clone(), path: root_path.clone() }));
    assert_eq!(root_of_rollout(&sub2_path, &bed.cwd), Some(Root { id: root, path: root_path }));

    // The parent is a subagent whose own parent isn't there.
    let orphan = thread_id(t + 3, 94);
    let lost = thread_id(t + 4, 95);
    write_rollout(&bed.sessions, &orphan, &bed.cwd, spawned_by(&thread_id(t + 5, 96)));
    write_rollout(&bed.sessions, &lost, &bed.cwd, spawned_by(&orphan));
    assert_eq!(root_of_id(&lost, &bed.cwd), None, "landed on a subagent");

    // A parent id that is not a Codex thread id.
    let bad = thread_id(t + 6, 97);
    write_rollout(&bed.sessions, &bad, &bed.cwd, spawned_by("../../sessions/2026/12/01/x"));
    assert_eq!(root_of_id(&bad, &bed.cwd), None);

    // A loop.
    let (a, b) = (thread_id(t + 7, 98), thread_id(t + 8, 99));
    write_rollout(&bed.sessions, &a, &bed.cwd, spawned_by(&b));
    write_rollout(&bed.sessions, &b, &bed.cwd, spawned_by(&a));
    assert_eq!(root_of_id(&a, &bed.cwd), None);

    // Deeper than MAX_DEPTH: nowhere. At MAX_DEPTH levels: the top.
    let top = thread_id(t + 9, 100);
    write_rollout(&bed.sessions, &top, &bed.cwd, serde_json::json!("cli"));
    let mut chain = vec![top.clone()];
    for n in 0..=MAX_DEPTH as u64 {
        let id = thread_id(t + 10 + n as i64, 101 + n);
        write_rollout(&bed.sessions, &id, &bed.cwd, spawned_by(chain.last().expect("chain")));
        chain.push(id);
    }
    assert_eq!(root_of_id(&chain[MAX_DEPTH], &bed.cwd).map(|r| r.id), Some(top), "MAX_DEPTH levels");
    assert_eq!(root_of_id(&chain[MAX_DEPTH + 1], &bed.cwd), None, "one level more");
    drop(bed.home);
}

/// The answer cache keeps only sure answers: a rollout not written yet, or
/// one whose first line is still being written, is asked again next time.
#[test]
fn an_unsure_answer_is_asked_again() {
    let bed = Bed::new();
    let t = now_ms();
    let parent = thread_id(t, 141);
    let child = thread_id(t + 1, 142);
    assert_eq!(root_of_id(&child, &bed.cwd), None, "nothing written yet");
    write_rollout(&bed.sessions, &parent, &bed.cwd, serde_json::json!("cli"));
    write_rollout(&bed.sessions, &child, &bed.cwd, spawned_by(&parent));
    assert_eq!(root_of_id(&child, &bed.cwd).map(|r| r.id), Some(parent.clone()), "asked again once written");

    let mid = thread_id(t + 2, 143);
    let path = write_rollout(&bed.sessions, &mid, &bed.cwd, spawned_by(&parent));
    let full = std::fs::read_to_string(&path).expect("read");
    std::fs::write(&path, &full[..full.len() / 2]).expect("half a line");
    assert_eq!(root_of_id(&mid, &bed.cwd), None, "mid-write");
    std::fs::write(&path, &full).expect("whole line");
    assert_eq!(root_of_id(&mid, &bed.cwd).map(|r| r.id), Some(parent), "asked again once whole");
    drop(bed.home);
}

/// No folder: no lookup at all. A trailing slash is the same folder, so
/// it shares the kept answer.
#[test]
fn no_folder_reads_nothing_and_a_trailing_slash_shares_the_answer() {
    let bed = Bed::new();
    let t = now_ms();
    let parent = thread_id(t, 151);
    let child = thread_id(t + 1, 152);
    write_rollout(&bed.sessions, &parent, &bed.cwd, serde_json::json!("cli"));
    write_rollout(&bed.sessions, &child, &bed.cwd, spawned_by(&parent));
    let (dirs, heads) = (dir_reads(), header_reads());
    assert_eq!(root_of_id(&child, ""), None);
    assert_eq!(root_of_id(&child, "/"), None);
    assert_eq!((dir_reads() - dirs, header_reads() - heads), (0, 0), "no folder, no lookup");
    assert_eq!(root_of_id(&child, &bed.cwd).map(|r| r.id), Some(parent.clone()));
    let (dirs, heads) = (dir_reads(), header_reads());
    assert_eq!(root_of_id(&child, &format!("{}/", bed.cwd)).map(|r| r.id), Some(parent));
    assert_eq!((dir_reads() - dirs, header_reads() - heads), (0, 0), "the same folder's kept answer");
    drop(bed.home);
}

/// Codex names the day folder by the local day where it ran, which can be
/// the UTC day before or after the id's time (another time zone).
#[test]
fn a_rollout_in_the_utc_day_before_or_after_is_found() {
    let bed = Bed::new();
    // 12:00 UTC on 2026-03-10: a local folder of 03-09 or 03-11 is another
    // time zone's.
    let noon: i64 = 1_773_144_000_000;
    let moved = |id: &str, source: serde_json::Value, day: &str| {
        let path = write_rollout(&bed.sessions, id, &bed.cwd, source);
        let dir = bed.sessions.join(day);
        std::fs::create_dir_all(&dir).expect("day dir");
        let to = dir.join(path.file_name().expect("name"));
        if to != path {
            std::fs::rename(&path, &to).expect("move");
        }
    };
    let parent = thread_id(noon, 161);
    let child = thread_id(noon + 1, 162);
    moved(&parent, serde_json::json!("cli"), "2026/03/09");
    moved(&child, spawned_by(&parent), "2026/03/11");
    assert_eq!(root_of_id(&child, &bed.cwd).map(|r| r.id), Some(parent));
    drop(bed.home);
}
