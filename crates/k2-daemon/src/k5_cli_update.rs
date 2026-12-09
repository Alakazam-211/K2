//! The Linux daemon's self-update carries the k5 command's program
//! (k5 debut readiness A2).
//!
//! `install-daemon.sh` puts `k5-cli` beside a standalone Linux daemon, but
//! the daemon's own update (`/cli/daemon/update/start` + `apply`) swapped
//! only the daemon. The k5 program then kept the old release's version mark,
//! the version check refused it, and the commands fell back to the script:
//! safe, but the switch never ran the new program after an update.
//!
//! Now the update fetches the target release's `k5-cli-linux-<arch>` from
//! the same release folder as the daemon (the manifest has no entry for it;
//! `install-daemon.sh` finds it the same way), checks its `.sig2` with the
//! K2 update keys for exactly that asset and version and its version mark,
//! stages it in the job's folder, and `apply` renames it over the `k5-cli`
//! beside the daemon right after the daemon itself is swapped.
//!
//! Like the App engine's stage, it never blocks the daemon's update: a
//! release without it, a failed fetch or a refused signature leaves the old
//! `k5-cli` where it was (the commands then run the script, as before), and
//! the job's `k5Cli` field says why. A refused build is never written.
//! It is on disk off by default, as from every install route: only the
//! owner's "New k5 command (Beta)" switch runs it (k2-client's cli_install).

use std::path::{Path, PathBuf};

/// The first release that publishes and signs the k5 program
/// (`install-daemon.sh`'s `K2_FIRST_K5_VERSION`; a test keeps them equal).
pub const FIRST_K5_VERSION: &str = "0.46.17";

/// The program's file name beside the daemon.
pub const FILE_NAME: &str = "k5-cli";

/// The release asset for `arch` (`k5-cli-linux-x86_64`).
pub fn asset_name(arch: &str) -> String {
    format!("{FILE_NAME}-linux-{arch}")
}

/// The k5 program's URL in the daemon's release folder: the daemon URL
/// with its asset name swapped. `None` when the daemon URL doesn't end in
/// `/<daemon_asset>` (a mirror laid out some other way).
pub fn sibling_url(daemon_url: &str, daemon_asset: &str, asset: &str) -> Option<String> {
    let base = daemon_url.strip_suffix(daemon_asset)?;
    base.ends_with('/').then(|| format!("{base}{asset}"))
}

/// How one stage ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Staged {
    /// Verified and written here (the job's folder).
    Yes(PathBuf),
    /// Nothing to carry: not Linux, or a release older than
    /// [`FIRST_K5_VERSION`].
    NotThisRelease(String),
    /// Not staged, and why (the daemon's update goes on).
    No(String),
}

impl Staged {
    pub fn path(&self) -> Option<&Path> {
        match self {
            Staged::Yes(p) => Some(p),
            _ => None,
        }
    }

    /// The update job's `k5Cli` field.
    pub fn json(&self) -> serde_json::Value {
        match self {
            Staged::Yes(_) => serde_json::json!({ "staged": true }),
            Staged::NotThisRelease(why) | Staged::No(why) => serde_json::json!({ "staged": false, "note": why }),
        }
    }
}

/// Stage `target_version`'s k5 program into `dir`. `platform` is the
/// daemon's `<os>-<arch>` key and `daemon_url` its manifest URL.
pub fn stage(
    dir: &Path,
    platform: &str,
    target_version: &str,
    daemon_url: &str,
    keys: &[k2_release_keys::TrustedKey],
    fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> Staged {
    let Some(arch) = platform.strip_prefix("linux-") else {
        return Staged::NotThisRelease(format!("no k5 program for {platform}: only Linux daemons carry it beside them"));
    };
    if k2_release_keys::version_older_than(target_version, FIRST_K5_VERSION) {
        return Staged::NotThisRelease(format!(
            "v{target_version} has no signed k5 program (the first is {FIRST_K5_VERSION}); the commands run the script"
        ));
    }
    let asset = asset_name(arch);
    let daemon_asset = crate::update_routes::daemon_asset_name(platform);
    let Some(url) = sibling_url(daemon_url, &daemon_asset, &asset) else {
        return Staged::No(format!("k5 program not staged: the daemon's URL {daemon_url} doesn't end in /{daemon_asset}"));
    };
    let bin = match fetch(&url) {
        Ok(b) => b,
        Err(e) => return Staged::No(format!("k5 program not staged: {url}: {e}")),
    };
    let sig = match fetch(&format!("{url}.sig2")) {
        Ok(b) => b,
        Err(e) => return Staged::No(format!("k5 program not staged: {url}.sig2: {e}")),
    };
    let Ok(sig) = String::from_utf8(sig) else {
        return Staged::No(format!("k5 program not staged: {url}.sig2 isn't text"));
    };
    if let Err(e) = k2_release_keys::verify_updater_sig_with(keys, &bin, &sig, &asset, target_version) {
        return Staged::No(format!("k5 program refused: {asset}: {e}"));
    }
    let marks = k2_core::cli_install::binary_versions(&bin);
    if !marks.iter().any(|v| v == target_version) {
        return Staged::No(format!(
            "k5 program refused: {asset} carries version mark {marks:?}, not {target_version}"
        ));
    }
    // 0.47.3: and this build's brand (`crate::update_brand`).
    if let Err(e) = crate::update_brand::check(&format!("k5 program {asset}"), &bin) {
        return Staged::No(e);
    }
    if let Err(e) = std::fs::create_dir_all(dir) {
        return Staged::No(format!("k5 program not staged: {}: {e}", dir.display()));
    }
    let path = dir.join(FILE_NAME);
    let part = dir.join(format!("{FILE_NAME}.part"));
    if let Err(e) = std::fs::write(&part, &bin) {
        return Staged::No(format!("k5 program not staged: {}: {e}", part.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) = std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755)) {
            let _ = std::fs::remove_file(&part);
            return Staged::No(format!("k5 program not staged: {}: {e}", part.display()));
        }
    }
    if let Err(e) = std::fs::rename(&part, &path) {
        let _ = std::fs::remove_file(&part);
        return Staged::No(format!("k5 program not staged: {}: {e}", path.display()));
    }
    Staged::Yes(path)
}

/// `apply`: put the staged program at `<daemon's folder>/k5-cli`, atomically
/// (a copy in that folder, then `rename(2)`, so a running `k5-cli` keeps
/// its old inode). Returns where it went. A failure leaves the old file.
///
/// 0.47.3: the staged file is read once and its brand mark checked again
/// (`crate::update_brand`: the job folder is under the home, which agents
/// can write); the bytes checked are the bytes written.
pub fn install_beside(staged: &Path, daemon: &Path) -> Result<PathBuf, String> {
    let dir = daemon.parent().ok_or_else(|| format!("{} has no folder", daemon.display()))?;
    let dst = dir.join(FILE_NAME);
    let tmp = dir.join(format!(".{FILE_NAME}.new.{}", std::process::id()));
    let bytes = std::fs::read(staged).map_err(|e| format!("{}: {e}", staged.display()))?;
    crate::update_brand::check("the staged k5 program", &bytes)?;
    std::fs::write(&tmp, &bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("{}: {e}", tmp.display()));
        }
    }
    if let Err(e) = std::fs::rename(&tmp, &dst) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", dst.display()));
    }
    Ok(dst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::cell::RefCell;
    use std::collections::HashMap;

    const BASE: &str = "https://example.invalid/releases/download/v0.46.19";

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("k2-k5cli-update-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    struct Key {
        seed: [u8; 32],
        id: [u8; 8],
        line: String,
    }

    fn key(tag: &str) -> Key {
        let seed: [u8; 32] = Sha256::digest(format!("k5cli-seed:{tag}:{}", std::process::id()).as_bytes()).into();
        let mut id = [0u8; 8];
        id.copy_from_slice(&Sha256::digest(format!("k5cli-id:{tag}").as_bytes())[..8]);
        let line = k2_root_proto::testsign::public_key_b64(&seed, id);
        Key { seed, id, line }
    }

    impl Key {
        fn trusted(&self) -> k2_release_keys::TrustedKey {
            k2_release_keys::TrustedKey {
                role: "primary",
                key_id: Box::leak(k2_release_keys::key_id_of(&self.line).expect("id").into_boxed_str()),
                public_key_b64: Box::leak(self.line.clone().into_boxed_str()),
            }
        }
        fn sign(&self, data: &[u8], file: &str, version: &str) -> String {
            k2_root_proto::testsign::sign(&self.seed, self.id, data, &format!("timestamp:1\tfile:{file}\tversion:{version}"))
        }
    }

    /// A stand-in k5 program: an ELF head, the version mark and this
    /// build's brand mark.
    fn program(version: &str) -> Vec<u8> {
        branded(version, Some(k2_core::brand::BRAND_ID))
    }

    /// A stand-in k5 program with `brand`'s mark, or none.
    fn branded(version: &str, brand: Option<&str>) -> Vec<u8> {
        let mut b = b"\x7fELF\x02\x01\x01\0".to_vec();
        b.extend_from_slice(format!("K5_CLI_VERSION={version}\0").as_bytes());
        if let Some(id) = brand {
            b.extend_from_slice(&k2_brand::mark::test_mark(id));
        }
        b
    }

    struct Net {
        files: HashMap<String, Vec<u8>>,
        asked: RefCell<Vec<String>>,
    }

    impl Net {
        fn new(files: Vec<(String, Vec<u8>)>) -> Self {
            Net { files: files.into_iter().collect(), asked: RefCell::new(vec![]) }
        }
        fn fetch(&self, u: &str) -> Result<Vec<u8>, String> {
            self.asked.borrow_mut().push(u.to_string());
            self.files.get(u).cloned().ok_or_else(|| "http status 404 Not Found".to_string())
        }
    }

    fn daemon_url() -> String {
        format!("{BASE}/k2-daemon-linux-x86_64")
    }

    fn k5_url() -> String {
        format!("{BASE}/k5-cli-linux-x86_64")
    }

    #[test]
    fn the_first_version_is_install_daemon_shs() {
        let script = include_str!("../../../scripts/install-daemon.sh");
        let line = format!("K2_FIRST_K5_VERSION=\"{FIRST_K5_VERSION}\"");
        assert!(script.lines().any(|l| l == line), "scripts/install-daemon.sh has no line {line}");
    }

    #[test]
    fn the_k5_program_is_found_beside_the_daemon_in_its_release_folder() {
        assert_eq!(sibling_url(&daemon_url(), "k2-daemon-linux-x86_64", "k5-cli-linux-x86_64"), Some(k5_url()));
        assert_eq!(sibling_url("https://m/x-k2-daemon-linux-x86_64", "k2-daemon-linux-x86_64", "k5-cli-linux-x86_64"), None);
        assert_eq!(sibling_url("https://m/other", "k2-daemon-linux-x86_64", "k5-cli-linux-x86_64"), None);
        assert_eq!(asset_name("aarch64"), "k5-cli-linux-aarch64");
    }

    #[test]
    fn a_signed_program_of_the_target_version_is_staged() {
        let k = key("ok");
        let bin = program("0.46.19");
        let net = Net::new(vec![
            (k5_url(), bin.clone()),
            (format!("{}.sig2", k5_url()), k.sign(&bin, "k5-cli-linux-x86_64", "0.46.19").into_bytes()),
        ]);
        let d = tmp("ok");
        let out = stage(&d, "linux-x86_64", "0.46.19", &daemon_url(), &[k.trusted()], &|u| net.fetch(u));
        assert_eq!(out, Staged::Yes(d.join("k5-cli")));
        assert_eq!(std::fs::read(d.join("k5-cli")).unwrap(), bin);
        assert!(!d.join("k5-cli.part").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(d.join("k5-cli")).unwrap().permissions().mode() & 0o777, 0o755);
        }
        assert_eq!(out.json(), serde_json::json!({ "staged": true }));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Each refusal: nothing written, the reason in the job's field.
    #[test]
    fn a_program_that_does_not_verify_is_never_written() {
        let k = key("refuse");
        let other = key("other");
        let bin = program("0.46.19");
        let keys = [k.trusted()];
        let cases: Vec<(&str, Vec<u8>, String, &str)> = vec![
            ("another key", bin.clone(), other.sign(&bin, "k5-cli-linux-x86_64", "0.46.19"), "k5 program refused"),
            ("another file", bin.clone(), k.sign(&bin, "k2-daemon-linux-x86_64", "0.46.19"), "names file"),
            ("another version", bin.clone(), k.sign(&bin, "k5-cli-linux-x86_64", "0.46.18"), "for version"),
            ("other bytes", program("0.46.18"), k.sign(&bin, "k5-cli-linux-x86_64", "0.46.19"), "k5 program refused"),
            ("a stale version mark", program("0.46.18"), k.sign(&program("0.46.18"), "k5-cli-linux-x86_64", "0.46.19"), "version mark"),
        ];
        // 0.47.3: signed, the right version, but another brand's or no mark.
        let other = if k2_core::brand::BRAND_ID == "k5" { "k2" } else { "k5" };
        let foreign = branded("0.46.19", Some(other));
        let unmarked = branded("0.46.19", None);
        let other_brand = format!("built for brand {other}");
        let mut cases = cases;
        cases.push(("another brand", foreign.clone(), k.sign(&foreign, "k5-cli-linux-x86_64", "0.46.19"), other_brand.as_str()));
        cases.push(("no brand mark", unmarked.clone(), k.sign(&unmarked, "k5-cli-linux-x86_64", "0.46.19"), "carries no brand mark"));
        for (label, served, sig, want) in cases {
            let net = Net::new(vec![(k5_url(), served), (format!("{}.sig2", k5_url()), sig.into_bytes())]);
            let d = tmp("refuse");
            let out = stage(&d, "linux-x86_64", "0.46.19", &daemon_url(), &keys, &|u| net.fetch(u));
            match &out {
                Staged::No(why) => assert!(why.contains(want), "{label}: {why}"),
                other => panic!("{label}: staged {other:?}"),
            }
            assert!(!d.join("k5-cli").exists() && !d.join("k5-cli.part").exists(), "{label}: a refused build was written");
            assert_eq!(out.json()["staged"], false, "{label}");
        }
    }

    #[test]
    fn a_missing_program_or_signature_is_not_staged_and_says_where() {
        let k = key("missing");
        let bin = program("0.46.19");
        let none = Net::new(vec![]);
        let out = stage(&tmp("none"), "linux-x86_64", "0.46.19", &daemon_url(), &[k.trusted()], &|u| none.fetch(u));
        assert!(matches!(&out, Staged::No(w) if w.contains(&k5_url()) && w.contains("404")), "{out:?}");
        let unsigned = Net::new(vec![(k5_url(), bin)]);
        let d = tmp("unsigned");
        let out = stage(&d, "linux-x86_64", "0.46.19", &daemon_url(), &[k.trusted()], &|u| unsigned.fetch(u));
        assert!(matches!(&out, Staged::No(w) if w.contains(".sig2")), "{out:?}");
        assert!(!d.join("k5-cli").exists());
    }

    #[test]
    fn older_releases_and_other_platforms_carry_none_and_fetch_nothing() {
        let net = Net::new(vec![]);
        let k = key("old");
        let out = stage(&tmp("old"), "linux-x86_64", "0.46.16", &daemon_url(), &[k.trusted()], &|u| net.fetch(u));
        assert!(matches!(&out, Staged::NotThisRelease(w) if w.contains("0.46.17")), "{out:?}");
        let out = stage(&tmp("mac"), "macos-aarch64", "0.46.19", "https://x/k2-daemon-macos-aarch64", &[k.trusted()], &|u| net.fetch(u));
        assert!(matches!(out, Staged::NotThisRelease(_)), "{out:?}");
        assert!(net.asked.borrow().is_empty(), "fetched {:?}", net.asked.borrow());
    }

    #[test]
    fn install_beside_replaces_the_program_next_to_the_daemon() {
        let d = tmp("beside");
        std::fs::create_dir_all(d.join("bin")).unwrap();
        std::fs::create_dir_all(d.join("job")).unwrap();
        std::fs::write(d.join("bin/k2-daemon"), b"daemon").unwrap();
        std::fs::write(d.join("bin/k5-cli"), program("0.46.18")).unwrap();
        std::fs::write(d.join("job/k5-cli"), program("0.46.19")).unwrap();
        let at = install_beside(&d.join("job/k5-cli"), &d.join("bin/k2-daemon")).unwrap();
        assert_eq!(at, d.join("bin/k5-cli"));
        assert_eq!(std::fs::read(&at).unwrap(), program("0.46.19"));
        let left: Vec<_> = std::fs::read_dir(d.join("bin")).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left.len(), 2, "no temp file left: {left:?}");
        let err = install_beside(&d.join("job/missing"), &d.join("bin/k2-daemon")).unwrap_err();
        assert!(err.contains("job/missing"), "{err}");
        assert_eq!(std::fs::read(&at).unwrap(), program("0.46.19"), "a failure leaves the file");
        // 0.47.3: the staged file is checked again at install: another
        // brand's or no mark is never put in place, and no temp file stays.
        let other = if k2_core::brand::BRAND_ID == "k5" { "k2" } else { "k5" };
        for (staged, want) in [(branded("0.46.20", Some(other)), format!("built for brand {other}")), (branded("0.46.20", None), "carries no brand mark".to_string())] {
            std::fs::write(d.join("job/k5-cli"), &staged).unwrap();
            let err = install_beside(&d.join("job/k5-cli"), &d.join("bin/k2-daemon")).unwrap_err();
            assert!(err.starts_with("the staged k5 program refused: ") && err.contains(&want), "{err}");
            assert_eq!(std::fs::read(&at).unwrap(), program("0.46.19"), "a refused program never replaces the file");
            let left: Vec<_> = std::fs::read_dir(d.join("bin")).unwrap().map(|e| e.unwrap().file_name()).collect();
            assert_eq!(left.len(), 2, "no temp file left: {left:?}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
