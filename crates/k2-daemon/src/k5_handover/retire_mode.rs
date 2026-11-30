//! `k2-daemon --retire-k2-vault-keys` (PRD 7.4, M7, v2.1 V1): K2's daemon
//! binary, which created the vault's key items, deletes them after K5's
//! commit. Headless: no window, no network; one JSON line out.
//!
//! - With the retire secret on stdin (K5 runs it after the commit): the
//!   checks in `k5_bridge::retire` (the secret against `k5-retire`, the real
//!   home, K5's marker and owner, the vault re-keyed by K5, nothing pending).
//! - With `--confirm-here` (the state-5 cleanup K2's app starts when it
//!   finds the items still there): this binary asks the person at the Mac
//!   itself (Touch ID or the login password) and runs the other checks.
//!   Without that answer it removes nothing.
//!
//! On Windows and Linux no copy of the vault key was ever made, so there is
//! nothing to retire: the mode refuses.

use k2_core::k5_bridge::retire::{parse_args, Outcome, Refused, VAULT_MODE_ARG};

/// Run the mode; the exit code (0 ok, 3 refused, 4 partial).
pub fn run(args: &[String]) -> i32 {
    let out = outcome(args);
    println!("{}", out.json_line());
    out.exit_code()
}

fn refused(code: &'static str, detail: &str) -> Outcome {
    Outcome::refused(&VAULT_MODE_ARG[2..], Refused { code, detail: detail.to_string() })
}

#[cfg(target_os = "macos")]
fn outcome(args: &[String]) -> Outcome {
    use k2_core::k5_bridge::mac::code::MacCode;
    use k2_core::k5_bridge::mac::keychain::MacKeychain;
    use k2_core::k5_bridge::real_home::real_user_home;
    use k2_core::k5_bridge::retire::{read_secret, run_vault, Ctx, Proof, VaultHeader, VaultProbe, STATE5_REASON};

    struct Probe;
    impl VaultProbe for Probe {
        fn header(&self, vault_dir: &std::path::Path, keys: &[&[u8]]) -> Result<VaultHeader, String> {
            let (vault_id, gen, opens) = k2_vault::probe_header(vault_dir, keys).map_err(|e| e.hint)?;
            Ok(VaultHeader { vault_id, gen, a_k2_key_opens_it: opens })
        }
    }

    let confirm_here = match parse_args(args, VAULT_MODE_ARG) {
        Ok(c) => c,
        Err(r) => return refused(r.code, &r.detail),
    };
    let ctx = Ctx { keychain: &MacKeychain, code: &MacCode, real_home: real_user_home() };
    if confirm_here {
        if let Err(why) = crate::vault::local_auth::confirm(STATE5_REASON) {
            return refused("local-auth-cancelled", &why);
        }
        return run_vault(&ctx, &Probe, &Proof::PersonConfirmed);
    }
    let secret = read_secret(&mut std::io::stdin().lock());
    run_vault(&ctx, &Probe, &Proof::Secret(secret.as_deref()))
}

#[cfg(not(target_os = "macos"))]
fn outcome(args: &[String]) -> Outcome {
    if let Err(r) = parse_args(args, VAULT_MODE_ARG) {
        return refused(r.code, &r.detail);
    }
    refused("not-on-this-system", "only a Mac hands the vault key over; there is no copy to remove here")
}
