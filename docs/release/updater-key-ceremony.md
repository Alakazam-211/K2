# Update-key ceremony (U1 → U2, with an offline backup U3)

Names here are placeholders; use your own box and release nodes.

Runbook for the planned rotation of K2's update-signing key
(prd-security-sweep-0464-v1, SS4/SS5, option C "dual-sign bridge").
Rosson runs it **once**, on **mac-b**, in a **GUI terminal** (iTerm or
Terminal, not SSH). With the signing user it is four short sittings (about
80 minutes in all, below), and it must be done before
0.46.6 can be released: `release.sh` refuses to start while the new key is
missing.

> **Rosson chose the signing user (2026-10-28):** each signing Mac's primary
> key (U2 on mac-b, U2b on mac-a) is born inside that Mac's `_k2sign` macOS
> user and never sits in `~/.k2-updater` or the keychain.
> Follow **"The signing user"** right below. The keychain steps further down
> (sections 1–2, "the stopgap") stay only as the rollback path
> (`K2_SIGNER=keychain`) until two releases have signed green through
> `_k2sign`.

## The signing user (prd-signing-user-v1; the default backend)

**What it is.** On each Mac that releases, a hidden macOS role user `_k2sign`
(own group, UID/GID 400–499, shell `/usr/bin/false`, no password, home
`/var/k2sign` 0700) holds that Mac's update keys and their passwords. Rosson's
user can run exactly one thing as it, with no password:

    sudo -n -u _k2sign /usr/local/libexec/k2sign/k2sign <verb>

File bytes go in on stdin and the signature comes out on stdout. The signer
runs only root-owned tools by absolute path (a pinned minisign 0.12, a pinned
gh 2.83.1, `/usr/bin/openssl`, the Command Line Tools python3; never
`/opt/homebrew`, and never Xcode.app's python, because `/Applications` is
admin-writable). It signs only inside a **session** Rosson opened with
**one approval** at `release.sh` Step 1.55 (after the pre-flight gates,
before any build), bound to the
version, the base commit and the asset list, for 12 hours, and only files
that pass its own checks (below). Every signature is in
`/var/k2sign/audit/<version>/signatures.tsv` (`~/k2-release-audit` gets a
marked copy).

**Rehearsals check each file, unsigned (`k2sign check`, 0.47.1).** A dry
release signs nothing, so `release.sh --dry-run` hands each file the real run
would update-sign to `k2sign check <slot> <asset> <version> <approved
asset>...` (bytes on stdin; the list is what Step 1.55 would ask you to
approve). It runs the per-file checks `sign` runs before signing, under a
stand-in session made of that list, and stops there: no key is read, no
session is needed or counted, nothing is registered, and its one audit line
goes to `/var/k2sign/audit/rehearsal/`. A refusal fails the rehearsal with
the signer's reason. The Linux files are not checked this way (their
evidence exists only once the release does; `compute-rehearse` covers the
compute builds), nor is the Windows setup while Authenticode is on.

**Two signing Macs, one key each (Rosson 2026-10-28).** Releases can run on
mac-b or on mac-a (the M5). Each Mac makes its **own** primary key inside its
own `_k2sign`; no key is ever copied between them:

| Key | Mac | Made by | Trusted by 0.46.6+ |
|---|---|---|---|
| **U2** | mac-b | `k2sign-admin generate-u2` on mac-b (sitting 2) | yes (primary) |
| **U2b** | mac-a | `k2sign-admin generate-u2` on mac-a (sitting 2 with `--key U2b`) | yes (primary) |
| **U3** | none: the password manager | the ceremony, once, during mac-b's sitting 2 | yes (backup) |
| **U1** | both Macs (imported into each `_k2sign`) | the old key, retired | installs older than 0.46.6 only (the bridge) |

- Installs trust **any** of U2, U2b and U3 (`UPDATER_KEYS`: two primaries,
  then the backup). A release is signed with the key of the Mac it runs on:
  `sign-updater.sh` asks that Mac's signer which primary it holds
  (`k2sign keys`) and checks it is one of the source tree's primaries;
  `latest.json` files the signature under that key's id.
- A lost or stolen Mac is revoked by dropping **its** key alone from
  `UPDATER_KEYS` in the next release (installs that update past it stop
  trusting it); the other Mac keeps releasing. U3 is the backup if both are
  lost.
- Releasing from mac-a is Rosson's choice when he uses it. A release build is
  heavy on the M5 (cargo, notarization, the DMG): pause the other builders
  first. mac-a also needs what any release Mac needs: the Developer ID
  identity in its login keychain, the notarization key, a GUI iTerm.
- Each Mac's signer state is its own: a version approved on one Mac is not
  approved on the other.

**Approving: Touch ID or the Mac login password (Rosson 2026-10-28).** The
approver key is a Secure Enclave key whose access control is
`[.privateKeyUsage, .biometryAny, .or, .devicePasscode]`: the system sheet on
that Mac's screen asks for a fingerprint, or "Use Password…" takes the login
password. A fresh sheet every time (nothing is cached or pre-evaluated). The
sheet appears on that Mac's screen even when the app was started over SSH
(that is how `release.sh` works from SSH): the boundary is the person
answering the sheet, never how the app was launched. With nobody at the
screen nothing is approved; the sheet closes itself after `--timeout`
(`sitting.sh reenrol` proof 3 shows this hands-off). Adding or removing a fingerprint no longer
kills the key (`.biometryAny`). What the password adds, written down: anyone
who has the login password and the screen (in person, or Screen Sharing /
RemotePC) can approve. The login password is also the admin password, which
already opens the break-glass `k2sign-admin approve`, so it gives no new
power; keep remote-GUI tools off on both Macs (cleanup items 8–9).

**Sittings** (all in `scripts/k2sign/sitting.sh`). Each prints its exact
commands and changes nothing until you add `--run`; then it stops before
every step (Enter runs it, `s` skips a step already done on an earlier try).
Sittings 1–3 and `reenrol` take `--key U2` (on mac-b) or `--key U2b` (on
mac-a), refuse to run on the other Mac, and take `--commit <sha>`, the
commit K2 names.

**Before the first sitting on a Mac**
- The release checkout on that Mac is on the commit K2 names:
  `cd ~/DevProjects/Alakazam\ Labs/K2 && git fetch origin && git checkout --detach <sha>`.
  (Back to main afterwards: `git checkout main`.)
- At least 60 GiB free; the Command Line Tools installed (`xcode-select --install`).
- `bash scripts/k2sign/sitting.sh check --key U2` (or `U2b`) says `ready.`

| Sitting | Where | When | Time | You type | You approve |
|---|---|---|---|---|---|
| `check` | each Mac | any time | 1 min | nothing | nothing |
| `0` (S0 spike) | mac-b (mac-a optional) | first; wait for K2's go | ~10 min | one `ssh` line from another Mac | Touch ID ×4 |
| `1 --key U2` / `--key U2b` | that Mac | after K2's go on sitting 0 | ~25 min | Mac admin password ×2–3, that Mac's new GitHub token; send K2 the hashes | ×1 (enrol) |
| `reenrol` | mac-b only | mac-b's sitting 1 ran before the password change (87b27c2dc) | ~10 min | admin password ×1, the login password once (proof 2), one `ssh` line | Touch ID ×1–2 |
| `2 --key U2` (agents stopped) | mac-b | after its hashes match | ~30 min | admin password ×1–2, U3's new password ×2, `saved`, U1's password ×1; send K2 `~/k2-update-pubkeys-U2.txt` | nothing |
| `2 --key U2b` (agents may keep running) | mac-a | after its hashes match | ~15 min | admin password ×1–2, U1's password ×1; send K2 `~/k2-update-pubkeys-U2b.txt` | nothing |
| `3 --key U2` / `--key U2b` | each Mac | after K2 lands the public keys | ~15 min | admin password ×1; send K2 the hashes again | ×1 |

U1's password must be in your password manager before sitting 2 (today it
is the value on the `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` line in the K2
checkout's `.env`: open the file in an editor, don't `cat` it). After pasting
any password or a token, copy other text so it isn't left on the clipboard.
**Agents in the room (Rosson 2026-12-09: "there will always be agents doing
work on my device").** Sitting 2 `--key U2b` on mac-a does **not** stop agents.
U2b is made by `sudo k2sign-admin generate-u2`, as root, under `env -i`
(`scripts/k2sign/k2sign-admin`): its password is random (`secrets.token_hex`),
goes to `minisign -G` on stdin, the key is written in root's own 0700 scratch
folder and moved into `/var/k2sign/keys` (0700, `_k2sign`), and only the
public line is printed (`admin_generate_u2` in `scripts/k2sign/k2sign.py`).
Nothing secret passes through Rosson's files, environment, argv or terminal,
so the sitting only lists the agents it sees, as information, and
`--allow-agent` is not needed. What he still types there, each only at a
hidden prompt in an iTerm window with Secure Keyboard Entry on: his Mac admin
password (sudo) and U1's password (`k2sign-admin import u1`; U1's key file
and password already sit in his user's space today, `~/.tauri` and `.env`,
and the import plus the cleanup take them out of it).
Sitting 2 `--key U2` (mac-b, done once in 2026-10) still stops agents: U3 is
made by minisign in his `$TMPDIR` and its password typed in his terminal.
**One allowed agent (Rosson's request, 2026-10-28; `--key U2` only now).** K2's
coordinator session drives the terminal, so sitting 2 there can run with
`--allow-agent <pid>`: that one claude process of Rosson's (and what it
started) keeps running; every other agent must still be stopped, checked at
the start and again right before each password step, and the sitting says at
the start and in its summary that one agent was allowed. This trades some
isolation for convenience, at his request: the allowed agent runs as his user
and can read what he can (the screen, his files, `$TMPDIR`). Passwords go only
into hidden prompts in an iTerm window (Secure Keyboard Entry on), never a K2
tab or the compose bar; U2b's own password is random inside `_k2sign` and
never typed; no U3 is made on mac-a. Check first with
`bash scripts/k2sign/sitting.sh agents --allow-agent <pid>`.
Sitting 2 (both Macs) first rebuilds K2 Release Approve from its commit and
checks it lists `timeout` (`--capabilities`); sitting 3 checks again, and
`release.sh` Step 1.55 refuses an app without it. Rebuilding keeps the
approver key (it lives in `~/.k2-release-approve`, not in the app).

**Order against landing.** The lane stays held until the public keys exist,
because it changes what installs trust and `release.sh` refuses to start
without them. **Plan (Rosson 2026-10-28): 0.46.6 ships U2 + U3 only;** mac-a's
sitting 2 (U2b) happens after 0.46.6, and U2b joins the key list in a later
release (`pubkeys <U2> <U2b> <U3>`). That release must be made on mac-b
(installs trust only U2/U3 until then), and mac-a should not release until
the fleet has taken it: an install that hasn't would refuse a release signed
with U2b alone. Until then mac-a's signer has no key and refuses to sign.
(Doing both Macs' sitting 2 before the landing would have needed one rollout;
the steps below show that order.)
1. From the **lane's commit** (K2 pushes it as a branch and names the commit):
   mac-b `0`, `1 --key U2` (done 2026-10-28 at 87b27c2dc), `reenrol --key U2`,
   `2 --key U2`; mac-a `1 --key U2b`, `2 --key U2b`. The two Macs' sittings
   can interleave; sitting 2 `--key U2` needs agents stopped on that Mac only
   (`--key U2b` lets them run).
2. K2 runs `bash scripts/updater-key-ceremony.sh pubkeys <U2> <U2b> <U3>`
   (the backup last) on the lane, runs the gates, and lands lane + pubkeys
   **together** on main.
3. Sitting `3` on each Mac from that main commit: re-pin, preflight, the
   S2-6 proof, the real-app proof.
4. Release from either Mac: one approval at Step 1.55. The signer then
   checks every file itself before signing it (slice S3): Linux daemons
   against GitHub (the tag, base + bump only, base on main, the build
   attestation from daemon-binaries.yml at the tag, the bytes);
   K2.app.tar.gz (Developer ID team 36B8R93HXV, stapled and notarized, the
   version, the signed daemon helper and k2-ptyd); the macOS daemon (arm64,
   one build marker for the version, the embedded k2-ptyd signed by the
   team); the Windows setup only when the approval named it (an NSIS installer, whose stub is a 32-bit PE even for x64;
   no independent evidence).

If mac-a's sitting 2 slips past the landing, U2b needs a second pubkeys
commit and only releases after the one that ships it can be signed on mac-a.

**Runbook, after sitting 2 on mac-a (the M5):** run
`bash scripts/updater-key-ceremony.sh pubkeys <U2> <U2b> <U3>` (check first
with `--dry-run`; it writes lib.rs, cli/k2 and its part, install-daemon.sh,
tauri.conf.json and the three brand.toml files), commit, then cut the next
release (0.47.4) **from mac-b**. mac-a releases only from the
release after that: `sign-updater.sh` refuses while the previous published
tag's UPDATER_KEYS lack this Mac's key ("installs on <prev> don't trust
<key> yet"; override `K2_UPDATER_ALLOW_UNTRUSTED_PRIMARY=1`, never for a
real release). The K2 successor note (`k2-successor.sh`, and release.sh
with `K2_SUCCESSOR_JSON`) is signed on mac-b forever: K2 0.46.20 trusts only
U2 and U3.

**Re-enrolling the approver** (e.g. after this change, or a new Mac login
password policy): `bash scripts/k2sign/sitting.sh reenrol --key U2 --commit <sha> --run`
rebuilds K2 Release Approve, runs `--enrol --replace` (the old key files are
renamed `*.old-<time>`), installs the new public key with
`sudo /usr/local/libexec/k2sign/k2sign-admin set-approver ~/.k2-release-approve/approver.pem`,
then proves Touch ID, the password, and (hands off) that an SSH-started request with nobody answering the sheet makes no approval.

**Approving on the phone (prd-signed-approvals-v1 S1).** The policy lines
`require = biometric device` and `require_attest = production` ask for
Face ID or Touch ID on the phone, from an App Store or TestFlight build
whose keys App Attest vouched for. At the build Mac:
`sudo /usr/local/libexec/k2sign/k2sign-admin enrol-challenge` prints a
challenge for the phone's enrol screen; the phone returns an enrolment file
(App Attest over the challenge and its two keys); then
`sudo /usr/local/libexec/k2sign/k2sign-admin add-approver rosson-iphone --attest /abs/path/enrolment.json --person <K2 login> --words "<six words from the phone>"`
checks it once (Apple's leaf lasts three days; the result is stored) and
pins `rosson-iphone-bio` (biometric, device) and `rosson-iphone-passcode`
(credential, device) with the environment (`--person` is the K2 login the
approval card goes to). From then on Step
1.55 asks the phone (`k2 approve request … --wait`, a K2 approval card) and
the Mac's K2 Release Approve key (`mac-legacy`, credential host) no longer
opens sessions; `remove-approver` puts it back. `list-approvers` shows every
key with its key id and words. A policy that takes both (e.g.
`require = credential host`) asks the phone and the Mac at once, and the
first answer the signer accepts wins. The session's `by` names the key
(`rosson-iphone-bio:biometric:device`, `mac-legacy:credential:host`). The
wire format and the plain `openssl` check: `docs/signed-approvals.md`.

**Rollback.**
- Soft: root sets `approval = off` in `/usr/local/etc/k2sign/policy` and
  runs `sudo /usr/local/libexec/k2sign/k2sign-admin repin`: no approval
  session; every other check still runs. Re-running `install.sh` restores
  the reviewed policy.
- Break-glass approval when Rosson can't reach the Mac's screen:
  `sudo /usr/local/libexec/k2sign/k2sign-admin approve <version> <base> <asset>…`
  (admin password; logged `APPROVED-BY-ADMIN`).
- A run that stopped before building or signing anything, then a fix
  commit (0.46.11): no sudo. The re-run wants another base commit (or
  asset list), and when `k2sign status` says the version is `unused`
  (nothing signed under it: audit log, asset registry and session count;
  no compute evidence), Step 1.55 asks for a **replacement**: one Touch ID
  or password approval like any other, the sheet saying "RE-approve K2
  <v> for new code <base7> (the earlier approval for <oldbase7> was never
  used)". The signer checks again at approve time, keeps the old session
  as `sessions/<version>.json.replaced-<UTC time>-<nonce8>`, carries
  `prev_last_version` over, leaves `state/last_version`, and logs
  `SESSION-REPLACED` with both bases. With no session file but
  `last_version` already this version and nothing signed (a session moved
  aside by hand), the same replacement works. Anything signed: refused, as
  before. The approval app must list `replace-session` (`--capabilities`;
  rebuild with `scripts/k2sign/approve/build.sh`, the key is kept).
- Break-glass (admin password), only when the Touch ID path can't be used:
  `sudo /usr/local/libexec/k2sign/k2sign-admin cancel-session <version>`.
  Same refusals. It keeps the session file as
  `sessions/<version>.json.cancelled-<UTC time>` and puts
  `state/last_version` back to what it was before that version's first
  approval (logged `SESSION-CANCELLED-BY-ADMIN` and
  `LAST-VERSION-RESTORED-BY-ADMIN`). A session approved before the signer
  recorded that earlier version (or one moved aside by hand) needs
  `--restore-last-version <x.y.z>`, the last version released, named by
  the admin and lower than `<version>`.
- A run that SIGNED files and then failed before publishing anything
  (0.47.4, 12-09: two Mac update bundles signed, then a later step failed
  before any push, tag, GitHub release or feed). The version's approval
  counts as used and the signer never signs its files with other bytes,
  so the fixed run can't sign under that number. When the version was
  never published, the admin gives the number back:
  `sudo bash scripts/k2sign/reset-unpublished.sh <version>` (admin
  password). It checks, as the person who ran sudo, that there is no tag
  `v<version>` (origin and each release repo name), no GitHub release
  (`gh` says "release not found"), and no update feed naming the version
  (K2's k2-feed and releases/latest, K5's dl.k5.dev pointers, write-once
  `v<version>/` folder and k5-feed fallback), prints each check, and only
  then runs `k2sign-admin reset-unpublished <version> --not-published`.
  The signer sets aside the session file, the asset registry and any
  compute evidence (renamed `<name>.reset-<UTC time>`, never deleted),
  leaves `state/last_version`, and records the fix in the audit log:
  `RELEASE-RESET-UNPUBLISHED-BY-ADMIN`, its detail reading "reset:
  <version> was never published (no tag, no release, no feed entry);
  set aside: …", with the assets and shas the registry held and the
  session's base and count. The re-run then asks for one approval like
  any other (Step 1.55's "approved before (no session file now) and signed
  nothing: asking to RE-approve") and signs its own bytes.
  **This does not alter history.** The reset is one more kind of event
  the audit log records, next to approved, signed and replaced, so that
  when a run goes wrong the log shows both what went wrong and how it was
  fixed. Nothing in the log is ever edited or removed: the signatures
  before the reset stay in it; from the reset on they no longer count as
  a use of the version's approval, and those after it count as before.
  **Never** for a version anyone could have downloaded (a tag, a release
  or a feed entry, even briefly, even a draft or a pulled one): release a
  new version instead. Refused when a later version has been approved
  (`state/last_version` above it) and when the version has nothing to
  reset. Install the signer that has the verb first (`sudo bash
  scripts/k2sign/install.sh` from a reviewed commit). On a maintenance
  line (below) the bar is that line's last version, not
  `state/last_version`.
- Full: `K2_SIGNER=keychain` after the keys are exported back to
  `~/.k2-updater` (that export verb, `export-to-keychain`, is slice S4, not
  built yet; until then the keys can only be copied out by root by hand).
  With two primaries in the tree, set `K2_UPDATER_U2_PUB` to that Mac's key.

**Release lines (maintenance releases).** A version's line is its
major.minor. `state/last_version` is the highest version ever approved,
and its line is the newest: a new version there must be above it, as
always, and its release's base must be on GitHub's main. An older line
(a 0.46.x patch while main is 0.47.x) is refused until an admin opens
it as a maintenance line:

    sudo /usr/local/libexec/k2sign/k2sign-admin open-line 0.46 --from-tag v0.46.20 [--commit <sha>]

The signer reads the tag's commit from GitHub with its own token (with
`--commit`, it must match), records the line in `state/lines.json` and
appends `RELEASE-LINE-OPENED-BY-ADMIN` (when, who: sudo's user, the tag
and its commit) to `audit/lines/<line>.tsv`. From then on a version on
the line must be above the line's last version (the tag's, or a higher
one the state shows was approved on the line before), and its release's
base must be on GitHub's `release/<line>` (release.sh pushes there in
maintenance mode) and descend from the tag's recorded commit. Approving
on the line moves only the line's last version; `state/last_version`
stays the newest line's. `cancel-session` and `reset-unpublished` work
per line. `sudo … k2sign-admin close-line 0.46` refuses any new
approval on it (audited `RELEASE-LINE-CLOSED-BY-ADMIN`; a session
already open signs until it expires); opening it again keeps the closed
record. A signer state from before release lines (no `lines.json`) reads
as is: its `last_version` is the newest line's last version, and
nothing is rewritten. `k2sign status <version>` shows the line
(`line.kind`: newest, maintenance, closed or older), its last version
and branch.

**S0 spike results** (the PRD's acceptance needs a written result for each):

| | What | Result |
|---|---|---|
| (a) | CryptoKit SE key, access control `[.privateKeyUsage, .biometryAny, .or, .devicePasscode]` (Touch ID or the login password; was `.biometryCurrentSet` until 2026-10-28), no keychain entitlement, ad hoc **and** Developer ID | **open:** needs the Mac + a person (`sitting.sh 0`); the password path is proven by `sitting.sh reenrol` (proof 2) |
| (b) | `open -W -n -a` shows the approval sheet from iTerm and from SSH; with nobody answering, an SSH-started request makes no approval | **mac-b 2026-10-28:** an SSH-started helper's sheet appears on the console and approves only when answered there (reenrol runs 1–3, each with a touch); the hands-off rerun of proof 3 is open |
| (c) | LibreSSL 3.3.6 `openssl dgst -sha256 -verify` accepts CryptoKit's DER ECDSA | **pass** (2026-10-28, mac-a, LibreSSL 3.3.6): a CryptoKit P-256 signature (software key: the SE key's DER and PEM formats are the same) verifies, a one-byte change is refused; the test suite then uses openssl-made P-256 signatures in the same format |
| (d) | gh attestation verify with only a read-only token in a scratch HOME | **pass on mac-b (sitting 1, 2026-10-28):** `k2sign gh-selfcheck` ok as `_k2sign` with its own token. gh needs a token even for a public repo's attestations, and GitHub serves cli/cli's bundle by URL, so the signer lets the pinned gh fetch it. The token needs Contents + Attestations read-only on K2 |
| (e) | a 300 MB stdin stream through `sudo -n -u` | **open:** needs sudo in a VM (the Tart `k2-newuser-base` VM), never on a signing Mac |

A failure in (a) or (b) switches the approval to the passphrase fallback
(prd §11 Q1) before release use.

### K2 Compute builds (S3b)

With `K2_LINUX_BUILDS=compute` (release.sh's default since 0.46.12), the
Linux files are built on our own nodes: L1 (the x86_64 binaries) and V1 (the
same again, on a second node); L2 (the aarch64 binaries, cross-compiled with
zig on an x86_64 node) and V2 (L2 again, on another node); L3 (the x86_64
packages). The signer signs a daemon only on the jobs' **node-signed
receipts**, which it checks itself against keys **root pinned** in
`/usr/local/etc/k2sign/compute-pins` (in `pins.sha256`, like
`approver.pem`): the pinned controller sent the jobs, each build and its
verify job ran on two different pinned nodes, all were exclusive secret
jobs, and the verify job rebuilt the daemon, root helper, k2-node and App
engine byte for byte. An aarch64 daemon signs from compute only when the
registered evidence has L2 and V2, and both recorded the zig tarball and
cargo-zigbuild crate hashes the policy pins (`scripts/ci/cross-pins.sh`);
otherwise it takes the GitHub path. The
full rule list is in `docs/ci-on-k2-compute.md` ("Signing").

Default nodes: L1 rig7-vps, V1 rig9-vps, L3 rig8-vps, L2 rig10-vps, V2
<release node> (`scripts/lib/compute-release.sh`). The commands below name
the V2 node `$V2N`; from the release checkout, this reads it from that
file (check what it prints): `V2N="$(bash -c '. scripts/lib/compute-release.sh; k2cr_arm_verify_node')"; echo "V2N=$V2N"`. Every node below is pinned and
granted; one that isn't makes release.sh fall back to GitHub for its arch,
with a banner (never silently).

**The sitting (mac-b, once, and again when a release node gets a new
key).** At mac-b in a GUI terminal (iTerm), as the release user, in the
release checkout. About 1–1.5 h, most of it the shadow build in step 5.
Each block is one copy-paste; replace only the `<…>` parts.

**1. The reviewed commit, and the signer**

```
cd ~/DevProjects/Alakazam\ Labs/K2 && git fetch origin && git checkout --detach <the sha K2 names>
sudo bash scripts/k2sign/install.sh
```

**2. The OAuth values in the vault** (the release builds get them as
secrets; never typed on a command line). Each `read` waits for you to paste
the value (nothing is shown), then press Enter. The values are in the
checkout's `.env` (`K2_GMAIL_CLIENT_ID=…`, `K2_GMAIL_CLIENT_SECRET=…`): open
it in an editor, don't `cat` it.

`WS` is the release checkout's own workspace handle (`<your-workspace>`:
the handle the WS line prints). It is per server, so don't assume it: on
<build Mac> it may not be the name you expect, and that name may be a
different workspace. The first line below reads it from the
workspace whose folder is this checkout; check that it prints the handle you
expect (and not `WS=`) before you paste the rest.

```
WS="$(k2 workspace list --json | python3 -c 'import json,os,sys; t=os.path.realpath(sys.argv[1]); print(next((w["handle"] for w in json.load(sys.stdin)["workspaces"] if os.path.realpath(w.get("path") or "") == t), ""))' "$(git rev-parse --show-toplevel)")"; echo "WS=$WS"
printf 'Gmail client id: '; read -rs V; echo; printf %s "$V" | k2 vault set K2_GMAIL_CLIENT_ID --scope "ws:$WS" --kind generic --delivery env; unset V
printf 'Gmail client secret: '; read -rs V; echo; printf %s "$V" | k2 vault set K2_GMAIL_CLIENT_SECRET --scope "ws:$WS" --kind generic --delivery env; unset V
```

Then share both with each release node, as the env names the build reads
(each grant asks for Touch ID or the vault password):

```
# WS as set above (this checkout's own handle; echo "$WS" to check)
for N in rig7-vps rig9-vps rig10-vps "$V2N"; do
  k2 vault grant K2_GMAIL_CLIENT_ID --scope "ws:$WS" --to "compute:$WS/$N" --as env --env-name BUILD_GMAIL_CLIENT_ID
  k2 vault grant K2_GMAIL_CLIENT_SECRET --scope "ws:$WS" --to "compute:$WS/$N" --as env --env-name BUILD_GMAIL_CLIENT_SECRET
done
```

(If `.env` has a real `K2_MICROSOFT_CLIENT_ID`, do the same for it, as
`BUILD_MICROSOFT_CLIENT_ID`.) Copy some other text afterwards so the secret
isn't left on the clipboard.

**3. On each release node, at its own console** (rig7-vps = L1,
rig9-vps = V1, rig10-vps = L2, <release node> (`$V2N`) = V2; rig8-vps too if it may stand
in): its keyboard and screen,
or ssh from a machine that is **not** mac-b. Never copy these numbers from
`k2 compute nodes` or anything else on mac-b: the pins guard against
mac-b's own user.

```
python3 -c 'import json; s = json.load(open("/var/lib/k2node/run/status.json")); print("node_fp      ", s["node_fp"]); print("wall         ", s["wall"], " dev", s.get("dev", False)); print("owner server ", s.get("controller"), s.get("controller_fp")); [print("server       ", x["label"], x.get("fp"), x["trust"]) for x in s.get("servers", [])]'
cat /proc/sys/kernel/yama/ptrace_scope
```

Write down, per node: `node_fp` (64 hex), and the fingerprint on mac-b's
line (`zoe.k2.dev`: the owner line, or a `server` line with trust `own`).
Check:
- `wall` is `job_user` and `dev` is `False`. A node that ever ran without
  the job wall (an install from before the wall, or any `--dev` run) needs a
  **new node key before it is pinned**: don't pin it; tell K2, which sends
  the re-key steps, or use another release node.
- `ptrace_scope` prints 1, 2 or 3 (the release nodes need
  `kernel.yama.ptrace_scope >= 1`, so a job can't ptrace another process
  of its uid). If it prints 0:
  `echo 'kernel.yama.ptrace_scope = 1' | sudo tee /etc/sysctl.d/60-k2-ptrace.conf && sudo sysctl --system`
- Release builds are `--exclusive` (alone on the node). mac-b
  (`zoe.k2.dev`) is a tenant on the Ryzens, whose owner server is
  rosson.k2.dev, and its share there has `exclusive: false` (11-07). On
  rosson.k2.dev, from a terminal outside K2:
  `for N in rig7-vps rig8-vps rig9-vps rig10-vps "$V2N"; do k2 compute node servers "$N" limits zoe.k2.dev exclusive=true; done`
  Each is a widening, so it is held: approve each with
  `k2 compute node admin approve <id>` (Touch ID or the vault password;
  `k2 compute node admin list` lists the ids), or Settings → Compute →
  Approvals. An agent may file these but never approve them. On mac-b,
  the release checkout's workspace (`$WS` from step 2) needs grants with
  `--ci` (they already do if `--tier ci` jobs run); only <build Mac>'s owner
  sets that: `k2 compute grant <node> --workspace "$WS" --ci`.

**4. The controller pin** (back at mac-b). Root reads this Mac's K2 key and
refuses a fingerprint that isn't its own:

```
sudo /usr/local/libexec/k2sign/k2sign-admin pin-compute-controller <mac-b's fingerprint from step 3> "$HOME/.k2/tunnel-key.pem"
```

**5. A shadow build of this commit** (L1, L3, V1, L2, V2 on the nodes;
nothing is tagged, signed or published):

```
SHA="$(git rev-parse HEAD)"; A="$HOME/k2-release-audit/shadow-$(printf %s "$SHA" | cut -c1-12)/compute"
K2_COMPUTE_WORKSPACE="${WS:?set WS as in step 2}" bash scripts/lib/compute-release.sh --shadow-only "$SHA"
python3 -c 'import json,sys; [print(l, "missing:", [k for k in ("body", "plan", "node_public_key_pem") if k not in json.load(open(sys.argv[1] + "/" + l + "/receipt.json"))] or "none") for l in ("L1", "V1", "L2", "V2")]' "$A"
```

It must end with every job verified (`two nodes`, `identical in both
builds`), and all four lines must say `missing: none`. `missing: [...]` means
mac-b's running K2 is older than this commit's receipt route: install a
K2 built from this commit first.

**6. The node pins.** The keys come from the receipts; the fingerprints you
type are the ones you wrote down at each node. The signer refuses a key
whose fingerprint differs.

```
mkdir -p ~/k2-pins
python3 -c 'import json,sys; sys.stdout.write(json.load(open(sys.argv[1]))["node_public_key_pem"])' "$A/L1/receipt.json" > ~/k2-pins/rig7-vps.pem
python3 -c 'import json,sys; sys.stdout.write(json.load(open(sys.argv[1]))["node_public_key_pem"])' "$A/V1/receipt.json" > ~/k2-pins/rig9-vps.pem
python3 -c 'import json,sys; sys.stdout.write(json.load(open(sys.argv[1]))["node_public_key_pem"])' "$A/L2/receipt.json" > ~/k2-pins/rig10-vps.pem
python3 -c 'import json,sys; sys.stdout.write(json.load(open(sys.argv[1]))["node_public_key_pem"])' "$A/V2/receipt.json" > ~/k2-pins/"$V2N".pem
sudo /usr/local/libexec/k2sign/k2sign-admin pin-compute-node rig7-vps "$HOME/k2-pins/rig7-vps.pem" <rig7-vps's node_fp from step 3>
sudo /usr/local/libexec/k2sign/k2sign-admin pin-compute-node rig9-vps "$HOME/k2-pins/rig9-vps.pem" <rig9-vps's node_fp from step 3>
sudo /usr/local/libexec/k2sign/k2sign-admin pin-compute-node rig10-vps "$HOME/k2-pins/rig10-vps.pem" <rig10-vps's node_fp from step 3>
sudo /usr/local/libexec/k2sign/k2sign-admin pin-compute-node "$V2N" "$HOME/k2-pins/$V2N.pem" <the V2 node's (<release node>) node_fp from step 3>
```

**7. Check the pins:**

```
(cd / && sudo -n -u _k2sign /usr/local/libexec/k2sign/k2sign compute-pins)
```

It lists the controller from step 4 and rig7-vps, rig9-vps, rig10-vps and
the V2 node (<release node>) with the fingerprints you wrote down.

**8. A dry signing pass** (this commit's signer, with throwaway keys in a
temp dir, as you; no sudo; needs `minisign` 0.11+ from Homebrew). It must
print the two `sign-daemon.sh` lines as `ok:` (a dry pass that signs, and a
tampered V1 receipt that is refused) and end `0 failed`:

```
bash tests/release/k2sign-s3b.sh 2>&1 | grep -E 'sign-daemon.sh|passed'
```

**9. The real pins against the real receipts** (read-only: nothing is
registered or signed). First the shadow build from step 5, which must pass:

```
python3 scripts/ci/compute_release.py evidence-bundle --state "$A" --git . --arches x86_64,aarch64 > /tmp/k2-rehearse.json
(cd / && sudo -n -u _k2sign /usr/local/libexec/k2sign/k2sign compute-rehearse) < /tmp/k2-rehearse.json
```

It must print `rehearsal passed: L1 on rig7-vps; V1 on rig9-vps; L2 on rig10-vps; V2 on <release node> …`.
Then the same with V1's receipt tampered (one byte of its signed body),
which must be refused (exit 3, `V1: the receipt's signature does not
verify with node rig9-vps's pinned key`):

```
T="$(mktemp -d)"; cp -R "$A"/. "$T"/
python3 -c 'import json,sys; p = sys.argv[1] + "/V1/receipt.json"; r = json.load(open(p)); assert "\"code\":0" in r["body"]; r["body"] = r["body"].replace("\"code\":0", "\"code\":1", 1); json.dump(r, open(p, "w"))' "$T"
python3 scripts/ci/compute_release.py evidence-bundle --state "$T" --git . --arches x86_64,aarch64 > /tmp/k2-rehearse-bad.json
(cd / && sudo -n -u _k2sign /usr/local/libexec/k2sign/k2sign compute-rehearse) < /tmp/k2-rehearse-bad.json; echo "exit $?"
```

Send K2 the outputs of steps 7–9. Then back to main: `git checkout main`.

**A node gets a new key** (re-enrolled, or re-keyed): unpin it
(`sudo /usr/local/libexec/k2sign/k2sign-admin unpin-compute-node <name>`),
then steps 3, 5 and 6 for it.

**Registered evidence is never replaced.** `sign-daemon.sh` registers a
version's evidence once; a re-run with the same bundle is checked again
and kept, and any other bundle for that version is refused. New evidence
for the same version (the jobs were re-run) needs root first:
`sudo /usr/local/libexec/k2sign/k2sign-admin clear-compute-evidence <version>`
(audited as `COMPUTE-EVIDENCE-CLEARED-BY-ADMIN`).

**Falling back to GitHub for a version that already has compute evidence.**
Once evidence is registered, that version's x86 daemon (and its aarch64
daemon, when the evidence has L2 and V2) signs only on it.
To use GitHub's build instead (the fallback in `docs/ci-on-k2-compute.md`):
the same `clear-compute-evidence <version>`. An x86 daemon already signed
for that version stays the only bytes it signs (one sha per asset).

**Tracked, not built:** the OAuth client IDs are public values, but the
vault hands them out by name, so whoever can change the vault entries can
change which OAuth client the daemon has baked in. Next: pin their sha256
in the signer's policy and check the daemon's baked values against it.

## What changes

| Key | What it is | Where it lives | Who trusts it |
|---|---|---|---|
| **U1** `E9111446F65EBB05` | today's key, now retired | `~/.k2-updater/k2-updater-u1.key` on mac-b, password in the keychain (`k2-updater-signing-u1`) | installs **older than 0.46.6** only |
| **U2** (new) | the new primary | `~/.k2-updater/k2-updater-u2.key` on mac-b, password in the keychain (`k2-updater-signing-u2`) | **0.46.6 and newer** |
| **U3** (new) | the offline backup | your password manager only, never on a box | **0.46.6 and newer** (if U2 is ever lost) |

v0.46.4 and v0.46.5 shipped signed with U1 only (this work slipped twice), so
0.46.6 is the first release the new keys sign (`FIRST_U2_SIGNED_VERSION` in
`crates/k2-release-keys`; the shell copies are pinned by its copies test).

From 0.46.6 every release is signed with **both** U1 and U2:
- old installs read the old fields (`signature` in `latest.json`, the daemon
  `.sig`) and keep updating;
- new installs read only the new fields (`k2_signatures`, the daemon
  `.sig2`) and trust only U2/U3.

So a stolen U1 can't make 0.46.6+ installs accept anything. The bridge (U1
signatures) ends in SS6, once K2 Web confirms the whole fleet is on 0.46.6 or
newer and at least 6 weeks after 0.46.6 shipped. That end is not part of this
runbook.

## Why the keychain and not the K2 vault (yet)

The goal was the K2 vault. Today it can't hand a person's release run a
secret just for one signing step:
- file and `env-file` delivery are for agent sessions only;
- a person reads a value with `k2 vault reveal`, which needs a Touch ID or
  password confirm every time, so an unattended release would stop and wait;
- `env-file` refuses values with line breaks, and macOS has no memory-backed
  folder for secret files.

What's missing is a small vault verb: for example `k2 vault use --secret NAME
--file --ttl 60 -- <cmd>` for the owner's own terminal, for secrets marked
"owner terminal, no per-use confirm", that writes a 0600 file in a private
folder, removes it afterwards, and logs every use. Until that exists, U2
follows the root-helper key (key file + keychain password). The swap is two
functions in `scripts/lib/sign-updater.sh` (`k2u_password`, `k2u_key_text`),
marked `TODO(vault)`.

## Before you start

- `brew install minisign` (0.11 or newer: `minisign -v`).
- A password manager entry ready for two new passwords.
- The checkout on mac-b is on current main (it has
  `scripts/updater-key-ceremony.sh`).

## Steps

### 1. Move today's key U1 into place (for the bridge signatures)

```sh
mkdir -p ~/.k2-updater && chmod 700 ~/.k2-updater
cp ~/.tauri/k2-updater.key ~/.k2-updater/k2-updater-u1.key
chmod 600 ~/.k2-updater/k2-updater-u1.key
security add-generic-password -a "$USER" -s k2-updater-signing-u1 -w
```

The last command asks for U1's password (today it is
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` in the release checkout's `.env`).
Type it at the prompt; never put it on the command line. Then **delete that
line from `.env`**: `release.sh` refuses to run while it is there.

### 2. Make U2 and U3

Run it from a checkout of the `k2/sign-on-mac-b` branch (the keys land
together with the code; main doesn't have the script yet). It needs only
bash, python3, minisign and `security`:

```sh
git fetch origin && git checkout k2/sign-on-mac-b   # or the commit K2 names
bash scripts/updater-key-ceremony.sh generate
```

Stopping part-way (Ctrl-C, a typo, answering anything but `saved`) removes
everything that run made: the U3 folder (overwritten), U2's files and its
keychain item. Then start again.

It walks you through:
1. **U2**: minisign asks for a new password twice; the keychain asks for the
   same password once more. A self-test proves the keychain password opens
   the key.
2. **U3**: minisign asks for a different new password twice. The U3 secret
   key is written (still encrypted with U3's password) to
   `$TMPDIR/K2-U3-backup.XXXXXX/k2-updater-u3.key` in a private folder that
   Time Machine never backs up (also excluded with `tmutil addexclusion`),
   and a Finder window shows it. Make **two** password-manager entries:
   - "K2 update key U3 - key file": **attach** that file;
   - "K2 update key U3 - password": U3's password, and nothing else.

   Never the clipboard, never both in one entry. Type `saved`; the file is
   overwritten and deleted from mac-b (best effort on an SSD; it is
   encrypted either way). U3's public key stays at
   `~/.k2-updater/k2-updater-u3.pub`.
3. It prints two **public** key lines (U2 and U3) with their key ids.

### 3. Send K2 the two public key lines

They're public; any channel is fine. K2 then runs, in a worktree:

```sh
bash scripts/updater-key-ceremony.sh pubkeys <U2 line> <U3 line>
```

This writes them into every verifier copy (`crates/k2-release-keys/src/lib.rs`,
`cli/k2`, `scripts/install-daemon.sh`, `src-tauri/tauri.conf.json`); the
`k2-release-keys` copies test checks they agree (release.sh Step 0.45 runs
it). K2 lands the keys together with the SS4/SS5 code, before the 0.46.6 tag:
this branch never lands on main without them, because a main build installed
before the keys exist could never self-update.

### 4. Prove it on mac-b

After the public keys have landed (on this branch, or on main once it merges):

```sh
bash scripts/sign-daemon.sh --preflight 0.46.6
```

It checks both key files (0600 in a 0700 folder), both keychain items, a
self-test signature from each key against the keys in the source tree, and
that GitHub no longer has the `TAURI_SIGNING_*` secrets (SS1). Every
signature, including these self-tests, is logged in
`~/k2-release-audit/<version>/signatures.tsv`.

### 4b. The U3 drill (once now, then yearly)

Proves the backup can actually take over. On any Mac with minisign and a
checkout that has the public keys landed:

1. Save the "key file" attachment from the password manager to a temp path,
   for example `~/Desktop/u3.key`.
2. Run `bash scripts/updater-key-ceremony.sh drill ~/Desktop/u3.key` and type
   U3's password from the other entry when minisign asks.
3. It signs a throwaway file named `k2-u3-drill` (no installer accepts that
   name) and checks the signature with the **backup key in UPDATER_KEYS**.
   "U3 drill ok" means U3 restores and installs would accept it.
4. The drill deletes `~/Desktop/u3.key` itself when it ends (pass or
   fail); the password manager keeps the real copy.

### 4c. Re-running the Linux build by hand

The workflow uploads the daemons without `--clobber`, and `sign-daemon.sh`
checks the attestation's identity, which names the ref the workflow ran on.
So, for a re-run:

1. Delete the release's `k2-daemon-linux-<arch>` and
   `k2-daemon-linux-<arch>.sha256` (both arches you rebuild).
2. `gh workflow run daemon-binaries.yml --ref v<x> -f tag=v<x>` (the `--ref`
   must be the tag; running it from main gives an attestation for main,
   which signing refuses).
3. `bash scripts/sign-daemon.sh <x>` from the checkout that holds the tag.

### 5. Delete the GitHub secrets (SS1)

Since SS1 nothing on GitHub signs. Once SS1 is on main:

```sh
gh secret delete TAURI_SIGNING_PRIVATE_KEY -R Alakazam-211/K2
gh secret delete TAURI_SIGNING_PRIVATE_KEY_PASSWORD -R Alakazam-211/K2
```

(or Settings → Secrets and variables → Actions). The preflight fails while
they exist, unless `K2_ALLOW_GH_SIGNING_SECRETS=1`.

### 6. After the first green 0.46.6 release

```sh
rm ~/.tauri/k2-updater.key ~/.tauri/k2so-updater.key
```

## If something goes wrong

- **Typo in a password:** the self-test fails. Delete the keychain item
  (`security delete-generic-password -s k2-updater-signing-u2`) and
  `~/.k2-updater/k2-updater-u2.*`, then run `generate` again.
- **U2 lost (disk dies):** installs already trust U3, so nothing is
  stranded. Make a new backup U4, run `pubkeys <U3 line> <U4 line>` (U3
  becomes the primary), put U3's secret key from the password manager at
  `~/.k2-updater/k2-updater-u2.key` (the signing slot) and its password in
  the `k2-updater-signing-u2` keychain item, and release as usual.
- **U2 stolen:** an emergency release signed with U3 that drops U2 from
  `UPDATER_KEYS`, plus a new backup.

## Next: two independent builds (after 0.46.6, owner: K2)

0.46.6 signs a Linux daemon only when GitHub's build-provenance attestation
has the exact certificate identity of `daemon-binaries.yml` at
`refs/tags/v<x>` and its source commit is the commit of the LOCAL tag (the
checkout the Mac build came from), with GitHub's tag pointing at that same
commit (`sign-daemon.sh`). That stops a swapped release asset and a moved
tag. It does **not** stop a poisoned build:
a compromised self-hosted runner can build a bad daemon, attest it and pass
every byte check.

The real fix is to build each Linux daemon twice, on GitHub and on K2
Compute (different machines, different owners), and sign only when the two
hashes match. That needs reproducible builds: a pinned rustc, `--remap-path-prefix`,
no timestamps or absolute paths in the binary (plan-ci-release-on-k2-compute
G12; the shadow report already compares the two). Owner: K2 (this
workspace), after 0.46.6. Until then the residual risk is written down in the
SS1 threat notes.

## Threat notes (what 0.46.6 does and doesn't stop)

- **Key theft from GitHub (SS1):** stopped. No signing key on GitHub; the
  runner builds unsigned and mac-b signs.
- **A swapped Linux release asset:** stopped. The real controls are the
  attestation (exact identity: `daemon-binaries.yml@refs/tags/v<x>`) and the
  local tag commit: the attestation's source commit and GitHub's tag must
  both equal the commit of `refs/tags/v<x>` in the checkout release.sh
  tagged. After signing, mac-b re-downloads the published binaries and
  checks they are the bytes it signed. The uploader / upload-time checks
  are belts only: any workflow token uploads as `github-actions[bot]`, and
  GitHub never lists two assets with one name, so they prove little.
- **A poisoned build on the self-hosted runner:** NOT stopped. Next step:
  two independent builds (above), after 0.46.6.
- **Same-user read on mac-b:** stopped by the signing user (above): no
  process running as Rosson's user can read U1/U2 or their passwords (only
  root can), and it can't use the signer as an oracle outside an approved
  session (one approval per release, Touch ID or the Mac login password, bound to version, base commit and
  assets; one sha256 per asset per version). Still open until slice S3: the
  signer doesn't yet check each file's origin itself, which is why it
  refuses every real file for now. Under the `K2_SIGNER=keychain` rollback,
  the old exposure is back (any same-user process can read
  `~/.k2-updater/*.key` and ask the login keychain for the passwords).
  Accepted and written down (prd §8): root (an admin password typed where a
  same-user process sees it), a poisoned Mac build (Developer ID and ASC
  keys stay in Rosson's user), a misleading approval prompt (limited by one
  session per version, monotonic versions and the per-file checks).
- **A stolen U1:** can't make 0.46.6+ installs accept anything (they trust
  only U2/U3). It still works on installs that never updated past 0.46.6,
  until the bridge ends (SS6).
- **Rollback:** a 0.46.6+ daemon refuses an older or the same version unless
  the owner asks for it (`allowDowngrade` / `reinstall`).
- **Linux packages (deb/rpm/AppImage):** still HTTPS + sha256 only, until SS7.
