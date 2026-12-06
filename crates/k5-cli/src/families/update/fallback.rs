//! K5's GitHub fallback for the k5 command's own fetches: `k5 daemon
//! install` (the manifest, the binary, its signature) and `k5 update
//! --app` / `--list` (the app feed). The rule is the desktop app's and the
//! daemon's, `k2_client::update_fallback`, reused as it is: brand k5 only
//! (its `fallback_for` maps nothing in any other brand), the primary
//! (dl.k5.dev) first, and the K5 repo's GitHub releases only when the
//! primary gave no answer: a connection, TLS or timeout error, a body that
//! broke off, or HTTP 404 or 5xx. Any other answer (another status, a
//! redirect the primary's rule refuses) is the primary's answer, printed
//! exactly as before, and GitHub is never asked. Everything after the fetch
//! (signatures, sha256, the version a manifest names) is the caller's, the
//! same for both sources.
//!
//! What this module adds is curl's side of it: which of curl's exits are
//! "no answer" ([`curl_fail`]), the redirect rule for a fallback hop
//! ([`fallback_refusal`]: `fallback_redirect_allowed`), one hop-by-hop
//! fetch with curl's stderr captured ([`hop_get`]) so it can be classified,
//! and [`fetch`]: `fetch_with_fallback` with what the caller prints when it
//! fails ([`Failed`]).
//!
//! A URL with no fallback (`map` gives `None`: every brand but k5, a
//! `--manifest-url`, a mirror, a `file://`) never reaches this module: its
//! caller keeps the fetch it always had, byte for byte.

use super::{github_where, MAX_REDIRS};
use k2_client::update_fallback::{self as fb, FetchFail, Source};
use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::path::Path;
use std::process::{Command, Stdio};

/// curl's exits that mean the host gave no answer: couldn't resolve the
/// host (6), couldn't connect (7), an HTTP/2 framing or stream error (16,
/// 92), a body that broke off (18), a timeout (28), a TLS handshake or
/// certificate error (35, 51, 60), an empty reply (52), a send or receive
/// error (55, 56). HTTP errors under `-f` (22) are read by their status
/// ([`http_status`]). Every other exit (a refused proxy, a local error, an
/// argument curl won't take) is not a reason to ask GitHub.
pub const UNANSWERED_CURL_EXITS: &[i32] = &[6, 7, 16, 18, 28, 35, 51, 52, 55, 56, 60, 92];

/// The HTTP status in curl `-f`'s message, `The requested URL returned
/// error: 404` (curl 7.76 and later; older ones add the reason, `404 Not
/// Found`). `None` when there is none.
pub fn http_status(stderr: &[u8]) -> Option<u16> {
    const AT: &[u8] = b"returned error: ";
    let i = stderr.windows(AT.len()).position(|w| w == AT)? + AT.len();
    let digits: Vec<u8> = stderr[i..].iter().copied().take_while(u8::is_ascii_digit).collect();
    if digits.len() != 3 {
        return None;
    }
    std::str::from_utf8(&digits).ok()?.parse().ok()
}

/// curl ended with `code` (not 0), having written `stderr`: whether the
/// host answered ([`FetchFail::Answered`]) or not
/// ([`FetchFail::Unanswered`]), with `message` as the reason. Exit 22
/// (`-f`, HTTP 400 or above) goes by its status (404 and 5xx: no answer,
/// `FetchFail::from_status`); a 22 whose status can't be read is an answer.
pub fn curl_fail(code: i32, stderr: &[u8], message: String) -> FetchFail {
    if code == 22 {
        return match http_status(stderr) {
            Some(status) => FetchFail::from_status(status, message),
            None => FetchFail::Answered(message),
        };
    }
    if UNANSWERED_CURL_EXITS.contains(&code) {
        FetchFail::Unanswered(message)
    } else {
        FetchFail::Answered(message)
    }
}

/// curl's message: the first line of its stderr less a leading
/// `curl: (N) ` (as `_app_update_get` shows it), lossily as text.
pub fn curl_text(stderr: &[u8]) -> String {
    String::from_utf8_lossy(&super::curl_message(stderr)).into_owned()
}

/// A fallback hop's check of the `hops`th redirect, to `next`: the reason
/// it is refused, or `None` when it is followed. Only to the release
/// repo's download paths or GitHub's asset hosts, https, no port
/// (`fallback_redirect_allowed`), at most [`MAX_REDIRS`].
pub fn fallback_refusal(hops: usize, next: &[u8]) -> Option<String> {
    let at = github_where(next);
    if hops > MAX_REDIRS {
        return Some(format!(
            "the GitHub fallback redirected more than {MAX_REDIRS} times (the last to {at}); stopped there"
        ));
    }
    let allowed = std::str::from_utf8(next).is_ok_and(fb::fallback_redirect_allowed);
    if !allowed {
        return Some(format!(
            "the GitHub fallback redirected to {at}, which is not the release repo's downloads on GitHub; nothing was sent there"
        ));
    }
    None
}

/// A redirect rule: the reason the `hops`th redirect, to `next`, is
/// refused, or `None` when it is followed ([`super::refusal`],
/// [`fallback_refusal`]).
pub type RedirectRule<'a> = &'a dyn Fn(usize, &[u8]) -> Option<String>;

/// How one [`hop_get`] ended without the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HopFail {
    /// curl's exit, and everything every hop's curl wrote on stderr.
    Curl { code: i32, stderr: Vec<u8> },
    /// A redirect refused before it was contacted: the reason, and what
    /// the hops before it wrote on stderr.
    Refused { why: String, stderr: Vec<u8> },
}

impl HopFail {
    /// What the shell's fetch printed for this: curl's own stderr, then
    /// `Error: <why>` for a refused redirect.
    pub fn shown(&self) -> Vec<u8> {
        match self {
            HopFail::Curl { stderr, .. } => stderr.clone(),
            HopFail::Refused { why, stderr } => {
                let mut b = stderr.clone();
                b.extend_from_slice(format!("Error: {why}\n").as_bytes());
                b
            }
        }
    }
}

/// `curl <before…> <url> <after…>`, one curl per hop, with stderr
/// captured: when `follow` is given the arguments end with `-w
/// %{redirect_url}`, so stdout is where a redirect points; each is checked
/// with `follow(hops, next)` (`None`: follow it) before it is contacted.
/// With no `follow`, one curl, its stdout ignored. `curl` is the program
/// run (`argv[0]` `curl`).
pub fn hop_get(
    curl: &Path,
    before: &[&OsStr],
    url: &str,
    after: &[&OsStr],
    follow: Option<RedirectRule<'_>>,
) -> Result<(), HopFail> {
    let mut url = url.as_bytes().to_vec();
    let mut hops = 0;
    let mut stderr = Vec::new();
    loop {
        let mut cmd = Command::new(curl);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.arg0("curl");
        }
        cmd.args(before).arg(os_from(&url)).args(after).stdin(Stdio::null());
        let ran = cmd.output();
        let (stdout, code) = match ran {
            Ok(o) => {
                stderr.extend_from_slice(&o.stderr);
                (o.stdout, exit_code(o.status))
            }
            Err(_) => (Vec::new(), 127),
        };
        if code != 0 {
            return Err(HopFail::Curl { code, stderr });
        }
        let Some(follow) = follow else {
            return Ok(());
        };
        let mut next: Vec<u8> = stdout.into_iter().filter(|b| *b != 0).collect();
        while next.last() == Some(&b'\n') {
            next.pop();
        }
        if next.is_empty() {
            return Ok(());
        }
        hops += 1;
        if let Some(why) = follow(hops, &next) {
            return Err(HopFail::Refused { why, stderr });
        }
        url = next;
    }
}

fn os_from(bytes: &[u8]) -> std::ffi::OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        OsStr::from_bytes(bytes).to_os_string()
    }
    #[cfg(not(unix))]
    {
        std::ffi::OsString::from(String::from_utf8_lossy(bytes).into_owned())
    }
}

fn exit_code(s: std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = s.signal() {
            return 128 + sig;
        }
    }
    s.code().unwrap_or(1)
}

/// A [`fetch`] that failed: what to print.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failed {
    /// The primary failed and no fallback was asked: exactly what the
    /// fetch printed before the fallback existed (bytes for stderr).
    Primary(Vec<u8>),
    /// The primary gave no answer and the GitHub fallback failed too:
    /// `fetch_with_fallback`'s message naming both, for one `Error:` line.
    Both(String),
}

/// One attempt's failure: how it is classified, and what the caller
/// printed for it before the fallback existed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attempt {
    pub fail: FetchFail,
    pub shown: Vec<u8>,
}

/// `fetch_with_fallback(url, map, primary, fallback)`, and what to print
/// when it fails ([`Failed`]). `Ok`: where the bytes came from.
pub fn fetch(
    url: &str,
    map: impl FnOnce(&str) -> Option<String>,
    primary: impl FnOnce(&str) -> Result<(), Attempt>,
    fallback: impl FnOnce(&str) -> Result<(), Attempt>,
) -> Result<Source, Failed> {
    let shown: RefCell<Vec<u8>> = RefCell::new(Vec::new());
    let tried = Cell::new(false);
    let got = fb::fetch_with_fallback(
        url,
        map,
        |u| {
            primary(u).map_err(|a| {
                *shown.borrow_mut() = a.shown;
                a.fail
            })
        },
        |u| {
            tried.set(true);
            fallback(u).map_err(|a| a.fail)
        },
    );
    match got {
        Ok(((), source)) => Ok(source),
        Err(msg) if tried.get() => Err(Failed::Both(msg)),
        Err(_) => Err(Failed::Primary(shown.into_inner())),
    }
}

/// A manifest or feed read from `source` names `version`: from the GitHub
/// fallback it must be a K5 version (`check_fallback_manifest_version`:
/// the repo holds K2's releases too); from the primary anything is as
/// before.
pub fn check_version(source: Source, version: &str) -> Result<(), String> {
    match source {
        Source::Primary => Ok(()),
        Source::GithubFallback => fb::check_fallback_manifest_version(version),
    }
}

#[cfg(unix)]
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    /// K5's feeds, whatever this build's brand (the fallback's map is
    /// brand k5's only; the logic is tested in every brand with it).
    pub(crate) const K5: fb::Feeds<'static> = fb::Feeds {
        app_feed: Some("https://dl.k5.dev/k5/releases/latest/download/latest.json"),
        daemon_feed: "https://dl.k5.dev/k5/releases/latest/download/daemon-latest.json",
        downloads: "https://dl.k5.dev/k5/releases/download",
        repo: "Alakazam-211/K2",
    };

    pub(crate) fn k5_map(url: &str) -> Option<String> {
        fb::fallback_for_with(&K5, url)
    }

    /// A stand-in curl in a fresh folder: it logs each call's URL (its
    /// `http(s)://` word) to `calls`, then answers from `answers/<url, made a
    /// file name>`: a file whose first line is `200` serves the rest to
    /// `-o` (or stdout); `302 <where>` prints `<where>` (as `-w
    /// %{redirect_url}` does) and exits 0; `404`, `403`, `503` exit 22
    /// with curl's `-f` message; `down` exits 7 (couldn't connect). No
    /// file: exit 6 (couldn't resolve host). It never reaches a network.
    pub(crate) struct StandIn {
        pub dir: PathBuf,
        pub curl: PathBuf,
    }

    pub(crate) fn answer_name(url: &str) -> String {
        url.bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-') {
                    b as char
                } else {
                    '_'
                }
            })
            .collect()
    }

    /// Waits until `script` can be run. The test threads share one
    /// process: a child another thread forks while this one still has the
    /// script open for writing inherits that descriptor until its own
    /// exec, and while any process holds it, exec of the script fails
    /// with "Text file busy" (ETXTBSY) and the stand-in never runs. Once
    /// one exec succeeds no writer is left (this process closed its
    /// descriptor, and no new child can inherit it), so the script stays
    /// runnable. Anything but ETXTBSY, or a second of it, fails the test.
    fn ready(script: &Path) {
        const ETXTBSY: i32 = 26;
        for _ in 0..200 {
            match Command::new(script).arg("--k5-stand-in-ready").status() {
                Ok(s) if s.success() => return,
                Ok(s) => panic!("the stand-in {} exited {s} for its ready check", script.display()),
                Err(e) if e.raw_os_error() == Some(ETXTBSY) => std::thread::sleep(std::time::Duration::from_millis(5)),
                Err(e) => panic!("the stand-in {} can't run: {e}", script.display()),
            }
        }
        panic!("the stand-in {} stayed busy (ETXTBSY) for a second", script.display());
    }

    impl StandIn {
        pub(crate) fn new(tag: &str) -> StandIn {
            let dir = std::env::temp_dir().join(format!("k5-fallback-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("answers")).unwrap();
            let curl = dir.join("curl");
            let d = dir.display();
            std::fs::write(
                &curl,
                format!(
                    r#"#!/bin/sh
if [ "${{1-}}" = --k5-stand-in-ready ]; then exit 0; fi
url=; out=; prev=
for a in "$@"; do
  if [ "$prev" = -o ]; then out=$a; fi
  case "$a" in http://*|https://*) url=$a ;; esac
  prev=$a
done
printf '%s\n' "$url" >> '{d}/calls'
f='{d}/answers/'"$(printf '%s' "$url" | tr -c 'A-Za-z0-9.-' '_')"
if [ ! -f "$f" ]; then echo "curl: (6) Could not resolve host" >&2; exit 6; fi
status=$(head -n 1 "$f")
case "$status" in
  200) if [ -n "$out" ]; then tail -n +2 "$f" > "$out"; else tail -n +2 "$f"; fi; exit 0 ;;
  302\ *) printf '%s' "${{status#302 }}"; exit 0 ;;
  down) echo "curl: (7) Failed to connect" >&2; exit 7 ;;
  *) echo "curl: (22) The requested URL returned error: $status" >&2; exit 22 ;;
esac
"#
                ),
            )
            .unwrap();
            std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).unwrap();
            ready(&curl);
            StandIn { dir, curl }
        }

        /// `url` answers `status` (and `body` for a 200).
        pub(crate) fn answer(&self, url: &str, status: &str, body: &str) {
            std::fs::write(
                self.dir.join("answers").join(answer_name(url)),
                format!("{status}\n{body}"),
            )
            .unwrap();
        }

        /// The URLs asked, in order.
        pub(crate) fn calls(&self) -> Vec<String> {
            match std::fs::read_to_string(self.dir.join("calls")) {
                Ok(t) => t.lines().map(str::to_string).collect(),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(e) => panic!("read calls: {e}"),
            }
        }

        /// How many calls asked a URL on `host`.
        pub(crate) fn asked(&self, host: &str) -> usize {
            let prefix = format!("https://{host}/");
            self.calls().iter().filter(|u| u.starts_with(&prefix)).count()
        }
    }

    impl Drop for StandIn {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn curl_s_exits_are_classified_as_the_daemon_classifies_answers() {
        let s = |t: &str| t.as_bytes().to_vec();
        for (code, err) in [
            (22, s("curl: (22) The requested URL returned error: 404\n")),
            (22, s("curl: (22) The requested URL returned error: 404 Not Found\n")),
            (22, s("curl: (22) The requested URL returned error: 500\n")),
            (22, s("curl: (22) The requested URL returned error: 503\n")),
            (6, s("curl: (6) Could not resolve host: dl.k5.dev\n")),
            (7, s("curl: (7) Failed to connect\n")),
            (28, s("curl: (28) Operation timed out\n")),
            (35, s("curl: (35) TLS connect error\n")),
            (52, s("curl: (52) Empty reply from server\n")),
            (56, s("curl: (56) Recv failure\n")),
            (18, s("curl: (18) transfer closed\n")),
        ] {
            assert!(
                matches!(curl_fail(code, &err, "m".into()), FetchFail::Unanswered(_)),
                "{code} {:?}",
                String::from_utf8_lossy(&err)
            );
        }
        for (code, err) in [
            (22, s("curl: (22) The requested URL returned error: 403\n")),
            (22, s("curl: (22) The requested URL returned error: 401\n")),
            (22, s("curl: (22) The requested URL returned error: 410\n")),
            (22, s("curl: (22) something with no status\n")),
            (1, s("curl: (1) Protocol not supported\n")),
            (3, s("curl: (3) URL malformed\n")),
            (23, s("curl: (23) write error\n")),
            (5, s("curl: (5) Could not resolve proxy\n")),
            (97, s("")),
            (127, s("")),
        ] {
            assert!(
                matches!(curl_fail(code, &err, "m".into()), FetchFail::Answered(_)),
                "{code} {:?}",
                String::from_utf8_lossy(&err)
            );
        }
        assert_eq!(
            http_status(b"curl: (22) The requested URL returned error: 502 Bad Gateway"),
            Some(502)
        );
        assert_eq!(http_status(b"returned error: 4040"), None);
        assert_eq!(http_status(b"nothing"), None);
    }

    #[test]
    fn a_fallback_hop_follows_only_the_repo_and_github_s_asset_hosts() {
        assert_eq!(
            fallback_refusal(1, b"https://release-assets.githubusercontent.com/a?sig=x"),
            None
        );
        assert_eq!(
            fallback_refusal(
                1,
                b"https://github.com/AlakazamLabs/K5/releases/download/k5-feed/latest.json"
            ),
            None
        );
        for bad in [
            &b"https://dl.k5.dev/x"[..],
            b"http://objects.githubusercontent.com/x",
            b"https://github.com/Alakazam-211/K2/releases/latest",
            b"https://github.com/Alakazam-211/K2/releases/download/k2-feed/latest.json",
            b"https://evil.example/x",
        ] {
            assert!(fallback_refusal(1, bad).is_some(), "{}", String::from_utf8_lossy(bad));
        }
        let past = fallback_refusal(MAX_REDIRS + 1, b"https://objects.githubusercontent.com/x").expect("past the cap");
        assert!(past.contains("more than"), "{past}");
    }

    fn file_in(si: &StandIn, name: &str) -> PathBuf {
        si.dir.join(name)
    }

    /// The daemon install's arguments around the URL (`-fsS -o <file>`,
    /// redirects by hand).
    fn get(si: &StandIn, url: &str, file: &Path, fallback: bool) -> Result<(), Attempt> {
        let before: Vec<&OsStr> = ["--no-location", "--proto", "=https", "-fsS", "-o"]
            .iter()
            .map(OsStr::new)
            .chain([file.as_os_str()])
            .chain(["-w", "%{redirect_url}"].iter().map(OsStr::new))
            .collect();
        let any = |_: usize, _: &[u8]| -> Option<String> { None };
        let rule: RedirectRule<'_> = if fallback { &fallback_refusal } else { &any };
        hop_get(&si.curl, &before, url, &[], Some(rule)).map_err(|f| {
            let (code, err) = match &f {
                HopFail::Curl { code, stderr } => (*code, stderr.clone()),
                HopFail::Refused { .. } => (0, Vec::new()),
            };
            let fail = match &f {
                HopFail::Refused { why, .. } => FetchFail::Answered(why.clone()),
                HopFail::Curl { .. } => curl_fail(code, &err, format!("{url}: {}", curl_text(&err))),
            };
            Attempt { fail, shown: f.shown() }
        })
    }

    const FEED: &str = "https://dl.k5.dev/k5/releases/latest/download/daemon-latest.json";
    const GH_FEED: &str = "https://github.com/Alakazam-211/K2/releases/download/k5-feed/daemon-latest.json";

    fn run(si: &StandIn) -> (Result<Source, Failed>, String) {
        let out = file_in(si, "out");
        let _ = std::fs::remove_file(&out);
        let got = fetch(FEED, k5_map, |u| get(si, u, &out, false), |u| get(si, u, &out, true));
        let body = std::fs::read_to_string(&out).unwrap_or_default();
        (got, body)
    }

    #[test]
    fn dl_answering_means_github_is_never_asked() {
        let si = StandIn::new("dl-ok");
        si.answer(FEED, "200", "from dl");
        si.answer(GH_FEED, "200", "from github");
        let (got, body) = run(&si);
        assert_eq!(got, Ok(Source::Primary));
        assert_eq!(body, "from dl");
        assert_eq!(
            (si.asked("dl.k5.dev"), si.asked("github.com")),
            (1, 0),
            "{:?}",
            si.calls()
        );
    }

    #[test]
    fn dl_with_no_answer_asks_github_and_uses_its_bytes() {
        for (tag, status) in [
            ("404", "404"),
            ("503", "503"),
            ("500", "500"),
            ("down", "down"),
            ("dns", ""),
        ] {
            let si = StandIn::new(&format!("dl-{tag}"));
            if !status.is_empty() {
                si.answer(FEED, status, "");
            }
            si.answer(GH_FEED, "200", "from github");
            let (got, body) = run(&si);
            assert_eq!(got, Ok(Source::GithubFallback), "{tag}");
            assert_eq!(body, "from github", "{tag}");
            assert_eq!(si.calls(), vec![FEED.to_string(), GH_FEED.to_string()], "{tag}");
        }
    }

    #[test]
    fn dl_answering_with_a_refusal_never_asks_github() {
        for status in ["403", "401", "410"] {
            let si = StandIn::new(&format!("dl-answered-{status}"));
            si.answer(FEED, status, "");
            si.answer(GH_FEED, "200", "from github");
            let (got, _) = run(&si);
            let want = format!("curl: (22) The requested URL returned error: {status}\n");
            assert_eq!(got, Err(Failed::Primary(want.into_bytes())), "{status}");
            assert_eq!(si.asked("github.com"), 0, "{status}: {:?}", si.calls());
        }
    }

    #[test]
    fn both_failing_is_one_message_naming_both() {
        let si = StandIn::new("both");
        si.answer(FEED, "503", "");
        si.answer(GH_FEED, "404", "");
        let (got, _) = run(&si);
        let Err(Failed::Both(msg)) = got else {
            panic!("both failed: {got:?}")
        };
        assert!(msg.starts_with(FEED), "{msg}");
        assert!(
            msg.contains("503") && msg.contains(GH_FEED) && msg.contains("404"),
            "{msg}"
        );
        assert_eq!(si.calls(), vec![FEED.to_string(), GH_FEED.to_string()]);
    }

    #[test]
    fn a_fallback_redirect_off_github_is_refused_before_it_is_contacted() {
        let si = StandIn::new("fb-redirect");
        si.answer(FEED, "404", "");
        si.answer(GH_FEED, "302 https://evil.example/daemon-latest.json", "");
        si.answer("https://evil.example/daemon-latest.json", "200", "evil");
        let (got, _) = run(&si);
        let Err(Failed::Both(msg)) = got else {
            panic!("refused: {got:?}")
        };
        assert!(
            msg.contains("https://evil.example") && msg.contains("nothing was sent there"),
            "{msg}"
        );
        assert_eq!(si.asked("evil.example"), 0, "{:?}", si.calls());
        // GitHub's asset host is followed.
        let si = StandIn::new("fb-asset");
        let asset = "https://release-assets.githubusercontent.com/github-production-release-asset/1?sig=a";
        si.answer(FEED, "404", "");
        si.answer(GH_FEED, &format!("302 {asset}"), "");
        si.answer(asset, "200", "asset bytes");
        let (got, body) = run(&si);
        assert_eq!((got, body.as_str()), (Ok(Source::GithubFallback), "asset bytes"));
    }

    #[test]
    fn no_fallback_means_no_github_and_the_old_words() {
        let si = StandIn::new("no-map");
        si.answer(FEED, "404", "");
        si.answer(GH_FEED, "200", "from github");
        let out = file_in(&si, "out");
        let got = fetch(
            FEED,
            |_| None,
            |u| get(&si, u, &out, false),
            |_| panic!("no fallback in this brand"),
        );
        assert_eq!(
            got,
            Err(Failed::Primary(
                b"curl: (22) The requested URL returned error: 404\n".to_vec()
            ))
        );
        assert_eq!(si.calls(), vec![FEED.to_string()]);
    }

    #[test]
    fn a_fallback_manifest_must_name_a_k5_version() {
        assert!(check_version(Source::GithubFallback, "0.46.20").is_err());
        assert!(check_version(Source::GithubFallback, "v0.46.9").is_err());
        assert!(check_version(Source::GithubFallback, "").is_err());
        assert_eq!(check_version(Source::GithubFallback, "0.47.0"), Ok(()));
        assert_eq!(check_version(Source::GithubFallback, "v0.47.2"), Ok(()));
        // From the primary, the version is the caller's as before.
        assert_eq!(check_version(Source::Primary, "0.46.20"), Ok(()));
    }

    /// The map this build uses: brand k5's feeds in brand k5, nothing in
    /// any other brand (so brand k2's fetches are what they were).
    #[test]
    fn only_brand_k5_maps_its_feeds() {
        let feed = k2_client::brand::DAEMON_FEED_URL;
        if fb::ENABLED {
            assert_eq!(k2_client::brand::BRAND_ID, "k5");
            assert!(fb::fallback_for(feed).is_some());
        } else {
            assert_eq!(fb::fallback_for(feed), None);
            assert_eq!(fb::fallback_for(FEED), None);
            assert_eq!(fb::fallback_for(K5.app_feed.expect("k5 app feed")), None);
        }
    }
}
