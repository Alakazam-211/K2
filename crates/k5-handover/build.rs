//! `cfg(k2_bridge_receive)` from the brand: only a brand-k5 build of this
//! helper does anything; any other brand's has none of its code.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    k2_brand::bridge::print_cargo_cfgs();
}
