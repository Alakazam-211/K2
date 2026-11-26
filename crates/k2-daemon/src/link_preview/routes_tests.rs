//! `POST /cli/link-preview/fetch` (§4.1, §8 "Route and post").

use super::*;
use crate::egress::test_dns;
use crate::egress::test_util::AirgapEnv;
use crate::egress::LookupError;
use crate::link_preview::{test_ports, Limits, Resolver, Slots, MAX_SLOTS};
use crate::sources::fetch::tests::{http, Fake};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

const LOOP: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

fn engine(slots: usize) -> Engine {
    let r: Resolver = Arc::new(|_h: &str, _p: u16| Err(LookupError::Failed));
    Engine::new(Slots::new(slots), r, Limits::default())
}

fn login(name: &str) -> Who {
    Who::Login { username: name.into(), role: Role::Member }
}

fn body(url: &str) -> Vec<u8> {
    json!({ "url": url }).to_string().into_bytes()
}

fn call(who: Who, url: &str, e: &Engine, c: &Cache) -> (String, Value) {
    let a = handle_fetch_with(true, who, &body(url), e, c);
    (a.resp.status.to_string(), serde_json::from_str(&a.resp.body).expect("json body"))
}

fn page() -> Vec<u8> {
    http("200 OK", &[("Content-Type", "text/html")], b"<html><head><title>Route page</title></head></html>")
}

#[test]
fn get_answers_405() {
    let a = handle_fetch_with(false, Who::Owner, b"", &engine(MAX_SLOTS), &Cache::default());
    assert!(a.resp.status.starts_with("405"), "{}", a.resp.status);
}

#[test]
fn only_people_at_member_and_above() {
    let _a = AirgapEnv::set(false);
    let e = engine(MAX_SLOTS);
    let c = Cache::default();
    let f = Fake::start(|_| page());
    let _ports = test_ports::allow(&[f.port]);
    let url = format!("http://127.0.0.1:{}/", f.port);
    for (who, status, code) in [
        (Who::Wrong, "403", "link_preview_refused"),
        (Who::Agent { project_id: "p1".into(), session_id: "s1".into() }, "403", "not_a_person"),
        (Who::Shell { project_id: "p1".into(), session_id: "s2".into() }, "403", "not_a_person"),
        (Who::Login { username: "vc".into(), role: Role::VoiceChat }, "403", "forbidden"),
        (Who::Invalid, "401", "unauthorized"),
    ] {
        let (st, b) = call(who, &url, &e, &c);
        assert!(st.starts_with(status), "{code}: {st}");
        assert_eq!(b["code"], code);
    }
    assert_eq!(f.conns(), 0);
    assert!(c.is_empty());
}

#[test]
fn bad_bodies_are_usage() {
    let _a = AirgapEnv::set(false);
    let e = engine(MAX_SLOTS);
    let c = Cache::default();
    for b in [&b"not json"[..], b"{}", br#"{"url": 5}"#, br#"{"url": "  "}"#] {
        let a = handle_fetch_with(true, Who::Owner, b, &e, &c);
        assert!(a.resp.status.starts_with("400"), "{}", a.resp.status);
        assert!(a.resp.body.contains("\"usage\""), "{}", a.resp.body);
    }
    let big = vec![b' '; MAX_BODY + 1];
    let a = handle_fetch_with(true, Who::Owner, &big, &e, &c);
    assert!(a.resp.status.starts_with("413"));
}

#[test]
fn the_owner_switch_turns_every_fetch_off() {
    let _a = AirgapEnv::set(false);
    k2_core::app_settings::update(json!({ "linkPreviews": false })).expect("settings");
    assert!(!previews_on());
    let e = engine(MAX_SLOTS);
    let c = Cache::default();
    let f = Fake::start(|_| page());
    let _ports = test_ports::allow(&[f.port]);
    let _p = test_dns::pin("off.test", vec![test_dns::public(LOOP)]);
    let (st, b) = call(login("alice"), &format!("http://off.test:{}/", f.port), &e, &c);
    assert!(st.starts_with("403"), "{st}");
    assert_eq!(b["code"], "previews_off");
    let out = fetch_for(&PreviewCaller::Agent("p1".into()), &format!("http://off.test:{}/", f.port), &e, &c);
    assert_eq!(out.expect_err("off").code, "previews_off", "an agent's auto is off too");
    assert_eq!(f.conns(), 0);
    k2_core::app_settings::update(json!({ "linkPreviews": true })).expect("settings");
    assert!(previews_on());
}

#[test]
fn defaults_on() {
    let _a = AirgapEnv::set(false);
    assert!(previews_on(), "a server with no settings file fetches previews");
    assert!(k2_core::app_settings::AppSettings::default().link_previews);
}

#[test]
fn person_limits_answer_429_with_retry_after() {
    let _a = AirgapEnv::set(false);
    let e = engine(MAX_SLOTS);
    let c = Cache::default();
    // Refused by rule 1 before any connect, so each call is quick.
    for i in 0..PERSON_PER_SECOND {
        let (st, _) = call(login("burst"), &format!("http://x.test:8080/{i}"), &e, &c);
        assert!(st.starts_with("400"), "{i}: {st}");
    }
    let a = handle_fetch_with(true, login("burst"), &body("http://x.test:8080/over"), &e, &c);
    assert!(a.resp.status.starts_with("429"), "{}", a.resp.status);
    assert!(a.resp.body.contains("rate_limited"));
    assert_eq!(a.retry_after, Some(1));
    // Another person is unaffected.
    let (st, _) = call(login("calm"), "http://x.test:8080/", &e, &c);
    assert!(st.starts_with("400"), "{st}");
}

#[test]
fn the_cache_is_per_caller_and_the_answer_carries_the_jpeg() {
    let _a = AirgapEnv::set(false);
    let e = engine(MAX_SLOTS);
    let c = Cache::default();
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(100, 60, image::Rgb([200, 30, 30])))
        .write_to(&mut png, image::ImageFormat::Png)
        .expect("png");
    let png = png.into_inner();
    let pic = Fake::start(move |_| http("200 OK", &[("Content-Type", "image/png")], &png));
    let pp = pic.port;
    let site = Fake::start(move |_| {
        http(
            "200 OK",
            &[("Content-Type", "text/html")],
            format!("<head><title>Cached</title><meta property=og:image content='http://pic.test:{pp}/a.png'></head>").as_bytes(),
        )
    });
    let _ports = test_ports::allow(&[site.port, pic.port]);
    let _p1 = test_dns::pin("site.test", vec![test_dns::public(LOOP)]);
    let _p2 = test_dns::pin("pic.test", vec![test_dns::public(LOOP)]);
    let url = format!("http://site.test:{}/a", site.port);
    let (st, a1) = call(login("ann"), &url, &e, &c);
    assert!(st.starts_with("200"), "{st} {a1}");
    assert_eq!((a1["ok"].clone(), a1["cached"].clone()), (json!(true), json!(false)));
    assert_eq!(a1["preview"]["title"], "Cached");
    assert_eq!(a1["preview"]["url"], url);
    let img = &a1["preview"]["image"];
    assert_eq!((img["width"].clone(), img["height"].clone(), img["mime"].clone()), (json!(100), json!(60), json!("image/jpeg")));
    let jpeg = base64::engine::general_purpose::STANDARD.decode(img["base64"].as_str().expect("base64")).expect("b64");
    assert!(jpeg.starts_with(&[0xFF, 0xD8, 0xFF]));
    assert_eq!(img["ref"], json!(k2_core::overlay::link_preview::ref_for(&jpeg)));
    let (_, a2) = call(login("ann"), &url, &e, &c);
    assert_eq!(a2["cached"], json!(true), "A's second call hits");
    assert_eq!(site.conns(), 1);
    let (_, b1) = call(login("ben"), &url, &e, &c);
    assert_eq!(b1["cached"], json!(false), "caller B misses where A hit");
    assert_eq!(site.conns(), 2);
    assert!(c.picture("login:ann", &url, img["ref"].as_str().expect("ref")).is_some());
}

#[test]
fn people_other_than_the_owner_get_one_answer_for_private_and_unreachable() {
    let _a = AirgapEnv::set(false);
    let e = engine(MAX_SLOTS);
    let c = Cache::default();
    let _p = test_dns::pin("intranet.test", vec![test_dns::plain("10.20.30.40".parse().expect("ip"))]);
    let mut answers = Vec::new();
    for url in ["http://10.0.0.1/", "http://intranet.test/", "http://no-such-name.test/"] {
        let (st, b) = call(login("member"), url, &e, &c);
        assert!(st.starts_with("422"), "{url}: {st}");
        answers.push((b["code"].clone(), b["reason"].clone(), b["hint"].clone()));
    }
    assert!(answers.windows(2).all(|w| w[0] == w[1]), "one answer: {answers:?}");
    assert_eq!(answers[0].1, json!("unreachable"));
    // The owner sees the real codes.
    let (st, b) = call(Who::Owner, "http://10.0.0.2/", &e, &c);
    assert!(st.starts_with("403"), "{st}");
    assert_eq!(b["code"], "address_not_allowed");
    let (st, b) = call(Who::Owner, "http://no-such-name-2.test/", &e, &c);
    assert!(st.starts_with("502"), "{st}");
    assert_eq!(b["code"], "upstream_error");
}

#[test]
fn busy_is_503_and_never_cached() {
    let _a = AirgapEnv::set(false);
    let e = engine(0);
    let c = Cache::default();
    let (st, b) = call(login("zed"), "https://example.com/story", &e, &c);
    assert!(st.starts_with("503"), "{st}");
    assert_eq!(b["code"], "busy");
    assert!(c.is_empty());
}

#[test]
fn two_slots_per_caller() {
    let s = CallerSlots { held: parking_lot::Mutex::new(HashMap::new()) };
    let a = s.take("login:a").expect("1");
    let b = s.take("login:a").expect("2");
    assert!(s.take("login:a").is_none(), "a third at once is refused");
    assert!(s.take("login:b").is_some(), "another caller has its own");
    drop(a);
    let c = s.take("login:a").expect("freed");
    drop((b, c));
    assert!(s.held.lock().is_empty());
}

#[test]
fn the_feature_key_is_advertised() {
    assert!(crate::boot_status::features().contains(&k2_core::overlay::link_preview::FEATURE));
}
