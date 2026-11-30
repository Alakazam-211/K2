//! The macOS calls behind the handover's traits: code signatures from the
//! kernel's audit token ([`code`]) and the login keychain ([`keychain`]).
//!
//! These read what only a real, signed process on a real Mac can show, so
//! their rows in the tests are "pending a Mac run" (rig rows R1/R2 and the
//! live test). The rules they feed are tested everywhere (`peer`,
//! `retire`, `restore`).

pub mod code;
pub mod keychain;
pub mod person;
