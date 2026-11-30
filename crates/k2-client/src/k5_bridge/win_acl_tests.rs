//! The Windows folder rules (the Steward's v2.4 ruling), on SID bytes, run
//! on every system; and on Windows, a real folder.

use super::*;

/// `S-1-5-21-<a>-<b>-<c>-<rid>`, as SID bytes.
fn domain_sid(rid: u32) -> Vec<u8> {
    let mut v = vec![1, 5, 0, 0, 0, 0, 0, 5];
    for sub in [21u32, 1_111_111_111, 2_222_222_222, 333_333_333, rid] {
        v.extend_from_slice(&sub.to_le_bytes());
    }
    v
}

fn me() -> Token {
    Token { user: domain_sid(1001) }
}

fn ace(sid: &[u8], mask: u32) -> Ace {
    Ace { kind: ACCESS_ALLOWED, flags: 0, mask, sid: sid.to_vec() }
}

const FULL: u32 = 0x001F_01FF;
const READ: u32 = 0x0012_00A9;
const WRITE_DAC: u32 = 0x0004_0000;

/// What a fresh folder in the profile carries: SYSTEM, Administrators and
/// the user, all full.
fn usual(owner: &[u8]) -> Vec<Ace> {
    vec![ace(&LOCAL_SYSTEM, FULL), ace(&ADMINISTRATORS, FULL), ace(owner, FULL)]
}

#[test]
fn the_users_own_folder_is_private() {
    let t = me();
    assert_eq!(decide("d", Some(&t.user), Some(&usual(&t.user)), &t), Ok(()));
}

/// An elevated run made the folder (owner Administrators); a later normal
/// run accepts it, so the handoff never stalls.
#[test]
fn an_elevated_made_folder_is_accepted_by_a_normal_run() {
    let t = me();
    assert_eq!(decide("d", Some(&ADMINISTRATORS), Some(&usual(&t.user)), &t), Ok(()));
    assert_eq!(decide("d", Some(&LOCAL_SYSTEM), Some(&usual(&t.user)), &t), Ok(()));
}

#[test]
fn a_folder_owned_by_another_user_is_refused() {
    let t = me();
    let other = domain_sid(1002);
    assert!(decide("d", Some(&other), Some(&usual(&t.user)), &t).is_err());
    assert!(decide("d", None, Some(&usual(&t.user)), &t).is_err(), "no owner");
}

#[test]
fn another_local_users_write_is_refused() {
    let t = me();
    let mut aces = usual(&t.user);
    aces.push(ace(&domain_sid(1002), FULL));
    assert!(decide("d", Some(&t.user), Some(&aces), &t).is_err());
    // Read only is fine.
    let mut aces = usual(&t.user);
    aces.push(ace(&domain_sid(1002), READ));
    assert_eq!(decide("d", Some(&t.user), Some(&aces), &t), Ok(()));
}

/// A custom group that may change the folder's permissions can write it.
#[test]
fn a_custom_groups_write_is_refused() {
    let t = me();
    let mut aces = usual(&t.user);
    aces.push(ace(&domain_sid(1105), WRITE_DAC));
    assert!(decide("d", Some(&t.user), Some(&aces), &t).is_err());
}

#[test]
fn open_groups_with_write_are_refused_and_read_is_fine() {
    let t = me();
    let everyone = [1u8, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0];
    let users = [1u8, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 0x21, 0x02, 0, 0];
    let authenticated = [1u8, 1, 0, 0, 0, 0, 0, 5, 11, 0, 0, 0];
    for g in [&everyone[..], &users[..], &authenticated[..]] {
        let mut aces = usual(&t.user);
        aces.push(ace(g, 0x0000_0002));
        assert!(decide("d", Some(&t.user), Some(&aces), &t).is_err(), "{g:?}");
        let mut aces = usual(&t.user);
        aces.push(ace(g, READ));
        assert_eq!(decide("d", Some(&t.user), Some(&aces), &t), Ok(()));
    }
}

#[test]
fn creator_owner_only_as_inherit_only() {
    let t = me();
    let mut aces = usual(&t.user);
    aces.push(Ace { kind: ACCESS_ALLOWED, flags: INHERIT_ONLY | 0x03, mask: FULL, sid: CREATOR_OWNER.to_vec() });
    assert_eq!(decide("d", Some(&t.user), Some(&aces), &t), Ok(()));
    let mut aces = usual(&t.user);
    aces.push(ace(&CREATOR_OWNER, FULL));
    assert!(decide("d", Some(&t.user), Some(&aces), &t).is_err());
    // Another SID's inherit-only write still reaches what is made inside.
    let mut aces = usual(&t.user);
    aces.push(Ace { kind: ACCESS_ALLOWED, flags: INHERIT_ONLY | 0x03, mask: FULL, sid: domain_sid(1002) });
    assert!(decide("d", Some(&t.user), Some(&aces), &t).is_err());
}

#[test]
fn no_access_list_or_an_unread_allow_kind_is_refused() {
    let t = me();
    assert!(decide("d", Some(&t.user), None, &t).is_err());
    for kind in OTHER_ALLOW_KINDS {
        let mut aces = usual(&t.user);
        aces.push(Ace { kind, flags: 0, mask: 0, sid: Vec::new() });
        assert!(decide("d", Some(&t.user), Some(&aces), &t).is_err(), "{kind}");
    }
    // A deny entry takes nothing away from the rule.
    let mut aces = usual(&t.user);
    aces.push(Ace { kind: 1, flags: 0, mask: FULL, sid: domain_sid(1002) });
    assert_eq!(decide("d", Some(&t.user), Some(&aces), &t), Ok(()));
}

/// The SID constants are the SIDs they name.
#[test]
fn sid_bytes_match_their_names() {
    // S-1-5-32-544: revision 1, two sub-authorities, NT authority 5, 32, 544.
    assert_eq!(&ADMINISTRATORS[8..12], &32u32.to_le_bytes());
    assert_eq!(&ADMINISTRATORS[12..16], &544u32.to_le_bytes());
    assert_eq!(&LOCAL_SYSTEM[8..12], &18u32.to_le_bytes());
    assert_eq!(CREATOR_OWNER[7], 3);
}

/// A folder this test makes in the profile passes (owned by this user, or
/// by Administrators when the runner is elevated).
#[cfg(windows)]
#[test]
fn a_new_folder_in_the_profile_is_private() {
    let base = dirs::data_local_dir().expect("Local AppData");
    let d = base.join(format!("k5-acl-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&d).unwrap();
    let r = private_to_this_user(&d);
    std::fs::remove_dir_all(&d).unwrap();
    assert_eq!(r, Ok(()));
}

/// A folder other users can write (the Public profile's) isn't private.
#[cfg(windows)]
#[test]
fn a_shared_folder_is_not_private() {
    assert!(private_to_this_user(std::path::Path::new(r"C:\Users\Public")).is_err());
}
