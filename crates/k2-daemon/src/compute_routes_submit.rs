//! compute_routes' submit helpers, moved out as they were (0.46.20 queue,
//! ratchet): the command limits (`check_argv`) and the submit answer
//! (`submitted_json`).

use super::*;

/// Most words a job's command may have.
pub const MAX_ARGV_WORDS: usize = 256;
/// Most bytes a job's command may have, all words together.
pub const MAX_ARGV_BYTES: usize = 128 * 1024;

/// The command's limits, each refusal saying which one (agent feedback
/// f5dd4bd0: a 146 KB inline command was told to "pass the command after
/// --", which it had). Too long: the fix is a script file in the repo.
pub(crate) fn check_argv(argv: &[String]) -> R<()> {
    if argv.is_empty() {
        return Err(no(codes::BAD_REQUEST, 400, concat!("pass the command after --: ", cli_name!(), " compute run [<node>] -- <command…>")));
    }
    let script = concat!(
        "put the command in a script file in the repo (committed, or sent with --dirty) and run that: ",
        cli_name!(),
        " compute run [<node>] -- bash path/to/script.sh"
    );
    let bytes: usize = argv.iter().map(String::len).sum();
    if bytes > MAX_ARGV_BYTES {
        return Err(no(
            codes::BAD_REQUEST,
            400,
            format!("the command is {} KiB ({bytes} bytes); a job's command is at most {} KiB: {script}", bytes.div_ceil(1024), MAX_ARGV_BYTES / 1024),
        ));
    }
    if argv.len() > MAX_ARGV_WORDS {
        return Err(no(codes::BAD_REQUEST, 400, format!("the command has {} words; a job's command has at most {MAX_ARGV_WORDS}: {script}", argv.len())));
    }
    if argv.iter().any(|a| a.contains('\0')) {
        return Err(no(codes::BAD_REQUEST, 400, "a word of the command holds a NUL byte, which no command line can carry"));
    }
    Ok(())
}

pub(super) fn submitted_json(who: &Who, sub: &Submitted) -> serde_json::Value {
    let Some(job) = sub.job.as_ref() else { return sub.preview.clone().unwrap_or_default() };
    let mut out = serde_json::json!({ "job": job_summary(job), "existing": false, "warnings": sub.warnings, "source": sub.source,
        "notices": sub.notices, "replaced": sub.replaced, "placement": job.ctl.placement });
    if job.state == "queued" {
        if let Some(q) = queue_view(who, job, &compute_ws::decision_for(&job.node_id)) {
            out["queue"] = q;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each limit of a job's command says which it is, and a command that
    /// is too long is told to go in a script file (feedback f5dd4bd0: a
    /// 146 KB command was told to "pass the command after --").
    #[test]
    fn a_command_over_a_limit_says_which_and_the_fix() {
        assert!(check_argv(&["true".to_string()]).is_ok());
        let e = check_argv(&[]).unwrap_err();
        assert!(e.hint.starts_with("pass the command after --"), "{}", e.hint);
        let big = vec!["bash".to_string(), "-c".to_string(), "x".repeat(146 * 1000)];
        let e = check_argv(&big).unwrap_err();
        assert_eq!((e.code, e.status), (codes::BAD_REQUEST, 400));
        assert!(e.hint.starts_with("the command is 143 KiB (146006 bytes); a job's command is at most 128 KiB: put the command in a script file in the repo"), "{}", e.hint);
        assert!(e.hint.contains(" compute run [<node>] -- bash path/to/script.sh"), "{}", e.hint);
        assert!(!e.hint.contains("pass the command after"), "{}", e.hint);
        let at_limit = vec!["x".repeat(MAX_ARGV_BYTES)];
        assert!(check_argv(&at_limit).is_ok(), "exactly the limit is fine");
        let words: Vec<String> = (0..=MAX_ARGV_WORDS).map(|i| i.to_string()).collect();
        let e = check_argv(&words).unwrap_err();
        assert!(e.hint.starts_with("the command has 257 words; a job's command has at most 256: put the command in a script file"), "{}", e.hint);
        let e = check_argv(&["a\0b".to_string()]).unwrap_err();
        assert!(e.hint.contains("NUL"), "{}", e.hint);
    }
}
