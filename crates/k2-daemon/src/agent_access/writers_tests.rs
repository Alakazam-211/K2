//! Every place in the daemon that writes one of an agent's switches, and
//! how each one is behind the loosening gate (`presence`). The test reads
//! the source: a new call to a switch writer fails it until it is added to
//! [`REVIEWED`] with the door or reason that covers it.

use std::collections::BTreeMap;
use std::path::Path;

/// `(file under src/, calls, how the gate covers it)`.
const REVIEWED: &[(&str, usize, &str)] = &[
    ("sidecar_routes.rs", 18, "/cli/agent-access/set's writers: set_route's gate, then writer_check on the in-process entry"),
    ("compute_routes.rs", 1, "/cli/compute/agents/set: the gate when turning compute on"),
    ("skin_routes.rs", 1, "/cli/agents-manage-skin: presence::skin_build_door"),
    ("misc_routes.rs", 1, "/cli/remote-instruct: presence::query_door"),
    ("wiki_routes.rs", 1, "turns the public wiki chat off only"),
    ("k2-sql/ops.rs", 1, "persist_db_access: /cli/db/create (db_create_door), /v1/w/<ws>/db (db_access_raise), an App's db connect (below)"),
    ("k2-sql/versions_access.rs", 1, "db_upgrade through /cli/agent-access/set (sidecar_routes)"),
    ("agent_access/hire_gate.rs", 1, "a hire's dbAccess, after the gate in the hire step"),
    ("admin_agent/setup.rs", 1, "the Owner's checked setup step turns Kessel's \"Manage the org chart\" OFF (a tightening, C-5.4); it never turns a switch on"),
    ("first_run_grants.rs", 8, "write_on: Kessel passing on what it holds to its Chief of Staff (an agent's pass-on); a person's grants go through person_on's gate"),
    ("permission/actions/postal.rs", 1, "postal.link-p5: the gate on the card's confirm before anything is linked"),
    ("apps/access.rs", 2, "the one App switch writer (set_switches) itself"),
    ("apps/handover.rs", 2, "an App handover the owner approved on its card (app-approve confirm); turning it back off on failure"),
    ("apps/move_plan.rs", 1, "an App move's build switch, run after the owner's approval with its confirm"),
    ("apps/db_connect.rs", 1, "an App's database connect, run after the owner's approval with its confirm"),
    ("apps/exec.rs", 3, "inside a test"),
    ("db_read_real_pg.rs", 1, "a test-only file (real Postgres, #[ignore])"),
    ("apps/compat/real_pg_compat.rs", 3, "a test-only file (#[cfg(test)], real Postgres, #[ignore]): the lane A drill's fixtures"),
];

const COLUMNS: &[&str] = &[
    "\"agents_can_create_connections\"",
    "\"dns_manage_enabled\"",
    "\"allow_remote_instruct\"",
    "\"mail_manage_enabled\"",
    "\"db_agent_access\"",
    "\"mail_agent_send\"",
    "\"api_skip_permissions\"",
    "\"wiki_public_chat\"",
];

fn writes_a_switch(line: &str) -> bool {
    let l = line.trim();
    if l.starts_with("//") || l.contains("fn set_agents_can_") || l.contains("fn set_agent_compute") || l.contains("fn set_switches") {
        return false;
    }
    l.contains("set_agents_can_")
        || l.contains("set_agent_compute(")
        || l.contains("access::set_switches(")
        || (l.contains("update_project_setting(") && COLUMNS.iter().any(|c| l.contains(c)))
}

fn scan(dir: &Path, root: &Path, prefix: &str, out: &mut BTreeMap<String, usize>) {
    for e in std::fs::read_dir(dir).expect("read src") {
        let p = e.expect("entry").path();
        if p.is_dir() {
            scan(&p, root, prefix, out);
            continue;
        }
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if !name.ends_with(".rs") || name.ends_with("_tests.rs") || name == "tests.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&p).expect("read file");
        let lines: Vec<&str> = text.lines().collect();
        let mut n = 0;
        for (i, l) in lines.iter().enumerate() {
            // A file's own test module (at its end) is test code.
            if l.trim().starts_with("#[cfg(test)]") {
                let next = lines[i + 1..].iter().map(|x| x.trim()).find(|x| !x.is_empty()).unwrap_or("");
                if next.starts_with("mod ") || next.starts_with("pub(crate) mod ") || next.starts_with("pub mod ") {
                    break;
                }
            }
            if writes_a_switch(l) {
                n += 1;
            }
        }
        if n > 0 {
            let rel = p.strip_prefix(root).expect("under src").to_string_lossy().replace('\\', "/");
            out.insert(format!("{prefix}{rel}"), n);
        }
    }
}

#[test]
fn every_switch_writer_call_is_reviewed_against_the_gate() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest.join("src");
    let mut found = BTreeMap::new();
    scan(&root, &root, "", &mut found);
    for (dir, prefix) in [
        ("../k2-sql/src", "k2-sql/"),
        ("../k2-desktop/src", "k2-desktop/"),
        ("../k2-docs/src", "k2-docs/"),
        ("../k2-daemon-ctx/src", "k2-daemon-ctx/"),
    ] {
        let extra = manifest.join(dir);
        scan(&extra, &extra, prefix, &mut found);
    }
    let want: BTreeMap<String, usize> = REVIEWED.iter().map(|(f, n, _)| (f.to_string(), *n)).collect();
    assert_eq!(
        found, want,
        "a switch writer call changed: put it behind the loosening gate (agent_access::presence) and record it in REVIEWED with how"
    );
}
