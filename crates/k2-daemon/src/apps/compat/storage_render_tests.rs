//! Image transforms without Postgres: storage-api's option rules and
//! words, imgproxy's geometry, the caps, the codecs and the cache. The
//! door's routes are in `storage_door_tests.rs`; whole requests against a
//! real Postgres in `storage_real_pg.rs`; the diff against storage-api +
//! imgproxy in `storage_oracle.rs`.

use std::collections::HashMap;

use image::{GenericImageView, ImageEncoder, Rgb, RgbImage};
use serde_json::json;

use super::*;

fn q(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn tq(pairs: &[(&str, &str)]) -> Transform {
    Transform::from_query(&q(pairs)).unwrap_or_else(|e| panic!("{pairs:?}: {e}"))
}

fn refused(pairs: &[(&str, &str)]) -> String {
    let e = Transform::from_query(&q(pairs)).expect_err("refused");
    assert_eq!((e.code, e.status, e.http_status()), ("InvalidRequest", 400, 400), "{e}");
    e.message
}

/// A 4-quadrant test image: red, green, blue, white.
fn quadrants(w: u32, h: u32) -> RgbImage {
    RgbImage::from_fn(w, h, |x, y| match (x < w / 2, y < h / 2) {
        (true, true) => Rgb([255, 0, 0]),
        (false, true) => Rgb([0, 255, 0]),
        (true, false) => Rgb([0, 0, 255]),
        (false, false) => Rgb([255, 255, 255]),
    })
}

/// A noisy picture (xorshift per pixel): every block has detail, so an
/// encoder's quality shows in its size and PNG can't squeeze it small.
fn busy(w: u32, h: u32) -> RgbImage {
    RgbImage::from_fn(w, h, |x, y| {
        let mut s = (x.wrapping_mul(0x9E37_79B9) ^ y.wrapping_mul(0x85EB_CA6B)) | 1;
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        Rgb([s as u8, (s >> 8) as u8, (s >> 16) as u8])
    })
}

fn encode(img: &RgbImage, f: ImageFormat) -> Vec<u8> {
    let mut out = Vec::new();
    DynamicImage::ImageRgb8(img.clone()).write_to(Cursor::new(&mut out), f).expect("encode the source");
    out
}

fn jpeg(img: &RgbImage, quality: u8, exif: Option<Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
    if let Some(x) = exif {
        enc.set_exif_metadata(x).expect("exif");
    }
    DynamicImage::ImageRgb8(img.clone()).write_with_encoder(enc).expect("encode jpeg");
    out
}

fn decoded(r: &Rendered) -> DynamicImage {
    image::load_from_memory_with_format(&r.bytes, r.format).unwrap_or_else(|e| panic!("the rendering decodes as {:?}: {e}", r.format))
}

// ── options ──────────────────────────────────────────────────────────

#[test]
fn options_follow_storage_apis_schema_and_words() {
    let t = tq(&[("width", "100"), ("height", "50"), ("resize", "contain"), ("quality", "60"), ("format", "origin")]);
    assert_eq!((t.width, t.height, t.resize, t.quality, t.format), (100, 50, Some(Resize::Contain), Some(60), Some(OutFormat::Origin)));
    assert_eq!(tq(&[]), Transform::default(), "nothing asked is the source as it is");
    assert_eq!(tq(&[("width", "0")]).dims(), (0, 0), "0 is 'not given', as storage-api reads it");

    assert_eq!(refused(&[("width", "1.5")]), "querystring/width must be integer");
    assert_eq!(refused(&[("width", "abc")]), "querystring/width must be integer");
    assert_eq!(refused(&[("height", "-1")]), "querystring/height must be >= 0");
    assert_eq!(refused(&[("quality", "19")]), "querystring/quality must be >= 20");
    assert_eq!(refused(&[("quality", "101")]), "querystring/quality must be <= 100");
    assert_eq!(refused(&[("resize", "crop")]), "querystring/resize must be equal to one of the allowed values");
    assert_eq!(refused(&[("format", "png")]), "querystring/format must be equal to one of the allowed values");
    assert_eq!(refused(&[("gravity", "middle")]), "querystring/gravity must be equal to one of the allowed values");
    assert_eq!(refused(&[("gravity", "fp"), ("y_offset", "0.5")]), "querystring must have required property 'x_offset'");
    assert_eq!(refused(&[("gravity", "fp"), ("x_offset", "1.5"), ("y_offset", "0.5")]), "querystring/x_offset must be <= 1");
    // The schema's order: height is checked before width.
    assert_eq!(refused(&[("width", "x"), ("height", "y")]), "querystring/height must be integer");

    let body = json!({"width": 1.5});
    let e = Transform::from_body(body.as_object().expect("object")).expect_err("a body's non-integer");
    assert_eq!(e.message, "body/transform/width must be integer");
    let body = json!({"width": "120", "resize": "fill"});
    let t = Transform::from_body(body.as_object().expect("object")).expect("a numeric string is coerced");
    assert_eq!((t.width, t.resize), (120, Some(Resize::Fill)));
}

#[test]
fn sizes_clamp_to_supabases_limit_and_segments_match_storage_api() {
    let t = tq(&[("width", "5000"), ("height", "100")]);
    assert_eq!(t.dims(), (MAX_DIM, 100), "clamped, never refused (storage-api's clamp)");
    assert_eq!(t.segments(false).join(","), "height:100,width:2500,resizing_type:fill", "imgproxy's words for cover");
    assert_eq!(tq(&[("width", "10"), ("resize", "contain")]).segments(false).join(","), "width:10,resizing_type:fit");
    assert_eq!(tq(&[("width", "10"), ("resize", "fill")]).segments(false).join(","), "width:10,resizing_type:force");
    assert_eq!(tq(&[("quality", "50"), ("format", "webp")]).segments(false).join(","), "quality:50,format:webp", "no resize without a size");
    assert_eq!(tq(&[("format", "origin")]).segments(false), Vec::<String>::new(), "origin is no segment");
    assert_eq!(tq(&[("width", "10"), ("gravity", "no")]).segments(false).join(","), "width:10,resizing_type:fill,gravity:no");
}

#[test]
fn a_signed_links_transform_round_trips_and_its_format_has_its_own_claim() {
    let t = tq(&[("width", "3000"), ("height", "100"), ("quality", "70"), ("format", "webp")]);
    let (tr, f) = t.token_claims();
    assert_eq!(tr.as_deref(), Some("height:100,width:2500,resize:cover,quality:70"), "storage-api's keepOriginal string, clamped");
    assert_eq!(f.as_deref(), Some("webp"));
    let back = Transform::from_token(tr.as_deref().expect("claims"), f.as_deref());
    assert_eq!((back.width, back.height, back.resize, back.quality, back.format), (2500, 100, Some(Resize::Cover), Some(70), Some(OutFormat::Webp)));
    assert_eq!(cache_key(&back), cache_key(&t), "the token's transform renders the same file as the query's");
    // format: origin alone is no transformations string, only the claim.
    assert_eq!(tq(&[("format", "origin")]).token_claims(), (None, Some("origin".to_string())));
    assert_eq!(Transform::default().token_claims(), (None, None));
    // Lenient as storage-api's parser: junk parts are skipped.
    let j = Transform::from_token("width:,height:40,bogus:1,,resize:nope", None);
    assert_eq!((j.width, j.height, j.resize), (0, 40, None));
}

#[test]
fn what_isnt_rendered_is_refused_by_name() {
    let e = tq(&[("format", "avif")]).check_supported().expect_err("avif");
    assert_eq!(e.code, "NotSupported");
    assert!(e.message.contains("AVIF"), "{}", e.message);
    let e = tq(&[("gravity", "sm")]).check_supported().expect_err("smart gravity");
    assert_eq!(e.code, "NotSupported");
    tq(&[("width", "10"), ("format", "webp"), ("gravity", "fp"), ("x_offset", "0.2"), ("y_offset", "0.8")]).check_supported().expect("supported");
}

// ── geometry ─────────────────────────────────────────────────────────

fn p(src: (u32, u32), pairs: &[(&str, &str)]) -> Plan {
    plan(src, &tq(pairs))
}

#[test]
fn geometry_is_imgproxys() {
    // One side: the other follows the aspect, in every mode.
    for r in ["cover", "contain", "fill"] {
        assert_eq!(p((400, 300), &[("width", "200"), ("resize", r)]), Plan { scaled: (200, 150), crop: None }, "{r}");
        assert_eq!(p((400, 300), &[("height", "150"), ("resize", r)]), Plan { scaled: (200, 150), crop: None }, "{r}");
    }
    // cover: scale to cover the box, crop the middle.
    assert_eq!(p((400, 300), &[("width", "100"), ("height", "100")]), Plan { scaled: (133, 100), crop: Some((17, 0, 100, 100)) });
    // contain: fit inside it.
    assert_eq!(p((400, 300), &[("width", "100"), ("height", "100"), ("resize", "contain")]), Plan { scaled: (100, 75), crop: None });
    // fill: stretch to it.
    assert_eq!(p((400, 300), &[("width", "100"), ("height", "100"), ("resize", "fill")]), Plan { scaled: (100, 100), crop: None });
    // No size: the source as it is.
    assert_eq!(p((400, 300), &[("quality", "50")]), Plan { scaled: (400, 300), crop: None });
}

#[test]
fn nothing_is_enlarged() {
    assert_eq!(p((100, 50), &[("width", "400")]), Plan { scaled: (100, 50), crop: None });
    assert_eq!(p((100, 50), &[("width", "400"), ("height", "400"), ("resize", "contain")]), Plan { scaled: (100, 50), crop: None });
    // cover: the box keeps its aspect and shrinks to the source's scale.
    assert_eq!(p((100, 50), &[("width", "200"), ("height", "200")]), Plan { scaled: (100, 50), crop: Some((25, 0, 50, 50)) });
    // fill: the box shrinks until no side grows.
    assert_eq!(p((100, 50), &[("width", "200"), ("height", "50"), ("resize", "fill")]), Plan { scaled: (100, 25), crop: None });
}

#[test]
fn gravity_places_the_crop() {
    // A portrait source covered into a square: 100x133, 33 rows to lose.
    fn with(extra: &[(&str, &str)]) -> (u32, u32, u32, u32) {
        let mut v = vec![("width", "100"), ("height", "100")];
        v.extend_from_slice(extra);
        p((300, 400), &v).crop.expect("a crop")
    }
    assert_eq!(with(&[]), (0, 17, 100, 100), "centre by default");
    assert_eq!(with(&[("gravity", "ce")]), (0, 17, 100, 100));
    assert_eq!(with(&[("gravity", "no")]), (0, 0, 100, 100));
    assert_eq!(with(&[("gravity", "so")]), (0, 33, 100, 100));
    assert_eq!(with(&[("gravity", "no"), ("y_offset", "10")]), (0, 10, 100, 100), "pixels from the top");
    assert_eq!(with(&[("gravity", "so"), ("y_offset", "0.1")]), (0, 20, 100, 100), "a share of the side from the bottom");
    assert_eq!(with(&[("gravity", "fp"), ("x_offset", "0"), ("y_offset", "1")]), (0, 33, 100, 100), "a focal point at the edge is clamped");
    assert_eq!(with(&[("gravity", "fp"), ("x_offset", "0.5"), ("y_offset", "0.3")]), (0, 0, 100, 100), "40 - 50 is clamped to 0");
    // A landscape one, east and west.
    let l = |g: &str| p((400, 300), &[("width", "100"), ("height", "100"), ("gravity", g)]).crop.expect("crop");
    assert_eq!(l("we"), (0, 0, 100, 100));
    assert_eq!(l("ea"), (33, 0, 100, 100));
}

// ── rendering ────────────────────────────────────────────────────────

#[test]
fn a_png_is_covered_cropped_and_stays_png() {
    let src = encode(&quadrants(400, 300), ImageFormat::Png);
    let r = render(&src, &tq(&[("width", "100"), ("height", "100")])).expect("render");
    assert_eq!((r.format, r.mime()), (ImageFormat::Png, "image/png"));
    let out = decoded(&r).to_rgb8();
    assert_eq!(out.dimensions(), (100, 100));
    // The middle crop keeps all four quadrants: top-left red, bottom-right white.
    assert_eq!(out.get_pixel(5, 5), &Rgb([255, 0, 0]));
    assert_eq!(out.get_pixel(94, 94), &Rgb([255, 255, 255]));
}

#[test]
fn a_jpeg_keeps_its_format_and_quality_bites() {
    let src = jpeg(&busy(800, 600), 95, None);
    let lo = render(&src, &tq(&[("width", "400"), ("quality", "20")])).expect("q20");
    let hi = render(&src, &tq(&[("width", "400"), ("quality", "100")])).expect("q100");
    let dflt = render(&src, &tq(&[("width", "400")])).expect("default quality");
    assert_eq!((lo.format, lo.mime()), (ImageFormat::Jpeg, "image/jpeg"));
    assert_eq!(decoded(&lo).dimensions(), (400, 300));
    assert!(lo.bytes.len() < dflt.bytes.len() && dflt.bytes.len() < hi.bytes.len(), "quality reaches the encoder: {} < {} < {}", lo.bytes.len(), dflt.bytes.len(), hi.bytes.len());
}

#[test]
fn format_webp_makes_webp() {
    let src = jpeg(&quadrants(200, 100), 90, None);
    let r = render(&src, &tq(&[("width", "50"), ("format", "webp")])).expect("webp");
    assert_eq!((r.format, r.mime()), (ImageFormat::WebP, "image/webp"));
    assert_eq!(decoded(&r).dimensions(), (50, 25));
    assert_eq!(probe(&r.bytes).map(|(f, _)| f), Some(ImageFormat::WebP));
}

#[test]
fn exif_orientation_is_applied_before_the_resize() {
    // TIFF header, one IFD entry: Orientation (0x0112) SHORT = 6 (rotate 90).
    let exif = vec![0x49, 0x49, 0x2A, 0x00, 0x08, 0, 0, 0, 0x01, 0x00, 0x12, 0x01, 0x03, 0x00, 0x01, 0, 0, 0, 0x06, 0x00, 0, 0, 0, 0, 0, 0];
    let src = jpeg(&quadrants(400, 300), 90, Some(exif));
    assert_eq!(probe(&src), Some((ImageFormat::Jpeg, (400, 300))), "stored landscape");
    let r = render(&src, &tq(&[])).expect("as it is");
    assert_eq!(decoded(&r).dimensions(), (300, 400), "served upright, as imgproxy turns it");
    let r = render(&src, &tq(&[("width", "150")])).expect("resized");
    assert_eq!(decoded(&r).dimensions(), (150, 200), "the width is the upright image's");
}

#[test]
fn bmp_and_tiff_sources_come_out_as_png() {
    for f in [ImageFormat::Bmp, ImageFormat::Tiff] {
        let r = render(&encode(&quadrants(40, 20), f), &tq(&[("width", "20")])).expect("render");
        assert_eq!(r.format, ImageFormat::Png, "{f:?}");
        assert_eq!(decoded(&r).dimensions(), (20, 10));
    }
}

#[test]
fn a_non_image_is_storage_apis_refusal_never_the_bytes() {
    for bytes in [b"plain text, not a picture".to_vec(), b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00heicmif1".to_vec(), Vec::new()] {
        let e = render(&bytes, &tq(&[("width", "10")])).expect_err("not an image this door reads");
        assert_eq!(e.body(), json!({"statusCode": "400", "code": "InvalidRequest", "error": "InvalidRequest", "message": MSG_INVALID_SOURCE}));
    }
    // A truncated PNG: a good header, half its picture data.
    let src = encode(&busy(64, 64), ImageFormat::Png);
    assert!(src.len() > 2000, "enough data to cut inside the picture: {}", src.len());
    let e = render(&src[..src.len() / 2], &tq(&[("width", "10")])).expect_err("truncated");
    assert_eq!(e.message, MSG_INVALID_SOURCE);
}

/// CRC-32 (PNG's), for patching a header in a test.
fn crc32(bytes: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for b in bytes {
        c ^= u32::from(*b);
        for _ in 0..8 {
            c = if c & 1 == 1 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

#[test]
fn the_caps_stop_before_decoding() {
    // A small PNG whose header claims 10000 x 6000 (60 MP): refused from
    // the header alone (decoding it would fail on its short data anyway,
    // with the other message, so the message is the bite).
    let mut png = encode(&quadrants(8, 8), ImageFormat::Png);
    assert_eq!(&png[12..16], b"IHDR");
    png[16..20].copy_from_slice(&10_000u32.to_be_bytes());
    png[20..24].copy_from_slice(&6_000u32.to_be_bytes());
    let crc = crc32(&png[12..29]);
    png[29..33].copy_from_slice(&crc.to_be_bytes());
    assert_eq!(probe(&png), Some((ImageFormat::Png, (10_000, 6_000))), "the patched header reads");
    let e = render(&png, &tq(&[("width", "10")])).expect_err("over the pixel cap");
    assert_eq!((e.code, e.message.as_str()), ("InvalidRequest", MSG_TOO_MANY_PIXELS));
    // Just under the cap is read (and then fails on its missing data).
    png[16..20].copy_from_slice(&5_000u32.to_be_bytes());
    png[20..24].copy_from_slice(&5_000u32.to_be_bytes());
    let crc = crc32(&png[12..29]);
    png[29..33].copy_from_slice(&crc.to_be_bytes());
    assert_eq!(render(&png, &tq(&[("width", "10")])).expect_err("short data").message, MSG_INVALID_SOURCE);

    // Under the pixel cap but over the memory cap: a header that claims
    // 6000 x 6000 RGBA at 16 bits (288 MB decoded) is refused from the
    // header too (the bite: without the cap it is decoded, and fails on
    // its short data with the other message after allocating it).
    png[16..20].copy_from_slice(&6_000u32.to_be_bytes());
    png[20..24].copy_from_slice(&6_000u32.to_be_bytes());
    png[24] = 16;
    png[25] = 6;
    let crc = crc32(&png[12..29]);
    png[29..33].copy_from_slice(&crc.to_be_bytes());
    assert_eq!(probe(&png), Some((ImageFormat::Png, (6_000, 6_000))));
    let e = render(&png, &tq(&[("width", "10")])).expect_err("over the memory cap");
    assert_eq!((e.code, e.message.as_str()), ("InvalidRequest", MSG_TOO_MANY_PIXELS));

    let big = vec![0u8; MAX_SRC_BYTES as usize + 1];
    let e = render(&big, &tq(&[("width", "10")])).expect_err("over the file cap");
    assert_eq!(e.message, MSG_TOO_BIG_FILE);
    let e = render(&encode(&quadrants(8, 8), ImageFormat::Png), &tq(&[("format", "avif")])).expect_err("avif before any work");
    assert_eq!(e.code, "NotSupported");
}

#[test]
fn a_resize_past_the_work_cap_downscales_by_area() {
    // The Lanczos copy is source width x new height x 16 bytes.
    assert!(fits_work((8_000, 6_000), (2_500, 1_875)), "240 MB");
    assert!(!fits_work((20_000, 2_500), (2_500, 2_500)), "800 MB: a fill of a wide panorama");
    assert!(!fits_work((7_000, 7_000), (2_500, 2_500)), "280 MB");
    // Either way the rendering has the planned size.
    let src = encode(&busy(64, 32), ImageFormat::Png);
    let out = decoded(&render(&src, &tq(&[("width", "16"), ("height", "16"), ("resize", "fill")])).expect("render"));
    assert_eq!(out.dimensions(), (16, 16));
}

/// Only image formats the `image` crate decodes in pure Rust are read; a
/// script-bearing format (SVG) or anything else is the invalid-source
/// refusal, never rendered or passed through.
#[test]
fn svg_and_html_sources_are_never_rendered() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><script>alert(1)</script><rect width="10" height="10"/></svg>"#;
    let html = b"<!doctype html><img src=x onerror=alert(1)>";
    for src in [&svg[..], &html[..]] {
        assert_eq!(probe(src), None);
        let e = render(src, &tq(&[("width", "10")])).expect_err("not an image this door reads");
        assert_eq!((e.http_status(), e.message.as_str()), (400, MSG_INVALID_SOURCE));
    }
}

/// A render past its time is refused (504) without waiting for it; the
/// work itself is never cut off (it holds its slot until it ends). Real
/// time with a short wait: a paused clock never advances while a blocking
/// task runs, so the wait would never end.
#[tokio::test]
async fn a_render_past_its_time_is_refused() {
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let e = in_slot(Duration::from_millis(50), move || {
        let _ = wait.recv();
        Err(processing(400, "never seen"))
    })
    .await
    .expect_err("past its time");
    assert_eq!((e.http_status(), e.message.as_str()), (504, MSG_TIMEOUT));
    go.send(()).expect("the render ends");
}

/// A render past its time keeps its slot until the work itself ends, so
/// any number of timeouts never means more renders running than slots: 2
/// slots, 1 free while the timed-out render still runs, 2 once it ends.
#[tokio::test]
async fn a_timed_out_render_keeps_its_slot_until_the_work_ends() {
    let slots: &'static tokio::sync::Semaphore = Box::leak(Box::new(tokio::sync::Semaphore::new(2)));
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let e = in_slot_of(slots, Duration::from_millis(50), move || {
        let _ = wait.recv();
        Err(processing(400, "never seen"))
    })
    .await
    .expect_err("past its time");
    assert_eq!(e.http_status(), 504);
    assert_eq!(slots.available_permits(), 1, "the timed-out render still holds its slot");
    go.send(()).expect("the render ends");
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while slots.available_permits() != 2 {
        assert!(std::time::Instant::now() < until, "the slot never came back after the work ended");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn a_render_in_time_is_answered() {
    let src = encode(&quadrants(8, 8), ImageFormat::Png);
    let r = in_slot(RENDER_TIMEOUT, move || render(&src, &tq(&[("width", "4")]))).await.expect("in time");
    assert_eq!(decoded(&r).dimensions(), (4, 4));
}

// ── the cache ────────────────────────────────────────────────────────

#[test]
fn the_cache_key_is_the_normalised_options() {
    let k = cache_key(&tq(&[("width", "100")]));
    assert_eq!(k, cache_key(&tq(&[("width", "100"), ("resize", "cover"), ("quality", "80")])), "defaults spelled out are the same file");
    assert_eq!(k, cache_key(&tq(&[("width", "100"), ("gravity", "ce")])));
    assert_eq!(cache_key(&tq(&[("width", "3000")])), cache_key(&tq(&[("width", "2500")])), "clamped first");
    let others: [&[(&str, &str)]; 6] = [
        &[("width", "101")],
        &[("width", "100"), ("quality", "81")],
        &[("width", "100"), ("format", "webp")],
        &[("width", "100"), ("resize", "contain")],
        &[("height", "100")],
        &[("width", "100"), ("gravity", "no")],
    ];
    for other in others {
        assert_ne!(k, cache_key(&tq(other)), "{other:?}");
    }
    assert_eq!(k.len(), 32);
    assert!(k.bytes().all(|b| b.is_ascii_hexdigit()));
}

#[tokio::test]
async fn renderings_are_kept_beside_their_version_and_capped() {
    let d = crate::test_support::Scratch::new();
    let store = ByteStore { root: d.path().join("storage") };
    let id = "6f1c4a52-0b7d-4d0e-9a2c-3b8f1e7d9a10";
    let v = "0b7d4d0e-9a2c-4b8f-8e7d-9a106f1c4a52";
    let r = render(&encode(&quadrants(40, 20), ImageFormat::Png), &tq(&[("width", "20")])).expect("render");
    let key = cache_key(&tq(&[("width", "20")]));
    assert_eq!(keep(&store, id, v, &key, &r), None, "no bytes for the version: nothing is kept (a swept version gets no new renderings)");
    let mut body: &[u8] = b"source bytes";
    let mut st = store.stage(&mut body, 100).await.expect("stage");
    store.place(&mut st, id, v).expect("place");
    assert_eq!(cached(&store, id, v, &key), None);
    let kept = keep(&store, id, v, &key, &r).expect("kept");
    assert_eq!(kept, store.render_dir(id, v).expect("dir").join(format!("{key}.png")));
    let (path, f) = cached(&store, id, v, &key).expect("a hit");
    assert_eq!((path, f), (kept.clone(), ImageFormat::Png));
    assert_eq!(std::fs::read(&kept).expect("read"), r.bytes);
    assert_eq!(cached(&store, id, "1c7d4d0e-9a2c-4b8f-8e7d-9a106f1c4a52", &key), None, "another version is another folder");
    let tmp_left: Vec<_> = std::fs::read_dir(store.tmp_dir()).expect("tmp").flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".render")).collect();
    assert!(tmp_left.is_empty(), "nothing left in tmp");
    // The cap: past MAX_RENDERS_PER_VERSION files, served but not kept.
    for i in 1..MAX_RENDERS_PER_VERSION {
        std::fs::write(store.render_dir(id, v).expect("dir").join(format!("{i:032x}.png")), b"x").expect("filler");
    }
    let other = cache_key(&tq(&[("width", "10")]));
    assert_eq!(keep(&store, id, v, &other, &r), None, "the cap holds");
    assert_eq!(cached(&store, id, v, &other), None);
}
