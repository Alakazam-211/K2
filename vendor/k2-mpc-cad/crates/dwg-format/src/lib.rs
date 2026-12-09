//! Reads DWG files, read-only: the 2004 to 2018 family (`AC1018`, `AC1024`, `AC1027`,
//! `AC1032`), with typed refusals ([`error`]). 2000 and 2007 files and every other version are
//! refused ([`error::UNSUPPORTED_VERSION`]), and so is an encrypted or password-protected drawing
//! ([`error::ENCRYPTED`]), before any of its sections is read. Writing isn't included.
//!
//! - [`bits`]: the bit-coded values the file's sections are written in, read from a bit stream
//!   that refuses, typed, to read past its end;
//! - [`crc`]: the CRC-16, the CRC-32 and the page checksum the container is checked with;
//! - [`lz77`]: the container's compression, decompressed into no more than the size a page
//!   declares, with a bound on that size;
//! - [`container`]: the file header, the page map with its gaps, the section map and the data
//!   pages, every check made ([`read_container`], [`read_section`]);
//! - [`objects`]: the object map and each object's head (size, type, own handle, CRC-16);
//! - [`classes`]: the class list, its CRC-16 and closing sentinel checked;
//! - [`frame`]: one object's data, string and handle streams, its extension data, and the
//!   data every object and every entity begins with;
//! - [`entities`]: each entity kind's name, and the fields of the kinds this reader decodes;
//! - [`polylines`]: the old polylines (2D, 3D, face meshes, meshes) and their vertices;
//! - [`leaders`]: leaders, and multileaders with their content;
//! - [`header`]: the header variables, and the measurement system;
//! - [`tables`]: the control objects, layers, linetypes, text styles, registered
//!   applications, dimension styles, block records, layouts, named views, named coordinate
//!   systems and viewport table entries;
//! - [`dictionary`]: dictionaries and extension records;
//! - [`settings`]: annotation scales and page setups (the plot settings a layout begins with);
//! - [`field`]: fields and the field list;
//! - [`styles`]: dictionary variables, groups, multileader and multiline styles, image
//!   definition reactors, raster variables, table geometries and spatial filters;
//! - [`cells`]: table styles, cell style maps and table contents;
//! - [`raw`]: what the specification leaves undefined, kept whole;
//! - [`object`]: any object of the object map, read by its kind.
//!
//! ```no_run
//! use dwg_format::{entities, frame::Ver, objects, read_container, read_section, Limits};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let bytes = std::fs::read("drawing.dwg")?;
//! let limits = Limits::default();
//! let c = read_container(&bytes, &limits)?;
//! let ver = Ver::of(&c.version)?;
//! let classes = dwg_format::classes::classes(
//!     &read_section(&bytes, &c, "AcDb:Classes", &limits)?,
//!     &c.version,
//!     c.maintenance,
//! )?;
//! let map = objects::object_map(&read_section(&bytes, &c, "AcDb:Handles", &limits)?, &limits)?;
//! let objects = read_section(&bytes, &c, "AcDb:AcDbObjects", &limits)?;
//! for e in &map {
//!     match entities::entity(&objects, e.location, ver, &classes) {
//!         Ok(ent) => println!("{:X} {}", e.handle, ent.kind),
//!         Err(refused) => println!("{:X} {}", e.handle, refused.code.id),
//!     }
//! }
//! # Ok(())
//! # }
//! ```
//!
//! The format's facts come from the Open Design Specification for .dwg files (version 5.4.1),
//! read as a source of facts; the code and its tables are our own.
#![forbid(unsafe_code)]

pub mod bits;
pub mod cells;
pub mod classes;
pub mod container;
pub mod crc;
pub mod dictionary;
pub mod entities;
pub mod error;
pub mod field;
pub mod frame;
pub mod header;
pub mod leaders;
pub mod lz77;
// Test-only planted bugs (the `dwg_format_mutants` cfg, set only by the plant runner); constant
// `false` without it.
#[doc(hidden)]
pub mod mutant;
pub mod object;
pub mod objects;
pub mod polylines;
pub mod raw;
pub mod settings;
pub mod styles;
pub mod tables;

pub use container::{read_container, read_section, Container, Gap, Page, Section, SectionPage};
pub use error::{Code, DwgError};

/// The reader's bounds: a file or a page over one is refused, typed ([`error::OVER_BOUND`]),
/// before anything its size names is allocated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The file's size.
    pub max_bytes: u64,
    /// One page's decompressed size.
    pub max_page: usize,
    /// One section's decompressed size.
    pub max_section: u64,
    /// Entries in the object map.
    pub max_objects: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_bytes: 1 << 30,
            max_page: 1 << 24,
            max_section: 1 << 28,
            max_objects: 1 << 22,
        }
    }
}
