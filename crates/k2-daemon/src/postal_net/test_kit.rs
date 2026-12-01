//! The one setup every Postal test takes. Under `cargo test` every test
//! shares one process, and Postal keeps process-wide state: the installed
//! plane ([`super::install`]), the last failed approval-token ask and the
//! start check ([`super::decide_token`]), the secret holder
//! ([`k2_core::postal::keys::install`]). A test that left any of these
//! behind changed the next one's answers (an unattended ask waits an hour
//! after a 401, and answers that 401 without calling the plane).
//!
//! [`PostalKit`] gives a test a temp `$HOME` (its env lock keeps the other
//! Postal tests out for the whole test), its own DB
//! ([`k2_core::db::scoped_for_test`]), fresh in-memory secrets, no
//! remembered failure, and a fresh plane stub installed. On drop it forgets
//! the plane, the failure and the start check again.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use k2_core::postal::sdk::plane::Request;
use serde_json::{json, Value};

use super::plane::{connect_credential, Answer, CallError, Plane, Transport};

/// A Postal test's setup; keep it for the whole test.
pub(crate) struct PostalKit {
    home: crate::test_support::TempHome,
    _db: k2_core::db::TestDbGuard,
    /// The installed plane's transport.
    pub(crate) stub: Arc<KitStub>,
}

impl PostalKit {
    /// This server isn't signed in to Connect (the temp home has no Connect
    /// settings): every plane call stops at the credential, as on a server
    /// that was never linked, and nothing reaches the stub.
    pub(crate) fn new() -> Self {
        Self::make(None)
    }

    /// Signed in to Connect as `label`: plane calls reach the stub.
    pub(crate) fn connected(label: &'static str) -> Self {
        Self::make(Some(label))
    }

    fn make(label: Option<&'static str>) -> Self {
        let home = crate::test_support::TempHome::new();
        let db = k2_core::db::scoped_for_test();
        k2_core::postal::keys::install(Arc::new(k2_core::postal::keys::MemorySecrets::default()));
        super::decide_token::reset_for_test();
        super::pairing::forget_elsewhere_for_test();
        let stub = Arc::new(KitStub::new(label.unwrap_or("initech")));
        let credential: Box<dyn Fn() -> Result<(String, String), CallError> + Send + Sync> = match label {
            Some(l) => Box::new(move || Ok(("k2c_connect_test".to_string(), l.to_string()))),
            None => Box::new(connect_credential),
        };
        super::install(Arc::new(Plane::new(Box::new(stub.clone()), credential)));
        PostalKit { home, _db: db, stub }
    }

    /// The test's temp `$HOME`.
    pub(crate) fn home(&self) -> &std::path::Path {
        self.home.path()
    }
}

impl Drop for PostalKit {
    fn drop(&mut self) {
        // Before the fields drop: the env lock is still held here.
        super::forget_for_test();
        super::decide_token::reset_for_test();
        super::pairing::forget_elsewhere_for_test();
    }
}

/// The plane, answered from a script per path (the last answer repeats);
/// `/session` and `/me` answer by default, any other path 404. Every call
/// is kept with its bearer, in the test's memory only.
pub(crate) struct KitStub {
    label: &'static str,
    answers: Mutex<HashMap<String, Vec<(u16, Value)>>>,
    calls: Mutex<Vec<(String, String)>>,
    bodies: Mutex<Vec<(String, Value)>>,
}

impl KitStub {
    /// `/session` answers for `label`.
    pub(crate) fn new(label: &'static str) -> Self {
        Self { label, answers: Mutex::new(HashMap::new()), calls: Mutex::new(Vec::new()), bodies: Mutex::new(Vec::new()) }
    }

    pub(crate) fn script(&self, path: &str, answers: Vec<(u16, Value)>) {
        self.answers.lock().unwrap().insert(path.to_string(), answers);
    }

    /// `/session` answers K2 Web's whole shape for a partner brand's box:
    /// Postal label `label` under `code` (the Connect label stays the kit's).
    pub(crate) fn partner_session(&self, label: &str, code: &str) {
        let host = format!("{label}.{code}.postal.bot");
        self.script(
            "/session",
            vec![(
                200,
                json!({ "token": "pst_0123456789abcdef0123456789abcdef", "expires_at": "x", "label": label, "code": code, "host": host, "server_label": self.label, "aliases": [] }),
            )],
        );
    }

    /// The JSON bodies sent to `path`, in order.
    pub(crate) fn bodies_of(&self, path: &str) -> Vec<Value> {
        self.bodies.lock().unwrap().iter().filter(|c| c.0 == path).map(|c| c.1.clone()).collect()
    }

    /// The paths called, in order, but `/session`: the approval token's
    /// key is the session's address, so finding it may make one (see
    /// [`Self::sessions`]).
    pub(crate) fn paths(&self) -> Vec<String> {
        self.calls.lock().unwrap().iter().filter(|c| c.0 != "/session").map(|c| c.0.clone()).collect()
    }

    /// How many sessions were made.
    pub(crate) fn sessions(&self) -> usize {
        self.calls.lock().unwrap().iter().filter(|c| c.0 == "/session").count()
    }

    /// The bearer of the first call to `path`.
    pub(crate) fn bearer_of(&self, path: &str) -> Option<String> {
        self.calls.lock().unwrap().iter().find(|c| c.0 == path).map(|c| c.1.clone())
    }
}

impl Transport for Arc<KitStub> {
    fn call(&self, bearer: &str, req: &Request) -> Result<Answer, String> {
        let path = req.path.strip_prefix("/api/postal/v1").expect("a v1 path").split('?').next().unwrap_or("").to_string();
        self.calls.lock().unwrap().push((path.clone(), bearer.to_string()));
        if let Some(body) = req.body.as_deref().and_then(|b| serde_json::from_str::<Value>(b).ok()) {
            self.bodies.lock().unwrap().push((path.clone(), body));
        }
        let mut a = self.answers.lock().unwrap();
        let (s, v) = match a.get_mut(path.as_str()) {
            Some(list) if list.len() > 1 => list.remove(0),
            Some(list) => list[0].clone(),
            None => match path.as_str() {
                "/session" => (200, json!({ "token": "pst_0123456789abcdef0123456789abcdef", "label": self.label, "expires_at": "x" })),
                "/me" => (200, json!({ "ok": true })),
                _ => (404, json!({ "error": { "code": "not_found", "message": "" } })),
            },
        };
        Ok((s, v.to_string().into_bytes()))
    }

    fn post_open(&self, _path: &str, _body: &Value) -> Result<Answer, String> {
        Err("not in this test".into())
    }
}
