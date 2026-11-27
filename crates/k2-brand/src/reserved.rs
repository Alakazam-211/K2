//! The reserved-label rule: a label no server of a brand may take, as the
//! shared control plane decides it. One function, with no dependencies:
//! `k2_brand::label_is_reserved` calls it with the compiled lists, and the
//! brand file's reader (`brand_file_hosts.rs`) with the lists it reads.
//! scripts/brand/lint.py (`label_is_reserved`) keeps the same rules.

/// Whether `label` is reserved: the apex (`""` or `@`), any label that
/// starts with `_`, a label of fewer than 3 characters, an all-numeric
/// label, the `turn-` prefix, a label in `shared` (the control plane's
/// `reservedLabels`) or in `extras` (the brand's `zones.reserved`). ASCII
/// case does not matter.
pub fn reserved_in(label: &str, shared: &[&str], extras: &[&str]) -> bool {
    let l = label.to_ascii_lowercase();
    let l = l.as_str();
    l.is_empty()
        || l == "@"
        || l.starts_with('_')
        || l.chars().count() < 3
        || l.bytes().all(|b| b.is_ascii_digit())
        || l.starts_with("turn-")
        || shared.contains(&l)
        || extras.contains(&l)
}
