# Security policy

How agents share a K5 (formerly K2) server, and what is and isn't separated: see [How agents share a K2 server](README.md#how-agents-share-a-k2-server).

## Reporting a vulnerability

Please report security problems **privately**. Do not open a public issue, pull request or discussion.

- **How:** GitHub private vulnerability reporting: the **Security** tab of this repository → **Report a vulnerability**.

Include what's affected (the K5 app, the K5 daemon, the `k5` CLI, or a crate such as `vp8-decoder`, with its version), what you found, and how to reproduce it if you can. A minimal reproduction is the most useful thing you can send.

## What happens next

1. We acknowledge your report within **3 business days**.
2. The K5 team confirms the problem and works on a fix. We keep you informed, and may ask you questions.
3. The fix is prepared **privately, under embargo**. No public branch, tag, pull request or release carries an unpublished fix.
4. We agree a disclosure date with you. Our default is **90 days** from your report, or sooner once the fix is ready. Nothing is disclosed before a fix is ready, unless the problem is already being exploited in public.
5. On that date the fixed release and its advisory publish **together**: a GitHub Security Advisory and, for a published crate, a [RustSec](https://rustsec.org) advisory. The fixed version is never published ahead of its advisory. Affected crate versions are yanked when that is safe for users.
6. We credit you in the advisory, unless you would rather stay anonymous.

## For users of the crates in this repository

- Pin exact versions and commit your `Cargo.lock`, so a release reaches you only when you choose to take it.
- Formats, protocols and documented error codes are API under semver: a breaking change to any of them is a major version.
- Watch [RustSec](https://rustsec.org) or this repository's security advisories for announcements.

## Supported versions

| What | Supported |
|---|---|
| The K5 app, daemon and CLI | the latest release |
| Crates before 1.0 | the latest published minor version |
| Anything older | no |

## Release attestations

GitHub build-provenance attestations are bound to the repository that produced the release: verify post-move releases (after `v0.47.5`) against `AlakazamLabs/K5`, and pre-move releases (`v0.47.5` and earlier) against `Alakazam-211/K2` (see [Release verification](README.md#release-verification)).
