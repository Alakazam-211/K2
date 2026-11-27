//! One-time mark at open: a secret a person rotated before this build is
//! person-given.
//!
//! A person's rotate (or a set on an existing name), from a K2 shell tab
//! too, marks the secret person-given since this build (`rotate_row`).
//! Builds before it didn't, so on the first open this marks the `user`
//! secrets whose audit shows such a rotate. When the audit can't tell (it
//! has no `create` row for the secret), any write by someone other than an
//! agent marks it (a shell tab's included): the row's creator, a version's
//! author or an audit write.
//!
//! The vault keeps its own schema steps (`db::migrate`, `user_version`
//! stays 1); this is a data step that needs the row key, so it runs after
//! the keys are open. Its done mark is `person_given_marked` in
//! `agent_meta`. A deleted mark only runs it again, which marks nothing an
//! earlier run didn't. Rows that fail their MAC, or that this build can't
//! read, are left as they are. A moved-out vault takes no writes, so the
//! step waits for an open that isn't.

use super::*;

/// The `agent_meta` key that says the step ran.
const DONE_KEY: &str = "person_given_marked";

/// Audit actions that change a secret (reads and uses are left out).
const WRITE_ACTIONS: &[&str] = &["create", "rotate", "policy", "grant", "revoke", "disable", "enable", "rescope"];

/// A person's stamp ([`Actor::stamp`] of the owner token, a login, a
/// guest or a K2 shell tab). A rollback's version author ("<person>
/// (rollback of …)") has a space and is not one.
fn person_stamp(s: &str) -> bool {
    s == "owner" || ((s.starts_with("connect:") || s.starts_with("guest:") || s.starts_with("shell:")) && !s.contains(' '))
}

/// An agent's stamp (a K2 shell tab's is not one).
fn agent_stamp(s: &str) -> bool {
    s.starts_with("agent:")
}

impl LocalVault {
    /// Run the one-time mark if it hasn't run. Errors are noted for the
    /// doctor and the step runs again at the next open.
    pub(super) fn mark_person_rotated_once(&self) {
        if self.is_frozen() {
            return;
        }
        let done = {
            let conn = self.conn.lock();
            conn.query_row("SELECT 1 FROM agent_meta WHERE key = ?1", params![DONE_KEY], |_| Ok(()))
                .optional()
                .map(|r| r.is_some())
        };
        match done {
            Ok(true) => {}
            Ok(false) => {
                if let Err(e) = self.mark_person_rotated() {
                    self.info.lock().push(format!("marking secrets a person rotated failed ({}); it runs again at the next open", e.code));
                }
            }
            Err(e) => self.info.lock().push(format!("marking secrets a person rotated: {e}")),
        }
    }

    /// Mark them, write the done mark, one transaction. Returns the ids
    /// marked.
    pub(super) fn mark_person_rotated(&self) -> Result<Vec<String>> {
        let to_mark = {
            let keys = self.keys.read();
            let conn = self.conn.lock();
            self.person_rotated_rows(&conn, &keys)?
        };
        let ids: Vec<String> = to_mark.iter().map(|r| r.meta.id.clone()).collect();
        self.mutate(!to_mark.is_empty(), |tx, keys| {
            let mut entries = Vec::with_capacity(to_mark.len());
            for row in &to_mark {
                let mut m = row.meta.clone();
                m.human_given = true;
                // The MAC over the inject text as stored (R1), so a newer
                // build's extra inject fields still verify.
                let mac = hmac(&keys.row, &secret_mac_input_with(&m, &row.external_ref, &row.inject_raw));
                tx.execute("UPDATE secret SET human_given = 1, row_mac = ?2 WHERE id = ?1", params![m.id, mac.to_vec()])?;
                entries.push(Entry::new("policy", "system:vault", "ok:person-given").secret(&m.id, None));
            }
            tx.execute("INSERT OR REPLACE INTO agent_meta (key, value) VALUES (?1, '1')", params![DONE_KEY])?;
            Ok(((), entries))
        })?;
        Ok(ids)
    }

    /// The `user` rows not yet person-given that a person rotated, or that
    /// the audit can't account for and someone other than an agent wrote.
    fn person_rotated_rows(&self, conn: &Connection, keys: &Keys) -> Result<Vec<SecretRow>> {
        let mut st = conn.prepare("SELECT * FROM secret WHERE namespace = 'user' AND human_given = 0")?;
        let rows: Vec<rusqlite::Result<Result<(SecretRow, Vec<u8>)>>> = st.query_map([], |r| Ok(read_secret_raw(r)))?.collect();
        let mut audit = conn.prepare("SELECT action, actor, outcome FROM audit WHERE secret_id = ?1")?;
        let mut authors = conn.prepare("SELECT created_by FROM secret_version WHERE secret_id = ?1")?;
        let mut out = vec![];
        for r in rows {
            let Ok(Some((row, mac))) = tolerate(r) else { continue };
            if !row_mac_ok(&keys.row, &row, &mac) {
                continue;
            }
            let writes: Vec<(String, String)> = audit
                .query_map(params![row.meta.id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?
                .into_iter()
                .filter(|(action, _, outcome)| outcome.starts_with("ok") && WRITE_ACTIONS.contains(&action.as_str()))
                .map(|(action, actor, _)| (action, actor))
                .collect();
            let audit_tells = writes.iter().any(|(action, _)| action == "create");
            let mark = if audit_tells {
                writes.iter().any(|(action, actor)| action == "rotate" && person_stamp(actor))
            } else {
                let version_by: Vec<String> = authors.query_map(params![row.meta.id], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<_>>()?;
                !agent_stamp(&row.meta.created_by) || version_by.iter().any(|a| !agent_stamp(a)) || writes.iter().any(|(_, actor)| !agent_stamp(actor))
            };
            if mark {
                out.push(row);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::confirm::KdfCost;
    use crate::fsutil::TestDir;
    use crate::keystore::fake::FakeKeyStore;
    use crate::policy::AgentActor;

    fn open(d: &TestDir, ks: &Arc<FakeKeyStore>) -> LocalVault {
        LocalVault::open(d.path().join("vault"), ks.clone() as Arc<dyn KeyStore>, OpenOptions { kdf: KdfCost::Floor }).expect("open")
    }

    fn agent() -> Actor {
        Actor::Agent(AgentActor { workspace_id: "ws1".into(), session_id: Some("s1".into()), shell: false, vault_manage: false })
    }

    fn shell() -> Actor {
        Actor::Agent(AgentActor { workspace_id: "ws1".into(), session_id: Some("s2".into()), shell: true, vault_manage: false })
    }

    fn sel(name: &str) -> Selector {
        Selector::user(Scope::workspace("ws1"), name)
    }

    fn put(v: &LocalVault, name: &str, value: &str, actor: &Actor) -> SecretMeta {
        let mut r = PutRequest::new(Namespace::User, Scope::workspace("ws1"), name, Kind::ApiKey);
        r.hosts = vec!["api.example.com".into()];
        v.put(r, SecretBytes::from_slice(value.as_bytes()), actor).expect("put").meta
    }

    /// Write `m` as an older build would have left it (MAC'd, no audit row).
    fn write_as_before(v: &LocalVault, m: &SecretMeta) {
        v.mutate(false, |tx, keys| {
            v.write_secret(tx, keys, m, "", false)?;
            Ok(((), vec![]))
        })
        .expect("write");
    }

    /// A row with no `create` audit row (the audit can't tell), written by
    /// `created_by` with one version by `version_by`.
    fn row_without_audit(v: &LocalVault, name: &str, created_by: &str, version_by: &str) -> SecretMeta {
        let t = ts(now());
        let m = SecretMeta {
            id: uuid::Uuid::new_v4().to_string(),
            namespace: Namespace::User,
            scope: Scope::workspace("ws1"),
            name: name.into(),
            kind: Kind::ApiKey,
            provider: "local".into(),
            hosts: vec!["https://api.example.com:443".into()],
            inject: None,
            default_delivery: Delivery::Fetch,
            delivery_ceiling: Delivery::Env,
            origin: String::new(),
            created_by: created_by.into(),
            human_given: false,
            latest_version: 1,
            status: SecretStatus::Active,
            rotate_every_days: None,
            description: String::new(),
            expires_at: None,
            created_at: t.clone(),
            updated_at: t,
        };
        v.mutate(false, |tx, keys| {
            v.write_secret(tx, keys, &m, "", true)?;
            v.insert_version(tx, keys, &m, 1, &SecretBytes::from_slice(b"k2test_value_before_00001"), version_by)?;
            Ok(((), vec![]))
        })
        .expect("write");
        m
    }

    fn forget_done_mark(v: &LocalVault) {
        v.conn.lock().execute("DELETE FROM agent_meta WHERE key = ?1", params![DONE_KEY]).expect("forget");
    }

    fn agent_widen(v: &LocalVault, name: &str) -> (Option<&'static str>, Option<&'static str>) {
        let a = agent();
        let hosts = v.set_policy(&sel(name), PolicyPatch { add_hosts: vec!["other.example.com".into()], ..Default::default() }, &a).err().map(|e| e.code);
        let delivery = v.set_policy(&sel(name), PolicyPatch { default_delivery: Some(Delivery::Env), ..Default::default() }, &a).err().map(|e| e.code);
        (hosts, delivery)
    }

    /// An agent's secret a person rotated before this build (the row still
    /// says not person-given): the next open marks it, an agent's widening
    /// is refused, the audit says why, and the mark is made once.
    #[test]
    fn the_first_open_marks_a_secret_a_person_rotated_before() {
        let d = TestDir::new("pg-mark");
        let ks = Arc::new(FakeKeyStore::new());
        let v = open(&d, &ks);
        put(&v, "ROTATED", "k2test_standin_000000001", &agent());
        let rotated = v.rotate(&sel("ROTATED"), SecretBytes::from_slice(b"k2test_person_value_0001"), &Actor::Owner).expect("rotate").meta;
        write_as_before(&v, &SecretMeta { human_given: false, ..rotated.clone() });
        // Rotated from a K2 shell tab (a person typing): the same.
        put(&v, "SHELL_ROTATED", "k2test_standin_000000003", &agent());
        let by_shell = v.rotate(&sel("SHELL_ROTATED"), SecretBytes::from_slice(b"k2test_shell_value_00003"), &shell()).expect("shell rotate").meta;
        write_as_before(&v, &SecretMeta { human_given: false, ..by_shell.clone() });
        // Rotated by the agent only: stays the agent's.
        put(&v, "AGENTS", "k2test_standin_000000002", &agent());
        v.rotate(&sel("AGENTS"), SecretBytes::from_slice(b"k2test_agent_value_00002"), &agent()).expect("agent rotate");
        forget_done_mark(&v);
        assert!(!v.meta(&sel("ROTATED"), &Actor::Owner).expect("meta").human_given, "set up as an older build left it");
        assert!(!v.meta(&sel("SHELL_ROTATED"), &Actor::Owner).expect("meta").human_given, "set up as an older build left it");
        drop(v);

        let v = open(&d, &ks);
        assert_eq!(v.status().tamper, "ok", "the marked row verifies");
        assert!(v.meta(&sel("ROTATED"), &Actor::Owner).expect("meta").human_given, "a person's rotate in the audit marks it");
        assert!(v.meta(&sel("SHELL_ROTATED"), &Actor::Owner).expect("meta").human_given, "a shell tab's rotate in the audit marks it");
        assert!(!v.meta(&sel("AGENTS"), &Actor::Owner).expect("meta").human_given, "an agent's own rotate doesn't");
        for name in ["ROTATED", "SHELL_ROTATED"] {
            let (hosts, delivery) = agent_widen(&v, name);
            assert_eq!(hosts, Some("vault_owner_confirm_required"), "{name}: sites");
            assert_eq!(delivery, Some("vault_owner_confirm_required"), "{name}: delivery");
        }
        let rows = v.audit(&AuditQuery::default(), &Actor::Owner).expect("audit");
        let mut marked: Vec<&str> = rows.iter().filter(|r| r.outcome == "ok:person-given").filter_map(|r| r.secret_id.as_deref()).collect();
        marked.sort_unstable();
        let mut want = vec![rotated.id.as_str(), by_shell.id.as_str()];
        want.sort_unstable();
        assert_eq!(marked, want, "one mark row each");
        assert!(rows.iter().filter(|r| r.outcome == "ok:person-given").all(|r| r.actor == "system:vault"));

        // Once: a later open marks nothing, even a row set back by hand.
        write_as_before(&v, &SecretMeta { human_given: false, ..v.meta(&sel("ROTATED"), &Actor::Owner).expect("meta") });
        drop(v);
        let v = open(&d, &ks);
        assert!(!v.meta(&sel("ROTATED"), &Actor::Owner).expect("meta").human_given, "the step ran once");
    }

    /// When the audit has no `create` row for a secret, any write by
    /// someone other than an agent marks it; a row only agents wrote stays.
    #[test]
    fn when_the_audit_cant_tell_any_non_agent_write_marks_it() {
        let d = TestDir::new("pg-unknown");
        let ks = Arc::new(FakeKeyStore::new());
        let v = open(&d, &ks);
        row_without_audit(&v, "BY_SYSTEM", "system:carry", "system:carry");
        row_without_audit(&v, "PERSON_VERSION", "agent:ws1/s1", "owner");
        row_without_audit(&v, "BY_SHELL", "shell:ws1", "shell:ws1");
        row_without_audit(&v, "AGENT_ONLY", "agent:ws1/s1", "agent:ws1/s1");
        let marked = v.mark_person_rotated().expect("mark");
        assert_eq!(marked.len(), 3, "{marked:?}");
        for name in ["BY_SYSTEM", "PERSON_VERSION", "BY_SHELL"] {
            assert!(v.meta(&sel(name), &Actor::Owner).expect("meta").human_given, "{name}");
            // Frozen: the agent widens neither its sites nor its delivery.
            // PERSON_VERSION is the agent workspace's own, so only the
            // mark stops it.
            let (hosts, delivery) = agent_widen(&v, name);
            assert_eq!(hosts, Some("vault_owner_confirm_required"), "{name}: sites");
            assert_eq!(delivery, Some("vault_owner_confirm_required"), "{name}: delivery");
        }
        assert!(!v.meta(&sel("AGENT_ONLY"), &Actor::Owner).expect("meta").human_given);
        assert_eq!(agent_widen(&v, "AGENT_ONLY"), (None, None), "an agent-only row stays the agent's");
    }
}
