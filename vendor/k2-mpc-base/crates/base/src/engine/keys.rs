//! A native document's keys (feature `native`): two values the host supplies per
//! document and keeps outside the kit's store (`docs/SESSIONS.md`, "Native documents: keys").

use crate::doc::EngineChoice;
use crate::StoreSecret;

/// A document's keys on the native engine: its equivocation-digest key and its
/// store secret (with the digest key, the input of the document's checkpoint MAC key; "the
/// store" in the engine's words and in `MPCE-E566` is one document's records).
///
/// - **Two independent 32-byte values:** neither is derived from the other.
/// - **Per document, for its whole life:** every generation of its records opens under the
///   same keys. Rotation isn't supported.
/// - **The host's:** it makes both from its own CSPRNG, keeps them together outside the kit's
///   store, never reuses them for another document, and passes them on every open. The kit
///   makes neither. A document whose keys are lost can't be opened.
///
/// `Debug` prints neither value (`NativeKeys { .. }`); nothing serialises it, and it can't be
/// cloned: it becomes the doc's [`EngineChoice`] ([`From`]).
pub struct NativeKeys {
    digest_key: [u8; 32],
    store_secret: StoreSecret,
}

impl NativeKeys {
    /// The keys from the host's two values.
    pub fn new(digest_key: [u8; 32], store_secret: [u8; 32]) -> NativeKeys {
        NativeKeys {
            digest_key,
            store_secret: StoreSecret::from_bytes(store_secret),
        }
    }
}

/// The label a native doc's generation-row key is derived under: its own, so the key is never
/// one the engine derives from the same value.
const GENS_KEY_LABEL: &[u8] = b"k2-mpc/native-gens/v1";

/// The key a native doc's generation row is sealed with (`store/native.rs`): HMAC-SHA-256 of
/// [`GENS_KEY_LABEL`] under the doc's digest key, the host's per-document secret. Derived on
/// each open; never stored.
pub(crate) fn native_gens_key(digest_key: &[u8; 32]) -> crate::store::GensKey {
    use hmac::Mac;
    let mut m = <hmac::Hmac<sha2::Sha256> as Mac>::new_from_slice(digest_key)
        .expect("HMAC takes a key of any length");
    m.update(GENS_KEY_LABEL);
    crate::store::GensKey(m.finalize().into_bytes().into())
}

impl NativeKeys {
    /// The key a doc's generation row is sealed with under these keys ([`native_gens_key`]).
    pub(crate) fn gens_key(&self) -> crate::store::GensKey {
        native_gens_key(&self.digest_key)
    }
}

impl std::fmt::Debug for NativeKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        #[cfg(test)]
        if tests::derived_debug() {
            // the plant: the layout a derived `Debug` prints
            return f
                .debug_struct("NativeKeys")
                .field("digest_key", &self.digest_key)
                .field("store_secret", &self.store_secret)
                .finish();
        }
        f.write_str("NativeKeys { .. }")
    }
}

impl From<NativeKeys> for EngineChoice {
    fn from(k: NativeKeys) -> EngineChoice {
        EngineChoice::Native {
            digest_key: k.digest_key,
            store_secret: k.store_secret,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        static DERIVED_DEBUG: Cell<bool> = const { Cell::new(false) };
    }

    /// Whether the plant `derived-debug` is on (this thread).
    pub(super) fn derived_debug() -> bool {
        DERIVED_DEBUG.with(Cell::get)
    }

    /// Run `f` with the plant `MPC_KEYS_PLANT` names (printed, since a job's record shows the
    /// variable's name, not its value); any other value is refused.
    fn under<R>(f: impl FnOnce() -> R) -> R {
        let v = std::env::var("MPC_KEYS_PLANT");
        println!("MPC_KEYS_PLANT={}", v.as_deref().unwrap_or("(unset)"));
        let on = match v.as_deref() {
            Ok("derived-debug") => true,
            Ok(other) => unreachable!("MPC_KEYS_PLANT={other}: no such plant"),
            Err(_) => false,
        };
        DERIVED_DEBUG.with(|c| c.set(on));
        let r = f();
        DERIVED_DEBUG.with(|c| c.set(false));
        r
    }

    /// Neither value reaches `Debug`, in any spelling: decimal, hex, or a byte list.
    /// `MPC_KEYS_PLANT=derived-debug` (a derived `Debug`) fails at the layout assert.
    #[test]
    fn native_keys_debug_prints_neither() {
        under(|| {
            let keys = NativeKeys::new([0xD7; 32], [0xC3; 32]);
            let printed = format!("{keys:?}");
            assert_eq!(printed, "NativeKeys { .. }", "the layout");
            let pretty = format!("{keys:#?}");
            for p in [&printed, &pretty] {
                for needle in ["215", "d7", "D7", "195", "c3", "C3", "["] {
                    assert!(!p.contains(needle), "{needle} in {p}");
                }
            }
        });
    }

    /// The files under `root` that make a `NativeKeys` or a `StoreSecret` outside test code: every
    /// `.rs` file but `keys.rs`, a test file (its name holds `test`) and a test module's own
    /// modules (any file under a directory named `*_tests`), each with its `mod tests` left out.
    fn minted_in(root: &std::path::Path) -> Vec<String> {
        let mut found = Vec::new();
        let mut dirs = vec![root.to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if path.is_dir() {
                    if !name.ends_with("_tests") {
                        dirs.push(path);
                    }
                    continue;
                }
                if !name.ends_with(".rs") || name.contains("test") || name == "keys.rs" {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let code = text.split("#[cfg(test)]\nmod tests").next().unwrap();
                for needle in [
                    concat!("NativeKeys::", "new("),
                    concat!("StoreSecret::", "from_bytes("),
                ] {
                    if code.contains(needle) {
                        let rel = path.strip_prefix(root).unwrap_or(&path);
                        found.push(format!("{}: {needle}", rel.display()));
                    }
                }
            }
        }
        found.sort();
        found
    }

    /// The plant: a planted tree's product file that makes keys each way is found, once per way,
    /// and the same calls in a test file and in a test module's own module are not.
    #[test]
    fn planted_key_mints_are_found() {
        let id = std::process::id();
        let root = std::env::temp_dir().join(format!("k2mb-keys-plant-{id}"));
        let _ = std::fs::remove_dir_all(&root);
        let call = concat!(
            "let k = NativeKeys::",
            "new(a, b);\nlet s = StoreSecret::",
            "from_bytes(c);\n"
        );
        for p in [
            "store/product.rs",
            "store/thing_tests.rs",
            "store/thing_tests/child.rs",
        ] {
            let path = root.join(p);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, call).unwrap();
        }
        let found = minted_in(&root);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            found,
            [
                concat!("store/product.rs: NativeKeys::", "new("),
                concat!("store/product.rs: StoreSecret::", "from_bytes("),
            ],
            "row: only the product file is found"
        );
    }

    /// The source the keys live in derives nothing and names no serialiser; the kit's normal
    /// dependencies have no serialiser and no RNG (`rand` is a dev-dependency only); and no
    /// kit code outside this file and test code makes a `NativeKeys` or a `StoreSecret`: the
    /// kit mints neither, it takes the host's.
    #[test]
    fn native_keys_has_no_serialize_and_the_kit_mints_none() {
        let src = include_str!("keys.rs");
        let body = &src[..src
            .find("#[cfg(test)]\nmod tests")
            .expect("the test module")];
        for needle in [
            concat!("Ser", "ialize"),
            concat!("ser", "de"),
            concat!("#[der", "ive"),
        ] {
            assert!(!body.contains(needle), "{needle} in keys.rs");
        }
        let manifest = include_str!("../../Cargo.toml");
        let deps = manifest
            .split("\n[dependencies]\n")
            .nth(1)
            .expect("[dependencies]")
            .split("\n[")
            .next()
            .unwrap();
        for line in deps.lines().map(str::trim) {
            if line.starts_with('#') {
                continue;
            }
            for dep in [concat!("ser", "de"), "rand", "getrandom"] {
                assert!(
                    !line.starts_with(dep),
                    "{dep} is a normal dependency: {line}"
                );
            }
        }
        // every kit source file, its test code left out
        let found = minted_in(std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src"
        )));
        assert!(found.is_empty(), "the kit makes keys: {found:?}");
    }

    /// The keys become the doc's engine choice whole.
    #[test]
    fn native_keys_become_the_engine_choice() {
        let choice = EngineChoice::from(NativeKeys::new([7; 32], [9; 32]));
        assert!(matches!(
            choice,
            EngineChoice::Native {
                digest_key: [7, ..],
                ..
            }
        ));
    }
}
