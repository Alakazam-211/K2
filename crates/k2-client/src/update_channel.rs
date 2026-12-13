//! The update channel: stable (every install) or beta ("Get beta
//! updates", the `betaUpdates` setting).
//!
//! **Beta** gets release candidates (`x.y.z-rc.N`) as they are released,
//! then the release itself; **stable** gets releases only, exactly as
//! before this switch existed. The setting lives in the daemon's
//! `settings.json` (`k2_core::app_settings`, Owner or Admin to change); the
//! daemon's self-update and the desktop app's updater both read it, so the
//! two never disagree ([`beta_on`]).
//!
//! **Where the beta feed is.** A fixed GitHub release tag on the release
//! repo, [`BETA_FEED_TAG`] (a prerelease, never Latest), holding the two
//! pointers byte for byte as the release `v<version>` published them:
//! `latest.json` (the app's) and `daemon-latest.json` (the daemon's). Their
//! download URLs are that release's GitHub files: an rc is only on GitHub
//! (it never goes to the brand's own download host). `scripts/k5-feed.sh
//! beta` moves it; an rc moves it and nothing else, a release moves it with
//! the stable feeds. Every check on what is downloaded is the stable
//! path's: the update keys' signature naming the file and the version, the
//! version gate, the bundle id. A beta manifest must also name a K5
//! version ([`crate::update_fallback::check_fallback_manifest_version`]),
//! since the repo holds K2's releases too.
//!
//! **Brand k5 only** ([`AVAILABLE`]): ours, updating itself, releases off
//! GitHub (the same builds that have the GitHub fallback). Every other
//! brand has no beta channel and reads its stable feed whatever the file
//! says.
//!
//! **Default.** Off, except in a build that is itself a release candidate:
//! someone who installed a test release gets test releases until they turn
//! it off. A person's choice (the key in the file) always wins. Turning it
//! off never downgrades: an install on `0.47.6-rc.2` stays there until
//! `0.47.6` (newer than every rc of it) reaches the stable feed.

use crate::brand;

/// The settings key (`settings.json`, `/cli/settings/update`).
pub const SETTING_KEY: &str = "betaUpdates";

/// The GitHub release tag that holds the beta feed's two pointers.
pub const BETA_FEED_TAG: &str = "k5-beta-feed";

/// Whether this build has a beta channel at all (brand k5).
pub const AVAILABLE: bool = crate::update_fallback::ENABLED && brand::package::AUTO_UPDATE;

/// Which feed an updater reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Stable,
    Beta,
}

impl Channel {
    /// `stable` / `beta` (the routes' and the renderer's word).
    pub fn as_wire(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Beta => "beta",
        }
    }
}

/// `x.y.z-rc.N` (N from 1, a leading `v` allowed): a release candidate.
pub fn is_release_candidate(version: &str) -> bool {
    let v = version.trim().trim_start_matches('v');
    let Some((core, n)) = v.split_once("-rc.") else {
        return false;
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3 && parts.iter().all(|p| digits(p)) && digits(n) && !n.starts_with('0')
}

/// The default when the file doesn't say: on in a release-candidate build
/// (`running`), off otherwise.
pub fn default_for(running: &str) -> bool {
    is_release_candidate(running)
}

/// Whether beta updates are on for this build: `stored` is the file's
/// `betaUpdates` (None: not set), `running` this build's version. Always
/// false where the brand has no beta channel ([`AVAILABLE`]).
pub fn beta_on(stored: Option<bool>, running: &str) -> bool {
    beta_on_with(AVAILABLE, stored, running)
}

/// [`beta_on`] with the brand's answer given (tests, any brand's build).
pub fn beta_on_with(available: bool, stored: Option<bool>, running: &str) -> bool {
    available && stored.unwrap_or_else(|| default_for(running))
}

/// [`beta_on`] as a [`Channel`].
pub fn channel(stored: Option<bool>, running: &str) -> Channel {
    if beta_on(stored, running) {
        Channel::Beta
    } else {
        Channel::Stable
    }
}

/// The beta feed's pointer `name` (`latest.json`, `daemon-latest.json`) on
/// `repo`'s [`BETA_FEED_TAG`].
pub fn beta_feed_url_in(repo: &str, name: &str) -> String {
    format!("https://github.com/{repo}/releases/download/{BETA_FEED_TAG}/{name}")
}

/// The app's beta pointer, or None (no beta channel in this brand).
pub fn beta_app_feed() -> Option<String> {
    AVAILABLE.then(|| beta_feed_url_in(brand::RELEASE_REPO, "latest.json"))
}

/// The daemon's beta pointer, or None (no beta channel in this brand).
pub fn beta_daemon_feed() -> Option<String> {
    AVAILABLE.then(|| beta_feed_url_in(brand::RELEASE_REPO, "daemon-latest.json"))
}

/// `url` is one of the beta feed's pointers: https on github.com, no port,
/// user, query or fragment, `/<repo>/releases/download/k5-beta-feed/<name>`
/// for one of [`brand::RELEASE_REPO_NAMES`] (GitHub redirects the repo's
/// old name to its new one), `<name>` `latest.json` or `daemon-latest.json`.
pub fn is_beta_feed_url(url: &str) -> bool {
    is_beta_feed_url_in(brand::RELEASE_REPO_NAMES, url)
}

/// [`is_beta_feed_url`] for explicit repo names.
pub fn is_beta_feed_url_in(repos: &[&str], url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else { return false };
    if u.scheme() != "https" || u.port().is_some() || !u.username().is_empty() || u.password().is_some() {
        return false;
    }
    if u.host_str() != Some("github.com") || u.query().is_some() || u.fragment().is_some() {
        return false;
    }
    repos.iter().any(|r| {
        u.path()
            .strip_prefix(&format!("/{r}/releases/download/{BETA_FEED_TAG}/"))
            .is_some_and(|name| name == "latest.json" || name == "daemon-latest.json")
    })
}

/// What a beta-channel fetch may read: a beta pointer, or a release file
/// on the release repo's GitHub releases (`…/releases/download/v<version>/<file>`,
/// where a beta manifest's downloads are). Never `releases/latest`, never
/// another tag.
pub fn beta_url_allowed(url: &str) -> bool {
    is_beta_feed_url(url) || is_release_file_url(url)
}

/// A redirect a beta-channel fetch may follow: to [`beta_url_allowed`]
/// (the repo's old name redirects to its new one) or to GitHub's asset
/// hosts (where release downloads land), https only, no port or user.
pub fn beta_redirect_allowed(url: &str) -> bool {
    if beta_url_allowed(url) {
        return true;
    }
    let Ok(u) = url::Url::parse(url) else { return false };
    u.scheme() == "https"
        && u.port().is_none()
        && u.username().is_empty()
        && u.host_str().is_some_and(|h| brand::GITHUB_ASSET_HOSTS.contains(&h))
}

/// A release file on the release repo's GitHub releases (a `v…` tag; the
/// fallback's feed tag `k5-feed` is not one).
fn is_release_file_url(url: &str) -> bool {
    crate::update_fallback::is_fallback_url(url)
        && !url.contains(&format!("/releases/download/{}/", crate::update_fallback::FALLBACK_FEED_TAG))
}

/// A beta manifest names a version this updater may take from GitHub: K5's
/// (the repo holds K2's releases too).
pub fn check_beta_manifest_version(version: &str) -> Result<(), String> {
    crate::update_fallback::check_fallback_manifest_version(version)
        .map_err(|e| e.replace("the GitHub fallback", "the beta feed"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPOS: &[&str] = &["Alakazam-211/K2", "AlakazamLabs/K5"];

    #[test]
    fn release_candidates_are_x_y_z_rc_n() {
        for v in ["0.47.6-rc.1", "v0.47.6-rc.2", "1.0.0-rc.10"] {
            assert!(is_release_candidate(v), "{v}");
        }
        for v in ["0.47.6", "0.47.6-rc.0", "0.47.6-rc.01", "0.47.6-rc", "0.47.6-beta.1", "0.47-rc.1", "0.47.6-rc.1.2", "", "x.y.z-rc.1"] {
            assert!(!is_release_candidate(v), "{v}");
        }
    }

    /// Off by default in a release, on by default in an rc build; a stored
    /// choice wins both ways; no beta channel means stable whatever the
    /// file says.
    #[test]
    fn the_default_and_a_persons_choice() {
        assert!(!beta_on_with(true, None, "0.47.6"));
        assert!(beta_on_with(true, None, "0.47.6-rc.1"));
        assert!(beta_on_with(true, Some(true), "0.47.6"));
        assert!(!beta_on_with(true, Some(false), "0.47.6-rc.1"), "turned off on an rc build: off");
        for stored in [None, Some(true), Some(false)] {
            for running in ["0.47.6", "0.47.6-rc.1"] {
                assert!(!beta_on_with(false, stored, running), "no beta channel: {stored:?} {running}");
            }
        }
    }

    #[test]
    fn the_beta_feed_is_a_fixed_tag_on_the_release_repo() {
        assert_eq!(
            beta_feed_url_in("Alakazam-211/K2", "latest.json"),
            "https://github.com/Alakazam-211/K2/releases/download/k5-beta-feed/latest.json"
        );
        for r in REPOS {
            for n in ["latest.json", "daemon-latest.json"] {
                assert!(is_beta_feed_url_in(REPOS, &beta_feed_url_in(r, n)), "{r} {n}");
            }
        }
        for bad in [
            "http://github.com/Alakazam-211/K2/releases/download/k5-beta-feed/latest.json",
            "https://github.com:8443/Alakazam-211/K2/releases/download/k5-beta-feed/latest.json",
            "https://evil.example.com/Alakazam-211/K2/releases/download/k5-beta-feed/latest.json",
            "https://github.com/evil/K2/releases/download/k5-beta-feed/latest.json",
            "https://github.com/Alakazam-211/K2/releases/download/k5-feed/latest.json",
            "https://github.com/Alakazam-211/K2/releases/download/k5-beta-feed/other.json",
            "https://github.com/Alakazam-211/K2/releases/download/k5-beta-feed/latest.json?x=1",
            "https://github.com/Alakazam-211/K2/releases/latest/download/latest.json",
        ] {
            assert!(!is_beta_feed_url_in(REPOS, bad), "{bad}");
        }
    }

    /// Where a beta fetch may go: the pointers, the repo's version-tagged
    /// release files (an rc's tag included), GitHub's asset hosts on a
    /// redirect. Never the stable fallback tag, releases/latest, another
    /// host or plain http.
    #[test]
    fn beta_fetches_stay_on_the_release_repo() {
        let gh = format!("https://github.com/{}/releases/download", brand::RELEASE_REPO);
        assert!(beta_url_allowed(&format!("{gh}/{BETA_FEED_TAG}/latest.json")));
        assert!(beta_url_allowed(&format!("{gh}/v0.47.6-rc.1/K5.app.tar.gz")));
        assert!(beta_url_allowed(&format!("{gh}/v0.47.6/k2-daemon-linux-x86_64")));
        assert!(!beta_url_allowed(&format!("{gh}/k5-feed/latest.json")));
        assert!(!beta_url_allowed(&format!("{gh}/k2-feed/latest.json")));
        assert!(!beta_url_allowed(&format!("https://github.com/{}/releases/latest/download/latest.json", brand::RELEASE_REPO)));
        assert!(!beta_url_allowed("https://dl.example.com/k5/releases/download/v0.47.6-rc.1/K5.app.tar.gz"));
        assert!(beta_redirect_allowed("https://release-assets.githubusercontent.com/x/y"));
        assert!(beta_redirect_allowed("https://objects.githubusercontent.com/x/y"));
        assert!(!beta_redirect_allowed("http://objects.githubusercontent.com/x/y"));
        assert!(!beta_redirect_allowed("https://example.com/x"));
    }

    #[test]
    fn a_beta_manifest_must_name_a_k5_version() {
        assert!(check_beta_manifest_version("0.47.6-rc.1").is_ok());
        assert!(check_beta_manifest_version("0.47.6").is_ok());
        let e = check_beta_manifest_version("0.46.20").expect_err("a K2 release");
        assert!(e.contains("beta feed") && e.contains("0.46.20"), "{e}");
        assert!(check_beta_manifest_version("nonsense").is_err());
    }

    /// This build's pointers: brand k5 has them, on the release repo;
    /// every other brand has none.
    #[test]
    fn this_brands_beta_feed() {
        if AVAILABLE {
            assert_eq!(beta_app_feed().as_deref(), Some(beta_feed_url_in(brand::RELEASE_REPO, "latest.json").as_str()));
            assert!(is_beta_feed_url(&beta_daemon_feed().expect("a daemon pointer")));
            assert_eq!(brand::BRAND_ID, "k5");
        } else {
            assert_eq!(beta_app_feed(), None);
            assert_eq!(beta_daemon_feed(), None);
            assert!(!beta_on(Some(true), "0.47.6-rc.1"), "no beta channel: stable whatever the file says");
        }
    }
}
