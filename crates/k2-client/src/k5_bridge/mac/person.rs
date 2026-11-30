//! The person at this Mac, for K2's app (Restore and the state-5 cleanup,
//! PRD 12.3 and 7.4): LocalAuthentication `deviceOwnerAuthentication`,
//! Touch ID or the login password on a sheet macOS draws for the calling
//! program. The same call as the daemon's vault check (`vault/local_auth`,
//! KV7a). Blocks up to two minutes. Pending a Mac run (a test never shows
//! a real sheet).

use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_foundation::{NSError, NSString};
use objc2_local_authentication::{LAContext, LAPolicy};

/// LAError codes that mean nobody can answer here (LAError.h).
const NOT_INTERACTIVE: [isize; 3] = [-1004, -4, -5];

/// Ask the person to approve `reason` (it starts with a verb: macOS shows
/// "<app> is trying to <reason>"). `Err` says why not.
pub fn confirm(reason: &str) -> Result<(), String> {
    let (tx, rx) = mpsc::channel::<(bool, Option<isize>)>();
    // SAFETY: LAContext is made and used on this thread; the reply block
    // only reads the error code and sends on a channel.
    unsafe {
        let ctx = LAContext::new();
        if ctx.canEvaluatePolicy_error(LAPolicy::DeviceOwnerAuthentication).is_err() {
            return Err("this Mac can't show a Touch ID or password prompt right now".into());
        }
        let reason = NSString::from_str(reason);
        let block = RcBlock::new(move |ok: Bool, e: *mut NSError| {
            let _ = tx.send((ok.as_bool(), e.as_ref().map(|e| e.code())));
        });
        ctx.evaluatePolicy_localizedReason_reply(LAPolicy::DeviceOwnerAuthentication, &reason, &block);
        match rx.recv_timeout(Duration::from_secs(120)) {
            Ok((true, _)) => Ok(()),
            Ok((false, Some(c))) if NOT_INTERACTIVE.contains(&c) => Err("this Mac couldn't show its prompt".into()),
            Ok((false, _)) => Err("not confirmed".into()),
            Err(_) => {
                ctx.invalidate();
                Err("no one answered within two minutes".into())
            }
        }
    }
}

/// Whether this Mac can use Touch ID now (for the confirm button's words:
/// "Confirm with Touch ID", else "Confirm with your password").
pub fn has_touch_id() -> bool {
    // SAFETY: as above.
    unsafe { LAContext::new().canEvaluatePolicy_error(LAPolicy::DeviceOwnerAuthenticationWithBiometrics).is_ok() }
}
