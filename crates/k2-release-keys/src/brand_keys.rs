//! Which update keys a build compiles in, from the brand file's `[update]`
//! table (`brand/<id>/brand.toml`). `build.rs` uses this module (`#[path]`),
//! and so do this crate's tests.
//!
//! - Our brands (`k2` and `k5` in this repo's own `brand/<id>`: the one
//!   rule, crates/k2-brand/src/ours.rs) ship K2's own keys: the list the
//!   update-key ceremony writes between the `UPDATER_KEYS` markers in
//!   `lib.rs`. Their `[update]` must equal that list exactly (role, key id,
//!   key, in order); the build then compiles the ceremony's list as it is.
//! - Any other brand ships its own keys, compiled from its `[update]`. It
//!   may not carry one of K2's keys, nor the retired U1, by key id or by key.
//!   A copy of brand/k2 in another folder is another brand.
//!
//! Every refusal names the file and the field.

use base64::Engine as _;

/// Which brand is ours: crates/k2-brand's rule, the same file.
#[path = "../../k2-brand/src/ours.rs"]
pub mod ours;

/// Filesystem-first K2_BRAND_DIR resolution and rerun-watch normalization,
/// shared with crates/k2-brand and src-tauri.
#[path = "../../k2-brand/src/brand_path.rs"]
pub mod brand_path;

/// The ids of the brands that ship K2's own update keys (when ours).
/// k5-preview is ours: it signs no update files (no feed), but its daemon
/// trusts the Sew pins through them.
pub const OWN_KEY_BRANDS: &[&str] = ours::OUR_IDS;

/// [`OWN_KEY_BRANDS`] as a sentence: "k2, k5 and k5-preview".
pub fn own_brands_text() -> String {
    match OWN_KEY_BRANDS.split_last() {
        Some((last, [])) => last.to_string(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// One update key, as the brand file or the ceremony's list spells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub role: String,
    pub key_id: String,
    pub pubkey: String,
}

/// What a build compiles in.
#[derive(Debug, PartialEq, Eq)]
pub enum Choice {
    /// K2's own keys: the ceremony's list in `lib.rs`, unchanged.
    Own,
    /// The brand's own keys, from its brand file.
    Brand(Vec<Key>),
}

/// minisign's key id of a public key line: "Ed", the 8 id bytes as a
/// little-endian u64 (16 upper hex), the 32 key bytes.
pub fn key_id_of(line: &str) -> Option<String> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(line)
        .ok()?;
    if raw.len() != 42 || &raw[0..2] != b"Ed" {
        return None;
    }
    let mut id = [0u8; 8];
    id.copy_from_slice(&raw[2..10]);
    Some(format!("{:016X}", u64::from_le_bytes(id)))
}

/// The value of `name: "..."` at or after `from` in `s`, and where it ends.
fn quoted_after(s: &str, from: usize, name: &str) -> Option<(String, usize)> {
    let at = from + s[from..].find(&format!("{name}: \""))? + name.len() + 3;
    let end = at + s[at..].find('"')?;
    Some((s[at..end].to_string(), end))
}

/// K2's own keys (the ceremony's `UPDATER_KEYS` block in `lib.rs`) and the
/// retired key U1 (`LEGACY_UPDATER_KEY_ID` / `_B64`).
pub fn own_keys(lib_rs: &str) -> Result<(Vec<Key>, Key), String> {
    let a = lib_rs
        .find("// BEGIN UPDATER_KEYS")
        .ok_or("lib.rs: no // BEGIN UPDATER_KEYS")?;
    let b = lib_rs
        .find("// END UPDATER_KEYS")
        .ok_or("lib.rs: no // END UPDATER_KEYS")?;
    let block = &lib_rs[a..b];
    let mut keys = Vec::new();
    let mut pos = 0;
    while let Some((role, end)) = quoted_after(block, pos, "role") {
        let (key_id, end) =
            quoted_after(block, end, "key_id").ok_or("lib.rs: a key with no key_id")?;
        let (pubkey, end) = quoted_after(block, end, "public_key_b64")
            .ok_or("lib.rs: a key with no public_key_b64")?;
        keys.push(Key {
            role,
            key_id,
            pubkey,
        });
        pos = end;
    }
    let konst = |name: &str| -> Result<String, String> {
        let p = format!("pub const {name}: &str = \"");
        let at = lib_rs
            .find(&p)
            .ok_or_else(|| format!("lib.rs: no {name}"))?
            + p.len();
        let end = at
            + lib_rs[at..]
                .find('"')
                .ok_or_else(|| format!("lib.rs: {name} is not closed"))?;
        Ok(lib_rs[at..end].to_string())
    };
    let retired = Key {
        role: "retired".into(),
        key_id: konst("LEGACY_UPDATER_KEY_ID")?,
        pubkey: konst("LEGACY_UPDATER_KEY_B64")?,
    };
    Ok((keys, retired))
}

/// The brand id and the `[update]` keys of a brand file, checked: each key
/// a minisign key line whose id is its `key_id`, roles primary or backup,
/// a primary first, no key twice.
pub fn brand_keys(text: &str) -> Result<(String, Vec<Key>), String> {
    let doc: toml::Table = toml::from_str(text).map_err(|e| format!("not valid TOML: {e}"))?;
    let id = match doc.get("id") {
        Some(toml::Value::String(s)) if !s.is_empty() => s.clone(),
        _ => return Err("id is missing or not a string".into()),
    };
    let update = match doc.get("update") {
        Some(toml::Value::Table(t)) => t,
        Some(_) => return Err("[update] must be a table".into()),
        None => return Err("[update] is missing; a build needs its own update keys".into()),
    };
    if let Some(k) = update.keys().find(|k| k.as_str() != "keys") {
        return Err(format!(
            "[update] holds a key it does not know: {k} (it knows keys)"
        ));
    }
    let items = match update.get("keys") {
        Some(toml::Value::Array(a)) if !a.is_empty() => a,
        _ => {
            return Err(
                "update.keys must be a list of { role, key_id, pubkey } tables, at least one"
                    .into(),
            )
        }
    };
    let mut keys: Vec<Key> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let f = format!("update.keys[{i}]");
        let toml::Value::Table(t) = item else {
            return Err(format!("{f} must be a table"));
        };
        if let Some(k) = t
            .keys()
            .find(|k| !["role", "key_id", "pubkey"].contains(&k.as_str()))
        {
            return Err(format!(
                "{f} holds a key it does not know: {k} (it knows role, key_id, pubkey)"
            ));
        }
        let field = |name: &str| match t.get(name) {
            Some(toml::Value::String(s)) if !s.is_empty() => Ok(s.clone()),
            _ => Err(format!("{f}.{name} is missing or not a string")),
        };
        let key = Key {
            role: field("role")?,
            key_id: field("key_id")?,
            pubkey: field("pubkey")?,
        };
        if key.role != "primary" && key.role != "backup" {
            return Err(format!("{f}.role {:?} must be primary or backup", key.role));
        }
        match key_id_of(&key.pubkey) {
            None => return Err(format!("{f}.pubkey is not a minisign public key line")),
            Some(id) if id != key.key_id => {
                return Err(format!(
                    "{f}.key_id {:?} is not the pubkey's key id ({id})",
                    key.key_id
                ))
            }
            Some(_) => {}
        }
        if keys.iter().any(|k| k.key_id == key.key_id) {
            return Err(format!("update.keys lists {} twice", key.key_id));
        }
        keys.push(key);
    }
    if keys[0].role != "primary" {
        return Err("update.keys must start with a primary key".into());
    }
    Ok((id, keys))
}

/// The file-name form of the brand's product name (`[names] product`):
/// the app update this build installs is `<stem>.app.tar.gz` (macOS) or
/// `<stem>_<version>_x64-setup.exe` (Windows). A space becomes "." (what
/// GitHub does to an uploaded file's name; `scripts/lib/release-names.sh`
/// makes the release's files the same way); anything else outside
/// `[A-Za-z0-9._-]` is refused. Brand k2: "K2".
pub fn app_stem(text: &str) -> Result<String, String> {
    let doc: toml::Table = toml::from_str(text).map_err(|e| format!("not valid TOML: {e}"))?;
    let named = match doc.get("names").and_then(|n| n.get("product")) {
        Some(toml::Value::String(s)) if !s.is_empty() => s.clone(),
        _ => return Err("names.product is missing or not a string".into()),
    };
    let stem = named.replace(' ', ".");
    let ok_first = stem.chars().next().is_some_and(|c| c.is_ascii_alphanumeric());
    if !ok_first || !stem.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
        return Err(format!(
            "names.product {named:?} can't name a release file: letters, digits, '.', '_', '-' and spaces only"
        ));
    }
    Ok(stem)
}

/// What this brand's build compiles in, or why it may not be built. `ours`
/// is [`ours::is_ours`] for the brand's id and folder.
pub fn choose(
    id: &str,
    ours: bool,
    keys: Vec<Key>,
    own: &[Key],
    retired: &Key,
) -> Result<Choice, String> {
    if ours {
        if keys.as_slice() == own {
            return Ok(Choice::Own);
        }
        return Err(format!(
            "brand {id} must carry exactly the ceremony's update keys (UPDATER_KEYS in crates/k2-release-keys/src/lib.rs, in order)"
        ));
    }
    for k in &keys {
        for o in own.iter().chain(std::iter::once(retired)) {
            if k.key_id == o.key_id || k.pubkey == o.pubkey {
                return Err(format!(
                    "brand {id} carries the ceremony's update key {}; only {} may ship it",
                    o.key_id,
                    own_brands_text()
                ));
            }
        }
    }
    Ok(Choice::Brand(keys))
}

/// The Rust `include!`d for a brand's own keys.
pub fn render(id: &str, from: &str, keys: &[Key]) -> String {
    let mut s = format!(
        "// Generated by crates/k2-release-keys/build.rs from {from}. Do not edit.\n\
         /// The update keys every verifier in this build trusts: brand `{id}`'s\n\
         /// `[update]` keys.\n\
         pub const UPDATER_KEYS: &[TrustedKey] = &[\n"
    );
    for k in keys {
        s.push_str(&format!(
            "    TrustedKey {{\n        role: {:?},\n        key_id: {:?},\n        public_key_b64: {:?},\n    }},\n",
            k.role, k.key_id, k.pubkey
        ));
    }
    s.push_str("];\n");
    s
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::path::Path;

    fn repo(rel: &str) -> String {
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(rel);
        std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
    }

    fn own() -> (Vec<Key>, Key) {
        own_keys(&repo("crates/k2-release-keys/src/lib.rs")).expect("the ceremony's block")
    }

    /// brand/xy's file with its `[update]` table swapped for one key.
    fn xy_with(key: &Key) -> String {
        let xy = repo("brand/xy/brand.toml");
        let at = xy
            .find("\n[update]\n")
            .expect("brand/xy has an [update] table")
            + 1;
        let rest = &xy[at..];
        let end = rest
            .find("\n]\n")
            .expect("brand/xy's keys list ends with ]")
            + 3;
        format!(
            "{}[update]\nkeys = [\n    {{ role = \"primary\", key_id = \"{}\", pubkey = \"{}\" }},\n]\n{}",
            &xy[..at],
            key.key_id,
            key.pubkey,
            &rest[end..]
        )
    }

    /// The brand file this build compiled its keys from (build.rs names it).
    pub(crate) fn this_brand() -> String {
        let p = env!("K2_UPDATE_KEYS_BRAND_FILE");
        std::fs::read_to_string(p).unwrap_or_else(|e| panic!("read {p}: {e}"))
    }

    #[test]
    fn the_compiled_keys_are_the_brand_files() {
        let (id, mine) = brand_keys(&this_brand()).expect("this build's brand file");
        let compiled: Vec<Key> = crate::UPDATER_KEYS
            .iter()
            .map(|k| Key {
                role: k.role.into(),
                key_id: k.key_id.into(),
                pubkey: k.public_key_b64.into(),
            })
            .collect();
        assert_eq!(compiled, mine, "brand {id}");
        let (_, retired) = own();
        assert_eq!(retired.key_id, crate::LEGACY_UPDATER_KEY_ID);
        assert_eq!(retired.pubkey, crate::LEGACY_UPDATER_KEY_B64);
        assert!(!compiled
            .iter()
            .any(|k| k.key_id == retired.key_id || k.pubkey == retired.pubkey));
    }

    #[test]
    fn brand_k2_and_k5_carry_exactly_the_ceremony_keys() {
        let (keys, retired) = own();
        assert!(!keys.is_empty());
        for b in ["brand/k2/brand.toml", "brand/k5/brand.toml", "brand/k5-preview/brand.toml"] {
            let (id, mine) = brand_keys(&repo(b)).unwrap_or_else(|e| panic!("{b}: {e}"));
            assert_eq!(mine, keys, "{b}");
            assert_eq!(
                choose(&id, true, mine, &keys, &retired),
                Ok(Choice::Own),
                "{b}"
            );
        }
    }

    #[test]
    fn the_app_stem_is_the_product_as_a_file_name() {
        assert_eq!(app_stem(&repo("brand/k2/brand.toml")).as_deref(), Ok("K2"));
        assert_eq!(app_stem(&repo("brand/k5/brand.toml")).as_deref(), Ok("K5"));
        assert_eq!(app_stem(&repo("brand/xy/brand.toml")).as_deref(), Ok("Globex.Desk"));
        // What build.rs compiled in is this build's brand file's.
        assert_eq!(app_stem(&this_brand()).as_deref(), Ok(crate::APP_STEM));
        let k5 = repo("brand/k5/brand.toml");
        for bad in ["K5/x", ".K5", "K5é", "K5:x"] {
            let text = k5.replace("product = \"K5\"", &format!("product = {bad:?}"));
            assert!(text.contains(&format!("product = {bad:?}")), "the edit applied: {bad}");
            let e = app_stem(&text).expect_err(bad);
            assert!(e.contains("can't name a release file"), "{bad}: {e}");
        }
        let e = app_stem("id = \"k9\"\n").expect_err("no [names]");
        assert!(e.contains("names.product is missing"), "{e}");
    }

    #[test]
    fn brand_xy_builds_with_its_own_placeholder_key() {
        let (keys, retired) = own();
        let (id, mine) = brand_keys(&repo("brand/xy/brand.toml")).expect("brand/xy");
        assert_eq!(id, "xy");
        let Ok(Choice::Brand(got)) = choose(&id, false, mine.clone(), &keys, &retired) else {
            panic!("brand/xy must build with its own keys");
        };
        assert_eq!(got, mine);
        let text = render(&id, "brand/xy/brand.toml", &got);
        assert!(
            text.contains(&format!("key_id: {:?}", got[0].key_id)),
            "{text}"
        );
        assert!(!keys.iter().any(|k| text.contains(&k.pubkey)), "{text}");
    }

    #[test]
    fn brand_xy_given_our_key_on_purpose_is_refused() {
        let (keys, retired) = own();
        for ours in keys.iter().chain(std::iter::once(&retired)) {
            let (id, mine) = brand_keys(&xy_with(ours)).expect("still a well-formed brand file");
            let e = choose(&id, false, mine, &keys, &retired).expect_err("our key in brand xy");
            assert!(
                e.contains(&format!(
                    "carries the ceremony's update key {}",
                    ours.key_id
                )),
                "{e}"
            );
        }
    }

    #[test]
    fn a_k2_brand_with_another_key_is_refused() {
        let (keys, retired) = own();
        let (_, xy) = brand_keys(&repo("brand/xy/brand.toml")).expect("brand/xy");
        let e = choose("k2", true, xy, &keys, &retired).expect_err("k2 with xy's key");
        assert!(
            e.contains("brand k2 must carry exactly the ceremony's update keys"),
            "{e}"
        );
        let mut fewer = keys.clone();
        fewer.pop();
        assert!(
            choose("k5", true, fewer, &keys, &retired).is_err(),
            "k5 without the backup key"
        );
    }

    /// Ours is k2 or k5 in this repo's own brand/<id>: a copy of brand/k2
    /// in a folder named k2 outside the repo's brand/ is not ours, so it
    /// may not ship our keys.
    #[test]
    fn a_copy_of_brand_k2_elsewhere_is_not_ours_and_may_not_ship_our_keys() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert!(ours::is_ours("k2", &root.join("brand/k2"), &root));
        assert!(ours::is_ours("k5", &root.join("brand/k5"), &root));
        assert!(!ours::is_ours("xy", &root.join("brand/xy"), &root));
        let dir = std::env::temp_dir()
            .join(format!("k2-release-keys-test-{}", std::process::id()))
            .join("brand")
            .join("k2");
        std::fs::create_dir_all(&dir).expect("make a folder named k2");
        let text = repo("brand/k2/brand.toml");
        std::fs::write(dir.join("brand.toml"), &text).expect("write the copy");
        let (id, mine) = brand_keys(&text).expect("the copy's keys");
        assert_eq!(id, "k2");
        let copy_ours = ours::is_ours(&id, &dir, &root);
        let _ = std::fs::remove_dir_all(
            dir.parent()
                .and_then(Path::parent)
                .expect("the test folder"),
        );
        assert!(
            !copy_ours,
            "a folder named k2 outside the repo's brand/ is not ours"
        );
        let (keys, retired) = own();
        let e = choose(&id, copy_ours, mine, &keys, &retired).expect_err("our keys in a copy");
        assert!(
            e.contains(&format!(
                "brand k2 carries the ceremony's update key {}",
                keys[0].key_id
            )),
            "{e}"
        );
    }

    #[test]
    fn a_bad_update_table_is_refused_with_its_field() {
        let xy = repo("brand/xy/brand.toml");
        let (_, mine) = brand_keys(&xy).expect("brand/xy");
        let k = &mine[0];
        for (text, want) in [
            (
                xy.replace(&k.pubkey, "RWQnotakey"),
                "update.keys[0].pubkey is not a minisign public key line",
            ),
            (
                xy.replace(&k.key_id, "0000000000000000"),
                "is not the pubkey's key id",
            ),
            (
                xy.replace("role = \"primary\"", "role = \"spare\""),
                "must be primary or backup",
            ),
            (
                xy[..xy.find("\n[update]\n").expect("table") + 1].to_string(),
                "[update] is missing",
            ),
        ] {
            let e = brand_keys(&text).expect_err(want);
            assert!(e.contains(want), "{e}");
        }
    }

    #[test]
    fn normal_brand_selectors_watch_only_manifest_relative_file_and_reject_missing_leaf() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = manifest.parent().and_then(Path::parent).expect("workspace root");

        let k5 = brand_path::resolve_brand_dir(Some(std::ffi::OsStr::new("brand/k5")), root)
            .expect("brand/k5 resolves");
        assert!(
            !brand_path::selector_traverses_symlink(
                Some(std::ffi::OsStr::new("brand/k5")),
                &k5,
                root
            ),
            "normal brand/k5 must not trigger symlink force-reeval"
        );
        let watches = brand_path::brand_watch_paths(
            Some(std::ffi::OsStr::new("brand/k5")),
            &k5,
            &k5.join("brand.toml"),
            manifest,
            root,
        );
        assert_eq!(
            watches,
            vec![Path::new("..").join("..").join("brand").join("k5").join("brand.toml")]
        );

        let missing = root.join("brand/nonexistent-brand");
        let err = brand_path::resolve_brand_dir(Some(missing.as_os_str()), root)
            .expect_err("missing leaf brand folder must fail loudly");
        assert!(err.contains("K2_BRAND_DIR"), "{err}");
    }

    // On Windows, GetFullPathNameW collapses `no-such-link\..` lexically before
    // touching disk; the missing-intermediate-parent check is Unix-specific.
    #[cfg(unix)]
    #[test]
    fn missing_parent_component_is_refused_and_never_selects_our_keys() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let missing = root.join("brand/no-such-link/../k5");
        let err = brand_path::resolve_brand_dir(Some(missing.as_os_str()), &root)
            .expect_err("missing component must fail loudly");
        assert!(err.contains("K2_BRAND_DIR"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn symlink_parent_resolves_to_partner_dir_and_never_selects_our_updater_keys() {
        struct CleanDir(std::path::PathBuf);
        impl Drop for CleanDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let base = std::env::temp_dir().join(format!(
            "k2-release-keys-symlink-parent-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let _clean = CleanDir(base.clone());

        let fake_repo = base.join("repo");
        let fake_manifest = fake_repo.join("crates/k2-release-keys");
        let partners = base.join("partners");
        std::fs::create_dir_all(fake_repo.join("brand/k5")).expect("in-repo k5");
        std::fs::create_dir_all(&fake_manifest).expect("fake manifest");
        std::fs::create_dir_all(partners.join("current")).expect("partner current");
        std::fs::create_dir_all(partners.join("k5")).expect("partner k5");
        let k5_toml = repo("brand/k5/brand.toml");
        std::fs::write(fake_repo.join("brand/k5/brand.toml"), &k5_toml).expect("in-repo toml");
        std::fs::write(partners.join("k5/brand.toml"), &k5_toml).expect("partner toml");

        std::os::unix::fs::symlink(partners.join("current"), fake_repo.join("brand/link"))
            .expect("symlink parent");

        let raw = fake_repo.join("brand/link/../k5");
        let resolved = brand_path::resolve_brand_dir(Some(raw.as_os_str()), &fake_repo)
            .expect("resolve via symlink parent");
        let want_partner = partners.join("k5").canonicalize().expect("canon partner");
        assert_eq!(resolved, want_partner);

        // Because resolved points at the external partner folder rather than
        // `<repo>/brand/k5`, `is_ours` is false and our ceremony keys are refused.
        let (id, mine) = brand_keys(&k5_toml).expect("parse k5 keys");
        let is_ours = ours::is_ours(&id, &resolved, &fake_repo);
        assert!(!is_ours, "symlink-parent target outside repo must not be ours");
        let (own_keys, retired) = own();
        let err = choose(&id, is_ours, mine, &own_keys, &retired)
            .expect_err("external brand carrying ceremony keys must be refused");
        assert!(err.contains("carries the ceremony's update key"), "{err}");

        let watch = brand_path::rerun_if_changed_path(
            &resolved.join("brand.toml"),
            &fake_manifest,
            &fake_repo,
        );
        assert_eq!(watch, want_partner.join("brand.toml"));

        let watches = brand_path::brand_watch_paths(
            Some(raw.as_os_str()),
            &resolved,
            &resolved.join("brand.toml"),
            &fake_manifest,
            &fake_repo,
        );
        assert!(
            watches.contains(&std::path::PathBuf::from(
                brand_path::SYMLINK_FORCE_REEVAL_WATCH
            )),
            "symlink-parent selector must emit force-reeval watch: {watches:?}"
        );
    }
}
