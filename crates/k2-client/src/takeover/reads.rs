//! K5's first start reads what the handover wrote for it (receiver round
//! 2): the helper writes each item for K5's app or daemon and checks only
//! its access list (`ReadBack::AccessOnly`: reading the data would ask,
//! since the helper isn't on the list it set). So the readers check
//! themselves, with interaction off, before anything counts as done:
//!
//! - K5's app (the engine runs in it): the K2 Connect sign-in, the
//!   servers' sign-ins and passwords and the voice keys, after
//!   `write-vault-key` and before K5's daemon starts (`app-reads-handover`).
//!   A read that fails undoes the takeover.
//! - K5's daemon: the vault key items and the K2 Connect sign-in, before
//!   it writes the commit marker (`k5_takeover::K5Marker`). A read that
//!   fails writes no marker; the engine's wait ends and it undoes.
//!
//! The data goes into a locked buffer and is wiped; only counts and names
//! come out.

use crate::k5_bridge::keychain::Keychain;
use crate::k5_bridge::receive::K5Names;
use crate::k5_bridge::secret_buf::{SecretBuf, MAX_CAPACITY};

/// The services K5's app reads.
pub fn app_services(n: &K5Names) -> Vec<String> {
    vec![n.connect.clone(), n.host_token.clone(), n.host_password.clone(), n.voice.clone()]
}

/// The services K5's daemon reads.
pub fn daemon_services(n: &K5Names) -> Vec<String> {
    vec![n.vault.clone(), n.connect.clone()]
}

/// Read every item of `services` with interaction off. `Ok(n)`: all `n`
/// read, none empty. An item that can't be read (it would ask, its access
/// isn't this program's, it went away between the listing and the read)
/// is an error naming `service/account`, never its data.
pub fn read_all(kc: &dyn Keychain, services: &[String]) -> Result<usize, String> {
    let mut n = 0;
    for service in services {
        let accounts = kc.accounts(service).map_err(|e| format!("{service}: {e}"))?;
        for account in accounts {
            let mut buf = SecretBuf::with_capacity(MAX_CAPACITY).map_err(|e| format!("a locked buffer: {e}"))?;
            match kc.read_into(service, &account, &mut buf) {
                Ok(true) if !buf.is_empty() => n += 1,
                Ok(true) => return Err(format!("{service}/{account}: empty")),
                Ok(false) => return Err(format!("{service}/{account}: gone between the listing and the read")),
                Err(e) => return Err(format!("{service}/{account}: this program can't read it ({e})")),
            }
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::k5_bridge::keychain::{KcError, MemKeychain};

    /// A keychain where one item would ask (its access isn't this program's).
    struct Asks {
        mem: MemKeychain,
        asks: (String, String),
    }
    impl Keychain for Asks {
        fn read_into(&self, service: &str, account: &str, buf: &mut SecretBuf) -> Result<bool, KcError> {
            if (service, account) == (self.asks.0.as_str(), self.asks.1.as_str()) {
                return Err(KcError::new("keychain-would-prompt", "errSecInteractionNotAllowed"));
            }
            self.mem.read_into(service, account, buf)
        }
        fn accounts(&self, service: &str) -> Result<Vec<String>, KcError> {
            self.mem.accounts(service)
        }
        fn delete(&self, service: &str, account: &str) -> Result<bool, KcError> {
            self.mem.delete(service, account)
        }
        fn put_checked(&self, service: &str, account: &str, data: &[u8]) -> Result<(), KcError> {
            self.mem.put_checked(service, account, data)
        }
        fn access_is_ours(&self, service: &str, account: &str) -> Result<bool, KcError> {
            self.mem.access_is_ours(service, account)
        }
    }

    fn names() -> K5Names {
        K5Names { vault: "v".into(), connect: "c".into(), host_token: "ht".into(), host_password: "hp".into(), voice: "vo".into() }
    }

    fn handed_over() -> MemKeychain {
        let kc = MemKeychain::new();
        kc.put_own("v", "kek", b"k");
        kc.put_own("v", "kek-sha", b"s");
        kc.put_own("c", "session", b"t");
        kc.put_own("ht", "host-1", b"k5o1\nhttps://a\nx");
        kc.put_own("vo", "dev-1", b"d");
        kc
    }

    #[test]
    fn each_reader_reads_its_own_items() {
        let kc = handed_over();
        assert_eq!(read_all(&kc, &app_services(&names())).unwrap(), 3);
        assert_eq!(read_all(&kc, &daemon_services(&names())).unwrap(), 3);
        assert_eq!(read_all(&MemKeychain::new(), &app_services(&names())).unwrap(), 0, "nothing handed over: nothing to read");
    }

    /// The bite: an item its reader can't read without a prompt fails the
    /// check, naming the item and never its data.
    #[test]
    fn an_item_that_would_ask_fails_the_check() {
        let kc = Asks { mem: handed_over(), asks: ("v".into(), "kek".into()) };
        let e = read_all(&kc, &daemon_services(&names())).unwrap_err();
        assert!(e.starts_with("v/kek: this program can't read it"), "{e}");
        assert!(read_all(&kc, &app_services(&names())).is_ok(), "the app doesn't read the vault items");
        let kc = Asks { mem: handed_over(), asks: ("ht".into(), "host-1".into()) };
        let e = read_all(&kc, &app_services(&names())).unwrap_err();
        assert!(e.starts_with("ht/host-1:") && !e.contains("https://a"), "{e}");
    }

    #[test]
    fn an_empty_item_fails_the_check() {
        let kc = handed_over();
        kc.put_own("c", "session", b"");
        assert!(read_all(&kc, &daemon_services(&names())).unwrap_err().contains("c/session: empty"));
    }
}
