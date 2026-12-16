---
title: How updates work
tags: [updates]
---

# How updates work

## The app

- The desktop app updates itself. It checks every 3 hours, unless Check for updates automatically is off on that computer, and when asked: its menu, Check for Updates…, or Settings → General, Check for updates. Then Install and restart.
- Each update is checked before it installs. On Linux (deb, rpm, Arch) the app asks for the computer's password to install it.
- `{{cli}} update --app` only checks: it prints this CLI's version and the newest release. It installs nothing.
- Moving from {{moved_from}}: a {{moved_from}} app on 0.46.21 or later shows "{{product}} is ready" in its top bar, and a Download {{product}} row in Settings → General, once {{moved_from}}'s update feed offers {{product}}. The person confirms with Touch ID, their password or Windows Hello.
- An older {{moved_from}} updates first (Settings → General, Check for updates), then offers {{product}}.

## A server

- A server never installs an update by itself. Its Owner or an Admin updates it from the desktop app, signed in to it: Settings → General with that server active, Check for updates, then Update server, then Install & restart. Or Settings → Connected Servers, the server's menu, Check for updates.
- An update made that way is checked first, and if the new version doesn't start, the server goes back to the old one.
- A Member can't update a server: they ask its Owner or an Admin.
- A server installed with apt, dnf or pacman updates from there.
- A Linux server no desktop app can reach: `{{cli}} daemon install` on it. It keeps no copy of the old daemon; the study page says how to run it and what to do if the restart fails.
- A headless Linux server running {{moved_from}} moves to {{product}} with its own steps: `{{cli}} study server-move`.

## Downloading by hand

- Only when the app can't update itself: it's too old, broken, or a Linux install it can't update. Then the last lines of `{{cli}} update --app` say where to download it.
- Test releases (like 1.2.3-rc.2) never reach the normal update feed. To get them, turn on Settings → General → Advanced → {{beta}} ({{product}} 0.47.5 or later): each test release then comes by itself, then the finished release. It's off by default (on in a test release), and only an Owner or an Admin can change it.
- Turning {{beta}} off keeps the version you have until the next release.
- A computer without {{beta}} (older than 0.47.5, or {{product}} not installed yet) gets a test release only by hand, from {{test_releases}}.

See also: [[Getting help]], [[Backups]].

Commands: `{{cli}} study updates`, `{{cli}} update --app`.
