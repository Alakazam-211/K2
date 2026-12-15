//! The job environment rules both ends agree on (§9.2, CN25).
//!
//! A job's env starts EMPTY on the node. The node sets the names in
//! [`NODE_SET_VARS`]; the agent may add `--env NAME=value` pairs, which the
//! controller checks with [`env_name_refusal`] before a job is queued and
//! the node checks again before spawning.

/// Copied from `k2_core::test_isolation::PROD_REACH_VARS` (k2-node must
/// not link k2-core). A k2-core test pins the two lists equal.
pub const PROD_REACH_VARS: &[&str] = &[
    "K2_HOOK_SOCK",
    "K2SO_HOOK_SOCK",
    "K2_HOOK_TOKEN",
    "K2SO_HOOK_TOKEN",
    "K2_PANE_ID",
    "K2SO_PANE_ID",
    "K2_TAB_ID",
    "K2SO_TAB_ID",
    "K2_PORT",
    "K2SO_PORT",
    "K2_SESSION_ID",
    "K2_CELL",
    "K2_API_CELL",
    "K2SO_API_CELL",
    "K2_REMOTE_TOKEN",
    "K2_CONNECT_BASE",
    "K2_HOME",
    "K5_HOOK_SOCK",
    "K5_HOOK_TOKEN",
    "K5_PANE_ID",
    "K5_PORT",
    "K5_API_CELL",
    "K5_HOME_OVERRIDE",
    "K2_HOME_OVERRIDE",
];

/// Names the node always sets itself. An agent can't override them (the
/// warm slot, the job home and the scrub depend on them).
pub const NODE_SET_VARS: &[&str] = &[
    "HOME",
    "PATH",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "CARGO_TARGET_DIR",
    "SCCACHE_DIR",
    // Bun's install cache, per project like `CARGO_HOME` (0.47.6): one
    // workspace's job can't plant a package another's installs from.
    "BUN_INSTALL_CACHE_DIR",
    "TMPDIR",
    "LANG",
    "CI",
    "K2_COMPUTE_JOB",
    "K2_SECRETS_DIR",
    "USER",
    "LOGNAME",
    "SHELL",
    // Toolchains the node resolved for the job (`needs`).
    "RUSTUP_TOOLCHAIN",
    // Host facts (protocol 7, prd-compute-self-serve-environments §4.5).
    ENV_NODE_OS,
    ENV_NODE_DISTRO,
    ENV_NODE_DISTRO_VERSION,
    ENV_NODE_PKG,
];

/// Protocol 7 (§4.5): what the node is, for the job: `linux`, `ubuntu`,
/// `24.04` (`rolling` on Arch), `apt`. Node-set; `--env` can't set them.
pub const ENV_NODE_OS: &str = "K2_NODE_OS";
pub const ENV_NODE_DISTRO: &str = "K2_NODE_DISTRO";
pub const ENV_NODE_DISTRO_VERSION: &str = "K2_NODE_DISTRO_VERSION";
pub const ENV_NODE_PKG: &str = "K2_NODE_PKG";

/// 0.46.7 (CE-15): the CPUs a job may use, as the node reserved them
/// (`--cpus` rounded up, else the node's default share `caps.cpu ÷
/// parallel_max`). Node-set (the `K2_` prefix is refused in `--env`).
pub const ENV_JOB_CPUS: &str = "K2_JOB_CPUS";
/// 0.46.7: the first of this job's own loopback ports, and how many. Two
/// jobs on one node never get overlapping ranges while both run, so a job
/// that starts a local server on `$K2_JOB_PORT_BASE` never meets another
/// job's server on a fixed port. Advisory: nothing stops a job binding
/// another port. Node-set.
pub const ENV_JOB_PORT_BASE: &str = "K2_JOB_PORT_BASE";
pub const ENV_JOB_PORT_COUNT: &str = "K2_JOB_PORT_COUNT";
/// 0.46.13: was the host quiet as the job started (`yes` / `no`), from the
/// same reading as the job's "host at start: … quiet host:" log line (no
/// other K2 job, no foreign lock, load under 0.25 × CPUs, the GPU under 5%
/// busy). When `no`, [`ENV_QUIET_HOST_WHY`] says why, in the log line's
/// words. So a test can tell whether a wall-time bound counts. Node-set;
/// an older node sets neither.
pub const ENV_QUIET_HOST: &str = "K2_QUIET_HOST";
pub const ENV_QUIET_HOST_WHY: &str = "K2_QUIET_HOST_WHY";

/// Thread-count variables the node sets to the job's CPUs (CE-15) unless
/// the plan's env already sets them (a caller's `--env`, or a controller's
/// hint, wins). `OMP_NUM_THREADS` is also what GNU `nproc` honours.
/// 0.47.6: not `CARGO_BUILD_JOBS` (0.46.7-0.47.5 set it): a job's own
/// scripts pick their build jobs for its memory (`${CARGO_BUILD_JOBS:-2}`),
/// and a K2-set value overrode them. A job that sets none gets cargo's own
/// default (the CPUs it may use: its cgroup's `cpu.max` on Linux).
pub const CPU_HINT_VARS: &[&str] = &["RUST_TEST_THREADS", "NEXTEST_TEST_THREADS", "OMP_NUM_THREADS"];

/// 0.47.6: the job hints a node set itself, as its receipt's `env_names`
/// lists them (an easy-mode job only): [`ENV_JOB_CPUS`], and each
/// [`CPU_HINT_VARS`] name the plan's env doesn't set (the node filled it).
/// Before 0.47.6 a receipt listed neither, so a signer couldn't see that
/// an older node set `CARGO_BUILD_JOBS` behind a plan without it; a
/// receipt with `K2_JOB_CPUS` comes from a node that records them (k2sign
/// `check_cpu_hints`).
pub fn node_hint_names(plan_env: &std::collections::BTreeMap<String, String>) -> Vec<String> {
    std::iter::once(ENV_JOB_CPUS).chain(CPU_HINT_VARS.iter().copied().filter(|v| !plan_env.contains_key(*v))).map(str::to_string).collect()
}

/// Offer feature (0.46.7): the node sets [`ENV_JOB_CPUS`] and fills
/// [`CPU_HINT_VARS`] the plan didn't set. An older node sets none of them
/// itself (only what the plan's env carries).
pub const FEATURE_CPU_HINTS: &str = "cpu-hints";
/// Offer feature (0.46.7): the node gives every job its own loopback port
/// range ([`ENV_JOB_PORT_BASE`], [`ENV_JOB_PORT_COUNT`]). An older node
/// sets neither.
pub const FEATURE_JOB_PORTS: &str = "job-ports";

/// The port pool: `JOB_PORT_FIRST + n × JOB_PORT_BLOCK`, `n <
/// JOB_PORT_BLOCKS`. Below the Linux ephemeral range (32768+) and above
/// the usual development ports, so a job's server rarely meets a client's
/// outgoing port.
pub const JOB_PORT_FIRST: u16 = 20000;
pub const JOB_PORT_BLOCK: u16 = 100;
pub const JOB_PORT_BLOCKS: u16 = 120;

/// The sccache server's address: the node sets `SCCACHE_SERVER_UDS` to
/// the job's own server's socket (V63), so an agent can't point a build at
/// another server's sccache or back at the shared TCP port. Reserved like
/// [`NODE_SET_VARS`] (both ends refuse them in `--env`), but kept out of
/// that list: it names what every job gets (receipts list it).
pub const SCCACHE_SERVER_VARS: &[&str] = &["SCCACHE_SERVER_UDS", "SCCACHE_SERVER_PORT"];

/// Longest `--env` value.
pub const MAX_ENV_VALUE: usize = 8 * 1024;
/// Most `--env` pairs per job.
pub const MAX_ENV_PAIRS: usize = 64;

/// Why an agent-supplied env name is refused, or `None` when it's fine.
pub fn env_name_refusal(name: &str) -> Option<&'static str> {
    if name.is_empty()
        || name.len() > 128
        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        || name.chars().next().is_some_and(|c| c.is_ascii_digit())
    {
        return Some("env_name_invalid");
    }
    if PROD_REACH_VARS.contains(&name) {
        return Some("env_reaches_daemon");
    }
    if name.starts_with("K2_") || name.starts_with("K2SO_") {
        return Some("env_k2_reserved");
    }
    if NODE_SET_VARS.contains(&name) || SCCACHE_SERVER_VARS.contains(&name) || name.starts_with("MISE_") {
        return Some("env_node_reserved");
    }
    None
}

/// Check every pair; the first problem as `(code, name)`.
pub fn check_env_pairs<'a>(
    pairs: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<(), (String, String)> {
    let mut n = 0usize;
    for (k, v) in pairs {
        n += 1;
        if n > MAX_ENV_PAIRS {
            return Err(("env_too_many".to_string(), k.to_string()));
        }
        if let Some(code) = env_name_refusal(k) {
            return Err((code.to_string(), k.to_string()));
        }
        if v.len() > MAX_ENV_VALUE || v.contains('\0') {
            return Err(("env_value_invalid".to_string(), k.to_string()));
        }
    }
    Ok(())
}

/// Longest PATH entry a job gets (same rule as k2-core `path_env.rs`).
pub const MAX_PATH_ENTRY_LEN: usize = 900;

/// Keep PATH entries that are non-empty, at most [`MAX_PATH_ENTRY_LEN`]
/// bytes and free of control characters, in order.
pub fn clean_path(path: &str) -> String {
    path.split(':')
        .filter(|e| !e.is_empty() && e.len() <= MAX_PATH_ENTRY_LEN && !e.chars().any(char::is_control))
        .collect::<Vec<_>>()
        .join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0.47.6: a receipt names the hints the node set: always K2_JOB_CPUS,
    /// plus each thread hint the plan left to it; never CARGO_BUILD_JOBS.
    #[test]
    fn node_hint_names_are_what_the_node_set() {
        let mut plan = std::collections::BTreeMap::new();
        assert_eq!(node_hint_names(&plan), vec!["K2_JOB_CPUS", "RUST_TEST_THREADS", "NEXTEST_TEST_THREADS", "OMP_NUM_THREADS"]);
        for v in CPU_HINT_VARS {
            plan.insert(v.to_string(), "8".to_string());
        }
        plan.insert("CARGO_BUILD_JOBS".into(), "2".into());
        assert_eq!(node_hint_names(&plan), vec!["K2_JOB_CPUS"], "the plan set them all");
    }

    #[test]
    fn every_prod_reach_var_is_refused() {
        for v in PROD_REACH_VARS {
            assert_eq!(env_name_refusal(v), Some("env_reaches_daemon"), "{v}");
        }
        assert_eq!(PROD_REACH_VARS.len(), 24);
    }

    #[test]
    fn k2_and_node_names_are_refused_ordinary_names_pass() {
        assert_eq!(env_name_refusal("K2_ANYTHING"), Some("env_k2_reserved"));
        assert_eq!(env_name_refusal("K2SO_X"), Some("env_k2_reserved"));
        assert_eq!(env_name_refusal("CARGO_TARGET_DIR"), Some("env_node_reserved"));
        assert_eq!(env_name_refusal("HOME"), Some("env_node_reserved"));
        assert_eq!(env_name_refusal("SCCACHE_SERVER_UDS"), Some("env_node_reserved"));
        assert_eq!(env_name_refusal("SCCACHE_SERVER_PORT"), Some("env_node_reserved"));
        assert_eq!(env_name_refusal("SCCACHE_CACHE_SIZE"), None, "other sccache knobs stay the agent's");
        assert_eq!(env_name_refusal("BUN_INSTALL_CACHE_DIR"), Some("env_node_reserved"), "the project's bun cache is the node's to name");
        assert_eq!(env_name_refusal("RUSTC_WRAPPER"), None, "sccache stays opt-in: the job sets RUSTC_WRAPPER itself");
        assert_eq!(env_name_refusal("RUST_LOG"), None);
        assert_eq!(env_name_refusal("NEXTEST_PROFILE"), None);
        assert_eq!(env_name_refusal("1BAD"), Some("env_name_invalid"));
        assert_eq!(env_name_refusal("A-B"), Some("env_name_invalid"));
        assert_eq!(env_name_refusal(""), Some("env_name_invalid"));
    }

    #[test]
    fn check_pairs_reports_first_problem() {
        assert!(check_env_pairs([("RUST_LOG", "debug")]).is_ok());
        assert_eq!(
            check_env_pairs([("OK", "1"), ("K2_HOOK_TOKEN", "x")]).unwrap_err(),
            ("env_reaches_daemon".to_string(), "K2_HOOK_TOKEN".to_string())
        );
        assert_eq!(check_env_pairs([("A", "x\0y")]).unwrap_err().0, "env_value_invalid");
    }

    #[test]
    fn clean_path_drops_long_and_control_entries() {
        let long = "x".repeat(901);
        let p = format!("/usr/bin::{long}:/bin:/a\nb:/opt/x");
        assert_eq!(clean_path(&p), "/usr/bin:/bin:/opt/x");
    }
}
