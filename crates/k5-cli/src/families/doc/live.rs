//! Agent live docs (0.47.2): `doc new`, `doc open --for`, `doc view --out`,
//! as `_doc_new`, `_doc_open_for` and `_doc_view_out` (`cli/src/doc.sh`)
//! answer them.

use super::print::{eq, v2};
use super::py::{self, gt, gt_or, ix, sg, st, tr};
use super::{w, Ctx, Step, B};
use crate::exit::Exit;
use crate::families::Raise;
use crate::out::json::Value;
use crate::out::py as opy;
use crate::out::pylib::path as pypath;
use k2_client::brand::CLI_NAME;
use std::path::Path;

/// `_doc_new_path P`: absolute when P's folder is here and no `--workspace`
/// or `--host` says where it lives.
fn new_path(ctx: &Ctx, p: &str) -> String {
    let tcp = ctx.client.as_ref().is_some_and(|c| c.force_tcp);
    let dir = match Path::new(p).parent() {
        Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
        _ => Path::new(".").to_path_buf(),
    };
    if ctx.ws.is_empty() && !tcp && dir.is_dir() {
        pypath::abspath(p)
    } else {
        p.to_string()
    }
}

/// `--flag V` / `--flag=V` into `slot`: the words taken (0: not this flag).
fn take(words: &[String], i: usize, flag: &str, slot: &mut String) -> Result<usize, Exit> {
    let a = words[i].as_str();
    if a == flag {
        *slot = v2(words, i)?;
        return Ok(2);
    }
    if let Some(v) = eq(a, flag) {
        *slot = v.to_string();
        return Ok(1);
    }
    Ok(0)
}

/// `k5 doc new <file> [--type T] [--opt key=value]...`.
pub fn new_doc(ctx: &mut Ctx, words: &[String]) -> Step {
    let mut ty = String::new();
    let mut opts: Vec<String> = Vec::new();
    let mut rest = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let n = take(words, i, "--type", &mut ty)?;
        if n > 0 {
            i += n;
            continue;
        }
        let mut o = String::new();
        let n = take(words, i, "--opt", &mut o)?;
        if n > 0 {
            opts.push(o);
            i += n;
            continue;
        }
        rest.push(words[i].clone());
        i += 1;
    }
    let args = ctx.parse(&rest)?;
    if args.len() != 1 {
        return Err(ctx.usage(format!("{CLI_NAME} doc new <file> [--type dxf] [--opt key=value]")));
    }
    let path = new_path(ctx, &args[0]);
    let mut pairs: Vec<(String, String)> = Vec::new();
    for o in &opts {
        match o.split_once('=') {
            Some((k, v)) if !k.trim().is_empty() => pairs.push((k.trim().to_string(), v.to_string())),
            _ => {
                crate::out::stderr_line(&format!("--opt takes key=value, not {}", opy::repr(&py::s(o))));
                return Err(ctx.usage(format!("--opt takes key=value ({CLI_NAME} doc new --help)")));
            }
        }
    }
    let body = ctx.body_arg(&path, &[("type", w(ty)), ("options", B::Obj(pairs))]);
    let b = ctx.call(true, "/cli/docs/new", &body)?;
    Ok(ctx.json_or(&b, |pr, v| {
        let how = if tr(v, "fromHook", 4)? { "its core's empty doc" } else { "an empty file" };
        pr.line(&format!(
            "made {} ({} bytes, {how}) {dot} a live doc at v{}",
            st(ix(v, "path", 5)?),
            sg(v, "bytes", 5)?,
            sg(v, "version", 5)?,
            dot = py::lit("·")
        ));
        Ok(Exit::Ok)
    }))
}

/// `k5 doc open <file> --for <person>`.
pub fn open_for(ctx: &mut Ctx, words: &[String]) -> Step {
    let mut for_p = String::new();
    let mut rest = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let n = take(words, i, "--for", &mut for_p)?;
        if n > 0 {
            i += n;
            continue;
        }
        rest.push(words[i].clone());
        i += 1;
    }
    if for_p.is_empty() {
        return Err(ctx.usage(format!("{CLI_NAME} doc open <file> --for <person> (a login, or owner)")));
    }
    let args = ctx.parse(&rest)?;
    let path = ctx.one_path("open", &args)?;
    let body = ctx.body_arg(&path, &[("for", w(for_p))]);
    let b = ctx.call(true, "/cli/docs/open-for", &body)?;
    Ok(ctx.json_or(&b, |pr, v| {
        let thread = if tr(v, "threadLine", 4)? {
            format!(" {} a line with its link is in the Thread", py::lit("·"))
        } else {
            String::new()
        };
        pr.line(&format!("opened {} in {}'s app, in the background{thread}", st(ix(v, "path", 4)?), sg(v, "for", 4)?));
        Ok(Exit::Ok)
    }))
}

/// The image format `--out`'s name asks for.
pub fn format_of(out: &str) -> Option<&'static str> {
    let lower = out.to_ascii_lowercase();
    if lower.ends_with(".png") && lower.len() > 4 {
        Some("png")
    } else if lower.ends_with(".svg") && lower.len() > 4 {
        Some("svg")
    } else {
        None
    }
}

/// `k5 doc view <file> --out view.png|view.svg [--region R | --as P]
/// [--layers a,b] [--max-px N]`.
pub fn view_out(ctx: &mut Ctx, words: &[String]) -> Step {
    let (mut out, mut region, mut as_p, mut layers, mut maxpx) = (String::new(), String::new(), String::new(), String::new(), String::new());
    let mut rest = Vec::new();
    let mut i = 0;
    'w: while i < words.len() {
        for (flag, slot) in [
            ("--out", &mut out),
            ("--region", &mut region),
            ("--as", &mut as_p),
            ("--layers", &mut layers),
            ("--max-px", &mut maxpx),
        ] {
            let n = take(words, i, flag, slot)?;
            if n > 0 {
                i += n;
                continue 'w;
            }
        }
        rest.push(words[i].clone());
        i += 1;
    }
    let Some(fmt) = format_of(&out) else {
        return Err(ctx.usage(format!("--out names a .png or .svg file: {CLI_NAME} doc view <file> --out view.png")));
    };
    if !maxpx.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ctx.usage("--max-px takes a number of pixels"));
    }
    if !region.is_empty() && !as_p.is_empty() {
        return Err(ctx.usage("--region or --as, not both: --as draws that person's region"));
    }
    let args = ctx.parse(&rest)?;
    let path = ctx.one_path("view", &args)?;
    let q = ctx.query(&path, &[("format", fmt), ("region", &region), ("as", &as_p), ("layers", &layers), ("maxPx", &maxpx)]);
    let ans = ctx.xfer(false, "/cli/docs/render", &q)?;
    if let Err(e) = write_out(&ans, &out) {
        return Err(ctx.die("disk_error", format!("could not write {out}: {e}"), Exit::Error));
    }
    let body = super::substituted(&ans);
    let out2 = out.clone();
    Ok(ctx.json_or(&body, move |pr, v| {
        let how = match (gt_or(v, "as", 4)?, gt_or(v, "region", 4)?) {
            (Some(a), r) => format!(" as {} sees it ({})", st(a), r.map_or_else(|| "None".to_string(), st)),
            (None, Some(r)) => format!(" ({})", st(r)),
            (None, None) => String::new(),
        };
        pr.line(&format!(
            "wrote {out2}: {} v{}{how}, {}, {} bytes",
            st(ix(v, "path", 9)?),
            sg(v, "version", 9)?,
            sg(v, "format", 9)?,
            sg(v, "bytes", 9)?
        ));
        Ok(Exit::Ok)
    }))
}

/// The answer's `bytesB64`, written to `out` through a temp file beside it.
fn write_out(ans: &[u8], out: &str) -> Result<(), String> {
    let text = std::str::from_utf8(ans).map_err(|e| e.to_string())?;
    let v = crate::out::pylib::json::loads(text).map_err(|f| f.last_line())?;
    let data = match gt(&v, "bytesB64", 1).map_err(|r: Raise| r.text())? {
        Some(b @ Value::Str(_)) => crate::families::compute::writes::fetch::b64decode(&st(b))?,
        _ => return Err("the answer has no image".into()),
    };
    let tmp = format!("{out}.k2tmp");
    std::fs::write(&tmp, &data).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, out).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn out_names_the_format() {
        assert_eq!(format_of("view.png"), Some("png"));
        assert_eq!(format_of("a/B.SVG"), Some("svg"));
        assert_eq!(format_of(".png"), None);
        assert_eq!(format_of("view.jpg"), None);
        assert_eq!(format_of(""), None);
    }

    #[test]
    fn wait_takes_whole_seconds_in_range() {
        assert_eq!(super::super::wait_secs("1"), Some(1));
        assert_eq!(super::super::wait_secs("600"), Some(600));
        assert_eq!(super::super::wait_secs("0"), None);
        assert_eq!(super::super::wait_secs("601"), None);
        assert_eq!(super::super::wait_secs("1.5"), None);
        assert_eq!(super::super::wait_secs(""), None);
    }

    fn ctx(wait: u64) -> Ctx {
        Ctx {
            client: None,
            closing: crate::prelude::Closing::default(),
            json: true,
            ws: String::new(),
            ob: String::new(),
            fence: None,
            text: None,
            file: String::new(),
            in_cell: false,
            passport: false,
            tmp_made: false,
            home: std::path::PathBuf::new(),
            wait,
            waited_ms: 0,
            wait_tries: 0,
        }
    }

    fn limited(ms: u64) -> (String, Vec<u8>) {
        ("429".into(), format!(r#"{{"ok":false,"error":{{"code":"rate_limited","hint":"too many edits","retryAfterMs":{ms}}}}}"#).into_bytes())
    }

    /// `--wait`: two 429s are waited out (as long as the daemon asked) and
    /// the third send lands.
    #[test]
    fn wait_sends_again_after_retry_after() {
        let mut c = ctx(5);
        let mut answers = vec![limited(120), limited(80), ("200".to_string(), br#"{"ok":true}"#.to_vec())].into_iter();
        let mut sent = 0;
        let t0 = std::time::Instant::now();
        let (status, body) = c
            .waiting(|_| {
                sent += 1;
                Ok(answers.next().expect("no more than three sends"))
            })
            .expect("the third send lands");
        assert_eq!((status.as_str(), body.as_slice()), ("200", br#"{"ok":true}"#.as_slice()));
        assert_eq!(sent, 3, "sent again after each 429");
        assert_eq!((c.waited_ms, c.wait_tries), (200, 2), "waited what the daemon asked");
        assert!(t0.elapsed() >= std::time::Duration::from_millis(200), "it really slept: {:?}", t0.elapsed());
    }

    /// Past `--wait`'s budget it gives up (exit 2) instead of sending again.
    #[test]
    fn wait_gives_up_loudly_past_its_budget() {
        let mut c = ctx(1);
        let mut sent = 0;
        let r = c.waiting(|_| {
            sent += 1;
            Ok(limited(600))
        });
        assert_eq!(r.expect_err("it gives up"), Exit::Usage);
        assert_eq!(sent, 2, "one wait (600 ms), then 1200 ms would pass the 1 s budget");
        assert_eq!(c.wait_tries, 1);
    }

    /// Without `--wait` a 429 is the answer, sent once.
    #[test]
    fn no_wait_no_retry() {
        let mut c = ctx(0);
        let mut sent = 0;
        let (status, _) = c
            .waiting(|_| {
                sent += 1;
                Ok(limited(10))
            })
            .expect("the 429 comes back");
        assert_eq!((status.as_str(), sent), ("429", 1));
    }

    #[test]
    fn retry_after_comes_from_the_refusal() {
        let r = super::super::retry_after_ms;
        assert_eq!(r(br#"{"ok":false,"error":{"code":"rate_limited","hint":"x","retryAfterMs":250}}"#), Some(250));
        assert_eq!(r(br#"{"ok":false,"error":{"code":"rate_limited"},"retryAfterMs":900}"#), Some(900));
        assert_eq!(r(br#"{"ok":false,"error":{"code":"rate_limited"}}"#), None, "no retry-after: not waited out");
        assert_eq!(r(b"not json"), None);
        assert_eq!(r(br#"{"error":{"retryAfterMs":-5}}"#), None);
    }
}
