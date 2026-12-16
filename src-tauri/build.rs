/// `[package] gui_binary` of a brand file: the one `gui_binary = "<name>"`
/// line under `[package]` (brand files keep it on one line; a brand file
/// that writes it another way stops the build rather than guess). None:
/// the file has no such line.
fn brand_gui_binary(file: &std::path::Path) -> Option<String> {
    let text = std::fs::read_to_string(file).unwrap_or_else(|e| panic!("can't read {}: {e}", file.display()));
    let mut table = String::new();
    let mut found = None;
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.starts_with('[') {
            table = line.trim_matches(|c| c == '[' || c == ']').trim().to_string();
            continue;
        }
        if table != "package" || !line.starts_with("gui_binary") {
            continue;
        }
        let v = line["gui_binary".len()..].trim_start();
        let v = v.strip_prefix('=').map(str::trim).and_then(|v| v.strip_prefix('"')).and_then(|v| v.strip_suffix('"'));
        let ok = |n: &str| {
            n.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        };
        match v {
            Some(n) if ok(n) && found.is_none() => found = Some(n.to_string()),
            _ => panic!("{}: [package] gui_binary must be one plain name, written once (gui_binary = \"<name>\")", file.display()),
        }
    }
    found
}

/// The Linux GUI program's name in the brand's deb and rpm (`/usr/bin/<it>`),
/// for the package updater (`commands/linux_pkg_update.rs`): brand k2's is
/// `k2`, the cargo binary, as always; another brand's is its `[package]
/// gui_binary` (else brand/k2's), the name packaging/linux-brand.py
/// tauri-linux gives tauri as `mainBinaryName`. The brand folder as
/// k2-brand's build script finds it.
fn print_linux_gui_binary() {
    println!("cargo:rerun-if-env-changed=K2_BRAND_DIR");
    let manifest = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
    let root = manifest.parent().expect("src-tauri lives in the repo root");
    let default = root.join("brand").join("k2").join("brand.toml");
    let file = match std::env::var_os("K2_BRAND_DIR") {
        Some(d) if !d.is_empty() => root.join(d).join("brand.toml"),
        _ => default.clone(),
    };
    let rerun = file
        .strip_prefix(root)
        .ok()
        .map(std::path::Path::to_path_buf)
        .or_else(|| {
            let c_file = file.canonicalize().ok()?;
            let c_root = root.canonicalize().ok()?;
            c_file.strip_prefix(&c_root).ok().map(std::path::Path::to_path_buf)
        })
        .map(|rel| std::path::Path::new("..").join(rel))
        .unwrap_or_else(|| file.clone());
    println!("cargo:rerun-if-changed={}", rerun.display());
    println!("cargo:rerun-if-changed=../brand/k2/brand.toml");
    let name = if k2_brand::BRAND_ID == "k2" {
        "k2".to_string()
    } else {
        brand_gui_binary(&file)
            .or_else(|| brand_gui_binary(&default))
            .unwrap_or_else(|| panic!("{}: no [package] gui_binary", default.display()))
    };
    println!("cargo:rustc-env=K2_LINUX_GUI_BINARY={name}");
}

fn main() {
    // The switch to K5: the K2 side only in a brand-k2 build.
    k2_brand::bridge::print_cargo_cfgs();
    print_linux_gui_binary();
    // Windows only (the setting is ignored elsewhere): Tauri links the VC++
    // runtime statically by default. The test build also links k2-core (a
    // dev-dependency), and a C dependency built in debug can link the DEBUG
    // dynamic CRT (msvcrtd). Both at once give the test binary two C runtimes
    // and two heaps; it died before main (0xc0000374 / 0xc0000005,
    // ucrtbased.dll), so no desktop test ran on Windows. llama-cpp-sys-2 did
    // that and is gone (the local LLM was removed); other CMake-built debug
    // dependencies can do the same, and no Windows run has shown otherwise,
    // so the switch stays. A debug build script (dev and test builds) uses
    // the dynamic runtime; a release one (the installer, which has no
    // k2-core) keeps the static runtime, as before.
    let mut attributes = tauri_build::Attributes::new()
        .windows_attributes(tauri_build::WindowsAttributes::new().static_vc_runtime(!cfg!(debug_assertions)));
    // `sew-voice:*` exists only when the plugin is linked, and a capability that
    // names an unknown permission fails the build. So its entry sits in its own
    // folder, read only with the `native-voice` feature.
    if std::env::var_os("CARGO_FEATURE_NATIVE_VOICE").is_some() {
        println!("cargo:rerun-if-changed=capabilities");
        println!("cargo:rerun-if-changed=capabilities-native-voice");
        attributes = attributes.capabilities_path_pattern("./capabilities*/**/*");
        // bundle.resources' `dfn3/*`: tauri-build copies it next to the binary
        // (dev runs read it there), so a later scripts/fetch-dfn3.sh copies again.
        println!("cargo:rerun-if-changed=dfn3");
    }
    if let Err(error) = tauri_build::try_build(attributes) {
        println!("{error:#}");
        std::process::exit(1);
    }
}
