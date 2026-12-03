//! K5's GitHub fallback (Rosson 2026-12-03): when K5's own download host
//! (dl.k5.dev) doesn't answer, K5's updaters (the desktop app, the daemon)
//! fetch the same files from the K5 repo's GitHub releases.
//!
//! **Brand k5 only** ([`ENABLED`]): ours, with releases off GitHub. Brand
//! k2 and k5-preview (releases on GitHub) and every partner brand have no
//! fallback, and their fetches behave exactly as before.
//!
//! **Where it goes.** Only ever the K5 repo's releases, at exact paths:
//! - the two feed pointers, `[package] update_feed` and `[feeds] daemon`
//!   (`…/latest.json`, `…/daemon-latest.json`), map to the fixed K5-only
//!   tag [`FALLBACK_FEED_TAG`]:
//!   `https://github.com/<repo>/releases/download/k5-feed/<name>`;
//! - a release file under `[feeds] downloads` (`<base>/v<version>/<file>`)
//!   maps to `https://github.com/<repo>/releases/download/v<version>/<file>`:
//!   the same file name, so the update-key signature (`file:<name>`,
//!   `version:<version>`) is checked exactly as for the primary.
//!
//! Never `releases/latest` (that is K2's last release, for installs before
//! 0.46.20) and never the K2 feed tag `k2-feed`. `<repo>` is
//! [`crate::brand::RELEASE_REPO`]; GitHub redirects the old name to the new
//! one after the move, so a redirect may land on any of
//! [`crate::brand::RELEASE_REPO_NAMES`] or on GitHub's asset hosts, https
//! only ([`fallback_redirect_allowed`]).
//!
//! **When.** Only when the primary didn't answer: a connection, TLS or
//! timeout error, a body that broke off, or HTTP 404 or 5xx
//! ([`FetchFail::Unanswered`]). An answer that is then refused (a bad
//! signature, a manifest that doesn't parse) is a refusal, never a reason
//! to ask GitHub ([`FetchFail::Answered`]).
//!
//! **Checks.** Everything after the fetch is the primary's code path: the
//! version must be newer, the update gate, the bundle id, the signature on
//! the downloaded bytes. A manifest from the fallback must also name a K5
//! version ([`check_fallback_manifest_version`]): GitHub also holds K2's
//! releases, and the fallback never takes one.

use crate::brand;

/// The fixed tag that holds K5's feed pointers on GitHub: a prerelease,
/// never Latest. K2's is `k2-feed`, which this never names.
pub const FALLBACK_FEED_TAG: &str = "k5-feed";

/// The first K5 version: a manifest from the fallback naming anything
/// below it is one of K2's releases, and refused.
pub const FALLBACK_MIN_VERSION: &str = "0.47.0";

/// Whether this build has the fallback: brand k5 (ours, releases on its
/// own download host).
pub const ENABLED: bool = brand::IS_OURS && !brand::RELEASES_ON_GITHUB && brand::same_text(brand::BRAND_ID, "k5");

/// The URLs a fallback is made from (this build's: [`this_build`]).
#[derive(Debug, Clone, Copy)]
pub struct Feeds<'a> {
    /// `[package] update_feed` (the app's pointer), if any.
    pub app_feed: Option<&'a str>,
    /// `[feeds] daemon` (the daemon's pointer).
    pub daemon_feed: &'a str,
    /// `[feeds] downloads`: release files are `<this>/v<version>/<file>`.
    pub downloads: &'a str,
    /// The GitHub repo, `owner/name`.
    pub repo: &'a str,
}

/// This build's feeds, or `None` when it has no fallback ([`ENABLED`]).
pub fn this_build() -> Option<Feeds<'static>> {
    ENABLED.then_some(Feeds {
        app_feed: brand::APP_FEED_URL,
        daemon_feed: brand::DAEMON_FEED_URL,
        downloads: brand::RELEASE_DOWNLOAD_BASE,
        repo: brand::RELEASE_REPO,
    })
}

/// Where `url` is fetched from when the primary doesn't answer, in this
/// build; `None`: no fallback (another brand, or not a feed URL).
pub fn fallback_for(url: &str) -> Option<String> {
    fallback_for_with(&this_build()?, url)
}

/// [`fallback_for`] for explicit feeds (tests, and any brand's build).
pub fn fallback_for_with(f: &Feeds<'_>, url: &str) -> Option<String> {
    let gh = format!("https://github.com/{}/releases/download", f.repo);
    for pointer in f.app_feed.into_iter().chain([f.daemon_feed]) {
        if !pointer.is_empty() && url == pointer {
            let name = pointer.rsplit('/').next().filter(|n| plain_segment(n))?;
            return Some(format!("{gh}/{FALLBACK_FEED_TAG}/{name}"));
        }
    }
    let base = f.downloads.trim_end_matches('/');
    let rest = url.strip_prefix(base)?.strip_prefix('/')?;
    let (tag, file) = rest.split_once('/')?;
    if !is_version_tag(tag) || !plain_segment(file) {
        return None;
    }
    Some(format!("{gh}/{tag}/{file}"))
}

/// `v<digit>…`: a release tag, never a feed tag (`k2-feed`, `k5-feed`) or
/// `latest`.
fn is_version_tag(tag: &str) -> bool {
    let mut b = tag.bytes();
    b.next() == Some(b'v')
        && b.next().is_some_and(|c| c.is_ascii_digit())
        && tag.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-')
}

/// One path segment with nothing to resolve: no `/`, `?`, `#`, `%`, `\`,
/// not `.`/`..`, not empty.
fn plain_segment(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_' | b'+'))
}

/// `url` is one this fallback fetches: https on github.com, no port or
/// user, under `/<repo>/releases/download/<tag>/<file>` for one of
/// [`crate::brand::RELEASE_REPO_NAMES`], with `<tag>` [`FALLBACK_FEED_TAG`]
/// or a release tag (`v…`). Never `releases/latest`, never `k2-feed`.
pub fn is_fallback_url(url: &str) -> bool {
    is_fallback_url_in(brand::RELEASE_REPO_NAMES, url)
}

/// [`is_fallback_url`] for explicit repo names.
pub fn is_fallback_url_in(repos: &[&str], url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else { return false };
    if u.scheme() != "https" || u.port().is_some() || !u.username().is_empty() || u.password().is_some() {
        return false;
    }
    if u.host_str() != Some("github.com") || u.query().is_some() || u.fragment().is_some() {
        return false;
    }
    let path = u.path();
    repos.iter().any(|r| {
        let Some(rest) = path.strip_prefix(&format!("/{r}/releases/download/")) else { return false };
        let Some((tag, file)) = rest.split_once('/') else { return false };
        (tag == FALLBACK_FEED_TAG || is_version_tag(tag)) && plain_segment(file)
    })
}

/// A redirect a fallback fetch may follow: https, no port, to a fallback
/// URL (the repo's old name redirects to its new one) or to GitHub's asset
/// hosts (where release downloads land).
pub fn fallback_redirect_allowed(url: &str) -> bool {
    if is_fallback_url(url) {
        return true;
    }
    let Ok(u) = url::Url::parse(url) else { return false };
    u.scheme() == "https"
        && u.port().is_none()
        && u.username().is_empty()
        && u.host_str().is_some_and(|h| brand::GITHUB_ASSET_HOSTS.contains(&h))
}

/// A manifest from the fallback names a K5 version: [`FALLBACK_MIN_VERSION`]
/// or above. Anything below is one of K2's releases (the repo holds both),
/// refused whatever else it says.
pub fn check_fallback_manifest_version(version: &str) -> Result<(), String> {
    let core = |v: &str| -> Option<(u64, u64, u64)> {
        let v = v.trim().trim_start_matches('v');
        let v = v.split(['-', '+']).next()?;
        let mut p = v.split('.').map(|x| x.parse::<u64>().ok());
        let t = (p.next()??, p.next()??, p.next()??);
        p.next().is_none().then_some(t)
    };
    let min = core(FALLBACK_MIN_VERSION).expect("FALLBACK_MIN_VERSION is x.y.z");
    match core(version) {
        Some(v) if v >= min => Ok(()),
        Some(_) => Err(format!(
            "the GitHub fallback names version {version}, below {FALLBACK_MIN_VERSION}: that is a K2 release, never taken as an update"
        )),
        None => Err(format!("the GitHub fallback names no version this updater can read ({version:?})")),
    }
}

/// Why a fetch failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchFail {
    /// No answer: connect, TLS or timeout error, a broken body, HTTP 404 or
    /// 5xx. The fallback may be tried.
    Unanswered(String),
    /// The host answered and the answer is refused (any other status, or
    /// content a check refused). Never a reason to try the fallback.
    Answered(String),
}

impl FetchFail {
    /// The message, as the caller reported it before the fallback existed.
    pub fn message(&self) -> &str {
        match self {
            FetchFail::Unanswered(m) | FetchFail::Answered(m) => m,
        }
    }

    /// A non-success HTTP status: 404 and 5xx are no answer, others are.
    pub fn from_status(code: u16, message: String) -> FetchFail {
        if code == 404 || (500..=599).contains(&code) {
            FetchFail::Unanswered(message)
        } else {
            FetchFail::Answered(message)
        }
    }
}

/// Where a fetch's bytes came from, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Primary,
    GithubFallback,
}

impl Source {
    /// `dl.k5.dev`-style host of `primary_url`, or `github fallback`.
    pub fn label(self, primary_url: &str) -> String {
        match self {
            Source::GithubFallback => "github fallback".into(),
            Source::Primary => url::Url::parse(primary_url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_string))
                .unwrap_or_else(|| "primary".into()),
        }
    }
}

/// Fetch `url` with `primary`; when it doesn't answer and `map` gives a
/// fallback, fetch that with `fallback`. The error is the primary's message
/// (exactly as before when there is no fallback), with the fallback's added
/// when one was tried.
pub fn fetch_with_fallback<T>(
    url: &str,
    map: impl FnOnce(&str) -> Option<String>,
    primary: impl FnOnce(&str) -> Result<T, FetchFail>,
    fallback: impl FnOnce(&str) -> Result<T, FetchFail>,
) -> Result<(T, Source), String> {
    let first = match primary(url) {
        Ok(v) => return Ok((v, Source::Primary)),
        Err(e) => e,
    };
    let FetchFail::Unanswered(why) = &first else {
        return Err(first.message().to_string());
    };
    let Some(fb) = map(url) else {
        return Err(why.clone());
    };
    if !is_fallback_url(&fb) {
        return Err(format!("{why} (the fallback {fb} is not one of the release repo's download paths; not fetched)"));
    }
    crate::log_debug!("[update] {url} didn't answer ({why}); trying the github fallback {fb}");
    match fallback(&fb) {
        Ok(v) => {
            crate::log_debug!("[update] fetched {fb} (source: github fallback)");
            Ok((v, Source::GithubFallback))
        }
        Err(e) => Err(format!("{why}; the github fallback {fb} failed too: {}", e.message())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const K5: Feeds<'static> = Feeds {
        app_feed: Some("https://dl.k5.dev/k5/releases/latest/download/latest.json"),
        daemon_feed: "https://dl.k5.dev/k5/releases/latest/download/daemon-latest.json",
        downloads: "https://dl.k5.dev/k5/releases/download",
        repo: "Alakazam-211/K2",
    };
    const REPOS: &[&str] = &["Alakazam-211/K2", "AlakazamLabs/K5"];

    #[test]
    fn the_pointers_map_to_the_k5_feed_tag() {
        assert_eq!(
            fallback_for_with(&K5, "https://dl.k5.dev/k5/releases/latest/download/latest.json").as_deref(),
            Some("https://github.com/Alakazam-211/K2/releases/download/k5-feed/latest.json")
        );
        assert_eq!(
            fallback_for_with(&K5, "https://dl.k5.dev/k5/releases/latest/download/daemon-latest.json").as_deref(),
            Some("https://github.com/Alakazam-211/K2/releases/download/k5-feed/daemon-latest.json")
        );
        let moved = Feeds { repo: "AlakazamLabs/K5", ..K5 };
        assert_eq!(
            fallback_for_with(&moved, K5.daemon_feed).as_deref(),
            Some("https://github.com/AlakazamLabs/K5/releases/download/k5-feed/daemon-latest.json")
        );
    }

    #[test]
    fn a_release_file_maps_to_the_same_file_on_github() {
        assert_eq!(
            fallback_for_with(&K5, "https://dl.k5.dev/k5/releases/download/v0.47.1/K5.app.tar.gz").as_deref(),
            Some("https://github.com/Alakazam-211/K2/releases/download/v0.47.1/K5.app.tar.gz")
        );
        assert_eq!(
            fallback_for_with(&K5, "https://dl.k5.dev/k5/releases/download/v0.47.1/k2-daemon-linux-x86_64.sig2").as_deref(),
            Some("https://github.com/Alakazam-211/K2/releases/download/v0.47.1/k2-daemon-linux-x86_64.sig2")
        );
    }

    #[test]
    fn anything_else_has_no_fallback() {
        for url in [
            "https://dl.k5.dev/k5/releases/latest/download/other.json",
            "https://dl.k5.dev/k5/releases/download/latest/K5.app.tar.gz",
            "https://dl.k5.dev/k5/releases/download/k2-feed/latest.json",
            "https://dl.k5.dev/k5/releases/download/k5-feed/latest.json",
            "https://dl.k5.dev/k5/releases/download/v0.47.1/a/b",
            "https://dl.k5.dev/k5/releases/download/v0.47.1/..",
            "https://dl.k5.dev/k5/releases/download/v0.47.1/K5.app.tar.gz?x=1",
            "https://dl.k5.dev/k5/releases/download/v0.47.1/K5%2Fapp",
            "https://dl.k5.dev/k5/releases/download/v0.47.1/",
            "https://dl.k5.dev/k5/releases/downloadx/v0.47.1/K5.app.tar.gz",
            "https://evil.example/k5/releases/download/v0.47.1/K5.app.tar.gz",
            "http://dl.k5.dev/k5/releases/download/v0.47.1/K5.app.tar.gz",
            "https://github.com/Alakazam-211/K2/releases/download/v0.47.1/K5.app.tar.gz",
            "https://api.github.com/repos/Alakazam-211/K2/releases/latest",
        ] {
            assert_eq!(fallback_for_with(&K5, url), None, "{url}");
        }
    }

    #[test]
    fn a_fallback_is_never_releases_latest_or_the_k2_feed() {
        let made = [
            fallback_for_with(&K5, K5.app_feed.expect("app feed")).expect("app pointer"),
            fallback_for_with(&K5, K5.daemon_feed).expect("daemon pointer"),
            fallback_for_with(&K5, "https://dl.k5.dev/k5/releases/download/v0.47.0/K5_0.47.0_aarch64.dmg").expect("file"),
        ];
        for m in &made {
            assert!(!m.contains("/releases/latest"), "{m}");
            assert!(!m.contains("/k2-feed/"), "{m}");
            assert!(is_fallback_url_in(REPOS, m), "{m}");
        }
        for url in [
            "https://github.com/Alakazam-211/K2/releases/latest/download/latest.json",
            "https://github.com/Alakazam-211/K2/releases/download/k2-feed/latest.json",
            "https://github.com/Alakazam-211/K2/releases/download/latest/latest.json",
            "https://github.com/someone/K2/releases/download/v0.47.0/K5.app.tar.gz",
            "https://github.com/Alakazam-211/K2/releases/download/v0.47.0/../x",
            "https://github.com:8443/Alakazam-211/K2/releases/download/v0.47.0/K5.app.tar.gz",
            "https://u@github.com/Alakazam-211/K2/releases/download/v0.47.0/K5.app.tar.gz",
            "http://github.com/Alakazam-211/K2/releases/download/v0.47.0/K5.app.tar.gz",
            "https://github.com/Alakazam-211/K2/releases/download/v0.47.0/K5.app.tar.gz?a=b",
            "https://objects.githubusercontent.com/x",
        ] {
            assert!(!is_fallback_url_in(REPOS, url), "{url}");
        }
        assert!(is_fallback_url_in(REPOS, "https://github.com/AlakazamLabs/K5/releases/download/k5-feed/latest.json"));
    }

    #[test]
    fn a_fallback_manifest_naming_a_k2_release_is_refused() {
        for v in ["0.46.20", "v0.46.20", "0.46.99", "0.40.1", "0.47", "", "zero"] {
            assert!(check_fallback_manifest_version(v).is_err(), "{v}");
        }
        for v in ["0.47.0", "0.47.1", "v0.48.0", "1.0.0", "0.47.0-rc.1"] {
            assert_eq!(check_fallback_manifest_version(v), Ok(()), "{v}");
        }
    }

    #[test]
    fn statuses_404_and_5xx_are_no_answer_the_rest_are_answers() {
        for c in [404, 500, 502, 503, 599] {
            assert!(matches!(FetchFail::from_status(c, String::new()), FetchFail::Unanswered(_)), "{c}");
        }
        for c in [301, 400, 401, 403, 410, 429] {
            assert!(matches!(FetchFail::from_status(c, String::new()), FetchFail::Answered(_)), "{c}");
        }
    }

    fn gh(u: &str) -> Option<String> {
        fallback_for_with(&K5, u)
    }

    #[test]
    fn the_fallback_is_tried_only_when_the_primary_did_not_answer() {
        let file = "https://dl.k5.dev/k5/releases/download/v0.47.1/K5.app.tar.gz";
        // Primary answers: no fallback.
        let tried = Cell::new(false);
        let got = fetch_with_fallback(file, gh, |_| Ok(1), |_| {
            tried.set(true);
            Ok(2)
        });
        assert_eq!(got, Ok((1, Source::Primary)));
        assert!(!tried.get());
        // Primary answered and was refused: the fallback is never asked.
        let got: Result<(i32, Source), String> = fetch_with_fallback(
            file,
            gh,
            |_| Err(FetchFail::Answered("http status 403".into())),
            |_| panic!("an answered refusal must not try the fallback"),
        );
        assert_eq!(got, Err("http status 403".into()));
        // No answer: the fallback, at the mapped URL.
        let asked = std::cell::RefCell::new(String::new());
        let got = fetch_with_fallback(file, gh, |_| Err(FetchFail::Unanswered("request failed: timed out".into())), |u| {
            *asked.borrow_mut() = u.to_string();
            Ok(2)
        });
        assert_eq!(got, Ok((2, Source::GithubFallback)));
        assert_eq!(asked.borrow().as_str(), "https://github.com/Alakazam-211/K2/releases/download/v0.47.1/K5.app.tar.gz");
        // No answer and no fallback (another brand, another URL): the primary's message, unchanged.
        let got: Result<(i32, Source), String> =
            fetch_with_fallback(file, |_| None, |_| Err(FetchFail::Unanswered("http status 503".into())), |_| panic!("no fallback"));
        assert_eq!(got, Err("http status 503".into()));
        // Both fail: both are said.
        let got: Result<(i32, Source), String> = fetch_with_fallback(
            file,
            gh,
            |_| Err(FetchFail::Unanswered("request failed: dns".into())),
            |_| Err(FetchFail::Unanswered("http status 404".into())),
        );
        let e = got.expect_err("both failed");
        assert!(e.starts_with("request failed: dns") && e.contains("github fallback") && e.contains("http status 404"), "{e}");
        // A mapping that isn't a release-repo path is never fetched.
        let got: Result<(i32, Source), String> = fetch_with_fallback(
            file,
            |_| Some("https://github.com/Alakazam-211/K2/releases/latest/download/latest.json".into()),
            |_| Err(FetchFail::Unanswered("x".into())),
            |_| panic!("releases/latest is never fetched"),
        );
        assert!(got.is_err());
    }

    #[test]
    fn redirects_only_to_the_repo_or_githubs_asset_hosts() {
        assert!(fallback_redirect_allowed("https://github.com/AlakazamLabs/K5/releases/download/v0.47.1/K5.app.tar.gz"));
        assert!(fallback_redirect_allowed("https://release-assets.githubusercontent.com/x/y?sig=1"));
        assert!(fallback_redirect_allowed("https://objects.githubusercontent.com/x"));
        assert!(!fallback_redirect_allowed("http://objects.githubusercontent.com/x"));
        assert!(!fallback_redirect_allowed("https://objects.githubusercontent.com:444/x"));
        assert!(!fallback_redirect_allowed("https://dl.k5.dev.evil/x"));
        assert!(!fallback_redirect_allowed("https://github.com/Alakazam-211/K2/releases/latest"));
    }

    /// Brand k5 has the fallback, at its own feeds; every other brand has
    /// none, so its fetches are what they were.
    #[test]
    fn only_brand_k5_has_a_fallback() {
        if brand::BRAND_ID == "k5" {
            assert!(this_build().is_some(), "k5 has the fallback");
            let app = brand::APP_FEED_URL.expect("k5 has an app feed");
            let m = fallback_for(app).expect("the app pointer falls back");
            assert_eq!(m, format!("https://github.com/{}/releases/download/k5-feed/latest.json", brand::RELEASE_REPO));
            assert!(fallback_for(brand::DAEMON_FEED_URL).is_some());
            assert!(fallback_for(&brand::release_file_url("0.47.1", "K5.app.tar.gz")).is_some());
        } else {
            assert!(this_build().is_none(), "{} has no GitHub fallback", brand::BRAND_ID);
            for u in brand::APP_FEED_URL.into_iter().chain([brand::DAEMON_FEED_URL]) {
                assert_eq!(fallback_for(u), None, "{u}");
            }
            assert_eq!(fallback_for(&brand::release_file_url("0.47.1", "K5.app.tar.gz")), None);
        }
    }
}
