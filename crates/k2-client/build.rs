//! Build script for `k2-client`: `cfg(k2_bridge_serve)` /
//! `cfg(k2_bridge_receive)` from the brand (`k2_brand::bridge`), so the
//! switch-to-K5 code a brand doesn't carry is never compiled in.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    k2_brand::bridge::print_cargo_cfgs();
}
