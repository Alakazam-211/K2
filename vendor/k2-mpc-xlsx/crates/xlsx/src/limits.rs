//! The bounds on a workbook. The package layer's own bounds ([`k2_mpc_opc::Limits`]: file
//! size, entries, inflated sizes, XML nodes and depth) come first; these bound what the model
//! holds. Each is checked before the memory it guards grows past it.

use k2_mpc_opc::Limits;

/// Bounds on one workbook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XlsxLimits {
    /// The package layer's bounds.
    pub package: Limits,
    /// The most sheets (of every kind).
    pub max_sheets: usize,
    /// The most cells, over every sheet (a cell is a `c` element, empty or not).
    pub max_cells: u64,
    /// The most rows (`row` elements), over every sheet.
    pub max_rows: u64,
    /// The most shared strings.
    pub max_shared_strings: usize,
    /// The longest string (a shared or inline string, a cell's value), in bytes.
    pub max_string_bytes: usize,
    /// The longest formula, in bytes.
    pub max_formula_bytes: usize,
    /// The most references one formula holds.
    pub max_formula_refs: usize,
    /// The most defined names.
    pub max_names: usize,
    /// The most tables.
    pub max_tables: usize,
    /// The most merged ranges, over every sheet.
    pub max_merges: usize,
    /// The most cells one read verb returns ([`crate::verbs::read_verb`]); past it the read is
    /// refused and names a narrower one.
    pub max_read_cells: u64,
}

impl Default for XlsxLimits {
    fn default() -> Self {
        XlsxLimits {
            package: Limits::default(),
            max_sheets: 1024,
            max_cells: 4_000_000,
            max_rows: 2_000_000,
            max_shared_strings: 4_000_000,
            // 32,767 characters (the format's cell limit), four bytes each at most
            max_string_bytes: 32_767 * 4,
            // 8,192 characters (the format's formula limit), four bytes each at most
            max_formula_bytes: 8_192 * 4,
            max_formula_refs: 4_096,
            max_names: 65_536,
            max_tables: 4_096,
            max_merges: 1_000_000,
            max_read_cells: crate::verbs::READ_CELLS_MAX,
        }
    }
}
