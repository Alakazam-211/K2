//! T14, T36, T43, T43b (the rules): each retire mode deletes only when
//! every check holds, and nothing a same-user program can fake is enough.

use super::*;
#[cfg(unix)]
use crate::k5_bridge::keychain::MemKeychain;
#[cfg(unix)]
use crate::k5_bridge::pending::PENDING_FILE;
#[cfg(unix)]
use crate::k5_bridge::{APP_STATE_DIR, IMPORT_RECORD};

#[cfg(unix)]
const K5_DAEMON: &str = "/Applications/K5.app/Contents/Helpers/K5 Daemon.app/Contents/MacOS/k5-daemon";
#[cfg(unix)]
const VAULT_ID: &str = "2f6a3c1e-0000-4000-8000-000000000001";
const SECRET: [u8; 32] = [42u8; 32];

/// Satisfies the K5 daemon requirement only at [`K5_DAEMON`].
#[cfg(unix)]
struct Code;
#[cfg(unix)]
impl CodeCheck for Code {
    fn satisfies(&self, path: &Path, requirement: &str) -> Result<bool, String> {
        assert_eq!(requirement, developer_id_requirement(K5_DAEMON_ID));
        Ok(path == Path::new(K5_DAEMON))
    }
}

/// A vault header to hand back.
#[cfg(unix)]
struct Probe(VaultHeader);
#[cfg(unix)]
impl VaultProbe for Probe {
    fn header(&self, vault_dir: &Path, keys: &[&[u8]]) -> Result<VaultHeader, String> {
        assert!(vault_dir.ends_with("vault"));
        assert!(!keys.is_empty(), "K2's keys are passed for the check");
        Ok(self.0.clone())
    }
}

#[cfg(unix)]
fn rewrapped() -> Probe {
    Probe(VaultHeader { vault_id: VAULT_ID.into(), gen: 6, a_k2_key_opens_it: false })
}

#[cfg(unix)]
fn tmp() -> PathBuf {
    let d = std::env::temp_dir().join(format!("k5-retire-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A home after a committed switch: ~/.k2 a link to ~/.k5, K5's marker,
/// K5's import record `stored`.
#[cfg(unix)]
fn switched_home() -> PathBuf {
    let home = tmp();
    let k5 = home.join(".k5");
    std::fs::create_dir_all(k5.join("vault")).unwrap();
    std::fs::create_dir_all(k5.join(APP_STATE_DIR)).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&k5, home.join(".k2")).unwrap();
    std::fs::write(
        k5.join("takeover.json"),
        format!(r#"{{"marker":"k5-home-takeover","v":1,"owner":{{"binary":"{K5_DAEMON}","kind":"macos-app","id":"dev.k5.app"}},"byVersion":"0.47.0"}}"#),
    )
    .unwrap();
    std::fs::write(k5.join(APP_STATE_DIR).join(IMPORT_RECORD), br#"{"v":1,"result":"stored"}"#).unwrap();
    home
}

#[cfg(unix)]
fn k2_keychain() -> MemKeychain {
    let kc = MemKeychain::new();
    let v = vault_service();
    kc.put_own(v, "kek", &[1u8; 32]);
    kc.put_own(v, "anchor", format!(r#"{{"vaultId":"{VAULT_ID}","gen":5}}"#).as_bytes());
    kc.put_own(v, VAULT_HASH_ACCOUNT, &digest(&SECRET));
    kc.put_own(APP_HASH_SERVICE, APP_HASH_ACCOUNT, &digest(&SECRET));
    kc.put_own("dev.k2.connect.host-token", "host-a", b"t1");
    kc.put_own("dev.k2.connect.host-token", "host-b", b"t2");
    kc.put_own("dev.k2.connect.host-password", "host-a", b"p1");
    kc.put_own("dev.k2.voice.device", "dev-1", b"v1");
    kc.put_own("dev.k2.connect.account", "session", b"s");
    kc.put_own("dev.k2.node", "keep-me", b"n");
    kc
}

#[cfg(unix)]
fn ctx<'a>(kc: &'a MemKeychain, home: &Path) -> Ctx<'a> {
    Ctx { keychain: kc, code: &Code, real_home: Some(home.to_path_buf()) }
}

#[cfg(unix)]
#[test]
fn t14_the_vault_mode_deletes_k2s_vault_items_when_everything_holds() {
    let home = switched_home();
    let kc = k2_keychain();
    let out = run_vault(&ctx(&kc, &home), &rewrapped(), &Proof::Secret(Some(&SECRET)));
    assert_eq!(out.result, "ok", "{out:?}");
    assert_eq!(out.deleted, vec!["dev.k2.vault/kek", "dev.k2.vault/anchor", "dev.k2.vault/k5-retire"]);
    assert_eq!(out.not_found, vec!["dev.k2.vault/kek.next", "dev.k2.vault/kek.backup"]);
    assert!(!kc.has(vault_service(), "kek"));
    assert!(kc.has("dev.k2.connect.host-token", "host-a"), "the vault mode touches only the vault's items");
    let line = out.json_line();
    assert!(!line.contains("\\u0001") && !line.contains("42,42"), "names only: {line}");
}

#[cfg(unix)]
#[test]
fn t36_the_app_mode_deletes_the_app_set_when_everything_holds() {
    let home = switched_home();
    let kc = k2_keychain();
    let out = run_app(&ctx(&kc, &home), &Proof::Secret(Some(&SECRET)));
    assert_eq!(out.result, "ok", "{out:?}");
    for (s, a) in [
        ("dev.k2.connect.host-token", "host-a"),
        ("dev.k2.connect.host-token", "host-b"),
        ("dev.k2.connect.host-password", "host-a"),
        ("dev.k2.voice.device", "dev-1"),
        ("dev.k2.connect.account", "session"),
        (APP_HASH_SERVICE, APP_HASH_ACCOUNT),
    ] {
        assert!(!kc.has(s, a), "{s}/{a}");
    }
    assert_eq!(out.deleted.last().map(String::as_str), Some("dev.k2.app-retire/k5-retire"), "the hash goes last");
    assert!(kc.has("dev.k2.node", "keep-me"), "exact names only");
    assert!(kc.has(vault_service(), "kek"), "the app mode leaves the daemon's items");
}

/// T43: nothing a same-user program can fake deletes anything.
#[cfg(unix)]
#[test]
fn t43_every_faked_precondition_deletes_nothing() {
    type Setup = Box<dyn Fn(&Path, &MemKeychain)>;
    let wrong = [7u8; 32];
    type Case = (&'static str, Option<[u8; 32]>, Setup, Probe, &'static str);
    let cases: Vec<Case> = vec![
        ("no secret", None, Box::new(|_, _| {}), rewrapped(), "no-secret"),
        ("wrong secret", Some(wrong), Box::new(|_, _| {}), rewrapped(), "wrong-secret"),
        (
            "hash item made by another program",
            Some(SECRET),
            Box::new(|_, kc| kc.put_foreign(vault_service(), VAULT_HASH_ACCOUNT, &digest(&SECRET))),
            rewrapped(),
            "retire-hash-not-ours",
        ),
        (
            "no hash item",
            Some(SECRET),
            Box::new(|_, kc| {
                kc.delete(vault_service(), VAULT_HASH_ACCOUNT).unwrap();
            }),
            rewrapped(),
            "retire-hash-not-ours",
        ),
        (
            "forged marker (owner isn't K5's daemon)",
            Some(SECRET),
            Box::new(|h, _| {
                std::fs::write(
                    h.join(".k5/takeover.json"),
                    r#"{"marker":"k5-home-takeover","v":1,"owner":{"binary":"/tmp/agent/k5-daemon"},"byVersion":"0.47.0"}"#,
                )
                .unwrap()
            }),
            rewrapped(),
            "marker-owner-not-k5",
        ),
        ("no marker", Some(SECRET), Box::new(|h, _| std::fs::remove_file(h.join(".k5/takeover.json")).unwrap()), rewrapped(), "no-marker"),
        (
            "garbage vault (K2's key 'fails' it, but it's not this vault)",
            Some(SECRET),
            Box::new(|_, _| {}),
            Probe(VaultHeader { vault_id: "garbage".into(), gen: 99, a_k2_key_opens_it: false }),
            "vault-check",
        ),
        (
            "a vault swapped for another",
            Some(SECRET),
            Box::new(|_, _| {}),
            Probe(VaultHeader { vault_id: "11111111-0000-4000-8000-000000000009".into(), gen: 6, a_k2_key_opens_it: false }),
            "vault-check",
        ),
        (
            "generation not above the anchor's",
            Some(SECRET),
            Box::new(|_, _| {}),
            Probe(VaultHeader { vault_id: VAULT_ID.into(), gen: 5, a_k2_key_opens_it: false }),
            "vault-check",
        ),
        (
            "K2's key still opens it (no re-wrap)",
            Some(SECRET),
            Box::new(|_, _| {}),
            Probe(VaultHeader { vault_id: VAULT_ID.into(), gen: 6, a_k2_key_opens_it: true }),
            "vault-check",
        ),
        (
            "pending",
            Some(SECRET),
            Box::new(|h, _| std::fs::write(h.join(".k5").join(PENDING_FILE), b"{}").unwrap()),
            rewrapped(),
            "pending",
        ),
        (
            "~/.k2 a real folder (not moved)",
            Some(SECRET),
            Box::new(|h, _| {
                std::fs::remove_file(h.join(".k2")).unwrap();
                std::fs::create_dir(h.join(".k2")).unwrap();
            }),
            rewrapped(),
            "home-not-moved",
        ),
    ];
    for (name, secret, setup, probe, want) in cases {
        let home = switched_home();
        let kc = k2_keychain();
        setup(&home, &kc);
        let before = kc.len();
        let out = run_vault(&ctx(&kc, &home), &probe, &Proof::Secret(secret.as_ref()));
        assert_eq!(out.result, "refused", "{name}: {out:?}");
        assert_eq!(out.reason.as_deref(), Some(want), "{name}");
        assert_eq!(kc.len(), before, "{name}: nothing deleted");
        assert!(out.deleted.is_empty());
    }
}

/// T43: a fake home named by the environment is never looked at; with no
/// user record there is no home at all.
#[cfg(unix)]
#[test]
fn t43_an_env_home_is_never_used() {
    let fake = switched_home();
    let real = tmp(); // the real home: never switched
    std::fs::create_dir_all(real.join(".k2")).unwrap();
    let kc = k2_keychain();
    // The fake home is ready in every way; the run looks only at the real one.
    let c = Ctx { keychain: &kc, code: &Code, real_home: Some(real.clone()) };
    std::env::set_var("K2_TEST_UNUSED_HOME", &fake);
    let out = run_vault(&c, &rewrapped(), &Proof::Secret(Some(&SECRET)));
    assert_eq!(out.reason.as_deref(), Some("home-not-moved"), "{out:?}");
    let c = Ctx { keychain: &kc, code: &Code, real_home: None };
    assert_eq!(run_vault(&c, &rewrapped(), &Proof::Secret(Some(&SECRET))).reason.as_deref(), Some("no-home"));
    assert_eq!(run_app(&c, &Proof::Secret(Some(&SECRET))).reason.as_deref(), Some("no-home"));
}

#[cfg(unix)]
#[test]
fn t36_t43_the_app_mode_refusals() {
    // Without the marker, a non-K5 owner, while pending, no import record,
    // no or wrong secret.
    type Case = (&'static str, Option<[u8; 32]>, Box<dyn Fn(&Path)>, &'static str);
    let cases: Vec<Case> = vec![
        ("no secret", None, Box::new(|_| {}), "no-secret"),
        ("wrong secret", Some([0u8; 32]), Box::new(|_| {}), "wrong-secret"),
        ("no marker", Some(SECRET), Box::new(|h| std::fs::remove_file(h.join(".k5/takeover.json")).unwrap()), "no-marker"),
        (
            "non-K5 owner",
            Some(SECRET),
            Box::new(|h| {
                std::fs::write(h.join(".k5/takeover.json"), r#"{"marker":"k5-home-takeover","v":1,"owner":{"binary":"/usr/local/bin/other"}}"#).unwrap()
            }),
            "marker-owner-not-k5",
        ),
        ("pending", Some(SECRET), Box::new(|h| std::fs::write(h.join(".k5").join(PENDING_FILE), b"x").unwrap()), "pending"),
        (
            "import not stored",
            Some(SECRET),
            Box::new(|h| std::fs::write(h.join(".k5").join(APP_STATE_DIR).join(IMPORT_RECORD), br#"{"v":1,"result":"rolled-back"}"#).unwrap()),
            "no-import",
        ),
    ];
    for (name, secret, setup, want) in cases {
        let home = switched_home();
        setup(&home);
        let kc = k2_keychain();
        let before = kc.len();
        let out = run_app(&ctx(&kc, &home), &Proof::Secret(secret.as_ref()));
        assert_eq!(out.reason.as_deref(), Some(want), "{name}: {out:?}");
        assert_eq!(kc.len(), before, "{name}");
    }
}

/// T43b and Rosson 12-05: the state-5 cleanup has no secret and asks
/// nobody; the arrival checks alone decide. When K5's arrival isn't
/// confirmed (a switch still pending, K2's key still opening the vault, no
/// `stored` import record, no K5 marker) it deletes nothing and says so in
/// plain words; once everything arrived it deletes.
#[cfg(unix)]
#[test]
fn t43b_the_automatic_cleanup_deletes_nothing_until_arrival_is_confirmed() {
    let not_rekeyed = Probe(VaultHeader { vault_id: VAULT_ID.into(), gen: 6, a_k2_key_opens_it: true });
    // The vault mode.
    let home = switched_home();
    let kc = k2_keychain();
    let before = kc.len();
    std::fs::write(home.join(".k5").join(PENDING_FILE), b"x").unwrap();
    let pending = run_vault(&ctx(&kc, &home), &rewrapped(), &Proof::ArrivalChecked);
    std::fs::remove_file(home.join(".k5").join(PENDING_FILE)).unwrap();
    let old_key = run_vault(&ctx(&kc, &home), &not_rekeyed, &Proof::ArrivalChecked);
    for out in [&pending, &old_key] {
        assert_eq!(out.result, "refused", "{out:?}");
        assert!(out.deleted.is_empty());
        assert!(plain_words(out).is_some_and(|w| w.contains("nothing was removed")), "{out:?}");
    }
    assert_eq!(pending.reason.as_deref(), Some("pending"));
    assert_eq!(old_key.reason.as_deref(), Some("vault-check"));
    assert_eq!(kc.len(), before, "nothing deleted");
    let done = run_vault(&ctx(&kc, &home), &rewrapped(), &Proof::ArrivalChecked);
    assert_eq!(done.result, "ok", "{done:?}");
    assert_eq!(plain_words(&done), None);
    assert!(!kc.has(vault_service(), "kek"));
    // The app mode: no `stored` record, or no K5 marker, deletes nothing.
    let home = switched_home();
    let kc = k2_keychain();
    let before = kc.len();
    let record = home.join(".k5").join(APP_STATE_DIR).join(IMPORT_RECORD);
    std::fs::write(&record, br#"{"v":1,"result":"received"}"#).unwrap();
    let not_stored = run_app(&ctx(&kc, &home), &Proof::ArrivalChecked);
    std::fs::write(&record, br#"{"v":1,"result":"stored"}"#).unwrap();
    std::fs::remove_file(home.join(".k5").join("takeover.json")).unwrap();
    let no_marker = run_app(&ctx(&kc, &home), &Proof::ArrivalChecked);
    for out in [&not_stored, &no_marker] {
        assert_eq!(out.result, "refused", "{out:?}");
        assert!(out.deleted.is_empty());
        assert!(plain_words(out).is_some());
    }
    assert_eq!(kc.len(), before, "nothing deleted");
}

/// Rosson 12-05: the cleanup is automatic, with no person step anywhere
/// on its path: not in the retire code, not in K2's daemon's retire mode,
/// not in K2's app's cleanup or its headless app mode.
#[test]
fn the_cleanup_asks_nobody() {
    let retire = include_str!("retire.rs");
    let daemon = include_str!("../../../k2-daemon/src/k5_handover/retire_mode.rs");
    let app = include_str!("../../../../src-tauri/src/commands/k5_bridge.rs");
    let body = |src: &'static str, start: &str| -> &'static str {
        let b = &src[src.find(start).unwrap_or_else(|| panic!("{start}"))..];
        &b[..b.find("\n}\n").expect("its end")]
    };
    for (name, src) in [
        ("retire.rs", retire),
        ("retire_mode.rs", daemon),
        ("cleanup_now", body(app, "fn cleanup_now()")),
        ("app_retire", body(app, "fn app_retire(")),
    ] {
        for ask in ["local_auth", "person::confirm", "person_confirm", "windows_presence", "check_login_password", "PersonConfirmed"] {
            assert!(!src.contains(ask), "{name} asks the person ({ask})");
        }
    }
}

/// T43: the secret comes on stdin only, exactly 32 bytes; anything in argv
/// refuses.
#[test]
fn t43_stdin_only() {
    assert!(read_secret(&mut &SECRET[..]).is_some());
    assert!(read_secret(&mut &[0u8; 31][..]).is_none());
    assert!(read_secret(&mut &[0u8; 33][..]).is_none());
    assert!(read_secret(&mut &b""[..]).is_none());
    let hex: String = SECRET.iter().map(|b| format!("{b:02x}")).collect();
    let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(parse_args(&args(&["k2-daemon", VAULT_MODE_ARG]), VAULT_MODE_ARG), Ok(false));
    assert_eq!(parse_args(&args(&["k2-daemon", VAULT_MODE_ARG, CONFIRM_HERE_ARG]), VAULT_MODE_ARG), Ok(true));
    assert!(parse_args(&args(&["k2-daemon", VAULT_MODE_ARG, &hex]), VAULT_MODE_ARG).is_err());
    assert!(parse_args(&args(&["k2-daemon", VAULT_MODE_ARG, "--secret", &hex]), VAULT_MODE_ARG).is_err());
    assert!(parse_args(&args(&["k2", APP_MODE_ARG, VAULT_MODE_ARG]), APP_MODE_ARG).is_err());
}

#[test]
fn constant_time_compare() {
    assert!(ct_eq(b"abc", b"abc"));
    assert!(!ct_eq(b"abc", b"abd"));
    assert!(!ct_eq(b"abc", b"ab"));
}

/// A probe that says K2's keys open the vault when one of them is `key`.
#[cfg(unix)]
struct OpensWith(&'static [u8]);
#[cfg(unix)]
impl VaultProbe for OpensWith {
    fn header(&self, _vault_dir: &Path, keys: &[&[u8]]) -> Result<VaultHeader, String> {
        Ok(VaultHeader { vault_id: VAULT_ID.into(), gen: 6, a_k2_key_opens_it: keys.contains(&self.0) })
    }
}

/// A narrowing's backup item left by a stop holds a K2 key too: it is
/// checked against K5's vault like `kek` and `kek.next`, and deleted with them.
#[cfg(unix)]
#[test]
fn the_narrowings_backup_item_is_checked_and_deleted() {
    assert_eq!(VAULT_ACCOUNTS[2], crate::keychain_exact::backup_account("kek"));
    let home = switched_home();
    let kc = k2_keychain();
    kc.put_own(vault_service(), "kek.backup", b"k2-backup-key");
    let out = run_vault(&ctx(&kc, &home), &OpensWith(b"k2-backup-key"), &Proof::Secret(Some(&SECRET)));
    assert_eq!(out.result, "refused", "a backup that still opens the vault stops the retire: {out:?}");
    assert!(kc.has(vault_service(), "kek.backup"));
    let out = run_vault(&ctx(&kc, &home), &OpensWith(b"another-key"), &Proof::Secret(Some(&SECRET)));
    assert_eq!(out.result, "ok", "{out:?}");
    assert!(out.deleted.contains(&"dev.k2.vault/kek.backup".to_string()), "{out:?}");
    assert!(!kc.has(vault_service(), "kek.backup"));
}
