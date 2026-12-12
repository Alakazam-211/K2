//! Remote desktop subsystem and device stream engine, extracted from
//! `k2-daemon` (compile-speed slice G2) so `k2-deskd-proto` and the desktop
//! runtime compile independently and in parallel with `k2-daemon`.

pub use k2_deskd_proto;

pub mod caller;
pub mod desktop;
pub mod host;
pub mod mirror_routes;
pub mod socket_access;
pub mod stream;
