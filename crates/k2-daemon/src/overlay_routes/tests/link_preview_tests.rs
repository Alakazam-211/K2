//! link-preview-v1 on `POST /cli/thread/post` and the picture door
//! (`prd-link-previews-v1` §5, §8 "Route and post").

use super::*;
use crate::egress::test_dns;
use crate::egress::test_util::AirgapEnv;
use crate::link_preview::{cache, picture_from, test_ports, Fetched};
use crate::sources::fetch::tests::{http, Fake};
use k2_core::overlay::link_preview::LinkPreview;
use std::net::{IpAddr, Ipv4Addr};

const LOOP: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

fn room(prefix: &str) -> (String, String) {
    let handle = format!("{prefix}{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    pin(&project_id, &uuid::Uuid::new_v4().to_string());
    let root = crate::thread_attachments::project_root(&project_id).expect("root");
    std::fs::create_dir_all(root.join(".k2/downloads")).expect("downloads dir");
    (handle, project_id)
}

fn ok_body(resp: &CliResponse) -> serde_json::Value {
    assert_eq!(resp.status, "200 OK", "{}", resp.body);
    json_body(resp)
}

fn doc_of(handle: &str, id: &str) -> serde_json::Value {
    let page = json_body(&dispatch("/cli/thread", &params_of(&[("addr", handle), ("limit", "0")])).expect("GET /cli/thread"));
    page["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|i| i["id"] == id)
        .unwrap_or_else(|| panic!("no item {id} in {handle}"))["doc"]
        .clone()
}

fn door(addr: &str, id: &str) -> CliResponse {
    dispatch(link_preview_post::door::ROUTE, &params_of(&[("addr", addr), ("id", id)])).expect("routed")
}

/// A JPEG K2 made, cached as `caller`'s fetch of `url`; returns its ref.
fn cached_picture(caller: &str, url: &str) -> (String, Vec<u8>) {
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(120, 63, image::Rgb([20, 120, 220])))
        .write_to(&mut png, image::ImageFormat::Png)
        .expect("png");
    let pic = picture_from(&png.into_inner()).expect("picture");
    let mut preview = LinkPreview::build(url, None, Some("Cached title"), None, None).expect("preview");
    preview.image = Some(pic.image_field());
    cache::global().put(caller, url, Ok(Fetched { preview, picture: Some(pic.clone()) }));
    (pic.reference, pic.jpeg)
}

#[test]
fn a_persons_preview_is_cleaned_stored_and_its_picture_served() {
    let _a = AirgapEnv::set(false);
    let (handle, _) = room("lpok");
    let url = "https://example.com/story?id=7";
    let (reference, jpeg) = cached_picture("owner", url);
    let preview = serde_json::json!({
        "url": url,
        "title": "The \u{202e}story",
        "siteName": "Example\nNews",
        "description": "d",
        "image": {"ref": reference, "width": 600, "height": 600, "mime": "image/jpeg", "base64": "ignored"}
    });
    let answer = ok_body(&post_json(
        "/cli/thread/post",
        &HashMap::new(),
        serde_json::json!({ "addr": handle, "text": format!("Read this: {url}."), "linkPreview": preview }),
    ));
    assert!(answer.get("linkPreviewImageDropped").is_none(), "{answer}");
    let id = answer["id"].as_str().expect("id").to_string();
    let doc = doc_of(&handle, &id);
    let lp = &doc["linkPreview"];
    assert_eq!(lp["url"], url);
    assert_eq!(lp["title"], "The story", "controls stripped: {lp}");
    assert_eq!(lp["siteName"], "Example News");
    assert_eq!(lp["image"]["ref"], reference.as_str());
    assert_eq!((lp["image"]["width"].clone(), lp["image"]["height"].clone()), (serde_json::json!(120), serde_json::json!(63)), "the daemon's own size, not the client's claim");
    assert!(lp["image"].get("base64").is_none(), "bytes never ride a doc: {lp}");
    let pic = ok_body(&door(&handle, &id));
    assert_eq!(pic["ref"], reference.as_str());
    assert_eq!(pic["mime"], "image/jpeg");
    let bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, pic["base64"].as_str().expect("b64")).expect("b64");
    assert_eq!(bytes, jpeg);
}

#[test]
fn a_stale_ref_or_another_callers_ref_drops_only_the_picture() {
    let _a = AirgapEnv::set(false);
    let (handle, _) = room("lpstale");
    let url = "https://example.com/a";
    // Another caller's fetch of the same URL.
    let (theirs, _) = cached_picture("login:bob", url);
    for reference in [theirs.clone(), format!("lp:sha256-{}", "0".repeat(64))] {
        let answer = ok_body(&post_json(
            "/cli/thread/post",
            &HashMap::new(),
            serde_json::json!({ "addr": handle, "text": format!("see {url}"), "linkPreview": {
                "url": url, "title": "T", "image": {"ref": reference, "width": 10, "height": 10, "mime": "image/jpeg"}
            }}),
        ));
        assert_eq!(answer["linkPreviewImageDropped"], serde_json::json!({"code": "stale"}), "{answer}");
        let id = answer["id"].as_str().expect("id");
        let doc = doc_of(&handle, id);
        assert_eq!(doc["linkPreview"]["title"], "T", "the text still rides");
        assert!(doc["linkPreview"].get("image").is_none(), "{doc}");
        assert_error_code(&door(&handle, id), "404 Not Found", "no_image");
    }
    // A ref this caller made for ANOTHER URL is dropped too.
    let (mine_other, _) = cached_picture("owner", "https://example.com/other");
    let answer = ok_body(&post_json(
        "/cli/thread/post",
        &HashMap::new(),
        serde_json::json!({ "addr": handle, "text": format!("see {url}"), "linkPreview": {
            "url": url, "image": {"ref": mine_other, "width": 10, "height": 10, "mime": "image/jpeg"}
        }}),
    ));
    assert_eq!(answer["linkPreviewImageDropped"], serde_json::json!({"code": "stale"}), "{answer}");
}

#[test]
fn the_url_must_be_in_the_senders_own_words_and_bad_objects_are_400() {
    let _a = AirgapEnv::set(false);
    let (handle, _) = room("lpd5");
    let before = json_body(&dispatch("/cli/thread", &params_of(&[("addr", &handle), ("limit", "0")])).expect("GET"))["items"]
        .as_array()
        .map(Vec::len)
        .unwrap_or(0);
    for (preview, code) in [
        (serde_json::json!({"url": "https://evil.test/"}), "link_preview_not_in_text"),
        (serde_json::json!({"url": "https://example.com/a?b=1"}), "link_preview_not_in_text"),
        (serde_json::json!({"url": "javascript:alert(1)"}), "bad_url"),
        (serde_json::json!({"title": "no url"}), "bad_link_preview"),
        (serde_json::json!({"url": "https://example.com/a", "image": {"ref": "x", "width": 0, "height": 1, "mime": "image/jpeg"}}), "bad_link_preview"),
    ] {
        let r = post_json(
            "/cli/thread/post",
            &HashMap::new(),
            serde_json::json!({ "addr": handle, "text": "only https://example.com/a here", "linkPreview": preview }),
        );
        assert_error_code(&r, "400 Bad Request", code);
    }
    for wrong in [serde_json::json!([1]), serde_json::json!(5), serde_json::json!(true)] {
        let r = post_json("/cli/thread/post", &HashMap::new(), serde_json::json!({ "addr": handle, "text": "x https://example.com/a", "linkPreview": wrong }));
        assert_error_code(&r, "400 Bad Request", "usage");
    }
    let r = post_json("/cli/thread/post", &HashMap::new(), serde_json::json!({ "addr": handle, "text": "x", "linkPreview": "sure" }));
    assert_error_code(&r, "400 Bad Request", "usage");
    let after = json_body(&dispatch("/cli/thread", &params_of(&[("addr", &handle), ("limit", "0")])).expect("GET"))["items"]
        .as_array()
        .map(Vec::len)
        .unwrap_or(0);
    assert_eq!(before, after, "nothing was stored");
}

#[test]
fn a_reply_checks_the_link_against_the_words_not_the_quote() {
    let _a = AirgapEnv::set(false);
    let (handle, project_id) = room("lpreply");
    let first = ok_body(&post_json(
        "/cli/thread/post",
        &passport_params(&project_id, &handle),
        serde_json::json!({ "addr": handle, "via": "thread", "text": "earlier: https://quoted.example/x" }),
    ));
    let seq = first["seq"].as_i64().expect("seq");
    // The quoted link is in the stored body (K2's quote) but not the words.
    let r = post_json(
        "/cli/thread/post",
        &HashMap::new(),
        serde_json::json!({ "addr": handle, "text": "agreed", "replyTo": seq, "linkPreview": {"url": "https://quoted.example/x"} }),
    );
    assert_error_code(&r, "400 Bad Request", "link_preview_not_in_text");
}

#[test]
fn an_app_pass_is_refused_in_every_form() {
    let _a = AirgapEnv::set(false);
    let (handle, project_id) = room("lpguest");
    let pass = || skin_pass(std::slice::from_ref(&project_id));
    let json_bodies = [
        serde_json::json!({ "addr": handle, "text": "x https://example.com/", "linkPreview": {"url": "https://example.com/"} }),
        serde_json::json!({ "addr": handle, "text": "x https://example.com/", "linkPreview": "auto" }),
    ];
    for b in json_bodies {
        let r = with_request_skin(Some(pass()), || dispatch_post("/cli/thread/post", &HashMap::new(), b.to_string().as_bytes()));
        assert_error_code(&r, "403 Forbidden", "link_preview_refused");
    }
    let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    for form in [
        format!("addr={}&text={}&linkPreview=auto", enc(&handle), enc("x https://example.com/")),
        format!("addr={}&text={}&linkPreview={}", enc(&handle), enc("x https://example.com/"), enc(r#"{"url":"https://example.com/"}"#)),
    ] {
        let r = with_request_skin(Some(pass()), || dispatch_post("/cli/thread/post", &HashMap::new(), form.as_bytes()));
        assert_error_code(&r, "403 Forbidden", "link_preview_refused");
    }
    // The query form too.
    let q = params_of(&[("linkPreview", "auto")]);
    let r = with_request_skin(Some(pass()), || {
        dispatch_post("/cli/thread/post", &q, serde_json::json!({ "addr": handle, "text": "x https://example.com/" }).to_string().as_bytes())
    });
    assert_error_code(&r, "403 Forbidden", "link_preview_refused");
    // Without the field the guest still posts.
    let r = with_request_skin(Some(pass()), || {
        dispatch_post("/cli/thread/post", &HashMap::new(), serde_json::json!({ "addr": handle, "text": "plain words" }).to_string().as_bytes())
    });
    assert_eq!(r.status, "200 OK", "{}", r.body);
}

#[test]
fn agents_ask_with_auto_only_and_auto_is_rate_limited_but_never_blocks() {
    let _a = AirgapEnv::set(false);
    let (handle, project_id) = room("lpagent");
    let r = post_json(
        "/cli/thread/post",
        &passport_params(&project_id, &handle),
        serde_json::json!({ "addr": handle, "via": "thread", "text": "x https://example.com/", "linkPreview": {"url": "https://example.com/", "title": "agent words"} }),
    );
    assert_error_code(&r, "403 Forbidden", "link_preview_auto_only");

    let site = Fake::start(|_| http("200 OK", &[("Content-Type", "text/html")], b"<head><title>Agent page</title></head>"));
    let _ports = test_ports::allow(&[site.port]);
    let _p = test_dns::pin("agent-page.test", vec![test_dns::public(LOOP)]);
    let link = format!("http://agent-page.test:{}/news", site.port);
    let mut stored = 0;
    for i in 0..crate::link_preview::routes::AGENT_PER_MINUTE {
        let answer = ok_body(&post_json(
            "/cli/thread/post",
            &passport_params(&project_id, &handle),
            serde_json::json!({ "addr": handle, "via": "thread", "text": format!("{i}: {link}"), "linkPreview": "auto" }),
        ));
        assert!(answer.get("linkPreviewRefused").is_none(), "{i}: {answer}");
        let doc = doc_of(&handle, answer["id"].as_str().expect("id"));
        assert_eq!(doc["linkPreview"]["title"], "Agent page", "{doc}");
        assert_eq!(doc["linkPreview"]["url"], link.as_str());
        stored += 1;
    }
    assert_eq!(site.conns(), 1, "the rest came from this agent's cache");
    let answer = ok_body(&post_json(
        "/cli/thread/post",
        &passport_params(&project_id, &handle),
        serde_json::json!({ "addr": handle, "via": "thread", "text": format!("11th: {link}"), "linkPreview": "auto" }),
    ));
    assert_eq!(answer["linkPreviewRefused"], serde_json::json!({"code": "rate_limited"}), "{answer}");
    let doc = doc_of(&handle, answer["id"].as_str().expect("id"));
    assert!(doc.get("linkPreview").is_none(), "the post still went, without a card: {doc}");
    assert_eq!(stored, 10);
}

#[test]
fn auto_skips_one_time_links_and_words_without_a_link() {
    let _a = AirgapEnv::set(false);
    let (handle, _) = room("lpskip");
    for (text, code) in [("reset it: https://example.com/reset/abc", "sensitive_link"), ("no link here", "no_link")] {
        let answer = ok_body(&post_json("/cli/thread/post", &HashMap::new(), serde_json::json!({ "addr": handle, "text": text, "linkPreview": "auto" })));
        assert_eq!(answer["linkPreviewRefused"], serde_json::json!({"code": code}), "{answer}");
        assert!(doc_of(&handle, answer["id"].as_str().expect("id")).get("linkPreview").is_none());
    }
}

#[test]
fn deleting_the_message_removes_the_picture_and_the_preview() {
    let _a = AirgapEnv::set(false);
    let (handle, _) = room("lpdel");
    let url = "https://example.com/del";
    let (reference, _) = cached_picture("owner", url);
    let answer = ok_body(&post_json(
        "/cli/thread/post",
        &HashMap::new(),
        serde_json::json!({ "addr": handle, "via": "compose", "text": format!("bye {url}"), "linkPreview": {"url": url, "image": {"ref": reference, "width": 1, "height": 1, "mime": "image/jpeg"}} }),
    ));
    let id = answer["id"].as_str().expect("id").to_string();
    ok_body(&door(&handle, &id));
    assert!(k2_core::overlay::link_preview_image(&id).expect("read").is_some());
    let r = post_json(message_delete::ROUTE, &HashMap::new(), serde_json::json!({ "addr": handle, "id": id }));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert!(k2_core::overlay::link_preview_image(&id).expect("read").is_none(), "the row went in the delete's write");
    assert_error_code(&door(&handle, &id), "404 Not Found", "no_image");
    let doc = doc_of(&handle, &id);
    assert!(doc.get("linkPreview").is_none(), "the tombstone has no preview: {doc}");
}

#[test]
fn a_reader_of_one_thread_cant_fetch_another_threads_picture() {
    let _a = AirgapEnv::set(false);
    let (a, _) = room("lpdoora");
    let (b, b_project) = room("lpdoorb");
    let url = "https://example.com/b";
    let (reference, _) = cached_picture("owner", url);
    let answer = ok_body(&post_json(
        "/cli/thread/post",
        &HashMap::new(),
        serde_json::json!({ "addr": b, "text": format!("b {url}"), "linkPreview": {"url": url, "image": {"ref": reference, "width": 1, "height": 1, "mime": "image/jpeg"}} }),
    ));
    let id = answer["id"].as_str().expect("id").to_string();
    ok_body(&door(&b, &id));
    assert_error_code(&door(&a, &id), "404 Not Found", "no_image");
    // An agent of Thread A can't read Thread B's door either.
    let a_project: String = k2_core::db::shared()
        .lock()
        .query_row("SELECT id FROM projects WHERE handle = ?1", params![a], |r| r.get(0))
        .expect("a id");
    let mut q = passport_params(&a_project, &a);
    q.insert("addr".into(), b.clone());
    q.insert("id".into(), id.clone());
    let r = dispatch(link_preview_post::door::ROUTE, &q).expect("routed");
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    assert_ne!(a_project, b_project);
    // An App pass is refused at the door.
    let r = with_request_skin(Some(skin_pass(std::slice::from_ref(&b_project))), || door(&b, &id));
    assert_error_code(&r, "403 Forbidden", "link_preview_refused");
}

#[test]
fn a_guest_reads_the_text_but_never_the_picture() {
    let _a = AirgapEnv::set(false);
    let (handle, project_id) = room("lpview");
    let url = "https://example.com/v";
    let (reference, _) = cached_picture("owner", url);
    let answer = ok_body(&post_json(
        "/cli/thread/post",
        &HashMap::new(),
        serde_json::json!({ "addr": handle, "text": format!("v {url}"), "linkPreview": {"url": url, "title": "Shown", "image": {"ref": reference, "width": 1, "height": 1, "mime": "image/jpeg"}} }),
    ));
    let id = answer["id"].as_str().expect("id").to_string();
    assert!(doc_of(&handle, &id)["linkPreview"].get("image").is_some(), "the owner sees it");
    let page = with_request_skin(Some(skin_pass(std::slice::from_ref(&project_id))), || {
        json_body(&dispatch("/cli/thread", &params_of(&[("addr", &handle), ("limit", "0")])).expect("guest GET"))
    });
    let doc = page["items"].as_array().expect("items").iter().find(|i| i["id"] == id.as_str()).expect("item")["doc"].clone();
    assert_eq!(doc["linkPreview"]["title"], "Shown");
    assert!(doc["linkPreview"].get("image").is_none(), "{doc}");
}

#[test]
fn a_retry_with_a_different_preview_is_the_same_post() {
    let _a = AirgapEnv::set(false);
    let (handle, _) = room("lpidem");
    let first = ok_body(&post_json(
        "/cli/thread/post",
        &HashMap::new(),
        serde_json::json!({ "addr": handle, "text": "x https://example.com/i", "clientMsgId": "lp-retry-1", "linkPreview": {"url": "https://example.com/i", "title": "one"} }),
    ));
    let again = ok_body(&post_json(
        "/cli/thread/post",
        &HashMap::new(),
        serde_json::json!({ "addr": handle, "text": "x https://example.com/i", "clientMsgId": "lp-retry-1", "linkPreview": {"url": "https://example.com/i", "title": "two"} }),
    ));
    assert_eq!(again["id"], first["id"]);
    assert_eq!(again["duplicate"], serde_json::json!(true), "{again}");
    assert!(again.get("mismatch").is_none_or(|m| m == &serde_json::json!(false)), "linkPreview isn't in the body hash: {again}");
}

#[test]
fn a_post_without_a_preview_is_unchanged() {
    let _a = AirgapEnv::set(false);
    let (handle, _) = room("lpnone");
    let answer = ok_body(&post_json("/cli/thread/post", &HashMap::new(), serde_json::json!({ "addr": handle, "text": "https://example.com/ plain" })));
    let doc = doc_of(&handle, answer["id"].as_str().expect("id"));
    assert!(doc.get("linkPreview").is_none(), "{doc}");
    assert!(answer.get("linkPreviewRefused").is_none() && answer.get("linkPreviewImageDropped").is_none());
}

#[test]
fn an_agents_read_labels_the_card_as_untrusted_page_text() {
    let _a = AirgapEnv::set(false);
    let (handle, project_id) = room("lplabel");
    let answer = ok_body(&post_json(
        "/cli/thread/post",
        &HashMap::new(),
        serde_json::json!({ "addr": handle, "text": "see https://example.com/l", "linkPreview": {"url": "https://example.com/l", "title": "Page words"} }),
    ));
    let id = answer["id"].as_str().expect("id").to_string();
    assert!(doc_of(&handle, &id)["linkPreview"].get("untrusted").is_none(), "a person's read is unchanged");
    let principal = crate::session_token::HookPrincipal { workspace_uuid: project_id.clone(), agent_address: handle.clone() };
    let page = crate::caller_workspace::with_request_principal(Some(principal), || {
        let mut q = passport_params(&project_id, &handle);
        q.insert("addr".into(), handle.clone());
        q.insert("limit".into(), "0".into());
        json_body(&dispatch("/cli/thread", &q).expect("agent GET"))
    });
    let doc = page["items"].as_array().expect("items").iter().find(|i| i["id"] == id.as_str()).expect("item")["doc"].clone();
    assert_eq!(doc["linkPreview"]["untrusted"], link_preview_post::UNTRUSTED_NOTE, "{doc}");
    assert_eq!(doc["linkPreview"]["title"], "Page words");
}
