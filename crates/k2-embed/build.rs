fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "macos" {
        // Reserve 1 KiB of Mach-O header padding in `k2-embed-pack` on macOS
        // so macOS integration tests can pack a copy of it with `__K2EMBED`,
        // ad-hoc re-sign it, and execute `dump-embedded` under real dyld/AMFI.
        println!("cargo:rustc-link-arg-bin=k2-embed-pack=-Wl,-headerpad,400");
    }
}
