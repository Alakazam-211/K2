//! The product's names, one definition each, ahead of a rename.
//!
//! The command's name, its aliases, the product's name and the brand's id
//! come from the brand file, `brand/<id>/brand.toml` (`brand/k2` unless
//! `K2_BRAND_DIR` names another folder), through the `k2-brand` crate,
//! and are re-exported here. The rest is still defined here.
//!
//! What people and agents read as the product's name, the command's name,
//! the public website, the support address and the repo releases come
//! from. Code that prints one of these, or builds a URL from one, uses
//! this module, so a later rename is a change here and not a search across
//! the tree. `k2_core::brand` re-exports it; the renderer's copy is
//! `src/renderer/lib/brand.ts` (its test reads this file and the default
//! brand file, and fails when they drift). `scripts/brand-gate.sh` keeps
//! new hard-coded product names out of the rest of the Rust and renderer
//! code.
//!
//! These are names for words and links only. Names other programs hold
//! (bundle ids, launchd labels, unit names, token prefixes, headers,
//! cookies, crypto tags, asset names an installed copy checks) are not
//! here and do not follow these: they have their own homes and rules.
//!
//! The text forms are macros as well as consts, so a `const` sentence can
//! be built with `concat!` (`concat!("run ", cli_name!(), " app list")`)
//! and still be one `&'static str`. Each const is defined from its macro.

/// The brand mark every binary carries, the session's brand in a
/// terminal's environment, and the brand headers of a local answer
/// ([`session::marked_brand_id`], [`session::mismatch`]).
pub mod session;

// From the brand file: the command's name and the product's name as
// literals for `concat!` (`cli_name!()`, `product_name!()`, at this
// crate's root, lib.rs), as consts, the command's aliases with their modes, and the
// brand's id. And the reserved-label rule: a label no server of this brand
// may take (the shared control plane's list and rules, and the brand's own
// `zones.reserved`).
/// The CLI's renamer (k2-brand's brand_text.rs): the names our sources
/// spell, and this build's in their place.
pub use k2_brand::brand_text;
/// The menu bar / tray icon the app compiles in (k2-brand's `tray`: the
/// brand's own from `look.icons`, else resources/tray-icon.png).
pub use k2_brand::tray;

pub use k2_brand::{
    label_is_reserved, AliasMode, BRAND_ID, CLI_ALIASES, CLI_ALIAS_MODES, CLI_NAME, CLI_NO_BASH, IS_OURS,
    LOGIN_NAME, PRODUCT_NAME, REFUSES_RESERVED_LABELS,
};

/// The repo releases come from (`owner/name`), as a literal: every
/// release URL is built from this. The repo is moving from Alakazam-211/K2
/// to AlakazamLabs/K5 (a transfer and rename, which GitHub redirects). This
/// stays the old name until the move; on move day it becomes the repo's new
/// name, and this line is the whole change on the Rust side. Code that
/// compares a repo name accepts every name in [`RELEASE_REPO_NAMES`], so a
/// build made before the move accepts the new name and one made after
/// still accepts the old.
#[macro_export]
macro_rules! release_repo {
    () => {
        "Alakazam-211/K2"
    };
}

/// The company that makes it: the brand file's `names.company`, or the
/// default brand's when the file leaves it out ("Alakazam Labs" in ours).
pub const COMPANY_NAME: &str = k2_brand::names::COMPANY;

/// The brand's Postal code (`[mail] postal_code`): its boxes' Postal
/// addresses are `handle::label.<code>.postal.bot`. None (ours):
/// `handle::label.postal.bot`.
pub const POSTAL_CODE: Option<&str> = k2_brand::mail::POSTAL_CODE;

/// The server's own agent's default name: the brand file's
/// `agent.server_name` (Kessel in ours; a brand that isn't ours names its
/// own, or gets "Server Assistant").
pub const SERVER_AGENT_NAME: &str = k2_brand::agent::SERVER_NAME;

/// A new server agent's handle and folder name: `agent.server_handle`
/// (kessel in ours, "assistant" in a brand that leaves it out).
pub const SERVER_AGENT_HANDLE: &str = k2_brand::agent::SERVER_HANDLE;

/// Its handle while another workspace holds [`SERVER_AGENT_HANDLE`]
/// (kessel5 in ours).
pub const SERVER_AGENT_FALLBACK_HANDLE: &str = k2_brand::agent::SERVER_FALLBACK_HANDLE;

/// The product with its maker: the brand file's `names.lockup`, or
/// "<product> by <company>" when the file leaves it out ("K2 by Alakazam
/// Labs" in ours). A partner names its own.
pub const PRODUCT_LOCKUP: &str = k2_brand::names::LOCKUP;

/// The public website: the brand file's `links.site`, or the default
/// brand's ("https://k2.dev" in ours).
pub const PUBLIC_SITE: &str = k2_brand::links::SITE;

/// The product's short name: the brand file's `names.short` ("K2" in
/// ours). The daemon's User-Agent is built from it, less its spaces.
pub const SHORT_NAME: &str = k2_brand::names::SHORT;

/// The zone boxes are named under (`<label>.k2.dev`): the hosts module's
/// primary zone, under the name this module gives it.
pub const INFRA_ZONE: &str = crate::hosts::PRIMARY_ZONE;

/// The zones this product serves boxes under today, primary first. A
/// client asks the daemon for this list (`/boot-status` `hostedZones`)
/// instead of carrying its own, so a zone that is not public yet is in no
/// client binary. Narrower than `hosts::ZONES`, which also holds zones
/// kept as ours for the checks that refuse our own names, before anything
/// is served under them.
pub const HOSTED_ZONES: &[&str] = &[crate::hosts::PRIMARY_ZONE];

/// Where people write for help: the brand file's `links.support_email`, or
/// the default brand's ("hello@alakazamlabs.com" in ours).
pub const SUPPORT_EMAIL: &str = k2_brand::links::SUPPORT_EMAIL;

/// Where people write when their server can't send feedback: the brand
/// file's `links.contact_email`, or the default brand's
/// ("hello@alakazamlabs.com" in ours).
pub const CONTACT_EMAIL: &str = k2_brand::links::CONTACT_EMAIL;

/// The brand's public source repo page: the brand file's `links.repo`
/// (a CLI page's `{repo}` slot). In ours it is [`RELEASE_REPO_URL`]: brand/k2's
/// `links.repo` is the one place the repo's URL is written for text, and
/// `release_repo!()` (with its bash, release and signer copies) is held
/// equal to it by `brand_repo_link_is_the_release_repo` and brand.test.ts.
/// A partner's build names its own here; a release's files, the root
/// helper's installer among them, come from the brand's own
/// [`RELEASE_DOWNLOAD_BASE`] (a page's `{downloads}` slot).
pub const REPO_URL: &str = k2_brand::links::REPO;

/// The brand's terms of service page (`links.terms`); None: the brand
/// has none (ours). Sign-in forms link it beside [`PRIVACY_URL`].
pub const TERMS_URL: Option<&str> = k2_brand::links::TERMS;

/// The brand's privacy policy page (`links.privacy`); None: none (ours).
pub const PRIVACY_URL: Option<&str> = k2_brand::links::PRIVACY;

/// The repo releases come from, `owner/name`.
pub const RELEASE_REPO: &str = release_repo!();

/// Every name the release repo answers to, `owner/name`: its name before
/// the move and its name after. A check that compares a name (is this our
/// repo, our patched wry) accepts exactly these, never any other; code
/// that builds a URL uses [`RELEASE_REPO`], which is one of them.
pub const RELEASE_REPO_NAMES: &[&str] = &["Alakazam-211/K2", "AlakazamLabs/K5"];

/// `url` is the release repo's git URL as Cargo writes it, under one of
/// [`RELEASE_REPO_NAMES`]: `https://github.com/<owner>/<name>`, optionally
/// with `git+` before it, `.git` after the name, and a `?query` or
/// `#fragment` (`git+https://github.com/Alakazam-211/K2?rev=abc#abc`).
/// The `owner/name` must be the whole path, compared exactly, case and all,
/// as the release trust checks compare it (k2sign's attestation identity,
/// the renderer's `isReleaseUrl`): not `evil/Alakazam-211/K2`, not
/// `Alakazam-211/K2/tree/x`, not `alakazam-211/k2`, not another host.
pub fn is_release_repo_url(url: &str) -> bool {
    let url = url.strip_prefix("git+").unwrap_or(url);
    let Some(rest) = url.strip_prefix("https://github.com/") else {
        return false;
    };
    let path = rest.find(['?', '#']).map_or(rest, |i| &rest[..i]);
    let path = path.strip_suffix(".git").unwrap_or(path);
    RELEASE_REPO_NAMES.contains(&path)
}

/// The repo's page.
pub const RELEASE_REPO_URL: &str = concat!("https://github.com/", release_repo!());

/// Where a release's files are downloaded from: `<this>/v<version>/<asset>`
/// ([`release_file_url`]). The brand file's `feeds.downloads`: in brand k2
/// the release repo's GitHub releases, byte for byte; a brand that isn't
/// ours names its own.
pub const RELEASE_DOWNLOAD_BASE: &str = k2_brand::feeds::DOWNLOADS;

/// One release file: `<RELEASE_DOWNLOAD_BASE>/v<version>/<file>`, the one
/// shape every release download takes (the App engine, the root helper's
/// installer, a compute node, the daemon's and the app's packages).
pub fn release_file_url(version: &str, file: &str) -> String {
    release_file_url_at(RELEASE_DOWNLOAD_BASE, version, file)
}

/// [`release_file_url`] under another base (an env override): a `/` at
/// the base's end is dropped.
pub fn release_file_url_at(base: &str, version: &str, file: &str) -> String {
    format!("{}/v{version}/{file}", base.trim_end_matches('/'))
}

/// The Linux app packages a release ships, by kind (`deb`, `rpm`,
/// `appimage`, `arch`), as this build's brand names them: the deb, rpm and
/// AppImage after the product (`tauri build` names them; a space becomes
/// "." as GitHub does to an uploaded file, scripts/lib/release-names.sh's
/// rule), the Arch package after the command (its pkgname,
/// packaging/linux-brand.py). Brand k2: `K2_<v>_amd64.deb`,
/// `K2-<v>-1.x86_64.rpm`, `K2_<v>_amd64.AppImage`, `k2-<v>-x86_64.pkg.tar.zst`,
/// exactly what K2 has always published; brand k5: K5's and `k5-…`. Never
/// the other brand's: a K5 install updates from K5's package (0.47.0).
pub fn linux_package_asset(kind: &str, version: &str) -> Option<String> {
    linux_package_asset_for(CLI_NAME, PRODUCT_NAME, kind, version)
}

/// [`linux_package_asset`] for a brand whose command is `command` and product
/// `product` (the tests check K5's names without a K5 build).
pub fn linux_package_asset_for(command: &str, product: &str, kind: &str, version: &str) -> Option<String> {
    let stem = product.replace(' ', ".");
    match kind {
        "deb" => Some(format!("{stem}_{version}_amd64.deb")),
        "rpm" => Some(format!("{stem}-{version}-1.x86_64.rpm")),
        "appimage" => Some(format!("{stem}_{version}_amd64.AppImage")),
        "arch" => Some(format!("{command}-{version}-x86_64.pkg.tar.zst")),
        _ => None,
    }
}

/// The curl a printed root-helper install line runs, up to the URL. Ours
/// follows the release repo's redirect to GitHub's asset host (`-L`), and
/// only over https, the first request and every redirect. A brand that
/// isn't ours fetches from its own downloads, which need no redirect: no
/// `-L`, https only.
pub const INSTALL_CURL: &str =
    if IS_OURS { "curl -fsSL --proto '=https' --proto-redir '=https'" } else { "curl -fsS --proto '=https'" };

/// The fetch half of the printed root-helper install line under `base`:
/// [`INSTALL_CURL`] and `<base>/v<version>/install-root-helper.sh`.
pub fn root_helper_install_fetch_at(base: &str, version: &str) -> String {
    format!("{INSTALL_CURL} {}", release_file_url_at(base, version, "install-root-helper.sh"))
}

/// [`root_helper_install_fetch_at`] under [`RELEASE_DOWNLOAD_BASE`].
pub fn root_helper_install_fetch(version: &str) -> String {
    root_helper_install_fetch_at(RELEASE_DOWNLOAD_BASE, version)
}

/// The prefix every release page and release file URL starts with.
pub const RELEASES_URL_PREFIX: &str = concat!("https://github.com/", release_repo!(), "/releases/");

/// `a == b`, byte for byte, in a `const`.
pub(crate) const fn same_text(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Whether this build's releases are the release repo's GitHub releases:
/// the brand is ours and its `feeds.downloads` is that repo's download
/// base, exactly (brand k2, and k5-preview). Then the update commands ask
/// GitHub's API for the release repo, as before. Brand k5 has its own
/// download host (dl.k5.dev), and a brand that isn't ours has its own
/// feeds: both ask their app feed ([`APP_FEED_URL`]) and never GitHub.
pub const RELEASES_ON_GITHUB: bool =
    IS_OURS && same_text(RELEASE_DOWNLOAD_BASE, concat!("https://github.com/", release_repo!(), "/releases/download"));

// The repo move's trap, at build time: brand k2 and k5-preview take their
// releases from GitHub, so their `feeds.downloads` must be release_repo!()'s
// download base. A move that flips one without the other would make
// RELEASES_ON_GITHUB false there (no error, the update commands stop asking
// GitHub); this stops the build instead.
const _: () = assert!(
    !(same_text(BRAND_ID, "k2") || same_text(BRAND_ID, "k5-preview")) || RELEASES_ON_GITHUB,
    "feeds.downloads must be release_repo!()'s GitHub download base in brand k2/k5-preview: flip them together"
);

/// GitHub's API answer for the newest release, when the releases are on
/// GitHub ([`RELEASES_ON_GITHUB`]). None otherwise: the build asks its app
/// feed ([`APP_FEED_URL`], latest.json's `version`) and never the release
/// repo.
pub const RELEASES_LATEST_API: Option<&str> = if RELEASES_ON_GITHUB {
    Some(concat!("https://api.github.com/repos/", release_repo!(), "/releases/latest"))
} else {
    None
};

/// GitHub's API answer for the ten newest releases, when the releases are
/// on GitHub; None otherwise, as [`RELEASES_LATEST_API`].
pub const RELEASES_LIST_API: Option<&str> = if RELEASES_ON_GITHUB {
    Some(concat!("https://api.github.com/repos/", release_repo!(), "/releases?per_page=10"))
} else {
    None
};

/// The desktop app's update feed (also `plugins.updater.endpoints` in
/// `src-tauri/tauri.conf.json`): the brand file's `[package] update_feed`.
/// None: the build doesn't update itself.
pub const APP_FEED_URL: Option<&str> = package::UPDATE_FEED;

/// The headless daemon's update feed: the brand file's `feeds.daemon`.
pub const DAEMON_FEED_URL: &str = k2_brand::feeds::DAEMON;

/// The first version this brand's updaters never install
/// ([`crate::update_gate`]). Brand k2: 0.47.0, which is K5, a new app
/// built from brand/k5 and signed with K2's own update keys; a K2 install
/// reaches it through Upgrade to K5, never as an update. None for every
/// other brand (K5 itself updates to 0.47.x).
pub const OTHER_PRODUCT_FROM: Option<&str> = if same_text(BRAND_ID, "k2") { Some("0.47.0") } else { None };

/// The product that follows this one, for the update refusal's words
/// (brand k2: K5). Only read when [`OTHER_PRODUCT_FROM`] is set.
pub const SUCCESSOR_NAME: &str = "K5";

/// GitHub's hosts its release downloads redirect to, taken with
/// `github.com` when a feed is there.
pub(crate) const GITHUB_ASSET_HOSTS: [&str; 2] = ["objects.githubusercontent.com", "release-assets.githubusercontent.com"];

/// The host of an https URL, or `None`.
fn https_host(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    if u.scheme() != "https" {
        return None;
    }
    u.host_str().map(str::to_string)
}

/// The hosts of `urls`, each once, in order, and GitHub's asset hosts when
/// one is `github.com`.
fn hosts_of(urls: &[&'static str]) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for url in urls {
        if let Some(h) = https_host(url) {
            if !out.iter().any(|o| *o == h) {
                out.push(Box::leak(h.into_boxed_str()));
            }
        }
    }
    if out.contains(&"github.com") {
        out.extend(GITHUB_ASSET_HOSTS);
    }
    out
}

/// The hosts an app update may be downloaded from: the hosts of
/// [`APP_FEED_URL`] and [`RELEASE_DOWNLOAD_BASE`], in that order, and
/// GitHub's asset hosts when one of them is `github.com` (brand k2:
/// github.com and its two asset hosts, as before). A brand that isn't ours
/// gets its own hosts only.
pub fn app_update_hosts() -> &'static [&'static str] {
    static HOSTS: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    HOSTS.get_or_init(|| {
        let urls: Vec<&'static str> = APP_FEED_URL.into_iter().chain([RELEASE_DOWNLOAD_BASE]).collect();
        hosts_of(&urls)
    })
}

/// The hosts the release feeds and files are on: [`app_update_hosts`]'s,
/// with [`DAEMON_FEED_URL`]'s after the app feed's. What a brand that
/// isn't ours follows a redirect to when it asks its own feeds.
pub fn release_hosts() -> &'static [&'static str] {
    static HOSTS: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    HOSTS.get_or_init(|| {
        let urls: Vec<&'static str> = APP_FEED_URL.into_iter().chain([DAEMON_FEED_URL, RELEASE_DOWNLOAD_BASE]).collect();
        hosts_of(&urls)
    })
}

/// Whether an app update may be fetched from `url`: https, no port, on
/// one of [`app_update_hosts`]. Anything else, a redirect elsewhere
/// included, is refused before a byte is read.
pub fn app_update_url_allowed(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else {
        return false;
    };
    u.scheme() == "https" && u.port().is_none() && u.host_str().is_some_and(|h| app_update_hosts().contains(&h))
}

/// The page of one release: `…/releases/tag/v<version>`. A leading `v` on
/// `version` is not doubled; nothing else is trimmed.
pub fn release_tag_url(version: &str) -> String {
    format!("{RELEASES_URL_PREFIX}tag/v{}", version.strip_prefix('v').unwrap_or(version))
}

/// Where a daemon's text template puts the command's name: a hint sent as
/// a template beside the hint (`hintTemplate`, white-label C5) holds this,
/// so a CLI of another brand can put its own name there.
pub const CLI_SLOT: &str = "{cli}";

/// Where a daemon's text template puts the product's name.
pub const PRODUCT_SLOT: &str = "{product}";

/// A text template with `cli` and `product` put in for [`CLI_SLOT`] and
/// [`PRODUCT_SLOT`]: the command's name first, then the product's (the
/// shell CLI's `k2_hint_fill` does the same, in that order).
pub fn fill_names_with(template: &str, cli: &str, product: &str) -> String {
    template.replace(CLI_SLOT, cli).replace(PRODUCT_SLOT, product)
}

/// [`fill_names_with`] with this build's names.
pub fn fill_names(template: &str) -> String {
    fill_names_with(template, CLI_NAME, PRODUCT_NAME)
}

// The app's identity, from the brand file's `[package] bundle_id` (the
// bundle and helper ids, launchd labels, keychain services, the power
// helper's paths, the URL scheme), what the build may set up beside itself
// (`install`) and whether it updates itself (`package`). Code names these,
// never `dev.k2.*`. (The bash hand-off switch, CLI_NO_BASH, is above.)
pub use k2_brand::{ids, install, machine, package};

/// A keychain service as this brand names it. Code (and the renderer,
/// through the Tauri secret commands) spells the default brand's names:
/// `dev.k2.<part>` for a part of [`ids::KEYCHAIN_SERVICES`] becomes this
/// brand's `<prefix>.<part>`, and a K2SO-era `com.k2so.<part>` becomes the
/// same when this brand does not own those ([`ids::K2SO_LEGACY`]), so
/// another brand never reads or deletes K2's items. Any other name is
/// returned as it is. For brand/k2 every name is returned as it is.
pub fn keychain_service(name: &str) -> String {
    for old in ["dev.k2.", "com.k2so."] {
        let Some(part) = name.strip_prefix(old) else {
            continue;
        };
        if old == "com.k2so." && ids::K2SO_LEGACY {
            return name.to_string();
        }
        let own = format!("{}.{part}", ids::PREFIX);
        if ids::KEYCHAIN_SERVICES.contains(&own.as_str()) {
            return own;
        }
    }
    name.to_string()
}

/// A K2SO-era name (a launchd label, a keychain service) when this brand
/// owns it, else `own`: a brand other than k2 reads its own name there, so
/// a legacy fallback never reaches K2's items.
pub const fn k2so_legacy_or<'a>(legacy: &'a str, own: &'a str) -> &'a str {
    if ids::K2SO_LEGACY {
        legacy
    } else {
        own
    }
}

/// Tests: the value a test pins. In brand k2 that is `k2s`, the literal
/// the test pinned before brands, so brand k2's run is unchanged; in any
/// other brand it is `own`, the same value built from the brand pack.
#[cfg(test)]
pub(crate) fn k2_or(k2s: &str, own: impl FnOnce() -> String) -> String {
    if BRAND_ID == "k2" {
        k2s.to_string()
    } else {
        own()
    }
}


/// Tests: `<this brand's id prefix>.<part>`, a launchd label's name.
#[cfg(test)]
pub(crate) fn own_label(part: &str) -> String {
    format!("{}.{part}", ids::PREFIX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{cli_name, product_name};

    /// Whether this is brand k2, the default build: the literal values
    /// below are pinned only there; the relations hold in every brand.
    fn k2() -> bool {
        BRAND_ID == "k2"
    }

    /// 0.47.0, Linux: the packages a release ships carry the brand's names.
    /// Brand k2's are exactly what K2 has always published (app-linux.yml,
    /// arch-package.yml); K5's are K5's; neither is the other's.
    #[test]
    fn linux_package_names_follow_the_brand() {
        let k2_names = ["K2_0.46.20_amd64.deb", "K2-0.46.20-1.x86_64.rpm", "K2_0.46.20_amd64.AppImage", "k2-0.46.20-x86_64.pkg.tar.zst"];
        let k5_names = ["K5_0.47.0_amd64.deb", "K5-0.47.0-1.x86_64.rpm", "K5_0.47.0_amd64.AppImage", "k5-0.47.0-x86_64.pkg.tar.zst"];
        for (i, kind) in ["deb", "rpm", "appimage", "arch"].into_iter().enumerate() {
            assert_eq!(linux_package_asset_for("k2", "K2", kind, "0.46.20").as_deref(), Some(k2_names[i]), "{kind}");
            assert_eq!(linux_package_asset_for("k5", "K5", kind, "0.47.0").as_deref(), Some(k5_names[i]), "{kind}");
            assert_eq!(
                linux_package_asset(kind, "1.2.3"),
                linux_package_asset_for(CLI_NAME, PRODUCT_NAME, kind, "1.2.3"),
                "this build's own names ({kind})"
            );
        }
        if k2() {
            assert_eq!(linux_package_asset("arch", "0.46.20").as_deref(), Some(k2_names[3]));
        }
        // A product name with a space: "." as GitHub names the upload.
        assert_eq!(linux_package_asset_for("gd", "Globex Desk", "deb", "1.0.0").as_deref(), Some("Globex.Desk_1.0.0_amd64.deb"));
        assert_eq!(linux_package_asset_for("k5", "K5", "msi", "0.47.0"), None);
    }

    /// brand/k2 maps every name to itself; any brand maps the default's
    /// names onto its own services and nothing else.
    #[test]
    fn keychain_names_are_the_brands_own() {
        for svc in ids::KEYCHAIN_SERVICES {
            let part = svc.strip_prefix(ids::PREFIX).expect("a service starts with the prefix");
            assert_eq!(keychain_service(&format!("dev.k2{part}")), *svc);
            let legacy = keychain_service(&format!("com.k2so{part}"));
            if ids::K2SO_LEGACY {
                assert_eq!(legacy, format!("com.k2so{part}"));
            } else {
                assert_eq!(legacy, *svc, "a K2SO-era name is never another brand's to read");
            }
        }
        assert_eq!(keychain_service("example.other.service"), "example.other.service");
        assert_eq!(keychain_service("dev.k2.unknown-part"), "dev.k2.unknown-part");
        if ids::PREFIX == "dev.k2" {
            assert_eq!(keychain_service("dev.k2.connect.account"), "dev.k2.connect.account");
            assert_eq!(keychain_service("dev.k2.connect.host-password"), "dev.k2.connect.host-password");
            assert_eq!(k2so_legacy_or("com.k2so.x", "dev.k2.x"), "com.k2so.x");
        }
    }

    /// A template takes any brand's names, the command's first; a text with
    /// no slot is as it was.
    #[test]
    fn a_template_takes_the_names_it_is_given() {
        let t = "run {cli} compute allow-nodes --add n1 from a terminal outside {product} ({cli} help)";
        assert_eq!(
            fill_names_with(t, "zz", "Globex Desk"),
            "run zz compute allow-nodes --add n1 from a terminal outside Globex Desk (zz help)"
        );
        assert_eq!(fill_names(t), format!("run {CLI_NAME} compute allow-nodes --add n1 from a terminal outside {PRODUCT_NAME} ({CLI_NAME} help)"));
        assert_eq!(fill_names("no names {here}"), "no names {here}");
    }

    /// The values of brand k2, spelled out: a change to one is a rename
    /// people see.
    #[test]
    fn brand_names_are_what_they_were() {
        if !k2() {
            return;
        }
        assert_eq!(PRODUCT_NAME, "K2");
        assert_eq!(COMPANY_NAME, "Alakazam Labs");
        assert_eq!(PRODUCT_LOCKUP, "K2 by Alakazam Labs");
        assert_eq!(CLI_NAME, "k2");
        assert_eq!(CLI_ALIASES, &["k2so"]);
        assert_eq!(PUBLIC_SITE, "https://k2.dev");
        assert_eq!(INFRA_ZONE, "k2.dev");
        assert_eq!(SUPPORT_EMAIL, "hello@alakazamlabs.com");
        assert_eq!(CONTACT_EMAIL, "hello@alakazamlabs.com");
        assert_eq!(REPO_URL, "https://github.com/Alakazam-211/K2");
        assert_eq!(RELEASE_REPO_NAMES, &["Alakazam-211/K2", "AlakazamLabs/K5"]);
        assert!(RELEASE_REPO_NAMES.contains(&RELEASE_REPO), "the repo releases come from is one of its names");
    }

    /// Drift: the brand file's fields that have a const here hold the same
    /// values, in any brand.
    #[test]
    fn brand_file_fields_are_these_consts() {
        assert_eq!(k2_brand::names::COMPANY, COMPANY_NAME);
        assert_eq!(k2_brand::names::LOCKUP, PRODUCT_LOCKUP);
        assert_eq!(k2_brand::links::SITE, PUBLIC_SITE);
        assert_eq!(k2_brand::links::SUPPORT_EMAIL, SUPPORT_EMAIL);
        assert_eq!(k2_brand::links::CONTACT_EMAIL, CONTACT_EMAIL);
        assert_eq!(k2_brand::feeds::DAEMON, DAEMON_FEED_URL);
        assert_eq!(k2_brand::feeds::DOWNLOADS, RELEASE_DOWNLOAD_BASE);
        assert_eq!(k2_brand::package::UPDATE_FEED, APP_FEED_URL);
        assert_eq!(k2_brand::zones::LABEL, INFRA_ZONE);
        assert_eq!(HOSTED_ZONES, &[k2_brand::zones::LABEL]);
    }

    /// Both of the repo's names count as the repo, as Cargo writes its git
    /// URL; a third name, a longer name, another owner with the same repo
    /// name, a path before or after the name, another case and another
    /// host do not.
    #[test]
    fn brand_release_repo_url_is_exactly_one_of_its_names() {
        for yes in [
            "https://github.com/Alakazam-211/K2",
            "https://github.com/AlakazamLabs/K5",
            "https://github.com/Alakazam-211/K2.git",
            "git+https://github.com/Alakazam-211/K2?rev=abc#abc",
            "git+https://github.com/AlakazamLabs/K5.git?rev=abc#abc",
            "git+https://github.com/AlakazamLabs/K5#abc",
        ] {
            assert!(is_release_repo_url(yes), "{yes}");
        }
        for no in [
            // A path before or after the name.
            "https://github.com/evil/AlakazamLabs/K5",
            "git+https://github.com/evil/Alakazam-211/K2?rev=abc#abc",
            "https://github.com/AlakazamLabs/K5/tree/main",
            "https://github.com/AlakazamLabs/K5/",
            "https://github.com/AlakazamLabs/K5.git/x",
            // Another name, or a longer one.
            "https://github.com/Alakazam-211/K2SO",
            "https://github.com/AlakazamLabs/K2",
            "https://github.com/Alakazam-211/K5",
            "https://github.com/AlakazamLabs/K5-fork",
            "https://github.com/AlakazamLabs/K5.git.git",
            // Another owner with the same repo name, or a name inside a word.
            "https://github.com/someone/K2",
            "https://github.com/xAlakazam-211/K2",
            // Case is compared exactly.
            "https://github.com/alakazamlabs/k5",
            "https://github.com/ALAKAZAM-211/K2",
            "https://GitHub.com/AlakazamLabs/K5",
            // Another host or scheme, or no URL.
            "https://evil.example/AlakazamLabs/K5",
            "https://github.com.evil.example/AlakazamLabs/K5",
            "https://github.com@evil.example/AlakazamLabs/K5",
            "https://evil.example/https://github.com/AlakazamLabs/K5",
            "http://github.com/AlakazamLabs/K5",
            "ssh://git@github.com/AlakazamLabs/K5",
            "git+git+https://github.com/AlakazamLabs/K5",
            "AlakazamLabs/K5",
            "",
        ] {
            assert!(!is_release_repo_url(no), "{no}");
        }
    }

    /// The repo's URL lives in one place for text, brand/k2's `links.repo`;
    /// the release URLs' `release_repo!()` is its `owner/name`, so a move
    /// (Alakazam-211/K2 to AlakazamLabs/K5) changes both or this fails.
    /// The bash, release and signer copies are held to `release_repo!()`
    /// by src/renderer/lib/brand.test.ts. Ours only: a brand that isn't
    /// ours names its own repo page.
    #[test]
    fn brand_repo_link_is_the_release_repo() {
        if !IS_OURS {
            assert!(!is_release_repo_url(REPO_URL), "{REPO_URL}");
            return;
        }
        assert_eq!(k2_brand::links::REPO, RELEASE_REPO_URL);
        assert_eq!(REPO_URL, format!("https://github.com/{}", release_repo!()));
    }

    /// `key = "value"` under `[section]` in a brand file of the tree (a
    /// plain reader: these fields are one-line strings). Panics when the
    /// file or the field is missing.
    fn tree_brand_field(brand: &str, section: &str, key: &str) -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../brand").join(brand).join("brand.toml");
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let mut here = false;
        for line in text.lines().map(str::trim) {
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                here = name == section;
            } else if here {
                if let Some((k, v)) = line.split_once('=') {
                    if k.trim() == key {
                        let v = v.trim();
                        return v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or_else(|| panic!("{brand} {section}.{key}: {v}")).to_string();
                    }
                }
            }
        }
        panic!("brand/{brand}/brand.toml has no {section}.{key}")
    }

    /// The repo move's trap: `release_repo!()` and the brand files' GitHub
    /// URLs flip together. If brand/k2's `feeds.downloads` still named the
    /// old repo when `release_repo!()` names the new one,
    /// [`RELEASES_ON_GITHUB`] would turn false in brand k2 and its update
    /// commands would stop asking GitHub, with no error. Read from the tree's
    /// files, so it fails in every brand's test run, not only brand k2's.
    #[test]
    fn the_brand_files_name_the_release_repo() {
        let repo = format!("https://github.com/{}", release_repo!());
        let downloads = format!("{repo}/releases/download");
        for brand in ["k2", "k5-preview"] {
            assert_eq!(
                tree_brand_field(brand, "feeds", "downloads"),
                downloads,
                "brand/{brand}/brand.toml feeds.downloads must be release_repo!()'s download base, or RELEASES_ON_GITHUB is false in brand {brand}: flip them together"
            );
            let daemon = tree_brand_field(brand, "feeds", "daemon");
            assert!(daemon.starts_with(&format!("{repo}/releases/")), "brand/{brand}/brand.toml feeds.daemon {daemon} is not under {repo}");
        }
        let app = tree_brand_field("k2", "package", "update_feed");
        assert!(app.starts_with(&format!("{repo}/releases/")), "brand/k2/brand.toml package.update_feed {app} is not under {repo}");
        for brand in ["k2", "k5"] {
            assert_eq!(tree_brand_field(brand, "links", "repo"), repo, "brand/{brand}/brand.toml links.repo");
        }
    }

    #[test]
    fn brand_macros_and_consts_agree() {
        assert_eq!(product_name!(), PRODUCT_NAME);
        assert_eq!(cli_name!(), CLI_NAME);
        assert_eq!(release_repo!(), RELEASE_REPO);
    }

    /// The lockup is the brand file's own when it gives one, and the
    /// default form, "<product> by <company>", only when it leaves it out.
    /// Brand-free: it reads the brand file this build was made from
    /// (K2_BRAND_DIR, else brand/k2), so it holds under any brand.
    #[test]
    fn brand_lockup_is_the_brand_files() {
        let dir = option_env!("K2_BRAND_DIR").unwrap_or("brand/k2");
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let path = if std::path::Path::new(dir).is_absolute() { std::path::PathBuf::from(dir) } else { root.join(dir) };
        let text = std::fs::read_to_string(path.join("brand.toml")).expect("the brand file this build was made from");
        let mut in_names = false;
        let mut given = None;
        for line in text.lines() {
            let t = line.trim();
            if t.starts_with('[') {
                in_names = t == "[names]";
            } else if in_names {
                if let Some(v) = t.strip_prefix("lockup").map(str::trim_start).and_then(|r| r.strip_prefix('=')) {
                    let v = v.trim();
                    assert!(v.len() >= 2 && v.starts_with('"') && v.ends_with('"'), "names.lockup is one quoted string: {line}");
                    given = Some(v[1..v.len() - 1].to_string());
                }
            }
        }
        match given {
            Some(lockup) => assert_eq!(PRODUCT_LOCKUP, lockup, "the brand file's names.lockup"),
            None => assert_eq!(PRODUCT_LOCKUP, format!("{PRODUCT_NAME} by {}", k2_brand::names::COMPANY), "no names.lockup: the default form"),
        }
        assert_eq!(PRODUCT_LOCKUP, k2_brand::names::LOCKUP);
    }

    /// Boxes are served under the brand's box zone alone: k2.dev in brand
    /// k2, k5.dev in brand k5 (our second zone). Every other brand keeps
    /// k5.dev a zone of ours for refusals only, never hosted; and in every
    /// brand k5.dev stays refused as a custom domain (`hosts::in_zone`,
    /// what the custom-domain checks ask).
    #[test]
    fn brand_hosted_zones_are_the_primary_zone_alone() {
        assert_eq!(HOSTED_ZONES, &[crate::hosts::PRIMARY_ZONE]);
        if k2() {
            assert_eq!(HOSTED_ZONES, &["k2.dev"]);
        }
        assert!(HOSTED_ZONES.iter().all(|z| crate::hosts::ZONES.contains(z)), "every hosted zone is a zone of ours");
        if BRAND_ID == "k5" {
            assert_eq!(HOSTED_ZONES, &["k5.dev"]);
        } else {
            assert!(!HOSTED_ZONES.contains(&"k5.dev"), "only brand k5 hosts k5.dev");
        }
        for name in ["k5.dev", "shop.k5.dev", "k2.dev", "shop.k2.dev"] {
            assert!(crate::hosts::in_zone(name), "{name} is ours, refused as a custom domain");
        }
    }

    /// Whether the releases are on GitHub is exactly brand k2's case (and
    /// k5-preview's, which builds from K2's releases): brand k5 asks its
    /// own feed on dl.k5.dev, a brand that isn't ours its own.
    #[test]
    fn releases_are_on_github_only_where_the_downloads_are() {
        assert_eq!(
            RELEASES_ON_GITHUB,
            IS_OURS && RELEASE_DOWNLOAD_BASE == format!("https://github.com/{}/releases/download", release_repo!())
        );
        assert_eq!(RELEASES_LATEST_API.is_some(), RELEASES_ON_GITHUB);
        assert_eq!(RELEASES_LIST_API.is_some(), RELEASES_ON_GITHUB);
        assert!(same_text("a", "a") && !same_text("a", "ab") && !same_text("ab", "ac") && same_text("", ""));
        if k2() || BRAND_ID == "k5-preview" {
            assert!(RELEASES_ON_GITHUB);
        }
        if BRAND_ID == "k5" || !IS_OURS {
            assert!(!RELEASES_ON_GITHUB, "{BRAND_ID} asks its own feed");
        }
        if BRAND_ID == "k5" {
            assert_eq!(APP_FEED_URL, Some("https://dl.k5.dev/k5/releases/latest/download/latest.json"));
            assert_eq!(DAEMON_FEED_URL, "https://dl.k5.dev/k5/releases/latest/download/daemon-latest.json");
            assert_eq!(app_update_hosts(), &["dl.k5.dev"]);
            assert!(!app_update_url_allowed("https://github.com/Alakazam-211/K2/releases/download/v1/x"));
        }
    }

    /// Every release URL's shape in brand k2, spelled out around the
    /// repo's name: installed copies fetch these.
    #[test]
    fn brand_release_urls_are_what_they_were() {
        let r = RELEASE_REPO;
        assert_eq!(RELEASE_REPO_URL, format!("https://github.com/{r}"));
        assert_eq!(RELEASES_URL_PREFIX, format!("https://github.com/{r}/releases/"));
        assert_eq!(release_tag_url("0.46.14"), format!("https://github.com/{r}/releases/tag/v0.46.14"));
        assert_eq!(release_tag_url("v0.46.14"), format!("https://github.com/{r}/releases/tag/v0.46.14"));
        if RELEASES_ON_GITHUB {
            assert_eq!(RELEASES_LATEST_API, Some(format!("https://api.github.com/repos/{r}/releases/latest").as_str()));
            assert_eq!(RELEASES_LIST_API, Some(format!("https://api.github.com/repos/{r}/releases?per_page=10").as_str()));
        }
        if !k2() {
            return;
        }
        assert_eq!(RELEASE_DOWNLOAD_BASE, format!("https://github.com/{r}/releases/download"));
        assert_eq!(APP_FEED_URL, Some(format!("https://github.com/{r}/releases/download/k2-feed/latest.json").as_str()));
        assert_eq!(DAEMON_FEED_URL, format!("https://github.com/{r}/releases/download/k2-feed/daemon-latest.json"));
        assert_eq!(release_file_url("0.46.14", "x.sh"), format!("https://github.com/{r}/releases/download/v0.46.14/x.sh"));
        assert_eq!(app_update_hosts(), &["github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"]);
    }

    /// The desktop app's feed in brand k2 is the URL its Tauri config
    /// names (another brand's comes from scripts/brand-values.mjs).
    #[test]
    fn brand_app_feed_matches_the_tauri_config() {
        if !k2() {
            return;
        }
        let feed = APP_FEED_URL.expect("brand k2 has an app feed");
        let conf = include_str!("../../../src-tauri/tauri.conf.json");
        assert!(conf.contains(&format!("\"{feed}\"")), "tauri.conf.json names another feed");
    }

    /// The file names the release downloads ask for: the App engine, the
    /// root helper's installer and a compute node (the daemon builds these
    /// URLs with [`release_file_url`]).
    const RELEASE_FILES: [&str; 3] = ["k2-app-engine-linux-x86_64", "install-root-helper.sh", "k2-node-linux-x86_64"];

    /// Whether `url` names GitHub, the release repo or k2.dev.
    fn names_ours(url: &str) -> bool {
        let lower = url.to_ascii_lowercase();
        lower.contains("github")
            || RELEASE_REPO_NAMES.iter().any(|n| lower.contains(&n.to_ascii_lowercase()))
            || lower.contains("k2.dev")
    }

    /// Partner test: the App engine URL, the root helper's install URL and
    /// a compute node's release file are each exactly
    /// `<feeds.downloads>/v<version>/<file>`, in any brand; for a brand
    /// that isn't ours none names github.com, the release repo or k2.dev.
    #[test]
    fn partner_release_downloads_are_the_brand_s_own() {
        let v = "0.46.20";
        for file in RELEASE_FILES {
            let url = release_file_url(v, file);
            assert_eq!(url, format!("{}/v{v}/{file}", k2_brand::feeds::DOWNLOADS));
            if !IS_OURS {
                assert!(!names_ours(&url), "{url} names GitHub, the release repo or k2.dev");
            }
            if BRAND_ID == "xy" {
                assert_eq!(url, format!("https://updates.example.invalid/download/v{v}/{file}"));
            }
        }
        assert_eq!(release_file_url_at("https://dl.example/r/", v, "f"), "https://dl.example/r/v0.46.20/f");
        assert_eq!(release_file_url_at("https://dl.example/r", v, "f"), "https://dl.example/r/v0.46.20/f");
    }

    /// The printed root-helper install line's fetch, exactly, per brand:
    /// ours keeps -L and holds the first request and every redirect to
    /// https; a brand that isn't ours follows no redirect and asks https.
    #[test]
    fn the_root_helper_install_fetch_is_each_brand_s_exact_form() {
        let v = "0.46.20";
        let url = release_file_url(v, "install-root-helper.sh");
        if IS_OURS {
            assert_eq!(root_helper_install_fetch(v), format!("curl -fsSL --proto '=https' --proto-redir '=https' {url}"));
        } else {
            assert_eq!(root_helper_install_fetch(v), format!("curl -fsS --proto '=https' {url}"));
            assert!(!INSTALL_CURL.contains('L'), "a partner's fetch follows no redirect: {INSTALL_CURL}");
        }
        if k2() {
            assert_eq!(
                root_helper_install_fetch(v),
                format!(
                    "curl -fsSL --proto '=https' --proto-redir '=https' https://github.com/{RELEASE_REPO}/releases/download/v{v}/install-root-helper.sh"
                )
            );
        }
        if BRAND_ID == "xy" {
            assert_eq!(
                root_helper_install_fetch(v),
                "curl -fsS --proto '=https' https://updates.example.invalid/download/v0.46.20/install-root-helper.sh"
            );
        }
        assert_eq!(root_helper_install_fetch_at("https://dl.example/r/", v), format!("{INSTALL_CURL} https://dl.example/r/v{v}/install-root-helper.sh"));
    }

    /// Partner test: the update feeds are the brand file's, and a brand
    /// that isn't ours asks its own feed for the newest release, never
    /// GitHub's API for the release repo.
    #[test]
    fn partner_update_feeds_never_name_the_release_repo() {
        assert_eq!(APP_FEED_URL, k2_brand::package::UPDATE_FEED);
        assert_eq!(DAEMON_FEED_URL, k2_brand::feeds::DAEMON);
        if RELEASES_ON_GITHUB {
            assert!(RELEASES_LATEST_API.is_some() && RELEASES_LIST_API.is_some());
            return;
        }
        assert_eq!(RELEASES_LATEST_API, None);
        assert_eq!(RELEASES_LIST_API, None);
        if IS_OURS {
            // Brand k5: its own feeds, on dl.k5.dev, never GitHub.
            for url in APP_FEED_URL.into_iter().chain([DAEMON_FEED_URL, RELEASE_DOWNLOAD_BASE]) {
                assert!(!url.to_ascii_lowercase().contains("github"), "{url}");
            }
            return;
        }
        for url in APP_FEED_URL.into_iter().chain([DAEMON_FEED_URL, RELEASE_DOWNLOAD_BASE]) {
            assert!(!names_ours(url), "{url} names GitHub, the release repo or k2.dev");
        }
        if BRAND_ID == "xy" {
            assert_eq!(APP_FEED_URL, Some("https://updates.example.invalid/latest.json"));
            assert_eq!(DAEMON_FEED_URL, "https://updates.example.invalid/daemon-latest.json");
        }
    }

    /// Partner test: the hosts an app update may come from are exactly
    /// those of the brand's update feed and downloads (GitHub's asset hosts
    /// only beside github.com); a download from the feed's host is allowed
    /// and one from github.com is refused when the brand isn't ours.
    #[test]
    fn partner_app_update_hosts_are_the_brand_s_feed_hosts() {
        let mut want: Vec<String> = Vec::new();
        for url in APP_FEED_URL.into_iter().chain([RELEASE_DOWNLOAD_BASE]) {
            let h = url::Url::parse(url).expect("an https URL").host_str().expect("a host").to_string();
            if !want.contains(&h) {
                want.push(h);
            }
        }
        if want.iter().any(|h| h == "github.com") {
            want.extend(GITHUB_ASSET_HOSTS.map(str::to_string));
        }
        assert_eq!(app_update_hosts(), want.iter().map(String::as_str).collect::<Vec<_>>().as_slice());
        for h in app_update_hosts() {
            assert!(app_update_url_allowed(&format!("https://{h}/v1/file")), "{h}");
            assert!(!app_update_url_allowed(&format!("http://{h}/v1/file")), "{h}: http");
            assert!(!app_update_url_allowed(&format!("https://{h}:8443/v1/file")), "{h}: a port");
            assert!(!app_update_url_allowed(&format!("https://{h}.evil.example/v1/file")), "{h}: a longer host");
        }
        assert!(!app_update_url_allowed("https://evil.example/x"));
        assert!(!app_update_url_allowed("not a url"));
        if !IS_OURS {
            for h in app_update_hosts() {
                assert!(!names_ours(h), "{h} is GitHub or k2.dev");
            }
            assert!(!app_update_url_allowed("https://github.com/x"), "github.com is refused");
            assert!(!app_update_url_allowed("https://release-assets.githubusercontent.com/x"));
        }
        if BRAND_ID == "xy" {
            assert_eq!(app_update_hosts(), &["updates.example.invalid"]);
            assert!(app_update_url_allowed("https://updates.example.invalid/download/v1/Globex.app.tar.gz"));
        }
    }
}
