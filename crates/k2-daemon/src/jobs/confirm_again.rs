//! A job's secrets after an edit that changes what it runs.
//!
//! An edit that changes a job's command, arguments or folder (a
//! `/cli/jobs/edit`, or a wake-when heartbeat's check edit) asks for the
//! job's secrets to be confirmed again: its grants are taken off the job at
//! once, so the next run gets none of them, and K2 keeps the list here (one
//! small private file per job, `~/.k2/jobs/confirm-again/<job id>.json`).
//! A person puts each one back through the normal share, `k2 vault grant
//! <SECRET> --to job:<name>`, which confirms it as a person (an agent's
//! share of one of these is refused, even where it could share the secret
//! with its own job otherwise). An edit that keeps what runs (the schedule,
//! the time limit, a rename) keeps the grants.

use std::path::PathBuf;

use k2_core::brand::CLI_NAME;
use k2_core::jobs::Job;
use k2_vault::{Actor, Consumer, ConsumerKind, SecretStore};
use serde::{Deserialize, Serialize};

/// One grant waiting for a person's confirm.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Held {
    pub secret_id: String,
    pub secret: String,
    pub delivery: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
}

fn path(job_id: &str) -> PathBuf {
    super::runner::jobs_dir().join("confirm-again").join(format!("{job_id}.json"))
}

/// What waits for a confirm for this job (empty: nothing).
pub fn list(job_id: &str) -> Vec<Held> {
    std::fs::read(path(job_id)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn write(job_id: &str, held: &[Held]) {
    let p = path(job_id);
    if held.is_empty() {
        let _ = std::fs::remove_file(&p);
        return;
    }
    if let Some(dir) = p.parent() {
        if let Err(e) = k2_core::private_fs::create_private_dir_all(dir) {
            k2_core::log_debug!("[jobs] confirm-again folder: {}", e.kind());
            return;
        }
    }
    let body = serde_json::to_vec(held).expect("held grants json");
    let _ = std::fs::remove_file(&p);
    match k2_core::private_fs::create_new_private_file(&p) {
        Ok(mut f) => {
            use std::io::Write;
            if let Err(e) = f.write_all(&body) {
                k2_core::log_debug!("[jobs] confirm-again {job_id}: {}", e.kind());
            }
        }
        Err(e) => k2_core::log_debug!("[jobs] confirm-again {job_id}: {}", e.kind()),
    }
}

/// Does `before` → `after` change what the job runs?
pub fn runs_changed(before: &Job, after: &Job) -> bool {
    before.argv != after.argv || before.cwd != after.cwd
}

/// Take `job`'s grants off it (as K2) and keep them for a person's confirm.
/// Returns everything that now waits for one (earlier ones too).
pub fn hold(job: &Job) -> Vec<Held> {
    let mut held = list(&job.id);
    if let Ok(v) = crate::vault::get() {
        let sys = Actor::System("jobs".into());
        for (g, name) in v.grants_to(&Consumer::job(&job.workspace_id, &job.id)).unwrap_or_default() {
            if g.consumer.kind != ConsumerKind::Job {
                continue;
            }
            if let Err(e) = v.revoke(&g.id, &sys) {
                k2_core::log_debug!("[jobs] hold a grant of {}: {e}", job.name);
                continue;
            }
            if !held.iter().any(|h| h.secret_id == g.secret_id) {
                held.push(Held {
                    secret_id: g.secret_id.clone(),
                    secret: name,
                    delivery: g.delivery.as_str().to_string(),
                    env_name: g.env_name.clone(),
                    file_name: g.file_name.clone(),
                });
            }
        }
    }
    write(&job.id, &held);
    held
}

/// Is this secret's share with this job waiting for a person's confirm?
pub fn is_held(job_id: &str, secret_id: &str) -> bool {
    list(job_id).iter().any(|h| h.secret_id == secret_id)
}

/// A person confirmed it (the share went through).
pub fn confirmed(job_id: &str, secret_id: &str) {
    let mut held = list(job_id);
    held.retain(|h| h.secret_id != secret_id);
    write(job_id, &held);
}

/// The job is gone.
pub fn forget(job_id: &str) {
    let _ = std::fs::remove_file(path(job_id));
}

/// The command a person runs to confirm one again.
pub fn how(job_name: &str, h: &Held) -> String {
    let mut s = format!("{CLI_NAME} vault grant {} --to job:{job_name}", h.secret);
    if matches!(h.delivery.as_str(), "env" | "file") {
        s.push_str(&format!(" --as {}", h.delivery));
    }
    // Only a name the share chose (not the secret's own default).
    if let Some(n) = h.env_name.as_ref().filter(|n| **n != k2_vault::delivery::default_env_name(&h.secret)) {
        s.push_str(&format!(" --env-name {n}"));
    }
    if let Some(n) = &h.file_name {
        s.push_str(&format!(" --file-name {n}"));
    }
    s
}

/// The reply's `grantsSuspended`: each secret, its delivery and how to
/// confirm it again.
pub fn json(job_name: &str, held: &[Held]) -> serde_json::Value {
    serde_json::Value::Array(
        held.iter()
            .map(|h| serde_json::json!({ "secret": h.secret, "delivery": h.delivery, "reconfirm": how(job_name, h) }))
            .collect(),
    )
}

/// The Thread line's sentence for them.
pub fn sentence(job_name: &str, held: &[Held]) -> String {
    let names: Vec<&str> = held.iter().map(|h| h.secret.as_str()).collect();
    format!(
        "What it runs changed, so its secrets ({}) wait for a person to confirm them again: {}.",
        names.join(", "),
        held.iter().map(|h| format!("`{}`", how(job_name, h))).collect::<Vec<_>>().join(", ")
    )
}
