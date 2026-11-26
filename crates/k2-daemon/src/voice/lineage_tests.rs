//! One Sew lineage per held session (the phone's 20-device cap, 0.46.19).
//!
//! `auth/k2` is a sign-in and starts a NEW lineage; `auth/renew` keeps it.
//! A phone's e2ee device scope hashes the Sew install and the lineage of
//! the session behind its call credential, so every new lineage is another
//! enrolled device. The stand-in Sew below models both routes, ends a
//! lineage on revoke or expiry, and records the lineage behind every join:
//! "one lineage" is "one device on the phone".
//!
//! Each test fails loudly; none touches `~/.k2` (a temp home, in-memory
//! stores), the keychain or a daemon.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use k2_core::connect_users::Role;
use k2_core::tool_hook::admin_space::{RoomRow, ROOM_ACTIVE};
use k2_core::tool_hook::features::HomeChatFeatures;
use k2_core::tool_hook::sew_wire::ExternalId;
use k2_core::tool_hook::ConnectChatGate;
use k2_core::voice_rooms::Hosting as Tier;

use super::bff::{self, Client, Deps, Person, Presence, SewAnswer, SewApi};
use super::{dm_call, lane};
use crate::chat_pass::held_sessions::{HeldStore, MemoryStore};
use crate::home_chat::follower;
use crate::home_chat::state::Conv;
use crate::home_chat::tests::SERIAL;

const UUID_RAE: &str = "5a6b7c8d-0000-4000-8000-0000000000a1";

/// Rae on her paired phone (a login session of her own).
fn rae() -> Person {
    let ident = crate::chat_pass::identity::connect_identity("rae", Role::Member, UUID_RAE, "tok-rae-phone", false);
    let ext = ExternalId::parse(&ident.sub).unwrap();
    Person { ident, ext, login: "rae".into(), role: Role::Member, client: Client::Phone { name: "Rae's phone".into() } }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

struct Tok {
    lineage: usize,
    generation: usize,
    expires_at: i64,
    renewed: bool,
}

/// A Sew that tells lineages apart: `auth/k2` opens lineage N with token
/// `sews_lNg0`; `auth/renew` (a live, not yet renewed token) answers
/// `sews_lNg<k+1>` on the same lineage; a revoked lineage or an expired
/// token is 401 everywhere.
struct LineageSew {
    tokens: Mutex<HashMap<String, Tok>>,
    lineages: Mutex<usize>,
    revoked: Mutex<HashSet<usize>>,
    /// The lineage behind each join (what a phone's device scope hashes).
    joins: Mutex<Vec<usize>>,
    renews: Mutex<usize>,
    /// Every pass K2 sent: (route, pass).
    passes: Mutex<Vec<(String, String)>>,
    /// The session lifetime Sew gives (seconds from now; below
    /// `bff::RENEW_BEFORE_SECS` means "due for renewal at once").
    ttl: Mutex<i64>,
}

impl LineageSew {
    fn new(ttl: i64) -> Arc<LineageSew> {
        Arc::new(LineageSew {
            tokens: Mutex::default(),
            lineages: Mutex::new(0),
            revoked: Mutex::default(),
            joins: Mutex::default(),
            renews: Mutex::new(0),
            passes: Mutex::default(),
            ttl: Mutex::new(ttl),
        })
    }
    fn lineages(&self) -> usize {
        *self.lineages.lock().unwrap()
    }
    fn renews(&self) -> usize {
        *self.renews.lock().unwrap()
    }
    /// The distinct lineages joins came from: the phone's devices.
    fn devices(&self) -> BTreeSet<usize> {
        self.joins.lock().unwrap().iter().copied().collect()
    }
    fn join_count(&self) -> usize {
        self.joins.lock().unwrap().len()
    }
    fn revoke(&self, lineage: usize) {
        self.revoked.lock().unwrap().insert(lineage);
    }
    fn issue(&self, lineage: usize, generation: usize) -> SewAnswer {
        let exp = now() + *self.ttl.lock().unwrap();
        let token = format!("sews_l{lineage}g{generation}");
        self.tokens.lock().unwrap().insert(token.clone(), Tok { lineage, generation, expires_at: exp, renewed: false });
        let at = chrono::DateTime::from_timestamp(exp, 0).unwrap().to_rfc3339();
        SewAnswer { status: 200, body: json!({"token": token, "expires_at": at, "member": {"id": "41"}}) }
    }
    fn unauthenticated() -> SewAnswer {
        SewAnswer { status: 401, body: json!({"ok": false, "error": {"code": "session_expired", "hint": "sign in again"}}) }
    }
    /// The lineage of a live bearer.
    fn live(&self, bearer: Option<&str>) -> Option<usize> {
        let t = self.tokens.lock().unwrap();
        let tok = t.get(bearer?)?;
        (tok.expires_at > now() && !self.revoked.lock().unwrap().contains(&tok.lineage)).then_some(tok.lineage)
    }
    fn note_pass(&self, route: &str, body: &Value) {
        let pass = body["pass"].as_str().expect("a sign-in or renew carries a pass").to_string();
        self.passes.lock().unwrap().push((route.to_string(), pass));
    }
}

impl SewApi for LineageSew {
    fn post(&self, bearer: Option<&str>, path: &str, body: &Value) -> Result<SewAnswer, String> {
        if path == bff::paths::AUTH_K2 {
            assert!(bearer.is_none(), "a sign-in carries no bearer");
            self.note_pass(path, body);
            let n = {
                let mut g = self.lineages.lock().unwrap();
                *g += 1;
                *g
            };
            return Ok(self.issue(n, 0));
        }
        let Some(lineage) = self.live(bearer) else { return Ok(Self::unauthenticated()) };
        if path.ends_with("/join") {
            self.joins.lock().unwrap().push(lineage);
            let call = json!({"id": "88", "channel_id": "900", "state": "active", "rings": []});
            return Ok(SewAnswer { status: 200, body: json!({"url": "wss://media.example.test/rtc", "token": "media", "call": call, "voice": {"url": "wss://media.example.test/rtc"}}) });
        }
        Ok(SewAnswer { status: 200, body: json!({"ok": true}) })
    }
    fn post_keyed(&self, bearer: Option<&str>, path: &str, body: &Value, _key: &str) -> Result<SewAnswer, String> {
        assert_eq!(path, bff::paths::AUTH_RENEW, "the only keyed POST here is a renew");
        self.note_pass(path, body);
        let Some(lineage) = self.live(bearer) else { return Ok(Self::unauthenticated()) };
        let generation = {
            let mut t = self.tokens.lock().unwrap();
            let tok = t.get_mut(bearer.unwrap()).unwrap();
            if tok.renewed {
                // Sew renews a session once.
                return Ok(Self::unauthenticated());
            }
            tok.renewed = true;
            tok.generation + 1
        };
        *self.renews.lock().unwrap() += 1;
        Ok(self.issue(lineage, generation))
    }
}

fn voice_deps(sew: Arc<LineageSew>, store: Arc<MemoryStore>) -> Arc<Deps> {
    Arc::new(Deps {
        sew,
        mint: Arc::new(|i: &crate::chat_pass::identity::PassIdentity| Ok::<_, String>(format!("pass:{}:{}", i.sub, i.sid))),
        connect_gate: Arc::new(|_: &str, _: &str| Ok::<_, String>(ConnectChatGate::Ready)),
        level_pending: Arc::new(|_: &ExternalId| Ok::<_, String>(false)),
        lane_hold: Duration::from_millis(200),
        member_wait: Duration::from_millis(100),
        presence: Arc::new(|_: &ExternalId| Presence { feed: "off".into(), listed: None }),
        store,
    })
}

fn home_deps(sew: Arc<LineageSew>, store: Arc<MemoryStore>) -> Arc<crate::home_chat::Deps> {
    Arc::new(crate::home_chat::Deps {
        sew,
        mint: Arc::new(|ext: &str, sid: &str| Ok(format!("pass:{ext}:{sid}"))),
        gateway_addr: Arc::new(|| "127.0.0.1:9".to_string()),
        flags: Arc::new(HomeChatFeatures::default),
        platform_ok: true,
        feed: Arc::new(|_, _, _| Err("no feed in this test".to_string())),
        devices: Arc::new(|_| None),
        push_flags: Arc::new(Default::default),
        mgmt: Arc::new(|_, p, _| Err(format!("no mgmt in this test: {p}"))),
        store,
    })
}

fn rooms() -> Vec<RoomRow> {
    vec![RoomRow {
        n: 1,
        slug: "room-1".into(),
        channel_id: Some("950".into()),
        name: Some("Room 1".into()),
        want_name: None,
        state: ROOM_ACTIVE.into(),
        close_now: false,
        why: None,
    }]
}

fn room_join(d: &Deps) {
    bff::join(&rae(), "room-1", &json!({}), &rooms(), d).expect("room join");
}

/// Rae's held state knows DM 900 (a DM call's door checks it).
fn rae_in_dm_900() {
    let h = follower::hold(&rae().ext.to_string());
    let mut st = h.state.lock().unwrap();
    st.me = "41".into();
    st.convs.insert("900".into(), Conv { channel_id: "900".into(), dm: true, ..Default::default() });
}

fn dm_join(d: &Arc<Deps>) {
    let ctx = dm_call::Ctx { chat: (true, None), tier: Tier::Ok, call_cancel: false, bff: d.clone(), audio_max_days: None };
    dm_call::join(&rae(), &json!({"dm": "900"}), &ctx).expect("dm join");
}

fn key() -> String {
    format!("voice:{}", rae().ident.sid)
}

/// Set the kept session's expiry (the clock moved while K2 was down).
fn age_kept(store: &MemoryStore, expires_at: i64) {
    let mut s = store.load(&key()).expect("a kept session");
    s.expires_at = expires_at;
    store.save(&key(), &s);
}

struct Setup {
    _g: std::sync::MutexGuard<'static, ()>,
    _l: std::sync::MutexGuard<'static, ()>,
    _home: crate::test_support::TempHome,
}

fn setup() -> Setup {
    let g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let l = lane::test_lock();
    let home = crate::test_support::TempHome::new();
    lane::publish(lane::LaneState::not_applicable());
    // A test that failed half way may have left these set.
    k2_core::connect_users::set_logins_ended_hook(None);
    bff::set_deps(None);
    bff::forget_all();
    follower::drop_all_as_a_restart();
    Setup { _g: g, _l: l, _home: home }
}

fn teardown() {
    bff::forget_all();
    follower::drop_all_as_a_restart();
}

/// Room joins and DM calls, again and again, from one login: one sign-in,
/// one lineage, one device.
#[test]
fn repeated_room_and_dm_joins_keep_one_lineage() {
    let _s = setup();
    let sew = LineageSew::new(3600);
    let d = voice_deps(sew.clone(), Arc::new(MemoryStore::default()));
    rae_in_dm_900();
    for _ in 0..3 {
        room_join(&d);
        dm_join(&d);
    }
    assert_eq!(sew.join_count(), 6);
    assert_eq!(sew.lineages(), 1, "one sign-in");
    assert_eq!(sew.devices(), BTreeSet::from([1]), "every join on one lineage: one device on the phone");
    teardown();
}

/// A session near its expiry is renewed (same lineage), by the next join
/// and by the keeper while nobody calls; every renew pass names the same
/// login session; the store keeps the newest token.
#[test]
fn a_due_session_is_renewed_never_signed_in_again() {
    let _s = setup();
    // Sew's sessions here are always inside the renew window.
    let sew = LineageSew::new(bff::RENEW_BEFORE_SECS - 100);
    let store = Arc::new(MemoryStore::default());
    let d = voice_deps(sew.clone(), store.clone());
    rae_in_dm_900();
    room_join(&d);
    room_join(&d);
    dm_join(&d);
    assert_eq!(sew.renews(), 2, "each later join renewed the due session");
    let sid = rae().ident.sid;
    let live = HashSet::from([sid.clone()]);
    for _ in 0..2 {
        let k = bff::keep_lineages(&d, now(), &live);
        assert_eq!(k, bff::Kept { renewed: 1, dropped: 0 }, "the keeper renews an idle due session");
    }
    room_join(&d);
    assert_eq!(sew.lineages(), 1, "never a second sign-in");
    assert_eq!(sew.devices(), BTreeSet::from([1]));
    let want = format!("pass:{}:{sid}", rae().ident.sub);
    let passes = sew.passes.lock().unwrap().clone();
    assert!(passes.iter().all(|(_, p)| *p == want), "every pass for Rae's own login session: {passes:?}");
    assert_eq!(passes.iter().filter(|(r, _)| r == bff::paths::AUTH_RENEW).count(), 5);
    assert_eq!(store.load(&key()).expect("kept").token, "sews_l1g5", "the newest token is what a restart finds");
    teardown();
}

/// A daemon restart (caches gone, the store kept) picks the session up: a
/// live one is used as is, a due one is renewed; never a sign-in.
#[test]
fn a_restart_keeps_the_lineage() {
    let _s = setup();
    let sew = LineageSew::new(3600);
    let store = Arc::new(MemoryStore::default());
    let d = voice_deps(sew.clone(), store.clone());
    rae_in_dm_900();
    room_join(&d);

    bff::forget_all();
    dm_join(&d);
    assert_eq!((sew.lineages(), sew.renews()), (1, 0), "a live kept session is used as is");

    // Down for most of the hour: the kept session is due when K2 is back.
    age_kept(&store, now() + 60);
    bff::forget_all();
    room_join(&d);
    assert_eq!((sew.lineages(), sew.renews()), (1, 1), "renewed, not signed in");
    assert_eq!(sew.devices(), BTreeSet::from([1]), "one device across both restarts");
    teardown();
}

/// A lineage that truly ended starts exactly one new one: Sew revoked it
/// (a 401 on the join), or it expired before K2 could renew it. The keeper
/// drops what it can't keep (the login ended, Sew's renew said 401) and
/// never signs in by itself.
#[test]
fn a_truly_ended_lineage_starts_exactly_one_new_one() {
    let _s = setup();
    let sew = LineageSew::new(3600);
    let store = Arc::new(MemoryStore::default());
    let d = voice_deps(sew.clone(), store.clone());
    rae_in_dm_900();
    room_join(&d);

    sew.revoke(1);
    room_join(&d);
    dm_join(&d);
    assert_eq!(sew.lineages(), 2, "revoked: one new lineage, then kept");
    assert_eq!(sew.devices(), BTreeSet::from([1, 2]));

    // Expired while K2 was down for longer than a session: no renew is
    // possible; one new lineage.
    age_kept(&store, now() - 10);
    bff::forget_all();
    room_join(&d);
    room_join(&d);
    assert_eq!((sew.lineages(), sew.renews()), (3, 0));

    // The keeper: Rae's login ended → dropped, no sign-in.
    let k = bff::keep_lineages(&d, now(), &HashSet::new());
    assert_eq!(k, bff::Kept { renewed: 0, dropped: 1 });
    assert!(store.load(&key()).is_none(), "an ended login's session isn't kept");
    room_join(&d);
    assert_eq!(sew.lineages(), 4, "the next join signs in once");
    // The keeper: Sew revoked a due session → dropped, no sign-in.
    age_kept(&store, now() + 60);
    bff::forget_all();
    sew.revoke(4);
    let k = bff::keep_lineages(&d, now(), &HashSet::from([rae().ident.sid]));
    assert_eq!(k, bff::Kept { renewed: 0, dropped: 1 });
    assert_eq!(sew.lineages(), 4, "the keeper never signs in");
    teardown();
}

/// The Home chat follower: its held session outlives a restart and is
/// renewed on the same lineage; a lineage Sew ended starts one new one,
/// which the next restart keeps.
#[test]
fn home_chat_keeps_its_lineage_across_a_restart() {
    let _s = setup();
    let sew = LineageSew::new(3600);
    let store = Arc::new(MemoryStore::default());
    crate::home_chat::set_deps(Some(home_deps(sew.clone(), store.clone())));
    let ext = rae().ext.to_string();
    let t1 = follower::hold(&ext).token().expect("sign in");
    let t2 = follower::hold(&ext).renew_now(now()).expect("renew");
    assert_ne!(t1, t2);
    assert_eq!((sew.lineages(), sew.renews()), (1, 1));

    follower::drop_all_as_a_restart();
    let h = follower::hold(&ext);
    assert_eq!(h.token().expect("the kept session"), t2, "a restart picks up the held session");
    h.renew_now(now()).expect("renewed after the restart");
    assert_eq!((sew.lineages(), sew.renews()), (1, 2), "one lineage across the restart");

    // Sew ended it: the next call's 401 signs in once.
    sew.revoke(1);
    let a = crate::home_chat::routes::sew_as(&ext, "POST", "/api/v1/channels/900/typing", None).expect("answered");
    assert_eq!(a.status, 200, "retried on the new session");
    assert_eq!(sew.lineages(), 2);
    let t3 = follower::get(&ext).unwrap().token().unwrap();
    follower::drop_all_as_a_restart();
    assert_eq!(follower::hold(&ext).token().unwrap(), t3, "the new lineage is the one kept");
    assert_eq!(sew.lineages(), 2);
    teardown();
    crate::home_chat::set_deps(None);
}

// ── a held session ends with its login ───────────────────────────────

const PHONE: &str = "ios-lena-1";

/// Lena (a Member) on her paired phone: her voice session (`voice:<sid>`)
/// and her Home chat session (`home:<ext>`) are held and kept. `change`
/// ends or changes her login; both go AT ONCE (in the same call, not on
/// the keeper's next pass), and the next call of each signs in afresh.
fn a_login_change_drops_both_held_sessions(change: impl FnOnce()) {
    use k2_core::connect_users;
    let _s = setup();
    crate::chat_pass::held_sessions::install_logins_ended_hook();
    let sew = LineageSew::new(3600);
    let vstore = Arc::new(MemoryStore::default());
    let hstore = Arc::new(MemoryStore::default());
    let d = voice_deps(sew.clone(), vstore.clone());
    bff::set_deps(Some(d.clone()));
    crate::home_chat::set_deps(Some(home_deps(sew.clone(), hstore.clone())));

    connect_users::add_user("lena", "password123").expect("lena");
    let id = connect_users::user_uuid("lena").expect("store").expect("an id");
    let epoch = connect_users::live_user_epoch("lena").expect("her epoch");
    let phone = connect_users::create_device_session("lena", epoch, PHONE, "Lena's phone", "user:lena", true).expect("pair");
    let ident = crate::chat_pass::identity::connect_identity("lena", Role::Member, &id, &phone, false);
    let ext = format!("k2:connect:{id}");
    let lena = Person { ext: ExternalId::parse(&ident.sub).unwrap(), ident, login: "lena".into(), role: Role::Member, client: Client::Phone { name: "Lena's phone".into() } };
    let vkey = format!("voice:{}", lena.ident.sid);
    let hkey = format!("home:{ext}");

    bff::join(&lena, "room-1", &json!({}), &rooms(), &d).expect("her room join");
    follower::hold(&ext).token().expect("her Home chat session");
    assert!(vstore.load(&vkey).is_some() && hstore.load(&hkey).is_some(), "both held and kept");
    assert_eq!(sew.lineages(), 2);

    change();
    let (v, h) = (vstore.load(&vkey), hstore.load(&hkey));

    // The next call of each signs in afresh (never the old token).
    bff::join(&lena, "room-1", &json!({}), &rooms(), &d).expect("a join after");
    follower::hold(&ext).token().expect("a Home chat call after");
    let lineages = sew.lineages();
    connect_users::set_logins_ended_hook(None);
    bff::set_deps(None);
    crate::home_chat::set_deps(None);
    teardown();
    assert!(v.is_none(), "voice:<sid> is gone at once");
    assert!(h.is_none(), "home:<ext> is gone at once");
    assert_eq!(lineages, 4, "each signed in afresh");
}

#[test]
fn disabling_a_login_ends_its_held_sessions() {
    a_login_change_drops_both_held_sessions(|| k2_core::connect_users::set_disabled("lena", true).expect("disable"));
}

#[test]
fn removing_a_login_ends_its_held_sessions() {
    a_login_change_drops_both_held_sessions(|| k2_core::connect_users::remove_user("lena").expect("remove"));
}

#[test]
fn making_a_login_voice_and_chat_only_ends_its_held_sessions() {
    a_login_change_drops_both_held_sessions(|| {
        k2_core::connect_users::set_role_from("lena", Role::VoiceChat).expect("demote");
    });
}

#[test]
fn a_password_reset_ends_its_held_sessions() {
    a_login_change_drops_both_held_sessions(|| k2_core::connect_users::set_password("lena", "another-password-456").expect("reset"));
}

#[test]
fn revoking_a_logins_sessions_ends_its_held_sessions() {
    a_login_change_drops_both_held_sessions(|| {
        assert!(k2_core::connect_users::revoke_user_sessions("lena") >= 1);
    });
}

#[test]
fn re_pairing_the_phone_ends_its_held_sessions() {
    a_login_change_drops_both_held_sessions(|| {
        let epoch = k2_core::connect_users::live_user_epoch("lena").expect("epoch");
        k2_core::connect_users::create_device_session("lena", epoch, PHONE, "Lena's phone", "user:lena", true).expect("pair again");
    });
}

#[test]
fn unpairing_the_phone_ends_its_held_sessions() {
    a_login_change_drops_both_held_sessions(|| {
        let id = k2_core::connect_users::device_sessions(Some("lena")).expect("devices")[0].id.clone();
        assert_eq!(k2_core::connect_users::revoke_device_session(&id, Some("lena")).expect("unpair").as_deref(), Some("lena"));
    });
}
