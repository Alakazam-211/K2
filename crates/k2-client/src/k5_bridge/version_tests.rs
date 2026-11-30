//! T48: the floor and the version compare.

use super::*;

fn v(s: &str) -> Version {
    Version::parse(s).unwrap_or_else(|| panic!("{s} should parse"))
}

#[test]
fn t48_compare_table() {
    // (lower, higher)
    let table = [
        ("0.46.99", "0.47.0"),
        ("0.47.0-rc.3", "0.47.0"),
        ("0.47.0-rc.2", "0.47.0-rc.10"),
        ("0.47.0-alpha", "0.47.0-alpha.1"),
        ("0.47.0-alpha.1", "0.47.0-alpha.beta"),
        ("0.47.0-alpha.beta", "0.47.0-beta"),
        ("0.47.0-beta.2", "0.47.0-beta.11"),
        ("0.47.0-rc.1", "0.47.0"),
        ("0.47.0", "0.47.1"),
        ("0.47.9", "0.47.10"),
        ("0.9.0", "0.10.0"),
        ("1.9.9", "10.0.0"),
    ];
    for (lo, hi) in table {
        assert!(v(lo) < v(hi), "{lo} < {hi}");
        assert!(v(hi) > v(lo), "{hi} > {lo}");
    }
    // Build metadata is ignored.
    assert_eq!(v("0.47.0+build.5").cmp(&v("0.47.0")), Ordering::Equal);
    assert_eq!(v("0.47.0-rc.1+x").cmp(&v("0.47.0-rc.1+y")), Ordering::Equal);
    // Numbers compare as numbers, not text ("10" > "9").
    assert!(v("0.47.10") > v("0.47.9"));
}

#[test]
fn t48_unparseable_versions() {
    for bad in [
        "", "0.47", "0.47.0.1", "v0.47.0", "0.47.x", "00.47.0", "0.047.0", "0.47.0-", "0.47.0-rc..1", "0.47.0-rc.01",
        "0.47.0+", "0.47.0+a..b", " 0.47.0", "0.47.0 ", "0.47.0-rc_1", "later", "-1.0.0", "0.47.0-ü",
    ] {
        assert!(Version::parse(bad).is_none(), "{bad:?} must not parse");
        assert!(!meets_floor(bad, &builtin_floor()), "{bad:?} must fail the floor");
    }
}

#[test]
fn t48_builtin_floor_refuses_older_and_pre_releases() {
    let store = MemFloor::default();
    let floor = current_floor(&store).unwrap();
    assert_eq!(floor.to_string(), "0.47.0");
    assert!(!meets_floor("0.46.99", &floor));
    assert!(!meets_floor("0.47.0-rc.3", &floor));
    assert!(!meets_floor("0.46.20", &floor));
    assert!(meets_floor("0.47.0", &floor));
    assert!(meets_floor("0.47.1", &floor));
    assert!(meets_floor("0.47.0+build.9", &floor));
}

#[test]
fn t48_a_floor_only_rises() {
    let store = MemFloor::default();
    // A block below the built-in floor changes nothing.
    assert_eq!(accept_min_receiver(&store, "0.46.20").unwrap().to_string(), "0.47.0");
    assert_eq!(store.load().unwrap(), None);
    // 0.47.2 raises it, and it is stored.
    assert_eq!(accept_min_receiver(&store, "0.47.2").unwrap().to_string(), "0.47.2");
    assert_eq!(store.load().unwrap().as_deref(), Some("0.47.2"));
    // A replayed older signed block (0.47.0) doesn't lower it.
    assert_eq!(accept_min_receiver(&store, "0.47.0").unwrap().to_string(), "0.47.2");
    assert_eq!(accept_min_receiver(&store, "0.47.2-rc.1").unwrap().to_string(), "0.47.2");
    assert_eq!(store.load().unwrap().as_deref(), Some("0.47.2"));
    // A block that doesn't parse is not a floor.
    assert_eq!(accept_min_receiver(&store, "garbage").unwrap().to_string(), "0.47.2");
    let floor = current_floor(&store).unwrap();
    assert!(!meets_floor("0.47.1", &floor));
    assert!(meets_floor("0.47.2", &floor));
}

#[test]
fn t48_an_edited_store_never_goes_below_the_builtin_and_garbage_fails_closed() {
    let store = MemFloor::default();
    // Edited down below the built-in floor: the built-in floor still holds.
    store.store("0.40.0").unwrap();
    assert_eq!(current_floor(&store).unwrap().to_string(), "0.47.0");
    // Edited to something that doesn't parse: an error, never "no floor".
    store.store("0.0.0-anything goes").unwrap();
    assert!(current_floor(&store).is_err());
    assert!(accept_min_receiver(&store, "0.47.5").is_err());
}

#[test]
fn display_round_trips() {
    for s in ["0.47.0", "0.47.0-rc.3", "1.2.3-alpha.1.beta"] {
        assert_eq!(v(s).to_string(), s);
    }
    assert_eq!(v("0.47.0+meta").to_string(), "0.47.0");
}
