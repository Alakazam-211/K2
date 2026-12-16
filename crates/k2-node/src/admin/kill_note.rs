//! What a job stopped by `jobs.kill` says about its end (0.47.6,
//! prd-compute-care-0476 item 4): its `StateUpdate.detail`, so the job's
//! server can tell its owner who stopped it and why.
//!
//! The words never name a person or a workspace: the job may be another
//! server's (a shared node), and the node's owner is "the node's owner"
//! there. The optional `why` arg is the owner's own words, one clean line.
//! The note waits here from the kill to the job's end (the run's end takes
//! it); a job that never reaches its end leaves one short line behind, and
//! the map keeps at most [`MAX_NOTES`].

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use serde_json::Value;

/// The reason a `jobs.kill` stop ends the job with.
pub const ADMIN_KILL: &str = "admin_kill";
/// The longest `why` kept (characters).
pub const WHY_MAX: usize = 240;
/// Notes kept at once (a kill whose job never ended leaves one behind).
pub const MAX_NOTES: usize = 256;

fn notes() -> &'static Mutex<HashMap<(String, u32), String>> {
    static N: OnceLock<Mutex<HashMap<(String, u32), String>>> = OnceLock::new();
    N.get_or_init(|| Mutex::new(HashMap::new()))
}

/// `why` (optional): a string, kept as one clean line of at most
/// [`WHY_MAX`] characters; blank is none. Anything else is refused.
pub fn why_arg(args: &Value) -> Result<Option<String>, String> {
    match args.get("why") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(w)) => Ok(clean(w)),
        Some(_) => Err("why is a string".to_string()),
    }
}

fn clean(raw: &str) -> Option<String> {
    let one: String = raw.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let folded = one.split_whitespace().collect::<Vec<_>>().join(" ");
    let kept: String = folded.chars().take(WHY_MAX).collect();
    let kept = kept.trim().to_string();
    (!kept.is_empty()).then_some(kept)
}

/// What every kill's detail starts with.
pub const HEAD: &str = "stopped by the node's owner (jobs.kill)";

/// The job's end detail: `stopped by the node's owner (jobs.kill)[: why]`,
/// at most [`WHY_MAX`] characters in all (the server keeps a cancelled
/// job's words to that, and shows them once).
pub fn detail(why: Option<&str>) -> String {
    match why {
        Some(w) => {
            let room = WHY_MAX - HEAD.chars().count() - 2;
            let w: String = w.chars().take(room).collect();
            format!("{HEAD}: {}", w.trim_end())
        }
        None => HEAD.to_string(),
    }
}

/// Keep the detail for `(job, generation)` until its end takes it.
pub fn put(job: &str, generation: u32, detail: String) {
    let mut n = notes().lock().unwrap_or_else(|e| e.into_inner());
    if n.len() >= MAX_NOTES && !n.contains_key(&(job.to_string(), generation)) {
        n.clear();
    }
    n.insert((job.to_string(), generation), detail);
}

/// The detail a `jobs.kill` left for `(job, generation)`, once.
pub fn take(job: &str, generation: u32) -> Option<String> {
    notes().lock().unwrap_or_else(|e| e.into_inner()).remove(&(job.to_string(), generation))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_detail_names_the_node_owner_and_their_words_never_a_person() {
        assert_eq!(detail(None), "stopped by the node's owner (jobs.kill)");
        assert_eq!(detail(Some("disk full")), "stopped by the node's owner (jobs.kill): disk full");
        // NEON P1-1: a why at its longest still fits the server's cap with the words before it.
        let longest = "w".repeat(WHY_MAX);
        let d = detail(Some(&longest));
        assert_eq!(d.chars().count(), WHY_MAX, "{d}");
        assert!(d.starts_with("stopped by the node's owner (jobs.kill): www"));
    }

    #[test]
    fn why_is_an_optional_clean_line() {
        assert_eq!(why_arg(&json!({"job_id": "j"})), Ok(None));
        assert_eq!(why_arg(&json!({"why": "  disk\nfull\u{7} "})), Ok(Some("disk full".to_string())));
        assert_eq!(why_arg(&json!({"why": " "})), Ok(None));
        assert_eq!(why_arg(&json!({"why": 5})), Err("why is a string".to_string()));
        let long = "x".repeat(400);
        assert_eq!(why_arg(&json!({"why": long})).map(|w| w.map(|w| w.len())), Ok(Some(WHY_MAX)));
    }

    #[test]
    fn a_note_is_taken_once_for_its_own_generation() {
        put("job-kill-note-test", 2, detail(Some("why")));
        assert_eq!(take("job-kill-note-test", 1), None);
        assert_eq!(take("job-kill-note-test", 2).as_deref(), Some("stopped by the node's owner (jobs.kill): why"));
        assert_eq!(take("job-kill-note-test", 2), None);
    }
}
