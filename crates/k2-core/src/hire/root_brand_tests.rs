//! A fresh box of any brand puts its agents under its own hire root
//! (`~/<cli>-agents`: `k5-agents` in a K5 build), and every consumer that
//! holds an agent to that root takes it from the effective root: the
//! hire root itself, Kessel's first-run folder, an agent's create-only
//! hire, an API key's base, and the inside-the-root check. The fence of an
//! agent there is exactly the fence of one under `~/k2-agents` in ours,
//! rebased on the root. In our build the two roots are one folder.

// The one check here runs on Unix only (as it did before the file gate).
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::Path;

/// The fence of workspace `ws` (its writable, read-only and required
/// paths), each path under `root` spelled `<ROOT>`, sorted. The fence
/// resolves every rule that exists (on macOS a temp home under /var comes
/// back as /private/var), so `root` is spelled `<ROOT>` both resolved and
/// as given, the resolved form first since it holds the other. Entries
/// beside the temp home in its parent folder (other tests' temp homes,
/// made and removed while this one runs) are left out of both readings.
fn fence_rebased(home: &Path, k2: &Path, tmp: &Path, ws: &Path, root: &Path) -> [Vec<String>; 3] {
    let env = BTreeMap::new();
    let inputs = crate::agent_fence::ViewInputs { home, k2_home: k2, workspace: ws, tmp_dir: tmp, given: &env, own_secrets: None, launchers: &[], workspaces: None };
    let v = crate::agent_fence::default_view_in(&inputs, &[]).expect("the fence of an agent under the hire root");
    let real = std::fs::canonicalize(root).expect("the hire root resolves").to_string_lossy().into_owned();
    let given = root.to_string_lossy().into_owned();
    let home_real = std::fs::canonicalize(home).expect("the home resolves");
    let beside = |x: &str| {
        let p = Path::new(x);
        [home, home_real.as_path()].iter().any(|h| h.parent().is_some_and(|up| p.starts_with(up)) && !p.starts_with(h))
    };
    let rebase = |xs: Vec<String>| {
        let mut out: Vec<String> =
            xs.into_iter().filter(|x| !beside(x)).map(|x| x.replace(&real, "<ROOT>").replace(&given, "<ROOT>")).collect();
        out.sort();
        out
    };
    [rebase(v.rw), rebase(v.ro), rebase(v.required)]
}

#[cfg(unix)]
#[test]
fn a_fresh_box_fences_its_agents_under_its_own_root_as_ours_under_k2_agents() {
    let home = crate::test_env::TempHome::new();
    let _db = crate::db::scoped_for_test();
    let h = home.path().to_path_buf();

    // A fresh box: no stored root and no ~/k2-agents. Its root is the
    // brand's own, and every consumer takes that one.
    let own = format!("{}-agents", crate::brand::CLI_NAME);
    let root = super::hire_root().expect("the hire root");
    assert_eq!(root, h.join(&own), "a fresh box's hire root is ~/{own}");
    let kessel = {
        let db = crate::db::shared();
        let conn = db.lock();
        crate::first_run::kessel_default_path(&conn)
    };
    assert!(Path::new(&kessel).starts_with(&root), "Kessel's first-run folder {kessel} is under {}", root.display());
    let auth = crate::hire::converge::ConvergeAuthority::create_only().expect("an agent's hire");
    assert_eq!(auth.new_workspace_root.as_deref(), Some(root.as_path()), "an agent's hire is held to ~/{own}");
    assert_eq!(super::base_dir(None).expect("an API key's base"), root);
    let ws = root.join("ada");
    assert!(super::is_under(&ws, &root));
    crate::hire::converge::check_new_workspace_root(&ws.to_string_lossy(), &auth).expect("a new agent under ~/<cli>-agents");

    // The fence: an agent under the brand's root gets the same allow and
    // deny set as one under ~/k2-agents, rebased on the root.
    let k2 = crate::paths::k2_home();
    let tmp = k2.join("agents").join("ws-ada").join("tmp");
    let legacy_root = h.join(super::LEGACY_ROOT_DIR);
    let legacy_ws = legacy_root.join("ada");
    for d in [&ws, &legacy_ws, &tmp] {
        std::fs::create_dir_all(d).expect("mkdir");
    }
    let ours = fence_rebased(&h, &k2, &tmp, &legacy_ws, &legacy_root);
    let brand = fence_rebased(&h, &k2, &tmp, &ws, &root);
    assert_eq!(brand, ours, "the fence under ~/{own} is the fence under ~/k2-agents, rebased");
    assert!(brand[0].iter().any(|p| p == "<ROOT>/ada"), "the agent writes its own folder: {:?}", brand[0]);
    assert!(!brand.iter().flatten().any(|p| p.contains("k2-agents") && own != "k2-agents"), "no rule names ~/k2-agents: {brand:?}");
}
