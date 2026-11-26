//! Test tooling, not shipped: the board pack's mutant sweep. How to run it: `tools/README.md`.
//!
//! The library holds what the sweep and its self-tests share: the written catch rule
//! ([`catch`]), the mutant list ([`list`], read from `mutants.json`), what runs each part of it
//! ([`plan`]), and how lists are written in the sweep's lines ([`repr`]).

pub mod catch;
pub mod list;
pub mod plan;
pub mod repr;
