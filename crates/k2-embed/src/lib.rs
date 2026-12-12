//! Deterministic Mach-O `__K2EMBED,__payload` segment injection and runtime
//! reader for standalone macOS daemon helper embeds (`k2-ptyd` + `k2-export`).
//!
//! Instead of compiling and fat-LTO linking `k2-daemon` a second time per
//! macOS architecture with `include_bytes!`, `k2-daemon` is compiled once and
//! `k2-embed-pack` injects a read-only, non-executable `LC_SEGMENT_64`
//! (`__K2EMBED`, section `__payload`) before `__LINKEDIT`. The section holds a
//! versioned `K2_EMBED_V1` blob containing both signed Mach-O helpers and
//! their lowercase 64-hex SHA-256 digests, followed by an ad-hoc `codesign`
//! re-sign in the release script.

pub mod format;
pub mod macho;
pub mod reader;

/// Mach-O segment name holding the embedded helper payload.
pub const SEGMENT_NAME: &str = "__K2EMBED";
/// Mach-O section name inside [`SEGMENT_NAME`].
pub const SECTION_NAME: &str = "__payload";
