//! Skill-layer management (Phase 2 Unit 6).
//!
//! "Skill layers" are user-authored markdown fragments that augment
//! K2's built-in agent prompts. They live under
//! `~/.k2/templates/<tier>/<filename>.md` where `<tier>` is one of
//! `manager`, `agent-template`, or `custom-agent`.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillLayer {
    pub filename: String,
    pub title: String,
    pub preview: String,
    pub path: String,
}

fn layers_dir(tier: &str) -> Result<PathBuf, String> {
    let valid = ["manager", "agent-template", "custom-agent"];
    if !valid.contains(&tier) {
        return Err(format!("Invalid tier: {}. Must be one of: {:?}", tier, valid));
    }
    let dir = crate::paths::k2_home_opt()
        .ok_or("No home directory")?
        .join("templates")
        .join(tier);
    let _ = fs::create_dir_all(&dir);
    Ok(dir)
}

fn filename_to_title(filename: &str) -> String {
    let name = filename.trim_end_matches(".md").replace('-', " ");
    name.split_whitespace()
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().to_string() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn list(tier: &str) -> Result<Vec<SkillLayer>, String> {
    let dir = layers_dir(tier)?;
    let mut layers = Vec::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().map_or(false, |ext| ext == "md") {
                let filename = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                let content = fs::read_to_string(&path).unwrap_or_default();
                let preview = content
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("")
                    .chars()
                    .take(80)
                    .collect::<String>();
                layers.push(SkillLayer {
                    title: filename_to_title(&filename),
                    filename,
                    preview,
                    path: path.to_string_lossy().to_string(),
                });
            }
        }
    }
    layers.sort_by(|a, b| a.filename.cmp(&b.filename));
    Ok(layers)
}

pub fn create(tier: &str, name: &str) -> Result<SkillLayer, String> {
    let dir = layers_dir(tier)?;
    let filename = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect::<String>();
    let filename = format!("{}.md", filename.trim_matches('-'));
    let path = dir.join(&filename);
    if path.exists() {
        return Err(format!("Layer '{}' already exists", filename));
    }
    fs::write(&path, "").map_err(|e| format!("Failed to create layer: {}", e))?;
    Ok(SkillLayer {
        title: filename_to_title(&filename),
        filename,
        preview: String::new(),
        path: path.to_string_lossy().to_string(),
    })
}

/// The layer file `filename` names in `dir`: one plain `.md` file name
/// (letters, digits, `.`, `-`, `_`; never a path or a hidden name), and,
/// links followed, still a file of that folder. Anything else is refused.
fn layer_path(dir: &std::path::Path, filename: &str) -> Result<PathBuf, String> {
    let plain = !filename.is_empty()
        && !filename.starts_with('.')
        && filename.ends_with(".md")
        && filename.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if !plain {
        return Err(format!("'{filename}' isn't a layer file name"));
    }
    let path = dir.join(filename);
    if let Ok(real) = dunce::canonicalize(&path) {
        let home = dunce::canonicalize(dir).map_err(|e| format!("Failed to read layers folder: {e}"))?;
        if real.parent() != Some(home.as_path()) {
            return Err(format!("'{filename}' isn't a layer file name"));
        }
    }
    Ok(path)
}

pub fn delete(tier: &str, filename: &str) -> Result<(), String> {
    let dir = layers_dir(tier)?;
    let path = layer_path(&dir, filename)?;
    if !path.exists() {
        return Err(format!("Layer '{}' not found", filename));
    }
    // Route to Trash — skill layers are user-authored content that's
    // worth a recovery path on accidental delete.
    crate::safe_delete::trash(&path).map_err(|e| format!("Failed to delete layer: {}", e))
}

pub fn get_content(tier: &str, filename: &str) -> Result<String, String> {
    let dir = layers_dir(tier)?;
    let path = layer_path(&dir, filename)?;
    fs::read_to_string(&path).map_err(|e| format!("Failed to read layer: {}", e))
}

#[cfg(test)]
mod tests {
    //! Tests for the Phase 2 Unit 6 skill_layers module.
    //!
    //! `layers_dir()` hardcodes `crate::paths::home_dir().join(".k2/templates/<tier>)`,
    //! so we install a fresh HOME for each test via a HomeGuard over
    //! `test_env::TempHome` (which holds the ONE crate-wide env lock).
    //!
    //! NOTE: `delete()` routes through `safe_delete::trash`, which on
    //! macOS shells out to AppleScript/Finder and can trigger Touch ID
    //! prompts that hang `cargo test`. Per the
    //! `feedback_recycle_bin_tests` memory we **skip** the trash path
    //! and document the gap below.
    use super::*;
    use std::path::Path;

    /// Fresh temp HOME for the life of the guard; restores HOME and
    /// removes the dir on drop (even on panic).
    struct HomeGuard {
        _home: crate::test_env::TempHome,
    }

    impl HomeGuard {
        fn new() -> Self {
            Self { _home: crate::test_env::TempHome::new() }
        }
    }

    // Share the ONE process-wide env lock (`themes::HOME_LOCK` is the
    // shared `test_env` lock) so two HOME-mutating tests can't race
    // when modules run in parallel under cargo's default threading.
    use crate::themes::HOME_LOCK as TEST_LOCK;

    #[test]
    fn list_rejects_invalid_tier() {
        let _g = TEST_LOCK.lock();
        let _h = HomeGuard::new();
        let err = list("not-a-real-tier").expect_err("invalid tier must fail");
        assert!(err.contains("Invalid tier"), "got: {err}");
    }

    #[test]
    fn list_returns_empty_for_fresh_home() {
        let _g = TEST_LOCK.lock();
        let _h = HomeGuard::new();
        for tier in ["manager", "agent-template", "custom-agent"] {
            let layers = list(tier).expect("list");
            assert!(layers.is_empty(), "{tier} should start empty: {layers:?}");
        }
    }

    #[test]
    fn create_writes_file_with_sanitized_filename() {
        let _g = TEST_LOCK.lock();
        let _h = HomeGuard::new();
        let layer = create("manager", "My Custom Layer!").expect("create");
        // Non-alphanumeric chars (incl. trailing '!') get hyphenated;
        // outer hyphens trimmed by `trim_matches('-')`.
        assert_eq!(layer.filename, "my-custom-layer.md");
        assert!(Path::new(&layer.path).exists());
        // Title casing reverses the hyphen-to-space transform and
        // strips the .md extension.
        assert_eq!(layer.title, "My Custom Layer");
    }

    #[test]
    fn create_rejects_duplicate_filename() {
        let _g = TEST_LOCK.lock();
        let _h = HomeGuard::new();
        let _first = create("agent-template", "alpha").expect("create 1");
        let err = create("agent-template", "alpha").expect_err("dup must fail");
        assert!(err.contains("already exists"), "got: {err}");
    }

    #[test]
    fn list_returns_created_layers_sorted_by_filename() {
        let _g = TEST_LOCK.lock();
        let _h = HomeGuard::new();
        let _ = create("custom-agent", "zeta").expect("z");
        let _ = create("custom-agent", "alpha").expect("a");
        let _ = create("custom-agent", "mu").expect("m");
        let layers = list("custom-agent").expect("list");
        let names: Vec<&str> = layers.iter().map(|l| l.filename.as_str()).collect();
        assert_eq!(names, vec!["alpha.md", "mu.md", "zeta.md"]);
    }

    #[test]
    fn get_content_round_trips_with_filesystem_write() {
        let _g = TEST_LOCK.lock();
        let _h = HomeGuard::new();
        let layer = create("manager", "round-trip").expect("create");
        // create writes an empty file — overwrite with real content
        // via the public surface (fs::write inside the same dir).
        fs::write(&layer.path, "# Heading\nbody line\n").expect("seed");
        let got = get_content("manager", &layer.filename).expect("get_content");
        assert_eq!(got, "# Heading\nbody line\n");
    }

    #[test]
    fn get_content_missing_file_surfaces_error() {
        let _g = TEST_LOCK.lock();
        let _h = HomeGuard::new();
        let err = get_content("manager", "does-not-exist.md").expect_err("must fail");
        assert!(err.contains("Failed to read layer"), "got: {err}");
    }

    /// 0.46.20: a layer name is one plain `.md` file of its folder; a path,
    /// a climb out or a link that leads out is refused (read and delete;
    /// a refused delete never reaches the Trash).
    #[test]
    fn layer_names_stay_in_their_folder() {
        let _g = TEST_LOCK.lock();
        let _h = HomeGuard::new();
        let home = crate::paths::home_dir().expect("home");
        fs::write(home.join(".zshrc"), "rc").expect("rc");
        let layer = create("manager", "kept").expect("create");
        fs::write(&layer.path, "body").expect("seed");
        assert_eq!(get_content("manager", &layer.filename).expect("own layer"), "body");
        let climb = std::path::Path::new("..").join("..").join("..").join(".zshrc");
        let abs = home.join(".zshrc");
        for bad in [climb.to_str().expect("utf8"), abs.to_str().expect("utf8"), ".hidden.md", "notes.txt", ""] {
            let err = get_content("manager", bad).expect_err("refused");
            assert!(err.contains("isn't a layer file name"), "{bad}: {err}");
            let err = delete("manager", bad).expect_err("refused");
            assert!(err.contains("isn't a layer file name"), "{bad}: {err}");
        }
        #[cfg(unix)]
        {
            let dir = layers_dir("manager").expect("dir");
            std::os::unix::fs::symlink(home.join(".zshrc"), dir.join("out.md")).expect("link");
            let err = get_content("manager", "out.md").expect_err("a link that leads out");
            assert!(err.contains("isn't a layer file name"), "{err}");
        }
    }

    #[test]
    fn list_includes_preview_from_first_non_empty_line() {
        let _g = TEST_LOCK.lock();
        let _h = HomeGuard::new();
        let layer = create("manager", "preview").expect("create");
        fs::write(&layer.path, "\n\nFirst real line of content\nsecond line\n")
            .expect("seed");
        let layers = list("manager").expect("list");
        let entry = layers
            .iter()
            .find(|l| l.filename == layer.filename)
            .expect("must find created layer");
        assert!(
            entry.preview.starts_with("First real line"),
            "preview should pull from first non-empty line, got: {:?}",
            entry.preview
        );
    }

    // Trash-path coverage gap: `delete()` is intentionally NOT tested
    // because `safe_delete::trash` shells to AppleScript/Finder on
    // macOS and triggers Touch ID prompts that hang `cargo test`
    // (per feedback_recycle_bin_tests memory). The non-trash code
    // path (`layers_dir` tier validation + missing-file error) is
    // covered indirectly by `create_rejects_duplicate_filename`
    // (proves the dir resolution is consistent across calls) and by
    // a future integration test environment that runs outside of
    // unit-test contexts.
}
